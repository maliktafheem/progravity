//! Project files for the activity panel and composer.
use crate::{attach, store, tools};
use serde::Serialize;
use std::{
    fs::{self, File},
    io::Read,
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant},
};

pub(crate) mod office;
pub(crate) mod show;

const LIST_LIMIT: usize = 2_000;
const SCAN_LIMIT: usize = 20_000;

pub(crate) fn project_root(project: &str) -> Result<PathBuf, String> {
    workspace_root(project, None)
}

pub(crate) fn workspace_root(project: &str, chat: Option<&str>) -> Result<PathBuf, String> {
    let project = store::workspace_project(project, chat)?;
    let saved = Path::new(&project.path);
    let folder_error = |error: std::io::Error| match error.kind() {
        std::io::ErrorKind::NotFound => "The project folder is missing.",
        _ => "The project folder is unavailable.",
    };
    check_folder_links(saved).map_err(|error| match error.kind() {
        std::io::ErrorKind::Other => "The project folder contains a linked path.",
        _ => folder_error(error),
    })?;
    let root = saved.canonicalize().map_err(folder_error)?;
    if let Some(worktree) = chat.and_then(store::chat_worktree) {
        if Path::new(&worktree.path) != root {
            return Err("The chat's worktree folder changed.".into());
        }
        tools::check_workspace_root(&root)?;
    } else if project.plain {
        tools::check_workspace_root(&root)?;
    } else {
        tools::check_project_root(&root)?;
    }
    Ok(root)
}

pub(crate) fn check_folder_links(path: &Path) -> std::io::Result<()> {
    for part in path.ancestors().filter(|part| part.has_root()) {
        tools::check_link(part, &std::fs::symlink_metadata(part)?)?;
    }
    Ok(())
}

pub(crate) fn context_folder_root(path: &Path) -> Result<PathBuf, String> {
    fn check(path: &Path) -> Result<(), String> {
        if !path.is_absolute() || path.parent().is_none() {
            return Err("Choose an absolute context folder below the filesystem root.".into());
        }
        let mut dir = PathBuf::new();
        for part in path.components() {
            dir.push(part);
            if !matches!(part, std::path::Component::Normal(_)) { continue; }
            let meta = fs::symlink_metadata(&dir).map_err(|_| "The context folder is unavailable.")?;
            tools::check_link(&dir, &meta).map_err(|_| "The context folder path contains a linked entry.")?;
            if !meta.is_dir() {
                return Err("The context folder must be a directory.".into());
            }
        }
        Ok(())
    }

    if path.components().any(|part| part == std::path::Component::ParentDir) {
        return Err("Choose a context folder without parent path components.".into());
    }
    let path: PathBuf = path.components().collect();
    check(&path)?;
    let root = path.canonicalize().map_err(|_| "The context folder is unavailable.")?;
    check(&root)?;
    tools::check_project_root(&root)?;
    if root.to_str().is_none() {
        return Err("The context folder path must be Unicode.".into());
    }
    if root.components().any(|part| matches!(part, std::path::Component::Normal(name)
        if tools::blocked_context_name(&name.to_string_lossy()))) {
        return Err("The context folder path contains a blocked name.".into());
    }
    Ok(root)
}

pub(crate) fn saved_context_folder_root(path: &str) -> Result<PathBuf, String> {
    let root = context_folder_root(Path::new(path))?;
    if crate::browse::display_path(&root) != path {
        return Err("The saved context folder path changed. Attach the folder again.".into());
    }
    Ok(root)
}

#[derive(Serialize)]
pub(crate) struct Directory {
    pub entries: Vec<Entry>,
    pub truncated: bool,
}

#[derive(Serialize)]
pub(crate) struct Entry {
    pub name: String,
    pub dir: bool,
    size: u64,
    dimmed: bool,
}

pub(crate) fn list(
    root: &Path,
    dir: &str,
    limit: usize,
    show_dimmed: bool,
    ignores: &crate::agent_files::ProjectIgnores,
) -> Result<Directory, String> {
    let path = tools::resolve_at(root, Path::new(dir), false)?;
    ignores.check(&path, true)?;
    let mut entries = Vec::new();
    let mut truncated = false;
    for (index, entry) in fs::read_dir(path).map_err(|e| e.to_string())?.enumerate() {
        if index == SCAN_LIMIT {
            truncated = true;
            break;
        }
        let entry = entry.map_err(|e| e.to_string())?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let dimmed = tools::dimmed(&name);
        if !tools::valid_name(&name, false) || (dimmed && !show_dimmed) {
            continue;
        }
        let Ok(meta) = tools::entry_metadata(&entry.path()) else {
            continue;
        };
        if ignores.check(&entry.path(), meta.is_dir()).is_err() {
            continue;
        }
        if entries.len() == limit {
            truncated = true;
            break;
        }
        entries.push(Entry {
            name,
            dir: meta.is_dir(),
            size: if meta.is_file() { meta.len() } else { 0 },
            dimmed,
        });
    }
    entries.sort_by_cached_key(|entry| (!entry.dir, entry.name.to_lowercase(), entry.name.clone()));
    Ok(Directory { entries, truncated })
}

/// A file for the panel: its text, or what `kind` says it is.
#[derive(Serialize, Default)]
pub(crate) struct Preview {
    text: String,
    truncated: bool,
    size: u64,
    #[serde(flatten)]
    shown: show::Shown,
}

fn read(root: &Path, path: &str) -> Result<Preview, String> {
    let path = tools::resolve_at(root, Path::new(path), false)?;
    let file =
        tools::open_verified(&path, File::options().read(true)).map_err(|e| e.to_string())?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    let mut bytes = Vec::new();
    file.take(tools::MAX_READ + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let truncated = bytes.len() as u64 > tools::MAX_READ;
    if truncated {
        bytes.truncate(tools::MAX_READ as usize);
        if let Err(error) = std::str::from_utf8(&bytes) {
            if error.error_len().is_none() {
                bytes.truncate(error.valid_up_to());
            }
        }
    }
    Ok(Preview {
        text: tools::utf8_text(bytes)?,
        truncated,
        size,
        shown: Default::default(),
    })
}

#[derive(Serialize)]
pub(crate) struct Matches {
    paths: Vec<String>,
    truncated: bool,
}

// Prefer a compact match near the beginning of the name.
fn subsequence(text: &str, query: &str) -> Option<(usize, usize)> {
    let mut wanted = query.chars();
    let Some(mut next) = wanted.next() else {
        return Some((0, 0));
    };
    let mut first = None;
    for (index, ch) in text.chars().enumerate() {
        if ch == next {
            let start = *first.get_or_insert(index);
            match wanted.next() {
                Some(ch) => next = ch,
                None => return Some((index - start, start)),
            }
        }
    }
    None
}

fn find(root: &Path, query: &str, limit: usize, scan_limit: usize) -> Result<Matches, String> {
    let query = query.trim().replace('\\', "/").to_lowercase();
    let matches = Mutex::new(Vec::new());
    let truncated = tools::search::walk_project_files(root, scan_limit, |path| {
        if let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) {
            let rel = rel.replace('\\', "/");
            let lower = rel.to_lowercase();
            let basename = lower.rsplit('/').next().unwrap_or(&lower);
            let rank = subsequence(basename, &query)
                .map(|score| (false, score))
                .or_else(|| subsequence(&lower, &query).map(|score| (true, score)));
            if let Some(rank) = rank {
                matches
                    .lock()
                    .unwrap()
                    .push((rank, lower, rel, path.to_owned()));
            }
        }
        ignore::WalkState::Continue
    })?;
    let mut matches = matches.into_inner().unwrap();
    matches.sort_unstable();
    let mut paths = Vec::new();
    let until = Instant::now() + Duration::from_millis(200);
    for (_, _, rel, path) in matches {
        if Instant::now() >= until {
            return Ok(Matches {
                paths,
                truncated: true,
            });
        }
        if !tools::entry_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        if paths.len() == limit {
            return Ok(Matches {
                paths,
                truncated: true,
            });
        }
        paths.push(rel);
    }
    Ok(Matches { paths, truncated })
}

pub(crate) fn validate_mentions(root: &Path, mentions: &[String]) -> Result<(), String> {
    for (index, path) in mentions.iter().enumerate() {
        let safe = tools::resolve_at(root, Path::new(path), false)
            .and_then(|path| tools::entry_metadata(&path))
            .is_ok_and(|meta| meta.is_file());
        if !safe {
            return Err(format!(
                "File mention {} must be an existing, allowed project file.",
                index + 1
            ));
        }
    }
    Ok(())
}

#[tauri::command]
pub(crate) async fn files_list(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    dir: Option<String>,
) -> Result<Directory, String> {
    attach::main_only(&webview)?;
    tokio::task::spawn_blocking(move || {
        list(
            &workspace_root(&project, chat.as_deref())?,
            dir.as_deref().unwrap_or(""),
            LIST_LIMIT,
            true,
            &Default::default(),
        )
    })
    .await
    .map_err(|_| "The file listing failed.")?
}

#[tauri::command]
pub(crate) async fn files_read(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    path: String,
) -> Result<Preview, String> {
    attach::main_only(&webview)?;
    tokio::task::spawn_blocking(move || show::read(&workspace_root(&project, chat.as_deref())?, &path))
        .await
        .map_err(|_| "The file preview failed.")?
}

#[tauri::command]
pub(crate) async fn files_find(
    webview: tauri::Webview,
    project: String,
    chat: Option<String>,
    query: String,
    limit: Option<usize>,
) -> Result<Matches, String> {
    attach::main_only(&webview)?;
    let limit = limit.unwrap_or(50).clamp(1, 200);
    tokio::task::spawn_blocking(move || find(&workspace_root(&project, chat.as_deref())?, &query, limit, SCAN_LIMIT))
        .await
        .map_err(|_| "The file search failed.")?
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(label: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("progravity-files-{}-{label}", std::process::id()));
            fs::create_dir_all(&path).unwrap();
            Self(path.canonicalize().unwrap())
        }

        fn root(&self) -> &Path {
            &self.0
        }

        fn put(&self, name: &str, contents: impl AsRef<[u8]>) {
            let path = if cfg!(windows) { self.0.join(name.replace('/', "\\")) } else { self.0.join(name) };
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, contents).unwrap();
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn lists_one_level_with_visibility_flags_and_cap() {
        let folder = Scratch::new("list");
        folder.put("target/cache", "cache");
        folder.put("node_modules/dep.txt", "dep");
        folder.put("A-dir/nested", "nested");
        folder.put("a.TXT", "123");
        folder.put("B.txt", "1");
        folder.put(".env", "secret");
        folder.put("key.pem", "secret");
        folder.put("hard.txt", "linked");
        let root = folder.root();
        fs::hard_link(root.join("hard.txt"), root.join("alias.txt")).unwrap();
        let result = list(root, ".", 5, true, &Default::default()).unwrap();
        assert!(!result.truncated);
        let names: Vec<_> = result
            .entries
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        assert_eq!(names, ["A-dir", "node_modules", "target", "a.TXT", "B.txt"]);
        assert!(result.entries[1].dimmed && result.entries[2].dimmed);
        assert_eq!(result.entries[3].size, 3);
        assert!(list(root, "", 4, true, &Default::default()).unwrap().truncated);
        assert_eq!(list(root, "", 5, false, &Default::default()).unwrap().entries.len(), 3);
        assert_eq!(
            list(root, "node_modules", 5, true, &Default::default()).unwrap().entries[0].name,
            "dep.txt"
        );
        assert!(list(root, "../", 5, true, &Default::default()).is_err());
    }

    #[test]
    fn previews_text_and_validates_path_only_mentions() {
        let folder = Scratch::new("read");
        folder.put("small.txt", "abc");
        folder.put(
            "large.txt",
            format!("{}éend", "a".repeat(tools::MAX_READ as usize - 1)),
        );
        folder.put("binary.txt", b"a\0b");
        folder.put("invalid.txt", [0xff]);
        folder.put("private.key", "secret");
        let root = folder.root();
        assert!(!read(root, "small.txt").unwrap().truncated);
        let preview = read(root, "large.txt").unwrap();
        assert!(preview.truncated);
        assert_eq!(preview.text.len() as u64, tools::MAX_READ - 1);
        assert_eq!(preview.size, tools::MAX_READ + 4);
        assert!(validate_mentions(root, &["binary.txt".into(), "large.txt".into()]).is_ok());
        for path in [
            "private.key",
            "missing",
            ".",
            "small.txt:stream",
            "small.txt.",
        ] {
            assert!(validate_mentions(root, &["small.txt".into(), path.into()])
                .unwrap_err()
                .contains("mention 2"));
        }
        for path in ["binary.txt", "invalid.txt", "private.key"] {
            assert!(read(root, path).is_err());
        }
    }

    #[test]
    fn ranks_basenames_and_reports_both_caps() {
        let folder = Scratch::new("find");
        folder.put(".gitignore", "ignored-file.rs\n");
        folder.put("src/file.rs", "code");
        folder.put("file-dir/readme", "docs");
        folder.put("ignored-file.rs", "ignored");
        folder.put("node_modules/file.rs", "dep");
        folder.put("target/file.rs", "artifact");
        folder.put("file.pem", "secret");
        let root = folder.root();
        fs::hard_link(root.join("src").join("file.rs"), root.join("file-alias.rs")).unwrap();
        folder.put("src/FILEText.rs", "code");
        let found = find(root, "FiLe", 50, SCAN_LIMIT).unwrap();
        assert_eq!(found.paths, ["src/FILEText.rs", "file-dir/readme"]);
        assert!(!found.truncated);
        assert!(find(root, "fe", 1, SCAN_LIMIT).unwrap().truncated);
        assert!(find(root, "no matches", 50, 1).unwrap().truncated);
    }
}

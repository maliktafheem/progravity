use super::{
    check_link, check_rel, check_text_size, decode_text, hidden, open_verified, project_root,
    read_result, remember, resolve_at, time_left, well_typed, FileVersion, FILES, MAX_READ, OWNER, SEEN,
};
use globset::{GlobBuilder, GlobMatcher, GlobSet, GlobSetBuilder};
use ignore::gitignore::{Gitignore, GitignoreBuilder};
use ignore::{WalkBuilder, WalkState};
use regex::{Regex, RegexBuilder};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::File,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        Arc, Mutex, RwLock,
    },
    time::{Duration, Instant, SystemTime},
};

const MAX_RESULTS: usize = 200;
const MAX_BATCH: usize = 32;
const MAX_OUTPUT: usize = 256 * 1024;
const MAX_SELECTOR: usize = 1024;
const TIMEOUT: &str = "The tool ran out of time. Retry with a narrower directory or filter.";

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileRange {
    path: String,
    start_line: Option<u64>,
    end_line: Option<u64>,
}

struct Batch {
    include: GlobSet,
    files: HashMap<PathBuf, FileRange>,
}

enum Query {
    Glob(GlobMatcher),
    Grep {
        pattern: Regex,
        include: Option<GlobMatcher>,
        context: usize,
    },
    Read(Batch),
}

struct Results {
    items: Vec<Value>,
    seen: Vec<(PathBuf, FileVersion)>,
    remaining: usize,
    truncated: bool,
}

impl Results {
    fn push(&mut self, cap: usize, value: Value) -> WalkState {
        // Include JSON escaping in the budget; bound the MCP text and structured response alike.
        let bytes = value.to_string().len() + 1;
        if self.truncated || self.items.len() >= cap || bytes > self.remaining {
            self.truncated = true;
            return WalkState::Quit;
        }
        self.remaining -= bytes;
        self.items.push(value);
        WalkState::Continue
    }

    fn finish(mut self, label: &str, key: &str) -> (Value, Vec<(PathBuf, FileVersion)>) {
        fn path(v: &Value) -> &str {
            v.as_str().or_else(|| v["path"].as_str()).unwrap_or("")
        }
        self.items.sort_unstable_by(|a, b| {
            path(a)
                .cmp(path(b))
                .then_with(|| a["line"].as_u64().cmp(&b["line"].as_u64()))
        });
        let summary = format!(
            "{} {label}{}",
            self.items.len(),
            if self.truncated { " (partial)" } else { "" }
        );
        (
            json!({ key: self.items, "truncated": self.truncated, "summary": summary }),
            self.seen,
        )
    }
}

fn relative(text: &str, pattern: bool) -> Result<PathBuf, String> {
    if text.is_empty() || text.len() > MAX_SELECTOR || text.contains([':', '\0']) {
        return Err("Use a project-relative path or glob of 1 to 1024 bytes.".into());
    }
    let path = PathBuf::from(text.replace('\\', "/"));
    check_rel(&path, pattern)?;
    if path.components().any(|c| match c {
        std::path::Component::Normal(name) => {
            let name = name.to_string_lossy();
            super::dimmed(&name)
        }
        _ => false,
    }) {
        return Err("Path is excluded from project search.".into());
    }
    Ok(path.components().collect())
}

fn scoped_path(root: &Path, rel: &Path) -> Result<PathBuf, String> {
    let canon = resolve_at(root, rel, true)?;
    if canon
        .strip_prefix(root)
        .unwrap()
        .components()
        .any(|c| hidden(&c.as_os_str().to_string_lossy()))
    {
        return Err("Path is excluded from project search.".into());
    }
    Ok(canon)
}

fn glob(pattern: &str, sensitive: bool) -> Result<globset::Glob, String> {
    relative(pattern, true)?;
    let pattern = pattern.replace('\\', "/");
    let pattern = pattern.trim_start_matches("./");
    let pattern = if pattern.contains('/') {
        pattern.to_owned()
    } else {
        format!("**/{pattern}")
    };
    GlobBuilder::new(&pattern)
        .literal_separator(true)
        .case_insensitive(!sensitive)
        .build()
        .map_err(|e| format!("Invalid glob: {e}"))
}

fn bounded(
    args: &Value,
    key: &str,
    default: usize,
    min: usize,
    max: usize,
) -> Result<usize, String> {
    match args.get(key) {
        None => Ok(default),
        Some(v) => v
            .as_u64()
            .filter(|&n| (min as u64..=max as u64).contains(&n))
            .map(|n| n as usize)
            .ok_or_else(|| format!("{key} must be between {min} and {max}.")),
    }
}

fn batch(root: &Path, args: &Value, ignores: &crate::agent_files::ProjectIgnores) -> Result<Batch, String> {
    let include = args["include"].as_array().map_or(&[][..], Vec::as_slice);
    let files = args["files"].as_array().map_or(&[][..], Vec::as_slice);
    if !(1..=MAX_BATCH).contains(&(include.len() + files.len())) {
        return Err("Supply 1 to 32 paths or globs in include and files combined.".into());
    }
    let mut paths = HashMap::new();
    let mut globs = GlobSetBuilder::new();
    for item in include {
        let item = item
            .as_str()
            .ok_or("Each include entry must be a path or glob string.")?;
        if item.contains(['*', '?', '[', '{']) {
            globs.add(glob(item, !cfg!(windows))?);
        } else {
            let path = scoped_path(root, &relative(item, false)?)?;
            ignores.check(&path, false)?;
            paths.insert(path, FileRange::default());
        }
    }
    for file in files {
        let range: FileRange = serde_json::from_value(file.clone()).map_err(|_| {
            "Each files entry needs a path and optional integer start_line/end_line."
        })?;
        if range.start_line == Some(0)
            || range.end_line == Some(0)
            || range
                .start_line
                .zip(range.end_line)
                .is_some_and(|(a, b)| a > b)
        {
            return Err("Line ranges must be positive and ordered.".into());
        }
        let path = scoped_path(root, &relative(&range.path, false)?)?;
        ignores.check(&path, false)?;
        paths.insert(path, range);
    }
    Ok(Batch {
        include: globs.build().map_err(|e| e.to_string())?,
        files: paths,
    })
}

fn open_plain(path: &Path) -> io::Result<File> {
    open_verified(path, File::options().read(true))
}

fn read_plain(path: &Path) -> Result<(String, Option<SystemTime>), String> {
    let file = open_plain(path).map_err(|e| e.to_string())?;
    read_handle(file)
}

fn read_handle(file: File) -> Result<(String, Option<SystemTime>), String> {
    let meta = file.metadata().map_err(|e| e.to_string())?;
    check_text_size(&meta)?;
    let timestamp = meta.modified().ok();
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    (&file)
        .take(MAX_READ + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    let timestamp =
        timestamp.filter(|t| file.metadata().and_then(|m| m.modified()).ok() == Some(*t));
    Ok((decode_text(bytes)?, timestamp))
}

pub(crate) fn ignore_rules(dir: &Path, names: &[&str]) -> Result<Option<Gitignore>, String> {
    let mut builder = GitignoreBuilder::new(dir);
    // Windows paths ignore letter case, so `*.txt` must also exclude `private.TXT`.
    builder
        .case_insensitive(cfg!(windows))
        .map_err(|e| e.to_string())?;
    let mut found = false;
    for name in names {
        let file = match open_plain(&dir.join(name)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.to_string()),
        };
        found = true;
        let (text, modified) = read_handle(file)?;
        if modified.is_none() {
            return Err("Project ignore rules changed during the read.".into());
        }
        for line in text.trim_start_matches('\u{feff}').lines() {
            builder.add_line(None, line).map_err(|e| e.to_string())?;
        }
    }
    found.then(|| builder.build().map_err(|e| e.to_string())).transpose()
}

fn preview(text: &str, at: usize) -> String {
    const LIMIT: usize = 2048;
    if text.len() <= LIMIT {
        return text.to_owned();
    }
    let start = text.floor_char_boundary(at.saturating_sub(LIMIT / 4));
    let end = text.floor_char_boundary(start + LIMIT);
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        &text[start..end],
        if end < text.len() { "…" } else { "" }
    )
}

fn find_lines(
    pattern: &Regex,
    context: usize,
    path: &str,
    text: &str,
    limit: usize,
    results: &Mutex<Results>,
    expired: impl Fn() -> bool,
) -> WalkState {
    let mut prior = VecDeque::with_capacity(context);
    let mut lines = text.lines().enumerate();
    while let Some((idx, line)) = lines.next() {
        if idx % 256 == 0 && expired() {
            return WalkState::Quit;
        }
        if let Some(m) = pattern.find(line) {
            let mut value =
                json!({ "path": path, "line": idx + 1, "text": preview(line, m.start()) });
            if context != 0 {
                value["before"] = json!(prior
                    .iter()
                    .map(|l: &&str| preview(l, 0))
                    .collect::<Vec<_>>());
                value["after"] = json!(lines
                    .clone()
                    .take(context)
                    .map(|(_, l)| preview(l, 0))
                    .collect::<Vec<_>>());
            }
            if results.lock().unwrap().push(limit, value) == WalkState::Quit {
                return WalkState::Quit;
            }
        }
        if context > 0 {
            if prior.len() == context {
                prior.pop_front();
            }
            prior.push_back(line);
        }
    }
    WalkState::Continue
}

fn walk(
    root: &Path,
    scope: &Path,
    query: &Query,
    cap: usize,
    until: Instant,
    cancelled: &Arc<AtomicBool>,
    agent_ignores: crate::agent_files::ProjectIgnores,
) -> Result<Results, String> {
    let expired = || Instant::now() >= until || cancelled.load(Ordering::Relaxed);
    let context = agent_ignores.is_context();
    let results = Mutex::new(Results {
        items: Vec::new(),
        seen: Vec::new(),
        remaining: MAX_OUTPUT - if context { 224 } else { 128 },
        truncated: false,
    });
    let exact_dirs: Option<HashSet<PathBuf>> = match query {
        Query::Read(batch) if batch.include.is_empty() => Some(
            batch
                .files
                .keys()
                .flat_map(|p| {
                    p.ancestors()
                        .skip(1)
                        .take_while(|p| p.starts_with(root))
                        .map(Path::to_owned)
                })
                .collect(),
        ),
        _ => None,
    };
    let truncated = walk_entries(
        root,
        scope,
        exact_dirs,
        until,
        cancelled,
        usize::MAX,
        agent_ignores,
        |path| {
            let Ok(relative) = path.strip_prefix(scope) else {
                return WalkState::Continue;
            };
            let range = match query {
                Query::Glob(glob) if !glob.is_match(relative) => return WalkState::Continue,
                Query::Grep {
                    include: Some(glob),
                    ..
                } if !glob.is_match(relative) => return WalkState::Continue,
                Query::Read(batch) => match batch.files.get(path) {
                    Some(range) => Some(range),
                    None if batch.include.is_match(relative) => None,
                    None => return WalkState::Continue,
                },
                _ => None,
            };
            let Ok((text, time)) = read_plain(path) else {
                return WalkState::Continue;
            };
            let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) else {
                return WalkState::Continue;
            };
            let rel = rel.replace('\\', "/");
            match query {
                Query::Glob(_) => results.lock().unwrap().push(cap, json!(rel)),
                Query::Grep {
                    pattern, context, ..
                } => find_lines(pattern, *context, &rel, &text, cap, &results, expired),
                Query::Read(_) => {
                    let start = range.and_then(|r| r.start_line);
                    let end = range.and_then(|r| r.end_line);
                    let mut results = results.lock().unwrap();
                    let version = if !context && start.is_none() && end.is_none() { FileVersion::of(time, &text) } else { None };
                    let state = results.push(cap, read_result(&rel, text, start, end));
                    if state == WalkState::Continue {
                        if let Some(version) = version {
                            results.seen.push((path.to_owned(), version));
                        }
                    }
                    state
                }
            }
        },
    )?;
    let mut results = results.into_inner().unwrap();
    results.truncated |= truncated;
    Ok(results)
}

#[expect(clippy::too_many_arguments, reason = "shared walker with caller-specific filters and limits")]
fn walk_entries(
    root: &Path,
    scope: &Path,
    exact_dirs: Option<HashSet<PathBuf>>,
    until: Instant,
    cancelled: &Arc<AtomicBool>,
    scan_limit: usize,
    agent_ignores: crate::agent_files::ProjectIgnores,
    visit: impl Fn(&Path) -> WalkState + Sync,
) -> Result<bool, String> {
    let mut rules = HashMap::new();
    let use_gitignore = !agent_ignores.is_context();
    if use_gitignore {
        if let Some(matcher) =
            ignore_rules(root, &[".gitignore"]).map_err(|_| "The project .gitignore is unsafe or unreadable.")?
        {
            rules.insert(root.to_owned(), matcher);
        }
    }
    let rules = RwLock::new(rules);
    let filter_scope = scope.to_owned();
    let filter_root = root.to_owned();
    if Instant::now() >= until || cancelled.load(Ordering::Relaxed) {
        return Err(TIMEOUT.into());
    }
    let scanned = Arc::new(AtomicUsize::new(0));
    let scan_count = Arc::clone(&scanned);
    let stop = Arc::clone(cancelled);
    WalkBuilder::new(root)
        .threads(4)
        .follow_links(false)
        .standard_filters(false)
        .filter_entry(move |entry| {
            let path = entry.path();
            if entry.depth() == 0 {
                return true;
            }
            // Let the visitor receive an entry so it can stop the parallel walker.
            if Instant::now() >= until
                || stop.load(Ordering::Relaxed)
                || (scan_limit != usize::MAX
                    && scan_count.fetch_add(1, Ordering::Relaxed) >= scan_limit)
            {
                return true;
            }
            if hidden(&entry.file_name().to_string_lossy())
                || !(path.starts_with(&filter_scope) || filter_scope.starts_with(path))
                || path.strip_prefix(&filter_root).ok().and_then(Path::to_str)
                    .is_some_and(crate::agent_files::project_owner_config)
            {
                return false;
            }
            let file_type = entry.file_type();
            let is_dir = file_type.is_some_and(|t| t.is_dir());
            if agent_ignores.check(path, is_dir).is_err() { return false; }
            if use_gitignore {
                let rules = rules.read().unwrap();
                for dir in path
                    .ancestors()
                    .skip(1)
                    .take_while(|p| p.starts_with(&filter_root))
                {
                    if let Some(matcher) = rules.get(dir) {
                        let matched = matcher.matched(path, is_dir);
                        if matched.is_ignore() {
                            return false;
                        }
                        if matched.is_whitelist() {
                            break;
                        }
                    }
                }
            }
            match file_type {
                Some(t) if t.is_file() => true,
                Some(t) if t.is_dir() => {
                    if exact_dirs.as_ref().is_some_and(|dirs| !dirs.contains(path))
                        || !entry.metadata().is_ok_and(|m| check_link(path, &m).is_ok())
                    {
                        return false;
                    }
                    if !use_gitignore { return true; }
                    match ignore_rules(path, &[".gitignore"]) {
                        Ok(Some(matcher)) => {
                            rules.write().unwrap().insert(path.to_owned(), matcher);
                            true
                        }
                        Ok(None) => true,
                        Err(_) => false,
                    }
                }
                _ => false,
            }
        })
        .build_parallel()
        .run(|| {
            Box::new(|entry| {
                if Instant::now() >= until
                    || cancelled.load(Ordering::Relaxed)
                    || scanned.load(Ordering::Relaxed) > scan_limit
                {
                    return WalkState::Quit;
                }
                let Ok(entry) = entry else {
                    return WalkState::Continue;
                };
                let path = entry.path();
                if !entry.file_type().is_some_and(|t| t.is_file()) {
                    return WalkState::Continue;
                }
                visit(path)
            })
        });
    Ok(scanned.load(Ordering::Relaxed) > scan_limit || Instant::now() >= until)
}

pub(crate) fn walk_project_files(
    root: &Path,
    scan_limit: usize,
    visit: impl Fn(&Path) -> WalkState + Sync,
) -> Result<bool, String> {
    walk_entries(
        root,
        root,
        None,
        Instant::now() + Duration::from_secs(2),
        &Arc::new(AtomicBool::new(false)),
        scan_limit,
        Default::default(),
        visit,
    )
}

pub(super) async fn run(name: &str, args: &Value) -> Result<Value, String> {
    if !well_typed(name, args) {
        return Err("Invalid tool arguments. Check the tool's input schema.".into());
    }
    let left = time_left().unwrap_or(Duration::from_secs(55));
    let deadline = Instant::now() + left;
    let until = deadline
        .checked_sub(Duration::from_millis(100))
        .ok_or(TIMEOUT)?;
    if Instant::now() >= until {
        return Err(TIMEOUT.into());
    }
    let _guard = if name == "read_many_files" {
        Some(
            tokio::time::timeout_at(until.into(), FILES.lock())
                .await
                .map_err(|_| TIMEOUT)?,
        )
    } else {
        None
    };
    let root = project_root()?;
    let agent_ignores = super::IGNORES.try_with(Clone::clone).unwrap_or_default();
    let name = name.to_owned();
    let args = args.clone();
    // spawn_blocking survives a dropped future. Signal its walker when the caller
    // stops, and keep the file lock with the caller so cancelling releases it.
    struct CancelOnDrop(Arc<AtomicBool>);
    impl Drop for CancelOnDrop {
        fn drop(&mut self) {
            self.0.store(true, Ordering::Relaxed);
        }
    }
    let cancel = CancelOnDrop(Arc::new(AtomicBool::new(false)));
    let stop = Arc::clone(&cancel.0);
    let worker = tokio::task::spawn_blocking(move || {
        let scope = match args["dir_path"].as_str() {
            Some(dir) => scoped_path(&root, &relative(dir, false)?)?,
            None => root.clone(),
        };
        if !scope.is_dir() {
            return Err("dir_path is not a project directory.".into());
        }
        agent_ignores.check(&scope, true)?;
        let sensitive = args["case_sensitive"].as_bool().unwrap_or(false);
        let pattern = || {
            args["pattern"]
                .as_str()
                .filter(|p| !p.is_empty() && p.len() <= MAX_SELECTOR)
                .ok_or("pattern must be 1 to 1024 bytes.")
        };
        let (query, cap, label, key) = match name.as_str() {
            "glob" => (
                Query::Glob(glob(pattern()?, sensitive)?.compile_matcher()),
                bounded(&args, "max_results", MAX_RESULTS, 1, MAX_RESULTS)?,
                "files",
                "files",
            ),
            "grep_search" => {
                let pattern = pattern()?;
                let escaped;
                let pattern = if args["fixed_strings"].as_bool() == Some(true) {
                    escaped = regex::escape(pattern);
                    &escaped
                } else {
                    pattern
                };
                let pattern = RegexBuilder::new(pattern)
                    .case_insensitive(!sensitive)
                    .size_limit(2 * 1024 * 1024)
                    .dfa_size_limit(1024 * 1024)
                    .build()
                    .map_err(|e| format!("Invalid regex: {e}"))?;
                let include = args["include_pattern"]
                    .as_str()
                    .map(|filter| glob(filter, !cfg!(windows)).map(|g| g.compile_matcher()))
                    .transpose()?;
                let context = bounded(&args, "context", 0, 0, 5)?;
                (
                    Query::Grep {
                        pattern,
                        include,
                        context,
                    },
                    bounded(&args, "total_max_matches", MAX_RESULTS, 1, MAX_RESULTS)?,
                    "matches",
                    "matches",
                )
            }
            _ => (
                Query::Read(batch(&root, &args, &agent_ignores)?),
                MAX_BATCH,
                "files read",
                "files",
            ),
        };
        Ok::<_, String>(walk(&root, &scope, &query, cap, until, &stop, agent_ignores)?.finish(label, key))
    });
    let (value, seen) = tokio::time::timeout_at(deadline.into(), worker)
        .await
        .map_err(|_| TIMEOUT)?
        .map_err(|e| e.to_string())??;
    if !seen.is_empty() {
        let owner = OWNER.with(String::clone);
        let mut cache = SEEN.lock().unwrap();
        for (path, version) in seen {
            remember(&mut cache, (owner.clone(), path), version);
        }
    }
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::super::call_in;
    use super::*;
    use std::fs;

    struct Scratch(PathBuf);
    impl Scratch {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("progravity-search-test-{}-{name}", std::process::id()));
            fs::create_dir_all(path.join("src")).unwrap();
            Scratch(path)
        }

        fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
            fs::write(self.0.join(path), bytes).unwrap();
        }

        async fn call(&self, name: &str, args: Value) -> Result<Value, String> {
            call_in(
                "search-test".into(),
                self.0.canonicalize().unwrap(),
                Instant::now() + Duration::from_secs(15),
                name,
                &args,
            )
            .await
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[tokio::test]
    async fn nested_ignore_negation_and_unsafe_rule_files() {
        let root = Scratch::new("ignore-rules");
        root.put(".gitignore", "\u{feff}*.txt\n");
        root.put("src/.gitignore", "!kept.txt\n");
        root.put("src/kept.txt", "kept");
        root.put("src/private.txt", "excluded");
        #[cfg(windows)]
        root.put("src/private.TXT", "also excluded");
        let result = root.call("glob", json!({"pattern":"*.txt"})).await.unwrap();
        assert_eq!(result["files"], json!(["src/kept.txt"]));
        fs::hard_link(root.0.join("src/.gitignore"), root.0.join("alias")).unwrap();
        let result = root.call("glob", json!({"pattern":"*.txt"})).await.unwrap();
        assert_eq!(result["files"], json!([]));
        fs::hard_link(root.0.join(".gitignore"), root.0.join("root-alias")).unwrap();
        assert!(root.call("glob", json!({"pattern":"*"})).await.is_err());
    }

    #[tokio::test]
    async fn search_tools_share_path_and_text_policy() {
        let root = Scratch::new("policy");
        root.put(".gitignore", "/src/ignored.txt\n/src/ignored/\n");
        fs::create_dir_all(root.0.join("src/ignored")).unwrap();
        root.put("src/ignored/nested.txt", "needle");
        root.put("src/ignored.txt", "needle");
        root.put("src/safe.txt", "needle");
        root.put("src/hardlink-target.txt", "needle");
        fs::hard_link(
            root.0.join("src/hardlink-target.txt"),
            root.0.join("alias-hard.txt"),
        )
        .unwrap();
        root.put("binary.txt", b"needle\0");
        root.put("invalid.txt", [0xff]);
        root.put("oversized.txt", vec![b'x'; MAX_READ as usize + 1]);
        root.put(".ENVrc", "needle");
        root.put("Credentials.json", "needle");
        root.put("Key.PEM", "needle");
        fs::create_dir_all(root.0.join("node_modules")).unwrap();
        root.put("node_modules/dep.txt", "needle");
        #[cfg(windows)]
        {
            let made = crate::shell::capture_process(std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(root.0.join("alias"))
                .arg(root.0.join("src")))
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(root.0.join("src"), root.0.join("alias")).unwrap();

        let glob = root
            .call("glob", json!({ "pattern": "*.txt", "dir_path": "src" }))
            .await
            .unwrap();
        assert_eq!(glob["files"], json!(["src/safe.txt"]));
        let glob = root.call("glob", json!({ "pattern": "*" })).await.unwrap();
        assert_eq!(glob["files"], json!([".gitignore", "src/safe.txt"]));
        let grep = root
            .call("grep_search", json!({ "pattern": "needle" }))
            .await
            .unwrap();
        assert_eq!(
            grep["matches"],
            json!([{ "path": "src/safe.txt", "line": 1, "text": "needle" }])
        );
        let read = root
            .call(
                "read_many_files",
                json!({ "include": ["*.txt", "src/ignored.txt"] }),
            )
            .await
            .unwrap();
        assert_eq!(
            read["files"],
            json!([{ "path": "src/safe.txt", "content": "needle" }])
        );
        for (name, args) in [
            ("glob", json!({ "pattern": "../*.txt" })),
            ("glob", json!({ "pattern": "*.txt", "dir_path": "alias" })),
            (
                "grep_search",
                json!({ "pattern": "needle", "dir_path": "../" }),
            ),
            (
                "grep_search",
                json!({ "pattern": "needle", "dir_path": "alias" }),
            ),
            ("read_many_files", json!({ "include": ["/src/safe.txt"] })),
            ("read_many_files", json!({ "include": ["alias/safe.txt"] })),
            (
                "read_many_files",
                json!({ "include": ["Credentials.json"] }),
            ),
        ] {
            assert!(
                root.call(name, args).await.is_err(),
                "{name} should reject its argument"
            );
        }
    }

    #[tokio::test]
    async fn glob_and_grep_options_are_bounded() {
        let root = Scratch::new("queries");
        root.put("src/a.RS", "Before\r\nneedle.\r\nAfter\r\nneedle.\r\n");
        root.put("src/b.rs", "NEEDLE?\n");
        root.put("c.txt", "needle.\n");
        let r = root
            .call("glob", json!({ "pattern": "*.rs", "case_sensitive": true }))
            .await
            .unwrap();
        assert_eq!(r["files"], json!(["src/b.rs"]));
        let r = root
            .call("glob", json!({ "pattern": "*.rs", "max_results": 1 }))
            .await
            .unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), 1);
        assert_eq!(r["truncated"], true);

        let r = root
            .call(
                "grep_search",
                json!({ "pattern": "^NEEDLE[?]$", "dir_path": "src", "include_pattern": "*.rs" }),
            )
            .await
            .unwrap();
        assert_eq!(
            r["matches"],
            json!([{ "path": "src/b.rs", "line": 1, "text": "NEEDLE?" }])
        );
        let r = root
            .call(
                "grep_search",
                json!({ "pattern": "NEEDLE[?]", "fixed_strings": true }),
            )
            .await
            .unwrap();
        assert_eq!(r["matches"], json!([]));
        let r = root.call("grep_search", json!({
            "pattern": "needle.", "fixed_strings": true, "dir_path": "src", "case_sensitive": true,
            "context": 1, "total_max_matches": 1,
        })).await.unwrap();
        assert_eq!(
            r["matches"],
            json!([{ "path": "src/a.RS", "line": 2, "text": "needle.", "before": ["Before"], "after": ["After"] }])
        );
        assert_eq!(r["truncated"], true);
        for args in [
            json!({"pattern":"("}),
            json!({"pattern":"(?:a{1000}){1000}"}),
            json!({"pattern":"needle","context":6}),
            json!({"pattern":"x","dir_path":false}),
        ] {
            assert!(root.call("grep_search", args).await.is_err());
        }
    }

    #[tokio::test]
    async fn batch_ranges_only_mark_full_delivered_versions_seen() {
        let root = Scratch::new("seen");
        root.put("src/a.txt", "a\r\nb\r\nc\r\n");
        root.put("src/b.txt", "full\n");
        let r = root
            .call(
                "read_many_files",
                json!({
                    "include": ["src/*.txt"],
                    "files": [{"path":"src/a.txt","start_line":2,"end_line":2}],
                }),
            )
            .await
            .unwrap();
        assert_eq!(
            r["files"],
            json!([
                {"path":"src/a.txt","start_line":2,"end_line":2,"content":"b"},
                {"path":"src/b.txt","content":"full\n"},
            ])
        );
        let write = |path| {
            root.call(
                "write_file",
                json!({ "path": path, "content": "replacement" }),
            )
        };
        assert!(write("src/a.txt").await.is_err());
        fs::File::options()
            .write(true)
            .open(root.0.join("src/b.txt"))
            .unwrap()
            .set_modified(SystemTime::now() + Duration::from_secs(5))
            .unwrap();
        assert!(write("src/b.txt").await.is_err());
        root.call("read_many_files", json!({"include":["src/b.txt"]}))
            .await
            .unwrap();
        write("src/b.txt").await.unwrap();
        assert!(root
            .call(
                "read_many_files",
                json!({"files":[{"path":"src/a.txt","start_line":3,"end_line":2}]})
            )
            .await
            .is_err());
    }

    #[tokio::test]
    async fn batch_caps_output_and_refuses_expired_calls() {
        let root = Scratch::new("limits");
        root.put("escape.txt", "\\".repeat(MAX_OUTPUT / 2 + 1));
        let r = root
            .call("read_many_files", json!({ "include": ["escape.txt"] }))
            .await
            .unwrap();
        assert_eq!(r["files"], json!([]));
        assert_eq!(r["truncated"], true);
        assert!(root
            .call(
                "write_file",
                json!({ "path": "escape.txt", "content": "replacement" })
            )
            .await
            .is_err());
        for i in 0..=MAX_BATCH {
            root.put(&format!("src/{i}.txt"), "short");
        }
        let r = root
            .call("read_many_files", json!({ "include": ["src/*.txt"] }))
            .await
            .unwrap();
        assert_eq!(r["files"].as_array().unwrap().len(), MAX_BATCH);
        assert_eq!(r["truncated"], true);

        let project = root.0.canonicalize().unwrap();
        let held = FILES.lock().await;
        let r = call_in(
            "search-test".into(),
            project,
            Instant::now() + Duration::from_millis(160),
            "read_many_files",
            &json!({ "include": ["escape.txt"] }),
        )
        .await;
        assert_eq!(r.unwrap_err(), TIMEOUT);
        drop(held);
    }
}

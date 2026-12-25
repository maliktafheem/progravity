//! Untracked files for the Git panel. The app counts their lines itself, because one `git diff` per
//! file took minutes in a new project whose dependencies are not ignored yet.
use super::FileChange;
use std::{collections::{BTreeMap, HashSet}, io::{ErrorKind, Read}, path::Path};

/// Past this many files, whole folders become one line each.
const LISTED: usize = 500;
/// Like Git itself with very large files, more text than this is not compared line by line.
const FILE_BYTES: u64 = 8 * 1024 * 1024;
const ALL_BYTES: u64 = 64 * 1024 * 1024;

/// The untracked files as Git listed them ("folder/" is a repository of its own, one entry like in
/// `git add`). Reads files, so it runs on a blocking thread.
pub(super) fn changes(root: &Path, paths: Vec<String>) -> Vec<FileChange> {
    let mut left = ALL_BYTES;
    let canonical_root = root.canonicalize().unwrap_or_else(|_| root.to_owned());
    grouped(paths, LISTED).into_iter().filter_map(|(path, files)| {
        let mut change = FileChange { path, status: '?', added: 0, removed: 0, binary: false, files };
        if files.is_some() {
            return Some(change);
        }
        if let Some(folder) = change.path.strip_suffix('/') {
            change.path = folder.to_owned();
            return Some(change);
        }
        // A blocked file or a link stays visible without being read, so Commit's confirmation shows
        // what `git add -A` would stage.
        if super::check_path(root, &change.path).is_err() {
            return Some(change);
        }
        let target = change.path.split('/').fold(canonical_root.clone(), |acc, part| acc.join(part));
        match lines(&target, &mut left) {
            Ok(Some(added)) => change.added = added,
            Ok(None) => change.binary = true,
            Err(error) if error.kind() == ErrorKind::NotFound => return None, // Gone since Git looked.
            Err(_) => {}
        }
        Some(change)
    }).collect()
}

/// The lines Git would count as added; None for a binary file or one past the limits.
fn lines(path: &Path, left: &mut u64) -> std::io::Result<Option<u64>> {
    let mut file = crate::tools::open_verified(path, std::fs::File::options().read(true))?;
    if file.metadata()?.len() > FILE_BYTES.min(*left) {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut file).take(FILE_BYTES).read_to_end(&mut bytes)?;
    *left = left.saturating_sub(bytes.len() as u64);
    // Git calls a file binary when a zero byte stands in its first 8,000 bytes.
    if bytes[..bytes.len().min(8000)].contains(&0) {
        return Ok(None);
    }
    let ends = bytes.iter().filter(|&&byte| byte == b'\n').count() as u64;
    Ok(Some(ends + u64::from(bytes.last().is_some_and(|&byte| byte != b'\n'))))
}

/// More than `most` files become folder lines ("node_modules/", with their number of files): first
/// folders that hold many entries, then smaller ones, until the list is short enough. Files in the
/// top folder and blocked files (a new `.env`, a key) always keep their own line.
fn grouped(paths: Vec<String>, most: usize) -> Vec<(String, Option<u64>)> {
    let mut entries: BTreeMap<String, Option<u64>> = paths.into_iter().map(|path| (path, None)).collect();
    for many in [50, 10, 1, 0] {
        if entries.len() <= most {
            break;
        }
        let folders: HashSet<_> = entries.keys().flat_map(|path| path.match_indices('/').map(|(end, _)| &path[..=end])).collect();
        let mut folders: Vec<String> = folders.into_iter().map(str::to_owned).collect();
        // The deepest first: a folder then counts the ones below it as one entry each.
        folders.sort_unstable_by_key(|folder| std::cmp::Reverse(folder.matches('/').count()));
        for folder in folders {
            let inside: Vec<String> = entries.range(folder.clone()..).map(|(path, _)| path)
                .take_while(|path| path.starts_with(&folder)).filter(|path| !keeps_its_line(path)).cloned().collect();
            if inside.len() <= many || inside == [folder.as_str()] {
                continue;
            }
            let files = inside.iter().map(|path| entries.remove(path).flatten().unwrap_or(1)).sum();
            entries.insert(folder, Some(files));
        }
    }
    entries.into_iter().collect()
}

fn keeps_its_line(path: &str) -> bool {
    !path.ends_with('/') && !path.split('/').any(|part| part == "node_modules") && crate::tools::check_rel(Path::new(path), false).is_err()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_files_become_folder_lines_that_count_them_all() {
        let mut paths: Vec<String> = (0..900).flat_map(|package| (0..7).map(move |file| format!("web/node_modules/p{package}/f{file}.js"))).collect();
        paths.extend((0..200).map(|file| format!("web/node_modules/big/lib/{file}.js")));
        paths.extend((0..20).map(|file| format!("web/src/{file}.ts")));
        paths.extend(["web/node_modules/p1/.npmrc", "web/config/.env", "web/config/app.json", "README.md"].map(str::to_owned));
        let all = paths.len() as u64;
        let entries = grouped(paths, 500);
        assert_eq!(entries.iter().map(|(_, files)| files.unwrap_or(1)).sum::<u64>(), all);
        assert!(entries.contains(&("web/node_modules/".into(), Some(900 * 7 + 200 + 1))), "{entries:?}");
        for own in ["web/src/3.ts", "web/config/.env", "web/config/app.json", "README.md"] {
            assert!(entries.contains(&(own.into(), None)), "{own}");
        }
        let few = vec!["a/1".to_owned(), "a/2".into()];
        assert_eq!(grouped(few, 2), [("a/1".into(), None), ("a/2".into(), None)]);
        // Many small folders and nothing larger: the list still gets short.
        let spread = (0..2_000).map(|n| format!("d{}/{n}.txt", n % 400)).collect();
        assert_eq!(grouped(spread, 500).len(), 400);
    }
}

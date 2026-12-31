//! Settings → Storage (flow feature 15): how much of the data folder each part uses, and a clean-up
//! that only removes what nothing can use any more. It never touches chats, the Google sign-in
//! profile, worktrees (they may hold uncommitted work) or undo copies that can still be restored.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde::Serialize;
use sha2::{Digest, Sha256};
use crate::store::HISTORY;
use std::{fs, path::{Path, PathBuf}};

/// The parts the page lists, in this order. `other` holds settings, the connection and anything new.
pub const PARTS: [&str; 10] = ["chats", "bin", "browser", "undo", "checks", "looks", "attachments", "worktrees", "harness", "other"];

/// A walk stops after this many entries, so a huge folder cannot hold the page up; the size is then a floor.
const MAX_ENTRIES: u64 = 400_000;

#[derive(Serialize, Debug, Default, Clone, PartialEq, Eq)]
pub struct Part {
    pub id: &'static str,
    pub bytes: u64,
    pub files: u64,
}

#[derive(Serialize, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub total: u64,
    pub folders: Vec<ManagedFolder>,
    pub parts: Vec<Part>,
    /// What "Remove leftovers" would free now (saved check results of removed projects).
    pub leftovers: u64,
    /// A walk stopped early: the sizes are at least this much.
    pub partial: bool,
}

#[derive(Serialize, Debug, PartialEq, Eq)]
pub struct ManagedFolder {
    kind: &'static str,
    project: String,
    chat: Option<String>,
    path: PathBuf,
    bytes: u64,
    changed: Option<bool>,
}

/// Which part a top-level entry of the data folder belongs to.
fn part_of(name: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    let stem = name.split('.').next().unwrap_or("");
    match name.as_str() {
        "ebwebview" => "browser",
        "recall" | HISTORY | "history.moving" => "chats",
        "bin" => "bin",
        "checkpoints" | "removed" | "restore-points" => "undo",
        "check-results" => "checks",
        "looks" => "looks",
        "attachments" => "attachments",
        "worktrees" | "copies" => "worktrees",
        "harness" => "harness",
        _ if stem == "chats" => "chats",
        _ => "other",
    }
}

/// A link or junction is never followed: it may point outside the data folder.
fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 { return true; }
    }
    meta.file_type().is_symlink()
}

/// Bytes and files under `path`, without following links; `budget` counts entries left to look at.
fn measure(path: &Path, budget: &mut u64) -> (u64, u64) {
    measure_but(path, budget, &|_| false)
}

fn measure_but(path: &Path, budget: &mut u64, skip: &dyn Fn(&Path) -> bool) -> (u64, u64) {
    let Ok(meta) = fs::symlink_metadata(path) else { return (0, 0) };
    if is_link(&meta) { return (0, 0); }
    if meta.is_file() { return (meta.len(), 1); }
    let (mut bytes, mut files) = (0, 0);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if *budget == 0 { return (bytes, files); }
            *budget -= 1;
            let Ok(meta) = entry.metadata() else { continue };
            if is_link(&meta) { continue; }
            if meta.is_dir() { stack.push(entry.path()); } else if !skip(&entry.path()) { bytes += meta.len(); files += 1; }
        }
    }
    (bytes, files)
}

/// What a chat has beside its record: recall history and pictures (with the chats' files, and what an older
/// version has of them), and a folder of its own.
pub(crate) fn chat_folders(root: &Path, chat: &str) -> [PathBuf; 5] {
    let history = root.join(HISTORY);
    [history.join("recall"), history.join("looks"), root.join("recall"), root.join("looks"), root.join("chats")].map(|part| part.join(chat))
}

/// A picture beside chats.json that is with the chats' files too is one file with two names.
fn second_name(root: &Path, path: &Path) -> bool {
    path.strip_prefix(root.join("looks")).is_ok_and(|rest| root.join(HISTORY).join("looks").join(rest).is_file())
}

pub(crate) fn size(path: &Path) -> (u64, u64) {
    measure(path, &mut MAX_ENTRIES.clone())
}

/// The size of each of a chat's folders.
pub(crate) fn chat_sizes(root: &Path, chat: &str) -> [(PathBuf, u64, u64); 5] {
    chat_folders(root, chat).map(|path| {
        let (bytes, files) = measure_but(&path, &mut MAX_ENTRIES.clone(), &|p| second_name(root, p));
        (path, bytes, files)
    })
}

/// The size of each part of the data folder at `root`. `binned`: the chats in the bin, which counts what
/// they have beside it.
pub fn report(root: &Path, projects: &[String], binned: &[String]) -> Report {
    let mut parts: Vec<Part> = PARTS.iter().map(|id| Part { id, ..Default::default() }).collect();
    let mut budget = MAX_ENTRIES;
    let history = root.join(HISTORY);
    let own = fs::symlink_metadata(&history).is_ok_and(|m| m.is_dir() && !is_link(&m));
    // The pictures in the folder of the chats' files count as pictures.
    for dir in std::iter::once(root).chain(own.then_some(history.as_path())) {
        let Ok(entries) = fs::read_dir(dir) else { continue };
        for entry in entries.flatten() {
            let (name, path) = (entry.file_name(), entry.path());
            if own && path == history { continue; }
            let id = if dir == root || name == "looks" { part_of(&name.to_string_lossy()) } else { "chats" };
            let (bytes, files) = measure_but(&path, &mut budget, &|p| second_name(root, p));
            let part = parts.iter_mut().find(|p| p.id == id).expect("every part is listed");
            part.bytes += bytes;
            part.files += files;
        }
    }
    for (path, bytes, files) in binned.iter().flat_map(|chat| chat_sizes(root, chat)) {
        let from = part_of(path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or(""));
        for part in &mut parts {
            if part.id == from { part.bytes = part.bytes.saturating_sub(bytes); part.files = part.files.saturating_sub(files); }
            if part.id == "bin" { part.bytes += bytes; part.files += files; }
        }
    }
    let leftovers = stale_check_results(root, projects).iter()
        .filter_map(|p| fs::symlink_metadata(p).ok()).map(|m| m.len()).sum();
    Report { folders: vec![], total: parts.iter().map(|p| p.bytes).sum(), parts, leftovers, partial: budget == 0 }
}

/// The file name of a project's saved check results (checks.rs `path`).
fn check_file(project: &str) -> String {
    format!("{}.json", URL_SAFE_NO_PAD.encode(Sha256::digest(project.as_bytes())))
}

/// Saved check results (and their backups) whose project is no longer in the app.
pub fn stale_check_results(root: &Path, projects: &[String]) -> Vec<PathBuf> {
    let live: Vec<String> = projects.iter().map(|p| check_file(p)).collect();
    let Ok(entries) = fs::read_dir(root.join("check-results")) else { return vec![] };
    entries.flatten().filter_map(|entry| {
        entry.metadata().ok().filter(|m| m.is_file() && !is_link(m))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // "<key>.json", its backup "<key>.json.last-good", a set-aside "<key>.json.bad-…" and a half write "<key>.tmp".
        let key = name.split('.').next()?;
        if key.is_empty() || key.len() > 64 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_') { return None; }
        (!live.iter().any(|l| l.split('.').next() == Some(key))).then(|| entry.path())
    }).collect()
}

/// Measure only the sweepable subdirectories (skips EBWebView, worktrees, harness, history/chats, bin).
fn sweepable_bytes(root: &Path) -> u64 {
    let dirs = [
        root.join("looks"),
        root.join("history").join("looks"),
        root.join("checkpoints"),
        root.join("removed"),
        root.join("recall"),
        root.join("history").join("recall"),
        root.join("check-results"),
        root.join("startup-ui"),
    ];
    let mut budget = MAX_ENTRIES;
    dirs.iter()
        .map(|d| measure_but(d, &mut budget, &|p| second_name(root, p)).0)
        .sum()
}

/// Removes what nothing can use: previews, checkpoints and recall notes of chats that are gone for good,
/// undo copies past their 30 days (the same sweeps as at start), stale startup-ui, and check results of removed projects.
fn clean(root: &Path, projects: &[String]) -> u64 {
    let before = sweepable_bytes(root);
    crate::vision::preview::sweep();
    crate::tools::checkpoints::sweep();
    crate::tools::checkpoints::removed::startup_sweep();
    crate::chat::recall::sweep();
    let _ = fs::remove_dir_all(root.join("startup-ui"));
    for path in stale_check_results(root, projects) {
        if let Err(e) = fs::remove_file(&path) { crate::log::add(format!("storage: could not remove old check results ({e})")); }
    }
    before.saturating_sub(sweepable_bytes(root))
}

fn project_ids() -> Vec<String> {
    crate::store::projects().into_iter().map(|p| p.id).collect()
}

#[tauri::command]
pub async fn storage_report(webview: tauri::Webview) -> Result<Report, String> {
    crate::attach::main_only(&webview)?;
    let root = crate::store::data_dir()?;
    let mut report = tauri::async_runtime::spawn_blocking(move || {
        let mut report = report(&root, &project_ids(), &crate::chat::bin::ids());
        let chats = crate::store::inspect_chats(|rows, _| rows.iter().filter_map(|r| {
            Some((PathBuf::from(&r.worktree.as_ref()?.root), r.id.clone()))
        }).collect::<std::collections::HashMap<_,_>>());
        for kind in ["copies","worktrees"] {
            let dir = root.join(kind);
            if !dir.symlink_metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) { continue; }
            for project in fs::read_dir(dir).into_iter().flatten().flatten() {
                if !project.metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) { continue; }
                for entry in fs::read_dir(project.path()).into_iter().flatten().flatten() {
                    if !entry.metadata().is_ok_and(|m| m.is_dir() && !is_link(&m)) { continue; }
                    let Ok(path) = entry.path().canonicalize() else { continue };
                    report.folders.push(ManagedFolder { kind, project: project.file_name().to_string_lossy().into_owned(),
                        chat: chats.get(&path).cloned(), bytes: size(&path).0, path: crate::browse::display_path(&path).into(), changed: None });
                }
            }
        }
        report
    }).await.map_err(|e| e.to_string())?;
    for folder in &mut report.folders {
        folder.changed = crate::git::managed_changes(&folder.path, folder.kind == "copies").await.ok();
    }
    Ok(report)
}

/// "Remove leftovers": bytes freed.
#[tauri::command]
pub async fn storage_clean(webview: tauri::Webview) -> Result<u64, String> {
    crate::attach::main_only(&webview)?;
    let root = crate::store::data_dir()?;
    tauri::async_runtime::spawn_blocking(move || clean(&root, &project_ids())).await.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, bytes: usize) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, vec![b'x'; bytes]).unwrap();
    }

    #[test]
    fn each_part_is_measured_and_links_are_not_followed() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path();
        write(&root.join("chats.json"), 100);
        write(&root.join("chats.json.bak"), 90);
        write(&root.join("recall/c1/notes.json"), 10);
        write(&root.join("EBWebView/Default/Cache/a"), 1000);
        write(&root.join("checkpoints/c1-r1.json"), 7);
        write(&root.join("removed/c1/x/data"), 3);
        write(&root.join("looks/c1/p.jpg"), 50);
        write(&root.join("settings.json"), 5);
        write(&root.join("history/chats/c1.json"), 60);
        write(&root.join("history/index.json"), 6);
        write(&root.join("history/recall/c1/0.json"), 4);
        write(&root.join("history/looks/c1/new.jpg"), 8);
        // A picture that both versions have is one file with two names.
        fs::hard_link(root.join("looks/c1/p.jpg"), root.join("history/looks/c1/p.jpg")).unwrap();
        write(&root.join("worktrees/p/c/file.rs"), 15);
        write(&root.join("copies/p/c/file.rs"), 5);
        let outside = crate::test_dir::test_dir();
        write(&outside.path().join("big"), 10_000);
        #[cfg(unix)]
        std::os::unix::fs::symlink(outside.path(), root.join("harness")).unwrap();
        let r = report(root, &[], &[]);
        let size = |id| r.parts.iter().find(|p| p.id == id).unwrap().bytes;
        assert_eq!(r.parts.iter().map(|p| p.id).collect::<Vec<_>>(), PARTS);
        assert_eq!(size("chats"), 270);
        assert_eq!(size("browser"), 1000);
        assert_eq!(size("undo"), 10);
        assert_eq!(size("looks"), 58);
        assert_eq!(size("worktrees"), 20);
        assert_eq!(size("other"), 5);
        assert_eq!(size("harness"), 0);
        assert_eq!(r.total, 1363);
        assert_eq!(r.parts.iter().find(|p| p.id == "chats").unwrap().files, 6);
        let binned = report(root, &[], &["c1".into()]);
        let size = |id| binned.parts.iter().find(|p| p.id == id).unwrap().bytes;
        assert_eq!((size("bin"), size("looks"), size("chats"), binned.total), (72, 0, 256, 1363));
        assert!(!r.partial);
        assert_eq!(report(&root.join("missing"), &[], &[]).total, 0);
    }

    #[test]
    fn only_check_results_of_removed_projects_are_leftovers() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path();
        let live = check_file("p1");
        let gone = check_file("p2");
        write(&root.join("check-results").join(&live), 40);
        write(&root.join("check-results").join(format!("{live}.last-good")), 40);
        write(&root.join("check-results").join(&gone), 30);
        write(&root.join("check-results").join(format!("{gone}.last-good")), 30);
        write(&root.join("check-results/not a key!.json"), 9);
        write(&root.join("chats.json"), 1);
        let mut stale = stale_check_results(root, &["p1".into()]);
        stale.sort();
        assert_eq!(stale, vec![root.join("check-results").join(&gone), root.join("check-results").join(format!("{gone}.last-good"))]);
        assert_eq!(report(root, &["p1".into()], &[]).leftovers, 60);
        // With no projects left, every saved result is a leftover; nothing else ever is.
        assert_eq!(stale_check_results(root, &[]).len(), 4);
        assert!(stale_check_results(&root.join("missing"), &[]).is_empty());
    }
}

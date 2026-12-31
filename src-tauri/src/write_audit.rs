//! Where the app writes and the one rule for it: all app data lives
//! in `%USERPROFILE%\.progravity`, so uninstalling leaves nothing behind.
//!
//! This test reads the Rust sources and counts, per file, the calls that create or change
//! files, folders, registry keys or WebView2 profiles. Test code is left out. Each count is
//! listed in `SITES` with where those writes go, as reviewed. A new write call, or
//! one that moved, fails the test until someone checks where it writes and updates `SITES`
//! and the notes on the data folder. Installation stages files in the install folder.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Calls that create or change something on disk or in the registry.
const WRITES: &[&str] = &[
    "fs::write(",
    "File::create",
    "fs::create_dir(",
    "fs::create_dir_all(",
    "OpenOptions::new()",
    ".write(true)",
    ".create_new(true)",
    "File::options()",
    "write_atomic(",
    "write_atomic_with(",
    "fs::rename(",
    "fs::copy(",
    "fs::hard_link(",
    "fs::symlink(",
    "fs::symlink_file(",
    "fs::symlink_dir(",
    "CreateFileW(",
    "CreateDirectoryW(",
    "MoveFileExW(",
    "ReplaceFileW(",
    "CopyFileW(",
    "CopyFileExW(",
    "RegCreateKeyExW(",
    "RegSetValueExW(",
    ".data_directory(",
    "override_temp_dir(",
];

/// Opened to read only.
const READS: &str = "File::options().read(true)";

/// Per source file: how many write calls it has (a file opened with options counts too, unless the line says it only reads) and where they go. Roots:
/// - data: under `store::data_dir()` (`%USERPROFILE%\.progravity`), removed by the uninstaller
///   when the user ticks "Delete the application data".
/// - project: inside a project folder the user chose (Gemini's edits, Undo, Git's exclude file).
/// - HKCU: per-user registry keys the uninstaller hook removes.
/// - user-chosen: a folder the user names in the picker, where the user picks (not app data).
const SITES: &[(&str, usize, &str)] = &[
    ("agent_files.rs", 7, "data (global AGENTS.md, skills) or project (agent files, .git/info/exclude)"),
    ("api.rs", 1, "data: Settings › Open data folder creates it if missing"),
    ("ask.rs", 1, "data: the message box's WebView2 profile, the same as the tray window's"),
    ("attach.rs", 9, "data: attachments/ (root set from data_dir in main.rs)"),
    ("browse.rs", 1, "user-chosen: the folder picker's New folder, a name the user typed in a folder the user picked"),
    ("bridge_windows.rs", 3, "data: bridge.token for progravity-cli (written by the app, read by the CLI)"),
    ("bin/progravity-cli/runner.rs", 1, "data: ownership lock for a background job"),
    ("shell/runners.rs", 4, "data: command runner directory, instance lock and per-job folders"),
    ("chat/bin.rs", 3, "data: bin/, the chats deleted in the last 30 days"),
    ("chat/journal.rs", 1, "data: open-tasks.json, what goes on after a crash"),
    ("chat/recall.rs", 4, "data: history/recall/ (recall/ while the chats are in chats.json)"),
    ("crash.rs", 2, "data: last-crash.txt breadcrumb written on panic or unhandled exception"),
    ("gemini.rs", 1, "data: the Gemini page's WebView2 profile"),
    ("portable.rs", 1, "user-chosen: the export, in the folder the user picked"),
    ("gemini/hollow.rs", 3, "data: hollow.log and the hollow host's WebView2 profile"),
    ("git/restore.rs", 3, "data: private snapshots in restore-points/"),
    ("git/copies.rs", 8, "data: copies/, a subagent's or concurrent chat's copy of a project; user-chosen: a temporary index and folder in the project's own .git while a copy is made or read, deleted at once"),
    ("git/run_snapshot.rs", 1, "data: harness run checkout"),
    ("git/worktrees.rs", 1, "data: worktrees/"),
    ("harness.rs", 3, "data: harness/ (run folders, and Progravity's prompt as a run's base harness)"),
    ("harness/jobs.rs", 9, "data: harness/ runs and sessions"),
    ("harness/owner.rs", 2, "project: an adopted Harness² edit; data: harness/_progravity/proposals/ for an adopted edit of Progravity's own prompt"),
    ("main.rs", 7, "data: the data folder, its marker, the legacy-folder move into it, the main and startup WebView2 profiles"),
    ("mcp_client.rs", 1, "temp: isolated empty working directory for projectless MCP servers so they never spawn in .progravity"),
    ("notifications.rs", 3, "data: notification-icon.png; HKCU: Software\\Classes\\progravity-chat and AppUserModelId"),
    ("server/dpapi.rs", 1, "data: .unix-key, per-install random key for non-Windows connection encryption"),
    ("store.rs", 5, "data: running steps under history/chats/ and chats/<id>, the folder of a chat without a project, its fork and one that comes back"),
    ("store/files.rs", 9, "data: newer-version backups in history/, a file per chat with its last good copy, the projects and the index; damaged ones set aside there"),
    ("store/moving.rs", 7, "data: history.moving/, which becomes history/; history/moved.json; history/recall/ and history/looks/ of the chats that came from chats.json; chats/<id> of a chat that is here twice after an older version"),
    ("store/persist.rs", 19, "data: chats.json (when the chats have no files of their own), settings and the other store files (write_atomic and its backup staging helpers)"),
    ("store/types.rs", 1, "data: store metadata helper"),
    ("tools.rs", 16, "project: write_file, edit_file, edit_many_files, move_file and their staging folder beside the file; copy_new_into, a moved chat's files (never a replacement)"),
    ("tools/changes.rs", 1, "project: verified-handle rollback when a multi-file edit fails"),
    ("tools/checkpoints.rs", 2, "data: checkpoints/; project: Undo restores a file via tools::make_parents"),
    ("tools/checkpoints/removed.rs", 6, "data: checkpoints/removed/; project: Put back via tools::make_parents"),
    ("tools/incoming.rs", 4, "project: the files a subagent or concurrent chat changed in its own copy, case-only renames, and verified-handle rollback"),
    ("tray.rs", 1, "data: the tray window's WebView2 profile"),
    ("update.rs", 2, "data: update-cache/ (the installer download, and the temp folder pointed there)"),
    ("vision/preview.rs", 4, "data: history/looks/ (looks/ while the chats are in chats.json)"),
];

fn source_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("src")
}

/// Files that only exist in test builds (`#[cfg(test)] mod name;` in their parent).
fn test_only_files(root: &Path, file: &Path, text: &str, out: &mut Vec<PathBuf>) {
    let dir = match file.file_name().and_then(|n| n.to_str()) {
        Some("main.rs" | "mod.rs") => file.parent().unwrap().to_path_buf(),
        _ => file.with_extension(""),
    };
    let mut gated = false;
    for line in text.lines().map(str::trim) {
        if is_test_gate(line) {
            gated = true;
        } else if gated && line.starts_with("#[") {
        } else {
            if gated {
                if let Some(name) = line.strip_prefix("mod ").or_else(|| line.strip_prefix("pub(crate) mod "))
                    .and_then(|rest| rest.strip_suffix(';'))
                {
                    out.push(dir.join(format!("{name}.rs")).strip_prefix(root).unwrap().to_path_buf());
                }
            }
            gated = false;
        }
    }
}

fn is_test_gate(line: &str) -> bool {
    line == "#[cfg(test)]" || line.starts_with("#[cfg(all(test") || line == "#[test]" || line.starts_with("#[tokio::test")
}

/// The source without test items: an item after a test gate is skipped to its closing brace.
fn without_tests(text: &str) -> String {
    let mut out = String::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if !is_test_gate(line.trim()) {
            out.push_str(line);
            out.push('\n');
            continue;
        }
        let mut depth = 0i64;
        let mut opened = false;
        for line in lines.by_ref() {
            let code = line.split("//").next().unwrap_or_default();
            depth += code.matches('{').count() as i64 - code.matches('}').count() as i64;
            opened |= code.contains('{');
            if (opened && depth <= 0) || (!opened && code.trim_end().ends_with(';')) { break; }
        }
    }
    out
}

fn count_writes(text: &str) -> usize {
    without_tests(text).lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        // The shared helper's own definition is not a call.
        .map(|code| code.replace("fn write_atomic", "fn _"))
        .map(|code| if code.contains(".write(true)") { code } else { code.replace(READS, "") })
        .map(|code| WRITES.iter().map(|w| code.matches(w).count()).sum::<usize>())
        .sum()
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() { rust_files(&path, out) } else if path.extension().is_some_and(|e| e == "rs") { out.push(path) }
    }
}

fn found() -> BTreeMap<String, usize> {
    let root = source_root();
    let mut files = vec![];
    rust_files(&root, &mut files);
    let texts: Vec<(PathBuf, String)> = files.into_iter().map(|f| { let t = std::fs::read_to_string(&f).unwrap(); (f, t) }).collect();
    let mut test_only = vec![PathBuf::from("write_audit.rs")];
    for (file, text) in &texts { test_only_files(&root, file, text, &mut test_only); }
    texts.iter()
        .map(|(file, text)| (file.strip_prefix(&root).unwrap().to_path_buf(), text))
        // With the modules inside them.
        .filter(|(rel, _)| !test_only.iter().any(|test| rel == test || rel.starts_with(test.with_extension(""))))
        .map(|(rel, text)| (rel.to_string_lossy().replace('\\', "/"), count_writes(text)))
        .filter(|(_, n)| *n > 0)
        .collect()
}

/// What differs between the write calls found and the reviewed list.
fn problems(found: &BTreeMap<String, usize>, listed: &BTreeMap<String, usize>) -> Vec<String> {
    let mut problems = vec![];
    for (file, n) in found {
        match listed.get(file) {
            None => problems.push(format!("{file}: {n} write call(s), not reviewed")),
            Some(m) if m != n => problems.push(format!("{file}: {n} write call(s), {m} reviewed")),
            _ => {}
        }
    }
    for (file, m) in listed {
        if !found.contains_key(file) { problems.push(format!("{file}: listed with {m}, now none")); }
    }
    problems
}

#[test]
fn every_write_site_is_reviewed() {
    let listed: BTreeMap<String, usize> = SITES.iter().map(|(f, n, _)| (f.to_string(), *n)).collect();
    let problems = problems(&found(), &listed);
    assert!(problems.is_empty(), "Check where these writes go (they must stay under the data folder, \
        a project the user chose, or a key the uninstaller removes), then update SITES in \
        write_audit.rs and the notes on the data folder:\n{}", problems.join("\n"));
}

#[test]
fn a_new_or_moved_write_fails_the_review() {
    let map = |items: &[(&str, usize)]| items.iter().map(|(f, n)| (f.to_string(), *n)).collect::<BTreeMap<_, _>>();
    let listed = map(&[("store.rs", 2), ("tray.rs", 1)]);
    assert!(problems(&map(&[("store.rs", 2), ("tray.rs", 1)]), &listed).is_empty());
    assert_eq!(problems(&map(&[("store.rs", 2), ("tray.rs", 1), ("new.rs", 1)]), &listed), ["new.rs: 1 write call(s), not reviewed"]);
    assert_eq!(problems(&map(&[("store.rs", 3), ("tray.rs", 1)]), &listed), ["store.rs: 3 write call(s), 2 reviewed"]);
    assert_eq!(problems(&map(&[("store.rs", 2)]), &listed), ["tray.rs: listed with 1, now none"]);
}

#[test]
fn every_webview_profile_is_in_the_data_folder() {
    // A WebView2 window built without a data directory would get a profile in
    // %LOCALAPPDATA%\com.progravity.app\EBWebView, outside the data folder.
    for (file, text) in [("gemini.rs", include_str!("gemini.rs")), ("gemini/hollow.rs", include_str!("gemini/hollow.rs")),
        ("tray.rs", include_str!("tray.rs")), ("ask.rs", include_str!("ask.rs")), ("main.rs", include_str!("main.rs"))]
    {
        let code = without_tests(text);
        for (at, _) in code.match_indices(".data_directory(") {
            let arg = &code[at..code[at..].find(')').map_or(code.len(), |e| at + e + 2)];
            let ok = arg.contains("data_dir()") || arg.contains("(data)") || arg.contains("(profile)");
            assert!(ok, "{file}: a WebView2 profile outside the data folder: {arg}");
        }
        let builders = code.matches("WebviewWindowBuilder::new(").count() + code.matches("WebviewWindowBuilder::from_config(").count();
        let profiles = code.matches(".data_directory(").count();
        assert!(profiles >= builders, "{file}: {builders} window builder(s) but {profiles} data director(y/ies)");
    }
    let main = without_tests(include_str!("main.rs"));
    assert!(main.contains("let data = store::data_dir()?") && main.contains("data.join(\"startup-ui\")"),
        "main.rs builds its profiles from the data folder");
}

#[test]
fn the_uninstaller_hooks_only_remove() {
    let hooks = include_str!("../installer-hooks.nsh");
    let (install, hooks) = hooks.split_once("!macro NSIS_HOOK_PREUNINSTALL").unwrap();
    assert!(install.contains("GetTempFileName $Stage \"$INSTDIR\""));
    assert!(install.lines().all(|l| !l.contains("$PROFILE") && !l.contains("$APPDATA") && !l.contains("$LOCALAPPDATA")));
    for write in ["WriteReg", "CreateDirectory", "SetOutPath", "CopyFiles", "File ", "Exec", "CreateShortCut", "FileOpen"] {
        assert!(!hooks.lines().any(|l| l.trim_start().starts_with(write)), "installer-hooks.nsh adds something: {write}");
    }
    for removed in ["$PROFILE\\.progravity", "$APPDATA\\${BUNDLEID}", "$LOCALAPPDATA\\${BUNDLEID}",
        "Software\\Classes\\progravity-chat", "Software\\Classes\\AppUserModelId\\${BUNDLEID}",
        "Software\\Microsoft\\Windows\\CurrentVersion\\Notifications\\Settings\\${BUNDLEID}"]
    {
        assert!(hooks.contains(removed), "the uninstaller no longer removes {removed}");
    }
    // The notification identity also goes with the data when its icon is in the data folder, even
    // if another copy owns the chat link.
    let data = hooks.split("${If} $DeleteProgravityData = 1").nth(1).expect("the data branch");
    assert!(data.contains("\"IconUri\"") && data.contains("$PROFILE\\.progravity\\notification-icon.png"),
        "the data branch checks the identity's icon");
    assert!(data.contains("Notifications\\Settings\\${BUNDLEID}"), "toast settings go only with the data");
    assert!(!data.contains("DeleteRegKey HKCU \"Software\\Classes\\progravity-chat\""),
        "the chat link stays with the copy that owns it");
}

#[test]
fn test_code_is_left_out_of_the_count() {
    let text = "fn a() { fs::write(x, y); }\n#[cfg(test)]\nmod tests {\n    fn b() { fs::write(x, y); }\n}\n#[cfg(test)]\nfn c() {\n    fs::create_dir(x);\n}\nfn d() { fs::create_dir_all(x); }\n";
    assert_eq!(count_writes(text), 2);
    assert_eq!(count_writes("// fs::write(x)\nlet a = 1;"), 0);
}


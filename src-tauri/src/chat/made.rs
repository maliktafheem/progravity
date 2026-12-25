//! The documents that a reply left in the project without a step that names them: a report a script
//! wrote, a spreadsheet, a chart. When the reply ends, the app looks for documents, pictures and media
//! that are new or changed since it began, or since a background command began whose result it heard.
//! A file that the user saved meanwhile counts too, so the window says when, not who.
use super::*;
use std::{collections::BTreeSet, path::Path, time::{Duration, UNIX_EPOCH}};

const KINDS: [&str; 32] = ["pdf", "doc", "docx", "odt", "rtf", "xls", "xlsx", "xlsm", "ods", "csv", "tsv", "ppt", "pptx", "odp", "epub",
    "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "tif", "tiff", "mp4", "webm", "mov", "mp3", "wav", "html", "htm", "md"];
/// More at once are not documents for the user: an unpacked archive, a switched branch, a build.
const MOST: usize = 24;
const SCAN: usize = 50_000;
/// The steps that can leave files nobody named.
const MAKERS: [&str; 5] = ["exec_command", "write_stdin", "run_action", "mcp_call", "start_agent"];

fn find(root: &Path, since: u64, named: &BTreeSet<String>) -> Vec<String> {
    let since = UNIX_EPOCH + Duration::from_millis(since);
    let found = Mutex::new(BTreeSet::new());
    let walked = tools::search::walk_project_files(root, SCAN, |path| {
        if !path.extension().is_some_and(|e| KINDS.contains(&e.to_string_lossy().to_lowercase().as_str())) { return ignore::WalkState::Continue; }
        // A copied file keeps the time of its last change, but its own creation is new.
        let new = tools::entry_metadata(path).is_ok_and(|m| m.is_file() && m.len() > 0
            && [m.modified(), m.created()].into_iter().flatten().any(|at| at >= since));
        if new {
            if let Some(rel) = path.strip_prefix(root).ok().and_then(Path::to_str) {
                let rel = rel.replace('\\', "/");
                // Office keeps a hidden "~$Report.docx" beside an open file.
                if !named.contains(&rel.to_lowercase()) && !rel.rsplit('/').next().unwrap_or("").starts_with("~$") { found.lock().unwrap().insert(rel); }
            }
        }
        ignore::WalkState::Continue
    });
    if let Err(e) = walked { log::add(format!("made: {e}")); }
    let found = found.into_inner().unwrap();
    if found.len() > MOST { vec![] } else { found.into_iter().collect() }
}

/// Look, in the background, once reply `reply` of `chat` has ended. `heard` is when the oldest background
/// command began whose result went to Gemini with the message.
pub(super) fn look(app: &AppHandle, chat: &str, reply: &str, heard: Option<u64>) {
    let read = store::read_chat(chat, |c| {
        let m = c.messages.iter().find(|m| m.id == reply)?;
        let made = heard.is_some() || m.tools.iter().any(|t| t["name"].as_str().is_some_and(|name| MAKERS.contains(&name)));
        let named: BTreeSet<String> = m.tools.iter().flat_map(|t| [&t["args"]["path"], &t["saved"]].into_iter().filter_map(|p| p.as_str()).map(Into::into)
                .chain(tools::changes::edited(t).into_iter().map(|f| f.path)))
            .map(|p| p.replace('\\', "/").trim_start_matches("./").to_lowercase()).collect();
        Some((c.project.clone(), m.time.filter(|_| made)?, named))
    });
    let Some((project, began, named)) = read.flatten() else { return };
    let (app, chat, reply) = (app.clone(), chat.to_owned(), reply.to_owned());
    tauri::async_runtime::spawn_blocking(move || {
        let Ok(root) = crate::files::workspace_root(&project, Some(&chat)) else { return };
        let files = find(&root, heard.map_or(began, |at| at.min(began)), &named);
        if files.is_empty() { return; }
        // The chat may be gone, or the reply taken back.
        if store::update_chat(&chat, |c| { c.reply(&reply)?.made = files.clone(); Ok(()) }).is_ok() {
            let _ = app.emit_to("main", "chat-made", json!({ "chat": chat, "reply": reply, "files": files }));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_new_and_changed_documents_that_no_step_named() {
        let dir = crate::test_dir::test_dir();
        // As the app names a folder, also where Windows gives a short name.
        let root = &dir.path().canonicalize().unwrap();
        let put = |name: &str, text: &str| { let p = root.join(name); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(p, text).unwrap(); };
        put("before.pdf", "old");
        std::fs::File::options().write(true).open(root.join("before.pdf")).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(5)).unwrap();
        for name in ["out/Report.xlsx", "chart.PNG", "script.py", "~$Report.docx", "notes.md", "empty.csv"] { put(name, if name == "empty.csv" { "" } else { "x" }); }
        let named = BTreeSet::from(["notes.md".to_owned()]);
        let now = store::now();
        assert_eq!(find(root, now - 60_000, &named).into_iter().filter(|f| f != "before.pdf").collect::<Vec<_>>(), ["chart.PNG", "out/Report.xlsx"]);
        assert!(find(root, now + 60_000, &named).is_empty());
        for i in 0..=MOST { put(&format!("icons/{i}.svg"), "x"); }
        assert!(find(root, now - 60_000, &named).is_empty(), "a build is not a document");
    }
}

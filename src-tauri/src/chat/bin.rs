//! The bin: chats the user deleted, for 30 days.
//!
//! A deleted chat leaves the history for `bin/<chat id>.jsonl`: one line about it, then the chat with its
//! subagents' chats. Its recall history, previews, Undo copies and own folder stay where they are, and the
//! clean-ups leave them alone while the bin holds the chat ([`store::chat_kept`]). So nothing can be half
//! moved, and one file decides on which side a chat is: its own file in the history (store/files.rs).
//!
//! - It goes: the bin's file is written, then the chat's own file is removed, then those of its subagents'
//!   chats. A crash before the second step leaves the chat, and the next start drops the bin's file. A crash
//!   after it leaves files of subagents' chats, which the bin has too: the next start removes them ([`load`]).
//! - It comes back: its subagents' chats are written, then the chat's own file, then the bin's file goes. A
//!   crash ends the same two ways.
use crate::{agents, store::{self, Chat, Project}};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io::{self, BufRead, Read}, path::{Path, PathBuf}, sync::Mutex};

/// How long a chat stays in the bin.
pub(crate) const KEEP_MS: u64 = 30 * 24 * 60 * 60 * 1000;
const DIR: &str = "bin";
/// The longest first line: a chat with every subagent chat the history can hold is far below it.
const HEAD_LIMIT: u64 = 1 << 20;

/// What the first line of a bin file says: enough to list, sweep and measure without the chats.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Entry {
    pub id: String,
    pub title: String,
    pub deleted_at: u64,
    pub project: Home,
    /// This chat and its subagents' chats.
    pub chats: Vec<String>,
    pub messages: usize,
    /// It worked in a Git worktree, which went with it.
    #[serde(default)]
    pub worktree: bool,
    /// A subagent's chat on its own: the chat that started it.
    #[serde(default)]
    pub parent: Option<String>,
}

/// The project of a chat in the bin, to add it again if it was removed too. Permission rules and
/// approvals are not kept: a removed project loses them for good.
#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Home {
    pub id: String,
    pub name: String,
    pub path: String,
    pub instructions: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_folders: Vec<store::ContextFolder>,
}

impl From<&Project> for Home {
    fn from(p: &Project) -> Self {
        Self { id: p.id.clone(), name: p.name.clone(), path: p.path.clone(), instructions: p.instructions_enabled,
            context_folders: p.context_folders.clone() }
    }
}

/// The second line of a bin file.
#[derive(Serialize, Deserialize)]
struct Content {
    /// The chat itself, then its subagents' chats.
    chats: Vec<Chat>,
    #[serde(default)]
    jobs: agents::Kept,
}

#[derive(Default)]
struct Bin {
    entries: Vec<Entry>,
    /// Chats whose bin file could not be read at the start: what they left on disk is not cleaned up.
    unread: Vec<String>,
    /// The bin's folder could not be read at the start.
    closed: bool,
}

/// Locked after the store, never before.
static BIN: Mutex<Bin> = Mutex::new(Bin { entries: Vec::new(), unread: Vec::new(), closed: false });

fn file(root: &Path, id: &str) -> PathBuf {
    root.join(DIR).join(format!("{id}.jsonl"))
}

/// A chat that is being removed for good: its bin file under another name, until the rest is gone too.
fn leaving(root: &Path, id: &str) -> PathBuf {
    root.join(DIR).join(format!("{id}.gone"))
}

/// Whether the bin holds this chat, or its parent's with it.
pub(crate) fn holds(id: &str) -> bool {
    let bin = BIN.lock().unwrap();
    bin.entries.iter().any(|e| e.chats.iter().any(|c| c == id)) || bin.unread.iter().any(|c| c == id)
}

/// Whether the bin may hold more than it can say: a file of it that cannot be read may have subagents' chats too.
pub(crate) fn unsure() -> bool {
    let bin = BIN.lock().unwrap();
    bin.closed || !bin.unread.is_empty()
}

/// Every chat in the bin, subagents' chats included.
pub(crate) fn ids() -> Vec<String> {
    let bin = BIN.lock().unwrap();
    bin.entries.iter().flat_map(|e| e.chats.iter().cloned()).chain(bin.unread.iter().cloned()).collect()
}

/// Put chats in the bin, each with its subagents' chats, before the store is without them. All
/// or none: when one file cannot be written, those before it are taken back. `home` gives a chat's project.
pub(crate) fn put(root: &Path, chats: &[&Chat], jobs: &[(String, agents::Kept)],
                  home: impl Fn(&str) -> Option<Home>) -> Result<(), String> {
    let now = store::now();
    let top = |c: &&&Chat| c.parent.as_ref().is_none_or(|p| !chats.iter().any(|o| o.id == *p));
    let mut entries: Vec<Entry> = vec![];
    for chat in chats.iter().filter(top) {
        let mut own: Vec<Chat> = std::iter::once(*chat).chain(chats.iter().copied().filter(|c| c.parent.as_deref() == Some(&chat.id)))
            .cloned().collect();
        let entry = Entry {
            id: chat.id.clone(), title: chat.title.clone(), deleted_at: now,
            project: home(&chat.project).ok_or("The chat's project is missing.")?,
            chats: own.iter().map(|c| c.id.clone()).collect(),
            messages: own[0].messages.len() + own[0].recall_archived as usize,
            worktree: chat.worktree.is_some(), parent: chat.parent.clone(),
        };
        // What the user deletes is deleted in Gemini at once (notebooks.rs), so the chat forgets it.
        own.iter_mut().for_each(|c| { c.leave_gemini(store::Detached::Bin); c.input.clear_queue(); c.background.clear(); });
        if entry.worktree { own[0].moved_to(&chat.project); }
        let content = Content { chats: own, jobs: jobs.iter().find(|(id, _)| *id == chat.id).map(|(_, jobs)| jobs.clone()).unwrap_or_default() };
        let written = check(root).and_then(|()| write(root, &entry, &content));
        if let Err(e) = written {
            crate::log::add(format!("bin: a chat could not be put there ({e})"));
            for entry in &entries { let _ = fs::remove_file(file(root, &entry.id)); }
            let title = short(&chat.title);
            return Err(format!("\"{title}\" could not be moved to the bin, so nothing was deleted. Check free space and access to Progravity's data folder, then try again."));
        }
        entries.push(entry);
    }
    let mut bin = BIN.lock().unwrap();
    bin.entries.retain(|e| !entries.iter().any(|n| n.id == e.id));
    bin.entries.extend(entries);
    Ok(())
}

pub(crate) fn short(title: &str) -> String {
    let mut text: String = title.chars().take(60).collect();
    if text.len() < title.len() { text.push('…'); }
    if text.is_empty() { "Untitled chat".into() } else { text }
}

fn check(root: &Path) -> io::Result<()> {
    let dir = root.join(DIR);
    fs::create_dir_all(&dir)?;
    crate::tools::check_link(&dir, &dir.symlink_metadata()?)
}

fn write(root: &Path, entry: &Entry, content: &Content) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(entry)?;
    bytes.push(b'\n');
    serde_json::to_writer(&mut bytes, content)?;
    store::write_atomic(&file(root, &entry.id), &bytes)
}

/// The store has these chats (again): a deletion that could not be saved, or chats that came back.
pub(crate) fn forget(root: &Path, chats: &[&str]) {
    let mut bin = BIN.lock().unwrap();
    bin.entries.retain(|e| {
        if !chats.contains(&e.id.as_str()) { return true; }
        if let Err(e) = store::while_held(|| fs::remove_file(file(root, &e.id))) {
            // The next start finds the chat in the store and removes the file then.
            if e.kind() != io::ErrorKind::NotFound { crate::log::add(format!("bin: a file stays until the next start ({e})")); }
        }
        false
    });
}

fn head(path: &Path) -> io::Result<Entry> {
    let mut line = String::new();
    io::BufReader::new(store::open_json(path)?.take(HEAD_LIMIT)).read_line(&mut line)?;
    let entry: Entry = serde_json::from_str(&line)?;
    // The id names files and folders, so it must be one the app made, and this file's.
    let named = path.file_stem().and_then(|n| n.to_str()) == Some(&entry.id);
    if !named || !entry.chats.contains(&entry.id) || !entry.chats.iter().all(|id| store::valid_chat_id(id)) {
        return Err(io::Error::other("Not a bin file."));
    }
    Ok(entry)
}

/// At the start, with the chats the store has: list the bin, and settle what a crash left. Returns chats that the
/// store is to remove: subagents' chats of one in the bin, which are in its file.
pub(crate) fn load(root: &Path, in_store: impl Fn(&str) -> bool) -> Vec<String> {
    let mut bin = Bin::default();
    let mut left = vec![];
    let entries = check(root).and_then(|()| fs::read_dir(root.join(DIR)));
    if let Err(e) = &entries { crate::log::add(format!("bin: it could not be read ({e})")); bin.closed = true; }
    for path in entries.into_iter().flatten().flatten().map(|e| e.path()) {
        let (stem, kind) = (path.file_stem().and_then(|n| n.to_str()).unwrap_or(""), path.extension().and_then(|n| n.to_str()));
        if kind == Some("tmp") { let _ = fs::remove_file(&path); }
        if kind != Some("jsonl") || !store::valid_chat_id(stem) { continue; }
        // The deletion was never saved, or the chat came back.
        if in_store(stem) { let _ = fs::remove_file(&path); continue; }
        match head(&path) {
            Ok(entry) => {
                let half: Vec<String> = entry.chats.iter().filter(|id| in_store(id)).cloned().collect();
                // Only what the file really holds.
                if !half.is_empty() && read(root, stem).is_ok_and(|c| half.iter().all(|id| c.chats.iter().any(|chat| chat.id == *id))) { left.extend(half); }
                bin.entries.push(entry);
            }
            Err(e) => { crate::log::add(format!("bin: a file could not be read ({e})")); bin.unread.push(stem.into()); }
        }
    }
    *BIN.lock().unwrap() = bin;
    left
}

/// Remove what has been in the bin for its 30 days, and finish removals a crash cut off.
pub(crate) fn sweep() {
    if let Ok(root) = store::folder() { sweep_at(&root, store::now()); }
}

fn sweep_at(root: &Path, now: u64) {
    let due: Vec<String> = BIN.lock().unwrap().entries.iter()
        .filter(|e| now.saturating_sub(e.deleted_at) >= KEEP_MS).map(|e| e.id.clone()).collect();
    for id in &due { let _ = purge(root, id); }
    for path in fs::read_dir(root.join(DIR)).into_iter().flatten().flatten().map(|e| e.path()) {
        let Some(id) = path.file_stem().and_then(|n| n.to_str()).filter(|id| store::valid_chat_id(id)) else { continue };
        match path.extension().and_then(|n| n.to_str()) {
            Some("gone") => finish(root, id),
            // One that cannot be read goes by the date it was written.
            Some("jsonl") if BIN.lock().unwrap().unread.iter().any(|u| u == id) => {
                let written = path.metadata().and_then(|m| m.modified()).ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64);
                if written.is_some_and(|at| now.saturating_sub(at) >= KEEP_MS) && fs::remove_file(&path).is_ok() {
                    BIN.lock().unwrap().unread.retain(|u| u != id);
                }
            }
            _ => {}
        }
    }
    if !due.is_empty() { crate::log::add(format!("bin: {} removed after 30 days", if due.len() == 1 { "1 chat".into() } else { format!("{} chats", due.len()) })); }
}

/// Serializes bin restore and purge operations so overlapping restores cannot race on subagent jobs.
static BIN_OP: Mutex<()> = Mutex::new(());

/// Remove one chat from the bin for good, with everything it left on disk.
fn purge(root: &Path, id: &str) -> Result<(), String> {
    let _op = BIN_OP.lock().unwrap();
    let mut bin = BIN.lock().unwrap();
    let Some(at) = bin.entries.iter().position(|e| e.id == id) else { return Ok(()) };
    store::while_held(|| fs::rename(file(root, id), leaving(root, id)))
        .map_err(|e| format!("The chat could not be removed from the bin ({}). Try again.", e.kind()))?;
    bin.entries.remove(at);
    drop(bin);
    finish(root, id);
    Ok(())
}

/// Remove what a chat that left the bin for good has on disk, then its file. What a program still
/// holds open goes at the next start.
fn finish(root: &Path, id: &str) {
    let path = leaving(root, id);
    let entry = head(&path);
    let chats = entry.as_ref().map_or_else(|_| vec![id.to_owned()], |e| e.chats.clone());
    let _copies = crate::tools::checkpoints::removed::lock();
    for chat in chats.iter().filter(|chat| !store::chat_kept(chat)) {
        super::recall::remove(root, chat);
        crate::vision::preview::remove_chat(root, chat);
        crate::tools::checkpoints::removed::remove_chat(root, chat);
        store::remove_plain_folder(root, chat);
        store::forget_aside(root, chat);
    }
    if entry.as_ref().is_ok_and(|e| e.project.id == store::PLAIN) {
        if let Err(e) = crate::checks::forget_chat(store::PLAIN, id) { crate::log::add(format!("checks: could not forget a deleted chat's runs ({e})")); }
    }
    if !store::plain_folder(root, id).exists() { let _ = fs::remove_file(path); }
}

/// What came back, for the UI.
#[derive(Serialize)]
pub struct Back {
    chats: Vec<store::ChatSummary>,
    /// What is different now, in the user's words.
    notes: Vec<String>,
    /// Why one of them (and those after it) stayed in the bin.
    failed: Option<String>,
}

pub(crate) fn restore(ids: &[String]) -> Result<Back, String> {
    let root = store::folder()?;
    let mut back = Back { chats: vec![], notes: vec![], failed: None };
    for id in ids {
        match restore_one(&root, id) {
            Ok((chat, note)) => {
                back.chats.push(chat);
                if let Some(note) = note.filter(|n| !back.notes.contains(n)) { back.notes.push(note); }
            }
            Err(e) if back.chats.is_empty() => return Err(e),
            Err(e) => { back.failed = Some(e); break; }
        }
    }
    Ok(back)
}

fn restore_one(root: &Path, id: &str) -> Result<(store::ChatSummary, Option<String>), String> {
    let _op = BIN_OP.lock().unwrap();
    let gone = || "That chat is no longer in the bin.".to_owned();
    let entry = BIN.lock().unwrap().entries.iter().find(|e| e.id == id).cloned().ok_or_else(gone)?;
    let mut content = read(root, id).map_err(|e| {
        crate::log::add(format!("bin: a chat could not be read ({e})"));
        format!("\"{}\" could not be read from the bin. Its file may be damaged or in use.", short(&entry.title))
    })?;
    if content.chats.iter().map(|c| c.id.as_str()).ne(entry.chats.iter().map(String::as_str)) {
        return Err(format!("\"{}\" could not be read from the bin. Its file is damaged.", short(&entry.title)));
    }
    let (project, add, mut note) = place(&entry);
    for chat in &mut content.chats {
        if chat.project != project { chat.moved_to(&project); }
    }
    // A subagent's chat goes back to the chat that started it, or stands on its own.
    if entry.parent.as_deref().is_some_and(|p| store::chat_project(p).as_deref() != Some(&project)) {
        content.chats[0].parent = None;
        content.chats[0].leave_gemini(store::Detached::Bin);
        note = Some("The chat that started this subagent is gone, so it is a chat of its own now.".into());
    }
    if entry.worktree {
        note.get_or_insert("Its worktree was removed with it, so it works in the project's own folder now.".into());
    }
    // Before the chats, so a crash in between leaves records without a chat, never the reverse.
    agents::put_back(id, &project, &content.jobs);
    if let Err(e) = store::add_chats(add, content.chats) {
        agents::forget(|job| job.parent == id);
        return Err(e);
    }
    forget(root, &[id]);
    crate::log::add("bin: a chat came back".into());
    let summary = store::chat_summary(id).ok_or("That chat no longer exists.")?;
    Ok((summary, note))
}

fn read(root: &Path, id: &str) -> io::Result<Content> {
    let mut reader = io::BufReader::new(store::while_held(|| store::open_json(&file(root, id)))?);
    reader.skip_until(b'\n')?;
    Ok(serde_json::from_reader(reader)?)
}

/// Where a chat goes back to: its project, also when it was added again, or a new entry for the
/// project's folder when that still exists. Otherwise Chats, with the reason.
fn place(entry: &Entry) -> (String, Option<Project>, Option<String>) {
    let home = &entry.project;
    if home.id == store::PLAIN || store::project(&home.id).is_some() { return (home.id.clone(), None, None); }
    if let Some(p) = store::projects().into_iter().find(|p| !p.plain && p.path.eq_ignore_ascii_case(&home.path)) { return (p.id, None, None); }
    match crate::api::project_folder(&home.path) {
        Ok(path) if path.eq_ignore_ascii_case(&home.path) => {
            let project = Project { name: home.name.clone(), instructions_enabled: home.instructions,
                context_folders: home.context_folders.clone(), ..Project::new(home.id.clone(), path) };
            (home.id.clone(), Some(project), None)
        }
        _ => (store::PLAIN.into(), None, Some(format!("The folder of {} is gone, so its chats are under Chats now.", home.name))),
    }
}

/// The bin's size: its files and what its chats have beside them.
fn sizes(root: &Path, entry: &Entry) -> u64 {
    let beside = entry.chats.iter().flat_map(|chat| crate::storage::chat_sizes(root, chat)).map(|(_, bytes, _)| bytes);
    crate::storage::size(&file(root, &entry.id)).0 + beside.sum::<u64>()
}

fn list() -> Result<Vec<Value>, String> {
    let root = store::folder()?;
    let mut entries = BIN.lock().unwrap().entries.clone();
    entries.sort_by_key(|e| std::cmp::Reverse(e.deleted_at));
    Ok(entries.iter().map(|e| json!({
        "id": e.id, "title": e.title, "deleted_at": e.deleted_at, "goes_at": e.deleted_at.saturating_add(KEEP_MS),
        "project": (e.project.id != store::PLAIN).then_some(&e.project.name), "messages": e.messages,
        "subagents": e.chats.len() - 1, "bytes": sizes(&root, e), "subagent": e.parent.is_some(),
    })).collect())
}

/// The chats of a removed project that went to the bin with it, since `since`.
pub(crate) fn of_project(project: &str, since: u64) -> Vec<String> {
    BIN.lock().unwrap().entries.iter().filter(|e| e.project.id == project && e.deleted_at >= since).map(|e| e.id.clone()).collect()
}

/// The bin, newest first (Settings, Storage and privacy).
#[tauri::command]
pub async fn bin_list(webview: tauri::Webview) -> Result<Vec<Value>, String> {
    crate::attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(list).await.map_err(|e| e.to_string())?
}

/// Bring chats back: Undo right after deleting, or Restore in the bin.
#[tauri::command]
pub async fn bin_restore(app: tauri::AppHandle, webview: tauri::Webview, ids: Vec<String>) -> Result<Back, String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let back = tauri::async_runtime::spawn_blocking(move || restore(&ids)).await.map_err(|e| e.to_string())??;
    super::interaction::queue_changed(&app);
    super::attention_changed(&app);
    crate::notebooks::kick(&app);
    Ok(back)
}

/// Remove chats from the bin for good. Their Gemini conversations went when they were deleted.
#[tauri::command]
pub async fn bin_delete(webview: tauri::Webview, ids: Vec<String>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let root = store::folder()?;
        ids.iter().try_for_each(|id| purge(&root, id))?;
        crate::tools::checkpoints::sweep();
        Ok::<(), String>(())
    }).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{Message, TEST_STORE};

    struct Bench { root: PathBuf, project: String, _folder: crate::test_dir::TestDir, _data: crate::test_dir::TestDir, _store: std::sync::MutexGuard<'static, ()> }

    fn bench() -> Bench {
        let store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (data, folder) = (crate::test_dir::test_dir(), crate::test_dir::test_dir());
        store::load(data.path().join("chats.json")).unwrap();
        let project = store::add_project(folder.path().display().to_string()).id;
        Bench { root: data.path().to_owned(), project, _folder: folder, _data: data, _store: store }
    }

    impl Bench {
        fn chat(&self, project: &str, title: &str, parent: Option<&str>) -> String {
            let id = store::start_turn(None, &[], parent, project, title, [
                Message { role: "user".into(), text: format!("ask {title}"), ..Default::default() },
                Message { role: "gemini".into(), id: store::new_id(), text: format!("answer {title}"), done: Some(2), ..Default::default() },
            ], None).unwrap();
            store::update_chat(&id, |c| {
                c.url = Some("/app/abc12345".into());
                c.previous_urls = vec!["/app/def67890".into()];
                c.hollow_token = Some("token".into());
                Ok(())
            }).unwrap();
            for folder in ["recall", "looks"] {
                let folder = store::beside(&self.root).join(folder).join(&id);
                fs::create_dir_all(&folder).unwrap();
                fs::write(folder.join("0.json"), title).unwrap();
            }
            if project == store::PLAIN && parent.is_none() { fs::write(store::plain_folder(&self.root, &id).join("note.md"), title).unwrap(); }
            id
        }
        fn reload(&self) { store::load(self.root.join("chats.json")).unwrap(); }
        fn files(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(self.root.join(DIR)).into_iter().flatten().flatten().map(|e| e.file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }
        fn beside(&self, id: &str) -> usize { crate::storage::chat_folders(&self.root, id).iter().filter(|p| p.exists()).count() }
    }

    fn listed() -> Vec<String> { list().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_owned()).collect() }
    fn texts(id: &str) -> Vec<String> { store::chat(id).unwrap().messages.into_iter().map(|m| m.text).collect() }

    #[test]
    fn a_deleted_chat_comes_back_whole_and_goes_on_in_a_new_conversation() {
        let b = bench();
        let id = b.chat(store::PLAIN, "plain", None);
        let child = b.chat(store::PLAIN, "child", Some(&id));
        let folder = store::plain_folder(&b.root, &id);
        fs::write(folder.join("report.md"), "made here").unwrap();
        let jobs: agents::Kept = serde_json::from_value(json!({ "next": 2, "jobs": [{ "id": "job1", "handle": "agent-1", "parent": id, "project": store::PLAIN,
            "brief": "look", "permission": "ask", "mode": null, "level": null, "status": "done", "chat": child, "result": "found", "created": 1 }] })).unwrap();
        agents::put_back(&id, store::PLAIN, &jobs);
        store::update_chat(&id, |c| { c.input.queue_for_test("later"); Ok(()) }).unwrap();

        assert_eq!(store::bin_chat(&id).unwrap().len(), 1, "the waiting message is withdrawn");
        agents::forget(|job| job.parent == id);
        assert!(store::chat(&id).is_none() && store::chat(&child).is_none());
        assert_eq!(listed(), [id.as_str()], "subagents' chats go with their parent");
        b.reload();
        crate::chat::recall::sweep();
        assert_eq!((b.beside(&id), b.beside(&child)), (3, 2), "nothing beside it is cleaned up");
        let kept = fs::read_to_string(file(&b.root, &id)).unwrap();
        assert!(!kept.contains("token\"") && !kept.contains("/app/"), "nothing of the deleted conversations is kept");

        let back = restore(std::slice::from_ref(&id)).unwrap();
        assert!(back.notes.is_empty() && back.failed.is_none());
        assert_eq!(texts(&id), ["ask plain", "answer plain"]);
        assert_eq!(store::chat(&child).unwrap().parent.as_deref(), Some(id.as_str()));
        assert_eq!(fs::read_to_string(folder.join("report.md")).unwrap(), "made here");
        assert_eq!(agents::kept(std::slice::from_ref(&id)).len(), 1);
        assert!(listed().is_empty() && b.files().is_empty());
        agents::forget(|job| job.parent == id);
        // The conversations are gone in Gemini: the next message starts one with a summary of this chat.
        let chat = store::chat(&id).unwrap();
        assert!(chat.url.is_none() && chat.previous_urls.is_empty() && chat.hollow_token.is_none() && !chat.input.has_queue());
        assert_eq!(chat.context_share(), (0, false));
        let handoff = crate::chat::handoff::prepare(&chat, None, true, &chat.account_id, &folder).unwrap();
        assert!(handoff.preamble.contains("ask plain") && handoff.previous.is_none());
        assert_eq!(handoff.detached, Some(store::Detached::Bin));
        store::start_turn(Some(&id), &[], None, store::PLAIN, "", [
            Message { role: "user".into(), text: "go on".into(), handoff: Some(handoff), ..Default::default() }, Message::default()], None).unwrap();
        assert!(store::chat(&id).unwrap().detached.is_none(), "once is enough");
    }

    #[test]
    fn a_crash_or_a_failed_write_never_loses_or_doubles_a_chat() {
        let b = bench();
        let id = b.chat(&b.project, "one", None);
        let other = b.chat(&b.project, "two", None);
        let here = |ids: &[&str]| ids.iter().all(|id| store::chat_exists(id));

        // The bin cannot be written: nothing is deleted and the user is told.
        fs::remove_dir_all(b.root.join(DIR)).unwrap();
        fs::write(b.root.join(DIR), "in the way").unwrap();
        assert!(store::bin_chat(&id).unwrap_err().starts_with("\"one\" could not be moved to the bin, so nothing was deleted."));
        assert!(here(&[&id, &other]) && listed().is_empty());
        fs::remove_file(b.root.join(DIR)).unwrap();

        // One of a project's chats cannot be written: those before it are taken back.
        fs::create_dir_all(file(&b.root, &id)).unwrap();
        assert!(store::remove_project(&b.project, || {}).is_err());
        assert!(here(&[&id, &other]) && store::project(&b.project).is_some());
        fs::remove_dir(file(&b.root, &id)).unwrap();
        assert!(b.files().is_empty() && listed().is_empty(), "{:?}", b.files());

        // The bin has the chat, but the history could not be saved without it.
        let saved = b.root.join("chats.json");
        store::refuse_saves_for_test(&saved, true);
        assert!(store::bin_chat(&id).is_err());
        assert!(here(&[&id, &other]) && listed().is_empty() && b.files().is_empty());
        store::refuse_saves_for_test(&saved, false);

        // The app ended between the two writes: the chat is still there, once.
        let chat = store::chat(&id).unwrap();
        put(&b.root, &[&chat], &[], |_| store::project(&b.project).as_ref().map(Home::from)).unwrap();
        assert_eq!(b.files(), [format!("{id}.jsonl")]);
        b.reload();
        assert!(here(&[&id, &other]) && listed().is_empty() && b.files().is_empty());

        // It cannot come back: it stays in the bin.
        store::bin_chat(&id).unwrap();
        store::refuse_saves_for_test(&saved, true);
        assert!(restore(std::slice::from_ref(&id)).is_err());
        assert!(!here(&[&id]) && listed() == [id.as_str()]);
        store::refuse_saves_for_test(&saved, false);

        // The app ended after it came back and before its file was removed: it is there, once.
        let kept = fs::read(file(&b.root, &id)).unwrap();
        restore(std::slice::from_ref(&id)).unwrap();
        fs::write(file(&b.root, &id), kept).unwrap();
        b.reload();
        assert!(here(&[&id, &other]) && listed().is_empty() && b.files().is_empty());
        assert_eq!(texts(&id), ["ask one", "answer one"]);
    }

    #[test]
    fn chats_go_after_30_days_never_earlier_with_all_they_left() {
        let b = bench();
        let (id, live) = (b.chat(store::PLAIN, "old", None), b.chat(&b.project, "live", None));
        store::bin_chat(&id).unwrap();
        let deleted = BIN.lock().unwrap().entries[0].deleted_at;
        for early in [0, deleted, deleted + KEEP_MS - 1] {
            sweep_at(&b.root, early);
            assert!(listed() == [id.as_str()] && b.beside(&id) == 3, "a clock at {early}");
        }
        sweep_at(&b.root, deleted + KEEP_MS);
        assert!(listed().is_empty() && b.files().is_empty() && !holds(&id));
        assert_eq!((b.beside(&id), b.beside(&live)), (0, 2));
        assert!(store::chat_exists(&live));

        // A removal cut off after the file was renamed is finished at the next start.
        let half = b.chat(store::PLAIN, "half", None);
        store::bin_chat(&half).unwrap();
        fs::rename(file(&b.root, &half), leaving(&b.root, &half)).unwrap();
        b.reload();
        assert!(listed().is_empty() && b.beside(&half) == 3);
        sweep_at(&b.root, store::now());
        assert!(b.beside(&half) == 0 && b.files().is_empty());

        // A file that cannot be read keeps what its chat left until its own 30 days are over.
        let bad = b.chat(&b.project, "bad", None);
        store::bin_chat(&bad).unwrap();
        fs::write(file(&b.root, &bad), "{\"half\":").unwrap();
        b.reload();
        assert!(listed().is_empty() && holds(&bad));
        sweep_at(&b.root, store::now() + KEEP_MS - 60_000);
        assert_eq!(b.files().len(), 1);
        sweep_at(&b.root, store::now() + KEEP_MS + 60_000);
        assert!(b.files().is_empty() && !holds(&bad));
    }

    #[test]
    fn chats_of_a_removed_project_find_a_place() {
        let b = bench();
        let (one, two) = (b.chat(&b.project, "one", None), b.chat(&b.project, "two", None));
        store::update_project_rules(&b.project, |rules| {
            rules.push(serde_json::from_value(json!({ "id": "r", "kind": "command", "pattern": "npm test", "effect": "allow" })).unwrap());
            Ok(true)
        }).unwrap();
        let before = store::now();
        store::remove_project(&b.project, || {}).unwrap();
        assert_eq!(of_project(&b.project, before).len(), 2);
        assert!(store::project(&b.project).is_none());

        // The folder is still there: the project comes back with the first chat, without its rules.
        restore(std::slice::from_ref(&one)).unwrap();
        let project = store::project(&b.project).unwrap();
        assert!(project.permission_rules.is_empty() && project.approved_configs.is_empty());
        assert_eq!(store::chat_project(&one).as_deref(), Some(b.project.as_str()));

        // Added again by hand it has another id. The chat finds it by its folder.
        store::remove_project(&b.project, || {}).unwrap();
        let again = store::add_project(project.path.clone()).id;
        assert_ne!(again, b.project);
        restore(&[two.clone(), one.clone()]).unwrap();
        for id in [&one, &two] { assert_eq!(store::chat_project(id).as_deref(), Some(again.as_str())); }

        // The folder is gone: the chat works in one of its own, under Chats.
        store::remove_project(&again, || {}).unwrap();
        fs::remove_dir(&project.path).unwrap();
        let back = restore(std::slice::from_ref(&two)).unwrap();
        assert_eq!(store::chat_project(&two).as_deref(), Some(store::PLAIN));
        assert!(back.notes[0].ends_with("is gone, so its chats are under Chats now.") && store::plain_folder(&b.root, &two).is_dir());
        fs::create_dir(&project.path).unwrap();
    }

    #[test]
    fn work_that_was_open_ends_with_the_conversation() {
        let b = bench();
        let id = b.chat(&b.project, "open", None);
        let reply = store::chat(&id).unwrap().messages[1].id.clone();
        store::add_tool(&id, &reply, json!({ "name": "deep_research", "ok": true, "research": { "id": "r", "state": "plan", "plan": "1. Look",
            "conversation": "c_abc12345", "token": "t", "account": "default" } }), 0).unwrap();
        store::update_chat_atomic(&id, |c| {
            let m = c.messages.last_mut().unwrap();
            m.receipt = Some(serde_json::from_value(json!({ "mode": "ask", "input_sha256": "", "delivery": "uncertain", "attempts": [] })).unwrap());
            m.error = Some("Delivery uncertain".into());
            c.input = serde_json::from_value(json!({ "queue": [], "steering": [], "paused": null, "request": { "id": "q", "reply": reply,
                "config": { "mode": null, "level": null }, "kind": "plan", "plan": "1. Go" } })).unwrap();
            Ok(())
        }).unwrap();
        assert!(store::has_uncertain_delivery(&id));
        store::bin_chat(&id).unwrap();
        assert!(!store::has_uncertain_delivery(&id), "a deleted chat holds nothing up");
        restore(std::slice::from_ref(&id)).unwrap();
        assert!(!store::has_uncertain_delivery(&id));
        let chat = store::chat(&id).unwrap();
        let message = chat.messages.last().unwrap();
        assert_eq!(message.error.as_deref(), Some("Gemini's answer to this message never came back."));
        assert_eq!(message.tools[0]["research"], json!({ "id": "r", "state": "cancelled", "plan": "1. Look" }));
        assert!(chat.input.waits(), "the plan still waits for an answer");
    }

    #[test]
    fn a_worktree_chat_comes_back_to_the_projects_own_folder() {
        let b = bench();
        let tree = store::ChatWorktree { root: "r".into(), path: "p".into(), branch: "b".into(), base: "0".into(), ..Default::default() };
        store::create_worktree_chat("tree00000000".into(), &b.project, "Isolated", "default", tree).unwrap();
        store::bin_chat("tree00000000").unwrap();
        let back = restore(&["tree00000000".into()]).unwrap();
        assert!(back.notes[0].contains("project's own folder"));
        let chat = store::chat("tree00000000").unwrap();
        assert!(chat.worktree.is_none() && chat.project_context_pending && chat.detached.is_none(), "nothing was ever said in it");
    }

    #[test]
    fn a_subagents_chat_alone_goes_back_to_its_starter_or_stands_on_its_own() {
        let b = bench();
        let parent = b.chat(&b.project, "parent", None);
        let child = b.chat(&b.project, "child", Some(&parent));
        store::bin_chat(&child).unwrap();
        assert!(list().unwrap()[0]["subagent"] == true && listed() == [child.as_str()]);
        restore(std::slice::from_ref(&child)).unwrap();
        assert_eq!(store::chat(&child).unwrap().parent.as_deref(), Some(parent.as_str()));

        store::bin_chat(&child).unwrap();
        store::bin_chat(&parent).unwrap();
        let back = restore(std::slice::from_ref(&child)).unwrap();
        assert!(store::chat(&child).unwrap().parent.is_none() && back.notes[0].contains("chat of its own"));
    }
}

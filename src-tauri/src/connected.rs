//! Other apps that use Progravity as their agent (T3 Code, Zed, JetBrains and others), through `progravity-cli acp`
//! and the local bridge. Whoever works there should not need this window: what Gemini asks is asked in that app, and
//! the app's own mode decides what it answers by itself, as for its other agents. What Progravity refuses in every
//! mode stays refused (tools.rs, permissions.rs).
use crate::{api, store};
use serde_json::Value;
use std::{collections::BTreeMap, path::{Path, PathBuf}, sync::Mutex};
use tokio::sync::oneshot;

/// The name an app gives itself, as the cards show it.
pub fn app_name(name: &str) -> String {
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    let name = name.trim();
    if name.is_empty() { "Another app".into() } else { name.into() }
}

// ---------- who works in a chat ----------

/// Chats whose last message came from another app, as they are saved (`store::Chat::app`): a restart changes nothing about
/// whose chat it is.
static CHATS: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());
/// A single request owns a chat from admission through its last continuation.
struct Task {
    queued: String,
    turn: Option<u64>,
    tools: BTreeMap<String, Value>,
    /// What the user wrote in the app while a reply ran: it goes to Gemini beside a step's result, or as the next
    /// message of this same task.
    steers: Vec<String>,
}
static OPEN: Mutex<BTreeMap<String, Task>> = Mutex::new(BTreeMap::new());
/// The task whose Stop left the chat's commands running, until the app says more there.
#[cfg_attr(not(windows), allow(dead_code))]
static STOPPED: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// Chats whose app answers what Progravity asks it by its own setting (T3 Code's Supervised and Full access).
static DECIDES: Mutex<std::collections::BTreeSet<String>> = Mutex::new(std::collections::BTreeSet::new());

pub fn sent_from(chat: &str, app: &str, decides: bool) {
    let before = CHATS.lock().unwrap().insert(chat.into(), app.into());
    if before.as_deref() != Some(app) { save(chat, Some(app)); }
    let mut deciding = DECIDES.lock().unwrap();
    if decides { deciding.insert(chat.into()); } else { deciding.remove(chat); }
}

/// The chat's app decides by its own setting what it approves without a question.
pub fn decides(chat: &str) -> bool { has(chat) && DECIDES.lock().unwrap().contains(chat) }

/// The user wrote in Progravity's window: the chat is theirs here again.
pub fn sent_here(chat: &str) {
    if CHATS.lock().unwrap().remove(chat).is_some() { save(chat, None); }
    DECIDES.lock().unwrap().remove(chat);
    OPEN.lock().unwrap().remove(chat);
    STOPPED.lock().unwrap().remove(chat);
}

fn save(chat: &str, app: Option<&str>) {
    let saved = store::update_chat_kept(chat, |c| { c.app = app.map(str::to_owned); Ok(()) });
    if let Err(e) = saved.and_then(|((), written)| written) { crate::log::add(format!("other apps: not saved whose chat it is ({e})")); }
}

/// Which chats belong to other apps, once the saved chats are read.
pub fn recall() {
    let saved = store::inspect_chats(|chats, _| chats.iter().filter_map(|c| Some((c.id.clone(), c.app.clone()?))).collect());
    *CHATS.lock().unwrap() = saved;
}

/// The app stopped task `queued`: what it left running goes on until we know whether the user only had more to say.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn stopped(chat: &str, queued: &str) { STOPPED.lock().unwrap().insert(chat.into(), queued.into()); }

/// The app asks that what the Stop of `queued` left running ends too. True when no message came there since: a new
/// one takes the record away ([`Showing::chat`], [`sent_here`]).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn ends_left_work(chat: &str, queued: &str) -> bool {
    let mut stopped = STOPPED.lock().unwrap();
    if stopped.get(chat).is_none_or(|q| q != queued) || !has(chat) { return false; }
    stopped.remove(chat);
    true
}

/// Whether the chat's last message came from another app.
pub fn has(chat: &str) -> bool { CHATS.lock().unwrap().contains_key(chat) }

/// A saved grant cannot outlive the bridge setting that allowed it.
pub(crate) fn resumed_mode(chat: &str, mode: crate::chat::Permission) -> crate::chat::Permission {
    use crate::chat::Permission;
    if mode.rank() <= Permission::Ask.rank() || !has(chat) { return mode; }
    let (enabled, full) = api::bridge_settings();
    if !enabled || mode == Permission::FullAccess && !full {
        Permission::Ask
    } else { mode }
}

/// A program shows the chat for as long as this lives.
pub struct Showing { chat: String, queued: String, pub cancel_on_drop: bool }
impl Showing {
    /// Called under RUN after checking availability and before the queue can dispatch.
    pub fn chat(chat: &str, queued: &str, tools: BTreeMap<String, Value>) -> Self {
        OPEN.lock().unwrap().insert(chat.into(), Task { queued: queued.into(), turn: None, tools, steers: vec![] });
        STOPPED.lock().unwrap().remove(chat);
        Self { chat: chat.into(), queued: queued.into(), cancel_on_drop: false }
    }
}
impl Drop for Showing {
    fn drop(&mut self) {
        // A lost connection must withdraw even a message whose queued event never arrived.
        #[cfg(windows)]
        if self.cancel_on_drop { let _ = crate::chat::stop_bridge_turn(&self.chat, &self.queued, false); }
        let mut open = OPEN.lock().unwrap();
        if open.get(&self.chat).is_some_and(|t| t.queued == self.queued) { open.remove(&self.chat); }
    }
}

pub fn owns(chat: &str, queued: &str) -> bool {
    OPEN.lock().unwrap().get(chat).is_some_and(|t| t.queued == queued)
}

pub fn started(chat: &str, turn: u64) {
    if let Some(task) = OPEN.lock().unwrap().get_mut(chat) { task.turn = Some(turn); }
}

pub fn turn(chat: &str) -> Option<u64> { OPEN.lock().unwrap().get(chat)?.turn }

/// The app's user wrote `id` into the reply of task `queued`.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn steered(chat: &str, queued: &str, id: &str) {
    if let Some(task) = OPEN.lock().unwrap().get_mut(chat).filter(|t| t.queued == queued) { task.steers.push(id.into()); }
}

/// The message `id` is what the app's user wrote into a reply of the task that shows the chat.
pub fn is_steer(chat: &str, id: &str) -> bool { OPEN.lock().unwrap().get(chat).is_some_and(|t| t.steers.iter().any(|s| s == id)) }

/// What the app's user wrote into the replies of the task that shows the chat.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn steers(chat: &str) -> Vec<String> { OPEN.lock().unwrap().get(chat).map(|t| t.steers.clone()).unwrap_or_default() }

/// The chats that a program shows now.
pub fn open() -> Vec<String> { OPEN.lock().unwrap().keys().cloned().collect() }

/// Whether a program would see a reply of this chat now.
pub fn shown(chat: &str) -> bool { OPEN.lock().unwrap().contains_key(chat) }

/// Another app works in the chat and shows nothing of it now: a reply that starts by itself would run unseen.
pub fn unseen(chat: &str) -> bool { has(chat) && !shown(chat) }

/// Whether the other app may answer this question of the chat. Always, unless the user prefers to approve commands
/// here. File changes stay with the app then too, because Undo takes them back.
pub fn may_answer(chat: &str, tool: &str) -> bool {
    !api::settings().local_bridge_ask_here || !has(chat)
        || matches!(tool, "write_file" | "edit_file" | "edit_many_files" | "delete_file" | "move_file")
}

/// Progravity tells the user about this chat itself. The other app does it for its own.
pub fn tells_itself(chat: &str) -> bool { has(chat) && shown(chat) && !api::settings().local_bridge_ask_here }

// ---------- folders ----------

/// Questions about a folder that is no project here yet. The app that wants to work there shows them.
static ASKS: Mutex<BTreeMap<String, oneshot::Sender<bool>>> = Mutex::new(BTreeMap::new());

/// Open for as long as it lives, so it goes with the app that shows it.
pub struct Ask { pub id: String, pub answer: oneshot::Receiver<bool> }
impl Ask {
    pub fn new() -> Self {
        let (send, answer) = oneshot::channel();
        let id = crate::server::random_token();
        ASKS.lock().unwrap().insert(id.clone(), send);
        Self { id, answer }
    }
}
impl Drop for Ask { fn drop(&mut self) { ASKS.lock().unwrap().remove(&self.id); } }

/// The user's answer in the app. False: nobody waits for it any more.
pub fn answer(id: &str, allow: bool) -> bool { ASKS.lock().unwrap().remove(id).is_some_and(|ask| ask.send(allow).is_ok()) }

/// The project for a folder that needs no question: it is one already, or it is a Git worktree of one, which such apps
/// make for each chat. `Err(None)`: ask. The checks are those of the folder picker here: it exists, is no drive, no
/// user folder, and none of the app's own.
pub fn known_folder(path: &str) -> Result<store::Project, Option<String>> {
    let path = safe_folder(path).map_err(Some)?;
    if let Some(project) = store::projects().into_iter().find(|p| p.path == path) { return Ok(project); }
    if worktree_of(Path::new(&path)).is_some() { return Ok(store::add_project(path)); }
    Err(None)
}

/// The user allowed it. The folder may have changed while they were asked.
pub fn add_folder(path: &str) -> Result<store::Project, String> { safe_folder(path).map(store::add_project) }

fn safe_folder(path: &str) -> Result<String, String> {
    #[cfg(windows)]
    let plain = crate::local_bridge::plain_folder(path).ok_or("Open the folder by its own local path without links.")?;
    let canonical = api::project_folder(path)?;
    #[cfg(windows)]
    if canonical != plain { return Err("The project folder changed.".into()); }
    Ok(canonical)
}

/// The project here whose repository `folder` is a worktree of. Both sides must name each other, as Git writes them:
/// a `.git` file alone could claim any repository.
fn worktree_of(folder: &Path) -> Option<store::Project> {
    let line = |file: PathBuf| {
        use std::io::Read;
        let mut text = String::new();
        crate::tools::open_verified(&file, std::fs::File::options().read(true)).ok()?.take(4096).read_to_string(&mut text).ok()?;
        (text.len() < 4096).then(|| text.trim().to_owned())
    };
    let local = |path: PathBuf| {
        #[cfg(windows)]
        if !matches!(path.components().next(), Some(std::path::Component::Prefix(p))
            if matches!(p.kind(), std::path::Prefix::Disk(_) | std::path::Prefix::VerbatimDisk(_))) { return None; }
        crate::files::check_folder_links(&path).ok()?;
        path.canonicalize().ok()
    };
    let folder = local(folder.into())?;
    let link = PathBuf::from(line(folder.join(".git"))?.strip_prefix("gitdir:")?.trim());
    let entry = local(folder.join(link))?;
    let worktrees = entry.parent().filter(|p| p.file_name().is_some_and(|n| n == "worktrees"))?;
    let main = worktrees.parent().filter(|p| p.file_name().is_some_and(|n| n == ".git"))?.parent()?;
    let main = crate::browse::display_path(main);
    let project = store::projects().into_iter().find(|p| p.path == main)?;
    let back = line(entry.join("gitdir"))?;
    (local(entry.join(back))? == folder.join(".git")).then_some(project)
}

// ---------- the app's own tools ----------

/// Only a call in the owning turn may start one of the programs the app offered.
pub fn offered(chat: &str, turn: u64) -> BTreeMap<String, Value> {
    OPEN.lock().unwrap().get(chat).filter(|task| task.turn == Some(turn))
        .map(|task| task.tools.clone()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_app_answers_everything_unless_the_user_prefers_commands_here() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        store::load(fixture.path().join("chats.json")).unwrap();
        sent_from("from-an-app", "T3 Code", false);
        let _showing = Showing::chat("from-an-app", "q", BTreeMap::new());
        let settings = api::test_settings(|s| s.local_bridge_ask_here = false);
        for tool in ["edit_file", "exec_command", "mcp_call", "a_new_tool"] { assert!(may_answer("from-an-app", tool), "{tool}"); }
        assert!(tells_itself("from-an-app") && !tells_itself("from-the-terminal"));
        drop(settings);
        let _settings = api::test_settings(|s| s.local_bridge_ask_here = true);
        assert!(may_answer("from-an-app", "edit_file") && may_answer("from-an-app", "delete_file"));
        for tool in ["exec_command", "write_stdin", "run_action", "run_script", "mcp_call", "web_fetch", "a_new_tool"] {
            assert!(!may_answer("from-an-app", tool), "{tool}");
            assert!(may_answer("from-the-terminal", tool), "{tool}");
        }
        assert!(!tells_itself("from-an-app"));
    }

    #[test]
    fn a_chat_is_unseen_when_its_app_shows_nothing_of_it() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        store::load(fixture.path().join("chats.json")).unwrap();
        sent_from("shown-chat", "T3 Code", false);
        assert!(unseen("shown-chat") && !unseen("a-chat-of-this-window"));
        let one = Showing::chat("shown-chat", "q", BTreeMap::from([("editor".into(), Value::Null)]));
        started("shown-chat", 23);
        assert!(offered("shown-chat", 23).contains_key("editor"));
        assert!(offered("another-chat", 23).is_empty() && offered("shown-chat", 24).is_empty());
        assert!(!unseen("shown-chat"));
        drop(one);
        assert!(unseen("shown-chat"));
        sent_here("shown-chat");
        assert!(!unseen("shown-chat"));
    }

    #[test]
    fn an_app_is_named_in_one_short_line() {
        assert_eq!(app_name("T3 Code\n"), "T3 Code");
        assert_eq!(app_name(" \u{7} "), "Another app");
        assert_eq!(app_name(&"x".repeat(99)).len(), 40);
    }

    #[test]
    fn a_new_folder_needs_a_question_and_a_wrong_one_is_refused() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        store::load(fixture.path().join("chats.json")).unwrap();
        let folder = fixture.path().join("new");
        std::fs::create_dir(&folder).unwrap();
        let path = folder.display().to_string();
        assert!(matches!(known_folder(&path), Err(None)) && store::projects().iter().all(|p| !p.path.ends_with("new")), "nothing is added before the answer");
        let project = add_folder(&path).unwrap();
        assert_eq!(known_folder(&path).unwrap().id, project.id);
        let root = if cfg!(windows) { "C:\\" } else { "/" };
        assert!(matches!(known_folder(root), Err(Some(_))) && add_folder(root).is_err(), "a whole drive is never offered");
    }

    #[test]
    fn an_answer_about_a_folder_reaches_only_who_waits() {
        let mut ask = Ask::new();
        assert!(answer(&ask.id, true) && ask.answer.try_recv() == Ok(true));
        assert!(!answer(&ask.id, true), "answered already");
        let id = Ask::new().id.clone();
        assert!(!answer(&id, true), "the app that asked is gone");
    }

    #[test]
    fn a_worktree_and_its_repository_name_each_other() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        store::load(fixture.path().join("chats.json")).unwrap();
        let root = fixture.path().canonicalize().unwrap();
        let (main, copy, fake) = (root.join("main"), root.join("copy"), root.join("fake"));
        let entry = main.join(".git").join("worktrees").join("copy");
        for dir in [&entry, &copy, &fake] { std::fs::create_dir_all(dir).unwrap(); }
        let link = format!("gitdir: {}\n", entry.display());
        std::fs::write(copy.join(".git"), &link).unwrap();
        std::fs::write(entry.join("gitdir"), format!("{}\n", copy.join(".git").display())).unwrap();
        assert!(worktree_of(&copy).is_none(), "the repository is no project here");
        let project = store::add_project(crate::browse::display_path(&main));
        assert_eq!(worktree_of(&copy).unwrap().id, project.id);
        assert!(known_folder(&crate::browse::display_path(&copy)).is_ok(), "a worktree of a project opens without a question");
        std::fs::write(fake.join(".git"), &link).unwrap();
        assert!(worktree_of(&fake).is_none(), "the repository knows nothing of it");
        std::fs::remove_file(fake.join(".git")).unwrap();
        std::fs::hard_link(copy.join(".git"), fake.join(".git")).unwrap();
        assert!(worktree_of(&copy).is_none(), "a hard-linked marker is not proof of ownership");
        assert!(worktree_of(&main).is_none());
    }
}

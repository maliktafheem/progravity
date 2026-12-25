//! A second chat while one works. In another folder it starts at once. In the same one it works in a copy of the
//! project (git/copies.rs), and its changes come into the project when its reply ends, before anyone hears that it did.
//! Where they clash with what changed there meanwhile, Gemini settles that in the copy first. Only behind
//! `extra_enabled` until it was tried live.
use super::*;
use crate::agents::copy as words;
use crate::git::copies::{self, ready::{self, Got}, State};
use crate::tools::incoming::{self, Brought};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use store::ChatWorktree;

/// Why the changes of a chat are still in its copy, while the app runs.
static KEPT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The chat a turn belongs to: a subagent's is that of its parent.
pub(super) fn family(r: &Run) -> &str { r.worker.as_ref().map_or(&r.chat, |w| &w.parent) }

/// A turn of another chat works in `root` and may change files there, as a turn in `mode` may.
pub(super) fn taken(runs: &[Option<Run>], family_of: Option<&str>, root: &Path, mode: Permission) -> bool {
    mode != Permission::Plan && runs.iter().flatten().any(|r| !r.harness && !r.snapshot && Some(family(r)) != family_of && r.project == root)
}
pub(super) const TAKEN: &str = "Another chat works in this folder.";

/// The same for the chat `id` in the folder it works in, when nothing of the runs is locked.
pub(crate) fn shares_folder(id: &str) -> bool {
    let Some(root) = store::chat_project(id).and_then(|project| crate::files::workspace_root(&project, Some(id)).ok()) else { return false };
    taken(&*RUN.lock().unwrap(), Some(id), &root, Permission::Ask)
}

fn key(chat: &str) -> String { format!("chat:{chat}") }

/// What a waiting message is held up by, and the copy it can work in.
pub(super) enum Fits { Now(Option<ChatWorktree>), Waits(String) }

/// Whether the next message of `chat` can start beside `runs`. One that only lacks a folder of its own gets a copy.
pub(super) fn fits(runs: &[Option<Run>], chat: &str, project: &str, mode: Permission, make: bool) -> Fits {
    if runs.iter().all(Option::is_some) { return Fits::Waits(format!("{PAGES} work already.")); }
    let own = |r: &Run| family(r) == chat;
    if let Some(r) = runs.iter().flatten().find(|r| !r.harness && !r.snapshot && r.permission != mode) {
        return Fits::Waits(format!("{} works in {}. Two at once need the same mode.", if own(r) { "A subagent" } else { "Another chat" }, r.permission.label()));
    }
    let Ok(root) = crate::files::workspace_root(project, Some(chat)) else { return Fits::Now(None) };
    if !taken(runs, Some(chat), &root, mode) { return Fits::Now(None); }
    // It works in its own worktree or copy, which a subagent of another chat cannot.
    if store::chat_worktree(chat).is_some() || !crate::api::settings().own_copies { return Fits::Waits(TAKEN.into()); }
    match ready::have(&key(chat)) {
        Some(Got::Copy(copy)) => return Fits::Now(Some(copy)),
        Some(Got::Not(why)) => return Fits::Waits(format!("{TAKEN} It has no copy for this one, because {}.", why.trim_end_matches('.'))),
        Some(Got::Making) => {}
        None if make => ready::make(&key(chat), project, Some(chat), interaction::wake_queue),
        None => {}
    }
    Fits::Waits("Getting its own copy of the project.".into())
}

/// Its message goes out: into the copy when there is one.
pub(super) fn enters(app: &AppHandle, chat: &str, copy: Option<&ChatWorktree>) -> Result<(), String> {
    let Some(copy) = copy else { return Ok(()) };
    store::set_copy(chat, Some(copy.clone()))?;
    crate::git::emit_chat(app, chat);
    Ok(())
}
/// It did not start after all.
pub(super) fn stays(app: &AppHandle, chat: &str, copy: Option<&ChatWorktree>) {
    if copy.is_none() { return; }
    if let Err(e) = store::set_copy(chat, None) { log::add(format!("copies: a chat could not leave its copy ({e})")); }
    crate::git::emit_chat(app, chat);
}
pub(super) fn started(chat: &str) { ready::taken(&key(chat)); KEPT.lock().unwrap().remove(chat); }

/// Delete the copies of chats whose message does not wait any more.
pub(super) fn tidy() {
    let wait: BTreeSet<String> = store::inspect_chats(|chats, _| chats.iter().filter(|c| c.input.has_pending()).map(|c| key(&c.id)).collect());
    ready::tidy(|k| !k.starts_with("chat:") || wait.contains(k));
}
/// Whether a copy waits for a chat, not for a subagent.
pub(crate) fn is_key(key: &str) -> bool { key.starts_with("chat:") }

/// What the next message tells Gemini about its folder, when that is another one than its conversation knows.
pub(super) fn note(chat: Option<&store::Chat>, fresh: bool) -> Option<String> {
    let chat = chat?;
    let before = chat.messages.iter().rfind(|m| m.role == "gemini").and_then(|m| m.apart.as_ref());
    let Some(copy) = chat.worktree.as_ref().filter(|w| w.is_copy()) else {
        return (!fresh).then_some(before?).map(|before| match before {
            State::Kept { .. } => "(The user deleted your copy of the project with the changes in it. You work in the project folder from here on.)\n\n".into(),
            State::Branch { branch } => format!("(You work in the project folder from here on. Your copy is gone, and your commits are on the branch {branch}.)\n\n"),
            State::Back { commits: Some(branch), .. } => format!("(The files you changed in your copy are in the project folder now, and you work there from here on. The commits you made in it are on the branch {branch}.)\n\n"),
            _ => "(The files you changed in your copy are in the project folder now, and you work there from here on.)\n\n".into(),
        });
    };
    (fresh || !matches!(before, Some(State::Works { .. }))).then(|| format!("(Another chat works in the project folder at the moment, so you work in a copy of the project, {}, \
with its files as they are now, uncommitted changes included. When your reply ends, the app brings the files you changed into the project. Use paths relative to your folder, and do not copy files into the project yourself. \
node_modules and virtual environments are those of the project. Other files that Git ignores stay in the copy and go with it. A commit here does not reach the project's branch: when the user wants one, make a branch of your own, commit everything there and say so, \
or ask them to wait until the other chat is done. No need to mention the copy otherwise.)\n\n", copy.path))
}

/// A reply of a chat ended, and its page is not free yet. Its changes come into the project, unless more of it follows
/// by itself (`goes_on`). True: they clash, and Gemini goes on to settle that.
pub(super) async fn come_back(app: &AppHandle, chat: &str, reply: &str, ended_well: bool, goes_on: bool) -> bool {
    // A subagent has its own way (agents/copy.rs).
    let Some((turn, asked)) = RUN.lock().unwrap().iter().flatten().find(|r| r.chat == chat && r.worker.is_none()).map(|r| (r.turn, interaction::Config::from(r))) else { return false };
    let Some(copy) = store::own_copy(chat).filter(|_| !goes_on) else { return false };
    // Its answer stands there already.
    let (blocks, segments) = store::read_chat(chat, |c| c.messages.last().map(|m| (m.blocks.clone(), json!(m.segments)))).flatten().unwrap_or_default();
    let _ = app.emit("chat", json!({ "chat": chat, "turn": turn, "done": false, "blocks": blocks, "segments": segments, "status": "Bringing its changes into the project…" }));
    let (why, again) = match bring(chat, reply, &copy).await {
        Ok(None) => { crate::git::emit_chat(app, chat); return false; }
        Ok(Some(open)) => (open.why, ended_well && goes_back(chat, &open.said, asked)),
        Err(why) => (why, false),
    };
    log::add(format!("copies: the changes of a chat are still in its copy (goes on: {again})"));
    if again { KEPT.lock().unwrap().remove(chat); } else { KEPT.lock().unwrap().insert(chat.into(), why); }
    crate::git::emit_chat(app, chat);
    again
}

fn goes_back(chat: &str, said: &str, asked: interaction::Config) -> bool {
    let Some(root) = store::own_copy(chat).map(|copy| PathBuf::from(copy.path)) else { return false };
    let news = wake::News { text: "Its changes clash with what changed in the project meanwhile.".into(), ask: said.into(), ..Default::default() };
    wake::send_back(chat, &root, "copy", said.into(), news, asked)
}

/// What Gemini has to settle before the changes can come back.
struct Open { why: String, said: String }

const THEN: &str = "Then end your reply with the answer to the user's message.";
async fn bring(chat: &str, reply: &str, copy: &ChatWorktree) -> Result<Option<Open>, String> {
    let _work = crate::update::project_work()?;
    if crate::shell::still_running(chat).is_some() { return Err("A command of this chat still runs in its copy.".into()); }
    if agents::working(chat) != (0, 0) { return Err("A subagent of this chat still works in its copy.".into()); }
    let project = store::chat_project(chat).ok_or("That chat no longer exists.")?;
    let open = |why: String, said| Ok(Some(Open { why, said }));
    let state = match incoming::bring(chat, reply, &project, None, copy).await? {
        Brought::Files { files, left } => State::Back { files, left, commits: copies::name_commits(copy).await? },
        Brought::Branch(branch) => State::Branch { branch },
        Brought::Uncommitted(name) => return open(format!("Not all of them are committed on the branch {name}."), words::uncommitted(&name, THEN)),
        Brought::Marks(files) => return open(words::clash(&files), words::still_open(&files, THEN)),
        Brought::Clash(files) => return open(words::clash(&files), words::settle(&files, THEN)),
    };
    store::set_copy(chat, None)?;
    KEPT.lock().unwrap().remove(chat);
    store::update_chat_kept(chat, |c| { c.reply(reply)?.apart = Some(state); Ok(()) })?.1?;
    ready::drop_folder(copy).await;
    Ok(None)
}

/// For the window: why the changes of a chat are still in its copy.
pub(crate) fn why(chat: &str) -> Option<String> { KEPT.lock().unwrap().get(chat).cloned() }

/// The chat and its copy, when nothing works in it.
fn at_rest(chat: &str) -> Result<(store::Chat, ChatWorktree), String> {
    let copy = store::own_copy(chat).ok_or("This chat has no copy of the project any more.")?;
    if RUN.lock().unwrap().iter().flatten().any(|r| family(r) == chat) { return Err("Gemini still works in this chat. Wait until it is done, or stop it.".into()); }
    Ok((store::chat(chat).filter(|c| c.parent.is_none()).ok_or("That chat no longer exists.")?, copy))
}

/// The user brings the changes back that did not come by themselves. True: they clash, and Gemini goes on to settle that.
#[tauri::command]
pub async fn chat_copy_back(app: AppHandle, webview: tauri::Webview, chat: String) -> Result<bool, String> {
    attach::main_only(&webview)?;
    copy_back(&app, &chat).await
}

pub(crate) async fn copy_back(app: &AppHandle, chat: &str) -> Result<bool, String> {
    let (saved, copy) = at_rest(chat)?;
    let project = saved.project.clone();
    // No reply starts here meanwhile.
    let idle = reserve_workspace(&project, Some(chat))?;
    let reply = saved.messages.iter().rfind(|m| m.role == "gemini").map(|m| m.id.clone()).ok_or("Gemini never answered in this chat.")?;
    let open = bring(chat, &reply, &copy).await;
    drop(idle);
    let result = match open {
        Ok(None) => Ok(false),
        Ok(Some(open)) => {
            KEPT.lock().unwrap().insert(chat.into(), open.why.clone());
            let asked = interaction::Config::of(None, None, saved.permission);
            if goes_back(chat, &open.said, asked) { Ok(true) } else { Err(format!("{} Write to this chat, and Gemini settles that first.", open.why)) }
        }
        Err(e) => Err(e),
    };
    crate::git::emit_chat(app, chat);
    interaction::wake_queue();
    result
}

/// The user deletes a copy with the changes in it.
#[tauri::command]
pub async fn chat_copy_drop(app: AppHandle, webview: tauri::Webview, chat: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    copy_drop(&app, &chat).await
}

pub(crate) async fn copy_drop(app: &AppHandle, chat: &str) -> Result<(), String> {
    let (_, copy) = at_rest(chat)?;
    let _work = crate::update::project_work()?;
    crate::shell::kill_owned(chat);
    crate::tools::checkpoints::forget_workspace(chat, Path::new(&copy.path));
    store::set_copy(chat, None)?;
    KEPT.lock().unwrap().remove(chat);
    let _ = store::update_chat_kept(chat, |c| { if let Some(m) = c.messages.iter_mut().rfind(|m| m.role == "gemini") { m.apart = Some(State::Kept { why: None }); } Ok(()) });
    crate::shell::untell(chat, "copy");
    crate::git::emit_chat(app, chat);
    ready::drop_folder(&copy).await;
    Ok(())
}

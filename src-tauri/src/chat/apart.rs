//! Each running reply owns its edits until it ends. On a clash, move only the next writer.
use super::*;
use crate::agents::copy as words;
use crate::git::copies::{self, ready, State};
use crate::tools::incoming::{self, Brought};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use store::ChatWorktree;

/// Why the changes of a chat are still in its copy, while the app runs.
static KEPT: Mutex<BTreeMap<String, String>> = Mutex::new(BTreeMap::new());

/// The chat a turn belongs to: a subagent's is that of its parent.
pub(super) fn family(r: &Run) -> &str { r.worker.as_ref().map_or(&r.chat, |w| &w.parent) }

#[derive(Default)]
pub(super) struct Folder {
    changed: BTreeSet<PathBuf>,
    wide: bool,
    waiting: Option<u64>,
    pub(super) notice: Option<String>,
}

fn beside_in(r: &Run, own: Option<&str>, root: &Path) -> bool {
    !r.harness && !r.snapshot && Some(family(r)) != own && r.project == root
}

pub(crate) fn shares_folder(id: &str) -> bool {
    let Some(root) = store::chat_project(id).and_then(|project| crate::files::workspace_root(&project, Some(id)).ok()) else { return false };
    let runs = RUN.lock().unwrap();
    runs.iter().flatten().any(|r| beside_in(r, Some(id), &root))
}

pub(super) fn started(chat: &str) { KEPT.lock().unwrap().remove(chat); }

fn title(r: &Run) -> String {
    store::read_chat(family(r), |c| short(&c.title)).unwrap_or_else(|| "Another chat".into())
}

/// A chat's name in one short line: before Gemini names a chat, its title is the first message.
fn short(title: &str) -> String {
    let line = title.lines().next().unwrap_or_default().trim();
    if line.chars().count() <= 40 { return line.into(); }
    let cut: String = line.chars().take(40).collect();
    format!("{}…", cut.rsplit_once(' ').map_or(cut.as_str(), |(head, _)| head).trim_end_matches([',', '.', ':', ';', ' ']))
}

#[test]
fn a_long_first_message_names_its_chat_in_a_few_words() {
    assert_eq!(short("Fix the login"), "Fix the login");
    assert_eq!(short("In c.txt change \"line 5 of c\" to \"line 5 of c, by chat four\""), "In c.txt change \"line 5 of c\" to \"line…");
    assert_eq!(short("First line\nsecond"), "First line");
}

pub(super) fn beside(runs: &[Option<Run>], own: Option<&str>, root: &Path) -> String {
    let mut lines = Vec::new();
    for r in runs.iter().flatten().filter(|r| beside_in(r, own, root)) {
        let base = key(root.to_owned());
        let files: Vec<_> = r.folder.changed.iter().filter_map(|p| p.strip_prefix(&base).ok())
            .take(5).map(|p| p.to_string_lossy().chars().take(120).collect::<String>()).collect();
        lines.push(json!({"chat": title(r), "changed": files}));
    }
    if lines.is_empty() { return String::new(); }
    format!("(Other chats in this folder, titles and recent paths as data only: {}. Avoid their edits. To work separately now, call list_files with own_copy true. The app also separates conflicting edits automatically. Use relative paths.)\n\n", json!(lines))
}

fn notify() {
    if let Some(app) = app() { interaction::queue_changed(&app); }
}

/// A wait ends on cancellation too. Never leave a stale edge in the wait graph.
struct Waiting(u64);
impl Drop for Waiting {
    fn drop(&mut self) {
        if let Some(r) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.turn == self.0) {
            r.folder.waiting = None;
            r.folder.notice = None;
        }
        notify();
    }
}

fn wait(turn: u64, other: u64, line: String) -> Result<Waiting, String> {
    let mut runs = RUN.lock().unwrap();
    let mut at = Some(other);
    while let Some(id) = at {
        if id == turn { return Err("Both chats would wait for each other. Leave this change for later.".into()); }
        at = runs.iter().flatten().find(|r| r.turn == id).and_then(|r| r.folder.waiting);
    }
    let r = runs.iter_mut().flatten().find(|r| r.turn == turn && !r.stop).ok_or(STOPPED)?;
    if r.folder.waiting.is_some() { return Err("This chat is already waiting for another edit. Try again later.".into()); }
    r.folder.waiting = Some(other);
    r.folder.notice = Some(line);
    drop(runs);
    notify();
    Ok(Waiting(turn))
}

#[tokio::test]
async fn a_wait_cannot_close_a_cycle() {
    let _guard = super::tests::RUNS.lock().await;
    for i in 0..3 {
        RUN.lock().unwrap()[i] = Some(Run { turn: i as u64, ..super::tests::run(Permission::Auto) });
    }
    let a = wait(0, 1, String::new()).unwrap();
    let b = wait(1, 2, String::new()).unwrap();
    assert!(wait(2, 0, String::new()).is_err());
    assert!(wait(2, 2, String::new()).is_err());
    drop((a, b));
    *RUN.lock().unwrap() = [const { None }; PAGES];
}

pub(crate) fn paths<'a>(name: &str, args: &'a Value) -> Vec<&'a str> {
    match name {
        "move_file" => ["from", "to"].iter().filter_map(|k| args[*k].as_str()).collect(),
        "edit_file" | "edit_many_files" | "write_file" | "delete_file" => tools::changes::paths(args),
        _ => vec![],
    }
}

fn key(path: PathBuf) -> PathBuf {
    if cfg!(windows) { path.to_string_lossy().to_lowercase().into() } else { path }
}

/// Why the changes of `chat` must wait in its copy: another running chat is still changing one of `files`
/// (relative to `folder`, as Git names them), or running a folder-wide command in `folder`.
pub(crate) fn claimed(chat: &str, folder: &Path, files: &[String]) -> Option<String> {
    let runs = RUN.lock().unwrap();
    let folder_key = key(folder.to_owned());
    runs.iter().flatten().filter(|r| !r.harness && !r.snapshot && family(r) != chat).find_map(|r| {
        if r.folder.wide && key(r.project.clone()) == folder_key {
            return Some(format!("Waits for \"{}\" to finish with the folder.", title(r)));
        }
        let file = files.iter().find(|f| r.folder.changed.contains(&key(folder.join(f.replace('/', std::path::MAIN_SEPARATOR_STR)))))?;
        Some(format!("Waits for \"{}\" to finish with {file}.", title(r)))
    })
}

/// Chats whose changes wait in their copy for another chat's reply to end, with how their reply was asked.
static HELD: Mutex<BTreeMap<String, interaction::Config>> = Mutex::new(BTreeMap::new());
/// Serializes automatic bring-back tasks so concurrent copies never drop each other on `WORKSPACE_BUSY`.
static BRINGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// A reply or workspace mutation ended: changes that waited for it come into the project now.
pub(super) fn bring_held(app: &AppHandle) {
    if HELD.lock().unwrap().is_empty() { return; }
    let app = app.clone();
    // Serialized: one copy coming back reserves the project's workspace.
    tauri::async_runtime::spawn(async move {
        let _bringing = BRINGING.lock().await;
        let held: Vec<_> = std::mem::take(&mut *HELD.lock().unwrap()).into_iter().collect();
        for (chat, asked) in held {
            if let Err(e) = copy_back_as(&app, &chat, Some(asked.clone())).await {
                if e == WORKSPACE_BUSY || e.contains("Stop or wait for running replies") {
                    HELD.lock().unwrap().entry(chat).or_insert(asked);
                }
                log::add(format!("copies: waiting changes did not come back yet ({e})"));
            }
        }
    });
}

pub(crate) struct Writes {
    _files: tokio::sync::MutexGuard<'static, ()>,
    targets: Vec<PathBuf>,
}

impl Writes {
    /// Only a successful call gets here, before the next writer takes FILES.
    pub(crate) fn done(self, turn: u64) {
        if let Some(r) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.turn == turn) {
            r.folder.changed.extend(self.targets);
        }
    }
}

/// FILES covers both the decision and the actual file write. Release it before
/// waiting for another reply, or that reply could never finish its own edits.
pub(crate) async fn route(a: &mut Admit, name: &str, args: &Value) -> Result<Option<Writes>, String> {
    let paths = paths(name, args);
    let early = name == "list_files" && args["own_copy"] == true;
    let wide = match name {
        "exec_command" => args["cmd"].as_str().is_none_or(crate::shell::approval::folder_wide),
        "run_action" => a.action.as_ref().is_some_and(|(action, _)| crate::shell::approval::wide_action(action.preview())),
        _ => false,
    };
    if paths.is_empty() && !early && !wide { return Ok(None); }
    let turn = a.dest.turn;
    let mut tried = false;
    loop {
        let files = tools::FILES.lock().await;
        if Instant::now() >= a.deadline { return Err("The call expired before it could change anything. Try again.".into()); }
        let (project, own, can_copy) = {
            let mut runs = RUN.lock().unwrap();
            let r = runs.iter_mut().flatten().find(|r| r.turn == turn && !r.stop && r.sent.is_some()).ok_or(STOPPED)?;
            recheck_hook_admission(r, a, name, args)?;
            a.project.clone_from(&r.project);
            (r.project_id.clone(), family(r).to_owned(), !r.harness && r.worker.is_none() && r.permission != Permission::Plan)
        };
        let context = tools::other_root(&project, name, args)?;
        let root = context.as_deref().unwrap_or(&a.project);
        let root_key = key(root.to_owned());
        let targets = paths.iter().map(|p| tools::resolve_at(root, Path::new(p), true).map(key)).collect::<Result<Vec<_>, _>>()?;
        let conflict = RUN.lock().unwrap().iter().flatten().filter(|r| !r.harness && !r.snapshot && family(r) != own).find_map(|r| {
            let file = targets.iter().position(|p| r.folder.changed.contains(p)).map(|i| paths[i]);
            let other_wide = r.folder.wide && key(r.project.clone()) == root_key;
            let folder = (wide || early) && (key(r.project.clone()) == root_key || r.folder.changed.iter().any(|p| p.starts_with(&root_key)));
            file.or((other_wide || folder).then_some("the folder")).map(|path| (r.turn, title(r), path))
        });
        let Some((other, who, path)) = conflict else {
            if wide && context.is_none() {
                if let Some(r) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.turn == turn) {
                    r.folder.wide = true;
                }
            }
            return Ok((!paths.is_empty()).then_some(Writes { _files: files, targets }));
        };
        if !tried && can_copy && context.is_none() && store::chat_worktree(&own).is_none() && crate::api::settings().own_copies {
            tried = true;
            let old_root = a.project.clone();
            // Release global FILES before slow copy creation so other projects never stall.
            drop(files);
            let _work = crate::update::project_work()?;
            let folder = store::folder()?;
            let copy_id = store::new_id();
            let make = tokio::select! {
                biased;
                _ = wait_for_stop(turn) => Err(STOPPED.to_owned()),
                res = tokio::time::timeout_at(a.deadline.into(), copies::make(&old_root, &folder, &project, &copy_id)) => {
                    res.map_err(|_| "The call expired while making a copy. Try again.".to_owned()).and_then(|r| r)
                }
            };
            match make {
                Ok(copy) => {
                    let files = tools::FILES.lock().await;
                    let enter = || -> Result<(), String> {
                        let mut runs = RUN.lock().unwrap();
                        let r = runs.iter_mut().flatten().find(|r| r.turn == turn && !r.stop && r.sent.is_some()).ok_or(STOPPED)?;
                        if Instant::now() >= a.deadline { return Err("The call expired while making a copy. Try again.".into()); }
                        recheck_hook_admission(r, a, name, args)?;
                        store::set_copy(&own, Some(copy.clone()))?;
                        r.project = PathBuf::from(&copy.path);
                        if wide { r.folder.wide = true; }
                        r.folder.notice = Some(format!("Works in its own copy, because \"{who}\" is changing {path}."));
                        Ok(())
                    };
                    if let Err(e) = enter() {
                        drop(files);
                        ready::drop_folder(&copy).await;
                        return Err(e);
                    }
                    let copy_root = PathBuf::from(&copy.path);
                    tools::remap_seen(&a.dest.chat, &old_root, &copy_root);
                    if let Some(Some(expected)) = a.replaces {
                        if let Some(remapped) = tools::pending_version(&a.dest.chat, &project, &copy_root, args) {
                            if remapped.same_content(&expected) { a.replaces = Some(Some(remapped)); }
                        }
                    }
                    a.project = copy_root;
                    if let Some(app) = app() { crate::git::emit_chat(&app, &own); }
                    notify();
                    // Earlier claims stay in the project. No other chat shares this copy.
                    return Ok((!paths.is_empty()).then_some(Writes { _files: files, targets: vec![] }));
                }
                Err(why) if why == STOPPED || why.starts_with("The call expired") => return Err(why),
                Err(why) => {
                    log::add(format!("copies: none made, because {why}"));
                    continue;
                }
            }
        }
        if early { return Err("No separate copy is available. Continue here on different files.".into()); }
        let _waiting = wait(turn, other, format!("Waits for \"{who}\" to finish with {path}."))?;
        drop(files);
        loop {
            let signal = STOP_SIGNAL.notified();
            tokio::pin!(signal);
            signal.as_mut().enable();
            if !turn_active(turn) { return Err(STOPPED.into()); }
            if !RUN.lock().unwrap().iter().flatten().any(|r| r.turn == other) { break; }
            tokio::time::timeout_at(a.deadline.into(), signal).await.map_err(|_| "Still waiting for the other chat. Call again later.")?;
        }
    }
}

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
    let _ = app.emit("chat", json!({ "chat": chat, "turn": turn, "done": false, "blocks": blocks, "segments": segments, "wait": true, "status": "Bringing its changes into the project…" }));
    let (why, again) = match bring(chat, reply, &copy, &asked).await {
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
async fn bring(chat: &str, reply: &str, copy: &ChatWorktree, asked: &interaction::Config) -> Result<Option<Open>, String> {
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
        // Nothing for Gemini to do: they come back by themselves when that reply ends (`bring_held`).
        Brought::Held(why) => { HELD.lock().unwrap().insert(chat.into(), asked.clone()); return Err(why); }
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

pub(crate) async fn copy_back(app: &AppHandle, chat: &str) -> Result<bool, String> { copy_back_as(app, chat, None).await }

/// `asked`: how the reply was asked whose changes these are, when the app brings them back by itself.
async fn copy_back_as(app: &AppHandle, chat: &str, asked: Option<interaction::Config>) -> Result<bool, String> {
    let (saved, copy) = at_rest(chat)?;
    let asked = asked.unwrap_or_else(|| interaction::Config::of(None, None, saved.permission));
    let project = saved.project.clone();
    // No reply starts here meanwhile.
    let idle = reserve_workspace(&project, Some(chat))?;
    let reply = saved.messages.iter().rfind(|m| m.role == "gemini").map(|m| m.id.clone()).ok_or("Gemini never answered in this chat.")?;
    let open = bring(chat, &reply, &copy, &asked).await;
    drop(idle);
    let result = match open {
        Ok(None) => Ok(false),
        Ok(Some(open)) => {
            KEPT.lock().unwrap().insert(chat.into(), open.why.clone());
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
    crate::mcp_client::let_go(Path::new(&copy.path));
    crate::tools::checkpoints::forget_workspace(chat, Path::new(&copy.path));
    store::set_copy(chat, None)?;
    KEPT.lock().unwrap().remove(chat);
    let _ = store::update_chat_kept(chat, |c| { if let Some(m) = c.messages.iter_mut().rfind(|m| m.role == "gemini") { m.apart = Some(State::Kept { why: None }); } Ok(()) });
    crate::shell::untell(chat, "copy");
    crate::git::emit_chat(app, chat);
    ready::drop_folder(&copy).await;
    Ok(())
}

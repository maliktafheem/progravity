//! A copy of the project for each subagent that changes files while another one does. git/copies.rs has the Git side.
//! The copy is made just before the subagent starts, and its changes are in the project before anyone hears that it
//! finished. Where they clash with what changed there meanwhile, the subagent settles that in its copy and nothing is
//! written before. One that did not finish keeps its copy: it goes on there, or the user brings the changes back or
//! deletes it.
use super::*;
use crate::git::copies::{self, ready::{self, Got}, State};
use crate::tools::incoming::{self, Brought};
use std::path::Path;
use store::ChatWorktree;

/// What became of its copy, for the user and the chat that started it.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub(super) struct Fate {
    /// The files that came back into the project.
    pub came: Option<Vec<String>>,
    /// Those it changed and that never come back: settings only the user changes, links, files outside the project.
    left: Vec<String>,
    /// Its commits are on this branch.
    branch: Option<String>,
    /// Why its changes are still in its copy.
    kept: Option<String>,
    /// Why it had no copy although others worked at the same time.
    shared: Option<String>,
}

/// Where a job works. `Wait` says what it still needs.
pub(super) enum Place { Project(Option<String>), Copy(ChatWorktree), Wait(String) }

const CHANGES: [&str; 8] = ["edit_file", "edit_many_files", "write_file", "delete_file", "move_file", "save_image", "exec_command", "run_action"];
fn writes(j: &Job) -> bool {
    j.permission != Permission::Plan && !j.reads_only
        && j.definition.as_ref().and_then(|d| d.tools.as_ref()).is_none_or(|tools| tools.iter().any(|t| CHANGES.contains(&t.as_str())))
}

/// It was started with reads_only and has no copy, so the app holds it to that. The user's own words to it end this.
pub(crate) const ONLY_READS: &str = "You were started with reads_only: look, and change no files. If your task needs a change, say in your answer which one.";
pub(crate) fn only_reads(job: &str) -> bool { JOBS.lock().unwrap().list.iter().any(|j| j.id == job && j.reads_only) }

/// Whether another subagent that changes files works beside `job`, or starts with it.
fn needed(job: &Job, at_once: usize) -> bool {
    let g = JOBS.lock().unwrap();
    at_once > 1 && job.project != store::PLAIN && writes(job) && crate::api::settings().own_copies
        && g.list.iter().any(|j| j.id != job.id && j.project == job.project && writes(j) && match j.status {
            Status::Running => true,
            Status::Queued => matches!(order::turn_of(&g, j), order::Turn::Now),
            _ => false,
        })
}

/// Where `job` starts now. One that goes on in its own chat works where it worked before.
pub(super) fn place(job: &Job, goes_on: bool, at_once: usize) -> Place {
    // Its chat cannot go on, but what it did there counts.
    if let Some(copy) = job.chat.as_deref().and_then(store::own_copy) { return Place::Copy(copy); }
    if goes_on { return Place::Project(None); }
    let waits = Place::Wait("Getting its own copy of the project.".into());
    match ready::have(&job.id) {
        Some(Got::Copy(copy)) => return Place::Copy(copy),
        Some(Got::Not(why)) => return Place::Project(Some(why)),
        Some(Got::Making) => return waits,
        None => {}
    }
    if !needed(job, at_once) && !(writes(job) && crate::api::settings().own_copies && chat::apart::shares_folder(&job.parent)) { return Place::Project(None); }
    if JOBS.lock().unwrap().list.iter().filter(|j| j.status == Status::Running).count() >= at_once {
        return Place::Wait(format!("Waiting for a free subagent page ({at_once} at once, see Settings, General)."));
    }
    ready::make(&job.id, &job.project, Some(&job.parent), wake);
    waits
}

/// The job started, with its copy if it has one.
pub(super) fn started(job: &str, shared: Option<String>) {
    ready::taken(job);
    if shared.is_some() { with(job, |f| f.shared = shared); }
}

/// The new chat of a job works in `copy` from now on, and no earlier chat of it does. Called under JOBS.
pub(crate) fn hand_over(chat: &str, copy: &ChatWorktree) -> Result<(), String> {
    store::set_copy(chat, Some(copy.clone()))?;
    for (old, _) in store::copies(|id, _, _| id != chat).into_iter().filter(|(_, c)| c.root == copy.root) { store::set_copy(&old, None)?; }
    Ok(())
}

/// Delete the copies of jobs that will not start.
pub(super) fn tidy() {
    let known: BTreeMap<String, bool> = JOBS.lock().unwrap().list.iter().map(|j| (j.id.clone(), j.status == Status::Queued)).collect();
    ready::tidy(|id| known.get(id).copied().unwrap_or_default());
}

/// When the app starts: copies that no chat has.
pub(crate) async fn sweep() {
    let Ok(data) = store::folder() else { return };
    // An unreadable chat may own any of the folders, even its project may be unknown.
    if store::inspect_chats(|chats, _| chats.iter().any(|c| c.unread_file.is_some() && c.worktree.is_none())) { return; }
    let used = store::copies(|_, _, _| true).into_iter().map(|(_, copy)| PathBuf::from(copy.root)).collect();
    let projects: Vec<_> = store::projects().into_iter().map(|p| (p.id, PathBuf::from(p.path))).collect();
    copies::sweep(&data, &projects, &used).await;
}

fn with(job: &str, change: impl FnOnce(&mut Fate)) {
    let mut g = JOBS.lock().unwrap();
    let Some(i) = g.list.iter().position(|j| j.id == job) else { return };
    change(g.list[i].copy.get_or_insert_default());
    let _ = save(&g); // The copy itself is what counts.
    emit(&g.list[i]);
}

/// For a subagent that starts in a copy.
pub(super) fn told(copy: &ChatWorktree) -> String {
    format!("\n(You work in your own copy of the project, {}, with its files as they were when you started, uncommitted changes included. Other subagents work in theirs at the same time. \
When you finish, the app brings your changed files into the project: do not copy files there yourself, and use paths relative to your folder. \
Files that Git ignores stay in the copy and are deleted with it, and so are commands you leave running. node_modules and virtual environments are those of the project: install or remove packages only if that is your task. \
A commit does not reach the project, only its files do. If your task asks for a pull request, make a branch of your own and commit everything there: then your work stays on that branch.)", copy.path)
}
/// For one that goes on after its changes came back.
pub(super) const BACK: &str = "\n(The files you changed in your copy are in the project folder now, and you work there from here on.)";

pub(crate) fn list(files: &[String]) -> String {
    const SHOWN: usize = 30;
    let more = files.len().saturating_sub(SHOWN);
    format!("{}{}", files.iter().take(SHOWN).map(String::as_str).collect::<Vec<_>>().join(", "), if more > 0 { format!(" and {more} more") } else { String::new() })
}

const THEN: &str = "Then make update_plan with every step completed your last tool call and answer for the whole task, not only for this reply: that chat gets this answer alone.";
pub(crate) fn settle(files: &[String], then: &str) -> String {
    format!("While you worked in your copy, the project changed in the same places as you did: {}. Nothing of yours is in the project yet. Your copy now has the project as it is, with your changes in it. \
Where both sides changed the same lines, the file has both: from <<<<<<< worktree/project to ======= the project's, from there to >>>>>>> worktree/subagent yours. A file without such marks was deleted on one side: decide whether it stays. \
Settle each file so that both changes keep their purpose, leave no mark, and run your checks again. {then}", list(files))
}
pub(crate) fn still_open(files: &[String], then: &str) -> String { format!("These files still have the marks of a clash: {}. Settle them so that both changes keep their purpose, and leave no <<<<<<<, ======= or >>>>>>> line of it. {then}", list(files)) }
pub(crate) fn uncommitted(branch: &str, then: &str) -> String {
    format!("You work on the branch {branch} in your copy, and some of your files are not committed there. What is on a branch stays on it, and the rest would be lost with the copy. \
Commit what belongs to the branch. If your work belongs in the project folder instead, run git switch --detach. {then}")
}

/// A subagent's reply ended. When its task is finished, its changes come into the project before `finished` tells
/// anyone. Some: it has to go on, for the user's hooks (`said`) or because its changes clash.
pub(crate) async fn come_back(w: &chat::Worker, chat: &str, reply: &str, o: &Outcome, said: Option<Back>) -> Option<Back> {
    let Some(copy) = store::own_copy(chat) else { return said };
    if o.error.is_some() || o.stopped || o.crashed { return said; }
    let (work, can) = store::read_chat(chat, |c| (chat::work(&c.messages), chat::can_go_on(c))).unwrap_or_default();
    let over = JOBS.lock().unwrap().list.iter().find(|j| j.id == w.job).is_some_and(|j|
        !j.cancel && outlook(j, &work, false) == Next::Done && !(can && (!j.said.is_empty() || said.is_some() && j.sent_back < crate::hooks::SENT_BACK)));
    if !over { return said; }
    match bring(&w.job, chat, reply, copy).await {
        Ok(None) => said,
        Ok(Some(text)) => Some(Back { text, clash: true }),
        Err(why) => { with(&w.job, |f| f.kept = Some(why)); said }
    }
}

/// Bring the changes of a copy into the project and delete it. Some: what the subagent has to settle there first.
async fn bring(job: &str, chat: &str, reply: &str, copy: ChatWorktree) -> Result<Option<String>, String> {
    let _work = crate::update::project_work()?;
    let (project, parent) = JOBS.lock().unwrap().list.iter().find(|j| j.id == job).map(|j| (j.project.clone(), j.parent.clone())).ok_or("This subagent is gone.")?;
    if crate::shell::still_running(chat).is_some() {
        crate::shell::kill_owned(chat);
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let fate = match incoming::bring(chat, reply, &project, Some(&parent), &copy).await? {
        Brought::Files { files, left } => Fate { came: Some(files), left, ..Default::default() },
        Brought::Branch(name) => Fate { branch: Some(name), ..Default::default() },
        Brought::Uncommitted(name) => return Ok(Some(uncommitted(&name, THEN))),
        Brought::Marks(files) => return Ok(Some(still_open(&files, THEN))),
        Brought::Clash(files) => { with(job, |_| {}); return Ok(Some(settle(&files, THEN))); }
        // Only a chat's own changes wait for another chat (incoming::bring).
        Brought::Held(why) => return Err(why),
    };
    store::set_copy(chat, None)?;
    with(job, |f| *f = fate);
    ready::drop_folder(&copy).await;
    Ok(None)
}

/// A job ended without finishing its task. A copy without a change goes, any other waits for the user.
pub(super) fn after_end(j: &Job) {
    if j.status.active() || j.paused { return; }
    let Some((chat, copy)) = j.chat.as_ref().and_then(|c| Some((c.clone(), store::own_copy(c)?))) else { return };
    let id = j.id.clone();
    tauri::async_runtime::spawn(async move {
        if copies::changed(&copy).await != Ok(false) { return; }
        // It went on meanwhile.
        if !JOBS.lock().unwrap().list.iter().any(|j| j.id == id && !j.status.active()) || store::set_copy(&chat, None).is_err() { return; }
        with(&id, |f| *f = Fate::default());
        ready::drop_folder(&copy).await;
    });
}

pub(crate) fn clash(files: &[String]) -> String { format!("They clash with the project in {}.", list(files)) }

/// A finished one whose changes could not be settled after all tries.
pub(super) fn gave_up(j: &mut Job) {
    let clashed = j.chat.as_deref().and_then(store::own_copy).unwrap_or_default().clashed;
    j.copy.get_or_insert_default().kept = Some(if clashed.is_empty() { "They are not committed on its branch.".into() } else { clash(&clashed) });
}

/// What the app knows of the copy, for the chat that started the subagent.
pub(super) fn recorded(j: &Job) -> Option<String> {
    let f = j.copy.clone().unwrap_or_default();
    if let Some(name) = &f.branch { return Some(format!("It worked in its own copy of the project, on the branch {name}. Its commits are on that branch and not in the project folder.")); }
    if let Some(came) = &f.came {
        let left = if f.left.is_empty() { String::new() } else { format!(" These did not, because only the user changes such files: {}.", list(&f.left)) };
        return Some(if came.is_empty() { format!("It worked in its own copy of the project and changed no file there that the project gets.{left}") }
            else { format!("It worked in its own copy of the project, and its changes are in the project folder now.{left}") });
    }
    j.chat.as_deref().and_then(store::own_copy)?;
    Some(format!("Its changes are NOT in the project folder. They are in its own copy.{} The user can bring them back or delete the copy in the subagent's view.", f.kept.map(|why| format!(" {why}")).unwrap_or_default()))
}

/// The same for the window.
pub(super) fn shown(j: &Job) -> Option<State> {
    let f = j.copy.clone().unwrap_or_default();
    if let Some(copy) = j.chat.as_deref().and_then(store::own_copy) {
        return Some(if j.status.active() || j.paused { State::Works { settles: copy.clashed } } else { State::Kept { why: f.kept } });
    }
    if let Some(branch) = f.branch { return Some(State::Branch { branch }); }
    if let Some(files) = f.came { return Some(State::Back { files, left: f.left, commits: None }); }
    f.shared.map(|why| State::Shared { why })
}

/// The job, its chat and its copy, when it does not run.
fn at_rest(parent: &str, handle: &str) -> Result<(String, String, ChatWorktree), String> {
    let g = JOBS.lock().unwrap();
    let j = g.list.iter().find(|j| j.parent == parent && j.handle == handle).ok_or_else(|| format!("No subagent {handle} in this chat."))?;
    if j.status.active() { return Err("This subagent still works. Stop it first.".into()); }
    let chat = j.chat.clone().ok_or("This subagent has no copy.")?;
    let copy = store::own_copy(&chat).ok_or("This subagent has no copy any more.")?;
    Ok((j.id.clone(), chat, copy))
}

/// The user brings the changes of a subagent back that did not do it itself. True: they clash, and it goes on to settle that.
#[tauri::command]
pub async fn agents_bring_back(webview: tauri::Webview, chat: String, handle: String) -> Result<bool, String> {
    crate::attach::main_only(&webview)?;
    bring_back(&chat, &handle).await
}

pub(crate) async fn bring_back(parent: &str, handle: &str) -> Result<bool, String> {
    let (job, own, copy) = at_rest(parent, handle)?;
    let reply = store::read_chat(&own, |c| c.messages.iter().rev().find(|m| m.role == "gemini").map(|m| m.id.clone())).flatten().ok_or("This subagent never answered.")?;
    let Some(text) = bring(&job, &own, &reply, copy).await? else { return Ok(false) };
    if !worker_relay_configured() { return Err("Its changes clash with the project, and it needs the stable address to settle that. Set it up in Settings, Connection.".into()); }
    if !store::chat(&own).as_ref().is_some_and(chat::can_go_on) { return Err("Its changes clash with the project, and its chat cannot go on to settle that. Open its folder to take what you need.".into()); }
    let now = store::chat(parent).ok_or("That chat no longer exists.")?.permission;
    let mut g = JOBS.lock().unwrap();
    let i = g.list.iter().position(|j| j.id == job && !j.status.active()).ok_or("This subagent works again.")?;
    let before = g.list[i].clone();
    again(&mut g.list[i], now);
    (g.list[i].back, g.list[i].sent_back) = (Some(text), 1);
    if let Some(f) = &mut g.list[i].copy { f.kept = None; }
    if let Err(e) = save(&g) { g.list[i] = before; return Err(e); }
    crate::shell::untell(parent, &news_id(&job));
    emit(&g.list[i]);
    drop(g);
    wake();
    Ok(true)
}

/// The user deletes a copy with the changes in it.
#[tauri::command]
pub async fn agents_drop_copy(webview: tauri::Webview, chat: String, handle: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    drop_copy(&chat, &handle).await
}

pub(crate) async fn drop_copy(parent: &str, handle: &str) -> Result<(), String> {
    let (job, own, copy) = at_rest(parent, handle)?;
    let _work = crate::update::project_work()?;
    crate::shell::kill_owned(&own);
    crate::tools::checkpoints::forget_workspace(&own, Path::new(&copy.path));
    store::set_copy(&own, None)?;
    with(&job, |f| *f = Fate::default());
    ready::drop_folder(&copy).await;
    Ok(())
}

/// Before chats go: none of their subagents may lose changes. Returns the copies, which no chat has from then on.
pub(crate) async fn leaving(wanted: impl Fn(&str, &str, &str) -> bool) -> Result<Vec<ChatWorktree>, String> {
    let all = store::copies(wanted);
    for (chat, copy) in &all {
        // One whose folder is gone has nothing to lose.
        if Path::new(&copy.root).exists() && copies::changed(copy).await? {
            return Err(match store::chat(chat).filter(|c| c.parent.is_none()) {
                Some(c) => format!("The changes of the chat \"{}\" are still in its own copy and not in the project. Open it, then bring them back or delete the copy.", c.title),
                None => "A subagent's changes are still in its own copy and not in the project. Open that subagent, then bring them back or delete the copy.".into(),
            });
        }
    }
    for (chat, _) in &all { store::set_copy(chat, None)?; }
    Ok(all.into_iter().map(|(_, copy)| copy).collect())
}

pub(crate) async fn gone(copies: Vec<ChatWorktree>) { for copy in &copies { ready::drop_folder(copy).await; } }

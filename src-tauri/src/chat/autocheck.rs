//! The project's automatic check: a named action (actions.rs) that the app runs by itself once Gemini has changed files
//! and ended its reply. When it fails, its output goes to Gemini as the chat's next message (wake.rs), up to
//! [`FIXES`] times without a word of the user, and it runs again after each of those replies.
//!
//! The user picks the action in Settings, which allows exactly that action. Once the action or a file it reads changed,
//! it runs again only after the user allowed it anew, as when Gemini calls it (`Approval::Granted`).
use super::interaction::Config;
use super::*;
use super::wake::News;
use crate::{actions, checks, files, notifications::{self, Event}, shell};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

const FIXES: u32 = 3;
/// For an action without a time limit of its own: nobody watches this run.
const LIMIT_MS: u64 = 30 * 60_000;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Running,
    Passed,
    Failed,
    /// By the user, by a new message, or by the end of the app.
    Stopped,
    /// The action changed since the user allowed it, or cannot start.
    Refused,
}

/// The check that ran after a reply, for the thread.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Checked {
    /// The action's name.
    pub name: String,
    pub state: State,
    /// Its saved result (checks.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// How it failed, or why it did not run.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub why: String,
    /// Gemini goes on with the failure: the how-manieth time in a row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<u32>,
    /// Only a refused action that could be fingerprinted can be approved here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
}

#[derive(Default)]
struct Work {
    /// Gemini changed files since the check last ran to its end.
    dirty: bool,
    files: BTreeSet<String>,
    shared: bool,
    run: Option<Running>,
}

struct Running {
    project: String,
    name: String,
    reply: String,
    session: Option<shell::Checking>,
    /// A new message took over: its reply is checked instead.
    over: bool,
    /// A goal's required check, which need not be the project's automatic one.
    goal: bool,
}

/// Held only for a moment. Nothing but the command registry is locked under it.
static WORK: Mutex<BTreeMap<String, Work>> = Mutex::new(BTreeMap::new());

/// A reply of the chat, or of one of its subagents, ended with these steps.
pub(super) fn worked(chat: &str, steps: &[Value]) {
    let picked = || store::chat_project(chat).and_then(|id| store::project(&id)).is_some_and(|p| p.auto_check.is_some());
    let files: Vec<_> = steps.iter().filter(|s| s["ok"] == true && s["args"]["context_folder"].is_null())
        .flat_map(|s| apart::paths(s["name"].as_str().unwrap_or_default(), &s["args"])).map(normal).collect();
    if !files.is_empty() && picked() {
        let mut work = WORK.lock().unwrap();
        let w = work.entry(chat.into()).or_default();
        w.dirty = true;
        w.files.extend(files);
    }
}

/// What is to run once the reply has ended.
pub(super) struct Due { chat: String, reply: String, name: String, asked: Config }

/// Whether the check follows this reply. Asked before the reply counts as ended, so that a goal and the notices wait for
/// it. Not while anything else will bring the chat on: its last reply is the one to check.
pub(super) fn due(chat: &str, reply: &str) -> Option<Due> {
    let asked = RUN.lock().unwrap().iter().flatten().find(|r| r.chat == chat && !r.stop && !r.harness && !r.snapshot
        && r.worker.is_none() && r.permission != Permission::Plan).map(Config::from)?;
    if !WORK.lock().unwrap().get(chat).is_some_and(|w| w.dirty && w.run.is_none()) { return None; }
    let shared = apart::shares_folder(chat);
    let c = store::chat(chat)?;
    let project = store::project(&c.project)?;
    let name = project.auto_check?;
    if c.input.has_pending() || shell::background_chats().contains(chat) || shell::news().contains_key(chat) { return None; }
    {
        let mut work = WORK.lock().unwrap();
        let w = work.get_mut(chat)?;
        w.shared = shared;
        w.dirty = false;
        w.run = Some(Running { project: project.id, name: name.clone(), reply: reply.into(), session: None, over: false, goal: false });
    }
    save(chat, reply, Checked { name: name.clone(), state: State::Running, id: None, why: String::new(), fix: None, fingerprint: None });
    Some(Due { chat: chat.into(), reply: reply.into(), name, asked })
}

fn normal(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.trim_start_matches("./");
    if cfg!(windows) { path.to_lowercase() } else { path.to_owned() }
}

/// Shared checks still report the real exit status. Only diagnostics naming
/// our paths may be shown or sent back for a repair.
pub(crate) fn own_output(chat: &str, output: &mut String) -> bool {
    let shared = apart::shares_folder(chat);
    let work = WORK.lock().unwrap();
    let Some(w) = work.get(chat).filter(|w| (shared || w.shared) && w.run.as_ref().is_some_and(|r| !r.goal)) else { return false };
    *output = output.lines().filter(|line| {
        let line = normal(line);
        w.files.iter().any(|file| !file.is_empty() && line.match_indices(file).any(|(at, _)| {
            let boundary = |c: char| !c.is_alphanumeric() && !"._-/".contains(c);
            line[..at].chars().next_back().is_none_or(boundary) && line[at+file.len()..].chars().next().is_none_or(boundary)
        }))
    }).collect::<Vec<_>>().join("\n");
    true
}

#[test]
fn shared_diagnostics_name_the_exact_file() {
    let chat = "diagnostic-filter";
    WORK.lock().unwrap().insert(chat.into(), Work { shared: true, files: BTreeSet::from(["src/a.rs".into()]),
        run: Some(Running { project: String::new(), name: String::new(), reply: String::new(), session: None, over: false, goal: false }), ..Default::default() });
    let mut text = "src/a.rs:4: error\nsrc/a.rs.bak:3\nsrc/b.rs:1\nother/src/a.rs\nsrc\\a.rs(5): error".to_owned();
    assert!(own_output(chat, &mut text));
    forget(chat);
    assert_eq!(text, "src/a.rs:4: error\nsrc\\a.rs(5): error");
}

/// The chats whose check runs or is about to: more may come of it by itself.
pub(crate) fn chats() -> BTreeSet<String> {
    WORK.lock().unwrap().iter().filter(|(_, w)| w.run.is_some()).map(|(id, _)| id.clone()).collect()
}

/// The names of checks that are about to run in this project, for a goal that waits for its required check.
pub(crate) fn starting(project: &str) -> Vec<String> {
    WORK.lock().unwrap().values().filter_map(|w| w.run.as_ref()).filter(|r| r.project == project && !r.over).map(|r| r.name.clone()).collect()
}

/// The check behind the reply still runs.
pub(crate) fn runs(reply: &str) -> bool { WORK.lock().unwrap().values().any(|w| w.run.as_ref().is_some_and(|r| r.reply == reply)) }

/// A new message starts in the chat. What it changes would spoil the result, so its own reply is checked.
pub(super) fn cancel(chat: &str) {
    if let Some(run) = WORK.lock().unwrap().get_mut(chat).and_then(|w| w.run.as_mut()) {
        run.over = true;
        if let Some(session) = &run.session { session.stop(); }
    }
}

pub(crate) fn forget(chat: &str) {
    cancel(chat);
    WORK.lock().unwrap().remove(chat);
}

fn save(chat: &str, reply: &str, checked: Checked) { save_or_clear(chat, reply, Some(checked)); }

fn save_or_clear(chat: &str, reply: &str, checked: Option<Checked>) {
    // A reply that was taken back meanwhile has nothing to show.
    let _ = store::update_chat_kept(chat, |c| { c.reply(reply)?.auto_check = checked.clone(); Ok(()) });
    if let Some(app) = app() { let _ = app.emit_to("main", "chat-check", json!({ "chat": chat, "reply": reply, "check": checked })); }
}

enum End {
    /// The files are as a check of the app found them: it passed.
    Before(String),
    Refused(String),
    Changed(String, String),
    Over(shell::Ended),
}

/// Runs the check that [`WORK`] holds for the reply. With it: how it failed, and whether a new message took over.
async fn result(chat: &str, reply: &str, name: &str) -> (Checked, Option<shell::Ended>, bool) {
    let end = check(chat, reply, name).await.unwrap_or_else(End::Refused);
    let over = WORK.lock().unwrap().get(chat).and_then(|w| w.run.as_ref()).is_none_or(|r| r.over);
    let checked = |state, why: String, id| Checked { name: name.into(), state, id, why, fix: None, fingerprint: None };
    match end {
        _ if over => (checked(State::Stopped, "a new message went out".into(), None), None, true),
        End::Before(id) => (checked(State::Passed, String::new(), Some(id)), None, false),
        End::Refused(why) => (checked(State::Refused, why, None), None, false),
        End::Changed(why, key) => (Checked { fingerprint: Some(key), ..checked(State::Refused, why, None) }, None, false),
        End::Over(end) if end.stopped => (checked(State::Stopped, String::new(), Some(end.check)), None, false),
        // It says nothing about the files as they are now.
        End::Over(shell::Ended { unverified: Some(why), check, .. }) => (checked(State::Stopped, why, Some(check)), None, false),
        End::Over(end) if end.how.is_empty() => (checked(State::Passed, String::new(), Some(end.check)), None, false),
        End::Over(end) if end.unrelated => (checked(State::Failed, "No diagnostic named a file changed by this chat.".into(), Some(end.check)), None, false),
        End::Over(end) => (checked(State::Failed, end.how.clone(), Some(end.check.clone())), Some(end), false),
    }
}

/// `dirty`: the next reply is checked, whatever it does.
fn ended(chat: &str, dirty: bool) {
    if let Some(work) = WORK.lock().unwrap().get_mut(chat) {
        (work.run, work.dirty) = (None, work.dirty || dirty);
        if !work.dirty { work.files.clear(); }
    }
}

pub(super) async fn run(app: AppHandle, due: Due) {
    let Due { chat, reply, name, asked } = due;
    let (mut checked, failed, over) = result(&chat, &reply, &name).await;
    let mut notice = match checked.state {
        _ if over => None,
        State::Stopped if checked.why.is_empty() => None,
        State::Stopped | State::Refused => Some(Event::Waits),
        _ => Some(Event::Finished),
    };
    if let Some(end) = failed {
        let nth = wake::fixes(&chat);
        let goes = nth <= FIXES && crate::api::settings().wake_chats;
        checked.fix = goes.then_some(nth);
        notice = (!goes).then_some(Event::CheckFailed);
        let text = format!("The check {name} failed: {}.", end.how);
        let output = if end.tail.is_empty() { String::new() } else { format!("\nLast output\n{}", end.tail) };
        let news = goes.then(|| News { text: text.clone(), output: end.tail, ask: ASK.into(), ..Default::default() });
        if let Ok(root) = root_of(&chat) {
            shell::tell(&chat, &root, ID, format!("{text} The app ran it by itself after your last reply.{output}{}", end.recall), news, asked);
        }
    }
    save(&chat, &reply, checked);
    ended(&chat, over);
    match notice {
        Some(Event::Finished) => finished_notice(&app, &chat, &reply),
        Some(event) => notifications::show(&app, &chat, event),
        None => {}
    }
    interaction::wake_queue();
}

/// Whether this check has the chat's place in [`WORK`] now. Err: the goal's check has no reply to run for any more.
fn claim(chat: &str, reply: &str, name: &str) -> Result<bool, String> {
    let c = store::chat(chat).ok_or("That chat no longer exists.")?;
    if c.permission == Some(Permission::Plan) { return Err("Plan mode runs no checks.".into()); }
    // Held to the end: a message that starts later finds the run and stops it.
    let runs = RUN.lock().unwrap();
    if c.messages.last().is_none_or(|m| m.id != reply) || c.input.has_pending() || shell::news().contains_key(chat)
        || runs.iter().flatten().any(|r| r.chat == chat) {
        return Err("The chat went on since.".into());
    }
    let mut work = WORK.lock().unwrap();
    let work = work.entry(chat.into()).or_default();
    if work.run.is_some() { return Ok(false); }
    work.run = Some(Running { project: c.project.clone(), name: name.into(), reply: reply.into(), session: None, over: false, goal: true });
    // It is the project's automatic check as well: that one has had its run.
    if store::project(&c.project).is_some_and(|p| p.auto_check.as_deref() == Some(name)) { work.dirty = false; }
    Ok(true)
}

/// A goal's required check, once Gemini said in `reply` that the goal is met: the app runs it, so that no reply is
/// spent on it. The goal decides on the result, and brings a failure along with its next step.
pub(super) async fn for_goal(chat: &str, reply: &str, name: &str) -> Result<Value, String> {
    // The project's automatic check goes first. When it fails, Gemini goes on with that.
    while !claim(chat, reply, name)? { tokio::time::sleep(Duration::from_millis(300)).await; }
    save(chat, reply, Checked { name: name.into(), state: State::Running, id: None, why: String::new(), fix: None, fingerprint: None });
    let (checked, failed, over) = result(chat, reply, name).await;
    let came = json!({ "state": checked.state, "why": checked.why,
        "output": failed.as_ref().map(|end| end.tail.as_str()).unwrap_or_default(), "recall": failed.as_ref().map(|end| end.recall.trim()).unwrap_or_default() });
    // One that could not run says nothing about the reply: Gemini runs it, and the user is asked as for any step.
    save_or_clear(chat, reply, (checked.state != State::Refused).then_some(checked));
    ended(chat, over);
    interaction::wake_queue();
    Ok(came)
}

#[tauri::command]
pub async fn chat_goal_check(webview: tauri::Webview, chat: String, reply: String, name: String) -> Result<Value, String> {
    attach::main_only(&webview)?;
    for_goal(&chat, &reply, &name).await
}

/// The user starts a goal that this check must pass, which allows it as the form showed it: the app runs it by itself.
#[tauri::command(async)]
pub fn goal_check_allow(webview: tauri::Webview, project: String, chat: Option<String>, name: String, fingerprint: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    actions::allow(&project, &files::workspace_root(&project, chat.as_deref())?, &name, &fingerprint)
}

const ID: &str = "auto-check";
const ASK: &str = "Find what in your changes makes the check fail, fix it and end your reply: the app then runs the check again by itself. \
Never weaken, skip or delete a test to make it pass. When the failure has nothing to do with this task, say so and leave it.";

fn root_of(chat: &str) -> Result<PathBuf, String> {
    let project = store::chat_project(chat).ok_or("The chat no longer exists.")?;
    files::workspace_root(&project, Some(chat))
}

/// Err: why it could not run, for the thread.
async fn check(chat: &str, reply: &str, name: &str) -> Result<End, String> {
    // Gemini, or a goal, ran it already, and nothing changed since.
    if let Some(id) = checks::passed(chat, name).await { return Ok(End::Before(id)); }
    let (project, root, action) = (store::chat_project(chat).ok_or("the chat is gone")?, root_of(chat)?, name.to_owned());
    let at = root.clone();
    let prepared = tokio::task::spawn_blocking(move || actions::prepare(project, &at, &action)).await.map_err(|e| e.to_string())??;
    if !prepared.granted() {
        let changes: Vec<_> = prepared.preview()["changes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        return Ok(End::Changed(changes.join("\n"), prepared.check_fingerprint()));
    }
    let session = shell::run_check(&prepared, chat, reply, &root, LIMIT_MS).await?;
    let id = session.check_id();
    {
        let mut work = WORK.lock().unwrap();
        match work.get_mut(chat).and_then(|w| w.run.as_mut()).filter(|r| r.reply == reply) {
            Some(run) => {
                run.session = Some(session.clone());
                if run.over { session.stop(); }
            }
            None => session.stop(),
        }
    }
    save(chat, reply, Checked { name: name.into(), state: State::Running, id: Some(id), why: String::new(), fix: None, fingerprint: None });
    Ok(End::Over(session.ended().await))
}

/// Check under the turn admission lock, after the potentially slow workspace snapshot.
pub(crate) fn admit(chat: &str, reply: &str, project: &str, root: &std::path::Path) -> Result<(), String> {
    let selected = store::project(project).and_then(|p| p.auto_check);
    let current = store::glance(chat, |c| c.project == project && c.permission != Some(Permission::Plan)
        && c.messages.last().is_some_and(|m| m.id == reply && m.undone.is_empty()));
    let valid = WORK.lock().unwrap().get(chat).and_then(|w| w.run.as_ref()).is_some_and(|r|
        !r.over && r.project == project && r.reply == reply && (r.goal || selected.as_ref() == Some(&r.name)));
    if !valid || current != Some(true) || workspace_mutating(project) || RESTARTING.load(Ordering::Relaxed) || root_of(chat)? != root {
        return Err("The chat or its automatic check changed before the check started.".into());
    }
    Ok(())
}

/// The user picks the project's automatic check, which allows this exact action, or none.
#[tauri::command(async)]
pub fn project_auto_check(webview: tauri::Webview, project: String, name: Option<String>, fingerprint: Option<String>) -> Result<store::Project, String> {
    attach::main_only(&webview)?;
    if let Some(name) = &name { actions::allow(&project, &files::project_root(&project)?, name, fingerprint.as_deref().ok_or("Review the action again.")?)?; }
    store::set_auto_check(&project, name)
}

/// The user read what changed about the check and allows it as it is now. It runs for the chat's last reply.
#[tauri::command(async)]
pub fn chat_check_allow(app: AppHandle, webview: tauri::Webview, chat: String, reply: String, fingerprint: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    let due = again(&chat, &reply, &fingerprint)?;
    tauri::async_runtime::spawn(run(app, due));
    Ok(())
}

pub(super) fn again(chat: &str, reply: &str, fingerprint: &str) -> Result<Due, String> {
    let runs = RUN.lock().unwrap();
    let c = store::chat(chat).ok_or("That chat no longer exists.")?;
    let last = c.messages.last().filter(|m| m.id == reply).ok_or("The chat went on since. The check runs after the next reply that changes files.")?;
    if runs.iter().flatten().any(|r| r.chat == chat) { return Err("Gemini is working in this chat.".into()); }
    let project = store::project(&c.project).ok_or("This project is no longer in the app.")?;
    let name = project.auto_check.ok_or("This project has no automatic check any more.")?;
    if c.permission == Some(Permission::Plan) || c.parent.is_some() || c.harness_run.is_some() || !last.undone.is_empty()
        || !last.auto_check.as_ref().is_some_and(|a| a.state == State::Refused && a.name == name && a.fingerprint.as_deref() == Some(fingerprint)) {
        return Err("This check is no longer waiting for approval. Review it in Settings, Actions.".into());
    }
    if chats().contains(chat) { return Err("The check runs already.".into()); }
    actions::allow(&project.id, &root_of(chat)?, &name, fingerprint)?;
    let model = last.receipt.as_ref().and_then(|r| r.attempts.last()).and_then(|a| a.model.clone());
    let asked = Config { level: model.as_ref().and_then(|m| m.level.clone()), mode: model.map(|m| m.mode), permission: c.permission };
    let mut work = WORK.lock().unwrap();
    let work = work.entry(chat.into()).or_default();
    if work.run.is_some() { return Err("The check runs already.".into()); }
    (work.dirty, work.run) = (false, Some(Running { project: project.id, name: name.clone(), reply: reply.into(), session: None, over: false, goal: false }));
    Ok(Due { chat: chat.into(), reply: reply.into(), name, asked })
}

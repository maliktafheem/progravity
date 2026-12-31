//! Chat turns. One turn at a time per engine page (the main page for the user's chats,
//! extra pages for other chats and subagents):
//! save the user's message, send it with the chat's continuation data through the hollow host
//! (gemini/hollow.rs), answer Gemini's cards, then stream the reply to the UI and save it. Google
//! sends no chat ID: a tool call belongs to the running turn whose stream announced it (binding.rs).
use crate::{agent_files, agents, attach, connect, gemini::{self, FilterOpen, Page, PAGES}, log, startup, store, tools};
use serde_json::{json, Value};
use std::{
    path::PathBuf,
    sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering}, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager};

pub mod interaction;
pub mod handoff;
pub(crate) mod recall;
pub(crate) mod bin;
mod thought;
pub(crate) mod aside;
pub(crate) mod search;
mod reply_trace;
pub(crate) mod report;
mod snapshot;
mod chosen;
pub(crate) mod late;
pub(crate) mod apart;
mod made;
pub(crate) mod goal;
pub(crate) mod autocheck;
pub(crate) mod beside;
pub(crate) mod noticed;
pub(crate) mod wake;
pub(crate) mod journal;
pub(crate) mod receipt;
pub(crate) mod standing;
#[cfg(test)]
mod scenarios;
mod policy;
pub(crate) mod rounds;
mod bang;
mod retry;
mod hollow_turn;
#[cfg(test)]
pub mod tests;
pub use policy::*;
pub use bang::*;
pub(crate) use retry::*;
pub(crate) use hollow_turn::*;

static APP: OnceLock<AppHandle> = OnceLock::new();

struct Run {
    harness: bool,
    snapshot: bool,
    confirmed_media: Option<String>,
    /// Unique per turn, so a late call's result never lands in a later turn.
    turn: u64,
    queued_id: Option<String>,
    /// The chat's project in the store (`project` is its canonical folder).
    project_id: String,
    /// The chat's project folder (canonical). Calls admitted in this turn run here.
    project: PathBuf,
    chat: String,
    tools: Vec<Value>,
    trace: reply_trace::Trace,
    stop: bool,
    page_failed: bool,
    /// Image links this reply showed while it streamed (before the reply ends and they are saved).
    generated: Vec<String>,
    /// The prompt of this turn is on its way to Gemini. Google sends no chat id and opens a new
    /// MCP session for every call, so a call is tied to a turn by time only: before this, a call
    /// can only be left over from an earlier chat, and is refused.
    sent: Option<Instant>,
    folder: apart::Folder,
    permission: Permission,
    permission_version: u64,
    /// The reply this turn writes to; tool events are saved there as they happen.
    msg: String,
    /// A tool was refused by the mode this turn, so an answer that says it could not do
    /// something is expected, not a sign of missing tools.
    blocked: bool,
    /// Write and shell calls waiting for the user, oldest first (calls no Allow covers).
    asks: Vec<Ask>,
    /// What each tool call returned to Gemini, to hand back if its answer ignores them.
    results: Vec<String>,
    /// The model and thinking level asked for ({ mode, level }); None keeps Gemini's own.
    choice: Option<Value>,
    /// The model and thinking level Gemini showed after they were set.
    seen: Option<(String, String)>,
    /// A prompt of this turn was given to Gemini at least once (it may have reached Gemini).
    ever_sent: bool,
    /// A subagent's turn: its job and the parent chat that started it (agents.rs).
    worker: Option<Worker>,
    gate: Option<interaction::Gate>,
    /// Why the last question or plan card could not open. The card is allowed without a grant,
    /// so Gemini's call receives this reason and can retry instead of reading a refusal.
    card_error: Option<String>,
    question_keys: std::collections::HashSet<String>,
    has_input: bool,
    steering: bool,
    /// What the conversation knows of being the project's main chat once this turn is through (main_chat.rs).
    main_told: Option<String>,
    /// The instructions and notes the conversation has once this turn is through (noticed.rs).
    context_told: Option<noticed::Known>,
    rounds: rounds::Rounds,
}

/// A subagent turn belongs to a job of its parent chat.
#[derive(Clone, Debug, PartialEq)]
pub struct Worker {
    pub job: String,
    /// "agent-1": how the user and Gemini know it.
    pub handle: String,
    pub parent: String,
    pub tools: Option<Vec<String>>,
    /// Its turn starts with so many of the messages that the user wrote to it (agents/words.rs).
    pub said: usize,
    /// The copy of the project it works in (agents/copy.rs).
    pub copy: Option<store::ChatWorktree>,
}

/// The turn that runs for a subagent, if one does.
pub(crate) fn worker_turn(job: &str) -> Option<u64> {
    RUN.lock().unwrap().iter().flatten().find(|r| r.worker.as_ref().is_some_and(|w| w.job == job)).map(|r| r.turn)
}

/// The user wrote to a subagent: if a turn runs for it, its next step brings that.
pub(crate) fn worker_hears(job: &str) {
    if let Some(r) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.worker.as_ref().is_some_and(|w| w.job == job)) { r.steering = true; }
}

/// One tool call held by the server for user approval. The UI shows its exact arguments and
/// answers by ID.
struct Ask {
    version: Option<tools::FileVersion>,
    id: u64,
    tool: String,
    args: Value,
    /// The answer must come before this (Gemini's time for the call).
    due: Instant,
    answer: tokio::sync::oneshot::Sender<Result<(u64, bool), Refusal>>,
}

#[cfg_attr(test, derive(Debug, PartialEq))]
enum Refusal {
    User(Option<String>),
    Message(String),
}

static NEXT_ASK: AtomicU64 = AtomicU64::new(1);
static NEXT_TURN: AtomicU64 = AtomicU64::new(1);
/// A number no turn has, for work that the user starts outside one.
pub(crate) fn fresh_turn() -> u64 { NEXT_TURN.fetch_add(1, Ordering::Relaxed) }

/// What an admitted call may use: the turn that admitted it, that turn's project, the time by
/// which its answer must be on its way to Gemini, and the reply its trace event belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct Admit {
    pub(crate) harness: bool,
    pub project: PathBuf,
    pub deadline: Instant,
    pub dest: Dest,
    permission_version: u64,
    approved: bool,
    pub(crate) collect_only: bool,
    pub(crate) action: Option<(crate::actions::Prepared, crate::actions::Approval)>,
    /// A `write_file` the user was asked about: the version it replaces (None: a new file). Any other
    /// version on the disk by now was not what they said yes to.
    pub(crate) replaces: Option<Option<tools::FileVersion>>,
}

impl Admit {
    pub(crate) fn hook_scope(&self) -> Option<crate::hooks::Scope> {
        if self.harness { return None; }
        run_info(self.dest.turn).map(|info| crate::hooks::Scope {
            project: info.project_id, root: self.project.clone(), chat: info.chat, mode: info.permission,
        })
    }
}

impl Run {
    fn hook_scope(&self) -> crate::hooks::Scope {
        crate::hooks::Scope { project: self.project_id.clone(), root: self.project.clone(),
            chat: self.chat.clone(), mode: self.permission }
    }
}

/// Where a call's trace event is saved: the chat and reply of the turn it arrived in.
#[derive(Clone, Debug, PartialEq)]
pub struct Dest {
    pub turn: u64,
    pub chat: String,
    pub msg: String,
    /// The subagent job this turn runs, if any.
    pub worker: Option<Worker>,
}
/// Gemini gives up on a tool call about 60 s after sending it (measured 2026-11-30:
/// DEADLINE_EXCEEDED, although its requests say streamtimeoutms=300000). From the moment a call
/// arrives: the user's answer to a held call by 45 s, the result on its way by 55 s.
const ASK_WINDOW: Duration = Duration::from_secs(45);
#[cfg(test)]
static TEST_ASK_WINDOW: AtomicU64 = AtomicU64::new(ASK_WINDOW.as_millis() as u64);
#[cfg(test)]
fn ask_window() -> Duration { Duration::from_millis(TEST_ASK_WINDOW.load(Ordering::Relaxed)) }
#[cfg(not(test))]
fn ask_window() -> Duration { ASK_WINDOW }
const ASK_TIMEOUT: &str = "The user did not answer in time, so this call was not run. Ask the user before trying it again.";
const ANSWER_WINDOW: Duration = Duration::from_secs(55);
/// Gemini sends the call within seconds of the click; an unused Allow expires after this.
const GRANT_LIFE: Duration = Duration::from_secs(60);
/// A card's "Key: value" lines as an object keyed like the tool's arguments ("Session id" →
/// session_id). The value is the text after the first ": ", as shown. None when a label repeats.
fn card_args(card: &Value) -> Option<Value> {
    let mut o = serde_json::Map::new();
    for line in card["args"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        let (k, v) = line.split_once(':').unwrap_or((line, ""));
        let k = k.trim().to_lowercase().replace(' ', "_");
        if o.insert(k, json!(v.strip_prefix(' ').unwrap_or(v))).is_some() {
            return None;
        }
    }
    Some(Value::Object(o))
}

/// The UI matches this exact text to show a reply the user stopped (`ui/src/logic.ts` `STOPPED_BY_USER`).
pub(crate) const STOPPED: &str = "The user stopped this reply, so this call was not run.";

/// A tool call needs a running turn and permission to run. Calls that require approval wait
/// for the user's decision on the exact call. `arrived` starts the approval window.
#[cfg(test)]
async fn authorize(tool: &str, args: &Value, arrived: Instant) -> Result<Admit, String> {
    authorize_in(Page::MAIN, &mut None, &mut None, tool, args, arrived).await
}

/// `page`: the page that announced the call's entry. Only that page's turn can admit it.
pub async fn authorize_in(page: Page, dest: &mut Option<Dest>, denial_reason: &mut Option<String>, tool: &str, args: &Value, arrived: Instant) -> Result<Admit, String> {
    loop {
        let (id, answer, mut admit) = {
            let mut g = RUN.lock().unwrap();
            let Some(r) = g[page.i()].as_mut().filter(|r| dest.as_ref().is_none_or(|d| d.turn == r.turn)) else {
                return Err(no_running_chat(page));
            };
            if r.snapshot { return Err("Context snapshots cannot use tools.".into()); }
            if r.sent.is_none_or(|start| arrived < start) {
                return Err(if r.stop { STOPPED.into() } else {
                    "This call came before Progravity sent its prompt, so it may belong to an earlier chat and was refused.".into()
                });
            }
            let dest = dest.get_or_insert_with(|| Dest { turn: r.turn, chat: r.chat.clone(), msg: r.msg.clone(), worker: r.worker.clone() });
            receipt::call_arrived(&dest.chat, &dest.msg);
            if page.failed() { return Err(gemini::PAGE_FAILED.into()); }
            if r.stop { return Err(STOPPED.into()); }
            // A pause lets the running step end, and this would be the next one. A look at a running command is not.
            let looks_on = tool == "write_stdin" && args["chars"].as_str().is_none_or(str::is_empty) && args["kill"] != true;
            if !looks_on && r.worker.as_ref().is_some_and(|worker| agents::order::pauses(&worker.job)) {
                stop_run(r);
                refresh_awake(&g);
                return Err(agents::order::PAUSED_CALL.into());
            }
            if r.worker.as_ref().and_then(|worker| worker.tools.as_ref())
                // Its plan is how the app knows that it has finished.
                .is_some_and(|allowed| !allowed.iter().any(|name| name == tool) && (allowed.is_empty() || tool != "update_plan")) {
                return Err(format!("This subagent's tool allowlist blocked {tool}."));
            }
            if matches!(tool, "edit_file" | "edit_many_files" | "write_file" | "delete_file" | "move_file" | "save_image" | "exec_command" | "run_action")
                && r.worker.as_ref().is_some_and(|worker| agents::copy::only_reads(&worker.job)) {
                return Err(agents::copy::ONLY_READS.into());
            }
            let (mut admit, policy) = prepare_admission(r, dest, tool, args, arrived)?;
            if policy == Policy::Allow {
                crate::binding::check_mode(r.permission)?;
                return Ok(admit);
            }
            let (tx, rx) = tokio::sync::oneshot::channel();
            let id = NEXT_ASK.fetch_add(1, Ordering::Relaxed);
            if Instant::now() >= arrived + ask_window() {
                return Err(ASK_TIMEOUT.into());
            }
            if let Some(told) = late::again(r, tool, args) { return Err(told); }
            let mut shown = admit.action.as_ref().map_or_else(|| args.clone(), |(action, _)| action.preview().clone());
            if tool == "write_file" {
                if let Some(id) = args["write_id"].as_str() {
                    shown["content"] = tools::saved_text(&dest.chat, &dest.msg, id, args)?.into();
                }
            }
            let version = if tool == "write_file" { tools::pending_version(&r.chat, &r.project_id, &r.project, args) } else { None };
            admit.replaces = (tool == "write_file").then_some(version);
            r.asks.push(Ask { version, id, tool: tool.to_string(), args: shown, due: arrived + ask_window(), answer: tx });
            notify_approval(r, tool);
            show_ask_in(&*g, page);
            (id, rx, admit)
        };
        // Removes the request when Google gives up on the call or the wait times out.
        struct Pending(Page, u64);
        impl Drop for Pending {
            fn drop(&mut self) {
                let mut g = RUN.lock().unwrap();
                if let Some(r) = g[self.0.i()].as_mut() {
                    let n = r.asks.len();
                    r.asks.retain(|a| a.id != self.1);
                    if r.asks.len() != n {
                        show_ask_in(&*g, self.0);
                    }
                }
            }
        }
        let _pending = Pending(page, id);
        let window = (arrived + ask_window()).saturating_duration_since(Instant::now());
        let answered = tokio::time::timeout(window, answer).await;
        // The turn may have ended, been stopped or switched to Plan while the call waited: an answer
        // given before that never lets it run.
        let mut g = RUN.lock().unwrap();
        // Nobody answered: the call waits for the user without Gemini, if it can.
        let kept = |g: &mut [Option<Run>; PAGES]| g[page.i()].as_mut().filter(|r| r.turn == admit.dest.turn)
            .and_then(|r| late::keep(r, id)).inspect(|_| show_ask_in(&*g, page));
        let decision = match answered {
            Err(_) => return Err(kept(&mut g).unwrap_or_else(|| ASK_TIMEOUT.into())),
            // A click that came just as the time ended took it over.
            Ok(Err(_)) => return Err(if g[page.i()].as_ref().is_some_and(|r| r.turn == admit.dest.turn && !r.stop) { late::told(admit.dest.worker.is_some()) } else { STOPPED.into() }),
            Ok(Ok(decision)) => decision,
        };
        let r = g[page.i()].as_mut().filter(|r| r.turn == admit.dest.turn && r.sent.is_some_and(|start| arrived >= start) && !r.stop).ok_or(STOPPED)?;
        let current = run_policy(r, tool, admit.action.as_ref().map_or(args, |(action, _)| action.preview()));
        policy_refusal(r, &current, tool, matches!(decision, Err(Refusal::User(Some(_)))))?;
        let (version, remember) = decision.map_err(|refusal| match refusal {
            Refusal::User(reason) => {
                *denial_reason = reason;
                denial_message(denial_reason.as_deref())
            }
            Refusal::Message(message) => message,
        })?;
        if current == Policy::Ask && version != r.permission_version {
            continue; // a fresh exact-call approval, with the original deadline
        }
        admit.permission_version = r.permission_version;
        admit.approved = current == Policy::Ask;
        if let Some((_, approval)) = &mut admit.action {
            *approval = if remember && version == r.permission_version { crate::actions::Approval::Remember(version) }
                else if r.permission == Permission::FullAccess { crate::actions::Approval::FullAccess }
                else { crate::actions::Approval::Once(version) };
        }
        return Ok(admit);
    }
}

pub(crate) fn no_running_chat(page: Page) -> String {
    if page.is_main() { "No Progravity chat is running, so this call was refused.".into() }
    else {
        let title = app().map_or_else(|| crate::server::name(page.entry()), |app| crate::server::title(&app, page.entry()));
        format!("No chat is running with {title}, so this call was refused.")
    }
}

/// The first held call, with the exact arguments and time left for approval.
fn own_ask(r: &Run) -> Option<Value> {
    let a = r.asks.first()?;
    let mut ask = json!({ "id": a.id, "kind": "call", "tool": a.tool, "args": a.args,
                          "left_ms": a.due.saturating_duration_since(Instant::now()).as_millis() as u64 });
    let new = first_uses(&crate::permissions::Rules::active(&r.project_id), r.permission, (&r.project_id, &r.project), &a.tool, &a.args);
    if !new.is_empty() {
        ask["new_programs"] = json!(new);
    } else if let Some(rule) = crate::permissions::suggest_rule(r.permission, &a.tool, &a.args) {
        ask["suggest_rule"] = json!(rule);
    }
    if let Some(w) = &r.worker { ask["worker"] = json!(w.handle); }
    if late::stays(r, &a.tool, &a.args) { ask["stays"] = json!(true); }
    Some(ask)
}

/// What the UI shows for the reply on `page`, as a `chat-approval` event. A subagent's question shows in
/// its parent chat's running reply (the parent's own question first), where the user is looking. With no
/// reply running there it stands alone in the parent chat, under the subagent's own turn (`detached`).
fn approval_event(runs: &[Option<Run>], page: Page) -> Option<Value> {
    let r = runs[page.i()].as_ref()?;
    let shown = match &r.worker {
        Some(w) => match running_parent(runs, &w.parent) {
            Some(parent) => parent,
            None => return Some(detached_ask(&w.parent, r.turn, own_ask(r))),
        },
        None => r,
    };
    Some(json!({ "chat": shown.chat, "turn": shown.turn, "ask": running_ask(runs, shown) }))
}

/// The question a running main reply shows: its own first, then a subagent's.
fn running_ask(runs: &[Option<Run>], shown: &Run) -> Option<Value> {
    own_ask(shown).or_else(|| workers_of(runs, &shown.chat).find_map(own_ask))
}

/// The user's replies that run now, each as `{chat, turn}`, for a window that was loaded in the middle of them.
pub(crate) fn running_replies() -> Vec<Value> {
    RUN.lock().unwrap().iter().flatten().filter(|r| r.worker.is_none() && !r.snapshot && !r.harness)
        .map(|r| json!({ "chat": r.chat, "turn": r.turn })).collect()
}

/// `ask`: None takes the card away.
fn detached_ask(parent: &str, turn: u64, ask: Option<Value>) -> Value {
    json!({ "chat": parent, "turn": turn, "ask": ask, "detached": true })
}

fn running_parent<'a>(runs: &'a [Option<Run>], chat: &str) -> Option<&'a Run> {
    runs.iter().flatten().find(|r| r.worker.is_none() && !r.snapshot && r.chat == chat)
}

fn workers_of<'a>(runs: &'a [Option<Run>], parent: &'a str) -> impl Iterator<Item = &'a Run> {
    runs.iter().flatten().filter(move |r| r.worker.as_ref().is_some_and(|w| w.parent == parent))
}

/// The approvals open in `chat` now, for a chat being loaded (`chat_get`): the one its running reply shows,
/// or the subagents' questions that stand alone (`detached`).
pub(crate) fn open_asks(chat: &str) -> Vec<Value> {
    let runs = RUN.lock().unwrap();
    let late = late::cards(chat);
    if let Some(parent) = running_parent(&*runs, chat) {
        return running_ask(&*runs, parent).map(|ask| json!({ "chat": chat, "turn": parent.turn, "ask": ask })).into_iter().chain(late).collect();
    }
    workers_of(&*runs, chat).filter_map(|r| Some(detached_ask(chat, r.turn, Some(own_ask(r)?)))).chain(late).collect()
}

fn emit_approval(event: Value) {
    if let Some(app) = app() { let _ = app.emit_to("main", "chat-approval", event); }
}

/// Show the UI what waits for the user in the reply on `page`.
fn show_ask_in(runs: &[Option<Run>], page: Page) {
    if let Some(app) = app() { attention_changed(&app); }
    if let Some(event) = approval_event(runs, page) { emit_approval(event); }
}

/// `show_ask_in` for every page (after a change that can touch several turns).
fn show_asks(runs: &[Option<Run>]) {
    for page in Page::all() { show_ask_in(runs, page); }
}

fn notify_approval(r: &Run, tool: &str) {
    if let Some(app) = app() {
        let chat = r.worker.as_ref().map_or(r.chat.as_str(), |w| w.parent.as_str());
        crate::notifications::show(&app, chat, crate::notifications::Event::Approval(tool));
    }
}

fn denial_message(reason: Option<&str>) -> String {
    match reason {
        Some(reason) => format!("The user denied this call and said: {reason}"),
        None => "The user denied this call in Progravity. Do not retry it; ask the user what to do instead.".into(),
    }
}

/// Answer the held call named by the id. Return true when a held call was answered.
fn answer(r: &mut Run, id: u64, allow: bool, reason: Option<&str>, remember: bool) -> bool {
    if let Some(i) = r.asks.iter().position(|a| a.id == id) {
        if Instant::now() >= r.asks[i].due {
            // Its wait is ending; it ends as "not answered in time", never allowed late.
            log::add(format!("chat: answer to request {id} came too late"));
            return false;
        }
        let a = r.asks.remove(i);
        log::add(format!("chat: {} {} (request {id})", if allow { "allowed" } else { "denied" }, a.tool));
        let _ = a.answer.send(if allow { Ok((r.permission_version, remember && a.tool == "run_action")) }
            else { Err(Refusal::User(reason.map(str::to_owned))) });
        return true;
    }
    false
}

/// The turn running on each page (`Page as usize`).
static RUN: Mutex<[Option<Run>; PAGES]> = Mutex::new([const { None }; PAGES]);

static HOLLOW_IN_FLIGHT: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, usize>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));
/// Maps a hollow stream ID running inside `drive_turn` (`RUN[page.i()]`) back to its `Page` slot.
static HOLLOW_PAGE_SLOT: std::sync::LazyLock<Mutex<std::collections::HashMap<u64, Page>>> =
    std::sync::LazyLock::new(|| Mutex::new(std::collections::HashMap::new()));

pub struct HollowInFlight(u64);
impl HollowInFlight {
    pub fn start(stream_id: u64) -> Self {
        *HOLLOW_IN_FLIGHT.lock().unwrap().entry(stream_id).or_insert(0) += 1;
        Self(stream_id)
    }
}
impl Drop for HollowInFlight {
    fn drop(&mut self) {
        let mut g = HOLLOW_IN_FLIGHT.lock().unwrap();
        if let Some(n) = g.get_mut(&self.0) {
            *n = n.saturating_sub(1);
            if *n == 0 {
                g.remove(&self.0);
            }
        }
    }
}

/// Authorize a tool call for either a real Gemini page or a dedicated hollow stream.
pub async fn authorize_caller(
    caller: crate::binding::Caller,
    dest: &mut Option<Dest>,
    denial_reason: &mut Option<String>,
    tool: &str,
    args: &Value,
    arrived: Instant,
) -> Result<Admit, String> {
    use crate::binding::Caller;
    let caller = if let Caller::Hollow(stream) = caller {
        HOLLOW_PAGE_SLOT.lock().unwrap().get(&stream).copied().map_or(caller, Caller::Page)
    } else { caller };
    let admit = match caller {
        crate::binding::Caller::Page(page) => {
            authorize_in(page, dest, denial_reason, tool, args, arrived).await
        }
        crate::binding::Caller::Hollow(_) => {
            return Err("No Progravity hollow chat turn is running, so this call was refused.".into())
        }
        crate::binding::Caller::Nobody => Err(no_running_chat(Page::MAIN)),
    }?;
    let turn = admit.dest.turn;
    let check = |failure: Option<String>| {
        let mut pages = RUN.lock().unwrap();
        let run = pages.iter_mut().flatten()
            .find(|r| r.turn == turn && !r.stop).ok_or(STOPPED)?;
        if let Some(error) = failure {
            run.blocked = true;
            return Err(error);
        }
        if matches!(caller, Caller::Page(page) if page.failed()) { return Err(gemini::PAGE_FAILED.into()); }
        recheck_hook_admission(run, &admit, tool, args)?;
        Ok(run.hook_scope())
    };
    let scope = check(None)?;
    let pre = if admit.harness { Ok(()) } else {
        tokio::select! {
            biased;
            _ = wait_for_stop(turn) => Err(STOPPED.into()),
            result = crate::hooks::pre(&scope, tool, args, admit.deadline) => result,
        }
    };
    check(pre.err())?;
    Ok(admit)
}

fn recheck_hook_admission(run: &mut Run, admit: &Admit, tool: &str, args: &Value) -> Result<(), String> {
    let policy = run_policy(run, tool, admit.action.as_ref().map_or(args, |(action, _)| action.preview()));
    policy_refusal(run, &policy, tool, false)?;
    if !admit.approved { crate::binding::check_mode(run.permission)?; }
    if run.permission_version != admit.permission_version {
        return Err("The permission mode changed before execution. Request the tool again.".into());
    }
    if policy == Policy::Ask && !admit.approved && !admit.collect_only && admit.action.is_none() {
        return Err("This call now requires approval. Request the tool again.".into());
    }
    Ok(())
}

/// Record a tool event for either a real Gemini page or a dedicated hollow stream.
pub async fn tool_event_caller(
    caller: crate::binding::Caller,
    page_fallback: Page,
    dest: Option<Dest>,
    ev: Value,
    result: &mut Value,
    steer_rpc_id: Option<&Value>,
    tokens: u64,
) {
    match caller {
        crate::binding::Caller::Hollow(stream_id) => {
            let Some(dest) = dest else { return };
            // The destination names the exact reply, so a call that outlasts its stream (a reply waits
            // 10 s for calls in flight) is saved there all the same.
            let mapped = HOLLOW_PAGE_SLOT.lock().unwrap().get(&stream_id).copied();
            let sent = mapped.and_then(|page| {
                let runs = RUN.lock().unwrap();
                runs[page.i()].as_ref().filter(|r| r.turn == dest.turn && !r.stop).and_then(|r| r.sent)
            });
            record_tool_event(dest, ev, result, steer_rpc_id, tokens, sent, None);
        }
        _ => tool_event(page_fallback, dest, ev, result, steer_rpc_id, tokens).await,
    }
}

/// A reply that runs this long gets a spare entry beside it. Earlier, the spare connected while its message was still on
/// the way, and Google read the spare's old tool list before it answered (26 of 81 messages, 2026-12-29 and 30).
const SPARE_AFTER: Duration = Duration::from_secs(10);
/// An entry nobody needs keeps its connection this long. Google reads the list of each connected one, so only the spare
/// stays for longer: its list is then read with the others, and not in the middle of a message.
const ENTRY_KEPT: Duration = Duration::from_secs(90);
const SPARE_KEPT: Duration = Duration::from_secs(30 * 60);

/// Keep one spare while a tool-capable reply runs. Take the locks in admission
/// order so an idle check cannot retire a newly claimed entry.
pub(crate) fn wanted_entries(conn: &crate::server::Shared) -> Vec<usize> {
    let runs = RUN.lock().unwrap();
    let now = Instant::now();
    let free = free_entries(&*runs, now);
    let mut g = conn.lock().unwrap();
    wanted_for(&*runs, &mut g, &free, now)
}

fn free_entries(runs: &[Option<Run>], now: Instant) -> Vec<usize> {
    let free: Vec<_> = Page::all().skip(1).filter(|p| runs[p.i()].is_none() && !p.unavailable()).map(Page::entry).collect();
    crate::binding::rank_for_new_turn(&free, now).unwrap_or_default()
}

fn wanted_for(runs: &[Option<Run>], g: &mut crate::server::Inner, free: &[usize], now: Instant) -> Vec<usize> {
    let long = |r: &Run| r.sent.is_some_and(|sent| now.saturating_duration_since(sent) >= SPARE_AFTER);
    if runs.iter().flatten().any(|r| !r.stop && !r.snapshot && long(r)) { g.request_free(free); }
    g.hold(now);
    let spare = g.live.iter().enumerate().skip(1).filter(|(i, _)| runs[*i].is_none()).filter_map(|(i, l)| Some((l.wanted?, i))).max().map(|(_, i)| i);
    g.live.iter_mut().enumerate().skip(1).filter_map(|(i, live)| {
        if runs[i].as_ref().is_some_and(|r| !r.snapshot) { live.wanted = Some(now); }
        if now.saturating_duration_since(live.wanted?) >= if spare == Some(i) { SPARE_KEPT } else { ENTRY_KEPT } {
            live.wanted = None;
            // Admission must wait for the next socket, even if this one has yet to close.
            live.transport = Default::default();
        }
        live.wanted.map(|_| i)
    }).collect()
}

pub(crate) fn reply_is_running(reply: &str) -> bool {
    RUN.lock().unwrap().iter().flatten().any(|run| run.msg == reply)
}

/// Enforce `permission` on a running turn. Recheck held calls with their exact arguments.
/// Commands that already started keep running.
fn apply_mode(r: &mut Run, permission: Permission) {
    r.permission_version += 1;
    r.permission = permission;
    if permission != Permission::Ask {
        let rules = crate::permissions::Rules::active(&r.project_id);
        let mut pending = Vec::new();
        for ask in r.asks.drain(..) {
            if Instant::now() < ask.due {
                let decision = ask_first_uses(policy_with_rules(&rules, permission, &ask.tool, &ask.args),
                    &rules, permission, (&r.project_id, &r.project), &ask.tool, &ask.args);
                if decision == Policy::Allow && (generation_kind(&ask.tool).is_some() || ask_here(r.worker.as_ref().map_or(&r.chat, |w| &w.parent), &ask.tool)) {
                    pending.push(ask);
                    continue;
                }
                let result = match decision {
                    Policy::RuleDenied(pattern) => {
                        r.blocked = true;
                        Err(Refusal::Message(rule_refusal(&r.project, &pattern)))
                    }
                    Policy::Deny => {
                        r.blocked = true;
                        Err(Refusal::Message(plan_refusal(&ask.tool)))
                    }
                    Policy::Ask => {
                        pending.push(ask);
                        continue;
                    }
                    Policy::Allow => Ok((r.permission_version, false)),
                };
                let _ = ask.answer.send(result);
            } else {
                let _ = ask.answer.send(Err(Refusal::Message("The approval expired, so this call was not run.".into())));
            }
        }
        r.asks = pending;
    }
    log::add(format!("chat: mode {} enforced during the reply", permission.label()));
}

/// One user of the engine page at a time: a turn, reading the models, or reading usage.
static ENGINES: [tokio::sync::Mutex<()>; PAGES] = [const { tokio::sync::Mutex::const_new(()) }; PAGES];

pub(crate) fn engine_lock(page: Page) -> &'static tokio::sync::Mutex<()> { &ENGINES[page.i()] }
/// Last reading of Gemini's usage page: { current: { used, resets }, weekly: { used, resets } }.
static USAGE: Mutex<Value> = Mutex::new(Value::Null);

/// Exclusive use of the engine page: a turn, reading models or usage, the connect flow. The page
/// renders only while someone holds it: idle, it is hidden from Chromium and suspended
/// (measured 2026-12-01: about 590 MB rendering, 185 MB suspended). It cannot stay hidden while
/// working: a hidden page gets no animation frames, and Gemini's Send button waits for one.
pub struct Engine {
    _settings: Option<tokio::sync::MutexGuard<'static, ()>>,
    _extra: Vec<tokio::sync::MutexGuard<'static, ()>>,
    _beside: Vec<tokio::sync::SemaphorePermit<'static>>,
    guard: Option<tokio::sync::MutexGuard<'static, ()>>,
    page: Page,
    woke: Result<(), String>,
}

/// A new use or idle deadline supersedes any previously scheduled sleep.
static IDLE: [std::sync::LazyLock<tokio::sync::watch::Sender<u64>>; PAGES] =
    [const { std::sync::LazyLock::new(|| tokio::sync::watch::Sender::new(0)) }; PAGES];

// If a failed look cannot close its page, no later engine user may reuse that document.

fn idle_for(page: Page) -> &'static tokio::sync::watch::Sender<u64> { &IDLE[page.i()] }
/// Idle time before the engine page sleeps. Waking takes well under a second.
const SLEEP_AFTER: Duration = Duration::from_secs(30);
/// Script memory (after garbage collection) above which the page is reloaded before it sleeps
/// (`gemini::sleep`): about six turns' worth over a fresh page.
const RELOAD_ABOVE_MB: u64 = 160;

pub async fn engine() -> Engine {
    engine_on(Page::MAIN).await
}

/// The main entry can also remove former entries during setup. Take every page in page order.
pub async fn settings_engine() -> Engine {
    settings_engine_on(Page::MAIN).await
}

/// Link or repair an extra entry on its own page. Other pages keep the apps their documents
/// loaded with, and refresh before their next prompt. Only one settings flow can run at a time.
pub async fn settings_engine_on(page: Page) -> Engine {
    static SETTINGS: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
    let settings = SETTINGS.lock().await;
    let mut engine = engine_on(page).await;
    if page.is_main() {
        for page in Page::all().skip(1) { engine._extra.push(engine_lock(page).lock().await); }
        engine._beside = beside::all().await;
    }
    engine._settings = Some(settings);
    engine
}

/// Take a page's guard and wake it. The extra window is created on its first use.
pub async fn engine_on(page: Page) -> Engine {
    // Own the guard before waking so even a cancelled connection attempt re-arms idle sleep.
    let mut engine = Engine::new(page, engine_lock(page).lock().await);
    engine.wake(true).await;
    engine
}

impl Engine {
    fn new(page: Page, guard: tokio::sync::MutexGuard<'static, ()>) -> Self {
        cancel_sleep_on(page);
        Self { _settings: None, _extra: vec![], _beside: vec![], guard: Some(guard), page, woke: Ok(()) }
    }

    async fn wake(&mut self, refresh: bool) {
        let page = self.page;
        let woke = async {
            match APP.get() {
                Some(app) if page.is_main() => gemini::wake(app).await.filter_open(),
                Some(app) => {
                    let created = gemini::open_page(app, page).await?;
                    gemini::wake_on(app, page).await?;
                    if created { connect::opened(app, page).await?; }
                    if refresh { connect::refresh_if_stale(app, page).await?; }
                    Ok(())
                }
                None if page.is_main() => Ok(()),
                None => Err("The Gemini engine is not initialized".into()),
            }
        }.await;
        self.woke = woke.map_err(|e| format!("Gemini's page could not be woken ({e})"));
        if let Err(e) = &self.woke { log::add(format!("engine: {e}")); }
    }

    pub fn page(&self) -> Page { self.page }
    /// Whether the page woke. Work that needs it rendering (a turn, a click) must check.
    pub fn check(&self) -> Result<(), String> {
        if self.page.failed() { return Err(gemini::PAGE_FAILED.into()); }
        self.woke.clone()
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(app) = APP.get() { schedule_sleep_on(app, self.page); }
        self._beside.clear();
        self._extra.clear();
        drop(self._settings.take());
        drop(self.guard.take());
        interaction::wake_queue();
    }
}

pub fn cancel_sleep_on(page: Page) {
    next_idle_generation(page);
}

fn next_idle_generation(page: Page) -> u64 {
    let mut deadline = 0;
    idle_for(page).send_modify(|generation| {
        *generation = generation.wrapping_add(1);
        deadline = *generation;
    });
    deadline
}

/// Put the engine page to sleep after `SLEEP_AFTER` without a use.
pub fn schedule_sleep_on(app: &AppHandle, page: Page) {
    let mut idle = idle_for(page).subscribe();
    let deadline = next_idle_generation(page);
    let at = tokio::time::Instant::now() + SLEEP_AFTER;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::select! {
            _ = idle.wait_for(|current| *current != deadline) => return,
            _ = tokio::time::sleep_until(at) => {}
        }
        // Holding the lock: whoever wants the engine next waits for this and then wakes it.
        let Ok(_idle) = engine_lock(page).try_lock() else { return };
        match gemini::sleep_on(&app, page, RELOAD_ABOVE_MB, &mut idle, deadline).await {
            Ok(true) if page.is_main() => log::add("engine: asleep".into()),
            Ok(true) => log::add(format!("engine: {} closed", page.label())),
            Ok(false) => {}
            Err(e) if page.is_main() => log::add(format!("engine: sleep: {e}")),
            Err(e) => log::add(format!("engine: {} idle close: {e}", page.label())),
        }
    });
}

// A paused simulator keeps queue and worker replies on the same clock.
pub(crate) fn spawn_turn(task: impl std::future::Future<Output = ()> + Send + 'static) {
    #[cfg(test)]
    if crate::gemini::sim::virtual_now().is_some() {
        tokio::spawn(task);
        return;
    }
    tauri::async_runtime::spawn(task);
}

/// The turns that run and how many steps each has: what the usage read before it does not have yet.
type Mark = Vec<(u64, usize)>;
fn usage_mark() -> Mark { RUN.lock().unwrap().iter().flatten().map(|r| (r.turn, r.tools.len())).collect() }

/// The last read: what it covers, and when it was. One read at a time, so an older answer never replaces a newer one.
static USAGE_READ: tokio::sync::Mutex<(Mark, Option<tokio::time::Instant>)> = tokio::sync::Mutex::const_new((vec![], None));

/// While Gemini works, its usage is read again this often, and less often while the window is hidden. Each read is one
/// small request of the kind Gemini's own usage page makes, and it uses nothing up.
const USAGE_EVERY: Duration = Duration::from_secs(30);
const USAGE_HIDDEN: Duration = Duration::from_secs(300);

/// Keeps the usage figures moving during a reply and while subagents work on after it. Gemini counts a round of work when
/// the round ends, so nothing is asked while no step has ended since the last read.
async fn follow_usage(app: &AppHandle, seen: bool) {
    let mark = usage_mark();
    {
        let last = USAGE_READ.lock().await;
        if last.0 == mark || !seen && last.1.is_some_and(|at| at.elapsed() < USAGE_HIDDEN) { return; }
    }
    read_usage(app, true).await;
}

pub(crate) async fn read_usage_hollow(app: &AppHandle) { read_usage(app, false).await; }

/// `live`: one of many while Gemini works, shown only when it changed something.
async fn read_usage(app: &AppHandle, live: bool) {
    let mut last = USAGE_READ.lock().await;
    // Post-turn reads outlive the running turn. Keep the profile through record_usage.
    let Ok(_profile) = crate::accounts::PROFILE_OPERATION.try_read() else { return };
    *last = (usage_mark(), Some(tokio::time::Instant::now()));
    match crate::gemini::hollow::usage(app).await {
        Ok(v) => {
            crate::accounts::record_usage(app, &v);
            let changed = std::mem::replace(&mut *USAGE.lock().unwrap(), v.clone()) != v;
            if changed || !live { let _ = app.emit("usage", v); }
        }
        Err(e) => {
            log::add(format!("usage: {e}"));
            let stale = {
                let mut g = USAGE.lock().unwrap();
                let mut next = match g.as_object() {
                    Some(obj) => Value::Object(obj.clone()),
                    None => json!({}),
                };
                next["stale"] = json!(true);
                *g = next.clone();
                next
            };
            let _ = app.emit("usage", stale);
        }
    }
}

pub async fn refresh_account(app: &AppHandle) {
    if MODELS.lock().unwrap().value.is_null() {
        let (models_res, ()) = tokio::join!(read_models_hollow(app, true), read_usage_hollow(app));
        if let Err(e) = models_res {
            log::add(format!("models: {e}"));
        }
    } else {
        read_usage_hollow(app).await;
    }
}

/// At a full pool Gemini does not refuse: it answers the chosen model with a much lighter one (3.5 Flash-Lite, seen
/// 2026-12-29). So a pool at 100 % is the limit before anything goes out, with the reset still to come. A switch of
/// account forgets the read.
pub(crate) fn used_up() -> Option<String> {
    interaction::limit_reset(&USAGE.lock().unwrap(), store::now())?;
    Some(format!("{USAGE_LIMIT}{USED_UP}"))
}
const USED_UP: &str = "100% of this account's usage is used, so Gemini would answer on a much lighter model.";

#[tauri::command]
pub fn usage_get() -> Value {
    USAGE.lock().unwrap().clone()
}

pub fn init(app: &AppHandle) {
    let _ = APP.set(app.clone());
    tauri::async_runtime::spawn(interaction::run_queue(app.clone()));
    let usage_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(USAGE_EVERY).await;
            let seen = usage_app.get_webview_window("main").is_some_and(|w| w.is_visible().unwrap_or(true) && !w.is_minimized().unwrap_or(false));
            follow_usage(&usage_app, seen).await;
        }
    });
    let idle_app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            tokio::time::sleep(Duration::from_secs(30)).await;
            let busy = RUN.lock().unwrap().iter().any(Option::is_some)
                || crate::agents::queued();
            if !busy {
                // Suspend the asset-stripped host after 30 s idle (keeps BotGuard VM warm while
                // dropping RAM), and close it completely after 15 minutes idle.
                let _ = crate::gemini::hollow::suspend_if_idle(&idle_app, 30).await;
                let _ = crate::gemini::hollow::sleep_if_idle(&idle_app, 900).await;
            }
        }
    });
}

/// Tests only: the app whose events a scenario listens to, for as long as it holds this.
#[cfg(test)]
pub(crate) struct Listened;
#[cfg(test)]
static LISTENED: Mutex<Option<AppHandle>> = Mutex::new(None);
#[cfg(test)]
impl Listened { pub fn to(app: &AppHandle) -> Self { *LISTENED.lock().unwrap() = Some(app.clone()); Self } }
#[cfg(test)]
impl Drop for Listened { fn drop(&mut self) { *LISTENED.lock().unwrap() = None; } }

pub fn app() -> Option<AppHandle> {
    #[cfg(test)]
    if let Some(app) = LISTENED.lock().unwrap().clone() { return Some(app); }
    APP.get().cloned()
}

/// The pages whose turn has sent its prompt: the only ones a tool call can come from.
/// The binding decision uses one snapshot of the active turns and their streams.
pub(crate) fn sent_callers() -> (Vec<Page>, Vec<u64>) {
    let runs = RUN.lock().unwrap();
    let slots = HOLLOW_PAGE_SLOT.lock().unwrap();
    let sent = |page: Page| runs[page.i()].as_ref().is_some_and(|r| r.sent.is_some());
    let pages = Page::all().filter(|&page| sent(page) && !slots.values().any(|&p| p == page)).collect();
    let streams = slots.iter().filter(|(_, page)| sent(**page)).map(|(&id, _)| id).collect();
    (pages, streams)
}

/// Tool calls our server is running right now, per page (the page of the entry they arrived
/// at). A turn is not over while one is in flight.
pub static IN_FLIGHT: [AtomicUsize; PAGES] = [const { AtomicUsize::new(0) }; PAGES];

/// Counts one call in flight until dropped, also when Google cancels the request.
pub struct InFlight(Page);
impl InFlight {
    pub fn start(page: Page) -> Self {
        IN_FLIGHT[page.i()].fetch_add(1, Ordering::SeqCst);
        InFlight(page)
    }
}
impl Drop for InFlight {
    fn drop(&mut self) {
        IN_FLIGHT[self.0.i()].fetch_sub(1, Ordering::SeqCst);
    }
}

/// Called by the MCP server for every tool call. The event is saved with the reply of the turn
/// the call arrived in before it is shown, so a crash after a call cannot lose it, and a late
/// call can never land in a later reply.
pub async fn tool_event(page: Page, dest: Option<Dest>, ev: Value, result: &mut Value, steer_rpc_id: Option<&Value>, tokens: u64) {
    let Some(dest) = dest else { return };
    let sent = {
        let runs = RUN.lock().unwrap();
        runs[page.i()].as_ref().filter(|r| r.turn == dest.turn && !r.stop).and_then(|r| r.sent)
    };
    record_tool_event(dest, ev, result, steer_rpc_id, tokens, sent, None);
}

/// A call that may run starts now. Its step, which comes when it ends, has the same `call`.
pub(crate) fn tool_started(dest: &Dest, name: &str, args: &Value) -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    let call = NEXT.fetch_add(1, Ordering::Relaxed);
    if let Some(app) = app().filter(|_| args.to_string().len() < 64 * 1024 && !interaction::TOOLS.contains(&name)) {
        let _ = app.emit("chat-tool-started", json!({ "chat": dest.chat, "turn": dest.turn, "call": call, "name": name, "args": args }));
    }
    call
}

fn record_tool_event(dest: Dest, mut ev: Value, result: &mut Value, steer_rpc_id: Option<&Value>, tokens: u64,
                     sent: Option<Instant>, anchor: Option<reply_trace::Anchor>) {
    tools::check_plan_event(&mut ev);
    let started = ev.as_object_mut().and_then(|e| e.remove("call"));
    if dest.worker.is_none() { handoff::record(&mut ev, result); }
    let session = ev["args"]["session_id"].as_u64().filter(|_| ev["name"] == "write_stdin").and_then(|id| crate::shell::command_of(&dest.chat, u32::try_from(id).ok()?));
    let pulls = crate::git::prs::links::named(&ev, result, session.as_deref());
    if !pulls.is_empty() { ev["pulls"] = json!(pulls); }
    let answered = ev["name"].as_str().is_some_and(|name| interaction::TOOLS.contains(&name));
    // A list of subagents is no answer yet: its step finds the user's choice by this id (agents/proposal.rs).
    let request = result.get("requestId").filter(|_| answered || ev["name"] == "propose_agents");
    let response = answered && request.is_some();
    if let Some(id) = request {
        ev["requestId"] = id.clone();
    }
    // Recovery gives Gemini a bounded record of what ran (including edit/write text up to 4K chars),
    // while slimming large file buffers before saving to disk or emitting to the UI.
    let call_args: String = ev["args"].to_string().chars().take(4000).collect();
    let call = format!("{} {call_args}", ev["name"].as_str().unwrap_or(""));
    store::slim_step(&dest.chat, &mut ev);
    let mut runs = RUN.lock().unwrap();
    let mut run = runs.iter_mut().flatten().find(|r| r.turn == dest.turn);
    let mut segments = None;
    let mut text = None;
    if let Some(r) = &mut run {
        r.trace.record(&mut ev, anchor.filter(|_| sent.is_some() && r.sent == sent));
        text = r.trace.live_text();
        segments = r.trace.live_split();
    }
    // The user may have taken back what they wrote to a subagent.
    let nothing = dest.worker.as_ref().is_some_and(|w| agents::words::unread(&w.job).is_empty());
    let steer = steer_rpc_id.filter(|_| !nothing && run.as_ref().is_some_and(|r| r.steering && !r.stop));
    let mut flush = None;
    let saved = if let Some(id) = steer {
        interaction::record_tool(&dest, &mut ev, result, id, tokens, text.clone())
            // Not delivered, so the steering keeps waiting. The step itself is kept in memory.
            .or_else(|e| store::add_step(&dest.chat, &dest.msg, ev.clone(), tokens, text).and(Err(e)))
    } else {
        store::prepare_step(&dest.chat, &dest.msg, ev.clone(), tokens, text).map(|pending| flush = pending)
    };
    if let Some(r) = run {
        if ev.get("steered").is_some() && saved.is_ok() { r.steering = false; }
        let shown: String = result.to_string().chars().take(6000).collect();
        r.results.push(format!("{call}\n{shown}"));
        r.tools.push(ev.clone());
    }
    if let Some(app) = app() {
        // Publish the tool in trace order before a live split can refer to it.
        let mut payload = json!({ "chat": dest.chat, "turn": dest.turn, "tool": ev });
        if let Some(call) = started { payload["call"] = call; }
        crate::research::expose(&mut payload["tool"]);
        if response { payload["tool"]["userResponse"] = result.clone(); }
        if let Some(segments) = segments { payload["segments"] = segments; }
        let _ = app.emit("chat-tool", payload);
    }
    drop(runs);
    let saved = saved.and_then(|()| flush.map_or(Ok(()), store::Flush::finish));
    if let Some(w) = &dest.worker { agents::progress(&w.job, &ev); }
    if let Some(app) = app() {
        let _ = app.emit("context", json!({ "chat": dest.chat }));
        if let Err(e) = saved {
            store_failed(&app, &e);
        }
    }
}

/// Tell the UI that chats could not be saved (the tool calls themselves did run).
fn store_failed(app: &AppHandle, e: &str) {
    let _ = app.emit("store-error", format!("Chats could not be saved ({e}). What ran is shown, but may be missing after a restart."));
}

/// When a finished reply could not be written, the write is tried again after these waits. Any other
/// save in between writes it too.
const SAVE_AGAIN: [Duration; 4] = if cfg!(test) { [Duration::from_millis(300); 4] }
    else { [Duration::from_secs(2), Duration::from_secs(8), Duration::from_secs(30), Duration::from_secs(60)] };

/// During a long answer without steps its text so far is saved this often.
const KEEP_TEXT: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(20) };

/// Save the text of the reply on `page` every `KEEP_TEXT` while it grows (steps save it too). Never ends:
/// the turn drops it when its stream does.
async fn keep_text(page: Page, turn: u64) {
    let mut kept = Value::Null;
    loop {
        tokio::time::sleep(KEEP_TEXT).await;
        let text = RUN.lock().unwrap()[page.i()].as_ref().filter(|r| r.turn == turn)
            .and_then(|r| Some((r.chat.clone(), r.msg.clone(), r.trace.live_text()?)));
        let Some((chat, msg, text)) = text.filter(|(.., text)| text.0 != kept) else { continue };
        kept = text.0.clone();
        // A write takes a while in a long history, so not on the runtime. One that lands after the
        // reply ended changes nothing (`keep_text`).
        let _ = tokio::task::spawn_blocking(move || store::update_chat(&chat, |c| { c.reply(&msg)?.keep_text(text); Ok(()) })).await;
    }
}

/// Before the app quits: every running reply keeps its text so far.
pub(crate) fn keep_all_text() {
    let runs = RUN.lock().unwrap();
    for (chat, msg, text) in runs.iter().flatten().filter_map(|r| Some((&r.chat, &r.msg, r.trace.live_text()?))) {
        let _ = store::update_chat(chat, |c| { c.reply(msg)?.keep_text(text); Ok(()) });
    }
}

/// The reply is complete and stays in memory: say so, and save it as soon as the file can be written.
fn reply_not_saved(app: &AppHandle, e: &str) {
    static TRYING: AtomicBool = AtomicBool::new(false);
    let _ = app.emit("store-error", format!("The reply could not be saved ({e}). It stays here while the app is open, and saving is tried again."));
    if TRYING.swap(true, Ordering::SeqCst) { return; }
    tauri::async_runtime::spawn(async {
        for wait in SAVE_AGAIN {
            tokio::time::sleep(wait).await;
            if tokio::task::spawn_blocking(store::save_chats).await.is_ok_and(|r| r.is_ok()) { break; }
        }
        TRYING.store(false, Ordering::SeqCst);
    });
}

// Read and change this flag only while holding RUN, so restart and turn admission are exclusive.
static RESTARTING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub struct Restart;

/// The relay holds its setup lock while checking. A later look or turn sees that reservation.
pub(crate) fn check_relay_idle() -> Result<(), String> {
    let run = RUN.lock().unwrap();
    if run.iter().any(Option::is_some) || beside::running() || RESTARTING.load(Ordering::Relaxed) {
        return Err("Wait until Gemini is done in every chat, or stop it, then set up the stable address.".into());
    }
    Ok(())
}

pub fn reserve_account_change(continuing: Option<u64>) -> Result<Restart, String> {
    let run = RUN.lock().unwrap();
    if run.iter().flatten().any(|r| continuing != Some(r.turn) || r.stop || r.ever_sent || r.worker.is_some()) || beside::running() {
        return Err("Wait until Gemini is done in every chat, or stop it, then switch accounts.".into());
    }
    if crate::relay::setup_running() { return Err("Wait for the stable address setup to finish.".into()); }
    if continuing.is_some_and(|turn| !run.iter().flatten().any(|r| r.turn == turn)) {
        return Err("That turn has ended.".into());
    }
    if RESTARTING.swap(true, Ordering::Relaxed) { return Err("The app or account is already restarting.".into()); }
    Ok(Restart)
}

pub fn reserve_restart() -> Result<Restart, String> {
    reserve_restart_when(|| false)
}

pub fn reserve_update() -> Result<Restart, String> {
    reserve_restart_when(|| {
        !autocheck::chats().is_empty() || crate::shell::blocks_update() || crate::terminal::any_command_running() || crate::relay::setup_running()
            || store::inspect_chats(|chats, _| chats.iter().any(|c| c.input.has_queue()))
    })
}

fn reserve_restart_when(work_pending: impl FnOnce() -> bool) -> Result<Restart, String> {
    let run = RUN.lock().unwrap();
    if run.iter().any(Option::is_some) { return Err("Gemini is writing a reply. Restart when it has finished.".into()); }
    if beside::running() { return Err("Gemini is finishing a look. Restart when it has finished.".into()); }
    if work_pending() { return Err("Wait for commands and queued messages before updating.".into()); }
    if RESTARTING.swap(true, Ordering::Relaxed) { return Err("Progravity is already restarting.".into()); }
    Ok(Restart)
}

impl Drop for Restart {
    fn drop(&mut self) {
        let _run = RUN.lock().unwrap();
        RESTARTING.store(false, Ordering::Relaxed);
        interaction::wake_queue();
    }
}

fn ready() -> Result<(), String> {
    match connect::current().as_str() {
        "connected" => Ok(()),
        s => Err(format!("Gemini is not ready yet ({s}).")),
    }
}

struct ModelMenu {
    value: Value,
    prefetched: bool,
}

/// Gemini's last model menu. The first UI request can reuse the startup read.
static MODELS: Mutex<ModelMenu> = Mutex::new(ModelMenu { value: Value::Null, prefetched: false });

pub fn models() -> Value {
    MODELS.lock().unwrap().value.clone()
}

pub fn clear_account_cache(app: &AppHandle) {
    interaction::clear_hold(app);
    crate::gemini::hollow::clear_caches();
    *MODELS.lock().unwrap() = ModelMenu { value: Value::Null, prefetched: false };
    *USAGE.lock().unwrap() = Value::Null;
    let _ = app.emit_to("main", "usage", Value::Null);
}

/// The startup reason for a failed first read of the model list.
fn models_failure(error: &str) -> startup::Reason {
    if crate::gemini::hollow::is_setup_needed(error) { startup::Reason::GeminiSetupNeeded }
    else { startup::Reason::ModelsUnavailable }
}

async fn read_models_hollow(app: &AppHandle, prefetched: bool) -> Result<Value, String> {
    use startup::{Progress, Step};
    let _profile = crate::accounts::PROFILE_OPERATION.try_read().map_err(|_| "The account is changing.")?;
    let first_read = MODELS.lock().unwrap().value.is_null();
    if first_read { startup::work(app, Step::Models, "Reading Gemini’s models", 15); }
    let menu = crate::gemini::hollow::models_menu(app, None)
        .await
        .inspect_err(|e| {
            if first_read { startup::fail(app, Step::Models, models_failure(e)); }
        })?;
    *MODELS.lock().unwrap() = ModelMenu { value: menu.clone(), prefetched };
    startup::set(app, Step::Models, Progress::Done);
    Ok(menu)
}

#[tauri::command]
pub async fn models_get(app: AppHandle) -> Result<Value, String> {
    ready()?;
    {
        let mut cached = MODELS.lock().unwrap();
        if std::mem::take(&mut cached.prefetched) { return Ok(cached.value.clone()); }
    }
    read_models_hollow(&app, false).await
}

/// A turn to start: the user's message in a chat, or a subagent's brief in a new chat.
#[derive(Clone)]
pub struct NewTurn {
    /// An existing chat (the user's follow-up), or None for a new chat.
    pub chat: Option<String>,
    /// The project of a new chat (an existing chat always works in its own).
    pub project: String,
    pub text: String,
    /// Attachment ids (the user's turns only).
    pub files: Vec<String>,
    /// Queued attachments, checked before claiming the item.
    pub media: Vec<attach::Attachment>,
    pub mode: Option<String>,
    pub level: Option<String>,
    pub permission: Permission,
    pub worker: Option<Worker>,
    pub resend: Option<String>,
    pub confirmed_media: Option<String>,
}

/// A turn that holds its page and is ready to drive.
pub struct Started {
    pub chat: String,
    pub turn: u64,
    page: Page,
    msg: String,
    text: String,
    preamble: String,
    files: Vec<attach::Attachment>,
    mentions: Vec<String>,
    choice: Option<Value>,
    continued: bool,
    resume_workers: bool,
    outgoing: crate::hooks::Outgoing,
    engine: Option<Engine>,
}

/// A temporary wait for an entry or workspace, or a failure that needs attention.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Wait(String),
    Fail(String),
}

impl From<Refused> for String {
    fn from(r: Refused) -> String {
        match r { Refused::Wait(e) | Refused::Fail(e) => e }
    }
}

/// Users may take any entry. Workers also observe the limit in Settings.
pub enum Pick {
    User,
    Worker(usize),
    #[cfg(harness)]
    Harness(usize),
}

fn extra_page(app: &AppHandle, runs: &[Option<Run>], worker: bool) -> Result<Page, Refused> {
    use Refused::Wait;
    let free: Vec<_> = Page::all().skip(1).filter(|p| runs[p.i()].is_none() && !p.unavailable()).map(Page::entry).collect();
    // A page whose last turn was stopped mid-reply rests first, so a late call cannot reach this turn.
    let free = crate::binding::rank_for_new_turn(&free, Instant::now())
        .map_err(|wait| Wait(format!("Waiting {} s for a Gemini page to settle after a stop.", wait.as_secs().max(1))))?;
    let state = app.state::<crate::server::Shared>();
    let mut conn = state.lock().unwrap();
    let (_, capacity) = conn.capacity();
    // An idle main page is reserved for users. Otherwise leave a ready extra.
    if worker && runs[0].is_some() {
        let ready = |i: usize| i < conn.live.len() && conn.relay_ready(i);
        if free.iter().filter(|&&i| ready(i)).count() < 2 {
            let missing: Vec<_> = free.iter().copied().filter(|&i| !ready(i)).collect();
            conn.request_free(&missing);
            return Err(Wait("Keeping the last free connection for your messages.".into()));
        }
    }
    if runs.iter().flatten().filter(|r| !r.snapshot).count() >= capacity {
        return Err(Wait("Waiting for a free connection.".into()));
    }
    let i = conn.request_free(&free).ok_or_else(||
        Wait("Waiting for a free connection. Extra pages need a stable address (Settings, Connection).".into()))?;
    if !conn.relay_ready(i) {
        // Race a new link against another reply finishing. Neither gets reserved.
        return Err(Wait(format!("Waiting for {} to connect.", conn.saved.entry(i).title(i))));
    }
    Ok(Page::from_entry(i))
}

/// Claim a page, save the user's message (or the brief) and the empty reply, and register the
/// turn, all under the run lock, so two starts cannot take one page and a deletion cannot slip
/// between the checks and the store.
pub fn start_turn(app: &AppHandle, t: NewTurn, pick: Pick) -> Result<Started, Refused> {
    start_turn_locked(app, t, pick, &mut RUN.lock().unwrap(), None)
}

fn start_turn_locked(app: &AppHandle, t: NewTurn, pick: Pick, g: &mut [Option<Run>; PAGES], queued: Option<&str>) -> Result<Started, Refused> {
    start_turn_with_mentions(app, t, pick, g, queued, Vec::new())
}

fn start_turn_with_mentions(app: &AppHandle, t: NewTurn, pick: Pick, g: &mut [Option<Run>; PAGES], queued: Option<&str>,
                            mentions: Vec<String>) -> Result<Started, Refused> {
    use Refused::{Fail, Wait};
    // An existing chat always works in its own project, whatever the UI sent.
    let existing = t.chat.as_deref().map(|id| store::chat(id).ok_or(Fail("That chat no longer exists.".into()))).transpose()?;
    let harness = existing.as_ref().is_some_and(|c| c.harness_run.is_some());
    #[cfg(harness)]
    let harness_pick = matches!(pick, Pick::Harness(_));
    #[cfg(not(harness))]
    let harness_pick = false;
    if harness_pick != harness || harness && t.permission != Permission::FullAccess {
        return Err(Fail("Harness chats can only start through their run.".into()));
    }
    if harness && existing.as_ref().is_some_and(|c| c.account_id != crate::accounts::active_id(app)) {
        return Err(Fail("The active Gemini account changed.".into()));
    }
    #[cfg(harness)]
    let pick = match pick { Pick::Harness(n) => Pick::Worker(n), other => other };
    if let Some(chat) = &existing {
        if receipt::unresolved(chat) != t.resend.as_deref() { return Err(Fail(receipt::SETTLE.into())); }
    }
    let parent = t.worker.as_ref().map(|w| w.parent.as_str());
    let project = existing.as_ref().map_or(t.project.as_str(), |c| c.project.as_str());
    if workspace_mutating(project) { return Err(Wait(WORKSPACE_BUSY.into())); }
    // A new chat without a project gets its id and folder now, so the turn has its root.
    let reserved = (existing.is_none() && parent.is_none() && project == store::PLAIN)
        .then(store::reserve_plain_chat).transpose().map_err(Fail)?;
    let reserved = reserved.as_ref().map(store::Reservation::id);
    let workspace_chat = existing.as_ref().map(|c| c.id.as_str()).or(parent).or(reserved);
    let mut p = store::workspace_project(project, workspace_chat).map_err(Fail)?;
    let mut root = crate::files::workspace_root(project, workspace_chat).map_err(Fail)?;
    if let Some(copy) = t.worker.as_ref().and_then(|w| w.copy.as_ref()).filter(|_| existing.is_none()) {
        crate::git::copies::root(&store::folder().map_err(Fail)?, project, copy).map_err(Fail)?;
        p.path.clone_from(&copy.path);
        root = copy.path.clone().into();
    }
    crate::files::validate_mentions(&root, &mentions).map_err(Fail)?;
    let media = t.media;
    if media.iter().any(|a| a.is_project_media() && !a.belongs_to(&root)) { return Err(Fail("The project folder changed.".into())); }
    if t.files.len() + media.len() > attach::MAX_FILES {
        return Err(Fail(format!("Gemini takes up to {} files per message.", attach::MAX_FILES)));
    }
    let msg = store::new_id();
    let model = [t.mode.clone(), t.level.clone()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    let label = if model.is_empty() { t.permission.label().to_string() } else { format!("{model} · {}", t.permission.label()) };
    let choice = (t.mode.is_some() || t.level.is_some() || agents::enabled() || t.worker.is_some()).then(|| json!({ "mode": t.mode, "level": t.level }));
    if RESTARTING.load(Ordering::Relaxed) { return Err(Wait("Progravity is restarting.".into())); }
    if crate::relay::setup_running() { return Err(Wait("The stable address is being set up. Wait for setup to finish.".into())); }
    if t.chat.as_ref().is_some_and(|c| g.iter().flatten().any(|r| r.chat == *c)) {
        return Err(Fail("Gemini is still answering in this chat. Wait or stop it first.".into()));
    }
    let family = parent.or(t.chat.as_deref());
    if !harness && g.iter().flatten().any(|r| Some(apart::family(r)) == family && r.project_id != p.id) {
        return Err(Wait("Waiting for this chat's work in another project.".into()));
    }
    if mixes_harness(g.iter().flatten().map(|r| (r.harness, r.snapshot)), harness) {
        return Err(Wait(if harness { "Waiting for the running chat to finish." } else { "Waiting for the Harness² run's current step to finish." }.into()));
    }
    let page = match pick {
        Pick::User if g[0].is_none() && Page::MAIN.unavailable() =>
            return Err(Wait("Gemini's page is unavailable. Check the connection before sending.".into())),
        Pick::User if g[0].is_none() => Page::MAIN,
        Pick::User => extra_page(app, g, false)?,
        Pick::Worker(n) => {
            if !harness && interaction::message_ready(g) {
                return Err(Wait("Waiting for your message to go first.".into()));
            }
            if g.iter().flatten().filter(|r| r.worker.is_some() || r.harness).count() >= n {
                return Err(Wait(format!("Waiting for a free subagent page ({n} at once, see Settings, General).")));
            }
            extra_page(app, g, !harness)?
        }
        #[cfg(harness)]
        Pick::Harness(_) => unreachable!(),
    };
    let active = active_chats(g);
    let account = crate::accounts::active_id(app);
    let handoff = match (existing.as_ref(), t.resend.as_deref()) {
        // A subagent that goes on after a pause, an error or the limit has no finished reply to continue from. Sent to
        // its old address, Gemini would answer in a new conversation, whose calls are refused as another chat's.
        // Another account does not have its conversation, and one that went on often is too long for more.
        (Some(chat), _) if chat.parent.is_some() => (!harness && (chat.hollow_token.is_none() && !handoff::stopped(chat) || chat.account_id != account
            || crate::api::settings().compact_at.is_some_and(|n| crate::tokens::conversation(chat.context_share().0) >= u64::from(n))))
            .then(|| handoff::recovery(chat, &root)),
        (Some(chat), Some(reply)) => handoff::prepare_resend(chat, reply).map_err(Fail)?,
        (Some(chat), None) if !harness => {
            handoff::prepare(chat, crate::api::settings().compact_at, chat.input.is_user_message(queued), &account, &root)
                .or_else(|| handoff::prepare_legacy_hollow(chat, &root))
        }
        (Some(_), None) => None,
        (None, _) => None,
    };
    let moved = existing.as_ref().is_some_and(|c| c.project_context_pending);
    // A conversation that has an older system prompt (or none: chats from before it) gets the
    // current one with its next message.
    let stale_prompt = existing.as_ref().is_some_and(|c| c.prompt_version < crate::prompt::VERSION);
    let fresh = existing.as_ref().is_none_or(|c| !c.has_conversation()) || handoff.is_some() || moved;
    let mut context_told = None;
    let (mut preamble, included) = if fresh {
        if harness { agent_files::harness_message(&root, &p).map_err(Fail)? }
        else {
            // A new chat gets the style that the store gives it (store.rs `prepare_chat`). A subagent has none.
            let style = if t.worker.is_some() { None } else { existing.as_ref().map_or_else(|| crate::api::settings().answer_style, |c| c.style.clone()) };
            let (text, included, parts) = agent_files::first_message(&root, &p, t.worker.is_none() && agents::enabled(), style.as_deref());
            context_told = Some(noticed::known(&parts));
            (text, included)
        }
    } else if stale_prompt {
        (crate::prompt::system_for(&p, t.worker.is_none() && agents::enabled()), vec![])
    } else {
        Default::default()
    };
    let (main, main_told) = if t.worker.is_some() || harness || !agents::enabled() { (None, None) } else { crate::main_chat::note(existing.as_ref(), &p, fresh) };
    if !harness { preamble.push_str(&apart::beside(g, family, &root)); }
    if let Some(note) = apart::note(existing.as_ref().filter(|_| t.worker.is_none() && !harness), fresh) {
        if !preamble.is_empty() && !preamble.ends_with("\n\n") { preamble.push_str("\n\n"); }
        preamble.push_str(&note);
    }
    if moved {
        preamble.insert_str(0, "The project folder for this chat changed. Inspect the current folder before using paths from earlier turns.\n\n");
    }
    let switched = handoff.is_some();
    let resume_workers = matches!(handoff.as_ref().map(|h| h.reason), Some(handoff::Reason::Auto | handoff::Reason::Recovery | handoff::Reason::Compact | handoff::Reason::Account));
    if let Some(h) = &handoff {
        preamble.push_str(&h.preamble);
        if let Some(list) = existing.as_ref().and_then(|c| crate::shell::still_running(&c.id)) { preamble.push_str(&list); }
    }
    // A summary can omit the tail of a partial reply and individual tool results.
    if let Some(note) = existing.as_ref().filter(|_| handoff.is_none() || resume_workers)
        .and_then(|c| handoff::cut_off(c, &root)) {
        if !preamble.is_empty() && !preamble.ends_with("\n\n") { preamble.push_str("\n\n"); }
        preamble.push_str(&note);
    }
    if let Some(main) = main {
        if !preamble.is_empty() && !preamble.ends_with('\n') { preamble.push('\n'); }
        preamble.push_str(&main);
    }
    let bangs = existing.as_ref().and_then(|chat| {
        if let Some(reply) = &t.resend {
            receipt::retry_source(chat, reply).ok().and_then(|(user, _)| user.bang_context.clone())
        } else if !chat.input.takes_shell_output(queued) {
            None
        } else {
            bang_context(&chat.pending_bangs, &root)
        }
    });
    add_bang_context(&mut preamble, bangs.as_deref());
    let mut receipt = receipt::Receipt::new(t.permission, &t.text);
    receipt.resend_of = t.resend.clone();
    let wake = existing.as_ref().and_then(|c| match &t.resend {
        Some(reply) => receipt::retry_source(c, reply).ok().map(|(asked, _)| asked.wake.clone()),
        None => c.input.wake_of(queued).map(<[_]>::to_vec),
    }).unwrap_or_default();
    // Its hooks changed since the user approved them: said once, above the first reply they do not check.
    let hooks_note = if harness || t.worker.is_some() { None } else { crate::hooks::paused_notice(&p, &root) };
    let outgoing = if harness { Default::default() } else {
        crate::hooks::Outgoing {
            starts: fresh.then(|| if existing.as_ref().is_some_and(store::Chat::has_conversation) { "compact" } else { "startup" }),
            prompt: (t.worker.as_ref().is_none_or(|w| w.said > 0) && wake.is_empty()).then(|| t.text.clone()),
            agent: t.worker.as_ref().map(|w| agents::agent_name(&w.job)),
        }
    };
    let apart = existing.as_ref().filter(|c| c.parent.is_none() && !harness && c.worktree.as_ref().is_some_and(store::ChatWorktree::is_copy))
        .map(|_| crate::git::copies::State::Works { settles: vec![] });
    let create = || attach::claim(&t.files, |files| {
        let name = if !t.text.trim().is_empty() { t.text.as_str() }
            else { files.first().map_or("Mentioned files", |file| file.name.as_str()) };
        // The other running chats must not be evicted at the history limit.
        store::start_turn_for_account(t.chat.as_deref().or(reserved), &active, parent, &p.id, &title(name), [
            store::Message { role: "user".into(), text: t.text.clone(), files: files.iter().chain(&media).map(attach::Attachment::record).collect(),
                             mentions: mentions.clone(), instructions: included, handoff, bang_context: bangs, wake, said: t.chat.is_some() && t.worker.as_ref().is_some_and(|w| w.said > 0), ..Default::default() },
            store::Message { id: msg.clone(), role: "gemini".into(), mode: Some(label), tokens: Some(0),
                             account_note: hooks_note.map(Into::into), receipt: Some(receipt), apart, ..Default::default() },
        ], (queued, &account, Some(&json!({ "mode": t.mode, "level": t.level })))).map_err(|e| format!("Your message was not sent: chats could not be saved ({e})."))
            .and_then(|id| match t.worker.as_ref().and_then(|w| w.copy.as_ref()).filter(|_| existing.is_none()) {
                Some(copy) => agents::copy::hand_over(&id, copy).inspect_err(|_| { let _ = store::delete_chat(&id); }).map(|()| id),
                None => Ok(id),
            })
    });
    let (id, mut files) = match &t.worker {
        Some(w) if !agents::queued_with(&w.job, t.permission) => return Err(Wait("The queued subagent changed.".into())),
        Some(w) => agents::claim(&w.job, w.said, create),
        None => create(),
    }.map_err(Fail)?;
    files.extend(media);
    let turn = NEXT_TURN.fetch_add(1, Ordering::Relaxed);
    // Written between the choice of this job and now.
    let steering = t.worker.as_ref().is_some_and(|w| !agents::words::unread(&w.job).is_empty());
    if !harness && t.worker.is_none() { hold_subagents(g, &id, t.permission); }
    attention_changed(app);
    g[page.i()] = Some(Run { harness, snapshot: false, confirmed_media: t.confirmed_media, turn, project_id: p.id.clone(), project: root, chat: id.clone(), msg: msg.clone(), tools: vec![], trace: Default::default(), stop: false, page_failed: false, generated: vec![],
                    queued_id: queued.map(str::to_owned),
                    sent: None, folder: Default::default(), permission: t.permission, permission_version: 0, blocked: false,
                    asks: vec![], results: vec![], choice: choice.clone(), seen: None, ever_sent: false, worker: t.worker,
                    gate: None, card_error: None, question_keys: Default::default(), has_input: store::chat(&id).is_some_and(|c| c.input.has_pending()), steering, main_told, context_told, rounds: Default::default() });
    crate::server::DEMAND.notify_one();
    crate::awake::set_running(app, true);
    autocheck::cancel(&id);
    // Its subagents' questions move into this reply.
    let alone: Vec<u64> = workers_of(g, &id).map(|r| r.turn).collect();
    for &turn in &alone { emit_approval(detached_ask(&id, turn, None)); }
    if !alone.is_empty() { show_ask_in(g, page); }
    if switched { let _ = app.emit("context", json!({ "chat": id })); }
    interaction::wake_queue(); // The list of open tasks has it from now on.
    Ok(Started { chat: id, turn, page, msg, text: t.text, preamble, files, mentions, choice, continued: t.resend.is_some(), resume_workers, outgoing, engine: None })
}

/// An interrupted subagent can go on in its chat: Gemini has the conversation, and no message of it is unclear.
pub(crate) fn can_go_on(chat: &store::Chat) -> bool { chat.has_conversation() && receipt::unresolved(chat).is_none() }

/// `f` with the reply that runs in `chat`, its turn and message, while none can start or end.
#[cfg(windows)]
pub(crate) fn beside_runs<T>(chat: &str, f: impl FnOnce(Option<(u64, String)>) -> T) -> T {
    let runs = RUN.lock().unwrap();
    f(runs.iter().flatten().find(|r| r.chat == chat && r.worker.is_none()).map(|r| (r.turn, r.msg.clone())))
}

fn active_chats(runs: &[Option<Run>]) -> Vec<String> {
    runs.iter().flatten().flat_map(|r| std::iter::once(r.chat.clone()).chain(r.worker.as_ref().map(|w| w.parent.clone()))).collect()
}

/// `alone`: its subagents count too. A message of the user goes out beside them.
fn background_busy(runs: &[Option<Run>], chat: &str, alone: bool) -> bool {
    let matches = |run: &Run| run.chat == chat || alone && run.worker.as_ref().is_some_and(|worker| worker.parent == chat);
    runs.iter().flatten().any(matches)
        || store::chat(chat).is_some_and(|chat| chat.input.has_pending())
}

/// A program's message to a chat whose last task has not ended yet.
pub(crate) const TASK_OPEN: &str = "Another task is still open in this chat.";

pub(crate) fn enqueue_background<T>(
    app: &AppHandle, turn: NewTurn, title: Option<&str>, fresh: Option<&str>, previous: Option<&str>,
    origin: interaction::BackgroundOrigin,
    accepted: impl FnOnce(&Value) -> Result<T, String>,
) -> Result<T, String> {
    ready()?;
    let mut runs = RUN.lock().unwrap();
    interaction::check_queue_not_paused(turn.chat.as_deref())?;
    if turn.chat.as_deref().is_some_and(|id| store::chat(id).is_none_or(|chat| chat.project != turn.project)) {
        return Err("Choose a chat in the selected project.".into());
    }
    if matches!(origin, interaction::BackgroundOrigin::Bridge)
        && turn.chat.as_deref().is_some_and(|id| crate::connected::shown(id) || background_busy(&*runs, id, false) || late::unfinished(id)) {
        return Err(TASK_OPEN.into());
    }
    if previous.is_some_and(|chat| background_busy(&*runs, chat, true)) {
        return Err("The previous scheduled run is still active or queued.".into());
    }
    let new = turn.chat.is_none();
    let queued = interaction::enqueue_with_title(app, turn, vec![], &mut runs, (title, fresh), Some(origin))?;
    let result = accepted(&queued);
    if result.is_err() && new {
        if let Some(chat) = queued["chat"].as_str() {
            if store::delete_chat(chat).is_err() { store::hold_queue(chat); }
            interaction::queue_changed(app);
        }
    }
    result
}

#[tauri::command(async)]
pub fn chat_compact(app: AppHandle, webview: tauri::Webview, chat: String, notes: Option<String>) -> Result<(), String> {
    attach::main_only(&webview)?;
    compact(&app, &chat, notes.unwrap_or_default())
}

/// The next message starts a new conversation with a summary of this one.
pub(crate) fn compact(app: &AppHandle, chat: &str, notes: String) -> Result<(), String> {
    if notes.len() > handoff::NOTES_BYTES { return Err("Handoff notes can be at most 8,000 bytes.".into()); }
    let runs = RUN.lock().unwrap();
    store::update_chat_atomic(chat, |c| {
        if c.parent.is_some() || c.harness_run.is_some() { return Err("Context handoff is available for regular chats only.".into()); }
        c.compact_notes = Some(notes);
        if c.compact_snapshot.is_none() { c.snapshot_attempted = None; }
        Ok(())
    })?;
    if !runs.iter().flatten().any(|r| r.chat == chat) && crate::api::settings().compact_snapshot {
        let page = store::chat(chat).and_then(|c| c.last_page)
            .filter(|&i| i < app.state::<crate::server::Shared>().lock().unwrap().live.len()).map_or(Page::MAIN, Page::from_entry);
        let guard = engine_lock(page).try_lock().ok();
        tauri::async_runtime::spawn(snapshot::manual(app.clone(), chat.to_owned(), page, guard));
    }
    Ok(())
}

/// Preview the structured handoff summary that /compact or Fork would pass to a fresh Gemini conversation.
#[tauri::command(async)]
pub fn chat_handoff_preview(
    webview: tauri::Webview,
    chat: String,
    notes: Option<String>,
) -> Result<handoff::Preview, String> {
    attach::main_only(&webview)?;
    if let Some(ref n) = notes {
        if n.len() > handoff::NOTES_BYTES {
            return Err("Handoff notes can be at most 8,000 bytes.".into());
        }
    }
    let saved = store::chat(&chat).ok_or("That chat no longer exists.")?;
    if saved.parent.is_some() || saved.harness_run.is_some() {
        return Err("Context handoff is available for regular chats only.".into());
    }
    let root = crate::files::workspace_root(&saved.project, Some(&chat))?;
    Ok(handoff::preview(&saved, &root, notes.as_deref()))
}

/// Fork a chat into a brand-new chat in the same project carrying a user-reviewed handoff summary.
#[tauri::command(async)]
pub fn chat_fork(
    app: AppHandle,
    webview: tauri::Webview,
    chat: String,
    preamble: String,
    title: Option<String>,
) -> Result<Value, String> {
    attach::main_only(&webview)?;
    let preamble = preamble.trim();
    if preamble.is_empty() {
        return Err("Handoff summary cannot be empty.".into());
    }
    if preamble.len() > handoff::FORK_PREAMBLE_BYTES {
        return Err("Handoff summary is too large (at most 120,000 bytes).".into());
    }
    let saved = store::chat(&chat).ok_or("That chat no longer exists.")?;
    if saved.parent.is_some() || saved.harness_run.is_some() {
        return Err("Only top-level chats can be forked.".into());
    }
    let summary = fork_at(&saved, preamble.to_owned(), title)?;
    let _ = app.emit_to("main", "chat-organized", &summary);
    Ok(json!(summary))
}

pub(crate) fn fork_at(saved: &store::Chat, preamble: String, title: Option<String>) -> Result<store::ChatSummary, String> {
    let raw_title = title
        .map(|t| t.trim().to_owned())
        .filter(|t| !t.is_empty())
        .unwrap_or_else(|| {
            let base = saved.title.trim();
            let base = if base.is_empty() { "Untitled chat" } else { base };
            let mut candidate = format!("{base} (continued)");
            if candidate.chars().count() > 160 {
                let keep: String = base.chars().take(148).collect();
                candidate = format!("{} (continued)", keep.trim_end());
            }
            candidate
        });
    let from_tokens = crate::tokens::conversation(saved.context_share().0);
    let runs = RUN.lock().unwrap();
    let mut active = active_chats(&*runs);
    active.push(saved.id.clone());
    store::fork_chat(&saved.id, &active, raw_title, preamble, saved.url.clone(), from_tokens)
}

#[tauri::command]
#[expect(clippy::too_many_arguments, reason = "the named arguments are the existing flat Tauri IPC contract")]
pub async fn chat_send(app: AppHandle, webview: tauri::Webview, chat: Option<String>, project: String, text: String,
                       mode: Option<String>, level: Option<String>, permission: Permission,
                       files: Option<Vec<String>>, mentions: Option<Vec<String>>, confirmed_media: Option<String>) -> Result<Value, String> {
    attach::main_only(&webview)?;
    ready()?;
    let files = files.unwrap_or_default();
    let mentions = mentions.unwrap_or_default();
    if text.trim().is_empty() && files.is_empty() && mentions.is_empty() {
        return Err("Write a message first.".into());
    }
    let t = NewTurn { chat, project, text, files, media: vec![], mode, level, permission, worker: None, confirmed_media, resend: None };
    send_or_queue(&app, t, mentions)
}

/// The user is typing a message. Google reads our tool lists meanwhile, so the message does not wait for that.
#[tauri::command]
pub async fn chat_typing(app: AppHandle, webview: tauri::Webview, mode: Option<String>, level: Option<String>) -> Result<(), String> {
    use crate::gemini::hollow;
    attach::main_only(&webview)?;
    ready()?;
    if interaction::holding() || !hollow::tools_stale(&app) { return Ok(()); }
    let catalog = hollow::models(&app).await?;
    let (hex, mode, think) = crate::gemini::protocol::resolve_model_choice(&catalog, mode.as_deref(), level.as_deref())?;
    // The message itself reads again what was missed.
    hollow::freshen_tools(&app, (&hex, mode, think)).await.map(drop)
}

/// A new chat from the message box that opens over any program (ask.rs). It goes through the queue, so it starts as a
/// scheduled one does: at once when nothing runs, and the window hears of it. Never in a mode that new chats do not
/// start in by themselves.
pub(crate) fn ask_anywhere(app: &AppHandle, project: String, text: String, mode: Option<String>, level: Option<String>, permission: Permission) -> Result<Value, String> {
    ready()?;
    if text.trim().is_empty() { return Err("Write a message first.".into()); }
    if permission.rank() > Permission::AcceptEdits.rank() { return Err("A new chat starts in Plan, Ask first or Accept edits.".into()); }
    let t = NewTurn { chat: None, project, text, files: vec![], media: vec![], mode, level, permission, worker: None, confirmed_media: None, resend: None };
    let (queued, busy) = {
        let mut runs = RUN.lock().unwrap();
        let busy = runs.iter().flatten().next().is_some() || interaction::has_queue() || interaction::holding();
        (interaction::enqueue_send(app, t, vec![], &mut runs)?, busy)
    };
    let chat = queued["chat"].as_str().unwrap_or_default();
    if let Some(c) = store::chat(chat) { let _ = app.emit_to("main", "chat-organized", c.summary()); }
    interaction::wake_queue();
    let tells = crate::api::settings().notifications.replies != crate::api::ReplyNotifications::Never;
    Ok(json!({ "chat": chat, "waits": busy, "tells": tells }))
}

/// Preserve order within one chat.
fn send_or_queue(app: &AppHandle, t: NewTurn, mentions: Vec<String>) -> Result<Value, String> {
    let started = {
        let mut runs = RUN.lock().unwrap();
        let queue = interaction::has_queue() || interaction::holding()
            || runs.iter().flatten().any(|r| t.chat.as_ref() == Some(&r.chat));
        if queue { return interaction::enqueue_send(app, t, mentions, &mut runs); }
        let main = if runs[0].is_none() {
            let Ok(guard) = engine_lock(Page::MAIN).try_lock() else {
                return interaction::enqueue_send(app, t, mentions, &mut runs);
            };
            Some(guard)
        } else { None };
        match start_turn_with_mentions(app, t.clone(), Pick::User, &mut runs, None, mentions.clone()) {
            Ok(mut started) => {
                started.engine = main.map(|guard| Engine::new(Page::MAIN, guard));
                wake::user_wrote(&started.chat, started.turn);
                crate::connected::sent_here(&started.chat);
                started
            }
            Err(Refused::Wait(_)) => return interaction::enqueue_send(app, t, mentions, &mut runs),
            Err(Refused::Fail(e)) => return Err(e),
        }
    };
    let out = json!({ "chat": started.chat, "turn": started.turn, "reply": started.msg });
    tauri::async_runtime::spawn(drive(app.clone(), started, None));
    Ok(out)
}

#[tauri::command]
pub async fn chat_resend(app: AppHandle, webview: tauri::Webview, chat: String, reply: String,
                         confirmed: bool, files: Option<Vec<String>>, model: Option<receipt::Model>) -> Result<Value, String> {
    attach::main_only(&webview)?;
    if !confirmed { return Err("Send this message again? Gemini may run its tools twice.".into()); }
    ready()?;
    let started = {
        let mut runs = RUN.lock().unwrap();
        let saved = store::chat(&chat).ok_or("That chat no longer exists.")?;
        if saved.parent.is_some() || saved.harness_run.is_some() { return Err("Only a regular chat can resend an uncertain turn.".into()); }
        let (input, previous) = receipt::retry_source(&saved, &reply)?;
        if saved.account_id != crate::accounts::active_id(&app) {
            return Err("Switch to the account that sent this message before resending it.".into());
        }
        let files = files.unwrap_or_default();
        if files.len() != input.files.len() {
            return Err("Attach the original files before resending this message.".into());
        }
        let selected = previous.original_attempt().and_then(|a| a.model.clone()).or(model)
            .ok_or("Choose a model before resending this message.")?;
        let started = start_turn_with_mentions(&app, NewTurn {
            chat: Some(chat), project: saved.project.clone(), text: input.text.clone(), files, media: vec![],
            mode: Some(selected.mode), level: selected.level, permission: saved.held(previous.mode), worker: None, confirmed_media: None, resend: Some(reply),
        }, Pick::User, &mut runs, None, input.mentions.clone())?;
        wake::user_wrote(&started.chat, started.turn);
        crate::connected::sent_here(&started.chat);
        started
    };
    let result = json!({ "chat": started.chat, "turn": started.turn, "reply": started.msg });
    tauri::async_runtime::spawn(drive(app, started, None));
    Ok(result)
}

#[tauri::command(async)]
pub fn chat_mark_delivered(app: AppHandle, webview: tauri::Webview, chat: String, reply: String) -> Result<(), String> {
    attach::main_only(&webview)?;
    if store::chat_harness(&chat).is_some() { return Err("That chat no longer exists.".into()); }
    while_idle(|id, _| id == chat, "Wait for the running reply before settling delivery.", || {
        store::update_chat_atomic(&chat, |c| receipt::mark_delivered(c, &reply))
    })??;
    emit_delivery(&app, &chat, &reply, receipt::Delivery::MarkedDelivered);
    interaction::queue_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn chat_check_delivery(app: AppHandle, webview: tauri::Webview, chat: String, reply: String) -> Result<bool, String> {
    attach::main_only(&webview)?;
    if store::chat_harness(&chat).is_some() { return Err("That chat no longer exists.".into()); }
    let _account = crate::accounts::WINDOW_CHANGE.try_lock().map_err(|_| "The account is changing.")?;
    let idle = || while_idle(|_, _| true, "Wait for running replies before checking the conversation.", || ());
    idle()?;
    let engine = engine_on(Page::MAIN).await;
    engine.check()?;
    idle()?;
    let saved = store::chat(&chat).ok_or("That chat no longer exists.")?;
    if saved.account_id != crate::accounts::active_id(&app) {
        return Err("Switch to the account that sent this message before checking its conversation.".into());
    }
    let m = saved.messages.iter().find(|m| m.id == reply && m.role == "gemini").ok_or(receipt::NOT_UNCERTAIN)?;
    let receipt = m.receipt.as_ref().filter(|r| r.delivery == receipt::Delivery::Uncertain).ok_or(receipt::NOT_UNCERTAIN)?;
    gemini::open(&app, true).await?;
    if let Some(path) = receipt.uncertain_path() {
        gemini::eval_on(&app, Page::MAIN, format!("location.href = {}", json!(format!("https://gemini.google.com{path}"))), None).await?;
        Ok(true)
    } else {
        Ok(false)
    }
}

/// A message from another app goes out although an earlier one left its delivery open or the queue paused. Whoever
/// writes there sees one chat, and neither that question nor Continue. Nothing is sent twice: an open delivery counts
/// as arrived, because the user goes on from it. What waits in Progravity's own chats stays the user's to settle here.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn clear_way(app: &AppHandle, chat: Option<&str>) -> Result<(), String> {
    let runs = RUN.lock().unwrap();
    interaction::drop_unseen();
    let open = store::inspect_chats(|chats, _| chats.iter().filter(|c| chat == Some(c.id.as_str()))
        .find_map(|c| Some((c.id.clone(), c.unresolved.clone()?, c.title.clone()))));
    if let Some((id, reply, title)) = open {
        if !crate::connected::has(&id) {
            return Err(format!("Progravity does not know whether a message in “{title}” arrived. Answer that in its window, then send this again."));
        }
        store::update_chat_atomic(&id, |c| receipt::mark_delivered(c, &reply))?;
        emit_delivery(app, &id, &reply, receipt::Delivery::MarkedDelivered);
    }
    interaction::resume_for_app(app, chat)?;
    drop(runs);
    Ok(())
}

fn emit_delivery(app: &AppHandle, chat: &str, reply: &str, delivery: receipt::Delivery) {
    let _ = app.emit("chat-delivery", json!({ "chat": chat, "reply": reply, "delivery": delivery }));
}

/// How a turn ended, for a subagent's job.
pub struct Outcome {
    pub blocks: Value,
    pub error: Option<String>,
    /// Stopped by the user or by cancel_agent.
    pub stopped: bool,
    /// Its Gemini page failed.
    pub crashed: bool,
    /// A prompt of this turn was given to Gemini (it may have reached Gemini).
    pub sent: bool,
    /// The model and thinking level Gemini showed.
    pub seen: Option<(String, String)>,
}

/// What the app recorded of a task, in the replies since it was given.
#[derive(Default)]
pub(crate) struct Work {
    /// The steps of its newest plan that are not completed. None: it has no plan.
    pub open: Option<usize>,
    pub total: usize,
    /// The last reply ran a step that brought something new.
    pub new: bool,
    /// Created or changed with the file tools, in order.
    pub files: Vec<String>,
    /// What the user wrote to it (agents/words.rs), in order.
    pub said: Vec<String>,
    /// The pull requests it worked on, in order.
    pub pulls: Vec<crate::git::prs::links::Link>,
}

/// The pull requests that a recorded step worked on.
pub(crate) fn pulls_of(step: &Value) -> Vec<crate::git::prs::links::Link> { serde_json::from_value(step["pulls"].clone()).unwrap_or_default() }

pub(crate) fn work(messages: &[store::Message]) -> Work {
    let steps: Vec<&Value> = messages.iter().flat_map(|m| &m.tools).collect();
    let ran = |t: &&&Value| t["ok"] == true;
    let planned = |t: &&Value| t["ok"] == true && t["name"] == "update_plan" && t["args"]["plan"].as_array().is_some_and(|p| !p.is_empty());
    // The user asked for more since: once it works on that, its plan from before does not say that this is done.
    let since: Vec<&Value> = messages.iter().rposition(|m| m.said).map_or(vec![], |at| messages[at..].iter().flat_map(|m| &m.tools).collect());
    let outdated = since.iter().any(|t| t["ok"] == true && t["name"] != "update_plan") && !since.iter().any(planned);
    let plan = steps.iter().rev().filter(|_| !outdated).find(|t| planned(t)).and_then(|t| t["args"]["plan"].as_array());
    let mut pulls = vec![];
    for link in steps.iter().flat_map(|t| pulls_of(t)) { if !pulls.contains(&link) { pulls.push(link); } }
    let mut files: Vec<String> = vec![];
    for step in steps.iter().filter(ran) {
        match step["name"].as_str() {
            Some("delete_file") => {
                if let Some(path) = step["args"]["path"].as_str() {
                    if !files.iter().any(|f| f == path) { files.push(path.into()); }
                }
            }
            Some("edit_many_files") => {
                for path in step["args"]["files"].as_array().into_iter().flatten().filter_map(|e| e["path"].as_str()) {
                    if !files.iter().any(|f| f == path) { files.push(path.into()); }
                }
            }
            Some("move_file") => {
                for key in ["from", "to"] {
                    if let Some(path) = step["args"][key].as_str() {
                        if !files.iter().any(|f| f == path) { files.push(path.into()); }
                    }
                }
            }
            _ => {}
        }
        let saved = step["args"]["path"].as_str().filter(|_| step["name"] == "save_image").map(std::borrow::Cow::Borrowed);
        for path in tools::changes::edited(step).into_iter().map(|f| f.path).chain(saved) {
            if !files.iter().any(|f| *f == path) { files.push(path.into()); }
        }
    }
    Work {
        open: plan.map(|p| p.iter().filter(|s| s["status"] != "completed").count()),
        total: plan.map_or(0, Vec::len),
        // A look at a running command always reads the same, and ends with it.
        new: wake::plan_progress(messages) || messages.last().is_some_and(|m| m.tools.iter().any(|t| t["ok"] == true && t["name"] == "write_stdin")),
        files,
        pulls,
        said: messages.iter().flat_map(|m| m.said.then_some(m.text.as_str()).into_iter()
            .chain(m.tools.iter().flat_map(|t| t["steered"].as_array().into_iter().flatten().filter_map(|s| s["text"].as_str())))).map(str::to_owned).collect(),
    }
}

/// Tests only: the reply on page `entry` completed its plan (gemini/sim.rs).
#[cfg(test)]
pub(crate) fn test_complete_plan(entry: usize) {
    let step = json!({ "name": "update_plan", "ok": true, "args": { "plan": [{ "step": "The task", "status": "completed" }] } });
    let Some((chat, msg)) = RUN.lock().unwrap()[entry].as_mut().map(|r| { r.tools.push(step.clone()); (r.chat.clone(), r.msg.clone()) }) else { return };
    store::add_tool(&chat, &msg, step, 0).unwrap();
}

/// Run a started turn to its end: send, follow, recover, save the reply and free the page.
/// `note` goes in front of the prompt Gemini gets (the chat keeps the user's own text).
pub fn drive(app: AppHandle, started: Started, note: Option<String>) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send>> {
    Box::pin(drive_turn(app, started, note))
}

fn turn_prompt(mut preamble: String, text: &str, note: Option<&str>, mentions: &[String]) -> String {
    let file_note = (!mentions.is_empty()).then(|| {
        let paths = serde_json::json!(mentions);
        format!("(Files the user mentioned: {paths}. Read them with read_file if needed.)")
    });
    let content = [note, file_note.as_deref(), (!text.is_empty()).then_some(text)]
        .into_iter().flatten().collect::<Vec<_>>().join("\n\n");
    if !preamble.is_empty() && !content.is_empty() && !preamble.ends_with("\n\n") {
        if !preamble.ends_with('\n') { preamble.push('\n'); }
        preamble.push('\n');
    }
    preamble.push_str(&content);
    preamble
}

async fn wait_for_entry(app: &AppHandle, page: Page) -> Result<(), String> {
    let state = app.state::<crate::server::Shared>();
    tokio::time::timeout(Duration::from_secs(120), async {
        loop {
            if RUN.lock().unwrap()[page.i()].as_ref().is_some_and(|r| r.stop) { return Err(STOPPED.into()); }
            if state.lock().unwrap().connected(page.entry()) { return Ok(()); }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }).await.map_err(|_| format!("{} could not connect in 120 seconds. Check Settings, Connection.", crate::server::title(app, page.entry())))?
}

/// What changed since the last message, for this one (noticed.rs): the text, and the file versions Gemini knows with it.
async fn note_changes(chat: &str, reply: &str) -> (Option<String>, noticed::Known) {
    let Some((root, project, agents, fresh)) = RUN.lock().unwrap().iter().flatten().find(|r| r.msg == reply)
        .map(|r| (r.project.clone(), r.project_id.clone(), r.worker.is_none() && agents::enabled(), r.context_told.is_some())) else { return Default::default() };
    let id = chat.to_owned();
    let looked = tokio::task::spawn_blocking(move || {
        let (moved, before, style) = store::read_chat(&id, |c| (c.project_context_pending, c.context_told.clone(), c.style.clone())).unwrap_or_default();
        let old = before.is_none() && !fresh;
        let (look, now) = noticed::look(&id, &root, &project, (agents, style.as_deref()), moved, before.as_ref().filter(|_| !fresh));
        // A chat from before the app kept this: what stands now counts as known.
        let now = if old { store::project(&project).map(|p| noticed::known(&agent_files::parts(&root, &p, agents, style.as_deref()))) } else { now };
        (look, now)
    }).await;
    let Ok((look, now)) = looked else { return Default::default() };
    if let Some(run) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.msg == reply) {
        if now.is_some() { run.context_told = now; }
    }
    if !look.noticed.is_empty() {
        // The thread shows it with the saved reply.
        let _ = store::update_chat_kept(chat, |c| { c.reply(reply)?.noticed.clone_from(&look.noticed); Ok(()) });
    }
    (look.note, look.knows)
}

async fn drive_turn(app: AppHandle, started: Started, note: Option<String>) {
    let Started { chat: chat_id, turn: turn_id, page, msg, text, preamble, files, mentions, choice, continued, resume_workers, outgoing, engine } = started;
    let slot = page.i();
    let (harness, queued) = RUN.lock().unwrap()[slot].as_ref().map_or((false, None), |run| (run.harness, run.queued_id.clone()));
    crate::schedules::turn_status(&chat_id, queued.as_deref(), "running");
    let (note, finished_jobs) = match note {
        None if agents::enabled() => agents::note_for(&chat_id, resume_workers),
        other => (other, vec![]),
    };
    // Researches that ended since the last message: where their reports are (research.rs).
    let (research, reports) = if harness { Default::default() } else { crate::research::note_for(&chat_id) };
    // Background commands that ended with the app.
    let (lost, lost_ids) = if harness { Default::default() } else { wake::note_for(&chat_id) };
    let (changed, knows) = if harness { Default::default() } else { note_changes(&chat_id, &msg).await };
    // The user's hooks can add to the message, or keep it here.
    let scope = RUN.lock().unwrap()[slot].as_ref().filter(|r| !r.harness).map(Run::hook_scope);
    let (added, mut ready) = match scope {
        Some(scope) => {
            let status = || { let _ = app.emit("chat", json!({ "chat": chat_id, "turn": turn_id, "done": false, "blocks": [], "status": "Running your hooks…" })); };
            let looked = tokio::select! {
                biased;
                _ = wait_for_stop(turn_id) => Err(STOPPED.into()),
                looked = crate::hooks::before_message(&scope, &outgoing, status) => looked,
            };
            match looked { Ok(added) => (added, Ok(())), Err(e) => (None, Err(e)) }
        }
        None => (None, Ok(())),
    };
    let note = [note, research, lost, changed, added.clone()].into_iter().flatten().reduce(|a, b| format!("{a}\n\n{b}"));
    let (prompt, note_sent) = (turn_prompt(preamble, &text, note.as_deref(), &mentions), note);
    // Unpacked while the page gets ready, so counting never waits for it.
    drop(tauri::async_runtime::spawn_blocking(crate::tokens::warm));
    let woke = Instant::now();
    drop(engine);
    if ready.is_ok() && !page.is_main() { ready = wait_for_entry(&app, page).await; }
    let (mut url, _wants_title) = store::chat(&chat_id).map_or((None, false), |c| {
        let retry = c.messages.last().and_then(|m| m.receipt.as_ref()).and_then(|r| r.resend_of.as_deref());
        let url = match retry {
            Some(id) => c.messages.iter().find(|m| m.id == id).and_then(|m| m.receipt.as_ref())
                .and_then(receipt::Receipt::uncertain_path).map(str::to_owned),
            None => c.url.clone(),
        };
        (url, c.wants_gemini_title())
    });
    let staged = if ready.is_ok() && files.iter().any(attach::Attachment::is_project_media) {
        let input = files.clone();
        let staged = tokio::select! {
            biased;
            _ = wait_for_stop(turn_id) => Err(STOPPED.into()),
            result = tokio::task::spawn_blocking(move || attach::MediaUploads::stage(input)) => result.map_err(|e| e.to_string()).and_then(|r| r),
        };
        match staged {
            Ok(staged) => Some(staged),
            Err(e) => { ready = Err(e); None }
        }
    } else { None };
    let uploads = staged.as_ref().map_or(files.as_slice(), |s| s.files.as_slice());
    log::add(format!("chat: {} ready in {} ms", page.label(), woke.elapsed().as_millis()));
    // What commands of this chat had to tell when the message went out. It counts as told once Gemini has worked
    // with it, and goes along again when the message does.
    let mut news = None;
    let mut result = match ready {
        Ok(()) => turn_hollow(&app, page, &chat_id, url.clone(), &prompt, uploads, choice.as_ref(), &mut news, false).await,
        Err(e) => Err((Value::Array(vec![]), e)),
    };
    let mut marked = false;
    if let Err((_, error)) = &result {
        if let Some(reset) = error.strip_prefix(USAGE_LIMIT).map(str::to_string) {
            let model = choice.as_ref().and_then(|c| c["mode"].as_str());
            crate::accounts::mark_limit(&app, model);
            marked = true;
            // Not told: another account's message takes it, or the next one here.
            drop(news.take());
            let can_continue = !page.failed() && RUN.lock().unwrap()[slot].as_ref()
                .is_some_and(|r| !r.stop && !r.ever_sent && r.worker.is_none());
            let action = crate::accounts::limit_action(continued, crate::api::settings().auto_switch_account)
                .filter(|_| can_continue && !harness);
            if let Some(action) = action {
                // Hollow engine holds no per-page WebView2 guard.
                let resume = crate::accounts::continue_at_limit(&app, &chat_id, turn_id, model, &reset, action).await;
                match resume {
                    Ok(Some(note)) => match prepare_fresh_retry(&app, &chat_id, &msg, Some(&note)) {
                        Ok(mut preamble) => {
                            // The hooks have had this message.
                            if let Some(added) = &added { preamble = format!("{}\n\n{added}\n", preamble.trim_end()); }
                            if !page.is_main() { app.state::<crate::server::Shared>().lock().unwrap().request_relay(page.entry()); }
                            let _ = app.emit_to("main", "account-continued", json!({ "chat": chat_id, "turn": turn_id, "note": note }));
                            let _ = app.emit("context", json!({ "chat": chat_id }));
                            drive(app, Started { chat: chat_id, turn: turn_id, page, msg, text, preamble, files, mentions, choice, continued: true, resume_workers: true, outgoing: Default::default(), engine: None }, None).await;
                            return;
                        }
                        Err(e) => result = Err((json!([]), e)),
                    },
                    Ok(None) => {}
                    Err(e) => result = Err((json!([]), format!("{error}. {e}"))),
                }
            }
        }
    }
    if result.is_ok() { agents::mark_noted(&finished_jobs); }
    // Some models (seen with 4 Neon) sometimes answer as if they had no tools ("I can't access
    // your local files"), often right after calling them. Up to twice:
    // - If tools ran, their answering step missed the results: paste the results into the
    //   same Gemini chat as text. Nothing runs again.
    // - If no tool ran, ask again: a first message goes to a fresh Gemini chat and the failed
    //   one is deleted, so refusals do not pile up in Gemini's memory of past chats; in an
    //   ongoing chat a short follow-up asks for the tools.
    let (mut failed, mut note) = (vec![], None);
    let mut error_only = false;
    // What went out last, for the case that Google does not answer it.
    let (mut sent, mut sent_files) = (prompt.clone(), uploads);
    let (mut waits, mut attempt) = (AGAIN.iter().enumerate(), 0);
    loop {
        if page.failed() { break; }
        if !harness && unanswered(&result, turn_id) {
            let Some((n, wait)) = waits.next() else {
                error_only = result.is_ok();
                if let Err((_, e)) = &mut result { *e = gemini::hollow::still_silent(e, AGAIN.len() + 1); }
                break;
            };
            log::add(format!("chat: Gemini did not answer, asking again in {} s ({}/{})", wait.as_secs(), n + 1, AGAIN.len()));
            let _ = app.emit("chat", json!({ "chat": chat_id, "turn": turn_id, "done": false, "blocks": [],
                "wait": true, "status": format!("Gemini is taking longer than usual. Asking again in {}.", in_words(*wait)) }));
            let silent = result.is_err();
            if let Ok((blocks, _)) = &result {
                let replaced = count_reply(blocks).await;
                if let Err(e) = store::add_tokens(&chat_id, &msg, replaced) { store_failed(&app, &e); }
            }
            tokio::select! {
                biased;
                _ = wait_for_stop(turn_id) => { result = Err((json!([]), STOPPED.into())); break; }
                _ = tokio::time::sleep(*wait) => {}
            }
            // A message that opened a conversation stays in it as well. Google keeps it there unanswered: after a summary
            // went out three times into new conversations without an answer, a short message in the last one was
            // answered with the whole summary known (live 2026-12-28).
            if silent && url.is_none() {
                if let Some(u) = opened(&chat_id, &msg) {
                    gemini::hollow::aborted(page.entry(), Some(&u)).await;
                    if gemini::hollow::stopped_at_google(&u) { url = Some(u); }
                }
            }
            // The conversation goes on when Google has stopped the silent reply. Nobody knows what it still
            // writes otherwise, so the message moves to a new one with a summary.
            if let Some(u) = url.clone().filter(|_| silent) {
                gemini::hollow::aborted(page.entry(), Some(&u)).await;
                if !gemini::hollow::stopped_at_google(&u) {
                    // A subagent's conversation has no summary to go on from.
                    if RUN.lock().unwrap()[slot].as_ref().is_none_or(|r| r.worker.is_some()) { break; }
                    let Ok(preamble) = prepare_fresh_retry(&app, &chat_id, &msg, None) else { break };
                    (sent, sent_files, url) = (turn_prompt(preamble, &text, note_sent.as_deref(), &mentions), uploads, None);
                    let _ = app.emit("context", json!({ "chat": chat_id }));
                }
            }
            // Subagents or looks at work keep the page as it is.
            if page.is_main() && alone(turn_id) {
                tokio::select! { biased; _ = wait_for_stop(turn_id) => {} _ = refresh_idle_host(&app) => {} }
            }
            // Something else came up meanwhile, which the rest of the loop looks at.
            if !unanswered(&result, turn_id) { continue; }
            let results = {
                let mut runs = RUN.lock().unwrap();
                let Some(r) = runs[slot].as_mut().filter(|r| r.turn == turn_id) else { break };
                r.trace.recovered_steps = r.tools.len();
                (!r.results.is_empty()).then(|| results_prompt(&r.results))
            };
            let again = match results.filter(|r| !sent.contains(r.as_str())) { Some(r) => format!("{sent}\n\n{r}"), None => sent.clone() };
            // Nothing says that Gemini has read it, so the whole message goes, with what came up meanwhile.
            if let Some(told) = news.as_mut() { told.untold(); }
            if url.is_none() { failed.extend(store::read_chat(&chat_id, |c| c.url.clone()).flatten()); } else { news = None; }
            result = turn_hollow(&app, page, &chat_id, url.clone(), &again, sent_files, choice.as_ref(), &mut news, url.is_none()).await;
            continue;
        }
        attempt += 1;
        let Ok((blocks, gemini_url)) = &result else { break };
        let (used, blocked, planned, results) = RUN.lock().unwrap()[slot].as_ref().map_or_else(Default::default, |r| (!r.tools.is_empty(), r.blocked,
            r.worker.is_some() || plan_decides(&r.tools), r.results.clone()));
        // After the mode refused a tool, "I could not change that" is the expected answer.
        let gave_up = gemini_failed(blocks);
        // Whether there is more to do is on record (agents::finished, wake::after_reply), so the words do not count.
        if planned && !gave_up { break; }
        let saved_answer = RUN.lock().unwrap()[slot].as_ref().is_some_and(|r| r.trace.recovered_answer);
        if harness || saved_answer {
            if gave_up { note = Some(GEMINI_GAVE_UP.into()); }
            break;
        }
        let misnamed = !blocked && misspelled(blocks, used, &text, &results);
        let rule = if misnamed { Some("misspelled") } else { should_retry(blocks, used, blocked, gemini_url, &results, &text) };
        let Some(rule) = rule else {
            if gave_up { note = Some(GEMINI_GAVE_UP.into()); }
            break;
        };
        log::add(format!("chat: the reply is not taken (rule {rule}, tools used: {used}, retry {attempt})"));
        let max_retries = retry_limit(gave_up, used);
        if attempt > max_retries {
            if gave_up {
                error_only = !used;
                note = Some(format!(
                    "Gemini still returned an error after {max_retries} recovery {}. Check the steps above before sending again.",
                    if max_retries == 1 { "attempt" } else { "attempts" }
                ));
            } else if used {
                note = Some("Gemini reported no tool access. Check the recorded steps above before retrying. Some work may already be complete.".to_string());
            } else {
                note = Some("Gemini could not use the project after two retries. No tool calls ran.".into());
            }
            break;
        }
        // Keep the answer unless a fresh retry actually opens a different conversation.
        let replaced = count_reply(blocks).await;
        if let Err(e) = store::add_tokens(&chat_id, &msg, replaced) { store_failed(&app, &e); }
        // Pace retries so a transient error never bursts into Google's anti-abuse scorer.
        tokio::select! {
            biased;
            _ = wait_for_stop(turn_id) => {
                result = Err((blocks.clone(), STOPPED.into()));
                break;
            }
            _ = tokio::time::sleep(retry_backoff(gave_up)) => {}
        }
        if used {
            let why = if gave_up { "answered with an error after its tools ran" } else { "answered without the tool results" };
            log::add(format!("chat: {why}, giving them back ({attempt}/{max_retries})"));
            let status = if gave_up { "Gemini failed after its tool calls ran" } else { "Gemini missed its tool results" };
            let _ = app.emit("chat", json!({ "chat": chat_id, "turn": turn_id, "done": false, "blocks": [],
                "wait": true, "status": format!("{status}. Giving them to it ({attempt} of {max_retries})") }));
            let recovery = {
                let runs = RUN.lock().unwrap();
                let Some(run) = runs[slot].as_ref().filter(|r| r.turn == turn_id) else { break };
                results_prompt(&run.results)
            };
            (sent, sent_files) = (recovery, &[]);
            result = turn_hollow(&app, page, &chat_id, Some(gemini_url.clone()), &sent, &[], choice.as_ref(), &mut news, true).await;
            continue;
        }
        let why = if gave_up { "answered with an error" } else { "answered as if it had no tools" };
        log::add(format!("chat: {why}, asking again ({attempt}/{max_retries})"));
        let status = if gave_up { "Gemini answered with an error" } else { "Gemini answered without using the project" };
        let _ = app.emit("chat", json!({ "chat": chat_id, "turn": turn_id, "done": false, "blocks": [],
            "wait": true, "status": format!("{status}. Asking again ({attempt} of {max_retries})") }));
        if let Some(r) = RUN.lock().unwrap()[slot].as_mut() { r.tools.clear(); r.results.clear(); }
        let works = if misnamed { "The tools work. That call failed only because its name was misspelled. " } else { "" };
        result = match &url {
            None => {
                failed.push(gemini_url.clone());
                turn_hollow(&app, page, &chat_id, None, &sent, uploads, choice.as_ref(), &mut news, true).await
            }
            Some(u) => {
                // Gemini holds on to what it said last: after a reply without tools it kept answering that the chat
                // was "locked at 0 remaining tool calls", in both retries (live 2026-12-30). So the second one goes
                // to a new conversation with a summary, if this chat can have one.
                let moved = (attempt > 1 && !misnamed && RUN.lock().unwrap()[slot].as_ref().is_some_and(|r| r.worker.is_none()))
                    .then(|| prepare_fresh_retry(&app, &chat_id, &msg, None).ok()).flatten();
                if let Some(preamble) = moved {
                    (sent, sent_files, url) = (turn_prompt(preamble, &text, note_sent.as_deref(), &mentions), uploads, None);
                    let _ = app.emit("context", json!({ "chat": chat_id }));
                    if let Some(told) = news.as_mut() { told.untold(); }
                    result = turn_hollow(&app, page, &chat_id, None, &sent, uploads, choice.as_ref(), &mut news, true).await;
                    continue;
                }
                let title = crate::server::title(&app, page.entry());
                (sent, sent_files) = (format!("{works}The {title} tools are connected now, and you have a new set of tool rounds. Use the tools for this request of mine:\n\n{text}"), &[]);
                turn_hollow(&app, page, &chat_id, Some(u.clone()), &sent, &[], choice.as_ref(), &mut news, true).await
            }
        };
    }
    let heard = news.as_ref().and_then(crate::shell::Completions::since);
    drop(news);
    // At the usage limit, met by the message or by one of its retries, with no other account to take the
    // turn: hold the queue until Gemini's reset (flow feature 5).
    let limited = matches!(&result, Err((_, e)) if e.starts_with(USAGE_LIMIT));
    if limited && !marked { crate::accounts::mark_limit(&app, choice.as_ref().and_then(|c| c["mode"].as_str())); }
    let refused = limited;
    let limited = limited && !harness;
    if limited { interaction::hold_at_limit(); }
    // Cleanup can navigate to older chats after the last prompt has finished.
    if let Some(r) = RUN.lock().unwrap()[slot].as_mut() { r.sent = None; }
    drop(staged);
    let first_message = url.is_none();
    let (mut blocks, url, mut error) = match result {
        Ok((b, u)) => (b, Some(u), note),
        Err((b, e)) => {
            log::add(format!("chat: {e}"));
            (b, None, Some(e))
        }
    };
    // Stop closes admission immediately. Already admitted calls still own their trace.
    // Each has an answer to give within ANSWER_WINDOW, so one that takes longer must not hold the chat for ever.
    if tokio::time::timeout(ANSWER_WINDOW + Duration::from_secs(35), async {
        while IN_FLIGHT[slot].load(Ordering::SeqCst) > 0 { tokio::time::sleep(Duration::from_millis(25)).await; }
    }).await.is_err() { log::add(format!("chat: {} still has a tool call at work, the reply ends without it", page.label())); }
    if error.is_none() {
        if let Err(reason) = crate::vision::finish_generations(turn_id, &chat_id, &mut blocks).await {
            error = Some(reason);
        }
    }
    // Tool events are already saved with this reply (see `tool_event`), and counted with the
    // prompts. A reply that failed before any send adds nothing; a partial one is in Gemini's chat.
    // Hollow turns save auto-generated titles directly from TurnFrame.chat_title inside turn_hollow.
    let sidebar_title: Option<Value> = None;
    let crashed = page.failed() || RUN.lock().unwrap()[slot].as_ref().is_some_and(|r| r.page_failed);
    if crashed { error = Some(gemini::PAGE_FAILED.into()); }
    let (trace, steps, main_told, context_told) = RUN.lock().unwrap()[slot].as_mut().map_or_else(
        || (reply_trace::Trace::default(), vec![], None, None),
        |r| (std::mem::take(&mut r.trace), r.tools.clone(), r.main_told.clone(), r.context_told.take()),
    );
    let reply_tokens = count_reply(&trace.whole(&blocks)).await;
    // A known error paragraph is not partial work. Keep the error and receipt, but offer
    // the original request again instead of asking Gemini to continue an empty answer.
    let retry_prompt = error_only && steps.is_empty() && !crashed;
    if retry_prompt {
        blocks = json!([]);
        error = Some(format!("Gemini could not answer just now. Progravity asked {} times. Your chat is safe. Press Try again in a few minutes.", AGAIN.len() + 1));
    }
    // Read only when the user is looking at this chat as the reply ends: a reply that finishes after
    // they moved to another chat, or away from the app, is unread until they come back to it.
    let seen = crate::notifications::viewed_chat(&chat_id) && crate::notifications::main_focused();
    let mut delivery = None;
    let open_work = crate::shell::open_work(&chat_id);
    let touched: noticed::Known = tools::touched(&chat_id).into_iter().map(|(path, version)| (path, version.stamp())).collect();
    let saved = store::update_chat_kept(&chat_id, |c| {
        let m = c.reply(&msg)?;
        let same_tools = m.tools == steps;
        m.blocks = blocks.clone();
        m.partial = false;
        m.format = crate::gemini::blocks::FORMAT;
        m.segments = trace.finish(&mut m.blocks, &mut m.tools, same_tools);
        m.error = error.clone();
        m.continued = m.error.is_some() && url.is_some();
        m.done = Some(store::now());
        m.add_tokens(reply_tokens);
        // Keep the address for history. With no useful first reply, the next message
        // takes the normal recovery handoff rather than resuming the failed conversation.
        if retry_prompt && first_message { c.hollow_token = None; }
        if error.is_none() { c.project_context_pending = false; c.prompt_version = crate::prompt::VERSION; c.main_told = main_told.clone(); }
        if let Some(u) = url.filter(|u| u.starts_with("/app/")) {
            c.url = Some(u);
            c.last_page = Some(page.entry());
        }
        if let Some(title) = sidebar_title.as_ref().and_then(|v| v["title"].as_str()) {
            c.save_gemini_title(title);
        }
        // A fresh-chat retry can fail before uploading. Keep the original conversation.
        if c.url.is_none() { c.url = failed.iter().rev().find(|u| u.starts_with("/app/")).cloned(); }
        delivery = if crashed { receipt::finish_page_failure(c, &msg)? } else { receipt::finish(c, &msg)? };
        receipt::settle_predecessor(c, &msg, delivery);
        // A message that the usage limit refused told Gemini nothing, though its conversation has it.
        let told = delivery == Some(receipt::Delivery::Delivered) && !refused;
        if told { crate::research::mark_noted(c, &reports); }
        if let Some(m) = c.messages.iter_mut().find(|m| m.id == msg) {
            if told { m.knows = knows; } else { m.noticed.clear(); }
            m.knows.extend(touched);
        }
        if let Some(context) = context_told.filter(|_| told) { c.context_told = Some(context); }
        wake::settle(c, &open_work, &lost_ids, told);
        c.updated = store::now();
        let changed = !harness && c.parent.is_none() && c.finish_reply(c.updated, seen);
        Ok(changed.then(|| c.summary()))
    });
    let (saved, written) = match saved { Ok((summary, written)) => (Ok(summary), written), Err(e) => (Err(e), Ok(())) };
    if let Ok(Some(summary)) = &saved { let _ = app.emit("chat-organized", summary); }
    if saved.is_err() { delivery = None; }
    if let Some(delivery) = delivery { emit_delivery(&app, &chat_id, &msg, delivery); }
    if delivery == Some(receipt::Delivery::Uncertain) {
        error = Some(receipt::UNCERTAIN.into());
        if let Some(c) = store::chat(&chat_id) { interaction::emit_input(&app, &chat_id, &c.input); }
    }
    if let Err(e) = &written { reply_not_saved(&app, e); }
    if let Err(e) = &saved { store_failed(&app, e); }
    else if let Some(kept) = store::chat(&chat_id).and_then(|c| c.url).filter(|_| !crashed) {
        for u in failed.iter().filter(|u| u.starts_with("/app/") && **u != kept) {
            if let Err(e) = crate::gemini::hollow::delete_failed_attempt(&app, u).await {
                log::add(format!("chat: could not delete failed attempt {u}: {e}"));
            }
        }
    }
    if error.as_deref() == Some(STOPPED) {
        log::add(format!("hollow: drive_turn finishing stopped turn {turn_id}"));
    }
    if error.is_some() && saved.is_ok() && !harness { tauri::async_runtime::spawn(keep_stopped(chat_id.clone(), msg.clone(), page.entry())); }
    let broke_off = saved.is_ok() && (crashed || error.as_deref().is_some_and(gemini::hollow::broke_off));
    // A message that the limit held back keeps its files until it goes out.
    let unsent = delivery == Some(receipt::Delivery::NotSent);
    let keeps = limited && wake::after_limit(&chat_id, if unsent { &files } else { &[] }) && unsent;
    let done = error.is_none() && saved.is_ok();
    match (limited, broke_off) {
        (true, _) => {}
        (_, true) => wake::after_cut(&chat_id, !steps.is_empty() || blocks.as_array().is_some_and(|b| !b.is_empty())),
        _ => if done { wake::after_reply(&chat_id); },
    }
    if saved.is_ok() && !harness { goal::replied(&chat_id, &msg, error.as_deref(), &blocks); }
    // Its work is not done and the next reply goes out by itself: nothing has finished yet, nor failed.
    let goes_on = (error.is_none() || broke_off) && saved.is_ok() && wake::goes_on(&app, &chat_id);
    let goes_on = goes_on || !harness && !crashed && apart::come_back(&app, &chat_id, &msg, error.is_none() && saved.is_ok(), goes_on).await;
    autocheck::worked(RUN.lock().unwrap()[slot].as_ref().and_then(|r| r.worker.as_ref()).map_or(chat_id.as_str(), |w| &w.parent), &steps);
    let check = (error.is_none() && saved.is_ok() && !goes_on).then(|| autocheck::due(&chat_id, &msg)).flatten();
    let checks = check.is_some();
    let mut ended = finish_run(page, error.is_some() && !goes_on || saved.is_err(), goes_on).await;
    // Changes of other chats that waited for this reply come into the project now.
    if !harness { apart::bring_held(&app); }
    // Another reply follows by itself: this one is not where Gemini stops.
    let ending = ended.as_mut().and_then(|r| r.ending.take()).filter(|_| !goes_on);
    if check.is_some() && ended.as_ref().is_none_or(|r| r.stopped) { autocheck::cancel(&chat_id); }
    if !harness { made::look(&app, &chat_id, &msg, heard); }
    if error.as_deref() == Some(STOPPED) {
        log::add(format!("hollow: drive_turn finished stopped turn {turn_id}"));
    }
    let failure = error.clone().or_else(|| saved.as_ref().err().cloned());
    let notice = !harness && !goes_on && !checks && ended.as_ref().is_some_and(|r| !r.stopped && r.worker.is_none());
    let close = {
        let (app, chat_id, msg, stopped) = (app.clone(), chat_id.clone(), msg.clone(), ended.as_ref().is_none_or(|r| r.stopped));
        let status = if stopped { "stopped" } else if failure.is_some() { "failed" } else { "finished" };
        let (waits, answer) = (ending.is_some() || checks, if ending.is_some() { agents::blocks_text(&blocks) } else { String::new() });
        let close = async move {
            use crate::notifications::{self, Event};
            // The user's Stop hooks look first: they can send Gemini back to work.
            let back = match ending {
                Some(ending) => ending.run(&msg, crate::hooks::Ended { status, answer, sent_back: wake::fixed(&chat_id) }).await,
                None => false,
            };
            if back { autocheck::cancel(&chat_id); interaction::wake_queue(); }
            if let Some(check) = check { return autocheck::run(app, check).await; }
            match failure {
                _ if back || !notice => {}
                Some(failure) => notifications::show(&app, &chat_id, Event::Failed(&failure)),
                None => finished_notice(&app, &chat_id, &msg),
            }
        };
        if waits { tokio::spawn(close); None } else { Some(close) }
    };
    if let Some(close) = close { close.await; }
    if !keeps { attach::release(&files); }
    let snapshot = (!harness && !crashed && saved.is_ok() && written.is_ok() && ended.as_ref().is_some_and(|r| !r.stopped && r.worker.is_none()))
        .then(|| snapshot::reserve(&app, page, &chat_id, choice.clone())).flatten();
    let ran_snapshot = snapshot.is_some();
    if let Some(snapshot) = snapshot { snapshot::drive(&app, page, snapshot).await; }
    let worker = ended.as_ref().is_some_and(|r| r.worker.is_some());
    // Stop ends the main reply only: say which subagents work on, so the user can stop them too.
    if ended.as_ref().is_some_and(|r| r.stopped && r.worker.is_none()) {
        let (running, queued) = agents::working(&chat_id);
        if running + queued > 0 {
            let _ = app.emit_to("main", "chat-agents-left", json!({ "chat": chat_id, "turn": turn_id, "running": running, "queued": queued }));
        }
    }
    // A subagent's result is saved before anyone is told it finished.
    if let Some(FinishedRun { worker: Some(w), stopped, sent, seen, scope, .. }) = ended {
        let outcome = Outcome { blocks, error, stopped, crashed, sent, seen };
        let back = agents::hooks_say(&w.job, &scope, &outcome).await.map(|text| agents::Back { text, clash: false });
        let back = agents::copy::come_back(&w, &chat_id, &msg, &outcome, back).await;
        agents::finished(&w.job, outcome, back);
        let _ = app.emit("chat", json!({ "chat": chat_id, "turn": turn_id, "done": true }));
    }
    // Wake queued user messages / subagents immediately when not at a usage limit, before
    // spending 200-500 ms reading the GraphQL usage pools.
    if !limited {
        interaction::wake_queue();
    }
    // The turn used some of the limits; reading them also leaves the engine on a new chat,
    // so the next turn starts clean. A subagent page with another job queued goes straight to
    // it (measured: the read held the next job 1.5 s); the limits are the account's, and the
    // parent's reply reads them when it ends. At a limit the read tells when it resets.
    if !crashed && (!worker || limited) && !(ran_snapshot && interaction::has_queue()) {
        read_usage_hollow(&app).await;
    }
    if limited {
        let usage = USAGE.lock().unwrap().clone();
        interaction::settle_hold(&app, &usage);
        interaction::wake_queue();
    }
}

/// Loads the hidden page again before a message goes out once more. In the logs of 2026-12-28 to 30 a try on a page
/// loaded anew was answered 15 times of 15, one on the old page 0 times of 4.
async fn refresh_idle_host(app: &AppHandle) {
    if gemini::hollow::renew(app).await.is_err() { log::add("chat: could not refresh the idle host".into()); }
}

/// Write down that Google has stopped the cut-off reply `msg`. Forgotten at a restart, it made the next message move to
/// a new conversation with a summary, hours later as well (live 2026-12-27).
async fn keep_stopped(chat: String, msg: String, entry: usize) {
    let Some(url) = store::read_chat(&chat, |c| c.url.clone()).flatten() else { return };
    gemini::hollow::aborted(entry, Some(&url)).await;
    if !gemini::hollow::stopped_at_google(&url) { return; }
    if let Err(e) = store::update_chat_atomic(&chat, |c| {
        if c.messages.last().is_some_and(|m| m.id == msg) { c.stopped_url = Some(url); }
        Ok(())
    }) { log::add(format!("chat: could not keep that Google stopped a reply: {e}")); }
}

/// How long Gemini may take to start its reply. Since the tool lists are read before the message goes out, the slowest
/// of 94 replies began after 27 seconds.
const FIRST_CONTENT_SECS: u64 = 90;

/// How long Google may stay quiet after it has taken a message. In 413 replies of 2026-12-28 to 30, the first sign of the
/// model came 5 seconds after that in the middle, 19 at the 99th percentile and 48 at most. The 15 that never came were
/// quiet from there on, and Google's own history did not know them. Only for the first try: when all of Google is slow,
/// the next ones get the whole time.
const QUIET_SECS: u64 = 35;

/// The waits before a message goes out again that Google took and left without an answer, or answered with one of its
/// error texts. Both can go on for a quarter of an hour, and come and go: silence, two errors, silence, an error, an
/// answer, silence, in the old conversation and in new ones (live 2026-12-27).
const AGAIN: [Duration; 5] = if cfg!(test) { [Duration::from_millis(50); 5] }
    else { [Duration::from_secs(5), Duration::from_secs(30), Duration::from_secs(120), Duration::from_secs(300), Duration::from_secs(600)] };

/// Nothing came of the message, and it may go out again. A transport failure, an uncertain send or a partial answer
/// is none of this.
fn unanswered(result: &Result<(Value, String), (Value, String)>, turn: u64) -> bool {
    let nothing = match result {
        Ok((blocks, _)) => gemini_failed(blocks) && RUN.lock().unwrap().iter().flatten().any(|r| r.turn == turn && r.tools.is_empty()),
        Err((blocks, e)) => blocks.as_array().is_some_and(Vec::is_empty) && gemini::hollow::reply_timed_out(e),
    };
    nothing && can_resume_stall(turn)
}

fn in_words(wait: Duration) -> String {
    match wait.as_secs() { s @ 0..60 => format!("{s} seconds"), s => format!("{} minutes", s / 60) }
}

/// Whether that holds for a message. One with files or a very long text (a chat's hand-over) may take longer.
fn starts_soon(files: usize, bytes: usize) -> bool { files == 0 && bytes <= 200_000 }

/// The conversation that Google opened for this reply's last attempt, if it gave one.
fn opened(chat: &str, reply: &str) -> Option<String> {
    store::read_chat(chat, |c| {
        let last = c.messages.last().filter(|m| m.id == reply)?.receipt.as_ref()?.attempts.last()?.conversation_path.clone();
        last.filter(|path| c.url.as_ref() == Some(path))
    }).flatten()
}

/// Nothing else uses the hidden page, so it may be read again.
fn alone(turn: u64) -> bool {
    let runs = RUN.lock().unwrap();
    let mut active = runs.iter().flatten();
    active.next().is_some_and(|r| r.turn == turn) && active.next().is_none() && !beside::running()
}

/// Whether a message that Gemini took and never answered may go out once more: all its steps so far only looked, or
/// their results go along, and nothing waits for the user.
fn can_resume_stall(turn: u64) -> bool {
    let runs = RUN.lock().unwrap();
    let Some(r) = runs.iter().flatten().find(|r| r.turn == turn) else { return false };
    // What the user writes meanwhile waits for this answer, unless a step has taken it in.
    !r.stop && !r.page_failed && !r.blocked && (r.tools.is_empty() || !r.has_input && !r.steering)
        && !crate::script::runs(turn) && r.confirmed_media.is_none() && r.generated.is_empty() && r.asks.is_empty() && r.gate.is_none()
        && r.tools.len() == r.results.len() && r.tools.iter().all(|t| {
            let name = t["name"].as_str().unwrap_or("");
            t["ok"] == true && t.get("steered").is_none() && !interaction::TOOLS.contains(&name)
                // What a script called stands beside it.
                && (tools::read_only(name) || matches!(name, "list_agents" | crate::script::TOOL)
                    || (name == "exec_command" && t["summary"] == "exit 0" && t["args"]["cmd"].is_string()))
        })
}

// An account switch supplies its note. A timeout keeps the same account,
// records both attempts on the same reply and hands back completed results.
fn prepare_fresh_retry(app: &AppHandle, chat: &str, reply: &str, note: Option<&str>) -> Result<String, String> {
    let account = crate::accounts::active_id(app);
    let (prior_root, results) = RUN.lock().unwrap().iter_mut().flatten()
        .find(|r| r.chat == chat && r.msg == reply && !r.stop)
        .map(|r| {
            if note.is_none() { r.trace.recovered_steps = r.tools.len(); }
            (r.project.clone(), (!r.results.is_empty()).then(|| results_prompt(&r.results)))
        }).ok_or(STOPPED)?;
    let project = store::chat_project_effective(chat).ok_or("The project's chat workspace is unavailable.")?;
    let root = crate::files::workspace_root(&project.id, Some(chat))?;
    if prior_root != root { return Err("The project folder changed.".into()); }
    let style = store::read_chat(chat, |c| c.style.clone()).unwrap_or_default();
    let (mut preamble, instructions, parts) = agent_files::first_message(&root, &project, agents::enabled(), style.as_deref());
    if let Some(run) = RUN.lock().unwrap().iter_mut().flatten().find(|r| r.chat == chat && r.msg == reply) { run.context_told = Some(noticed::known(&parts)); }
    if agents::enabled() { preamble.push_str(&crate::main_chat::note(store::chat(chat).as_ref(), &project, true).0.unwrap_or_default()); }
    let running = crate::shell::still_running(chat);
    store::update_chat_atomic(chat, |c| {
        // The refused prompt is already counted in this reply. Only a step would mean that work was done.
        if c.messages.len() < 2 || c.messages.last().is_none_or(|m| m.id != reply || (note.is_some() && !m.tools.is_empty())) {
            return Err("The original turn is no longer available to retry.".into());
        }
        if note.is_none() && (c.account_id != account || c.url.is_none() || c.messages.last().and_then(|m| m.receipt.as_ref())
            .is_none_or(|r| r.delivery != receipt::Delivery::Delivered || r.resend_of.is_some()
                || r.attempts.last().is_none_or(|a| a.conversation_path != c.url))) {
            return Err("Could not confirm this turn's delivery.".into());
        }
        let mut pair = c.messages.split_off(c.messages.len() - 2);
        let existing = pair[0].handoff.take();
        let handoff = match existing {
            Some(mut handoff) => {
                if note.is_some() { handoff.reason = handoff::Reason::Account; }
                Some(handoff)
            }
            None if note.is_none() => Some(handoff::recovery(c, &root)),
            None if !c.has_conversation() => None,
            None => handoff::prepare(c, None, true, &account, &root),
        };
        if let Some(handoff) = &handoff { preamble.push_str(&handoff.preamble); }
        add_bang_context(&mut preamble, pair[0].bang_context.as_deref());
        if note.is_none() {
            if let Some(results) = results { preamble.push_str(&results); }
        }
        if let Some(list) = running.filter(|_| handoff.is_some()) { preamble.push_str(&list); }
        if let Some(url) = c.url.take() { c.previous_urls.push(url); }
        c.starts_over();
        c.account_id = account;
        c.compact_notes = None;
        c.fork_preamble = None;
        c.fork_reason = None;
        c.fork_from_url = None;
        c.fork_tokens = 0;
        c.compact_snapshot = None;
        c.snapshot_attempted = None;
        c.tokens_trimmed = 0;
        c.tokens_trimmed_estimated = false;
        pair[0].instructions = instructions;
        pair[0].handoff = handoff;
        pair[1].account_note = Some(note.unwrap_or("Gemini stopped responding. Progravity continued in a fresh conversation.").into());
        if note.is_some() { pair[1].tokens = Some(0); }
        (pair[1].blocks, pair[1].segments, pair[1].partial) = (Value::Null, None, false);
        c.messages.extend(pair);
        Ok(preamble)
    })
}

async fn count_reply(blocks: &Value) -> u64 {
    if blocks.as_array().is_none_or(Vec::is_empty) { return 0; }
    let blocks = blocks.clone();
    tokio::task::spawn_blocking(move || crate::tokens::reply(&blocks)).await.unwrap_or(crate::tokens::WINDOW)
}

struct FinishedRun {
    worker: Option<Worker>,
    scope: crate::hooks::Scope,
    /// The user's Stop hooks have not looked at it yet.
    ending: Option<crate::hooks::Ending>,
    stopped: bool,
    sent: bool,
    seen: Option<(String, String)>,
}

pub fn diagnostic_mode() -> Option<Permission> {
    RUN.lock().unwrap()[Page::MAIN.i()].as_ref().map(|run| run.permission)
}

/// Remove the turn on `page`. `goes_on`: its task continues in a reply that starts by itself. The engine guard still covers its usage read and navigation.
async fn finish_run(page: Page, failed: bool, goes_on: bool) -> Option<FinishedRun> {
    // Serialize removing a turn with card decisions. Page order,
    // as in `chat_set_permission`.
    let mut clicks = vec![];
    for other in Page::all().filter(|&p| p != page) { clicks.push(CARD_CLICK[other.i()].lock().await); }
    let mut g = RUN.lock().unwrap();
    let r = g[page.i()].take()?;
    crate::server::DEMAND.notify_one();
    agents::wake();
    let harness = r.harness;
    if !harness && !r.snapshot && r.worker.is_none() && !r.stop { crate::shell::keep_turn(r.turn); }
    crate::shell::turn_ended(r.turn, &interaction::Config::from(&r));
    crate::vision::turn_ended(r.turn);
    log::record(log::Event::Turn { mode: r.permission, main: page.is_main(), failed });
    refresh_awake(&g);
    // Claimed before anyone hears that the reply is done, so that a goal waits for what they say.
    let ending = (!harness && !r.snapshot && r.worker.is_none()).then(|| crate::hooks::Ending::claim(r.hook_scope(), interaction::Config::from(&r))).flatten();
    STOP_SIGNAL.notify_waiters(); // Outstanding web requests belong only to this turn.
    if !harness {
        // Stop or an error pauses only that chat's own queued messages: other chats go on.
        interaction::finish(&r, failed);
    }
    // A subagent's question goes with it, from its parent's reply or from the parent chat.
    if let Some(w) = &r.worker {
        match running_parent(&*g, &w.parent).map(|p| p.turn) {
            Some(turn) => for page in Page::all().filter(|p| g[p.i()].as_ref().is_some_and(|r| r.turn == turn)) { show_ask_in(&*g, page); },
            None => emit_approval(detached_ask(&w.parent, r.turn, None)),
        }
    } else if let Some(app) = app().filter(|_| !harness) {
        crate::schedules::turn_status(&r.chat, r.queued_id.as_deref(),
            if r.stop && !r.page_failed { "stopped" } else if failed { "failed" } else { "finished" });
        // Publish Done before any command can claim this chat for another turn.
        let _ = app.emit("chat", json!({ "chat": r.chat, "turn": r.turn, "done": true, "goes_on": goes_on }));
        // The questions of subagents that work on now stand alone in the chat.
        for page in Page::all().filter(|p| g[p.i()].as_ref().is_some_and(|w| !w.asks.is_empty()
            && w.worker.as_ref().is_some_and(|w| w.parent == r.chat))) { show_ask_in(&*g, page); }
    }
    if let Some(app) = app() {
        interaction::queue_changed(&app);
        attention_changed(&app);
        // The turn's conversation, if new, goes into its project's Gemini notebook.
        if !harness { crate::notebooks::kick(&app); }
    }
    ONE_ONLY.lock().unwrap().remove(&r.turn);
    Some(FinishedRun { scope: r.hook_scope(), ending, worker: r.worker, stopped: r.stop && !r.page_failed, sent: r.ever_sent, seen: r.seen })
}

/// Hold admission through deletion so a matching send cannot slip between the check and the store.
/// `matches(chat, project)` is asked for every running turn, and for a subagent's parent chat too.
pub fn while_idle<T>(matches: impl Fn(&str, &str) -> bool, busy: &str, action: impl FnOnce() -> T) -> Result<T, String> {
    let runs = RUN.lock().unwrap();
    let active = |r: &Run| matches(&r.chat, &r.project_id)
        || r.worker.as_ref().is_some_and(|w| matches(&w.parent, &r.project_id));
    if runs.iter().flatten().any(active) || BANGS.lock().unwrap().iter().any(|(project, chat)| matches(chat, project)) {
        return Err(busy.into());
    }
    Ok(action())
}

const WORKSPACE_BUSY: &str = "A Git worktree operation is in progress for this project.";
static WORKSPACE_MUTATION: Mutex<Option<String>> = Mutex::new(None);

pub(crate) fn workspace_mutating(project: &str) -> bool {
    WORKSPACE_MUTATION.lock().unwrap().as_deref() == Some(project)
}

pub(crate) struct WorkspaceMutation;

pub(crate) fn reserve_workspace(project: &str, chat: Option<&str>) -> Result<WorkspaceMutation, String> {
    if chat.is_some_and(|id| store::chat_harness(id).is_some()) {
        return Err("Harness runs manage their own workspace.".into());
    }
    while_idle(
        |id, p| p == project && chat.is_none_or(|owner| id == owner),
        "Stop or wait for running replies in the affected workspace before changing its worktree.",
        || {
            let mut current = WORKSPACE_MUTATION.lock().unwrap();
            if current.is_some() { return Err(WORKSPACE_BUSY.into()); }
            *current = Some(project.into());
            Ok(WorkspaceMutation)
        },
    )?
}

impl Drop for WorkspaceMutation {
    fn drop(&mut self) {
        *WORKSPACE_MUTATION.lock().unwrap() = None;
        if let Some(app) = app() { apart::bring_held(&app); }
        interaction::wake_queue();
    }
}

fn finished_notice(app: &AppHandle, chat: &str, reply: &str) {
    // Not before its goal is met, or rests.
    if goal::works(chat) { return; }
    crate::notifications::show_finished(app, chat, || store::glance(chat, |c| c.messages.iter()
        .find(|m| m.id == reply).map(search::answer_lines)).flatten().unwrap_or_default());
}

pub fn move_chat(id: &str, project: &str) -> Result<Value, String> {
    if store::project(project).is_some_and(|p| p.plain) { return Err("A chat in a project cannot leave it for Chats.".into()); }
    // A chat without a project takes the files it made along when it moves to one.
    let from_plain = store::chat_project(id).as_deref() == Some(store::PLAIN);
    let copy = if from_plain { Some((store::chat_folder(id)?, crate::files::project_root(project)?)) } else { None };
    let summary = while_idle(|chat, _| chat == id, "Stop this chat or wait for it to finish before moving it.", || {
        if store::project(project).is_none() { return Err("That project no longer exists.".into()); }
        let owners = store::inspect_chats(|chats, _| chats.iter()
            .filter(|c| c.id == id || c.parent.as_deref() == Some(id)).map(|c| c.id.clone()).collect::<Vec<_>>());
        if autocheck::chats().contains(id) || owners.iter().any(|owner| crate::shell::running_for(owner)) {
            return Err("Stop or wait for this chat's commands before moving it.".into());
        }
        if from_plain { crate::terminal::close_for_removal(store::PLAIN, Some(id))?; }
        if store::chat_project(id).is_some_and(|now| now != project) && !store::copies(|_, parent, _| parent == id).is_empty() {
            return Err("A subagent of this chat still has its own copy of the project. Bring its changes back or delete the copy before moving the chat.".into());
        }
        let mut copied = Vec::new();
        store::organize_chat(id, |chat| {
            if chat.project != project {
                if workspace_mutating(&chat.project) || workspace_mutating(project) { return Err(WORKSPACE_BUSY.into()); }
                if let Some(tree) = &chat.worktree {
                    return Err(if tree.is_copy() { "This chat's changes are still in its own copy of the project. Bring them back or delete the copy before moving it." }
                        else { "Remove this chat's Git worktree before moving it." }.into());
                }
                chat.input.set_wake(None);
                chat.input.check_move()?;
                if let Some((dir, root)) = copy.as_ref().filter(|_| chat.project == store::PLAIN) { copied = store::copy_plain_files(dir, root)?; }
                chat.project = project.into();
                chat.project_context_pending = true;
                chat.agent_context.clear();
            }
            Ok(())
        }).inspect_err(|_| {
            for file in &copied { let _ = std::fs::remove_file(file); }
        })
    })??;
    if from_plain {
        store::remove_chat_folder(id);
        if let Err(e) = crate::checks::forget_chat(store::PLAIN, id) {
            log::add(format!("checks: could not forget a moved chat's runs ({e})"));
        }
    }
    if let Ok(root) = crate::files::workspace_root(project, Some(id)) { crate::shell::moved(id, &root); }
    // Its Gemini conversations follow it into the project's notebook.
    if let Some(app) = app() { crate::notebooks::kick(&app); }
    Ok(summary)
}

pub fn organize_archive(id: &str, archived: bool) -> Result<Value, String> {
    let _runs = RUN.lock().unwrap();
    let summary = store::organize_chat(id, |c| {
        if archived { c.input.set_wake(None); }
        if archived && !c.archived && c.input.has_queue() {
            return Err("Resolve queued messages before archiving this chat.".into());
        }
        c.archived = archived;
        Ok(())
    })?;
    if archived {
        crate::shell::stop_owned(id);
        // What ended before stays quiet too, also once the chat is back.
        crate::shell::hush(id);
    }
    Ok(summary)
}

/// A chat in the tray's menu.
#[derive(PartialEq, serde::Serialize)]
pub struct StandingChat {
    pub chat: String,
    pub title: String,
    #[serde(flatten)]
    pub standing: standing::Standing,
}

fn waiting_input(stopped: bool, call: bool, account: bool) -> bool {
    !stopped && (call || account)
}

/// The chats that are not at rest, those the user is needed in first, then the newest first.
pub fn standing_chats() -> Vec<StandingChat> {
    let mut all = standing::all();
    store::inspect_chats(|chats, _| {
        let mut standing: Vec<_> = chats.iter().filter_map(|c| Some((all.remove(&c.id)?, c))).collect();
        standing.sort_by_key(|(s, c)| (s.is as u8, std::cmp::Reverse(c.updated), c.id.clone()));
        standing.into_iter().map(|(standing, c)| StandingChat { chat: c.id.clone(), title: c.title.clone(), standing }).collect()
    })
}

/// Tests only: the chats that need the user.
#[cfg(test)]
pub(crate) fn waiting_chats() -> Vec<StandingChat> {
    standing_chats().into_iter().filter(|c| matches!(c.standing.is, standing::Is::You | standing::Is::Paused)).collect()
}

/// Where a chat stands may have changed (chat/standing.rs).
pub fn attention_changed(app: &AppHandle) {
    crate::tray::wake(app);
}

/// A Harness² step never overlaps a regular tool turn, in either start order.
fn mixes_harness(running: impl IntoIterator<Item = (bool, bool)>, harness: bool) -> bool {
    running.into_iter().any(|(run_harness, snapshot)| !snapshot && run_harness != harness)
}

#[test]
fn a_harness_step_and_a_chat_never_overlap() {
    assert!(mixes_harness([(false, false)], true));
    assert!(mixes_harness([(true, false)], false));
    assert!(!mixes_harness([(true, false)], true));
    assert!(!mixes_harness([(false, true)], true));
}

/// Stop turn `turn`, or every running turn when none is named.
#[tauri::command]
pub fn chat_stop(turn: Option<u64>) {
    let mut g = RUN.lock().unwrap();
    let any_active = g.iter().flatten().any(|r| !r.harness && r.worker.is_none() && !r.stop);
    if turn.is_none() && !any_active {
        interaction::pause("The queue was stopped.");
    }
    for r in g.iter_mut().flatten().filter(|r| turn.map_or(!r.harness, |t| t == r.turn)) {
        stop_run(r);
    }
    STOP_SIGNAL.notify_waiters();
    refresh_awake(&g);
    show_asks(&*g);
}

/// Turns that another app stopped. Stop in the window pauses the queue, because its owner sees all of it. The other
/// app's Stop is meant for one chat, and messages of its other chats go on.
static ONE_ONLY: Mutex<std::collections::BTreeSet<u64>> = Mutex::new(std::collections::BTreeSet::new());

fn stopped_alone(turn: u64) -> bool { ONE_ONLY.lock().unwrap().contains(&turn) }

/// `pressed`: the user stopped it in the other app. Otherwise the app's request is gone (its program closed, or it
/// stopped waiting), and what Gemini left running goes on. Returns the words of a Steer that Gemini has not read: they
/// go with the user's next message there.
#[cfg(windows)]
pub(crate) fn stop_bridge_turn(chat: &str, task: &str, pressed: bool) -> Result<Vec<String>, String> {
    let mut runs = RUN.lock().unwrap();
    if !crate::connected::owns(chat, task) { return Err("That task ended.".into()); }
    let Some(turn) = crate::connected::turn(chat) else { return interaction::remove_bridge_queue_item(chat, task).map(|()| vec![]) };
    let mut unread = vec![];
    let app = crate::connected::has(chat);
    if let Some(run) = runs.iter_mut().flatten().find(|r| r.chat == chat && r.turn == turn && !r.harness && r.worker.is_none()) {
        if run.stop { return Ok(unread); }
        if app { ONE_ONLY.lock().unwrap().insert(run.turn); }
        end_run(run, app);
        STOP_SIGNAL.notify_waiters();
        refresh_awake(&runs);
        show_asks(&*runs);
    } else if app && runs.iter().flatten().all(|r| r.chat != chat) {
        // The reply is over and the app only waits for what it left running: that goes on, and its news waits for
        // the next message.
        let since = wake::stopped(chat);
        late::stopped(chat, since.min(turn));
    } else { return Err("That reply has already finished.".into()); }
    if app {
        crate::connected::stopped(chat, task);
        interaction::cancel_continuation(chat)?;
        if pressed { unread = interaction::take_back(chat, &crate::connected::steers(chat))?; }
        // Kept here, not in the app's program, which may close before the time is up.
        let (chat, task) = (chat.to_owned(), task.to_owned());
        if pressed { tauri::async_runtime::spawn(async move {
            tokio::time::sleep(APP_STOP_GRACE).await;
            let _ = stop_left_work(&chat, Some(&task));
        }); }
    }
    Ok(unread)
}

/// T3 Code sends what the user writes during a reply as a Stop and then that message. A Stop with no message within
/// this time was the Stop button.
#[cfg(windows)]
const APP_STOP_GRACE: Duration = Duration::from_secs(if cfg!(test) { 2 } else { 10 });

/// Another app's Stop that no message followed: the user meant all of it, so everything the app waited for in the
/// background ends, also what a message before a steer started. Nothing when the app sent something since, or the
/// user went on here.
#[cfg(windows)]
pub(crate) fn stop_left_work(chat: &str, task: Option<&str>) -> Result<(), String> {
    {
        let mut runs = RUN.lock().unwrap();
        if let Some(task) = task {
            if !crate::connected::ends_left_work(chat, task) { return Err("The chat went on since.".into()); }
        } else {
            // Stop while reconnecting. The old pipe is gone and the task may already have resumed.
            if crate::connected::shown(chat) || !wake::shown_again(chat) { return Err("Nothing of this chat goes on.".into()); }
            if let Some(run) = runs.iter_mut().flatten().find(|r| r.chat == chat && r.worker.is_none()) {
                end_run(run, true);
                refresh_awake(&runs);
                show_asks(&*runs);
            }
            if let Err(e) = interaction::cancel_continuation(chat) { log::add(format!("chat: could not withdraw continuation ({e})")); }
            interaction::wake_queue();
        }
        wake::stopped(chat);
        late::stopped(chat, 0);
    }
    // Progravity's own window lists them with a Stop of their own. The other app has none.
    if let Err(e) = agents::stop(chat, None) { log::add(format!("agents: a Stop from another app left one ({e})")); }
    let id = chat.to_owned();
    tauri::async_runtime::spawn(async move { crate::shell::stop_background(&id, 0) });
    Ok(())
}

/// Whether a reply of this chat is on its way.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn at_work(chat: &str) -> bool { RUN.lock().unwrap().iter().flatten().any(|r| r.chat == chat && !r.stop) }

fn refresh_awake(runs: &[Option<Run>; PAGES]) {
    if let Some(app) = app() {
        crate::awake::set_running(&app, runs.iter().flatten().any(|r| !r.stop));
    }
}

/// Cancel pending approvals. The page does not own the user's commands.
pub(crate) fn interrupt_page(page: Page) {
    let mut runs = RUN.lock().unwrap();
    if let Some(run) = runs[page.i()].as_mut().filter(|run| !run.stop) {
        run.page_failed = true;
        let keep = !run.harness && run.worker.is_none() && !run.snapshot;
        if keep { crate::shell::keep_turn(run.turn); }
        cancel_run(run, keep);
    }
    refresh_awake(&runs);
    show_ask_in(&*runs, page);
}

fn stop_run(r: &mut Run) { end_run(r, false) }

/// `keep`: another app stopped the reply. T3 Code also does so to send the user's next words while it runs, so the
/// commands go on as if started in the background, and Gemini hears how they end and decides about them.
fn end_run(r: &mut Run, keep: bool) {
    if r.stop { return; }
    if keep && !r.snapshot { crate::shell::keep_turn(r.turn); }
    cancel_run(r, keep);
    if !r.snapshot && !r.harness && r.worker.is_none() {
        let (chat, since) = (r.chat.clone(), wake::stopped(&r.chat));
        late::stopped(&chat, since);
        if !keep { tauri::async_runtime::spawn(async move { crate::shell::stop_background(&chat, since) }); }
    }
    if r.worker.is_some() { late::turn_stopped(r.turn); }
    if !r.snapshot && !r.harness { interaction::finish(r, false); }
}

fn cancel_run(r: &mut Run, keep: bool) {
    r.stop = true;
    r.asks.clear(); // their calls end as stopped
    r.gate = None;
    STOP_SIGNAL.notify_waiters(); // a wait inside its tool calls ends now
    // Stop ends the commands this turn started; a wait ends its own command.
    if !r.snapshot && !keep { tauri::async_runtime::spawn(crate::shell::kill_turn(r.turn)); }
}

/// Notified when a turn is stopped. Register (`notified` + `enable`) before checking `stopping`.
pub static STOP_SIGNAL: std::sync::LazyLock<tokio::sync::Notify> = std::sync::LazyLock::new(tokio::sync::Notify::new);

/// The turn of `chat` that was stopped and is still ending.
pub fn stopped_turn(chat: &str) -> Option<u64> {
    RUN.lock().unwrap().iter().flatten().find(|r| r.chat == chat && r.stop).map(|r| r.turn)
}

/// The turn `chat` is running, unless it was stopped.
pub fn running_turn(chat: &str) -> Option<u64> {
    RUN.lock().unwrap().iter().flatten().find(|r| r.chat == chat && !r.stop).map(|r| r.turn)
}

/// How many chats Gemini works in now. A subagent's turn counts for the chat that started it.
pub(crate) fn working_chats() -> usize {
    let runs = RUN.lock().unwrap();
    let chats: std::collections::HashSet<&str> = runs.iter().flatten().filter(|r| !r.stop && !r.snapshot)
        .map(|r| r.worker.as_ref().map_or(r.chat.as_str(), |w| w.parent.as_str())).collect();
    chats.len()
}

pub(crate) fn chat_has_run(chat: &str) -> bool {
    RUN.lock().unwrap().iter().flatten()
        .any(|r| r.chat == chat || r.worker.as_ref().is_some_and(|w| w.parent == chat))
}

pub(crate) fn turn_active(turn: u64) -> bool {
    RUN.lock().unwrap().iter().flatten().any(|r| r.turn == turn && !r.stop)
}

/// Keep admission and registration in the same critical section as Stop.
pub(crate) fn with_shell_admission<T>(turn: u64, start: impl FnOnce(bool, Option<interaction::Config>) -> Result<T, String>) -> Result<T, String> {
    let runs = RUN.lock().unwrap();
    let run = runs.iter().flatten()
        .find(|r| r.turn == turn && !r.stop).ok_or(STOPPED)?;
    start(run.harness, (!run.harness && run.worker.is_none() && !run.snapshot).then(|| interaction::Config::from(run)))
}

pub(crate) fn command_completions(turn: u64, direct: Option<&str>) -> Option<crate::shell::Completions> {
    let runs = RUN.lock().unwrap();
    let run = runs.iter().flatten().find(|r| r.turn == turn && (direct.is_some() || !r.stop))?;
    Some(crate::shell::completions(&run.chat, &run.project, direct, run.permission))
}

pub(crate) fn with_action_admission<T>(
    turn: u64, approval: &crate::actions::Approval, start: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    use crate::actions::Approval;
    let runs = RUN.lock().unwrap();
    let r = runs.iter().flatten().find(|r| r.turn == turn && !r.stop).ok_or(STOPPED)?;
    if r.permission == Permission::Plan { return Err(plan_refusal("run_action")); }
    let allowed = match approval {
        Approval::Granted => true,
        Approval::FullAccess => r.permission == Permission::FullAccess,
        Approval::Once(version) | Approval::Remember(version) => *version == r.permission_version,
    };
    if !allowed { return Err("The mode changed before the action started. Call run_action again.".into()); }
    start()
}

/// A reply runs that has this entry's tools.
pub(crate) fn entry_runs(i: usize) -> bool { RUN.lock().unwrap().get(i).is_some_and(Option::is_some) }

/// The work of a turn, which Stop ends at once.
async fn or_stopped<T>(turn: u64, work: impl std::future::Future<Output = Result<T, String>>) -> Result<T, String> {
    tokio::select! { biased; _ = wait_for_stop(turn) => Err(STOPPED.into()), done = work => done }
}

pub async fn wait_for_stop(turn: u64) {
    loop {
        let notified = STOP_SIGNAL.notified();
        tokio::pin!(notified);
        notified.as_mut().enable();
        if !turn_active(turn) { return; }
        notified.await;
    }
}

/// Stop the running turn of subagent job `job`. False when none runs.
pub fn stop_worker(job: &str) -> bool {
    let mut g = RUN.lock().unwrap();
    let Some(page) = Page::all().find(|p| g[p.i()].as_ref().is_some_and(|r| r.worker.as_ref().is_some_and(|w| w.job == job))) else { return false };
    if let Some(r) = g[page.i()].as_mut() { stop_run(r); }
    refresh_awake(&g);
    show_ask_in(&*g, page);
    true
}

/// What a tool call's turn is, for the subagent tools: its chat, project, enforced mode, model
/// choice and whether it is itself a subagent.
pub struct RunInfo {
    pub chat: String,
    pub project_id: String,
    pub project: PathBuf,
    pub permission: Permission,
    pub choice: Option<Value>,
    /// How this reply was asked for, for a message the app sends after it.
    pub(crate) config: interaction::Config,
    pub worker: Option<Worker>,
    pub stop: bool,
}

/// Whether the running reply `msg` of `chat` showed a generated image while it streamed: its
/// images are saved only when the reply ends.
pub(crate) fn streamed_images(chat: &str, msg: &str) -> bool {
    RUN.lock().unwrap().iter().flatten().any(|r| r.chat == chat && r.msg == msg && !r.generated.is_empty())
}

pub fn run_info(turn: u64) -> Option<RunInfo> {
    with_run_info(turn, |info| info)
}

// Keep admission through a durable start, so a mode change or Stop cannot race enqueue.
pub fn with_run_info<T>(turn: u64, f: impl FnOnce(RunInfo) -> T) -> Option<T> {
    let runs = RUN.lock().unwrap();
    runs.iter().flatten().find(|r| r.turn == turn).map(|r| f(RunInfo {
        chat: r.chat.clone(), project_id: r.project_id.clone(), project: r.project.clone(), permission: r.permission,
        choice: r.seen.as_ref().map(|(m, l)| json!({ "mode": m, "level": l })).or_else(|| r.choice.clone()),
        config: r.into(), worker: r.worker.clone(), stop: r.stop,
    }))
}

/// The user's answer to one waiting call, named by its id (ids are unique across turns).
#[tauri::command]
pub fn chat_approve(app: AppHandle, webview: tauri::Webview, id: u64, allow: bool, reason: Option<String>, remember: Option<bool>) -> Result<(), String> {
    attach::main_only(&webview)?;
    approve_from(&app, None, id, allow, reason.as_deref(), remember.unwrap_or(false))
}

pub(crate) fn approve_from(app: &AppHandle, chat: Option<&str>, id: u64, allow: bool, reason: Option<&str>, remember: bool) -> Result<(), String> {
    let reason = if allow { None } else { reason.and_then(short_reason) };
    if let Some(reason) = &reason {
        let lower = reason.to_lowercase();
        let state = app.state::<crate::server::Shared>();
        let account = state.lock().unwrap().saved.accounts().any(|a| {
            [a.google_name.as_deref(), a.google_email.as_deref()].into_iter().flatten()
                .any(|value| !value.is_empty() && lower.contains(&value.to_lowercase()))
        });
        if account || has_absolute_path(reason) {
            return Err("Remove account details and use project-relative paths in the reason.".into());
        }
    }
    if let Some(project) = approve_held_for(chat, id, allow, reason.as_deref(), remember)? {
        crate::permissions::changed(app, Some(&project));
    }
    Ok(())
}

fn short_reason(reason: &str) -> Option<String> {
    let reason: String = reason.trim().chars().take(500).collect();
    (!reason.is_empty()).then(|| reason.trim_end().to_owned())
}

pub(crate) fn has_absolute_path(reason: &str) -> bool {
    let bytes = reason.as_bytes();
    let drive = bytes.windows(3).enumerate().any(|(i, s)| {
        let starts_path = i == 0 || !bytes[i - 1].is_ascii_alphanumeric();
        starts_path && s[0].is_ascii_alphabetic() && s[1] == b':' && matches!(s[2], b'/' | b'\\')
    });
    drive || reason.contains("\\\\") || reason.split_whitespace().any(|word| {
        word.trim_start_matches(['"', '\'', '(', '[', '\x60']).starts_with("//")
    })
}

pub(crate) fn account_details() -> Vec<String> {
    let Some(app) = app() else { return vec![]; };
    let Some(state) = app.try_state::<crate::server::Shared>() else { return vec![]; };
    let state = state.lock().unwrap();
    state.saved.accounts()
        .flat_map(|account| [account.google_name.as_deref(), account.google_email.as_deref()].into_iter().flatten())
        .filter(|value| !value.is_empty()).map(str::to_lowercase).collect()
}

#[cfg(test)]
fn approve(id: u64, allow: bool, reason: Option<&str>) {
    approve_held_for(None, id, allow, reason, false).unwrap();
}

fn remember_approval(r: &Run, id: u64, allow: bool, remember: bool) -> Result<Option<String>, String> {
    if !allow || !remember || r.stop { return Ok(None); }
    let Some(ask) = r.asks.iter().find(|ask| ask.id == id && Instant::now() < ask.due) else { return Ok(None) };
    if run_policy(r, &ask.tool, &ask.args) != Policy::Ask { return Ok(None); }
    let Some(rule) = crate::permissions::suggest_rule(r.permission, &ask.tool, &ask.args) else { return Ok(None) };
    Ok(crate::permissions::remember(&r.project_id, rule)?.then(|| r.project_id.clone()))
}

#[cfg(test)]
fn approve_held(id: u64, allow: bool, reason: Option<&str>, remember: bool) -> Result<Option<String>, String> {
    approve_held_for(None, id, allow, reason, remember)
}

/// The programs a call the user allows starts for the first time: Auto asks no more about them in this project,
/// and calls held for nothing else go on. Allowed all the same when they cannot be saved, and asked again then.
fn remember_first_uses(g: &mut [Option<Run>; PAGES], id: u64) -> Option<String> {
    let r = g.iter().flatten().find(|r| !r.stop && r.asks.iter().any(|ask| ask.id == id && Instant::now() < ask.due))?;
    let ask = r.asks.iter().find(|ask| ask.id == id)?;
    let new = first_uses(&crate::permissions::Rules::active(&r.project_id), r.permission, (&r.project_id, &r.project), &ask.tool, &ask.args);
    if new.is_empty() { return None; }
    let project = r.project_id.clone();
    if let Err(error) = crate::shell::programs::remember(&project, &new) {
        store::report_error(&format!("{} could not be remembered for this project, so Auto will ask again. {error}", new.join(", ")));
        return None;
    }
    for page in Page::all() {
        let Some(r) = g[page.i()].as_mut().filter(|r| r.project_id == project && !r.stop) else { continue };
        let free: Vec<u64> = r.asks.iter().filter(|ask| ask.id != id && ask.tool == "exec_command" && run_policy(r, &ask.tool, &ask.args) == Policy::Allow)
            .map(|ask| ask.id).collect();
        for &id in &free { answer(r, id, true, None, false); }
        if !free.is_empty() { show_ask_in(&*g, page); }
    }
    Some(project)
}

fn approve_held_for(chat: Option<&str>, id: u64, allow: bool, reason: Option<&str>, remember: bool) -> Result<Option<String>, String> {
    let owns = |r: &Run| {
        !r.stop && chat.is_some_and(|chat| r.chat == chat || r.worker.as_ref().is_some_and(|worker| worker.parent == chat))
            && r.asks.iter().any(|ask| ask.id == id && Instant::now() < ask.due)
    };
    let mut g = RUN.lock().unwrap();
    for page in Page::all() {
        let Some(r) = g[page.i()].as_mut() else { continue };
        if chat.is_some() && !owns(r) { continue; }
        let scoped = chat.is_some();
        let mut changed = remember_approval(r, id, allow, remember)?;
        // Only the user's own Allow in the app is remembered, not one a program gave through the local bridge.
        if allow && !scoped && r.asks.iter().any(|ask| ask.id == id) { changed = remember_first_uses(&mut g, id).or(changed); }
        let Some(r) = g[page.i()].as_mut() else { continue };
        if answer(r, id, allow, reason, remember) {
            show_ask_in(&*g, page);
            return Ok(changed);
        }
        if let Some(app) = app() { attention_changed(&app); }
    }
    // The deadline can pass while this click waits for RUN. A live answer may become
    // a late one, never the reverse. Check in that order so the click cannot fall between.
    drop(g);
    late::take_over(chat, id);
    if let Some(result) = late::answer(chat, id, allow, reason, remember) { return result; }
    if chat.is_some() { return Err("That approval is no longer active in this chat.".into()); }
    Ok(None)
}

/// The mode, changed while turn `turn` runs (a later turn is never changed by an old request).
/// Answers given under the old mode do not carry over, and calls waiting for the user are settled
/// by the mode now enforced for this chat and its workers.
#[tauri::command]
pub async fn chat_set_permission(turn: u64, permission: Permission) -> Result<(), String> {
    // Every page's clicks, in page order: the change can reach any turn.
    let _clicks = lock_card_clicks().await;
    let mut g = RUN.lock().unwrap();
    let r = g.iter_mut().flatten().find(|r| r.turn == turn && !r.snapshot).ok_or("That reply has already finished.")?;
    if r.permission == permission { return Ok(()); }
    interaction::change_request_mode(r, permission)?;
    set_permission_locked(&mut g, turn, permission)
}

async fn lock_card_clicks() -> Vec<tokio::sync::MutexGuard<'static, ()>> {
    let mut clicks = vec![];
    for page in Page::all() { clicks.push(CARD_CLICK[page.i()].lock().await); }
    clicks
}

/// "4 Hydrogen Low · Plan" → "4 Hydrogen Low · Auto": the mode is always the label's last part.
fn relabel(label: &str, permission: Permission) -> String {
    match label.rsplit_once(" · ") {
        Some((model, _)) => format!("{model} · {}", permission.label()),
        None => permission.label().into(),
    }
}

fn set_permission_locked(g: &mut [Option<Run>; PAGES], turn: u64, permission: Permission) -> Result<(), String> {
    let r = g.iter_mut().flatten().find(|r| r.turn == turn).ok_or("That reply has already finished.")?;
    if r.harness { return Err("Harness runs keep their sandbox permissions for the step.".into()); }
    if r.permission == permission { return Ok(()); }
    if app().is_some() || store::chat(&r.chat).is_some() {
        store::update_chat_atomic(&r.chat, |c| {
            let reply = c.reply(&r.msg)?;
            if let Some(receipt) = reply.receipt.as_mut() { receipt.mode = permission; }
            // The reply's label names the mode it now runs in (a plan approved into Auto says Auto).
            if let Some(label) = reply.mode.as_mut() { *label = relabel(label, permission); }
            if c.parent.is_none() { c.choose_mode(permission); }
            Ok(())
        })?;
    }
    apply_mode(r, permission);
    let parent = r.worker.is_none().then(|| r.chat.clone());
    log::add(format!("chat: mode changed to {} during the reply", permission.label()));
    if let Some(parent) = parent { hold_subagents(g, &parent, permission); }
    show_asks(g);
    Ok(())
}

/// The chat's subagents, those at work and those that wait, never do more than its mode allows now.
fn hold_subagents(g: &mut [Option<Run>; PAGES], parent: &str, permission: Permission) {
    agents::restrict(parent, permission);
    for worker in g.iter_mut().flatten().filter(|r| r.worker.as_ref().is_some_and(|w| w.parent == parent)) {
        if worker.permission.rank() > permission.rank() { apply_mode(worker, permission); }
    }
}

/// A mode request can wait behind a card click. Check the task again under RUN.
#[cfg(windows)]
pub(crate) async fn bridge_mode(chat: &str, task: &str, mode: Permission) -> Result<(), String> {
    let _clicks = lock_card_clicks().await;
    let mut runs = RUN.lock().unwrap();
    if !crate::connected::owns(chat, task) || !crate::connected::has(chat) { return Err("The task ended.".into()); }
    let (enabled, full) = crate::api::bridge_settings();
    if !enabled || mode == Permission::FullAccess && !full { return Err("That mode is no longer allowed.".into()); }
    if let Some(turn) = crate::connected::turn(chat) {
        let run = runs.iter_mut().flatten().find(|r| r.turn == turn && !r.stop).ok_or("The reply ended.")?;
        interaction::change_request_mode(run, mode)?;
        set_permission_locked(&mut runs, turn, mode)
    } else {
        interaction::bridge_mode(chat, task, mode)
    }
}

/// What the user wrote in the other app while the reply runs: it reaches Gemini with the next step's result, as the
/// window's Steer does, or as the next message of the same task when no step comes. Refused once the reply ended or
/// is stopping, and the app then sends it as a message of its own.
#[cfg(windows)]
pub(crate) async fn bridge_steer(chat: &str, task: &str, text: &str) -> Result<String, String> {
    let turn = {
        let runs = RUN.lock().unwrap();
        if !crate::connected::owns(chat, task) || !crate::connected::has(chat) { return Err("The task ended.".into()); }
        // The message itself still waits: Gemini reads both together.
        let Some(turn) = crate::connected::turn(chat) else { return interaction::add_to_bridge_message(chat, task, text).map(|()| task.to_owned()) };
        runs.iter().flatten().find(|r| r.chat == chat && r.turn == turn && r.worker.is_none() && !r.stop).ok_or("The reply ended.")?;
        turn
    };
    interaction::steer_allowed(turn, Some(text), None).await?;
    interaction::steer_from_app(turn, text, |id| crate::connected::steered(chat, task, id))
}

/// The user chose a mode for a chat that runs no reply of its own. Its subagents may still work.
pub(crate) fn choose_permission(chat: &str, permission: Permission) -> Result<Value, String> {
    let mut runs = RUN.lock().unwrap();
    // A reply that started just now runs in the new mode as well.
    let own = runs.iter().flatten().find(|r| r.chat == chat && r.worker.is_none()).map(|r| r.turn);
    if let Some(turn) = own { set_permission_locked(&mut runs, turn, permission)?; }
    let summary = store::organize_chat(chat, |c| { c.choose_mode(permission); Ok(()) })?;
    hold_subagents(&mut runs, chat, permission);
    show_asks(&*runs);
    Ok(summary)
}

// A mode change and a card click take effect in the same order on the page and on the server.
static CARD_CLICK: [tokio::sync::Mutex<()>; PAGES] = [const { tokio::sync::Mutex::const_new(()) }; PAGES];


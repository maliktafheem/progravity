//! Subagents. Gemini in a chat starts a job with `start_agent`; the job runs as
//! a turn in a new chat on an extra Gemini page (its own custom-app entry), in the parent's
//! project and mode, with the same tools; `wait_agent` reads its progress and its answer. Jobs
//! are kept in agents.json beside the chats, so a result survives a restart. A prompt that may
//! have reached Gemini is never sent again by the app.
//!
//! Like Codex's spawn_agent / wait_agent, the parent gets a handle at once and waits in calls
//! that each end before Gemini's 60 s limit for a tool call. Like Gemini CLI and OpenCode's
//! general agent, a subagent cannot start subagents: a subagent waiting
//! for a queued child could hold the page that child needs.
use crate::{chat::{self, NewTurn, Outcome, Permission, Pick, Refused, Worker}, log, store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    path::PathBuf,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter};

pub(crate) mod copy;
pub(crate) mod order;
pub(crate) mod proposal;
pub(crate) mod words;

/// The tools the parent chat uses. Allowed in every mode: a subagent works in the parent's mode,
/// so starting one gains nothing the parent does not have.
pub const TOOLS: [&str; 5] = ["start_agent", "propose_agents", "wait_agent", "cancel_agent", "list_agents"];

const MAX_BRIEF: usize = 20_000;
const MAX_KEY: usize = 100;
/// Queued or running at once per parent chat (any number can be requested over time).
const MAX_ACTIVE: usize = 10;
/// How long a finished subagent's news waits for the others of the same reply, and for an answer of the user, so that
/// one message brings it all.
const WAIT_FOR_OTHERS: Duration = if cfg!(test) { Duration::from_millis(1500) } else { Duration::from_secs(180) };
/// The part of an answer that the news brings along; `wait_agent` has the whole.
const MAX_NEWS: usize = 12_000;
const MAX_NAME: usize = 60;
/// Jobs kept in agents.json; the oldest finished ones go first.
const MAX_JOBS: usize = 200;
/// Their answers together: the file is written whole with each change of a job.
const MAX_KEPT: usize = 4 << 20;
/// A result longer than this is cut, with a note (read_file's limit is 256 KB).
const MAX_RESULT: usize = 100_000;
/// Tool steps shown in progress (the subagent's own chat keeps all of them).
const RECENT: usize = 5;

/// A wait returns the moment a job finishes; the cap only saves Gemini steps (each wait is one
/// more model step in the parent's reply). Below Gemini's 60 s limit for a tool call.
const WAIT_DEFAULT_MS: u64 = 30_000;
const WAIT_MAX_MS: u64 = 50_000;
// Leave room for escaping the JSON tool result inside the 4 MiB relay response.
const WAIT_RESULT_BYTES: usize = 1 << 20;
/// At the usage limit jobs wait for Gemini's reset with the queued messages (`interaction::holding`).
/// When Gemini does not say when that is, a job is tried again after this long.
const QUOTA_PAUSE: Duration = Duration::from_secs(30 * 60);
/// Free physical memory needed to start a subagent turn: with the Zero-Angular hollow host,
/// parallel subagents share the single hollow process and add minimal RAM overhead.
const MIN_FREE_MB: u64 = 150;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Status { Queued, Running, Done, Failed, Cancelled, Interrupted }

impl Status {
    fn active(self) -> bool { matches!(self, Status::Queued | Status::Running) }
}

// Words a newer version may have saved (`store::word_or`): neither done nor allowed more.
fn saved_status<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Status, D::Error> { store::word_or(d, Status::Interrupted) }
fn saved_permission<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Permission, D::Error> { store::word_or(d, Permission::Plan) }

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Job {
    /// Unique across chats (the turn's `Worker::job`).
    pub id: String,
    /// Public handle, scoped to the parent and never recycled after history eviction.
    pub handle: String,
    /// The chat that started it.
    pub parent: String,
    /// Its project (the parent's).
    pub project: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// What the user knows it by.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub brief: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    definition: Option<SelectedAgent>,
    #[serde(deserialize_with = "saved_permission")]
    pub permission: Permission,
    /// The model and thinking level asked for (the parent's unless named).
    pub mode: Option<String>,
    pub level: Option<String>,
    /// What Gemini showed on the subagent's page.
    #[serde(default)]
    pub seen: Option<(String, String)>,
    #[serde(deserialize_with = "saved_status")]
    pub status: Status,
    /// The subagent's own chat, once it started.
    #[serde(default)]
    pub chat: Option<String>,
    #[serde(default)]
    pub result: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub steps: u32,
    #[serde(default)]
    pub recent: Vec<String>,
    pub created: u64,
    /// When its (last) turn started.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started: Option<u64>,
    #[serde(default)]
    pub finished: Option<u64>,
    /// Subagents of the same chat, by handle, that are done before it starts (order.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    after: Vec<String>,
    /// The user paused it: it goes on with the others.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    paused: bool,
    /// The user opened its answer.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    looked: bool,
    /// How the reply was asked for that started it: its news goes to the parent chat the same way.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    asked: Option<chat::interaction::Config>,
    /// The pull requests it worked on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pulls: Vec<crate::git::prs::links::Link>,
    /// What the user wrote to it and it read, for the chat that hears of its result.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    heard: Vec<String>,
    /// What the user wrote to it and it has not read yet (words.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    said: Vec<words::Said>,
    /// A prompt of it was given to Gemini, so it may have reached Gemini: never sent again.
    #[serde(default)]
    pub sent: bool,
    #[serde(default)]
    restartable: bool,
    /// Gemini read its final state (wait_agent).
    #[serde(default)]
    pub told: bool,
    /// Gemini was told it finished, at the start of the user's next message (`note_for`).
    #[serde(default)]
    pub noted: bool,
    /// The parent turn that started it: the same call again in that turn is this job.
    #[serde(skip)]
    turn: u64,
    /// What its next reply has to settle: the user's SubagentStop hooks are not satisfied, or its changes clash. And how
    /// often it was sent back.
    #[serde(skip)]
    back: Option<String>,
    #[serde(skip)]
    sent_back: u32,
    /// Stop can still be in progress when the app closes.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    cancel: bool,
    /// Why it is still queued.
    #[serde(skip)]
    waiting: Option<String>,
    /// The user lets it go on after an interruption.
    #[serde(skip)]
    again: bool,
    /// The usage limit cut it off, and it goes on after the reset.
    #[serde(skip)]
    limited: bool,
    /// Replies in a row that got it no further (`finished`).
    #[serde(skip)]
    idle: u32,
    /// After an error it does not go on before this time.
    #[serde(skip)]
    rest: Option<Instant>,
    /// The files its recorded steps created or changed, and those that came back from its copy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    files: Vec<String>,
    /// Gemini said that it changes no file, so it needs no copy (copy.rs).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    reads_only: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    copy: Option<copy::Fate>,
    /// Its chat is paused.
    #[serde(skip)]
    held: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct SelectedAgent {
    name: String,
    body: String,
    tools: Option<Vec<String>>,
}

impl std::fmt::Debug for SelectedAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SelectedAgent").field("name", &self.name)
            .field("body_bytes", &self.body.len()).field("tools", &self.tools).finish()
    }
}

struct Jobs {
    path: Option<PathBuf>,
    list: Vec<Job>,
    /// The next handle number per parent chat, kept so an evicted job's handle is never reused.
    next: BTreeMap<String, u32>,
    /// The chats whose subagents the user paused.
    held: BTreeSet<String>,
}

/// agents.json.
#[derive(Deserialize)]
struct Saved {
    jobs: Vec<Job>,
    next: BTreeMap<String, u32>,
    #[serde(default)]
    held: BTreeSet<String>,
}

const NOT_SET_UP: &str = "Subagents need the stable address with its subagent entries. Set it up in Settings, Connection. Nothing was started.";

impl Job {
    /// A new one that waits for its turn.
    fn queued(handle: String, parent: &str, project: &str, brief: String, permission: Permission) -> Self {
        Self { pulls: vec![], heard: vec![], said: vec![], id: store::new_id(), handle, parent: parent.into(), project: project.into(), key: None, name: None, brief, definition: None, permission,
            mode: None, level: None, seen: None, status: Status::Queued, chat: None, result: None, error: None, steps: 0, recent: vec![],
            created: store::now(), started: None, finished: None, after: vec![], paused: false, looked: false, asked: None, sent: false,
            restartable: false, told: false, noted: false, turn: 0, back: None, sent_back: 0, cancel: false, waiting: None, again: false, limited: false, idle: 0, rest: None, files: vec![], reads_only: false, copy: None, held: false }
    }
}

impl Jobs {
    /// The number of the next handle in chat `parent`.
    fn next_number(&self, parent: &str) -> u32 {
        self.next.get(parent).copied().unwrap_or_else(|| self.list.iter().filter(|j| j.parent == parent)
            .filter_map(|j| j.handle.strip_prefix("agent-")?.parse().ok()).max().unwrap_or(0) + 1)
    }

    /// Add new jobs of one chat, numbered from [`Jobs::next_number`]. On disk before Gemini or the user hears of
    /// them, so they survive a restart. When that fails, nothing has changed.
    fn add(&mut self, jobs: Vec<Job>) -> Result<(), String> {
        let Some(parent) = jobs.first().map(|j| j.parent.clone()) else { return Ok(()) };
        let next = self.next_number(&parent) + jobs.len() as u32;
        let mut gone = vec![];
        let mut room = Ok(());
        let kept = |list: &[Job]| list.iter().filter_map(|j| j.result.as_ref()).map(String::len).sum::<usize>();
        while room.is_ok() && (self.list.len() + jobs.len() > MAX_JOBS || kept(&self.list) > MAX_KEPT) {
            let Some(i) = self.list.iter().position(|j| !j.status.active() && !j.paused
                // One that another still builds on is not lost: that one would start without it.
                && !self.list.iter().chain(&jobs).any(|later| later.parent == j.parent && (later.status.active() || later.paused) && later.after.contains(&j.handle))) else {
                    if self.list.len() + jobs.len() > MAX_JOBS { room = Err("The subagent queue is full.".into()); }
                    break
                };
            let old = &self.list[i];
            room = store::with_recall_folder(&old.parent, |root| crate::chat::recall::archive_job(root, old)).transpose().map(|_| ());
            if room.is_ok() { gone.push((i, self.list.remove(i))); }
        }
        let (count, before) = (jobs.len(), self.next.get(&parent).copied());
        let saved = room.and_then(|()| {
            self.list.extend(jobs);
            self.next.insert(parent.clone(), next);
            save(self).inspect_err(|_| self.list.truncate(self.list.len() - count))
        });
        if saved.is_err() {
            for (i, old) in gone.into_iter().rev() { self.list.insert(i, old); }
            match before { Some(b) => self.next.insert(parent, b), None => self.next.remove(&parent) };
        }
        saved
    }
}

/// A saved definition as a job keeps it.
fn selected(project: &str, name: &str) -> Result<SelectedAgent, String> {
    crate::agent_files::definition(project, name).map(|d| SelectedAgent { name: name.into(), body: d.body, tools: d.tools })
}

static JOBS: Mutex<Jobs> = Mutex::new(Jobs { path: None, list: vec![], next: BTreeMap::new(), held: BTreeSet::new() });
static WAKE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
/// A job or a parent's run changed: waits look again.
static CHANGED: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
/// Models at their usage limit, and until when their jobs wait when the reset time is not known.
static PAUSED: LazyLock<Mutex<HashMap<String, Instant>>> = LazyLock::new(Default::default);
const AT_LIMIT: &str = "Waiting for Gemini's usage limit to reset.";

/// The subagent tools as offered to Gemini (MCP tool definitions).
pub fn definitions() -> Value {
    let looks = json!({ "readOnlyHint": true, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false });
    json!([
        {
            "name": "start_agent",
            "title": "Start subagent",
            "description": "Only when the user asks for subagents or parallel work, or when a message says that this is the project's main conversation: start a subagent chat for the brief in this project. Work with independent parts is no such request: do it yourself. For more than three tasks or lengthy work, use propose_agents first. Give each a name of a few words that the user sees, such as Fix checkout. For a task that changes the same files as another subagent's or needs its result, set after to that one's handle: it starts when that one is done and gets its answer. Subagents that change files at the same time each work in a copy of the project, and the app brings their changes back when they finish. Set reads_only to true for one that only looks, such as a search or a review, so it needs no copy. Optional agent names a saved definition with instructions, defaults and a tool allowlist. The subagent does not see this chat. The result says how its answer reaches you. Explicit model and level override the definition's defaults. Optional key makes a repeated call return the same subagent.",
            "inputSchema": { "type": "object", "required": ["brief"], "properties": {
                "brief": { "type": "string" }, "name": { "type": "string" }, "agent": { "type": "string" }, "model": { "type": "string" }, "level": { "type": "string" }, "key": { "type": "string" },
                "after": { "type": "array", "items": { "type": "string" } }, "reads_only": { "type": "boolean" } } },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        },
        proposal::definition(),
        {
            "name": "wait_agent",
            "title": "Wait for subagents",
            "description": "Wait for subagents of this chat (handles; default: all running or unread) up to timeout_ms (default 30000, maximum 50000). Returns the moment one finishes, with its answer in result and what the app itself knows of its work in recorded; others show status and recent steps. Wait again only if this reply needs another result. Pass the returned cursor to see only newer steps.",
            "inputSchema": { "type": "object", "properties": {
                "handles": { "type": "array", "items": { "type": "string" } }, "timeout_ms": { "type": "integer" }, "cursor": { "type": "object", "additionalProperties": { "type": "integer", "minimum": 0 } } } },
            "annotations": looks
        },
        {
            "name": "cancel_agent",
            "title": "Cancel subagent",
            "description": "Cancel a queued or running subagent of this chat by its handle.",
            "inputSchema": { "type": "object", "required": ["handle"], "properties": { "handle": { "type": "string" } } },
            "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
        },
        {
            "name": "list_agents",
            "title": "List subagents",
            "description": "List this chat's subagents with their status.",
            "inputSchema": { "type": "object", "properties": {} },
            "annotations": looks
        }
    ])
}

/// Subagents are offered to Gemini in every build. A subagent runs beside its parent, and Gemini's
/// tool calls carry nothing that ties a call to the chat that made it, so each call binds only to
/// the turn that owns its entry and is refused whenever another turn could have made it
/// (`binding.rs`). Release builds have had them since that rule passed its live acceptance checks
/// (2026-12-11). To gate them again, return `false` here: tools, prompt text, the Settings control
/// and the panel follow.
pub fn enabled() -> bool {
    true
}

/// Load agents.json before the UI and tools start. Work that ran when the app closed is marked
/// interrupted (its prompt may have reached Gemini); queued work is kept for the owner to restart.
pub fn load(path: PathBuf) -> Result<(), String> {
    let Saved { jobs: mut list, next, held } = store::load_history(&path, u64::MAX)?
        .unwrap_or_else(|| Saved { jobs: vec![], next: BTreeMap::new(), held: BTreeSet::new() });
    let interrupted = list.iter().any(|j| j.status.active());
    interrupt(&mut list, &held);
    let jobs = Jobs { path: Some(path), list, next, held };
    if interrupted { save(&jobs)?; }
    *JOBS.lock().unwrap() = jobs;
    Ok(())
}

pub fn init(app: &AppHandle) {
    if !enabled() { return; }
    tauri::async_runtime::spawn(copy::sweep());
    tauri::async_runtime::spawn(run(app.clone()));
}

/// How long until a model's pause or a job's rest is over, 15 s at most. `looked`: when the last pass began. What was
/// over by then it has dealt with.
fn next_wakeup(looked: Instant) -> Duration {
    let pause = PAUSED.lock().unwrap().values().copied().filter(|until| *until > looked).min();
    let rest = JOBS.lock().unwrap().list.iter().filter(|j| j.status == Status::Queued).filter_map(|j| j.rest).filter(|until| *until > looked).min();
    [pause, rest].into_iter().flatten().min().map_or(Duration::from_secs(15), |until| until.saturating_duration_since(Instant::now()))
        .clamp(Duration::from_millis(50), Duration::from_secs(15))
}

/// Start queued jobs as pages come free.
pub(crate) async fn run(app: AppHandle) {
    loop {
        let looked = Instant::now();
        dispatch(&app);
        // Wake immediately on WAKE or at the exact next retry/pause boundary (max 15 s).
        tokio::select! {
            _ = WAKE.notified() => {}
            _ = tokio::time::sleep(next_wakeup(looked)) => {}
        }
    }
}

/// Gemini's usage limit has reset, or another account took over: waiting jobs can go.
pub(crate) fn limit_over() {
    PAUSED.lock().unwrap().clear();
    wake();
}

fn interrupt(list: &mut [Job], held: &BTreeSet<String>) {
    for j in list.iter_mut().filter(|j| j.status.active()) {
        if j.cancel {
            j.status = Status::Cancelled;
            j.finished = Some(store::now());
            continue;
        }
        // A running job's prompt may have reached Gemini, whatever was recorded.
        j.restartable = j.status == Status::Queued;
        j.sent |= j.status == Status::Running;
        j.error = Some(if j.status == Status::Running {
            "The app closed while this subagent worked, so it stopped there. It goes on after the user pressed Continue.".into()
        } else {
            "The app closed before this subagent started. It starts after the user pressed Continue. Or call start_agent again with the same brief (and key).".into()
        });
        if held.contains(&j.parent) { j.paused = true; j.error = Some(order::PAUSED_BY_USER.into()); }
        j.status = Status::Interrupted;
        j.finished = Some(store::now());
    }
}

fn to_bytes(g: &Jobs) -> Result<Vec<u8>, String> {
    #[derive(Serialize)]
    struct Out<'a> { jobs: &'a [Job], next: &'a BTreeMap<String, u32>, #[serde(skip_serializing_if = "BTreeSet::is_empty")] held: &'a BTreeSet<String> }
    serde_json::to_vec(&Out { jobs: &g.list, next: &g.next, held: &g.held }).map_err(|e| e.to_string())
}

fn save(g: &Jobs) -> Result<(), String> {
    let Some(path) = &g.path else {
        if cfg!(test) { return Ok(()); }
        return Err("Subagent history is unavailable.".into());
    };
    let bytes = to_bytes(g)?;
    store::save_json::<Saved>(path, &bytes, u64::MAX)
}

pub(crate) fn wake() {
    WAKE.notify_one();
}

/// Whether a job waits for a page.
pub fn queued() -> bool {
    let g = JOBS.lock().unwrap();
    // One that waits for another, or for the user's Continue, needs none yet.
    g.list.iter().any(|j| j.status == Status::Queued && order::turn_of(&g, j) == order::Turn::Now)
}

/// How many subagents of `parent` run and wait.
pub(crate) fn working(parent: &str) -> (usize, usize) {
    let g = JOBS.lock().unwrap();
    let count = |status| g.list.iter().filter(|j| j.parent == parent && j.status == status).count();
    (count(Status::Running), count(Status::Queued))
}

/// Wake every `wait_agent` to look again.
fn changed() {
    CHANGED.notify_waiters();
}

/// Tell the UI a job changed (step 5 shows them in the parent's trace).
fn emit(job: &Job) {
    changed();
    if let Some(app) = chat::app() {
        let _ = app.emit("agent", json!({ "parent": job.parent, "agent": seen(job, false) }));
    }
}

/// As the window shows it: also with what the user wrote and it has not read yet.
fn seen(j: &Job, full: bool) -> Value {
    let mut v = describe(j, full);
    if !j.said.is_empty() { v["said"] = json!(j.said); }
    if !j.pulls.is_empty() { v["pulls"] = json!(j.pulls); }
    v
}

fn title(brief: &str) -> String {
    let line = brief.lines().next().unwrap_or("").trim();
    let mut t: String = line.chars().take(80).collect();
    if line.chars().count() > 80 { t.push('…'); }
    t
}

fn model_label(j: &Job) -> Option<String> {
    let (m, l) = match &j.seen {
        Some((m, l)) => (Some(m.as_str()), Some(l.as_str())),
        None => (j.mode.as_deref(), j.level.as_deref()),
    };
    let s = [m, l].into_iter().flatten().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" ");
    (!s.is_empty()).then_some(s)
}

/// A job as Gemini sees it. `full`: with its whole result.
fn describe(j: &Job, full: bool) -> Value {
    let status = if j.cancel && j.status.active() { json!("stopping") } else { json!(j.status) };
    let mut v = json!({ "handle": j.handle, "status": status, "task": title(&j.brief), "steps": j.steps });
    if let Some(name) = &j.name { v["name"] = json!(name); }
    if let Some((from, to)) = j.started.zip(j.finished) { v["ms"] = json!(to.saturating_sub(from)); }
    if let Some(m) = model_label(j) { v["model"] = json!(m); }
    if !j.recent.is_empty() && j.status.active() {
        v["recent_steps"] = json!(j.recent);
        v["steps_omitted"] = json!((j.steps as usize).saturating_sub(j.recent.len()));
    }
    if let Some(w) = j.waiting.as_ref().filter(|_| j.status == Status::Queued) { v["waiting"] = json!(w); }
    if let Some(e) = &j.error { v["error"] = json!(e); }
    if j.paused || (j.held && j.status.active()) { v["paused"] = json!(true); }
    if j.looked { v["looked"] = json!(true); }
    if let Some(copy) = copy::shown(j) { v["copy"] = json!(copy); }
    if full {
        if let Some(r) = &j.result { v["result"] = json!(r); }
    }
    v
}

/// What a turn's subagent call may use: the parent's chat, project, mode and model.
fn parent_of(info: chat::RunInfo) -> Result<chat::RunInfo, String> {
    if info.worker.is_some() {
        return Err("A subagent cannot start or manage subagents. Do this part of the work yourself.".into());
    }
    if info.stop { return Err("The user stopped this reply, so this call was not run.".into()); }
    Ok(info)
}

/// Run one subagent tool for the turn `turn`, answering before `deadline`.
pub async fn call(turn: u64, deadline: Instant, tool: &str, args: &Value) -> Result<Value, String> {
    if !enabled() { return Err(format!("{tool} is not available in this version of Progravity.")); }
    if tool == "start_agent" {
        return chat::with_run_info(turn, |r| start(&parent_of(r)?, turn, args))
            .ok_or("This reply has ended, so the call was not run.")?;
    }
    if tool == "propose_agents" {
        let info = parent_of(chat::run_info(turn).ok_or("This reply has ended, so the call was not run.")?)?;
        return proposal::propose(&info, turn, args);
    }
    let info = parent_of(chat::run_info(turn).ok_or("This reply has ended, so the call was not run.")?)?;
    match tool {
        "wait_agent" => wait(&info, turn, deadline, args).await,
        "cancel_agent" => cancel(&info.chat, args["handle"].as_str().ok_or("handle is missing.")?),
        "list_agents" => {
            let g = JOBS.lock().unwrap();
            let list: Vec<Value> = g.list.iter().filter(|j| j.parent == info.chat).map(|j| describe(j, false)).collect();
            let summary = if list.is_empty() { "no subagents".to_string() } else { format!("{} subagents", list.len()) };
            Ok(json!({ "agents": list, "summary": summary }))
        }
        _ => Err(format!("Unknown tool {tool}")),
    }
}

/// Advertise only the model and level labels observed on this account.
pub(crate) fn model_options(menu: &Value) -> String {
    menu["modes"].as_array().into_iter().flatten().filter_map(|mode| {
        let name = mode["label"].as_str()?;
        let levels = mode["levels"].as_array().into_iter().flatten()
            .filter_map(|level| level["label"].as_str()).collect::<Vec<_>>().join(", ");
        Some(if levels.is_empty() { name.to_string() } else { format!("{name} ({levels})") })
    }).collect::<Vec<_>>().join(" / ")
}

/// Resolve a model and thinking level against Gemini's menu (`chat::models`). Names are matched
/// exactly, ignoring case; an unknown one lists the valid ones and is never replaced by another.
fn resolve_model(menu: &Value, mode: Option<&str>, level: Option<&str>) -> Result<(Option<String>, Option<String>), String> {
    let Some(modes) = menu["modes"].as_array().filter(|m| !m.is_empty()) else {
        // Not read yet: the subagent's page checks the names (an unknown one fails that job).
        return Ok((mode.map(str::to_string), level.map(str::to_string)));
    };
    let names = |list: &[Value]| list.iter().filter_map(|m| m["label"].as_str()).collect::<Vec<_>>().join(", ");
    let eq = |a: &str, b: &str| a.trim().eq_ignore_ascii_case(b.trim());
    let Some(mode) = mode else { return Ok((None, level.map(str::to_string))) };
    let m = modes.iter().find(|m| m["label"].as_str().is_some_and(|l| eq(l, mode)))
        .ok_or_else(|| format!("Gemini has no model \"{mode}\". Its models: {}. Use one of these names, or leave model out to use this chat's model.", names(modes)))?;
    let mode = m["label"].as_str().unwrap_or(mode).to_string();
    let Some(level) = level else { return Ok((Some(mode), None)) };
    let Some(levels) = m["levels"].as_array() else { return Ok((Some(mode), Some(level.to_string()))) };
    if levels.is_empty() { return Err(format!("{mode} offers no selectable thinking levels.")); }
    let l = levels.iter().find(|l| l["label"].as_str().is_some_and(|x| eq(x, level)))
        .ok_or_else(|| format!("{mode} has no thinking level \"{level}\". Its levels: {}.", names(levels)))?;
    Ok((Some(mode), l["label"].as_str().map(str::to_string)))
}

/// The model and level of a new job: the ones named, else the parent's own. A named model without
/// a level keeps the parent's level when that model offers it, else Gemini's default for it.
fn job_model(menu: &Value, parent: Option<&Value>, mode: Option<&str>, level: Option<&str>) -> Result<(Option<String>, Option<String>), String> {
    let p_mode = parent.and_then(|c| c["mode"].as_str());
    let p_level = parent.and_then(|c| c["level"].as_str()).filter(|l| !l.is_empty());
    if mode.is_none() && p_mode.is_none() {
        return Err("Could not read the parent chat's model in Gemini.".into());
    }
    match (mode, level) {
        (None, None) => Ok((p_mode.map(str::to_string), p_level.map(str::to_string))),
        (None, Some(l)) => resolve_model(menu, p_mode, Some(l)),
        (Some(m), Some(l)) => resolve_model(menu, Some(m), Some(l)),
        (Some(m), None) => {
            let (mode, _) = resolve_model(menu, Some(m), None)?;
            let kept = p_level.filter(|l| resolve_model(menu, mode.as_deref(), Some(l)).is_ok());
            match kept {
                Some(l) => resolve_model(menu, mode.as_deref(), Some(l)),
                None => Ok((mode, None)),
            }
        }
    }
}

fn text_arg<'a>(args: &'a Value, k: &str) -> Result<Option<&'a str>, String> {
    match &args[k] {
        Value::Null => Ok(None),
        Value::String(s) if s.trim().is_empty() => Ok(None),
        Value::String(s) => Ok(Some(s.trim())),
        _ => Err(format!("{k} must be text.")),
    }
}

fn start(info: &chat::RunInfo, turn: u64, args: &Value) -> Result<Value, String> {
    let brief = text_arg(args, "brief")?.ok_or("brief is missing: say what the subagent should do.")?.to_string();
    if brief.chars().count() > MAX_BRIEF { return Err(format!("The brief is longer than {MAX_BRIEF} characters. Shorten it.")); }
    let key = text_arg(args, "key")?.map(str::to_string);
    if key.as_ref().is_some_and(|k| k.chars().count() > MAX_KEY) { return Err(format!("key is longer than {MAX_KEY} characters.")); }
    let called = text_arg(args, "name")?.map(|n| one_line(n, MAX_NAME));
    let name = text_arg(args, "agent")?;
    let definition = name.map(|name| crate::agent_files::definition(&info.project_id, name)).transpose()?;
    let mode = text_arg(args, "model")?.or_else(|| definition.as_ref().and_then(|d| d.model.as_deref()));
    let level = text_arg(args, "level")?.or_else(|| definition.as_ref().and_then(|d| d.level.as_deref()));
    let (mode, level) = job_model(&chat::models(), info.choice.as_ref(), mode, level)?;
    let same_definition = |j: &Job| j.definition.as_ref().map(|d| d.name.as_str()) == name;
    let configured = worker_relay_configured();
    let proposed = store::read_chat(&info.chat, |c| c.input.proposes_agents()) == Some(true);
    let mut g = JOBS.lock().unwrap();
    // The same call again (Gemini retries, or the model repeats itself) is the same job.
    let same = g.list.iter().position(|j| j.parent == info.chat && match (&key, &j.key) {
        (Some(k), Some(jk)) => k == jk,
        (None, None) => j.turn == turn && j.brief == brief && j.mode == mode && j.level == level && same_definition(j),
        _ => false,
    });
    if let Some(i) = same {
        let j = &g.list[i];
        if j.brief != brief || !same_definition(j) { return Err(format!("key \"{}\" was used for another brief or definition in this chat. Use a new key.", key.unwrap_or_default())); }
        // A paused one goes on when the user says so, not when Gemini asks again.
        if j.status != Status::Interrupted || !j.restartable || j.sent || j.paused {
            return Ok(json!({ "agent": describe(j, true), "summary": format!("{} (already started)", j.handle) }));
        }
    }
    if !configured {
        return Err(NOT_SET_UP.into());
    }
    if proposed { return Err("The list of subagents you proposed waits for the user, and no other starts before they answered it. End your reply now, or propose a new list in its place.".into()); }
    if g.list.iter().filter(|j| j.parent == info.chat && j.status.active()).count() >= MAX_ACTIVE {
        return Err(format!("This chat already has {MAX_ACTIVE} subagents queued or running. Wait for some to finish (wait_agent)."));
    }
    if let Some(i) = same {
        let j = &mut g.list[i];
        // Restarted before it reached Gemini: it may run now.
        let before = j.clone();
        j.restartable = false;
        j.permission = info.permission;
        j.status = Status::Queued;
        (j.error, j.finished, j.told, j.noted, j.turn, j.mode, j.level) = (None, None, false, false, turn, mode, level);
        j.asked = Some(info.config.clone());
        let out = json!({ "agent": describe(j, false), "summary": format!("{} queued again", j.handle) });
        if let Err(e) = save(&g) {
            g.list[i] = before;
            return Err(e);
        }
        emit(&g.list[i]);
        wake();
        return Ok(out);
    }
    let after = order::after_arg(args, &g, &info.chat)?;
    let definition = name.zip(definition).map(|(name, d)| SelectedAgent { name: name.into(), body: d.body, tools: d.tools });
    let job = Job { key, name: called, definition, mode, level, after, held: g.held.contains(&info.chat), turn, asked: Some(info.config.clone()),
                    reads_only: args["reads_only"] == true, ..Job::queued(format!("agent-{}", g.next_number(&info.chat)), &info.chat, &info.project_id, brief, info.permission) };
    let ahead = g.list.iter().filter(|j| j.status == Status::Queued).count();
    g.add(vec![job.clone()])?;
    drop(g);
    log::add(format!("agents: {} queued for chat {}", job.handle, job.parent));
    emit(&job);
    wake();
    let summary = format!("{} queued", job.handle);
    Ok(json!({ "agent": describe(&job, false), "queued_before_it": ahead, "summary": summary,
               "next": if crate::api::settings().wake_chats {
                   "It runs in its own Gemini chat. When you have nothing else to do now, end your reply: the app sends you its answer when it is done, and the user can go on writing here. Only when this reply needs the answer, and it takes a minute or two, call wait_agent."
               } else { "It runs in its own Gemini chat. Call wait_agent with its handle for progress and its answer." } }))
}

/// A provisioned entry can be linked when a queued job first needs it.
fn worker_relay_configured() -> bool {
    let Some(app) = chat::app() else { return true }; // unit tests
    let n = crate::api::subagents();
    let state = tauri::Manager::state::<crate::server::Shared>(&app);
    let g = state.lock().unwrap();
    (1..=n).any(|i| g.saved.entry(i).relay.is_some())
}

fn wait_deadline(now: Instant, deadline: Instant, requested_ms: u64) -> Instant {
    (now + Duration::from_millis(requested_ms.min(WAIT_MAX_MS)))
        .min(deadline.checked_sub(Duration::from_secs(2)).unwrap_or(deadline))
}

async fn wait(info: &chat::RunInfo, turn: u64, deadline: Instant, args: &Value) -> Result<Value, String> {
    let asked: Option<Vec<String>> = match &args["handles"] {
        Value::Null => None,
        Value::Array(a) => Some(a.iter().map(|h| h.as_str().map(str::to_string).ok_or("handles must be text.")).collect::<Result<_, _>>()?),
        Value::String(s) => Some(vec![s.clone()]),
        _ => return Err("handles must be a list of handles.".into()),
    };
    let cursor = args.get("cursor").map(|v| v.as_object().filter(|o| o.values().all(|n| n.as_u64().is_some()))
        .ok_or("cursor must map handles to nonnegative step counts.")).transpose()?;
    let ms = match &args["timeout_ms"] {
        Value::Null => WAIT_DEFAULT_MS,
        v => v.as_u64().ok_or("timeout_ms must be a whole number.")?,
    };
    // Answer 2 s before Gemini's time for the call runs out.
    let until = wait_deadline(Instant::now(), deadline, ms);
    let handles: Vec<String> = {
        let g = JOBS.lock().unwrap();
        let mine: Vec<&Job> = g.list.iter().filter(|j| j.parent == info.chat).collect();
        match asked {
            Some(h) => {
                if let Some(bad) = h.iter().find(|h| !mine.iter().any(|j| &j.handle == *h)) {
                    let known = mine.iter().map(|j| j.handle.as_str()).collect::<Vec<_>>().join(", ");
                    return Err(format!("No subagent {bad} in this chat.{}", if known.is_empty() { String::new() } else { format!(" Its subagents: {known}.") }));
                }
                h
            }
            // Everything still to hear about.
            None => mine.iter().filter(|j| j.status.active() || !j.told).map(|j| j.handle.clone()).collect(),
        }
    };
    if handles.is_empty() {
        let read = JOBS.lock().unwrap().list.iter().filter(|j| j.parent == info.chat).map(|j| j.handle.clone()).collect::<Vec<_>>().join(", ");
        let again = if read.is_empty() { String::new() } else { format!(" Name a handle to read its answer again: {read}.") };
        return Ok(json!({ "agents": [], "summary": "no subagents running", "note": format!("No subagent is running or unread in this chat.{again}") }));
    }
    // Back at once with a result not read yet; else when one of them finishes, or all are done.
    loop {
        // Registered before looking, so a change between the look and the select is not missed.
        let changed = CHANGED.notified();
        let stop = chat::STOP_SIGNAL.notified();
        tokio::pin!(changed, stop);
        changed.as_mut().enable();
        stop.as_mut().enable();
        let ready = {
            let g = JOBS.lock().unwrap();
            let jobs: Vec<&Job> = g.list.iter().filter(|j| j.parent == info.chat && handles.contains(&j.handle)).collect();
            jobs.iter().any(|j| !j.status.active() && !j.told) || jobs.iter().all(|j| !order::goes_on(&g, j))
        };
        let stopped = chat::run_info(turn).is_none_or(|r| r.stop);
        if stopped { return Err("The parent reply stopped waiting.".into()); }
        if ready || Instant::now() >= until { break; }
        tokio::select! {
            _ = changed => {}
            _ = stop => {}
            _ = tokio::time::sleep_until(until.into()) => {}
        }
    }
    Ok(wait_result(&info.chat, &handles, cursor))
}

fn wait_result(parent: &str, handles: &[String], cursor: Option<&serde_json::Map<String, Value>>) -> Value {
    let mut g = JOBS.lock().unwrap();
    let mut out = vec![];
    let mut next = json!({});
    let mut bytes_left = WAIT_RESULT_BYTES;
    let mut changed = false;
    // Prefer unread results so a repeated wait can fetch the rest of a large batch.
    let mut jobs: Vec<_> = g.list.iter_mut().filter(|j| j.parent == parent && handles.contains(&j.handle)).collect();
    jobs.sort_by_key(|j| j.told);
    for j in jobs {
        let mut v = describe(j, false);
        if let Some(result) = &j.result {
            let bytes = serde_json::to_string(result).unwrap().len();
            if bytes > bytes_left {
                v["note"] = json!("Result deferred to fit this reply. Wait again with this handle.");
                out.push(v);
                continue;
            }
            bytes_left -= bytes;
            v["result"] = json!(result);
        }
        if matches!(j.status, Status::Done | Status::Failed) { v["recorded"] = json!(recorded(j)); }
        if !j.status.active() && !j.told { j.told = true; changed = true; }
        if j.told { crate::shell::untell(parent, &news_id(&j.id)); }
        let since = cursor.and_then(|c| c.get(&j.handle)).and_then(Value::as_u64).unwrap_or(0);
        let oldest = u64::from(j.steps).saturating_sub(j.recent.len() as u64);
        if v.get("recent_steps").is_some() {
            v["recent_steps"] = json!(j.recent.iter().skip(since.saturating_sub(oldest).min(j.recent.len() as u64) as usize).collect::<Vec<_>>());
            v["steps_omitted"] = json!(oldest.saturating_sub(since));
        }
        next[&j.handle] = json!(j.steps);
        out.push(v);
    }
    if changed { let _ = save(&g); } // `told` only saves a repeated answer; the shared store reports failures
    let running: Vec<&str> = g.list.iter().filter(|j| j.parent == parent && handles.contains(&j.handle) && order::goes_on(&g, j)).map(|j| j.handle.as_str()).collect();
    let summary = out.iter().map(|a| format!("{} {}", a["handle"].as_str().unwrap_or(""), a["status"].as_str().unwrap_or(""))).collect::<Vec<_>>().join(", ");
    let mut v = json!({ "agents": out, "summary": summary, "cursor": next });
    if !running.is_empty() { v["note"] = json!(format!("Still running: {}. Call wait_agent again to keep waiting.", running.join(", "))); }
    v
}

/// Cancel `handle` of chat `parent`: a queued job at once, a running one by stopping its turn.
/// Repeatable; a finished job stays as it is.
pub fn cancel(parent: &str, handle: &str) -> Result<Value, String> {
    let (running, saved) = {
        let mut g = JOBS.lock().unwrap();
        let i = g.list.iter().position(|j| j.parent == parent && j.handle == handle).ok_or_else(|| format!("No subagent {handle} in this chat."))?;
        let j = &mut g.list[i];
        match j.status {
            Status::Queued => {
                j.status = Status::Cancelled;
                j.finished = Some(store::now());
                let out = json!({ "agent": describe(j, false), "summary": format!("{handle} cancelled") });
                order::let_go(&mut g, parent);
                let saved = save(&g);
                emit(&g.list[i]);
                saved?;
                return Ok(out);
            }
            Status::Running => {
                j.cancel = true;
                let id = j.id.clone();
                (id, save(&g))
            }
            // Paused by the user, it still waits to go on.
            Status::Interrupted if j.paused => {
                (j.status, j.paused, j.error) = (Status::Cancelled, false, None);
                let out = json!({ "agent": describe(j, false), "summary": format!("{handle} cancelled") });
                order::let_go(&mut g, parent);
                let saved = save(&g);
                emit(&g.list[i]);
                saved?;
                return Ok(out);
            }
            _ => return Ok(json!({ "agent": describe(j, true), "summary": format!("{handle} already finished") })),
        }
    };
    chat::stop_worker(&running);
    saved?;
    Ok(json!({ "summary": format!("{handle} is stopping"), "note": "Its reply is being stopped. wait_agent shows it as cancelled once it has." }))
}

/// Stop one subagent of `parent`, or all of them (the UI's Stop one / Stop all).
#[tauri::command]
pub fn agents_cancel(webview: tauri::Webview, chat: String, handle: Option<String>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    stop(&chat, handle.as_deref())
}

/// Not under the run lock: a running one is stopped with it.
pub(crate) fn stop(chat: &str, handle: Option<&str>) -> Result<(), String> {
    let handles: Vec<String> = JOBS.lock().unwrap().list.iter()
        .filter(|j| j.parent == chat && (j.status.active() || j.paused) && handle.is_none_or(|h| h == j.handle))
        .map(|j| j.handle.clone()).collect();
    for h in handles { cancel(chat, &h)?; }
    Ok(())
}

/// A chat's subagents, oldest first, with their results.
#[tauri::command]
pub fn agents_list(webview: tauri::Webview, chat: String) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    Ok(listed(&chat))
}

pub(crate) fn listed(chat: &str) -> Value {
    let g = JOBS.lock().unwrap();
    json!(g.list.iter().filter(|j| j.parent == chat).map(|j| {
        let mut v = seen(j, true);
        v["chat"] = json!(j.chat);
        v
    }).collect::<Vec<_>>())
}

/// Drop the jobs `pred` matches (their chat or project was deleted). Called under the run lock
/// (`chat::while_idle`), with none of them running, so it never calls into `chat`.
pub fn forget(pred: impl Fn(&Job) -> bool) {
    let mut g = JOBS.lock().unwrap();
    let n = g.list.len();
    let gone: Vec<String> = g.list.iter().filter(|j| pred(j)).map(|j| j.parent.clone()).collect();
    g.list.retain(|j| !pred(j));
    for p in &gone { g.next.remove(p); g.held.remove(p); }
    if g.list.len() != n { let _ = save(&g); }
}

/// The subagents' records of a deleted chat, for its bin file (chat/bin.rs).
#[derive(Clone, Default, Serialize, Deserialize)]
pub(crate) struct Kept {
    jobs: Vec<Job>,
    next: Option<u32>,
}

impl Kept {
    /// The records of chat `old` for its copy `parent` in another history (portable.rs), whose subagents'
    /// chats are called `chats`: what they said, and nothing that could start again or allow a step.
    pub(crate) fn portable(self, old: &str, parent: &str, chats: &HashMap<String, String>) -> Self {
        let jobs = self.jobs.into_iter().filter(|j| j.parent == old).take(MAX_JOBS).map(|j| Job {
            id: store::new_id(), parent: parent.into(), project: String::new(), key: None, definition: None, permission: Permission::Plan,
            chat: j.chat.and_then(|c| chats.get(&c).cloned()), result: j.result.map(cut), sent: true, restartable: false, told: true, noted: true, ..j
        }).collect();
        Self { jobs, next: self.next }
    }

    pub(crate) fn len(&self) -> usize { self.jobs.len() }
}

/// The records of those of `parents` that have any.
pub(crate) fn kept(parents: &[String]) -> Vec<(String, Kept)> {
    let g = JOBS.lock().unwrap();
    parents.iter().map(|p| (p.clone(), Kept { jobs: g.list.iter().filter(|j| j.parent == *p).cloned().collect(), next: g.next.get(p).copied() }))
        .filter(|(_, kept)| !kept.jobs.is_empty() || kept.next.is_some()).collect()
}

/// The chat came back, in `project`: its subagents' records come back with it, none of them running.
pub(crate) fn put_back(parent: &str, project: &str, kept: &Kept) {
    let mut g = JOBS.lock().unwrap();
    let mut jobs: Vec<Job> = kept.jobs.iter().filter(|j| j.parent == parent).cloned().map(|j| Job { project: project.into(), ..j }).collect();
    interrupt(&mut jobs, &BTreeSet::new());
    if jobs.is_empty() && kept.next.is_none() { return; }
    g.list.retain(|j| !jobs.iter().any(|new| new.id == j.id));
    // They are older than what runs now, so they are the first to make room again.
    g.list.splice(0..0, jobs);
    if let Some(next) = kept.next { g.next.entry(parent.into()).or_insert(next); }
    if let Err(e) = save(&g) { log::add(format!("agents: a chat's subagents came back but are not saved yet ({e})")); }
}

/// A tool step of a running subagent, for its progress.
pub fn progress(job: &str, ev: &Value) {
    let mut g = JOBS.lock().unwrap();
    let Some(j) = g.list.iter_mut().find(|j| j.id == job) else { return };
    j.steps += 1;
    let name: String = ev["name"].as_str().unwrap_or("").chars().take(80).collect();
    let files = (matches!(ev["name"].as_str(), Some("edit_file" | "edit_many_files")) && ev["args"]["files"].is_array()).then(|| crate::tools::changes::names(&ev["args"]));
    let moved = (ev["name"] == "move_file").then(|| {
        match (ev["args"]["from"].as_str(), ev["args"]["to"].as_str()) {
            (Some(from), Some(to)) => Some(format!("{from} -> {to}")),
            _ => None,
        }
    }).flatten();
    let what = files.as_deref().or(moved.as_deref()).or_else(|| ["path", "cmd"].iter().find_map(|k| ev["args"][*k].as_str())).map(|s| {
        let s: String = s.chars().take(60).collect();
        format!(" {s}")
    }).unwrap_or_default();
    let ok = if ev["ok"] == true { "" } else { " (failed)" };
    let summary: String = ev["summary"].as_str().unwrap_or("").chars().take(160).collect();
    for link in chat::pulls_of(ev) { if !j.pulls.contains(&link) { j.pulls.push(link); } }
    j.recent.push(format!("{name}{what}: {summary}{ok}"));
    if j.recent.len() > RECENT { j.recent.remove(0); }
    emit(j);
}

pub(crate) fn one_line(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= most { line } else { line.chars().take(most - 1).chain(['…']).collect() }
}

/// What the app itself knows of a subagent's work, for the chat that asked for it.
fn recorded(j: &Job) -> String {
    const SHOWN: usize = 40;
    let files = if j.files.is_empty() { "no file was created or changed with the file tools".into() } else {
        let more = j.files.len().saturating_sub(SHOWN);
        format!("files created or changed with the file tools: {}{}", j.files.iter().take(SHOWN).map(String::as_str).collect::<Vec<_>>().join(", "),
            if more > 0 { format!(" and {more} more") } else { String::new() })
    };
    let mut text = format!("Recorded by the app: {} tool steps; {files}. Where its answer says something else, this record is right.", j.steps);
    if let Some(copy) = copy::recorded(j) { text.push_str(&format!("\n{copy}")); }
    if !j.pulls.is_empty() { text.push_str(&format!("\nPull requests it worked on: {}", j.pulls.iter().map(|p| p.url()).collect::<Vec<_>>().join(" "))); }
    if !j.heard.is_empty() {
        let newest = &j.heard[j.heard.len().saturating_sub(5)..];
        text.push_str(&format!("\nThe user wrote to it directly, and that counts more than the task you gave it: {}", newest.iter().map(|w| format!("\"{}\"", one_line(w, 300))).collect::<Vec<_>>().join(" ")));
    }
    text
}

/// The name of a job's news in the chat's list of what Gemini has not read (shell.rs `tell`).
const NEWS: &str = "subagent-";
fn news_id(job: &str) -> String { format!("{NEWS}{job}") }

/// Tell the parent chat that `j` finished: a reply that runs there hears of it with its next step, and otherwise
/// it starts the chat's next message (chat/wake.rs). One that somebody stopped has no news.
///
/// Its answer comes with what the app recorded: a subagent can report wrongly what it did.
fn report(j: &mut Job, root: Option<&std::path::Path>, others_work: bool, left_behind: &str) {
    let (Some(root), Status::Done | Status::Failed) = (root, j.status) else { return };
    let name = j.name.clone().unwrap_or_else(|| one_line(&title(&j.brief), MAX_NAME));
    let took = crate::shell::ran(Duration::from_millis(j.finished.unwrap_or(0).saturating_sub(j.started.unwrap_or(j.created))));
    let result = j.result.as_deref().unwrap_or("");
    let long = result.chars().count() > MAX_NEWS;
    let (line, ended) = if j.status == Status::Done { (format!("{name} is done after {took}."), "finished".into()) }
        else { (format!("{name} failed after {took}."), format!("failed: {}", j.error.as_deref().unwrap_or("unknown reason"))) };
    let mut text = format!("Subagent {} ({name}) {ended}\n{}", j.handle, recorded(j));
    if !result.is_empty() {
        text.push_str(&format!("\nIts answer:\n{}", result.chars().take(MAX_NEWS).collect::<String>()));
        if long { text.push_str(&format!("\n[Cut here. wait_agent with {} has the whole answer.]", j.handle)); }
    }
    if j.status == Status::Failed { text.push_str(left_behind); }
    let news = chat::wake::News { text: line, ask: "Tell the user in a line or two what the subagents found or changed.".into(), ..Default::default() };
    let after = others_work.then(|| tokio::time::Instant::now() + WAIT_FOR_OTHERS);
    if !others_work { crate::shell::tell_now(&j.parent); }
    crate::shell::tell_after(&j.parent, root, &news_id(&j.id), text, Some(news), j.asked.clone().unwrap_or_default(), after);
}

/// Gemini read this news (`shell::Completions`).
pub(crate) fn heard<'a>(ids: impl Iterator<Item = &'a str>) {
    let ids: Vec<&str> = ids.filter_map(|id| id.strip_prefix(NEWS)).collect();
    if ids.is_empty() { return; }
    let mut g = JOBS.lock().unwrap();
    for j in g.list.iter_mut().filter(|j| ids.contains(&j.id.as_str())) {
        j.noted = true;
        j.told |= j.result.as_ref().is_none_or(|r| r.chars().count() <= MAX_NEWS);
    }
    let _ = save(&g); // only keeps the news from being repeated after a restart
}

/// How many subagents of each chat work or wait their turn.
pub(crate) fn at_work() -> BTreeMap<String, usize> {
    let mut all = BTreeMap::new();
    let g = JOBS.lock().unwrap();
    for j in g.list.iter().filter(|j| order::goes_on(&g, j) && !j.paused) { *all.entry(j.parent.clone()).or_default() += 1; }
    all
}

/// The chats that still wait for a subagent, also for one that is paused.
pub(crate) fn parents() -> BTreeSet<String> {
    let g = JOBS.lock().unwrap();
    g.list.iter().filter(|j| order::goes_on(&g, j) || j.paused).map(|j| j.parent.clone()).collect()
}

/// Queue `j` again, to go on in its own chat. `now`: the parent chat's mode.
fn again(j: &mut Job, now: Option<Permission>) {
    // As the chat is set now, and never with more than it had.
    let mode = now.filter(|p| p.rank() < j.permission.rank()).unwrap_or(j.permission);
    j.permission = crate::connected::resumed_mode(&j.parent, mode);
    (j.status, j.error, j.result, j.finished, j.told, j.noted) = (Status::Queued, None, None, None, false, false);
    (j.turn, j.cancel, j.restartable, j.again, j.paused, j.held, j.looked) = (0, false, false, true, false, false, false);
    (j.idle, j.rest, j.started, j.sent_back) = (0, None, None, 0);
    // One from before the app kept how its chat was asked.
    if j.asked.is_none() { j.asked = Some(chat::interaction::Config::of(j.mode.clone(), j.level.clone(), now)); }
}

/// Go on with a subagent that the app's end or an error interrupted: in its own chat, which knows what it did.
/// The user does this, or the start after a crash ([`resume`]).
fn go_on(parent: &str, handle: &str) -> Result<(), String> {
    if !worker_relay_configured() { return Err("Subagents need the stable address with its subagent entries. Set it up in Settings, Connection.".into()); }
    // A chat of another app starts careful here, whatever mode its user chose there (as for wake.rs).
    let now = store::chat(parent).ok_or("That chat no longer exists.")?.permission.filter(|p| *p != Permission::Ask || !crate::connected::has(parent));
    let mut g = JOBS.lock().unwrap();
    if g.list.iter().filter(|j| j.parent == parent && j.status.active()).count() >= MAX_ACTIVE {
        return Err(format!("This chat already has {MAX_ACTIVE} subagents queued or running. Wait for some to finish."));
    }
    let i = g.list.iter().position(|j| j.parent == parent && j.handle == handle).ok_or_else(|| format!("No subagent {handle} in this chat."))?;
    let before = g.list[i].clone();
    if !matches!(before.status, Status::Interrupted | Status::Failed) { return Err("This subagent does not wait to go on.".into()); }
    again(&mut g.list[i], now);
    if let Err(e) = save(&g) { g.list[i] = before; return Err(e); }
    crate::shell::untell(parent, &news_id(&before.id));
    emit(&g.list[i]);
    wake();
    Ok(())
}

/// The app ended while these worked, and the user did not end it (chat/journal.rs). One with an unclear message waits
/// for them.
pub(crate) fn resume(ids: &[String]) {
    let found: Vec<_> = JOBS.lock().unwrap().list.iter().filter(|j| ids.contains(&j.id) && j.status == Status::Interrupted && !j.paused)
        .map(|j| (j.parent.clone(), j.handle.clone(), j.chat.clone())).collect();
    for (parent, handle, chat) in found {
        if chat.and_then(|id| store::chat(&id)).is_some_and(|c| chat::receipt::unresolved(&c).is_some()) { continue; }
        if let Err(e) = go_on(&parent, &handle) { log::add(format!("agents: {handle} does not go on after the start ({e})")); }
    }
}

/// How the subagents of `chat` that worked since then stand, for the run report.
pub(crate) fn ended_since(chat: &str, since: u64) -> Option<String> {
    let g = JOBS.lock().unwrap();
    let mine: Vec<_> = g.list.iter().filter(|j| j.parent == chat && j.started.is_some_and(|at| at >= since)).collect();
    let done = mine.iter().filter(|j| j.status == Status::Done).count();
    let rest = mine.len() - done;
    match (done, rest) {
        (0, 0) => None,
        (_, 0) => Some(format!("{done} subagent{} done.", if done == 1 { "" } else { "s" })),
        _ => Some(format!("{} subagents: {done} done, {rest} not.", mine.len())),
    }
}

/// Those at work, for the next start.
pub(crate) fn active() -> Vec<String> { JOBS.lock().unwrap().list.iter().filter(|j| j.status.active()).map(|j| j.id.clone()).collect() }

/// The subagents of `chat` that only the user can let go on, or whose changes only they can take, each with a line that
/// says so. One they answered about before is not among them.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn unfinished(chat: &str) -> Vec<(String, String)> {
    JOBS.lock().unwrap().list.iter().filter(|j| j.parent == chat && !j.status.active() && !j.paused && !j.looked).filter_map(|j| {
        let name = j.name.clone().unwrap_or_else(|| one_line(&title(&j.brief), MAX_NAME));
        let line = match (j.status, copy::shown(j)) {
            (Status::Interrupted, _) => "was interrupted and can go on where it stopped.".into(),
            (Status::Failed, _) => format!("failed and can try to go on. {}", one_line(j.error.as_deref().unwrap_or_default(), 300)),
            (_, Some(crate::git::copies::State::Kept { why })) => format!("has changes that are still in its own copy and not in the project. {}", why.unwrap_or_default()),
            _ => return None,
        };
        Some((j.handle.clone(), format!("- **{name}** {}", line.trim_end())))
    }).collect()
}

/// The user's answer about these. Returns what did not work.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) async fn settle_unfinished(chat: &str, handles: &[String], yes: bool) -> Vec<String> {
    let mut trouble = vec![];
    for handle in handles {
        let stopped = {
            let mut g = JOBS.lock().unwrap();
            let Some(i) = g.list.iter().position(|j| j.parent == chat && j.handle == *handle) else { continue };
            g.list[i].looked = true;
            let _ = save(&g); // At worst they are asked once more.
            matches!(g.list[i].status, Status::Interrupted | Status::Failed)
        };
        if !yes { continue; }
        let done = if stopped { go_on(chat, handle) } else { copy::bring_back(chat, handle).await.map(|_| ()) };
        if let Err(e) = done { trouble.push(e); }
    }
    trouble
}

/// The folder a subagent works in.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn folder(chat: &str, handle: &str) -> Option<PathBuf> {
    let (project, own) = JOBS.lock().unwrap().list.iter().find(|j| j.parent == chat && j.handle == handle).map(|j| (j.project.clone(), j.chat.clone()))?;
    crate::files::workspace_root(&project, own.as_deref()).ok()
}

/// The user switched off going on after the usage limit: those that wait for the reset end now, as they would have
/// with the switch off.
pub(crate) fn limit_off() {
    let waiting: Vec<String> = JOBS.lock().unwrap().list.iter().filter(|j| j.status == Status::Queued && j.limited).map(|j| j.id.clone()).collect();
    for id in waiting {
        finished(&id, Outcome { blocks: Value::Null, error: Some(format!("{}it cut this subagent off.", chat::USAGE_LIMIT)), stopped: false, crashed: false, sent: true, seen: None }, None);
    }
}

#[tauri::command(async)]
pub fn agents_go_on(webview: tauri::Webview, chat: String, handle: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    go_on(&chat, &handle)
}

/// Replies in a row that may bring nothing new before a subagent ends unfinished.
const IDLE: u32 = 3;
/// How long it waits after an error, so that a passing one never becomes a burst of requests.
const REST: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_secs(60) };

/// What to do with a subagent whose reply ended by itself or with an error.
#[derive(Debug, PartialEq)]
enum Next { Done, GoesOn(u32), Unfinished }

/// Whether its task is finished, by its own record and never by its words. Gemini ends a reply after about ten
/// steps without any sign of it, and what it then writes can say anything. A subagent out of
/// steps cannot complete its plan, so an open plan, or none, means that it has to go on in a new reply, which has new
/// steps. Only replies that bring nothing new end that.
fn next(work: &chat::Work, failed: bool, idle: u32) -> Next {
    if !failed && work.open == Some(0) { return Next::Done; }
    // Asked for its plan and given new steps, it used none of them: its answer is all there is.
    if !failed && work.open.is_none() && !work.new && idle > 0 { return Next::Done; }
    let idle = if work.new && work.open.is_some_and(|open| open > 0) { 0 } else { idle + 1 };
    if idle < IDLE { Next::GoesOn(idle) } else { Next::Unfinished }
}

/// Where a subagent's own replies leave its task. `failed`: the last one ended with an error.
fn outlook(j: &Job, work: &chat::Work, failed: bool) -> Next {
    // One that may use no tool at all has no steps to run out of.
    let toolless = j.definition.as_ref().is_some_and(|d| d.tools.as_ref().is_some_and(Vec::is_empty));
    if toolless && !failed { Next::Done } else { next(work, failed, j.idle) }
}

/// Its type, for the user's hooks.
pub(crate) fn agent_name(job: &str) -> String {
    JOBS.lock().unwrap().list.iter().find(|j| j.id == job).and_then(|j| j.definition.as_ref()).map_or_else(|| "general".into(), |d| d.name.clone())
}

/// The user's SubagentStop hooks look at a result before the app takes it. Some: what they have against it.
pub(crate) async fn hooks_say(job: &str, scope: &crate::hooks::Scope, o: &Outcome) -> Option<String> {
    if o.error.is_some() || o.stopped || o.crashed { return None; }
    let work = store::glance(&scope.chat, |c| chat::work(&c.messages)).unwrap_or_default();
    let sent_back = JOBS.lock().unwrap().list.iter().find(|j| j.id == job)
        .filter(|j| !j.cancel && outlook(j, &work, false) == Next::Done).map(|j| j.sent_back)?;
    let ended = crate::hooks::Ended { status: "finished", answer: blocks_text(&o.blocks), sent_back };
    crate::hooks::subagent_stop(scope, &agent_name(job), &ended).await
}

/// Why a finished subagent has to go on: what the user's hooks have against its result, or its changes `clash` with the
/// project (copy.rs).
pub(crate) struct Back { pub text: String, pub clash: bool }

/// A subagent's turn ended: save its result before anyone can read that it finished.
pub(crate) fn finished(job: &str, o: Outcome, back: Option<Back>) {
    let mut deleted_chat = None;
    // A page that went away is no Stop: whoever waits for this subagent has to hear of it.
    let o = Outcome { error: o.error.or_else(|| o.crashed.then(|| "Gemini's page went away before it finished.".into())), ..o };
    let place = JOBS.lock().unwrap().list.iter().find(|j| j.id == job).map(|j| (j.project.clone(), j.parent.clone()));
    let own = JOBS.lock().unwrap().list.iter().find(|j| j.id == job).and_then(|j| j.chat.clone());
    let own = own.and_then(|c| store::chat(&c));
    let can = own.as_ref().is_some_and(chat::can_go_on);
    let work = own.as_ref().map(|c| chat::work(&c.messages)).unwrap_or_default();
    let answers = own.iter().flat_map(|c| c.messages.split_last().map_or(&[][..], |(_, earlier)| earlier)).filter(|m| m.role == "gemini" && m.error.is_none())
        .map(|m| blocks_text(&m.blocks)).filter(|t| !t.is_empty()).collect::<Vec<_>>().join("\n\n");
    let limit = o.error.as_deref().is_some_and(|e| e.starts_with(chat::USAGE_LIMIT));
    let goes_on = limit && can && crate::api::settings().go_on_after_limit;
    // A step of it may still wait for the user, whose answer is news of the same chat.
    let asks = place.as_ref().is_some_and(|(_, parent)| chat::late::chats().contains(parent));
    let root = place.and_then(|(project, parent)| crate::files::workspace_root(&project, Some(&parent)).ok());
    {
        let mut g = JOBS.lock().unwrap();
        let Some(i) = g.list.iter().position(|j| j.id == job) else { return }; // forgotten meanwhile
        let j = &mut g.list[i];
        if o.seen.is_some() { j.seen = o.seen; }
        j.sent |= o.sent;
        let next = outlook(j, &work, o.error.is_some());
        (j.files, j.heard, j.pulls) = (work.files, work.said, work.pulls);
        // Commands change files too: what came back from its copy is all of it.
        let came = j.copy.as_ref().and_then(|f| f.came.clone()).unwrap_or_default();
        for file in came { if !j.files.contains(&file) { j.files.push(file); } }
        let text = blocks_text(&o.blocks);
        let held = g.held.contains(&g.list[i].parent);
        let j = &mut g.list[i];
        match o.error {
            // Gemini refused it at the usage limit before any step ran: wait for the reset and try
            // again then, in a fresh chat (the refused one did nothing).
            Some(e) if !j.cancel && !o.stopped && !j.sent && e.starts_with(chat::USAGE_LIMIT) => {
                let model = j.mode.clone().unwrap_or_default();
                log::add(format!("agents: {} waits for {model}'s usage limit", j.handle));
                PAUSED.lock().unwrap().insert(model, Instant::now() + QUOTA_PAUSE);
                j.status = Status::Queued;
                j.waiting = Some(AT_LIMIT.into());
                deleted_chat = j.chat.take();
                // Its copy is as it was made: the next try starts in it.
                if let Some(copy) = own.as_ref().and_then(|c| store::own_copy(&c.id)) { crate::git::copies::ready::back(job, copy); }
            }
            // The limit cut it off at work: it goes on in its own chat after the reset, or when the user takes another
            // account, however often that happens. Only where no message of it is unclear.
            Some(_) if !j.cancel && !o.stopped && goes_on => {
                let model = j.mode.clone().unwrap_or_default();
                log::add(format!("agents: {} goes on after {model}'s usage limit", j.handle));
                PAUSED.lock().unwrap().insert(model, Instant::now() + QUOTA_PAUSE);
                (j.status, j.again, j.waiting, j.limited, j.started) = (Status::Queued, true, Some(AT_LIMIT.into()), true, None);
            }
            // The user paused it, and it stopped before its next step.
            _ if o.stopped && !j.cancel && held => {
                (j.status, j.paused, j.error) = (Status::Interrupted, true, Some(order::PAUSED_BY_USER.into()));
                j.result = (!text.is_empty()).then(|| cut(text));
            }
            // It has more to do, or an error came in between: it goes on in its own chat, with new steps.
            error if !j.cancel && !o.stopped && can && !limit && matches!(next, Next::GoesOn(_)) => {
                if let Next::GoesOn(idle) = next { j.idle = idle; }
                j.rest = error.as_ref().map(|_| Instant::now() + REST);
                log::add(format!("agents: {} goes on, {:?} plan steps open{}", j.handle, work.open, error.map(|e| format!(", after: {e}")).unwrap_or_default()));
                (j.status, j.again) = (Status::Queued, true);
            }
            error if o.stopped || j.cancel => {
                // Nobody continues a stopped subagent's chat: end the commands it left running.
                if let Some(c) = j.chat.clone() { tauri::async_runtime::spawn(async move { crate::shell::kill_owned(&c) }); }
                j.status = if j.cancel { Status::Cancelled } else { Status::Interrupted };
                if !j.cancel { j.error = Some(error.unwrap_or_else(|| "Stopped before it finished.".into())); }
                j.result = (!text.is_empty()).then(|| cut(text));
            }
            // The user wrote to it while it finished: it goes on with that.
            error if !j.said.is_empty() && can && !limit && (back.is_none() || error.is_some()) => {
                j.rest = error.as_ref().map(|_| Instant::now() + REST);
                (j.status, j.again, j.idle) = (Status::Queued, true, u32::from(next == Next::Done));
            }
            Some(e) => {
                if let Some(c) = j.chat.clone().filter(|_| o.crashed) { tauri::async_runtime::spawn(async move { crate::shell::kill_owned(&c) }); }
                j.status = Status::Failed;
                j.error = Some(e);
                j.result = (!text.is_empty()).then(|| cut(text));
            }
            None if next == Next::Unfinished && can => {
                j.status = Status::Failed;
                j.error = Some(match work.open {
                    Some(open) => format!("It stopped with {open} of {} plan steps open and got no further.", work.total),
                    None => "It never recorded that its task is finished.".into(),
                });
                j.result = Some(cut(text));
            }
            None if back.is_some() && can && j.sent_back < crate::hooks::SENT_BACK => {
                log::add(format!("agents: {} was sent back", j.handle));
                (j.status, j.again) = (Status::Queued, true);
                j.back = back.map(|b| if b.clash { b.text } else { format!("{SENT_BACK}\n\n{}", b.text) });
                j.sent_back += 1;
            }
            None => {
                j.status = Status::Done;
                // Without a plan the last reply can be a word about the ones before it, which have the answer.
                let mut text = if work.open.is_none() && !answers.is_empty() { answers + "\n\n" + &text } else { text };
                match back {
                    Some(b) if b.clash => copy::gave_up(j),
                    Some(b) => text.push_str(&format!("\n\n(From the app: the user's SubagentStop hook is still not satisfied with this result.)\n{}", b.text)),
                    None => {}
                }
                j.result = Some(cut(text));
            }
        }
        if !j.status.active() { j.finished = Some(store::now()); }
        log::add(format!("agents: {} {:?}{}", j.handle, j.status, if j.paused { " (paused)" } else { "" }));
        let parent = j.parent.clone();
        order::let_go(&mut g, &parent);
        if let Err(e) = save(&g) {
            g.list[i].status = Status::Failed;
            g.list[i].error = Some(e);
        }
        let turn = g.list[i].turn;
        // Only hold this finished report for siblings actively running or queued to run soon;
        // never stall 180 s waiting on a sibling that is paused by the user or waiting on a usage limit.
        let others = asks || g.list.iter().any(|j| j.parent == parent && j.turn == turn && order::goes_on(&g, j) && !j.held && j.waiting.as_deref() != Some(AT_LIMIT));
        let left_behind = order::left_behind(&g, &parent);
        report(&mut g.list[i], root.as_deref(), others, &left_behind);
        copy::after_end(&g.list[i]);
        emit(&g.list[i]);
    }
    if let Some(c) = deleted_chat {
        if let Err(e) = store::delete_chat(&c) { crate::log::add(format!("agents: could not delete chat ({e})")); }
    }
    wake();
}

fn cut(s: String) -> String {
    let n = s.chars().count();
    if n <= MAX_RESULT { return s; }
    format!("{}\n\n[The answer was cut here: {} more characters are in the subagent's chat.]", s.chars().take(MAX_RESULT).collect::<String>(), n - MAX_RESULT)
}

/// Gemini's reply blocks (chat.js `blocks`) as Markdown text.
pub fn blocks_text(blocks: &Value) -> String { write_blocks(blocks, false) }

/// The same with bold and italic words and tables that other apps draw as tables, for a person to read there.
pub fn blocks_markdown(blocks: &Value) -> String { write_blocks(blocks, true) }

fn write_blocks(blocks: &Value, styled: bool) -> String {
    let piece = |s: &Value| {
        let t = s["s"].as_str().unwrap_or("");
        if s.get("m").is_some() { format!("${t}$") }
        else if s.get("br").is_some() { "  \n".into() }
        else {
            let mut text = if s.get("code").is_some() { format!("`{t}`") } else { t.to_string() };
            // The marks hug the words: "** now**" is not bold, " **now**" is.
            for (key, mark, shown) in [("b", "**", styled), ("i", "*", styled), ("del", "~~", true)] {
                let core = text.trim();
                if !shown || s.get(key).is_none() || core.is_empty() { continue; }
                text = text.replacen(core, &format!("{mark}{core}{mark}"), 1);
            }
            text
        }
    };
    // A link runs over every piece that has its address, code and formulas too; an address that is
    // its own text stands alone (the UI's `inlineMarkdown` writes the same).
    let spans = |c: &Value| c.as_array().map_or(&[][..], Vec::as_slice).chunk_by(|a, b| a["href"].is_string() && a["href"] == b["href"]).map(|link| {
        let text = link.iter().map(piece).collect::<String>();
        match link[0]["href"].as_str() {
            Some(h) if link.len() > 1 || link[0]["s"].as_str() != Some(h) => format!("[{text}]({h})"),
            _ => text,
        }
    }).collect::<String>();
    // Bold pieces side by side read as one.
    let spans = |c: &Value| if styled { spans(c).replace("****", "") } else { spans(c) };
    let mut out = vec![];
    for b in blocks.as_array().into_iter().flatten() {
        out.push(match b["t"].as_str().unwrap_or("") {
            "p" => spans(&b["c"]),
            "h" => format!("{} {}", "#".repeat(b["l"].as_u64().unwrap_or(2).clamp(1, 6) as usize), spans(&b["c"])),
            "code" => format!("```{}\n{}\n```", b["lang"].as_str().unwrap_or(""), b["s"].as_str().unwrap_or("")),
            "math" => format!("$$\n{}\n$$", b["s"].as_str().unwrap_or("")),
            "quote" => if b["blocks"].is_array() { write_blocks(&b["blocks"], styled).lines().map(|l| format!("> {l}")).collect::<Vec<_>>().join("\n") } else { format!("> {}", spans(&b["c"])) },
            "hr" => "---".into(),
            // A question with its answers to choose from. Suggestions alone say nothing about the task.
            "next" => match b["message"].as_str().filter(|m| !m.is_empty()) {
                Some(message) => std::iter::once(message.to_owned()).chain(b["items"].as_array().into_iter().flatten().filter_map(|i| Some(format!("- {}", i["label"].as_str()?)))).collect::<Vec<_>>().join("\n"),
                None => continue,
            },
            // A nested list comes back indented under its item, so the Markdown keeps the outline.
            t @ ("ul" | "ol") => b["items"].as_array().into_iter().flatten().enumerate().map(|(i, item)| {
                let mark = if t == "ul" { "- ".to_string() } else { format!("{}. ", b["start"].as_u64().unwrap_or(1) + i as u64) };
                let mut line = format!("{mark}{}", spans(item));
                if b["subs"][i].is_array() {
                    let pad = " ".repeat(mark.len());
                    for l in write_blocks(&b["subs"][i], styled).lines().filter(|l| !l.is_empty()) { line += &format!("\n{pad}{l}"); }
                }
                line
            }).collect::<Vec<_>>().join("\n"),
            "table" => b["rows"].as_array().into_iter().flatten().enumerate().map(|(i, r)| {
                let cells: Vec<_> = r.as_array().into_iter().flatten().filter_map(Value::as_str).collect();
                // The line that makes the first row a head, without which it is no table elsewhere.
                format!("| {} |{}", cells.join(" | "), if styled && i == 0 { format!("\n|{}", " --- |".repeat(cells.len())) } else { String::new() })
            }).collect::<Vec<_>>().join("\n"),
            _ => continue,
        });
    }
    out.join("\n\n")
}

/// What Gemini in `parent` should know at the start of the user's next message: subagents that
/// finished unread, and those still queued or running. A fresh conversation also needs the status of workers already reported.
pub fn note_for(parent: &str, handoff: bool) -> (Option<String>, Vec<String>) {
    let proposed = store::chat(parent).is_some_and(|c| c.input.proposes_agents());
    let g = JOBS.lock().unwrap();
    let mut finished = vec![];
    let mut parts = vec![];
    if proposed { parts.push("the list you proposed still waits for the user's Start, and nothing of it runs".into()); }
    for j in g.list.iter().filter(|j| j.parent == parent) {
        if order::blocked(&g, j) {
            parts.push(format!("{} does not start, because work it comes after did not finish: it starts once the user lets that go on, or cancel it and start it again without after", j.handle));
        } else if j.status.active() {
            parts.push(format!("{} is still {}", j.handle, if j.held { "paused by the user" } else if j.status == Status::Queued { "queued" } else { "running" }));
        } else if j.paused {
            parts.push(format!("{} is paused by the user, who lets it go on", j.handle));
        } else if crate::shell::untold(parent, &news_id(&j.id)) {
            // Its news goes along with this message by itself.
        } else if handoff || (!j.told && !j.noted) {
            finished.push(j.id.clone());
            parts.push(format!("{} {}", j.handle, match j.status { Status::Done => "finished", Status::Failed => "failed",
                                                                     Status::Cancelled => "was cancelled", _ => "was interrupted" }));
        }
    }
    if parts.is_empty() { return (None, finished); }
    // The user wrote while they work, so this reply is for the message, not for waiting on them.
    let working = g.list.iter().any(|j| j.parent == parent && order::goes_on(&g, j));
    let beside = if working { " They work on beside this reply: wait for them only if the message below needs their answers." } else { "" };
    (Some(format!("(Progravity: subagents of this chat: {}. Read their answers with wait_agent before relying on them.{beside})", parts.join("; "))), finished)
}

pub(crate) fn recall_results(parent: &str) -> Vec<Job> {
    JOBS.lock().unwrap().list.iter().rev()
        .filter(|job| job.parent == parent && (job.result.is_some() || job.error.is_some()))
        .cloned().collect()
}

pub fn mark_noted(ids: &[String]) {
    if ids.is_empty() { return; }
    let mut g = JOBS.lock().unwrap();
    for j in g.list.iter_mut().filter(|j| ids.contains(&j.id)) { j.noted = true; }
    let _ = save(&g);
}

/// What a subagent is told along with its brief (its chat shows only the brief).
const PREAMBLE: &str = "(Progravity: you are a subagent. Another Gemini chat gave you the task below in the user's project. \
Work on it with the project tools attached to this message, then reply with what you found or changed; your reply goes back to that chat. \
You cannot start subagents or reach the user yourself: ask_user, step_for_you and exit_plan_mode work only in that chat. \
Run commands in the foreground and poll session_id with write_stdin. Leave background, watch, deep_research and media attachment to the parent. \
Settle ordinary choices from context and return a decision that is not yours to make as an open question. \
The app knows only by update_plan whether your task is finished. Call it first with the steps of the task and keep it current. \
When everything is done and checked, make update_plan with every step completed your last tool call, then reply. Never complete a step that is not done. \
One reply has only about ten rounds of tool calls, so send independent calls together in one round. \
If they run out, leave the open steps open and stop with one short line: the app lets you go on with new ones, and that chat gets \
only your last reply. Once every step is completed, that reply gives the whole result: what you found, the files you changed, the checks \
you ran with their results, and what is unfinished.)";

const GO_ON: &str = "Go on with your task from where it stopped. The app has no record that it is finished, and this reply has new tool calls. \
First call update_plan with all steps of the task and where each stands. Do not repeat steps that ran. \
When everything is done and checked, make update_plan with every step completed your last tool call, then answer for the whole task, not only for this reply: that chat gets this answer alone.";
/// For one whose result the user's own hook did not take.
const SENT_BACK: &str = "The user set up a hook that looks at your result, and it is not satisfied: what it says stands below. Settle that within your task. \
Then make update_plan with every step completed your last tool call and answer for the whole task, not only for this reply: that chat gets this answer alone.";
/// For a subagent that starts over in a new chat.
const TRIED: &str = "\n(An earlier try of this task was interrupted, and its chat cannot go on. Check which steps it already did before you repeat one.)";

fn worker_instructions(definition: Option<&SelectedAgent>) -> String {
    let mut note = PREAMBLE.to_owned();
    if let Some(d) = definition {
        if let Some(tools) = &d.tools {
            let allowed = if tools.is_empty() { "none".into() } else { tools.join(", ") + if tools.iter().any(|t| t == "update_plan") { "" } else { ", update_plan" } };
            note.push_str(&format!("\nThis subagent can use only these project tools, subject to the current mode: {allowed}."));
        }
        note.push_str(&format!("\n\nSubagent instructions ({}):\n{}", d.name, d.body));
    }
    note
}

#[test]
fn worker_prompt_names_only_the_configured_tools() {
    let mut d = SelectedAgent { name: "reader".into(), body: "Inspect the change.".into(), tools: Some(vec!["read_file".into()]) };
    assert!(worker_instructions(Some(&d)).contains("current mode: read_file, update_plan."));
    d.tools = Some(vec![]);
    assert!(worker_instructions(Some(&d)).contains("current mode: none."));
    d.tools = None;
    assert!(!worker_instructions(Some(&d)).contains("only these"));
    assert_eq!(worker_instructions(None), PREAMBLE);
    assert!(PREAMBLE.contains("poll session_id with write_stdin") && PREAMBLE.contains("Leave background, watch, deep_research"));
    // It has no way to ask the user, so nothing it is told may send it there.
    assert!(PREAMBLE.contains("ask_user, step_for_you and exit_plan_mode work only in that chat"));
}

/// Free physical memory in MB (None where it cannot be read).
fn free_mb() -> Option<u64> {
    #[cfg(windows)]
    {
        use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
        let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe { GlobalMemoryStatusEx(&mut m) }.ok().map(|_| m.ullAvailPhys >> 20)
    }
    #[cfg(not(windows))]
    None
}

/// Start what can start: the oldest queued jobs first, each on a free subagent page, unless its
/// model is paused at its usage limit, the connection is down or memory is short.
fn dispatch(app: &AppHandle) {
    let n = crate::api::subagents();
    let queued: Vec<Job> = JOBS.lock().unwrap().list.iter().filter(|j| j.status == Status::Queued).cloned().collect();
    for job in queued {
        let turn = order::turn_of(&JOBS.lock().unwrap(), &job);
        match turn {
            order::Turn::Now => {}
            order::Turn::Waits(why) => { set_waiting(&job.id, why); continue; }
            order::Turn::Never(why) => { drop_queued(&job.id, why); continue; }
        }
        let model = job.mode.clone().unwrap_or_default();
        let paused = {
            let mut p = PAUSED.lock().unwrap();
            p.retain(|_, until| Instant::now() < *until);
            p.contains_key(&model)
        };
        let why = if paused || chat::interaction::holding() {
            Some(AT_LIMIT.into())
        } else if job.rest.is_some_and(|until| Instant::now() < until) {
            Some("Going on in a minute, after an error.".into())
        } else if crate::connect::current() != "connected" {
            Some("Waiting for Gemini to connect.".into())
        } else {
            free_mb().filter(|mb| *mb < MIN_FREE_MB)
                .map(|mb| format!("Waiting for memory: {mb} MB free, a subagent page needs about {MIN_FREE_MB} MB."))
        };
        if let Some(why) = why {
            set_waiting(&job.id, why);
            continue;
        }
        let said = words::waiting(&job).filter(|_| job.back.is_none());
        // An interrupted one goes on in its own chat, unless nobody knows whether its message arrived there.
        let own = job.chat.as_deref().filter(|_| job.again).and_then(store::chat).filter(chat::can_go_on).map(|c| c.id);
        let (copy, shared) = match copy::place(&job, own.is_some(), n) {
            copy::Place::Project(shared) => (None, shared),
            copy::Place::Copy(copy) => (Some(copy), None),
            copy::Place::Wait(why) => { set_waiting(&job.id, why); continue; }
        };
        let worker = Worker { copy: copy.clone(), job: job.id.clone(), handle: job.handle.clone(), parent: job.parent.clone(), said: said.as_ref().map_or(0, |(_, n)| *n),
            tools: job.definition.as_ref().and_then(|definition| definition.tools.clone()) };
        let text = match (&job.back, &said) {
            (Some(back), _) => back.clone(),
            (None, Some((words, _))) if own.is_some() => words.clone(),
            (None, Some((words, _))) => format!("{}\n\nThe user adds:\n{words}", job.brief),
            (None, None) if own.is_some() => GO_ON.into(),
            (None, None) => job.brief.clone(),
        };
        let t = NewTurn { chat: own.clone(), project: job.project.clone(), text, files: vec![], media: vec![], mode: job.mode.clone(),
                          level: job.level.clone(), permission: job.permission, worker: Some(worker), confirmed_media: None, resend: None };
        match chat::start_turn(app, t, Pick::Worker(n)) {
            Ok(started) => {
                let came_back = copy.is_none() && job.copy.as_ref().is_some_and(|f| f.came.is_some());
                copy::started(&job.id, shared);
                let mut note = worker_instructions(job.definition.as_ref());
                if job.reads_only { note.push_str("\n("); note.push_str(copy::ONLY_READS); note.push(')'); }
                if let Some(copy) = &copy { note.push_str(&copy::told(copy)); } else if own.is_some() && came_back { note.push_str(copy::BACK); }
                if job.again && own.is_none() && job.sent { note.push_str(TRIED); }
                if own.is_none() { note.push_str(&order::earlier(&job).unwrap_or_default()); }
                if own.is_some() && said.is_some() { note.push_str(words::FROM_USER); }
                crate::chat::spawn_turn(chat::drive(app.clone(), started, Some(note)));
                // The message box shows whether a message can go out beside the subagents that work now.
                chat::interaction::queue_changed(app);
            }
            Err(Refused::Wait(why)) => set_waiting(&job.id, why),
            // Its parent chat hears of it as of any that failed.
            Err(Refused::Fail(e)) => if JOBS.lock().unwrap().list.iter().any(|j| j.id == job.id && j.status == Status::Queued) {
                finished(&job.id, Outcome { blocks: Value::Null, error: Some(e), stopped: false, sent: false, crashed: false, seen: None }, None);
            },
        }
    }
    copy::tidy();
}

/// A dispatcher snapshot may precede a change to the parent's permission, or the user's Pause.
pub fn queued_with(id: &str, permission: Permission) -> bool {
    let g = JOBS.lock().unwrap();
    g.list.iter().any(|j| j.id == id && j.status == Status::Queued && j.permission == permission && !g.held.contains(&j.parent))
}

/// Never restore a worker's former authority just because its parent finished first.
pub fn restrict(parent: &str, permission: Permission) {
    let mut g = JOBS.lock().unwrap();
    // Queued jobs never resume across restart without a new parent authorization.
    for j in g.list.iter_mut().filter(|j| j.parent == parent && j.status.active() && j.permission.rank() > permission.rank()) {
        j.permission = permission;
    }
}

/// Called under RUN. Cancellation and deletion cannot slip between creating the chat,
/// persisting the running marker and registering the turn. `said`: how many of the user's messages the turn starts with.
pub fn claim<T>(id: &str, said: usize, create: impl FnOnce() -> Result<(String, T), String>) -> Result<(String, T), String> {
    let mut g = JOBS.lock().unwrap();
    let i = g.list.iter().position(|j| j.id == id && j.status == Status::Queued)
        .ok_or("This subagent is no longer queued.")?;
    let (chat, files) = create()?;
    let before = g.list[i].chat.replace(chat.clone());
    g.list[i].status = Status::Running;
    g.list[i].started.get_or_insert(store::now());
    let back = g.list[i].back.take();
    let unread = g.list[i].said.clone();
    g.list[i].said.drain(..said.min(unread.len()));
    (g.list[i].waiting, g.list[i].limited) = (None, false);
    if let Err(e) = save(&g) {
        (g.list[i].status, g.list[i].back, g.list[i].said) = (Status::Queued, back, unread);
        let new = before.as_ref() != Some(&chat);
        g.list[i].chat = before;
        // On a full disk this fails too: the empty chat then stays, and the app goes on.
        if !new { return Err(e); }
        if let Err(left) = store::delete_chat(&chat) { log::add(format!("agents: could not delete chat ({left})")); }
        return Err(e);
    }
    emit(&g.list[i]);
    Ok((chat, files))
}

/// A queued job that has nothing left to build on.
fn drop_queued(id: &str, why: String) {
    let mut g = JOBS.lock().unwrap();
    let Some(i) = g.list.iter().position(|j| j.id == id && j.status == Status::Queued) else { return };
    let j = &mut g.list[i];
    (j.status, j.error, j.finished, j.waiting) = (Status::Cancelled, Some(why), Some(store::now()), None);
    let _ = save(&g); // the same comes out after a restart
    emit(&g.list[i]);
}

fn set_waiting(id: &str, why: String) {
    let mut g = JOBS.lock().unwrap();
    if let Some(j) = g.list.iter_mut().find(|j| j.id == id && j.status == Status::Queued) {
        if j.waiting.as_ref() != Some(&why) {
            j.waiting = Some(why);
            emit(j);
        }
    }
}

/// Tests only: queue a subagent job of `parent` with this brief and start what can start, as
/// `start_agent` does (chat/scenarios.rs). Returns the job's id.
#[cfg(test)]
pub(crate) fn test_start(app: &AppHandle, parent: &str, project: &str, brief: &str, permission: Permission, mode: &str) -> String {
    let id = format!("{parent}/agent-1");
    {
        let mut g = JOBS.lock().unwrap();
        *g = Jobs { path: None, list: vec![], next: BTreeMap::new(), held: BTreeSet::new() };
        g.list.push(Job { id: id.clone(), handle: "agent-1".into(), parent: parent.into(), project: project.into(), key: None, name: None,
            brief: brief.into(), definition: None, permission, mode: Some(mode.into()), level: None, seen: None,
            status: Status::Queued, chat: None, result: None, error: None, steps: 0, recent: vec![], created: store::now(),
            started: None, finished: None, after: vec![], paused: false, looked: false, asked: Some(chat::interaction::Config::of(Some(mode.into()), None, Some(permission))), pulls: vec![], heard: vec![], said: vec![], sent: false, restartable: false, told: false, noted: false, turn: 0, back: None, sent_back: 0, cancel: false, waiting: None, again: false, limited: false, idle: 0, rest: None, files: vec![], reads_only: false, copy: None, held: false });
    }
    dispatch(app);
    id
}

/// Tests only: queue another job beside `like`, with this handle and brief.
#[cfg(test)]
pub(crate) fn test_add(like: &str, handle: &str, brief: &str) -> String {
    let mut g = JOBS.lock().unwrap();
    let first = g.list.iter().find(|j| j.id == like).unwrap().clone();
    let id = format!("{}/{handle}", first.parent);
    g.list.push(Job { id: id.clone(), handle: handle.into(), brief: brief.into(), status: Status::Queued, chat: None, waiting: None, error: None, finished: None, cancel: false, sent: false, ..first });
    id
}

/// Tests only: the same, to start after `like`.
#[cfg(test)]
pub(crate) fn test_after(like: &str, handle: &str, brief: &str) -> String {
    let id = test_add(like, handle, brief);
    let mut g = JOBS.lock().unwrap();
    let before = g.list.iter().find(|j| j.id == like).unwrap().handle.clone();
    g.list.iter_mut().find(|j| j.id == id).unwrap().after = vec![before];
    drop(g);
    wake();
    id
}

/// Tests only: the id of a chat's subagent.
#[cfg(test)]
pub(crate) fn test_id(parent: &str, handle: &str) -> String {
    JOBS.lock().unwrap().list.iter().find(|j| j.parent == parent && j.handle == handle).unwrap().id.clone()
}

/// Tests only: as if the user had not answered about it.
#[cfg(test)]
pub(crate) fn test_ask_again(id: &str) { JOBS.lock().unwrap().list.iter_mut().find(|j| j.id == id).unwrap().looked = false; }

/// Tests only: queue `id` again.
#[cfg(test)]
pub(crate) fn test_requeue(id: &str) {
    let mut g = JOBS.lock().unwrap();
    again(g.list.iter_mut().find(|j| j.id == id).unwrap(), None);
    drop(g);
    wake();
}

/// Tests only: the app closes while `id` works, and starts again.
#[cfg(test)]
pub(crate) fn test_interrupt(id: &str) {
    let mut g = JOBS.lock().unwrap();
    let held = g.held.clone();
    interrupt(&mut g.list, &held);
    drop(g);
    chat::stop_worker(id);
}

#[cfg(test)]
pub(crate) fn test_go_on(parent: &str, handle: &str) -> Result<(), String> { go_on(parent, handle) }

#[cfg(test)]
pub(crate) fn test_hold(parent: &str, paused: bool) -> Result<(), String> { order::hold(parent, paused) }

#[cfg(test)]
pub(crate) fn test_look(parent: &str, handle: &str) { order::look(parent, handle).unwrap() }

/// Tests only: a job still counts as running.
#[cfg(test)]
pub(crate) fn test_any_running() -> bool {
    JOBS.lock().unwrap().list.iter().any(|j| j.status == Status::Running)
}

/// Tests only: a job as it stands now.
#[cfg(test)]
pub(crate) fn test_job(id: &str) -> Option<Job> {
    JOBS.lock().unwrap().list.iter().find(|j| j.id == id).cloned()
}

/// Tests only: `job` was started with reads_only.
#[cfg(test)]
pub(crate) fn test_only_reads(id: &str) { JOBS.lock().unwrap().list.iter_mut().find(|j| j.id == id).unwrap().reads_only = true; }

/// Tests only: why a job is still queued.
#[cfg(test)]
pub(crate) fn test_waiting(id: &str) -> Option<String> {
    JOBS.lock().unwrap().list.iter().find(|j| j.id == id).and_then(|j| j.waiting.clone())
}

/// Tests only: forget every job.
#[cfg(test)]
pub(crate) fn test_clear() {
    *JOBS.lock().unwrap() = Jobs { path: None, list: vec![], next: BTreeMap::new(), held: BTreeSet::new() };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Value {
        json!({ "modes": [
            { "label": "4 Hydrogen", "levels": [{ "label": "Low" }, { "label": "High" }] },
            { "label": "4 Neon", "levels": [{ "label": "High" }] },
        ] })
    }

    #[test]
    fn subagent_tools_are_offered_in_every_build() {
        // Release builds too, without PROGRAVITY_EXPERIMENT.
        assert!(enabled());
        let offered = crate::tools::advertised();
        let names: Vec<&str> = offered.as_array().unwrap().iter().filter_map(|t| t["name"].as_str()).collect();
        for tool in TOOLS {
            assert!(names.contains(&tool), "{tool} is offered");
        }
        // Gemini reads this on every turn. Without the condition first, an ordinary chat started three (live 2026-12-24).
        let start = offered.as_array().unwrap().iter().find(|t| t["name"] == "start_agent").unwrap();
        assert!(start["description"].as_str().unwrap().starts_with("Only when the user asks for subagents"));
    }

    #[test]
    fn models_are_the_parents_unless_named_and_never_substituted() {
        assert_eq!(model_options(&menu()), "4 Hydrogen (Low, High) / 4 Neon (High)");
        assert!(model_options(&Value::Null).is_empty());
        assert_eq!(model_options(&json!({"modes":[{"label":"Auto","levels":[]}]})), "Auto");
        let parent = json!({ "mode": "4 Hydrogen", "level": "Low" });
        assert_eq!(job_model(&menu(), Some(&parent), None, None).unwrap(), (Some("4 Hydrogen".into()), Some("Low".into())));
        assert_eq!(job_model(&menu(), Some(&parent), Some("4 neon"), Some("high")).unwrap(), (Some("4 Neon".into()), Some("High".into())), "case-insensitive, menu spelling");
        // A named model keeps the parent's level only where it has one.
        assert_eq!(job_model(&menu(), Some(&json!({ "mode": "4 Hydrogen", "level": "High" })), Some("4 Neon"), None).unwrap(), (Some("4 Neon".into()), Some("High".into())));
        assert_eq!(job_model(&menu(), Some(&parent), Some("4 Neon"), None).unwrap(), (Some("4 Neon".into()), None));
        assert_eq!(job_model(&menu(), Some(&parent), None, Some("High")).unwrap(), (Some("4 Hydrogen".into()), Some("High".into())));
        let e = job_model(&menu(), Some(&parent), Some("4 Argon"), None).unwrap_err();
        assert!(e.contains("no model \"4 Argon\"") && e.contains("4 Hydrogen, 4 Neon"), "{e}");
        let e = job_model(&menu(), Some(&parent), Some("4 Neon"), Some("Low")).unwrap_err();
        assert!(e.contains("Its levels: High"), "{e}");
        assert!(job_model(&json!({"modes":[{"label":"Auto","levels":[]}]}), Some(&parent), Some("Auto"), Some("High")).is_err());
        assert!(job_model(&Value::Null, None, None, None).is_err());
        // Menu not read yet: the page checks the names.
        assert_eq!(job_model(&Value::Null, None, Some("X"), None).unwrap(), (Some("X".into()), None));
    }

    #[test]
    fn results_are_markdown() {
        let b = json!([
            { "t": "h", "l": 2, "c": [{ "s": "Result" }] },
            { "t": "p", "c": [{ "s": "Use " }, { "s": "add()", "code": 1 }, { "s": " from " }, { "s": "docs", "href": "https://x.test" }] },
            { "t": "ul", "items": [[{ "s": "a" }], [{ "s": "b" }]] },
            { "t": "code", "lang": "rust", "s": "fn main() {}" },
            { "t": "table", "rows": [["A", "B"], ["1", "2"]] },
            { "t": "ol", "items": [[{ "s": "Area " }, { "s": "\\pi r^2", "m": ["math", {}] }], [{ "s": "c" }]],
              "subs": [[{ "t": "ul", "items": [[{ "s": "d" }]] }], null] },
            { "t": "math", "s": "e^{i\\pi}+1=0", "m": ["math", {}] },
        ]);
        assert_eq!(blocks_text(&b), "## Result\n\nUse `add()` from [docs](https://x.test)\n\n- a\n- b\n\n```rust\nfn main() {}\n```\n\n| A | B |\n| 1 | 2 |\
                                     \n\n1. Area $\\pi r^2$\n   - d\n2. c\n\n$$\ne^{i\\pi}+1=0\n$$");
        let links = json!([{ "t": "p", "c": [{ "s": "See " }, { "s": "fetch()", "code": true, "href": "https://x.test/a" }, { "s": ", " },
            { "s": "the ", "href": "https://x.test/b" }, { "s": "x^2", "m": ["math", {}], "href": "https://x.test/b" }, { "s": " page", "href": "https://x.test/b" },
            { "s": " and " }, { "s": "http://localhost:5173", "href": "http://localhost:5173" }, { "s": "." }] }]);
        assert_eq!(blocks_text(&links), "See [`fetch()`](https://x.test/a), [the $x^2$ page](https://x.test/b) and http://localhost:5173.");
        let marked = json!([{ "t": "p", "c": [{ "s": "Run " }, { "s": "npm ", "b": 1 }, { "s": "test", "b": 1, "code": 1 }, { "s": " now", "i": 1 }] }]);
        assert_eq!(blocks_markdown(&marked), "Run **npm** **`test`** *now*");
        assert_eq!(blocks_text(&marked), "Run npm `test` now");
        assert_eq!(blocks_markdown(&json!([{ "t": "table", "rows": [["A", "B"], ["1", "2"]] }])), "| A | B |\n| --- | --- |\n| 1 | 2 |");
        let long = "x".repeat(MAX_RESULT + 5);
        assert!(cut(long).ends_with("5 more characters are in the subagent's chat.]"));
    }

    fn job(parent: &str, handle: &str, status: Status) -> Job {
        Job { pulls: vec![], heard: vec![], said: vec![], back: None, sent_back: 0, id: format!("{parent}/{handle}"), handle: handle.into(), parent: parent.into(), project: "p".into(), key: None, name: None, brief: "b".into(), definition: None,
              permission: Permission::Ask, mode: None, level: None, seen: None, status, chat: None, result: None, error: None, steps: 0,
              recent: vec![], created: 0, started: None, finished: None, after: vec![], paused: false, looked: false, asked: None, sent: false, restartable: false, told: false, noted: false, turn: 1, cancel: false, waiting: None, again: false, limited: false, idle: 0, rest: None, files: vec![], reads_only: false, copy: None, held: false }
    }

    /// What was over when the last pass began is dealt with, so the loop does not run for it again and again.
    #[test]
    fn a_pause_that_is_over_wakes_nobody_twice() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let now = Instant::now();
        let rests = |until: Instant| {
            PAUSED.lock().unwrap().insert("m".into(), until);
            JOBS.lock().unwrap().list = vec![Job { rest: Some(until), ..job("c", "agent-1", Status::Queued) }];
        };
        rests(now - Duration::from_millis(1));
        assert_eq!(next_wakeup(now), Duration::from_secs(15));
        rests(now + Duration::from_secs(3));
        assert!(next_wakeup(now) <= Duration::from_secs(3));
        PAUSED.lock().unwrap().clear();
        test_clear();
    }

    #[test]
    fn history_round_trips() {
        let g = Jobs { path: None, list: vec![job("c", "agent-4", Status::Done)], next: BTreeMap::from([("c".into(), 5)]), held: BTreeSet::from(["c".into()]) };
        let saved: Saved = serde_json::from_slice(&to_bytes(&g).unwrap()).unwrap();
        assert_eq!((saved.jobs[0].handle.as_str(), saved.next["c"], saved.held.contains("c")), ("agent-4", 5, true));
        // One from before Pause has none.
        let old: Saved = serde_json::from_value(json!({ "jobs": [], "next": {} })).unwrap();
        assert!(old.held.is_empty());
    }

    /// Its record decides, and no word of its answer goes in.
    #[test]
    fn a_subagent_is_done_when_its_plan_is_and_ends_unfinished_without_progress() {
        let work = |open: Option<usize>, new: bool| chat::Work { open, total: 3, new, files: vec![], said: vec![], pulls: vec![] };
        for (open, new, failed, idle, then) in [
            (Some(0), true, false, 0, Next::Done), (Some(0), false, false, 2, Next::Done),
            // Out of steps: it goes on as long as every reply brings something new.
            (Some(2), true, false, 0, Next::GoesOn(0)), (Some(2), true, false, 2, Next::GoesOn(0)),
            (Some(2), false, false, 0, Next::GoesOn(1)), (Some(2), false, false, 1, Next::GoesOn(2)), (Some(2), false, false, 2, Next::Unfinished),
            // Without a plan it is asked for one, and it is done once it uses none of its new steps.
            (None, true, false, 0, Next::GoesOn(1)), (None, false, false, 0, Next::GoesOn(1)), (None, false, false, 1, Next::Done),
            (None, true, false, 1, Next::GoesOn(2)), (None, true, false, 2, Next::Unfinished),
            // An error leaves its answer out, also when the plan is complete.
            (Some(0), true, true, 0, Next::GoesOn(1)), (Some(1), true, true, 2, Next::GoesOn(0)), (None, false, true, 2, Next::Unfinished),
        ] {
            assert_eq!(next(&work(open, new), failed, idle), then, "{open:?} {new} {failed} {idle}");
        }
    }

    // Serialize the tests that use the process-wide job queue.
    static JOB_TEST: Mutex<()> = Mutex::new(());
    #[test]
    fn failed_running_marker_prevents_dispatch() {
        let _serial = JOB_TEST.lock().unwrap();
        let _store = store::TEST_STORE.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("progravity-claim-{}", store::new_id()));
        std::fs::create_dir(&dir).unwrap();
        let history = dir.join("chats.json");
        store::load(history.clone()).unwrap();
        let project = store::add_project(dir.display().to_string());
        let messages = || [store::Message::default(), store::Message::default()];
        let parent = store::start_turn(None, &[], None, &project.id, "parent", messages(), None).unwrap();
        let queued = job(&parent, "agent-1", Status::Queued);
        let id = queued.id.clone();
        // The journal's parent is an ordinary file. The chat save succeeds, the running marker fails.
        std::fs::write(dir.join("ordinary"), "").unwrap();
        *JOBS.lock().unwrap() = Jobs { path: Some(dir.join("ordinary/agents.json")), list: vec![queued], next: BTreeMap::new(), held: BTreeSet::new() };
        let mut child = None;
        let dispatch = claim(&id, 0, || {
            let chat = store::start_turn(None, &[], Some(&parent), &project.id, "child", messages(), None)?;
            child = Some(chat.clone());
            Ok((chat, ()))
        });
        assert!(dispatch.is_err());
        assert!(store::chat(&child.unwrap()).is_none());
        assert!(queued_with(&id, Permission::Ask));
        // The disk fills up in between, so removing the chat fails as well: still an ordinary error.
        let dispatch = claim(&id, 0, || {
            let chat = store::start_turn(None, &[], Some(&parent), &project.id, "child", messages(), None)?;
            store::refuse_saves_for_test(&history, true);
            Ok((chat, ()))
        });
        assert!(dispatch.unwrap_err().contains("agents.json"));
        assert!(queued_with(&id, Permission::Ask));
        *JOBS.lock().unwrap() = Jobs { path: None, list: vec![], next: BTreeMap::new(), held: BTreeSet::new() };
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_starts_restart_and_stop() {
        let _serial = JOB_TEST.lock().unwrap();
        let mut info = chat::RunInfo { chat: "test-parent".into(), project_id: "p".into(), project: std::path::PathBuf::new(), permission: Permission::Auto, config: Default::default(),
            choice: Some(json!({ "mode": "4 Neon" })), stop: false, worker: None };
        let args = json!({ "brief": "review", "key": "task" });
        let handle = std::thread::scope(|scope| {
            let a = scope.spawn(|| start(&info, 9, &args).unwrap());
            let b = start(&info, 9, &args).unwrap();
            assert_eq!(a.join().unwrap()["agent"]["handle"], b["agent"]["handle"]);
            b["agent"]["handle"].as_str().unwrap().to_string()
        });
        assert!(start(&info, 9, &json!({"brief":"different","key":"task"})).is_err());
        let keyless = json!({"brief":"look"});
        let first = start(&info, 9, &keyless).unwrap();
        assert_eq!(start(&info, 9, &keyless).unwrap()["agent"]["handle"], first["agent"]["handle"]);
        let mut g = JOBS.lock().unwrap();
        assert_eq!(g.list.len(), 2);
        let id = g.list[0].id.clone();
        g.list[1].status = Status::Running;
        interrupt(&mut g.list, &BTreeSet::new());
        assert!(g.list[1].sent && !g.list[1].restartable);
        drop(g);
        info.permission = Permission::Plan;
        assert_eq!(start(&info, 10, &args).unwrap()["agent"]["handle"], handle);
        assert!(queued_with(&id, Permission::Plan));
        cancel(&info.chat, &handle).unwrap();
        assert!(claim::<()>(&id, 0, || panic!("created a cancelled chat")).is_err());
        let mut g = JOBS.lock().unwrap();
        g.list[1].status = Status::Running;
        g.list[1].cancel = true;
        let other = g.list[1].id.clone();
        drop(g);
        finished(&other, Outcome { blocks: json!([]), error: None, stopped: false, crashed: false, sent: true, seen: None }, None);
        assert_eq!(JOBS.lock().unwrap().list[1].status, Status::Cancelled);
        // Handles count up per chat and are not reused when a job leaves the history.
        assert_eq!((handle.as_str(), first["agent"]["handle"].as_str().unwrap()), ("agent-1", "agent-2"));
        JOBS.lock().unwrap().list.pop();
        assert_eq!(start(&info, 11, &json!({"brief":"third"})).unwrap()["agent"]["handle"], "agent-3");
        assert_eq!(start(&chat::RunInfo { chat: "test-other".into(), ..info }, 11, &json!({"brief":"x"})).unwrap()["agent"]["handle"], "agent-1");
        forget(|_| true);
        assert!(JOBS.lock().unwrap().next.is_empty());
    }

    #[test]
    fn waits_respect_remaining_time_and_parent_stop() {
        let now = Instant::now();
        let deadline = now + Duration::from_secs(55);
        assert_eq!(wait_deadline(now, deadline, u64::MAX), now + Duration::from_secs(50));
        assert_eq!(wait_deadline(now + Duration::from_secs(20), deadline, 50_000), deadline - Duration::from_secs(2));
        let _serial = JOB_TEST.lock().unwrap();
        JOBS.lock().unwrap().list = vec![job("ended", "mine", Status::Done), job("other", "foreign", Status::Running)];
        let info = chat::RunInfo { chat: "ended".into(), project_id: "p".into(), project: std::path::PathBuf::new(), permission: Permission::Plan, config: Default::default(),
            choice: None, worker: None, stop: true };
        tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap().block_on(async {
            assert!(wait(&info, u64::MAX, deadline, &json!({"handles":["foreign"]})).await.unwrap_err().contains("No subagent"));
            assert!(wait(&info, u64::MAX, deadline, &json!({})).await.unwrap_err().contains("stopped"));
        });
        assert!(!JOBS.lock().unwrap().list[0].told);
        forget(|_| true);
    }

    #[test]
    fn waits_page_large_results_and_resume_progress() {
        let _serial = JOB_TEST.lock().unwrap();
        let handles: Vec<_> = (0..4).map(|n| format!("worker-{n}")).collect();
        let mut jobs: Vec<_> = handles.iter().map(|h| job("test-wait", h, Status::Done)).collect();
        for j in &mut jobs { j.result = Some("🦀".repeat(MAX_RESULT)); }
        jobs[3].status = Status::Running;
        jobs[3].result = None;
        jobs[3].steps = 8;
        jobs[3].recent = (4..=8).map(|n| n.to_string()).collect();
        JOBS.lock().unwrap().list = jobs;
        let first = wait_result("test-wait", &handles, None);
        assert!(first["agents"][2]["result"].is_null());
        assert_eq!(first["agents"][3]["steps_omitted"], 3);
        let next = wait_result("test-wait", &handles, first["cursor"].as_object());
        assert_eq!(next["agents"][0]["handle"], handles[2]);
        assert!(next["agents"][0]["result"].is_string());
        assert_eq!(next["agents"][1]["recent_steps"], json!([]));
        let replay = wait_result("test-wait", &handles[..1], None);
        assert_eq!(replay["agents"][0]["result"], first["agents"][0]["result"]);
        forget(|_| true);
    }

    #[test]
    fn a_crash_during_stop_does_not_restart_a_worker() {
        let mut j = job("parent", "agent-1", Status::Running);
        j.cancel = true;
        let mut saved: Job = serde_json::from_value(json!(j)).unwrap();
        interrupt(std::slice::from_mut(&mut saved), &BTreeSet::new());
        assert_eq!(saved.status, Status::Cancelled);
    }

    #[test]
    fn jobs_finish_notes_and_cancels() {
        let _serial = JOB_TEST.lock().unwrap();
        let mut g = JOBS.lock().unwrap();
        g.list = vec![job("t1", "agent-1", Status::Running), job("t1", "agent-2", Status::Queued), job("t2", "agent-1", Status::Queued)];
        drop(g);
        // Progress is bounded.
        for i in 0..7 { progress("t1/agent-1", &json!({ "name": "read_file", "args": { "path": format!("f{i}") }, "ok": true, "summary": "3 lines" })); }
        let j = JOBS.lock().unwrap().list[0].clone();
        assert_eq!((j.steps, j.recent.len(), j.recent[4].as_str()), (7, RECENT, "read_file f6: 3 lines"));
        // A usage limit before any step requeues and pauses the model; one after a step does not.
        finished("t1/agent-1", Outcome { blocks: json!([]), error: Some(format!("{}Limit resets at 5 PM.", chat::USAGE_LIMIT)), stopped: false, crashed: false, sent: false, seen: None }, None);
        assert_eq!(JOBS.lock().unwrap().list[0].status, Status::Queued);
        assert!(PAUSED.lock().unwrap().contains_key(""));
        PAUSED.lock().unwrap().clear();
        JOBS.lock().unwrap().list[0].status = Status::Running;
        finished("t1/agent-1", Outcome { blocks: json!([]), error: Some(format!("{}Limit resets at 5 PM.", chat::USAGE_LIMIT)), stopped: false, crashed: false, sent: true, seen: None }, None);
        assert_eq!(JOBS.lock().unwrap().list[0].status, Status::Failed, "work that already ran is not started again");
        // Notes name a finished job once; queued ones every time.
        let (n, ids) = note_for("t1", false);
        let n = n.unwrap();
        assert_eq!(note_for("t1", false).1, ids, "a failed parent send leaves the note pending");
        mark_noted(&ids);
        assert!(n.contains("agent-1 failed") && n.contains("agent-2 is still queued"), "{n}");
        assert!(!note_for("t1", false).0.unwrap().contains("agent-1"));
        assert!(note_for("nobody", false).0.is_none());
        assert!(note_for("t1", true).0.unwrap().contains("agent-1 failed"));
        // Cancel: queued at once, finished stays, unknown and foreign handles refused.
        JOBS.lock().unwrap().held.insert("t1".into());
        assert_eq!(cancel("t1", "agent-2").unwrap()["summary"], "agent-2 cancelled");
        assert!(!JOBS.lock().unwrap().held.contains("t1"), "the last cancellation clears the pause");
        assert_eq!(cancel("t1", "agent-2").unwrap()["summary"], "agent-2 already finished");
        assert!(cancel("t1", "agent-9").is_err());
        assert!(cancel("t3", "agent-1").is_err(), "another chat's handle");
        // A stopped run ends as cancelled only when it was cancelled.
        JOBS.lock().unwrap().list[0] = job("t1", "agent-1", Status::Running);
        JOBS.lock().unwrap().list[0].cancel = true;
        finished("t1/agent-1", Outcome { blocks: json!([{ "t": "p", "c": [{ "s": "partial" }] }]), error: Some("Stopped.".into()), stopped: true, crashed: false, sent: true, seen: None }, None);
        let j = JOBS.lock().unwrap().list[0].clone();
        assert_eq!((j.status, j.result.as_deref()), (Status::Cancelled, Some("partial")));
        forget(|j| j.parent == "t1");
        assert_eq!(JOBS.lock().unwrap().list.len(), 1);
        JOBS.lock().unwrap().list.clear();
    }
}

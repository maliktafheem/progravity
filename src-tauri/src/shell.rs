//! Owns live shell jobs independently of any MCP reply, and keeps a bounded output tail for the UI.
pub(crate) mod approval;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
use windows as platform;
#[cfg(windows)]
type ProcessHandle = std::os::windows::io::OwnedHandle;
#[cfg(not(windows))]
use unix::ProcessHandle;
#[cfg(not(windows))]
mod unix;
#[cfg(not(windows))]
use unix as platform;

use crate::{checks, tools};
pub(crate) use approval::command_needs_approval;
pub(crate) use platform::{capture_process, create_process};
#[cfg(windows)]
pub(crate) use platform::end_with_app;

pub(crate) fn shell_path() -> std::io::Result<&'static Path> {
    platform::shell()
}

/// The system the prompt names off Windows.
#[cfg(target_os = "macos")]
pub(crate) const SYSTEM: &str = "macOS";
#[cfg(all(not(windows), not(target_os = "macos")))]
pub(crate) const SYSTEM: &str = "Linux";

/// The shell exec_command runs off Windows, as the prompt and the tool description name it.
#[cfg(not(windows))]
pub(crate) fn unix_shell_name() -> &'static str {
    platform::shell().ok().and_then(Path::file_name).and_then(std::ffi::OsStr::to_str).unwrap_or("sh")
}

#[cfg(target_os = "linux")]
pub(crate) use unix::die_with_parent;

/// Commands run in PowerShell 7 (a desktop install on PATH), else Windows PowerShell 5.1.
#[cfg_attr(not(windows), allow(dead_code))] // Windows only
pub fn is_pwsh() -> bool {
    platform::shell().is_ok_and(|p| p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("pwsh.exe")))
}

use serde::Serialize;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicU32, Ordering}, Arc, Mutex, Weak},
    time::Duration,
};
use tauri::{Emitter, Webview};
use tokio::{io::AsyncWriteExt, sync::Notify, time::Instant};

const MAX_SESSIONS: usize = 8;
const MAX_RECENT: usize = 32;
const MAX_PER_CHAT: usize = 12;
const MAX_YIELD_MS: u64 = 50_000;
const MAX_OUT: usize = 20_000;
const MAX_BUF: usize = 64 * 1024;
const UPDATE_INTERVAL: Duration = Duration::from_millis(200);
const PROMPT_DELAY: Duration = Duration::from_millis(1_500);
const SILENCE: Duration = Duration::from_secs(30);
const TURN_END_LIMIT: Duration = Duration::from_secs(600);
const TOTAL_LIMIT: Duration = Duration::from_secs(3_600);
const COMMAND_GUIDANCE: &str = "Check the newest output to decide whether to wait (empty write_stdin), send input, or stop (kill: true) without starting a second copy.";

tokio::task_local! {
    pub static TURN: u64;
    static FINAL_READ: RefCell<Option<tokio::sync::OwnedMutexGuard<Cursor>>>;
}

pub(crate) async fn hold_final_read<T>(call: impl std::future::Future<Output = T>) -> T {
    FINAL_READ.scope(RefCell::default(), call).await
}

#[derive(Default)]
struct Output {
    head: Vec<u8>,
    bytes: VecDeque<u8>,
    total: u64,
}

impl Output {
    fn push(&mut self, bytes: &[u8]) {
        let keep = bytes.len().min(MAX_BUF / 2 - self.head.len());
        self.head.extend_from_slice(&bytes[..keep]);
        let overflow = (self.bytes.len() + bytes.len()).saturating_sub(MAX_BUF);
        self.bytes.drain(..overflow.min(self.bytes.len()));
        let keep = bytes.len().saturating_sub(MAX_BUF);
        self.bytes.extend(&bytes[keep..]);
        self.total += bytes.len() as u64;
    }

    fn since(&self, seen: u64) -> OutputSnapshot {
        let first = self.total - self.bytes.len() as u64;
        let offset = seen.saturating_sub(first) as usize;
        let bytes: Vec<_> = self.bytes.iter().skip(offset).copied().collect();
        OutputSnapshot { output: String::from_utf8_lossy(&bytes).into_owned(), dropped_bytes: first.saturating_sub(seen) }
    }

    fn prompt(&self) -> Option<String> {
        let bytes: Vec<_> = self.bytes.iter().rev().take(513).copied().collect();
        let len = bytes.iter().position(|&b| b == b'\n').unwrap_or(bytes.len());
        if len > 512 { return None; }
        let line: Vec<_> = bytes[..len].iter().rev().copied().collect();
        let line = strip_controls(std::str::from_utf8(&line).ok()?);
        let line = line.trim_end();
        let lower = line.to_ascii_lowercase();
        (line.ends_with(['?', ':', ']', '>']) || ["(y/n)", "(yes/no)"].iter().any(|end| lower.ends_with(end)))
            .then(|| line.to_owned())
    }

    fn recall(&self, scrub: &Scrub) -> String {
        if self.total <= MAX_BUF as u64 { return scrub.text(&self.since(0).output); }
        let tail_start = self.bytes.len() - MAX_BUF / 2;
        let tail: Vec<_> = self.bytes.iter().skip(tail_start).copied().collect();
        let head_end = self.head.iter().rposition(|&b| b == b'\n').map_or(self.head.len(), |i| i + 1);
        let tail_skip = tail.iter().position(|&b| b == b'\n').map_or(0, |i| i + 1);
        let omitted = self.total - (head_end + tail.len() - tail_skip) as u64;
        let head = scrub.text(&String::from_utf8_lossy(&self.head[..head_end]));
        let tail = scrub.text(&String::from_utf8_lossy(&tail[tail_skip..]));
        let cap = crate::chat::recall::OUTPUT_CAP / 2 - 64;
        let head_end = head.floor_char_boundary(head.len().min(cap));
        let tail_start = tail.ceil_char_boundary(tail.len().saturating_sub(cap));
        let extra = head.len() - head_end + tail_start;
        let cut = if extra == 0 { format!("{omitted} raw") } else { format!("{omitted} raw and {extra} scrubbed") };
        format!("{}\n[... {cut} bytes omitted ...]\n{}", &head[..head_end], &tail[tail_start..])
    }
}

#[derive(Serialize)]
pub struct OutputSnapshot {
    output: String,
    dropped_bytes: u64,
}

struct Finished {
    at: u64,
    exit_code: Option<i32>,
    check: Option<Result<checks::CheckState, String>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum StopReason {
    User,
    Tool,
    Turn,
    Timeout,
    TurnEndLimit,
    TotalLimit,
}

impl StopReason {
    fn message(self) -> &'static str {
        match self {
            Self::User => "The user stopped this command in Progravity.",
            Self::Tool => "The command was stopped by write_stdin with kill: true.",
            Self::Turn => "The command was stopped because its turn ended early.",
            Self::Timeout => "The project action reached its configured timeout.",
            Self::TurnEndLimit => "The command reached its 10-minute limit after the turn ended.",
            Self::TotalLimit => "The command reached its 60-minute total limit.",
        }
    }
}

struct State {
    job: Option<platform::Job>,
    output: Output,
    stop_reason: Option<StopReason>,
    finished: Option<Finished>,
    last_output: Instant,
    expires: Option<Expiry>,
}

#[derive(Clone, Copy)]
struct Expiry {
    at: Instant,
    wall_ms: u64,
    reason: StopReason,
}

impl Expiry {
    fn new(now: Instant, wall_ms: u64, limit: Duration, reason: StopReason) -> Self {
        Self { at: now + limit, wall_ms: wall_ms + limit.as_millis() as u64, reason }
    }

    fn after_turn(current: Option<Self>, end: Self) -> Option<Self> {
        current.map(|deadline| if end.at < deadline.at { end } else { deadline })
    }
}

#[derive(Clone, Copy, Default)]
pub(crate) struct RuntimeOptions {
    pub expected_runtime_ms: Option<u64>,
    pub keep_running: bool,
}

#[derive(Default)]
struct Cursor {
    seen: u64,
    yielded: bool,
    estimated: bool,
    silence_seen: Option<u64>,
    prompt_seen: Option<u64>,
}

impl Cursor {
    fn signals(&self, estimate: Option<Instant>, state: &State, now: Instant) -> (bool, bool, Option<String>) {
        if state.stop_reason.is_some() { return (false, false, None); }
        let passed = !self.estimated && estimate.is_some_and(|at| now >= at);
        let age = now.saturating_duration_since(state.last_output);
        let silent = estimate.is_some() && age >= SILENCE && self.silence_seen != Some(state.output.total);
        let prompt = (estimate.is_some() && age >= PROMPT_DELAY).then(|| state.output.prompt()).flatten();
        (passed, silent, prompt)
    }

    fn notice(&mut self, passed: bool, silent: bool, total: u64) -> Option<String> {
        self.estimated |= passed;
        if silent { self.silence_seen = Some(total); }
        let why = match (passed, silent) {
            (true, true) => "Estimate passed and 30 s without output.",
            (true, false) => "Estimate passed.",
            (false, true) => "30 s without output.",
            (false, false) => return None,
        };
        Some(format!("{why} {COMMAND_GUIDANCE}"))
    }
}

struct Session {
    id: u32,
    recall_id: String,
    owner: String,
    project: PathBuf,
    turn: Option<u64>,
    command: String,
    action: bool,
    check_id: Option<String>,
    folder: String,
    started_at: u64,
    started: Instant,
    estimate: Option<Instant>,
    keep_running: bool,
    state: Mutex<State>,
    done: Notify,
    stdin: tokio::sync::Mutex<Option<tokio::fs::File>>,
    cursor: Arc<tokio::sync::Mutex<Cursor>>,
}

#[derive(Serialize)]
pub struct CommandSummary<'a> {
    id: u32,
    command: &'a str,
    folder: &'a str,
    started_at: u64,
    ended_at: Option<u64>,
    exit_code: Option<i32>,
    stopped: bool,
    output_bytes: u64,
    expires_at: Option<u64>,
    stop_reason: Option<StopReason>,
}

impl Session {
    fn summary(&self) -> CommandSummary<'_> {
        let state = self.state.lock().unwrap();
        CommandSummary {
            id: self.id, command: &self.command, folder: &self.folder, started_at: self.started_at,
            ended_at: state.finished.as_ref().map(|s| s.at),
            exit_code: state.finished.as_ref().and_then(|s| s.exit_code),
            stopped: state.stop_reason.is_some(), output_bytes: state.output.total,
            expires_at: state.expires.filter(|_| state.job.is_some() && state.stop_reason.is_none()).map(|e| e.wall_ms),
            stop_reason: state.stop_reason,
        }
    }

    fn event(&self, kind: &str) {
        if let Some(app) = crate::chat::app() {
            let summary = self.summary();
            let _ = app.emit_to("main", "command-update", json!({
                "chat": self.owner, "id": self.id, "kind": kind,
                "expires_at": summary.expires_at, "stop_reason": summary.stop_reason,
            }));
        }
    }

    fn stop(&self, reason: StopReason) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        if let Some(job) = state.job.as_ref().filter(|_| state.stop_reason.is_none()) {
            if matches!(job.active(), Ok(false)) {
                return Ok(());
            }
            job.stop().map_err(|e| format!("Could not stop the command: {e}"))?;
            state.stop_reason = Some(reason);
            drop(state);
            self.event("updated");
        }
        Ok(())
    }
}

#[derive(Default)]
struct Registry {
    running: Vec<Arc<Session>>,
    recent: VecDeque<Arc<Session>>,
    completions: Vec<Completion>,
}

struct Completion {
    owner: String,
    project: PathBuf,
    id: String,
    text: String,
    session: Weak<Session>,
}

/// A failed Send or canceled tool response leaves its notices available for the next attempt.
pub(crate) struct Completions {
    items: Vec<Completion>,
    direct: Option<String>,
}

impl Completions {
    pub(crate) fn is_empty(&self) -> bool { self.items.is_empty() }

    pub(crate) fn text(&self) -> Option<String> {
        let text = self.items.iter().filter(|c| self.direct.as_deref() != Some(&c.id))
            .map(|c| c.text.as_str()).collect::<Vec<_>>().join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    pub(crate) fn delivered(&mut self) { self.items.clear(); }
}

impl Drop for Completions {
    fn drop(&mut self) {
        if !self.items.is_empty() {
            let mut registry = COMMANDS.lock().unwrap();
            self.items.retain(|c| crate::store::chat_exists(&c.owner));
            registry.completions.append(&mut self.items);
        }
    }
}

pub(crate) fn completions(owner: &str, project: &Path, direct: Option<&str>) -> Completions {
    COMMANDS.lock().unwrap().take_completions(owner, project, direct)
}

impl Registry {
    fn take_completions(&mut self, owner: &str, project: &Path, direct: Option<&str>) -> Completions {
        let items = self.completions.extract_if(.., |item| {
            item.owner == owner && item.project == project
                && (direct == Some(&item.id) || item.session.upgrade().is_none_or(|s| s.cursor.try_lock().is_ok()))
        }).collect();
        // A direct result replaces its own notice unless the tool response is canceled.
        Completions { items, direct: direct.map(str::to_owned) }
    }

    fn get(&self, id: u32, owner: &str) -> Option<Arc<Session>> {
        self.running.iter().chain(&self.recent).find(|s| s.id == id && s.owner == owner).cloned()
    }

    fn finish(&mut self, session: &Arc<Session>) {
        self.running.retain(|s| s.id != session.id);
        if let Some((index, _)) = self.recent.iter().enumerate().filter(|(_, s)| s.owner == session.owner).nth(MAX_PER_CHAT - 1) {
            self.recent.remove(index);
        }
        self.recent.push_front(session.clone());
        self.recent.truncate(MAX_RECENT);
    }
}

static COMMANDS: std::sync::LazyLock<Mutex<Registry>> = std::sync::LazyLock::new(|| Mutex::new(Registry::default()));

pub fn commands_running() -> bool {
    !COMMANDS.lock().unwrap().running.is_empty()
}

/// Whether a command of this chat still has a record open (its processes may already be gone).
#[cfg(test)]
pub(crate) fn running_for(owner: &str) -> bool {
    COMMANDS.lock().unwrap().running.iter().any(|s| s.owner == owner)
}
static NEXT_ID: AtomicU32 = AtomicU32::new(1);
const UNKNOWN_COMMAND: &str = "That command is no longer available in this chat.";

/// Never wait past the MCP call's deadline.
fn cap(d: Duration) -> Duration {
    crate::tools::time_left().map_or(d, |left| d.min(left))
}

#[tauri::command]
pub fn command_list(webview: Webview, chat: String) -> Result<Vec<Value>, String> {
    crate::attach::main_only(&webview)?;
    Ok(list(&chat))
}

fn list(chat: &str) -> Vec<Value> {
    let registry = COMMANDS.lock().unwrap();
    registry.running.iter().rev().chain(&registry.recent)
        .filter(|s| s.owner == chat).map(|s| json!(s.summary())).collect()
}

#[tauri::command]
pub fn command_output(webview: Webview, chat: String, id: u32) -> Result<OutputSnapshot, String> {
    crate::attach::main_only(&webview)?;
    output(&chat, id)
}

fn output(chat: &str, id: u32) -> Result<OutputSnapshot, String> {
    let session = COMMANDS.lock().unwrap().get(id, chat).ok_or(UNKNOWN_COMMAND)?;
    let snapshot = session.state.lock().unwrap().output.since(0);
    Ok(snapshot)
}

#[tauri::command]
pub fn command_stop(webview: Webview, chat: String, id: u32) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    stop(&chat, id)
}

fn stop(chat: &str, id: u32) -> Result<(), String> {
    let session = COMMANDS.lock().unwrap().get(id, chat).ok_or(UNKNOWN_COMMAND)?;
    session.stop(StopReason::User)
}

pub(crate) async fn exec(cmd: &str, dir: &Path, owner: &str, project: &Path, yield_ms: Option<u64>, options: RuntimeOptions) -> Result<Value, String> {
    if cmd.trim().is_empty() { return Err("cmd is empty.".into()); }
    if cmd.len() > 32 * 1024 || cmd.contains('\0') {
        return Err("Use a command of up to 32 KiB without NUL characters.".into());
    }
    let admitted = TURN.try_with(|turn| *turn).ok();
    let turn = admitted.or_else(|| crate::chat::running_turn(owner));
    let start = |harness: bool| {
        let options = RuntimeOptions { keep_running: options.keep_running && !harness, ..options };
        start(cmd, dir, owner, project, turn, None, options, || {
            if options.keep_running && crate::store::chat_is_archived(owner) {
                return Err("Unarchive this chat before starting a keep_running command.".into());
            }
            if harness {
                #[cfg(not(windows))]
                return Err("Harness commands require Windows process containment.".into());
                #[cfg(windows)]
                return sandbox_process(owner, project, dir, |launch| {
                    let shell = &launch.shell;
                    let script = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8; {cmd}");
                    platform::spawn_program_with_policy(shell, &["-NoLogo", "-NoProfile", "-Command", &script],
                        dir, false, Some(&launch.env), Some(launch.policy))
                });
            }
            platform::spawn(cmd, dir).map_err(|e| format!("Could not start the shell: {e}"))
        })
    };
    let session = if let Some(turn) = admitted {
        crate::chat::with_shell_admission(turn, start)?
    } else {
        if crate::store::chat_harness(owner).is_some() { return Err("A harness run must admit the command.".into()); }
        start(false)?
    };
    let cursor = session.cursor.clone().lock_owned().await;
    wait(&session, cursor, yield_ms.unwrap_or(30_000)).await
}

#[cfg(windows)]
fn sandbox_process(owner: &str, root: &Path, cwd: &Path,
    spawn: impl FnOnce(platform::sandbox::Launch) -> std::io::Result<platform::Process>,
) -> Result<platform::Process, String> {
    if let Some(error) = crate::harness::sandbox_error(owner) { return Err(error); }
    let result = (|| {
        if !cwd.starts_with(root) { return Err("The command folder is outside the run worktree.".into()); }
        let launch = platform::sandbox::launch(owner, root)?.ok_or("The sandbox policy is missing.")?;
        spawn(launch).map_err(|e| format!("The Windows process container could not start: {e}"))
    })();
    if let Err(error) = &result { crate::harness::sandbox_failed(owner.to_owned(), error.clone()); }
    result
}

pub(crate) async fn run_action(
    prepared: crate::actions::Prepared, approval: crate::actions::Approval,
    admit: crate::chat::Admit, yield_ms: u64,
) -> Result<Value, String> {
    let files = tokio::time::timeout(cap(Duration::from_secs(3)), tools::FILES.lock()).await
        .map_err(|_| "Project files were busy. Call run_action again.")?;
    let (_, chat) = crate::store::workspace(prepared.project(), Some(&admit.dest.chat))?;
    // The sandbox can create its own Git configuration. Host Git must never open it.
    let workspace = if admit.harness { checks::Workspace::Unavailable }
        else { checks::snapshot(&admit.project, cap(Duration::from_secs(3))).await };
    let started = crate::chat::with_action_admission(admit.dest.turn, &approval, || {
        crate::actions::launch(&prepared, &admit.project, approval, |program, args, dir, name, timeout_ms, pins| {
            if tools::time_left().is_some_and(|left| left.is_zero()) {
                return Err("The action could not start before the tool call expired.".into());
            }
            let check = checks::begin((prepared.project(), chat), name, program, args, dir, prepared.check_fingerprint(), workspace)?;
            let job = ActionJob { timeout_ms, pins, check: check.clone() };
            let session = start(&format!("Action: {name}"), dir, &admit.dest.chat, &admit.project,
                Some(admit.dest.turn), Some(job), RuntimeOptions::default(), || {
                if tools::time_left().is_some_and(|left| left.is_zero()) {
                    return Err("The tool call expired while saving the check.".into());
                }
                if admit.harness {
                    #[cfg(not(windows))]
                    return Err("Harness commands require Windows process containment.".into());
                    #[cfg(windows)]
                    return sandbox_process(&admit.dest.chat, &admit.project, dir, |launch|
                        platform::spawn_program_with_policy(program, args, dir, false, Some(&launch.env), Some(launch.policy)));
                }
                platform::spawn_program(program, args, dir)
                    .map_err(|e| format!("Could not start the action (Windows error {}).", e))
            });
            Ok(match session {
                Ok(session) => Ok(session),
                Err(error) => {
                    let id = check.id.clone();
                    let actionable = if admit.harness {
                        error.clone()
                    } else { "The action could not start. See the local check result for details.".into() };
                    let finished = checks::Finished {
                        ended_at: Some(crate::store::now()), exit_code: None, stop_reason: checks::StopReason::FailedToStart,
                        output_bytes: 0, output_tail: String::new(), error: Some(error),
                    };
                    let mut result = json!({ "exit_code": null, "output": "", "stop_reason": "failed_to_start",
                        "message": actionable });
                    add_check(&mut result, &id, Some(&check.finish(finished, None)));
                    Err(result)
                }
            })
        })
    })?;
    drop(files);
    let session = match started {
        Ok(session) => session,
        Err(result) => return Ok(result),
    };
    let cursor = session.cursor.clone().lock_owned().await;
    let mut result = wait(&session, cursor, yield_ms).await?;
    result["folder"] = json!(action_scrub(&session.project).line(&session.folder));
    Ok(result)
}

struct ActionJob {
    timeout_ms: Option<u64>,
    pins: Vec<File>,
    check: checks::Pending,
}

#[expect(clippy::too_many_arguments, reason = "internal session spawn helper")]
fn start(
    cmd: &str, dir: &Path, owner: &str, project: &Path, turn: Option<u64>, action: Option<ActionJob>,
    options: RuntimeOptions,
    spawn: impl FnOnce() -> Result<platform::Process, String>,
) -> Result<Arc<Session>, String> {
    let mut registry = COMMANDS.lock().unwrap();
    if registry.running.len() >= MAX_SESSIONS {
        return Err(format!("{MAX_SESSIONS} commands are still running. Stop one with write_stdin (kill: true) first."));
    }
    let platform::Process { job, process, output, input, .. } = spawn()?;
    let started = Instant::now();
    let started_at = crate::store::now();
    let expires = match &action {
        Some(action) => action.timeout_ms.map(|ms| Expiry::new(started, started_at, Duration::from_millis(ms), StopReason::Timeout)),
        None if !options.keep_running => Some(Expiry::new(started, started_at, TOTAL_LIMIT, StopReason::TotalLimit)),
        None => None,
    };
    let folder = if action.is_some() {
        dir.strip_prefix(project).expect("action folder was checked").to_string_lossy().replace('\\', "/")
    } else {
        crate::browse::display_path(dir)
    };
    let session = Arc::new(Session {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed), owner: owner.to_string(), project: project.to_path_buf(),
        recall_id: crate::store::new_id(),
        turn, command: cmd.to_string(), action: action.is_some(), started_at,
        started, keep_running: options.keep_running,
        estimate: action.is_none().then(|| started + Duration::from_millis(options.expected_runtime_ms.unwrap_or(120_000).min(600_000))),
        check_id: action.as_ref().map(|job| job.check.id.clone()),
        folder: if folder.is_empty() { ".".into() } else { folder },
        state: Mutex::new(State { job: Some(job), output: Output::default(), stop_reason: None, finished: None,
            last_output: started, expires }),
        done: Notify::new(),
        stdin: tokio::sync::Mutex::new(action.is_none().then(|| { #[cfg(windows)] { tokio::fs::File::from_std(std::os::windows::io::OwnedHandle::from(input).into()) } #[cfg(unix)] { tokio::fs::File::from_std(std::os::unix::io::OwnedFd::from(input).into()) } })),
        cursor: Arc::new(tokio::sync::Mutex::new(Cursor::default())),
    });
    registry.running.push(session.clone());
    let reader_session = session.clone();
    let reader = tokio::task::spawn_blocking(move || {
        let mut output = output;
        let mut chunk = [0; 8192];
        while let Ok(n @ 1..) = output.read(&mut chunk) {
            let mut state = reader_session.state.lock().unwrap();
            state.output.push(&chunk[..n]);
            state.last_output = Instant::now();
        }
    });
    session.event("started");
    tokio::spawn(monitor(session.clone(), process, reader, action));
    Ok(session)
}

async fn monitor(session: Arc<Session>, process: ProcessHandle, mut reader: tokio::task::JoinHandle<()>, action: Option<ActionJob>) {
    let mut tick = tokio::time::interval(UPDATE_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut published = 0;
    let exit_code = loop {
        tick.tick().await;
        let expired = session.state.lock().unwrap().expires.filter(|e| Instant::now() >= e.at);
        if let Some(expiry) = expired { let _ = session.stop(expiry.reason); }
        let (active, output_bytes) = {
            let state = session.state.lock().unwrap();
            (state.job.as_ref().expect("running command has a job").active(), state.output.total)
        };
        match active {
            Ok(true) => {
                if output_bytes != published {
                    published = output_bytes;
                    session.event("output");
                }
            }
            Ok(false) => break platform::exit_code(&process).ok(),
            Err(_) => break None,
        }
    };
    // Closing the job also terminates it if Windows could not report its status.
    drop(session.state.lock().unwrap().job.take());
    let check = action.map(|action| {
        drop(action.pins);
        action.check
    });
    let at = crate::store::now();
    let elapsed = session.started.elapsed().as_secs();
    let drained = matches!(tokio::time::timeout(Duration::from_secs(2), &mut reader).await, Ok(Ok(())));
    let check = if let Some(check) = check {
        let _files = tools::FILES.lock().await;
        let mut finished = {
            let state = session.state.lock().unwrap();
            let stop_reason = match state.stop_reason {
                Some(StopReason::Timeout) => checks::StopReason::Timeout,
                Some(_) => checks::StopReason::Stopped,
                None if exit_code.is_some() => checks::StopReason::Exited,
                None => checks::StopReason::Stopped,
            };
            checks::Finished {
                ended_at: Some(at), exit_code, stop_reason, output_bytes: state.output.total,
                output_tail: state.output.since(0).output,
                error: (state.stop_reason.is_none() && exit_code.is_none())
                    .then(|| "Windows could not report the command's exit status.".into()),
            }
        };
        let current = if finished.stop_reason == checks::StopReason::Exited
            && matches!(check.workspace, checks::Workspace::Git { .. })
        {
            Some(checks::snapshot(&session.project, Duration::from_secs(3)).await)
        } else {
            None
        };
        if !drained && finished.error.is_none() {
            finished.error = Some("The command's output could not be drained.".into());
        }
        Some(check.finish(finished, current))
    } else {
        None
    };
    let completion = if session.turn.is_some() {
        let scrub = action_scrub(&session.project);
        let (output, tail, reason) = {
            let state = session.state.lock().unwrap();
            (state.output.recall(&scrub), recent_lines(&state.output, Some(&scrub), true), state.stop_reason)
        };
        let id = &session.recall_id;
        let recall = match crate::chat::recall::save_output(&session.owner, id, &output) {
            Ok(()) if !output.is_empty() => format!("\nUse recall with id command-{id} for more output."),
            Ok(()) => String::new(),
            Err(e) => {
                crate::log::add(format!("recall: command output could not be saved ({e})"));
                "\nRecall output could not be saved.".to_string()
            }
        };
        let summary: String = scrub.text(&session.command).split_whitespace().collect::<Vec<_>>()
            .join(" ").chars().take(160).collect();
        let status = reason.map(|r| r.message().to_owned())
            .or_else(|| exit_code.map(|code| format!("Exit code {code}.")))
            .unwrap_or_else(|| "Exit status unavailable.".into());
        let tail = if tail.is_empty() { tail } else { format!("\nLast output\n{tail}") };
        let text = format!("Command {} ended [command-{id}] ({elapsed} s): {summary}\n{status}{tail}{recall}", session.id);
        Some(Completion { owner: session.owner.clone(), project: session.project.clone(),
            id: session.recall_id.clone(), text, session: Arc::downgrade(&session) })
    } else {
        None
    };
    {
        let mut registry = COMMANDS.lock().unwrap();
        registry.completions.extend(completion.filter(|c| crate::store::chat_exists(&c.owner)));
        session.state.lock().unwrap().finished = Some(Finished { at, exit_code, check });
        registry.finish(&session);
    }
    session.done.notify_waiters();
    session.event("ended");
    drop(session.stdin.lock().await.take());
}

pub async fn write_stdin(id: u64, owner: &str, project: &Path, chars: &str, kill: bool, yield_ms: Option<u64>) -> Result<Value, String> {
    let missing = || format!("No running command with session_id {id} in this project.");
    let id = u32::try_from(id).map_err(|_| format!("No running command with session_id {id}."))?;
    let session = COMMANDS.lock().unwrap().get(id, owner).filter(|s| s.project == project).ok_or_else(missing)?;
    let cursor = session.cursor.clone().try_lock_owned().map_err(|_| missing())?;
    if !cursor.yielded { return Err(missing()); }
    if kill {
        session.stop(StopReason::Tool)?;
        return wait(&session, cursor, 2_000).await;
    }
    if !chars.is_empty() {
        if session.action { return Err("Project actions use fixed arguments and do not accept input.".into()); }
        let mut input = session.stdin.lock().await;
        if session.state.lock().unwrap().stop_reason.is_none() {
            let result = match input.as_mut() {
                Some(w) => match tokio::time::timeout(cap(Duration::from_secs(5)), async {
                    w.write_all(chars.as_bytes()).await?;
                    w.flush().await
                }).await {
                    Ok(Ok(())) => Ok(()),
                    Ok(Err(e)) => Err(format!("Could not write to the command: {e}")),
                    Err(_) => Err("The command is not reading its input; part of it may have been sent.".into()),
                },
                None => Err("That command's input is closed.".into()),
            };
            if session.state.lock().unwrap().stop_reason.is_none() { result?; }
        }
    }
    wait(&session, cursor, yield_ms.unwrap_or(5_000)).await
}

/// End every active command belonging to a stopped subagent.
pub fn kill_owned(owner: &str) {
    kill_where(|s| s.owner == owner, StopReason::Turn);
}

pub(crate) fn stop_owned(owner: &str) {
    kill_where(|s| s.owner == owner, StopReason::User);
}

pub(crate) fn forget_owned(owner: &str) {
    stop_owned(owner);
    COMMANDS.lock().unwrap().completions.retain(|c| c.owner != owner);
}

/// End the timed commands started in this turn, including commands with an MCP wait in progress.
pub async fn kill_turn(turn: u64) {
    kill_where(|s| s.turn == Some(turn) && !s.keep_running, StopReason::Turn);
}

fn kill_where(pick: impl Fn(&Session) -> bool, reason: StopReason) {
    let registry = COMMANDS.lock().unwrap();
    for session in registry.running.iter().filter(|s| pick(s)) {
        let _ = session.stop(reason);
    }
}

pub(crate) fn turn_ended(turn: u64) {
    let end = Expiry::new(Instant::now(), crate::store::now(), TURN_END_LIMIT, StopReason::TurnEndLimit);
    let registry = COMMANDS.lock().unwrap();
    for s in registry.running.iter().filter(|s| s.turn == Some(turn) && !s.action && !s.keep_running) {
        let mut state = s.state.lock().unwrap();
        if state.job.is_some() && state.stop_reason.is_none() && state.expires.is_some_and(|e| e.at > end.at) {
            state.expires = Expiry::after_turn(state.expires, end);
            drop(state);
            s.event("updated");
        }
    }
}

async fn wait(s: &Session, mut cursor: tokio::sync::OwnedMutexGuard<Cursor>, yield_ms: u64) -> Result<Value, String> {
    let end = Instant::now() + cap(Duration::from_millis(yield_ms.clamp(100, MAX_YIELD_MS)));
    let mut tick = tokio::time::interval(UPDATE_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let scrub = (s.action || s.turn.is_some()).then(|| action_scrub(&s.project));
    let mut return_now = false;
    let (state, now, (estimate, silent, prompt)) = loop {
        let done = s.done.notified();
        let stop = crate::chat::STOP_SIGNAL.notified();
        tokio::pin!(done, stop);
        done.as_mut().enable();
        stop.as_mut().enable();
        {
            let state = s.state.lock().unwrap();
            let now = Instant::now();
            let signals = cursor.signals(s.estimate, &state, now);
            if return_now || now >= end || state.finished.is_some() || signals.0 || signals.1
                || (signals.2.is_some() && cursor.prompt_seen != Some(state.output.total)) {
                break (state, now, signals);
            }
        }
        if let Some(turn) = crate::chat::stopped_turn(&s.owner) {
            if s.turn != Some(turn) || s.keep_running {
                return_now = true;
                continue;
            }
            s.stop(StopReason::Turn)?;
        }
        tokio::select! {
            _ = &mut done => {}
            _ = tokio::time::sleep_until(end) => {}
            _ = &mut stop => {}
            _ = tick.tick(), if !s.action => {}
        }
    };
    let (snapshot, seen) = if let Some(scrub) = &scrub {
        model_output(&state.output, cursor.seen, state.finished.is_some(), scrub)
    } else {
        (state.output.since(cursor.seen), state.output.total)
    };
    cursor.seen = seen;
    let output = if snapshot.dropped_bytes == 0 { clip(&snapshot.output) } else {
        format!("[... {} bytes omitted ...]\n{}", snapshot.dropped_bytes, clip(&snapshot.output))
    };
    cursor.yielded = state.finished.is_none();
    let mut result = match &state.finished {
        Some(status) => json!({ "exit_code": status.exit_code, "output": output }),
        None => {
            let since_output = now.saturating_duration_since(state.last_output).as_secs();
            let mut result = json!({ "running": true, "session_id": s.id, "output": output,
                "elapsed_ms": now.duration_since(s.started).as_millis() as u64, "seconds_since_output": since_output });
            if !s.action {
                if output.is_empty() && state.output.total > 0 {
                    result["recent_output"] = json!(recent_lines(&state.output, scrub.as_ref(), false));
                }
                if let Some(prompt) = prompt {
                    cursor.prompt_seen = Some(state.output.total);
                    result["possible_prompt"] = json!(if let Some(scrub) = &scrub { scrub.line(&prompt) } else { prompt });
                }
                if let Some(notice) = cursor.notice(estimate, silent, state.output.total) {
                    result["notice"] = json!(notice);
                }
            }
            result
        },
    };
    if s.turn.is_some() { result["recall_output"] = json!(s.recall_id); }
    if let Some(reason) = state.stop_reason {
        result["stopped"] = json!(true);
        result["stop_reason"] = json!(reason);
        result["message"] = json!(reason.message());
    }
    if let Some(id) = &s.check_id {
        add_check(&mut result, id, state.finished.as_ref().and_then(|status| status.check.as_ref()));
    }
    if state.finished.is_some() {
        let _ = FINAL_READ.try_with(|held| held.replace(Some(cursor)));
    }
    Ok(result)
}

fn recent_lines(output: &Output, scrub: Option<&Scrub>, finished: bool) -> String {
    let snapshot = output.since(0);
    let mut text = snapshot.output.as_str();
    if snapshot.dropped_bytes != 0 { text = text.split_once('\n').map_or("", |(_, rest)| rest); }
    if !finished { text = text.rsplit_once('\n').map_or("", |(lines, _)| lines); }
    let text = match scrub {
        Some(scrub) if finished => scrub.text(text),
        Some(scrub) => scrub.line(text),
        None => text.to_owned(),
    };
    let tail: Vec<_> = text.lines().rev().take(20).collect();
    let tail = tail.into_iter().rev().collect::<Vec<_>>().join("\n");
    const MAX_TAIL: usize = 1500;
    tail[tail.ceil_char_boundary(tail.len().saturating_sub(MAX_TAIL))..].to_owned()
}

fn add_check(result: &mut Value, id: &str, state: Option<&Result<checks::CheckState, String>>) {
    result["check_id"] = json!(id);
    match state {
        Some(Ok(state)) => result["check_state"] = json!(state),
        Some(Err(error)) => result["check_error"] = json!(error),
        None => result["check_state"] = json!("running"),
    }
}

fn action_scrub(project: &Path) -> Scrub {
    let mut private = crate::chat::account_details();
    private.extend(std::env::var("USERNAME").ok().filter(|name| !name.is_empty()));
    Scrub::new(project, std::env::var_os("USERPROFILE").map(PathBuf::from).as_deref(), &private)
}

pub(crate) fn history_scrubber(project: &Path) -> impl Fn(&str) -> String {
    let scrub = action_scrub(project);
    move |text| scrub.text(text)
}

pub(crate) fn private_output(project: &Path) -> impl Fn(&str) -> String {
    let scrub = history_scrubber(project);
    move |text| {
        scrub(text).split_inclusive('\n').map(|line| {
            let lower = line.to_ascii_lowercase();
            if ["sapisid", "__secure-", "d2zjae", "snlmoe", "qkiaye", "ylro7b",
                "pi9wob", "fdrfje", "gsessionid"].iter().any(|key| lower.contains(key)) {
                hidden_line(line, "[A line with session data was left out]")
            } else if crate::chat::has_absolute_path(line) || line.split_whitespace().any(|part| {
                part.trim_start_matches(['\'', '"', '[', '(', '=']).starts_with('/')
            }) {
                hidden_line(line, "[A line with an absolute path was left out]")
            } else {
                line.to_owned()
            }
        }).collect()
    }
}

pub(crate) struct ScriptOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}

pub(crate) async fn capture_script(
    cmd: &str, root: &Path, data: Vec<u8>, deadline: std::time::Instant, limit: usize,
) -> Result<ScriptOutput, String> {
    use std::io::{Read as _, Write as _};
    let timeout = || ScriptOutput { exit_code: None, stdout: String::new(), stderr: String::new(), truncated: false };
    if std::time::Instant::now() >= deadline { return Ok(timeout()); }
    let shell = shell_path().map_err(|_| "The local shell is unavailable.")?;
    #[cfg(windows)]
    let script = format!("[Console]::OutputEncoding=[Text.Encoding]::UTF8; $OutputEncoding=[Text.Encoding]::UTF8; {cmd}");
    #[cfg(windows)]
    let args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script];
    #[cfg(not(windows))]
    let args = ["-c", cmd];
    let platform::Process { job, process, output, mut input, stderr } =
        platform::spawn_program_io(shell, &args, root, true, None).map_err(|error| {
            format!("Could not start the local shell (OS code {}).", error.raw_os_error().unwrap_or(0))
        })?;
    let read = move |mut pipe: std::io::PipeReader| {
        let mut out = Vec::new();
        let mut buf = [0; 4096];
        let mut truncated = false;
        loop {
            let n = pipe.read(&mut buf)?;
            if n == 0 { break; }
            let keep = n.min(limit.saturating_sub(out.len()));
            out.extend_from_slice(&buf[..keep]);
            truncated |= keep < n;
        }
        Ok::<_, std::io::Error>((String::from_utf8_lossy(&out).into_owned(), truncated))
    };
    let writer = tokio::task::spawn_blocking(move || input.write_all(&data));
    let stdout = tokio::task::spawn_blocking(move || read(output));
    let stderr = tokio::task::spawn_blocking(move || read(stderr.expect("separate stderr")));
    let mut wait = tokio::task::spawn_blocking(move || platform::wait_exit(&process));
    let exit = tokio::time::timeout_at(deadline.into(), &mut wait).await;
    // Descendants can hold a pipe after the shell exits. Closing the job ends those too.
    drop(job);
    let exit_code = match exit {
        Ok(Ok(Ok(code))) => Some(code),
        Ok(_) => return Err("Could not read the local shell exit code.".into()),
        Err(_) => { let _ = wait.await; None }
    };
    let _ = writer.await;
    let (stdout, a) = stdout.await.ok().and_then(Result::ok).ok_or("Could not read local shell output.")?;
    let (stderr, b) = stderr.await.ok().and_then(Result::ok).ok_or("Could not read local shell errors.")?;
    let scrub = private_output(root);
    let bound = |text: String| {
        let mut text = scrub(&text);
        let clipped = text.len() > limit;
        text.truncate(text.floor_char_boundary(limit.min(text.len())));
        (text, clipped)
    };
    let (stdout, c) = bound(stdout);
    let (stderr, d) = bound(stderr);
    Ok(ScriptOutput { exit_code, stdout, stderr, truncated: a || b || c || d })
}

pub(crate) struct ProtocolJob(platform::Job);

impl ProtocolJob {
    pub(crate) fn stop(&self) { let _ = self.0.stop(); }
}

pub(crate) struct ProtocolStdio {
    pub(crate) job: Arc<ProtocolJob>,
    pub(crate) input: std::io::PipeWriter,
    pub(crate) stdout: std::io::PipeReader,
    pub(crate) stderr: std::io::PipeReader,
}

pub(crate) fn spawn_protocol(
    program: &Path, args: &[String], root: &Path, overrides: &std::collections::BTreeMap<String, String>,
) -> Result<ProtocolStdio, String> {
    const BASE: &[&str] = &["PATH", "PATHEXT", "SYSTEMROOT", "SYSTEMDRIVE", "WINDIR", "COMSPEC",
        "HOME", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "TEMP", "TMP", "PROGRAMFILES", "PROGRAMFILES(X86)",
        "PROGRAMDATA", "LANG"];
    let mut env: Vec<_> = std::env::vars_os().filter(|(key, _)| {
        BASE.iter().any(|allowed| key.eq_ignore_ascii_case(std::ffi::OsStr::new(allowed)))
            && !overrides.keys().any(|name| key.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
    }).collect();
    env.extend(overrides.iter().map(|(key, value)| (key.into(), value.into())));
    let platform::Process { job, input, output, stderr, .. } =
        platform::spawn_program_io(program, args, root, true, Some(&env))
            .map_err(|error| format!("Could not start MCP server (OS code {}).", error.raw_os_error().unwrap_or(0)))?;
    Ok(ProtocolStdio { job: Arc::new(ProtocolJob(job)), input, stdout: output,
        stderr: stderr.expect("separate protocol stderr") })
}

pub(crate) async fn run_bang(command: &str, root: &Path) -> Result<crate::store::BangEntry, String> {
    const OUTPUT_LIMIT: usize = 12 * 1024;
    let started = std::time::Instant::now();
    let result = capture_script(command, root, Vec::new(), started + Duration::from_secs(60), OUTPUT_LIMIT).await?;
    let mut output = result.stdout;
    if !result.stderr.is_empty() {
        if !output.is_empty() && !output.ends_with('\n') { output.push('\n'); }
        output.push_str(&result.stderr);
    }
    if result.exit_code.is_none() {
        output.insert_str(0, "[Local command timed out after 60 seconds.]\n");
    }
    let truncated = result.truncated || output.len() > OUTPUT_LIMIT;
    output.truncate(output.floor_char_boundary(output.len().min(OUTPUT_LIMIT)));
    Ok(crate::store::BangEntry {
        id: crate::store::new_id(), command: private_output(root)(command), exit_code: result.exit_code,
        output, truncated, duration_ms: started.elapsed().as_millis() as u64,
        time: crate::store::now(), included: true,
    })
}

/// What an action's output must not carry to Google, and what stands in for it. Lines stay whole,
/// so Gemini still sees where a test failed: the project folder becomes `.`, the user's folder `~`
/// (both hold the Windows user name) and a known account name or email `[account]`.
struct Scrub { paths: Vec<(String, &'static str)>, private: Vec<String> }

impl Scrub {
    fn text(&self, text: &str) -> String {
        let mut private_key = false;
        text.split_inclusive('\n').map(|line| self.record_line(line, &mut private_key)).collect()
    }

    fn record_line(&self, line: &str, private_key: &mut bool) -> String {
        let lower = line.to_ascii_lowercase();
        if lower.contains("-----begin ") && lower.contains("private key-----") { *private_key = true; }
        if *private_key {
            if lower.contains("-----end ") && lower.contains("private key-----") { *private_key = false; }
            return hidden_line(line, "[A line with credentials was left out]");
        }
        // Saved history only: Gemini's live output keeps such lines (`token: string` in a grep is code).
        static CREDENTIAL: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r"(?i)(?:\b(?:authorization|cookie|set-cookie|(?:[a-z0-9_]+_)?(?:api[_-]?key|token|secret|password))\s*['\x22]?\s*[:=]\s*\S|\bbearer\s+[a-z0-9._~+/=-]{8,}|\b(?:gh[pousr]_|github_pat_|AIza|sk-|ya29\.)[a-z0-9_-]{12,}|\beyJ[a-z0-9_-]+\.[a-z0-9_-]+\.[a-z0-9_-]+)").unwrap()
        });
        if CREDENTIAL.is_match(line) { return hidden_line(line, "[A line with credentials was left out]"); }
        self.line(line)
    }

    fn new(project: &Path, home: Option<&Path>, private: &[String]) -> Self {
        let mut paths = Vec::new();
        for (path, with) in [(Some(project), "."), (home, "~")] {
            let Some(path) = path else { continue };
            let display = crate::browse::display_path(path);
            let text = display.trim_end_matches(['\\', '/']).to_ascii_lowercase();
            if text.len() < 4 { continue; } // never a bare drive
            let verbatim = match text.strip_prefix(r"\\") {
                Some(unc) => format!(r"\\?\unc\{unc}"),
                None => format!(r"\\?\{text}"),
            };
            paths.push((verbatim.replace('/', "\\"), with));
            paths.push((verbatim.replace('\\', "/"), with));
            paths.push((text.replace('/', "\\"), with));
            paths.push((text.replace('\\', "/"), with));
        }
        let home_name = home.and_then(Path::file_name).and_then(|name| name.to_str());
        Scrub { paths, private: private.iter().map(String::as_str).chain(home_name)
            .map(str::to_ascii_lowercase).filter(|v| !v.is_empty()).collect() }
    }

    fn line(&self, line: &str) -> String {
        let mut line = strip_controls(line);
        for (path, with) in &self.paths { line = replace_ascii_ci(&line, path, with); }
        for value in &self.private { line = replace_ascii_ci(&line, value, "[account]"); }
        static USER_PATH: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
            regex::Regex::new(r#"(?i)(^|[^a-z0-9])(?:[a-z]:[\\/]+(?:users|documents and settings)[\\/]+|/(?:home|users)/)[^\\/"'\r\n]+"#).unwrap()
        });
        if let std::borrow::Cow::Owned(redacted) = USER_PATH.replace_all(&line, "${1}[home]") { line = redacted; }
        // A name with non-ASCII capitals that ASCII matching missed: leave the line out.
        if self.private.iter().any(|value| line.to_lowercase().contains(&value.to_lowercase())) {
            return hidden_line(&line, "[A line with account details was left out]");
        }
        // Other absolute paths stay (C:\Program Files\…, URLs): the user name, the one private part a
        // path can hold, is already replaced above.
        line
    }
}

fn hidden_line(line: &str, message: &str) -> String {
    format!("{message}{}", if line.ends_with('\n') { "\n" } else { "" })
}

/// Case-insensitive for ASCII letters, as Windows paths are; byte offsets stay valid because only
/// ASCII bytes change case.
fn replace_ascii_ci(hay: &str, needle: &str, with: &str) -> String {
    let lower = hay.to_ascii_lowercase();
    let mut out = String::with_capacity(hay.len());
    let mut at = 0;
    while let Some(i) = lower[at..].find(needle) {
        out.push_str(&hay[at..at + i]);
        out.push_str(with);
        at += i + needle.len();
    }
    out.push_str(&hay[at..]);
    out
}

/// Terminal colour and cursor codes and other control characters, removed (tab and line ends stay).
fn strip_controls(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\x1b' {
            match chars.peek() {
                Some('[') => { chars.next(); for c in chars.by_ref() { if ('\x40'..='\x7e').contains(&c) { break; } } }
                Some(']') => { chars.next(); while let Some(c) = chars.next() { if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) { break; } } }
                _ => { chars.next(); }
            }
        } else if !c.is_control() || matches!(c, '\t' | '\r' | '\n') {
            out.push(c);
        }
    }
    out
}

/// A poll never exposes the tail of an unfinished or discarded line.
fn model_output(output: &Output, seen: u64, finished: bool, scrub: &Scrub) -> (OutputSnapshot, u64) {
    let first = output.total - output.bytes.len() as u64;
    let start = seen.max(first);
    let bytes: Vec<_> = output.bytes.iter().skip((start - first) as usize).copied().collect();
    let len = if finished { bytes.len() } else { bytes.iter().rposition(|&byte| byte == b'\n').map_or(0, |end| end + 1) };
    if len == 0 {
        return (OutputSnapshot { output: String::new(), dropped_bytes: 0 }, seen);
    }
    let lost = seen < first;
    let mut lines = bytes[..len].split_inclusive(|&byte| byte == b'\n');
    if lost { lines.next(); }
    let mut text = String::new();
    // The local commands panel keeps the original output; only what goes to Gemini is scrubbed.
    for line in lines { text.push_str(&scrub.line(&String::from_utf8_lossy(line))); }
    (OutputSnapshot { output: text, dropped_bytes: first.saturating_sub(seen) }, start + len as u64)
}

/// Keep the start and the end of long output; the end usually holds the error.
fn clip(s: &str) -> String {
    let n = s.chars().count();
    if n <= MAX_OUT { return s.to_string(); }
    let head: String = s.chars().take(MAX_OUT * 2 / 5).collect();
    let tail: String = s.chars().skip(n - MAX_OUT * 3 / 5).collect();
    format!("{head}\n[... {} characters omitted ...]\n{tail}", n - MAX_OUT)
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    use ::windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT}, System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject}};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};

    #[test]
    fn possible_prompt_requires_a_short_unfinished_prompt_like_line() {
        for (bytes, expected) in [
            ("output\r\nContinue? [Y/N]  ", Some("Continue? [Y/N]")),
            ("Continue (Y/N)", Some("Continue (Y/N)")),
            ("\x1b[33mPath:\x1b[0m", Some("Path:")),
            ("Password:", Some("Password:")),
            ("Continue?\r\n", None),
            ("Continuing...", None),
            ("", None),
        ] {
            let mut output = Output::default();
            output.push(bytes.as_bytes());
            assert_eq!(output.prompt().as_deref(), expected, "{bytes:?}");
        }
        let mut output = Output::default();
        output.push(format!("{}?", "x".repeat(512)).as_bytes());
        assert!(output.prompt().is_none());
    }

    #[test]
    fn estimate_is_once_and_output_rearms_silence() {
        let now = Instant::now();
        let estimate = Some(now + Duration::from_secs(2));
        let mut state = State { job: None, output: Output::default(), stop_reason: None,
            finished: None, last_output: now, expires: None };
        state.output.push(b"Continue?");
        let mut cursor = Cursor::default();
        assert_eq!(cursor.signals(estimate, &state, now), (false, false, None));
        let (passed, silent, prompt) = cursor.signals(estimate, &state, now + PROMPT_DELAY);
        assert_eq!((passed, silent, prompt.as_deref()), (false, false, Some("Continue?")));
        let (passed, silent, _) = cursor.signals(estimate, &state, now + SILENCE);
        assert_eq!((passed, silent), (true, true));
        assert!(cursor.notice(passed, silent, state.output.total).unwrap().starts_with("Estimate passed and 30 s without output."));
        let (passed, silent, _) = cursor.signals(estimate, &state, now + SILENCE * 2);
        assert!(cursor.notice(passed, silent, state.output.total).is_none());
        state.output.push(b"\nWorking\n");
        state.last_output = now + SILENCE * 2;
        assert_eq!(cursor.signals(estimate, &state, state.last_output), (false, false, None));
        let (passed, silent, _) = cursor.signals(estimate, &state, state.last_output + SILENCE);
        assert!(cursor.notice(passed, silent, state.output.total).unwrap().starts_with("30 s without output."));
    }

    #[test]
    fn expiry_keeps_the_first_deadline_and_skips_unlimited_jobs() {
        let now = Instant::now();
        let total = Expiry::new(now, 1000, TOTAL_LIMIT, StopReason::TotalLimit);
        let early_end = Expiry::new(now, 1000, TURN_END_LIMIT, StopReason::TurnEndLimit);
        let picked = Expiry::after_turn(Some(total), early_end).unwrap();
        assert_eq!((picked.wall_ms, picked.reason), (601_000, StopReason::TurnEndLimit));
        let late_end = Expiry::new(now + TOTAL_LIMIT, 3_601_000, TURN_END_LIMIT, StopReason::TurnEndLimit);
        let picked = Expiry::after_turn(Some(total), late_end).unwrap();
        assert_eq!((picked.wall_ms, picked.reason), (3_601_000, StopReason::TotalLimit));
        assert!(Expiry::after_turn(None, early_end).is_none());
    }

    #[test]
    fn completions_are_delivered_once_in_the_owning_chat_and_project() {
        let _store = crate::store::TEST_STORE.lock().unwrap();
        let fixture = crate::agent_files::tests::Fixture::new();
        let project = &fixture.0;
        crate::store::load(project.join("chats.json")).unwrap();
        let registered = crate::store::add_project(project.display().to_string());
        let chat = crate::store::start_turn(None, &[], None, &registered.id, "Prompt", Default::default(), None).unwrap();
        let other = crate::store::start_turn(None, &[], None, &registered.id, "Other", Default::default(), None).unwrap();
        let item = |id: &str| Completion { owner: chat.clone(), project: project.clone(),
            id: id.into(), text: id.into(), session: Weak::new() };
        COMMANDS.lock().unwrap().completions.extend([item("final-read"), item("unseen")]);
        assert!(completions(&other, project, None).text().is_none());
        assert!(completions(&chat, &project.join("another-project"), None).text().is_none());
        {
            let batch = completions(&chat, project, Some("final-read"));
            assert_eq!(batch.text().as_deref(), Some("unseen"));
            assert!(completions(&chat, project, None).text().is_none(), "a pending send reserves its notices");
        }
        let mut retry = completions(&chat, project, Some("final-read"));
        assert_eq!(retry.text().as_deref(), Some("unseen"), "a failed send releases its reservation");
        retry.delivered();
        assert!(completions(&chat, project, None).text().is_none());

        crate::chat::recall::save_output(&chat, "unseen", "last output").unwrap();
        let lookup = json!({ "id": "command-unseen" });
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        assert_eq!(crate::chat::recall::call(&chat, project, &lookup, deadline).unwrap()["text"], "last output");
        assert!(crate::chat::recall::call(&other, project, &lookup, deadline).is_err());
    }

    #[test]
    fn recall_keeps_scrubbed_head_and_tail_under_the_disk_cap() {
        let mut output = Output::default();
        output.push(b"hello C:\\Users\\Alice\\project\\a.txt\n");
        output.push("discarded logs\n".repeat(8_000).as_bytes());
        output.push(b"last C:\\Users\\Alice\\Downloads\\file alice@example.test\nforeign C:\\Users\\Bob\\file\nAPI_TOKEN=private-value\n-----BEGIN PRIVATE KEY-----\nprivate-key-body\n-----END PRIVATE KEY-----\n");
        let scrub = Scrub::new(Path::new(r"C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")),
            &["alice@example.test".into()]);
        let recorded = crate::chat::recall::clip_output(&output.recall(&scrub));
        assert!(recorded.len() <= MAX_BUF);
        assert!(recorded.starts_with(r"hello .\a.txt"));
        assert!(recorded.contains(r"last ~\Downloads\file [account]"));
        assert!(recorded.contains(r"foreign [home]\file"));
        assert!(recorded.contains("bytes omitted"));
        for private in ["Alice", "alice@example.test", "private-value", "private-key-body"] {
            assert!(!recorded.contains(private));
        }
        assert_eq!(recorded.matches("bytes omitted").count(), 1);
        assert!(recorded.contains("raw"));
        // Gemini's live output keeps code that only looks like a credential; saved history hides it.
        assert_eq!(scrub.line("src/a.ts:3:  token: string;
"), "src/a.ts:3:  token: string;
");
        assert!(scrub.text("src/a.ts:3:  token: string;
").starts_with("[A line with credentials"));
    }

    fn nested_shell(script: &str) -> String {
        use base64::Engine;
        let bytes: Vec<_> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        let encoded = base64::engine::general_purpose::STANDARD.encode(bytes);
        let shell = platform::shell().unwrap().display().to_string().replace('\'', "''");
        format!("$start = [Diagnostics.ProcessStartInfo]::new('{shell}', '-NoProfile -EncodedCommand {encoded}'); \
            $start.UseShellExecute = $false; $p = [Diagnostics.Process]::Start($start)")
    }

    fn handle(pid: &str) -> ProcessHandle {
        let opened = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid.parse().unwrap()) }.unwrap();
        let process = unsafe { ProcessHandle::from_raw_handle(opened.0) };
        assert_eq!(unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 0) }, WAIT_TIMEOUT);
        process
    }

    #[tokio::test]
    async fn expiry_stops_the_root_child_and_grandchild_without_a_poll() {
        let dir = std::env::temp_dir();
        let child = format!("{}; Write-Output ('grandchild=' + $p.Id); Start-Sleep -Seconds 60", nested_shell("Start-Sleep -Seconds 60"));
        let root = format!("Write-Output ('root=' + $PID); {}; Write-Output ('child=' + $p.Id); Start-Sleep -Seconds 60", nested_shell(&child));
        let owner = "expiry-tree-test";
        let result = exec(&root, &dir, owner, &dir, Some(100), RuntimeOptions::default()).await.unwrap();
        let id = result["session_id"].as_u64().unwrap() as u32;
        let session = COMMANDS.lock().unwrap().get(id, owner).unwrap();
        let processes = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let text = output(owner, id).unwrap().output;
                if text.ends_with('\n') {
                    let pids = ["root=", "child=", "grandchild="].map(|prefix| {
                        text.lines().find_map(|line| line.strip_prefix(prefix))
                    });
                    if let [Some(root), Some(child), Some(grandchild)] = pids {
                        break [handle(root), handle(child), handle(grandchild)];
                    }
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }).await.unwrap();
        // Shorten the production deadline after the handles prove all three processes are alive.
        session.state.lock().unwrap().expires = Some(Expiry::new(Instant::now(), crate::store::now(),
            Duration::from_millis(200), StopReason::TotalLimit));
        tokio::time::timeout(Duration::from_secs(5), async {
            while list(owner)[0]["ended_at"].is_null() { tokio::time::sleep(Duration::from_millis(25)).await; }
        }).await.unwrap();
        assert_eq!(list(owner)[0]["stop_reason"], "total_limit");
        assert!(list(owner)[0]["expires_at"].is_null());
        for process in &processes {
            // Termination is asynchronous: the session ends before Windows finishes tearing down the tree.
            assert_eq!(unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 5000) }, WAIT_OBJECT_0);
        }
    }

    #[tokio::test]
    async fn job_stop_and_close_end_child_and_grandchild() {
        let dir = std::env::temp_dir();
        let child = format!("{}; Write-Output ('grandchild=' + $p.Id); Start-Sleep -Seconds 60", nested_shell("Start-Sleep -Seconds 60"));
        let root = format!("{}; Write-Output ('child=' + $p.Id); Start-Sleep -Seconds 60", nested_shell(&child));
        let owner = "tree-test";
        let r = exec(&root, &dir, owner, &dir, Some(100), RuntimeOptions::default()).await.unwrap();
        let id = r["session_id"].as_u64().unwrap() as u32;
        assert!(output("other-chat", id).is_err());
        assert!(stop("other-chat", id).is_err());
        let snapshot = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let text = output(owner, id).unwrap().output;
                if text.lines().any(|line| line.starts_with("grandchild="))
                    && text.lines().any(|line| line.starts_with("child=")) && text.ends_with('\n') {
                    break text;
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        }).await.unwrap();
        let child_pid = snapshot.lines().find_map(|line| line.strip_prefix("child=")).unwrap();
        let grandchild_pid = snapshot.lines().find_map(|line| line.strip_prefix("grandchild=")).unwrap();
        let child = handle(child_pid);
        let grandchild = handle(grandchild_pid);
        assert!(list(owner)[0]["ended_at"].is_null());
        stop(owner, id).unwrap();
        for process in [&child, &grandchild] {
            assert_eq!(unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 5_000) }, WAIT_OBJECT_0);
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            while list(owner)[0]["ended_at"].is_null() { tokio::time::sleep(Duration::from_millis(25)).await; }
        }).await.unwrap();
        assert_eq!(list(owner)[0]["stopped"], true);
        assert_eq!(output(owner, id).unwrap().output, snapshot);
        let result = write_stdin(u64::from(id), owner, &dir, "ignored after Stop", true, Some(100)).await.unwrap();
        assert_eq!(result["exit_code"], 1);
        assert_eq!(result["stopped"], true);
        assert_eq!(result["stop_reason"], "user");
        assert_eq!(result["message"], "The user stopped this command in Progravity.");
        assert!(write_stdin(u64::from(id), owner, &dir, "", false, Some(100)).await.is_err());

        let platform::Process { job, process, output: stdout, input: _input, .. } = platform::spawn(&root, &dir).unwrap();
        let (child, grandchild) = tokio::time::timeout(Duration::from_secs(10), tokio::task::spawn_blocking(move || {
            use std::io::BufRead;
            let (mut child, mut grandchild) = (None, None);
            for line in std::io::BufReader::new(stdout).lines() {
                let line = line.unwrap();
                if let Some(pid) = line.strip_prefix("child=") { child = Some(handle(pid)); }
                if let Some(pid) = line.strip_prefix("grandchild=") { grandchild = Some(handle(pid)); }
                if child.is_some() && grandchild.is_some() { break; }
            }
            (child.unwrap(), grandchild.unwrap())
        })).await.unwrap().unwrap();
        drop(job); // The same final-handle close that Windows performs when the app exits.
        for process in [&process, &child, &grandchild] {
            assert_eq!(unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 5_000) }, WAIT_OBJECT_0);
        }
    }

    #[test]
    fn output_keeps_the_tail_and_counts_discarded_bytes() {
        let mut buffer = Output::default();
        buffer.push(b"head");
        buffer.push(&vec![b'x'; MAX_BUF - 2]);
        buffer.push(b"tail");
        let all = buffer.since(0);
        assert_eq!(all.output.len(), MAX_BUF);
        assert_eq!(all.dropped_bytes, 6);
        assert!(all.output.ends_with("tail"));
        let since = buffer.since(buffer.total - 4);
        assert_eq!(since.output, "tail");
        assert_eq!(since.dropped_bytes, 0);
    }

    #[test]
    fn project_action_output_keeps_lines_and_hides_the_user_name_and_accounts() {
        let scrub = Scrub::new(Path::new(r"\\?\C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")), &["alice@example.com".to_owned()]);
        let mut buffer = Output::default();
        buffer.push(b"src/main.rs\nat test (C:\\Users\\ali");
        let (first, cursor) = model_output(&buffer, 0, false, &scrub);
        assert_eq!(first.output, "src/main.rs\n", "an unfinished line waits");
        buffer.push(b"ce\\PROJECT\\x.test.js:5:3)\n\x1b[31mFAIL\x1b[0m c:/users/alice/other/y.js\nAccount: Alice@");
        let (second, cursor) = model_output(&buffer, cursor, false, &scrub);
        assert_eq!(second.output, "at test (.\\x.test.js:5:3)\nFAIL ~/other/y.js\n");
        buffer.push(b"Example.com");
        let (last, _) = model_output(&buffer, cursor, true, &scrub);
        assert_eq!(last.output, "Account: [account]");
        assert_eq!(scrub.line(r"\\?\C:\Users\Alice\project\test.rs"), r".\test.rs");
        assert_eq!(scrub.line("Alice: failed"), "[account]: failed");
        for kept in [r"D:\cache\file", "  -> Local: http://localhost:5180/", r"C:\Program Files\nodejs\node.exe"] {
            assert_eq!(scrub.line(kept), kept, "a line without private details stays whole");
        }
    }

    #[test]
    fn a_native_action_passes_shell_metacharacters_as_one_literal_argument() {
        let fixture = crate::actions::tests::Fixture::new();
        let program = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap().join(r"System32\findstr.exe");
        let text = "spaces & echo INJECTED > marker.txt | more";
        std::fs::write(fixture.root.join("match.txt"), format!("{text}\r\n")).unwrap();
        let platform::Process { job: _job, process, mut output, input, .. } =
            platform::spawn_program(&program, &["/L", "/X", &format!("/C:{text}"), "match.txt"], &fixture.root).unwrap();
        drop(input);
        let mut result = String::new();
        output.read_to_string(&mut result).unwrap();
        assert_eq!(unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 5_000) }, WAIT_OBJECT_0);
        assert_eq!(platform::exit_code(&process).unwrap(), 0);
        assert_eq!(result.trim_end(), text);
        assert!(!fixture.root.join("marker.txt").exists());
    }

    #[tokio::test]
    async fn runs_and_resumes_only_for_the_owning_chat_and_project() {
        let dir = std::env::temp_dir();
        let r = exec("echo hello", &dir, "chat-a", &dir, None, RuntimeOptions::default()).await.unwrap();
        assert_eq!(r["exit_code"], 0);
        assert!(r["output"].as_str().unwrap().contains("hello"));

        let r = exec("exit 3", &dir, "chat-a", &dir, None, RuntimeOptions::default()).await.unwrap();
        assert_eq!(r["exit_code"], 3);

        let read = if cfg!(windows) { "[Console]::ReadLine()" } else { "read -r line; echo \"$line\"" };
        let r = exec(read, &dir, "chat-a", &dir, Some(300), RuntimeOptions::default()).await.unwrap();
        assert_eq!(r["running"], true);
        let id = r["session_id"].as_u64().unwrap();
        let other = dir.join("another-project");
        let denied = format!("No running command with session_id {id} in this project.");
        let wrong_project = write_stdin(id, "chat-a", &other, "", false, Some(100)).await;
        let wrong_chat = write_stdin(id, "chat-b", &dir, "", false, Some(100)).await;
        let r = write_stdin(id, "chat-a", &dir, "from-chat-a\n", false, None).await.unwrap();
        assert_eq!(wrong_project.unwrap_err(), denied);
        assert_eq!(wrong_chat.unwrap_err(), denied);
        assert_eq!(r["exit_code"], 0, "{r}");
        assert!(r["output"].as_str().unwrap().contains("from-chat-a"));
        assert!(write_stdin(id, "chat-a", &dir, "", false, None).await.is_err());

        let pending = exec(read, &dir, "chat-a", &dir, Some(100), RuntimeOptions::default()).await.unwrap();
        let id = pending["session_id"].as_u64().unwrap();
        let result = write_stdin(id, "chat-a", &dir, "", true, None).await.unwrap();
        assert_eq!(result["stop_reason"], "tool");

        assert_eq!(clip(&"x".repeat(MAX_OUT)).len(), MAX_OUT);
        assert!(clip(&"x".repeat(MAX_OUT + 10)).contains("10 characters omitted"));
    }
}

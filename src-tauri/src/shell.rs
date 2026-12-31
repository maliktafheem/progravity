//! Owns live shell jobs independently of any MCP reply, and keeps a bounded output tail for the UI.
pub(crate) mod approval;
pub(crate) mod asks;
pub(crate) mod programs;
mod script;
mod scrub;
pub(crate) mod tree;
pub(crate) mod watch;
#[cfg(windows)]
mod host;
#[cfg(windows)]
use crate::server::dpapi;
#[cfg(windows)]
mod runners;
#[cfg(windows)]
pub(crate) use runners::resume;
#[cfg(all(windows, test))]
pub(crate) use runners::reconnect_for_test;
#[cfg(any(windows, test))]
pub(crate) mod user_path;
#[cfg(windows)]
mod windows {
    #[cfg(harness)]
    pub(super) mod sandbox;
    #[cfg(not(harness))]
    include!("shell/windows/plain.rs");
    include!("shell/windows.rs");
}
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

use crate::{chat::{interaction::Config, wake::{self, News}}, checks, tools};
use scrub::{strip_controls, Scrub};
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

#[cfg_attr(not(windows), allow(dead_code))] // Windows only
fn pwsh(shell: &Path) -> bool {
    shell.file_name().is_some_and(|n| n.eq_ignore_ascii_case("pwsh.exe"))
}

/// Commands run in PowerShell 7 (a desktop install on PATH), else Windows PowerShell 5.1.
#[cfg_attr(not(windows), allow(dead_code))] // Windows only
pub fn is_pwsh() -> bool {
    platform::shell().is_ok_and(pwsh)
}

use serde::Serialize;
use serde_json::{json, Value};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, AtomicU32, Ordering}, Arc, Mutex, Weak},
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
/// The longest a background command may run when Gemini expects it to take long, such as training on a GPU.
const LONGEST: Duration = Duration::from_secs(24 * 3_600);
/// Long enough to catch a background command that fails at once.
const BACKGROUND_WAIT_MS: u64 = if cfg!(test) { 200 } else { 1_000 };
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

    fn last_line(&self, scrub: &Scrub) -> String {
        if self.total == 0 { return String::new(); }
        let tail = self.since(self.total.saturating_sub(4096));
        let complete = if tail.dropped_bytes > 0 { tail.output.split_once('\n').map_or("", |(_, rest)| rest) } else { &tail.output };
        scrub.text(complete).lines().rev().find(|s| !s.trim().is_empty()).unwrap_or("").chars().take(160).collect()
    }

    fn recall(&self, scrub: &Scrub) -> String {
        if self.total == self.bytes.len() as u64 { return scrub.text(&self.since(0).output); }
        let tail_start = self.bytes.len().saturating_sub(MAX_BUF / 2);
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
    /// The output is saved for `recall`.
    saved: bool,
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
            Self::TotalLimit => "The command reached its total time limit.",
        }
    }
}

struct State {
    force_at: Option<Instant>,
    slept: Duration,
    job: Option<platform::Job>,
    output: Output,
    stop_reason: Option<StopReason>,
    finished: Option<Finished>,
    last_output: Instant,
    expires: Option<Expiry>,
    watch: Option<watch::Watch>,
}

#[derive(Clone, Copy)]
struct Expiry {
    at: Instant,
    wall_ms: u64,
    reason: StopReason,
}

#[derive(Default)]
struct Reminders {
    warned: bool,
    checks: usize,
    last: Option<Instant>,
}

impl Reminders {
    fn due(&mut self, now: Instant, last_output: Instant, limit: Duration, left: Duration) -> Option<&'static str> {
        if !self.warned && left <= limit / 10 && now.saturating_duration_since(last_output) < Duration::from_secs(300) {
            self.warned = true;
            return Some("is near its time limit. Extend expected_runtime_ms with write_stdin if needed.");
        }
        let gap = [30, 60, 120].get(self.checks)?;
        if now.saturating_duration_since(self.last.unwrap_or(last_output).max(last_output)) < Duration::from_secs(gap * 60) { return None; }
        self.last = Some(now);
        self.checks += 1;
        Some("has been silent. Check its progress before deciding whether to wait.")
    }
}

impl Expiry {
    fn resume(&mut self, gap: Duration) {
        self.at += gap;
        self.wall_ms += gap.as_millis() as u64;
    }

    fn new(now: Instant, wall_ms: u64, limit: Duration, reason: StopReason) -> Self {
        Self { at: now + limit, wall_ms: wall_ms + limit.as_millis() as u64, reason }
    }

    fn after_turn(current: Option<Self>, end: Self) -> Option<Self> {
        current.map(|deadline| if end.at < deadline.at { end } else { deadline })
    }
}

/// A background command may run half as long again as Gemini expects, at least an hour and at most [`LONGEST`].
fn total_limit(options: &RuntimeOptions) -> Duration {
    let expected = options.expected_runtime_ms.filter(|_| options.background).unwrap_or_default();
    Duration::from_millis(expected.saturating_mul(3) / 2).clamp(TOTAL_LIMIT, LONGEST)
}

#[derive(Default)]
pub(crate) struct RuntimeOptions {
    pub cleanup: Option<String>,
    pub expected_runtime_ms: Option<u64>,
    pub keep_running: bool,
    /// The reply need not wait for it: its end sends the chat's next message (chat/wake.rs).
    pub background: bool,
    pub watch: Option<watch::Asked>,
}

#[derive(Default)]
struct Cursor {
    seen: u64,
    /// Gemini got less than the whole output so far.
    cut: bool,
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
    runner: Option<PathBuf>,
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
    /// Its end is news for its chat. A watch can turn this on later.
    background: AtomicBool,
    /// The user took back the reply that started it: nobody hears of its end.
    taken_back: AtomicBool,
    /// How the reply that started it went, once that reply has ended.
    asked: Mutex<Option<Config>>,
    state: Mutex<State>,
    done: Notify,
    stdin: tokio::sync::Mutex<Option<tokio::fs::File>>,
    cursor: Arc<tokio::sync::Mutex<Cursor>>,
}

#[derive(Serialize)]
pub struct CommandSummary<'a> {
    chat: &'a str,
    elapsed_ms: u64,
    last_line: String,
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
    background: bool,
    watch: Option<WatchSummary>,
}

/// `until`: when the watch ends by itself.
#[derive(Serialize)]
pub struct WatchSummary { text: String, until: u64 }

impl Session {
    fn background(&self) -> bool { self.background.load(Ordering::Relaxed) }

    fn summary(&self) -> CommandSummary<'_> {
        let state = self.state.lock().unwrap();
        CommandSummary {
            chat: &self.owner,
            elapsed_ms: state.finished.as_ref().map_or_else(crate::store::now, |s| s.at)
                .saturating_sub(self.started_at).saturating_sub(state.slept.as_millis() as u64),
            last_line: state.output.last_line(&action_scrub(&self.project)),
            id: self.id, command: &self.command, folder: &self.folder, started_at: self.started_at,
            ended_at: state.finished.as_ref().map(|s| s.at),
            exit_code: state.finished.as_ref().and_then(|s| s.exit_code),
            stopped: state.stop_reason.is_some(), output_bytes: state.output.total,
            expires_at: state.expires.filter(|_| state.finished.is_none() && state.stop_reason.is_none()).map(|e| e.wall_ms),
            stop_reason: state.stop_reason, background: self.background(),
            watch: state.watch.as_ref().map(|w| WatchSummary { text: w.shown().to_owned(), until: state.expires.map_or(w.until, |e| e.wall_ms) }),
        }
    }

    fn is_watched(&self) -> bool { self.state.lock().unwrap().watch.is_some() }

    fn watch_id(&self) -> String { format!("{}-watch", self.recall_id) }

    /// The chat remembers the command, for the case that the app closes before it has ended.
    fn keep(&self) { wake::keep(&self.owner, self.kept()); }

    fn kept(&self) -> wake::Kept {
        let mut what = summary(&action_scrub(&self.project), &self.command, 160);
        if let Some(watch) = &self.state.lock().unwrap().watch { what.push_str(&format!(" (watched for {})", watch.shown())); }
        wake::Kept { id: self.recall_id.clone(), what, since: self.started_at, ended: None, exit: None, asked: false }
    }

    /// What the watch found, or that it is over, is news for the chat: with what still waits to be told, one notice.
    fn tell_watch(self: &Arc<Self>) {
        let (told, turn, reply) = {
            let mut state = self.state.lock().unwrap();
            let Some(watch) = state.watch.as_mut() else { return };
            let Some(told) = watch.due(Instant::now(), self.keep_running) else { return };
            let of = (watch.turn, watch.reply.clone());
            if told.is_over() { state.watch = None; }
            (told, of.0, of.1)
        };
        let over = told.is_over();
        if !told.empty_expiry() {
            let mut registry = COMMANDS.lock().unwrap();
            if !crate::store::chat_exists(&self.owner) { return; }
            let told = match registry.take_watched(self) { Some(mut waits) => { waits.join(told); waits } None => told };
            let mut c = Completion { owner: self.owner.clone(), since: self.started_at, project: self.project.clone(), id: self.watch_id(), text: String::new(),
                session: Arc::downgrade(self), turn, news: None, asked: self.asked.lock().unwrap().iter().cloned().chain(reply).collect(), watched: Some(told), after: None };
            c.say(self);
            registry.completions.push(c);
        }
        if over { self.keep(); self.event("updated"); }
        crate::chat::interaction::wake_queue();
    }

    fn tick(self: &Arc<Self>, previous: &mut Instant, reminders: &mut Reminders) {
        let now = Instant::now();
        let gap = now.duration_since(*previous);
        *previous = now;
        if gap > SILENCE {
            let mut state = self.state.lock().unwrap();
            state.slept += gap;
            if let Some(at) = &mut reminders.last { *at += gap; }
            if let Some(expiry) = &mut state.expires { expiry.resume(gap); }
            if let Some(watch) = &mut state.watch { watch.resume(gap); }
            state.last_output = (state.last_output + gap).min(now);
            drop(state);
            self.event("updated");
        }
        let expired = {
            let mut state = self.state.lock().unwrap();
            if state.force_at.is_some_and(|at| now >= at) {
                if let Some(job) = &state.job { let _ = job.stop(); }
                state.force_at = None;
            }
            state.expires.filter(|e| now >= e.at && state.stop_reason.is_none())
        };
        if let Some(expiry) = expired.filter(|_| self.runner.is_none()) { let _ = self.stop(expiry.reason); }
        if self.background() && !self.action && !self.keep_running {
            let note = {
                let state = self.state.lock().unwrap();
                state.expires.filter(|_| state.stop_reason.is_none()).and_then(|e| {
                    reminders.due(now, state.last_output, e.at.duration_since(self.started).saturating_sub(state.slept), e.at.saturating_duration_since(now))
                })
            };
            if let Some(note) = note {
                self.remind(note);
            }
        }
        self.tell_watch();
    }

    fn remind(&self, note: &str) {
        let text = format!("Session {} {note}", self.id);
        let asked = self.asked.lock().unwrap().clone().unwrap_or_default();
        tell(&self.owner, &self.project, &format!("{}-check", self.recall_id), text.clone(), Some(News { text, check_in: true, ..Default::default() }), asked);
        crate::chat::interaction::wake_queue();
    }

    fn event(&self, kind: &str) {
        if let Some(app) = crate::chat::app() {
            #[cfg(windows)]
            if matches!(kind, "started" | "ended") { shutdown_reason(&app); }
            let summary = self.summary();
            let _ = app.emit_to("main", "command-update", json!({
                "chat": self.owner, "id": self.id, "kind": kind,
                "expires_at": summary.expires_at, "stop_reason": summary.stop_reason,
                "elapsed_ms":summary.elapsed_ms,"last_line":summary.last_line,
            }));
        }
    }

    fn stop(&self, reason: StopReason) -> Result<(), String> {
        let mut state = self.state.lock().unwrap();
        #[cfg(windows)]
        if let Some(dir) = self.runner.as_ref().filter(|_| state.finished.is_none()) {
            let file = if state.stop_reason.is_some() { "force" } else { "stop" };
            host::replace(dir, file, json!(reason).as_str().unwrap().as_bytes()).map_err(|e| format!("Could not stop the runner: {e}"))?;
            state.stop_reason.get_or_insert(reason);
            drop(state);
            self.event("updated");
            return Ok(());
        }
        if let Some(job) = state.job.as_ref() {
            // Helpers such as conhost can outlive a finished command and hold its pipes: end them too, but a
            // command that has already finished keeps its own result.
            let finished = matches!(job.active(), Ok(false));
            if finished || state.stop_reason.is_some() || reason == StopReason::Turn || self.action {
                let _ = job.stop();
                if finished || state.stop_reason.is_some() { return Ok(()); }
            } else {
                if let Ok(mut input) = self.stdin.try_lock() { input.take(); }
                state.force_at = Some(Instant::now() + Duration::from_secs(2));
            }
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
    /// When its command started.
    since: u64,
    project: PathBuf,
    id: String,
    text: String,
    session: Weak<Session>,
    turn: Option<u64>,
    /// Set for background work: it sends the chat's next message when no reply takes it before.
    news: Option<News>,
    asked: Vec<Config>,
    /// What a watch found, while the command goes on. `text` and `news` say it.
    watched: Option<watch::Told>,
    /// It sends no message before this time: more news of the same kind may come.
    after: Option<tokio::time::Instant>,
}

impl Completion {
    /// The words for what a watch found.
    fn say(&mut self, s: &Session) {
        let what = summary(&action_scrub(&s.project), &s.command, 80);
        if let Some(told) = &self.watched { (self.text, self.news) = (told.text(s.id, &what), Some(told.news(&what))); }
    }

    /// No call waits on the command now, whose result would say the same.
    fn unread(&self) -> bool { self.session.upgrade().is_none_or(|s| s.cursor.try_lock().is_ok()) }
}

/// A failed Send or canceled tool response leaves its notices available for the next attempt.
pub(crate) struct Completions {
    items: Vec<Completion>,
    direct: Option<String>,
    told: bool,
}

impl Completions {
    pub(crate) fn is_empty(&self) -> bool { self.items.is_empty() }

    pub(crate) fn text(&self) -> Option<String> {
        let text = self.items.iter().filter(|c| self.direct.as_deref() != Some(&c.id))
            .map(|c| c.text.as_str()).filter(|text| !text.is_empty()).collect::<Vec<_>>().join("\n\n");
        (!text.is_empty()).then_some(text)
    }

    /// When the oldest of them began.
    pub(crate) fn since(&self) -> Option<u64> { self.items.iter().map(|c| c.since).min() }

    pub(crate) fn delivered(&mut self) { self.told = true; }

    /// They go out once more, in a conversation that does not have them.
    pub(crate) fn untold(&mut self) { self.told = false; }
}

/// A script read how this command ended, so it is no news any more.
pub(crate) fn heard(id: &str) { COMMANDS.lock().unwrap().completions.retain(|c| c.id != id); }

impl Drop for Completions {
    fn drop(&mut self) {
        if !self.told && !self.items.is_empty() {
            let mut registry = COMMANDS.lock().unwrap();
            self.items.retain(|c| crate::store::chat_exists(&c.owner));
            registry.completions.append(&mut self.items);
        } else if self.told {
            crate::agents::heard(self.items.iter().map(|c| c.id.as_str()));
        }
    }
}

pub(crate) fn completions(owner: &str, project: &Path, direct: Option<&str>, mode: crate::chat::Permission) -> Completions {
    COMMANDS.lock().unwrap().take_completions(owner, project, direct, mode)
}

impl Registry {
    /// What the command's watch found and still waits to be told.
    fn take_watched(&mut self, s: &Session) -> Option<watch::Told> {
        let at = self.watched(s)?;
        self.completions.remove(at).watched
    }

    fn watched(&self, s: &Session) -> Option<usize> {
        self.completions.iter().position(|c| c.id == s.watch_id() && c.watched.is_some() && c.news.is_some())
    }

    /// Gemini read the command's output up to `seen`: what waits of its watch is less, or nothing.
    fn read_watched(&mut self, s: &Session, seen: u64) {
        let Some(at) = self.watched(s) else { return };
        let c = &mut self.completions[at];
        if c.watched.as_mut().is_some_and(|told| told.read_to(seen)) { c.say(s); } else { self.completions.remove(at); }
    }

    fn take_completions(&mut self, owner: &str, project: &Path, direct: Option<&str>, mode: crate::chat::Permission) -> Completions {
        let items = self.completions.extract_if(.., |item| {
            // A PR watch may wake a stricter turn, but must never inject automatic
            // fix instructions or remote logs into a more permissive one.
            let allowed = !item.id.starts_with("checks-") || item.asked.iter().all(|c|
                mode.rank() <= c.permission.unwrap_or(crate::chat::Permission::Ask).rank().min(crate::chat::Permission::Auto.rank()));
            allowed && item.owner == owner && item.project == project && (direct == Some(&item.id) || item.unread())
        }).collect();
        // A direct result replaces its own notice unless the tool response is canceled.
        Completions { items, direct: direct.map(str::to_owned), told: false }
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

/// Windows accepts a shutdown explanation only on the thread that owns the window.
#[cfg(windows)]
pub(crate) fn shutdown_reason(app: &tauri::AppHandle) {
    use tauri::Manager;
    use std::ffi::c_void;
    #[link(name = "user32")]
    unsafe extern "system" {
        fn ShutdownBlockReasonCreate(window: *mut c_void, reason: *const u16) -> i32;
        fn ShutdownBlockReasonDestroy(window: *mut c_void) -> i32;
    }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        static REGISTERED: AtomicBool = AtomicBool::new(false);
        let running = commands_running();
        if REGISTERED.load(Ordering::Relaxed) == running { return; }
        let Some(hwnd) = handle.get_webview_window("main").and_then(|w| w.hwnd().ok()) else { return };
        let ok = unsafe {
            if running { ShutdownBlockReasonCreate(hwnd.0, ::windows::core::w!("A Progravity command is still running.").as_ptr()) }
            else { ShutdownBlockReasonDestroy(hwnd.0) }
        };
        if ok != 0 { REGISTERED.store(running, Ordering::Relaxed); }
    });
}

/// Whether a command of this chat still has a record open (its processes may already be gone).
pub(crate) fn running_for(owner: &str) -> bool {
    COMMANDS.lock().unwrap().running.iter().any(|s| s.owner == owner)
}

/// What background work has to tell a chat and Gemini has not read, oldest first.
#[derive(Default)]
pub(crate) struct Due {
    pub news: Vec<News>,
    /// How the replies went that started the work.
    pub asked: Vec<Config>,
    /// A command ended. Without that, only a watch has something to say.
    pub ended: bool,
    /// The usage limit cut a reply off, and this goes on with it.
    pub limit: bool,
    /// Nothing of it goes out by itself before this time. None: it can go now.
    pub after: Option<tokio::time::Instant>,
}

pub(crate) fn news() -> BTreeMap<String, Due> {
    let mut all = BTreeMap::<String, Due>::new();
    let registry = COMMANDS.lock().unwrap();
    for c in registry.completions.iter().filter(|c| c.unread()) {
        let Some(news) = &c.news else { continue };
        let due = all.entry(c.owner.clone()).or_default();
        due.after = if due.news.is_empty() { c.after } else { due.after.min(c.after) };
        due.news.push(news.clone());
        due.asked.extend(c.asked.iter().cloned());
        due.ended |= c.watched.is_none();
        due.limit |= news.limit;
    }
    all
}

/// The chats a wake can still come for. A server that only stays up does not count, unless it is watched.
pub(crate) fn background_chats() -> BTreeSet<String> {
    let mut chats = crate::git::prs::watch::chats();
    chats.append(&mut wake::looking());
    // Nor does a goal go on past a step that waits for the user.
    chats.append(&mut crate::chat::late::chats());
    chats.append(&mut crate::agents::parents());
    chats.append(&mut crate::chat::autocheck::chats());
    chats.extend(crate::hooks::stopping());
    chats.extend(COMMANDS.lock().unwrap().running.iter().filter(|s| s.background() && !s.keep_running || s.is_watched()).map(|s| s.owner.clone()));
    chats
}

/// The commands of this chat whose end its next reply waits for, oldest first.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn left_running(owner: &str) -> Vec<String> {
    COMMANDS.lock().unwrap().running.iter().filter(|s| s.owner == owner && (s.background() && !s.keep_running || s.is_watched()))
        .map(|s| {
            let info = s.summary();
            let cmd = one_line(&s.project, &s.command, 100);
            format!("{cmd} ({}) {}", ran(Duration::from_millis(info.elapsed_ms)), info.last_line)
        }).collect()
}

/// Something runs that ends by itself, and the user or Gemini waits for it (awake.rs). Not a server that just stays up.
pub(crate) fn work_alone() -> bool {
    let commands = COMMANDS.lock().unwrap().running.iter().any(|s| !s.keep_running || s.is_watched());
    commands || crate::chat::interaction::held_until().is_some_and(|at| at.saturating_sub(crate::store::now()) <= 6 * 3_600_000)
        && (news().values().any(|due| due.limit) || crate::chat::interaction::has_queue())
        || !crate::git::prs::watch::chats().is_empty() || !crate::chat::autocheck::chats().is_empty() || !crate::hooks::stopping().is_empty()
}

/// What no command says: the checks of a pull request (git/prs/watch.rs), a step the user answered late (chat/late.rs).
/// It takes the place of an older one. Without `news` it waits for the next message.
pub(crate) fn tell(owner: &str, project: &Path, id: &str, text: String, news: Option<News>, asked: Config) {
    tell_after(owner, project, id, text, news, asked, None);
}

/// The same, but it sends no message of its own before `after`. [`tell_now`] ends the wait.
pub(crate) fn tell_after(owner: &str, project: &Path, id: &str, text: String, news: Option<News>, asked: Config, after: Option<tokio::time::Instant>) {
    let mut registry = COMMANDS.lock().unwrap();
    registry.completions.retain(|c| c.owner != owner || c.id != id);
    if !crate::store::chat_exists(owner) { return; }
    registry.completions.push(Completion { owner: owner.into(), since: crate::store::now(), project: project.into(), id: id.into(), text,
        session: Weak::new(), turn: None, news, asked: vec![asked], watched: None, after });
}

pub(crate) fn tell_now(owner: &str) {
    COMMANDS.lock().unwrap().completions.iter_mut().filter(|c| c.owner == owner).for_each(|c| c.after = None);
}

/// News that waits for a reply, as the task journal keeps it. What a watch found comes again from its command.
#[derive(Clone, Debug, Default, PartialEq, Serialize, serde::Deserialize)]
#[serde(default)]
pub(crate) struct Unheard { pub id: String, pub text: String, pub news: Option<News>, pub asked: Vec<Config> }

pub(crate) fn unheard() -> BTreeMap<String, Vec<Unheard>> {
    let mut all = BTreeMap::<String, Vec<Unheard>>::new();
    for c in COMMANDS.lock().unwrap().completions.iter().filter(|c| c.unread() && c.watched.is_none()) {
        all.entry(c.owner.clone()).or_default().push(Unheard { id: c.id.clone(), text: c.text.clone(), news: c.news.clone(), asked: c.asked.clone() });
    }
    all
}

/// Gemini has not read it yet.
pub(crate) fn untold(owner: &str, id: &str) -> bool {
    COMMANDS.lock().unwrap().completions.iter().any(|c| c.owner == owner && c.id == id)
}

/// Such news is old before Gemini has read it.
pub(crate) fn untell(owner: &str, id: &str) {
    COMMANDS.lock().unwrap().completions.retain(|c| c.owner != owner || c.id != id);
}

pub(crate) fn untell_all(id: &str) { COMMANDS.lock().unwrap().completions.retain(|c| c.id != id); }

/// The chat's news sends no message any more. It goes with the next one.
pub(crate) fn hush(owner: &str) {
    COMMANDS.lock().unwrap().completions.iter_mut().filter(|c| c.owner == owner).for_each(|c| c.news = None);
}

/// The chat works in another folder now, and hears of its commands there. Checks of a pull request are about the old one.
pub(crate) fn moved(owner: &str, project: &Path) {
    crate::git::prs::watch::forget(owner);
    COMMANDS.lock().unwrap().completions.iter_mut().filter(|c| c.owner == owner).for_each(|c| c.project = project.to_path_buf());
}

/// The chat's commands that run or have a result Gemini has not read.
pub(crate) fn open_work(owner: &str) -> Vec<String> {
    let registry = COMMANDS.lock().unwrap();
    registry.running.iter().filter(|s| s.owner == owner).map(|s| s.recall_id.clone())
        .chain(registry.completions.iter().filter(|c| c.owner == owner).map(|c| c.id.clone()))
        .chain(crate::chat::late::open(owner)).collect()
}

/// For a chat that goes on in a new Gemini conversation, which does not know what still runs.
pub(crate) fn still_running(owner: &str) -> Option<String> {
    let registry = COMMANDS.lock().unwrap();
    let list: Vec<_> = registry.running.iter().filter(|s| s.owner == owner).map(|s| {
        let mut how = String::from(if s.background() { ", in the background" } else { "" });
        if let Some(watch) = &s.state.lock().unwrap().watch { how.push_str(&format!(", watched for {}", watch.shown())); }
        format!("- session_id {}, for {}{how}: {}", s.id, ran(s.started.elapsed()), summary(&action_scrub(&s.project), &s.command, 160))
    }).collect();
    (!list.is_empty()).then(|| format!("Commands of this chat that still run. Read or stop them with write_stdin. Do not start a second copy.\n{}\n\n", list.join("\n")))
}

static NEXT_ID: AtomicU32 = AtomicU32::new(1);
/// Only the user's answer to Quit stops them. An installer, WinGet or Windows also closes the app.
static LEAVE_RUNNERS: AtomicBool = AtomicBool::new(true);

pub(crate) fn leave_runners(leave: bool) { LEAVE_RUNNERS.store(leave, Ordering::Relaxed); }

pub(crate) fn runners() -> Vec<String> {
    COMMANDS.lock().unwrap().running.iter().filter(|s| s.runner.is_some())
        .map(|s| one_line(&s.project, &s.command, 100)).collect()
}

pub(crate) fn blocks_update() -> bool {
    COMMANDS.lock().unwrap().running.iter().any(|s| s.runner.is_none())
}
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

pub(crate) fn list(chat: &str) -> Vec<Value> {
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

pub(crate) fn live_output(chat: &str, id: &str) -> Option<String> {
    let s = COMMANDS.lock().unwrap().running.iter().find(|s| s.owner == chat && s.recall_id == id)?.clone();
    let output = s.state.lock().unwrap().output.recall(&action_scrub(&s.project));
    Some(output)
}

#[tauri::command]
pub fn command_stop(webview: Webview, chat: String, id: u32) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    stop(&chat, id)
}

/// What runs, or ran a moment ago, in one of the chat's sessions.
pub(crate) fn command_of(chat: &str, id: u32) -> Option<String> { COMMANDS.lock().unwrap().get(id, chat).map(|s| s.command.clone()) }

pub(crate) fn stop(chat: &str, id: u32) -> Result<(), String> {
    let session = COMMANDS.lock().unwrap().get(id, chat).ok_or(UNKNOWN_COMMAND)?;
    session.stop(StopReason::User)
}

/// The final exit event can run after Quit has already allowed time for stdin to close.
pub(crate) fn shutdown_all() {
    let sessions: Vec<_> = COMMANDS.lock().unwrap().running.clone();
    for s in sessions {
        if s.runner.is_some() && (LEAVE_RUNNERS.load(Ordering::Relaxed) || s.state.lock().unwrap().stop_reason.is_some()) { continue; }
        let _ = s.stop(StopReason::User);
    }
}

/// Before the user is asked about a call and anything runs: only a chat of its own can be woken later, and a watch
/// needs a pattern that works.
pub(crate) fn check_background(tool: &str, args: &Value, helper: bool) -> Result<(), String> {
    if !matches!(tool, "exec_command" | "write_stdin") { return Ok(()); }
    let watch = watch::Asked::of(args)?;
    if helper && (watch.is_some() || tool == "exec_command" && args["background"] == true) {
        return Err("background and watch are only for the root chat: your reply is your result, so nothing could send you what comes later. Run the command without them and read it with write_stdin.".into());
    }
    Ok(())
}

pub(crate) async fn exec(cmd: &str, dir: &Path, owner: &str, project: &Path, yield_ms: Option<u64>, options: RuntimeOptions) -> Result<Value, String> {
    #[cfg(test)]
    if options.background && cmd.starts_with("echo night-") && crate::gemini::sim::virtual_now().is_some() {
        return Ok(crate::gemini::sim::command(owner, project, cmd));
    }
    crate::type_errors::before_command(project, cmd);
    if cmd.trim().is_empty() { return Err("cmd is empty.".into()); }
    if cmd.len() > 32 * 1024 || cmd.contains('\0') {
        return Err("Use a command of up to 32 KiB without NUL characters.".into());
    }
    let admitted = TURN.try_with(|turn| *turn).ok();
    let late = crate::chat::late::LATE.try_with(Clone::clone).ok();
    let turn = admitted.or(late.as_ref().map(|late| late.turn)).or_else(|| crate::chat::running_turn(owner));
    let watch = options.watch.as_ref().map(|w| w.note(options.keep_running));
    let start = |harness: bool, asked: Option<Config>| {
        let options = RuntimeOptions { keep_running: options.keep_running && !harness, ..options };
        let stays = options.keep_running || options.background || options.watch.is_some();
        if let (Some(ms), Some(config)) = (options.expected_runtime_ms.filter(|ms| *ms > 3_600_000), asked.as_ref()) {
            wake::long_run_check(owner, project, config.permission.unwrap_or(crate::chat::Permission::Ask), ms);
        }
        if options.cleanup.is_some() && (!cfg!(windows) || harness || options.keep_running || asked.is_none()) {
            return Err("Cleanup requires a timed command in a Windows user chat.".into());
        }
        #[cfg(windows)]
        if let Some(config) = asked.filter(|_| !harness && !options.keep_running && (options.cleanup.is_some()
            || (options.background || options.watch.is_some()) && (!cfg!(test) || std::env::var_os("PROGRAVITY_TEST_CLI").is_some()))) {
            if crate::store::chat_is_archived(owner) { return Err("Unarchive this chat first.".into()); }
            return runners::start(cmd, dir, owner, project, turn, config, options);
        }
        start(cmd, dir, owner, project, turn, None, options, || {
            if stays && crate::store::chat_is_archived(owner) {
                return Err("Unarchive this chat before starting a command that goes on after the reply.".into());
            }
            if harness {
                #[cfg(not(harness))]
                return Err("Harness commands require Windows process containment.".into());
                #[cfg(harness)]
                return sandbox_process(owner, project, dir, |launch| {
                    let shell = &launch.shell;
                    let script = platform::script(shell, cmd);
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
        start(false, late.as_ref().map(|l| l.asked.clone()))?
    };
    // Its reply has ended, or will not say for this one how it went.
    if let Some(late) = late { *session.asked.lock().unwrap() = Some(late.asked); }
    if session.runner.is_none() && turn.is_some() && (session.background() || session.keep_running) { session.keep(); }
    let cursor = session.cursor.clone().lock_owned().await;
    if !session.background() && watch.is_none() { return wait(&session, cursor, yield_ms.unwrap_or(30_000)).await; }
    let mut result = wait(&session, cursor, BACKGROUND_WAIT_MS).await?;
    if result["running"] == true { result["background"] = json!(background_note(watch.as_deref())); }
    Ok(result)
}

/// What Gemini is told when its command runs in the background, or when it watches one (`watch`: for what).
fn background_note(watch: Option<&str>) -> String {
    let (runs, comes, later) = match watch {
        Some(watch) => (format!("It is watched {watch}"), "the lines that match, and the result when it ends", "the lines that match and its result come"),
        None => ("It runs in the background".into(), "the result when it ends", "its result comes"),
    };
    if crate::api::settings().wake_chats {
        format!("{runs}. End your reply now, or go on with other work: the app sends you {comes}. Do not wait for it or poll it.")
    } else {
        format!("{runs}. The user turned off that you go on by yourself, so {later} with their next message. End your reply and tell them that. Do not wait for it or poll it.")
    }
}

/// `watch` on a command that runs: a new watch in place of an earlier one, or none. Returns what to tell Gemini.
pub(crate) fn set_watch(id: u64, owner: &str, project: &Path, asked: Option<watch::Asked>) -> Result<Option<String>, String> {
    let registry = COMMANDS.lock().unwrap();
    let session = u32::try_from(id).ok().and_then(|id| registry.running.iter().find(|s| s.id == id && s.owner == owner && s.project == project));
    // One that has ended says so itself, in the same result.
    let Some(session) = session else { return Ok(None) };
    let note = asked.as_ref().map(|asked| background_note(Some(&asked.note(session.keep_running))));
    // `write_stdin` says the same a moment later, and then nothing may have changed.
    if session.cursor.try_lock().is_err() { return Err(busy(session.id)); }
    if asked.is_some() && registry.running.iter().filter(|s| s.owner == owner && s.id != session.id && s.is_watched()).count() >= watch::PER_CHAT {
        return Err(too_many_watches());
    }
    let had = {
        let mut state = session.state.lock().unwrap();
        if state.finished.is_some() || state.stop_reason.is_some() { return Ok(None); }
        let had = state.watch.is_some();
        if asked.is_some() && !session.keep_running && !session.action {
            // Like one started in the background: its end is news, and the reply's end does not limit it.
            session.background.store(true, Ordering::Relaxed);
            if state.expires.is_some_and(|e| e.reason == StopReason::TurnEndLimit) {
                state.expires = Some(Expiry::new(session.started, session.started_at, TOTAL_LIMIT, StopReason::TotalLimit));
            }
        }
        state.watch = asked.map(|asked| watch::Watch::new(asked, action_scrub(project), TURN.try_with(|t| *t).ok()));
        had
    };
    let session = session.clone();
    drop(registry);
    session.keep();
    session.event("updated");
    Ok(note.or_else(|| had.then(|| "The watch is over. The command goes on.".into())))
}

fn busy(id: u32) -> String { format!("Another call is already waiting on session {id}. Use its result, then poll again.") }

fn too_many_watches() -> String {
    format!("{} commands of this chat are watched already. End a watch with an empty watch on its session_id first.", watch::PER_CHAT)
}

/// The user ends a watch in the strip, and the command goes on.
#[tauri::command]
pub fn command_watch_end(webview: Webview, chat: String, id: u32) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    end_watch(&chat, id);
    Ok(())
}

pub(crate) fn end_watch(chat: &str, id: u32) {
    end_watches(|s, _| s.owner == chat && s.id == id, "the user ended it");
    crate::chat::interaction::wake_queue();
}

/// Tests only: end the chat's commands at once. The task that would see their end goes with the test.
#[cfg(test)]
pub(crate) fn remind_for_test(chat: &str) {
    let session = COMMANDS.lock().unwrap().running.iter().find(|s| s.owner == chat).unwrap().clone();
    session.remind("has been silent.");
}

#[cfg(test)]
pub(crate) fn drop_for_test(owner: &str) {
    kill_owned(owner);
    COMMANDS.lock().unwrap().running.retain(|s| s.owner != owner);
}

/// Tests only: the time of the chat's watches is up.
#[cfg(test)]
pub(crate) fn expire_watches_for_test(owner: &str) {
    for s in COMMANDS.lock().unwrap().running.iter().filter(|s| s.owner == owner) {
        if let Some(watch) = &mut s.state.lock().unwrap().watch { watch.expire(); }
    }
}

/// Gemini hears of it with the next message or result; it is no news to go on with.
fn end_watches(pick: impl Fn(&Session, &watch::Watch) -> bool, why: &str) {
    let mut registry = COMMANDS.lock().unwrap();
    let mut over = Vec::new();
    for s in &registry.running {
        let mut state = s.state.lock().unwrap();
        // A command that is being stopped tells of its end itself.
        if state.stop_reason.is_none() && state.watch.as_ref().is_some_and(|w| pick(s, w)) {
            over.extend(state.watch.take().map(|w| (s.clone(), w)));
        }
    }
    for (s, w) in &over {
        let text = format!("The watch of command {} ({}) for {} ended because {why}. The command goes on.", s.id, summary(&action_scrub(&s.project), &s.command, 80), w.shown());
        registry.completions.push(Completion { owner: s.owner.clone(), since: s.started_at, project: s.project.clone(), id: s.watch_id(), text,
            session: Arc::downgrade(s), turn: None, news: None, asked: Vec::new(), watched: None, after: None });
    }
    drop(registry);
    for (s, _) in over { s.keep(); s.event("updated"); }
}

#[cfg(harness)]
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
                    #[cfg(not(harness))]
                    return Err("Harness commands require Windows process containment.".into());
                    #[cfg(harness)]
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

/// The project's automatic check while it runs (chat/autocheck.rs). No call of Gemini stands behind it.
#[derive(Clone)]
pub(crate) struct Checking(Arc<Session>);

/// How it ended.
pub(crate) struct Ended {
    pub check: String,
    pub unverified: Option<String>,
    pub unrelated: bool,
    /// Not by itself, nor at its time limit.
    pub stopped: bool,
    /// Empty when it passed.
    pub how: String,
    pub tail: String,
    /// The sentence that says where Gemini finds the whole output.
    pub recall: String,
}

impl Checking {
    pub(crate) fn check_id(&self) -> String { self.0.check_id.clone().unwrap_or_default() }

    pub(crate) fn stop(&self) { let _ = self.0.stop(StopReason::User); }

    pub(crate) async fn ended(self) -> Ended {
        let s = self.0;
        loop {
            let done = s.done.notified();
            tokio::pin!(done);
            done.as_mut().enable();
            if s.state.lock().unwrap().finished.is_some() { break; }
            done.await;
        }
        let scrub = action_scrub(&s.project);
        let (mut whole, mut tail, exit, reason, recorded) = {
            let state = s.state.lock().unwrap();
            (state.output.recall(&scrub), recent_lines(&state.output, Some(&scrub), true), state.finished.as_ref().and_then(|f| f.exit_code), state.stop_reason, state.finished.as_ref().and_then(|f| f.check.clone()))
        };
        let shared = crate::chat::autocheck::own_output(&s.owner, &mut whole);
        if shared { crate::chat::autocheck::own_output(&s.owner, &mut tail); }
        let how = match (reason, exit) {
            (Some(StopReason::Timeout), _) => format!("it was stopped after {}, its time limit", ran(s.started.elapsed())),
            (_, Some(0)) => String::new(),
            (_, Some(code)) => format!("exit code {code}"),
            (_, None) => "its exit code is unknown".into(),
        };
        let recall = if !how.is_empty() && !whole.is_empty() && crate::chat::recall::save_output(&s.owner, &s.recall_id, &whole).is_ok() {
            format!("\nUse recall with id command-{} for more output.", s.recall_id)
        } else { String::new() };
        let unverified = match recorded {
            Some(Ok(checks::CheckState::Stale)) => Some("the files changed or could not be verified".into()),
            Some(Err(_)) | None => Some("the result could not be saved".into()),
            _ => None,
        };
        Ended { unverified, unrelated: shared && whole.is_empty(), check: s.check_id.clone().unwrap_or_default(), stopped: reason.is_some_and(|r| r != StopReason::Timeout), how, tail, recall }
    }
}

/// Start a check the user allowed for this project. `limit_ms` is for an action without its own.
pub(crate) async fn run_check(prepared: &crate::actions::Prepared, chat: &str, reply: &str, root: &Path, limit_ms: u64) -> Result<Checking, String> {
    let _files = tools::FILES.lock().await;
    let (_, scope) = crate::store::workspace(prepared.project(), Some(chat))?;
    let workspace = checks::snapshot(root, Duration::from_secs(3)).await;
    crate::chat::while_idle(|id, _| id == chat, "The chat is busy.", || {
        crate::chat::autocheck::admit(chat, reply, prepared.project(), root)?;
        crate::actions::launch(prepared, root, crate::actions::Approval::Granted, |program, args, dir, name, timeout_ms, pins| {
        let check = checks::begin((prepared.project(), scope), name, program, args, dir, prepared.check_fingerprint(), workspace)?;
        let job = ActionJob { timeout_ms: Some(timeout_ms.unwrap_or(limit_ms)), pins, check: check.clone() };
        start(&format!("Check after the reply: {name}"), dir, chat, root, None, Some(job), RuntimeOptions { background: true, ..Default::default() },
            || platform::spawn_program(program, args, dir).map_err(|e| format!("Could not start the action (Windows error {e}).")))
            .map(Checking)
            .inspect_err(|error| {
                let _ = check.finish(checks::Finished { ended_at: Some(crate::store::now()), exit_code: None, stop_reason: checks::StopReason::FailedToStart,
                    output_bytes: 0, output_tail: String::new(), error: Some(error.clone()) }, None);
            })
        })
    })?
}

struct ActionJob {
    timeout_ms: Option<u64>,
    pins: Vec<File>,
    check: checks::Pending,
}

fn slots(registry: &Registry, owner: &str, options: &RuntimeOptions) -> Result<(), String> {
    if registry.running.iter().filter(|s| s.owner == owner).count() >= MAX_SESSIONS {
        return Err(format!("{MAX_SESSIONS} commands are still running in this chat. Stop one with write_stdin (kill: true) first."));
    }
    if registry.running.len() >= 4 * MAX_SESSIONS { return Err("All 32 command slots across chats are busy. Wait for one to finish.".into()); }
    if options.watch.is_some() && registry.running.iter().filter(|s| s.owner == owner && s.is_watched()).count() >= watch::PER_CHAT {
        return Err(too_many_watches());
    }
    Ok(())
}

#[expect(clippy::too_many_arguments, reason = "internal session spawn helper")]
fn start(
    cmd: &str, dir: &Path, owner: &str, project: &Path, turn: Option<u64>, action: Option<ActionJob>,
    options: RuntimeOptions,
    spawn: impl FnOnce() -> Result<platform::Process, String>,
) -> Result<Arc<Session>, String> {
    let mut registry = COMMANDS.lock().unwrap();
    slots(&registry, owner, &options)?;
    let platform::Process { job, process, output, input, .. } = spawn()?;
    let started = Instant::now();
    let started_at = crate::store::now();
    let expires = match &action {
        Some(action) => action.timeout_ms.map(|ms| Expiry::new(started, started_at, Duration::from_millis(ms), StopReason::Timeout)),
        None if !options.keep_running => Some(Expiry::new(started, started_at, total_limit(&options), StopReason::TotalLimit)),
        None => None,
    };
    let folder = if action.is_some() {
        dir.strip_prefix(project).expect("action folder was checked").to_string_lossy().replace('\\', "/")
    } else {
        crate::browse::display_path(dir)
    };
    let session = Arc::new(Session {
        runner: None,
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed), owner: owner.to_string(), project: project.to_path_buf(),
        recall_id: crate::store::new_id(),
        turn, command: cmd.to_string(), action: action.is_some(), started_at,
        started, keep_running: options.keep_running, asked: Mutex::default(),
        taken_back: AtomicBool::new(false),
        background: AtomicBool::new(options.background || options.watch.is_some() && !options.keep_running),
        estimate: action.is_none().then(|| started + Duration::from_millis(options.expected_runtime_ms.unwrap_or(120_000).min(600_000))),
        check_id: action.as_ref().map(|job| job.check.id.clone()),
        folder: if folder.is_empty() { ".".into() } else { folder },
        state: Mutex::new(State { force_at: None, slept: Duration::ZERO, job: Some(job), output: Output::default(), stop_reason: None, finished: None,
            last_output: started, expires, watch: options.watch.map(|asked| watch::Watch::new(asked, action_scrub(project), turn)) }),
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
            let (total, now) = (state.output.total, state.last_output);
            if let Some(watch) = &mut state.watch { watch.read(&chunk[..n], total, now); }
        }
    });
    drop(registry);
    session.event("started");
    if let Some(app) = crate::chat::app() { crate::awake::look(&app); }
    tokio::spawn(monitor(session.clone(), process, reader, action));
    Ok(session)
}

/// A command this long is noted with its chat while it runs.
const NOTED_AFTER: Duration = Duration::from_secs(2);

async fn monitor(session: Arc<Session>, process: ProcessHandle, mut reader: tokio::task::JoinHandle<()>, action: Option<ActionJob>) {
    let mut previous = Instant::now();
    let mut reminders = Reminders::default();
    let mut tick = tokio::time::interval(UPDATE_INTERVAL);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut published = 0;
    let mut reader_done = false;
    let mut drained = false;
    let mut noted = false;
    #[cfg(windows)]
    let mut last_busy = previous;
    #[cfg(windows)]
    let mut reported = false;
    let exit_code = loop {
        if !reader_done {
            tokio::select! {
                biased;
                res = &mut reader => {
                    reader_done = true;
                    drained = res.is_ok();
                }
                _ = tick.tick() => {}
            }
        } else {
            tick.tick().await;
        }
        session.tick(&mut previous, &mut reminders);
        // One that the reply waits for is on no record until it ends. After a crash Gemini would start it again unasked.
        if !noted && session.turn.is_some() && !session.action && session.started.elapsed() >= NOTED_AFTER {
            noted = true;
            if !session.background() && !session.keep_running { session.keep(); }
        }
        let (active, output_bytes) = {
            let state = session.state.lock().unwrap();
            (state.job.as_ref().expect("running command has a job").active(), state.output.total)
        };
        match active {
            Ok(true) => {
                #[cfg(windows)]
                if !reported && !session.keep_running && !session.action && session.background() {
                    let note = session.state.lock().unwrap().job.as_ref().and_then(|job| job.remaining(&process, &mut last_busy, output_bytes != published));
                    if let Some(note) = note {
                        session.remind(&one_line(&session.project, &note, 300));
                        reported = true;
                    }
                }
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
    let took = session.started.elapsed().saturating_sub(session.state.lock().unwrap().slept);
    let elapsed = took.as_secs();
    if !reader_done {
        drained = matches!(tokio::time::timeout(Duration::from_secs(2), &mut reader).await, Ok(Ok(())));
    }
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
        if session.turn.is_none() { crate::chat::autocheck::own_output(&session.owner, &mut finished.output_tail); }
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
    finish(session.clone(), exit_code, at, elapsed, check, String::new()).await;
    if noted && !session.background() && !session.keep_running { wake::unkeep(&session.owner, &session.recall_id); }
}

async fn finish(session: Arc<Session>, exit_code: Option<i32>, at: u64, elapsed: u64, check: Option<Result<checks::CheckState, String>>, note: String) {
    untell(&session.owner, &format!("{}-check", session.recall_id));
    let took = Duration::from_secs(elapsed);
    let mut saved = false;
    let mut watched = false;
    let completion = if session.turn.is_some() {
        let scrub = action_scrub(&session.project);
        let (output, tail, reason, watch) = {
            let mut state = session.state.lock().unwrap();
            (state.output.recall(&scrub), recent_lines(&state.output, Some(&scrub), true), state.stop_reason, state.watch.take())
        };
        watched = watch.is_some();
        let turn = session.turn.max(watch.as_ref().and_then(|w| w.turn));
        let asked = watch.as_ref().and_then(|w| w.reply.clone());
        // What the watch found last and the command's end are one notice.
        let found = watch.map(|mut watch| {
            let last = watch.end(session.state.lock().unwrap().output.total);
            match COMMANDS.lock().unwrap().take_watched(&session) { Some(mut waits) => { waits.join(last); waits } None => last }
        });
        let id = &session.recall_id;
        let recall = match crate::chat::recall::save_output(&session.owner, id, &output) {
            Ok(()) if !output.is_empty() => {
                saved = true;
                format!("\nUse recall with id command-{id} for more output.")
            }
            Ok(()) => String::new(),
            Err(e) => {
                crate::log::add(format!("recall: command output could not be saved ({e})"));
                "\nRecall output could not be saved.".to_string()
            }
        };
        let what = summary(&scrub, &session.command, 160);
        let status = reason.map(|r| stop_message(r, &session.command))
            .or_else(|| exit_code.map(|code| format!("Exit code {code}.")))
            .unwrap_or_else(|| "Exit status unavailable.".into());
        let mut news = (session.background() || watched).then(|| ended_news(&summary(&scrub, &session.command, 80), took, exit_code, reason, &tail)).flatten();
        let tail = if tail.is_empty() { tail } else { format!("\nLast output\n{tail}") };
        let found = found.map_or_else(String::new, |found| {
            let lines = found.lines();
            if let Some(news) = &mut news {
                news.text.push_str(&format!(" {}", found.sum()));
                if !lines.is_empty() { news.output = format!("{lines}\n{tail}"); }
            }
            format!("\nIt was watched. {}{}{lines}", found.sum(), if lines.is_empty() { "" } else { "\n" })
        });
        if let Some(news) = &mut news {
            if !note.is_empty() { news.text.push_str(&format!(" {note}")); }
            if reason.is_some() { news.text.push_str(wsl_warning(&session.command)); }
        }
        let text = format!("Command {} ended [command-{id}] ({elapsed} s): {what}\n{status} {note}{found}{tail}{recall}", session.id);
        Some(Completion { owner: session.owner.clone(), since: session.started_at, project: session.project.clone(), id: session.recall_id.clone(), text,
            session: Arc::downgrade(&session), turn, news, asked: asked.into_iter().collect(), watched: None, after: None })
    } else {
        None
    };
    let kept = completion.is_some() && (session.background() || session.keep_running || watched);
    if kept && completion.as_ref().is_some_and(|c| c.news.is_some()) {
        wake::command_result(&session.owner, session.started_at);
    }
    {
        let mut registry = COMMANDS.lock().unwrap();
        registry.completions.extend(completion.filter(|c| !session.taken_back.load(Ordering::Relaxed) && crate::store::chat_exists(&c.owner))
            .map(|mut c| { c.asked.splice(0..0, session.asked.lock().unwrap().clone()); c }));
        session.state.lock().unwrap().finished = Some(Finished { at, exit_code, check, saved });
        registry.finish(&session);
    }
    session.done.notify_waiters();
    session.event("ended");
    if kept && crate::store::chat_exists(&session.owner) { wake::ended(&session.owner, &session.recall_id, exit_code); }
    if session.background() || watched { crate::chat::interaction::wake_queue(); }
    drop(session.stdin.lock().await.take());
}

/// A command on one line for a list or a notice, at most `max` characters.
fn summary(scrub: &Scrub, command: &str, max: usize) -> String {
    let line = scrub.text(command).split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max { return line; }
    line.chars().take(max - 1).chain(['…']).collect()
}

pub(crate) fn one_line(project: &Path, text: &str, max: usize) -> String { summary(&action_scrub(project), text, max) }

/// "45 s", "4 min", "1 h 5 min".
pub(crate) fn ran(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => format!("{} s", time.as_secs()),
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m} min"),
    }
}

/// The line the thread shows for a background command that ended by itself or at its time limit. None when it was
/// stopped: whoever stopped it knows.
fn ended_news(what: &str, took: Duration, exit: Option<i32>, stopped: Option<StopReason>, output: &str) -> Option<News> {
    let text = match (stopped, exit) {
        (Some(StopReason::TotalLimit), _) => format!("{what} was stopped after {}, its time limit.", ran(took)),
        (Some(_), _) => return None,
        (None, Some(code)) => format!("{what} ended after {}, exit code {code}.", ran(took)),
        (None, None) => format!("{what} ended after {}.", ran(took)),
    };
    Some(News { text, output: output.to_owned(), ask: String::new(), ..Default::default() })
}

/// Whether a line of the thread is one that [`ended_news`] made.
pub(crate) fn is_end(text: &str) -> bool { text.contains(" ended after ") || text.contains(" was stopped after ") }

#[cfg(test)]
pub(crate) async fn write_stdin(id: u64, owner: &str, project: &Path, chars: &str, kill: bool, yield_ms: Option<u64>) -> Result<Value, String> {
    input(id, owner, project, &json!({"chars":chars,"kill":kill}), yield_ms).await
}

pub(crate) async fn input(id: u64, owner: &str, project: &Path, args: &Value, yield_ms: Option<u64>) -> Result<Value, String> {
    let kill = args["kill"] == true;
    let chars = args["chars"].as_str().unwrap_or("");
    let missing = || format!("No running command with session_id {id} in this project.");
    let id = u32::try_from(id).map_err(|_| format!("No running command with session_id {id}."))?;
    let session = COMMANDS.lock().unwrap().get(id, owner).filter(|s| s.project == project).ok_or_else(missing)?;
    let cursor = session.cursor.clone().try_lock_owned()
        .map_err(|_| busy(id))?;
    if !cursor.yielded { return Err(missing()); }
    if kill {
        session.stop(StopReason::Tool)?;
        return wait(&session, cursor, 4_000).await;
    }
    let ms = args["expected_runtime_ms"].as_u64();
    #[cfg(windows)]
    if let Some(folder) = &session.runner {
        if ms.is_some() || !chars.is_empty() || args["close_input"] == true {
            let limit = ms.map(|ms| ms.saturating_mul(3) / 2);
            runners::control(folder, chars, args["close_input"] == true, limit).await?;
        }
    }
    if let Some(ms) = ms {
        if !session.background() || session.action || session.keep_running { return Err("Only timed background commands can be extended.".into()); }
        let mut state = session.state.lock().unwrap();
        let limit = total_limit(&RuntimeOptions { background: true, expected_runtime_ms: Some(ms), ..Default::default() });
        let next = Expiry::new(session.started, session.started_at, limit + state.slept, StopReason::TotalLimit);
        if state.expires.is_some_and(|e| next.at > e.at) { state.expires = Some(next); }
        drop(state);
        session.event("updated");
    }
    if session.runner.is_none() && !chars.is_empty() {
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
    if args["close_input"] == true { session.stdin.lock().await.take(); }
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
    wake::forget(owner);
    crate::chat::late::forget(owner);
    crate::chat::autocheck::forget(owner);
    COMMANDS.lock().unwrap().completions.retain(|c| c.owner != owner);
}

/// End the timed commands started in this turn, including commands with an MCP wait in progress.
pub async fn kill_turn(turn: u64) {
    kill_where(|s| s.turn == Some(turn) && !s.keep_running, StopReason::Turn);
}

/// A reply ended or lost its page. Its timed commands keep their own deadline and report their end.
pub(crate) fn keep_turn(turn: u64) {
    let registry = COMMANDS.lock().unwrap();
    let mut kept = Vec::new();
    for s in registry.running.iter().filter(|s| s.turn == Some(turn) && !s.action && !s.keep_running) {
        let state = s.state.lock().unwrap();
        if state.finished.is_some() || state.stop_reason.is_some() { continue; }
        if !s.background.swap(true, Ordering::Relaxed) { kept.push(s.clone()); }
    }
    drop(registry);
    for s in kept { s.keep(); s.event("updated"); }
}

/// The user stopped a reply of this chat: the background commands and the watches since turn `since` end too.
pub(crate) fn stop_background(owner: &str, since: u64) {
    let since = |turn: Option<u64>| turn.is_none_or(|turn| turn >= since);
    kill_where(|s| s.owner == owner && s.background() && !s.keep_running && (s.runner.is_some() || since(s.turn)), StopReason::User);
    end_watches(|s, w| s.owner == owner && since(w.turn), "the user stopped your reply");
}

/// The user took back the chat's replies since `since` (Unix ms). Their background commands end, and nothing that
/// their commands have to tell reaches the chat any more. What is older says it with the user's next message.
pub(crate) fn taken_back(owner: &str, since: u64) {
    let own = |s: &Session| s.owner == owner && s.started_at >= since;
    crate::chat::late::forget(owner);
    {
        let mut registry = COMMANDS.lock().unwrap();
        registry.completions.retain(|c| c.owner != owner || c.since < since);
        for s in registry.running.iter().filter(|s| own(s)) {
            s.taken_back.store(true, Ordering::Relaxed);
            s.state.lock().unwrap().watch = None;
        }
    }
    kill_where(|s| own(s) && s.background() && !s.keep_running, StopReason::User);
    end_watches(|s, _| s.owner == owner, "the user went back in the chat");
    hush(owner);
}

fn kill_where(pick: impl Fn(&Session) -> bool, reason: StopReason) {
    let registry = COMMANDS.lock().unwrap();
    for session in registry.running.iter().filter(|s| pick(s)) {
        let _ = session.stop(reason);
    }
}

/// `asked`: how the reply went, for the background work it leaves.
pub(crate) fn turn_ended(turn: u64, asked: &Config) {
    let end = Expiry::new(Instant::now(), crate::store::now(), TURN_END_LIMIT, StopReason::TurnEndLimit);
    let mut registry = COMMANDS.lock().unwrap();
    registry.completions.iter_mut().filter(|c| c.turn == Some(turn)).for_each(|c| c.asked.push(asked.clone()));
    for s in &registry.running {
        if let Some(watch) = s.state.lock().unwrap().watch.as_mut().filter(|w| w.turn == Some(turn)) { watch.reply = Some(asked.clone()); }
    }
    for s in registry.running.iter().filter(|s| s.turn == Some(turn)) {
        *s.asked.lock().unwrap() = Some(asked.clone());
        if s.action || s.keep_running || s.background() { continue; }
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
    let (mut state, now, (estimate, silent, prompt)) = loop {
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
            // Kept by another app's Stop (`keep_turn`): only the wait ends.
            if s.turn != Some(turn) || s.keep_running || s.background() {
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
    let cut = std::mem::take(&mut cursor.cut);
    let output = shown(&state.output, &mut cursor, state.finished.is_some(), scrub.as_ref());
    // A match that Gemini reads here is no news. In a cut output it may be missing.
    let read = (!cursor.cut).then_some(cursor.seen);
    cursor.cut |= cut;
    if let (Some(seen), Some(watch)) = (read, &mut state.watch) { watch.read_to(seen); }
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
    if cursor.cut && state.finished.as_ref().is_some_and(|finished| finished.saved) {
        result["notice"] = json!(format!("Part of the output was left out. Read more of it with recall, id command-{}, before you run the command again.", s.recall_id));
    }
    if let Some(reason) = state.stop_reason {
        result["stopped"] = json!(true);
        result["stop_reason"] = json!(reason);
        result["message"] = json!(stop_message(reason, &s.command));
    }
    if let Some(id) = &s.check_id {
        add_check(&mut result, id, state.finished.as_ref().and_then(|status| status.check.as_ref()));
    }
    let finished = state.finished.is_some();
    drop(state);
    if let Some(seen) = read { COMMANDS.lock().unwrap().read_watched(s, seen); }
    if finished {
        let _ = FINAL_READ.try_with(|held| held.replace(Some(cursor)));
    }
    Ok(result)
}

pub(crate) fn wsl_warning(cmd: &str) -> &'static str {
    if cmd.split(|c: char| !c.is_ascii_alphanumeric() && c != '_').any(|word| word.eq_ignore_ascii_case("wsl")) {
        " Programs inside WSL may still run. Check before starting another copy."
    } else { "" }
}

fn stop_message(reason: StopReason, cmd: &str) -> String {
    format!("{}{}", reason.message(), wsl_warning(cmd))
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
    let user = std::env::var("USERNAME").ok();
    let domains: Vec<_> = ["USERDOMAIN", "COMPUTERNAME"].iter().filter_map(|name| std::env::var(name).ok()).collect();
    Scrub::new(cfg!(windows), project, std::env::var_os("USERPROFILE").map(PathBuf::from).as_deref(),
        &crate::chat::account_details(), user.as_deref(), &domains)
}

pub(crate) fn history_scrubber(project: &Path) -> impl Fn(&str) -> String {
    let scrub = action_scrub(project);
    move |text| scrub.text(text)
}

pub(crate) fn private_output(project: &Path) -> impl Fn(&str) -> String {
    let scrub = action_scrub(project);
    move |text| scrub.private_text(text)
}

/// A line of a program's output as plain text, without colours and cursor moves.
pub(crate) fn plain_line(line: &str) -> String { scrub::strip_controls(line) }

pub(crate) struct ScriptOutput {
    pub exit_code: Option<i32>,
    pub stdout: String,
    pub stderr: String,
    pub truncated: bool,
}

/// How long a script cut off at its deadline may take to end once its job is closed.
const SCRIPT_GRACE: Duration = Duration::from_secs(5);

pub(crate) async fn capture_script(
    cmd: &str, root: &Path, data: Vec<u8>, deadline: std::time::Instant, limit: usize,
) -> Result<ScriptOutput, String> {
    use std::io::{Read as _, Write as _};
    let timeout = || ScriptOutput { exit_code: None, stdout: String::new(), stderr: String::new(), truncated: false };
    if std::time::Instant::now() >= deadline { return Ok(timeout()); }
    let shell = shell_path().map_err(|_| "The local shell is unavailable.")?;
    #[cfg(windows)]
    let script = platform::script(shell, cmd);
    #[cfg(windows)]
    let args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", &script];
    #[cfg(not(windows))]
    let args = ["-c", cmd];
    let platform::Process { job, process, output, mut input, stderr } =
        platform::spawn_program_io(shell, &args, root, true, None).map_err(|error| {
            format!("Could not start the local shell (OS code {}).", error.raw_os_error().unwrap_or(0))
        })?;
    #[cfg(windows)]
    type ThreadHandle = std::os::windows::io::OwnedHandle;
    #[cfg(not(windows))]
    type ThreadHandle = ();
    let (out_th, err_th, in_th) = (
        std::sync::Arc::new(Mutex::new(None::<ThreadHandle>)),
        std::sync::Arc::new(Mutex::new(None::<ThreadHandle>)),
        std::sync::Arc::new(Mutex::new(None::<ThreadHandle>)),
    );
    let read = move |mut pipe: std::io::PipeReader, slot: std::sync::Arc<Mutex<Option<ThreadHandle>>>| {
        #[cfg(windows)]
        { *slot.lock().unwrap() = platform::current_thread_handle(); }
        #[cfg(not(windows))]
        let _ = &slot;
        let mut read = || {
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
        let read = read();
        // The pool runs other work on this thread next: a late cancel must not reach that.
        #[cfg(windows)]
        { *slot.lock().unwrap() = None; }
        read
    };
    let in_slot = in_th.clone();
    let writer = tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        { *in_slot.lock().unwrap() = platform::current_thread_handle(); }
        let wrote = input.write_all(&data);
        #[cfg(windows)]
        { *in_slot.lock().unwrap() = None; }
        wrote
    });
    let out_slot = out_th.clone();
    let stdout = tokio::task::spawn_blocking(move || read(output, out_slot));
    let err_slot = err_th.clone();
    let stderr = tokio::task::spawn_blocking(move || read(stderr.expect("separate stderr"), err_slot));
    let wait_budget = deadline.saturating_duration_since(std::time::Instant::now());
    let mut wait = tokio::task::spawn_blocking(move || {
        #[cfg(windows)]
        {
            let ms = wait_budget.as_millis().min(u32::MAX as u128) as u32;
            match platform::wait_exit_timeout(&process, ms)? {
                Some(code) => Ok(Some(code)),
                None => platform::wait_exit_timeout(&process, SCRIPT_GRACE.as_millis() as u32),
            }
        }
        #[cfg(not(windows))]
        { platform::wait_exit(&process).map(Some) }
    });
    let exit = tokio::time::timeout_at(deadline.into(), &mut wait).await;
    // Explicitly terminate the job on timeout (and drop it in all cases) so descendants release pipes and exit.
    if exit.is_err() { let _ = job.stop(); }
    drop(job);
    let grace = || tokio::time::Instant::now() + SCRIPT_GRACE;
    let exit_code = match exit {
        Ok(Ok(Ok(Some(code)))) => Some(code),
        Ok(Ok(Ok(None))) => None,
        Ok(_) => return Err("Could not read the local shell exit code.".into()),
        Err(_) => { let _ = tokio::time::timeout_at(grace(), wait).await; None }
    };
    let until = grace();
    let cancel_io = || {
        #[cfg(windows)]
        for slot in [&in_th, &out_th, &err_th] {
            if let Some(h) = slot.lock().unwrap().as_ref() { platform::cancel_thread_io(h); }
        }
    };
    if tokio::time::timeout_at(until, writer).await.is_err() { cancel_io(); }
    let (stdout, stderr) = (tokio::time::timeout_at(until, stdout).await, tokio::time::timeout_at(until, stderr).await);
    if stdout.is_err() || stderr.is_err() { cancel_io(); }
    let ((stdout, a), (stderr, b)) = match (stdout, stderr) {
        (Ok(Ok(Ok(out))), Ok(Ok(Ok(err)))) => (out, err),
        // Cut off at its deadline and not ended yet: what it said is lost with it.
        _ if exit_code.is_none() => return Ok(timeout()),
        (Ok(Ok(Ok(_))), _) => return Err("Could not read local shell errors.".into()),
        _ => return Err("Could not read local shell output.".into()),
    };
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
        time: crate::store::now(), included: true, page: None, later: false, told: false,
    })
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

/// The output Gemini has not seen yet. When part of it is gone from the buffer, the first lines still
/// come from the kept start: a build's first error usually explains the rest.
fn shown(output: &Output, cursor: &mut Cursor, finished: bool, scrub: Option<&Scrub>) -> String {
    let from = cursor.seen;
    let (snapshot, seen) = match scrub {
        Some(scrub) => model_output(output, from, finished, scrub),
        None => (output.since(from), output.total),
    };
    cursor.seen = seen;
    let clipped = clip(&snapshot.output);
    cursor.cut |= snapshot.dropped_bytes != 0 || clipped.len() != snapshot.output.len();
    if snapshot.dropped_bytes == 0 {
        return clipped;
    }
    let start = output.head.get(from as usize..).unwrap_or_default();
    let start = &start[..start.iter().rposition(|&byte| byte == b'\n').map_or(0, |end| end + 1)];
    if start.is_empty() {
        return format!("[... {} bytes omitted ...]\n{clipped}", snapshot.dropped_bytes);
    }
    let start = String::from_utf8_lossy(start);
    let start = scrub.map_or_else(|| start.to_string(), |scrub| start.split_inclusive('\n').map(|line| scrub.line(line)).collect());
    let head: String = start.chars().take(MAX_OUT * 2 / 5).collect();
    let length = snapshot.output.chars().count();
    let tail: String = snapshot.output.chars().skip(length.saturating_sub(MAX_OUT * 3 / 5)).collect();
    let omitted = (seen - from).saturating_sub((head.len() + tail.len()) as u64);
    format!("{head}\n[... {omitted} bytes omitted ...]\n{tail}")
}

/// Keep the start and the end of long output; the end usually holds the error.
fn clip(s: &str) -> String {
    let n = s.chars().count();
    if n <= MAX_OUT { return s.to_string(); }
    let head: String = s.chars().take(MAX_OUT * 2 / 5).collect();
    let tail: String = s.chars().skip(n - MAX_OUT * 3 / 5).collect();
    format!("{head}\n[... {} characters omitted ...]\n{tail}", n - MAX_OUT)
}

/// What needs no process, so it runs on every system.
#[cfg(test)]
mod output_tests {
    use super::*;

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
        let mut state = State { force_at: None, slept: Duration::ZERO, job: None, output: Output::default(), stop_reason: None,
            finished: None, last_output: now, expires: None, watch: None };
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
    fn silent_commands_check_in_three_times_and_warn_once_on_recent_output() {
        let mut reminders = Reminders::default();
        let start = Instant::now();
        let mut due = |minute: u64, recent| {
            let now = start + Duration::from_secs(60 * minute);
            reminders.due(now, if recent { now } else { start }, LONGEST, LONGEST.saturating_sub(now - start))
        };
        for m in [30, 90, 210] {
            assert!(due(m - 1, false).is_none());
            assert!(due(m, false).is_some());
        }
        assert!(due(500, false).is_none());
        assert!(due(1300, true).unwrap().contains("time limit"));
        assert!(due(1310, true).is_none());
    }

    #[test]
    fn sleep_moves_a_deadline_and_extension_stays_bounded() {
        let start = Instant::now();
        let mut expiry = Expiry::new(start, 0, TOTAL_LIMIT, StopReason::TotalLimit);
        let gap = Duration::from_secs(7200);
        expiry.resume(gap);
        assert_eq!(expiry.at, start + TOTAL_LIMIT + gap);
        assert_eq!(expiry.wall_ms, 10_800_000);
    }

    #[test]
    fn a_long_background_command_gets_the_time_gemini_expects() {
        let limit = |ms: Option<u64>, background| total_limit(&RuntimeOptions { expected_runtime_ms: ms, background, ..Default::default() });
        assert_eq!(limit(None, true), TOTAL_LIMIT);
        assert_eq!(limit(Some(600_000), true), TOTAL_LIMIT);
        assert_eq!(limit(Some(3 * 3_600_000), true), Duration::from_secs(4 * 3_600 + 1_800));
        assert_eq!(limit(Some(3 * 3_600_000), false), TOTAL_LIMIT);
        assert_eq!(limit(Some(u64::MAX), true), LONGEST);
    }

    #[test]
    fn only_a_command_that_ended_by_itself_or_at_its_time_limit_is_news() {
        assert!(stop_message(StopReason::User, "WSL.exe train").contains("may still run"));
        assert_eq!(wsl_warning("echo wsltest"), "");
        let news = |exit, stopped| ended_news("npm test", Duration::from_secs(250), exit, stopped, "tail").map(|n| n.text);
        assert_eq!(news(Some(1), None).unwrap(), "npm test ended after 4 min, exit code 1.");
        assert_eq!(news(None, None).unwrap(), "npm test ended after 4 min.");
        assert_eq!(news(Some(1), Some(StopReason::TotalLimit)).unwrap(), "npm test was stopped after 4 min, its time limit.");
        for stopped in [StopReason::User, StopReason::Tool, StopReason::Turn] { assert_eq!(news(Some(1), Some(stopped)), None); }
        let times = [0, 59, 60, 3_599, 3_600, 3_900].map(|s| ran(Duration::from_secs(s)));
        assert_eq!(times, ["0 s", "59 s", "1 min", "59 min", "1 h", "1 h 5 min"]);
        let scrub = Scrub::new(true, Path::new(r"C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")), &[], None, &[]);
        assert_eq!(summary(&scrub, "cd C:\\Users\\Alice\\project\n  npm   test", 80), r"cd . npm test");
        assert_eq!(summary(&scrub, &"é".repeat(90), 80).chars().count(), 80);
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
        let item = |id: &str| Completion { owner: chat.clone(), since: 0, project: project.clone(),
            id: id.into(), text: id.into(), session: Weak::new(), turn: None, news: None, asked: vec![], watched: None, after: None };
        COMMANDS.lock().unwrap().completions.extend([item("final-read"), item("unseen")]);
        assert!(completions(&other, project, None, crate::chat::Permission::Ask).text().is_none());
        assert!(completions(&chat, &project.join("another-project"), None, crate::chat::Permission::Ask).text().is_none());
        {
            let batch = completions(&chat, project, Some("final-read"), crate::chat::Permission::Ask);
            assert_eq!(batch.text().as_deref(), Some("unseen"));
            assert!(completions(&chat, project, None, crate::chat::Permission::Ask).text().is_none(), "a pending send reserves its notices");
        }
        let mut retry = completions(&chat, project, Some("final-read"), crate::chat::Permission::Ask);
        assert_eq!(retry.text().as_deref(), Some("unseen"), "a failed send releases its reservation");
        retry.delivered();
        assert!(completions(&chat, project, None, crate::chat::Permission::Ask).text().is_none());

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
        let scrub = Scrub::new(true, Path::new(r"C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")),
            &["alice@example.test".into()], None, &[]);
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

    #[test]
    fn cut_output_keeps_its_first_and_last_lines_and_never_repeats_any() {
        let scrub = Scrub::new(true, Path::new(r"C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")), &[], None, &[]);
        let log: String = (0..30_000).map(|n| format!("line {n}\n")).collect();
        let mut output = Output::default();
        output.push(b"error in C:\\Users\\Alice\\project\\a.rs\n");
        output.push(log.as_bytes());
        for scrub in [Some(&scrub), None] {
            let mut cursor = Cursor::default();
            let text = shown(&output, &mut cursor, true, scrub);
            assert!(text.starts_with(if scrub.is_some() { "error in .\\a.rs\nline 0\n" } else { "error in C:" }), "{}", &text[..80]);
            assert!(text.ends_with("line 29999\n") && cursor.cut);
            assert!(text.chars().count() < MAX_OUT + 60 && text.matches("bytes omitted").count() == 1);
            assert_eq!(shown(&output, &mut cursor, true, scrub), "", "nothing new");
        }
        // A poll that saw the start gets what came after it, and one past the kept start only the end.
        let from = |seen| shown(&output, &mut Cursor { seen, ..Default::default() }, true, Some(&scrub));
        assert!(from(37).starts_with("line 0\nline 1\n"), "{}", &from(37)[..60]);
        assert!(from(MAX_BUF as u64).starts_with("[... "));
        // A middle that is only shortened counts as cut too; short output does not.
        let mut cursor = Cursor::default();
        let mut output = Output::default();
        output.push(&log.as_bytes()[..MAX_OUT - 5]);
        shown(&output, &mut cursor, true, Some(&scrub));
        assert!(!cursor.cut);
        output.push(log.as_bytes().get(..MAX_OUT + 500).unwrap());
        assert!(shown(&output, &mut cursor, true, Some(&scrub)).contains("characters omitted") && cursor.cut);
    }

    #[test]
    fn a_long_result_says_how_to_read_the_rest() {
        let _store = crate::store::TEST_STORE.lock().unwrap();
        let fixture = crate::agent_files::tests::Fixture::new();
        let project = fixture.0.canonicalize().unwrap();
        crate::store::load(project.join("chats.json")).unwrap();
        let registered = crate::store::add_project(project.display().to_string());
        let chat = crate::store::start_turn(None, &[], None, &registered.id, "Prompt", Default::default(), None).unwrap();
        let run = |count: u32| {
            let command = if cfg!(windows) { format!("1..{count}") } else { format!("seq 1 {count}") };
            tauri::async_runtime::block_on(async {
                let session = start(&command, &project, &chat, &project, Some(77), None, RuntimeOptions::default(),
                    || platform::spawn(&command, &project).map_err(|e| e.to_string())).unwrap();
                let cursor = session.cursor.clone().try_lock_owned().unwrap();
                wait(&session, cursor, MAX_YIELD_MS).await.unwrap()
            })
        };
        let result = run(40_000);
        assert_eq!(result["exit_code"], 0, "{result}");
        let output = result["output"].as_str().unwrap().replace('\r', "");
        assert!(output.starts_with("1\n2\n3\n") && output.ends_with("39999\n40000\n"), "{output}");
        let id = format!("command-{}", result["recall_output"].as_str().unwrap());
        assert!(result["notice"].as_str().unwrap().contains(&id));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        let more = crate::chat::recall::call(&chat, &project, &json!({ "id": id }), deadline).unwrap();
        assert!(more["text"].as_str().unwrap().starts_with("1\n2\n3\n") || more["text"].as_str().unwrap().starts_with("1\r\n"));
        assert!(run(10).get("notice").is_none());
    }

    #[tokio::test]
    async fn a_second_poll_hears_that_the_first_still_waits() {
        let dir = std::env::temp_dir();
        let (wait, owner) = (if cfg!(windows) { "Start-Sleep -Seconds 60" } else { "sleep 60" }, "busy-poll-test");
        let started = exec(wait, &dir, owner, &dir, Some(100), RuntimeOptions::default()).await.unwrap();
        let id = started["session_id"].as_u64().unwrap();
        let session = COMMANDS.lock().unwrap().get(id as u32, owner).unwrap();
        let first = session.cursor.clone().lock_owned().await;
        let busy = write_stdin(id, owner, &dir, "", false, Some(100)).await.unwrap_err();
        assert!(busy.starts_with(&format!("Another call is already waiting on session {id}.")), "{busy}");
        assert!(write_stdin(id, "another-chat", &dir, "", false, Some(100)).await.unwrap_err().starts_with("No running command"));
        drop(first);
        assert_eq!(write_stdin(id, owner, &dir, "", true, None).await.unwrap()["stop_reason"], "tool");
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
        let scrub = Scrub::new(true, Path::new(r"\\?\C:\Users\Alice\project"), Some(Path::new(r"C:\Users\Alice")),
            &["alice@example.com".to_owned()], None, &[]);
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
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    use ::windows::Win32::{Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT}, System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject}};
    use std::os::windows::io::{AsRawHandle, FromRawHandle};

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
        // The time to end by itself runs on this thread, so nothing may block it before the end.
        tokio::time::timeout(Duration::from_secs(8), async {
            while list(owner)[0]["ended_at"].is_null() { tokio::time::sleep(Duration::from_millis(25)).await; }
        }).await.unwrap();
        for process in [&child, &grandchild] {
            assert_eq!(unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 5_000) }, WAIT_OBJECT_0);
        }
        assert_eq!(list(owner)[0]["stopped"], true);
        // The shells it asked to end can still say something.
        assert!(output(owner, id).unwrap().output.starts_with(&snapshot));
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

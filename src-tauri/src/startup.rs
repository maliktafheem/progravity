//! Launch state for the main window.
use serde::{Deserialize, Serialize};
use std::{
    borrow::Cow,
    sync::{atomic::{AtomicBool, Ordering}, Mutex},
    time::{Duration, Instant},
};
use tauri::{AppHandle, Emitter, Manager, Webview};
use tokio::sync::{watch, Notify};
use crate::log::{self, Event};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Cloudflare: the quick tunnel or the stable address, before anything goes to Google.
    Connection,
    Engine,
    Signin,
    Tools,
    Models,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    SignIn,
    RobotCheck,
    ShowGemini,
    Setup,
    Retry,
    Restart,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    SignInRequired,
    RobotCheck,
    EngineOpenFailed,
    EngineWakeFailed,
    EngineRecoveryFailed,
    GeminiPageStalled,
    NetworkUnavailable,
    GeminiServerError,
    AccountMismatch,
    CustomAppsUnavailable,
    CustomAppRefused,
    CustomAppLinkFailed,
    CloudflaredMissing,
    CloudflaredStartFailed,
    TunnelUnavailable,
    TunnelClosed,
    TunnelRateLimited,
    TunnelNoNetwork,
    RelayUnavailable,
    RelayRefused,
    RelayOutdated,
    RelayTokenRefused,
    RelayUpdateFailed,
    /// Cloudflare itself refuses the address: most likely the day's free allowance is used up.
    RelayAllowance,
    RelayNameTaken,
    LocalServerFailed,
    ConnectionStopped,
    ModelsUnavailable,
    GeminiSetupNeeded,
    SavedStateLocked,
    SavedStateCorrupt,
    SavedStateRestoreFailed,
    SavedStateTooLarge,
    SavedStateUnavailable,
    DataFolderUnavailable,
    PreviousBrowserRunning,
    MainWindowFailed,
    MainWindowRecoveryFailed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Issue {
    reason: Reason,
    action: Action,
    detail: &'static str,
}

impl Reason {
    pub fn issue(self) -> Issue {
        use Action::{Restart, Retry, Setup, ShowGemini};
        let (action, detail) = match self {
            Self::SignInRequired => (Action::SignIn, "Gemini needs your Google sign-in. Sign in in Gemini’s window."),
            Self::RobotCheck => (Action::RobotCheck, "Google wants to check you are not a robot. Answer it in Gemini’s window."),
            Self::EngineOpenFailed => (Restart, "Gemini’s window could not open. Restart Progravity."),
            Self::EngineWakeFailed => (Restart, "Gemini’s window could not wake up. Restart Progravity."),
            Self::EngineRecoveryFailed => (Restart, "Gemini’s page could not reopen. Restart Progravity."),
            Self::GeminiPageStalled => (Retry, "Gemini’s page stopped loading. Press Try again."),
            Self::NetworkUnavailable => (Retry, "Gemini’s page could not load. Check your internet connection, then press Try again."),
            Self::GeminiServerError => (Retry, "Google’s server had a problem. Press Try again."),
            Self::AccountMismatch => (ShowGemini, "Gemini may be signed in to another Google account. Open Gemini and check which one it is."),
            Self::CustomAppsUnavailable => (ShowGemini, "Gemini offers no custom apps, which Progravity needs. Open Gemini and check whether your account has them."),
            Self::CustomAppRefused => (Retry, "Google refused to link Progravity’s custom app. Press Try again."),
            Self::CustomAppLinkFailed => (Retry, "Progravity could not finish linking its custom app in Gemini. Press Try again."),
            Self::CloudflaredMissing => (Setup, "The program for the temporary address is missing. Reinstall Progravity, or set up a stable address in Connection settings."),
            Self::CloudflaredStartFailed => (Setup, "The program for the temporary address could not start. Set up a stable address in Connection settings instead."),
            Self::TunnelUnavailable => (Retry, "The temporary address could not be reached. Check your internet connection, then press Try again."),
            Self::TunnelClosed => (Retry, "The temporary address closed. Press Try again."),
            Self::TunnelRateLimited => (Retry, "Cloudflare gives this network no new temporary address for now. Progravity tries again by itself. A stable address avoids this."),
            Self::TunnelNoNetwork => (Retry, "Progravity could not reach Cloudflare. Check your internet connection. Progravity tries again by itself."),
            Self::RelayUnavailable => (Retry, "Progravity can’t reach the stable address. It retries automatically. If this continues, try another network."),
            Self::RelayRefused => (Setup, "The stable address refused this app. Another computer may have set it up for itself. Setting it up again here, in Connection settings, disconnects that one."),
            Self::RelayOutdated => (Setup, "The stable address needs an update. Do it in Connection settings."),
            Self::RelayTokenRefused => (Setup, "Cloudflare no longer accepts the saved token. Add a new one in Connection settings."),
            Self::RelayUpdateFailed => (Retry, "Progravity could not update the stable address. Check your internet connection, then press Try again."),
            Self::RelayAllowance => {
                static SAYS: std::sync::LazyLock<String> = std::sync::LazyLock::new(|| format!("Cloudflare answers, but refuses Progravity’s address. Most likely today’s free allowance of your Cloudflare account is used up. It starts again at {}, and Progravity tries by itself.",
                    crate::relay::allowance::starts_again()));
                (Retry, SAYS.as_str())
            }
            Self::RelayNameTaken => (Setup, "A Worker in your Cloudflare account has a name that Progravity needs for more chats at once, and it is not Progravity’s. Set the address up again in Connection settings, or rename that Worker."),
            Self::LocalServerFailed => (Restart, "Progravity could not start its project tools. Restart Progravity."),
            Self::ConnectionStopped => (Restart, "Progravity’s connection stopped. Restart Progravity."),
            Self::ModelsUnavailable => (Retry, "Progravity could not read Gemini’s model list. Press Try again."),
            Self::GeminiSetupNeeded => (ShowGemini, "This Google account has not used Gemini yet. Open Gemini, finish its welcome steps, then press Try again."),
            Self::SavedStateLocked => (Restart, "Another program is using a Progravity data file. Close that program, then restart Progravity."),
            Self::SavedStateCorrupt => (Restart, "A Progravity data file is damaged. Keep it, put a good copy in its place, then restart Progravity."),
            Self::SavedStateRestoreFailed => (Restart, "Progravity could not restore a damaged data file. Check free space and file permissions, then restart Progravity."),
            Self::SavedStateTooLarge => (Restart, "A Progravity data file is too large. Keep it, put a smaller good copy in its place, then restart Progravity."),
            Self::SavedStateUnavailable => (Restart, "Progravity could not use its saved data. Check free space and file permissions, then restart Progravity."),
            Self::DataFolderUnavailable => (Restart, "Progravity could not prepare its data folder. Check its permissions, then restart Progravity."),
            Self::PreviousBrowserRunning => (Restart, "The browser from the last start is still closing. Wait a moment, then restart Progravity."),
            Self::MainWindowFailed => (Restart, "Progravity’s window could not open. Restart Progravity."),
            Self::MainWindowRecoveryFailed => (Restart, "Progravity’s window could not reopen. Restart Progravity."),
        };
        Issue { reason: self, action, detail }
    }

    pub fn detail(self) -> &'static str { self.issue().detail }

    pub fn retryable(self) -> bool { self.issue().action == Action::Retry }

    pub fn progress(self) -> Progress {
        let issue = self.issue();
        match issue.action {
            Action::SignIn | Action::RobotCheck | Action::Setup => Progress::NeedsUser { issue },
            Action::ShowGemini | Action::Retry | Action::Restart => Progress::Failed { issue },
        }
    }

    pub fn saved_state(error: &str) -> Self {
        // Store errors name the kind before their advice, which can also mention a damaged file.
        let cause = error.split_once(". ").map_or(error, |(cause, _)| cause);
        if cause.ends_with(" is locked") {
            Self::SavedStateLocked
        } else if cause.ends_with(" is corrupt") {
            Self::SavedStateCorrupt
        } else if cause.ends_with("its backup could not be restored") {
            Self::SavedStateRestoreFailed
        } else if cause.ends_with("exceeds its size limit") {
            Self::SavedStateTooLarge
        } else {
            Self::SavedStateUnavailable
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Progress {
    Waiting,
    Running { detail: Cow<'static, str> },
    Done,
    NeedsUser { #[serde(flatten)] issue: Issue },
    Failed { #[serde(flatten)] issue: Issue },
}

/// What the diagnostic report may say about a step: its state and reason code, never its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DiagnosticState {
    Waiting, Running, Done, NeedsUser(Reason), Failed(Reason),
}

impl Progress {
    fn diagnostic_state(&self) -> DiagnosticState {
        match self {
            Self::Waiting => DiagnosticState::Waiting,
            Self::Running { .. } => DiagnosticState::Running,
            Self::Done => DiagnosticState::Done,
            Self::NeedsUser { issue } => DiagnosticState::NeedsUser(issue.reason),
            Self::Failed { issue } => DiagnosticState::Failed(issue.reason),
        }
    }
}

#[derive(Clone, Serialize)]
struct Row {
    id: Step,
    #[serde(flatten)]
    progress: Progress,
    #[serde(skip)]
    timing: Option<Timing>,
    /// When the step last changed state, from startup or the last reset (diagnostic report).
    #[serde(skip)]
    changed_ms: u128,
}

#[derive(Clone, Copy)]
struct Timing {
    since: Instant,
    detail: &'static str,
    slow: u64,
}

impl Timing {
    fn progress(self, now: Instant) -> Progress {
        let seconds = now.duration_since(self.since).as_secs();
        let detail = if seconds >= self.slow {
            Cow::Owned(format!("{} ({seconds} seconds so far)", self.detail))
        } else {
            Cow::Borrowed(self.detail)
        };
        Progress::Running { detail }
    }
}

#[derive(Clone, Serialize)]
struct Fatal {
    title: &'static str,
    #[serde(flatten)]
    issue: Issue,
    /// The damaged file the user may start without. Never the chats: they are what the app is for.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<&'static str>,
}

/// The files with a part of the setup that can be made again, as the failure titles in main.rs name them.
const REPLACEABLE: [&str; 3] = ["settings.json", "connection.json", "schedules.json"];

fn replaceable(title: &'static str, reason: Reason) -> Option<&'static str> {
    title.strip_prefix("Could not load ").filter(|file| reason == Reason::SavedStateCorrupt && REPLACEABLE.contains(file))
}

#[derive(Clone, Serialize)]
pub struct Snapshot {
    steps: [Row; 5],
    ready: bool,
    started_ms: u64,
    #[serde(skip)]
    started: Instant,
    #[serde(skip_serializing_if = "Option::is_none")]
    fatal: Option<Fatal>,
}

impl Snapshot {
    fn new(started_ms: u64) -> Self {
        Self {
            steps: [Step::Connection, Step::Engine, Step::Signin, Step::Tools, Step::Models]
                .map(|id| Row { id, progress: Progress::Waiting, timing: None, changed_ms: 0 }),
            ready: false,
            started_ms,
            started: Instant::now(),
            fatal: None,
        }
    }

    // Returning users can finish sign-in before the first relay handshake. Keep the
    // failure on the visible connection row until both prerequisites have finished.
    fn connection_step(&self) -> Step {
        if self.steps[Step::Connection as usize].progress == Progress::Done
            && self.steps[Step::Signin as usize].progress == Progress::Done
        { Step::Tools } else { Step::Connection }
    }

    fn retry(&mut self, step: Step) -> Result<Step, String> {
        let Progress::Failed { issue } = self.steps[step as usize].progress else {
            return Err("This step is no longer waiting for a retry.".into());
        };
        if self.fatal.is_some() || !issue.reason.retryable() {
            return Err("This step is no longer waiting for a retry.".into());
        }
        self.work(step, "Retrying", 5, Instant::now());
        // The transport listens on Tools throughout its lifetime, including before sign-in.
        Ok(match issue.reason {
            Reason::RelayUnavailable | Reason::RelayUpdateFailed | Reason::TunnelUnavailable
            | Reason::TunnelClosed | Reason::TunnelRateLimited | Reason::TunnelNoNetwork => Step::Tools,
            _ if step == Step::Connection => Step::Tools,
            _ => step,
        })
    }

    fn update(&mut self, step: Step, progress: Progress) -> bool {
        if self.fatal.is_some() { return false; }
        let row = &mut self.steps[step as usize];
        if !matches!(progress, Progress::Running { .. }) { row.timing = None; }
        if row.progress == progress { return false; }
        let state = progress.diagnostic_state();
        if row.progress.diagnostic_state() != state {
            // The clock's detail changes every second; only a new state is a diagnostic event.
            row.changed_ms = self.started.elapsed().as_millis();
            log::record(Event::Startup(step, state));
            if matches!(state, DiagnosticState::Failed(_) | DiagnosticState::NeedsUser(_)) {
                crate::gemini::hollow::append_hollow_log(&format!("startup {step:?} {state:?}"));
            }
        }
        row.progress = progress;
        self.ready = self.steps.iter().all(|row| row.progress == Progress::Done);
        true
    }

    fn work(&mut self, step: Step, detail: &'static str, slow: u64, now: Instant) -> bool {
        if self.fatal.is_some() { return false; }
        let row = &mut self.steps[step as usize];
        let since = row.timing.map_or(now, |timing| timing.since);
        let timing = Timing { since, detail, slow };
        row.timing = Some(timing);
        self.update(step, timing.progress(now))
    }

    fn fail(&mut self, title: &'static str, reason: Reason) {
        self.ready = false;
        self.fatal = Some(Fatal { title, issue: reason.issue(), file: replaceable(title, reason) });
    }
}

pub struct Startup {
    snapshot: Mutex<Snapshot>,
    initialized: AtomicBool,
    retry: [watch::Sender<()>; 5],
    running: Notify,
}

impl Startup {
    pub fn new(started_ms: u64) -> Self {
        Self {
            snapshot: Mutex::new(Snapshot::new(started_ms)),
            initialized: AtomicBool::new(false),
            retry: std::array::from_fn(|_| watch::channel(()).0),
            running: Notify::new(),
        }
    }
}

pub fn initialized(app: &AppHandle) -> bool {
    app.state::<Startup>().initialized.load(Ordering::Acquire)
}

pub fn mark_initialized(app: &AppHandle) {
    app.state::<Startup>().initialized.store(true, Ordering::Release);
}

pub fn fatal(app: &AppHandle, title: &'static str, reason: Reason) {
    let startup = app.state::<Startup>();
    let mut snapshot = startup.snapshot.lock().unwrap();
    snapshot.fail(title, reason);
    log::record(Event::Fatal(reason));
    crate::gemini::hollow::append_hollow_log(&format!("startup fatal {reason:?}"));
    emit(app, &snapshot);
}

pub fn diagnostics(startup: &Startup) -> [(Step, DiagnosticState, u128); 5] {
    startup.snapshot.lock().unwrap().steps.clone()
        .map(|row| (row.id, row.progress.diagnostic_state(), row.changed_ms))
}

#[tauri::command]
pub fn startup_quit(app: AppHandle, startup: tauri::State<'_, Startup>) -> Result<(), String> {
    if startup.snapshot.lock().unwrap().fatal.is_none() { return Err("Startup has not failed.".into()); }
    app.exit(1);
    Ok(())
}

#[tauri::command]
pub async fn startup_restart(app: AppHandle, startup: tauri::State<'_, Startup>) -> Result<(), String> {
    {
        let snapshot = startup.snapshot.lock().unwrap();
        let offered = snapshot.fatal.as_ref().is_some_and(|f| f.issue.action == Action::Restart)
            || snapshot.steps.iter().any(|r| matches!(r.progress, Progress::Failed { issue } if issue.action == Action::Restart));
        if !offered { return Err("Restart is no longer needed.".into()); }
    }
    crate::api::app_restart(app).await
}

/// The user's own choice on the failure screen: start with defaults in place of the damaged file the
/// screen names. The file stays in the data folder under another name, so nothing is discarded.
#[tauri::command]
pub async fn startup_without_file(app: AppHandle, startup: tauri::State<'_, Startup>) -> Result<(), String> {
    let file = startup.snapshot.lock().unwrap().fatal.as_ref().and_then(|f| f.file)
        .ok_or("There is no damaged file to start without.")?;
    crate::store::set_aside(&crate::store::data_dir()?.join(file))?;
    log::add(format!("startup: the user set {file} aside"));
    crate::api::app_restart(app).await
}

#[tauri::command]
pub fn startup_retry(app: AppHandle, startup: tauri::State<'_, Startup>, step: Step) -> Result<(), String> {
    let mut snapshot = startup.snapshot.lock().unwrap();
    let listener = snapshot.retry(step)?;
    emit(&app, &snapshot);
    startup.running.notify_one();
    startup.retry[listener as usize].send_replace(());
    Ok(())
}

pub fn retries(app: &AppHandle, step: Step) -> watch::Receiver<()> {
    app.state::<Startup>().retry[step as usize].subscribe()
}

pub async fn pause(retry: &mut watch::Receiver<()>, seconds: u64) {
    tokio::select! {
        _ = retry.changed() => {},
        _ = tokio::time::sleep(Duration::from_secs(seconds)) => {},
    }
}

#[tauri::command]
pub fn startup_get(webview: Webview, startup: tauri::State<'_, Startup>) -> Result<Snapshot, String> {
    crate::attach::main_only(&webview)?;
    Ok(startup.snapshot.lock().unwrap().clone())
}

fn emit(app: &AppHandle, snapshot: &Snapshot) {
    // Keep concurrent changes and their emissions in the same order.
    let _ = app.emit_to("main", "startup", snapshot);
}

pub fn connection_step(app: &AppHandle) -> Step {
    app.state::<Startup>().snapshot.lock().unwrap().connection_step()
}

pub fn set(app: &AppHandle, step: Step, progress: Progress) {
    let startup = app.state::<Startup>();
    let mut snapshot = startup.snapshot.lock().unwrap();
    if snapshot.update(step, progress) { emit(app, &snapshot); }
}

pub fn fail(app: &AppHandle, step: Step, reason: Reason) {
    set(app, step, reason.progress());
}

/// [`fail`] with a sentence that says more than the reason's own.
pub fn fail_as(app: &AppHandle, step: Step, reason: Reason, detail: &'static str) {
    set(app, step, Progress::Failed { issue: Issue { detail, ..reason.issue() } });
}

pub fn reset(app: &AppHandle) {
    let startup = app.state::<Startup>();
    let mut snapshot = startup.snapshot.lock().unwrap();
    *snapshot = Snapshot::new(crate::store::now());
    emit(app, &snapshot);
}

pub fn ready(app: &AppHandle) -> bool {
    app.state::<Startup>().snapshot.lock().unwrap().ready
}

/// Returns the failure detail when startup is stuck on an issue that neither the app nor the user can end here.
pub fn blocked(app: &AppHandle) -> Option<String> {
    let startup = app.state::<Startup>();
    let snapshot = startup.snapshot.lock().unwrap();
    if snapshot.ready { return None; }
    snapshot.steps.iter().find_map(|s| match &s.progress {
        Progress::Failed { issue } if !issue.reason.retryable() => Some(issue.detail.to_owned()),
        _ => None,
    })
}

/// What keeps Gemini from being ready, in the user's words, and whether only they can change that, in this window.
pub fn trouble(app: &AppHandle) -> Option<(&'static str, bool)> {
    let startup = app.try_state::<Startup>()?;
    let snapshot = startup.snapshot.lock().unwrap();
    snapshot.steps.iter().find_map(|row| match &row.progress {
        Progress::NeedsUser { issue } | Progress::Failed { issue } => Some((issue.detail, issue.action != Action::Retry)),
        _ => None,
    })
}

pub fn begin_signin(app: &AppHandle) {
    let startup = app.state::<Startup>();
    let mut snapshot = startup.snapshot.lock().unwrap();
    if matches!(snapshot.steps[Step::Signin as usize].progress, Progress::Waiting)
        && snapshot.work(Step::Signin, "Checking whether you’re signed in to Google", 5, Instant::now())
    {
        emit(app, &snapshot);
        startup.running.notify_one();
    }
}

pub fn work(app: &AppHandle, step: Step, detail: &'static str, slow: u64) {
    let startup = app.state::<Startup>();
    let mut snapshot = startup.snapshot.lock().unwrap();
    if snapshot.work(step, detail, slow, Instant::now()) {
        emit(app, &snapshot);
        startup.running.notify_one();
    }
}

/// Keep an elapsed value moving even while the underlying operation has nothing new to report.
pub async fn report_slow_steps(app: AppHandle) {
    let startup = app.state::<Startup>();
    loop {
        let running = {
            let mut snapshot = startup.snapshot.lock().unwrap();
            let now = Instant::now();
            let mut changed = false;
            let mut running = false;
            for step in [Step::Connection, Step::Engine, Step::Signin, Step::Tools, Step::Models] {
                if let Some(timing) = snapshot.steps[step as usize].timing {
                    changed |= snapshot.update(step, timing.progress(now));
                    running = true;
                }
            }
            if changed { emit(&app, &snapshot); }
            running && snapshot.fatal.is_none()
        };
        if running {
            tokio::time::sleep(Duration::from_secs(1)).await;
        } else {
            startup.running.notified().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, to_value};

    /// Every reason the core can send is in the UI's `StartupReason` type (three were missing
    /// after PR #13 added them here only).
    #[test]
    fn the_ui_knows_every_startup_reason() {
        let source = include_str!("startup.rs");
        let variants = source.split("pub enum Reason {").nth(1).unwrap().split('}').next().unwrap();
        let ui = include_str!("../../ui/src/tauri.ts");
        let names: Vec<&str> = variants.lines().map(|l| l.trim().trim_end_matches(',')).filter(|l| !l.is_empty() && !l.starts_with("//")).collect();
        assert!(names.len() > 30, "{names:?}");
        for name in names {
            let mut code = String::new();
            for (i, c) in name.chars().enumerate() {
                if c.is_ascii_uppercase() && i > 0 { code.push('_'); }
                code.push(c.to_ascii_lowercase());
            }
            assert!(ui.contains(&format!("| '{code}'")), "ui/src/tauri.ts StartupReason lacks '{code}'");
        }
    }

    #[test]
    fn failure_has_one_action_and_keeps_the_existing_snapshot_shape() {
        let mut snapshot = Snapshot::new(123);
        for step in [Step::Connection, Step::Engine, Step::Signin, Step::Tools, Step::Models] {
            snapshot.update(step, Progress::Done);
        }
        assert!(snapshot.ready);
        snapshot.update(Step::Tools, Reason::RelayOutdated.progress());
        let value = to_value(&snapshot).unwrap();
        assert_eq!(value["ready"], false);
        assert_eq!(value["steps"][3], json!({
            "id": "tools", "status": "needs_user", "reason": "relay_outdated", "action": "setup",
            "detail": Reason::RelayOutdated.issue().detail
        }));
        snapshot.fail("Could not start", Reason::SavedStateLocked);
        assert!(!snapshot.update(Step::Tools, Progress::Done));
        assert_eq!(to_value(snapshot).unwrap()["fatal"]["action"], "restart");
    }

    #[test]
    fn only_a_damaged_file_that_can_be_made_again_may_be_started_without() {
        let file = |title, reason| {
            let mut snapshot = Snapshot::new(1);
            snapshot.fail(title, reason);
            to_value(snapshot).unwrap()["fatal"]["file"].clone()
        };
        assert_eq!(file("Could not load connection.json", Reason::SavedStateCorrupt), "connection.json");
        // The chats are never offered, and neither is a file that is only locked or cannot be restored.
        assert_eq!(file("Could not load chats.json", Reason::SavedStateCorrupt), json!(null));
        for reason in [Reason::SavedStateLocked, Reason::SavedStateRestoreFailed, Reason::SavedStateUnavailable, Reason::SavedStateTooLarge] {
            assert_eq!(file("Could not load settings.json", reason), json!(null), "{reason:?}");
        }
        assert_eq!(file("Could not open Progravity", Reason::MainWindowFailed), json!(null));
        // The names come from the titles start_app gives.
        let source = include_str!("main.rs");
        for name in REPLACEABLE { assert!(source.contains(&format!("(\"Could not load {name}\"")), "{name}"); }
    }

    #[test]
    fn stored_errors_offer_the_repair_that_matches_the_cause() {
        use Reason::*;
        assert_eq!(Reason::saved_state("chats.json backup is locked. Close other apps."), SavedStateLocked);
        assert_eq!(Reason::saved_state("settings.json is corrupt. Keep a copy."), SavedStateCorrupt);
        assert_eq!(Reason::saved_state("settings.json is corrupt and its backup could not be restored. Check space."), SavedStateRestoreFailed);
        assert_eq!(Reason::saved_state("agents.json exceeds its size limit. Keep a copy."), SavedStateTooLarge);
        assert_eq!(Reason::saved_state("chats.json cannot be read."), SavedStateUnavailable);
        assert_eq!(SignInRequired.issue().action, Action::SignIn);
        assert_eq!(RobotCheck.issue().action, Action::RobotCheck);
        assert_eq!(CustomAppsUnavailable.issue().action, Action::ShowGemini);
        assert_eq!(GeminiSetupNeeded.issue().action, Action::ShowGemini);
        assert!(!GeminiSetupNeeded.retryable());
        assert_eq!(to_value(GeminiSetupNeeded).unwrap(), "gemini_setup_needed");
        assert_eq!(CustomAppRefused.issue().action, Action::Retry);
    }

    #[test]
    fn progress_clock_keeps_its_start_across_details_and_stops_on_failure() {
        let mut snapshot = Snapshot::new(123);
        let start = Instant::now();
        snapshot.work(Step::Tools, "Getting a temporary address", 60, start);
        snapshot.work(Step::Tools, "Linking Gemini", 60, start + Duration::from_secs(61));
        assert_eq!(to_value(&snapshot).unwrap()["steps"][3]["detail"], "Linking Gemini (61 seconds so far)");
        snapshot.update(Step::Tools, Reason::TunnelClosed.progress());
        assert!(snapshot.steps[3].timing.is_none());
    }

    #[test]
    fn fast_signin_does_not_hide_a_slow_relay_failure() {
        let mut s = Snapshot::new(0);
        s.work(Step::Connection, "Connecting", 5, Instant::now());
        s.update(Step::Engine, Progress::Done);
        s.update(Step::Signin, Progress::Done);
        s.update(s.connection_step(), Reason::RelayUnavailable.progress());
        assert_eq!(s.retry(Step::Connection), Ok(Step::Tools));
        s.update(Step::Connection, Progress::Done);
        assert_eq!(s.connection_step(), Step::Tools);
    }

    #[test]
    fn transport_precedes_signin_and_retry_wakes_the_connection_in_both_phases() {
        let mut s = Snapshot::new(0);
        for step in [Step::Connection, Step::Tools] {
            assert_eq!(s.connection_step(), step);
            s.update(step, Reason::RelayUnavailable.progress());
            assert_eq!(s.retry(step), Ok(Step::Tools));
            assert!(matches!(s.steps[step as usize].progress, Progress::Running { .. }));
            assert!(s.retry(step).is_err());
            if step == Step::Connection {
                s.update(step, Progress::Done);
                s.work(Step::Signin, "Checking", 5, Instant::now());
                assert_eq!(s.steps[Step::Tools as usize].progress, Progress::Waiting);
                s.update(Step::Signin, Progress::Done);
            }
        }
    }

    #[tokio::test]
    async fn retry_skips_backoff_even_if_pressed_before_the_pause() {
        let (send, mut retry) = watch::channel(());
        send.send_replace(());
        tokio::time::timeout(Duration::from_secs(1), pause(&mut retry, 900)).await.unwrap();
        assert!(!retry.has_changed().unwrap());
    }
}

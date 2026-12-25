//! The computer stays awake during a reply, and after it while something still runs that Gemini or the user waits for:
//! a command that ends by itself, a check, a pull request whose checks are looked at. A server that just stays up
//! does not count.
//!
//! Windows execution state is per thread. Use Tauri's main thread for both transitions.
use std::{
    sync::{atomic::{AtomicBool, Ordering::Relaxed}, Mutex},
    time::{Duration, Instant},
};
use tauri::AppHandle;

static RUNNING: AtomicBool = AtomicBool::new(false);
/// Since when work runs without a reply.
static ALONE: Mutex<Option<Instant>> = Mutex::new(None);
static LOOKING: AtomicBool = AtomicBool::new(false);
static AWAKE: AtomicBool = AtomicBool::new(false);

/// How often it looks whether such work still runs.
const EVERY: Duration = Duration::from_secs(10);
/// The longest it stays awake without a reply, whatever still runs.
const MOST: Duration = Duration::from_secs(12 * 60 * 60);

pub fn set_running(app: &AppHandle, running: bool) {
    if RUNNING.swap(running, Relaxed) == running { return; }
    *ALONE.lock().unwrap() = None;
    if running { refresh(app); } else { look(app); }
}

/// Something may run on without a reply: look at it until it has ended.
pub fn look(app: &AppHandle) {
    if !RUNNING.load(Relaxed) { ALONE.lock().unwrap().get_or_insert_with(Instant::now); }
    refresh(app);
    if LOOKING.swap(true, Relaxed) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while !RUNNING.load(Relaxed) && crate::shell::work_alone() {
            tokio::time::sleep(EVERY).await;
            refresh(&app);
        }
        LOOKING.store(false, Relaxed);
        if RUNNING.load(Relaxed) { return; }
        *ALONE.lock().unwrap() = None;
        // It began in this moment.
        if crate::shell::work_alone() { look(&app); } else { refresh(&app); }
    });
}

pub fn refresh(app: &AppHandle) {
    // Read current state when the UI thread handles the request. Multiple queued refreshes
    // can span a fast Stop or a settings change.
    let _ = app.run_on_main_thread(|| {
        let settings = crate::api::settings();
        let alone = ALONE.lock().unwrap().map(|since| since.elapsed());
        let awake = settings.keep_awake && (RUNNING.load(Relaxed) || holds(alone, settings.awake_after) && crate::shell::work_alone());
        if AWAKE.swap(awake, Relaxed) != awake { set_awake(awake); }
    });
}

/// Whether work without a reply keeps the computer awake after this time. `minutes`: at most this long, None: until it ends.
fn holds(alone: Option<Duration>, minutes: Option<u32>) -> bool {
    alone.is_some_and(|alone| alone < minutes.map_or(MOST, |m| Duration::from_secs(u64::from(m) * 60)))
}

pub fn exit() {
    RUNNING.store(false, Relaxed);
    set_awake(false);
}

#[cfg(windows)]
fn set_awake(awake: bool) {
    use windows::Win32::System::Power::SetThreadExecutionState;
    if unsafe { SetThreadExecutionState(execution_state(awake)) }.0 == 0 {
        crate::log::add("keep awake: Windows refused the execution state".into());
    }
}

#[cfg(windows)]
fn execution_state(awake: bool) -> windows::Win32::System::Power::EXECUTION_STATE {
    use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
    if awake { ES_CONTINUOUS | ES_SYSTEM_REQUIRED } else { ES_CONTINUOUS }
}

/// Linux: hold a systemd sleep lock while a run is going. The lock
/// lasts as long as the inhibitor child, which ends with the app thread that started it.
#[cfg(target_os = "linux")]
fn set_awake(awake: bool) {
    use std::os::unix::process::CommandExt;
    static INHIBITOR: std::sync::Mutex<Option<std::process::Child>> = std::sync::Mutex::new(None);
    let mut held = INHIBITOR.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(mut child) = held.take() {
        let _ = child.kill();
        let _ = child.wait();
    }
    if !awake {
        return;
    }
    let Some((inhibit, sleep)) = inhibit_command() else {
        crate::log::add("keep awake: systemd-inhibit was not found".into());
        return;
    };
    let mut cmd = std::process::Command::new(inhibit);
    cmd.args(inhibit_args(sleep))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    unsafe { cmd.pre_exec(crate::shell::die_with_parent()); }
    match cmd.spawn() {
        Ok(child) => *held = Some(child),
        Err(e) => crate::log::add(format!("keep awake: systemd-inhibit did not start: {e}")),
    }
}

/// systemd-inhibit and sleep by absolute path: never one from PATH.
#[cfg(target_os = "linux")]
fn inhibit_command() -> Option<(&'static str, &'static str)> {
    let first = |paths: [&'static str; 2]| paths.into_iter().find(|p| std::path::Path::new(p).is_file());
    Some((first(["/usr/bin/systemd-inhibit", "/bin/systemd-inhibit"])?, first(["/usr/bin/sleep", "/bin/sleep"])?))
}

#[cfg(target_os = "linux")]
fn inhibit_args(sleep: &str) -> [&str; 6] {
    ["--what=sleep", "--who=Progravity", "--why=An agent run is in progress", "--mode=block", sleep, "infinity"]
}

#[cfg(all(not(windows), not(target_os = "linux")))]
fn set_awake(_: bool) {}

#[cfg(test)]
mod limits {
    use super::*;

    #[test]
    fn work_without_a_reply_holds_for_as_long_as_the_user_says() {
        let after = |minutes: u64| Some(Duration::from_secs(minutes * 60));
        assert!(!holds(None, None) && !holds(None, Some(60)), "nothing began");
        assert!(!holds(after(0), Some(0)), "switched off");
        assert_eq!([14, 15, 90].map(|m| holds(after(m), Some(15))), [true, false, false]);
        assert_eq!([90, 719, 720].map(|m| holds(after(m), None)), [true, true, false]);
    }
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn requests_system_only_and_clears_continuous_state() {
        use windows::Win32::System::Power::{ES_CONTINUOUS, ES_SYSTEM_REQUIRED};
        assert_eq!(super::execution_state(true).0, (ES_CONTINUOUS | ES_SYSTEM_REQUIRED).0);
        assert_eq!(super::execution_state(false).0, ES_CONTINUOUS.0);
    }
}

#[cfg(all(test, target_os = "linux"))]
mod linux_tests {
    #[test]
    fn the_sleep_lock_blocks_sleep_only_and_runs_absolute_paths() {
        let args = super::inhibit_args("/usr/bin/sleep");
        assert_eq!(&args[..4], ["--what=sleep", "--who=Progravity", "--why=An agent run is in progress", "--mode=block"]);
        assert_eq!(&args[4..6], ["/usr/bin/sleep", "infinity"]);
        if let Some((inhibit, sleep)) = super::inhibit_command() {
            assert!(inhibit.starts_with('/') && sleep.starts_with('/'));
        }
    }
}

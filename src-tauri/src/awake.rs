//! Windows execution state is per thread. Use Tauri's main thread for both transitions.
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use tauri::AppHandle;

static RUNNING: AtomicBool = AtomicBool::new(false);

pub fn set_running(app: &AppHandle, running: bool) {
    if RUNNING.swap(running, Relaxed) != running { refresh(app); }
}

pub fn refresh(app: &AppHandle) {
    // Read current state when the UI thread handles the request. Multiple queued refreshes
    // can span a fast Stop or a settings change.
    let _ = app.run_on_main_thread(|| {
        let running = RUNNING.load(Relaxed);
        set_awake(running && crate::api::settings().keep_awake);
    });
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

/// Linux: hold a systemd sleep lock while a run is going (plan-mac-linux.md section 4). The lock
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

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

#[cfg(not(windows))]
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

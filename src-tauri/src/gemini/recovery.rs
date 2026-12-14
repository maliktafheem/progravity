#[cfg(windows)]
mod win_imp {
//! WebView2 failure handling. A notification belongs to one window generation.
use super::super::{destroy_page, open_on, Page};
use crate::{chat, connect, startup::{self, Reason, Step}};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, WebviewWindow};
use tokio::sync::{oneshot, watch};
use tokio::time::{timeout_at, Instant};
use webview2_com::{ExecuteScriptCompletedHandler, Microsoft::Web::WebView2::Win32::*, ProcessFailedEventHandler};
use windows::core::HSTRING;

pub(crate) const PAGE_FAILED: &str = "Gemini’s page failed. The turn was interrupted.";
const UNRESPONSIVE_GRACE: Duration = Duration::from_secs(30);
const PROBE_RETRY: Duration = Duration::from_secs(1);

#[derive(Clone, Copy, Default)]
struct Generation {
    number: u64,
    failed: bool,
    probing: bool,
    recovering: bool,
}

#[derive(Debug, PartialEq, Eq)]
enum Failure {
    Superseded,
    Rebuild,
    AlreadyRecovering,
}

pub(in super::super) struct Process {
    current: std::sync::OnceLock<watch::Sender<Generation>>,
}

impl Process {
    pub(in super::super) const fn new() -> Self {
        Self { current: std::sync::OnceLock::new() }
    }

    fn state(&self) -> &watch::Sender<Generation> {
        self.current.get_or_init(|| watch::channel(Generation::default()).0)
    }

    pub(in super::super) fn failed(&self) -> bool { self.state().borrow().failed }

    pub(in super::super) fn unavailable(&self) -> bool {
        let current = self.state().borrow();
        current.failed || current.recovering
    }

    fn begin(&self) -> u64 {
        let mut number = 0;
        self.state().send_modify(|current| {
            number = current.number.wrapping_add(1);
            *current = Generation { number, recovering: current.recovering, ..Generation::default() };
        });
        number
    }

    pub(in super::super) fn retire(&self) {
        self.begin();
    }

    fn begin_probe(&self, number: u64) -> bool {
        self.state().send_if_modified(|current| {
            if current.number != number || current.failed || current.probing { return false; }
            current.probing = true;
            true
        })
    }

    fn probe_answered(&self, number: u64) -> bool {
        self.state().send_if_modified(|current| {
            if current.number != number || !current.probing { return false; }
            current.probing = false;
            true
        })
    }

    fn fail(&self, number: u64) -> Failure {
        let mut failure = Failure::Superseded;
        self.state().send_if_modified(|current| {
            if current.number != number || current.failed { return false; }
            current.failed = true;
            current.probing = false;
            failure = if current.recovering { Failure::AlreadyRecovering } else { Failure::Rebuild };
            current.recovering = true;
            true
        });
        failure
    }

    fn release_if_healthy(&self) -> bool {
        self.state().send_if_modified(|current| {
            if current.failed { return false; }
            current.recovering = false;
            true
        })
    }

    fn finish_recovery(&self, rebuilt: bool) -> bool {
        let mut ready = false;
        self.state().send_modify(|current| {
            if !rebuilt {
                current.failed = true;
                current.probing = false;
            }
            current.recovering = false;
            ready = !current.failed;
        });
        ready
    }
}

static RECOVERED: std::sync::LazyLock<watch::Sender<u64>> = std::sync::LazyLock::new(|| watch::channel(0).0);

pub(crate) fn recovery_changes() -> watch::Receiver<u64> { RECOVERED.subscribe() }

/// Tasks waiting on a recovery now (task 31: back to their starting count after each turn).
#[cfg(test)]
pub(crate) fn recovery_listeners() -> usize { RECOVERED.receiver_count() }

pub(in super::super) async fn unavailable(page: Page) {
    let process = &page.window_state().process;
    let mut state = process.state().subscribe();
    let generation = state.borrow().number;
    let _ = state.wait_for(|current| current.failed || current.number != generation).await;
}

pub(crate) fn browser_exit(kind: COREWEBVIEW2_PROCESS_FAILED_KIND) -> bool {
    kind == COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
}

fn register(
    view: tauri::webview::PlatformWebview,
    notify: impl Fn(COREWEBVIEW2_PROCESS_FAILED_KIND) + 'static,
) -> windows::core::Result<()> {
    let handler = ProcessFailedEventHandler::create(Box::new(move |_, args| {
        if let Some(args) = args {
            let mut kind = COREWEBVIEW2_PROCESS_FAILED_KIND::default();
            unsafe { args.ProcessFailedKind(&mut kind)?; }
            // Why it failed (crash, out of memory, killed, unresponsive) and the exit code, for the log.
            if let Ok(more) = windows::core::Interface::cast::<ICoreWebView2ProcessFailedEventArgs2>(&args) {
                let (mut reason, mut code) = (COREWEBVIEW2_PROCESS_FAILED_REASON::default(), 0i32);
                unsafe { let _ = more.Reason(&mut reason); let _ = more.ExitCode(&mut code); }
                crate::log::add(format!("engine: process failed, kind {}, reason {}, exit code {code:#x}", kind.0, reason.0));
            }
            notify(kind);
        }
        Ok(())
    }));
    let mut token = 0;
    // The WebView owns its handler. It is released with this controller.
    unsafe { view.controller().CoreWebView2()?.add_ProcessFailed(&handler, &mut token) }
}

pub(crate) fn watch_process(
    window: &WebviewWindow,
    notify: impl Fn(COREWEBVIEW2_PROCESS_FAILED_KIND) + Send + 'static,
) -> tauri::Result<()> {
    window.with_webview(move |view| {
        if register(view, notify).is_err() {
            crate::log::add("engine: could not watch the app window’s browser process".into());
        }
    })
}

pub(in super::super) fn watch_page(
    window: &WebviewWindow, page: Page,
) -> Result<oneshot::Receiver<windows::core::Result<()>>, String> {
    let app = window.app_handle().clone();
    let process = &page.window_state().process;
    let number = process.begin();
    let (tx, rx) = oneshot::channel();
    window.with_webview(move |view| {
        let result = register(view, move |kind| {
            if kind == COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_UNRESPONSIVE {
                if process.begin_probe(number) {
                    let deadline = Instant::now() + UNRESPONSIVE_GRACE;
                    let app = app.clone();
                    log_failure(page, kind, "renderer unresponsive, checking");
                    tauri::async_runtime::spawn(check_renderer(app, page, number, kind, deadline));
                }
            } else {
                log_failure(page, kind, "process failed");
                if matches!(kind, COREWEBVIEW2_PROCESS_FAILED_KIND_BROWSER_PROCESS_EXITED
                    | COREWEBVIEW2_PROCESS_FAILED_KIND_RENDER_PROCESS_EXITED)
                    && process.fail(number) == Failure::Rebuild
                {
                    tauri::async_runtime::spawn(recover(app.clone(), page, number));
                }
            }
        });
        let _ = tx.send(result);
    }).map_err(|_| "Could not watch Gemini’s page process.")?;
    Ok(rx)
}

fn log_failure(page: Page, kind: COREWEBVIEW2_PROCESS_FAILED_KIND, message: &str) {
    crate::log::add(format!("engine: page {} {message}, kind {}", page.entry(), kind.0));
}

async fn check_renderer(
    app: AppHandle, page: Page, number: u64, kind: COREWEBVIEW2_PROCESS_FAILED_KIND, deadline: Instant,
) {
    let process = &page.window_state().process;
    let mut state = process.state().subscribe();
    let answered = tokio::select! {
        biased;
        _ = state.wait_for(|current| current.number != number || !current.probing) => None,
        result = timeout_at(deadline, async {
            while !probe_renderer(&app, page, number).await {
                tokio::time::sleep(PROBE_RETRY).await;
            }
        }) => Some(result.is_ok()),
    };
    match answered {
        Some(true) if process.probe_answered(number) => {
            log_failure(page, kind, "renderer responded on its own");
            return;
        }
        Some(false) => {
            let failure = process.fail(number);
            if failure != Failure::Superseded {
                log_failure(page, kind, "renderer still unresponsive after grace period");
                if failure == Failure::Rebuild { recover(app, page, number).await; }
                return;
            }
        }
        _ => {}
    }
    log_failure(page, kind, "renderer check superseded");
}

async fn probe_renderer(app: &AppHandle, page: Page, number: u64) -> bool {
    let Some(window) = app.get_webview_window(page.label()) else { return false; };
    let process = &page.window_state().process;
    let (tx, rx) = oneshot::channel();
    let queued = window.with_webview(move |view| {
        let current = *process.state().borrow();
        if tx.is_closed() || current.number != number || !current.probing { return; }
        let Ok(core) = (unsafe { view.controller().CoreWebView2() }) else { return; };
        let callback = ExecuteScriptCompletedHandler::create(Box::new(move |result, value| {
            let _ = tx.send(result.is_ok() && value == "true");
            Ok(())
        }));
        // A pending call has the whole grace period. Retry only when it returns without an answer.
        let _ = unsafe { core.ExecuteScript(&HSTRING::from("true"), &callback) };
    });
    queued.is_ok() && rx.await == Ok(true)
}

async fn recover(app: AppHandle, page: Page, number: u64) {
    let state = page.window_state();
    // Interrupt tool admission before waiting for the owner to finish its durable turn cleanup.
    let current = *state.process.state().borrow();
    if current.number == number && current.failed {
        chat::cancel_sleep_on(page);
        chat::interrupt_page(page);
    }
    let engine = chat::engine_lock(page).lock().await;
    if state.process.release_if_healthy() {
        drop(engine);
        chat::interaction::wake_queue();
        crate::agents::wake();
        return;
    }
    emit(&app, page, "recovering", crate::log::Code::PageRecovering);
    if page.is_main() {
        startup::work(&app, Step::Engine, "Reopening Gemini’s page", 5);
    }
    let result = async {
        {
            let _window = state.lock.lock().await;
            chat::cancel_sleep_on(page);
            destroy_page(&app, page).await?;
        }
        open_on(&app, page, false, true).await?;
        connect::recovered(&app, page).await
    }.await;
    if state.process.finish_recovery(result.is_ok()) {
        emit(&app, page, "ready", crate::log::Code::PageReady);
        if page.is_main() { RECOVERED.send_modify(|revision| *revision = revision.wrapping_add(1)); }
    } else {
        if page.is_main() {
            startup::fail(&app, Step::Engine, Reason::EngineRecoveryFailed);
        }
        emit(&app, page, "failed", crate::log::Code::PageRecoveryFailed);
    }
    drop(engine);
    if !page.failed() { chat::schedule_sleep_on(&app, page); }
    chat::interaction::wake_queue();
    crate::agents::wake();
}

fn emit(app: &AppHandle, page: Page, status: &str, code: crate::log::Code) {
    crate::log::add_event(format!("engine: page {} {status}", page.entry()), crate::log::Event::Code(code));
    let _ = app.emit_to("main", "engine-recovery", serde_json::json!({ "page": page.entry(), "status": status }));
}

#[test]
fn only_the_first_failure_of_the_current_window_generation_counts() {
    let process = Process::new();
    let first = process.begin();
    assert_eq!(process.fail(first), Failure::Rebuild);
    assert_eq!(process.fail(first), Failure::Superseded);
    process.retire();
    assert!(!process.failed());
    let next = process.begin();
    assert_eq!(process.fail(first), Failure::Superseded);
    assert!(!process.failed());
    assert!(process.release_if_healthy());
    assert_eq!(process.fail(next), Failure::Rebuild);
}

#[test]
fn a_responsive_renderer_can_clear_its_probe_and_have_another_episode() {
    let process = Process::new();
    let number = process.begin();
    assert!(process.begin_probe(number));
    assert!(!process.unavailable());
    assert!(!process.begin_probe(number));
    assert!(process.probe_answered(number));
    assert!(!process.unavailable());
    assert!(process.begin_probe(number));
}

#[test]
fn an_exit_or_retirement_invalidates_an_outstanding_probe() {
    let process = Process::new();
    let old = process.begin();
    assert!(process.begin_probe(old));
    let number = process.begin();
    assert!(process.begin_probe(number));
    assert!(!process.probe_answered(old));
    assert_eq!(process.fail(old), Failure::Superseded);
    assert!(!process.begin_probe(number));
    assert_eq!(process.fail(number), Failure::Rebuild);
    assert!(!process.probe_answered(number));
    assert!(!process.begin_probe(number));
}

#[test]
fn a_persistent_hang_marks_the_page_unavailable_and_claims_one_rebuild() {
    let process = Process::new();
    let number = process.begin();
    assert!(process.begin_probe(number));
    assert_eq!(process.fail(number), Failure::Rebuild);
    assert!(!process.release_if_healthy());
    assert!(process.failed());
    assert!(process.unavailable());
    let replacement = process.begin();
    assert!(process.unavailable());
    assert!(process.begin_probe(replacement));
    assert_eq!(process.fail(replacement), Failure::AlreadyRecovering);
    assert!(!process.finish_recovery(true));
}

}
#[cfg(windows)]
pub(crate) use win_imp::{browser_exit, recovery_changes, watch_process, PAGE_FAILED};
#[cfg(windows)]
pub(super) use win_imp::{unavailable, watch_page, Process};
#[cfg(all(windows, test))]
pub(crate) use win_imp::recovery_listeners;

#[cfg(not(windows))]
mod unix_imp {
    use super::super::Page;
    use tokio::sync::{oneshot, watch};

    pub(crate) const PAGE_FAILED: &str = "Gemini’s page failed. The turn was interrupted.";

    #[derive(Clone, Copy, Default)]
    struct Generation {
        number: u64,
        failed: bool,
    }

    pub(in super::super) struct Process {
        current: std::sync::OnceLock<watch::Sender<Generation>>,
    }

    impl Process {
        pub(in super::super) const fn new() -> Self {
            Self { current: std::sync::OnceLock::new() }
        }
        fn state(&self) -> &watch::Sender<Generation> {
            self.current.get_or_init(|| watch::channel(Generation::default()).0)
        }
        pub(in super::super) fn failed(&self) -> bool { self.state().borrow().failed }
        pub(in super::super) fn unavailable(&self) -> bool { self.state().borrow().failed }
        pub(in super::super) fn retire(&self) {
            self.state().send_modify(|c| {
                *c = Generation { number: c.number.wrapping_add(1), failed: false };
            });
        }
    }

    static RECOVERED: std::sync::LazyLock<watch::Sender<u64>> =
        std::sync::LazyLock::new(|| watch::channel(0).0);

    pub(crate) fn recovery_changes() -> watch::Receiver<u64> {
        RECOVERED.subscribe()
    }

    /// Tasks waiting on a recovery now (task 31: back to their starting count after each turn).
    #[cfg(test)]
    pub(crate) fn recovery_listeners() -> usize {
        RECOVERED.receiver_count()
    }

    pub(in super::super) async fn unavailable(page: Page) {
        let process = &page.window_state().process;
        let mut state = process.state().subscribe();
        let generation = state.borrow().number;
        let _ = state.wait_for(|c| c.failed || c.number != generation).await;
    }

    pub(crate) fn browser_exit(_kind: i32) -> bool { false }

    pub(crate) fn watch_process(
        _window: &tauri::WebviewWindow,
        _notify: impl Fn(i32) + Send + 'static,
    ) -> tauri::Result<()> {
        Ok(())
    }

    pub(in super::super) fn watch_page(
        _window: &tauri::WebviewWindow,
        _page: Page,
    ) -> Result<oneshot::Receiver<Result<(), String>>, String> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Ok(()));
        Ok(rx)
    }
}

#[cfg(not(windows))]
pub(crate) use unix_imp::{browser_exit, recovery_changes, watch_process, PAGE_FAILED};
#[cfg(not(windows))]
pub(super) use unix_imp::{unavailable, watch_page, Process};
#[cfg(all(not(windows), test))]
pub(crate) use unix_imp::recovery_listeners;

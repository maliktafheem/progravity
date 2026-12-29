//! Hidden Gemini engine: WebView2 windows on gemini.google.com, driven over the
//! DevTools protocol. Gemini's page never gets access to our IPC commands.
use std::{sync::{atomic::{AtomicBool, Ordering}, OnceLock}, time::Duration};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub(crate) mod blocks;
pub(crate) mod math;
pub(crate) mod hollow;
pub(crate) mod protocol;
#[cfg(test)]
pub(crate) mod sim;
mod recovery;
pub(crate) use recovery::{browser_exit, recovery_changes, watch_process, PAGE_FAILED};
#[cfg(test)]
pub(crate) use recovery::recovery_listeners;

/// A Gemini page: the main page (user chats) and up to three extra pages (a second chat or
/// subagents). Page `i` uses custom-app entry `i`: its tool calls are admitted only for
/// the turn running on this page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page(u8);

/// One identity per possible entry. Admission limits are independent of this ceiling.
pub const PAGES: usize = crate::server::MAX_ENTRIES;
const LABELS: [&str; PAGES] = [
    "gemini", "gemini2", "gemini3", "gemini4", "gemini5", "gemini6", "gemini7", "gemini8",
    "gemini9", "gemini10", "gemini11", "gemini12", "gemini13", "gemini14", "gemini15", "gemini16",
];

impl Page {
    pub const MAIN: Page = Page(0);
    /// The first extra page (the dev bridge's experiment page).
    #[cfg(any(debug_assertions, test))]
    #[cfg(test)]
    pub const EXTRA: Page = Page(1);
    pub fn from_entry(i: usize) -> Page {
        assert!(i < PAGES, "no page for entry {i}");
        Page(i as u8)
    }
    pub fn entry(self) -> usize {
        self.0 as usize
    }
    /// Index into per-page state.
    pub fn i(self) -> usize {
        self.0 as usize
    }
    pub fn is_main(self) -> bool {
        self.0 == 0
    }
    pub fn label(self) -> &'static str {
        LABELS[self.i()]
    }
    pub fn from_label(label: &str) -> Option<Page> {
        LABELS.iter().position(|l| *l == label).map(Page::from_entry)
    }
    pub fn all() -> impl Iterator<Item = Page> {
        (0..PAGES).map(Page::from_entry)
    }
}

struct WindowState {
    /// Showing a window and idling it take turns. Take the engine guard first when both are needed.
    lock: tokio::sync::Mutex<()>,
    shown: AtomicBool,
    dropped: AtomicBool,
    process: recovery::Process,
}

static WINDOWS: [WindowState; PAGES] = [const { WindowState {
    lock: tokio::sync::Mutex::const_new(()),
    shown: AtomicBool::new(false),
    dropped: AtomicBool::new(false),
    process: recovery::Process::new(),
} }; PAGES];

impl Page {
    pub(crate) fn failed(self) -> bool { self.window_state().process.failed() }
    pub(crate) fn unavailable(self) -> bool { self.window_state().process.unavailable() }
    fn window_state(self) -> &'static WindowState { &WINDOWS[self.i()] }
}
/// Arguments for the one browser that runs the app's window and the engine. Both must use the
/// same ones, so they are fixed for the whole run. Measured 2026-12-01:
/// - no GPU unless the user turns on hardware acceleration: its process took 300-420 MB with the
///   engine and about 130 MB (commit) for the app's window alone. In software the app's window
///   still draws at 60 frames a second; a long fast scroll costs about 2.5 times the CPU.
/// - no back/forward cache: a full navigation (a chat missing from the sidebar) would keep the
///   whole previous page in memory.
/// - HTTP cache capped (`CACHE_CAP`). Chromium sizes the code cache by its own rule, so
///   `trim_code_cache` keeps that one in bounds.
/// - Chromium's low-end device mode (measured 2026-12-03): the
///   app's peak during a long answer fell from 717-825 MB to 389-437 MB at the same speed, for
///   2 to 9 more CPU seconds per turn; the app's window is pixel-identical with and without it.
///
/// - use WebView2's default renderer allocation. Forcing one process per site kept closed
///   setup pages in the long-lived hollow renderer.
/// - keep the 1 GB JavaScript heap ceiling. Low-end mode alone capped the heap at 259 MB
///   in the original multi-page engine. The higher limit does not reserve memory.
///
/// Setting arguments replaces wry's default `--disable-features` list, so it is repeated.
pub fn browser_args() -> &'static str {
    static ARGS: OnceLock<String> = OnceLock::new();
    ARGS.get_or_init(|| {
        let gpu = crate::api::settings().hardware_acceleration;
        format!("--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,BackForwardCache --disk-cache-size={CACHE_CAP} --enable-low-end-device-mode --js-flags=--max-old-space-size=1024{}",
            if gpu { "" } else { " --disable-gpu" })
    })
}

/// Whether this run draws with the graphics card.
pub fn gpu_on() -> bool {
    !browser_args().contains("--disable-gpu")
}
/// Gemini needs about 17 MB of HTTP cache and 5 MB of code cache per version (measured 2026-12-01);
/// old versions piled up to 394 MB and 290 MB. 64 MB keeps a few versions.
const CACHE_CAP: u64 = 64 << 20;

// Must be async: creating a window from a sync command deadlocks WebView2 on Windows (blank page).
#[tauri::command]
pub async fn gemini_open(app: AppHandle, visible: bool) -> Result<(), String> {
    let _account = crate::accounts::WINDOW_CHANGE.try_lock().map_err(|_| "The Google account is changing.")?;
    open(&app, visible).await
}

/// Create the engine window (hidden unless `visible`), or show/hide the existing one. The only
/// way the engine window is shown or hidden (its close button comes here too).
pub async fn open(app: &AppHandle, visible: bool) -> Result<(), String> {
    open_on(app, Page::MAIN, visible, true).await
}

/// Open a hidden page for work under its engine guard.
/// Create `page` unless it exists. True when it was created (its document is still loading).
pub async fn open_page(app: &AppHandle, page: Page) -> Result<bool, String> {
    if app.get_webview_window(page.label()).is_some() { return Ok(false); }
    open_on(app, page, false, true).await.map(|()| true)
}

pub async fn open_on(app: &AppHandle, page: Page, visible: bool, create: bool) -> Result<(), String> {
    let state = page.window_state();
    let lock = state.lock.lock().await;
    if let Some(w) = app.get_webview_window(page.label()) {
        if page.failed() { return Err(PAGE_FAILED.into()); }
        // A sleeping page would show frozen or blank.
        if visible { set_page_state_on(app, page, PageState::Active).await?; }
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            // A cancelled connect attempt must not release the lock before its queued operation.
            let _lock = lock;
            if tx.is_closed() { return; }
            // Off the window thread, show/hide only enqueue the operation.
            if visible { apply_main_theme(&w); }
            let result = (if visible { w.show() } else { w.hide() }).and_then(|_| w.is_visible());
            let _ = tx.send(result.inspect(|&shown| {
                state.shown.store(shown, Ordering::SeqCst);
                if shown { let _ = w.set_focus(); }
                visibility_changed(w.app_handle(), page, shown);
            }));
        }).map_err(|e| e.to_string())?;
        let shown = rx.await.map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
        if shown != visible { return Err("Gemini's window did not change visibility".into()); }
    } else if create {
        let url: tauri::Url = crate::connect::CHAT_URL.parse().map_err(|e| format!("{e}"))?;
        let profile = crate::accounts::profile(app);
        let initial = "about:blank".parse().expect("blank URL");
        let builder = WebviewWindowBuilder::new(app, page.label(), WebviewUrl::External(initial))
            .title("Progravity — Gemini sign-in")
            .inner_size(1000.0, 800.0)
            .visible(false)
            .additional_browser_args(browser_args())
            .data_directory(crate::store::data_dir()?);
        let builder = match profile { Some(id) => builder.profile_identifier(id), None => builder };
        let w = builder.build().map_err(|e| e.to_string())?;
        let registered = match recovery::watch_page(&w, page) {
            Ok(result) => tokio::time::timeout(Duration::from_secs(5), result).await.ok()
                .and_then(Result::ok).is_some_and(|result| result.is_ok()),
            Err(_) => false,
        };
        if !registered {
            let _ = destroy_page(app, page).await;
            return Err("Could not watch Gemini’s page process.".into());
        }
        if let Some(id) = profile {
            // Older runtimes can accept the builder but silently open the default profile.
            if let Err(error) = verify_profile(&w, id).await {
                let _ = destroy_page(app, page).await;
                return Err(error);
            }
        }
        if page.failed() { return Err(PAGE_FAILED.into()); }
        if let Err(error) = w.navigate(url) {
            let _ = destroy_page(app, page).await;
            return Err(error.to_string());
        }
        state.dropped.store(false, Ordering::SeqCst);
        #[cfg(windows)]
        w.with_webview(move |wv| drop_images(wv, state)).map_err(|e| e.to_string())?;
        apply_main_theme(&w);
        if visible {
            if let Err(error) = w.show() {
                let _ = destroy_page(app, page).await;
                return Err(error.to_string());
            }
            let _ = w.set_focus();
        }
        state.shown.store(visible, Ordering::SeqCst);
        visibility_changed(app, page, visible);
    }
    Ok(())
}

fn apply_main_theme(window: &tauri::WebviewWindow) {
    if let Some(theme) = window.app_handle().get_webview_window("main").and_then(|main| main.theme().ok()) {
        set_caption(window, theme);
    }
}

pub fn update_captions(app: &AppHandle, theme: tauri::Theme) {
    for page in Page::all() {
        if let Some(window) = app.get_webview_window(page.label()) {
            set_caption(&window, theme);
        }
    }
}

#[cfg(windows)]
fn set_caption(window: &tauri::WebviewWindow, theme: tauri::Theme) {
    use windows::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR,
        DWMWA_USE_IMMERSIVE_DARK_MODE,
    };
    let Ok(hwnd) = window.hwnd() else { return };
    let dark = theme == tauri::Theme::Dark;
    // COLORREF is BGR. These are the main UI's --frame, --text and --line-2 tokens.
    let (frame, text, border): (u32, u32, u32) = if dark {
        (0x120f0f, 0xf1ecec, 0x413939)
    } else {
        (0xf2eeec, 0x1d1818, 0xd9d2d0)
    };
    for (attribute, value) in [
        (DWMWA_USE_IMMERSIVE_DARK_MODE, u32::from(dark)),
        (DWMWA_CAPTION_COLOR, frame),
        (DWMWA_TEXT_COLOR, text),
        (DWMWA_BORDER_COLOR, border),
    ] {
        // Unsupported DWM attributes (for example on Windows 10) must not block sign-in.
        let _ = unsafe { DwmSetWindowAttribute(hwnd, attribute, (&raw const value).cast(), size_of_val(&value) as u32) };
    }
}

#[cfg(not(windows))]
fn set_caption(_: &tauri::WebviewWindow, _: tauri::Theme) {}

#[cfg(not(windows))]
pub(super) async fn verify_profile(_w: &tauri::WebviewWindow, _id: [u8; 16]) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
pub(super) async fn verify_profile(w: &tauri::WebviewWindow, id: [u8; 16]) -> Result<(), String> {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_13;
    use windows::core::{Interface, PWSTR};
    let (tx, rx) = tokio::sync::oneshot::channel();
    let expected = crate::accounts::profile_id(id);
    w.with_webview(move |view| {
        let result = (|| unsafe {
            let profile = view.controller().CoreWebView2()?.cast::<ICoreWebView2_13>()?.Profile()?;
            let mut name = PWSTR::null();
            profile.ProfileName(&mut name)?;
            Ok::<_, windows::core::Error>(webview2_com::take_pwstr(name).eq_ignore_ascii_case(&expected))
        })();
        let _ = tx.send(matches!(result, Ok(true)));
    }).map_err(|e| e.to_string())?;
    if matches!(tokio::time::timeout(Duration::from_secs(10), rx).await, Ok(Ok(true))) {
        Ok(())
    } else {
        Err("Progravity could not open the page of this Google account. Restart Progravity.".into())
    }
}

fn visibility_changed(app: &AppHandle, page: Page, visible: bool) {
    if visible { crate::chat::cancel_sleep_on(page) } else { crate::chat::schedule_sleep_on(app, page) }
}

/// Empty the browser's code cache when it outgrew `CACHE_CAP`. Call before the first window is
/// created, so no browser process has the folder open; Chromium rebuilds it as pages load.
pub fn trim_code_cache(data: &std::path::Path, profile: Option<[u8; 16]>) {
    fn exceeds(p: &std::path::Path, cap: u64, acc: &mut u64) -> bool {
        for e in std::fs::read_dir(p).into_iter().flatten().flatten() {
            match e.metadata() {
                Ok(m) if m.is_dir() && crate::tools::check_link(&e.path(), &m).is_ok() => {
                    if exceeds(&e.path(), cap, acc) { return true; }
                }
                Ok(m) => {
                    *acc = acc.saturating_add(m.len());
                    if *acc > cap { return true; }
                }
                Err(_) => {}
            }
        }
        false
    }
    let Ok(root) = data.canonicalize() else { return };
    let profile = profile.map_or_else(|| "Default".to_string(), |id| format!("WV2Profile_{}", crate::accounts::profile_id(id)));
    let relative = std::path::Path::new("EBWebView").join(profile).join("Code Cache");
    let Ok(Some(dir)) = crate::tools::resolve_existing(&root, &relative) else { return };
    let mut used = 0u64;
    if exceeds(&dir, CACHE_CAP, &mut used) {
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => crate::log::add(format!("engine: emptied the code cache (>{} MB)", used >> 20)),
            Err(e) => crate::log::add(format!("engine: code cache: {e}")),
        }
    }
}

#[test]
fn browser_cache_trim_stays_inside_the_profile() {
    use std::fs;
    let fixture = crate::agent_files::tests::Fixture::new();
    let data = fixture.0.join("data");
    let outside = fixture.0.join("outside");
    fs::create_dir_all(data.join("EBWebView")).unwrap();
    fs::create_dir_all(outside.join("Code Cache")).unwrap();
    let file = outside.join("Code Cache/save");
    fs::File::create(&file).unwrap().set_len(CACHE_CAP + 1).unwrap();
    let default = data.join("EBWebView/Default");
    #[cfg(windows)]
    assert!(crate::shell::capture_process(std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
        .arg(&default).arg(&outside)).unwrap().status.success());
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &default).unwrap();
    trim_code_cache(&data, None);
    assert!(file.is_file());
    #[cfg(windows)] fs::remove_dir(default).unwrap();
    #[cfg(unix)] fs::remove_file(default).unwrap();
}

#[derive(Debug, PartialEq, Eq)]
enum IdleAction { Suspend, Close }

fn idle_action(page: Page, current: u64, deadline: u64, shown: bool) -> Option<IdleAction> {
    if current != deadline || shown { return None; }
    Some(if page.is_main() { IdleAction::Suspend } else { IdleAction::Close })
}

/// The caller holds the page's window lock through the destruction event.
async fn destroy_page(app: &AppHandle, page: Page) -> Result<bool, String> {
    let Some(w) = app.get_webview_window(page.label()) else { return Ok(false); };
    page.window_state().process.retire();
    destroy_window(&w).await?;
    Ok(true)
}

pub(crate) async fn destroy_window(w: &tauri::WebviewWindow) -> Result<(), String> {
    // Destroy queues a window operation. Keep both locks until Tauri removes the label.
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = std::sync::Mutex::new(Some(tx));
    w.on_window_event(move |event| {
        if matches!(event, tauri::WindowEvent::Destroyed) {
            let Some(tx) = tx.lock().unwrap().take() else { return; };
            let _ = tx.send(());
        }
    });
    w.destroy().map_err(|e| e.to_string())?;
    // Bounded: a lost event must not hold this page's locks for good.
    tokio::time::timeout(Duration::from_secs(10), rx).await
        .map_err(|_| "the window did not close within 10 seconds".to_string())?.map_err(|e| e.to_string())?;
    Ok(())
}

/// The caller holds every engine guard while changing accounts.
/// Close all real Gemini pages (`Page::MAIN..EXTRA`) while leaving the hollow host intact.
pub async fn close_real_pages(app: &AppHandle) -> Result<(), String> {
    for page in Page::all() {
        let state = page.window_state();
        let _window = state.lock.lock().await;
        crate::chat::cancel_sleep_on(page);
        destroy_page(app, page).await?;
        state.shown.store(false, Ordering::SeqCst);
        state.dropped.store(false, Ordering::SeqCst);
    }
    Ok(())
}

pub async fn close_pages(app: &AppHandle) -> Result<(), String> {
    close_real_pages(app).await?;
    let _ = hollow::close(app).await;
    Ok(())
}

/// Close a failed look's document while the caller still holds its engine guard.
/// Put an idle page to sleep (the main page) or close it (an extra page), unless the user is
/// looking at it; false when it stays. The engine guard must be held.
/// Gemini's page keeps 10-25 MB of script memory per turn, even after garbage collection
/// (measured 2026-12-01: 62 MB fresh, 106 MB after 3 turns; it reached 1 GB in long sessions),
/// so above `reload_above_mb` the main page is reloaded first. Chats live on Google's side, so a
/// reload loses nothing. A visibility change can proceed while the engine waits for the composer.
pub async fn sleep_on(app: &AppHandle, page: Page, reload_above_mb: u64, idle: &mut tokio::sync::watch::Receiver<u64>, deadline: u64) -> Result<bool, String> {
    let state = page.window_state();
    if page.failed() { return Ok(false); }
    if !page.is_main() {
        let _lock = state.lock.lock().await;
        if idle_action(page, *idle.borrow(), deadline, shown_on(page)) != Some(IdleAction::Close) { return Ok(false); }
        return destroy_page(app, page).await;
    }

    let eligible = |current| idle_action(page, current, deadline, shown()) == Some(IdleAction::Suspend)
        && app.get_webview_window(page.label()).is_some();
    if !eligible(*idle.borrow()) { return Ok(false); }
    let heap = tokio::select! {
        _ = idle.wait_for(|current| *current != deadline) => return Ok(false),
        result = tokio::time::timeout(Duration::from_secs(3), heap_mb(app)) => result,
    };
    let mut lock = state.lock.lock().await;
    if !eligible(*idle.borrow()) { return Ok(false); }
    match heap {
        Ok(Ok(mb)) if mb > reload_above_mb => {
            crate::log::add(format!("engine: reloading Gemini ({mb} MB of script memory)"));
            match tokio::time::timeout(Duration::from_secs(2), cdp_once(app, page.label(), "Page.reload".into(), "{}".into())).await {
                Ok(Err(e)) => crate::log::add(format!("engine: reload: {e}")),
                result => {
                    if result.is_err() { crate::log::add("engine: reload did not answer in time".into()); }
                    drop(lock);
                    tokio::select! {
                        _ = idle.wait_for(|current| *current != deadline) => return Ok(false),
                        result = wait_for_composer(app, page) => if let Err(e) = result { crate::log::add(format!("engine: reload: {e}")); },
                    }
                    lock = state.lock.lock().await;
                    if !eligible(*idle.borrow()) { return Ok(false); }
                }
            }
        }
        Ok(Ok(_)) => {}
        Ok(Err(e)) => crate::log::add(format!("engine: heap: {e}")),
        Err(_) => crate::log::add("engine: heap check did not answer in time".into()),
    }
    let result = set_page_state(app, PageState::Suspended).await;
    drop(lock);
    result.map(|_| true)
}

#[test]
fn idle_closes_only_the_hidden_extra_page_at_its_current_deadline() {
    assert_eq!(idle_action(Page::MAIN, 2, 2, false), Some(IdleAction::Suspend));
    for page in Page::all().skip(1) { assert_eq!(idle_action(page, 2, 2, false), Some(IdleAction::Close)); }
    for page in Page::all() {
        assert_eq!(idle_action(page, 2, 1, false), None);
        assert_eq!(idle_action(page, 2, 2, true), None);
    }
}

#[cfg(windows)]
const RESTART_BROWSER: &str = "PROGRAVITY_WAIT_FOR_BROWSER";

// An error window has a separate profile and must not replace the previous browser's identity.
#[cfg(windows)]
static BLOCKED_RESTART: std::sync::OnceLock<std::ffi::OsString> = std::sync::OnceLock::new();

#[cfg(windows)]
pub fn remember_blocked_restart(marker: std::ffi::OsString) {
    if parse_restart_marker(&marker).is_ok() {
        let _ = BLOCKED_RESTART.set(marker);
    }
}

/// Tell the new instance exactly which browser owns the profile. A PID alone can be reused.
#[cfg(windows)]
pub async fn prepare_restart(app: &AppHandle) -> Result<(), String> {
    if let Some(marker) = BLOCKED_RESTART.get() {
        std::env::set_var(RESTART_BROWSER, marker);
        return Ok(());
    }
    std::env::set_var(RESTART_BROWSER, browser_restart_identity(app).await?);
    Ok(())
}

#[cfg(windows)]
pub async fn browser_restart_identity(app: &AppHandle) -> Result<String, String> {
    let w = app.get_webview_window("main").ok_or("The main window is missing")?;
    let (tx, rx) = tokio::sync::oneshot::channel();
    w.with_webview(move |wv| {
        let result = unsafe {
            let mut pid = 0;
            wv.controller().CoreWebView2().and_then(|core| core.BrowserProcessId(&mut pid))
                .and_then(|_| browser_process(pid))
                .and_then(|process| process_created(&process).map(|created| (pid, created)))
        };
        let _ = tx.send(result);
    }).map_err(|e| e.to_string())?;
    let (pid, created) = tokio::time::timeout(Duration::from_secs(5), rx).await
        .map_err(|_| "WebView2 did not answer in time")?
        .map_err(|e| e.to_string())?.map_err(|e| e.to_string())?;
    Ok(format!("{pid}:{created}"))
}

#[cfg(windows)]
fn browser_process(pid: u32) -> windows::core::Result<std::os::windows::io::OwnedHandle> {
    use std::os::windows::io::FromRawHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE};
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, false, pid)? };
    Ok(unsafe { std::os::windows::io::OwnedHandle::from_raw_handle(handle.0) })
}

#[cfg(windows)]
fn process_created(process: &std::os::windows::io::OwnedHandle) -> windows::core::Result<u64> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::{FILETIME, HANDLE}, System::Threading::GetProcessTimes};
    let [mut created, mut exit, mut kernel, mut user] = [FILETIME::default(); 4];
    unsafe { GetProcessTimes(HANDLE(process.as_raw_handle()), &mut created, &mut exit, &mut kernel, &mut user)?; }
    Ok(u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime))
}

/// Consume the marker before any subprocess can inherit it.
#[cfg(windows)]
pub fn restart_marker() -> Option<std::ffi::OsString> {
    if let Some(value) = std::env::var_os(RESTART_BROWSER) {
        std::env::remove_var(RESTART_BROWSER);
        return Some(value);
    }
    std::env::args_os().skip(1).find_map(|arg| {
        arg.to_str()?.strip_prefix(crate::update::BROWSER_ARG).map(std::ffi::OsString::from)
    })
}

#[cfg(windows)]
fn parse_restart_marker(value: &std::ffi::OsStr) -> Result<(u32, u64), String> {
    value.to_str().and_then(|v| v.split_once(':'))
        .and_then(|(pid, created)| Some((pid.parse().ok()?, created.parse().ok()?)))
        .filter(|&(pid, created)| pid != 0 && created != 0)
        .ok_or_else(|| "Invalid browser identity passed from the previous instance.".into())
}

/// The new instance cannot use the profile while the previous browser still owns it.
#[cfg(windows)]
pub fn wait_for_previous_browser(marker: &std::ffi::OsStr) -> Result<(), String> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::{Foundation::{ERROR_INVALID_PARAMETER, HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT}, System::Threading::WaitForSingleObject};
    let (pid, created) = parse_restart_marker(marker)?;
    let process = match browser_process(pid) {
        Ok(process) => process,
        // A nonzero PID that no longer identifies a process.
        Err(e) if e.code() == windows::core::HRESULT::from_win32(ERROR_INVALID_PARAMETER.0) => return Ok(()),
        Err(e) => return Err(format!("Could not open the previous browser process: {e}")),
    };
    if process_created(&process).map_err(|e| format!("Could not identify the previous browser process: {e}"))? != created {
        return Ok(());
    }
    match unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), 15_000) } {
        WAIT_OBJECT_0 => Ok(()),
        WAIT_TIMEOUT => Err("The previous WebView2 browser was still running after 15 seconds.".into()),
        _ => Err(format!("Could not wait for the previous browser: {}", windows::core::Error::from_thread())),
    }
}

#[cfg(all(test, windows))]
#[test]
fn restart_requires_a_browser_identity_and_ignores_a_reused_pid() {
    use std::ffi::OsStr;
    assert!(wait_for_previous_browser(OsStr::new("1234")).is_err());
    let pid = std::process::id();
    let created = process_created(&browser_process(pid).unwrap()).unwrap();
    // A process with this PID is still alive, but it is not the one named by the marker.
    let marker = format!("{pid}:{}", created + 1);
    assert!(wait_for_previous_browser(OsStr::new(&marker)).is_ok());
}

/// Reload the page if images were dropped while it was off screen. Only for a caller that holds
/// the engine lock and has just shown the window (sign-in, robot check): a reload in the middle
/// of a turn would lose the reply's place.
pub async fn restore_images(app: &AppHandle) -> Result<(), String> {
    restore_images_on(app, Page::MAIN).await
}

pub async fn restore_images_on(app: &AppHandle, page: Page) -> Result<(), String> {
    let dropped = &page.window_state().dropped;
    if dropped.swap(false, Ordering::SeqCst) {
        // Sign-in does not have a composer. Its existing poll handles the new page.
        if let Err(e) = cdp_on(app, page, "Page.reload".into(), serde_json::json!({})).await {
            dropped.store(true, Ordering::SeqCst);
            return Err(e);
        }
    }
    Ok(())
}

/// Script memory the page still holds after a garbage collection, in MB.
pub async fn heap_mb(app: &AppHandle) -> Result<u64, String> {
    heap_mb_on(app, Page::MAIN).await
}

pub async fn heap_mb_on(app: &AppHandle, page: Page) -> Result<u64, String> {
    cdp_on(app, page, "HeapProfiler.collectGarbage".into(), serde_json::json!({})).await?;
    let v = cdp_on(app, page, "Runtime.getHeapUsage".into(), serde_json::json!({})).await?;
    v["usedSize"].as_f64().map(|b| b as u64 >> 20).ok_or_else(|| format!("no heap size in {v}"))
}

async fn wait_for_composer(app: &AppHandle, page: Page) -> Result<(), String> {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            tokio::time::sleep(Duration::from_millis(500)).await;
            // Errors are expected while the old page goes away.
            let ready = eval_on(app, page, "document.readyState === 'complete' && !!document.querySelector('rich-textarea')".into(), None).await;
            if ready.is_ok_and(|v| v == serde_json::Value::Bool(true)) { break; }
        }
    }).await.map_err(|_| "Gemini did not load within 30 seconds".into())
}

/// Drop image downloads while nobody looks at the engine: replies are read as text, and decoded
/// images held about 40 MB (measured 2026-12-01). On screen, images load as usual.
#[cfg(windows)]
fn drop_images(wv: tauri::webview::PlatformWebview, state: &'static WindowState) {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE},
        WebResourceRequestedEventHandler,
    };
    use windows::core::w;
    let env = wv.environment();
    let run = || -> windows::core::Result<()> {
        unsafe {
            let core = wv.controller().CoreWebView2()?;
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE)?;
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut kind)?;
                if kind != COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE || state.shown.load(Ordering::SeqCst) { return Ok(()); }
                state.dropped.store(true, Ordering::SeqCst);
                args.SetResponse(&env.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?)
            }));
            core.add_WebResourceRequested(&handler, &mut 0)
        }
    };
    if let Err(e) = run() { crate::log::add(format!("engine: image filter: {e}")); }
}

#[tauri::command]
pub async fn gemini_set_visible(app: AppHandle, visible: bool) -> Result<(), String> {
    let _account = crate::accounts::WINDOW_CHANGE.try_lock().map_err(|_| "The Google account is changing.")?;
    app.get_webview_window(Page::MAIN.label()).ok_or("Gemini is not open")?;
    open(&app, visible).await
}

/// Whether the user is looking at the engine window (sign-in, robot check).
pub fn shown() -> bool {
    shown_on(Page::MAIN)
}

pub fn shown_on(page: Page) -> bool {
    page.window_state().shown.load(Ordering::SeqCst)
}

/// "Gemini is not open" is not an error for page states: there is no page yet.
pub trait FilterOpen { fn filter_open(self) -> Self; }
impl FilterOpen for Result<(), String> {
    fn filter_open(self) -> Self { match self { Err(e) if e == NOT_OPEN => Ok(()), r => r } }
}
const NOT_OPEN: &str = "Gemini is not open";
/// A page step that ran for two minutes without an answer: whether it did its work is unknown.
pub(crate) const NO_ANSWER: &str = "Gemini did not answer in time. Try again.";

/// Raw DevTools protocol call on a Gemini page (e.g. Input.dispatchMouseEvent, Page.captureScreenshot).
/// Retries for a few seconds while a just-created WebView2 is still starting.
pub async fn cdp_on(app: &AppHandle, page: Page, method: String, params: serde_json::Value) -> Result<serde_json::Value, String> {
    cdp_in(app, page.label(), method, params).await
}

/// `cdp` on any of the app's windows (the dev bridge also uses it on "main").
pub async fn cdp_in(app: &AppHandle, label: &str, method: String, params: serde_json::Value) -> Result<serde_json::Value, String> {
    cdp_request(app, label, method, params, true).await
}

/// Non-retrying `cdp` for non-idempotent mutations (`start_turn`, `create_notebook`, `upload_part`)
/// where replaying after E_INVALIDARG could duplicate a remote side effect.
pub async fn cdp_in_no_retry(app: &AppHandle, label: &str, method: String, params: serde_json::Value) -> Result<serde_json::Value, String> {
    cdp_request(app, label, method, params, false).await
}

async fn cdp_request(app: &AppHandle, label: &str, method: String, params: serde_json::Value, retry: bool) -> Result<serde_json::Value, String> {
    let params = params.to_string();
    let page = Page::from_label(label);
    let request = async {
        let mut tries = 0;
        let raw = loop {
            let r = tokio::time::timeout(Duration::from_secs(120), cdp_once(app, label, method.clone(), params.clone()))
                .await.map_err(|_| NO_ANSWER.to_string())?;
            match r {
                // WebView2 answers E_INVALIDARG while the page is being replaced (a step that sets
                // `location.href` reloads Gemini's page), so the whole call, and with it the step,
                // runs again on the new page.
                Err(e) if retry && e.contains("0x80070057") && tries < 40 => { tries += 1; tokio::time::sleep(Duration::from_millis(250)).await; }
                r => break r?,
            }
    };
    serde_json::from_str(&raw).map_err(|e| e.to_string())
    };
    if let Some(page) = page {
        tokio::select! {
            biased;
            _ = recovery::unavailable(page) => Err(PAGE_FAILED.into()),
            result = request => result,
        }
    } else {
        request.await
    }
}

async fn cdp_once(app: &AppHandle, label: &str, method: String, params: String) -> Result<String, String> {
    let w = app.get_webview_window(label).ok_or("That window is not open")?;
    let page = Page::from_label(label);
    let (tx, rx) = tokio::sync::oneshot::channel();
    w.with_webview(move |wv| {
        // A cancelled idle reload must not dispatch after Show Gemini takes the page lock.
        if !tx.is_closed() && page.is_none_or(|page| !page.failed()) { cdp_call(wv, method, params, tx); }
    }).map_err(|e| e.to_string())?;
    rx.await.map_err(|e| e.to_string())?
}

/// Real (trusted) mouse click at page coordinates.
#[cfg(debug_assertions)]
pub async fn click_at(app: &AppHandle, x: f64, y: f64) -> Result<(), String> {
    click_at_on(app, Page::MAIN, x, y).await
}

pub async fn click_at_on(app: &AppHandle, page: Page, x: f64, y: f64) -> Result<(), String> {
    for kind in ["mousePressed", "mouseReleased"] {
        cdp_on(app, page, "Input.dispatchMouseEvent".into(),
            serde_json::json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 1 })).await?;
    }
    Ok(())
}

/// Evaluate a JS expression in the Gemini page (promises are awaited) and return its JSON value.
/// `context` targets an isolated world from `frame_context`. Not exposed to the UI.
#[cfg(debug_assertions)]
pub async fn eval(app: &AppHandle, expression: String, context: Option<i64>) -> Result<serde_json::Value, String> {
    eval_on(app, Page::MAIN, expression, context).await
}

pub async fn eval_on(app: &AppHandle, page: Page, expression: String, context: Option<i64>) -> Result<serde_json::Value, String> {
    eval_script(app, page, expression, context, true).await
}

// Replaying Send across a navigation could click twice after a lost acknowledgement.
pub async fn eval_script(app: &AppHandle, page: Page, expression: String, context: Option<i64>, retry: bool) -> Result<serde_json::Value, String> {
    let mut params = serde_json::json!({
        "expression": expression, "awaitPromise": true, "returnByValue": true, "userGesture": true,
    });
    if let Some(id) = context { params["contextId"] = id.into(); }
    let v = cdp_request(app, page.label(), "Runtime.evaluate".into(), params, retry).await?;
    if let Some(ex) = v.get("exceptionDetails") {
        // "Error: <message>\n    at <anonymous>:144:23": the user sees only the message.
        let text = ex.pointer("/exception/description").or(ex.get("text")).and_then(|d| d.as_str()).unwrap_or("script error");
        let line = text.lines().next().unwrap_or(text);
        return Err(line.strip_prefix("Error: ").unwrap_or(line).to_string());
    }
    Ok(v.pointer("/result/value").cloned().unwrap_or(serde_json::Value::Null))
}

/// Script context inside the first child frame whose URL contains `url_part` (works for Google's
/// cross-origin frames, which page scripts cannot reach).
pub async fn frame_context_on(app: &AppHandle, page: Page, url_part: &str) -> Result<i64, String> {
    fn find(n: &serde_json::Value, p: &str) -> Option<String> {
        if n.pointer("/frame/url").and_then(|u| u.as_str()).is_some_and(|u| u.contains(p)) {
            return n.pointer("/frame/id").and_then(|i| i.as_str()).map(String::from);
        }
        n.get("childFrames")?.as_array()?.iter().find_map(|c| find(c, p))
    }
    // The <iframe> element appears before its page commits, so wait for the frame's URL.
    let mut id = None;
    for _ in 0..40 {
        let tree = cdp_on(app, page, "Page.getFrameTree".into(), serde_json::json!({})).await?;
        id = find(&tree["frameTree"], url_part);
        if id.is_some() { break; }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let id = id.ok_or("frame not found")?;
    let w = cdp_on(app, page, "Page.createIsolatedWorld".into(), serde_json::json!({ "frameId": id, "worldName": "progravity" })).await?;
    w["executionContextId"].as_i64().ok_or_else(|| "no frame context".into())
}

#[cfg(not(windows))]
fn cdp_call(_wv: tauri::webview::PlatformWebview, _method: String, _params: String,
            tx: tokio::sync::oneshot::Sender<Result<String, String>>) {
    let _ = tx.send(Err("Direct WebView2 CDP is Windows-only; use the Linux Chromium hollow-origin runner".into()));
}

#[cfg(windows)]
fn cdp_call(wv: tauri::webview::PlatformWebview, method: String, params: String,
            tx: tokio::sync::oneshot::Sender<Result<String, String>>) {
    use webview2_com::CallDevToolsProtocolMethodCompletedHandler;
    use windows::core::HSTRING;
    let core = match unsafe { wv.controller().CoreWebView2() } {
        Ok(core) => core,
        Err(e) => { let _ = tx.send(Err(e.to_string())); return; }
    };
    // WebView2 may answer synchronously or through the completion handler.
    let tx = std::sync::Arc::new(std::sync::Mutex::new(Some(tx)));
    let done = tx.clone();
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |res, json| {
        if let Some(tx) = done.lock().unwrap().take() { let _ = tx.send(res.map(|_| json).map_err(|e| e.to_string())); }
        Ok(())
    }));
    if let Err(e) = unsafe { core.CallDevToolsProtocolMethod(&HSTRING::from(method.as_str()), &HSTRING::from(params.as_str()), &handler) } {
        if let Some(tx) = tx.lock().unwrap().take() { let _ = tx.send(Err(e.to_string())); }
    }
}

/// What Chromium is told about the engine page itself. Hiding the window leaves the page
/// "visible" (`document.visibilityState`), so it keeps rendering and animating (2026-12-01).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PageState {
    /// Visible to Chromium and running: needed while the engine works (replies render then).
    Active,
    /// Invisible: no rendering, timers throttled.
    #[cfg(debug_assertions)]
    Hidden,
    /// Invisible with WebView2's low memory target (scripts keep running).
    #[cfg(debug_assertions)]
    Low,
    /// Invisible and suspended: scripts and timers stop until `Active`.
    Suspended,
}

pub async fn wake(app: &AppHandle) -> Result<(), String> {
    wake_on(app, Page::MAIN).await
}

pub async fn wake_on(app: &AppHandle, page: Page) -> Result<(), String> {
    let _lock = page.window_state().lock.lock().await;
    set_page_state_on(app, page, PageState::Active).await
}

/// Set the engine page's state. Microsoft advises using either suspend or the memory target,
/// not both; `Active` undoes whichever was used.
pub async fn set_page_state(app: &AppHandle, state: PageState) -> Result<(), String> {
    set_page_state_on(app, Page::MAIN, state).await
}

pub async fn set_page_state_on(app: &AppHandle, page: Page, state: PageState) -> Result<(), String> {
    let w = app.get_webview_window(page.label()).ok_or(NOT_OPEN)?;
    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
    #[cfg(windows)]
    w.with_webview(move |wv| page_state(wv, state, tx)).map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    { let _ = (w, tx); return Ok(()); }
    tauri::async_runtime::spawn_blocking(move || rx.recv_timeout(Duration::from_secs(30)))
        .await.map_err(|e| e.to_string())?.map_err(|_| "WebView2 did not answer in time".to_string())?
}

#[cfg(windows)]
fn page_state(wv: tauri::webview::PlatformWebview, state: PageState, tx: std::sync::mpsc::Sender<Result<(), String>>) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, ICoreWebView2_3, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    #[cfg(debug_assertions)]
    use webview2_com::Microsoft::Web::WebView2::Win32::COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW;
    use webview2_com::TrySuspendCompletedHandler;
    use windows::core::Interface;
    let fail = tx.clone();
    let run = || -> windows::core::Result<bool> {
        let controller = wv.controller();
        let core = unsafe { controller.CoreWebView2()? };
        let suspendable: ICoreWebView2_3 = core.cast()?;
        // The memory target needs a newer WebView2 runtime than suspending does.
        let target = || core.cast::<ICoreWebView2_19>();
        unsafe {
            match state {
                PageState::Active => {
                    suspendable.Resume()?;
                    if let Ok(t) = target() { t.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL)?; }
                    controller.SetIsVisible(true)?;
                }
                #[cfg(debug_assertions)]
                PageState::Hidden => controller.SetIsVisible(false)?,
                #[cfg(debug_assertions)]
                PageState::Low => {
                    controller.SetIsVisible(false)?;
                    target()?.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW)?;
                }
                PageState::Suspended => {
                    // TrySuspend needs IsVisible false; its answer comes through the handler.
                    controller.SetIsVisible(false)?;
                    let done = tx.clone();
                    let handler = TrySuspendCompletedHandler::create(Box::new(move |res, ok| {
                        let _ = done.send(res.map_err(|e| e.to_string()).and_then(|_| {
                            if ok { Ok(()) } else { Err("WebView2 declined to suspend the page".into()) }
                        }));
                        Ok(())
                    }));
                    suspendable.TrySuspend(&handler)?;
                    return Ok(false); // answered by the handler
                }
            }
        }
        Ok(true)
    };
    match run() {
        Ok(true) => { let _ = tx.send(Ok(())); }
        Ok(false) => {}
        Err(e) => { let _ = fail.send(Err(e.to_string())); }
    }
}

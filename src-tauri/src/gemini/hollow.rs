//! Zero-Angular hollow-origin WebView2 host (`https://gemini.google.com/app`).
//!
//! Loads a single hidden `gemini.google.com/app` document while stripping all 79 Gemini Angular/Wiz
//! JS bundles (20+ MB -> 0 MB), images, media, WASM, OneBar iframes, islands, feedback, and
//! telemetry. Preserves the genuine `/app` HTML, CSS, fonts, and `WIZ_global_data` so only the
//! 66 KB `www.google.com/js/bg/*.js` BotGuard VM runs in-page (~45 MB renderer), while all chats,
//! MCP tool turns, live looks, usage reads, and parallel subagents multiplex over `processSession`
//! with `TrySuspend` idle sleep and zero extra pages.
//!
//! Security invariant (AGENTS.md §2, ADR 0023):
//! - Google cookies, WIZ tokens, `SAPISIDHASH` headers, and WebChannel session IDs
//!   (`gsessionid`, `SID`) stay strictly inside `hollow.js` and never cross IPC into Rust.
//! - Raw downlink frames carry the account's approximate location. They reach Rust only through
//!   `drain_stream`, to be parsed in memory below and dropped; they are NEVER stored, logged,
//!   written to disk or sent anywhere. Keep parse errors free of frame text (protocol.rs).
use super::protocol::{
    parse_cyrikd_connectors, parse_ot_aq7b_models, ConnectedApp, ConsentCard, ModelOption,
    WebChannelEvent, WebChannelParser, HOLLOW_HOST_URL,
};
use crate::binding::HollowCapture;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager, WebviewUrl, WebviewWindowBuilder};

pub const HOLLOW_LABEL: &str = "gemini_hollow";
const HOLLOW_SCRIPT: &str = include_str!("../hollow.js");
/// Only batchexecute RPCs audited not to echo session/WIZ tokens may return raw bodies to Rust.
pub const ALLOWED_BATCH_RPCS: &[&str] = &["otAQ7b", "cYRIkd"];
/// Only Gemini-generated image download URLs may be fetched via the hollow page's cookies.
pub const ALLOWED_MEDIA_PREFIXES: &[&str] = &[
    "https://lh3.googleusercontent.com/gg-dl/",
    "https://lh3.googleusercontent.com/gg/",
];
static NEXT_STREAM_ID: AtomicU64 = AtomicU64::new(1);
static OPEN_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
static ACTIVE_ACCOUNT: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
static LAST_ACTIVITY_MS: AtomicU64 = AtomicU64::new(0);
static ACTIVE_HOLLOW_STEPS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static HOLLOW_CRASHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_SUSPENDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_PRIMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static HOLLOW_CRASH_NOTIFY: tokio::sync::Notify = tokio::sync::Notify::const_new();
static EXPERIMENT_PRE_REQUEST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static EXPERIMENT_BATCH_OFS01: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

#[cfg(debug_assertions)]
pub fn set_experiment_config(pre_request: Option<bool>, batch_ofs01: Option<bool>) -> Value {
    if let Some(v) = pre_request {
        EXPERIMENT_PRE_REQUEST.store(v, Ordering::Relaxed);
    }
    if let Some(v) = batch_ofs01 {
        EXPERIMENT_BATCH_OFS01.store(v, Ordering::Relaxed);
    }
    json!({
        "preRequest": EXPERIMENT_PRE_REQUEST.load(Ordering::Relaxed),
        "batchOfs01": EXPERIMENT_BATCH_OFS01.load(Ordering::Relaxed),
    })
}

struct StepGuard {
    track_activity: bool,
}
impl StepGuard {
    fn enter(track_activity: bool) -> Self {
        ACTIVE_HOLLOW_STEPS.fetch_add(1, Ordering::Relaxed);
        if track_activity {
            touch_activity();
        }
        Self { track_activity }
    }
}
impl Drop for StepGuard {
    fn drop(&mut self) {
        ACTIVE_HOLLOW_STEPS.fetch_sub(1, Ordering::Relaxed);
        if self.track_activity {
            touch_activity();
        }
    }
}
static DOWNGRADED_MODELS: std::sync::LazyLock<
    std::sync::Mutex<std::collections::HashSet<(String, String)>>,
> = std::sync::LazyLock::new(|| std::sync::Mutex::new(std::collections::HashSet::new()));
type CachedList<T> = std::sync::Mutex<Option<(String, Instant, Vec<T>)>>;
const CACHE_TTL: Duration = Duration::from_secs(300);
static MODELS_CACHE: std::sync::LazyLock<CachedList<ModelOption>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));
static CONNECTORS_CACHE: std::sync::LazyLock<CachedList<ConnectedApp>> =
    std::sync::LazyLock::new(|| std::sync::Mutex::new(None));

/// Clear cached per-account hollow models and connectors (called on account switch or host close).
pub fn clear_caches() {
    *MODELS_CACHE.lock().unwrap() = None;
    *CONNECTORS_CACHE.lock().unwrap() = None;
}

/// Record a model name that Gemini silently downgraded on the active account so it is marked
/// unavailable in subsequent `models()` / `models_menu()` calls.
pub fn record_model_downgrade(app: &AppHandle, model_name: &str) {
    let account = crate::accounts::active_id(app);
    DOWNGRADED_MODELS
        .lock()
        .unwrap()
        .insert((account, model_name.to_lowercase()));
}

pub fn next_stream_id() -> u64 {
    NEXT_STREAM_ID.fetch_add(1, Ordering::Relaxed)
}

/// Abort and remove an active in-page stream (bounded to 2 s so Stop can never hang).
pub async fn close_stream(app: &AppHandle, stream_id: &str) {
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        run_step(app, "close_stream", json!({ "id": stream_id })),
    )
    .await;
}

/// Gemini joins the short lines it writes between tool calls with no space ("Checking the file
/// now.The file says hi.", seen live 2026-12-12). `breaks` holds Gemini's text as it stood when
/// each tool call came; where a sentence ended there and new text follows straight on, show a
/// paragraph break. A break is skipped if Gemini has since rewritten that earlier text.
fn with_step_breaks(raw: &str, breaks: &[String]) -> String {
    let mut out = String::with_capacity(raw.len() + 2 * breaks.len());
    let mut at = 0;
    for before in breaks {
        let rest = raw.strip_prefix(before.as_str()).unwrap_or_default();
        let ends_sentence = before
            .trim_end_matches(['"', '\'', ')', '*', '_', '`', '”', '’'])
            .ends_with(['.', '!', '?', ':', '…']);
        // A lowercase letter or digit straight after the dot is a name or number (`AGENTS.md`, `1.5`).
        let continues_word = rest.starts_with(|c: char| c.is_ascii_lowercase() || c.is_ascii_digit());
        if before.len() <= at || !ends_sentence || continues_word || rest.is_empty() || rest.starts_with(char::is_whitespace) {
            continue;
        }
        out.push_str(&raw[at..before.len()]);
        out.push_str("\n\n");
        at = before.len();
    }
    out.push_str(&raw[at..]);
    out
}

/// Where a new tool call starts: Gemini's "calling" announcement (status 1), once per
/// (position, counter), as tool-call attribution counts it. Later frames repeat the call's details
/// with other statuses, and a break per frame split "AGENTS.md" wherever a frame ended on the dot
/// (Harness² notes, 2026-12-13). The announcement names the connector, not the tool, so two calls
/// in a row differ only in their position.
#[derive(Default)]
struct ToolsSeen(Vec<((u64, usize), u64)>);

impl ToolsSeen {
    fn new_call(&mut self, frame: &super::protocol::TurnFrame) -> bool {
        let Some(at) = frame.tool_announcement.as_ref().filter(|a| a.is_calling()).and(frame.counter) else {
            return false;
        };
        let key = (frame.position, at);
        let new = !self.0.contains(&key);
        if new {
            self.0.push(key);
        }
        new
    }
}

#[cfg(test)]
#[test]
fn lines_between_tool_calls_get_a_paragraph_break() {
    let b = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    assert_eq!(with_step_breaks("Checking the file now.The file says hi.", &b(&["Checking the file now."])),
        "Checking the file now.\n\nThe file says hi.");
    assert_eq!(with_step_breaks("One.Two.Three.", &b(&["One.", "One.Two."])), "One.\n\nTwo.\n\nThree.");
    // Already spaced, cut mid-sentence, rewritten earlier text, or nothing after it: unchanged.
    for (raw, before) in [("Done.\n\nNext.", "Done."), ("Reading the fi le.", "Reading the fi"),
        ("Rewritten.More.", "Original."), ("All done.", "All done."), ("See AGENTS.md:32.", "See AGENTS."),
        ("Version 1.5 works.", "Version 1.")] {
        assert_eq!(with_step_breaks(raw, &b(&[before])), raw);
    }
    assert_eq!(with_step_breaks("Saw **a.txt**.Then b.", &b(&["Saw **a.txt**."])), "Saw **a.txt**.\n\nThen b.");
}

/// Append one non-secret diagnostic line to `~/.progravity/hollow.log` (rotated at 256 KiB).
fn append_hollow_log(line: &str) {
    let Ok(dir) = crate::store::data_dir() else { return; };
    let path = dir.join("hollow.log");
    if std::fs::metadata(&path).is_ok_and(|m| m.len() > 256 * 1024) {
        let _ = std::fs::rename(&path, dir.join("hollow.log.1"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&path) {
        use std::io::Write;
        let _ = writeln!(f, "{} {line}", crate::store::now());
    }
}

fn touch_activity() {
    LAST_ACTIVITY_MS.store(crate::store::now(), Ordering::Relaxed);
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowTurnRequest {
    pub prompt: String,
    #[serde(default)]
    pub model_hex_id: String,
    #[serde(default)]
    pub mode: u32,
    #[serde(default)]
    pub think: u32,
    #[serde(default)]
    pub auth_user: u32,
    #[serde(default)]
    pub locale: Option<String>,
    /// Repeated `assistant.lamda.ToolMention` entries: `[["custom_mcp__<id>", "Progravity"]]`.
    #[serde(default)]
    pub tool_mentions: Vec<[String; 2]>,
    #[serde(default)]
    pub conversation_id: Option<String>,
    #[serde(default)]
    pub continuation_token: Option<String>,
    #[serde(default)]
    pub parent_response_id: Option<String>,
    #[serde(default)]
    pub turn_index: u32,
    /// When true, sets field 46 (`inner[45] = 1`) so Gemini keeps the turn out of chat history.
    #[serde(default)]
    pub temporary: bool,
    /// Uploaded `/contrib_service/ttl_1d/<id>` attachments to include in `inner[0][3]`.
    #[serde(default)]
    pub attachments: Vec<HollowAttachment>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub pre_request: Option<bool>,
    #[serde(default)]
    pub batch_ofs01: Option<bool>,
}

/// Reference to a file uploaded via `push.clients6.google.com/upload/` inside `hollow.js`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowAttachment {
    pub file_ref: String,
    pub mime: String,
    pub filename: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uuid: Option<String>,
}

/// Result of downloading an allowlisted Gemini-generated media URL inside `hollow.js`.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowMedia {
    pub ok: bool,
    pub status: u16,
    pub mime: String,
    pub bytes: usize,
    pub base64: String,
}

/// Incremental non-secret progress update emitted during a streaming hollow turn.
#[derive(Clone, Debug, Default)]
pub struct HollowProgress {
    pub text: Option<String>,
    pub thoughts: Option<String>,
    pub generated_images: Vec<String>,
    pub conversation_id: Option<String>,
    pub reply_id: Option<String>,
    pub model_name: Option<String>,
    pub chat_title: Option<String>,
    pub done: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowTurnResult {
    pub ok: bool,
    pub stopped: bool,
    /// Gemini marked the reply complete, so no call it announced can still come.
    pub done: bool,
    /// True once `ofs=1` was accepted (HTTP 200) or any downlink frame arrived (delivery evidence).
    pub uplink_sent: bool,
    pub text: String,
    pub thoughts: String,
    pub generated_images: Vec<String>,
    pub conversation_id: Option<String>,
    pub reply_id: Option<String>,
    pub continuation_token: Option<String>,
    pub consent_card: Option<ConsentCard>,
    pub model_name: Option<String>,
    pub chat_title: Option<String>,
    pub linked_connectors: Vec<String>,
    pub tool_calls: Vec<(String, String, i64)>,
    pub announced_entries: Vec<usize>,
    pub status_error: Option<String>,
    pub usage_limit: Option<String>,
    pub elapsed_ms: u64,
}

/// Result returned by the debug bridge hollow look.
#[cfg(debug_assertions)]
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HollowLookResult {
    pub ok: bool,
    pub text: String,
    pub model_name: Option<String>,
    pub status_error: Option<String>,
    pub usage_limit: Option<String>,
    pub elapsed_ms: u64,
}

/// Open (or reuse) the hidden 50-byte hollow-origin WebView2 host window for the active account.
/// Automatically closes and reopens the host if the active Google account changed.
pub async fn open(app: &AppHandle) -> Result<(), String> {
    #[cfg(test)]
    if super::sim::active() {
        return Ok(());
    }
    let _guard = OPEN_LOCK.lock().await;
    let account_id = crate::accounts::active_id(app);
    let crashed = HOLLOW_CRASHED.swap(false, Ordering::SeqCst);
    if app.get_webview_window(HOLLOW_LABEL).is_some() {
        let same_account = !crashed
            && ACTIVE_ACCOUNT
                .lock()
                .unwrap()
                .as_deref()
                == Some(account_id.as_str());
        if same_account {
            wake_if_suspended(app).await;
            touch_activity();
            return Ok(());
        }
        clear_caches();
        *ACTIVE_ACCOUNT.lock().unwrap() = None;
        HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
        HOLLOW_PRIMED.store(false, Ordering::SeqCst);
        if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
            let _ = super::destroy_window(&w).await;
        }
    }
    let profile = crate::accounts::profile(app);
    let initial: tauri::Url = "about:blank".parse().expect("blank URL");
    let builder = WebviewWindowBuilder::new(app, HOLLOW_LABEL, WebviewUrl::External(initial))
        .title("Progravity — Hollow Host")
        .inner_size(1000.0, 800.0)
        .visible(false)
        .skip_taskbar(true)
        .additional_browser_args(super::browser_args())
        .data_directory(crate::store::data_dir()?);
    let builder = match profile {
        Some(id) => builder.profile_identifier(id),
        None => builder,
    };
    let w = builder.build().map_err(|e| e.to_string())?;
    if let Some(id) = profile {
        if let Err(e) = super::verify_profile(&w, id).await {
            let _ = super::destroy_window(&w).await;
            return Err(e);
        }
    }
    #[cfg(windows)]
    {
        let crash_app = app.clone();
        if let Err(e) = super::recovery::watch_process(&w, move |_kind| {
            HOLLOW_CRASHED.store(true, Ordering::SeqCst);
            HOLLOW_CRASH_NOTIFY.notify_waiters();
            crate::log::add("hollow: renderer process failed; closing hollow host for clean recovery".into());
            let app = crash_app.clone();
            tauri::async_runtime::spawn(async move {
                let _ = close(&app).await;
            });
        }) {
            let _ = super::destroy_window(&w).await;
            return Err(format!("Could not watch hollow host process: {e}"));
        }
    }
    #[cfg(windows)]
    // Keep WebView2's compositor and requestAnimationFrame active while the HWND stays hidden,
    // matching how gemini.rs drives active hidden pages.
    let _ = w.with_webview(|wv| unsafe {
        let _ = wv.controller().SetIsVisible(true);
    });
    #[cfg(windows)]
    {
        if let Err(e) = w.with_webview(install_asset_stripper) {
            let _ = super::destroy_window(&w).await;
            return Err(e.to_string());
        }
    }
    let target: tauri::Url = HOLLOW_HOST_URL.parse().expect("hollow host URL");
    if let Err(e) = w.navigate(target) {
        let _ = super::destroy_window(&w).await;
        return Err(e.to_string());
    }
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if let Ok(v) = run_step(app, "ping", json!({})).await {
                if v.get("ok").and_then(Value::as_bool) == Some(true)
                    && v.get("pathname").and_then(Value::as_str) == Some("/app")
                {
                    break;
                }
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await
    .map_err(|_| "Hollow host did not load /app within 30 seconds".to_string())?;
    HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
    HOLLOW_PRIMED.store(false, Ordering::SeqCst);
    *ACTIVE_ACCOUNT.lock().unwrap() = Some(account_id);
    touch_activity();
    Ok(())
}

/// Suspend the hidden hollow host (`SetIsVisible(false)` + `TrySuspend`) when idle for
/// `suspend_secs` so RAM drops while keeping the trusted BotGuard VM warm in place.
pub async fn suspend_if_idle(app: &AppHandle, suspend_secs: u64) -> Result<bool, String> {
    if app.get_webview_window(HOLLOW_LABEL).is_none() || HOLLOW_SUSPENDED.load(Ordering::SeqCst) {
        return Ok(false);
    }
    let idle_ms = suspend_secs.saturating_mul(1000);
    if ACTIVE_HOLLOW_STEPS.load(Ordering::Relaxed) > 0 {
        return Ok(false);
    }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    if let Ok(ping) = run_step(app, "ping", json!({})).await {
        if ping.get("streams").and_then(Value::as_u64).unwrap_or(0) > 0 {
            return Ok(false);
        }
    }
    let _guard = OPEN_LOCK.lock().await;
    if HOLLOW_SUSPENDED.load(Ordering::SeqCst) || ACTIVE_HOLLOW_STEPS.load(Ordering::Relaxed) > 0 {
        return Ok(false);
    }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = w.with_webview(move |wv| {
            use webview2_com::{Microsoft::Web::WebView2::Win32::ICoreWebView2_3, TrySuspendCompletedHandler};
            use windows::core::Interface;
            let ok = (|| -> windows::core::Result<()> {
                unsafe {
                    let ctrl = wv.controller();
                    ctrl.SetIsVisible(false)?;
                    let core3 = ctrl.CoreWebView2()?.cast::<ICoreWebView2_3>()?;
                    let tx = std::sync::Mutex::new(Some(tx));
                    let handler = TrySuspendCompletedHandler::create(Box::new(move |err, suspended| {
                        if let Some(tx) = tx.lock().unwrap().take() {
                            let _ = tx.send(err.is_ok() && suspended);
                        }
                        Ok(())
                    }));
                    core3.TrySuspend(&handler)
                }
            })();
            if ok.is_err() {
                // tx may have been moved; if not, channel drops and rx returns Err.
            }
        });
        if matches!(tokio::time::timeout(Duration::from_secs(3), rx).await, Ok(Ok(true))) {
            HOLLOW_SUSPENDED.store(true, Ordering::SeqCst);
            return Ok(true);
        }
    }
    Ok(false)
}

async fn wake_if_suspended(app: &AppHandle) {
    if !HOLLOW_SUSPENDED.swap(false, Ordering::SeqCst) {
        return;
    }
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = w.with_webview(move |wv| {
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
            use windows::core::Interface;
            unsafe {
                let ctrl = wv.controller();
                if let Ok(core) = ctrl.CoreWebView2() {
                    if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                        let _ = core3.Resume();
                    }
                }
                let _ = ctrl.SetIsVisible(true);
            }
            let _ = tx.send(());
        });
        let _ = tokio::time::timeout(Duration::from_secs(3), rx).await;
    }
}

/// Destroy the hollow host window cleanly.
pub async fn close(app: &AppHandle) -> Result<bool, String> {
    let _guard = OPEN_LOCK.lock().await;
    clear_caches();
    *ACTIVE_ACCOUNT.lock().unwrap() = None;
    HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
    HOLLOW_PRIMED.store(false, Ordering::SeqCst);
    let Some(w) = app.get_webview_window(HOLLOW_LABEL) else {
        return Ok(false);
    };
    super::destroy_window(&w).await?;
    Ok(true)
}

/// The error for an account that never opened Gemini: its one-time welcome, terms or age page
/// stands in front of every signed-in request (bootstrap's `setupNeeded`).
pub const SETUP_NEEDED: &str = "This Google account has not used Gemini yet.";

/// True when a bootstrap result says Gemini's first-use steps are still pending.
fn setup_needed(boot: &Value) -> bool {
    boot.get("setupNeeded").and_then(Value::as_bool) == Some(true)
}

/// True for the error that [`SETUP_NEEDED`] stands for.
pub fn is_setup_needed(error: &str) -> bool {
    error == SETUP_NEEDED
}

/// The first problem a fresh bootstrap shows for signed-in work (`what` names that work).
fn bootstrap_problem(boot: &Value, what: &str) -> Option<String> {
    if boot.get("redirectedToSignIn").and_then(Value::as_bool) == Some(true) {
        return Some(format!("Google sign-in is required before {what}."));
    }
    if setup_needed(boot) {
        return Some(SETUP_NEEDED.into());
    }
    if boot.get("hasApiKey").and_then(Value::as_bool) != Some(true) {
        return Some(format!("hollow bootstrap missing API key: {boot}"));
    }
    if boot.get("hasServerToken").and_then(Value::as_bool) != Some(true) {
        return Some(format!("hollow bootstrap missing X-Server-Token (PI9WOb): {boot}"));
    }
    None
}

/// Whether Gemini can serve this signed-in account now: `Ok(false)` while its first-use steps
/// are pending. Used to keep the sign-in window open until those steps are done.
pub async fn gemini_ready(app: &AppHandle) -> Result<bool, String> {
    Ok(!setup_needed(&bootstrap(app).await?))
}

#[cfg(test)]
#[test]
fn a_bootstrap_with_gemini_setup_pending_maps_to_the_setup_error() {
    let ready = json!({ "hasApiKey": true, "hasServerToken": true, "setupNeeded": false });
    assert_eq!(bootstrap_problem(&ready, "x"), None);
    let pending = json!({ "hasSapisid": true, "hasApiKey": true, "hasServerToken": false, "setupNeeded": true });
    let problem = bootstrap_problem(&pending, "x").unwrap();
    assert!(is_setup_needed(&problem), "{problem}");
    // Older host scripts send no flag: not a setup problem.
    assert!(!setup_needed(&json!({ "hasApiKey": true, "hasServerToken": true })));
    // Sent to sign-in wins: that is a sign-in problem, whatever the other flags say.
    let signed_out = json!({ "redirectedToSignIn": true, "setupNeeded": true });
    let problem = bootstrap_problem(&signed_out, "starting a hollow turn").unwrap();
    assert!(!is_setup_needed(&problem));
    assert!(problem.contains("sign-in"), "{problem}");
    assert!(!is_setup_needed("hollow bootstrap missing API key: {}"));
}

/// Check whether the active Google account is signed in via the hollow host without opening
/// Gemini's full Angular page. Returns `Ok(false)` if redirected to sign-in or missing `SAPISID`.
pub async fn check_signed_in(app: &AppHandle) -> Result<bool, String> {
    let boot = bootstrap(app).await?;
    let redirected = boot
        .get("redirectedToSignIn")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_sapisid = boot
        .get("hasSapisid")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let has_api_key = boot
        .get("hasApiKey")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    Ok(!redirected && has_sapisid && has_api_key)
}

/// Close the hollow host to reclaim RAM when idle for at least `idle_secs` and no streams are open.
/// The next hollow call wakes and re-bootstraps the host transparently.
pub async fn sleep_if_idle(app: &AppHandle, idle_secs: u64) -> Result<bool, String> {
    if app.get_webview_window(HOLLOW_LABEL).is_none() {
        return Ok(false);
    }
    let idle_ms = idle_secs.saturating_mul(1000);
    if ACTIVE_HOLLOW_STEPS.load(Ordering::Relaxed) > 0 {
        return Ok(false);
    }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    if let Ok(ping) = run_step(app, "ping", json!({})).await {
        if ping.get("streams").and_then(Value::as_u64).unwrap_or(0) > 0 {
            return Ok(false);
        }
    }
    // Re-check activity & in-flight steps inside OPEN_LOCK so a concurrent step cannot hit a closed window.
    let _guard = OPEN_LOCK.lock().await;
    if ACTIVE_HOLLOW_STEPS.load(Ordering::Relaxed) > 0 {
        return Ok(false);
    }
    if idle_ms > 0 && crate::store::now().saturating_sub(LAST_ACTIVITY_MS.load(Ordering::Relaxed)) < idle_ms {
        return Ok(false);
    }
    clear_caches();
    *ACTIVE_ACCOUNT.lock().unwrap() = None;
    HOLLOW_SUSPENDED.store(false, Ordering::SeqCst);
    HOLLOW_PRIMED.store(false, Ordering::SeqCst);
    let Some(w) = app.get_webview_window(HOLLOW_LABEL) else {
        return Ok(false);
    };
    super::destroy_window(&w).await?;
    Ok(true)
}

/// Run a temporary one-shot hollow live look (`view_media` / `screenshot`): upload the media
/// bytes in-page and ask Gemini in an unbound stream (no MCP tools, no persisted chat).
#[cfg(debug_assertions)] // Used by the debug bridge hollow_look action.
pub async fn look(
    app: &AppHandle,
    filename: &str,
    mime: &str,
    bytes: &[u8],
    prompt: &str,
    mode_label: Option<&str>,
    level_label: Option<&str>,
) -> Result<HollowLookResult, String> {
    let saved_look = crate::api::settings().look_model;
    let wanted_mode = mode_label.or_else(|| saved_look.as_ref().map(|m| m.mode.as_str()));
    let wanted_level = level_label.or_else(|| saved_look.as_ref().and_then(|m| m.level.as_deref()));
    let catalog = models(app).await?;
    let (model_hex_id, mode, think) =
        super::protocol::resolve_model_choice(&catalog, wanted_mode, wanted_level)?;
    let attachment = upload_bytes(app, filename, mime, bytes).await?;
    let req = HollowTurnRequest {
        prompt: prompt.to_string(),
        model_hex_id,
        mode,
        think,
        temporary: true,
        attachments: vec![attachment],
        timeout_secs: Some(90),
        ..Default::default()
    };
    let res = run_turn(app, req, Some(false)).await?;
    Ok(HollowLookResult {
        ok: res.ok,
        text: res.text,
        model_name: res.model_name,
        status_error: res.status_error,
        usage_limit: res.usage_limit,
        elapsed_ms: res.elapsed_ms,
    })
}

/// Evaluate a step in `hollow.js` inside the hollow host window.
pub async fn run_step(app: &AppHandle, step: &str, args: Value) -> Result<Value, String> {
    // Tests only: the offline Gemini simulator answers every step (gemini/sim.rs).
    #[cfg(test)]
    if super::sim::active() {
        return super::sim::step(app, step, &args).await;
    }
    if step != "ping" {
        wake_if_suspended(app).await;
    }
    let _step_guard = StepGuard::enter(step != "ping");
    let expr = format!(
        "({HOLLOW_SCRIPT})({}, {})",
        serde_json::to_string(step).map_err(|e| e.to_string())?,
        args
    );
    if HOLLOW_CRASHED.load(Ordering::SeqCst) {
        return Err("Gemini's hollow host crashed and was reset; retry when ready.".into());
    }
    let crash_wait = HOLLOW_CRASH_NOTIFY.notified();
    let v = tokio::select! {
        biased;
        _ = crash_wait => return Err("Gemini's hollow host crashed and was reset; retry when ready.".into()),
        res = super::cdp_in(
            app,
            HOLLOW_LABEL,
            "Runtime.evaluate".into(),
            json!({
                "expression": expr,
                "awaitPromise": true,
                "returnByValue": true,
            }),
        ) => res?,
    };
    if let Some(ex) = v.get("exceptionDetails") {
        let msg = ex
            .pointer("/exception/description")
            .or_else(|| ex.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("hollow.js threw");
        return Err(msg.to_string());
    }
    let mut value = v.pointer("/result/value").cloned().unwrap_or(Value::Null);
    integral_numbers(&mut value);
    Ok(value)
}

/// JavaScript has one number type, and DevTools hands numbers beyond 32 bits to Rust as doubles,
/// so `as_u64` found no value in any timestamp hollow.js returned. Gemini's reset times looked
/// missing, and a Harness² run at its usage guard re-read usage every minute instead of waiting
/// for the reset (seen 2026-12-12 at 93 % and 2026-12-13 at 98 %). Whole numbers become integers.
fn integral_numbers(v: &mut Value) {
    match v {
        Value::Number(n) if n.is_f64() => {
            const SAFE: f64 = 9_007_199_254_740_991.0; // Number.MAX_SAFE_INTEGER
            if let Some(f) = n.as_f64().filter(|f| f.fract() == 0.0 && f.abs() <= SAFE) {
                *v = if f >= 0.0 { Value::from(f as u64) } else { Value::from(f as i64) };
            }
        }
        Value::Array(items) => items.iter_mut().for_each(integral_numbers),
        Value::Object(map) => map.values_mut().for_each(integral_numbers),
        _ => {}
    }
}

#[cfg(test)]
#[test]
fn whole_numbers_from_javascript_read_as_integers() {
    let mut v: Value = serde_json::from_str(r#"{"current":{"used":98,"reset_at":1797114362404.0},"x":[-3.0,0.5,1e300]}"#).unwrap();
    integral_numbers(&mut v);
    assert_eq!(v["current"]["reset_at"].as_u64(), Some(1_797_114_362_404));
    assert_eq!(v["x"][0].as_i64(), Some(-3));
    assert_eq!(v["x"][1].as_f64(), Some(0.5), "fractions stay");
    assert!(v["x"][2].as_u64().is_none(), "beyond the safe range stays a double");
}

/// Prime a newly loaded hollow host with one brief suspend/resume visibility cycle so BotGuard
/// receives a real `visibilitychange` transition before the very first cold-start turn.
async fn prime_host_once(app: &AppHandle) {
    if HOLLOW_PRIMED.swap(true, Ordering::SeqCst) {
        return;
    }
    #[cfg(windows)]
    if let Some(w) = app.get_webview_window(HOLLOW_LABEL) {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let _ = w.with_webview(move |wv| {
            use webview2_com::{Microsoft::Web::WebView2::Win32::ICoreWebView2_3, TrySuspendCompletedHandler};
            use windows::core::Interface;
            let _ = (|| -> windows::core::Result<()> {
                unsafe {
                    let ctrl = wv.controller();
                    ctrl.SetIsVisible(false)?;
                    let core3 = ctrl.CoreWebView2()?.cast::<ICoreWebView2_3>()?;
                    let tx = std::sync::Mutex::new(Some(tx));
                    let handler = TrySuspendCompletedHandler::create(Box::new(move |err, suspended| {
                        if let Some(tx) = tx.lock().unwrap().take() {
                            let _ = tx.send(err.is_ok() && suspended);
                        }
                        Ok(())
                    }));
                    core3.TrySuspend(&handler)
                }
            })();
        });
        let _ = tokio::time::timeout(Duration::from_secs(3), rx).await;
        tokio::time::sleep(Duration::from_millis(120)).await;
        let (tx2, rx2) = tokio::sync::oneshot::channel();
        let _ = w.with_webview(move |wv| {
            use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2_3;
            use windows::core::Interface;
            unsafe {
                let ctrl = wv.controller();
                if let Ok(core) = ctrl.CoreWebView2() {
                    if let Ok(core3) = core.cast::<ICoreWebView2_3>() {
                        let _ = core3.Resume();
                    }
                }
                let _ = ctrl.SetIsVisible(true);
            }
            let _ = tx2.send(());
        });
        let _ = tokio::time::timeout(Duration::from_secs(3), rx2).await;
    }
}

/// Fetch `GET /app` as plain text inside the hollow origin and store `WIZ_global_data`
/// tokens strictly in-page. Returns ONLY non-secret booleans and `buildLabel` to Rust.
pub async fn bootstrap(app: &AppHandle) -> Result<Value, String> {
    open(app).await?;
    let res = run_step(app, "bootstrap", json!({})).await?;
    if res.get("bgReady").and_then(Value::as_bool) == Some(true) {
        prime_host_once(app).await;
    }
    Ok(res)
}

/// Run an allowlisted same-origin `batchexecute` RPC strictly in-page (XSRF `at` and `f.sid` never leave JS).
pub async fn batchexecute(
    app: &AppHandle,
    rpc_id: &str,
    payload: Value,
    source_path: Option<&str>,
    locale: Option<&str>,
) -> Result<Value, String> {
    if !ALLOWED_BATCH_RPCS.contains(&rpc_id) {
        return Err(format!("batchexecute RPC '{rpc_id}' is not in ALLOWED_BATCH_RPCS"));
    }
    open(app).await?;
    let ping = run_step(app, "ping", json!({})).await?;
    if ping.get("bootstrapped").and_then(Value::as_bool) != Some(true) {
        let boot = bootstrap(app).await?;
        if setup_needed(&boot) { return Err(SETUP_NEEDED.into()); }
    }
    run_step(
        app,
        "batchexecute",
        json!({
            "rpcId": rpc_id,
            "payload": payload,
            "sourcePath": source_path.unwrap_or("/app"),
            "locale": locale.unwrap_or("en-GB"),
        }),
    )
    .await
}

/// Fetch the signed-in account's available models and thinking levels via `otAQ7b`.
fn apply_downgrades(account: &str, parsed: &mut [ModelOption]) {
    let downgraded = DOWNGRADED_MODELS.lock().unwrap();
    for m in parsed.iter_mut() {
        if downgraded.contains(&(account.to_string(), m.name.to_lowercase())) {
            m.available = false;
        }
    }
}

pub async fn models_fresh(app: &AppHandle) -> Result<Vec<ModelOption>, String> {
    let res = batchexecute(app, "otAQ7b", json!([]), None, None).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("otAQ7b failed: {res}"));
    }
    let body = res.get("body").and_then(Value::as_str).unwrap_or("");
    let account = crate::accounts::active_id(app);
    let mut parsed = parse_ot_aq7b_models(body);
    apply_downgrades(&account, &mut parsed);
    *MODELS_CACHE.lock().unwrap() = Some((account, Instant::now(), parsed.clone()));
    Ok(parsed)
}

pub async fn models(app: &AppHandle) -> Result<Vec<ModelOption>, String> {
    let account = crate::accounts::active_id(app);
    if let Some((acc, at, mut cached)) = MODELS_CACHE.lock().unwrap().clone() {
        if acc == account && at.elapsed() < CACHE_TTL {
            apply_downgrades(&account, &mut cached);
            return Ok(cached);
        }
    }
    models_fresh(app).await
}

/// Fetch the signed-in account's model menu formatted for the UI model picker (`{ "modes": [...] }`),
/// sorted Carbon → Neon → Hydrogen → Auto with unavailable models greyed out.
pub async fn models_menu(app: &AppHandle, selected_label: Option<&str>) -> Result<Value, String> {
    let options = models_fresh(app).await?;
    Ok(super::protocol::models_menu(&options, selected_label))
}

/// Discover the signed-in account's connected custom MCP apps (`custom_mcp__<id>`) via `cYRIkd`.
pub async fn connectors(app: &AppHandle, locale: Option<&str>) -> Result<Vec<ConnectedApp>, String> {
    let loc = locale.unwrap_or("en-GB");
    let res = batchexecute(app, "cYRIkd", json!([loc]), None, Some(loc)).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("cYRIkd failed: {res}"));
    }
    let body = res.get("body").and_then(Value::as_str).unwrap_or("");
    let parsed = parse_cyrikd_connectors(body);
    let account = crate::accounts::active_id(app);
    *CONNECTORS_CACHE.lock().unwrap() = Some((account, Instant::now(), parsed.clone()));
    Ok(parsed)
}

/// Resolve a connected custom MCP app's `[connector_id, title]` pair by exact title via `cYRIkd`,
/// using the per-account cache and refreshing once if the title is missing.
pub async fn resolve_connector(app: &AppHandle, title: &str) -> Result<[String; 2], String> {
    let account = crate::accounts::active_id(app);
    if let Some((acc, at, cached)) = CONNECTORS_CACHE.lock().unwrap().clone() {
        if acc == account && at.elapsed() < CACHE_TTL {
            if let Some(found) = cached.into_iter().find(|a| a.title == title) {
                return Ok([found.connector_id, found.title]);
            }
        }
    }
    let apps = connectors(app, None).await?;
    let found = apps
        .into_iter()
        .find(|a| a.title == title)
        .ok_or_else(|| format!("Connected Gemini app '{title}' was not found in cYRIkd."))?;
    Ok([found.connector_id, found.title])
}

/// Delete a single failed-attempt conversation created by Progravity in the active account
/// (`GzXR5e` with `["c_<hex>"]`, owner-approved 2026-12-06). Never call on a user's chat.
pub async fn delete_failed_attempt(app: &AppHandle, path: &str) -> Result<(), String> {
    let hex = path
        .strip_prefix("/app/")
        .filter(|h| crate::binding::channel::is_hex_id(h))
        .ok_or_else(|| format!("invalid conversation path '{path}'"))?;
    ensure_bootstrapped(app).await?;
    let cid = format!("c_{hex}");
    let res = run_step(app, "delete_failed_chat", json!({ "conversationId": cid })).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("GzXR5e failed: {res}"));
    }
    crate::log::add(format!("deleted failed attempt /app/{hex}"));
    Ok(())
}

/// Read the active account's usage limits (`current` 5-hourly and `weekly` pools) via the
/// narrow GraphQL `fetch_usage` allowlist entry in `hollow.js`.
/// Initialize BotGuard-alone in the hollow host and return non-secret status metadata
/// (`ok`, `ready`, `tokenLen`, `hasBangPrefix`, `stage`, `elapsedMs`).
#[cfg(debug_assertions)]
pub async fn botguard_status(app: &AppHandle) -> Result<Value, String> {
    ensure_bootstrapped(app).await?;
    run_step(app, "botguard_status", json!({})).await
}

pub async fn usage(app: &AppHandle) -> Result<Value, String> {
    open(app).await?;
    let res = run_step(app, "fetch_usage", json!({})).await?;
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("hollow usage query failed: {res}"));
    }
    Ok(json!({
        "current": res["current"],
        "weekly": res["weekly"],
    }))
}

/// Ensure the hollow host is open and bootstrapped with fresh in-page WIZ tokens.
async fn ensure_bootstrapped(app: &AppHandle) -> Result<(), String> {
    open(app).await?;
    let ping = run_step(app, "ping", json!({})).await?;
    if ping.get("bootstrapped").and_then(Value::as_bool) != Some(true) {
        let boot = bootstrap(app).await?;
        if let Some(problem) = bootstrap_problem(&boot, "using the hollow host") { return Err(problem); }
    }
    Ok(())
}

/// Upload raw file bytes to `push.clients6.google.com/upload/` strictly inside `hollow.js`
/// so `Push-ID`, `X-Client-Pctx`, upload URLs, and cookies never leave the page.
pub async fn upload_bytes(
    app: &AppHandle,
    filename: &str,
    mime: &str,
    bytes: &[u8],
) -> Result<HollowAttachment, String> {
    use base64::Engine as _;
    if bytes.is_empty() {
        return Err("Cannot upload an empty file.".into());
    }
    ensure_bootstrapped(app).await?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(bytes);
    let mut res = run_step(
        app,
        "upload_file",
        json!({
            "filename": filename,
            "mime": mime,
            "base64": b64,
        }),
    )
    .await?;
    let upload_status = res.get("status").and_then(Value::as_u64).unwrap_or(0);
    let needs_reboot = res.get("stage").and_then(Value::as_str) == Some("bootstrap_required")
        || matches!(upload_status, 401 | 403);
    if res.get("ok").and_then(Value::as_bool) != Some(true) && needs_reboot {
        bootstrap(app).await?;
        res = run_step(
            app,
            "upload_file",
            json!({
                "filename": filename,
                "mime": mime,
                "base64": b64,
            }),
        )
        .await?;
    }
    if res.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("hollow upload_file failed: {res}"));
    }
    let file_ref = res
        .get("fileRef")
        .and_then(Value::as_str)
        .filter(|r| r.starts_with("/contrib_service/"))
        .ok_or_else(|| format!("hollow upload_file returned invalid fileRef: {res}"))?
        .to_string();
    Ok(HollowAttachment {
        file_ref,
        mime: res
            .get("mime")
            .and_then(Value::as_str)
            .unwrap_or(mime)
            .to_string(),
        filename: res
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or(filename)
            .to_string(),
        uuid: None,
    })
}

/// Fetch an allowlisted Gemini-generated image (`https://lh3.googleusercontent.com/gg-dl/...`)
/// strictly inside `hollow.js` so Google cookies never leave the page.
pub async fn fetch_media(app: &AppHandle, url: &str) -> Result<HollowMedia, String> {
    if !ALLOWED_MEDIA_PREFIXES.iter().any(|p| url.starts_with(p)) {
        return Err("Only Gemini-generated image URLs (gg-dl / gg) may be fetched via the hollow host.".into());
    }
    open(app).await?;
    let res = run_step(app, "fetch_media", json!({ "url": url })).await?;
    let ok = res.get("ok").and_then(Value::as_bool).unwrap_or(false);
    let status = res.get("status").and_then(Value::as_u64).unwrap_or(0) as u16;
    if !ok {
        return Err(format!("hollow fetch_media failed: {res}"));
    }
    Ok(HollowMedia {
        ok,
        status,
        mime: res.get("mime").and_then(Value::as_str).unwrap_or("").to_string(),
        bytes: res.get("bytes").and_then(Value::as_u64).unwrap_or(0) as usize,
        base64: res.get("base64").and_then(Value::as_str).unwrap_or("").to_string(),
    })
}

/// Run one standalone `processSession` turn with its own isolated `HollowCapture` slot.
#[cfg(debug_assertions)] // Used by the debug bridge hollow_turn and hollow_look actions.
pub async fn run_turn(
    app: &AppHandle,
    req: HollowTurnRequest,
    bind_page: Option<bool>,
) -> Result<HollowTurnResult, String> {
    let bind_enabled = bind_page.unwrap_or(!req.tool_mentions.is_empty());
    let started = Instant::now();
    let owned_capture = if bind_enabled {
        let sid = next_stream_id();
        let entry = req.tool_mentions.first().and_then(|pair| crate::server::entry_titled(app, &pair[1]));
        let cap = HollowCapture::open(sid, entry);
        let path = req
            .conversation_id
            .as_deref()
            .and_then(|c| c.strip_prefix("c_").or(Some(c)))
            .map(|hex| format!("/app/{hex}"));
        cap.begin(started, path.as_deref());
        Some((cap, started))
    } else {
        None
    };
    let res = run_turn_streaming(app, req, owned_capture, |_| {}, || false).await;
    if let Some((cap, _)) = owned_capture {
        cap.close(res.as_ref().is_ok_and(|r| r.done));
    }
    res
}

/// Run one `processSession` uplink/downlink round on an optional caller-owned `HollowCapture`,
/// invoking `on_progress` as reply text/thoughts/metadata stream in and aborting cleanly via
/// `close_stream` if `should_stop()` returns true.
pub(crate) async fn run_turn_streaming(
    app: &AppHandle,
    req: HollowTurnRequest,
    capture: Option<(HollowCapture, Instant)>,
    on_progress: impl FnMut(&HollowProgress),
    should_stop: impl Fn() -> bool,
) -> Result<HollowTurnResult, String> {
    let stream_id = format!("h{}", next_stream_id());
    run_turn_streaming_with_id(app, &stream_id, req, capture, on_progress, should_stop).await
}

pub(crate) async fn run_turn_streaming_with_id(
    app: &AppHandle,
    stream_id: &str,
    req: HollowTurnRequest,
    capture: Option<(HollowCapture, Instant)>,
    mut on_progress: impl FnMut(&HollowProgress),
    should_stop: impl Fn() -> bool,
) -> Result<HollowTurnResult, String> {
    open(app).await?;
    let ping = run_step(app, "ping", json!({})).await?;
    if ping.get("bootstrapped").and_then(Value::as_bool) != Some(true) {
        let boot = bootstrap(app).await?;
        if let Some(problem) = bootstrap_problem(&boot, "starting a hollow turn") { return Err(problem); }
    }
    let titles: [String; crate::server::ENTRIES] = {
        let state = app.state::<crate::server::Shared>();
        let g = state.lock().unwrap();
        std::array::from_fn(|i| g.saved.entry(i).title(i))
    };

    let started = Instant::now();
    let start_args = json!({
        "id": stream_id,
        "modelHexId": req.model_hex_id,
        "mode": req.mode,
        "think": req.think,
        "authUser": req.auth_user,
        "prompt": req.prompt,
        "locale": req.locale.unwrap_or_else(|| "en-GB".into()),
        "toolMentions": req.tool_mentions,
        "conversationId": req.conversation_id,
        "continuationToken": req.continuation_token,
        "parentResponseId": req.parent_response_id,
        "turnIndex": req.turn_index,
        "temporary": req.temporary,
        "attachments": req.attachments,
        "preRequest": req.pre_request.unwrap_or_else(|| EXPERIMENT_PRE_REQUEST.load(Ordering::Relaxed)),
        "batchOfs01": req.batch_ofs01.unwrap_or_else(|| EXPERIMENT_BATCH_OFS01.load(Ordering::Relaxed)),
    });
    let mut start_res = run_step(app, "start_turn", start_args.clone()).await;
    if let Ok(ref v) = start_res {
        let st = v.get("status").and_then(Value::as_u64).unwrap_or(0);
        let needs_reboot = v.get("stage").and_then(Value::as_str) == Some("bootstrap_required")
            || matches!(st, 401 | 403);
        if v.get("ok").and_then(Value::as_bool) != Some(true) && needs_reboot {
            let _ = bootstrap(app).await;
            start_res = run_step(app, "start_turn", start_args).await;
        }
    }

    if let Ok(ref v) = start_res {
        let ok = v.get("ok").and_then(Value::as_bool).unwrap_or(false);
        let stage = v.get("stage").and_then(Value::as_str).unwrap_or("ok");
        let ofs0 = v.get("ofs0Status").and_then(Value::as_u64).unwrap_or(0);
        let ofs1 = v.get("ofs1Status").and_then(Value::as_u64).unwrap_or(0);
        let bg_ok = v.get("bgOk").and_then(Value::as_bool).unwrap_or(false);
        let bg_stage = v.get("bgStage").and_then(Value::as_str).unwrap_or("-");
        append_hollow_log(&format!(
            "start {stream_id} ok={ok} stage={stage} ofs0={ofs0} ofs1={ofs1} bg_ok={bg_ok} bg_stage={bg_stage}"
        ));
        if v.get("bgOk").and_then(Value::as_bool) == Some(false) {
            crate::log::add(format!("hollow: botguard unavailable on {stream_id} ({bg_stage})"));
        }
    } else if let Err(ref e) = start_res {
        append_hollow_log(&format!("start {stream_id} err={e}"));
    }
    match start_res {
        Ok(v) if v.get("ok").and_then(Value::as_bool) == Some(true) => {}
        Ok(v)
            if v.get("ofs1Attempted").and_then(Value::as_bool) == Some(true)
                && !matches!(v.get("ofs1Status").and_then(Value::as_u64), Some(400..=499)) =>
        {
            // ofs=1 was attempted (network drop or non-200): return uplink_sent = true so
            // receipt.rs records Delivery::Uncertain rather than NotSent.
            return Ok(HollowTurnResult {
                ok: false,
                stopped: false,
                done: false,
                uplink_sent: true,
                text: String::new(),
                thoughts: String::new(),
                generated_images: Vec::new(),
                conversation_id: None,
                reply_id: None,
                continuation_token: None,
                consent_card: None,
                model_name: None,
                chat_title: None,
                linked_connectors: Vec::new(),
                tool_calls: Vec::new(),
                announced_entries: Vec::new(),
                status_error: Some(format!("hollow start_turn uncertain after ofs=1: {v}")),
                usage_limit: None,
                elapsed_ms: started.elapsed().as_millis() as u64,
            });
        }
        Ok(v) => return Err(format!("hollow start_turn failed: {v}")),
        Err(e) => return Err(e),
    }

    let mut parser = WebChannelParser::new();
    let mut text = String::new();
    let mut thoughts = String::new();
    let mut generated_images = Vec::new();
    let mut conversation_id = None;
    let mut reply_id = None;
    let mut continuation_token = None;
    let mut consent_card = None;
    let mut model_name = None;
    let mut chat_title = None;
    let mut linked_connectors = Vec::new();
    let mut tool_calls = Vec::new();
    let mut announced_entries = Vec::new();
    let mut status_error = None;
    let mut finished_sent = false;
    let mut done_at: Option<Instant> = None;
    let mut ended = false;
    let mut stopped = false;
    let mut first_text_ms: Option<u64> = None;
    let mut text_updates: u32 = 0;
    // Gemini's own text, and that text as it stood each time a tool call came (see `with_step_breaks`).
    let mut raw_text = String::new();
    let mut step_breaks: Vec<String> = Vec::new();
    let mut tools_seen = ToolsSeen::default();
    // Metadata can arrive before any real turn content. It must not reset the first-content clock.
    let idle_limit = Duration::from_secs(req.timeout_secs.unwrap_or(180).clamp(15, 600));
    let first_content_limit = Duration::from_secs(60).min(idle_limit);
    let first_content_deadline = tokio::time::Instant::now() + first_content_limit;
    let mut last_activity = Instant::now();
    let mut saw_content = false;
    let mut first_content_ms: Option<u64> = None;
    let mut total_bytes: usize = 0;

    while !saw_content || last_activity.elapsed() < idle_limit {
        if should_stop() {
            stopped = true;
            break;
        }
        let drain = run_step(app, "drain_stream", json!({ "id": stream_id }));
        let drain_result = if saw_content {
            drain.await
        } else {
            tokio::select! {
                biased;
                _ = tokio::time::sleep_until(first_content_deadline) => Err(format!(
                    "Gemini sent no reply content within {} s.",
                    first_content_limit.as_secs()
                )),
                result = drain => result,
            }
        };
        let drained = match drain_result {
            Ok(v) => v,
            Err(e) => {
                // ofs=1 already succeeded: never discard uplink_sent or observed conversation_id!
                status_error = Some(e);
                break;
            }
        };
        if let Some(chunk) = drained.get("data").and_then(Value::as_str) {
            if !chunk.is_empty() {
                total_bytes += chunk.len();
                last_activity = Instant::now();
                if let Err(e) = parser.feed(chunk.as_bytes(), |ev| match ev {
                    WebChannelEvent::Ack => {}
                    WebChannelEvent::End => {
                        ended = true;
                    }
                    WebChannelEvent::StatusError { code, message } => {
                        status_error = Some(format!("{code}: {message}"));
                        ended = true;
                    }
                    WebChannelEvent::Content(frame) => {
                        if frame.has_turn_content() {
                            if !saw_content {
                                first_content_ms = Some(started.elapsed().as_millis() as u64);
                            }
                            saw_content = true;
                        }
                        #[cfg(debug_assertions)]
                        if crate::binding::probing() && (frame.tool_announcement.is_some() || !frame.tool_calls.is_empty()) {
                            crate::log::add(crate::binding::probe_frame(&frame, &titles));
                        }
                        if let Some((cap, sent)) = capture {
                            if let Some(rec) = frame.to_binding_record(&titles) {
                                if let Some(entry) = rec.entry {
                                    announced_entries.push(entry);
                                }
                                cap.record(sent, Instant::now(), rec);
                            }
                        }
                        let new_call = tools_seen.new_call(&frame);
                        let mut progress = HollowProgress::default();
                        let mut changed = false;
                        if let Some(c) = frame.conversation {
                            let full = format!("c_{c}");
                            if conversation_id.as_deref() != Some(full.as_str()) {
                                conversation_id = Some(full.clone());
                                progress.conversation_id = Some(full);
                                changed = true;
                            }
                        }
                        if let Some(r) = frame.reply {
                            let full = format!("r_{r}");
                            if reply_id.as_deref() != Some(full.as_str()) {
                                reply_id = Some(full.clone());
                                progress.reply_id = Some(full);
                                changed = true;
                            }
                        }
                        if new_call
                            && !raw_text.is_empty()
                            && step_breaks.last().map(String::len) != Some(raw_text.len())
                        {
                            step_breaks.push(raw_text.clone());
                        }
                        if let Some(t) = frame.text.map(|raw| {
                            let shown = with_step_breaks(&raw, &step_breaks);
                            raw_text = raw;
                            shown
                        }) {
                            if t != text {
                                if first_text_ms.is_none() && !t.is_empty() {
                                    first_text_ms = Some(started.elapsed().as_millis() as u64);
                                }
                                text_updates += 1;
                                text = t.clone();
                                progress.text = Some(t);
                                changed = true;
                            }
                        }
                        if let Some(th) = frame.thoughts {
                            if th != thoughts {
                                thoughts = th.clone();
                                progress.thoughts = Some(th);
                                changed = true;
                            }
                        }
                        if !frame.generated_images.is_empty() {
                            generated_images = frame.generated_images.clone();
                            progress.generated_images = frame.generated_images;
                            changed = true;
                        }
                        if let Some(card) = frame.consent_card {
                            consent_card = Some(card);
                        }
                        if let Some(m) = frame.model_name {
                            if model_name.as_deref() != Some(m.as_str()) {
                                model_name = Some(m.clone());
                                progress.model_name = Some(m);
                                changed = true;
                            }
                        }
                        if let Some(ct) = frame.chat_title {
                            if chat_title.as_deref() != Some(ct.as_str()) {
                                chat_title = Some(ct.clone());
                                progress.chat_title = Some(ct);
                                changed = true;
                            }
                        }
                        if let Some(tok) = frame.continuation_token {
                            continuation_token = Some(tok);
                        }
                        if !frame.linked_connectors.is_empty() {
                            linked_connectors = frame.linked_connectors;
                        }
                        if !frame.tool_calls.is_empty() {
                            tool_calls = frame.tool_calls;
                        }
                        if frame.done && done_at.is_none() {
                            done_at = Some(Instant::now());
                            progress.done = true;
                            changed = true;
                        }
                        if changed {
                            on_progress(&progress);
                        }
                    }
                }) {
                    status_error = Some(e);
                    ended = true;
                }
            }
        }
        if done_at.is_some() && !finished_sent && !ended {
            finished_sent = true;
            let _ = run_step(app, "finish_turn", json!({ "id": stream_id })).await;
        }
        if let Some(err) = drained.get("error").and_then(Value::as_str) {
            if status_error.is_none() {
                status_error = Some(err.to_string());
            }
            ended = true;
        }
        if drained.get("done").and_then(Value::as_bool) == Some(true)
            || drained.get("missing").and_then(Value::as_bool) == Some(true)
        {
            ended = true;
        }
        if ended {
            break;
        }
        if done_at.is_some_and(|t| t.elapsed() >= Duration::from_secs(5)) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    close_stream(app, stream_id).await;
    touch_activity();
    let summary = format!(
        "end {stream_id} stopped={stopped} done={} ended={ended} card={} err={:?} bytes={total_bytes} first_content_ms={:?} first_text_ms={:?} text_updates={text_updates} chars={} conv={:?} elapsed={}ms",
        done_at.is_some(),
        consent_card.is_some(),
        status_error,
        first_content_ms,
        first_text_ms,
        text.len(),
        conversation_id,
        started.elapsed().as_millis()
    );
    append_hollow_log(&summary);
    crate::log::add(format!("hollow: {summary}"));
    let usage_limit = super::protocol::detect_usage_limit(status_error.as_deref(), &text);

    Ok(HollowTurnResult {
        ok: !stopped && status_error.is_none() && usage_limit.is_none() && (done_at.is_some() || !text.is_empty()),
        stopped,
        done: !stopped && done_at.is_some(),
        uplink_sent: true,
        text,
        thoughts,
        generated_images,
        conversation_id,
        reply_id,
        continuation_token,
        consent_card,
        model_name,
        chat_title,
        linked_connectors,
        tool_calls,
        announced_entries,
        status_error,
        usage_limit,
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

#[cfg(windows)]
fn install_asset_stripper(wv: tauri::webview::PlatformWebview) {
    use webview2_com::{
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA,
        },
        WebResourceRequestedEventHandler,
    };
    use windows::core::{w, PWSTR};
    let env = wv.environment();
    let run = || -> windows::core::Result<()> {
        unsafe {
            let core = wv.controller().CoreWebView2()?;
            core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL)?;
            let handler = WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut ctx = COREWEBVIEW2_WEB_RESOURCE_CONTEXT::default();
                args.ResourceContext(&mut ctx)?;
                // Drop images & media (matches gemini.rs drop_images; preserves CSS/fonts for BotGuard
                // layout/canvas checks and leaves FETCH untouched for hollow.js fetch_media/uploads).
                if ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE
                    || ctx == COREWEBVIEW2_WEB_RESOURCE_CONTEXT_MEDIA
                {
                    let response = env.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?;
                    return args.SetResponse(&response);
                }
                let req = args.Request()?;
                let mut uri = PWSTR::null();
                req.Uri(&mut uri)?;
                let uri_str = webview2_com::take_pwstr(uri);
                // Strip ALL Angular/Wiz UI JS bundles (20+ MB), OneBar, islands, feedback,
                // WASM, and telemetry — keeping only the real `/app` HTML, CSS, fonts, and the
                // 66 KB `www.google.com/js/bg/*.js` BotGuard VM (leaving FETCH untouched for
                // hollow.js `processSession`, `batchexecute`, uploads, and `Waa/Create`).
                let is_ui_js = uri_str.contains("/boq-gemini-web-uiserver/_/js/");
                if is_ui_js
                    || uri_str.starts_with("https://ogs.google.com/")
                    || uri_str.starts_with("https://play.google.com/log")
                    || uri_str.starts_with("https://www.googletagmanager.com/")
                    || uri_str.starts_with("https://www.gstatic.com/feedback/")
                    || uri_str.starts_with("https://www.gstatic.com/bg3/boq-bard-web/islands/")
                    || uri_str.starts_with("https://www.gstatic.com/og/")
                    || uri_str.starts_with("https://apis.google.com/")
                    || uri_str.contains(".wasm")
                {
                    let response = env.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?;
                    return args.SetResponse(&response);
                }
                Ok(())
            }));
            core.add_WebResourceRequested(&handler, &mut 0)
        }
    };
    if let Err(e) = run() {
        crate::log::add(format!("engine: hollow asset stripper: {e}"));
    }
}

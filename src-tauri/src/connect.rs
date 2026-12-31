//! Adds this app to the user's Gemini as a custom app by driving Gemini's settings in the
//! hidden engine. An entry cannot be edited, so a new address means a new entry: once per stable
//! address (relay.rs), or on every start with a quick tunnel.
use crate::{gemini, log, startup::{self, Progress, Reason, Step}};
use serde_json::{json, Value};
use std::{future::Future, sync::Arc, time::Duration};
use crate::{chat::Engine, gemini::Page};
use std::sync::atomic::{AtomicU64, Ordering};
use tauri::{AppHandle, Emitter, Manager};

const STEPS: &str = include_str!("connect.js");

static STATUS: std::sync::Mutex<String> = std::sync::Mutex::new(String::new());
/// Gemini's page for signing in and linking. The steps read its labels, so it is asked for in
/// English (Google's own `hl`); chats run on the hollow host's page, which has no labels.
pub(crate) const CHAT_URL: &str = "https://gemini.google.com/app?hl=en";
const OTHER_LANGUAGE: &str = "Gemini is set to another language, and Progravity can only set itself up in English. Change your Google Account’s language to English at myaccount.google.com/language, then press Try again.";

// A settings change affects every open document. Each page records the last generation
// it actually loaded, so a cancelled link or a failed reload is retried before a prompt.
#[derive(Default)]
struct SettingsVersions {
    current: AtomicU64,
    loaded: [AtomicU64; crate::gemini::PAGES],
}

impl SettingsVersions {
    fn stale(&self, page: Page) -> bool {
        self.loaded[page.i()].load(Ordering::SeqCst) != self.current.load(Ordering::SeqCst)
    }

    fn loaded(&self, page: Page, version: u64) {
        self.loaded[page.i()].store(version, Ordering::SeqCst);
    }
}

static VERSIONS: std::sync::LazyLock<SettingsVersions> = std::sync::LazyLock::new(SettingsVersions::default);

struct SettingsChange;
impl Drop for SettingsChange {
    fn drop(&mut self) { VERSIONS.current.fetch_add(1, Ordering::SeqCst); }
}

/// Tell the UI what the connection is doing.
pub fn status(app: &AppHandle, s: &str) {
    use log::Code;
    let code = match s {
        "starting" => Some(Code::ConnectionStarting),
        "connecting Gemini" => Some(Code::ConnectionLinking),
        "connected" => Some(Code::ConnectionReady),
        "tunnel closed, reconnecting" => Some(Code::ConnectionTunnelClosed),
        s if s.starts_with("failed: ") => Some(Code::ConnectionFailed),
        s if s.starts_with("waiting for network (") => Some(Code::ConnectionWaitingForNetwork),
        s if s.starts_with("waiting for the stable address (") => Some(Code::ConnectionWaitingForRelay),
        _ => None,
    };
    let line = format!("connection: {s}");
    if let Some(code) = code { log::add_event(line, log::Event::Code(code)); }
    else { log::add(line); }
    *STATUS.lock().unwrap() = s.to_string();
    let _ = app.emit("connection", s);
    if s == "connected" { crate::chat::interaction::wake_queue(); }
}

/// Last connection status ("connected" when Gemini can use our tools).
pub fn current() -> String {
    STATUS.lock().unwrap().clone()
}

// Dropping a CDP waiter does not cancel JavaScript already running in WebView2. A setup
// switch may cancel the link between steps, but the dispatched step retains the engine.
async fn finish_step<G: Send + Sync + 'static, T: Send + 'static>(
    guard: &Arc<G>, work: impl Future<Output = Result<T, String>> + Send + 'static,
) -> Result<T, String> {
    let guard = guard.clone();
    tokio::spawn(async move {
        let _guard = guard;
        work.await
    }).await.map_err(|e| e.to_string())?
}

fn connector_problem(result: &Value) -> Option<Reason> {
    match result["problem"].as_str() {
        Some("custom_apps_unavailable") => Some(Reason::CustomAppsUnavailable),
        Some("custom_app_refused") => Some(Reason::CustomAppRefused),
        _ => None,
    }
}

async fn step(engine: &Arc<Engine>, app: &AppHandle, name: &str, args: &Value, ctx: Option<i64>) -> Result<Value, Reason> {
    let expr = format!("({STEPS})({}, {args})", json!(name));
    let handle = app.clone();
    let (page, started) = (engine.page(), std::time::Instant::now());
    let result = finish_step(engine, async move { gemini::eval_on(&handle, page, expr, ctx).await })
        .await.map_err(|error| {
            // Only connect.js's own wait messages are kept: any other error text could quote the page.
            failed_step(page, name, own_wait(&error).unwrap_or("no reason of our own"), started);
            if page.failed() { Reason::EngineWakeFailed } else { Reason::CustomAppLinkFailed }
        })?;
    match connector_problem(&result) {
        Some(reason) => Err(reason),
        None => Ok(result),
    }
}

/// A step of the link that did not work, in the log that release builds keep too: `why` is always our own words.
fn failed_step(page: Page, name: &str, why: &str, started: std::time::Instant) {
    gemini::hollow::append_hollow_log(&format!("link e{} step={name} failed after_ms={} ({why})", page.entry() + 1, started.elapsed().as_millis()));
}

/// The same for what goes wrong between the steps.
fn link_failed(page: Page, why: &str) -> Reason {
    gemini::hollow::append_hollow_log(&format!("link e{} failed: {why}", page.entry() + 1));
    Reason::CustomAppLinkFailed
}

/// The part of an error that is one of connect.js's own messages ("timed out waiting for
/// credential fields", "step failed: …"), so a log can say what failed without any page text.
fn own_wait(error: &str) -> Option<&str> {
    let at = error.find("timed out waiting for ").or_else(|| error.find("step failed: "))?;
    let wait = &error[at..];
    let end = wait.find(|c: char| !(c.is_ascii_alphabetic() || c == ' ' || c == ':')).unwrap_or(wait.len());
    let wait = wait[..end].trim_end();
    (wait.len() <= 80).then_some(wait)
}

#[test]
fn only_connect_js_own_wait_messages_reach_the_log() {
    assert_eq!(own_wait("Error: timed out waiting for credential fields\n at <anonymous>"), Some("timed out waiting for credential fields"));
    assert_eq!(own_wait("Uncaught Error: timed out waiting for custom app form"), Some("timed out waiting for custom app form"));
    assert_eq!(own_wait("Error: step failed: Gemini did not accept the typed client ID"), Some("step failed: Gemini did not accept the typed client ID"));
    assert_eq!(own_wait("TypeError: Cannot read properties of null (reading 'click')"), None);
    assert_eq!(own_wait("timed out waiting for name@example.com"), Some("timed out waiting for name"));
}

/// Trusted click on the step's `click` target, shifted by a frame offset. No target: nothing to do.
async fn click(engine: &Arc<Engine>, app: &AppHandle, v: &Value, (dx, dy): (f64, f64)) -> Result<(), Reason> {
    let (Some(x), Some(y)) = (v.pointer("/click/0").and_then(Value::as_f64), v.pointer("/click/1").and_then(Value::as_f64)) else {
        return Ok(());
    };
    let handle = app.clone();
    let page = engine.page();
    finish_step(engine, async move { gemini::click_at_on(&handle, page, x + dx, y + dy).await })
        .await.map_err(|_| link_failed(page, "a click did not go out"))?;
    tokio::time::sleep(Duration::from_millis(500)).await;
    Ok(())
}

/// Check sign-in via the lightweight hollow host first so normal startup opens ZERO real Gemini
/// pages. Opens the real Gemini page only on demand for Google sign-in, and closes it
/// once sign-in finishes.
pub async fn signed_in(engine: &Arc<Engine>, app: &AppHandle) -> Result<(), Reason> {
    if !crate::accounts::needs_sign_in(app) {
        startup::work(app, Step::Engine, "Opening Gemini in the background", 5);
        let mut retry = startup::retries(app, Step::Engine);
        let mut delay = 2;
        let state = loop {
            startup::begin_signin(app);
            match gemini::hollow::sign_in_state(app).await {
                Ok(state) => break state,
                // No answer is no sign that the user has to sign in.
                Err(e) => {
                    log::add(format!("connect: hollow sign-in check failed ({e}); again in {delay} s"));
                    startup::set(app, Step::Signin, Progress::Waiting);
                    startup::fail(app, Step::Engine, Reason::NetworkUnavailable);
                    status(app, "waiting for network");
                    startup::pause(&mut retry, delay).await;
                    delay = (delay * 2).min(60);
                }
            }
        };
        match state {
            gemini::hollow::SignInState::Ready => {
                startup::set(app, Step::Engine, Progress::Done);
                startup::set(app, Step::Signin, Progress::Done);
                return Ok(());
            }
            gemini::hollow::SignInState::SetupNeeded => {
                log::add("connect: signed in, but Gemini’s first-use steps are pending; opening its window".into());
            }
            gemini::hollow::SignInState::SignedOut => {
                log::add("connect: hollow sign-in check indicates sign-in is required; opening sign-in page".into());
            }
        }
    }
    let opening = app.get_webview_window(engine.page().label()).is_none();
    if opening { startup::work(app, Step::Engine, "Opening Gemini’s sign-in window", 5); }
    gemini::open(app, true).await.map_err(|_| {
        startup::fail(app, Step::Engine, Reason::EngineOpenFailed);
        Reason::EngineOpenFailed
    })?;
    if opening { startup::work(app, Step::Engine, "Loading Gemini’s sign-in page", 5); }
    startup::begin_signin(app);
    let res = wait_for_page(app, engine.page(), None, true).await.inspect_err(|reason| {
        startup::fail(app, Step::Signin, *reason);
    });
    res?;
    gemini::hollow::clear_caches();
    // Gemini may show a one-time welcome, terms or age page that only this window can show.
    let mut window = SignInWindow { app, page: engine.page() };
    wait_for_gemini_setup(&mut window, SETUP_WAIT).await;
    let _ = gemini::close_real_pages(app).await;
    Ok(())
}

const SETUP_LINE: &str = "Finish Gemini’s welcome screen in its window; Progravity continues by itself";

/// How often, and how long with its window open, the setup wait checks Gemini.
#[derive(Clone, Copy)]
struct SetupWait {
    /// Between checks while the window shows.
    every: Duration,
    /// With the window open; after it the window hides and the issue shows.
    limit: Duration,
    /// Between checks once the window is closed (the user can reopen it with Show Gemini).
    closed_every: Duration,
}

/// The sign-in wait has no time limit while its window is open; this one gives the user
/// ten minutes in the window, then waits behind the Show Gemini issue at a slower pace.
const SETUP_WAIT: SetupWait = SetupWait {
    // Each check fetches Gemini's /app page; 5 s is quick enough for a person clicking through.
    every: Duration::from_secs(5),
    limit: Duration::from_secs(600),
    closed_every: Duration::from_secs(30),
};

/// What the setup wait needs from Gemini's sign-in window (a seam for offline tests).
trait SetupWindow {
    /// Ready (`Ok(true)`), first-use steps pending (`Ok(false)`), or the check failed.
    fn ready(&mut self) -> impl Future<Output = Result<bool, String>> + Send;
    /// The window is on screen (the user can close it at any time).
    fn shown(&self) -> bool;
    fn show(&mut self) -> impl Future<Output = ()> + Send;
    fn hide(&mut self) -> impl Future<Output = ()> + Send;
    /// The startup line while the user works in the window.
    fn waiting(&mut self);
    /// The user closed the window, or the time ran out: the `GeminiSetupNeeded` issue.
    fn failed(&mut self);
    fn done(&mut self);
}

/// Wait, with Gemini's window shown, until the signed-in account can use Gemini.
/// A check that fails behaves as before this wait: on, with a log line.
async fn wait_for_gemini_setup(window: &mut impl SetupWindow, wait: SetupWait) {
    async fn ready(window: &mut impl SetupWindow) -> bool {
        window.ready().await.unwrap_or_else(|e| {
            log::add(format!("connect: could not check Gemini’s first-use steps ({e}); continuing"));
            true
        })
    }
    if ready(&mut *window).await { return; }
    log::add("connect: Gemini’s first-use steps are pending; keeping its window open".into());
    loop {
        window.show().await;
        window.waiting();
        let started = tokio::time::Instant::now();
        loop {
            tokio::time::sleep(wait.every).await;
            if ready(&mut *window).await { window.done(); return; }
            if !window.shown() { break; }
            if started.elapsed() >= wait.limit { window.hide().await; break; }
        }
        window.failed();
        // Behind the issue: Show Gemini opens the window again, and finishing there still counts.
        loop {
            tokio::time::sleep(wait.closed_every).await;
            if ready(&mut *window).await { window.done(); return; }
            if window.shown() { break; }
        }
    }
}

struct SignInWindow<'a> {
    app: &'a AppHandle,
    page: Page,
}

impl SetupWindow for SignInWindow<'_> {
    async fn ready(&mut self) -> Result<bool, String> { gemini::hollow::gemini_ready(self.app).await }
    fn shown(&self) -> bool { gemini::shown_on(self.page) }
    async fn show(&mut self) {
        if gemini::shown_on(self.page) { return; }
        if gemini::open_on(self.app, self.page, true, false).await.is_ok() {
            // The welcome page needs the images that were dropped while the window was hidden.
            if gemini::restore_images(self.app).await.is_err() {
                log::add("connect: could not restore Gemini’s images".into());
            }
        }
    }
    async fn hide(&mut self) { let _ = gemini::open_on(self.app, self.page, false, false).await; }
    fn waiting(&mut self) {
        status(self.app, "finish Gemini’s welcome screen in the window that opened");
        startup::work(self.app, Step::Signin, SETUP_LINE, 600);
    }
    fn failed(&mut self) {
        startup::fail(self.app, Step::Signin, Reason::GeminiSetupNeeded);
        status(self.app, &format!("failed: {}", Reason::GeminiSetupNeeded.detail()));
    }
    fn done(&mut self) {
        log::add("connect: Gemini’s first-use steps are done".into());
        startup::set(self.app, Step::Signin, Progress::Done);
    }
}

/// Wait for sign-in, open Connected Apps and remove this entry's exact title.
/// During a relay rename, entry 1 also removes the four former titles.
pub async fn prepare(engine: &Arc<Engine>, app: &AppHandle, entry: usize) -> Result<(), Reason> {
    // Connected Apps setup requires a real Gemini page: open it on demand here and close it
    // once connect_gemini finishes linking.
    if app.get_webview_window(engine.page().label()).is_none() {
        gemini::open_on(app, engine.page(), false, true)
            .await
            .map_err(|_| Reason::EngineOpenFailed)?;
    }
    wait_for_page(app, engine.page(), None, entry == 0).await?;
    let state = app.state::<crate::server::Shared>();
    let _change = SettingsChange;
    if entry == 0 { startup::work(app, Step::Tools, "Opening Gemini’s Connected Apps", 60); }
    step(engine, app, "open_connectors", &json!({}), None).await?;
    let cleanup = entry == 0 && state.lock().unwrap().saved.remove_legacy_cards;
    if cleanup {
        for i in 0..crate::server::BASE_ENTRIES { remove_title(engine, app, &crate::server::legacy_title(i)).await?; }
        state.lock().unwrap().update_saved(|saved| saved.remove_legacy_cards = false)
            .map_err(|e| Reason::saved_state(&e))?;
    }
    if entry == 0 { startup::work(app, Step::Tools, "Checking Gemini’s existing custom app", 60); }
    remove_title(engine, app, &crate::server::title(app, entry)).await
}

async fn remove_title(engine: &Arc<Engine>, app: &AppHandle, title: &str) -> Result<(), Reason> {
    let v = step(engine, app, "remove_old", &json!({ "name": title }), None).await?;
    log::add(format!("connect: {} cards named {title} removed", v["removed"]));
    Ok(())
}

/// Add custom-app entry `entry` pointing at `mcp_url` (after `prepare`), named as its server
/// reports itself.
pub async fn add(engine: &Arc<Engine>, app: &AppHandle, entry: usize, mcp_url: &str, client_id: &str, client_secret: &str) -> Result<u64, Reason> {
    let _change = SettingsChange;
    if entry == 0 { startup::work(app, Step::Tools, "Setting up the custom app in Gemini", 60); }
    let name = crate::server::title(app, entry);
    // A new attempt: codes Google asks for from now on belong to it.
    let attempt = crate::server::begin_link(
        app.state::<crate::server::Shared>().inner(), entry, mcp_url, client_id, client_secret,
    ).map_err(|_| link_failed(engine.page(), "the attempt could not start"))?;
    let a = json!({ "name": name, "url": mcp_url, "clientId": client_id, "clientSecret": client_secret });
    let v = step(engine, app, "fill_form", &a, None).await?;
    click(engine, app, &v, (0.0, 0.0)).await?;
    // Seen 2026-11-30: Next sometimes ignores the first click. Click again until the risk dialog shows.
    for i in 0.. {
        let v = step(engine, app, "next", &a, None).await?;
        if v["done"] == true { break; }
        if i == 3 { return Err(link_failed(engine.page(), "Next did nothing four times")); }
        click(engine, app, &v, (0.0, 0.0)).await?;
    }
    for s in ["accept_risks", "risk_connect"] {
        let v = step(engine, app, s, &a, None).await?;
        click(engine, app, &v, (0.0, 0.0)).await?;
    }
    // Google's consent page sometimes swallows a click while it settles, and the frame can still
    // be moving, so measure the frame again before every click.
    if entry == 0 { startup::work(app, Step::Tools, "Waiting for Google to link your account", 60); }
    for attempt in 1..=3 {
        if step(engine, app, "link_or_save", &a, None).await?.get("frame").is_none() {
            break; // no consent page (any more): on to saving
        }
        if attempt > 1 { log::add(format!("connect: Agree did not take, clicking again ({attempt}/3)")); }
        let ctx = gemini::frame_context_on(app, engine.page(), "/accountlinking/").await.map_err(|_| link_failed(engine.page(), "Google's consent page did not load"))?;
        let v = step(engine, app, "agree", &a, Some(ctx)).await?;
        // The button can take seconds to settle; measure the frame again right before the click.
        let f = step(engine, app, "link_or_save", &a, None).await?;
        let (Some(fx), Some(fy)) = (f.pointer("/frame/0").and_then(Value::as_f64), f.pointer("/frame/1").and_then(Value::as_f64)) else {
            break; // the consent page closed meanwhile: on to saving, without a click
        };
        log::add(format!("connect: Agree at {} in a frame at ({fx:.0}, {fy:.0})", v["click"]));
        click(engine, app, &v, (fx, fy)).await?;
        match step(engine, app, "linked", &a, None).await {
            Ok(_) => break,
            Err(reason) if reason != Reason::CustomAppLinkFailed || attempt == 3 => return Err(reason),
            Err(_) => {}
        }
    }
    if entry == 0 { startup::work(app, Step::Tools, "Waiting for Gemini to save the custom app", 60); }
    let v = step(engine, app, "save", &a, None).await?;
    if v["saved"] == true { log::add("connect: Gemini saved the entry without its review dialog".into()); }
    click(engine, app, &v, (0.0, 0.0)).await?;
    for i in 0.. {
        let v = step(engine, app, "finish", &a, None).await?;
        if v["again"] != true {
            // A second Connect could save twice; the next start removes every old entry anyway.
            if v["entries"].as_u64() > Some(1) { log::add(format!("connect: Gemini lists {} entries named {name}", v["entries"])); }
            break;
        }
        if i == 2 { return Err(link_failed(engine.page(), "the save dialog ignored Connect three times")); }
        log::add("connect: Connect did not take, clicking again".into());
        click(engine, app, &v, (0.0, 0.0)).await?;
    }
    // An entry on screen is not proof (an old card can render late): Google must have listed our
    // tools with a token whose code was issued during this attempt. It does so before the review
    // dialog shows the tool list.
    for _ in 0..30 {
        if app.state::<crate::server::Shared>().lock().unwrap().live[entry].listed == Some(attempt.id) { return Ok(attempt.id); }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Err(link_failed(engine.page(), "Google never asked for the tool list"))
}

/// Gemini loads its connected apps with the document: after an entry was added or removed, a page
/// loaded before got no tools or "Sorry, something went wrong" (0 of 6 trials, 2026-12-01; 6 of 6
/// after a reload). Wait for the new, signed-in composer before releasing the
/// engine to a turn or to the usage reader.
pub async fn reload(app: &AppHandle, page: Page, ask_user: bool) -> Result<(), Reason> {
    let generation = VERSIONS.current.load(Ordering::SeqCst);
    let navigation = retry_navigation(app, page, ask_user).await;
    wait_for_page(app, page, Some(navigation), ask_user).await?;
    VERSIONS.loaded(page, generation);
    Ok(())
}

/// A page just created loads Gemini with the apps connected at that moment: once its signed-in
/// composer shows, it is current, so it is not loaded a second time.
pub async fn opened(app: &AppHandle, page: Page) -> Result<(), String> {
    let generation = VERSIONS.current.load(Ordering::SeqCst);
    wait_for_page(app, page, None, false).await.map_err(|reason| reason.detail())?;
    VERSIONS.loaded(page, generation);
    Ok(())
}

/// Confirm the rebuilt page can use the account and the existing connector again.
pub async fn recovered(app: &AppHandle, page: Page) -> Result<(), String> {
    let generation = VERSIONS.current.load(Ordering::SeqCst);
    wait_for_page(app, page, None, page.is_main()).await.map_err(|reason| reason.detail())?;
    VERSIONS.loaded(page, generation);
    Ok(())
}

enum Navigation {
    Started(String),
    Failed(#[allow(dead_code)] String),
}

async fn navigate(app: &AppHandle, page: Page, url: &str) -> Result<Navigation, String> {
    let v = gemini::cdp_on(app, page, "Page.navigate".into(), json!({ "url": url })).await?;
    if let Some(error) = v["errorText"].as_str() {
        return Ok(Navigation::Failed(error.into()));
    }
    v["loaderId"].as_str().map(|id| Navigation::Started(id.into())).ok_or("Gemini did not start a new page load".into())
}

#[derive(Debug, PartialEq, Eq)]
enum Readiness {
    Pending,
    Failed,
    SignIn,
    RobotCheck,
    ServerError,
    SignedIn,
    GoToChat,
    OtherLanguage,
}

fn classify(frame: &Value, probe: &Value) -> Readiness {
    let url = frame["url"].as_str().unwrap_or_default();
    // Chromium can report the requested URL even when its error document loaded instead.
    if url.starts_with("chrome-error://") || frame["unreachableUrl"].as_str().is_some_and(|u| !u.is_empty())
        || probe["failed"] == true {
        return Readiness::Failed;
    }
    let Ok(url) = tauri::Url::parse(url) else { return Readiness::Pending };
    if url.scheme() != "https" { return Readiness::Pending; }
    let host = url.host_str();
    if matches!(host, Some("google.com" | "www.google.com" | "accounts.google.com" | "gemini.google.com"))
        && (url.path().starts_with("/sorry") || probe["robotCheck"] == true) {
        return Readiness::RobotCheck;
    }
    match host {
        Some("accounts.google.com") if probe["googleAccounts"] == true => Readiness::SignIn,
        Some("gemini.google.com") if probe["serverError"] == true => Readiness::ServerError,
        Some("gemini.google.com") if url.path() == "/app" || url.path().starts_with("/app/") => {
            if probe["signedIn"] == true { Readiness::SignedIn }
            else if probe["otherLanguage"] == true { Readiness::OtherLanguage }
            else { Readiness::Pending }
        }
        Some("gemini.google.com") => Readiness::GoToChat,
        _ => Readiness::Pending,
    }
}

async fn top_frame(app: &AppHandle, page: Page) -> Result<Value, String> {
    let mut tree = gemini::cdp_on(app, page, "Page.getFrameTree".into(), json!({})).await?;
    Ok(tree["frameTree"]["frame"].take())
}

#[test]
fn only_a_loaded_google_accounts_page_requests_sign_in() {
    use Readiness::*;
    let url = |u: &str| json!({"url": u});
    let empty = Value::Null;
    let signed_in = json!({"signedIn": true});
    assert_eq!(classify(&url("about:blank"), &empty), Pending);
    assert_eq!(classify(&url(CHAT_URL), &empty), Pending);
    assert_eq!(classify(&url(CHAT_URL), &signed_in), SignedIn);
    assert_eq!(classify(&url(CHAT_URL), &json!({"otherLanguage": true})), OtherLanguage);
    assert_eq!(classify(&url("https://gemini.google.com/customize"), &json!({"otherLanguage": true})), GoToChat);
    let accounts = json!({"googleAccounts": true});
    assert_eq!(classify(&url("https://accounts.google.com/ServiceLogin"), &empty), Pending);
    assert_eq!(classify(&url("https://accounts.google.com/ServiceLogin"), &accounts), SignIn);
    assert_eq!(classify(&url("https://accounts.google.com.example.com/"), &signed_in), Pending);
    assert_eq!(classify(&url("https://www.google.com/sorry/index"), &empty), RobotCheck);
    assert_eq!(classify(&url("chrome-error://chromewebdata/"), &empty), Failed);
    assert_eq!(classify(&json!({"url": "https://accounts.google.com/", "unreachableUrl": CHAT_URL}), &accounts), Failed);
    assert_eq!(classify(&url(CHAT_URL), &json!({"failed": true})), Failed);
}



async fn probe(app: &AppHandle, page: Page) -> Value {
    let expr = format!(r#"({STEPS})("ready", {{}})"#);
    gemini::eval_script(app, page, expr, None, false).await.unwrap_or_default()
}

async fn wait_for_document(app: &AppHandle, page: Page, loader: Option<&str>) -> (Readiness, Value) {
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if page.failed() { return (Readiness::Pending, Value::Null); }
            if let Some(frame) = top_frame(app, page).await.ok()
                .filter(|frame| loader.is_none() || frame["loaderId"].as_str() == loader) {
                let probe = if classify(&frame, &Value::Null) == Readiness::Failed {
                    Value::Null
                } else {
                    probe(app, page).await
                };
                let state = classify(&frame, &probe);
                if state != Readiness::Pending || sign_in_link(&probe).is_some() {
                    return (state, probe);
                }
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }).await.unwrap_or((Readiness::Pending, Value::Null))
}

fn sign_in_link(probe: &Value) -> Option<&str> {
    let link = probe["signInUrl"].as_str()?;
    let url = tauri::Url::parse(link).ok()?;
    (url.scheme() == "https" && url.host_str() == Some("accounts.google.com")).then_some(link)
}

/// Extra pages share the Google session. Only the main sign-in flow can ask the user to act.
async fn wait_for_page(app: &AppHandle, page: Page, mut next: Option<Navigation>, ask_user: bool) -> Result<(), Reason> {
    let mut shown = None;
    let mut network_delay = 1;
    let mut server_errors = 0;
    let mut retry = startup::retries(app, Step::Engine);
    let mut stalled = false;
    let mut redirected = false;
    let mut followed_sign_in = false;
    loop {
        let observation = async {
            match next.take() {
                Some(Navigation::Failed(_)) => (Readiness::Failed, Value::Null),
                Some(Navigation::Started(loader)) => wait_for_document(app, page, Some(&loader)).await,
                None => wait_for_document(app, page, None).await,
            }
        };
        let (state, probe) = if stalled {
            tokio::select! {
                _ = retry.changed() => {
                    next = Some(retry_navigation(app, page, ask_user).await);
                    stalled = false;
                    redirected = false;
                    followed_sign_in = false;
                    continue;
                }
                result = observation => result,
            }
        } else {
            observation.await
        };
        stalled = false;
        if page.failed() { return Err(Reason::EngineWakeFailed); }
        match state {
            Readiness::SignedIn => {
                let opened_for_account = page.is_main() && crate::accounts::needs_sign_in(app);
                if page.is_main() {
                    if let Err(error) = crate::accounts::observe(app, probe["accountLabel"].as_str().unwrap_or_default()) {
                        if !error.contains("Google account") { return Err(Reason::saved_state(&error)); }
                        if !ask_user { return Err(Reason::AccountMismatch); }
                        if shown != Some(Reason::AccountMismatch) {
                            gemini::open_on(app, page, true, false).await.map_err(|_| Reason::EngineWakeFailed)?;
                            startup::set(app, Step::Engine, Progress::Done);
                            startup::fail(app, Step::Signin, Reason::AccountMismatch);
                            shown = Some(Reason::AccountMismatch);
                        }
                        tokio::time::sleep(Duration::from_secs(1)).await;
                        continue;
                    }
                }
                if shown.is_some() || opened_for_account {
                    gemini::open_on(app, page, false, false).await.map_err(|_| Reason::EngineWakeFailed)?;
                }
                if page.is_main() {
                    startup::set(app, Step::Engine, Progress::Done);
                    startup::set(app, Step::Signin, Progress::Done);
                }
                return Ok(());
            }
            Readiness::SignIn | Readiness::RobotCheck => {
                let reason = if state == Readiness::SignIn { Reason::SignInRequired } else { Reason::RobotCheck };
                if !ask_user { return Err(reason); }
                if shown != Some(reason) {
                    startup::set(app, Step::Engine, Progress::Done);
                    startup::fail(app, Step::Signin, reason);
                    status(app, if reason == Reason::SignInRequired {
                        "sign in to Gemini in the window that opened"
                    } else {
                        "Google asks you to confirm you are not a robot in the window that opened"
                    });
                    if gemini::open_on(app, page, true, false).await.is_ok() {
                        // The user needs the images that were dropped while the window was hidden.
                        if gemini::restore_images(app).await.is_err() {
                            log::add("connect: could not restore Gemini’s sign-in images".into());
                        }
                        shown = Some(reason);
                    }
                }
                network_delay = 1;
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
            Readiness::Failed | Readiness::ServerError => {
                if shown.take().is_some() {
                    gemini::open_on(app, page, false, false).await.map_err(|_| Reason::EngineWakeFailed)?;
                }
                let (delay, reason) = if state == Readiness::Failed {
                    let delay = network_delay;
                    network_delay = (delay * 2).min(15);
                    (delay, Reason::NetworkUnavailable)
                } else {
                    server_errors += 1;
                    if !ask_user && server_errors > 2 { return Err(Reason::GeminiServerError); }
                    let delay = if ask_user { (5u64 << (server_errors - 1).min(4)).min(60) } else { 0 };
                    (delay, Reason::GeminiServerError)
                };
                if ask_user && page.is_main() {
                    startup::set(app, Step::Signin, Progress::Waiting);
                    startup::fail(app, Step::Engine, reason);
                }
                log::add(format!("engine: {} load failed, retrying in {delay} s", page.label()));
                if !ask_user && state == Readiness::Failed { return Err(reason); }
                if ask_user {
                    status(app, if reason == Reason::NetworkUnavailable { "waiting for network" } else { reason.detail() });
                }
                startup::pause(&mut retry, delay).await;
                next = Some(retry_navigation(app, page, ask_user).await);
                redirected = false;
                followed_sign_in = false;
            }
            Readiness::GoToChat if !redirected && sign_in_link(&probe).is_none() => {
                redirected = true;
                next = Some(retry_navigation(app, page, ask_user).await);
            }
            Readiness::Pending | Readiness::GoToChat | Readiness::OtherLanguage => {
                if let Some(url) = sign_in_link(&probe).filter(|_| !followed_sign_in) {
                    if !ask_user { return Err(Reason::SignInRequired); }
                    next = Some(navigate(app, page, url).await.unwrap_or_else(|_| Navigation::Failed(String::new())));
                    followed_sign_in = true;
                } else if !ask_user {
                    return Err(Reason::GeminiPageStalled);
                } else {
                    startup::set(app, Step::Signin, Progress::Waiting);
                    if state == Readiness::OtherLanguage { startup::fail_as(app, Step::Engine, Reason::GeminiPageStalled, OTHER_LANGUAGE); }
                    else { startup::fail(app, Step::Engine, Reason::GeminiPageStalled); }
                    // Keep observing the current document and reload only if the user asks.
                    stalled = true;
                    // A known non-chat document responds to the probe at once.
                    if state != Readiness::Pending || sign_in_link(&probe).is_some() {
                        tokio::select! {
                            _ = retry.changed() => {
                                next = Some(retry_navigation(app, page, ask_user).await);
                                stalled = false;
                                redirected = false;
                                followed_sign_in = false;
                            }
                            _ = tokio::time::sleep(Duration::from_secs(1)) => {},
                        }
                    }
                }
            }
        }
    }
}

async fn retry_navigation(app: &AppHandle, page: Page, ask_user: bool) -> Navigation {
    if ask_user && page.is_main() {
        startup::work(app, Step::Engine, "Loading Gemini’s page", 5);
        startup::begin_signin(app);
    }
    navigate(app, page, CHAT_URL).await.unwrap_or_else(|_| Navigation::Failed(String::new()))
}

pub async fn refresh_if_stale(app: &AppHandle, page: Page) -> Result<(), String> {
    while VERSIONS.stale(page) {
        reload(app, page, false).await.map_err(|reason| reason.detail())?;
    }
    Ok(())
}

#[test]
fn each_page_needs_a_document_loaded_after_the_latest_change() {
    let versions = SettingsVersions::default();
    versions.current.store(1, Ordering::SeqCst);
    versions.loaded(Page::MAIN, 1);
    assert!(!versions.stale(Page::MAIN));
    assert!(versions.stale(Page::EXTRA));
    versions.current.store(2, Ordering::SeqCst);
    versions.loaded(Page::EXTRA, 1); // an earlier navigation just finished
    assert!(versions.stale(Page::EXTRA));
    assert!(versions.stale(Page::MAIN));
    versions.loaded(Page::EXTRA, 2);
    assert!(!versions.stale(Page::EXTRA));
}

#[tokio::test]
async fn cancelled_link_keeps_its_guard_until_the_dispatched_step_finishes() {
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    let guard = Arc::new(lock.clone().lock_owned().await);
    let (started, running) = tokio::sync::oneshot::channel();
    let (finish, finished) = tokio::sync::oneshot::channel();
    let link = tokio::spawn(async move {
        finish_step(&guard, async move {
            started.send(()).unwrap();
            finished.await.map_err(|e| e.to_string())
        }).await
    });
    running.await.unwrap();
    link.abort();
    assert!(link.await.unwrap_err().is_cancelled());
    assert!(lock.try_lock().is_err());
    finish.send(()).unwrap();
    let _next = tokio::time::timeout(Duration::from_secs(1), lock.lock()).await.unwrap();
}

#[test]
fn connector_problem_only_accepts_explicit_page_evidence() {
    assert_eq!(connector_problem(&json!({"problem": "custom_apps_unavailable"})), Some(Reason::CustomAppsUnavailable));
    assert_eq!(connector_problem(&json!({"problem": "custom_app_refused"})), Some(Reason::CustomAppRefused));
    assert_eq!(connector_problem(&json!({"error": "custom_apps_unavailable"})), None);
    assert_eq!(connector_problem(&json!({"problem": "timed out"})), None);
}

#[cfg(test)]
mod setup_wait_tests {
    use super::*;

    /// A sign-in window driven by a script of check answers; the user closes or reopens it
    /// after a given number of checks.
    struct Fake {
        answers: std::collections::VecDeque<Result<bool, String>>,
        checks: usize,
        shown: bool,
        close_after: Option<usize>,
        reopen_after: Option<usize>,
        events: Vec<&'static str>,
    }

    impl Fake {
        fn new(answers: Vec<Result<bool, String>>) -> Self {
            Self { answers: answers.into(), checks: 0, shown: false, close_after: None, reopen_after: None, events: vec![] }
        }
    }

    impl SetupWindow for Fake {
        async fn ready(&mut self) -> Result<bool, String> {
            self.checks += 1;
            if self.close_after == Some(self.checks) { self.shown = false; }
            if self.reopen_after == Some(self.checks) { self.shown = true; }
            self.answers.pop_front().unwrap_or(Ok(false))
        }
        fn shown(&self) -> bool { self.shown }
        async fn show(&mut self) { self.shown = true; self.events.push("show"); }
        async fn hide(&mut self) { self.shown = false; self.events.push("hide"); }
        fn waiting(&mut self) { self.events.push("waiting"); }
        fn failed(&mut self) { self.events.push("failed"); }
        fn done(&mut self) { self.events.push("done"); }
    }

    // On tokio's paused clock, so the waits take no real time and a slow or coarse timer (Windows
    // sleeps in 15.6 ms steps) cannot push three 1 ms checks past the 40 ms limit.
    const FAST: SetupWait = SetupWait {
        every: Duration::from_millis(1),
        limit: Duration::from_millis(40),
        closed_every: Duration::from_millis(1),
    };

    #[tokio::test(start_paused = true)]
    async fn a_ready_account_never_sees_the_window() {
        let mut w = Fake::new(vec![Ok(true)]);
        wait_for_gemini_setup(&mut w, FAST).await;
        assert!(w.events.is_empty());
        assert_eq!(w.checks, 1);
    }

    #[tokio::test(start_paused = true)]
    async fn a_failed_check_continues_as_before() {
        let mut w = Fake::new(vec![Err("hollow host closed".into())]);
        wait_for_gemini_setup(&mut w, FAST).await;
        assert!(w.events.is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn the_window_stays_open_until_the_welcome_steps_are_done() {
        let mut w = Fake::new(vec![Ok(false), Ok(false), Ok(false), Ok(true)]);
        wait_for_gemini_setup(&mut w, FAST).await;
        assert_eq!(w.events, ["show", "waiting", "done"]);
        assert!(w.shown, "the caller closes or hides the window, not the wait");
        assert_eq!(w.checks, 4);
    }

    #[tokio::test(start_paused = true)]
    async fn closing_the_window_shows_the_setup_issue_and_finishing_later_still_continues() {
        let mut w = Fake::new(vec![Ok(false), Ok(false), Ok(false), Ok(false), Ok(true)]);
        w.close_after = Some(2);
        wait_for_gemini_setup(&mut w, FAST).await;
        assert_eq!(w.events, ["show", "waiting", "failed", "done"]);
    }

    #[tokio::test(start_paused = true)]
    async fn show_gemini_after_the_issue_brings_back_the_waiting_line() {
        let mut w = Fake::new(vec![Ok(false); 4].into_iter().chain([Ok(true)]).collect());
        w.close_after = Some(2);
        w.reopen_after = Some(3);
        wait_for_gemini_setup(&mut w, FAST).await;
        assert_eq!(w.events, ["show", "waiting", "failed", "show", "waiting", "done"]);
    }

    #[tokio::test(start_paused = true)]
    async fn the_time_limit_hides_the_window_and_shows_the_setup_issue() {
        let mut w = Fake::new(vec![]);
        // Never ready: the wait goes on behind the issue, so stop the test after the time limit.
        let _ = tokio::time::timeout(Duration::from_millis(200), wait_for_gemini_setup(&mut w, FAST)).await;
        assert_eq!(&w.events[..4], ["show", "waiting", "hide", "failed"]);
        assert!(!w.shown);
    }
}

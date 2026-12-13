//! Stable public address: a relay (relay/worker.js) on the user's own Cloudflare account. Set up
//! from the app with an API token kept in the protected connection file for future upgrades.
//! The app answers relayed requests over a WebSocket with its own router.
//! Design and limits: docs/research/stable-address.md.
use crate::{log, server, winhttp::WebSocket};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{sync::Arc, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, Webview};
use tower::ServiceExt;
use zeroize::Zeroizing;

pub static CHANGED: std::sync::LazyLock<tokio::sync::watch::Sender<()>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);
static SETUP: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const WORKER: &str = include_str!("../relay/worker.js");
const SCRIPT: &str = "progravity";
const LEGACY_SCRIPT: &str = "gemini-on-steroids";
pub(crate) const VERSION: u32 = 3;
const API: &str = "api.cloudflare.com";

#[derive(Clone, Serialize, Deserialize)]
pub struct Credential {
    account: String,
    token: Zeroizing<String>,
}

impl std::fmt::Debug for Credential {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cloudflare credential (redacted)")
    }
}

pub fn setup_running() -> bool { SETUP.try_lock().is_err() }

struct SetupReservation(Option<tokio::sync::MutexGuard<'static, ()>>);

impl Drop for SetupReservation {
    fn drop(&mut self) {
        drop(self.0.take());
        crate::chat::interaction::wake_queue();
    }
}
/// The relay this install uses (kept in connection.json).
#[derive(Serialize, Deserialize, Clone)]
pub struct Conf {
    /// https://progravity.<subdomain>.workers.dev
    pub origin: String,
    /// Proves to the relay that a connection comes from this install.
    pub secret: String,
    /// The MCP address Gemini's custom-app entry was made for. The same address after a
    /// restart: Google keeps the entry and refreshes its token, so nothing is needed in Gemini.
    #[serde(default)]
    pub linked: Option<String>,
    #[serde(default)]
    pub title: String,
    // Cloudflare may serve the previous version for a while after setup.
    #[serde(default)]
    set_up_at: Option<u64>,
    /// The relay version that setup published. A different version seen in the grace period is
    /// an outdated relay, not Cloudflare still publishing (no wait before the automatic update).
    #[serde(default)]
    set_up_version: Option<u32>,
}

impl Conf {
    fn published_at(&self) -> Option<u64> {
        self.set_up_at.filter(|_| self.set_up_version == Some(VERSION))
    }

    pub fn is_legacy(&self, i: usize) -> bool {
        self.origin.strip_prefix("https://").is_some_and(|host|
            host.ends_with(".workers.dev") && host.split('.').next() == Some(legacy_script(i).as_str()))
    }

    pub fn migrate_title(&mut self, i: usize) {
        if self.title.is_empty() {
            self.title = if self.is_legacy(i) { server::legacy_title(i) } else { server::name(i) };
        }
    }
}

/// One Cloudflare API call. The token goes in the Authorization header only, never in a log.
enum SetupError {
    Local(String),
    Api { status: u16, codes: Vec<i64> },
    Worker { operation: String, cause: Box<SetupError> },
}

impl From<String> for SetupError {
    fn from(error: String) -> Self { Self::Local(error) }
}

impl From<&str> for SetupError {
    fn from(error: &str) -> Self { error.to_owned().into() }
}

impl std::fmt::Display for SetupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Local(error) => f.write_str(error),
            Self::Api { status, codes } => write!(f, "Cloudflare answered {status} (codes {codes:?})"),
            Self::Worker { operation, cause } => write!(f, "{operation}: {cause}"),
        }
    }
}

impl SetupError {
    fn auth_refusal(&self) -> bool {
        if let Self::Worker { cause, .. } = self { return cause.auth_refusal(); }
        matches!(self, Self::Api { status: 400 | 401 | 403, codes }
            // 6003 and 6111: a malformed token (seen 2026-12-05 for a pasted non-token).
            if codes.iter().any(|code| matches!(code, 6003 | 6111 | 9109 | 10000 | 10001)))
    }
}

fn cf(token: &str, method: &str, path: &str, content_type: &str, body: &[u8]) -> Result<Value, SetupError> {
    let headers = Zeroizing::new(format!("Authorization: Bearer {token}\r\nContent-Type: {content_type}\r\n"));
    let (status, out) = crate::winhttp::request(method, API, &format!("/client/v4{path}"), &headers, body)?;
    if method == "DELETE" && (200..300).contains(&status) && out.is_empty() { return Ok(Value::Null); }
    cf_result(status, &out)
}

fn cf_result(status: u16, out: &[u8]) -> Result<Value, SetupError> {
    let v: Value = serde_json::from_slice(out).unwrap_or(Value::Null);
    if (200..300).contains(&status) && v["success"] == true {
        return Ok(v["result"].clone());
    }
    // Provider messages can quote rejected header or binding values.
    let codes = v["errors"].as_array().into_iter().flatten().filter_map(|e| e["code"].as_i64()).collect();
    Err(SetupError::Api { status, codes })
}

fn confirmed_refusal(credential: &Credential, error: &SetupError,
                     mut verify: impl FnMut(&str) -> Result<Value, SetupError>) -> bool {
    if !error.auth_refusal() { return false; }
    let account = format!("/accounts/{}/tokens/verify", credential.account);
    let result = if credential.token.starts_with("cfat_") {
        verify(&account)
    } else {
        let user = verify("/user/tokens/verify");
        // Older user and account tokens have the same format. Probe the account endpoint
        // when the user endpoint rejects an unprefixed token.
        if !credential.token.starts_with("cfut_") && user.as_ref().is_err_and(|e| e.auth_refusal()) {
            verify(&account)
        } else { user }
    };
    match result {
        // An active token can still lack permission for the Workers call that was refused.
        Ok(result) => matches!(result["status"].as_str(), Some("active" | "expired" | "disabled")),
        Err(error) => error.auth_refusal(),
    }
}

/// The Worker of entry `i` (ADR 0006): each entry has its own host, since Gemini keeps one link
/// per host.
pub fn script(i: usize) -> String { script_name(SCRIPT, i) }
pub fn legacy_script(i: usize) -> String { script_name(LEGACY_SCRIPT, i) }

fn script_name(base: &str, i: usize) -> String {
    if i == 0 { base.into() } else { format!("{base}-{}", i + 1) }
}

fn needs_migration(scripts: &[Value], name: &str) -> Result<bool, String> {
    match scripts.iter().find(|s| s["id"] == name) {
        None => Ok(true),
        Some(s) if s["migration_tag"] == "v1" => Ok(false),
        Some(_) => Err(format!("The Worker {name} has an unexpected migration tag. Setup stopped before its upload.")),
    }
}

struct Account { id: String, subdomain: String, scripts: Vec<Value> }

impl Account {
    fn origin(&self, i: usize) -> String { format!("https://{}.{}.workers.dev", script(i), self.subdomain) }
    fn path(&self, script: &str) -> String { format!("/accounts/{}/workers/scripts/{script}", self.id) }
}

fn account_id(token: &str) -> Result<String, SetupError> {
    let accounts = cf(token, "GET", "/accounts", "application/json", b"")?;
    if accounts.as_array().is_some_and(|a| a.len() > 1) {
        return Err("Scope the Cloudflare API token to the one account you want to use.".into());
    }
    Ok(accounts.as_array().and_then(|a| a.first()).and_then(|a| a["id"].as_str())
        .filter(|id| valid_account_id(id))
        .ok_or("This token cannot see a Cloudflare account. Create it with the permissions in the steps above.")?
        .to_string())
}

fn valid_account_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|c| c.is_ascii_hexdigit())
}

fn account(token: &str, account: String) -> Result<Account, SetupError> {
    if !valid_account_id(&account) { return Err("The Cloudflare account ID is invalid.".into()); }
    // Code 10007 (seen 2026-11-30): none yet; the dashboard creates it on the first visit.
    let sub = cf(token, "GET", &format!("/accounts/{account}/workers/subdomain"), "application/json", b"")
        .map_err(|e| if matches!(&e, SetupError::Api { codes, .. } if codes.contains(&10007)) {
            "Your Cloudflare account has no workers.dev subdomain yet. Open Workers & Pages in the Cloudflare dashboard once (choose a name if it asks), then try again.".into()
        } else { e })?["subdomain"].as_str().map(str::to_string)
        .ok_or("Cloudflare did not say which workers.dev subdomain the account has.")?;
    let scripts = serde_json::from_value(cf(token, "GET", &format!("/accounts/{account}/workers/scripts"), "application/json", b"")?)
        .map_err(|_| "Cloudflare did not return the script list.")?;
    Ok(Account { id: account, subdomain: sub, scripts })
}

fn upload(token: &str, a: &Account, i: usize, secret: &str) -> Result<(), SetupError> {
    let name = script(i);
    let mut metadata = json!({
        "main_module": "worker.js",
        "compatibility_date": "2026-11-01",
        "bindings": [
            { "type": "durable_object_namespace", "name": "RELAY", "class_name": "Relay" },
            { "type": "secret_text", "name": "SECRET", "text": secret },
            { "type": "plain_text", "name": "RELAY_VERSION", "text": VERSION.to_string() },
        ],
    });
    if needs_migration(&a.scripts, &name)? {
        metadata["migrations"] = json!({ "new_tag": "v1", "new_sqlite_classes": ["Relay"] });
    }
    let boundary = format!("progravity{}", &server::random_token()[..20]);
    let part = |name: &str, kind: &str, data: &str| {
        format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"; filename=\"{name}\"\r\nContent-Type: {kind}\r\n\r\n{data}\r\n")
    };
    let body = format!("{}{}--{boundary}--\r\n", part("metadata", "application/json", &metadata.to_string()),
                       part("worker.js", "application/javascript+module", WORKER));
    let result = cf(token, "PUT", &a.path(&name), &format!("multipart/form-data; boundary={boundary}"), body.as_bytes())?;
    log::add(format!("relay: uploaded {name} as version {VERSION} (Cloudflare etag {})", result["etag"].as_str().unwrap_or("none")));
    Ok(())
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Setup {
    account: String,
    subdomain: String,
    version: u32,
    entries: [Pending; server::ENTRIES],
    published: bool,
    renaming: bool,
    #[serde(default)]
    cleanup_legacy: bool,
    #[serde(default)]
    automatic: bool,
}

#[derive(Clone, Serialize, Deserialize)]
struct Pending {
    secret: String,
    uploaded: bool,
    enabled: bool,
    removed: bool,
}

impl Setup {
    fn resume(saved: &server::Saved, a: &Account, automatic: bool) -> Result<Self, String> {
        let owns_legacy = (0..server::ENTRIES).any(|i| {
            let origin = format!("https://{}.{}.workers.dev", legacy_script(i), a.subdomain);
            saved.entry(i).relay.as_ref().is_some_and(|r| r.origin == origin)
        });
        if let Some(mut setup) = saved.relay_setup.clone() {
            if setup.account == a.id && setup.subdomain == a.subdomain {
                if setup.version != VERSION {
                    setup.version = VERSION;
                    setup.published = false;
                    for entry in &mut setup.entries { entry.uploaded = false; entry.enabled = false; }
                }
                setup.cleanup_legacy |= owns_legacy;
                setup.automatic = automatic;
                return Ok(setup);
            }
            // Manual setup may leave an interrupted automatic update on the old hosts.
            if automatic || !setup.automatic {
                return Err("Use a token for the account where this relay setup started.".into());
            }
        }
        let renaming = (0..server::ENTRIES).any(|i| saved.entry(i).relay.as_ref().is_some_and(|r| r.is_legacy(i)));
        Ok(Self {
            account: a.id.clone(), subdomain: a.subdomain.clone(), version: VERSION, published: false, renaming,
            cleanup_legacy: owns_legacy, automatic,
            entries: std::array::from_fn(|i| Pending {
                secret: saved.entry(i).relay.as_ref().filter(|r| r.origin == a.origin(i))
                    .map_or_else(server::random_token, |r| r.secret.clone()),
                uploaded: false, enabled: false, removed: false,
            }),
        })
    }
}

fn save_setup(state: &server::Shared, setup: &Setup) -> Result<(), String> {
    state.lock().unwrap().update_saved(|saved| saved.relay_setup = Some(setup.clone()))
}

/// The current links stay in service until all four Workers have been uploaded and enabled.
/// Record the secret before each upload and the result before the next remote step.
fn stage<E: From<String>>(setup: &mut Setup, mut apply: impl FnMut(usize, Step, &str) -> Result<(), E>,
         mut save: impl FnMut(&Setup) -> Result<(), String>) -> Result<(), E> {
    for i in 0..server::ENTRIES {
        if !setup.entries[i].uploaded {
            apply(i, Step::Upload, &setup.entries[i].secret)?;
            setup.entries[i].uploaded = true;
            save(setup)?;
        }
        if !setup.entries[i].enabled {
            apply(i, Step::Enable, &setup.entries[i].secret)?;
            setup.entries[i].enabled = true;
            save(setup)?;
        }
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step { Upload, Enable }

fn publish(app: &AppHandle, state: &server::Shared, a: &Account, setup: &mut Setup) -> Result<(), String> {
    if setup.published { return Ok(()); }
    let mut g = state.lock().unwrap();
    let moved: [bool; server::ENTRIES] = std::array::from_fn(|i|
        g.saved.entry(i).relay.as_ref().is_none_or(|r| r.origin != a.origin(i)));
    setup.published = true;
    g.update_saved(|saved| {
        if moved[0] && setup.renaming { saved.remove_legacy_cards = true; }
        for (i, moved) in moved.into_iter().enumerate() {
            let entry = saved.entry_mut(i);
            // A new relay secret does not touch Gemini's grant, so an unchanged address keeps
            // its link and needs no relink (43–60 s).
            if moved { *entry = server::Entry::new(); }
            entry.relay = Some(Conf {
                origin: a.origin(i), title: entry.title(i), secret: setup.entries[i].secret.clone(),
                linked: entry.relay.as_ref().and_then(|r| r.linked.clone()), set_up_at: Some(crate::store::now()),
                set_up_version: Some(setup.version),
            });
        }
        saved.relay_setup = Some(setup.clone());
    })?;
    for i in 0..server::ENTRIES { g.reset_relay(i); }
    if !setup.automatic {
        crate::connect::status(app, "connecting to the stable address");
        CHANGED.send_replace(());
    }
    Ok(())
}

fn remove_old<E: From<String>>(a: &Account, setup: &mut Setup, mut delete: impl FnMut(&str) -> Result<(), E>,
              mut save: impl FnMut(&Setup) -> Result<(), String>) -> Result<(), E> {
    if !setup.cleanup_legacy { return Ok(()); }
    for i in 0..server::ENTRIES {
        if setup.entries[i].removed { continue; }
        let name = legacy_script(i);
        if a.scripts.iter().any(|s| s["id"] == name) { delete(&a.path(&name))?; }
        setup.entries[i].removed = true;
        save(setup)?;
    }
    Ok(())
}

fn deploy(app: &AppHandle, state: &server::Shared, token: &str, a: &Account, automatic: bool) -> Result<(), SetupError> {
    let mut setup = {
        let g = state.lock().unwrap();
        if automatic && (0..server::ENTRIES).any(|i| {
            g.saved.entry(i).relay.as_ref().is_none_or(|r| r.origin != a.origin(i))
        }) {
            return Err("The saved Cloudflare account no longer matches the installed Workers.".into());
        }
        Setup::resume(&g.saved, a, automatic)?
    };
    if automatic && setup.cleanup_legacy {
        return Err("Finish the relay rename in Connection settings before updating its Workers.".into());
    }
    save_setup(state, &setup)?;
    stage(&mut setup, |i, step, secret| {
        let result = match step {
            Step::Upload => upload(token, a, i, secret),
            Step::Enable => cf(token, "POST", &format!("{}/subdomain", a.path(&script(i))), "application/json",
                               br#"{"enabled":true,"previews_enabled":false}"#).map(|_| ()),
        };
        result.map_err(|cause| SetupError::Worker {
            operation: format!("Could not {step:?} {}", script(i)), cause: Box::new(cause),
        })
    }, |s| save_setup(state, s))?;
    publish(app, state, a, &mut setup)?;
    remove_old(a, &mut setup, |path| {
        cf(token, "DELETE", path, "application/json", b"").map(|_| ()).map_err(|cause| SetupError::Worker {
            operation: format!("Could not delete the old Worker {}", path.rsplit('/').next().unwrap_or("")),
            cause: Box::new(cause),
        })
    }, |s| save_setup(state, s))?;
    Ok(())
}

fn finish_setup(state: &server::Shared, result: Result<(), SetupError>, credential: Credential) -> Result<(), SetupError> {
    result?;
    state.lock().unwrap().update_saved(|saved| {
        saved.relay_setup = None;
        saved.relay_credential = Some(credential);
    })?;
    Ok(())
}

#[tauri::command]
pub async fn relay_setup(app: AppHandle, token: String) -> Result<(), String> {
    let input = Zeroizing::new(token);
    if input.trim().is_empty() {
        return Err("Paste a Cloudflare API token first.".into());
    }
    if !input.trim().bytes().all(|b| b.is_ascii_graphic()) { return Err("The API token must be a single value.".into()); }
    let guard = SetupReservation(Some(SETUP.try_lock().map_err(|_| "Relay setup is already running.")?));
    crate::chat::check_relay_idle()?;
    let state = app.state::<server::Shared>().inner().clone();
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<(), SetupError> {
        let _guard = guard;
        state.lock().unwrap().save()?;
        let token = input.trim();
        let a = account(token, account_id(token)?)?;
        let result = deploy(&handle, &state, token, &a, false);
        finish_setup(&state, result, Credential { account: a.id, token: Zeroizing::new(token.to_owned()) })
    }).await.map_err(|e| e.to_string())?;
    let _ = app.emit("relay-info", current(&app));
    result.map_err(|e| if matches!(e, SetupError::Api { .. }) && e.auth_refusal() {
        // Refused before any Worker step, so nothing changed; a kept token stays (finish_setup runs only on success).
        "Cloudflare did not accept this token. Create one with the link above and paste it here.".into()
    } else { format!("{e} Choose Set up again to finish.") })
}

#[tauri::command]
pub fn relay_forget_token(app: AppHandle, webview: Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _guard = SetupReservation(Some(SETUP.try_lock().map_err(|_| "Relay setup is already running.")?));
    app.state::<server::Shared>().lock().unwrap().forget_relay_credential()?;
    let _ = app.emit("relay-info", current(&app));
    Ok(())
}

pub fn update_pending(saved: &server::Saved) -> bool {
    saved.relay_setup.as_ref().zip(saved.relay_credential.as_ref())
        .is_some_and(|(setup, credential)| setup.automatic && setup.account == credential.account)
}

fn credential_for_update(saved: &server::Saved) -> Result<Credential, crate::startup::Reason> {
    saved.relay_credential.clone().ok_or(crate::startup::Reason::RelayOutdated)
}

pub async fn update_outdated(app: &AppHandle, changed: &tokio::sync::watch::Receiver<()>) -> Result<(), crate::startup::Reason> {
    use crate::startup::{self, Reason, Step};
    let guard = SetupReservation(Some(SETUP.try_lock().map_err(|_| Reason::RelayUpdateFailed)?));
    if changed.has_changed().unwrap_or(false) { return Ok(()); }
    let state = app.state::<server::Shared>().inner().clone();
    let credential = credential_for_update(&state.lock().unwrap().saved)?;
    crate::chat::check_relay_idle().map_err(|_| Reason::RelayUpdateFailed)?;
    startup::work(app, Step::Tools, "Updating the stable address", 33);
    crate::connect::status(app, "Updating the stable address");
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let token = credential.token.as_str();
        let result = account(token, credential.account.clone())
            .and_then(|a| deploy(&handle, &state, token, &a, true));
        if let Err(error) = &result {
            if confirmed_refusal(&credential, error, |path| cf(token, "GET", path, "application/json", b"")) {
                state.lock().unwrap().forget_relay_credential().map_err(|e| Reason::saved_state(&e))?;
                return Err(Reason::RelayTokenRefused);
            }
        }
        finish_setup(&state, result, credential).map_err(|_| Reason::RelayUpdateFailed)
    }).await.map_err(|_| Reason::RelayUpdateFailed)?;
    let _ = app.emit("relay-info", current(app));
    result
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub relay: Option<String>,
    pub relay_notice: Option<&'static str>,
    pub token_kept: bool,
}

pub fn current(app: &AppHandle) -> Info {
    let state = app.state::<server::Shared>();
    let g = state.lock().unwrap();
    let relay = g.saved.entry(0).relay.as_ref().map(|r| r.origin.clone());
    let renaming = g.saved.relay_setup.as_ref().is_some_and(|s| s.renaming)
        || (0..server::ENTRIES).any(|i| g.saved.entry(i).relay.as_ref().is_some_and(|r| r.is_legacy(i)));
    let outdated = g.live.iter().filter_map(|l| l.relay_version).any(|version| version != VERSION);
    let relay_notice = if renaming { Some("rename") } else if outdated { Some("update") } else { None };
    Info { relay, relay_notice, token_kept: g.saved.relay_credential.is_some() }
}

#[derive(Deserialize)]
struct Request {
    id: String,
    method: String,
    path: String,
    #[serde(default)]
    headers: Vec<(String, String)>,
    #[serde(default)]
    body: String,
}

/// Answer one request from the relay with our own router (no second HTTP hop).
async fn answer(r: Request, router: axum::Router) -> Option<String> {
    let mut b = axum::http::Request::builder().method(r.method.as_str()).uri(r.path.as_str());
    for (k, v) in &r.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    let reply = |status: u16, headers: Vec<(String, String)>, body: String| json!({ "id": r.id, "status": status, "headers": headers, "body": body }).to_string();
    let Ok(req) = b.body(axum::body::Body::from(r.body)) else {
        return Some(reply(400, vec![], "Bad request.".into()));
    };
    let res = router.oneshot(req).await.ok()?;
    let status = res.status().as_u16();
    let headers = res.headers().iter().filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string()))).collect();
    let Ok(body) = axum::body::to_bytes(res.into_body(), REPLY_LIMIT).await else {
        return Some(reply(502, vec![], "The app response exceeded the relay limit.".into()));
    };
    Some(reply(status, headers, String::from_utf8_lossy(&body).into_owned()))
}

pub(crate) const REPLY_LIMIT: usize = 4 << 20;

/// Serve one connection until it drops: requests run concurrently, answers go back as they finish.
async fn serve(ws: Arc<WebSocket>, router: axum::Router, up: &tokio::sync::watch::Sender<Result<(), String>>,
               slots: &Arc<tokio::sync::Semaphore>) {
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let reader = {
        let ws = ws.clone();
        std::thread::spawn(move || while let Some(m) = ws.recv() { if tx.blocking_send(m).is_err() { break; } })
    };
    let (send, mut outgoing) = tokio::sync::mpsc::channel::<String>(9);
    let writer = async {
        while let Some(out) = outgoing.recv().await {
            let ws = ws.clone();
            if !matches!(tokio::task::spawn_blocking(move || ws.send(&out)).await, Ok(Ok(()))) { break; }
        }
    };
    tokio::pin!(writer);
    // A heartbeat the relay answers without waking up; silence means the connection is dead,
    // which TCP alone can take minutes to notice.
    let mut beat = tokio::time::interval(Duration::from_secs(20));
    let mut heard = Instant::now();
    loop {
        tokio::select! {
            biased;
            _ = up.closed() => break,
            _ = &mut writer => break,
            _ = tokio::time::sleep_until((heard + Duration::from_secs(50)).into()) => {
                log::add("relay: no answer to the heartbeat".into());
                break;
            }
            m = rx.recv() => {
                let Some(m) = m else { break };
                heard = Instant::now();
                if m == "pong" { continue; }
                let Ok(request) = serde_json::from_str::<Request>(&m) else { continue };
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    let busy = json!({ "id": request.id, "status": 503, "body": "App busy." }).to_string();
                    if send.try_send(busy).is_err() { break; }
                    continue;
                };
                let (send, router) = (send.clone(), router.clone());
                tokio::spawn(async move {
                    if let Some(out) = answer(request, router).await {
                        let _ = send.send(out).await;
                    }
                    drop(slot);
                });
            }
            _ = beat.tick() => {
                if send.try_send("ping".into()).is_err() { break; }
            }
        }
    }
    drop(rx);
    let close = ws.clone();
    let _ = tokio::task::spawn_blocking(move || {
        close.shutdown();
        reader.join()
    }).await;
}

pub const CONNECTING: &str = "connecting to the stable address";
pub const PUBLISHING: &str = "Cloudflare is still publishing the new relay";
pub const OUTDATED: &str = "the relay version needs an update";
pub const SETUP_AGAIN: &str = "the relay refused this app; set up the stable address again";

fn publishing(set_up_at: Option<u64>, now: u64) -> bool {
    set_up_at.and_then(|at| now.checked_sub(at)).is_some_and(|ms| ms < 120_000)
}

fn connect_error(error: String, set_up_at: Option<u64>, now: u64) -> (String, bool) {
    if error != "the relay answered 403" { return (error, false); }
    if publishing(set_up_at, now) {
        (PUBLISHING.into(), true)
    } else {
        (SETUP_AGAIN.into(), false)
    }
}

/// Keep this install connected to its relay, forever. `up`: Ok while Gemini can reach us, else
/// why not.
pub async fn keep(app: AppHandle, i: usize, conf: Conf, router: axum::Router, up: Arc<tokio::sync::watch::Sender<Result<(), String>>>,
                  slots: Arc<tokio::sync::Semaphore>) {
    let host = conf.origin.trim_start_matches("https://").to_string();
    // Which entry's relay, in the log (entry 1's lines stay as they were).
    let who = host.split('.').next().unwrap_or("").to_string();
    let tag = if who == SCRIPT { String::new() } else { format!(" [{who}]") };
    let mut retry = crate::startup::retries(&app, crate::startup::Step::Tools);
    let (mut pause, mut last_err) = (1u64, String::new());
    loop {
        if up.is_closed() { return; }
        retry.borrow_and_update();
        let (h, s) = (host.clone(), conf.secret.clone());
        let t0 = Instant::now();
        let ws = tokio::task::spawn_blocking(move || WebSocket::connect(&h, "/connect", &format!("Authorization: Bearer {s}\r\n")))
            .await.unwrap_or_else(|e| Err(e.to_string()));
        if up.is_closed() { return; }
        match ws {
            Ok(ws) => {
                let version = ws.relay_version.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0);
                log::add(format!("relay: connected in {} ms, version {version}{tag}", t0.elapsed().as_millis()));
                let changed = {
                    let state = app.state::<server::Shared>();
                    let mut g = state.lock().unwrap();
                    g.saved.entry(i).relay.as_ref().is_some_and(|r| r.origin == conf.origin && r.secret == conf.secret)
                        && g.live[i].relay_version.replace(version) != Some(version)
                };
                if changed { let _ = app.emit("relay-info", current(&app)); }
                if version != VERSION {
                    let publishing = publishing(conf.published_at(), crate::store::now());
                    let _ = up.send_replace(Err(if publishing { PUBLISHING } else { OUTDATED }.into()));
                    let _ = tokio::task::spawn_blocking(move || ws.shutdown()).await;
                    if !publishing {
                        up.closed().await;
                        return;
                    }
                    (pause, last_err) = (1, PUBLISHING.into());
                } else {
                    (pause, last_err) = (1, String::new());
                    let _ = up.send_replace(Ok(()));
                    serve(Arc::new(ws), router.clone(), &up, &slots).await;
                    if up.is_closed() { return; }
                    let _ = up.send_replace(Err("the connection to the relay dropped".into()));
                    log::add(format!("relay: connection lost, reconnecting{tag}"));
                }
            }
            Err(e) => {
                let (why, publishing) = connect_error(e, conf.published_at(), crate::store::now());
                if publishing {
                    pause = 1; // try again every second until the new version answers
                }
                // The HTTP status stays 403 when the publishing grace period ends.
                if why != last_err {
                    log::add(format!("relay: cannot connect: {why}{tag}"));
                    let _ = up.send_replace(Err(why.clone()));
                    last_err = why;
                }
            }
        }
        tokio::select! {
            _ = up.closed() => return,
            _ = retry.changed(), if i == 0 => {},
            _ = tokio::time::sleep(Duration::from_secs(pause)) => {}
        }
        pause = (pause * 2).min(30);
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn migration_only_for_a_new_script() {
        assert_eq!(needs_migration(&[], SCRIPT), Ok(true));
        assert_eq!(needs_migration(&[json!({ "id": SCRIPT, "migration_tag": "v1" })], SCRIPT), Ok(false));
        assert_eq!(needs_migration(&[json!({ "id": SCRIPT, "migration_tag": "v1" })], &script(1)), Ok(true), "entry 2's Worker is its own");
        assert!(needs_migration(&[json!({ "id": SCRIPT })], SCRIPT).is_err());
        assert_eq!(std::array::from_fn::<_, 4, _>(script), ["progravity", "progravity-2", "progravity-3", "progravity-4"]);
    }

    #[test]
    fn setup_resumes_uploaded_workers_and_only_deletes_exact_legacy_names() {
        let a = Account { id: "123".into(), subdomain: "example".into(), scripts: vec![
            json!({"id": legacy_script(0)}), json!({"id": legacy_script(2)}),
            json!({"id": format!("{}-5", LEGACY_SCRIPT)}), json!({"id": script(0)}),
        ] };
        let mut setup = Setup {
            account: a.id.clone(), subdomain: a.subdomain.clone(), version: VERSION, published: false, renaming: true,
            cleanup_legacy: true, automatic: false,
            entries: std::array::from_fn(|i| Pending { secret: format!("test-secret-{i}"), uploaded: false, enabled: false, removed: false }),
        };
        let mut durable = serde_json::to_vec(&setup).unwrap();
        let result = stage::<String>(&mut setup, |i, step, _| {
            if i == 1 && step == Step::Enable { return Err("activation failed".into()); }
            Ok(())
        }, |s| { durable = serde_json::to_vec(s).unwrap(); Ok(()) });
        assert!(result.is_err());
        let mut resumed: Setup = serde_json::from_slice(&durable).unwrap();
        let mut steps = Vec::new();
        stage::<String>(&mut resumed, |i, step, secret| {
            assert_eq!(secret, format!("test-secret-{i}"));
            steps.push((i, step));
            Ok(())
        }, |_| Ok(())).unwrap();
        use Step::{Enable, Upload};
        assert_eq!(steps, [(1, Enable), (2, Upload), (2, Enable), (3, Upload), (3, Enable)]);
        let mut deleted = Vec::new();
        let result = remove_old::<String>(&a, &mut resumed, |path| {
            if path == a.path(&legacy_script(2)) { return Err("delete failed".into()); }
            deleted.push(path.to_string());
            Ok(())
        }, |s| { durable = serde_json::to_vec(s).unwrap(); Ok(()) });
        assert!(result.is_err());
        let mut resumed: Setup = serde_json::from_slice(&durable).unwrap();
        remove_old::<String>(&a, &mut resumed, |path| { deleted.push(path.to_string()); Ok(()) }, |_| Ok(())).unwrap();
        assert_eq!(deleted, [a.path(&legacy_script(0)), a.path(&legacy_script(2))]);
    }

    #[test]
    fn setup_skips_legacy_cleanup_on_fresh_or_different_accounts() {
        let a = Account { id: "123".into(), subdomain: "example".into(), scripts: vec![
            json!({"id": legacy_script(0)}),
        ] };
        let dir = crate::agent_files::tests::Fixture::new();
        let mut saved = server::load(dir.0.join("connection.json")).unwrap().lock().unwrap().saved.clone();
        for origin in [None, Some("https://gemini-on-steroids.other.workers.dev")] {
            saved.entry_mut(0).relay = origin.map(|origin| Conf {
                origin: origin.into(), secret: "test-secret".into(), linked: None,
                set_up_at: None, set_up_version: None, title: server::legacy_title(0),
            });
            let mut setup = Setup::resume(&saved, &a, false).unwrap();
            remove_old::<String>(&a, &mut setup, |_| panic!("unexpected deletion"), |_| Ok(())).unwrap();
        }
        saved.entry_mut(0).relay.as_mut().unwrap().origin =
            format!("https://{}.{}.workers.dev", legacy_script(0), a.subdomain);
        assert!(Setup::resume(&saved, &a, false).unwrap().cleanup_legacy);

        let other = Account { id: "456".into(), subdomain: "other".into(), scripts: vec![] };
        saved.relay_setup = Some(Setup::resume(&saved, &a, true).unwrap());
        assert!(Setup::resume(&saved, &other, true).is_err());
        assert_eq!(Setup::resume(&saved, &other, false).unwrap().account, other.id);
    }

    #[test]
    fn publishing_status_expires_even_during_repeated_403s() {
        let forbidden = || "the relay answered 403".to_string();
        let (publishing, retry_fast) = connect_error(forbidden(), Some(100), 120_099);
        assert!(retry_fast);
        let (refused, retry_fast) = connect_error(forbidden(), Some(100), 120_100);
        assert!(!retry_fast);
        assert_ne!(refused, publishing);
        assert_eq!(connect_error(forbidden(), None, 200), (refused, false));
        assert_eq!(connect_error("the relay answered 503".into(), Some(100), 200), ("the relay answered 503".into(), false));
    }

    #[test]
    fn only_a_setup_of_this_version_waits_for_publishing() {
        let conf = |version| Conf { origin: String::new(), secret: String::new(), linked: None, title: String::new(),
                                    set_up_at: Some(100), set_up_version: version };
        assert_eq!(conf(Some(VERSION)).published_at(), Some(100));
        // An older app's fresh setup is an outdated relay to this one: update at once.
        assert_eq!(conf(Some(VERSION - 1)).published_at(), None);
        assert_eq!(conf(None).published_at(), None);
    }

    fn credential(token: &str) -> Credential {
        Credential { account: "a".repeat(32), token: Zeroizing::new(token.into()) }
    }

    #[test]
    fn outdated_relay_uses_only_a_successfully_kept_credential() {
        use crate::startup::Reason;
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("connection.json");
        let state = server::load(path.clone()).unwrap();
        assert!(matches!(credential_for_update(&state.lock().unwrap().saved), Err(Reason::RelayOutdated)));

        let kept = credential("synthetic-kept-token");
        assert!(finish_setup(&state, Ok(()), kept.clone()).is_ok());
        let failed = finish_setup(&state, Err("Worker setup interrupted".into()), credential("synthetic-new-token"));
        assert!(failed.is_err());
        let restored = server::load(path).unwrap();
        let update = credential_for_update(&restored.lock().unwrap().saved).unwrap();
        assert!(update.token.as_str() == kept.token.as_str() && update.account == kept.account);
        let debug = format!("{update:?}");
        assert!(!debug.contains(kept.token.as_str()) && !debug.contains(&kept.account));
    }

    #[test]
    fn refusal_requires_cloudflare_auth_evidence_and_uses_the_right_verify_endpoint() {
        let auth = |status, code| {
            cf_result(status, &serde_json::to_vec(&json!({
                "success": false, "errors": [{ "code": 1 }, { "code": code }],
                "messages": [{ "code": 10000 }]
            })).unwrap()).err().unwrap()
        };
        for (status, code) in [(400, 9109), (401, 10001), (403, 10000)] {
            let error = auth(status, code);
            assert!(confirmed_refusal(&credential("cfut_fake"), &error, |path| {
                assert_eq!(path, "/user/tokens/verify");
                Ok(json!({ "status": "active" }))
            }));
            let account = credential("cfat_fake");
            assert!(confirmed_refusal(&account, &error, |path| {
                assert_eq!(path, format!("/accounts/{}/tokens/verify", account.account));
                Ok(json!({ "status": "expired" }))
            }));
            assert!(confirmed_refusal(&account, &error, |_| Err(auth(400, 9109))));
            assert!(!confirmed_refusal(&account, &error, |_| Err(auth(503, 10000))));
            assert!(!confirmed_refusal(&account, &error, |_| Err("no connection".into())));
        }
        let mut paths = Vec::new();
        assert!(confirmed_refusal(&credential("legacy-fake"), &auth(403, 10000), |path| {
            paths.push(path.to_owned());
            if paths.len() == 1 { Err(auth(400, 9109)) } else { Ok(json!({ "status": "disabled" })) }
        }));
        assert_eq!(paths, ["/user/tokens/verify", &format!("/accounts/{}/tokens/verify", "a".repeat(32))]);
        for (status, code) in [(403, 10021), (404, 10000), (429, 10000), (503, 10000)] {
            assert!(!confirmed_refusal(&credential("cfut_fake"), &auth(status, code), |_| panic!("unexpected verification")));
        }
        let generic_forbidden = cf_result(403, b"<html>Forbidden</html>").err().unwrap();
        assert!(!confirmed_refusal(&credential("cfut_fake"), &generic_forbidden, |_| panic!("unexpected verification")));
    }
}

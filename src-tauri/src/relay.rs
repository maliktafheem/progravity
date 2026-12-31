//! Stable public address: a relay (relay/worker.js) on the user's own Cloudflare account. Set up
//! from the app with an API token kept in the protected connection file for future upgrades.
//! The app answers relayed requests over a WebSocket with its own router.
use crate::{gemini::hollow::append_hollow_log, log, server, winhttp::WebSocket};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{sync::Arc, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, Webview};
use tower::ServiceExt;
use zeroize::Zeroizing;

mod signin;

pub static CHANGED: std::sync::LazyLock<tokio::sync::watch::Sender<()>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);
// A spare upload may overlap a turn. Whole-install changes still exclude every upload.
static SETUP: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

const WORKER: &str = include_str!("../relay/worker.js");
const SCRIPT: &str = "progravity";
const LEGACY_SCRIPT: &str = "gemini-on-steroids";
pub(crate) const VERSION: u32 = 7;
/// Requests one entry answers at once: the Worker's 8 for accepted credentials and 4 for the rest.
pub(crate) const SLOTS: usize = 12;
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

pub fn setup_running() -> bool { SETUP.try_read().is_err() }

struct SetupReservation(Option<tokio::sync::RwLockWriteGuard<'static, ()>>);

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
    /// The tools Gemini read when the entry was linked, with their arguments (`tools::fingerprint`). Google keeps
    /// that list and sends a call only to an entry whose list has the tool: after an update added
    /// generate_video, Gemini sent it to another, newer entry, whose card this chat's turn had to
    /// refuse (live 2026-12-15). A different list links the entry again.
    #[serde(default)]
    pub tools: Option<String>,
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

/// The Worker of entry `i`: each entry has its own host, since Gemini keeps one link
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

fn account_id(token: &str, pasted: bool) -> Result<String, SetupError> {
    let accounts = cf(token, "GET", "/accounts", "application/json", b"")?;
    if accounts.as_array().is_some_and(|a| a.len() > 1) {
        return Err(if pasted { "Scope the Cloudflare API token to the one account you want to use." }
            else { "You allowed several Cloudflare accounts. Sign in again and choose only the one you want to use." }.into());
    }
    Ok(accounts.as_array().and_then(|a| a.first()).and_then(|a| a["id"].as_str())
        .filter(|id| valid_account_id(id))
        .ok_or(if pasted { "This token cannot see a Cloudflare account. Create it with the permissions in the steps above." }
            else { "Cloudflare named no account for this sign-in. Sign in again and choose the account you want to use." })?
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

fn upload(token: &str, a: &Account, i: usize, secret: &str, owner: Option<&str>) -> Result<(), SetupError> {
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
    if let Some(tag) = owner { metadata["tags"] = json!([tag]); }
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
    entries: [Pending; server::BASE_ENTRIES],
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
        let owns_legacy = (0..server::BASE_ENTRIES).any(|i| {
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
        let renaming = (0..server::BASE_ENTRIES).any(|i| saved.entry(i).relay.as_ref().is_some_and(|r| r.is_legacy(i)));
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

const TAKEN: &str = "Another computer, or an earlier installation, already uses this Cloudflare account's address, and only one can. \
    To use it here, which disconnects the other one,";

/// Whether the account already runs our Workers and this PC did not set them up: replacing them
/// takes the address from the installation that did.
fn taken_elsewhere(saved: &server::Saved, a: &Account) -> bool {
    let here = saved.relay_setup.as_ref().is_some_and(|s| s.account == a.id && s.subdomain == a.subdomain)
        || (0..server::BASE_ENTRIES).any(|i| saved.entry(i).relay.as_ref().is_some_and(|r| r.origin == a.origin(i)));
    !here && (0..server::BASE_ENTRIES).any(|i| a.scripts.iter().any(|s| s["id"] == script(i)))
}

fn save_setup(state: &server::Shared, setup: &Setup) -> Result<(), String> {
    state.lock().unwrap().update_saved(|saved| saved.relay_setup = Some(setup.clone()))
}

/// The current links stay in service until all four Workers have been uploaded and enabled.
/// Record the secret before each upload and the result before the next remote step.
fn stage<E: From<String>>(setup: &mut Setup, mut apply: impl FnMut(usize, Step, &str) -> Result<(), E>,
         mut save: impl FnMut(&Setup) -> Result<(), String>) -> Result<(), E> {
    for i in 0..server::BASE_ENTRIES {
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
    let moved: [bool; server::BASE_ENTRIES] = std::array::from_fn(|i|
        g.saved.entry(i).relay.as_ref().is_none_or(|r| r.origin != a.origin(i)));
    let count = g.live.len();
    setup.published = true;
    g.update_saved(|saved| {
        if moved[0] && setup.renaming { saved.remove_legacy_cards = true; }
        if moved[0] {
            for i in server::BASE_ENTRIES..count { *saved.entry_mut(i) = server::Entry::new(); }
        }
        for (i, moved) in moved.into_iter().enumerate() {
            let entry = saved.entry_mut(i);
            // A new relay secret does not touch Gemini's grant, so an unchanged address keeps
            // its link and needs no relink (43–60 s).
            if moved { *entry = server::Entry::new(); }
            entry.relay = Some(Conf {
                origin: a.origin(i), title: entry.title(i), secret: setup.entries[i].secret.clone(),
                linked: entry.relay.as_ref().and_then(|r| r.linked.clone()), tools: entry.relay.as_ref().and_then(|r| r.tools.clone()),
                set_up_at: Some(crate::store::now()),
                set_up_version: Some(setup.version),
            });
        }
        saved.relay_setup = Some(setup.clone());
    })?;
    for i in 0..count { g.reset_relay(i); }
    if !setup.automatic {
        crate::connect::status(app, "connecting to the stable address");
        CHANGED.send_replace(());
    }
    Ok(())
}

fn remove_old<E: From<String>>(a: &Account, setup: &mut Setup, mut delete: impl FnMut(&str) -> Result<(), E>,
              mut save: impl FnMut(&Setup) -> Result<(), String>) -> Result<(), E> {
    if !setup.cleanup_legacy { return Ok(()); }
    for i in 0..server::BASE_ENTRIES {
        if setup.entries[i].removed { continue; }
        let name = legacy_script(i);
        if a.scripts.iter().any(|s| s["id"] == name) { delete(&a.path(&name))?; }
        setup.entries[i].removed = true;
        save(setup)?;
    }
    Ok(())
}

fn apply_step(token: &str, a: &Account, i: usize, step: Step, secret: &str, owner: Option<&str>) -> Result<(), SetupError> {
    match step {
        Step::Upload => upload(token, a, i, secret, owner),
        Step::Enable => cf(token, "POST", &format!("{}/subdomain", a.path(&script(i))), "application/json",
                               br#"{"enabled":true,"previews_enabled":false}"#).map(|_| ()),
    }
}

const FOREIGN: &str = "A Worker with this name already exists and does not belong to this installation.";

/// The tag of a Worker that some installation of Progravity made (`extra_owner`).
fn is_owner(tag: &Value) -> bool { tag.as_str().is_some_and(|t| t.starts_with("progravity:")) }

/// The extra Workers on the account now. Whoever sets the address up has it from then on, and these were made by the
/// installation that had it before: without them no more than four chats could ever work here.
fn extras_there(a: &Account) -> Vec<usize> {
    (server::BASE_ENTRIES..server::MAX_ENTRIES).filter(|&i| a.scripts.iter().any(|s| s["id"] == script(i)
        && s["tags"].as_array().is_some_and(|tags| tags.iter().any(is_owner)))).collect()
}

/// A name and a migration tag do not establish ownership. Tag only new Workers, tied
/// to the install's stable relay secret so even a 1.3.4 re-save can recover them.
fn extra_owner(saved: &server::Saved, a: &Account, i: usize) -> Result<Option<String>, SetupError> {
    if !(1..server::MAX_ENTRIES).contains(&i) || saved.relay_setup.is_some()
        || (0..server::BASE_ENTRIES).any(|j| saved.entry(j).relay.as_ref().is_none_or(|r| r.origin != a.origin(j))) {
        return Err("The saved account does not match the installed Workers.".into());
    }
    // Original Workers predate tags. A secondary that reported an old VERSION
    // after authenticating can be updated alone without disconnecting its parent.
    if i < server::BASE_ENTRIES { return Ok(None); }
    let base = saved.entry(0).relay.as_ref().unwrap();
    let marker = server::sha256_b64(&Zeroizing::new(format!("progravity-worker-{i}:{}", base.secret)));
    let owner = format!("progravity:{}", &marker[..22]);
    let ours = |t: &Value| t == &owner || saved.taken.contains(&i) && is_owner(t);
    if a.scripts.iter().any(|s| s["id"] == script(i) && !s["tags"].as_array().is_some_and(|tags| tags.iter().any(ours))) {
        return Err(SetupError::Local(FOREIGN.into()));
    }
    Ok(Some(owner))
}

fn deploy_extra(state: &server::Shared, a: &Account, i: usize,
                mut apply: impl FnMut(Step, &str, Option<&str>) -> Result<(), SetupError>) -> Result<Conf, SetupError> {
    let (owner, mut conf) = {
        let g = state.lock().unwrap();
        let owner = extra_owner(&g.saved, a, i)?;
        let conf = g.saved.entry(i).relay.clone().unwrap_or_else(|| Conf {
            origin: a.origin(i), secret: server::random_token(), title: server::name(i),
            linked: None, tools: None, set_up_at: None, set_up_version: None,
        });
        if conf.origin != a.origin(i) { return Err("The installed Worker has a different address.".into()); }
        (owner, conf)
    };
    // Repeating both steps after an interruption is safe. No other entry is republished.
    apply(Step::Upload, &conf.secret, owner.as_deref())?;
    apply(Step::Enable, &conf.secret, owner.as_deref())?;
    conf.set_up_at = Some(crate::store::now());
    conf.set_up_version = Some(VERSION);
    state.lock().unwrap().update_saved(|saved| saved.entry_mut(i).relay = Some(conf.clone()))?;
    Ok(conf)
}

pub async fn provision(app: &AppHandle, i: usize) -> Result<Conf, crate::startup::Reason> {
    use crate::startup::Reason;
    let guard = SETUP.read().await;
    let state = app.state::<server::Shared>().inner().clone();
    let credential = {
        let g = state.lock().unwrap();
        if g.live[i].wanted.is_none() { return Err(Reason::ConnectionStopped); }
        credential_for_update(&g.saved)?
    };
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let token = credential.token.as_str();
        let result = account(token, credential.account.clone()).and_then(|a| {
            deploy_extra(&state, &a, i, |step, secret, tag| apply_step(token, &a, i, step, secret, tag))
        });
        if let Err(error) = &result {
            log::add(format!("relay: could not prepare {}: {error}", script(i)));
            if confirmed_refusal(&credential, error, |path| cf(token, "GET", path, "application/json", b"")) {
                state.lock().unwrap().forget_relay_credential().map_err(|e| Reason::saved_state(&e))?;
                return Err(Reason::RelayTokenRefused);
            }
            if matches!(error, SetupError::Local(why) if why == FOREIGN) { return Err(Reason::RelayNameTaken); }
        }
        result.map_err(|_| Reason::RelayUpdateFailed)
    }).await.map_err(|_| Reason::RelayUpdateFailed)?;
    let _ = app.emit("relay-info", current(app));
    result
}

fn deploy(app: &AppHandle, state: &server::Shared, token: &str, a: &Account, automatic: bool) -> Result<(), SetupError> {
    let mut setup = {
        let g = state.lock().unwrap();
        if automatic && (0..server::BASE_ENTRIES).any(|i| {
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
        let result = apply_step(token, a, i, step, secret, None);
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

/// The same after a sign-in, whose access is not kept. A token that the user pasted for this account stays.
fn finish_signed_in(state: &server::Shared, result: Result<(), SetupError>, account: &str) -> Result<(), SetupError> {
    result?;
    state.lock().unwrap().update_saved(|saved| {
        saved.relay_setup = None;
        if saved.relay_credential.as_ref().is_some_and(|c| c.account != account) { saved.relay_credential = None; }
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
    set_up(app, Zeroizing::new(input.trim().to_owned()), true).await
}

/// In place of a token: the user allows it on Cloudflare's page in their browser.
#[tauri::command]
pub async fn relay_sign_in(app: AppHandle, webview: Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if setup_running() { return Err("Relay setup is already running.".into()); }
    crate::chat::check_relay_idle()?;
    let opener = app.clone();
    let token = signin::sign_in(|page| crate::api::open_link(opener, page)).await?;
    let _ = app.emit("relay-signed-in", ());
    if let Some(window) = app.get_webview_window("main") { let _ = window.set_focus(); }
    let result = set_up(app, token.clone(), false).await;
    let _ = tauri::async_runtime::spawn_blocking(move || signin::give_back(&token)).await;
    result
}

#[tauri::command]
pub fn relay_sign_in_cancel(webview: Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    signin::cancel();
    Ok(())
}

/// `keep`: a token the user pasted, which later updates of the relay use.
async fn set_up(app: AppHandle, token: Zeroizing<String>, keep: bool) -> Result<(), String> {
    let guard = SetupReservation(Some(SETUP.try_write().map_err(|_| "Relay setup is already running.")?));
    crate::chat::check_relay_idle()?;
    let state = app.state::<server::Shared>().inner().clone();
    let handle = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<(), SetupError> {
        let _guard = guard;
        state.lock().unwrap().save()?;
        let token = token.as_str();
        let a = account(token, account_id(token, keep)?)?;
        // Said once per account; setting up again after that is the answer.
        static WARNED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
        if taken_elsewhere(&state.lock().unwrap().saved, &a) && WARNED.lock().unwrap().replace(a.id.clone()).as_ref() != Some(&a.id) {
            return Err(TAKEN.into());
        }
        let result = deploy(&handle, &state, token, &a, false)
            .and_then(|()| Ok(state.lock().unwrap().update_saved(|saved| saved.taken = extras_there(&a))?));
        if keep { finish_setup(&state, result, Credential { account: a.id, token: Zeroizing::new(token.to_owned()) }) }
        else { finish_signed_in(&state, result, &a.id) }
    }).await.map_err(|e| e.to_string())?;
    let _ = app.emit("relay-info", current(&app));
    result.map_err(|e| if matches!(e, SetupError::Api { .. }) && e.auth_refusal() {
        // Refused before any Worker step, so nothing changed; a kept token stays (finish_setup runs only on success).
        if keep { "Cloudflare did not accept this token. Create one with the link above and paste it here.".into() }
        else { "Cloudflare did not let this sign-in set up the relay. Try again, or paste a token.".into() }
    } else if matches!(&e, SetupError::Local(said) if said == TAKEN) {
        format!("{TAKEN} {}", if keep { "paste the token and set it up once more." } else { "sign in once more." })
    } else { format!("{e} Choose Set up again to finish.") })
}

#[tauri::command]
pub fn relay_forget_token(app: AppHandle, webview: Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _guard = SetupReservation(Some(SETUP.try_write().map_err(|_| "Relay setup is already running.")?));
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
    use crate::startup::{self, Reason};
    let guard = SetupReservation(Some(SETUP.try_write().map_err(|_| Reason::RelayUpdateFailed)?));
    if changed.has_changed().unwrap_or(false) { return Ok(()); }
    let state = app.state::<server::Shared>().inner().clone();
    let credential = credential_for_update(&state.lock().unwrap().saved)?;
    crate::chat::check_relay_idle().map_err(|_| Reason::RelayUpdateFailed)?;
    startup::work(app, startup::connection_step(app), "Updating the stable address", 33);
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
    /// The app can offer a sign-in in place of a token (relay/signin.rs).
    pub sign_in: bool,
    pub relay_notes: Notes,
}

/// What the user should know or do about the connection, beside its state.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Notes {
    /// Another computer has linked its Progravity to this Google account.
    pub elsewhere: bool,
    /// A Worker of the user's own has a name that Progravity needs for more chats at once.
    pub name_taken: bool,
    /// How much of the free daily allowance the calls of today have used, in percent, once that is worth a word.
    pub allowance: Option<u8>,
}

pub fn current(app: &AppHandle) -> Info {
    let state = app.state::<server::Shared>();
    let g = state.lock().unwrap();
    let relay = g.saved.entry(0).relay.as_ref().map(|r| r.origin.clone());
    let renaming = g.saved.relay_setup.as_ref().is_some_and(|s| s.renaming)
        || (0..server::BASE_ENTRIES).any(|i| g.saved.entry(i).relay.as_ref().is_some_and(|r| r.is_legacy(i)));
    let outdated = g.live.iter().filter_map(|l| l.relay_version).any(|version| version != VERSION);
    let relay_notice = if renaming { Some("rename") } else if outdated { Some("update") } else { None };
    Info { relay, relay_notice, token_kept: g.saved.relay_credential.is_some(), sign_in: signin::available(),
        relay_notes: Notes { elsewhere: g.live.iter().any(|l| l.elsewhere), name_taken: g.live.iter().any(|l| l.name_taken), allowance: allowance::worth_a_word() } }
}

/// The user's answer to `Info::elsewhere`: this computer takes the account's tools back.
#[tauri::command]
pub fn relay_link_again(app: AppHandle, webview: Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    app.state::<server::Shared>().lock().unwrap().link_again();
    let _ = app.emit("relay-info", current(&app));
    Ok(())
}

/// Cloudflare's free plan gives an account 13,000 GB-s a day for Durable Objects, and one counts as 128 MB for as long
/// as a call is open in it: 28 hours a day for all entries together. Calls that wait on long commands get there.
pub(crate) mod allowance {
    use std::{collections::BTreeMap, sync::Mutex, time::{Duration, Instant}};

    const FREE: Duration = Duration::from_secs(13_000 * 1_000 / 128);
    const DAY_MS: u64 = 24 * 60 * 60 * 1_000;

    #[derive(Default)]
    pub(super) struct Used { day: u64, time: Duration, open: BTreeMap<usize, (usize, Instant)>, said: u8 }

    static USED: Mutex<Used> = Mutex::new(Used { day: 0, time: Duration::ZERO, open: BTreeMap::new(), said: 0 });

    impl Used {
        pub(super) fn opened(&mut self, entry: usize, now: Instant) { self.open.entry(entry).or_insert((0, now)).0 += 1; }
        /// Calls of one entry that overlap count once. Returns the tenth of the allowance that is reached newly.
        pub(super) fn closed(&mut self, entry: usize, now: Instant, day: u64) -> Option<u8> {
            if day != self.day { (self.day, self.time, self.said) = (day, Duration::ZERO, 0); }
            let (calls, since) = self.open.get_mut(&entry)?;
            *calls -= 1;
            if *calls == 0 { self.time += now - *since; self.open.remove(&entry); }
            let tenth = self.percent() / 10;
            (tenth > self.said).then(|| { self.said = tenth; tenth * 10 })
        }
        pub(super) fn percent(&self) -> u8 { (self.time.as_secs() * 100 / FREE.as_secs()).min(100) as u8 }
    }

    /// One call that Cloudflare keeps open.
    pub(super) struct Call(usize, tauri::AppHandle);
    impl Call {
        pub(super) fn open(entry: usize, app: tauri::AppHandle) -> Self {
            USED.lock().unwrap().opened(entry, Instant::now());
            Self(entry, app)
        }
    }
    impl Drop for Call {
        fn drop(&mut self) {
            let Some(percent) = USED.lock().unwrap().closed(self.0, Instant::now(), crate::store::now() / DAY_MS) else { return };
            crate::gemini::hollow::append_hollow_log(&format!("relay allowance_percent={percent}"));
            if percent >= 80 { let _ = tauri::Emitter::emit(&self.1, "relay-info", super::current(&self.1)); }
        }
    }

    pub(super) fn worth_a_word() -> Option<u8> {
        let used = USED.lock().unwrap();
        Some(used.percent()).filter(|p| *p >= 80 && used.day == crate::store::now() / DAY_MS)
    }

    /// When the day starts again, by the user's clock.
    pub(crate) fn starts_again() -> String {
        #[cfg(windows)]
        {
            use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTime};
            let (here, utc) = unsafe { (GetLocalTime(), GetSystemTime()) };
            let minutes = |t: &windows::Win32::Foundation::SYSTEMTIME| i32::from(t.wHour) * 60 + i32::from(t.wMinute);
            // Every time zone is a whole number of quarters away.
            let away = ((minutes(&here) - minutes(&utc)).rem_euclid(1_440) + 7) / 15 * 15 % 1_440;
            format!("{:02}:{:02}", away / 60, away % 60)
        }
        #[cfg(not(windows))]
        "00:00 UTC".into()
    }

    #[test]
    fn calls_that_overlap_count_once_and_a_new_day_starts_at_nothing() {
        let (t, s) = (Instant::now(), Duration::from_secs);
        let mut used = Used::default();
        used.opened(0, t);
        used.opened(0, t + s(10));
        assert_eq!(used.closed(0, t + s(50), 1), None);
        assert_eq!(used.closed(0, t + s(20_000), 1), Some(10), "one entry, open for 20,000 s of 101,562");
        used.opened(1, t);
        assert_eq!(used.closed(1, t + s(70_000), 1), Some(80));
        assert_eq!(used.percent(), 88);
        used.opened(1, t);
        assert_eq!((used.closed(1, t + s(5), 2), used.percent()), (None, 0));
        let local = starts_again();
        assert!(local.len() >= 5 && local.as_bytes()[2] == b':', "{local}");
    }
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

/// Answer one request from the relay with our own router (no second HTTP hop). Also says whether it is the tool list.
async fn answer(r: Request, router: axum::Router) -> Option<(String, bool)> {
    let mut b = axum::http::Request::builder().method(r.method.as_str()).uri(r.path.as_str());
    for (k, v) in &r.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    let reply = |status: u16, headers: Vec<(String, String)>, body: String| json!({ "id": r.id, "status": status, "headers": headers, "body": body }).to_string();
    let Ok(req) = b.extension(server::Relayed).body(axum::body::Body::from(r.body)) else {
        return Some((reply(400, vec![], "Bad request.".into()), false));
    };
    let res = router.oneshot(req).await.ok()?;
    let list = res.extensions().get::<server::ToolList>().is_some();
    let status = res.status().as_u16();
    let headers = res.headers().iter().filter_map(|(k, v)| Some((k.to_string(), v.to_str().ok()?.to_string()))).collect();
    let Ok(body) = axum::body::to_bytes(res.into_body(), REPLY_LIMIT).await else {
        return Some((reply(502, vec![], "The app response exceeded the relay limit.".into()), false));
    };
    Some((reply(status, headers, String::from_utf8_lossy(&body).into_owned()), list))
}

pub(crate) const REPLY_LIMIT: usize = 4 << 20;

/// What waits to go to the relay. It outlives a connection: the relay keeps the calls that were open for a moment,
/// and takes their answers from the next connection.
struct Outbox {
    send: tokio::sync::mpsc::Sender<(String, bool)>,
    outgoing: tokio::sync::mpsc::Receiver<(String, bool)>,
    /// Handed to a connection that may have broken before it left. The relay drops one that it had.
    unsure: Option<(String, bool)>,
}

impl Outbox {
    fn new() -> Self {
        let (send, outgoing) = tokio::sync::mpsc::channel(SLOTS * 2 + 8);
        Self { send, outgoing, unsure: None }
    }
}

/// A connection that nothing came from is asked with a ping, sooner while Gemini works on this entry: a call must not
/// hang in a dead one. Without an answer it counts as gone.
fn heartbeat(busy: bool) -> (Duration, Duration) {
    if busy { (Duration::from_secs(15), Duration::from_secs(20)) } else { (Duration::from_secs(30), Duration::from_secs(35)) }
}

/// Serve one connection until it drops: requests run concurrently, answers go back as they finish.
async fn serve(ws: Arc<WebSocket>, router: axum::Router, up: &tokio::sync::watch::Sender<Result<(), String>>,
               slots: &Arc<tokio::sync::Semaphore>, app: &AppHandle, i: usize, outbox: &mut Outbox) {
    let state = &*app.state::<server::Shared>();
    let (tx, mut rx) = tokio::sync::mpsc::channel(4);
    let reader = {
        let ws = ws.clone();
        std::thread::spawn(move || while let Some(m) = ws.recv() { if tx.blocking_send(m).is_err() { break; } })
    };
    let Outbox { send, outgoing, unsure } = outbox;
    let writer = async {
        loop {
            if unsure.is_none() { *unsure = outgoing.recv().await; }
            let Some((out, list)) = unsure.clone() else { break };
            let ws = ws.clone();
            if !matches!(tokio::task::spawn_blocking(move || ws.send(&out)).await, Ok(Ok(()))) { break; }
            *unsure = None;
            if list {
                state.lock().unwrap().tools_read(i, Duration::ZERO);
                // The next start of the app has to know it.
                let state = state.clone();
                tokio::task::spawn_blocking(move || {
                    if let Err(e) = state.lock().unwrap().save() { log::add(format!("relay e{}: could not save when Google read the tools: {e}", i + 1)); }
                });
            }
        }
    };
    tokio::pin!(writer);
    // A heartbeat answered by the relay without waking the Durable Object; silence
    // means the connection is dead, which TCP alone can take minutes to notice.
    let mut beat = tokio::time::interval(Duration::from_secs(5));
    beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let (mut heard, mut asked) = (Instant::now(), None::<Instant>);
    // Why it ended, as a fixed word: the relay's close code, a lost connection, a send that failed.
    let why = loop {
        tokio::select! {
            biased;
            _ = up.closed() => {
                // On purpose: the relay need not wait for this app to come back.
                let ws = ws.clone();
                let _ = tokio::time::timeout(Duration::from_secs(1), tokio::task::spawn_blocking(move || ws.send("bye"))).await;
                break "app";
            }
            _ = &mut writer => break "send_failed",
            m = rx.recv() => {
                let Some(m) = m else { break ws.ended() };
                (heard, asked) = (Instant::now(), None);
                if m == "pong" { continue; }
                let Ok(request) = serde_json::from_str::<Request>(&m) else { continue };
                let Ok(slot) = slots.clone().try_acquire_owned() else {
                    state.lock().unwrap().record_status(i, 503);
                    let busy = json!({ "id": request.id, "status": 503, "body": "App busy." }).to_string();
                    match send.try_send((busy, false)) {
                        Ok(()) => {}
                        Err(tokio::sync::mpsc::error::TrySendError::Full(msg)) => {
                            let send = send.clone();
                            tokio::spawn(async move { let _ = send.send(msg).await; });
                        }
                        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break "send_failed",
                    }
                    continue;
                };
                let (send, router, call) = (send.clone(), router.clone(), allowance::Call::open(i, app.clone()));
                tokio::spawn(async move {
                    let _call = call;
                    if let Some(out) = answer(request, router).await {
                        let _ = send.send(out).await;
                    }
                    drop(slot);
                });
            }
            _ = beat.tick() => {
                let (every, within) = heartbeat(crate::chat::entry_runs(i));
                if let Some(asked) = asked {
                    if asked.elapsed() < within { continue; }
                    append_hollow_log(&format!("relay e{} heartbeat_timeout", i + 1));
                    break "heartbeat_timeout";
                }
                if heard.elapsed() < every { continue; }
                asked = Some(Instant::now());
                match send.try_send(("ping".into(), false)) {
                    Ok(()) | Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {}
                    Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => break "send_failed",
                }
            }
        }
    };
    // Invalidate readiness before waiting for WinHTTP's pending I/O to unwind. A drop is no failure yet: Cloudflare
    // closed one of four links about every 45 minutes (52 times in 2026-12-24 to 28), and it was back in about
    // 3 seconds. Until then the tools say they connect; a reconnect that fails gives its own reason (`keep`).
    let _ = up.send_replace(Err(CONNECTING.into()));
    append_hollow_log(&format!("relay e{} drop why={why}", i + 1));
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
    if error == "the relay answered 429" && publishing(set_up_at, now) {
        return (PUBLISHING.into(), true);
    }
    if error != "the relay answered 403" { return (error, false); }
    if publishing(set_up_at, now) {
        (PUBLISHING.into(), true)
    } else {
        (SETUP_AGAIN.into(), false)
    }
}

fn retry_delay(seconds: u64, handshake: Duration) -> Duration {
    Duration::from_secs(seconds).saturating_sub(handshake).max(Duration::from_secs(1))
}

// Never log the raw transport error. Only these fixed categories leave the connection loop.
fn failure_kind(error: &str) -> &'static str {
    match error {
        PUBLISHING => "publishing",
        SETUP_AGAIN => "refused",
        "dns" => "dns",
        "timeout" => "timeout",
        "tls" => "tls",
        "unreachable" => "unreachable",
        "disconnected" => "disconnected",
        _ => match error.strip_prefix("the relay answered ").and_then(|s| s.parse::<u16>().ok()) {
            Some(407) => "proxy_auth",
            Some(429) => "rate_limited",
            Some(500..=599) => "http_5xx",
            Some(200..=499) => "upgrade_rejected",
            _ => "unavailable",
        }
    }
}

/// Cloudflare answered in place of our Worker, or could not run it.
pub(crate) fn refused_by_cloudflare(error: &str) -> bool { matches!(failure_kind(error), "rate_limited" | "http_5xx") }

/// Keep this install connected to its relay, forever. `up`: Ok while Gemini can reach us, else
/// why not.
pub async fn keep(app: AppHandle, i: usize, conf: Conf, router: axum::Router, up: Arc<tokio::sync::watch::Sender<Result<(), String>>>,
                  slots: Arc<tokio::sync::Semaphore>) {
    let host = conf.origin.trim_start_matches("https://").to_string();
    let entry = i + 1;
    let mut retry = crate::startup::retries(&app, crate::startup::Step::Tools);
    let (mut pause, mut last_err) = (1u64, String::new());
    let mut outbox = Outbox::new();
    loop {
        if up.is_closed() { return; }
        retry.borrow_and_update();
        let (h, s) = (host.clone(), conf.secret.clone());
        let t0 = Instant::now();
        append_hollow_log(&format!("relay e{entry} connect"));
        let ws = tokio::task::spawn_blocking(move || WebSocket::connect(&h, "/connect", &format!("Authorization: Bearer {s}\r\n")))
            .await.unwrap_or_else(|e| Err(e.to_string()));
        if up.is_closed() { return; }
        let mut handshake = Duration::ZERO;
        match ws {
            Ok(ws) => {
                let version = ws.relay_version.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0);
                append_hollow_log(&format!("relay e{entry} socket version={version} ms={}", t0.elapsed().as_millis()));
                let changed = {
                    let state = app.state::<server::Shared>();
                    let mut g = state.lock().unwrap();
                    g.saved.entry(i).relay.as_ref().is_some_and(|r| r.origin == conf.origin && r.secret == conf.secret)
                        && g.live[i].relay_version.replace(version) != Some(version)
                };
                if changed { let _ = app.emit("relay-info", current(&app)); }
                if version != VERSION {
                    let publishing = publishing(conf.published_at(), crate::store::now());
                    append_hollow_log(&format!("relay e{entry} drop outdated publishing={publishing}"));
                    let _ = up.send_replace(Err(if publishing { PUBLISHING } else { OUTDATED }.into()));
                    let _ = tokio::task::spawn_blocking(move || ws.shutdown()).await;
                    if !publishing {
                        up.closed().await;
                        return;
                    }
                    (pause, last_err) = (4, PUBLISHING.into());
                } else {
                    (pause, last_err) = (1, String::new());
                    append_hollow_log(&format!("relay e{entry} up"));
                    let _ = up.send_replace(Ok(()));
                    let stood = Instant::now();
                    serve(Arc::new(ws), router.clone(), &up, &slots, &app, i, &mut outbox).await;
                    if up.is_closed() { return; }
                    // Cloudflare broke off a good connection: the relay holds the open calls, so come back at once.
                    if stood.elapsed() >= Duration::from_secs(10) { continue; }
                }
            }
            Err(e) => {
                let (why, publishing) = connect_error(e, conf.published_at(), crate::store::now());
                let code = failure_kind(&why);
                let elapsed = t0.elapsed();
                if matches!(code, "dns" | "timeout" | "unreachable" | "disconnected") {
                    handshake = elapsed;
                }
                append_hollow_log(&format!("relay e{entry} failed={code} ms={}", elapsed.as_millis()));
                if publishing {
                    // Stay well under worker.js's 20/min failed-signin limit while publishing propagates.
                    pause = 4;
                }
                // Retry clears the failure in the UI, so even an identical result must wake it.
                let _ = up.send_replace(Err(why.clone()));
                if why != last_err {
                    log::add(format!("relay e{entry}: cannot connect: {code}"));
                    last_err = why;
                }
            }
        }
        tokio::select! {
            _ = up.closed() => return,
            Ok(()) = retry.changed() => {},
            _ = tokio::time::sleep(retry_delay(pause, handshake)) => {}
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
    fn demand_grows_one_worker_at_a_time_and_never_takes_an_unowned_name() {
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("connection.json");
        let state = server::load(path.clone()).unwrap();
        let mut a = Account { id: "a".repeat(32), subdomain: "example".into(), scripts: vec![] };
        {
            let mut g = state.lock().unwrap();
            for i in 0..4 {
                g.saved.entry_mut(i).relay = Some(Conf {
                    origin: a.origin(i), secret: format!("test-{i}"), linked: None, tools: None,
                    title: server::name(i), set_up_at: None, set_up_version: None,
                });
            }
            assert_eq!(g.capacity(), (0, 4));
            assert_eq!(g.request_free(&[4]), None, "no credential");
            g.saved.relay_credential = Some(Credential { account: a.id.clone(), token: Zeroizing::new("test".into()) });
            assert_eq!(g.capacity(), (0, 16));
            assert_eq!(g.request_free(&[2, 4]), Some(2));
            assert_eq!(g.live.len(), 4);
            assert_eq!(g.request_free(&[4, 5]), Some(4));
            assert_eq!(g.live.len(), 5);
            assert_eq!(g.request_free(&[4, 5]), Some(4));
        }
        assert_eq!((script(4), script(15)), ("progravity-5".into(), "progravity-16".into()));
        let mut tag = String::new();
        assert!(deploy_extra(&state, &a, 4, |step, _, owner| {
            tag = owner.unwrap().to_string();
            if step == Step::Enable { return Err("interrupted".into()); }
            Ok(())
        }).is_err());
        assert!(state.lock().unwrap().saved.entry(4).relay.is_none());
        a.scripts.push(json!({"id":script(4),"migration_tag":"v1"}));
        assert!(deploy_extra(&state, &a, 4, |_, _, _| panic!("unexpected upload")).is_err());
        a.scripts[0]["tags"] = json!([tag]);
        let mut steps = vec![];
        assert!(deploy_extra(&state, &a, 4, |step, _, _| { steps.push(step); Ok(()) }).is_ok());
        assert_eq!(steps, [Step::Upload, Step::Enable]);
        let reloaded = server::load(path).unwrap();
        let mut g = reloaded.lock().unwrap();
        assert_eq!(g.saved.entry(4).relay.as_ref().unwrap().set_up_version, Some(VERSION));
        assert_eq!(g.saved.entry(0).relay.as_ref().unwrap().secret, "test-0");
        g.save_link(4, Some(format!("{}/mcp", a.origin(4)))).unwrap();
        assert_eq!(g.request_free(&[1, 4, 5]), Some(4), "reopen a linked socket before a new link");
        for i in 5..16 { assert_eq!(g.request_free(&[i]), Some(i)); }
        assert_eq!(g.request_free(&[16]), None);
        assert_eq!(g.live.len(), 16);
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
                origin: origin.into(), secret: "test-secret".into(), linked: None, tools: None,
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
    fn workers_this_pc_did_not_set_up_belong_to_another_installation() {
        let dir = crate::test_dir::test_dir();
        let state = server::load(dir.path().join("connection.json")).unwrap();
        let mut saved = state.lock().unwrap().saved.clone();
        let account = |scripts: &[String]| Account { id: "1".repeat(32), subdomain: "example".into(), scripts: scripts.iter().map(|s| json!({ "id": s })).collect() };
        assert!(!taken_elsewhere(&saved, &account(&["my-own-worker".into()])), "a new address is free");
        let extras = Account { scripts: vec![json!({ "id": script(4), "tags": ["progravity:of-another-one"] }), json!({ "id": script(5), "tags": ["mine"] }), json!({ "id": script(6) })], ..account(&[]) };
        assert_eq!(extras_there(&extras), [4], "a Worker of the user's own stays theirs");
        let used = account(&[script(2)]);
        assert!(taken_elsewhere(&saved, &used));
        // This PC's own setup, begun or finished, is no other installation.
        saved.relay_setup = Some(Setup::resume(&saved, &used, false).unwrap());
        assert!(!taken_elsewhere(&saved, &used));
        saved.relay_setup = None;
        let conf = |origin: String| Conf { origin, secret: "s".into(), linked: None, tools: None, title: String::new(), set_up_at: None, set_up_version: None };
        saved.entry_mut(0).relay = Some(conf(used.origin(0)));
        assert!(!taken_elsewhere(&saved, &used));
        saved.entry_mut(0).relay = Some(conf("https://progravity.other.workers.dev".into()));
        assert!(taken_elsewhere(&saved, &used), "moving to an account another PC uses");
    }

    #[test]
    fn slow_handshakes_count_toward_backoff_without_a_tight_loop() {
        assert_eq!(retry_delay(30, Duration::from_secs(18)), Duration::from_secs(12));
        assert_eq!(retry_delay(30, Duration::from_secs(60)), Duration::from_secs(1));
        assert_eq!(retry_delay(30, Duration::ZERO), Duration::from_secs(30));
        assert_eq!(retry_delay(1, Duration::from_secs(2)), Duration::from_secs(1));
    }

    #[test]
    fn relay_diagnostics_only_keep_known_codes() {
        assert_eq!(failure_kind("the relay answered 503"), "http_5xx");
        assert_eq!(failure_kind("the relay answered 407"), "proxy_auth");
        assert_eq!(failure_kind("the relay answered 503 private"), "unavailable");
        assert_eq!(failure_kind("dns"), "dns");
        assert_eq!(failure_kind("private"), "unavailable");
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
        let conf = |version| Conf { origin: String::new(), secret: String::new(), linked: None, tools: None, title: String::new(),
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

/// The app's side of the relay (`keep` and `serve`) against a local fake relay that speaks the
/// Worker's `/connect` protocol (`relay/worker.js`): the Bearer secret, the version header,
/// text frames, `ping`/`pong`. Each platform uses its shipping client.
#[cfg(test)]
mod fake_relay {
    use super::*;
    use futures_util::{SinkExt, StreamExt};
    use std::{collections::VecDeque, sync::Mutex};
    use tokio::sync::mpsc;
    use tokio_tungstenite::tungstenite::{handshake::server as handshake, http, Message};

    const SECRET: &str = "test-secret-for-the-fake-relay";
    const ENTRY: usize = 3;

    /// What the fake relay does with one connection attempt.
    #[derive(Clone, Copy)]
    enum Plan {
        /// Refuse the upgrade with this HTTP status.
        Refuse(u16),
        /// Accept it and report this `RELAY_VERSION`.
        Serve(u32),
    }

    /// One accepted connection, driven by the test.
    struct Conn {
        to_app: mpsc::UnboundedSender<Message>,
        from_app: mpsc::UnboundedReceiver<String>,
    }

    impl Conn {
        fn request(&self, id: &str, method: &str, path: &str, headers: &[(&str, &str)]) {
            let headers: Vec<(String, String)> = headers.iter().map(|(k, v)| ((*k).into(), (*v).into())).collect();
            let r = json!({ "id": id, "method": method, "path": path, "headers": headers, "body": "" });
            // After the connection ended, nothing is delivered (the test then sees no answer).
            let _ = self.to_app.send(Message::Text(r.to_string().into()));
        }
        /// The app's next answer (pings are answered by the relay and skipped).
        async fn answer(&mut self) -> Option<Value> {
            loop {
                let m = tokio::time::timeout(Duration::from_secs(5), self.from_app.recv()).await.ok()??;
                if m != "ping" { return serde_json::from_str(&m).ok(); }
            }
        }
        /// The relay closes the connection, as when Cloudflare drops it.
        fn drop_connection(self) {
            let _ = self.to_app.send(Message::Close(None));
        }
    }

    struct Fake {
        host: String,
        attempts: Arc<Mutex<Vec<Instant>>>,
        conns: mpsc::UnboundedReceiver<Conn>,
        /// Set when an accepted connection ended (the app or the relay closed it).
        ended: Arc<tokio::sync::Notify>,
    }

    impl Fake {
        /// A relay that follows `plans` in order, then `then` for every later attempt.
        async fn start(plans: Vec<Plan>, then: Plan) -> Fake {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let host = listener.local_addr().unwrap().to_string();
            let attempts = Arc::new(Mutex::new(Vec::new()));
            let (conn_tx, conns) = mpsc::unbounded_channel();
            let ended = Arc::new(tokio::sync::Notify::new());
            let plans = Arc::new(Mutex::new(VecDeque::from(plans)));
            let (seen, ended_bg) = (attempts.clone(), ended.clone());
            tokio::spawn(async move {
                while let Ok((stream, _)) = listener.accept().await {
                    seen.lock().unwrap().push(Instant::now());
                    let plan = plans.lock().unwrap().pop_front().unwrap_or(then);
                    let (conn_tx, ended) = (conn_tx.clone(), ended_bg.clone());
                    tokio::spawn(async move {
                        let check = |req: &handshake::Request, mut res: handshake::Response| {
                            let refuse = |status: u16| {
                                let mut e = handshake::ErrorResponse::new(Some("Forbidden.".into()));
                                *e.status_mut() = http::StatusCode::from_u16(status).unwrap();
                                e
                            };
                            // As the Worker: only `/connect`, only with this install's secret.
                            let bearer = req.headers().get("authorization").and_then(|v| v.to_str().ok());
                            if req.uri().path() != "/connect" || bearer != Some(&format!("Bearer {SECRET}")) {
                                return Err(refuse(403));
                            }
                            match plan {
                                Plan::Refuse(status) => Err(refuse(status)),
                                Plan::Serve(version) => {
                                    res.headers_mut().insert("X-Progravity-Relay-Version", version.to_string().parse().unwrap());
                                    Ok(res)
                                }
                            }
                        };
                        let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, check).await else { return };
                        let (mut write, mut read) = ws.split();
                        let (to_app, mut outgoing) = mpsc::unbounded_channel::<Message>();
                        let (incoming, from_app) = mpsc::unbounded_channel();
                        let _ = conn_tx.send(Conn { to_app: to_app.clone(), from_app });
                        loop {
                            tokio::select! {
                                m = outgoing.recv() => {
                                    let Some(m) = m else { break };
                                    let close = matches!(m, Message::Close(_));
                                    if write.send(m).await.is_err() || close { break; }
                                }
                                m = read.next() => match m {
                                    Some(Ok(Message::Text(t))) => {
                                        // The Worker's automatic answer to the heartbeat.
                                        if t.as_str() == "ping" { let _ = to_app.send(Message::Text("pong".into())); }
                                        let _ = incoming.send(t.to_string());
                                    }
                                    Some(Ok(Message::Ping(_) | Message::Pong(_) | Message::Binary(_) | Message::Frame(_))) => {}
                                    Some(Ok(Message::Close(_)) | Err(_)) | None => break,
                                },
                            }
                        }
                        ended.notify_one();
                    });
                }
            });
            Fake { host, attempts, conns, ended }
        }

        fn conf(&self) -> Conf {
            Conf { origin: format!("https://{}", self.host), secret: SECRET.into(), linked: None, tools: None, title: String::new(),
                   set_up_at: None, set_up_version: None }
        }

        fn attempts(&self) -> usize { self.attempts.lock().unwrap().len() }

        async fn next_conn(&mut self) -> Conn {
            tokio::time::timeout(Duration::from_secs(10), self.conns.recv()).await.expect("the app connects").unwrap()
        }
    }

    /// Runs `keep` for the fake relay; dropping the returned receiver stops it.
    fn keep_with(conf: Conf, router: axum::Router) -> (tokio::sync::watch::Receiver<Result<(), String>>, tokio::task::JoinHandle<()>) {
        let (tx, rx) = tokio::sync::watch::channel(Err(CONNECTING.to_string()));
        let slots = Arc::new(tokio::sync::Semaphore::new(SLOTS));
        let task = tokio::spawn(keep(crate::gemini::sim::app(), ENTRY, conf, router, Arc::new(tx), slots));
        (rx, task)
    }

    async fn until(up: &mut tokio::sync::watch::Receiver<Result<(), String>>, want: impl Fn(&Result<(), String>) -> bool) -> Result<(), String> {
        tokio::time::timeout(Duration::from_secs(10), up.wait_for(|v| want(v))).await.expect("the state the test waits for").unwrap().clone()
    }

    fn routes() -> axum::Router {
        use axum::routing::get;
        axum::Router::new()
            .route("/fast", get(|| async { "fast" }))
            .route("/slow", get(std::future::pending::<&'static str>))
    }

    async fn stop(up: tokio::sync::watch::Receiver<Result<(), String>>, task: tokio::task::JoinHandle<()>) {
        drop(up);
        tokio::time::timeout(Duration::from_secs(10), task).await.expect("keep stops when nobody listens").unwrap();
    }

    /// The Worker keeps the calls that were open and takes their answers from the next connection.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_answer_that_is_ready_after_a_drop_goes_over_the_next_connection() {
        let mut fake = Fake::start(vec![], Plan::Serve(VERSION)).await;
        let ready = Arc::new(tokio::sync::Notify::new());
        let wait = ready.clone();
        let (mut up, task) = keep_with(fake.conf(), routes().route("/build", axum::routing::get(move || async move { wait.notified().await; "built" })));
        let first = fake.next_conn().await;
        let _ = until(&mut up, Result::is_ok).await;
        first.request("1", "GET", "/build", &[]);
        tokio::time::sleep(Duration::from_millis(100)).await;
        first.drop_connection();
        let _ = until(&mut up, Result::is_err).await;
        ready.notify_one();
        let answer = fake.next_conn().await.answer().await.unwrap();
        assert_eq!((answer["id"].as_str(), answer["body"].as_str()), (Some("1"), Some("built")));
        stop(up, task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_dropped_connection_reconnects_after_the_backoff_and_serves_again() {
        let mut fake = Fake::start(vec![], Plan::Serve(VERSION)).await;
        let (mut up, task) = keep_with(fake.conf(), routes());
        let mut first = fake.next_conn().await;
        let _ = until(&mut up, Result::is_ok).await;
        first.request("1", "GET", "/fast", &[]);
        let answer = first.answer().await.unwrap();
        assert_eq!((answer["id"].as_str(), answer["status"].as_u64(), answer["body"].as_str()), (Some("1"), Some(200), Some("fast")));

        let dropped = Instant::now();
        first.drop_connection();
        assert_eq!(until(&mut up, Result::is_err).await, Err(CONNECTING.into()), "a drop reconnects before it counts as a failure");
        let mut second = fake.next_conn().await;
        let waited = dropped.elapsed();
        assert!(waited >= Duration::from_millis(900), "the existing backoff (1 s) before reconnecting, not {waited:?}");
        let _ = until(&mut up, Result::is_ok).await;
        second.request("2", "GET", "/fast", &[]);
        assert_eq!(second.answer().await.unwrap()["status"], 200, "it serves again");
        assert_eq!(fake.attempts(), 2);
        stop(up, task).await;
    }

    /// Live 2026-12-30: on a slow line the message left before Google had the list, and its reply had no tools.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_tool_list_is_read_once_its_answer_has_left() {
        let dir = crate::test_dir::test_dir();
        let own = server::load(dir.path().join("connection.json")).unwrap();
        let bearer = format!("Bearer {}", server::test_access(&own, ENTRY));
        let list = |router: axum::Router, relayed: bool| {
            let mut r = axum::http::Request::builder().method("POST").uri("/mcp").header("authorization", bearer.as_str())
                .header("content-type", "application/json");
            if relayed { r = r.extension(server::Relayed); }
            router.oneshot(r.body(axum::body::Body::from(json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string())).unwrap())
        };
        let read = |state: &server::Shared| state.lock().unwrap().tools_read_within(ENTRY, Duration::from_secs(5));
        own.lock().unwrap().read_tools_ago(ENTRY, Duration::from_secs(301));
        let answer = list(server::router(own.clone(), ENTRY), true).await.unwrap();
        assert!(answer.extensions().get::<server::ToolList>().is_some() && !read(&own), "it still has to leave");
        list(server::router(own.clone(), ENTRY), false).await.unwrap();
        assert!(read(&own), "the quick tunnel takes it as it is made");

        let app = crate::gemini::sim::app();
        let state = app.state::<server::Shared>().inner().clone();
        state.lock().unwrap().read_tools_ago(ENTRY, Duration::from_secs(301));
        let router = axum::Router::new().route("/list", axum::routing::get(|| async { (axum::Extension(server::ToolList), "tools") }))
            .merge(routes());
        let mut fake = Fake::start(vec![], Plan::Serve(VERSION)).await;
        let (mut up, task) = keep_with(fake.conf(), router);
        let mut conn = fake.next_conn().await;
        let _ = until(&mut up, Result::is_ok).await;
        conn.request("1", "GET", "/fast", &[]);
        conn.answer().await.unwrap();
        assert!(!read(&state), "another answer says nothing of the list");
        conn.request("2", "GET", "/list", &[]);
        conn.answer().await.unwrap();
        tokio::time::timeout(Duration::from_secs(5), async { while !read(&state) { tokio::time::sleep(Duration::from_millis(10)).await; } })
            .await.expect("noted right after the answer left");
        stop(up, task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_persistent_403_ends_in_the_setup_again_reason_and_retries_at_the_backoff_pace() {
        let fake = Fake::start(vec![], Plan::Refuse(403)).await;
        let (mut up, task) = keep_with(fake.conf(), routes());
        let reason = until(&mut up, |v| v.as_ref().is_err_and(|e| e == SETUP_AGAIN)).await;
        assert_eq!(crate::relay_problem(&reason.unwrap_err()), Some(crate::startup::Reason::RelayRefused));
        tokio::time::sleep(Duration::from_millis(4500)).await;
        let attempts = fake.attempts.lock().unwrap().clone();
        // Pauses of 1, 2 and 4 seconds: three or four attempts in 4.5 s, never a tight loop.
        assert!((3..=4).contains(&attempts.len()), "{} attempts", attempts.len());
        for pair in attempts.windows(2) {
            assert!(pair[1] - pair[0] >= Duration::from_millis(900), "attempts {:?} apart", pair[1] - pair[0]);
        }
        assert_eq!(*up.borrow(), Err(SETUP_AGAIN.into()), "still the same reason");
        stop(up, task).await;

        // A wrong secret is the same refusal (the Worker answers 403).
        let fake = Fake::start(vec![], Plan::Serve(VERSION)).await;
        let (mut up, task) = keep_with(Conf { secret: "another-secret".into(), ..fake.conf() }, routes());
        let _ = until(&mut up, |v| v.as_ref().is_err_and(|e| e == SETUP_AGAIN)).await;
        stop(up, task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_403_while_cloudflare_publishes_retries_every_four_seconds() {
        let mut fake = Fake::start(vec![Plan::Refuse(403), Plan::Refuse(403)], Plan::Serve(VERSION)).await;
        let conf = Conf { set_up_at: Some(crate::store::now()), set_up_version: Some(VERSION), ..fake.conf() };
        let (mut up, task) = keep_with(conf, routes());
        let _ = until(&mut up, |v| v.as_ref().is_err_and(|e| e == PUBLISHING)).await;
        fake.next_conn().await;
        let _ = until(&mut up, Result::is_ok).await;
        let attempts = fake.attempts.lock().unwrap().clone();
        assert_eq!(attempts.len(), 3);
        // Well under the Worker's 20 failed sign-ins a minute, and not the growing backoff (4 then 8 s).
        let gaps = [attempts[1] - attempts[0], attempts[2] - attempts[1]];
        assert!(gaps.iter().all(|gap| (Duration::from_millis(3500)..Duration::from_millis(6000)).contains(gap)), "attempts {gaps:?} apart");
        stop(up, task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_relayed_401_for_the_current_grant_starts_the_relink() {
        let dir = crate::test_dir::test_dir();
        let state = server::load(dir.path().join("connection.json")).unwrap();
        let expired = state.lock().unwrap().expired_current_token(ENTRY);
        let repair = state.lock().unwrap().live[ENTRY].repair.subscribe();
        let mut fake = Fake::start(vec![], Plan::Serve(VERSION)).await;
        let (mut up, task) = keep_with(fake.conf(), server::router(state.clone(), ENTRY));
        let mut conn = fake.next_conn().await;
        let _ = until(&mut up, Result::is_ok).await;

        conn.request("1", "POST", "/mcp", &[("authorization", "Bearer not-a-token"), ("content-type", "application/json")]);
        assert_eq!(conn.answer().await.unwrap()["status"], 401);
        assert!(!*repair.borrow(), "an unknown token is only refused");
        let bearer = format!("Bearer {expired}");
        conn.request("2", "POST", "/mcp", &[("authorization", bearer.as_str()), ("content-type", "application/json")]);
        let answer = conn.answer().await.unwrap();
        assert_eq!(answer["status"], 401);
        assert!(answer["headers"].to_string().contains("invalid_token"), "Google is asked to sign in again");
        assert!(*repair.borrow(), "the expired token of the current grant starts the re-link");
        // The Worker asks about an unknown credential without the body (worker.js): a valid one gets
        // past the check and fails on the empty body.
        let bearer = format!("Bearer {}", server::test_access(&state, ENTRY));
        conn.request("3", "POST", "/mcp", &[("authorization", bearer.as_str()), ("content-type", "application/json")]);
        assert_eq!(conn.answer().await.unwrap()["status"], 200);
        stop(up, task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn another_relay_version_closes_the_connection_and_serves_nothing() {
        let mut fake = Fake::start(vec![], Plan::Serve(VERSION - 1)).await;
        let (mut up, task) = keep_with(fake.conf(), routes());
        let mut conn = fake.next_conn().await;
        let _ = until(&mut up, |v| v.as_ref().is_err_and(|e| e == OUTDATED)).await;
        tokio::time::timeout(Duration::from_secs(5), fake.ended.notified()).await.expect("the app closes the connection");
        conn.request("1", "GET", "/fast", &[]);
        assert!(conn.answer().await.is_none(), "nothing is served");
        tokio::time::sleep(Duration::from_millis(2500)).await;
        assert_eq!(fake.attempts(), 1, "no reconnect: the relay needs an update");
        assert!(!task.is_finished(), "it waits for the update, which restarts it");
        stop(up, task).await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_stalled_request_does_not_block_other_calls() {
        let mut fake = Fake::start(vec![], Plan::Serve(VERSION)).await;
        let (mut up, task) = keep_with(fake.conf(), routes());
        let mut conn = fake.next_conn().await;
        let _ = until(&mut up, Result::is_ok).await;
        conn.request("slow", "GET", "/slow", &[]);
        for i in 0..3 {
            let id = format!("fast{i}");
            conn.request(&id, "GET", "/fast", &[]);
            let answer = tokio::time::timeout(Duration::from_secs(2), conn.answer()).await.expect("answered while /slow waits").unwrap();
            assert_eq!(answer["id"], id.as_str());
        }
        stop(up, task).await;
    }
}

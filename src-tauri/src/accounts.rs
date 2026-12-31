use crate::{chat, gemini, relay, server, startup, store};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, Webview};
use tokio::sync::{mpsc, oneshot};

pub const DEFAULT: &str = "default";
pub static WINDOW_CHANGE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub label: String,
    pub profile: Option<[u8; 16]>,
    pub google_name: Option<String>,
    pub google_email: Option<String>,
    pub created_at: u64,
    pub last_used_at: u64,
    #[serde(default)]
    pub usage: Value,
    #[serde(default)]
    pub linked: bool,
    #[serde(default)]
    usage_at: u64,
    #[serde(default)]
    limit: Option<Limit>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Limit {
    model: Option<String>,
    until: u64,
}

impl Default for Account {
    fn default() -> Self {
        Self { id: DEFAULT.into(), label: "Account 1".into(), profile: None, google_name: None,
            google_email: None, created_at: 0, last_used_at: 0, usage: Value::Null, linked: false, usage_at: 0, limit: None }
    }
}

pub fn profile_id(profile: [u8; 16]) -> String {
    profile.iter().map(|b| format!("{b:02x}")).collect()
}

impl Account {
    pub fn new(number: usize) -> Self {
        let mut profile = [0; 16];
        getrandom::fill(&mut profile).expect("os random");
        profile[6] = (profile[6] & 0x0f) | 0x40;
        profile[8] = (profile[8] & 0x3f) | 0x80;
        let now = store::now();
        Self { id: profile_id(profile), label: format!("Account {number}"), profile: Some(profile),
            created_at: now, last_used_at: now, ..Self::default() }
    }

    pub fn valid(&self) -> bool {
        let valid_id = match self.profile {
            None => self.id == DEFAULT,
            Some(p) => self.id == profile_id(p) && p[6] >> 4 == 4 && p[8] >> 6 == 2,
        };
        valid_id && !self.label.trim().is_empty() && self.label.len() <= 128
    }
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    active_id: String,
    accounts: Vec<Value>,
}

pub fn snapshot(app: &AppHandle) -> Snapshot {
    let state = app.state::<server::Shared>();
    let g = state.lock().unwrap();
    let mut accounts: Vec<_> = g.saved.accounts().cloned().collect();
    accounts.sort_by_key(|a| (a.created_at, a.label.clone()));
    let now = store::now();
    let accounts = accounts.into_iter().map(|a| serde_json::json!({
        "id": a.id, "label": a.label, "googleName": a.google_name, "googleEmail": a.google_email,
        "createdAt": a.created_at, "lastUsedAt": a.last_used_at, "usage": if usage_current(&a, "current", now) { &a.usage } else { &Value::Null }, "linked": a.linked,
    })).collect();
    Snapshot { active_id: g.saved.account.id.clone(), accounts }
}

pub fn emit(app: &AppHandle) {
    let _ = app.emit_to("main", "accounts", snapshot(app));
}

#[tauri::command]
pub fn accounts_get(app: AppHandle, webview: Webview) -> Result<Snapshot, String> {
    crate::attach::main_only(&webview)?;
    Ok(snapshot(&app))
}

/// Every account's id, the active one included.
pub fn ids(app: &AppHandle) -> Vec<String> {
    app.state::<server::Shared>().lock().unwrap().saved.accounts().map(|a| a.id.clone()).collect()
}

pub fn active_id(app: &AppHandle) -> String {
    app.state::<server::Shared>().lock().unwrap().saved.account.id.clone()
}

#[cfg(windows)]
pub(crate) fn active_label(app: &AppHandle) -> String {
    app.state::<server::Shared>().lock().unwrap().saved.account.label.clone()
}

pub fn profile(app: &AppHandle) -> Option<[u8; 16]> {
    app.state::<server::Shared>().lock().unwrap().saved.account.profile
}

pub fn needs_sign_in(app: &AppHandle) -> bool {
    let state = app.state::<server::Shared>();
    let g = state.lock().unwrap();
    g.saved.account.profile.is_some() && g.saved.account.google_email.is_none()
}

pub enum Change {
    Add,
    Switch(String),
    Remove(String),
}

pub struct Request {
    change: Change,
    _reservation: chat::Restart,
    done: oneshot::Sender<Result<(), String>>,
}

pub struct Requests(pub mpsc::Sender<Request>);

pub(crate) static PROFILE_OPERATION: tokio::sync::RwLock<()> = tokio::sync::RwLock::const_new(());

async fn request(app: &AppHandle, change: Change, continuing: Option<u64>) -> Result<(), String> {
    let reservation = chat::reserve_account_change(continuing)?;
    let (done, result) = oneshot::channel();
    app.state::<Requests>().0.send(Request { change, _reservation: reservation, done }).await
        .map_err(|_| "The Gemini connection has stopped.".to_string())?;
    result.await.map_err(|_| "The Gemini connection has stopped.".to_string())?
}

#[tauri::command]
pub async fn account_add(app: AppHandle, webview: Webview) -> Result<Snapshot, String> {
    crate::attach::main_only(&webview)?;
    request(&app, Change::Add, None).await?;
    Ok(snapshot(&app))
}

#[tauri::command]
pub async fn account_switch(app: AppHandle, webview: Webview, id: String) -> Result<Snapshot, String> {
    crate::attach::main_only(&webview)?;
    if active_id(&app) != id { request(&app, Change::Switch(id), None).await?; }
    Ok(snapshot(&app))
}

/// Switch the active account from the debug bridge (`/experiment account_switch`).
#[cfg(debug_assertions)]
pub(crate) async fn switch(app: &AppHandle, id: String) -> Result<(), String> {
    if active_id(app) != id { request(app, Change::Switch(id), None).await?; }
    Ok(())
}

#[tauri::command]
pub async fn account_remove(app: AppHandle, webview: Webview, id: String) -> Result<Snapshot, String> {
    crate::attach::main_only(&webview)?;
    request(&app, Change::Remove(id), None).await?;
    Ok(snapshot(&app))
}

/// The connection task calls this after its previous account's linking and transport have stopped.
pub async fn apply(app: &AppHandle, conn: &server::Shared, request: Request) {
    let Request { change, _reservation, done } = request;
    crate::connect::status(app, "updating Google accounts");
    let _profile = PROFILE_OPERATION.write().await;
    let result = apply_change(app, conn, change).await;
    drop(_reservation);
    let _ = done.send(result);
}

async fn apply_change(app: &AppHandle, conn: &server::Shared, change: Change) -> Result<(), String> {
    if relay::setup_running() { return Err("Wait for the stable address setup to finish.".into()); }
    if let Change::Remove(id) = change {
        #[cfg(harness)]
        let _harness = crate::harness::reserve_account_removal(app, &id, crate::api::developer()).await?;
        let (profile, is_active) = {
            let g = conn.lock().unwrap();
            let found = g.saved.accounts().find(|a| a.id == id).and_then(|a| a.profile);
            (found.ok_or("The default account cannot be removed, or the account no longer exists.")?, g.saved.account.id == id)
        };
        if is_active { change_profile(app, conn, Some(DEFAULT), None).await?; }
        #[cfg(windows)]
        app.remove_profile(profile).await.map_err(|e| e.to_string())?;
        #[cfg(not(windows))]
        let _ = profile;
        conn.lock().unwrap().update_saved(|saved| saved.remove_account(&id))?;
        emit(app);
        return Ok(());
    }

    let next = {
        let g = conn.lock().unwrap();
        match change {
            Change::Add => {
                if g.saved.entry(0).relay.is_none() { return Err("Set up the stable address before adding an account.".into()); }
                if g.saved.accounts().any(|a| a.profile.is_none() && a.google_email.is_none()) {
                    return Err("Finish signing in to the default Google account before adding another account.".into());
                }
                let number = (2..).find(|n| g.saved.accounts().all(|a| a.label != format!("Account {n}"))).unwrap();
                Some(Account::new(number))
            }
            Change::Switch(ref id) if g.saved.account.id == *id => return Ok(()),
            Change::Switch(ref id) if !g.saved.accounts().any(|a| a.id == *id) => return Err("That account no longer exists.".into()),
            _ => None,
        }
    };
    let id = match change { Change::Switch(ref id) => Some(id.as_str()), _ => None };
    change_profile(app, conn, id, next).await
}

async fn change_profile(app: &AppHandle, conn: &server::Shared, id: Option<&str>, next: Option<Account>) -> Result<(), String> {
    let mut guards = Vec::new();
    let _window_change = WINDOW_CHANGE.lock().await;
    for page in gemini::Page::all() { guards.push(chat::engine_lock(page).lock().await); }
    let _beside = chat::beside::all().await;
    crate::connect::status(app, "switching Google account");
    gemini::hollow::stop_all(app).await; // Only this account's page can stop its replies.
    gemini::close_pages(app).await?;
    let result = conn.lock().unwrap().activate(id, next);
    startup::reset(app);
    chat::clear_account_cache(app);
    emit(app);
    result
}

pub fn record_usage(app: &AppHandle, usage: &Value) {
    let state = app.state::<server::Shared>();
    let mut g = state.lock().unwrap();
    if g.saved.account.usage != *usage
        || store::now().saturating_sub(g.saved.account.usage_at) > 60_000 {
        g.saved.account.usage = usage.clone();
        g.saved.account.usage_at = store::now();
        g.persist();
    }
}

pub fn linked(app: &AppHandle) {
    let state = app.state::<server::Shared>();
    let mut g = state.lock().unwrap();
    if !g.saved.account.linked {
        g.saved.account.linked = true;
        g.persist();
        drop(g);
        emit(app);
    }
}

const HOUR: u64 = 60 * 60 * 1_000;
const LIMIT_WINDOW: u64 = 5 * HOUR;

fn usage_current(account: &Account, pool: &str, now: u64) -> bool {
    let window = if pool == "current" { LIMIT_WINDOW } else { 7 * 24 * HOUR };
    now.saturating_sub(account.usage_at) < window
        && account.usage[pool]["reset_at"].as_u64().is_none_or(|reset| now < reset)
}

fn eligible(account: &Account, from: &str, model: Option<&str>, now: u64) -> bool {
    if account.id == from || !account.linked { return false; }
    if account.limit.as_ref().is_some_and(|l| {
        now < l.until && (model.is_none() || l.model.is_none() || l.model.as_deref() == model)
    }) { return false; }
    !["current", "weekly"].into_iter().any(|pool|
        usage_current(account, pool, now) && account.usage[pool]["used"].as_u64() == Some(100))
}

fn select<'a>(accounts: impl Iterator<Item = &'a Account>, from: &str, model: Option<&str>, now: u64) -> Option<&'a Account> {
    accounts.filter(|a| eligible(a, from, model, now)).max_by_key(|a| (a.last_used_at, &a.id))
}

#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct Offer {
    chat: String,
    turn: u64,
    from_id: String,
    from_label: String,
    to_id: String,
    to_label: String,
    reset: String,
    automatic: bool,
}

struct Decision {
    turn: u64,
    offer: Offer,
    until: std::time::Instant,
    choice: oneshot::Sender<bool>,
}

/// How long the offer waits for an answer.
const OFFER_WAITS: std::time::Duration = std::time::Duration::from_secs(120);
static DECISION: std::sync::Mutex<Option<Decision>> = std::sync::Mutex::new(None);

pub fn pending_limit_turn() -> Option<u64> {
    DECISION.lock().unwrap().as_ref().map(|d| d.turn)
}

/// The offer that waits for the user in `chat`, for a window that was loaded after it was made.
pub fn open_offer(chat: &str) -> serde_json::Value {
    DECISION.lock().unwrap().as_ref().filter(|d| d.offer.chat == chat).map_or(serde_json::Value::Null, |d| {
        let mut offer = serde_json::json!(d.offer);
        offer["leftMs"] = (d.until.saturating_duration_since(std::time::Instant::now()).as_millis() as u64).into();
        offer
    })
}

#[tauri::command]
pub fn account_limit_reply(webview: Webview, turn: u64, accept: bool) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    answer_limit(webview.app_handle(), turn, accept)
}

/// Also for the app the chat is in, which shows the offer there.
pub(crate) fn answer_limit(app: &AppHandle, turn: u64, accept: bool) -> Result<(), String> {
    let mut decision = DECISION.lock().unwrap();
    if decision.as_ref().is_none_or(|d| d.turn != turn) { return Err("That account switch offer has ended.".into()); }
    let choice = decision.take().unwrap().choice;
    drop(decision);
    chat::attention_changed(app);
    choice.send(accept).map_err(|_| "That account switch offer has ended.".into())
}

pub fn mark_limit(app: &AppHandle, model: Option<&str>) {
    let state = app.state::<server::Shared>();
    let mut g = state.lock().unwrap();
    g.saved.account.limit = Some(Limit { model: model.map(str::to_string), until: store::now() + LIMIT_WINDOW });
    g.persist();
}

#[derive(Debug, PartialEq)]
pub enum LimitAction { Ask, Switch }

pub fn limit_action(continued: bool, automatic: bool) -> Option<LimitAction> {
    if continued { None } else if automatic { Some(LimitAction::Switch) } else { Some(LimitAction::Ask) }
}

pub async fn continue_at_limit(app: &AppHandle, chat: &str, turn: u64, model: Option<&str>, reset: &str, action: LimitAction) -> Result<Option<String>, String> {
    let offer = {
        let state = app.state::<server::Shared>();
        let g = state.lock().unwrap();
        let now = store::now();
        let from = &g.saved.account;
        let Some(to) = select(g.saved.accounts(), &from.id, model, now) else { return Ok(None); };
        Offer { chat: chat.into(), turn, from_id: from.id.clone(), from_label: from.label.clone(),
            to_id: to.id.clone(), to_label: to.label.clone(), reset: reset.into(),
            automatic: action == LimitAction::Switch }
    };
    let receive = if offer.automatic { None } else {
        let (choice, receive) = oneshot::channel();
        let mut decision = DECISION.lock().unwrap();
        if decision.is_some() { return Ok(None); }
        *decision = Some(Decision { turn, offer: offer.clone(), until: std::time::Instant::now() + OFFER_WAITS, choice });
        Some(receive)
    };
    let _ = app.emit_to("main", "account-limit", &offer);
    if let Some(receive) = receive {
        chat::attention_changed(app);
        crate::notifications::show(app, chat, crate::notifications::Event::AccountLimit);
        let accept = tokio::select! {
            biased;
            _ = chat::wait_for_stop(turn) => false,
            result = tokio::time::timeout(OFFER_WAITS, receive) => matches!(result, Ok(Ok(true))),
        };
        let mut decision = DECISION.lock().unwrap();
        if decision.as_ref().is_some_and(|d| d.turn == turn) { decision.take(); }
        drop(decision);
        chat::attention_changed(app);
        if !accept { return Ok(None); }
    }
    // Once queued, finish the profile change even if the turn is stopped, then discard the retry.
    request(app, Change::Switch(offer.to_id.clone()), Some(turn)).await?;
    // What only the user can end, for example the sign-in. They can do it meanwhile, so it is said and the reply waits.
    let mut asks = None;
    let started = tokio::time::timeout(std::time::Duration::from_secs(120), async {
        loop {
            tokio::select! {
                biased;
                _ = chat::wait_for_stop(turn) => return Ok(None),
                _ = tokio::time::sleep(std::time::Duration::from_millis(100)) => {}
            }
            if startup::ready(app) {
                let reset = offer.reset.trim();
                let reset = reset.strip_prefix("Resets ").or_else(|| reset.strip_prefix("resets ")).unwrap_or(reset);
                let tail = if reset.is_empty() { "is at its usage limit".to_owned() } else { format!("resets {reset}") };
                return Ok::<_, String>(Some(format!("Continued on {}. The limit on {} {}.",
                    offer.to_label, offer.from_label, tail)));
            }
            if let Some(detail) = startup::blocked(app) {
                return Err(format!("The selected Google account could not start: {detail}"));
            }
            let now = startup::trouble(app).filter(|(_, user)| *user).map(|(why, _)| why);
            if now != asks {
                asks = now;
                if let Some(why) = now { let _ = app.emit("chat", serde_json::json!({ "chat": chat, "turn": turn, "done": false, "blocks": [], "status": why })); }
            }
        }
    }).await;
    started.map_err(|_| match asks {
        Some(why) => format!("The selected Google account could not start: {why}"),
        None => "The selected Google account was not ready within 120 seconds. Check Settings, Connection.".to_string(),
    })?
}

pub fn observe(app: &AppHandle, label: &str) -> Result<(), String> {
    // The account name and email are read from Google's own accessible label.
    let state = app.state::<server::Shared>();
    let mut g = state.lock().unwrap();
    let current = &g.saved.account;
    let Some((name, email)) = parse_label(label) else {
        return if current.profile.is_some() {
            Err("Gemini did not show this profile's Google account email. Check the account in the sign-in window.".into())
        } else { Ok(()) };
    };
    if current.google_email.as_deref().is_some_and(|e| !e.eq_ignore_ascii_case(email)) {
        return Err("This profile is signed in to a different Google account.".into());
    }
    if g.saved.accounts().any(|a| a.id != current.id && a.google_email.as_deref().is_some_and(|e| e.eq_ignore_ascii_case(email))) {
        return Err("This Google account already has a profile. Sign in with a different account.".into());
    }
    if current.google_name.as_deref() != Some(name) || current.google_email.as_deref() != Some(email) {
        g.update_saved(|s| {
            s.account.google_name = Some(name.into());
            s.account.google_email = Some(email.into());
        })?;
        drop(g);
        emit(app);
    }
    Ok(())
}

fn parse_label(label: &str) -> Option<(&str, &str)> {
    // "Google Account: Name\n(email)", and since 2026-12-12 also with words after the email
    // (seen on a newly added account), so take the last bracketed part and ignore the rest.
    let rest = label.strip_prefix("Google Account:")?;
    let close = rest.rfind(')')?;
    let open = rest[..close].rfind('(')?;
    let (name, email) = (rest[..open].trim(), rest[open + 1..close].trim());
    let (user, domain) = email.split_once('@')?;
    (!user.is_empty() && domain.contains('.') && !email.contains(char::is_whitespace)
        && !label.chars().any(|c| c.is_control() && !matches!(c, '\n' | '\r')) && label.len() <= 512).then_some((name, email))
}

#[test]
fn profiles_and_google_labels_are_validated() {
    assert!(Account::default().valid());
    let mut account = Account::new(2);
    assert!(account.valid());
    account.id = DEFAULT.into();
    assert!(!account.valid());
    assert_eq!(parse_label("Google Account: A. User\n(a@example.com)"), Some(("A. User", "a@example.com")));
    // The shape seen live on 2026-12-12 for a newly added account: words after the email.
    assert_eq!(parse_label("Google Account: A. User  \n(a@example.com), Pro plan"), Some(("A. User", "a@example.com")));
    assert_eq!(parse_label("Google Account: A (B) User\n(a@example.com)"), Some(("A (B) User", "a@example.com")));
    assert_eq!(parse_label("Google Account: A. User, no email"), None);
    assert_eq!(parse_label("Google Account"), None);
}

#[test]
fn account_selection_skips_unlinked_and_observed_limits() {
    assert_eq!(limit_action(false, false), Some(LimitAction::Ask));
    assert_eq!(limit_action(false, true), Some(LimitAction::Switch));
    assert_eq!(limit_action(true, true), None);
    let now = 40 * HOUR;
    let first = Account { linked: true, ..Account::default() };
    let mut second = Account::new(2);
    let mut third = Account::new(3);
    second.linked = true;
    third.last_used_at = second.last_used_at + 1;
    let next = |second: &Account, third: &Account, model: Option<&str>| {
        select([&first, second, third].into_iter(), &first.id, model, now).map(|a| a.id.clone())
    };
    assert_eq!(next(&second, &third, Some("Neon")), Some(second.id.clone()));
    second.limit = Some(Limit { model: Some("Neon".into()), until: now + 1 });
    assert_eq!(next(&second, &third, Some("Neon")), None);
    assert_eq!(next(&second, &third, Some("Hydrogen")), Some(second.id.clone()));
    third.linked = true;
    assert_eq!(next(&second, &third, Some("Neon")), Some(third.id.clone()));
    third.usage = serde_json::json!({ "weekly": { "used": 100 } });
    third.usage_at = now;
    third.usage["current"] = serde_json::json!({"used": 100, "reset_at": now});
    assert!(!usage_current(&third, "current", now));
    assert!(usage_current(&third, "weekly", now));
    assert_eq!(next(&second, &third, Some("Neon")), None);
    assert_eq!(select([&first, &second, &third].into_iter(), &first.id, Some("Neon"), now + 2).unwrap().id, second.id);
}

/// Tests only (chat/scenarios.rs): a second linked account beside the default one, the connection
/// task's part of a switch, and a user who accepts every offer. Dropping it goes back to one account.
#[cfg(test)]
pub(crate) struct TestAccounts { app: AppHandle, second: String, task: tokio::task::JoinHandle<()> }

#[cfg(test)]
pub(crate) fn test_second_account(app: &AppHandle) -> TestAccounts {
    static REQUESTS: std::sync::OnceLock<tokio::sync::Mutex<mpsc::Receiver<Request>>> = std::sync::OnceLock::new();
    let requests = REQUESTS.get_or_init(|| {
        let (send, receive) = mpsc::channel(1);
        app.manage(Requests(send));
        tokio::sync::Mutex::new(receive)
    });
    let conn = app.state::<server::Shared>().inner().clone();
    let second = Account { linked: true, ..Account::new(2) };
    let id = second.id.clone();
    {
        let mut g = conn.lock().unwrap();
        // Another scenario can have saved a made-up account id, which this file's own check refuses.
        let _ = std::fs::remove_file(std::path::PathBuf::from(crate::test_dir::home()).join("sim-app/connection.json"));
        let tunnel = g.live[0].origin.clone();
        g.activate(None, Some(second)).unwrap();
        g.activate(Some(DEFAULT), None).unwrap();
        g.live[0].origin = tunnel;
    }
    let handle = app.clone();
    let task = tokio::spawn(async move {
        let mut requests = requests.lock().await;
        loop {
            tokio::select! {
                Some(request) = requests.recv() => {
                    // A switch starts the connections again; the scene's tunnel is back at once.
                    let tunnel = conn.lock().unwrap().live[0].origin.clone();
                    apply(&handle, &conn, request).await;
                    conn.lock().unwrap().live[0].origin = tunnel;
                    use startup::{Progress, Step};
                    for step in [Step::Connection, Step::Engine, Step::Signin, Step::Tools, Step::Models] {
                        startup::set(&handle, step, Progress::Done);
                    }
                }
                _ = tokio::time::sleep(std::time::Duration::from_millis(20)) => {
                    if let Some(offer) = DECISION.lock().unwrap().take() { let _ = offer.choice.send(true); }
                }
            }
        }
    });
    TestAccounts { app: app.clone(), second: id, task }
}

/// What a switch to the second account changes besides the pages.
#[cfg(test)]
pub(crate) fn test_take_second(accounts: &TestAccounts) {
    let app = &accounts.app;
    {
        let state = app.state::<server::Shared>();
        let mut g = state.lock().unwrap();
        let tunnel = g.live[0].origin.clone();
        g.activate(Some(&accounts.second), None).unwrap();
        g.live[0].origin = tunnel;
    }
    startup::reset(app);
    for step in [startup::Step::Connection, startup::Step::Engine, startup::Step::Signin, startup::Step::Tools, startup::Step::Models] { startup::set(app, step, startup::Progress::Done); }
    chat::clear_account_cache(app);
}

#[cfg(test)]
impl Drop for TestAccounts {
    fn drop(&mut self) {
        self.task.abort();
        let state = self.app.state::<server::Shared>();
        let mut g = state.lock().unwrap();
        if g.saved.account.id != DEFAULT { g.activate(Some(DEFAULT), None).unwrap(); }
        g.update_saved(|saved| { saved.remove_account(&self.second); saved.account.limit = None; }).unwrap();
        drop(g);
        startup::reset(&self.app);
    }
}

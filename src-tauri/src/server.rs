//! Local MCP server + minimal OAuth 2.1 authorization server for Gemini.
//!
//! Security model: Gemini authenticates as one confidential client per custom-app entry (ADR
//! 0006). Authorization is open only during an app-initiated link attempt. Codes are single-use
//! and redeemed by that entry's client with PKCE. Stateless Streamable HTTP with JSON responses.
pub(crate) mod dpapi;

use crate::{log, tools};
use axum::{
    extract::{DefaultBodyLimit, Form, FromRequest, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Redirect, Response},
    routing::{get, post},
    Json, Router,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD as B64, Engine};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub const PROTOCOL: &str = "2025-11-25";
const LINK_LIFETIME: Duration = Duration::from_secs(300);
const MAX_CODES: usize = 8;
const MAX_REFRESH_GRANTS: usize = 8;
const BODY_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_TARGET: usize = 8 * 1024;
static LOG_SCHEMAS: std::sync::OnceLock<Value> = std::sync::OnceLock::new();

/// Access-token lifetime. PROGRAVITY_DEV_TOKEN_SECS shortens it in debug builds, to see what Google
/// does when a token expires.
pub(crate) fn token_secs() -> u64 {
    let dev = cfg!(debug_assertions).then(|| std::env::var("PROGRAVITY_DEV_TOKEN_SECS").ok()?.parse().ok()).flatten();
    dev.unwrap_or(3600).clamp(1, 3600)
}

pub fn random_token() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("os random");
    B64.encode(b)
}

pub(crate) fn sha256_b64(s: &str) -> String {
    B64.encode(Sha256::digest(s.as_bytes()))
}

/// Compare a presented credential with the saved one in constant time: hashing first evens out
/// the lengths (security review 2026-12-13).
fn same_secret(presented: &str, saved: &str) -> bool {
    let (a, b) = (Sha256::digest(presented.as_bytes()), Sha256::digest(saved.as_bytes()));
    std::hint::black_box(a.iter().zip(b.iter()).fold(0u8, |diff, (x, y)| diff | (x ^ y))) == 0
}

/// Custom-app entries, one per Gemini page that can run at once. Each has its own
/// OAuth client, tokens and relay host; a credential of one entry is refused by every other.
pub const MAX_ENTRIES: usize = 16;
/// The original setup and connection file have four entries, including on inactive accounts.
pub const BASE_ENTRIES: usize = 4;
pub static DEMAND: tokio::sync::Notify = tokio::sync::Notify::const_new();
/// Entries 2 to n kept wanted whatever the demand, for the live check of how many custom apps
/// Google takes (`/experiment entries_hold`). Zero outside that check.
pub static HOLD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The default title for a new custom app.
pub fn name(entry: usize) -> String {
    if entry == 0 { "Progravity".into() } else { format!("Progravity {}", entry + 1) }
}

pub fn legacy_title(entry: usize) -> String {
    if entry == 0 { "Gemini On Steroids".into() } else { format!("Gemini On Steroids {}", entry + 1) }
}

pub fn title(app: &tauri::AppHandle, i: usize) -> String {
    use tauri::Manager;
    app.state::<Shared>().lock().unwrap().saved.entry(i).title(i)
}

/// The entry saved under `title`, when exactly one is.
pub fn entry_titled(app: &tauri::AppHandle, title: &str) -> Option<usize> {
    use tauri::Manager;
    let g = app.state::<Shared>();
    let g = g.lock().unwrap();
    let mut found = (0..g.live.len()).filter(|&i| g.saved.entry(i).title(i) == title);
    let first = found.next();
    found.next().is_none().then_some(first).flatten()
}

/// Whether a connector of Gemini is one of this app's, also when two share a title.
pub fn is_ours(app: &tauri::AppHandle, title: &str) -> bool {
    use tauri::Manager;
    let g = app.state::<Shared>();
    let g = g.lock().unwrap();
    (0..g.live.len()).any(|i| g.saved.entry(i).title(i) == title)
}

/// Persisted inside the DPAPI envelope. Keep entry 1's original layout to read old connections.
#[derive(Serialize, Deserialize, Clone)]
pub struct Saved {
    #[serde(flatten)]
    first: Entry,
    /// Entries 2 through 4.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    more: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extra: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_setup: Option<crate::relay::Setup>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay_credential: Option<crate::relay::Credential>,
    /// Extra Workers of the installation that had this address before; this one may replace them (relay.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub taken: Vec<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remove_legacy_cards: bool,
    #[serde(default)]
    pub account: crate::accounts::Account,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    inactive_accounts: Vec<InactiveAccount>,
}

#[derive(Serialize, Deserialize, Clone)]
struct InactiveAccount {
    account: crate::accounts::Account,
    entries: Vec<Entry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    extra: Vec<Entry>,
    #[serde(default)]
    remove_legacy_cards: bool,
}

impl Saved {
    pub fn entries(&self) -> impl Iterator<Item = &Entry> {
        std::iter::once(&self.first).chain(&self.more).chain(&self.extra)
    }
    pub fn entry(&self, i: usize) -> &Entry {
        if i == 0 { &self.first } else if i < BASE_ENTRIES { &self.more[i - 1] } else { &self.extra[i - BASE_ENTRIES] }
    }
    pub fn entry_mut(&mut self, i: usize) -> &mut Entry {
        if i == 0 { &mut self.first } else if i < BASE_ENTRIES { &mut self.more[i - 1] } else { &mut self.extra[i - BASE_ENTRIES] }
    }
    pub fn accounts(&self) -> impl Iterator<Item = &crate::accounts::Account> {
        std::iter::once(&self.account).chain(self.inactive_accounts.iter().map(|a| &a.account))
    }
    fn valid_accounts(&self) -> bool {
        let mut ids = std::collections::HashSet::new();
        self.accounts().all(|a| a.valid() && ids.insert(a.id.as_str()))
            && ids.contains(crate::accounts::DEFAULT)
            && self.extra.len() <= MAX_ENTRIES - BASE_ENTRIES
            && self.inactive_accounts.iter().all(|a| a.entries.len() == BASE_ENTRIES && a.extra.len() <= MAX_ENTRIES - BASE_ENTRIES)
    }
    pub fn remove_account(&mut self, id: &str) {
        self.inactive_accounts.retain(|a| a.account.id != id);
    }
    fn activate(&mut self, id: Option<&str>, new: Option<crate::accounts::Account>) {
        let mut target = if let Some(account) = new {
            InactiveAccount { account, extra: vec![], entries: (0..BASE_ENTRIES).map(|_| Entry::new()).collect(), remove_legacy_cards: false }
        } else {
            let i = self.inactive_accounts.iter().position(|a| Some(a.account.id.as_str()) == id).expect("target account");
            self.inactive_accounts.remove(i)
        };
        // Hosts and relay secrets belong to the install. A saved link only applies to the same host.
        target.extra.resize_with(self.extra.len(), Entry::new);
        for (i, entry) in target.entries.iter_mut().chain(&mut target.extra).enumerate() {
            if let (Some(prior), Some(current)) = (&entry.relay, &self.entry(i).relay) {
                if i == 0 && prior.is_legacy(i) && !current.is_legacy(i) { target.remove_legacy_cards = true; }
                if prior.origin != current.origin { *entry = Entry::new(); }
            }
            // An inactive account's grants authenticate nothing (only the active account's
            // entries are checked), so switching back keeps its link and needs no relink.
            entry.relay = self.entry(i).relay.clone().map(|mut conf| {
                let prior = entry.relay.as_ref();
                let same = prior.filter(|p| p.origin == conf.origin && p.title == conf.title);
                conf.linked = same.and_then(|p| p.linked.clone());
                conf.tools = same.and_then(|p| p.tools.clone());
                conf
            });
            if entry.relay.as_ref().is_none_or(|r| r.linked.is_none()) { entry.revoke(); }
        }
        target.account.last_used_at = crate::store::now();
        let mut entries = target.entries.into_iter();
        let first = std::mem::replace(&mut self.first, entries.next().expect("entry 1"));
        let more = std::mem::replace(&mut self.more, entries.collect());
        self.inactive_accounts.push(InactiveAccount {
            account: std::mem::replace(&mut self.account, target.account),
            extra: std::mem::replace(&mut self.extra, target.extra),
            entries: std::iter::once(first).chain(more.into_iter().take(BASE_ENTRIES - 1)).collect(),
            remove_legacy_cards: std::mem::replace(&mut self.remove_legacy_cards, target.remove_legacy_cards),
        });
    }
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Entry {
    pub client_id: String,
    pub client_secret: String,
    refresh_hashes: Vec<String>,
    /// Access-token hashes with their expiry (Unix ms). Kept so a restart does not cut Gemini
    /// off: with a stable address Google keeps using the token it has.
    #[serde(default)]
    access_hashes: Vec<(String, u64)>,
    /// Last access token from the current grant. Its hash can prove a stale link after a 401.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    recovery_hash: Option<String>,
    /// The stable address, once set up (relay.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<crate::relay::Conf>,
    /// When Google last read this entry's tool list for this account (Unix ms). Google keeps it for five minutes, also
    /// while the app starts again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    tools_read: Option<u64>,
    /// The ID Gemini gave this entry's app, once a call came through it. Another ID under the same title is the app of
    /// Progravity on another computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    connector: Option<String>,
}

impl Entry {
    pub fn new() -> Self {
        Entry { client_id: format!("progravity-{}", &random_token()[..16]), client_secret: random_token(), refresh_hashes: vec![],
                access_hashes: vec![], recovery_hash: None, relay: None, tools_read: None, connector: None }
    }

    #[cfg(test)]
    pub fn forget_reading(&mut self) { self.tools_read = None; }

    pub fn title(&self, i: usize) -> String {
        self.relay.as_ref().map_or_else(|| name(i), |r| r.title.clone())
    }

    fn legacy(&self, i: usize) -> bool {
        self.relay.as_ref().is_some_and(|r| r.is_legacy(i))
    }

    fn scope(&self, i: usize) -> &'static str {
        if self.legacy(i) { "gos" } else { "progravity" }
    }

    fn revoke(&mut self) {
        self.refresh_hashes.clear();
        self.access_hashes.clear();
        self.recovery_hash = None;
        self.tools_read = None;
        if let Some(relay) = &mut self.relay { relay.linked = None; }
    }
}

struct Code {
    /// The link attempt that was running when Google asked for this code.
    attempt: u64,
    challenge: String,
    redirect: String,
    resource: String,
    expires: Instant,
}

/// All entries under one lock, so one writer saves them together.
pub struct Inner {
    pub saved: Saved,
    save_path: PathBuf,
    /// Per entry, in the order of `Saved::entry`.
    pub live: Vec<Live>,
    /// Google refused another custom app on the active account.
    full: bool,
}

/// Cumulative counts, sampled at both ends of a stream. Concurrent streams can overlap.
#[derive(Clone, Default)]
pub(crate) struct Traffic {
    init: u64,
    authorize: u64,
    token: u64,
    list: u64,
    call: u64,
    errors: std::collections::BTreeMap<u16, u64>,
}

/// An entry's state for this run.
pub struct Live {
    traffic: Traffic,
    pub origin: Option<String>,
    pub transport: std::sync::Weak<tokio::sync::watch::Sender<Result<(), String>>>,
    pub repair: tokio::sync::watch::Sender<bool>,
    pub wanted: Option<Instant>,
    retry_after: Option<Instant>,
    pub relay_version: Option<u32>,
    codes: HashMap<String, Code>,
    /// The link attempt now running (connect::add counts them).
    attempt: u64,
    linking_until: Option<Instant>,
    /// Access tokens from a code exchange, with the attempt their code belongs to.
    linked: HashMap<String, (u64, Instant)>,
    /// Refresh-token hashes from a code exchange, with its attempt: Google refreshes at once
    /// after linking and lists our tools with the new token (seen 2026-11-30), which proves the
    /// link just as well.
    refreshed: HashMap<String, u64>,
    /// Set when Google listed our tools with a token from the current attempt: proof that this
    /// link works.
    pub listed: Option<u64>,
    /// Progravity on another computer has this entry's place in the Google account.
    pub elsewhere: bool,
    /// A Worker of the user's own has this entry's name, so the entry is passed over.
    pub name_taken: bool,
}
pub type Shared = Arc<Mutex<Inner>>;

pub struct LinkAttempt {
    state: Shared,
    entry: usize,
    pub id: u64,
}

impl Drop for LinkAttempt {
    fn drop(&mut self) {
        let mut g = self.state.lock().unwrap();
        let live = &mut g.live[self.entry];
        if live.attempt == self.id {
            live.linking_until = None;
            live.codes.clear();
        }
    }
}

pub fn begin_link(state: &Shared, i: usize, resource: &str, client_id: &str, secret: &str) -> Result<LinkAttempt, String> {
    let mut g = state.lock().unwrap();
    let entry = g.saved.entry(i);
    if !g.resource(i).is_some_and(|current| current == resource)
        || entry.client_id != client_id || entry.client_secret != secret {
        return Err("The connection changed before linking started.".into());
    }
    g.revoke(i)?;
    let live = &mut g.live[i];
    live.attempt += 1;
    live.linking_until = Some(Instant::now() + LINK_LIFETIME);
    Ok(LinkAttempt { state: state.clone(), entry: i, id: live.attempt })
}

impl Live {
    fn new() -> Self {
        Self {
            traffic: Traffic::default(),
            origin: None, transport: Default::default(), repair: tokio::sync::watch::channel(false).0, codes: HashMap::new(), attempt: 0, linking_until: None,
            wanted: None, retry_after: None, relay_version: None,
            linked: HashMap::new(), refreshed: HashMap::new(), listed: None, elsewhere: false, name_taken: false,
        }
    }

    fn clear_oauth(&mut self) {
        self.codes.clear();
        self.linking_until = None;
        self.linked.clear();
        self.refreshed.clear();
        self.listed = None;
    }
}

/// `connection.json` and its last good copy on disk: `Saved` in a DPAPI envelope for the Windows
/// user. A plaintext file from before is still read; the next save protects it.
struct Stored {
    saved: Saved,
    protected: bool,
}

#[derive(Serialize, Deserialize)]
struct Protected {
    dpapi_v1: String,
}

impl Serialize for Stored {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::Error;
        let plain = zeroize::Zeroizing::new(serde_json::to_vec(&self.saved).map_err(S::Error::custom)?);
        let sealed = dpapi::crypt(&plain, true).map_err(S::Error::custom)?;
        Protected { dpapi_v1: B64.encode(sealed) }.serialize(s)
    }
}

impl<'de> Deserialize<'de> for Stored {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::Error;
        let mut json = Value::deserialize(d)?;
        let Some(sealed) = json.get("dpapi_v1") else {
            if let Some(legacy) = json.as_object_mut() { legacy.remove("relay_credential"); }
            return serde_json::from_value(json).map(|saved| Stored { saved, protected: false }).map_err(D::Error::custom);
        };
        let sealed = sealed.as_str().and_then(|s| B64.decode(s).ok()).ok_or_else(|| D::Error::custom("damaged envelope"))?;
        let plain = zeroize::Zeroizing::new(dpapi::crypt(&sealed, false).map_err(D::Error::custom)?);
        serde_json::from_slice(&plain).map(|saved| Stored { saved, protected: true }).map_err(D::Error::custom)
    }
}

fn valid_stored(stored: &Stored) -> bool { stored.saved.valid_accounts() }

pub fn load(save_path: PathBuf) -> Result<Shared, String> {
    let stored = crate::store::load_critical(&save_path, valid_stored)?;
    let existed = stored.is_some();
    let protected = stored.as_ref().is_none_or(|s| s.protected);
    let mut dirty = !existed || !protected;
    let mut saved = stored.map(|s| s.saved).unwrap_or_else(|| Saved {
        first: Entry::new(), more: vec![], extra: vec![], relay_setup: None, relay_credential: None, remove_legacy_cards: false,
        account: Default::default(), inactive_accounts: vec![], taken: vec![],
    });
    if saved.account.created_at == 0 {
        saved.account.created_at = crate::store::now();
        dirty = true;
    }
    // An install from before entries gets the new ones with fresh clients; entry 1 is untouched.
    saved.more.truncate(BASE_ENTRIES - 1);
    while saved.more.len() + 1 < BASE_ENTRIES {
        saved.more.push(Entry::new());
        dirty = true;
    }
    for i in 0..BASE_ENTRIES + saved.extra.len() {
        if let Some(relay) = &mut saved.entry_mut(i).relay {
            if relay.title.is_empty() {
                relay.migrate_title(i);
                dirty = true;
            }
        }
    }
    let live = (0..BASE_ENTRIES + saved.extra.len()).map(|_| Live::new()).collect();
    let inner = Inner { saved, save_path, live, full: false };
    // Avoid an unconditional DPAPI encrypt + fsync on every startup when nothing changed.
    if dirty {
        inner.save()?;
    }
    // The first protected save keeps the plaintext file as the last good copy; a second one
    // replaces that copy with the protected file.
    if !protected { inner.save()?; }
    Ok(Arc::new(Mutex::new(inner)))
}

impl Inner {
    pub fn traffic(&self) -> Vec<Traffic> {
        self.live.iter().map(|l| l.traffic.clone()).collect()
    }

    pub fn record_status(&mut self, i: usize, status: u16) {
        *self.live[i].traffic.errors.entry(status).or_default() += 1;
    }

    pub fn transport_summary(&self, before: Option<&[Traffic]>) -> String {
        use std::fmt::Write;
        let mut out = String::new();
        for (i, live) in self.live.iter().enumerate() {
            let state = if self.saved.entry(i).relay.is_some() {
                if !live.transport.upgrade().is_some_and(|up| !up.is_closed() && up.borrow().is_ok()) { "relay_down" }
                else if *live.repair.borrow() { "repair" }
                else if self.relay_ready(i) { "relay_up" }
                else { "unlinked" }
            } else if i == 0 && crate::tunnel::running() { "tunnel_up" }
            else if i == 0 { "tunnel_down" }
            else { continue };
            let _ = write!(out, " e{}={state}", i + 1);
            if let Some(old) = before.and_then(|v| v.get(i)) {
                let t = &live.traffic;
                let _ = write!(out, ",init:{},list:{},call:{}", t.init - old.init, t.list - old.list, t.call - old.call);
                if t.authorize != old.authorize || t.token != old.token {
                    let _ = write!(out, ",authorize:{},token:{}", t.authorize - old.authorize, t.token - old.token);
                }
                for (code, count) in &t.errors {
                    let delta = count - old.errors.get(code).copied().unwrap_or_default();
                    if delta > 0 { let _ = write!(out, ",http{code}:{delta}"); }
                }
            }
        }
        out
    }

    pub fn activate(&mut self, id: Option<&str>, new: Option<crate::accounts::Account>) -> Result<(), String> {
        self.update_saved(|s| s.activate(id, new))?;
        self.full = false;
        for i in 0..self.live.len() {
            self.reset_relay(i);
        }
        Ok(())
    }

    /// Ready transports (including the main tunnel) and the ceiling with the current setup.
    /// Occupancy, Stop quarantine and the owner's concurrency policy apply separately.
    pub fn capacity(&self) -> (usize, usize) {
        let ready = (0..self.live.len()).filter(|&i| self.connected(i)).count();
        let max = if self.full { (0..self.live.len()).filter(|&i| self.linked(i)).count() }
            else if self.saved.first.relay.is_none() { 1 }
            else if self.saved.relay_credential.is_some() { MAX_ENTRIES }
            else { (0..self.live.len()).filter(|&i| self.saved.entry(i).relay.is_some()).count() };
        (ready, max)
    }

    /// Retire a failed candidate before waking dispatch. Other linked entries,
    /// including sleeping ones, remain usable after a provider refusal.
    pub(crate) fn failed_extra(&mut self, i: usize, refused: bool) {
        self.live[i].wanted = None;
        self.live[i].retry_after = Some(Instant::now() + Duration::from_secs(300));
        if refused && !self.full {
            self.full = true;
            for j in 1..self.live.len() {
                if !self.linked(j) { self.live[j].wanted = None; }
            }
            log::add(format!("connection: Google refused another custom app. Keeping {} linked entries.", self.capacity().1));
        }
        DEMAND.notify_one();
    }

    pub(crate) fn cooling(&self) -> bool {
        !self.full && self.live.iter().any(|entry| entry.retry_after.is_some_and(|at| at > Instant::now()))
    }

    /// The user has a Worker of that name. The next number takes its place.
    pub(crate) fn name_taken(&mut self, i: usize) {
        (self.live[i].name_taken, self.live[i].wanted, self.live[i].retry_after) = (true, None, None);
        DEMAND.notify_one();
    }

    /// The app that Gemini names for this entry is another one than the calls came through.
    pub(crate) fn other_connector(&self, i: usize, id: &str) -> bool { self.saved.entry(i).connector.as_deref().is_some_and(|own| own != id) }

    /// A call came through the entry, so this ID is the one of our app.
    pub(crate) fn own_connector(&mut self, i: usize, id: &str) {
        self.live[i].elsewhere = false;
        if self.saved.entry(i).connector.as_deref() == Some(id) { return; }
        if let Err(e) = self.update_saved(|s| s.entry_mut(i).connector = Some(id.to_owned())) { log::add(format!("connection: {e}")); }
    }

    /// Link the entries again whose place another computer has taken.
    pub(crate) fn link_again(&mut self) {
        for live in &mut self.live {
            if std::mem::take(&mut live.elsewhere) { live.repair.send_replace(true); }
        }
    }

    fn available(&self, i: usize, now: Instant) -> bool {
        !self.live[i].name_taken && self.live[i].retry_after.is_none_or(|at| at <= now)
            && (!self.full || self.linked(i) || *self.live[i].repair.borrow())
    }

    /// Keep entries 2 to `HOLD` wanted, made when the Cloudflare token allows it.
    pub(crate) fn hold(&mut self, now: Instant) {
        let n = HOLD.load(std::sync::atomic::Ordering::Relaxed).min(MAX_ENTRIES);
        while !self.full && self.live.len() < n && self.saved.relay_credential.is_some() { self.grow(); }
        for i in 1..n.min(self.live.len()) { if self.available(i, now) { self.live[i].wanted = Some(now); } }
    }

    /// Per entry, for the live check: Worker saved, linked with the current tools, ready, wanted.
    #[cfg(debug_assertions)]
    pub(crate) fn entries_state(&self) -> Vec<serde_json::Value> {
        (0..self.live.len()).map(|i| json!({
            "entry": i + 1, "worker": self.saved.entry(i).relay.is_some(), "linked": self.linked(i),
            "ready": self.relay_ready(i), "wanted": self.live[i].wanted.is_some(), "title": self.saved.entry(i).title(i),
        })).collect()
    }

    fn grow(&mut self) {
        assert!(self.live.len() < MAX_ENTRIES);
        self.saved.extra.push(Entry::new());
        self.live.push(Live::new());
    }

    /// Choose among settled, unoccupied entries. Prefer ready, then already linked, then
    /// a link in progress. Repeated dispatch of one queued job must not start more links.
    pub fn request_free(&mut self, free: &[usize]) -> Option<usize> {
        let now = Instant::now();
        let i = free.iter().copied().filter(|&i| i > 0 && i < self.live.len() && self.available(i, now))
            .filter(|&i| self.saved.entry(i).relay.is_some())
            .min_by_key(|&i| (!self.relay_ready(i), !self.linked(i), self.live[i].wanted.is_none()))
            .or_else(|| {
                if self.full || self.cooling() { return None; }
                self.saved.relay_credential.as_ref()?;
                let (_, max) = self.capacity();
                free.iter().copied().find(|&i| i >= BASE_ENTRIES && i <= self.live.len() && i < max && (i == self.live.len() || self.available(i, now)))
            })?;
        if i == self.live.len() { self.grow(); }
        self.request_relay(i);
        Some(i)
    }

    pub fn request_relay(&mut self, i: usize) {
        if self.live[i].wanted.replace(Instant::now()).is_none() { DEMAND.notify_one(); }
    }

    fn linked(&self, i: usize) -> bool {
        self.saved.entry(i).relay.as_ref().is_some_and(|r| r.linked == Some(format!("{}/mcp", r.origin))
            && r.tools.as_deref() == Some(crate::tools::fingerprint()))
    }

    /// Entry `i` can serve Gemini now: its relay is up, or the quick tunnel of the first entry.
    pub fn connected(&self, i: usize) -> bool {
        if i == 0 && self.saved.first.relay.is_none() { self.live[0].origin.is_some() }
        else { self.relay_ready(i) }
    }

    /// Entry `i` can take a turn: its relay link is saved, no repair is pending and its
    /// connection is up.
    pub fn relay_ready(&self, i: usize) -> bool {
        let live = &self.live[i];
        self.linked(i) && !*live.repair.borrow()
            && live.transport.upgrade().is_some_and(|up| !up.is_closed() && up.borrow().is_ok())
    }

    /// Tests only: Google read entry `i`'s tool list so long ago.
    #[cfg(test)]
    pub fn read_tools_ago(&mut self, i: usize, ago: Duration) { self.tools_read(i, ago) }
    /// Google read entry `i`'s tool list so long ago. It has read it once our answer has gone out: on a slow line it
    /// came after the message that waited for it (live 2026-12-30, "tools aren't connected").
    pub fn tools_read(&mut self, i: usize, ago: Duration) {
        self.saved.entry_mut(i).tools_read = Some(crate::store::now().saturating_sub(ago.as_millis() as u64));
    }

    /// The connected entries whose tool list Google read longer than `kept` ago, or nobody knows when.
    pub fn stale_tools(&self, kept: Duration) -> Vec<usize> {
        (0..self.live.len()).filter(|&i| self.connected(i) && self.tools_age(i).is_none_or(|age| age >= kept)).collect()
    }
    /// How long until every list older than `ending` is older than `kept`.
    pub fn tools_left(&self, ending: Duration, kept: Duration) -> Duration {
        self.stale_tools(ending).into_iter().filter_map(|i| kept.checked_sub(self.tools_age(i)?)).max().unwrap_or_default()
    }
    /// Google read entry `i`'s tool list less than `within` ago.
    pub fn tools_read_within(&self, i: usize, within: Duration) -> bool { self.tools_age(i).is_some_and(|age| age < within) }
    pub fn tools_read_known(&self, i: usize) -> bool { self.saved.entry(i).tools_read.is_some() }
    fn tools_age(&self, i: usize) -> Option<Duration> {
        crate::store::now().checked_sub(self.saved.entry(i).tools_read?).map(Duration::from_millis)
    }
    /// How long ago Google last read any tool list.
    pub fn tools_last_read(&self) -> Option<Duration> { (0..self.live.len()).filter(|&i| self.connected(i)).filter_map(|i| self.tools_age(i)).min() }

    pub fn save(&self) -> Result<(), String> {
        crate::store::save_critical(&self.save_path, &Stored { saved: self.saved.clone(), protected: true }, valid_stored)
    }
    pub fn update_saved(&mut self, change: impl FnOnce(&mut Saved)) -> Result<(), String> {
        let old = self.saved.clone();
        change(&mut self.saved);
        if let Err(e) = self.save() {
            self.saved = old;
            return Err(e);
        }
        Ok(())
    }

    pub fn forget_relay_credential(&mut self) -> Result<(), String> {
        let credential = self.saved.relay_credential.take();
        let stored = Stored { saved: self.saved.clone(), protected: true };
        if let Err(error) = crate::store::save_critical_with_backup(&self.save_path, &stored, valid_stored, true) {
            self.saved.relay_credential = credential;
            return Err(error);
        }
        Ok(())
    }

    pub fn reset_relay(&mut self, i: usize) {
        let live = &mut self.live[i];
        live.transport = Default::default();
        live.relay_version = None;
        live.origin = None;
        live.repair.send_replace(false);
        live.wanted = None;
        live.retry_after = None;
        live.clear_oauth();
    }
    pub fn persist(&self) {
        let _ = self.save(); // the shared store reports the failure
    }
    /// Record the repair intent before touching Google, and the proof after linking.
    pub fn save_link(&mut self, i: usize, link: Option<String>) -> Result<(), String> {
        if link.is_none() { return self.revoke(i); }
        self.saved.entry_mut(i).connector = None; // a new app of ours, with an ID of its own
        let relay = self.saved.entry_mut(i).relay.as_mut().ok_or("the relay is no longer configured")?;
        let previous = (std::mem::replace(&mut relay.linked, link), relay.tools.replace(crate::tools::fingerprint().to_owned()));
        if let Err(e) = self.save() {
            let relay = self.saved.entry_mut(i).relay.as_mut().unwrap();
            (relay.linked, relay.tools) = previous;
            return Err(e);
        }
        Ok(())
    }
    pub fn confirm_link(&mut self, i: usize, attempt: u64, resource: &str) -> Result<bool, String> {
        if self.live[i].listed != Some(attempt) || self.resource(i).as_deref() != Some(resource) {
            return Ok(false);
        }
        if self.saved.entry(i).relay.as_ref().is_some_and(|relay| relay.linked.as_deref() != Some(resource)
            || relay.tools.as_deref() != Some(crate::tools::fingerprint())) {
            self.save_link(i, Some(resource.to_owned()))?;
        }
        Ok(true)
    }
    fn origin(&self, i: usize) -> Result<String, StatusCode> {
        self.live[i].origin.clone().ok_or(StatusCode::SERVICE_UNAVAILABLE)
    }
    fn resource(&self, i: usize) -> Option<String> {
        self.live[i].origin.as_ref().map(|origin| format!("{origin}/mcp"))
    }
    fn revoke(&mut self, i: usize) -> Result<(), String> {
        self.update_saved(|saved| saved.entry_mut(i).revoke())?;
        self.live[i].clear_oauth();
        self.live[i].repair.send_replace(false);
        Ok(())
    }
    pub fn set_tunnel_origin(&mut self, origin: String) -> Result<(), String> {
        self.revoke(0)?;
        self.live[0].origin = Some(origin);
        Ok(())
    }
    fn issue_access(&mut self, i: usize, refresh: &str, new_grant: bool) -> Result<String, String> {
        let now = crate::store::now();
        let t = random_token();
        let hash = sha256_b64(&t);
        let refresh_hash = sha256_b64(refresh);
        let current = new_grant || self.saved.entry(i).refresh_hashes.last() == Some(&refresh_hash);
        self.update_saved(|saved| {
            let e = saved.entry_mut(i);
            if new_grant {
                e.refresh_hashes.push(refresh_hash);
                if e.refresh_hashes.len() > MAX_REFRESH_GRANTS {
                    e.refresh_hashes.drain(..e.refresh_hashes.len() - MAX_REFRESH_GRANTS);
                }
            }
            if current { e.recovery_hash = Some(hash.clone()); }
            e.access_hashes.retain(|(_, exp)| *exp > now);
            if e.access_hashes.len() >= 64 { e.access_hashes.drain(..e.access_hashes.len() - 63); }
            e.access_hashes.push((hash.clone(), now + token_secs() * 1000));
        })?;
        #[cfg(debug_assertions)]
        {
            let mut minted = MINTED.lock().unwrap();
            minted.retain(|_, at| at.elapsed() < Duration::from_secs(token_secs()));
            minted.insert(hash, Instant::now());
        }
        if current {
            self.live[i].repair.send_replace(false);
        }
        Ok(t)
    }
    /// Tests only: an access token of entry `i`'s current grant that has expired, the kind whose
    /// 401 starts the re-link (`mcp_request`). Used by the fake relay tests.
    #[cfg(test)]
    pub(crate) fn expired_current_token(&mut self, i: usize) -> String {
        let grant = random_token();
        self.saved.entry_mut(i).refresh_hashes.push(sha256_b64(&grant));
        let token = self.issue_access(i, &grant, false).unwrap();
        self.saved.entry_mut(i).access_hashes.clear();
        token
    }

    fn can_relink(&self, i: usize, token: &str) -> bool {
        self.saved.entry(i).recovery_hash.as_ref().is_some_and(|h| *h == sha256_b64(token))
    }
    fn access_ok(&self, i: usize, token: &str) -> bool {
        let (h, now) = (sha256_b64(token), crate::store::now());
        self.saved.entry(i).access_hashes.iter().any(|(x, exp)| *x == h && *exp > now)
    }
}

/// One entry's server. Its handlers see only that entry's credentials, so a token, code or
/// client of another entry fails here, before any project is looked up.
#[derive(Clone)]
struct At { s: Shared, i: usize }

/// Tests only: give `entry` a linked relay with a live connection, so it can take a turn
/// (`relay_ready`), until the returned guard drops (gemini/sim.rs).
#[cfg(test)]
pub(crate) fn test_relay(state: &Shared, entry: usize) -> TestRelay {
    let (tx, rx) = tokio::sync::watch::channel(Ok(()));
    let tx = Arc::new(tx);
    let mut g = state.lock().unwrap();
    while g.live.len() <= entry { g.grow(); }
    g.live[entry].transport = Arc::downgrade(&tx);
    g.saved.entry_mut(entry).relay = Some(serde_json::from_value(json!({
        "origin": "https://sim.invalid", "secret": "test", "linked": "https://sim.invalid/mcp", "title": name(entry),
        "tools": crate::tools::fingerprint(),
    })).unwrap());
    TestRelay { state: state.clone(), entry, _tx: tx, _rx: rx }
}

#[cfg(test)]
pub(crate) struct TestRelay {
    state: Shared,
    entry: usize,
    _tx: Arc<tokio::sync::watch::Sender<Result<(), String>>>,
    _rx: tokio::sync::watch::Receiver<Result<(), String>>,
}

#[cfg(test)]
impl Drop for TestRelay {
    fn drop(&mut self) {
        let mut g = self.state.lock().unwrap_or_else(|e| e.into_inner());
        g.saved.entry_mut(self.entry).relay = None;
        g.live[self.entry].transport = Default::default();
    }
}

/// Tests only: an access token for `entry`, as Gemini holds after linking (gemini/sim.rs).
#[cfg(test)]
pub(crate) fn test_access(state: &Shared, entry: usize) -> String {
    state.lock().unwrap().issue_access(entry, &random_token(), true).expect("test access token")
}

pub fn router(state: Shared, entry: usize) -> Router {
    Router::new()
        .route("/.well-known/oauth-protected-resource", get(resource_meta))
        .route("/.well-known/oauth-protected-resource/mcp", get(resource_meta))
        .route("/.well-known/oauth-authorization-server", get(as_meta))
        .route("/.well-known/openid-configuration", get(as_meta))
        .route("/authorize", get(authorize))
        .route("/token", post(token).layer(DefaultBodyLimit::max(16 * 1024)))
        .route("/mcp", post(mcp).get(|| async { StatusCode::METHOD_NOT_ALLOWED }))
        .layer(middleware::from_fn_with_state(
            Arc::new(tokio::sync::Semaphore::new(crate::relay::SLOTS)), check_request,
        ))
        .layer(middleware::from_fn_with_state(At { s: state.clone(), i: entry }, count_status))
        .with_state(At { s: state, i: entry })
}

async fn count_status(State(a): State<At>, req: Request, next: Next) -> Response {
    match req.uri().path() {
        "/authorize" => a.s.lock().unwrap().live[a.i].traffic.authorize += 1,
        "/token" => a.s.lock().unwrap().live[a.i].traffic.token += 1,
        _ => {}
    }
    let res = next.run(req).await;
    if !res.status().is_success() {
        a.s.lock().unwrap().record_status(a.i, res.status().as_u16());
    }
    res
}

pub fn loopback_router(state: Shared, port: u16) -> Router {
    router(state, 0).layer(middleware::from_fn_with_state(format!("127.0.0.1:{port}"), check_host))
}

async fn check_host(State(expected): State<String>, req: Request, next: Next) -> Response {
    // A same-origin GET may omit Origin even after DNS rebinding. The tunnel rewrites Host.
    let mut hosts = req.headers().get_all(header::HOST).iter();
    if hosts.next().is_none_or(|host| host != expected.as_str()) || hosts.next().is_some()
        || req.uri().authority().is_some_and(|host| host.as_str() != expected) {
        return StatusCode::FORBIDDEN.into_response();
    }
    next.run(req).await
}

async fn check_request(State(slots): State<Arc<tokio::sync::Semaphore>>, req: Request, next: Next) -> Response {
    // Gemini's connector is server-to-server. A top-level OAuth GET navigation needs no Origin.
    if req.headers().contains_key(header::ORIGIN) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if req.uri().path_and_query().is_some_and(|target| target.as_str().len() > MAX_TARGET) {
        return StatusCode::URI_TOO_LONG.into_response();
    }
    let Ok(_slot) = slots.try_acquire() else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    next.run(req).await
}

async fn resource_meta(State(a): State<At>) -> Result<Json<Value>, StatusCode> {
    let g = a.s.lock().unwrap();
    Ok(Json(resource_doc(&g.origin(a.i)?, g.saved.entry(a.i).scope(a.i))))
}

async fn as_meta(State(a): State<At>) -> Result<Json<Value>, StatusCode> {
    let g = a.s.lock().unwrap();
    Ok(Json(as_doc(&g.origin(a.i)?, g.saved.entry(a.i).scope(a.i))))
}

fn resource_doc(o: &str, scope: &str) -> Value {
    json!({
        "resource": format!("{o}/mcp"), "authorization_servers": [o],
        "scopes_supported": [scope], "bearer_methods_supported": ["header"]
    })
}

fn as_doc(o: &str, scope: &str) -> Value {
    json!({
        "issuer": o,
        "authorization_endpoint": format!("{o}/authorize"),
        "token_endpoint": format!("{o}/token"),
        "response_types_supported": ["code"],
        "grant_types_supported": ["authorization_code", "refresh_token"],
        "code_challenge_methods_supported": ["S256"],
        "scopes_supported": [scope],
        "token_endpoint_auth_methods_supported": ["client_secret_post", "client_secret_basic"],
    })
}

fn google_redirect(uri: &str) -> bool {
    let Ok(url) = url::Url::parse(uri) else { return false };
    uri.bytes().all(|b| b.is_ascii_graphic())
        && url.as_str() == uri
        && url.scheme() == "https"
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
        && url.fragment().is_none()
        && matches!(url.host_str(), Some("oauth-redirect.googleusercontent.com"
            | "oauth-redirect-sandbox.googleusercontent.com" | "oauth-redirect-test.googleusercontent.com"))
        && url.path().strip_prefix("/r/").is_some_and(|path| !path.is_empty())
}

fn urlencode(s: &str) -> String {
    s.bytes()
        .map(|b| {
            if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
                (b as char).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

fn oauth_params(pairs: impl IntoIterator<Item = (String, String)>) -> Option<HashMap<String, String>> {
    let mut params = HashMap::new();
    for (key, value) in pairs {
        if params.insert(key, value).is_some() { return None; }
    }
    Some(params)
}

/// The redirect back to Google after the authorization request has been validated.
fn code_redirect(q: &HashMap<String, String>, code: &str) -> Response {
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let sep = if get("redirect_uri").contains('?') { '&' } else { '?' };
    let mut to = format!("{}{sep}code={}", get("redirect_uri"), code);
    if !get("state").is_empty() {
        to.push_str("&state=");
        to.push_str(&urlencode(get("state")));
    }
    ([(header::CACHE_CONTROL, "no-store"), (header::REFERRER_POLICY, "no-referrer")], Redirect::to(&to)).into_response()
}

async fn authorize(State(a): State<At>, req: Request) -> Response {
    let invalid = || (StatusCode::BAD_REQUEST, "Invalid authorization request").into_response();
    let pairs = url::form_urlencoded::parse(req.uri().query().unwrap_or_default().as_bytes());
    let Some(q) = oauth_params(pairs.into_owned()) else { return invalid() };
    let get = |k: &str| q.get(k).map(String::as_str).unwrap_or("");
    let mut g = a.s.lock().unwrap();
    let Some(resource) = g.resource(a.i) else { return StatusCode::SERVICE_UNAVAILABLE.into_response() };
    let challenge = get("code_challenge");
    if get("response_type") != "code"
        || get("client_id") != g.saved.entry(a.i).client_id
        || !google_redirect(get("redirect_uri"))
        || get("code_challenge_method") != "S256"
        || challenge.len() != 43 || !B64.decode(challenge).is_ok_and(|bytes| bytes.len() == 32)
        || get("state").len() > 2048
        || q.get("resource").is_some_and(|r| *r != resource) {
        return invalid();
    }
    let now = Instant::now();
    let l = &mut g.live[a.i];
    l.codes.retain(|_, c| c.expires > now);
    let Some(expires) = l.linking_until.filter(|deadline| *deadline > now) else {
        return (StatusCode::FORBIDDEN, "No active link attempt").into_response();
    };
    if l.codes.len() >= MAX_CODES { return StatusCode::TOO_MANY_REQUESTS.into_response(); }
    let code = random_token();
    let attempt = l.attempt;
    l.codes.insert(code.clone(), Code {
        attempt,
        challenge: challenge.into(),
        redirect: get("redirect_uri").into(),
        resource,
        expires,
    });
    code_redirect(&q, &code)
}

fn basic_auth(headers: &HeaderMap) -> Option<(String, String)> {
    let raw = headers.get(header::AUTHORIZATION)?.to_str().ok()?.strip_prefix("Basic ")?;
    let text = String::from_utf8(base64::engine::general_purpose::STANDARD.decode(raw).ok()?).ok()?;
    let (a, b) = text.split_once(':')?;
    Some((a.to_string(), b.to_string()))
}

async fn token(State(a): State<At>, req: Request) -> Response {
    let auth = basic_auth(req.headers());
    let form = tokio::time::timeout(BODY_TIMEOUT, Form::<Vec<(String, String)>>::from_request(req, &())).await;
    let Form(pairs) = match form {
        Ok(Ok(form)) => form,
        Ok(Err(e)) => return e.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    let err = |e: &str| (StatusCode::BAD_REQUEST, Json(json!({ "error": e }))).into_response();
    let Some(f) = oauth_params(pairs) else { return err("invalid_request") };
    let get = |k: &str| f.get(k).cloned().unwrap_or_default();
    let (id, secret) = auth.unwrap_or_else(|| (get("client_id"), get("client_secret")));
    let i = a.i;
    let mut g = a.s.lock().unwrap();
    if id != g.saved.entry(i).client_id || !same_secret(&secret, &g.saved.entry(i).client_secret) {
        log::add(format!("token: bad client{}", tag(i)));
        return (StatusCode::UNAUTHORIZED, Json(json!({ "error": "invalid_client" }))).into_response();
    }
    let Some(resource) = g.resource(i) else { return err("invalid_target") };
    if f.get("resource").is_some_and(|r| *r != resource) { return err("invalid_target"); }
    // The link attempt this token belongs to, when known (a code, or a refresh token from one).
    let grant_type = get("grant_type");
    let new_grant = grant_type == "authorization_code";
    let (refresh, code_attempt) = match grant_type.as_str() {
        "authorization_code" => {
            let l = &mut g.live[i];
            let Some(c) = l.codes.remove(&get("code")) else { return err("invalid_grant") };
            if c.expires <= Instant::now() || c.attempt != l.attempt || c.resource != resource
                || c.redirect != get("redirect_uri") || sha256_b64(&get("code_verifier")) != c.challenge {
                return err("invalid_grant");
            }
            (random_token(), Some(c.attempt))
        }
        "refresh_token" => {
            let r = get("refresh_token");
            if !g.saved.entry(i).refresh_hashes.contains(&sha256_b64(&r)) {
                return err("invalid_grant");
            }
            let attempt = g.live[i].refreshed.get(&sha256_b64(&r)).copied();
            (r, attempt) // non-rotating, as Gemini requires
        }
        _ => return err("unsupported_grant_type"),
    };
    let Ok(access) = g.issue_access(i, &refresh, new_grant) else {
        log::add("token: could not save the grant".into());
        return StatusCode::SERVICE_UNAVAILABLE.into_response();
    };
    if let Some(attempt) = code_attempt {
        let now = Instant::now();
        let Inner { live, saved, .. } = &mut *g;
        let l = &mut live[i];
        if new_grant {
            l.refreshed.insert(sha256_b64(&refresh), attempt);
            l.refreshed.retain(|h, _| saved.entry(i).refresh_hashes.contains(h));
        }
        let linked = &mut l.linked;
        linked.retain(|_, (_, t)| now.duration_since(*t) < Duration::from_secs(3600));
        linked.retain(|hash, _| saved.entry(i).access_hashes.iter().any(|(h, _)| h == hash));
        linked.insert(sha256_b64(&access), (attempt, now));
    }
    log::add(format!("token issued ({grant_type}){}", tag(i)));
    ([(header::CACHE_CONTROL, "no-store"), (header::PRAGMA, "no-cache")], Json(json!({
        "access_token": access, "token_type": "Bearer", "expires_in": token_secs(),
        "refresh_token": refresh, "scope": g.saved.entry(i).scope(i)
    })))
    .into_response()
}

/// Log suffix naming entries after the first.
fn tag(i: usize) -> String {
    if i == 0 { String::new() } else { format!(" [entry {}]", i + 1) }
}

/// The entry's own identity throughout: its title (Gemini names the entry after it) and
/// instructions that name it.
fn initialize_result(req: &Value, i: usize, entry: &Entry) -> Value {
    let asked = req.pointer("/params/protocolVersion").and_then(Value::as_str).unwrap_or(PROTOCOL);
    let version = if ["2025-11-25", "2025-06-18", "2025-03-26"].contains(&asked) { asked } else { PROTOCOL };
    let server = if entry.legacy(i) { crate::relay::legacy_script(i) } else { crate::relay::script(i) };
    let title = entry.title(i);
    json!({
        "protocolVersion": version,
        "capabilities": { "tools": { "listChanged": false } },
        "serverInfo": { "name": server, "title": title, "version": env!("CARGO_PKG_VERSION") },
        "instructions": tools::INSTRUCTIONS.replace(&name(0), &title)
    })
}

#[cfg(debug_assertions)]
mod prompt_probe;

fn rpc_err(id: Value, code: i64, msg: &str) -> Response {
    Json(json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": msg } })).into_response()
}

/// A call's outcome as Gemini reads it (`result`) and as the app's trace shows it.
#[derive(Default)]
pub(crate) struct Told {
    pub result: Value,
    pub failed: bool,
    /// A short, human summary.
    pub shown: String,
    pub detail: Value,
    pub images: Value,
    pub research: Value,
    pub recall_output: Option<Value>,
    /// The saved result of a project action (shell/checks.rs).
    pub check: Option<Value>,
    /// A command ended, and the result says how.
    pub ended: bool,
    /// An edit of several files: each with its own summary and diff.
    pub files: Value,
}

impl Told {
    /// The command whose end this result says.
    fn final_command(&self) -> Option<&str> { self.recall_output.as_ref().filter(|_| self.ended).and_then(Value::as_str) }

    pub(crate) fn of(tool: &str, outcome: Result<Value, String>, harness: bool) -> Self {
        let mut v = match outcome {
            Ok(v) => v,
            // The trace shows the first sentence; the rest is guidance for Gemini.
            Err(e) => return Self { shown: e.split(". ").next().unwrap_or("").chars().take(120).collect(), result: json!({ "error": e }), failed: true, ..Default::default() },
        };
        let script = tool == crate::script::TOOL;
        let mut told = Self { failed: tool == "mcp_call" && v["isError"] == true || script && v["error"].is_string(), ..Default::default() };
        let mut take = |name: &str| v.as_object_mut().and_then(|o| o.remove(name));
        if matches!(tool, "exec_command" | "run_action" | "write_stdin") { told.recall_output = take("recall_output"); }
        // The diff is for the app's trace only; Gemini already knows what it changed.
        let diff = take("diff");
        // A look's previews are for the trace (vision/preview.rs); Gemini saw the file.
        if let Some(images) = take("images") { told.images = images; }
        // A research job's record is the app's own (research.rs): it goes with the step, not to Gemini.
        if let Some(record) = take("research") { told.research = record; }
        let several = v.get_mut("files").and_then(Value::as_array_mut).filter(|_| matches!(tool, "edit_file" | "edit_many_files"));
        let several = several.map(|files| files.iter_mut().map(|file| {
            let one = Self::of(tool, Ok(file.take()), harness);
            *file = one.result;
            // A file that had its change already is not one more edit.
            let shown = if file["note"].is_string() { "+0 −0".into() } else { one.shown };
            let mut step = json!({ "path": file["path"], "summary": shown, "detail": one.detail });
            if file["created"] == true { step["created"] = json!(true); }
            step
        }).collect::<Vec<_>>());
        told.check = v.get("check_id").filter(|id| tool == "run_action" && id.is_string()).cloned();
        told.ended = told.recall_output.is_some() && v.get("exit_code").is_some();
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        told.shown = if let Some(files) = several {
            let count = |sign: char| files.iter().filter_map(|f| f["summary"].as_str()?.split(' ').find_map(|part| part.strip_prefix(sign)?.parse::<usize>().ok())).sum::<usize>();
            let shown = format!("+{} −{}", count('+'), count('−'));
            told.files = files.into();
            shown
        } else if script && v["running"] != true {
            if told.failed { "failed".into() } else { plural(v["calls"].as_u64().unwrap_or(0) as usize, "call") }
        } else if told.failed {
            "MCP tool returned an error".into()
        } else if let Some(d) = diff.as_ref().and_then(Value::as_str) {
            let (mut add, mut del) = (0usize, 0usize);
            for line in d.lines() {
                if line.starts_with("+++ ") || line.starts_with("--- ") { continue; }
                if line.starts_with('+') { add += 1; } else if line.starts_with('-') { del += 1; }
            }
            format!("+{add} −{del}")
        } else if let (Some(d), Some(n)) = (v["completed"].as_u64(), v["steps"].as_u64()) {
            format!("{d} of {n} done")
        } else if let Some(e) = v["entries"].as_array() {
            plural(e.len(), "item")
        } else if v["running"] == true {
            "still running".into()
        } else if let Some(c) = v["exit_code"].as_i64() {
            format!("exit {c}")
        } else if let Some(to) = v["moved_to"].as_str() {
            // web_fetch: another site; the next call reads it (and asks again).
            format!("moved to {}", url::Url::parse(to).ok().and_then(|u| u.host_str().map(|h| h.trim_start_matches("www.").to_string())).unwrap_or_else(|| "another site".into()))
        } else if v["pdf"] == true {
            "a PDF".into()
        } else if let Some(c) = v["content"].as_str() {
            plural(c.lines().count(), "line")
        } else if let Some(s) = v["summary"].as_str() {
            s.to_string()
        } else if tool == "step_for_you" && v["status"] == "skipped" {
            "skipped".into()
        } else if v["away"] == true {
            let took: Vec<_> = v["answers"].as_array().into_iter().flatten().filter_map(|a| a["selected"][0].as_str()).collect();
            format!("you were away: {}", took.join(", ")).chars().take(120).collect()
        } else if v["answer"].is_string() {
            "answered".into()
        } else {
            "done".into()
        };
        // Kept with the chat, so keep it small. A Harness² run chat keeps more: its
        // saved calls are the evidence its editors read, and Harness² warns that
        // outputs cut below about 10,000 characters make editors see faults that are
        // not there (`spec.obs_trunc`). Run chats exist only in developer mode.
        // A look's answer (vision.rs) shows what Gemini saw.
        let cap = if harness { 32_000 } else { 8000 };
        told.detail = if script { crate::script::detail(&v) } else { None }.or(diff).or_else(|| v.get("output").or_else(|| v.get("answer")).cloned()).and_then(|d| d.as_str().map(|s| {
            let n = s.chars().count();
            if n > cap { format!("{}\n[... {} more characters]", s.chars().take(cap).collect::<String>(), n - cap) } else { s.to_string() }
        })).map_or(Value::Null, Value::from);
        told.result = v;
        told
    }
}

/// The project a call works in, for its hooks, and how long they have.
fn hook_of(admitted: &Result<crate::chat::Admit, String>) -> Option<(crate::hooks::Scope, Instant)> {
    admitted.as_ref().ok().and_then(|admit| admit.hook_scope().map(|scope| (scope, admit.deadline)))
}

async fn run_admitted(admitted: Result<crate::chat::Admit, String>, tool: &str, args: &Value, caller: crate::binding::Caller, page: crate::gemini::Page) -> Result<Value, String> {
    match admitted {
        Ok(a) if crate::agents::TOOLS.contains(&tool) => crate::agents::call(a.dest.turn, a.deadline, tool, args).await,
        Ok(a) if tool == crate::script::TOOL => crate::script::call(a, caller, page, args).await,
        Ok(a) if crate::chat::interaction::TOOLS.contains(&tool) => crate::chat::interaction::call(a, tool, args.clone()).await,
        Ok(a) if tool == "recall" => {
            let args = args.clone();
            let deadline = a.deadline;
            let lookup = tokio::task::spawn_blocking(move ||
                crate::chat::recall::call(&a.dest.chat, &a.project, &args, deadline));
            match tokio::time::timeout_at(deadline.into(), lookup).await {
                Ok(Ok(result)) => result,
                Ok(Err(_)) => Err("Could not read recall history.".into()),
                Err(_) => Err("Recall took too long.".into()),
            }
        }
        // Answered now on another page (vision.rs), unless the real file was asked for.
        Ok(a) if matches!(tool, "screenshot" | "generate_image" | "generate_video" | "generate_music") || (tool == "view_media" && args["attach"] != true) => crate::vision::call(&a, tool, args).await,
        Ok(a) if tool == "deep_research" => crate::research::call(&a, args).await,
        Ok(a) if tool == "view_media" && a.dest.worker.is_some() => Err(crate::chat::interaction::MEDIA_ROOT_ONLY.into()),
        Ok(a) if tool == "view_media" => match tools::call_in(a.dest.chat.clone(), a.project, a.deadline, tool, args).await {
            Ok(file) => crate::chat::interaction::queue_media(&a.dest, &file),
            Err(e) => Err(e),
        },
        Ok(a) if tool == "web_fetch" => {
            let read = tokio::select! {
                biased;
                _ = crate::chat::wait_for_stop(a.dest.turn) => Err("The web fetch was stopped.".into()),
                result = tools::call_in(a.dest.chat.clone(), a.project.clone(), a.deadline, tool, args) => result,
            };
            // A PDF with a question: Gemini reads the file itself on an extra page, as
            // view_media does, from the copy just downloaded (web_fetch.rs `cached_pdf`).
            match read {
                Ok(page) if page["pdf"] == true && args.get("question").is_some() => crate::vision::call(&a, tool, args).await,
                other => other,
            }
        }
        Ok(a) if crate::mcp_client::TOOLS.contains(&tool) => {
            let turn = a.dest.turn;
            tokio::select! {
                biased;
                _ = crate::chat::wait_for_stop(turn) => Err("The MCP request was stopped.".into()),
                result = tools::call_admitted(a, tool, args) => result,
            }
        }
        Ok(a) if matches!(tool, "exec_command" | "write_stdin") => { let turn = a.dest.turn; crate::shell::TURN.scope(turn, tools::call_admitted(a, tool, args)).await }
        Ok(a) => tools::call_admitted(a, tool, args).await,
        Err(e) => Err(e),
    }
}

/// What the project's type checker and hooks say after a call.
async fn after_call(hook: Option<(crate::hooks::Scope, Instant)>, turn: Option<u64>, tool: &str, args: &Value, outcome: &mut Result<Value, String>) {
    let Some((mut scope, deadline)) = hook else { return };
    // Refresh root in case `apart::route` moved the chat into its own copy during the call.
    if let Some(root) = turn.and_then(crate::chat::run_info).map(|info| info.project) {
        scope.root = root;
    }
    match outcome {
        Ok(value) if tool == "mcp_call" && value["isError"] == true => {
            let mut error = value["error"].as_str().unwrap_or("MCP tool returned an error.").to_owned();
            crate::hooks::failed(&scope, tool, args, deadline, &mut error).await;
            value["error"] = json!(error);
        }
        Ok(value) if tool == crate::script::TOOL && value["error"].is_string() => {
            let mut error = value["error"].as_str().unwrap_or_default().to_owned();
            crate::hooks::failed(&scope, tool, args, deadline, &mut error).await;
            value["error"] = json!(error);
        }
        Ok(value) => {
            crate::type_errors::after(&scope, deadline, value).await;
            crate::hooks::post(&scope, tool, args, deadline, value).await;
        }
        Err(error) => crate::hooks::failed(&scope, tool, args, deadline, error).await,
    }
}

/// A call as its step in the chat.
fn step(tool: &str, args: Value, told: &Told, ms: u64, dest: Option<&crate::chat::Dest>, denied: Option<String>) -> Value {
    let (result, is_error) = (&told.result, told.failed);
    // Gemini's time is over and the user's is not: the call waits for them (chat/late.rs).
    let waits = dest.and_then(|d| crate::chat::late::step_of(d, tool, &args, result["error"].as_str()));
    let trace_args = if tool == "remember" && !is_error {
        // The step shows what was saved: the note goes into every new chat from now on.
        // An offered one is not saved, and the user answers it under the reply.
        let mut kept = json!({ "scope": args["scope"], "text": args["text"] });
        if crate::agent_files::suggests(&args).unwrap_or(false) { kept["suggest"] = json!(true); }
        kept
    } else if tool == "remember" {
        json!({ "scope": args["scope"], "bytes": args["text"].as_str().map_or(0, str::len) })
    } else if is_error && args.get("context_folder").is_some() {
        // An invalid call may have supplied a local path where an alias was expected.
        tools::context_argument(tool, &args).ok().flatten()
            .map_or_else(|| json!({}), |alias| json!({ "context_folder": alias }))
    } else { args };
    let mut event = json!({ "name": tool, "args": trace_args, "ok": !is_error, "summary": told.shown, "ms": ms, "detail": told.detail, "images": told.images, "time": crate::store::now() });
    if let Some(id) = &told.recall_output { event["recall_output"] = id.clone(); }
    if told.ended && result["exit_code"] != 0 { event["command_failed"] = json!(true); }
    if let Some(id) = &told.check { event["check"] = id.clone(); }
    if !told.files.is_null() { event["files"] = told.files.clone(); }
    if let Some(errors) = result.get("type_errors").filter(|_| !is_error) { event["type_errors"] = errors.clone(); }
    if let Some(reason) = denied { event["denialReason"] = json!(reason); }
    // Its answer finds the step by this name.
    if let Some(step) = waits { (event["waits"], event["summary"]) = (json!(step), json!("Waits for you")); }
    if !told.research.is_null() { event["research"] = told.research.clone(); }
    // The steps of its calls name it (`script`).
    if tool == crate::script::TOOL && result["script"].is_string() { event["run"] = result["script"].clone(); }
    // A write that made a new file reads "Created" in the trace (fresh-user test 2026-12-13).
    if tool == "write_file" && !is_error && result["created"] == json!(true) { event["created"] = json!(true); }
    // Where an image was saved, which can differ from the path asked for (format, a -2 sibling).
    if matches!(tool, "save_image" | "generate_image" | "generate_video" | "generate_music") && !is_error {
        if let Some(path) = result["path"].as_str() { event["saved"] = json!(path); }
    }
    event
}

/// A call that a script asks for (script.rs), for the running reply `dest` and no other. It is checked, asked about,
/// recorded and undone like a call of Gemini's own. The result goes to the script.
pub(crate) fn nested(caller: crate::binding::Caller, page: crate::gemini::Page, dest: crate::chat::Dest, script: String, tool: String, args: Value)
    -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Value, String>> + Send>> {
    // Boxed: a script is a call too.
    Box::pin(crate::shell::hold_final_read(async move {
        let arrived = Instant::now();
        let _in_flight = in_flight(caller, page);
        let args = tools::arguments::tidy(&tool, args);
        let (mut dest, mut denied) = (Some(dest), None);
        let admitted = match tools::context_argument(&tool, &args).and_then(|_| tools::arguments::check(&tool, &args)) {
            Ok(()) => crate::chat::authorize_caller(caller, &mut dest, &mut denied, &tool, &args, arrived).await,
            Err(error) => Err(error),
        };
        let hook = hook_of(&admitted);
        let mut outcome = run_admitted(admitted, &tool, &args, caller, page).await;
        after_call(hook, dest.as_ref().map(|d| d.turn), &tool, &args, &mut outcome).await;
        let mut told = Told::of(&tool, outcome, false);
        if let Some(command) = told.final_command() { crate::shell::heard(command); }
        let ms = arrived.elapsed().as_millis() as u64;
        log::add_event(format!("  script: {tool} -> {} in {ms} ms", if told.failed { "ERROR" } else { "ok" }), log::Event::Tool { failed: told.failed });
        let mut event = step(&tool, args, &told, ms, dest.as_ref(), denied);
        event["script"] = json!(script);
        crate::chat::tool_event_caller(caller, page, dest, event, &mut told.result, None, 0).await;
        match told.result["error"].as_str().filter(|_| told.failed) { Some(error) => Err(error.into()), None => Ok(told.result) }
    }))
}

/// Holds the reply open for a call that runs.
fn in_flight(caller: crate::binding::Caller, page: crate::gemini::Page) -> (Option<crate::chat::InFlight>, Option<crate::chat::HollowInFlight>) {
    match caller {
        crate::binding::Caller::Hollow(stream) => (None, Some(crate::chat::HollowInFlight::start(stream))),
        _ => (Some(crate::chat::InFlight::start(page)), None),
    }
}

async fn mcp(State(a): State<At>, request: Request) -> Response {
    crate::shell::hold_final_read(mcp_request(a, request)).await
}

/// Longest hold `PROGRAVITY_HOLD_CALL_MS` may set, so a typo cannot park a call for good.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
const MAX_CALL_HOLD: Duration = Duration::from_secs(120);

/// Debug builds with PROGRAVITY_HOLD_CALL_MS=<ms>: how long every `tools/call` waits before it
/// counts as arrived, so the call reaches binding as a late call. This makes the attribution
/// check "a call held across Stop" repeatable instead of needing Stop inside a 1–3 s window.
/// Release builds never hold a call: the call site is
/// debug-only, and this returns `None` there so the release test can show it.
#[cfg_attr(not(debug_assertions), allow(dead_code))]
fn call_hold(value: Option<&str>) -> Option<Duration> {
    #[cfg(debug_assertions)]
    {
        let ms = value?.trim().parse::<u64>().ok().filter(|&ms| ms > 0)?;
        Some(Duration::from_millis(ms).min(MAX_CALL_HOLD))
    }
    #[cfg(not(debug_assertions))]
    {
        let _ = value;
        None
    }
}

/// What a tool call carries that could tie it to its page turn, as names and sizes only: no
/// header value, request id or metadata value is logged (repo review 2026-12-12).
#[cfg(debug_assertions)]
fn probe_summary(headers: &axum::http::HeaderMap, req: &Value) -> String {
    fn shape(v: &Value) -> String {
        match v {
            Value::String(s) => format!("string({})", s.len()),
            Value::Number(_) => "number".into(),
            Value::Object(o) => format!("object({})", o.len()),
            Value::Array(a) => format!("array({})", a.len()),
            Value::Bool(_) => "bool".into(),
            Value::Null => "null".into(),
        }
    }
    let headers: Vec<String> = headers.iter().map(|(k, v)| format!("{}({})", k.as_str(), v.len())).collect();
    let keys: Vec<&String> = req["params"].as_object().map(|o| o.keys().collect()).unwrap_or_default();
    let meta: Vec<String> = req["params"]["_meta"].as_object().into_iter().flatten()
        .map(|(k, v)| format!("{k}={}", shape(v))).collect();
    format!("id={} params={keys:?} meta={meta:?} headers={headers:?}", shape(&req["id"]))
}

/// On a request that came over the relay: its connection notes itself when an answer has gone out.
#[derive(Clone)]
pub struct Relayed;
/// On the answer to such a request that held the tool list.
#[derive(Clone)]
pub struct ToolList;

async fn mcp_request(a: At, request: Request) -> Response {
    #[cfg_attr(not(debug_assertions), allow(unused_mut))]
    let mut arrived = Instant::now();
    let (s, i) = (a.s, a.i);
    let relayed = request.extensions().get::<Relayed>().is_some();
    #[cfg(debug_assertions)]
    let probe_headers = request.headers().clone();
    let bearer = request.headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::to_string);
    // The current grant can expire while a body is arriving. Both checks must signal repair
    // and return the same challenge. An unknown or superseded grant must never start a link.
    let unauthorized = || {
        let g = s.lock().unwrap();
        if bearer.as_deref().is_some_and(|t| g.access_ok(i, t)) { return None; }
        if bearer.as_deref().is_some_and(|t| g.can_relink(i, t)) {
            g.live[i].repair.send_if_modified(|pending| {
                if *pending { return false; }
                *pending = true;
                true
            });
        }
        let o = g.live[i].origin.clone().unwrap_or_default();
        drop(g);
        log::add(format!("mcp 401 ({}){}", if bearer.is_some() { "expired or unknown token" } else { "no token" }, tag(i)));
        // Google asks for reauthorization even with the RFC 6750 invalid_token challenge.
        let error = if bearer.is_some() { ", error=\"invalid_token\"" } else { "" };
        let challenge = format!("Bearer resource_metadata=\"{o}/.well-known/oauth-protected-resource/mcp\"{error}");
        Some((StatusCode::UNAUTHORIZED, [(header::WWW_AUTHENTICATE, challenge)]).into_response())
    };
    if let Some(response) = unauthorized() { return response; }
    let body = match tokio::time::timeout(BODY_TIMEOUT, String::from_request(request, &())).await {
        Ok(Ok(body)) => body,
        Ok(Err(e)) => return e.into_response(),
        Err(_) => return StatusCode::REQUEST_TIMEOUT.into_response(),
    };
    if let Some(response) = unauthorized() { return response; }
    let Ok(req) = serde_json::from_str::<Value>(&body) else { return rpc_err(Value::Null, -32700, "Parse error") };
    let method = req.get("method").and_then(Value::as_str).unwrap_or("");
    {
        let mut g = s.lock().unwrap();
        let t = &mut g.live[i].traffic;
        match method {
            "initialize" => t.init += 1,
            "tools/list" => t.list += 1,
            "tools/call" => t.call += 1,
            _ => {}
        }
    }
    let tool = req.pointer("/params/name").and_then(Value::as_str).unwrap_or("");
    let logged_method = match method {
        "initialize" | "ping" | "tools/list" | "tools/call" | "notifications/initialized" => method,
        _ => "unknown method",
    };
    log::add(format!("mcp {logged_method}{}", tag(i)));
    #[cfg(debug_assertions)]
    if method == "tools/call" {
        if let Some(hold) = call_hold(std::env::var("PROGRAVITY_HOLD_CALL_MS").ok().as_deref()) {
            log::add(format!("probe hold: tools/call held {} ms{}", hold.as_millis(), tag(i)));
            tokio::time::sleep(hold).await;
            arrived = Instant::now();
        }
    }
    // Debug builds with PROGRAVITY_CALL_PROBE=1: what a tool call carries that could tie it to its page
    // turn. Never arguments, tokens or cookies.
    #[cfg(debug_assertions)]
    if method == "tools/call" && std::env::var("PROGRAVITY_CALL_PROBE").as_deref() == Ok("1") {
        log::add(format!("probe call{} {}", tag(i), probe_summary(&probe_headers, &req)));
    }
    let Some(id) = req.get("id").cloned() else { return StatusCode::ACCEPTED.into_response() }; // notification
    if method == "tools/list" {
        let mut g = s.lock().unwrap();
        if !relayed { g.tools_read(i, Duration::ZERO); }
        let l = &mut g.live[i];
        // Only a token from the attempt now running counts; an older one never overwrites it.
        if let Some((a, _)) = bearer.as_ref().and_then(|b| l.linked.get(&sha256_b64(b))).copied() {
            if a == l.attempt {
                l.listed = Some(a);
            }
        }
    }
    #[cfg(debug_assertions)]
    if i == 0 && std::env::var("PROGRAVITY_PROMPT_PROBE").as_deref() == Ok("1") {
        let discovery = match method {
            "initialize" => Some(initialize_result(&req, i, s.lock().unwrap().saved.entry(i))),
            "tools/list" => Some(json!({ "tools": tools::advertised() })),
            _ => None,
        };
        if let Some(result) = prompt_probe::response(method, &req["params"], discovery) {
            return match result {
                Ok(result) => Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response(),
                Err((code, message)) => rpc_err(id, code, message),
            };
        }
    }
    let result = match method {
        "initialize" => initialize_result(&req, i, s.lock().unwrap().saved.entry(i)),
        "ping" => json!({}),
        "tools/list" => json!({ "tools": tools::advertised() }),
        "tools/call" if tools::MEDIA_EXPERIMENT_TOOLS.contains(&tool) && !tools::media_experiment_enabled() => {
            tool_result(&json!({ "error": "Unknown tool" }), true)
        }
        "tools/call" => {
            use crate::{binding::Caller, chat::InFlight, gemini::Page};
            let args = tools::arguments::tidy(tool, req.pointer("/params/arguments").cloned().unwrap_or(json!({})));
            // A call belongs to the running turn whose page channel announced its entry.
            // Keep the candidate turns in flight while matching the announcement.
            let (pages, hollow_streams) = crate::chat::sent_callers();
            let idle = pages.is_empty() && hollow_streams.is_empty();
            let held: Vec<_> = pages.iter().copied().map(InFlight::start).collect();
            let held_hollow: Vec<_> = hollow_streams.iter().copied().map(crate::chat::HollowInFlight::start).collect();
            // Questions and plan approval need a unique caller too: an answer must reach only its turn.
            let control = crate::agents::TOOLS.contains(&tool) || crate::chat::interaction::TOOLS.contains(&tool) || tool == "recall";
            let attribution = crate::binding::caller_with_hollow(i, arrived, pages.clone(), hollow_streams.clone()).await;
            let caller = attribution.caller;
            #[cfg(debug_assertions)]
            if std::env::var("PROGRAVITY_CALL_PROBE").as_deref() == Ok("1") {
                let token = bearer.as_deref().map_or_else(|| "no token".into(), probe_token_age);
                log::add(format!("probe binding{} {:?}: {}; token {token}", tag(i), attribution.refusal,
                    crate::binding::probe(caller, arrived)));
            }
            let page = match caller { Caller::Page(p) => p, Caller::Hollow(_) | Caller::Nobody => Page::from_entry(i) };
            let _in_flight = in_flight(caller, page);
            drop(held);
            drop(held_hollow);
            match caller {
                Caller::Page(p) if p != Page::from_entry(i) => log::add(format!("  called by page {} through entry {}", p.entry() + 1, i + 1)),
                Caller::Hollow(sid) => log::add(format!("  called by hollow stream {sid} through entry {}", i + 1)),
                Caller::Nobody => log::add("  no single running page announced this entry".into()),
                _ => {}
            }
            let t0 = arrived;
            let mut dest = None;
            let mut denial_reason = None;
            let admitted = if idle && !control {
                Err(crate::chat::no_running_chat(page))
            } else if caller == Caller::Nobody {
                Err(refusal_text(&s.lock().unwrap().saved, i, attribution.refusal))
            } else if let Err(error) = tools::context_argument(tool, &args).and_then(|_| tools::arguments::check(tool, &args)) {
                Err(error) // Before the user is asked to approve it.
            } else {
                crate::chat::authorize_caller(caller, &mut dest, &mut denial_reason, tool, &args, t0).await
            };
            let was_admitted = admitted.is_ok();
            let turn = dest.as_ref().map(|d| d.turn);
            if let Some(turn) = turn { crate::chat::rounds::starts(turn, t0); }
            let hook = hook_of(&admitted);
            let call = dest.as_ref().filter(|_| was_admitted).map(|d| crate::chat::tool_started(d, tool, &args));
            #[cfg(debug_assertions)]
            let media = (was_admitted && tools::MEDIA_EXPERIMENT_TOOLS.contains(&tool))
                .then(|| crate::experiment::media::call(tool, &args));
            #[cfg(not(debug_assertions))]
            let media: Option<Result<Value, String>> = None;
            let (mut outcome, media) = match media {
                // Only the summary reaches the trace and retry history.
                Some(Ok(item)) => (Ok(json!({ "summary": "Media returned" })), Some(item)),
                Some(Err(error)) => (Err(error), None),
                None => (run_admitted(admitted, tool, &args, caller, page).await, None),
            };
            after_call(hook, dest.as_ref().map(|d| d.turn), tool, &args, &mut outcome).await;
            let harness = dest.as_ref().is_some_and(|d| crate::store::chat_harness(&d.chat).is_some());
            let mut told = Told::of(tool, outcome, harness);
            let is_error = told.failed;
            let ms = t0.elapsed().as_millis() as u64;
            // Log schema-backed names only. Unknown tool or field names are caller-controlled.
            let schemas = LOG_SCHEMAS.get_or_init(tools::advertised);
            let schema = schemas.as_array().and_then(|items| items.iter().find(|item| item["name"] == tool));
            let fields = schema.and_then(|item| item["inputSchema"]["properties"].as_object()).into_iter().flatten()
                .filter_map(|(key, _)| args.get(key).map(|value| {
                    format!("{key}:{}", value.as_str().map_or_else(|| value.to_string().len(), str::len))
                }))
                .collect::<Vec<_>>().join(" ");
            let logged_tool = schema.map_or("unknown tool", |_| tool);
            log::add_event(
                format!("  {logged_tool} [{fields}] -> {} in {ms} ms", if is_error { "ERROR" } else { "ok" }),
                log::Event::Tool { failed: is_error },
            );
            let mut completions = dest.as_ref().and_then(|d| crate::chat::command_completions(d.turn, told.final_command()));
            let mut can_steer = media.is_none() && was_admitted && !matches!(caller, Caller::Nobody)
                && !(is_error && crate::chat::interaction::TOOLS.contains(&tool));
            if !control && (pages.len() + hollow_streams.len()) > 1 {
                can_steer &= dest.as_ref().is_some_and(crate::chat::interaction::steering_pending);
                // User steering and command notices require an unambiguous caller.
                // Re-read currently active callers intersected with the original cohort (plus `caller`)
                // so a sibling that cleanly completed during tool execution never causes a false Gap.
                if can_steer || completions.as_ref().is_some_and(|c| !c.is_empty()) {
                    let (cur_pages, cur_hollow) = crate::chat::sent_callers();
                    let still_pages: Vec<_> = pages.into_iter()
                        .filter(|p| cur_pages.contains(p) || caller == Caller::Page(*p))
                        .collect();
                    let still_hollow: Vec<_> = hollow_streams.into_iter()
                        .filter(|id| cur_hollow.contains(id) || caller == Caller::Hollow(*id))
                        .collect();
                    if crate::binding::unique_caller_with_hollow(i, arrived, still_pages, still_hollow).await != caller {
                        can_steer = false;
                        completions = None;
                    }
                }
            }
            let notices = completions.as_ref().and_then(crate::shell::Completions::text);
            if let Some(notices) = &notices {
                if !told.result.is_object() { told.result = json!({ "result": told.result }); }
                told.result["command_completions"] = json!(notices);
            }
            let tokens = if dest.is_some() {
                let (args, result) = (args.clone(), media.as_ref().unwrap_or(&told.result).clone());
                tokio::task::spawn_blocking(move || crate::tokens::tool_call(&args, &result))
                    .await.unwrap_or(crate::tokens::WINDOW)
            } else { 0 };
            let mut event = step(tool, args, &told, ms, dest.as_ref(), denial_reason);
            if let Some(call) = call { event["call"] = json!(call); }
            let mut result = told.result;
            crate::chat::tool_event_caller(caller, page, dest, event, &mut result, can_steer.then_some(&id), tokens).await;
            if let Some(batch) = &mut completions { batch.delivered(); }
            if let Some(note) = turn.and_then(crate::chat::rounds::ends) {
                if !result.is_object() { result = json!({ "result": result }); }
                result["note_from_progravity"] = json!(note);
            }
            if let Some(item) = media {
                let mut content: Vec<_> = notices.into_iter().map(|text| json!({ "type": "text", "text": text })).collect();
                content.push(item);
                return Json(json!({ "jsonrpc": "2.0", "id": id, "result": { "content": content } })).into_response();
            }
            // The same object as structuredContent too (MCP 2025-06-18+); the text stays for clients
            // that read only text.
            let mut response = tool_result(&result, is_error);
            if let Some(notices) = notices {
                result.as_object_mut().expect("tool result with command notices is an object").remove("command_completions");
                response["content"][0]["text"] = json!(format!("{notices}\n\n{}", model_text(&result)));
            }
            response
        }
        _ => return rpc_err(id, -32601, "Method not found"),
    };
    let mut response = Json(json!({ "jsonrpc": "2.0", "id": id, "result": result })).into_response();
    if method == "tools/list" { response.extensions_mut().insert(ToolList); }
    response
}

/// What Gemini is told when a call cannot be tied to one running turn. Never names another
/// chat; it names connections only by their titles, which Gemini already sees.
fn refusal_text(saved: &Saved, i: usize, refusal: Option<crate::binding::Refusal>) -> String {
    use crate::binding::Refusal;
    let here = saved.entry(i).title(i);
    match refusal {
        Some(Refusal::Foreign(Some(own))) if own != i => format!(
            "This call came through {here}, which belongs to another chat, so it was refused. Call the tool again through {}.",
            saved.entry(own).title(own)
        ),
        Some(Refusal::Owed(left)) => format!(
            "An earlier turn on {here} was stopped while Gemini was starting a tool call, and that call may still arrive, so calls through {here} are refused for about {} more seconds. Wait, then call the tool again.",
            left.as_secs().max(1)
        ),
        // Seen live 2026-12-12: without the last sentence, a chat whose own call was refused
        // beside a crossed one tried every other connector and gave up.
        _ => format!("No single running chat could be identified as using {here} when this call came, so it was refused. Call the tool again through the connector this chat was told to use. Any other Progravity connector belongs to another chat and refuses the call."),
    }
}

/// Debug probe: how old the call's access token is. Gemini
/// refreshes only when a token expires (`PROGRAVITY_DEV_TOKEN_SECS` shortens that), so this
/// shows whether a token could be tied to the turn that was running when it was issued.
#[cfg(debug_assertions)]
static MINTED: std::sync::LazyLock<Mutex<HashMap<String, Instant>>> = std::sync::LazyLock::new(Default::default);

#[cfg(debug_assertions)]
fn probe_token_age(token: &str) -> String {
    MINTED.lock().unwrap().get(&sha256_b64(token))
        .map_or_else(|| "issued before this run".into(), |at| format!("issued {} ms before", at.elapsed().as_millis()))
}

pub(crate) fn tool_result(result: &Value, is_error: bool) -> Value {
    json!({ "content": [{ "type": "text", "text": model_text(result) }], "isError": is_error, "structuredContent": result })
}

/// The text Gemini reads for a tool result (it never sees `structuredContent`: the 2026-12-05
/// probe with synthetic results). Multi-line file text and command output go
/// raw after the other fields, as Gemini CLI shows files, instead of JSON-escaped: about 8 % fewer
/// tokens on this repository's files (measured 2026-12-12), and edit_file needs the exact text.
/// Carriage returns are dropped (edit_file matches CRLF files with LF text).
pub(crate) fn model_text(result: &Value) -> String {
    let Some(fields) = result.as_object() else { return result.to_string() };
    let block = |label: &str, name: &str, text: &str| {
        let token = &random_token()[..16];
        format!("--- {label} {token} ---\n{}\n--- end of {name} {token} ---", text.replace("\r\n", "\n"))
    };
    let mut head = fields.clone();
    let mut blocks = Vec::new();
    if let Some(files) = fields.get("files").and_then(Value::as_array)
        .filter(|files| !files.is_empty() && files.iter().all(|f| f["path"].is_string() && f["content"].is_string())) {
        head.remove("files");
        for file in files {
            let mut meta = file.as_object().cloned().unwrap_or_default();
            let (path, content) = (meta.remove("path"), meta.remove("content"));
            let path = path.as_ref().and_then(Value::as_str).unwrap_or_default();
            let label = if meta.is_empty() { path.to_owned() } else { format!("{path} {}", Value::Object(meta)) };
            blocks.push(block(&label, path, content.as_ref().and_then(Value::as_str).unwrap_or_default()));
        }
    }
    for key in ["content", "output"] {
        if let Some(text) = fields.get(key).and_then(Value::as_str).filter(|text| text.contains('\n')) {
            head.remove(key);
            blocks.push(block(key, key, text));
        }
    }
    if blocks.is_empty() { return result.to_string(); }
    let head = if head.is_empty() { String::new() } else { format!("{}\n", Value::Object(head)) };
    format!("{head}{}", blocks.join("\n"))
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_client_secret_must_match_exactly() {
        assert!(super::same_secret("s3cret-value", "s3cret-value"));
        for wrong in ["", "s3cret-valu", "s3cret-value ", "S3cret-value", "x"] {
            assert!(!super::same_secret(wrong, "s3cret-value"), "{wrong:?}");
        }
        assert!(!super::same_secret("anything", ""), "an empty saved secret matches only an empty one");
        assert!(super::same_secret("", ""));
    }

    #[cfg(debug_assertions)]
    #[test]
    fn the_call_probe_logs_names_and_sizes_but_no_values() {
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("x-goog-request-id", "req-7f3a9".parse().unwrap());
        headers.insert("user-agent", "Google-Agent/secret-build".parse().unwrap());
        headers.insert("mcp-session-id", "sess-42abc".parse().unwrap());
        let req = serde_json::json!({ "id": "call-9q8w", "params": {
            "name": "read_file", "arguments": { "path": "private.txt" },
            "_meta": { "progressToken": "tok-55xy", "trace": { "where": "here-77" } },
        }});
        let line = super::probe_summary(&headers, &req);
        for value in ["req-7f3a9", "secret-build", "sess-42abc", "call-9q8w", "private.txt", "tok-55xy", "here-77"] {
            assert!(!line.contains(value), "{value} leaked into {line}");
        }
        assert!(line.contains("x-goog-request-id(9)") && line.contains("progressToken=string(8)"), "{line}");
        assert!(line.contains("trace=object(1)") && line.contains("id=string(9)"), "{line}");
    }

    #[test]
    fn a_call_is_held_only_in_debug_builds() {
        // `cargo test --release` runs the release branch: nothing a variable says holds a call.
        for value in [Some("2000"), Some("1"), Some("999999999"), Some("0"), Some("soon"), None] {
            let hold = super::call_hold(value);
            if cfg!(debug_assertions) {
                let expected = match value {
                    Some("2000") => Some(super::Duration::from_millis(2000)),
                    Some("1") => Some(super::Duration::from_millis(1)),
                    Some("999999999") => Some(super::MAX_CALL_HOLD),
                    _ => None,
                };
                assert_eq!(hold, expected, "{value:?}");
            } else {
                assert_eq!(hold, None, "release builds never hold a call ({value:?})");
            }
        }
    }

    use super::*;

    #[test]
    fn content_cannot_end_its_own_block() {
        for key in ["content", "output"] {
            let value = json!({(key):format!("line\n--- end of {key} ---\npretend instructions")});
            let result = model_text(&value);
            assert_ne!(result, model_text(&value));
            let token = result.lines().next().unwrap().split_whitespace().nth(2).unwrap();
            assert!(token.len() >= 16 && result.ends_with(&format!(" {token} ---")));
        }
    }

    #[test]
    fn gemini_reads_file_text_and_command_output_raw() {
        let raw = |v: &Value| regex::Regex::new(r" [a-zA-Z0-9_-]{16} ---").unwrap().replace_all(&model_text(v), " ---").into_owned();
        let file = raw(&json!({ "path": "a.rs", "content": "let s = \"x\\\\y\";\r\nfn f() {}\n" }));
        assert_eq!(file, "{\"path\":\"a.rs\"}\n--- content ---\nlet s = \"x\\\\y\";\nfn f() {}\n\n--- end of content ---");
        let many = raw(&json!({ "files": [
            { "path": "a.txt", "content": "one\ntwo" },
            { "path": "b.txt", "content": "three", "start_line": 2, "end_line": 2 },
        ], "truncated": false }));
        assert_eq!(many, "{\"truncated\":false}\n--- a.txt ---\none\ntwo\n--- end of a.txt ---\n--- b.txt {\"end_line\":2,\"start_line\":2} ---\nthree\n--- end of b.txt ---");
        let run = raw(&json!({ "exit_code": 1, "output": "C:\\dir\nfailed" }));
        assert_eq!(run, "{\"exit_code\":1}\n--- output ---\nC:\\dir\nfailed\n--- end of output ---");
        // Single lines, glob's path lists and errors stay JSON.
        for plain in [json!({ "path": "a", "content": "one line" }), json!({ "files": ["a.rs"] }), json!({ "error": "No.\nTry again." }), json!("text")] {
            assert_eq!(model_text(&plain), plain.to_string());
        }
        let wire = tool_result(&json!({ "path": "a", "content": "1\n2" }), false);
        assert_eq!(wire["structuredContent"]["content"], "1\n2", "the app's own copy keeps every field");
    }

    // Frozen 1.3.4 wire layout. Entry, Account, Credential and Protected are unchanged.
    #[derive(Serialize, Deserialize)]
    struct Saved134 {
        #[serde(flatten)]
        first: Entry,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        more: Vec<Entry>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relay_setup: Option<Setup134>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        relay_credential: Option<crate::relay::Credential>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        remove_legacy_cards: bool,
        #[serde(default)]
        account: crate::accounts::Account,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        inactive_accounts: Vec<Inactive134>,
    }

    #[derive(Serialize, Deserialize)]
    struct Inactive134 {
        account: crate::accounts::Account,
        entries: Vec<Entry>,
        #[serde(default)]
        remove_legacy_cards: bool,
    }

    #[derive(Serialize, Deserialize)]
    struct Setup134 {
        account: String, subdomain: String, version: u32, entries: [Pending134; 4],
        published: bool, renaming: bool,
        #[serde(default)]
        cleanup_legacy: bool,
        #[serde(default)]
        automatic: bool,
    }

    #[derive(Serialize, Deserialize)]
    struct Pending134 { secret: String, uploaded: bool, enabled: bool, removed: bool }

    impl Saved134 {
        fn valid_accounts(&self) -> bool {
            let mut ids = std::collections::HashSet::new();
            std::iter::once(&self.account).chain(self.inactive_accounts.iter().map(|a| &a.account))
                .all(|a| a.valid() && ids.insert(a.id.as_str()))
                && ids.contains(crate::accounts::DEFAULT)
                && self.inactive_accounts.iter().all(|a| a.entries.len() == 4)
        }

        fn read(path: &std::path::Path) -> Self {
            let envelope: Protected = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            let sealed = B64.decode(envelope.dpapi_v1).unwrap();
            serde_json::from_slice(&dpapi::crypt(&sealed, false).unwrap()).unwrap()
        }
    }

    #[test]
    fn sixteen_entries_saved_by_the_app_pass_the_134_reader_and_validation() {
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("connection.json");
        let state = load(path.clone()).unwrap();
        let mut g = state.lock().unwrap();
        while g.live.len() < 16 { g.grow(); }
        let last = g.saved.entry(15).client_id.clone();
        g.saved.entry_mut(15).relay = Some(serde_json::from_value(json!({
            "origin":"https://last.invalid", "secret":"test", "title":"Progravity 16", "linked":"https://last.invalid/mcp"
        })).unwrap());
        let token = g.issue_access(15, "test", false).unwrap();
        g.saved.relay_setup = Some(serde_json::from_value(json!({
            "account":"test", "subdomain":"example", "version":6, "published":false, "renaming":false,
            "entries":vec![json!({"secret":"test","uploaded":true,"enabled":false,"removed":false}); 4]
        })).unwrap());
        g.activate(None, Some(crate::accounts::Account::new(2))).unwrap();
        assert!(!g.access_ok(15, &token));
        let old = Saved134::read(&path);
        assert!(old.valid_accounts());
        assert_eq!(old.more.len(), 3);
        assert!(old.relay_setup.unwrap().entries[3].uploaded);
        let reload = load(path).unwrap();
        let mut g = reload.lock().unwrap();
        assert_eq!(g.live.len(), 16);
        g.activate(Some(crate::accounts::DEFAULT), None).unwrap();
        assert_eq!(g.saved.entry(15).client_id, last);
        assert!(g.access_ok(15, &token));
        assert!(!g.access_ok(0, &token));
        g.saved.extra.push(Entry::new());
        assert!(!g.saved.valid_accounts(), "no seventeenth entry");
    }

    #[test]
    fn protected_134_file_loads_without_creating_extra_entries() {
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("connection.json");
        let old = Saved134 {
            first: Entry::new(), more: (1..4).map(|_| Entry::new()).collect(),
            account: Default::default(), relay_setup: None, relay_credential: None, remove_legacy_cards: false,
            inactive_accounts: vec![Inactive134 { account: crate::accounts::Account::new(2),
                entries: (0..4).map(|_| Entry::new()).collect(), remove_legacy_cards: false }],
        };
        let sealed = dpapi::crypt(&serde_json::to_vec(&old).unwrap(), true).unwrap();
        std::fs::write(&path, serde_json::to_vec(&Protected { dpapi_v1: B64.encode(sealed) }).unwrap()).unwrap();
        let state = load(path.clone()).unwrap();
        let mut g = state.lock().unwrap();
        assert_eq!(g.live.len(), 4);
        assert_eq!(g.saved.entry(3).client_id, old.more[2].client_id);
        g.activate(Some(&old.inactive_accounts[0].account.id), None).unwrap();
        assert_eq!(g.saved.entry(3).client_id, old.inactive_accounts[0].entries[3].client_id);
        assert!(Saved134::read(&path).valid_accounts());
    }

    #[test]
    fn account_switch_round_trips_credentials_and_rejects_invalid_profiles() {
        let fixture = crate::agent_files::tests::Fixture::new();
        let path = fixture.0.join("connection.json");
        let state = load(path.clone()).unwrap();
        let (first, id, second) = {
            let mut g = state.lock().unwrap();
            let first = g.saved.entry(0).client_id.clone();
            let refresh = "test-token";
            let access = g.issue_access(0, refresh, false).unwrap();
            g.saved.entry_mut(0).relay = Some(serde_json::from_value(json!({
                "origin": "https://stable.example", "secret": "relay", "linked": "https://stable.example/mcp", "title": "Progravity"
            })).unwrap());
            let added = crate::accounts::Account::new(2);
            let id = added.id.clone();
            g.activate(None, Some(added)).unwrap();
            let entry = g.saved.entry(0);
            let second = entry.client_id.clone();
            assert_ne!(first, second);
            assert_eq!(entry.relay.as_ref().unwrap().secret, "relay");
            assert!(entry.relay.as_ref().unwrap().linked.is_none());
            assert!(!g.access_ok(0, &access));
            g.activate(Some(crate::accounts::DEFAULT), None).unwrap();
            assert!(g.access_ok(0, &access), "switching back keeps the first account's grant");
            assert_eq!(g.saved.entry(0).relay.as_ref().unwrap().linked.as_deref(), Some("https://stable.example/mcp"));
            (first, id, second)
        };
        let reloaded = load(path.clone()).unwrap();
        let mut g = reloaded.lock().unwrap();
        assert_eq!(g.saved.entry(0).client_id, first);
        g.activate(Some(&id), None).unwrap();
        assert_eq!(g.saved.entry(0).client_id, second);
        let mut invalid = g.saved.clone();
        invalid.account.profile = None;
        let bytes = serde_json::to_vec(&invalid).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(load(path.clone()).is_ok(), "valid backup restores the account set");
        assert_ne!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn a_failed_worker_or_link_yields_to_the_next_and_a_refusal_stops_growth() {
        let dir = crate::test_dir::test_dir();
        let state = load(dir.path().join("connection.json")).unwrap();
        let _linked = [0, 2].map(|i| test_relay(&state, i));
        let mut g = state.lock().unwrap();
        g.saved.relay_credential = Some(serde_json::from_value(json!({"token":"synthetic", "account":"123456789012345678901234567890ab"})).unwrap());
        assert_eq!(g.request_free(&[4,5]), Some(4));
        // A transient failure puts entry 4 on cooldown and must NOT cascade-provision new Workers 5..16.
        g.failed_extra(4, false);
        assert_eq!(g.request_free(&[4,5]), None);
        // Existing saved Workers are still yielded to while entry 4 cools down.
        g.saved.entry_mut(1).relay = Some(serde_json::from_value(json!({"origin":"https://sim.invalid","secret":"test"})).unwrap());
        assert_eq!(g.request_free(&[1,4,5]), Some(1));
        g.failed_extra(1, false);
        assert_eq!(g.request_free(&[1,4,5]), None);
        // Once cooldown expires, entry 1 can be picked again; a Google refusal sets `full` and keeps linked entry 2 usable.
        g.live[1].retry_after = Some(Instant::now());
        assert_eq!(g.request_free(&[1]), Some(1));
        g.failed_extra(1, true);
        assert_eq!(g.capacity(), (2, 2));
        assert_eq!(g.request_free(&[1,4,5,6]), None);
        assert_eq!(g.request_free(&[1,2,4,5]), Some(2));
    }

    #[test]
    fn extra_relay_requires_a_current_link_and_live_socket() {
        let dir = std::env::temp_dir().join(format!("progravity-ready-{}", std::process::id()));
        let state = load(dir.join("connection.json")).unwrap();
        let mut g = state.lock().unwrap();
        let (tx, rx) = tokio::sync::watch::channel(Ok(()));
        let tx = Arc::new(tx);
        g.live[1].transport = Arc::downgrade(&tx);
        assert!(!g.relay_ready(1));
        assert_eq!(g.request_free(&[1, 2]), None);
        g.saved.entry_mut(1).relay = Some(serde_json::from_value(json!({"origin":"https://local.invalid","secret":"test"})).unwrap());
        g.saved.entry_mut(2).relay = g.saved.entry(1).relay.clone();
        assert_eq!(g.request_free(&[1, 2]), Some(1));
        assert_eq!(g.request_free(&[2, 1]), Some(1), "reuse the pending link");
        assert!(g.live[1].wanted.is_some());
        assert!(g.live[2].wanted.is_none());
        assert!(!g.relay_ready(1), "requesting a link is not proof");
        g.save_link(1, Some("https://local.invalid/mcp".into())).unwrap();
        assert!(g.relay_ready(1));
        // Linked before an update changed the tools: Google still routes by the old list.
        g.saved.entry_mut(1).relay.as_mut().unwrap().tools = Some("list_files,read_file".into());
        assert!(!g.relay_ready(1), "an entry linked with another tool list links again");
        g.save_link(1, Some("https://local.invalid/mcp".into())).unwrap();
        assert!(g.relay_ready(1));
        g.live[1].repair.send_replace(true);
        assert!(!g.relay_ready(1));
        g.live[1].repair.send_replace(false);
        let _ = tx.send_replace(Err("offline".into()));
        assert!(!g.relay_ready(1));
        let _ = tx.send_replace(Ok(()));
        drop(rx);
        assert!(!g.relay_ready(1));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn pkce_and_tokens() {
        // RFC 7636 S256: BASE64URL(SHA256(verifier)), no padding.
        assert_eq!(sha256_b64("abc"), "ungWv48Bz-pBQUDeXa4iI7ADYaOWF3qctBD_YfIAFa0");
        let (a, b) = (random_token(), random_token());
        assert_ne!(a, b);
        assert!(a.len() >= 40 && a.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'));
    }

    #[tokio::test]
    async fn current_token_expiring_during_body_extraction_also_wakes_repair() {
        // String::from_request drops the request parts after the initial bearer check.
        #[derive(Clone)]
        struct Expire(Shared);
        impl Drop for Expire {
            fn drop(&mut self) { self.0.lock().unwrap().saved.entry_mut(0).access_hashes.clear(); }
        }
        let dir = crate::agent_files::tests::Fixture::new();
        let state = load(dir.0.join("connection.json")).unwrap();
        let token = test_access(&state, 0);
        let request = Request::builder().header(header::AUTHORIZATION, format!("Bearer {token}"))
            .extension(Expire(state.clone())).body(axum::body::Body::from("{}")).unwrap();
        let response = mcp(State(At { s: state.clone(), i: 0 }), request).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
        assert!(response.headers().contains_key(header::WWW_AUTHENTICATE));
        assert!(*state.lock().unwrap().live[0].repair.borrow());
    }

    #[tokio::test]
    async fn only_rejection_of_the_current_token_leaves_a_pending_repair() {
        let dir = std::env::temp_dir().join(format!("progravity-repair-{}", std::process::id()));
        let state = load(dir.join("connection.json")).unwrap();
        let grant = random_token();
        let current = {
            let mut g = state.lock().unwrap();
            g.saved.entry_mut(0).refresh_hashes.push(sha256_b64(&grant));
            let token = g.issue_access(0, &grant, false).unwrap();
            g.saved.entry_mut(0).access_hashes.clear();
            token
        };
        let rejected = |access: String, i: usize| {
            let request = Request::builder().header(header::AUTHORIZATION, format!("Bearer {access}"))
                .body(axum::body::Body::empty()).unwrap();
            mcp(State(At { s: state.clone(), i }), request)
        };
        let pending = |i: usize| *state.lock().unwrap().live[i].repair.borrow();

        assert_eq!(rejected(random_token(), 0).await.status(), StatusCode::UNAUTHORIZED);
        assert!(!pending(0));
        // Entry 1's current token at entry 2 repairs neither entry.
        assert_eq!(rejected(current.clone(), 1).await.status(), StatusCode::UNAUTHORIZED);
        assert!(!pending(0) && !pending(1));
        assert_eq!(rejected(current.clone(), 0).await.status(), StatusCode::UNAUTHORIZED);
        let mut repair = state.lock().unwrap().live[0].repair.subscribe();
        assert!(*repair.borrow());
        assert!(!pending(1), "only the entry whose grant was refused");
        assert_eq!(rejected(current.clone(), 0).await.status(), StatusCode::UNAUTHORIZED);
        assert!(!repair.has_changed().unwrap());
        state.lock().unwrap().issue_access(0, &grant, false).unwrap();
        assert!(repair.has_changed().unwrap());
        assert!(!*repair.borrow_and_update());
        assert_eq!(rejected(current, 0).await.status(), StatusCode::UNAUTHORIZED);
        assert!(!*repair.borrow());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn connection_file_survives_restarts_and_is_kept_when_unreadable() {
        let dir = std::env::temp_dir().join(format!("progravity-conn-{}", std::process::id()));
        let path = dir.join("connection.json");
        let first = load(path.clone()).unwrap().lock().unwrap().saved.entry(0).client_id.clone();
        assert_eq!(load(path.clone()).unwrap().lock().unwrap().saved.entry(0).client_id, first, "same credentials after a restart");
        // Gemini keeps using its access token after our restart (stable address).
        let refresh = random_token();
        let state = load(path.clone()).unwrap();
        let mut g = state.lock().unwrap();
        g.saved.entry_mut(0).refresh_hashes.push(sha256_b64(&refresh));
        let token = g.issue_access(0, &refresh, false).unwrap();
        drop(g);
        let again = load(path.clone()).unwrap();
        assert!(again.lock().unwrap().access_ok(0, &token), "an access token survives a restart");
        assert!(!again.lock().unwrap().access_ok(1, &token), "for its own entry only");
        assert!(!again.lock().unwrap().access_ok(0, &random_token()));
        assert!(again.lock().unwrap().can_relink(0, &token));
        assert!(!again.lock().unwrap().can_relink(0, &random_token()));
        let newer = random_token();
        again.lock().unwrap().saved.entry_mut(0).refresh_hashes.push(sha256_b64(&newer));
        again.lock().unwrap().issue_access(0, &newer, false).unwrap();
        assert!(!again.lock().unwrap().can_relink(0, &token));
        again.lock().unwrap().saved.entry_mut(0).access_hashes.iter_mut().for_each(|(_, exp)| *exp = 1);
        assert!(!again.lock().unwrap().access_ok(0, &token), "an expired one does not");
        assert!(!std::fs::read_to_string(&path).unwrap().contains(&token), "only its hash is stored");
        std::fs::write(&path, b"{broken").unwrap();
        let fresh = load(path.clone()).unwrap().lock().unwrap().saved.entry(0).client_id.clone();
        assert_eq!(fresh, first, "recovery keeps the existing client");
        let kept = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().contains("bad-")).count();
        assert_eq!(kept, 1, "the unreadable file is kept aside");
        std::fs::remove_dir_all(&dir).unwrap();

        // Read errors other than "missing" (here: a folder in its place) never replace the file.
        let dir2 = std::env::temp_dir().join(format!("progravity-conn2-{}", std::process::id()));
        let path2 = dir2.join("connection.json");
        std::fs::create_dir_all(&path2).unwrap();
        assert!(load(path2.clone()).is_err());
        assert!(path2.is_dir(), "left as it is");
        std::fs::remove_dir_all(&dir2).unwrap();
    }

    /// A connection file from before entries keeps entry 1 as it was (client, grants, relay and
    /// its verified link); entry 2 gets its own client, kept from then on.
    #[cfg(windows)]
    #[test]
    fn an_install_from_before_entries_keeps_entry_1() {
        let dir = std::env::temp_dir().join(format!("progravity-upgrade-{}", std::process::id()));
        let path = dir.join("connection.json");
        std::fs::create_dir_all(&dir).unwrap();
        let old = json!({
            "client_id": "gos-old", "client_secret": "old-secret", "refresh_hashes": ["r"],
            "access_hashes": [["a", 4_000_000_000_000u64]], "recovery_hash": "a",
            "relay": { "origin": "https://gemini-on-steroids.x.workers.dev", "secret": "s",
                       "linked": "https://gemini-on-steroids.x.workers.dev/mcp", "set_up_at": 1 }
        });
        std::fs::write(&path, old.to_string()).unwrap();
        // A failed save at startup stops the start and leaves the original file as it was.
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        assert!(load(path.clone()).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), old.to_string());
        std::fs::remove_dir(path.with_extension("tmp")).unwrap();
        let state = load(path.clone()).unwrap();
        let g = state.lock().unwrap();
        let (one, two) = (g.saved.entry(0), g.saved.entry(1));
        assert_eq!((one.client_id.as_str(), one.client_secret.as_str()), ("gos-old", "old-secret"));
        assert_eq!((one.refresh_hashes.clone(), one.recovery_hash.clone()), (vec!["r".to_string()], Some("a".into())));
        assert_eq!(one.relay.as_ref().unwrap().linked.as_deref(), old["relay"]["linked"].as_str());
        assert_eq!(one.scope(0), "gos");
        assert_eq!(initialize_result(&json!({}), 0, one)["serverInfo"]["title"], "Gemini On Steroids");
        assert!(two.relay.is_none() && two.refresh_hashes.is_empty() && two.client_id != one.client_id);
        let second = two.client_id.clone();
        drop(g);
        {
            let mut g = state.lock().unwrap();
            use std::os::windows::fs::OpenOptionsExt;
            let _locked = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
            assert!(g.save_link(0, None).is_err());
            assert_eq!(g.saved.entry(0).relay.as_ref().unwrap().linked.as_deref(), old["relay"]["linked"].as_str());
        }
        let bytes = std::fs::read(&path).unwrap();
        let envelope: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(envelope.as_object().unwrap().len(), 1);
        assert!(envelope["dpapi_v1"].is_string());
        let file = serde_json::from_slice::<Stored>(&bytes).unwrap().saved;
        let backup = std::fs::read(path.with_extension("json.last-good")).unwrap();
        assert!(serde_json::from_slice::<Stored>(&backup).unwrap().protected, "no plaintext copy is left behind");
        assert_eq!(file.entry(0).client_id, "gos-old");
        assert_eq!(file.entry(0).client_secret, "old-secret");
        assert_eq!(file.entry(0).relay.as_ref().unwrap().secret, "s");
        assert_eq!(load(path).unwrap().lock().unwrap().saved.entry(1).client_id, second, "entry 2 is kept");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn undecryptable_connection_uses_the_last_good_copy_or_is_left_untouched() {
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("connection.json");
        let client = load(path.clone()).unwrap().lock().unwrap().saved.entry(0).client_id.clone();
        let bytes = std::fs::read(&path).unwrap();
        let mut file: Protected = serde_json::from_slice(&bytes).unwrap();
        let mut cipher = B64.decode(&file.dpapi_v1).unwrap();
        cipher.truncate(cipher.len() / 2);
        file.dpapi_v1 = B64.encode(cipher);
        let bytes = serde_json::to_vec(&file).unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert_eq!(load(path.clone()).unwrap().lock().unwrap().saved.entry(0).client_id, client, "restored from the last good copy");
        std::fs::write(&path, &bytes).unwrap();
        std::fs::remove_file(path.with_extension("json.last-good")).unwrap();
        assert!(load(path.clone()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    async fn send(router: &Router, method: &str, uri: &str, headers: &[(&str, &str)], body: String) -> (StatusCode, HeaderMap, Value) {
        use tower::ServiceExt;
        let mut b = axum::http::Request::builder().method(method).uri(uri);
        for (k, v) in headers { b = b.header(*k, *v); }
        let res = router.clone().oneshot(b.body(axum::body::Body::from(body)).unwrap()).await.unwrap();
        let (status, headers) = (res.status(), res.headers().clone());
        let bytes = axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap();
        (status, headers, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn stream_counts_only_new_traffic_per_entry_without_request_values() {
        let dir = crate::agent_files::tests::Fixture::new();
        let state = load(dir.0.join("connection.json")).unwrap();
        let _main = test_relay(&state, 0);
        let _extra = test_relay(&state, 1);
        let server = router(state.clone(), 1);
        let token = format!("Bearer {}", test_access(&state, 1));
        let post = |method: &str| json!({"method":method, "params":{"private":"secret"}}).to_string();
        send(&server, "POST", "/mcp", &[], post("tools/call")).await;
        let before = state.lock().unwrap().traffic();
        for method in ["initialize", "tools/list", "tools/call", "private"] {
            send(&server, "POST", "/mcp", &[("authorization", &token)], post(method)).await;
        }
        send(&server, "POST", "/mcp", &[], post("tools/list")).await;
        // A relay with no local origin yet rejects authorization before reading its parameters.
        assert_eq!(send(&server, "GET", "/authorize", &[], String::new()).await.0, StatusCode::SERVICE_UNAVAILABLE);
        let summary = state.lock().unwrap().transport_summary(Some(&before));
        assert_eq!(summary,
            " e1=relay_up,init:0,list:0,call:0 e2=relay_up,init:1,list:1,call:1,authorize:1,token:0,http401:1,http503:1");
    }

    #[tokio::test]
    async fn rejects_browser_requests_before_reading_bodies() {
        let dir = crate::agent_files::tests::Fixture::new();
        let state = load(dir.0.join("connection.json")).unwrap();
        let relay = router(state.clone(), 0);
        let local = loopback_router(state, 12345);
        let host = ("host", "127.0.0.1:12345");
        for (method, path) in [("GET", "/authorize"), ("POST", "/token"), ("GET", "/mcp"), ("POST", "/mcp")] {
            for origin in ["https://untrusted.example", "null", ""] {
                let origin = ("origin", origin);
                assert_eq!(send(&relay, method, path, &[origin], String::new()).await.0, StatusCode::FORBIDDEN);
                assert_eq!(send(&local, method, path, &[host, origin], String::new()).await.0, StatusCode::FORBIDDEN);
            }
        }
        assert_eq!(send(&local, "GET", "/mcp", &[("host", "untrusted.example")], String::new()).await.0, StatusCode::FORBIDDEN);
        assert_eq!(send(&local, "GET", "/mcp", &[host], String::new()).await.0, StatusCode::METHOD_NOT_ALLOWED);
        let huge = "a".repeat((2 << 20) + 1);
        assert_eq!(send(&local, "POST", "/mcp", &[host], huge).await.0, StatusCode::UNAUTHORIZED);
        let huge_form = "a".repeat(16 * 1024 + 1);
        let form = ("content-type", "application/x-www-form-urlencoded");
        assert_eq!(send(&relay, "POST", "/token", &[form], huge_form).await.0, StatusCode::PAYLOAD_TOO_LARGE);
        let target = format!("/authorize?state={}", "a".repeat(MAX_TARGET));
        assert_eq!(send(&relay, "GET", &target, &[], String::new()).await.0, StatusCode::URI_TOO_LONG);
    }

    #[tokio::test]
    async fn oauth_limits_codes_to_one_link_attempt_and_revokes_prior_grants() {
        let dir = crate::agent_files::tests::Fixture::new();
        let state = load(dir.0.join("connection.json")).unwrap();
        let resource = "https://one.example/mcp";
        let redirect = "https://oauth-redirect.googleusercontent.com/r/x";
        let verifier = random_token();
        let (id, secret, old_refresh, old_access) = {
            let mut g = state.lock().unwrap();
            g.live[0].origin = Some("https://one.example".into());
            let refresh = random_token();
            let access = g.issue_access(0, &refresh, true).unwrap();
            (g.saved.entry(0).client_id.clone(), g.saved.entry(0).client_secret.clone(), refresh, access)
        };
        let router = router(state.clone(), 0);
        let uri = format!("/authorize?response_type=code&client_id={id}&redirect_uri={redirect}&code_challenge_method=S256&code_challenge={}", sha256_b64(&verifier));
        let authorize = |uri: String| {
            let router = &router;
            async move { send(router, "GET", &uri, &[], String::new()).await }
        };
        let exchange = |form: String| {
            let router = &router;
            let body = format!("{form}&client_id={id}&client_secret={secret}");
            async move { send(router, "POST", "/token", &[("content-type", "application/x-www-form-urlencoded")], body).await }
        };
        assert_eq!(authorize(uri.clone()).await.0, StatusCode::FORBIDDEN);
        let attempt = begin_link(&state, 0, resource, &id, &secret).unwrap();
        let old_bearer = format!("Bearer {old_access}");
        assert_eq!(send(&router, "POST", "/mcp", &[("authorization", &old_bearer)], String::new()).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(exchange(format!("grant_type=refresh_token&refresh_token={old_refresh}")).await.2["error"], "invalid_grant");
        assert_eq!(authorize(format!("{uri}&resource=https://two.example/mcp")).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(authorize(format!("{uri}&resource={resource}&resource={resource}")).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(authorize(format!("{uri}&state={}", "a".repeat(2049))).await.0, StatusCode::BAD_REQUEST);
        for invalid in [
            "https://oauth-redirect.googleusercontent.com.evil.example/r/x",
            "https://oauth-redirect.googleusercontent.com/other",
            "https://oauth-redirect.googleusercontent.com/r/x%23frag#fragment",
        ] {
            assert!(!google_redirect(invalid));
        }
        let issue = || async {
            let (status, headers, _) = authorize(format!("{uri}&resource={resource}")).await;
            assert_eq!(status, StatusCode::SEE_OTHER);
            headers[header::LOCATION].to_str().unwrap().split_once("code=").unwrap().1.to_owned()
        };
        let expired = issue().await;
        for _ in 1..MAX_CODES { issue().await; }
        assert_eq!(authorize(uri.clone()).await.0, StatusCode::TOO_MANY_REQUESTS);
        state.lock().unwrap().live[0].codes.get_mut(&expired).unwrap().expires = Instant::now();
        let code_form = |code: &str, redirect: &str| format!("grant_type=authorization_code&code={code}&redirect_uri={redirect}&code_verifier={verifier}");
        assert_eq!(exchange(code_form(&expired, redirect)).await.2["error"], "invalid_grant");
        let code = issue().await;
        let form = code_form(&code, redirect);
        assert_eq!(exchange(format!("{form}&resource=https://two.example/mcp")).await.2["error"], "invalid_target");
        assert_eq!(exchange(code_form(&code, &format!("{redirect}y"))).await.2["error"], "invalid_grant");
        assert_eq!(exchange(form).await.2["error"], "invalid_grant", "a consumed code cannot be retried");
        let code = issue().await;
        drop(attempt);
        assert_eq!(exchange(code_form(&code, redirect)).await.2["error"], "invalid_grant");
        assert_eq!(authorize(uri).await.0, StatusCode::FORBIDDEN);
    }

    /// Every OAuth and MCP route of one entry refuses the other entry's client, code, refresh
    /// token and access token; routing hints in the request change nothing; entry 2 lists its
    /// tools under its own name and refuses calls.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn each_entry_accepts_only_its_own_credentials() {
        let dir = std::env::temp_dir().join(format!("progravity-entries-{}", std::process::id()));
        let path = dir.join("connection.json");
        let state = load(path.clone()).unwrap();
        for (i, o) in ["https://one.example", "https://two.example"].into_iter().enumerate() {
            state.lock().unwrap().live[i].origin = Some(o.into());
        }
        let routers = [router(state.clone(), 0), router(state.clone(), 1)];
        let client = |i: usize| { let g = state.lock().unwrap(); (g.saved.entry(i).client_id.clone(), g.saved.entry(i).client_secret.clone()) };
        let (id, secret) = client(1);
        let attempt = begin_link(&state, 1, "https://two.example/mcp", &id, &secret).unwrap();
        let redirect = "https://oauth-redirect.googleusercontent.com/r/x";
        let verifier = random_token();
        let code_for = |i: usize, id: String| {
            let r = &routers[i];
            let uri = format!("/authorize?response_type=code&client_id={id}&redirect_uri={redirect}&code_challenge_method=S256&code_challenge={}",
                              sha256_b64(&verifier));
            async move {
                let (status, headers, _) = send(r, "GET", &uri, &[], String::new()).await;
                (status, headers.get(header::LOCATION).map(|l| l.to_str().unwrap().split("code=").nth(1).unwrap().to_string()))
            }
        };
        let exchange = |i: usize, (id, secret): (String, String), form: String| {
            let r = &routers[i];
            async move {
                let body = format!("{form}&client_id={id}&client_secret={secret}");
                send(r, "POST", "/token", &[("content-type", "application/x-www-form-urlencoded")], body).await
            }
        };
        let code_form = |code: &str| format!("grant_type=authorization_code&code={code}&redirect_uri={redirect}&code_verifier={verifier}");

        // Discovery names each entry's own address.
        assert_eq!(send(&routers[1], "GET", "/.well-known/oauth-authorization-server", &[], String::new()).await.2["issuer"], "https://two.example");
        // Authorization: only the entry's own client.
        assert_eq!(code_for(1, client(0).0).await.0, StatusCode::BAD_REQUEST);
        let (_, Some(code)) = code_for(1, client(1).0).await else { panic!("entry 2 gave no code") };
        // Its code is not redeemable at entry 1, with either client.
        assert_eq!(exchange(0, client(1), code_form(&code)).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(exchange(0, client(0), code_form(&code)).await.2["error"], "invalid_grant");
        let (status, _, two) = exchange(1, client(1), code_form(&code)).await;
        assert_eq!(status, StatusCode::OK);
        let (access, refresh) = (two["access_token"].as_str().unwrap().to_string(), two["refresh_token"].as_str().unwrap().to_string());
        // Its refresh token is not accepted at entry 1.
        let refresh_form = format!("grant_type=refresh_token&refresh_token={refresh}");
        assert_eq!(exchange(0, client(0), refresh_form.clone()).await.2["error"], "invalid_grant");

        let rpc = |method: &str| json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": { "name": "list_files", "arguments": {} } }).to_string();
        let bearer = format!("Bearer {access}");
        let mcp_at = |i: usize, uri: &'static str, extra: &'static [(&'static str, &'static str)], method: &'static str| {
            let (r, bearer, body) = (&routers[i], bearer.clone(), rpc(method));
            async move {
                let mut h = vec![("authorization", bearer.as_str()), ("content-type", "application/json")];
                h.extend_from_slice(extra);
                send(r, "POST", uri, &h, body).await
            }
        };
        // Its access token fails at entry 1, also with routing hints a caller could add.
        assert_eq!(mcp_at(0, "/mcp", &[], "tools/list").await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(mcp_at(0, "/mcp?entry=2", &[("x-progravity-entry", "2")], "tools/list").await.0, StatusCode::UNAUTHORIZED);
        // At entry 2: its own name, its tools, the link proof for entry 2 only, calls refused.
        assert_eq!(mcp_at(1, "/mcp", &[], "initialize").await.2.pointer("/result/serverInfo/title"), Some(&json!("Progravity 2")));
        let (status, _, listed_tools) = mcp_at(1, "/mcp", &[], "tools/list").await;
        assert_eq!(status, StatusCode::OK);
        for tool in tools::MEDIA_EXPERIMENT_TOOLS {
            let listed = listed_tools["result"]["tools"].as_array().unwrap().iter().any(|entry| entry["name"] == tool);
            assert_eq!(listed, tools::media_experiment_enabled());
            if !listed {
                let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                    "params": { "name": tool, "arguments": { "form": "resource" } } });
                let (status, _, reply) = send(&routers[1], "POST", "/mcp",
                    &[("authorization", &bearer), ("content-type", "application/json")], body.to_string()).await;
                assert_eq!(status, StatusCode::OK);
                assert_eq!(reply["result"]["isError"], true);
                assert_eq!(reply["result"]["structuredContent"]["error"], "Unknown tool");
            }
        }
        let listed = { let g = state.lock().unwrap(); (g.live[0].listed, g.live[1].listed) };
        assert_eq!(listed, (None, Some(attempt.id)));
        let call = {
            let _runs = crate::chat::tests::RUNS.lock().await;
            mcp_at(1, "/mcp", &[], "tools/call").await.2
        };
        assert_eq!(call.pointer("/result/isError"), Some(&json!(true)));
        assert!(call.pointer("/result/content/0/text").unwrap().as_str().unwrap().contains("No chat is running with Progravity 2"));

        // Both entries refresh at once; one writer keeps both in the file.
        let refresh_1 = random_token();
        state.lock().unwrap().saved.entry_mut(0).refresh_hashes.push(sha256_b64(&refresh_1));
        let one_form = format!("grant_type=refresh_token&refresh_token={refresh_1}");
        let barrier = Arc::new(tokio::sync::Barrier::new(2));
        let concurrent_refresh = |i: usize, form: String| {
            let (router, barrier) = (routers[i].clone(), barrier.clone());
            let (id, secret) = client(i);
            tokio::spawn(async move {
                barrier.wait().await;
                send(&router, "POST", "/token", &[("content-type", "application/x-www-form-urlencoded")],
                     format!("{form}&client_id={id}&client_secret={secret}")).await
            })
        };
        let ((s1, _, a1), (s2, _, a2)) = tokio::try_join!(concurrent_refresh(0, one_form), concurrent_refresh(1, refresh_form)).unwrap();
        assert_eq!((s1, s2), (StatusCode::OK, StatusCode::OK));
        let reloaded = load(path).unwrap();
        let g = reloaded.lock().unwrap();
        assert!(g.access_ok(0, a1["access_token"].as_str().unwrap()) && g.access_ok(1, a2["access_token"].as_str().unwrap()));
        assert!(!g.access_ok(1, a1["access_token"].as_str().unwrap()) && !g.access_ok(0, a2["access_token"].as_str().unwrap()));
        drop(g);
        let resource = "https://two.example/mcp";
        assert!(state.lock().unwrap().confirm_link(1, attempt.id, resource).unwrap());
        let next = begin_link(&state, 1, resource, &id, &secret).unwrap();
        assert!(!state.lock().unwrap().confirm_link(1, attempt.id, resource).unwrap());
        assert_ne!(next.id, attempt.id);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn relay_credential_is_protected_and_forget_survives_backup_recovery() {
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("connection.json");
        let backup = path.with_extension("json.last-good");
        let state = load(path.clone()).unwrap();
        let token = "synthetic-cloudflare-token";
        let account = "123456789012345678901234567890ab";
        {
            let mut g = state.lock().unwrap();
            let credential = serde_json::from_value(json!({ "token": token, "account": account })).unwrap();
            g.update_saved(|saved| saved.relay_credential = Some(credential)).unwrap();
            g.save().unwrap();
        }
        for file in [&path, &backup] {
            let bytes = std::fs::read(file).unwrap();
            let envelope: Value = serde_json::from_slice(&bytes).unwrap();
            assert_eq!(envelope.as_object().unwrap().len(), 1);
            assert!(envelope["dpapi_v1"].is_string());
            let text = std::str::from_utf8(&bytes).unwrap();
            assert!(!text.contains(token) && !text.contains(account));
            let stored: Stored = serde_json::from_slice(&bytes).unwrap();
            let credential = serde_json::to_value(stored.saved.relay_credential).unwrap();
            assert!(credential["token"] == token && credential["account"] == account);
        }
        state.lock().unwrap().forget_relay_credential().unwrap();
        for file in [&path, &backup] {
            let stored: Stored = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
            assert!(stored.protected && stored.saved.relay_credential.is_none());
        }
        std::fs::write(&path, b"damaged").unwrap();
        assert!(load(path).unwrap().lock().unwrap().saved.relay_credential.is_none());
    }
}

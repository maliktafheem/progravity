//! Gemini notebooks (a switch in Settings, on by default). Each project
//! gets one notebook per Google account, "Progravity: <project>", and chats without a project share
//! "Progravity: Chats", so Gemini's own history stays tidy. A chat's conversation moves in when its
//! turn ends (`MUAZcd`, one per request); chats from before move together on the first sync.
//!
//! Gemini follows Progravity's deletions: a chat deleted here has its Gemini
//! conversations deleted, and a removed project its notebooks. Each account does its part when it
//! is the active one, switch or not.
//!
//! Notebook instructions, sources and memory never reach Progravity's turns: the engine never sends
//! the notebook with a turn (checked live 2026-12-19). Turning the switch off leaves moved chats where
//! they are. Accounts without notebooks (Workspace, school, under 18) keep the normal history.
use crate::{api, gemini::hollow, store};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{atomic::{AtomicBool, Ordering}, Mutex},
    time::{Duration, Instant},
};
use tauri::AppHandle;

pub const PREFIX: &str = "Progravity: ";
const FILE: &str = "notebooks.json";
/// An account whose notebooks could not be read or made is left alone this long.
const BACKOFF: Duration = Duration::from_secs(30 * 60);
/// Between two requests, so a first sync of many chats stays gentle with Google.
const GAP: Duration = Duration::from_millis(300);

/// `notebooks.json`, by account: the projects' notebook ids, conversations Gemini no longer has
/// (deleted on its page, never tried again), and what Progravity deleted that Gemini still has.
#[derive(Default, Clone, serde::Serialize, serde::Deserialize)]
struct Saved {
    #[serde(default)]
    notebooks: BTreeMap<String, BTreeMap<String, String>>,
    /// One sync at a time, so at most one unfinished creation per account.
    #[serde(default)]
    creating: BTreeMap<String, Creation>,
    #[serde(default)]
    gone: BTreeMap<String, BTreeSet<String>>,
    /// Conversations of chats deleted in Progravity.
    #[serde(default)]
    delete: BTreeMap<String, BTreeSet<String>>,
    /// Notebooks of projects removed in Progravity.
    #[serde(default)]
    drop: BTreeMap<String, BTreeSet<String>>,
}

#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Creation {
    project: String,
    name: String,
    before: Vec<String>,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
/// Every read-change-write of the file, so the sync and a deletion never undo each other.
static FILE_LOCK: Mutex<()> = Mutex::new(());
// Notebook management can be unavailable on an account that still supports chat deletion.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Pause { Notebooks, All }
static HELD: Mutex<Option<HashMap<String, (Instant, Pause)>>> = Mutex::new(None);
/// Conversations Gemini would not move in this run (a deleted failed attempt, say): not retried.
static FAILED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Conversations that Gemini refused to delete once in this run. The second time they join [`FAILED`].
static REFUSED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Scenario tests count every engine step; only the notebook tests turn the sync on.
#[cfg(test)]
pub(crate) static TEST_ON: AtomicBool = AtomicBool::new(false);

/// The notebook's name for a project: its name, and the folder it sits in when another project in
/// `all` has the same name ("Progravity: app (work)").
pub fn name(project: &store::Project, all: &[store::Project]) -> String {
    let clean = |s: &str, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
    let twin = all.iter().any(|p| p.id != project.id && p.name.eq_ignore_ascii_case(&project.name));
    let parent = std::path::Path::new(&project.path).parent().and_then(|p| p.file_name()).map(|p| p.to_string_lossy().into_owned());
    let name = match parent.filter(|_| twin && !project.plain) {
        Some(parent) => format!("{PREFIX}{} ({})", clean(&project.name, 60), clean(&parent, 30)),
        None => format!("{PREFIX}{}", clean(&project.name, 60)),
    };
    // The page measures its 100-character limit in UTF-16 code units.
    let mut units = 0;
    name.chars().take_while(|c| { units += c.len_utf16(); units <= 100 }).collect()
}

/// Have Gemini follow a deletion in Progravity: delete these conversations (a chat's current and
/// earlier ones) and the notebooks of these projects. Every account gets the conversations, since
/// a chat continued from another account at a limit left its earlier ones there; deleting one an
/// account never had changes nothing (`GzXR5e` answers the same, checked live 2026-12-20).
pub fn forget<T>(app: &AppHandle, conversations: Vec<String>, projects: &[String], remove: impl FnOnce() -> Result<T, String>) -> Result<T, String> {
    if conversations.is_empty() && projects.is_empty() { return remove(); }
    let accounts = crate::accounts::ids(app);
    let path = path()?;
    // An already running sync must not see the queue until the local save has settled.
    let _file = FILE_LOCK.lock().unwrap();
    update_locked(&path, |s| {
        for account in &accounts {
            s.delete.entry(account.clone()).or_default().extend(conversations.iter().cloned());
        }
        for (account, ids) in &s.notebooks {
            for project in projects {
                if let Some(id) = ids.get(project) { s.drop.entry(account.clone()).or_default().insert(id.clone()); }
            }
        }
    })?;
    remove()
}

/// A research chat belongs to exactly one account, even if another is active at cancellation.
pub(crate) fn forget_research(app: &AppHandle, account: &str, url: String) {
    if let Err(e) = path().and_then(|path| update(&path, |s| {
        s.delete.entry(account.into()).or_default().insert(url);
    })) {
        crate::log::add(format!("research: could not queue deletion ({e})"));
        return;
    }
    kick(app);
}

/// Look for work, in the background: after a turn, a chat's move to another project, a deletion,
/// the connection (start-up and account switches) and the switch turned on. Cheap when there is none.
pub fn kick(app: &AppHandle) {
    #[cfg(test)]
    if !TEST_ON.load(Ordering::SeqCst) { return; }
    AGAIN.store(true, Ordering::SeqCst);
    if RUNNING.swap(true, Ordering::SeqCst) { return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        loop {
            AGAIN.store(false, Ordering::SeqCst);
            if let Err(e) = sync(&app).await { crate::log::add(format!("notebooks: {e}")); }
            if AGAIN.load(Ordering::SeqCst) { continue; }
            RUNNING.store(false, Ordering::SeqCst);
            // A kick between the check and the release found it running; take its turn.
            if !AGAIN.load(Ordering::SeqCst) || RUNNING.swap(true, Ordering::SeqCst) { break; }
        }
    });
}

#[cfg(test)]
pub(crate) fn idle() -> bool { !RUNNING.load(Ordering::SeqCst) }

fn held(account: &str) -> Option<Pause> {
    HELD.lock().unwrap().get_or_insert_default().get(account)
        .filter(|(until, _)| Instant::now() < *until).map(|(_, pause)| *pause)
}

fn hold(account: &str, pause: Pause) {
    HELD.lock().unwrap().get_or_insert_default().insert(account.into(), (Instant::now() + BACKOFF, pause));
}

#[cfg(test)]
pub(crate) fn pause_notebooks_for_test(account: &str, pause: bool) {
    if pause { hold(account, Pause::Notebooks); }
    else { HELD.lock().unwrap().get_or_insert_default().remove(account); }
}

fn failed(url: &str) -> bool {
    FAILED.lock().unwrap().get_or_insert_default().contains(url)
}

fn path() -> Result<PathBuf, String> {
    Ok(store::folder()?.join(FILE))
}

fn load(path: &Path) -> Result<Saved, String> {
    let _file = FILE_LOCK.lock().unwrap();
    Ok(store::load_critical(path, |_| true)?.unwrap_or_default())
}

/// Change the saved file and return what it now holds.
fn update(path: &Path, change: impl FnOnce(&mut Saved)) -> Result<Saved, String> {
    let _file = FILE_LOCK.lock().unwrap();
    update_locked(path, change)
}

fn update_locked(path: &Path, change: impl FnOnce(&mut Saved)) -> Result<Saved, String> {
    let mut saved: Saved = store::load_critical(path, |_| true)?.unwrap_or_default();
    change(&mut saved);
    store::save_critical(path, &saved, |_| true)?;
    Ok(saved)
}

/// A crash between the queue write and the local save leaves the chats or project in place.
/// Check and discard their entries together, before another deletion can queue the same ids.
fn reconcile(path: &Path, account: &str) -> Result<Saved, String> {
    update(path, |s| {
        if let Some(urls) = s.delete.get_mut(account).filter(|urls| !urls.is_empty()) {
            for url in store::conversations(|_| true) { urls.remove(&url); }
        }
        if let (Some(drop), Some(ids)) = (s.drop.get_mut(account), s.notebooks.get_mut(account)) {
            ids.retain(|project, id| {
                if !drop.contains(id) { return true; }
                if store::project(project).is_none() { return false; }
                drop.remove(id);
                true
            });
        }
    })
}

/// The active account's work: first what Progravity deleted, then the moves (only with the switch on).
async fn sync(app: &AppHandle) -> Result<(), String> {
    let account = crate::accounts::active_id(app);
    if held(&account) == Some(Pause::All) { return Ok(()); }
    let path = path()?;
    let mut saved = load(&path)?;
    // An account removed from Progravity takes its unfinished deletions with it.
    let accounts = crate::accounts::ids(app);
    if saved.delete.keys().chain(saved.drop.keys()).any(|a| !accounts.contains(a)) {
        saved = update(&path, |s| {
            s.delete.retain(|a, _| accounts.contains(a));
            s.drop.retain(|a, _| accounts.contains(a));
        })?;
    }
    if saved.delete.get(&account).is_some_and(|v| !v.is_empty()) {
        saved = reconcile(&path, &account)?;
    }
    let mut stays = None;
    for url in saved.delete.get(&account).cloned().unwrap_or_default() {
        if failed(&url) { continue; }
        if !url.strip_prefix("/app/").is_some_and(crate::binding::channel::is_hex_id) {
            let _ = update(&path, |s| { s.delete.get_mut(&account).map(|set| set.remove(&url)); });
            continue;
        }
        let deleted = {
            let _account = crate::accounts::PROFILE_OPERATION.read().await;
            if crate::accounts::active_id(app) != account { return Ok(()); }
            hollow::delete_conversation(app, &url).await
        };
        if let Err(e) = deleted {
            // One that Gemini never lets go must not keep the others, or the notebooks, waiting for ever.
            if !REFUSED.lock().unwrap().get_or_insert_default().insert(url.clone()) {
                FAILED.lock().unwrap().get_or_insert_default().insert(url);
            } else if stays.replace(e).is_some() { break; }
            tokio::time::sleep(GAP).await;
            continue;
        }
        update(&path, |s| { s.delete.get_mut(&account).map(|set| set.remove(&url)); })?;
        tokio::time::sleep(GAP).await;
    }
    if let Some(e) = stays {
        hold(&account, Pause::All);
        return Err(format!("a deleted chat's Gemini conversation stays for now ({e})"));
    }
    if held(&account).is_some() { return Ok(()); }
    if let Some(pending) = saved.creating.get(&account) {
        let _account = crate::accounts::PROFILE_OPERATION.read().await;
        if crate::accounts::active_id(app) != account { return Ok(()); }
        let ids = hollow::notebook_matches(app, &pending.name, Some(&pending.before)).await.inspect_err(|_| hold(&account, Pause::Notebooks))?;
        saved = finish_creation(&path, &account, &pending.project, ids.first())?;
    }
    // Creation recovery can reload a newer queue. Recheck ownership before any notebook deletion.
    if saved.drop.get(&account).is_some_and(|v| !v.is_empty()) {
        saved = reconcile(&path, &account)?;
    }
    for id in saved.drop.get(&account).cloned().unwrap_or_default() {
        let outcome = {
            let _account = crate::accounts::PROFILE_OPERATION.read().await;
            if crate::accounts::active_id(app) != account { return Ok(()); }
            hollow::delete_notebook(app, &id).await
        };
        match outcome {
            Ok(true) => {}
            // A moved chat can still be here with sync off, or until its next sync.
            Ok(false) => continue,
            Err(e) => {
                let still_there = {
                    let _account = crate::accounts::PROFILE_OPERATION.read().await;
                    if crate::accounts::active_id(app) != account { return Ok(()); }
                    exists(app, &account, &id).await?
                };
                if still_there {
                    hold(&account, Pause::Notebooks);
                    return Err(format!("a removed project's notebook stays for now ({e})"));
                }
            }
        }
        update(&path, |s| { s.drop.get_mut(&account).map(|set| set.remove(&id)); })?;
        tokio::time::sleep(GAP).await;
    }
    if !api::settings().notebooks { return Ok(()); }
    let gone = saved.gone.get(&account).cloned().unwrap_or_default();
    let work: Vec<_> = store::notebook_work(&account, |p| saved.notebooks.get(&account).and_then(|m| m.get(p)).cloned())
        .into_iter().filter(|w| !failed(&w.urls[0]) && w.urls.iter().any(|u| !gone.contains(u))).collect();
    for w in work {
        if !api::settings().notebooks || crate::accounts::active_id(app) != account { return Ok(()); }
        let Some(project) = store::project(&w.project) else { continue };
        if store::chat_project(&w.chat).as_deref() != Some(&w.project) { continue; }
        let mut urls = w.urls.iter().filter(|u| !gone.contains(*u));
        let Some(current) = urls.next() else { continue };
        let started = Instant::now();
        let (notebook, placed) = {
            // Hold PROFILE_OPERATION.read() only around each RPC batch, never across sleeps.
            let _account = crate::accounts::PROFILE_OPERATION.read().await;
            if !api::settings().notebooks || crate::accounts::active_id(app) != account { return Ok(()); }
            let mapped = load(&path)?.notebooks.get(&account).and_then(|m| m.get(&w.project)).cloned();
            let mut notebook = match mapped {
                Some(id) => id,
                None => ensure(app, &account, &project, &path).await?,
            };
            let mut moved = hollow::move_to_notebook(app, current, &notebook).await;
            if let Err(error) = &moved {
                if exists(app, &account, &notebook).await? {
                    crate::log::add(format!("notebooks: a chat did not move ({error})"));
                    FAILED.lock().unwrap().get_or_insert_default().insert(w.urls[0].clone());
                    continue;
                }
                update(&path, |s| { s.notebooks.get_mut(&account).map(|m| m.remove(&w.project)); })?;
                notebook = ensure(app, &account, &project, &path).await?;
                moved = hollow::move_to_notebook(app, current, &notebook).await;
            }
            let placed = matches!(moved, Ok(true));
            match moved {
                Ok(true) => {}
                Ok(false) => {
                    update(&path, |s| { s.gone.entry(account.clone()).or_default().insert(current.clone()); })?;
                }
                Err(error) => {
                    crate::log::add(format!("notebooks: a chat did not move ({error})"));
                    FAILED.lock().unwrap().get_or_insert_default().insert(w.urls[0].clone());
                    continue;
                }
            }
            (notebook, placed)
        };
        // Earlier conversations (before a context handoff) as far as Gemini has them: release the lock across GAP sleeps.
        let mut complete = true;
        for url in urls {
            if !api::settings().notebooks || crate::accounts::active_id(app) != account { return Ok(()); }
            tokio::time::sleep(GAP).await;
            let _account = crate::accounts::PROFILE_OPERATION.read().await;
            if !api::settings().notebooks || crate::accounts::active_id(app) != account { return Ok(()); }
            // Ok(false): deleted on Gemini's page, nothing to move.
            if let Err(error) = hollow::move_to_notebook(app, url, &notebook).await {
                complete = false;
                crate::log::add(format!("notebooks: an earlier conversation did not move ({error})"));
            }
        }
        if !complete {
            FAILED.lock().unwrap().get_or_insert_default().insert(w.urls[0].clone());
        } else if placed || w.urls.len() > 1 {
            store::set_notebook(&w.chat, &notebook, &w.urls[0])?;
        }
        // Google takes 1 to 7 s for one move (more in a notebook with memory on; live 2026-12-20).
        crate::log::add(format!("notebooks: a chat moved in {} ms", started.elapsed().as_millis()));
        tokio::time::sleep(GAP).await;
    }
    Ok(())
}

async fn exists(app: &AppHandle, account: &str, id: &str) -> Result<bool, String> {
    hollow::notebook_exists(app, id).await.inspect_err(|_| hold(account, Pause::Notebooks))
}

/// Exclude even empty namesakes that were already there before our request.
async fn ensure(app: &AppHandle, account: &str, project: &store::Project, path: &Path) -> Result<String, String> {
    let name = name(project, &store::projects());
    let before = hollow::notebook_matches(app, &name, None).await.inspect_err(|_| hold(account, Pause::Notebooks))?;
    update(path, |s| {
        s.creating.insert(account.into(), Creation { project: project.id.clone(), name: name.clone(), before });
    })?;
    let id = hollow::create_notebook(app, &name).await.inspect_err(|_| hold(account, Pause::Notebooks))?;
    finish_creation(path, account, &project.id, Some(&id))?;
    Ok(id)
}

fn finish_creation(path: &Path, account: &str, project: &str, id: Option<&String>) -> Result<Saved, String> {
    update(path, |s| {
        s.creating.remove(account);
        let Some(id) = id else { return };
        // Project removal and its queue update may have finished while Google was creating it.
        if store::project(project).is_some() {
            s.notebooks.entry(account.into()).or_default().insert(project.into(), id.clone());
        } else {
            s.drop.entry(account.into()).or_default().insert(id.clone());
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_damaged_file_goes_back_to_its_last_good_copy_and_never_stops_a_deletion() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(FILE);
        let gone = |url: &str| update(&path, |s| { s.gone.entry("a".into()).or_default().insert(url.into()); });
        gone("/app/1").unwrap();
        gone("/app/2").unwrap();
        std::fs::write(&path, "{damaged").unwrap();
        let saved = gone("/app/3").unwrap();
        assert_eq!(saved.gone["a"].iter().collect::<Vec<_>>(), ["/app/1", "/app/3"]);
        assert!(store::notices_for_test().iter().any(|n| n.contains("your Gemini notebooks")));
        // With no good copy either, the message says which file it is.
        for name in [FILE, "notebooks.json.last-good"] { std::fs::write(dir.path().join(name), "{damaged").unwrap(); }
        assert!(gone("/app/4").err().unwrap().starts_with("notebooks.json is corrupt."));
    }

    #[test]
    fn a_notebook_is_named_after_its_project_and_twins_say_their_folder() {
        let p = |id: &str, name: &str, path: &str| store::Project { id: id.into(), name: name.into(), path: path.into(), instructions_enabled: true,
            context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, auto_check: None, type_errors: None, declined_notes: Vec::new(), approved_configs: Default::default(), plain: false };
        let (a, b, c) = if cfg!(windows) { (r"C:\work\app", r"D:\home\App", r"C:\site") } else { ("/work/app", "/mnt/home/App", "/site") };
        let (a, b, c) = (p("a", "app", a), p("b", "App", b), p("c", "site\u{7}", c));
        let all = [a.clone(), b.clone(), c.clone()];
        assert_eq!(name(&a, &all), "Progravity: app (work)");
        assert_eq!(name(&b, &all), "Progravity: App (home)");
        assert_eq!(name(&c, &all), "Progravity: site", "control characters are dropped");
        assert!(name(&p("x", &"😀".repeat(60), "x"), &[]).encode_utf16().count() <= 100);
        assert_eq!(name(&a, std::slice::from_ref(&a)), "Progravity: app");
    }
}

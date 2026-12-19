//! Gemini notebooks (owner, 2026-12-19: "Build it, with a switch", on by default). Each project
//! gets one notebook per Google account, "Progravity: <project>", and chats without a project share
//! "Progravity: Chats", so Gemini's own history stays tidy. A chat's conversation moves in when its
//! turn ends (`MUAZcd`, one per request); chats from before move together on the first sync.
//!
//! Gemini follows Progravity's deletions (owner, 2026-12-20): a chat deleted here has its Gemini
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
const LIMIT: u64 = 1 << 20;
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
    #[serde(default)]
    gone: BTreeMap<String, BTreeSet<String>>,
    /// Conversations of chats deleted in Progravity.
    #[serde(default)]
    delete: BTreeMap<String, BTreeSet<String>>,
    /// Notebooks of projects removed in Progravity.
    #[serde(default)]
    drop: BTreeMap<String, BTreeSet<String>>,
}

static RUNNING: AtomicBool = AtomicBool::new(false);
static AGAIN: AtomicBool = AtomicBool::new(false);
/// Every read-change-write of the file, so the sync and a deletion never undo each other.
static FILE_LOCK: Mutex<()> = Mutex::new(());
/// Accounts left alone until then (their notebooks failed).
static HELD: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);
/// Conversations Gemini would not move in this run (a deleted failed attempt, say): not retried.
static FAILED: Mutex<Option<HashSet<String>>> = Mutex::new(None);
/// Scenario tests count every engine step; only the notebook tests turn the sync on.
#[cfg(test)]
pub(crate) static TEST_ON: AtomicBool = AtomicBool::new(false);

/// The notebook's name for a project: its name, and the folder it sits in when another project in
/// `all` has the same name ("Progravity: app (work)").
pub fn name(project: &store::Project, all: &[store::Project]) -> String {
    let clean = |s: &str, n: usize| s.chars().filter(|c| !c.is_control()).take(n).collect::<String>();
    let twin = all.iter().any(|p| p.id != project.id && p.name.eq_ignore_ascii_case(&project.name));
    let parent = std::path::Path::new(&project.path).parent().and_then(|p| p.file_name()).map(|p| p.to_string_lossy().into_owned());
    match parent.filter(|_| twin && !project.plain) {
        Some(parent) => format!("{PREFIX}{} ({})", clean(&project.name, 60), clean(&parent, 30)),
        None => format!("{PREFIX}{}", clean(&project.name, 60)),
    }
}

/// Have Gemini follow a deletion in Progravity: delete these conversations (a chat's current and
/// earlier ones) and the notebooks of these projects. Every account gets the conversations, since
/// a chat continued from another account at a limit left its earlier ones there; deleting one an
/// account never had changes nothing (`GzXR5e` answers the same, checked live 2026-12-20).
pub fn forget(app: &AppHandle, conversations: Vec<String>, projects: &[String]) {
    if conversations.is_empty() && projects.is_empty() { return; }
    let accounts = crate::accounts::ids(app);
    let queued = path().and_then(|path| update(&path, |s| {
        for account in &accounts {
            s.delete.entry(account.clone()).or_default().extend(conversations.iter().cloned());
        }
        for (account, ids) in &mut s.notebooks {
            for project in projects {
                if let Some(id) = ids.remove(project) { s.drop.entry(account.clone()).or_default().insert(id); }
            }
        }
    }));
    if let Err(e) = queued { crate::log::add(format!("notebooks: a deletion could not be saved ({e})")); }
    kick(app);
}

/// Look for work, in the background: after a turn, a chat's move to another project, a deletion,
/// the connection (start-up and account switches) and the switch turned on. Cheap when there is none.
pub fn kick(app: &AppHandle) {
    #[cfg(test)]
    if !TEST_ON.load(Ordering::SeqCst) { return; }
    if RUNNING.swap(true, Ordering::SeqCst) { AGAIN.store(true, Ordering::SeqCst); return; }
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

fn held(account: &str) -> bool {
    HELD.lock().unwrap().get_or_insert_default().get(account).is_some_and(|until| Instant::now() < *until)
}

fn hold(account: &str) {
    HELD.lock().unwrap().get_or_insert_default().insert(account.into(), Instant::now() + BACKOFF);
}

fn failed(url: &str) -> bool {
    FAILED.lock().unwrap().get_or_insert_default().contains(url)
}

fn path() -> Result<PathBuf, String> {
    Ok(store::folder()?.join(FILE))
}

fn load(path: &Path) -> Result<Saved, String> {
    let _file = FILE_LOCK.lock().unwrap();
    Ok(store::load_json(path, LIMIT)?.unwrap_or_default())
}

/// Change the saved file and return what it now holds.
fn update(path: &Path, change: impl FnOnce(&mut Saved)) -> Result<Saved, String> {
    let _file = FILE_LOCK.lock().unwrap();
    let mut saved: Saved = store::load_json(path, LIMIT)?.unwrap_or_default();
    change(&mut saved);
    let bytes = serde_json::to_vec_pretty(&saved).map_err(|e| e.to_string())?;
    store::save_json::<Saved>(path, &bytes, LIMIT)?;
    Ok(saved)
}

/// The active account's work: first what Progravity deleted, then the moves (only with the switch on).
async fn sync(app: &AppHandle) -> Result<(), String> {
    let account = crate::accounts::active_id(app);
    if held(&account) { return Ok(()); }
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
    // This account's notebooks named by the app, read when first needed.
    let mut listed = None;
    for url in saved.delete.get(&account).cloned().unwrap_or_default() {
        let _account = crate::accounts::PROFILE_OPERATION.read().await;
        if crate::accounts::active_id(app) != account { return Ok(()); }
        if let Err(e) = hollow::delete_conversation(app, &url).await {
            hold(&account);
            return Err(format!("a deleted chat's Gemini conversation stays for now ({e})"));
        }
        update(&path, |s| { s.delete.get_mut(&account).map(|set| set.remove(&url)); })?;
        tokio::time::sleep(GAP).await;
    }
    for id in saved.drop.get(&account).cloned().unwrap_or_default() {
        let _account = crate::accounts::PROFILE_OPERATION.read().await;
        if crate::accounts::active_id(app) != account { return Ok(()); }
        if let Err(e) = hollow::delete_notebook(app, &id).await {
            // Gemini gives the same answer for a notebook already gone and for an outage.
            if notebooks(app, &account, &mut listed, true).await?.iter().any(|(n, _)| *n == id) {
                hold(&account);
                return Err(format!("a removed project's notebook stays for now ({e})"));
            }
        }
        update(&path, |s| { s.drop.get_mut(&account).map(|set| set.remove(&id)); })?;
        tokio::time::sleep(GAP).await;
    }
    if !api::settings().notebooks { return Ok(()); }
    let gone = saved.gone.get(&account).cloned().unwrap_or_default();
    let work: Vec<_> = store::notebook_work(&account, |p| saved.notebooks.get(&account).and_then(|m| m.get(p)).cloned())
        .into_iter().filter(|w| !failed(&w.urls[0]) && !gone.contains(&w.urls[0])).collect();
    for w in work {
        // No account switch while one chat moves (accounts.rs takes this lock for writing).
        let _account = crate::accounts::PROFILE_OPERATION.read().await;
        if !api::settings().notebooks || crate::accounts::active_id(app) != account { return Ok(()); }
        let Some(project) = store::project(&w.project) else { continue };
        let current = &w.urls[0];
        let mapped = load(&path)?.notebooks.get(&account).and_then(|m| m.get(&w.project)).cloned();
        let mut notebook = match mapped {
            Some(id) => id,
            None => ensure(app, &account, &project, &mut listed, &path).await?,
        };
        let started = Instant::now();
        let mut moved = hollow::move_to_notebook(app, current, &notebook).await;
        if let Err(error) = &moved {
            // A notebook deleted on Gemini's page is made again, once. The failed move still filed the
            // chat under the deleted id, out of sight on Gemini's page, so it must move again now.
            if notebooks(app, &account, &mut listed, true).await?.iter().any(|(id, _)| *id == notebook) {
                crate::log::add(format!("notebooks: a chat did not move ({error})"));
                FAILED.lock().unwrap().get_or_insert_default().insert(current.clone());
                continue;
            }
            update(&path, |s| { s.notebooks.get_mut(&account).map(|m| m.remove(&w.project)); })?;
            notebook = ensure(app, &account, &project, &mut listed, &path).await?;
            moved = hollow::move_to_notebook(app, current, &notebook).await;
        }
        match moved {
            Ok(true) => {}
            Ok(false) => {
                update(&path, |s| { s.gone.entry(account.clone()).or_default().insert(current.clone()); })?;
                continue;
            }
            Err(error) => {
                crate::log::add(format!("notebooks: a chat did not move ({error})"));
                FAILED.lock().unwrap().get_or_insert_default().insert(current.clone());
                continue;
            }
        }
        // Earlier conversations (before a context handoff) as far as Gemini has them: some may be in
        // another account the chat continued from.
        for url in &w.urls[1..] {
            tokio::time::sleep(GAP).await;
            // Ok(false): deleted on Gemini's page, nothing to move.
            if let Err(error) = hollow::move_to_notebook(app, url, &notebook).await {
                crate::log::add(format!("notebooks: an earlier conversation did not move ({error})"));
            }
        }
        store::set_notebook(&w.chat, &notebook, current)?;
        // Google takes 1 to 7 s for one move (more in a notebook with memory on; live 2026-12-20).
        crate::log::add(format!("notebooks: a chat moved in {} ms", started.elapsed().as_millis()));
        tokio::time::sleep(GAP).await;
    }
    Ok(())
}

/// The account's notebooks named by the app, read once per sync unless `fresh`. A failed read
/// leaves the account alone for a while.
async fn notebooks<'a>(app: &AppHandle, account: &str, listed: &'a mut Option<Vec<(String, String)>>, fresh: bool)
    -> Result<&'a [(String, String)], String> {
    if fresh || listed.is_none() {
        *listed = Some(hollow::notebooks(app, PREFIX).await.inspect_err(|_| hold(account))?);
    }
    Ok(listed.as_deref().unwrap_or_default())
}

/// The project's notebook: one of ours by its name that no other project has (the app may have
/// stopped between making it and saving its id), or a new one.
async fn ensure(app: &AppHandle, account: &str, project: &store::Project,
    listed: &mut Option<Vec<(String, String)>>, path: &Path) -> Result<String, String> {
    let name = name(project, &store::projects());
    let saved = load(path)?;
    let taken: HashSet<&String> = saved.notebooks.get(account).into_iter().flat_map(|m| m.values())
        .chain(saved.drop.get(account).into_iter().flatten()).collect();
    let found = notebooks(app, account, listed, false).await?.iter()
        .find(|(id, n)| *n == name && !taken.contains(id)).map(|(id, _)| id.clone());
    let id = match found {
        Some(id) => id,
        None => {
            let id = hollow::create_notebook(app, &name).await.inspect_err(|_| hold(account))?;
            listed.get_or_insert_default().push((id.clone(), name));
            id
        }
    };
    update(path, |s| { s.notebooks.entry(account.into()).or_default().insert(project.id.clone(), id.clone()); })?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_notebook_is_named_after_its_project_and_twins_say_their_folder() {
        let p = |id: &str, name: &str, path: &str| store::Project { id: id.into(), name: name.into(), path: path.into(), instructions_enabled: true,
            context_folders: vec![], permission_rules: vec![], approved_configs: Default::default(), plain: false };
        let (a, b, c) = (p("a", "app", r"C:\work\app"), p("b", "App", r"D:\home\App"), p("c", "site\u{7}", r"C:\site"));
        let all = [a.clone(), b.clone(), c.clone()];
        assert_eq!(name(&a, &all), "Progravity: app (work)");
        assert_eq!(name(&b, &all), "Progravity: App (home)");
        assert_eq!(name(&c, &all), "Progravity: site", "control characters are dropped");
        assert_eq!(name(&a, std::slice::from_ref(&a)), "Progravity: app");
    }
}

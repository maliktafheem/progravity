//! What goes on by itself after the app ended and the user did not end it: a crash, an update, a restart of Windows.
//! One small file names the tasks that are open now. It is written when that changes, and Quit empties it. The next
//! start hands them to wake.rs, which goes on from the steps on record.
use super::*;
use crate::shell::Unheard;
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, path::PathBuf};

const HOUR: u64 = 60 * 60 * 1_000;
/// After a day the user has most likely moved on.
const FRESH: u64 = 24 * HOUR;
/// So many ends of this kind in an hour, and the next start leaves the tasks alone: one of them may be the cause.
const MOST: usize = 3;

/// One chat's task.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(super) struct Task {
    /// A reply runs.
    pub running: bool,
    /// The user's messages wait here for their turn.
    pub queue: bool,
    /// How its replies go.
    pub asked: interaction::Config,
    /// What Gemini has not heard yet.
    pub news: Vec<Unheard>,
    pub look: Option<wake::Look>,
}

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Saved {
    /// When the app was last known to run.
    at: u64,
    /// The starts that found open tasks.
    starts: Vec<u64>,
    chats: BTreeMap<String, Task>,
    /// Subagents at work.
    agents: Vec<String>,
}

/// None: nothing is written, before the start is over and after Quit.
static FILE: Mutex<Option<(PathBuf, Saved)>> = Mutex::new(None);

pub(crate) fn path(data: &std::path::Path) -> PathBuf { data.join(crate::bridge_proto::OPEN_TASKS) }

fn save(path: &std::path::Path, saved: &Saved) -> bool {
    let written = serde_json::to_vec(saved).map_err(std::io::Error::other).and_then(|bytes| store::write_atomic(path, &bytes));
    if let Err(e) = written { log::add(format!("journal: not written ({})", e.kind())); return false; }
    true
}

/// These are open now. Returns when to say so again, so that a long quiet wait does not look old.
pub(super) fn note(chats: BTreeMap<String, Task>, agents: Vec<String>) -> Option<Duration> {
    let mut file = FILE.lock().unwrap();
    let (path, saved) = file.as_mut()?;
    let now = store::now();
    let open = !(chats.is_empty() && agents.is_empty());
    if saved.chats != chats || saved.agents != agents || open && now.saturating_sub(saved.at) >= HOUR {
        let next = Saved { at: now, chats, agents, starts: saved.starts.clone() };
        // The last successful write is what a restart will see, even after a failed Stop save.
        if !save(path, &next) { return Some(Duration::from_secs(5)); }
        *saved = next;
    }
    open.then(|| Duration::from_millis(HOUR))
}

/// The user quits: what was open waits for them.
pub(crate) fn quit() {
    if let Some((path, _)) = FILE.lock().unwrap().take() { save(&path, &Saved::default()); }
}

/// The app starts, and its chats, subagents and commands are read.
pub(crate) fn resume(path: PathBuf) {
    let mut saved: Saved = std::fs::read(&path).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default();
    let now = store::now();
    saved.starts.retain(|at| now.saturating_sub(*at) < HOUR);
    let open = !(saved.chats.is_empty() && saved.agents.is_empty());
    let goes = open && now.saturating_sub(saved.at) < FRESH && saved.starts.len() < MOST;
    if open {
        saved.starts.push(now);
        log::add(format!("journal: {} chats and {} subagents were at work when the app ended{}", saved.chats.len(), saved.agents.len(), if goes { "" } else { "; they wait for the user" }));
    }
    let (chats, agents) = (saved.chats.clone(), saved.agents.clone());
    save(&path, &saved);
    *FILE.lock().unwrap() = Some((path, saved));
    if !goes { return; }
    crate::agents::resume(&agents);
    if chats.values().any(|t| t.queue) { interaction::drop_unseen(); }
    store::lift_restart_pause(&chats.iter().filter(|(_, t)| t.queue).map(|(id, _)| id.as_str()).collect::<Vec<_>>());
    for (chat, task) in chats { wake::resume(&chat, task); }
    interaction::wake_queue();
}

/// Tests only: this scenario's own file, and none after it.
#[cfg(test)]
pub(super) struct TestFile(pub PathBuf);
#[cfg(test)]
impl TestFile {
    pub fn new(folder: &std::path::Path) -> Self { let path = path(folder); resume(path.clone()); Self(path) }
}
#[cfg(test)]
impl Drop for TestFile { fn drop(&mut self) { *FILE.lock().unwrap() = None; } }

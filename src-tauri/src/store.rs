//! Projects and chats. Each chat has a file of its own (store/files.rs), so a save writes that chat and nothing
//! else; what lists and the queue read of all chats is in memory (store/row.rs), and messages are read when they
//! are needed. Files are written atomically (temp file, then rename) and keep their last good copy.
//!
//! Versions up to 1.0.12 kept all of it in one chats.json. The first start moves it over (store/moving.rs); when
//! that fails, this session goes on with chats.json as before ([`Data::files`] is None).
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, sync::{Mutex, MutexGuard}};

mod files;
mod moving;
mod row;
#[cfg(test)]
pub(crate) mod sample;
#[cfg(test)]
mod files_tests;
pub use moving::bring_beside;
pub use row::Row;
pub(crate) use row::Broke;

mod types;
mod persist;
#[cfg(test)]
mod tests;
pub use types::*;
pub use persist::*;
use serde::de::DeserializeOwned;
use std::{io::{self, Read}, path::Path, time::{Duration, Instant}};
#[derive(Default)]
struct Data {
    saved_by: Option<String>,
    projects: Vec<Project>,
    /// Every chat without its messages, in the order they came.
    rows: Vec<Row>,
    /// The chats that are in memory with their messages. With chats.json: all of them.
    held: std::collections::HashMap<String, Slot>,
    queue_pause: Option<String>,
    /// Each chat has a file of its own. None: they are in chats.json.
    files: Option<Files>,
}

struct Slot {
    chat: Chat,
    /// It says more than its file. Such a chat stays in memory, and every later save tries to write it.
    unsaved: bool,
    used: Instant,
}

#[derive(Default)]
struct Files {
    /// When the index is to be written, and whether a list changed since it last was.
    index_due: Option<Instant>,
    listed: bool,
    /// A file that could not be written a moment ago, and again now, is not tried with every save.
    try_late: Option<Instant>,
    logs: std::collections::HashMap<String, std::sync::Arc<StepLog>>,
}

/// Chats with their messages that stay in memory: those used last, and none that was not used for a while.
const HOLD: usize = 8;
const HOLD_FOR: Duration = Duration::from_secs(5 * 60);
/// How long after a change the index is written: soon when a list shows it. A start reads the chats that the
/// index is behind on, so late costs a little time and nothing else.
const INDEX_SOON: Duration = Duration::from_secs(3);
const INDEX_LATE: Duration = Duration::from_secs(60);
/// How long the chats that could not be saved twice wait for the next try.
const LATE: Duration = Duration::from_secs(10);

type Store = Option<(PathBuf, Data)>;
static DATA: Mutex<Store> = Mutex::new(None);

const NO_CHAT: &str = "That chat no longer exists.";
const NO_FOLDER: &str = "The app data folder is unavailable.";

struct Taken { at: usize, row: Row, chat: Option<Slot> }

impl Data {
    fn row(&self, id: &str) -> Option<&Row> { self.rows.iter().find(|r| r.id == id) }

    /// `id` as the main chat of `project`: a chat the sidebar lists there.
    fn main_row(&self, project: &str, id: &str) -> Option<&Row> {
        self.row(id).filter(|r| r.project == project && !r.archived && r.parent.is_none() && r.harness_run.is_none())
    }

    /// A chat that is in memory ([`ready`]).
    fn chat(&self, id: &str) -> Option<&Chat> { self.held.get(id).map(|s| &s.chat) }

    fn has_queue(&self) -> bool { self.rows.iter().any(|r| r.input.has_queue()) }

    /// A message in this chat waits for the user to say whether it reached Gemini.
    fn uncertain(&self, id: &str) -> bool { self.row(id).is_some_and(|r| r.unresolved.is_some()) }

    /// Make this the chat in memory, with its row. It is not saved by that. Returns the one it replaces.
    fn put(&mut self, chat: Chat) -> Option<Slot> {
        let mut row = Row::of(&chat);
        let mut listed = true;
        match self.rows.iter_mut().find(|r| r.id == chat.id) {
            Some(old) => {
                (row.stamp, row.here) = (old.stamp, old.here);
                listed = !old.lists_as(&row);
                *old = row;
            }
            None => self.rows.push(row),
        }
        if let Some(files) = &mut self.files { files.listed |= listed; }
        self.held.insert(chat.id.clone(), Slot { chat, unsaved: true, used: Instant::now() })
    }

    /// Take a chat out of memory: its place in the list, its row and what is held of it.
    fn take(&mut self, id: &str) -> Option<Taken> {
        let at = self.rows.iter().position(|r| r.id == id)?;
        Some(Taken { at, row: self.rows.remove(at), chat: self.held.remove(id) })
    }

    fn put_back(&mut self, taken: Taken) {
        if let Some(slot) = taken.chat { self.held.insert(slot.chat.id.clone(), slot); }
        self.rows.insert(taken.at.min(self.rows.len()), taken.row);
    }

    /// Undo a [`Data::put`]. A chat that was written since is not saved any more.
    fn put_old(&mut self, id: &str, old: Option<Slot>) {
        let written = self.held.get(id).is_some_and(|s| !s.unsaved);
        match old {
            Some(old) => { self.put(old.chat); if let Some(slot) = self.held.get_mut(id) { slot.unsaved = old.unsaved || written; } }
            None => { self.take(id); }
        }
    }

    /// The subagents' chats of `parent` work in this project from now on, as it does. On the disk they follow it
    /// by themselves (files.rs `open`).
    fn move_children(&mut self, parent: &str, project: &str) {
        for row in self.rows.iter_mut().filter(|r| r.parent.as_deref() == Some(parent)) {
            row.project = project.into();
            if let Some(slot) = self.held.get_mut(&row.id) { slot.chat.project = project.into(); }
        }
    }

    /// Keep a chat that was just read from its file in memory.
    fn hold(&mut self, mut chat: Chat, stamp: files::Stamp) {
        let Some(row) = self.rows.iter_mut().find(|r| r.id == chat.id) else { return };
        let mut unsaved = false;
        if !row.here { chat.upgrade(); }
        if row.unread_file.is_some() {
            // The start could not read it, so what the start does comes now.
            unsaved = chat.left_open();
            if unsaved { chat.start_up(); }
        } else {
            // What only memory knows of it.
            chat.input = row.input.clone();
            chat.interrupted = row.interrupted.clone();
        }
        chat.project.clone_from(&row.project);
        *row = Row { stamp: Some(stamp), here: row.here, ..Row::of(&chat) };
        self.held.insert(chat.id.clone(), Slot { chat, unsaved, used: Instant::now() });
    }

    /// The chats that memory may let go of. One that is not saved stays, and so does one with a reply under way:
    /// what that reply says next must find its chat, also while another program holds the file.
    fn free(&self) -> impl Iterator<Item = (&String, &Slot)> {
        self.held.iter().filter(|(id, s)| self.files.is_some() && !s.unsaved && self.row(id).is_none_or(|r| !r.busy))
    }

    /// Let go of chats that were not used lately, but never of one that is asked for now.
    fn trim(&mut self, keep: &[&str]) {
        while self.held.len() > HOLD {
            let oldest = self.free().filter(|(id, _)| !keep.contains(&id.as_str())).min_by_key(|(_, s)| s.used).map(|(id, _)| id.clone());
            let Some(id) = oldest else { return };
            self.held.remove(&id);
        }
    }

    /// Let go of chats that nobody used for a while.
    fn let_go(&mut self, now: Instant) {
        let unused: Vec<String> = self.free().filter(|(_, s)| now >= s.used + HOLD_FOR).map(|(id, _)| id.clone()).collect();
        for id in unused { self.held.remove(&id); }
    }

    /// Save these chats (with chats.json: everything). The first that cannot be written is the error, and what
    /// is not saved stays in memory. What an earlier save could not write is tried again.
    fn save(&mut self, path: &Path, ids: &[&str]) -> Result<(), String> {
        if self.files.is_none() {
            save_whole(path, self)?;
            self.held.values_mut().for_each(|s| s.unsaved = false);
            return Ok(());
        }
        let history = files::folder(path.parent().ok_or(NO_FOLDER)?);
        ids.iter().try_for_each(|id| self.save_one(&history, id).inspect_err(|e| report_error(e)))?;
        let wait = self.files.as_ref().and_then(|f| f.try_late).is_some_and(|at| Instant::now() < at);
        // The user heard of these when they were not saved.
        let late: Vec<String> = self.held.iter().filter(|(_, s)| s.unsaved && !wait).map(|(id, _)| id.clone()).collect();
        for id in late {
            if let (Err(_), Some(files)) = (self.save_one(&history, &id), &mut self.files) { files.try_late = Some(Instant::now() + LATE); }
        }
        self.trim(ids);
        Ok(())
    }

    fn save_one(&mut self, history: &Path, id: &str) -> Result<(), String> {
        let Some(slot) = self.held.get_mut(id).filter(|s| s.unsaved) else { return Ok(()) };
        let log = self.files.as_ref().and_then(|f| f.logs.get(id)).cloned();
        let _writing = log.as_ref().map(|l| l.writer.lock().unwrap());
        let stamp = files::save(history, &slot.chat, &self.projects)?;
        if let Some(log) = &log {
            log.pending.lock().unwrap().clear();
            self.files.as_mut().unwrap().logs.remove(id);
        }
        slot.unsaved = false;
        if let Some(row) = self.rows.iter_mut().find(|r| r.id == id) { (row.stamp, row.here) = (Some(stamp), true); }
        self.index_later();
        Ok(())
    }

    fn index_later(&mut self) {
        let Some(files) = &mut self.files else { return };
        let due = Instant::now() + if files.listed { INDEX_SOON } else { INDEX_LATE };
        if files.index_due.is_none_or(|at| due < at) { files.index_due = Some(due); tend::poke(); }
    }

    fn save_projects(&self, path: &Path) -> Result<(), String> {
        if self.files.is_none() { return save_whole(path, self); }
        files::save_projects(&files::folder(path.parent().ok_or(NO_FOLDER)?), &self.projects)
    }
}

/// The store with these chats in memory. They are read without the store's lock, so a slow disk holds nobody
/// else up. An id without a chat is no error here: the caller finds no row.
fn ready(ids: &[&str]) -> Result<MutexGuard<'static, Store>, String> {
    loop {
        let mut g = DATA.lock().unwrap();
        let Some((path, data)) = g.as_mut() else { return Ok(g) };
        let mut missing = vec![];
        for id in ids {
            if let Some(slot) = data.held.get_mut(*id) { slot.used = Instant::now(); }
            else if let Some(row) = data.row(id) { missing.push((row.id.clone(), row.stamp)); }
        }
        if missing.is_empty() { return Ok(g); }
        let history = files::folder(path.parent().ok_or(NO_FOLDER)?);
        drop(g);
        let read: Vec<_> = missing.into_iter().map(|(id, stamp)| { let found = files::look(&history, &id); (id, stamp, found) }).collect();
        let mut g = DATA.lock().unwrap();
        let Some((_, data)) = g.as_mut() else { return Ok(g) };
        for (id, stamp, found) in read {
            let Some(row) = data.rows.iter_mut().find(|r| r.id == id) else { continue };
            // Another thread read it first, or it changed since: the next round looks again.
            if data.held.contains_key(&id) || row.stamp != stamp { continue; }
            // Nothing is written for a chat that may have been deleted meanwhile: only here it is sure to be there.
            match found.and_then(|whole| whole.map_or_else(|| files::read(&history, &id), Ok)) {
                Ok((file, stamp, _)) => data.hold(file.chat, stamp),
                Err(trouble) => {
                    let why = trouble.say(&row.title, &files::file(&history, &id));
                    crate::log::add("store: a chat could not be read when it was needed".into());
                    // One that another program holds may be read the next time.
                    if !matches!(trouble, files::Trouble::Held(_)) { row.unread_file = Some(why.clone()); }
                    return Err(why);
                }
            }
        }
        data.trim(ids);
        if ids.iter().all(|id| data.held.contains_key(*id) || data.row(id).is_none()) { tend::poke(); return Ok(g); }
    }
}

/// Look at one chat with its messages. None: there is no such chat, or its file cannot be read ([`open_chat`]
/// says why).
pub(crate) fn read_chat<T>(id: &str, f: impl FnOnce(&Chat) -> T) -> Option<T> {
    let g = ready(&[id]).ok()?;
    g.as_ref()?.1.chat(id).map(f)
}

/// As [`read_chat`], for something that goes through all chats (chat/search.rs): one that is not in memory is
/// read for this only, so the chats in use keep their places there.
pub(crate) fn glance<T>(id: &str, f: impl FnOnce(&Chat) -> T) -> Option<T> {
    let history = {
        let g = DATA.lock().unwrap();
        let (path, data) = g.as_ref()?;
        if let Some(chat) = data.chat(id) { return Some(f(chat)); }
        data.row(id)?;
        files::folder(path.parent()?)
    };
    let (file, ..) = match files::look(&history, id).ok()? {
        Some(whole) => whole,
        // It has to be restored: under the store's lock, and only while the chat is there.
        None => {
            let g = DATA.lock().unwrap();
            g.as_ref()?.1.row(id)?;
            files::read(&history, id).ok()?
        }
    };
    Some(f(&file.chat))
}

/// A chat with its messages, or why there is none.
pub(crate) fn open_chat(id: &str) -> Result<Chat, String> {
    let g = ready(&[id])?;
    g.as_ref().and_then(|(_, d)| d.chat(id)).cloned().ok_or_else(|| NO_CHAT.into())
}

/// The work that no save waits for: the index, and letting go of chats that nobody uses.
mod tend {
    use super::*;
    use std::sync::Condvar;

    static WORK: (Mutex<bool>, Condvar) = (Mutex::new(false), Condvar::new());
    /// The newest state of the index that was written, and the number the next one gets.
    static WRITTEN: Mutex<u64> = Mutex::new(0);
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

    pub(super) fn poke() { *WORK.0.lock().unwrap() = true; WORK.1.notify_one(); }

    pub(super) fn start() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            if let Err(e) = std::thread::Builder::new().name("store".into()).spawn(run) { crate::log::add(format!("store: the list of chats is written only at the end ({e})")); }
        });
    }

    fn run() {
        loop {
            let until = DATA.lock().unwrap().as_ref().and_then(|(_, d)| {
                let unused = d.free().map(|(_, s)| s.used + HOLD_FOR).min();
                d.files.as_ref()?.index_due.into_iter().chain(unused).min()
            });
            let mut work = WORK.0.lock().unwrap();
            if !*work {
                work = match until {
                    Some(until) => WORK.1.wait_timeout(work, until.saturating_duration_since(Instant::now())).unwrap().0,
                    None => WORK.1.wait(work).unwrap(),
                };
            }
            *work = false;
            drop(work);
            let index = DATA.lock().unwrap().as_mut().and_then(|(path, data)| {
                let now = Instant::now();
                data.let_go(now);
                if data.files.as_ref()?.index_due.is_none_or(|at| now < at) { return None; }
                index(path, data)
            });
            if let Some((history, no, bytes)) = index { write(&history, no, &bytes); }
        }
    }

    /// The index as it is now.
    fn index(path: &Path, data: &mut Data) -> Option<(PathBuf, u64, Vec<u8>)> {
        let files = data.files.as_mut()?;
        (files.index_due, files.listed) = (None, false);
        // A row that says more than its file must not pass for it: without a stamp the next start reads the file.
        let unsaved = |row: &&Row| data.held.get(&row.id).is_some_and(|s| s.unsaved);
        let bytes = if data.held.values().any(|s| s.unsaved) {
            files::encode_index(&data.rows.iter().map(|r| if unsaved(&r) { Row { stamp: None, ..r.clone() } } else { r.clone() }).collect::<Vec<_>>())
        } else { files::encode_index(&data.rows) };
        Some((files::folder(path.parent()?), NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed), bytes))
    }

    /// Never an older state over a newer one.
    fn write(history: &Path, no: u64, bytes: &[u8]) {
        let mut written = WRITTEN.lock().unwrap();
        if no > *written { files::write_index(history, bytes); *written = no; }
    }

    pub(super) fn index_now(path: &Path, data: &mut Data) {
        if let Some((history, no, bytes)) = index(path, data) { write(&history, no, &bytes); }
    }
}

/// The app ends: write what is not saved yet, and the index.
pub(crate) fn close() {
    let mut g = DATA.lock().unwrap();
    let Some((path, data)) = g.as_mut() else { return };
    if let Some(files) = &mut data.files {
        files.try_late = None;
        for id in files.logs.keys() {
            if let Some(slot) = data.held.get_mut(id) { slot.unsaved = true; }
        }
    }
    if data.held.values().any(|s| s.unsaved) { let _ = data.save(path, &[]); }
    if data.files.as_ref().is_some_and(|f| f.index_due.is_some()) { tend::index_now(path, data); }
}

/// A saved word from a fixed list. One this version does not know (a newer one wrote it, and the user
/// went back) reads as `unknown` instead of making the whole file unreadable. `unknown` must be the
/// careful choice: never delivered, approved or allowed.
pub(crate) fn word_or<'de, D: serde::Deserializer<'de>, T: DeserializeOwned>(d: D, unknown: T) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).unwrap_or(unknown))
}

// The user's own title is the one Gemini never replaces.
fn saved_aim<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::chat::goal::Goal>, D::Error> { word_or(d, None) }
fn saved_title_source<'de, D: serde::Deserializer<'de>>(d: D) -> Result<TitleSource, D::Error> { word_or(d, TitleSource::User) }
pub(crate) fn saved_detached<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<Detached>, D::Error> { word_or(d, Some(Detached::Bin)) }
// None is an ordinary fork.
fn saved_fork_reason<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::chat::handoff::Reason>, D::Error> { word_or(d, None) }

// An unknown mode may be a loose one: Plan changes nothing.
fn saved_permission<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<crate::chat::Permission>, D::Error> { word_or(d, Some(crate::chat::Permission::Plan)) }

/// The one folder with all of the app's data: chats, settings, the connection,
/// subagent jobs, global agent files, the browser profile and pasted files, so uninstall leaves nothing.
pub fn data_dir() -> Result<PathBuf, String> {
    // Tests never write into the data of an app installed on this computer.
    #[cfg(test)]
    let home = Some(crate::test_dir::home());
    #[cfg(not(test))]
    let home = std::env::var_os("USERPROFILE");
    let home = home.ok_or("Windows user profile is unavailable.")?;
    let home = PathBuf::from(home);
    if !home.is_absolute() { return Err("Windows user profile must be an absolute path.".into()); }
    Ok(home.join(crate::agent_files::HOME_DIR))
}

pub fn load(path: PathBuf) -> Result<(), String> {
    let root = path.parent().ok_or(NO_FOLDER)?.to_path_buf();
    let mut data = if files_there(&root)? { open_files(&root)? } else {
        let (data, lost) = open_whole(&path, &root)?;
        match if one_file_each() { moving::run(&root, &data, &lost) } else { Err(String::new()) } {
            Ok(()) => { drop(data); open_files(&root)? }
            // Saving chats.json would drop the chats in it that cannot be read.
            Err(_) if !lost.is_empty() => return Err(corrupt("chats.json")),
            Err(why) => { stay_with_whole(&path, data, &why) }
        }
    };
    data.queue_pause = data.has_queue().then(|| crate::chat::interaction::RESTARTED.into());
    ensure_plain(&mut data, &root);
    if data.files.is_some() && data.held.values().any(|s| s.unsaved) { let _ = data.save(&path, &[]); }
    *DATA.lock().unwrap() = Some((path, data));
    if cfg!(not(test)) { tend::start(); }
    Ok(())
}

/// The folder in the data folder that holds the chats' own files (store/files.rs).
pub(crate) const HISTORY: &str = "history";

/// The folder that has the chats' older messages (`recall/`) and pictures (`looks/`): with the chats' own
/// files, or in the data folder itself while the chats are in chats.json.
pub(crate) fn beside(root: &Path) -> PathBuf {
    let history = files::folder(root);
    if history.is_dir() { history } else { root.into() }
}

#[cfg(not(test))]
fn one_file_each() -> bool { true }
/// Tests: `PROGRAVITY_OLD_STORE=1` runs them with chats.json, as after a move that failed.
#[cfg(test)]
pub(crate) fn one_file_each() -> bool { !tests::OLD_WAY.load(std::sync::atomic::Ordering::Relaxed) && std::env::var_os("PROGRAVITY_OLD_STORE").is_none() }

fn files_there(root: &Path) -> Result<bool, String> {
    let folder = files::folder(root);
    match folder.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        meta => meta.and_then(|m| { crate::tools::check_link(&folder, &m)?; if m.is_dir() { Ok(true) } else { Err(io::Error::other("not a folder")) } })
            .map_err(|e| unreadable("The folder with your chats", e)),
    }
}

/// Each chat from its own file, and what an older version did with chats.json in between.
fn open_files(root: &Path) -> Result<Data, String> {
    // A move that was cut off left this. The chats are in their folder, so nothing in it is needed.
    if let Err(e) = moving::clear(root) { crate::log::add(format!("store: a folder of an unfinished move stays ({e})")); }
    let files::Found { projects, rows, settled, stale } = files::open(root)?;
    let mut data = Data { projects, rows, files: Some(Files::default()), ..Default::default() };
    for chat in settled { data.put(chat); }
    moving::take_in(root, &mut data);
    crate::chat::interaction::Input::go_on_after(&data.rows);
    if stale || data.files.as_ref().is_some_and(|f| f.listed) { data.index_later(); }
    Ok(data)
}

/// chats.json, with every chat in memory, and those in it that this version cannot read.
fn open_whole(path: &Path, root: &Path) -> Result<(Data, Vec<Value>), String> {
    let mut lost = vec![];
    let saved = load_critical(path, |_| true).or_else(|e| {
        // One chat that cannot be read must not keep the others away.
        if e != corrupt("chats.json") { return Err(e); }
        let (whole, unread) = read_apart(path).ok_or(e)?;
        lost = unread;
        Ok(Some(whole))
    })?;
    let mut whole: Whole = if saved.is_some() { saved } else { restore_missing(path)? }.unwrap_or_default();
    // Two chats under one id, or an id that cannot name a file: all of them stay.
    let mut ids = std::collections::HashSet::new();
    let mut renamed = std::collections::HashMap::new();
    for chat in &mut whole.chats {
        let old = (!files::fits(&chat.id)).then(|| chat.id.clone());
        while !files::fits(&chat.id) || !ids.insert(chat.id.to_ascii_lowercase()) { chat.id = new_id(); }
        if let Some(old) = old { renamed.insert(old, chat.id.clone()); }
    }
    for chat in &mut whole.chats { if let Some(new) = chat.parent.as_ref().and_then(|p| renamed.get(p)) { chat.parent = Some(new.clone()); } }
    crate::chat::interaction::Input::restore_order(&mut whole.chats);
    let mut data = Data { saved_by: whole.saved_by, projects: whole.projects, ..Default::default() };
    for mut chat in whole.chats {
        chat.upgrade();
        chat.start_up();
        data.rows.push(Row::of(&chat));
        data.held.insert(chat.id.clone(), Slot { chat, unsaved: false, used: Instant::now() });
    }
    crate::chat::bin::load(root, |id| data.row(id).is_some());
    ensure_plain(&mut data, root);
    Ok((data, lost))
}

/// A damaged chats.json that is still JSON: its chats one by one, and those that are no chat to this version.
fn read_apart(path: &Path) -> Option<(Whole, Vec<Value>)> {
    #[derive(Deserialize)]
    struct Apart { projects: Vec<Project>, chats: Vec<Value> }
    let apart: Apart = serde_json::from_reader(io::BufReader::new(open_json(path).ok()?)).ok()?;
    let (mut chats, mut lost) = (vec![], vec![]);
    for raw in apart.chats { match serde_json::from_value(raw.clone()) { Ok(chat) => chats.push(chat), Err(_) => lost.push(raw) } }
    crate::log::add(format!("store: {} of {} chats in chats.json could not be read", lost.len(), lost.len() + chats.len()));
    (!lost.is_empty()).then_some((Whole { saved_by: None, projects: apart.projects, chats }, lost))
}

/// The chats could not get a file each: this session works with chats.json, as versions before did.
fn stay_with_whole(path: &Path, mut data: Data, why: &str) -> Data {
    if !why.is_empty() {
        crate::log::add(format!("store: going on with chats.json ({why})"));
        notify(&format!("Progravity could not give each chat a file of its own yet: {why}. Your chats are as they were, and the next start tries again."));
    }
    if data.saved_by.as_deref() != Some(VERSION) {
        if !data.rows.is_empty() { keep_before(path, VERSION); }
        data.saved_by = Some(VERSION.into());
    }
    data
}

const VERSION: &str = env!("CARGO_PKG_VERSION");
/// Copies of the chats from before another version first saved them: the newest ones stay.
const KEPT_BEFORE: usize = 2;

/// Another app version saved this file, before an update or after going back to an older one. Keep it as
/// it was: this version's first save drops what it does not know.
fn keep_before(path: &Path, version: &str) {
    let copy = path.with_extension(format!("json.before-{version}"));
    let stage = path.with_extension("json.before.tmp");
    if let Err(e) = copy_whole(path, &stage).and_then(|()| put_in_place(&stage, &copy, false)) {
        let _ = std::fs::remove_file(&stage);
        crate::log::add(format!("store: no copy of the chats from before version {version} ({e})"));
        return;
    }
    let old = |entry: std::fs::DirEntry| {
        let own = entry.file_name().to_str().is_some_and(|n| n.starts_with("chats.json.before-"));
        (own && entry.path() != copy).then(|| Some((entry.metadata().ok()?.modified().ok()?, entry.path()))).flatten()
    };
    let mut others: Vec<_> = path.parent().and_then(|dir| std::fs::read_dir(dir).ok()).into_iter().flatten().flatten().filter_map(old).collect();
    others.sort();
    others.truncate((others.len() + 1).saturating_sub(KEPT_BEFORE));
    for (_, path) in others { let _ = std::fs::remove_file(path); }
}

/// Add the built-in project for chats without a project, or bring its folder up to date.
fn ensure_plain(data: &mut Data, data_dir: &Path) {
    let dir = data_dir.join(PLAIN_DIR);
    if let Err(e) = std::fs::create_dir_all(&dir) { crate::log::add(format!("chats: could not make the folder for chats without a project ({e})")); }
    // An empty folder of no chat: a new chat whose first turn never started.
    for entry in crate::files::check_folder_links(&dir).and_then(|_| std::fs::read_dir(&dir)).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let known = name.to_str().is_some_and(|id| data.row(id).is_some());
        if !known && entry.file_type().is_ok_and(|t| t.is_dir()) { let _ = std::fs::remove_dir(entry.path()); }
    }
    let path = dir.to_string_lossy().into_owned();
    // Found by its id too: a version before 1.0.8 drops the `plain` flag when it saves (seen
    // 2026-12-20 after going back to 1.0.7), and a second "chats" would then appear.
    for p in &mut data.projects { p.plain = p.id == PLAIN; }
    let is_plain = |p: &Project| p.plain;
    let mut seen = false;
    data.projects.retain(|p| !is_plain(p) || !std::mem::replace(&mut seen, true));
    match data.projects.iter_mut().find(|p| is_plain(p)) {
        Some(p) => { p.path = path; p.plain = true; }
        None => data.projects.push(Project { id: PLAIN.into(), name: "Chats".into(), path, instructions_enabled: false, auto_check: None, type_errors: None, declined_notes: Vec::new(),
            context_folders: Vec::new(), permission_rules: Vec::new(), known_programs: Vec::new(), approved_configs: Default::default(), main_chat: None, goal: None, plain: true }),
    }
}

pub(crate) fn valid_chat_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// The folder of a chat without a project; `id` is the top-level chat's.
pub(crate) fn plain_folder(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join(PLAIN_DIR).join(id)
}

/// Delete a chat's own folder (chats without a project). A chat moved into a project took its
/// files along, so most have none.
pub(crate) fn remove_plain_folder(data_dir: &Path, id: &str) {
    if !valid_chat_id(id) || crate::files::check_folder_links(&data_dir.join(PLAIN_DIR)).is_err() { return; }
    let dir = plain_folder(data_dir, id);
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) if meta.is_dir() && crate::tools::check_link(&dir, &meta).is_ok() => {
            if let Err(e) = std::fs::remove_dir_all(&dir) { crate::log::add(format!("chats: could not delete a chat's folder ({e})")); }
        }
        _ => {}
    }
}

/// The folder of chat `id` if it has no project ([`copy_plain_files`] copies from it).
pub(crate) fn chat_folder(id: &str) -> Result<PathBuf, String> {
    if !valid_chat_id(id) { return Err("Invalid chat folder.".into()); }
    Ok(plain_folder(&folder()?, id))
}

/// Copy the files in `dir`, a chat's own folder ([`chat_folder`]), into `root`, the project the
/// chat moves to, at the same paths. Nothing is copied when one would replace a file there, and a
/// failed copy takes back what it copied. Touches no store data, so it can run inside an update.
pub(crate) fn copy_plain_files(dir: &Path, root: &Path) -> Result<Vec<PathBuf>, String> {
    crate::files::check_folder_links(dir).map_err(|_| "The chat's folder is missing or linked.")?;
    let dir = dir.canonicalize().map_err(|e| e.to_string())?;
    let mut files = vec![];
    let mut folders = vec![PathBuf::new()];
    while let Some(rel) = folders.pop() {
        for entry in std::fs::read_dir(dir.join(&rel)).map_err(|e| e.to_string())? {
            let entry = entry.map_err(|e| e.to_string())?;
            let rel = rel.join(entry.file_name());
            let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
            crate::tools::check_link(&entry.path(), &meta).map_err(|_| format!("{} in the chat's folder is a link.", rel.display()))?;
            if meta.is_dir() { folders.push(rel); } else { files.push(rel); }
        }
    }
    let taken: Vec<String> = files.iter().filter(|rel| std::fs::symlink_metadata(root.join(rel)).is_ok())
        .map(|rel| rel.display().to_string()).collect();
    if !taken.is_empty() {
        let more = if taken.len() > 3 { format!(" and {} more", taken.len() - 3) } else { String::new() };
        return Err(format!("The project already has {}{more}, which this chat also made. Rename or remove it there first.",
            taken[..taken.len().min(3)].join(", ")));
    }
    let mut copied = vec![];
    for rel in &files {
        match crate::tools::copy_new_into(root, rel, &dir.join(rel)) {
            Ok(to) => copied.push(to),
            Err(e) => {
                for to in copied { let _ = std::fs::remove_file(to); }
                return Err(format!("The chat's files could not be moved: {e}"));
            }
        }
    }
    Ok(copied)
}

/// Delete the folder of chat `id` (a chat without a project, or one that just left it).
pub(crate) fn remove_chat_folder(id: &str) {
    if let Ok(dir) = folder() { remove_plain_folder(&dir, id); }
}

/// Whether `root` is the folder of a chat without a project (it lives in the data folder, which
/// is never a project, as worktrees do).
pub(crate) fn is_plain_workspace(root: &Path) -> bool {
    let g = DATA.lock().unwrap();
    let Some((path, data)) = g.as_ref() else { return false };
    let Some(dir) = path.parent().and_then(|d| d.join(PLAIN_DIR).canonicalize().ok()) else { return false };
    root.parent() == Some(dir.as_path()) && root.file_name().and_then(|n| n.to_str()).is_some_and(|id| {
        data.row(id).is_some_and(|c| c.parent.is_none() && c.project == PLAIN) || reserved(id)
    })
}

fn with<R>(f: impl FnOnce(&mut Data) -> R) -> R {
    let mut g = DATA.lock().unwrap();
    // A test need not load an empty store itself, or it passes only after one that did.
    #[cfg(test)]
    g.get_or_insert_with(|| (PathBuf::from(crate::test_dir::home()).join("no-store").join("chats.json"), Data::default()));
    f(&mut g.as_mut().expect("store not loaded").1)
}

/// chats.json, with everything in it.
fn save_whole(path: &std::path::Path, data: &Data) -> Result<(), String> {
    let chats = data.rows.iter().filter_map(|r| data.chat(&r.id)).collect();
    save_as::<Whole>(path, &WholeRef { saved_by: &data.saved_by, projects: &data.projects, chats, queue_pause: &data.queue_pause }, |_| true, false)
}

/// Write everything that is not saved yet.
pub fn save_chats() -> Result<(), String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let unsaved: Vec<String> = data.held.iter().filter(|(_, s)| s.unsaved).map(|(id, _)| id.clone()).collect();
    let mut result = data.save_projects(path);
    for id in &unsaved { result = result.and(data.save(path, &[id])); }
    result
}


pub fn now() -> u64 {
    #[cfg(test)]
    if let Some(ms) = crate::gemini::sim::virtual_now() { return ms; }
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(crate) fn chat_is_archived(id: &str) -> bool {
    inspect_chats(|chats, _| chats.iter().any(|chat| chat.id == id && chat.archived))
}

/// Whether there is any chat. An empty history can be a lost one, so nothing is cleaned up by it.
pub(crate) fn has_chats() -> bool {
    inspect_chats(|chats, _| !chats.is_empty())
}

pub(crate) fn chat_exists(id: &str) -> bool {
    inspect_chats(|chats, _| chats.iter().any(|chat| chat.id == id))
}

/// Whether the app still has the chat, in its history, in the bin or on its way in from an export: what it
/// left on disk is only cleaned up when this says no. One look at both, so a chat on its way between them is always seen.
pub(crate) fn chat_kept(id: &str) -> bool {
    inspect_chats(|chats, _| chats.iter().any(|chat| chat.id == id) || crate::chat::bin::holds(id) || crate::portable::coming(id))
}

/// As [`chat_kept`], for the clean-ups of what stands beside the chats: what a chat left stays also while its
/// damaged file does (the user deleted it, and the window said that the file stays), and while the bin cannot say
/// what it holds.
pub(crate) fn leavings_kept(id: &str) -> bool {
    chat_kept(id) || crate::chat::bin::unsure() || folder().is_ok_and(|root| files::is_aside(&files::folder(&root), id))
}

/// Remove what was set aside of a chat's file: the chat was removed for good.
pub(crate) fn forget_aside(root: &Path, id: &str) { files::erase_aside(&files::folder(root), id); }

pub(crate) fn chat_summary(id: &str) -> Option<ChatSummary> {
    inspect_chats(|chats, _| chats.iter().find(|chat| chat.id == id).map(Row::summary_data))
}

pub fn new_id() -> String {
    crate::server::random_token()[..12].replace(['-', '_'], "x")
}

pub fn projects() -> Vec<Project> {
    with(|d| d.projects.clone())
}

pub fn project(id: &str) -> Option<Project> {
    with(|d| d.projects.iter().find(|p| p.id == id).cloned())
}

/// Add a folder as a project (or return the existing one for the same folder).
pub fn add_project(path: String) -> Project {
    let mut g = DATA.lock().unwrap();
    let (store, data) = g.as_mut().expect("store not loaded");
    if let Some(p) = data.projects.iter().find(|p| p.path.eq_ignore_ascii_case(&path)) { return p.clone(); }
    let p = Project::new(new_id(), path);
    data.projects.push(p.clone());
    // A failure is reported, and the project is saved with the next change of one.
    let _ = data.save_projects(store);
    p
}

fn alias_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')
}

pub(crate) fn valid_context_folder_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= MAX_CONTEXT_ALIAS && name.chars().all(alias_char)
        && !name.ends_with('.') && !crate::tools::windows_device_name(name)
}

fn context_alias(basename: &str, folders: &[ContextFolder]) -> String {
    let ascii: String = basename.chars().take(MAX_CONTEXT_ALIAS)
        .map(|c| if alias_char(c) { c } else { '-' }).collect();
    let base = ascii.trim_matches('-').trim_end_matches('.');
    let base = if valid_context_folder_name(base) { base } else { "folder" };
    let taken = |name: &str| folders.iter().any(|folder| folder.name.eq_ignore_ascii_case(name));
    let mut name = base.to_owned();
    let mut number = 2;
    while taken(&name) {
        let suffix = format!("-{number}");
        name = format!("{}{suffix}", &base[..base.len().min(MAX_CONTEXT_ALIAS - suffix.len())]);
        number += 1;
    }
    name
}

pub(crate) fn project_permission_rules(id: &str) -> Option<Vec<crate::permissions::PermissionRule>> {
    let guard = DATA.lock().unwrap();
    guard.as_ref()?.1.projects.iter().find(|project| project.id == id)
        .map(|project| project.permission_rules.clone())
}

pub(crate) fn update_project_rules(
    id: &str,
    update: impl FnOnce(&mut Vec<crate::permissions::PermissionRule>) -> Result<bool, String>,
) -> Result<bool, String> {
    let mut changed = false;
    update_project(id, |project| {
        changed = update(&mut project.permission_rules)?;
        Ok(changed)
    })?;
    Ok(changed)
}

pub(crate) fn known_programs(id: &str) -> Vec<String> {
    let guard = DATA.lock().unwrap();
    guard.as_ref().and_then(|(_, data)| data.projects.iter().find(|p| p.id == id)).map(|p| p.known_programs.clone()).unwrap_or_default()
}

/// `update` says whether it changed the list.
pub(crate) fn update_known_programs(id: &str, update: impl FnOnce(&mut Vec<String>) -> bool) -> Result<(), String> {
    update_project(id, |project| Ok(update(&mut project.known_programs))).map(|_| ())
}

fn update_project(
    id: &str,
    update: impl FnOnce(&mut Project) -> Result<bool, String>,
) -> Result<Project, String> {
    let mut guard = DATA.lock().unwrap();
    let (path, data) = guard.as_mut().expect("store not loaded");
    let index = data.projects.iter().position(|p| p.id == id).ok_or("That project no longer exists.")?;
    let mut project = data.projects[index].clone();
    if !update(&mut project)? { return Ok(project); }
    let previous = std::mem::replace(&mut data.projects[index], project.clone());
    if let Err(error) = data.save_projects(path) {
        data.projects[index] = previous;
        return Err(error);
    }
    Ok(project)
}

pub fn add_context_folder(id: &str, chosen: &Path) -> Result<Project, String> {
    update_project(id, |project| {
        let root = crate::files::context_folder_root(chosen)?;
        let project_root = Path::new(&project.path).canonicalize().map_err(|_| "The project folder is unavailable.")?;
        if root.starts_with(&project_root) || project_root.starts_with(&root) {
            return Err("Choose a context folder outside the project and its parent folders.".into());
        }
        let path = crate::browse::display_path(&root);
        if crate::files::saved_context_folder_root(&path)? != root {
            return Err("The context folder could not be reopened from its saved path.".into());
        }
        if project.context_folders.iter().any(|folder| folder.path.eq_ignore_ascii_case(&path)) {
            return Err("This context folder is already attached.".into());
        }
        if project.context_folders.len() >= MAX_CONTEXT_FOLDERS {
            return Err(format!("A project can have up to {MAX_CONTEXT_FOLDERS} context folders."));
        }
        let basename = root.file_name().map(|name| name.to_string_lossy()).unwrap_or_default();
        let name = context_alias(&basename, &project.context_folders);
        project.context_folders.push(ContextFolder { id: new_id(), name, path, write: false });
        Ok(true)
    })
}

/// Open a folder for changes, or take that back.
pub fn set_context_folder_write(project: &str, id: &str, write: bool) -> Result<Project, String> {
    update_project(project, |project| {
        let folder = project.context_folders.iter_mut().find(|folder| folder.id == id).ok_or("That context folder is no longer attached.")?;
        Ok(std::mem::replace(&mut folder.write, write) != write)
    })
}

pub fn remove_context_folder(project: &str, id: &str) -> Result<Project, String> {
    update_project(project, |project| {
        let index = project.context_folders.iter().position(|folder| folder.id == id)
            .ok_or("That context folder is no longer attached.")?;
        project.context_folders.remove(index);
        Ok(true)
    })
}

pub fn project_context_folders(project: &str) -> Vec<ContextFolder> {
    with(|data| data.projects.iter().find(|p| p.id == project)
        .map(|p| p.context_folders.clone()).unwrap_or_default())
}

pub fn resolve_context_folder(project: &str, name: &str) -> Option<ContextFolder> {
    if !valid_context_folder_name(name) { return None; }
    project_context_folders(project).into_iter().find(|folder| folder.name == name)
}

pub fn set_project_instructions(id: &str, enabled: bool) -> Result<(), String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let i = data.projects.iter().position(|p| p.id == id).ok_or("That project no longer exists.")?;
    let previous = data.projects[i].instructions_enabled;
    if previous == enabled {
        return Ok(());
    }
    data.projects[i].instructions_enabled = enabled;
    if let Err(e) = data.save_projects(path) {
        data.projects[i].instructions_enabled = previous;
        return Err(e.to_string());
    }
    Ok(())
}

/// The main chat of a project, while it is one of its listed chats.
pub fn main_chat(project: &str) -> Option<String> {
    let guard = DATA.lock().unwrap();
    let data = &guard.as_ref()?.1;
    let id = data.projects.iter().find(|p| p.id == project)?.main_chat.as_deref()?;
    data.main_row(project, id).map(|c| c.id.clone())
}

/// The main chat of a project, made empty when there is none.
pub fn open_main_chat(project: &str, account: &str) -> Result<ChatSummary, String> {
    if project == PLAIN { return Err("Chats without a project have no main chat.".into()); }
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let index = data.projects.iter().position(|p| p.id == project).ok_or("That project no longer exists.")?;
    if let Some(row) = data.projects[index].main_chat.as_deref().and_then(|id| data.main_row(project, id)) { return Ok(row.summary_data()); }
    let mut chat = prepare_chat(data, None, None, project, MAIN_CHAT, account)?;
    chat.rename(MAIN_CHAT)?;
    let summary = chat.summary_data();
    save_chat(path, data, chat)?;
    // When this is not saved, an empty chat stays in the project's list and the next click makes another one.
    let previous = data.projects[index].main_chat.replace(summary.id.clone());
    if let Err(error) = data.save_projects(path) { data.projects[index].main_chat = previous; return Err(error); }
    Ok(summary)
}

/// What the main chat is called until the user renames it.
const MAIN_CHAT: &str = "Main chat";

/// Make `chat` the main chat of its project; None leaves the project without one.
pub fn set_main_chat(project: &str, chat: Option<&str>) -> Result<Project, String> {
    if chat.is_some_and(|id| DATA.lock().unwrap().as_ref().is_none_or(|(_, data)| data.main_row(project, id).is_none())) {
        return Err("That chat is no longer in this project.".into());
    }
    update_project(project, |p| Ok(std::mem::replace(&mut p.main_chat, chat.map(str::to_owned)).as_deref() != chat))
}

/// The user said no to a note Gemini offered. The newest 100 are kept, so it is not offered again.
pub(crate) fn decline_note(project: &str, text: &str) -> Result<(), String> {
    const MOST: usize = 100;
    let text = text.trim().to_owned();
    update_project(project, |p| {
        if p.declined_notes.contains(&text) { return Ok(false); }
        p.declined_notes.push(text.clone());
        let over = p.declined_notes.len().saturating_sub(MOST);
        p.declined_notes.drain(..over);
        Ok(true)
    }).map(|_| ())
}

pub(crate) fn declined_note(project: &str, text: &str) -> bool {
    let same = |a: &str| a.trim().trim_end_matches('.').to_lowercase() == text.trim().trim_end_matches('.').to_lowercase();
    self::project(project).is_some_and(|p| p.declined_notes.iter().any(|d| same(d)))
}

pub fn set_auto_check(project: &str, name: Option<String>) -> Result<Project, String> {
    update_project(project, |p| Ok(std::mem::replace(&mut p.auto_check, name.clone()) != name))
}

pub(crate) fn set_type_errors(project: &str, allowed: Option<crate::type_errors::Allowed>) -> Result<Project, String> {
    update_project(project, |p| Ok(std::mem::replace(&mut p.type_errors, allowed.clone()) != allowed))
}

/// The action has another name now, or is gone.
pub(crate) fn rename_auto_check(project: &str, from: &str, to: Option<&str>) -> Result<(), String> {
    update_project(project, |p| {
        let is = p.auto_check.as_deref() == Some(from);
        if is { p.auto_check = to.map(str::to_owned); }
        Ok(is)
    }).map(drop)
}

pub fn set_project_goal(project: &str, goal: Option<String>) -> Result<Project, String> {
    update_project(project, |p| Ok(std::mem::replace(&mut p.goal, goal.clone()) != goal))
}

/// Approve (Some hash) or withdraw approval (None) of one project config file.
pub fn set_project_config_approval(id: &str, name: &str, sha256: Option<String>) -> Result<(), String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let project = data.projects.iter_mut().find(|p| p.id == id).ok_or("That project no longer exists.")?;
    let previous = match sha256 {
        Some(hash) => project.approved_configs.insert(name.to_owned(), hash),
        None => project.approved_configs.remove(name),
    };
    if let Err(e) = data.save_projects(path) {
        let project = data.projects.iter_mut().find(|p| p.id == id).expect("project just found");
        match previous {
            Some(hash) => { project.approved_configs.insert(name.to_owned(), hash); }
            None => { project.approved_configs.remove(name); }
        }
        return Err(e.to_string());
    }
    Ok(())
}

/// Forget a project (files on disk are untouched) and move its chats to the bin. Returns the queued
/// messages that went with them, as `delete_chat` does.
pub fn remove_project(id: &str, after_commit: impl FnOnce()) -> Result<Vec<(String, String)>, String> {
    if id == PLAIN { return Err("Chats without a project cannot be removed as a whole. Delete them one by one.".into()); }
    let dropped = remove(Some(id), |c| c.project == id, true)?;
    // Only now: a removal that could not be saved leaves the project, and its check results with it.
    if let Err(error) = crate::checks::forget_project(id) {
        crate::log::add(format!("checks: could not forget a removed project's runs ({error})"));
    }
    // Scheduled starts hold the schedule mutex while acquiring harness control.
    // Once the project is gone no new run can start, so release control first.
    after_commit();
    crate::schedules::remove_project(id)?;
    Ok(dropped)
}

/// Active chats without their messages, pinned first and newest first within each group.
pub fn chat_list() -> Vec<Value> {
    chat_summaries(None)
}

pub fn chat_summaries(query: Option<&str>) -> Vec<Value> {
    let query = query.map(str::to_lowercase);
    inspect_chats(|chats, _| {
        let mut v: Vec<&Row> = chats.iter().filter(|c| {
            !c.hidden() && query.as_ref().map_or(!c.archived, |q| {
                let title = c.title.to_lowercase();
                q.split_whitespace().all(|word| title.contains(word))
            })
        }).collect();
        v.sort_by_key(|c| (!c.pinned, std::cmp::Reverse(c.updated)));
        v.into_iter().map(Row::summary).collect()
    })
}

pub fn organize_chat(id: &str, edit: impl FnOnce(&mut Chat) -> Result<(), String>) -> Result<Value, String> {
    update_chat_atomic(id, |chat| {
        if chat.parent.is_some() || chat.harness_run.is_some() { return Err("Only regular top-level chats can be organized.".into()); }
        edit(chat)?;
        Ok(chat.summary())
    })
}

pub(crate) fn owner_chat(id: &str) -> Option<Chat> {
    chat(id).filter(|c| c.harness_run.is_none())
}

/// A chat with its messages. For its listed fields alone, `chat_title` and its neighbours read no file.
pub fn chat(id: &str) -> Option<Chat> { read_chat(id, Chat::clone) }

/// A field of a chat's row.
fn listed<T>(id: &str, f: impl FnOnce(&Row) -> T) -> Option<T> {
    DATA.lock().unwrap().as_ref()?.1.row(id).map(f)
}

pub fn chat_title(id: &str) -> Option<String> { listed(id, |c| c.title.clone()) }

/// A chat's title where nothing says which project it belongs to: a main chat goes by its project's name.
pub fn title_alone(id: &str) -> Option<String> {
    let guard = DATA.lock().unwrap();
    let data = &guard.as_ref()?.1;
    let main = data.projects.iter().find(|p| p.main_chat.as_deref() == Some(id) && data.main_row(&p.id, id).is_some());
    main.map(|p| p.name.clone()).or_else(|| data.row(id).map(|c| c.title.clone()))
}

pub fn chat_project(id: &str) -> Option<String> { listed(id, |c| c.project.clone()) }

/// Whether it is a chat of the user's: not one of a harness run, which manages its own.
pub(crate) fn is_owners(id: &str) -> bool { listed(id, |c| c.harness_run.is_none()) == Some(true) }

pub(crate) fn is_unread(id: &str) -> bool { listed(id, |c| c.unread) == Some(true) }

pub(crate) fn chat_harness(id: &str) -> Option<String> { listed(id, |c| c.harness_run.clone())? }

fn worktree_owner<'a>(data: &'a Data, chat: &'a Row) -> Option<&'a Row> {
    match &chat.parent {
        // A subagent works in its parent's folder, or in a copy of its own (agents/copy.rs).
        Some(parent) if chat.worktree.is_none() => data.row(parent).filter(|c| c.parent.is_none() && c.project == chat.project),
        _ => Some(chat),
    }
}

/// The copy of the project that a subagent or a chat works in.
pub(crate) fn own_copy(chat_id: &str) -> Option<ChatWorktree> { copy_of(DATA.lock().unwrap().as_ref()?.1.row(chat_id)?).cloned() }
fn copy_of(c: &Row) -> Option<&ChatWorktree> { c.worktree.as_ref().filter(|w| c.harness_run.is_none() && w.is_copy()) }

/// Those that have a copy, of the chats that `wanted` takes: their id, the chat they belong to (their own when they are
/// no subagent) and their project.
pub(crate) fn copies(wanted: impl Fn(&str, &str, &str) -> bool) -> Vec<(String, ChatWorktree)> {
    let g = DATA.lock().unwrap();
    let Some((_, data)) = g.as_ref() else { return vec![] };
    data.rows.iter().filter_map(|c| Some((c, copy_of(c)?))).filter(|(c, _)| wanted(&c.id, c.parent.as_deref().unwrap_or(&c.id), &c.project))
        .map(|(c, copy)| (c.id.clone(), copy.clone())).collect()
}

/// Give a chat a copy to work in, or take it away. From then on it works in the project's folder, a subagent in its
/// parent's.
pub(crate) fn set_copy(chat_id: &str, copy: Option<ChatWorktree>) -> Result<(), String> {
    update_chat_atomic(chat_id, |chat| {
        if chat.worktree.as_ref().is_some_and(|w| !w.is_copy()) { return Err("This chat has a worktree of its own.".into()); }
        if chat.parent.is_none() && chat.worktree.is_none() && copy.is_some() {
            if let Some(reply) = chat.messages.last_mut().filter(|m| m.role == "gemini" && m.done.is_none()) {
                reply.apart = Some(crate::git::copies::State::Works { settles: vec![] });
            }
        }
        chat.worktree = copy;
        Ok(())
    })?;
    if let Some(root) = chat_project(chat_id).and_then(|project| crate::files::workspace_root(&project, Some(chat_id)).ok()) { crate::shell::moved(chat_id, &root); }
    Ok(())
}

pub fn chat_worktree(chat_id: &str) -> Option<ChatWorktree> {
    let g = DATA.lock().unwrap();
    let (_, data) = g.as_ref()?;
    let chat = data.row(chat_id)?;
    worktree_owner(data, chat)?.worktree.clone()
}

pub fn chat_project_effective(chat_id: &str) -> Option<Project> {
    effective_workspace(chat_id).map(|(project, _)| project)
}

fn effective_workspace(chat_id: &str) -> Option<(Project, Option<String>)> {
    let g = DATA.lock().unwrap();
    let (path, data) = g.as_ref()?;
    let Some(chat) = data.row(chat_id) else {
        // A new chat without a project, before its first save.
        if !reserved(chat_id) { return None; }
        let mut project = data.projects.iter().find(|p| p.plain)?.clone();
        project.path = plain_folder(path.parent()?, chat_id).to_string_lossy().into_owned();
        return Some((project, Some(chat_id.into())));
    };
    let owner = worktree_owner(data, chat)?;
    let mut project = data.projects.iter().find(|p| p.id == chat.project)?.clone();
    let workspace_chat = if project.plain {
        if !valid_chat_id(&owner.id) { return None; }
        project.path = plain_folder(path.parent()?, &owner.id).to_string_lossy().into_owned();
        Some(owner.id.clone())
    } else if let Some(worktree) = &owner.worktree {
        checked_worktree_path(path.parent()?, owner, worktree)?;
        project.path.clone_from(&worktree.path);
        Some(owner.id.clone())
    } else {
        None
    };
    Some((project, workspace_chat))
}

pub fn workspace_project(project_id: &str, chat_id: Option<&str>) -> Result<Project, String> {
    workspace(project_id, chat_id).map(|(project, _)| project)
}

pub(crate) fn workspace(project_id: &str, chat_id: Option<&str>) -> Result<(Project, Option<String>), String> {
    if let Some(id) = chat_id {
        let (project, workspace_chat) = effective_workspace(id).ok_or("That chat or its project no longer exists.")?;
        if project.id != project_id { return Err("That chat belongs to a different project.".into()); }
        Ok((project, workspace_chat))
    } else if project_id == PLAIN {
        Err("A chat without a project has its own folder once it starts.".into())
    } else {
        project(project_id).map(|project| (project, None)).ok_or_else(|| "This project is no longer in the app.".into())
    }
}

pub fn set_chat_worktree(chat_id: &str, worktree: Option<ChatWorktree>) -> Result<(), String> {
    update_chat_atomic(chat_id, |chat| {
        if chat.parent.is_some() { return Err("Only top-level chats can own a worktree.".into()); }
        if chat.worktree != worktree {
            chat.worktree = worktree;
            chat.project_context_pending = true;
            chat.agent_context.clear();
        }
        Ok(())
    })?;
    // It hears of its commands in the folder it works in now.
    if let Some(root) = chat_project(chat_id).and_then(|project| crate::files::workspace_root(&project, Some(chat_id)).ok()) { crate::shell::moved(chat_id, &root); }
    Ok(())
}

pub fn create_worktree_chat(id: String, project: &str, title: &str, account: &str, worktree: ChatWorktree) -> Result<ChatSummary, String> {
    create_managed_chat(id, project, title, account, worktree, None)
}

pub(crate) fn create_managed_chat(id: String, project: &str, title: &str, account: &str, worktree: ChatWorktree,
    harness_run: Option<String>) -> Result<ChatSummary, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    if data.row(&id).is_some() { return Err("That chat already exists.".into()); }
    let mut chat = prepare_chat(data, None, None, project, title, account)?;
    chat.id = id;
    chat.harness_run = harness_run;
    chat.rename(title)?;
    chat.worktree = Some(worktree);
    let summary = chat.summary_data();
    save_chat(path, data, chat)?;
    Ok(summary)
}

pub(crate) fn is_worktree_workspace(root: &Path) -> bool {
    let g = DATA.lock().unwrap();
    let Some((path, data)) = g.as_ref() else { return false };
    let Some(data_dir) = path.parent() else { return false };
    data.rows.iter().any(|chat| {
        chat.worktree.as_ref().is_some_and(|worktree| {
            Path::new(&worktree.path) == root
                && checked_worktree_path(data_dir, chat, worktree).is_some()
        })
    })
}

fn checked_worktree_path(data_dir: &Path, chat: &Row, worktree: &ChatWorktree) -> Option<()> {
    let root = Path::new(&worktree.path);
    #[cfg(harness)]
    if let Some(run) = &chat.harness_run {
        let data_dir = data_dir.canonicalize().ok()?;
        let relative = crate::harness::checkout_relative(&chat.project, run, &chat.id)?;
        let checkout = crate::tools::resolve_at(&data_dir, &relative, false).ok()?;
        return (checkout == root && Path::new(&worktree.root) == checkout && checkout.is_dir()).then_some(());
    }
    let checkout = if worktree.is_copy() { crate::git::copies::root(data_dir, &chat.project, worktree) }
        else { crate::git::managed_worktree_root(data_dir, &chat.project, &chat.id, worktree) }.ok()?;
    if !crate::tools::entry_metadata(&checkout.join(".git")).is_ok_and(|m| m.is_file()) { return None; }
    let rel = root.strip_prefix(&checkout).ok()?;
    let resolved = crate::tools::resolve_at(&checkout, rel, false).ok()?;
    (resolved == root && resolved.is_dir()).then_some(())
}

pub(crate) fn with_recall_folder<T>(id: &str, f: impl FnOnce(&Path) -> T) -> Option<T> {
    let state = DATA.lock().unwrap();
    let (path, data) = state.as_ref()?;
    data.row(id).is_some().then(|| f(path.parent().expect("chat store parent")))
}

pub fn context_share(id: &str) -> Option<(u64, bool)> { read_chat(id, Chat::context_share) }

/// Look at all chats, without their messages (`Row`), and at what pauses the queue.
pub fn inspect_chats<T>(f: impl FnOnce(&[Row], Option<&str>) -> T) -> T {
    with(|d| f(&d.rows, d.queue_pause.as_deref()))
}

pub fn queued_files() -> Vec<crate::attach::QueuedFile> {
    inspect_chats(|chats, _| chats.iter().flat_map(|c| c.input.queued_files().cloned()).collect())
}

pub fn pause_queue(reason: &str) -> Result<(), String> {
    let mut g = DATA.lock().unwrap();
    let Some((path, data)) = g.as_mut() else { return Ok(()); };
    if !data.has_queue() { return Ok(()); }
    // Keep it paused in memory even when the disk is unavailable. A start pauses a queue by itself, so
    // the files of the chats do not say it.
    data.queue_pause = Some(reason.into());
    if data.files.is_some() { Ok(()) } else { data.save(path, &[]) }
}

/// The app ended by itself, so what waited in these chats goes on. Every other chat that waits keeps its own pause.
pub(crate) fn lift_restart_pause(chats: &[&str]) {
    if let Some((_, data)) = DATA.lock().unwrap().as_mut() { data.queue_pause.take_if(|why| why == crate::chat::interaction::RESTARTED); }
    for id in chats {
        let lifted = update_chat_memory(id, |c| { if c.input.paused() == Some(crate::chat::interaction::RESTARTED) { c.input.resume(); } Ok(()) });
        if let Err(e) = lifted { crate::log::add(format!("queue: a chat stays paused after the start ({e})")); }
    }
}

pub fn resume_queue(chat: Option<&str>) -> Result<(), String> {
    let targets: Vec<String> = match chat {
        Some(id) => vec![id.to_owned()],
        // One with a message that may have arrived waits until the user settles that.
        None => inspect_chats(|chats, _| chats.iter().filter(|c| c.input.paused().is_some() && c.unresolved.is_none()).map(|c| c.id.clone()).collect()),
    };
    let mut g = ready(&targets.iter().map(String::as_str).collect::<Vec<_>>())?;
    let (path, data) = g.as_mut().expect("store not loaded");
    if chat.is_some_and(|id| data.row(id).is_none()) { return Err(NO_CHAT.into()); }
    if chat.is_some_and(|id| data.uncertain(id)) {
        return Err("Settle the uncertain delivery before resuming the queue.".into());
    }
    let pause = if chat.is_none() { data.queue_pause.take() } else { None };
    let mut previous = vec![];
    for id in &targets {
        let Some(mut chat) = data.chat(id).cloned() else { continue };
        if chat.input.paused().is_none() { continue; }
        chat.input.resume();
        previous.push((id.clone(), data.put(chat)));
    }
    if pause.is_none() && previous.is_empty() { return Ok(()); }
    let changed: Vec<&str> = previous.iter().map(|(id, _)| id.as_str()).collect();
    if let Err(e) = data.save(path, &changed) {
        if pause.is_some() { data.queue_pause = pause; }
        for (id, old) in previous { data.put_old(&id, old); }
        return Err(e.to_string());
    }
    Ok(())
}

pub fn has_uncertain_delivery(chat: &str) -> bool {
    DATA.lock().unwrap().as_ref().is_some_and(|(_, d)| d.uncertain(chat))
}

/// Save the user's message and its reply together before sending. After a failed save nothing has changed.
/// `_active`: chats with a running turn (from when a full history gave up its oldest chat; nothing needs it
/// now). `parent`: the chat that started a new subagent chat.
#[cfg(test)]
pub fn start_turn(chat: Option<&str>, active: &[String], parent: Option<&str>, project: &str, title: &str, messages: [Message; 2], queued: Option<&str>) -> Result<String, String> {
    start_turn_for_account(chat, active, parent, project, title, messages, (queued, crate::accounts::DEFAULT, None))
}

pub fn start_turn_for_account(chat: Option<&str>, _active: &[String], parent: Option<&str>, project: &str, title: &str, mut messages: [Message; 2], (queued, account, choice): (Option<&str>, &str, Option<&Value>)) -> Result<String, String> {
    let mut g = ready(chat.as_slice())?;
    let (path, data) = g.as_mut().expect("store not loaded");
    if queued.is_some() && chat.is_some_and(|id| data.uncertain(id)) {
        return Err("Settle the uncertain delivery before resuming the queue.".into());
    }
    let mut next = prepare_chat(data, chat, parent, project, title, account)?;
    let user_message = next.input.takes_shell_output(queued);
    if let Some(id) = queued { next.input.claim(id)?; }
    if next.url.is_some() && next.account_id != account && messages[0].handoff.is_none() {
        return Err("That Gemini conversation belongs to a different Google account.".into());
    }
    next.account_id = account.into();
    if let Some(receipt) = &messages[1].receipt { next.start_mode(receipt.mode, false); }
    if user_message && parent.is_none() && messages[1].receipt.as_ref().is_none_or(|receipt| receipt.resend_of.is_none()) {
        next.file_bangs();
    }
    if messages[0].handoff.is_some() {
        next.compact_snapshot = None;
        next.snapshot_attempted = None;
        next.starts_over();
        if next.detached.take().is_some() {
            next.compact_notes = None;
            next.fork_preamble = None;
            next.fork_reason = None;
            next.fork_from_url = None;
            next.fork_tokens = 0;
        } else if let Some(url) = next.url.take() {
            next.previous_urls.push(url);
            next.compact_notes = None;
            next.fork_preamble = None;
            next.fork_reason = None;
            next.fork_from_url = None;
            next.fork_tokens = 0;
        } else if next.fork_reason == Some(crate::chat::handoff::Reason::Rewind) {
            next.fork_preamble = None;
            next.fork_reason = None;
            next.fork_from_url = None;
            next.fork_tokens = 0;
        } else if let Some(previous) = next.messages.iter_mut().rev().find(|m| m.handoff.is_some()) {
            // No fresh conversation URL was observed. Move the divider to the new attempt.
            previous.handoff = None;
        } else {
            next.compact_notes = None;
            next.fork_preamble = None;
            next.fork_reason = None;
            next.fork_from_url = None;
            next.fork_tokens = 0;
        }
        next.tokens_trimmed = 0;
        next.tokens_trimmed_estimated = false;
    }
    // What goes on by itself later uses it, also when this reply is stopped.
    next.turn_choice = choice.cloned();
    next.updated = changed(next.updated);
    for msg in &mut messages { msg.time.get_or_insert(next.updated); }
    next.messages.extend(messages);
    trim_messages(path, &mut next)?;
    save_chat(path, data, next)
}

fn trim_messages(path: &Path, next: &mut Chat) -> Result<(), String> {
    let mut over = next.messages.len().saturating_sub(MAX_MESSAGES);
    let mut bytes = 0;
    for (i, message) in next.messages.iter().enumerate().rev() {
        bytes += serde_json::to_vec(message).map_err(|e| e.to_string())?.len();
        if bytes > 2 * 1024 * 1024 - 16384 && next.messages.len() - i > 20 {
            over = over.max(i + 1);
            break;
        }
    }
    if over > 0 && next.messages.get(over).is_some_and(|m| m.role == "gemini")
        && next.messages[over - 1].role == "user"
    {
        over += 1;
    }
    if let Some(reply) = crate::chat::receipt::unresolved(next) {
        let at = next.messages.iter().position(|m| m.id == reply).unwrap_or(0);
        if over > at.saturating_sub(1) {
            return Err("The original uncertain turn would leave history. Mark it as delivered before starting another resend.".into());
        }
    }
    let began = next.segment_start();
    let root = path.parent().ok_or("Missing chat store folder.")?;
    for (i, msg) in next.messages[..over].iter().enumerate() {
        crate::chat::recall::archive(root, &next.id, next.recall_archived + i as u64, msg)?;
    }
    next.recall_archived += over as u64;
    for (i, m) in next.messages.drain(..over).enumerate() {
        if next.parent.is_none() && m.role == "user" && next.goal.is_none() { next.goal = Some(m.text); }
        if i >= began {
            next.tokens_trimmed = next.tokens_trimmed.saturating_add(m.tokens.unwrap_or(0));
            next.tokens_trimmed_estimated |= m.tokens_estimated;
        }
    }
    Ok(())
}

pub fn enqueue_message(chat: Option<&str>, _active: &[String], project: &Project, title: &str, account: &str,
                       enqueue: impl FnOnce(&mut Chat) -> Result<(), String>) -> Result<String, String> {
    let mut g = ready(chat.as_slice())?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let mut next = prepare_chat(data, chat, None, &project.id, title, account)?;
    enqueue(&mut next)?;
    save_chat(path, data, next)
}

/// A copy of the chat to change, or a new one. Neither is in the store until [`save_chat`].
fn prepare_chat(data: &Data, chat: Option<&str>, parent: Option<&str>, project: &str, title: &str, account: &str) -> Result<Chat, String> {
    if !data.projects.iter().any(|p| p.id == project) { return Err("That project no longer exists.".into()); }
    if parent.is_some_and(|id| !data.row(id).is_some_and(|c| c.project == project && c.parent.is_none())) {
        return Err("The subagent's parent chat no longer exists in this project.".into());
    }
    let mut fresh = None;
    if let Some(id) = chat {
        match data.chat(id).filter(|c| c.project == project) {
            Some(chat) => return Ok(chat.clone()),
            None if parent.is_none() && data.row(id).is_none() && reserved(id) => {
                fresh = Some(id.to_string());
            }
            None => return Err(NO_CHAT.into()),
        }
    }
    let fresh = fresh.unwrap_or_else(|| loop {
        // Names of files differ by more than upper and lower case.
        let id = new_id();
        if !data.rows.iter().any(|r| r.id.eq_ignore_ascii_case(&id)) && !crate::chat::bin::holds(&id) { break id; }
    });
    Ok(Chat {
        app: None, id: fresh, project: project.into(), title: title.into(), title_source: TitleSource::Prompt,
        pinned: false, archived: false, project_context_pending: false, prompt_version: 0, main_told: None, context_told: None, style: if parent.is_none() { crate::api::settings().answer_style } else { None }, parent: parent.map(str::to_string), harness_run: None, worktree: None,
        url: None, stopped_url: None, hollow_token: None, hollow_reply_id: None, hollow_turn_index: 0, turn_choice: None, permission: None, updated: now(), last_seen_at: None, reply_finished_at: None, messages: vec![], pending_bangs: vec![], agent_context: vec![], input: Default::default(), background: vec![], previous_urls: vec![], notebook: None,
        account_id: account.into(), compact_notes: None, fork_preamble: None, fork_reason: None, fork_from_url: None, fork_tokens: 0, compact_snapshot: None, snapshot_attempted: None, last_page: None, recall_archived: 0,
        goal: None, tokens_trimmed: 0, tokens_trimmed_estimated: false, aim: None, interrupted: None, kept_paused: None, detached: None,
    })
}

/// Set up a store that ordinary calls would take long to make.
#[cfg(test)]
pub(crate) fn edit_for_test(f: impl FnOnce(&mut Vec<Project>, &mut Vec<Chat>)) {
    let ids: Vec<String> = inspect_chats(|chats, _| chats.iter().map(|c| c.id.clone()).collect());
    let mut chats: Vec<Chat> = ids.iter().filter_map(|id| chat(id)).collect();
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().unwrap();
    f(&mut data.projects, &mut chats);
    data.save_projects(path).unwrap();
    for id in ids {
        if chats.iter().any(|c| c.id == id) { continue; }
        data.take(&id);
        if data.files.is_some() { files::erase(&files::folder(path.parent().unwrap()), &id).unwrap(); }
    }
    for chat in chats { let id = chat.id.clone(); data.put(chat); if data.files.is_some() { data.save(path, &[&id]).unwrap(); } }
    data.save(path, &[]).unwrap();
}

/// Tests: what is saved now, in the form of chats.json, whichever way it is kept.
#[cfg(test)]
pub(crate) fn saved_for_test(path: &Path) -> Value {
    let history = files::folder(path.parent().unwrap());
    let read = |path: &Path| serde_json::from_slice::<Value>(&std::fs::read(path).unwrap()).unwrap();
    if !history.is_dir() { return read(path); }
    let chats: Vec<Value> = inspect_chats(|chats, _| chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>()).iter()
        .map(|id| {
            let path = files::file(&history, id);
            let value = read(&path)["chat"].take();
            if !path.with_extension("running.jsonl").exists() { return value; }
            let mut chat: Chat = serde_json::from_value(value).unwrap();
            files::replay(&path, &mut chat).unwrap();
            serde_json::to_value(chat).unwrap()
        }).collect();
    serde_json::json!({ "projects": read(&history.join("projects.json"))["projects"], "chats": chats })
}

/// Tests: make this chats.json what is saved, so the next `load` starts from it.
#[cfg(test)]
pub(crate) fn save_for_test(path: &Path, saved: &Value) {
    let history = files::folder(path.parent().unwrap());
    if history.is_dir() { std::fs::remove_dir_all(history).unwrap(); }
    std::fs::write(path, saved.to_string()).unwrap();
}

/// Tests: until it is called with `false`, no save of the store works, as on a full disk.
#[cfg(test)]
pub(crate) fn refuse_saves_for_test(path: &Path, refuse: bool) {
    *REFUSED.lock().unwrap() = refuse.then(|| path.parent().unwrap().to_path_buf());
}

/// The data folder in which no chat, project or chats.json can be written or removed now.
#[cfg(test)]
static REFUSED: Mutex<Option<PathBuf>> = Mutex::new(None);

#[cfg(test)]
fn refused(path: &Path) -> bool {
    REFUSED.lock().unwrap().as_ref().and_then(|root| path.strip_prefix(root).ok()).is_some_and(|p| p.starts_with(HISTORY) || p == Path::new("chats.json"))
}
#[cfg(not(test))]
fn refused(_: &Path) -> bool { false }

/// Tests: what is on the disk at this moment, in another folder: what a crash now would leave.
#[cfg(test)]
pub(crate) fn copy_for_test(path: &Path, to: &Path) -> PathBuf {
    fn copy(from: &Path, to: &Path) {
        if from.is_dir() {
            std::fs::create_dir_all(to).unwrap();
            for entry in std::fs::read_dir(from).unwrap().flatten() { copy(&entry.path(), &to.join(entry.file_name())); }
        } else if from.is_file() {
            // One that was renamed or removed since the folder was read is not there any more.
            if let Err(e) = std::fs::copy(from, to) { assert!(!from.exists(), "{e}"); }
        }
    }
    std::fs::create_dir_all(to).unwrap();
    let to = to.join("chats.json");
    copy(path, &to);
    copy(&files::folder(path.parent().unwrap()), &files::folder(to.parent().unwrap()));
    copy(&path.with_file_name("bin"), &to.with_file_name("bin"));
    to
}

/// Tests: what the user was told on this thread since the last call.
#[cfg(test)]
pub(crate) fn notices_for_test() -> Vec<String> { NOTICES.with_borrow_mut(std::mem::take) }

pub(crate) fn save_bang(
    chat: Option<&str>, project: &str, title: &str, account: &str, entry: BangEntry,
) -> Result<ChatSummary, String> {
    let mut guard = ready(chat.as_slice())?;
    let (path, data) = guard.as_mut().ok_or("Chats have not loaded.")?;
    let mut next = prepare_chat(data, chat, None, project, title, account)?;
    if next.parent.is_some() { return Err("Open a regular chat to run a local command.".into()); }
    if chat.is_none() { next.rename(title)?; }
    next.updated = entry.time;
    if !entry.later { next.messages.push(entry.message()); }
    next.pending_bangs.push(entry);
    // The oldest give way. One without its message stays until it has one, and is left out.
    let mut excess = next.pending_bangs.iter().filter(|b| b.included).count().saturating_sub(MAX_PENDING_BANGS);
    next.pending_bangs.retain_mut(|b| {
        if excess == 0 || !b.included { return true; }
        excess -= 1;
        b.included = false;
        b.later
    });
    trim_messages(path, &mut next)?;
    let summary = next.summary_data();
    save_chat(path, data, next)?;
    Ok(summary)
}

pub(crate) fn toggle_bang(chat: &str, id: &str, included: bool) -> Result<Vec<BangEntry>, String> {
    update_chat_atomic(chat, |chat| {
        let entry = chat.pending_bangs.iter_mut().find(|entry| entry.id == id)
            .ok_or("That local command is no longer pending.")?;
        entry.included = included;
        Ok(chat.pending_bangs.clone())
    })
}

/// Save `next`, a new chat or a new state of one. When the save fails, nothing has changed.
fn save_chat(path: &std::path::Path, data: &mut Data, next: Chat) -> Result<String, String> {
    let id = next.id.clone();
    let before = data.row(&id).map(|r| r.project.clone());
    // A new chat without a project gets its folder before anything can work in it.
    if before.is_none() && next.project == PLAIN && next.parent.is_none() {
        let dir = plain_folder(path.parent().ok_or(NO_FOLDER)?, &id);
        crate::files::check_folder_links(dir.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("The chat's folder could not be made: {e}"))?;
    }
    // A move and its children must survive a restart together: this chat's file decides for them.
    let moved = before.as_ref().filter(|project| **project != next.project).map(|from| (from.clone(), next.project.clone()));
    if let Some((_, to)) = &moved { data.move_children(&id, to); }
    let old = data.put(next);
    let pause = if data.has_queue() { None } else { data.queue_pause.take() };
    if let Err(e) = data.save(path, &[&id]) {
        if pause.is_some() { data.queue_pause = pause; }
        data.put_old(&id, old);
        if let Some((from, _)) = &moved { data.move_children(&id, from); }
        return Err(e);
    }
    Ok(id)
}

/// Add chats that come from outside the history: back from the bin, or out of an export, and the projects
/// they need. All or none.
pub(crate) fn add_chats(projects: impl IntoIterator<Item = Project>, mut chats: Vec<Chat>) -> Result<(), String> {
    // A chat's file comes after those of its subagents' chats: with it, all of them are here (chat/bin.rs).
    chats.sort_by_key(|c| c.parent.is_none());
    let ids: Vec<String> = chats.iter().map(|c| c.id.clone()).collect();
    let taken = |data: &Data| data.rows.iter().any(|r| ids.contains(&r.id));
    let (history, projects, added) = {
        let mut g = DATA.lock().unwrap();
        let (path, data) = g.as_mut().ok_or("Chats have not loaded.")?;
        let root = path.parent().ok_or(NO_FOLDER)?.to_path_buf();
        if taken(data) { return Err("That chat is already here.".into()); }
        chats.iter().filter(|c| c.project == PLAIN && c.parent.is_none()).try_for_each(|c| std::fs::create_dir_all(plain_folder(&root, &c.id)))
            .map_err(|e| format!("The chat's folder could not be made: {e}"))?;
        let had = data.projects.len();
        data.projects.extend(projects);
        let added: Vec<String> = data.projects[had..].iter().map(|p| p.id.clone()).collect();
        let whole = data.files.is_none();
        if whole { for chat in chats.drain(..) { data.put(chat); } }
        let result = if whole { data.save(path, &[]) } else if added.is_empty() { Ok(()) } else { data.save_projects(path) };
        if let Err(e) = result {
            for id in &ids { data.take(id); }
            data.projects.truncate(had);
            return Err(e);
        }
        if whole { return Ok(()); }
        (files::folder(&root), data.projects.clone(), added)
    };
    // Without the store's lock: the files of a thousand chats take seconds, and all else would wait for them.
    let mut rows = Vec::with_capacity(chats.len());
    let written = chats.into_iter().try_for_each(|chat| {
        rows.push(Row { stamp: Some(files::save_new(&history, &chat, &projects)?), here: true, ..Row::of(&chat) });
        Ok(())
    });
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().ok_or("Chats have not loaded.")?;
    let result = written.and_then(|()| {
        if taken(data) { return Err("That chat is already here.".into()); }
        if rows.iter().any(|r| !data.projects.iter().any(|p| p.id == r.project)) { return Err("The chats' project was removed meanwhile.".into()); }
        Ok(())
    });
    if result.is_ok() {
        data.rows.append(&mut rows);
        if let Some(files) = &mut data.files { files.listed = true; }
        data.index_later();
        return Ok(());
    }
    for id in ids.iter().rev().filter(|id| data.row(id).is_none()) { let _ = files::erase(&history, id); }
    let had = data.projects.len();
    let used: Vec<String> = data.rows.iter().map(|r| r.project.clone()).collect();
    data.projects.retain(|p| !added.contains(&p.id) || used.contains(&p.id));
    if data.projects.len() < had { let _ = data.save_projects(path); }
    result
}

/// Create a fresh top-level chat in the source chat's project pre-loaded with a reviewed handoff preamble.
pub fn fork_chat(
    source_id: &str,
    _active: &[String],
    title: String,
    preamble: String,
    from_url: Option<String>,
    from_tokens: u64,
) -> Result<ChatSummary, String> {
    let mut g = ready(&[source_id])?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let source = data.row(source_id).ok_or(NO_CHAT)?;
    if source.parent.is_some() {
        return Err("Only top-level chats can be forked.".into());
    }
    let project = source.project.clone();
    let account = source.account_id.clone();
    let permission = source.permission;
    let style = data.chat(source_id).and_then(|c| c.style.clone());
    let mut next = prepare_chat(data, None, None, &project, &title, &account)?;
    next.rename(&title)?;
    (next.permission, next.style) = (permission, style);
    next.fork_preamble = Some(preamble);
    next.fork_from_url = from_url;
    next.fork_tokens = from_tokens;
    let summary = next.summary_data();
    if project == PLAIN {
        let dir = path.parent().ok_or("The app data folder is unavailable.")?;
        if !valid_chat_id(source_id) { return Err("Invalid chat folder.".into()); }
        crate::files::check_folder_links(&dir.join(PLAIN_DIR)).map_err(|e| e.to_string())?;
        let to = plain_folder(dir, &summary.id);
        std::fs::create_dir(&to).map_err(|e| e.to_string())?;
        if let Err(e) = copy_plain_files(&plain_folder(dir, source_id), &to)
            .and_then(|_| save_chat(path, data, next)) {
            remove_plain_folder(dir, &summary.id);
            return Err(e);
        }
    } else {
        save_chat(path, data, next)?;
    }
    Ok(summary)
}

/// Change the queued input of several chats in one go (a queue move across chats). `f` may change
/// only `input` of chats that have a queue; when it fails or the save fails, every chat's input is as it was.
pub fn update_inputs_atomic<T>(f: impl FnOnce(&mut [Row]) -> Result<T, String>) -> Result<T, String> {
    let queued: Vec<String> = inspect_chats(|chats, _| chats.iter().filter(|c| c.input.has_queue()).map(|c| c.id.clone()).collect());
    let mut g = ready(&queued.iter().map(String::as_str).collect::<Vec<_>>())?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let mut rows = data.rows.clone();
    let result = f(&mut rows)?;
    let same = |a: &Row, b: &Row| a.input.places() == b.input.places();
    let changed: Vec<Chat> = rows.into_iter().filter_map(|row| {
        let chat = data.chat(&row.id).filter(|_| data.row(&row.id).is_some_and(|old| old.input.has_queue() && !same(old, &row)))?;
        Some(Chat { input: row.input, ..chat.clone() })
    }).collect();
    let previous: Vec<_> = changed.into_iter().map(|chat| (chat.id.clone(), data.put(chat))).collect();
    if let Err(e) = data.save(path, &previous.iter().map(|(id, _)| id.as_str()).collect::<Vec<_>>()) {
        for (id, old) in previous { data.put_old(&id, old); }
        return Err(e);
    }
    Ok(result)
}

/// Commit UI input and any associated reply change together before notifying the waiter or UI.
pub fn update_chat_atomic<T>(id: &str, f: impl FnOnce(&mut Chat) -> Result<T, String>) -> Result<T, String> {
    let mut g = ready(&[id])?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let mut next = data.chat(id).ok_or(NO_CHAT)?.clone();
    let result = f(&mut next)?;
    save_chat(path, data, next)?;
    Ok(result)
}

/// Like `update_chat_atomic`, for a change that cannot be made again (a finished reply): when the
/// file cannot be written, the change stays in memory and the next save writes it. The second value
/// is the write's own result.
pub fn update_chat_kept<T>(id: &str, f: impl FnOnce(&mut Chat) -> Result<T, String>) -> Result<(T, Result<(), String>), String> {
    let mut g = ready(&[id])?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let mut next = data.chat(id).ok_or(NO_CHAT)?.clone();
    let result = f(&mut next)?;
    data.put(next);
    if !data.has_queue() { data.queue_pause = None; }
    Ok((result, data.save(path, &[id])))
}

pub fn hold_queue(id: &str) {
    let Ok(mut g) = ready(&[id]) else { return };
    let Some((_, data)) = g.as_mut() else { return };
    let Some(mut chat) = data.held.remove(id).map(|s| s.chat) else { return };
    chat.input.finish(Some("Your chats could not be saved. Press Continue to send what waits."));
    data.put(chat);
}

/// Mutate strictly in-memory fields on a chat (such as `input.wake`, which is never serialized)
/// without serializing the chat, marking it dirty, or touching disk.
pub fn update_chat_memory<R>(id: &str, f: impl FnOnce(&mut Chat) -> Result<R, String>) -> Result<R, String> {
    let mut g = ready(&[id])?;
    let (_, data) = g.as_mut().expect("store not loaded");
    let slot = data.held.get_mut(id).ok_or(NO_CHAT)?;
    let res = f(&mut slot.chat);
    let updated = Row::of(&slot.chat);
    slot.used = Instant::now();
    if let Some(row) = data.rows.iter_mut().find(|r| r.id == id) {
        *row = Row { stamp: row.stamp, here: row.here, unread_file: row.unread_file.clone(), ..updated };
    }
    res
}

/// A chat's time after a change: later than the one before, also within one millisecond, since what reads the chat
/// again (search) knows a change by it.
fn changed(before: u64) -> u64 { now().max(before + 1) }

/// Change a chat. When the file cannot be written, the change stays in memory and the next save writes it.
pub fn update_chat(id: &str, f: impl FnOnce(&mut Chat) -> Result<(), String>) -> Result<(), String> {
    let mut g = ready(&[id])?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let mut chat = data.held.remove(id).ok_or(NO_CHAT)?.chat;
    let updated = f(&mut chat);
    if updated.is_ok() { chat.updated = changed(chat.updated); }
    data.put(chat);
    updated.and_then(|()| data.save(path, &[id]))
}

pub fn mark_seen(id: &str) -> Result<Option<Value>, String> {
    // Seeing a read chat changes nothing that matters (a later reply is newer still): no write,
    // since this runs on every chat switch and window focus.
    if listed(id, |_| ()).is_none() { return Err(NO_CHAT.into()); }
    if !is_unread(id) { return Ok(None); }
    update_chat_atomic(id, |chat| {
        let was_unread = chat.unread();
        chat.mark_seen(now());
        Ok(was_unread.then(|| chat.summary()))
    })
}

impl Chat {
    pub(crate) fn has_conversation(&self) -> bool {
        self.messages.iter().any(|message| matches!(message.role.as_str(), "user" | "gemini"))
    }

    pub fn unread(&self) -> bool { self.harness_run.is_none() && self.reply_finished_at > self.last_seen_at }

    fn mark_seen(&mut self, at: u64) {
        self.last_seen_at = Some(at.max(self.last_seen_at.unwrap_or(0)).max(self.reply_finished_at.unwrap_or(0)));
    }

    pub fn finish_reply(&mut self, at: u64, seen: bool) -> bool {
        let was_unread = self.unread();
        // Preserve ordering even when two events share a clock tick or the clock moved back.
        self.reply_finished_at = Some(at.max(self.last_seen_at.max(self.reply_finished_at).map_or(0, |t| t.saturating_add(1))));
        if seen { self.mark_seen(at); }
        self.unread() != was_unread
    }

    pub fn summary(&self) -> Value {
        serde_json::json!(self.summary_data())
    }

    fn summary_data(&self) -> ChatSummary { Row::of(self).summary_data() }

    /// The user's next message starts: what waited for it is done with, and what ran beside the last reply gets its
    /// place in the conversation.
    fn file_bangs(&mut self) {
        let bangs = std::mem::take(&mut self.pending_bangs);
        self.messages.extend(bangs.iter().filter(|b| b.later).map(BangEntry::message));
    }

    /// The last reply, when the app closed while Gemini was still on it: it reached Gemini (or, saved
    /// before receipts, has no answer) and has neither an end time nor an error. A reply still waiting
    /// on an uncertain delivery has its own card instead.
    fn cut_off_reply(&self) -> Option<&str> {
        use crate::chat::receipt::Delivery;
        let m = self.messages.last()
            .filter(|m| m.role == "gemini" && !m.id.is_empty() && m.done.is_none() && m.error.is_none())?;
        let sent = match &m.receipt {
            Some(r) => matches!(r.delivery, Delivery::Delivered | Delivery::MarkedDelivered | Delivery::Resent),
            None => m.partial || m.blocks.as_array().map_or(m.blocks.is_null(), Vec::is_empty),
        };
        sent.then_some(m.id.as_str())
    }

    /// At start-up: remember a cut-off reply, unless the user kept this one paused before.
    fn note_interrupted(&mut self) {
        let cut = self.cut_off_reply().map(str::to_owned);
        if self.kept_paused.is_some() && self.kept_paused != cut { self.kept_paused = None; }
        self.interrupted = self.cut_off_now().map(str::to_owned);
    }

    /// The cut-off reply that a start lists.
    fn cut_off_now(&self) -> Option<&str> {
        let listed = self.parent.is_none() && self.harness_run.is_none() && !self.archived;
        self.cut_off_reply().filter(|id| listed && self.kept_paused.as_deref() != Some(id))
    }

    /// Bring a chat that another session saved to the form this version keeps.
    fn upgrade(&mut self) {
        // Steps saved before their file text was left out (`slim_step`).
        if self.harness_run.is_none() { self.messages.iter_mut().flat_map(|m| &mut m.tools).for_each(drop_file_text); }
        crate::tokens::estimate_legacy(self);
        self.adopt_mode();
    }

    /// Settle what the end of the app left open. Changes nothing in a chat that is not [`Chat::left_open`].
    fn start_up(&mut self) {
        self.input.interrupt();
        crate::chat::receipt::restore_after_restart(self);
        self.note_interrupted();
    }

    /// Something was under way in it: a reply, a message without a known delivery, or a queue. A start reads
    /// such a chat, and no other.
    fn left_open(&self) -> bool {
        self.input.has_pending() || crate::chat::receipt::left_open(self) || self.cut_off_now().is_some()
    }

    /// The reply found cut off at start-up, while it is still the chat's last message.
    fn interrupted_reply(&self) -> Option<&str> {
        let id = self.interrupted.as_deref()?;
        self.messages.last().is_some_and(|m| m.id == id).then_some(id)
    }

    /// Keep Paused: leave the reply as it is and stop listing it, now and at the next start.
    /// Doing it twice, or after a new turn started, changes nothing.
    pub fn keep_paused(&mut self) -> Result<(), String> {
        if let Some(id) = self.interrupted_reply().map(str::to_owned) {
            self.kept_paused = Some(id);
            self.interrupted = None;
        }
        Ok(())
    }

    /// The app goes on with the cut-off reply by itself: no card asks about it.
    pub(crate) fn goes_on_again(&mut self) { self.interrupted = None; }

    /// The next message goes into a new conversation of Gemini's, which has nothing of the one before.
    pub(crate) fn starts_over(&mut self) {
        self.hollow_token = None;
        self.hollow_reply_id = None;
        self.hollow_turn_index = 0;
        self.agent_context.clear();
    }

    /// Go on without the Gemini conversations it had: the next message starts a new one with a summary.
    pub(crate) fn leave_gemini(&mut self, why: Detached) {
        self.url = None;
        self.previous_urls.clear();
        self.notebook = None;
        self.starts_over();
        self.turn_choice = None;
        self.compact_snapshot = None;
        self.snapshot_attempted = None;
        self.tokens_trimmed = 0;
        self.tokens_trimmed_estimated = false;
        self.detached = (self.parent.is_none() && self.has_conversation()).then_some(why);
        for message in &mut self.messages {
            if let Some(handoff) = &mut message.handoff { handoff.previous = None; }
            crate::chat::receipt::conversation_gone(message);
            message.tools.iter_mut().for_each(crate::research::conversation_gone);
        }
        // Whatever cut its last reply off is long past: no start lists it as interrupted.
        self.interrupted = None;
        self.kept_paused = self.cut_off_reply().map(str::to_owned);
    }

    /// What the chat says, for an export and for a chat out of one (portable.rs): no Gemini conversation, no
    /// account, no work under way. A field not named here stays out.
    pub(crate) fn only_words(self) -> Self {
        let empty: Self = serde_json::from_value(serde_json::json!({ "id": self.id, "project": self.project, "title": "", "url": null, "updated": 0, "messages": [] }))
            .expect("the oldest form of a chat");
        let title: String = self.title.chars().filter(|c| !c.is_control()).take(160).collect();
        Self {
            title: if title.trim().is_empty() { "Imported chat".into() } else { title }, title_source: self.title_source,
            pinned: self.pinned, archived: self.archived, parent: self.parent, compact_notes: self.compact_notes,
            fork_preamble: self.fork_preamble, fork_reason: self.fork_reason, goal: self.goal, updated: self.updated.min(now()), messages: self.messages,
            ..empty
        }
    }

    /// Work in another folder from now on: `project`'s own, not a worktree's.
    pub(crate) fn moved_to(&mut self, project: &str) {
        self.project = project.into();
        self.worktree = None;
        self.project_context_pending = true;
        self.agent_context.clear();
        self.input.folder_gone();
    }

    pub fn rename(&mut self, title: &str) -> Result<(), String> {
        let title = title.trim();
        if title.is_empty() || title.chars().count() > 160 || title.chars().any(char::is_control) {
            return Err("Enter a title of 1 to 160 characters on one line.".into());
        }
        self.title = title.into();
        self.title_source = TitleSource::User;
        Ok(())
    }

    pub fn wants_gemini_title(&self) -> bool {
        self.title_source.is_prompt() && self.messages.len() == 2
    }

    pub fn save_gemini_title(&mut self, title: &str) {
        // A title that is only the start of the prompt the app sent ("@Progravity (For ask_user, …",
        // seen 2026-12-15 on a turn that ended at a card) says nothing: the prompt's title stays.
        if title.contains(CARD_KEY_NOTE) { return; }
        // Gemini may name the chat after the card key the prompt gives it ("HR2mVKMUcDhm-1 Manual Step",
        // seen 2026-12-15): a key is one of this chat's message ids, a dash and a number.
        let is_key = |word: &str| self.messages.iter().any(|m| !m.id.is_empty() && word.strip_prefix(m.id.as_str())
            .and_then(|r| r.strip_prefix('-'))
            .is_some_and(|n| { let n = n.trim_end_matches([':', ',', '.']); !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) }));
        let title: String = title.split_whitespace().filter(|w| !is_key(w)).collect::<Vec<_>>().join(" ").chars().take(160).collect();
        if self.wants_gemini_title() && !title.is_empty() {
            self.title = title;
            self.title_source = TitleSource::Gemini;
        }
    }

    /// Where the messages of Gemini's current conversation begin.
    pub fn segment_start(&self) -> usize {
        self.messages.iter().rposition(|m| m.handoff.is_some()).unwrap_or(0)
    }

    pub fn context_share(&self) -> (u64, bool) {
        // The next message starts a new conversation, which holds nothing yet.
        if self.detached.is_some() { return (0, false); }
        self.messages[self.segment_start()..].iter().fold((self.tokens_trimmed, self.tokens_trimmed_estimated), |(n, estimated), m| {
            (n.saturating_add(m.tokens.unwrap_or(0)), estimated || m.tokens_estimated)
        })
    }

    pub fn reply(&mut self, id: &str) -> Result<&mut Message, String> {
        self.messages.iter_mut().find(|m| !id.is_empty() && m.role == "gemini" && m.id == id)
            .ok_or_else(|| "That reply is no longer in the chat history.".into())
    }
}

/// A saved file edit keeps where it wrote, not the text it wrote: the file has that, the step's diff
/// shows the change, and up to 2 MB per edit would be written again with every later save of any chat.
fn drop_file_text(step: &mut Value) {
    if !matches!(step["name"].as_str(), Some("edit_file" | "edit_many_files" | "write_file")) { return; }
    if let Some(args) = step.get_mut("args").filter(|args| args.is_object()) { *args = crate::tools::changes::without_text(args); }
}

/// Make a step ready to be saved in `chat`. A Harness² run's chat keeps all of it: its editors read
/// the calls as evidence.
pub(crate) fn slim_step(chat: &str, step: &mut Value) {
    if chat_harness(chat).is_none() { drop_file_text(step); }
}

/// `add_step` without text.
#[cfg(test)]
pub fn add_tool(chat: &str, msg: &str, ev: Value, tokens: u64) -> Result<(), String> {
    add_step(chat, msg, ev, tokens, None)
}

#[derive(Clone, Serialize, Deserialize)]
struct Step {
    reply: String,
    index: usize,
    updated: u64,
    event: Value,
    tokens: u64,
    text: Option<(Value, Option<Value>)>,
}

impl Step {
    fn apply(self, m: &mut Message) {
        if let Some(work) = m.segments.as_mut().and_then(|s| s["work"].as_array_mut()) {
            work.push(serde_json::json!({ "tool": m.tools.len() }));
        }
        m.tools.push(self.event);
        m.add_tokens(self.tokens);
        if let Some(text) = self.text { m.keep_text(text); }
    }
}

// Queue in trace order while the reply is locked. Only this chat waits for its disk flush.
#[derive(Default)]
struct StepLog {
    pending: Mutex<Vec<Step>>,
    writer: Mutex<()>,
}

pub(crate) struct Flush { chat: String, path: PathBuf, log: std::sync::Arc<StepLog> }

impl Flush {
    fn write(&self) -> io::Result<()> {
        let _writer = self.log.writer.lock().unwrap();
        let mut pending = std::mem::take(&mut *self.log.pending.lock().unwrap());
        if pending.is_empty() { return Ok(()); }
        self.append(&pending).inspect_err(|_| {
            let mut queue = self.log.pending.lock().unwrap();
            pending.append(&mut queue);
            *queue = pending;
        })
    }

    fn append(&self, pending: &[Step]) -> io::Result<()> {
        use std::io::Write;
        let path = self.path.parent().unwrap().canonicalize()?.join(self.path.file_name().unwrap());
        let path = &path;
        let mut file = while_held(|| {
            match std::fs::File::create_new(path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists =>
                    crate::tools::open_verified(path, std::fs::File::options().read(true).append(true)),
                result => result,
            }
        })?;
        let before = file.metadata()?.len();
        let mut bytes = Vec::new();
        for step in pending {
            serde_json::to_writer(&mut bytes, step)?;
            bytes.push(b'\n');
        }
        file.write_all(&bytes).and_then(|()| file.sync_all()).inspect_err(|_| { let _ = file.set_len(before); })
    }

    pub(crate) fn finish(self) -> Result<(), String> {
        self.write().map_err(|e| {
            if let Some((_, data)) = DATA.lock().unwrap().as_mut() {
                if let Some(slot) = data.held.get_mut(&self.chat) { slot.unsaved = true; }
            }
            let error = save_error("The running reply", e);
            report_error(&error);
            error
        })
    }
}

pub(crate) fn prepare_step(chat: &str, msg: &str, ev: Value, tokens: u64, text: Option<(Value, Option<Value>)>) -> Result<Option<Flush>, String> {
    let mut g = ready(&[chat])?;
    let (path, data) = g.as_mut().ok_or(NO_CHAT)?;
    let slot = data.held.get_mut(chat).ok_or(NO_CHAT)?;
    let updated = changed(slot.chat.updated);
    let m = slot.chat.reply(msg)?;
    let step = Step { reply: msg.into(), index: m.tools.len(), updated, event: ev, tokens, text };
    if m.done.is_some() || slot.unsaved || data.files.is_none() || step.event["name"] == "deep_research" {
        step.apply(m);
        slot.chat.updated = updated;
        let chat_data = data.held.remove(chat).unwrap().chat;
        data.put(chat_data);
        data.save(path, &[chat])?;
        return Ok(None);
    }
    let log = data.files.as_mut().unwrap().logs.entry(chat.into()).or_default().clone();
    log.pending.lock().unwrap().push(step.clone());
    step.apply(m);
    slot.chat.updated = updated;
    slot.used = Instant::now();
    let row = data.rows.iter_mut().find(|r| r.id == chat).ok_or(NO_CHAT)?;
    row.updated = updated;
    row.busy = true;
    row.open = true;
    let file = files::file(&files::folder(path.parent().ok_or(NO_FOLDER)?), chat);
    Ok(Some(Flush { chat: chat.into(), path: file.with_extension("running.jsonl"), log }))
}

pub fn add_step(chat: &str, msg: &str, ev: Value, tokens: u64, text: Option<(Value, Option<Value>)>) -> Result<(), String> {
    if let Some(flush) = prepare_step(chat, msg, ev, tokens, text)? { flush.finish()?; }
    Ok(())
}

/// Change the saved tool event of reply `msg` that `find` picks, and return it as saved. The chat's
/// place in the list stays: this is a step finishing late (deep_research), not a new message.
pub fn update_tool(chat: &str, msg: &str, find: impl Fn(&Value) -> bool, change: impl FnOnce(&mut Value)) -> Result<Value, String> {
    update_chat_atomic(chat, |c| {
        let ev = c.reply(msg)?.tools.iter_mut().find(|t| find(t)).ok_or("That step is no longer in the reply.")?;
        change(ev);
        Ok(ev.clone())
    })
}

/// The saved deep_research steps in one of `states` (research.rs): chat, reply and event.
pub fn research_steps(states: &[&str]) -> Vec<(String, String, Value)> {
    let chats: Vec<String> = inspect_chats(|chats, _| chats.iter()
        .filter(|c| c.research.iter().any(|r| states.contains(&r.state.as_str()))).map(|c| c.id.clone()).collect());
    chats.iter().flat_map(|id| chat_research(id, states).into_iter().map(|(reply, step)| (id.clone(), reply, step))).collect()
}

/// [`research_steps`] of one chat: reply and event.
pub fn chat_research(id: &str, states: &[&str]) -> Vec<(String, Value)> {
    read_chat(id, |c| c.messages.iter().filter(|m| m.role == "gemini").flat_map(|m| m.tools.iter()
        .filter(|t| t["name"] == "deep_research" && t["research"]["state"].as_str().is_some_and(|s| states.contains(&s)))
        .map(|t| (m.id.clone(), t.clone()))).collect()).unwrap_or_default()
}

/// Add to a reply's share of the conversation.
pub fn add_tokens(chat: &str, msg: &str, tokens: u64) -> Result<u64, String> {
    let mut previous = 0;
    update_chat(chat, |c| {
        let m = c.reply(msg)?;
        previous = m.tokens.unwrap_or(0);
        m.add_tokens(tokens);
        Ok(())
    })?;
    Ok(previous)
}

#[cfg(test)]
pub fn remove_tokens(chat: &str, msg: &str, tokens: u64) -> Result<(), String> {
    update_chat(chat, |c| {
        c.reply(msg)?.remove_tokens(tokens);
        Ok(())
    })
}

#[cfg(test)]
pub fn record_context_url(chat: &str, msg: &str, url: &str, replaced: Option<(&str, u64)>) -> Result<(), String> {
    update_chat(chat, |c| {
        if let Some((_, tokens)) = replaced.filter(|(old, _)| *old != url && c.url.as_deref() == Some(old)) {
            c.reply(msg)?.remove_tokens(tokens);
        }
        c.url = Some(url.to_string());
        Ok(())
    })
}

/// A step of a reply that offered a note for memory instead of saving one.
pub(crate) fn offers_note(step: &Value) -> bool {
    step["name"] == "remember" && step["ok"] == true && step["args"]["suggest"] == true
}

impl Message {
    /// The note this reply offered: its scope and text.
    pub(crate) fn suggested_note(&self) -> Option<Value> {
        let step = self.tools.iter().find(|t| offers_note(t))?;
        Some(serde_json::json!({ "scope": step["args"]["scope"], "text": step["args"]["text"] }))
    }

    /// Keep the text of a reply that is still being written. One that ended keeps what it ended with.
    pub fn keep_text(&mut self, (blocks, segments): (Value, Option<Value>)) {
        if self.done.is_some() { return; }
        (self.blocks, self.segments, self.partial) = (blocks, segments, true);
        self.format = crate::gemini::blocks::FORMAT;
    }

    pub fn add_tokens(&mut self, tokens: u64) {
        self.tokens = Some(self.tokens.unwrap_or(0).saturating_add(tokens));
    }

    #[cfg(test)]
    fn remove_tokens(&mut self, tokens: u64) {
        self.tokens = Some(self.tokens.unwrap_or(0).saturating_sub(tokens));
    }

}

/// The active account's chats with a conversation not yet in the notebook of `notebook(project)`
/// (None: the project has no notebook yet, so all of it is to move). A subagent's chat goes with its
/// parent's project; harness runs delete their own chats.
pub fn notebook_work(account: &str, notebook: impl Fn(&str) -> Option<String>) -> Vec<NotebookWork> {
    inspect_chats(|chats, _| chats.iter().filter(|c| c.account_id == account && c.harness_run.is_none()).filter_map(|c| {
        let url = c.url.clone()?;
        let project = c.parent.as_ref().and_then(|p| chats.iter().find(|o| o.id == *p)).map_or(&c.project, |o| &o.project).clone();
        let want = notebook(&project);
        let place = c.notebook.as_ref();
        let urls = match place {
            Some(p) if want.as_deref() == Some(p.id.as_str()) && p.url == url => return None,
            // The same notebook: only conversations started since (a context handoff).
            Some(p) if want.as_deref() == Some(p.id.as_str()) => {
                let since = c.previous_urls.iter().position(|u| *u == p.url).map_or(0, |i| i + 1);
                std::iter::once(url.clone()).chain(c.previous_urls[since..].iter().rev().cloned()).collect()
            }
            _ => std::iter::once(url.clone()).chain(c.previous_urls.iter().rev().cloned()).collect(),
        };
        Some(NotebookWork { chat: c.id.clone(), project, urls, moved_to: place.map(|p| p.id.clone()) })
    }).collect())
}

/// The Gemini conversations of the chats that match, current and earlier (harness runs delete their
/// own): what Gemini deletes when they are deleted here (notebooks.rs `forget`).
pub fn conversations(matches: impl Fn(&Row) -> bool) -> Vec<String> {
    inspect_chats(|chats, _| chats.iter().filter(|c| c.harness_run.is_none() && matches(c))
        .flat_map(|c| c.conversations().chain(c.research.iter().filter_map(|r| r.conversation.as_ref())).cloned()).collect())
}

/// Record that the chat's conversations up to `url` are in `notebook`, without moving it in the list.
pub fn set_notebook(chat: &str, notebook: &str, url: &str) -> Result<(), String> {
    update_chat_atomic(chat, |c| {
        c.notebook = Some(NotebookPlace { id: notebook.into(), url: url.into() });
        Ok(())
    })
}

/// Erase a chat and its subagents' chats: one the app itself takes back before anything happened in it.
/// Returns the queued messages that went with them, as (chat, queued ID), for `chat::interaction::withdrawn`.
pub fn delete_chat(id: &str) -> Result<Vec<(String, String)>, String> {
    remove(None, |c| c.id == id || c.parent.as_deref() == Some(id), false)
}

/// The user deletes a chat: it goes to the bin with its subagents' chats (chat/bin.rs).
pub fn bin_chat(id: &str) -> Result<Vec<(String, String)>, String> {
    remove(None, |c| c.id == id || c.parent.as_deref() == Some(id), true)
}

fn remove(project: Option<&str>, matches: impl Fn(&Row) -> bool, keep: bool) -> Result<Vec<(String, String)>, String> {
    let removed_files = crate::tools::checkpoints::removed::lock();
    // Subagents' records are locked before the store, never after.
    let ids: Vec<String> = inspect_chats(|chats, _| chats.iter().filter(|c| matches(c)).map(|c| c.id.clone()).collect());
    let jobs = if keep { crate::agents::kept(&ids) } else { vec![] };
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let root = path.parent().ok_or(NO_FOLDER)?.to_path_buf();
    let ids: Vec<String> = data.rows.iter().filter(|c| matches(c)).map(|c| c.id.clone()).collect();
    if keep {
        for (id, trouble) in put_in_bin(&root, data, &ids, &jobs)? {
            let Some(row) = data.rows.iter_mut().find(|r| r.id == id && r.unread_file.is_none()) else { continue };
            // As one that was damaged at the start: what is left of its file is kept, and the user hears of it.
            row.unread_file = Some(trouble.say(&row.title, &files::file(&files::folder(&root), &id)));
            if row.parent.is_none() { notify(&trouble.say_deleted(&row.title)); }
        }
    }
    let forget = |ids: &[String]| if keep { crate::chat::bin::forget(&root, &ids.iter().map(String::as_str).collect::<Vec<_>>()); };

    let mut removed: Vec<Taken> = ids.iter().rev().filter_map(|id| data.take(id)).collect();
    let pause = if data.has_queue() { None } else { data.queue_pause.take() };
    let project = project.and_then(|id| data.projects.iter().position(|p| p.id == id)).map(|i| (i, data.projects.remove(i)));
    let result = if data.files.is_some() {
        erase_files(path, data, &root, &mut removed).map_err(|(e, left)| {
            // Those whose files are gone are in the bin; the others stay, and the project with them.
            forget(&left.iter().map(|t| t.row.id.clone()).collect::<Vec<_>>());
            for taken in left.into_iter().rev() { data.put_back(taken); }
            e
        }).and_then(|()| if project.is_some() { data.save_projects(path) } else { Ok(()) })
    } else {
        data.save(path, &[]).inspect_err(|_| {
            forget(&ids);
            for taken in removed.drain(..).rev() { data.put_back(taken); }
        })
    };
    if let Err(e) = result {
        if let Some((i, p)) = project { data.projects.insert(i, p); }
        if pause.is_some() && data.has_queue() { data.queue_pause = pause; }
        return Err(e);
    }
    drop(g);
    let removed: Vec<Row> = removed.into_iter().map(|t| t.row).collect();
    let gone = |c: &Row| !keep || c.harness_run.is_some();
    for chat in removed.iter().filter(|c| gone(c)) { crate::tools::checkpoints::removed::remove_chat(&root, &chat.id); }
    drop(removed_files);
    let mut dropped = vec![];
    for c in removed {
        crate::shell::forget_owned(&c.id);
        if gone(&c) {
            crate::chat::recall::remove(&root, &c.id);
            if c.parent.is_none() { remove_plain_folder(&root, &c.id); }
        }
        // A workspace with its own folder has its own check history. A worktree goes now, a chat's own
        // folder with the chat.
        if project.is_none() && (c.worktree.is_some() || c.project == PLAIN && gone(&c)) {
            if let Err(error) = crate::checks::forget_chat(&c.project, &c.id) {
                crate::log::add(format!("checks: could not forget a deleted chat's runs ({error})"));
            }
        }
        for file in c.input.queued_files() { file.discard(); }
        dropped.extend(c.input.queued_ids().map(|queued| (c.id.clone(), queued.to_owned())));
    }
    Ok(dropped)
}

/// Write the bin's files for these chats, a chat with its subagents' chats at a time, so no more than those are in
/// memory. All or none. A harness run's chats are not the user's and go for good. Returns the chats that have
/// nothing to put there, because their files cannot be read.
fn put_in_bin(root: &Path, data: &Data, ids: &[String], jobs: &[(String, crate::agents::Kept)]) -> Result<Vec<(String, files::Trouble)>, String> {
    let rows: Vec<&Row> = ids.iter().filter_map(|id| data.row(id)).filter(|r| r.harness_run.is_none()).collect();
    let home = |id: &str| data.projects.iter().find(|p| p.id == id).map(crate::chat::bin::Home::from);
    let history = files::folder(root);
    let (mut put, mut lost) = (vec![], vec![]);
    for top in rows.iter().filter(|r| r.parent.as_ref().is_none_or(|p| !rows.iter().any(|o| o.id == *p))) {
        let mut chats: Vec<Chat> = vec![];
        let own = std::iter::once(top).chain(rows.iter().filter(|r| r.parent.as_deref() == Some(&top.id)));
        let result = own.clone().try_for_each(|row| {
            if let Some(chat) = data.chat(&row.id) { chats.push(chat.clone()); return Ok(()); }
            match files::read(&history, &row.id) {
                Ok((mut file, ..)) => {
                    if !row.here { file.chat.upgrade(); }
                    file.chat.input = row.input.clone();
                    file.chat.project.clone_from(&row.project);
                    chats.push(file.chat);
                    Ok(())
                }
                Err(files::Trouble::Held(why)) => Err(why),
                Err(trouble) => { lost.push((row.id.clone(), trouble)); Ok(()) }
            }
        }).and_then(|()| {
            // Without the chat itself, each of its subagents' chats goes there on its own.
            if !chats.is_empty() { crate::chat::bin::put(root, &chats.iter().collect::<Vec<_>>(), jobs, home)?; }
            put.extend(own.clone().map(|row| row.id.as_str()));
            Ok(())
        });
        if let Err(e) = result { crate::chat::bin::forget(root, &put); return Err(e); }
    }
    Ok(lost)
}

/// Remove the files of chats that were just taken out of the store. A chat's own file goes before those of its
/// subagents' chats: without it all of them are gone, and a start finishes the rest (chat/bin.rs). On an error:
/// those that are still here.
fn erase_files(path: &Path, data: &mut Data, root: &Path, removed: &mut Vec<Taken>) -> Result<(), (String, Vec<Taken>)> {
    // First the index, so that a file which is missing later was lost, not deleted.
    tend::index_now(path, data);
    let history = files::folder(root);
    removed.sort_by_key(|t| (t.row.parent.is_some(), std::cmp::Reverse(t.at)));
    for i in 0..removed.len() {
        let row = &removed[i].row;
        let result = if row.unread_file.is_some() { files::put_aside(&history, &row.id) } else { files::erase(&history, &row.id) };
        let Err(e) = result else { continue };
        // Its parent's file is gone, so this one is not listed any more. The next start removes it.
        if row.parent.as_ref().is_some_and(|p| removed[..i].iter().any(|t| t.row.id == *p)) { continue; }
        let gone: Vec<String> = removed[..i].iter().map(|t| t.row.id.clone()).collect();
        let (left, done): (Vec<_>, Vec<_>) = removed.drain(..).partition(|t| !gone.contains(&t.row.id) && !t.row.parent.as_ref().is_some_and(|p| gone.contains(p)));
        for taken in done.iter().filter(|t| !gone.contains(&t.row.id)) { let _ = files::erase(&history, &taken.row.id); }
        let mut left = left;
        left.sort_by_key(|t| std::cmp::Reverse(t.at));
        return Err((if done.is_empty() { e } else { format!("{e} Some of the chats are in the bin already.") }, left));
    }
    Ok(())
}

#[cfg(test)]
pub(crate) static TEST_STORE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The note on card keys that starts a prompt (chat.rs), never a chat title.
pub const CARD_KEY_NOTE: &str = "For ask_user, step_for_you and exit_plan_mode: set key to";

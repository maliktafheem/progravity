//! One file per chat, in the data folder's `history/`:
//!
//! - `chats/<chat id>.json`: a chat with its messages, and the project it belongs to by name. This file is
//!   the truth about the chat. The version before it stays beside it as `.last-good`.
//! - `projects.json`: the projects and what the user set for them (also with its last good copy).
//! - `index.json`: a row per chat (row.rs), so that a start need not read every chat. It is never the
//!   truth: each row has the size and time of the file it was made from, and one that does not fit is made
//!   again from the file. So it may be written late, or be lost, without anything lost.
//! - `moved.json`: what came from chats.json (moving.rs).
//! - `recall/` and `looks/`: the chats' older messages and command outputs (chat/recall.rs), and their
//!   pictures (vision/preview.rs). They are here and not in the data folder, because an older version
//!   removes there what belongs to chats it does not know.
//!
//! The folder gets its name only when it is whole (moving.rs), so a folder with this name is never half
//! done. A chat is saved by one write of its own file. What changes several chats has one file that
//! decides, and the start settles the rest by it: a chat that moves takes its subagents' chats along
//! (they follow the project of the chat that started them), and a chat that goes to the bin or comes back
//! takes its subagents' chats along (chat/bin.rs).
use super::*;
use std::collections::HashMap;

const CHATS: &str = "chats";
const PROJECTS: &str = "projects.json";
const INDEX: &str = "index.json";

pub(super) fn folder(root: &Path) -> PathBuf { root.join(HISTORY) }

/// Whether an id can name a file here. The app's own ids all can.
pub(super) fn fits(id: &str) -> bool {
    (1..=64).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) && !crate::tools::windows_device_name(id)
}

pub(super) fn file(history: &Path, id: &str) -> PathBuf { history.join(CHATS).join(format!("{id}.json")) }

/// What tells one version of a file from the next without reading it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Stamp { len: u64, at: u64 }

impl Stamp {
    pub(super) fn of(meta: &std::fs::Metadata) -> io::Result<Self> {
        let at = meta.modified()?.duration_since(std::time::UNIX_EPOCH).map_err(io::Error::other)?;
        Ok(Self { len: meta.len(), at: at.as_nanos() as u64 })
    }
}

/// The project of a chat, kept with it so that a lost list of projects hides no chat.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct Place { id: String, name: String, path: String }

impl Place {
    fn of(chat: &Chat, projects: &[Project]) -> Option<Self> {
        projects.iter().find(|p| p.id == chat.project && !p.plain).map(|p| Self { id: p.id.clone(), name: p.name.clone(), path: p.path.clone() })
    }
}

#[derive(Serialize)]
struct FileRef<'a> {
    saved_by: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<Place>,
    chat: &'a Chat,
}

#[derive(Deserialize)]
pub(super) struct FileOf {
    #[serde(default)]
    saved_by: Option<String>,
    #[serde(default)]
    pub project: Option<Place>,
    pub chat: Chat,
}

pub(super) fn encode(chat: &Chat, projects: &[Project]) -> Result<Vec<u8>, String> {
    serde_json::to_vec(&FileRef { saved_by: VERSION, project: Place::of(chat, projects), chat }).map_err(|_| format!("{} could not be encoded.", titled(&chat.title)))
}

fn titled(title: &str) -> String {
    let mut text: String = title.chars().filter(|c| !c.is_control()).take(60).collect();
    if text.len() < title.len() { text.push('…'); }
    if text.trim().is_empty() { "A chat".into() } else { format!("The chat \"{text}\"") }
}

/// Save a chat in its file. The version it replaces stays as its last good copy. A failure leaves both as they
/// were.
pub(super) fn save(history: &Path, chat: &Chat, projects: &[Project]) -> Result<Stamp, String> {
    let path = file(history, &chat.id);
    let stamp = replace(&path, &chat.id, &titled(&chat.title), &encode(chat, projects)?)?;
    // A crash here is safe: replay skips the steps already in the chat.
    if let Err(e) = std::fs::remove_file(path.with_extension("running.jsonl")) {
        if e.kind() != io::ErrorKind::NotFound { crate::log::add(format!("store: could not remove a saved step log ({})", e.kind())); }
    }
    Ok(stamp)
}

/// Save a chat that comes from outside the history, with a last good copy from the start: without one a damaged
/// file is taken for one that the move wrote ([`restore`]).
pub(super) fn save_new(history: &Path, chat: &Chat, projects: &[Project]) -> Result<Stamp, String> {
    let bytes = encode(chat, projects)?;
    let (path, name) = (file(history, &chat.id), titled(&chat.title));
    let stamp = replace(&path, &chat.id, &name, &bytes)?;
    write_atomic(&backup_path(&path), &bytes).map_err(|e| save_error(&name, e))?;
    Ok(stamp)
}

fn replace(path: &Path, id: &str, name: &str, bytes: &[u8]) -> Result<Stamp, String> {
    let mut io = JSON_IO.lock().unwrap();
    let failed = |e| save_error(name, e);
    if refused(path) { return Err(failed(io::ErrorKind::PermissionDenied.into())); }
    let hash = content_hash(bytes);
    clear_backup_stage(path).map_err(failed)?;
    let target = match io.get(path).and_then(|known| Some((known.hash == hash, known.open(path)?))) {
        Some((true, file)) => return file.metadata().and_then(|m| Stamp::of(&m)).map_err(failed),
        Some((false, file)) => Target::Keeping(file, backup_path(path)),
        // Not as this process left it: new, removed, or changed by another program.
        None => match read_json::<FileOf>(path, name, u64::MAX, |f| f.chat.id == id)? {
            ReadJson::Missing => Target::New,
            ReadJson::Good(old, bytes, file) => {
                preserve_newer(path, &old, &bytes)?;
                Target::Keeping(file, backup_path(path))
            }
            ReadJson::Corrupt(bad, file) => {
                write_atomic_with(&set_aside_path(path), &bad, Target::New).map_err(failed)?;
                Target::Existing(file)
            }
        },
    };
    write_atomic_with(path, bytes, target).map_err(failed)?;
    // Written: a scanner that opens every new file must not make this a failure.
    let (stamp, known) = while_held(|| open_json(path)).and_then(|file| Ok((Stamp::of(&file.metadata()?)?, Known::new(hash, &file)?))).map_err(|e| {
        io.remove(path);
        failed(e)
    })?;
    json_io_put(&mut io, path.into(), known);
    Ok(stamp)
}

/// Why a chat's file gave no chat.
pub(super) enum Trouble {
    /// No file and no last good copy.
    Missing,
    /// Damaged, and so is every copy of it. The file stays as it is.
    Damaged,
    /// Another program holds it, or it could not be restored: it may be read later.
    Held(String),
}

impl Trouble {
    /// In the user's words, with where the file is.
    pub(super) fn say(&self, title: &str, path: &Path) -> String {
        match self {
            Self::Missing => format!("{} has no file any more. It was {}.", titled(title), path.display()),
            Self::Damaged => format!("{} could not be read: its file is damaged, and there is no good copy of it. The file was left as it is: {}", titled(title), path.display()),
            Self::Held(why) => format!("{} could not be read. {why}", titled(title)),
        }
    }

    /// For a chat that the user deleted, and that could not go to the bin because of this.
    pub(super) fn say_deleted(&self, title: &str) -> String {
        let left = if matches!(self, Self::Missing) { "" } else { " What is left of its file stays in Progravity's data folder." };
        format!("{} was deleted, but it is not in the bin: its file was {}.{left}", titled(title), if left.is_empty() { "gone" } else { "damaged" })
    }
}

/// A chat's file as it was read: the chat, the file's stamp and its bytes.
pub(super) type ReadFile = (FileOf, Stamp, Vec<u8>);

/// Read a chat's file. A damaged or missing one comes back from its last good copy, or from chats.json when
/// it was never changed since the move; the damaged file is kept beside it and the user is told. Only for a chat
/// that is in the history for sure: a file that is missing because its chat was deleted would come back too.
pub(super) fn read(history: &Path, id: &str) -> Result<ReadFile, Trouble> {
    // What was opened is closed again before it is restored: see `restore`.
    look(history, id)?.map_or_else(|| restore(history, id, &file(history, id)), Ok)
}

fn preserve_newer(path: &Path, old: &FileOf, bytes: &[u8]) -> Result<(), String> {
    let Some(version) = &old.saved_by else { return Ok(()) };
    let numbers = |v: &str| v.split('.').map(str::parse::<u32>).collect::<Result<Vec<_>, _>>();
    if version.len() > 32 || !version.bytes().all(|c| c.is_ascii_digit() || c == b'.')
        || !numbers(version).is_ok_and(|v| v > numbers(VERSION).unwrap()) { return Ok(()); }
    let copy = path.with_extension(format!("json.before-{version}"));
    if !copy.exists() {
        write_atomic_with(&copy, bytes, Target::New).map_err(|e| save_error("The newer chat backup", e))?;
    }
    Ok(())
}

pub(super) fn replay(path: &Path, chat: &mut Chat) -> io::Result<()> {
    use std::io::{BufRead, Read, Seek};
    let log = path.with_extension("running.jsonl");
    let log = log.parent().unwrap().canonicalize()?.join(log.file_name().unwrap());
    let file = match crate::tools::open_verified(&log, std::fs::File::options().read(true)) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        other => other?,
    };
    let mut input = std::io::BufReader::new(file);
    let mut line = Vec::new();
    loop {
        line.clear();
        input.read_until(b'\n', &mut line)?;
        if !line.ends_with(b"\n") { return Ok(()); }
        let Ok(step) = serde_json::from_slice::<Step>(&line) else { break };
        let Ok(msg) = chat.reply(&step.reply) else { continue };
        if msg.tools.len() > step.index { continue; }
        if msg.tools.len() != step.index { break; }
        let at = step.updated;
        step.apply(msg);
        chat.updated = chat.updated.max(at);
    }
    // Keep the original log in place until the good prefix has reached the chat file.
    let bad = log.with_extension("jsonl.bad");
    if !bad.try_exists()? {
        let mut bytes = Vec::new();
        input.rewind()?;
        input.read_to_end(&mut bytes)?;
        write_atomic_with(&bad, &bytes, Target::New)?;
        crate::log::add("store: a damaged step log was set aside. Steps before the damage were recovered.".into());
    }
    Ok(())
}

/// Read a chat's file and change nothing. None: it is missing or damaged.
pub(super) fn look(history: &Path, id: &str) -> Result<Option<ReadFile>, Trouble> {
    let path = file(history, id);
    match read_json::<FileOf>(&path, "Its file", u64::MAX, |f| f.chat.id == id).map_err(Trouble::Held)? {
        ReadJson::Good(mut chat, bytes, file) => {
            preserve_newer(&path, &chat, &bytes).map_err(Trouble::Held)?;
            replay(&path, &mut chat.chat).map_err(|e| Trouble::Held(unreadable("Its running reply", e)))?;
            let known = file.metadata().and_then(|m| Ok((Stamp::of(&m)?, Known::new(content_hash(&bytes), &file)?)));
            let (stamp, known) = known.map_err(|e| Trouble::Held(unreadable("Its file", e)))?;
            drop(file);
            json_io_put(&mut JSON_IO.lock().unwrap(), path, known);
            Ok(Some((chat, stamp, bytes)))
        }
        _ => Ok(None),
    }
}

fn restore(history: &Path, id: &str, path: &Path) -> Result<ReadFile, Trouble> {
    let _io = JSON_IO.lock().unwrap();
    let valid = |f: &FileOf| f.chat.id == id;
    let (was, target) = match read_json(path, "Its file", u64::MAX, valid).map_err(Trouble::Held)? {
        // Another thread was here first.
        ReadJson::Good(chat, bytes, file) => {
            let stamp = file.metadata().and_then(|m| Stamp::of(&m)).map_err(|e| Trouble::Held(unreadable("Its file", e)))?;
            return Ok((chat, stamp, bytes));
        }
        ReadJson::Missing => ("missing", None),
        ReadJson::Corrupt(bad, file) => ("damaged", Some((bad, file))),
    };
    let mut first = false;
    let good = match read_json(&backup_path(path), "Its last good copy", u64::MAX, valid).map_err(Trouble::Held)? {
        ReadJson::Good(chat, bytes, _) => Some((chat, bytes)),
        // Every save after the first leaves a copy, so without one the file is as the move wrote it.
        ReadJson::Missing => {
            first = true;
            moving::original(history, id).and_then(|chat| { let bytes = encode(&chat, &[]).ok()?; Some((FileOf { project: None, chat, saved_by: None }, bytes)) })
        }
        ReadJson::Corrupt(..) => None,
    };
    let Some((chat, bytes)) = good else { return Err(if target.is_none() { Trouble::Missing } else { Trouble::Damaged }) };
    let kept = if target.is_some() { " The damaged file is kept in Progravity's data folder." } else { "" };
    let written = match target {
        // The damaged file is whole beside it before anything replaces it.
        Some((bad, file)) => write_atomic_with(&set_aside_path(path), &bad, Target::New).and_then(|()| write_atomic_with(path, &bytes, Target::Existing(file))),
        None => write_atomic_with(path, &bytes, Target::New),
    };
    let stamp = written.and_then(|()| Stamp::of(&path.metadata()?)).map_err(|_| Trouble::Held("It is damaged and its last good copy could not be put back. Check free space and file permissions, then try again.".into()))?;
    crate::log::add_event(format!("store: restored a chat from its last good copy ({was})"), crate::log::Event::Code(crate::log::Code::StoreRestored));
    let from = if first { "brought it back from chats.json, as it was when each chat got a file of its own. What came after that may be missing" }
        else { "restored its last good copy. The newest change may be missing" };
    notify(&format!("The file of {} was {was}, so Progravity {from}.{kept}", titled(&chat.chat.title).replacen("The", "the", 1)));
    Ok((chat, stamp, bytes))
}

/// Remove a chat's file and its copy: it is in the bin, or nobody keeps it. The copy goes first, so a crash in
/// between leaves the chat as it is.
pub(super) fn erase(history: &Path, id: &str) -> Result<(), String> {
    let path = file(history, id);
    let mut io = JSON_IO.lock().unwrap();
    for path in [path.with_extension("running.jsonl.bad"), path.with_extension("running.jsonl"), backup_path(&path), path.clone()] {
        match if refused(&path) { Err(io::ErrorKind::PermissionDenied.into()) } else { while_held(|| std::fs::remove_file(&path)) } {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(format!("A chat's file could not be removed ({}). Close other apps that use it, then try again.", e.kind())),
            _ => {}
        }
    }
    io.remove(&path);
    Ok(())
}

/// Put the files of a chat that cannot be read out of the way. Nothing of it is deleted.
pub(super) fn put_aside(history: &Path, id: &str) -> Result<(), String> { set_aside(&file(history, id)) }

fn aside(history: &Path, id: &str) -> impl Iterator<Item = PathBuf> {
    let start = format!("{id}.json.bad-");
    std::fs::read_dir(history.join(CHATS)).into_iter().flatten().flatten().filter(move |e| e.file_name().to_string_lossy().starts_with(&start)).map(|e| e.path())
}

/// Whether a damaged file of this chat is kept.
pub(super) fn is_aside(history: &Path, id: &str) -> bool { fits(id) && aside(history, id).next().is_some() }

pub(super) fn erase_aside(history: &Path, id: &str) {
    if fits(id) { for path in aside(history, id) { let _ = while_held(|| std::fs::remove_file(&path)); } }
}

// ---------- projects ----------

#[derive(Serialize, Deserialize, Default)]
struct Projects {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    saved_by: Option<String>,
    projects: Vec<Project>,
}

pub(super) fn save_projects(history: &Path, projects: &[Project]) -> Result<(), String> {
    #[derive(Serialize)]
    struct Of<'a> { saved_by: &'a str, projects: &'a [Project] }
    save_as::<Projects>(&history.join(PROJECTS), &Of { saved_by: VERSION, projects }, |_| true, false)
}

/// None: the list and its last good copy are gone or damaged (what is left of them is set aside).
fn projects(history: &Path) -> Result<Option<Vec<Project>>, String> {
    let path = history.join(PROJECTS);
    let found = match load_critical::<Projects>(&path, |_| true) {
        Ok(Some(found)) => Some(found),
        Ok(None) => restore_missing(&path)?,
        Err(e) if e == corrupt(PROJECTS) => { set_aside(&path)?; None }
        Err(e) => return Err(e),
    };
    Ok(found.map(|p| p.projects))
}

// ---------- the index ----------

#[derive(Deserialize)]
struct Index { version: String, rows: Vec<Row> }

/// Schema tag for history/index.json: routine app version bumps keep the index valid instead of
/// forcing a full re-read of every chat file on startup. Bump only when Row's persisted fields change.
pub(super) const INDEX_SCHEMA: &str = "schema-2";

/// The rows as the index holds them. One made by an incompatible schema is rebuilt from chat files.
fn index(history: &Path) -> Vec<Row> {
    match load_json::<Index>(&history.join(INDEX), u64::MAX) {
        Ok(Some(index)) if index.version == INDEX_SCHEMA || index.version == VERSION => index.rows,
        Ok(_) => vec![],
        Err(e) => { crate::log::add(format!("store: the list of chats is made again from their files ({e})")); vec![] }
    }
}

pub(super) fn encode_index(rows: &[Row]) -> Vec<u8> {
    #[derive(Serialize)]
    struct Of<'a> { version: &'a str, rows: &'a [Row] }
    serde_json::to_vec(&Of { version: INDEX_SCHEMA, rows }).unwrap_or_default()
}

/// Nothing depends on this write.
pub(super) fn write_index(history: &Path, bytes: &[u8]) {
    if let Err(e) = write_atomic(&history.join(INDEX), bytes) { crate::log::add(format!("store: the list of chats was not saved, so the next start makes it again ({e})")); }
}

// ---------- the start ----------

pub(super) struct Found {
    pub projects: Vec<Project>,
    pub rows: Vec<Row>,
    /// Chats that the app's end left open, as this start settled them: still to be saved.
    pub settled: Vec<Chat>,
    /// The index was behind.
    pub stale: bool,
}

/// Every chat file and its stamp, by chat. Removes what a write that was cut off left.
fn list(history: &Path) -> Result<HashMap<String, Stamp>, String> {
    let dir = history.join(CHATS);
    let mut files = HashMap::new();
    let (mut lone, mut copies) = (vec![], vec![]);
    let entries = dir.symlink_metadata().and_then(|m| crate::tools::check_link(&dir, &m)).and_then(|()| std::fs::read_dir(&dir)).map_err(|e| unreadable("The folder with your chats", e))?;
    for entry in entries {
        let entry = entry.map_err(|e| unreadable("The folder with your chats", e))?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if name.ends_with(".tmp") {
            // Until it is gone the chat's file may have two names, which every reader refuses.
            let _ = while_held(|| std::fs::remove_file(entry.path()));
        } else if let Some(id) = name.strip_suffix(".json").filter(|id| fits(id)) {
            files.insert(id.to_owned(), entry.metadata().and_then(|m| Stamp::of(&m)).unwrap_or(Stamp { len: 0, at: 0 }));
        } else if let Some(id) = name.strip_suffix(".json.last-good").filter(|id| fits(id)) {
            copies.push(id.to_owned());
        }
    }
    // A last good copy without its file: something took the file, and `read` brings it back.
    lone.extend(copies.into_iter().filter(|id| !files.contains_key(id)));
    files.extend(lone.into_iter().map(|id| (id, Stamp { len: 0, at: 0 })));
    Ok(files)
}

/// Read these chats, many of them on a few threads, and give each to `each`.
fn read_all(history: &Path, ids: Vec<String>, each: impl Fn(String, Result<ReadFile, Trouble>) + Sync) {
    if ids.len() < 32 { return ids.into_iter().for_each(|id| { let read = read(history, &id); each(id, read); }); }
    let threads = std::thread::available_parallelism().map_or(2, |n| n.get().min(8)).min(ids.len());
    let queue = Mutex::new(ids.into_iter());
    let next = || queue.lock().unwrap().next();
    std::thread::scope(|scope| for _ in 0..threads { scope.spawn(|| while let Some(id) = next() { let read = read(history, &id); each(id, read); }); });
}

pub(super) fn open(root: &Path) -> Result<Found, String> {
    let history = folder(root);
    let projects = projects(&history)?;
    let mut files = list(&history)?;
    // First the bin: what a crash left of a chat on its way there or back is settled by it.
    for id in crate::chat::bin::load(root, |id| files.contains_key(id)) {
        if erase(&history, &id).is_ok() { files.remove(&id); }
    }
    let mut rows: Vec<Row> = index(&history);
    let mut seen = std::collections::HashSet::new();
    // In the index but without a file: in the bin, or lost.
    rows.retain(|r| fits(&r.id) && seen.insert(r.id.clone()) && (files.contains_key(&r.id) || !crate::chat::bin::holds(&r.id)));
    let mut to_read = vec![];
    for row in &mut rows {
        let file = files.get(&row.id).copied();
        if file.is_none() || row.stamp != file || row.open || self::file(&history, &row.id).with_extension("running.jsonl").exists() { row.stamp = None; to_read.push(row.id.clone()); }
    }
    to_read.extend(files.keys().filter(|id| !seen.contains(*id)).cloned());
    to_read.sort_unstable();
    if !to_read.is_empty() { crate::log::add(format!("store: reading {} of {} chats", to_read.len(), files.len())); }

    let stale = !to_read.is_empty();
    let read = Mutex::new(Vec::with_capacity(to_read.len()));
    read_all(&history, to_read, |id, found| {
        let found = found.map(|(FileOf { project, mut chat, .. }, stamp, bytes)| {
            chat.upgrade();
            let open = chat.left_open();
            if open { chat.start_up(); }
            let settled = file(&history, &id).with_extension("running.jsonl").exists() || open && encode(&chat, &[]).is_ok_and(|now| without_place(&now) != without_place(&bytes));
            (Row { stamp: Some(stamp), ..Row::of(&chat) }, project, settled.then_some(chat))
        });
        read.lock().unwrap().push((id, found));
    });
    let mut read = read.into_inner().unwrap();
    read.sort_unstable_by(|a, b| a.0.cmp(&b.0));
    let at: HashMap<String, usize> = rows.iter().enumerate().map(|(i, r)| (r.id.clone(), i)).collect();
    let (mut places, mut settled) = (HashMap::<String, Place>::new(), vec![]);
    for (id, found) in read {
        let old = at.get(&id).copied();
        let row = match found {
            Ok((row, place, chat)) => {
                if let Some(place) = place { places.insert(place.id.clone(), place); }
                settled.extend(chat);
                row
            }
            Err(trouble) => unread(&history, &id, old.map(|i| &rows[i]), &trouble),
        };
        match old { Some(i) => rows[i] = row, None => rows.push(row) }
    }
    // A subagent's chat works in the project of the chat that started it, whatever its own file says.
    let homes: HashMap<String, String> = rows.iter().filter(|r| r.parent.is_none()).map(|r| (r.id.clone(), r.project.clone())).collect();
    for row in &mut rows { if let Some(home) = row.parent.as_ref().and_then(|p| homes.get(p)) { row.project.clone_from(home); } }
    let lost = projects.is_none() && !rows.is_empty();
    let mut projects = projects.unwrap_or_default();
    find_projects(&history, &rows, places, &mut projects);
    if lost {
        // Saved, or every start would make it again and say so.
        if let Err(e) = save_projects(&history, &projects) { crate::log::add(format!("store: the new list of projects was not saved ({e})")); }
        notify("The file with your projects was lost, so Progravity put the list together again from your chats. Set permission rules and context folders again where you need them.");
    }
    Ok(Found { projects, rows, settled, stale })
}

/// The bytes of a chat's file without the project's name in front, which is only for a lost list.
fn without_place(bytes: &[u8]) -> &[u8] {
    const CHAT: &[u8] = b"\"chat\":{";
    bytes.windows(CHAT.len()).position(|w| w == CHAT).map_or(bytes, |at| &bytes[at..])
}

/// Add the projects that chats have and the list does not (it was lost, or came back from its last good copy),
/// as the chats themselves name them.
fn find_projects(history: &Path, rows: &[Row], mut places: HashMap<String, Place>, projects: &mut Vec<Project>) {
    let mut looked = std::collections::HashSet::new();
    for row in rows.iter().filter(|r| r.project != PLAIN) {
        if projects.iter().any(|p| p.id == row.project) || !looked.insert(&row.project) { continue; }
        if !places.contains_key(&row.project) {
            if let Ok((FileOf { project: Some(place), .. }, ..)) = read(history, &row.id) { places.insert(place.id.clone(), place); }
        }
        match places.remove(&row.project) {
            Some(place) => projects.push(Project { name: place.name, ..Project::new(place.id, place.path) }),
            None => crate::log::add("store: a chat's project is not known".into()),
        }
    }
}

/// The row of a chat whose file could not be read: listed all the same, never silently gone. `old`: its row in
/// the index. Without one its title and project are read from the start of the file, which is often whole.
fn unread(history: &Path, id: &str, old: Option<&Row>, trouble: &Trouble) -> Row {
    let path = file(history, id);
    crate::log::add(format!("store: a chat could not be read ({})", match trouble { Trouble::Missing => "no file", Trouble::Damaged => "damaged", Trouble::Held(_) => "held" }));
    let mut row = old.cloned().unwrap_or_else(|| {
        let mut start = vec![];
        let _ = std::fs::File::open(&path).map(|f| f.take(64 * 1024).read_to_end(&mut start));
        let start = without_place(&start);
        let word = |key: &str| {
            let key = format!("\"{key}\":");
            let at = start.windows(key.len()).position(|w| w == key.as_bytes())? + key.len();
            serde_json::Deserializer::from_slice(&start[at..]).into_iter::<String>().next()?.ok()
        };
        let empty = serde_json::json!({ "id": id, "project": word("project").unwrap_or_else(|| PLAIN.into()), "title": word("title").unwrap_or_default(),
            "url": null, "updated": 0, "messages": [], "parent": word("parent"), "harness_run": word("harness_run") });
        Row::of(&serde_json::from_value(empty).expect("the oldest form of a chat"))
    });
    row.stamp = None;
    row.input = Default::default();
    row.unread_file = Some(trouble.say(&row.title, &path));
    row
}

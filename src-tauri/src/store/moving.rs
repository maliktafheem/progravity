//! From chats.json to one file per chat (files.rs), once, at the first start of a version that keeps them so.
//!
//! 1. chats.json is read as before (its last good copy if it is damaged).
//! 2. Every chat is written to a folder of another name, `history.moving`, flushed, read back and compared.
//!    Then the projects, the index and `moved.json`.
//! 3. That folder gets the name `history`. This one step is the move: before it the next start throws
//!    `history.moving` away and begins again from chats.json, after it chats.json is not used any more.
//!
//! chats.json and its last good copy are never changed or removed here. When a step fails the app goes on with
//! chats.json for this session, as before, and tries again at the next start.
//!
//! An older version of the app opens chats.json as it was at the move, and may add to it. `moved.json` has the
//! size and time of chats.json and a digest of each chat in it, so a later start sees what the older version
//! changed and takes that in ([`take_in`]). What is here is never replaced by something it does not contain:
//! a chat that went on in both versions is kept twice.
use super::{files::{self, Stamp}, *};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};

const STAGE: &str = "history.moving";
const RECORD: &str = "moved.json";
const SOURCE: &str = "chats.json";

/// What a chat said, in two digests: its words (messages and what waits to be sent), and what the user set for
/// it. Only fields that version 1.0.12 keeps, and none that a version changes by itself when it opens a chat.
/// A change here would make every chat of chats.json look new: keep it as it is.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Gist { words: String, set: String }

fn gist(chat: &Chat) -> Gist {
    let short = |hash: Sha256| hash.finalize()[..16].iter().map(|b| format!("{b:02x}")).collect::<String>();
    let add = |hash: &mut Sha256, part: &str| { hash.update((part.len() as u64).to_le_bytes()); hash.update(part.as_bytes()); };
    let mut words = Sha256::new();
    for m in &chat.messages {
        for part in [&m.role, &m.id, &m.text, m.error.as_deref().unwrap_or("")] { add(&mut words, part); }
        add(&mut words, &serde_json::json!([m.time, m.done, m.blocks, m.tools]).to_string());
    }
    add(&mut words, &chat.recall_archived.to_string());
    for (id, text) in chat.input.said() { add(&mut words, id); add(&mut words, text); }
    let mut set = Sha256::new();
    for part in [&chat.title, &chat.project, &format!("{} {}", chat.pinned, chat.archived)] { add(&mut set, part); }
    Gist { words: short(words), set: short(set) }
}

#[derive(Default, Serialize, Deserialize)]
struct Record {
    /// chats.json as it was when it was last looked at. None: there was none.
    source: Option<Stamp>,
    chats: HashMap<String, Gist>,
    projects: Vec<String>,
    /// What stands beside those chats is in this folder as well ([`bring_beside`]).
    #[serde(default)]
    beside: bool,
}

fn stamp(path: &Path) -> Option<Stamp> { path.metadata().ok().and_then(|m| Stamp::of(&m).ok()) }

/// Without it every chat of chats.json that is not here would look new, also one that the user deleted for good.
/// So there is a copy.
fn record(history: &Path) -> Option<Record> {
    let path = history.join(RECORD);
    let copy = backup_path(&path);
    let read = |path: &Path| load_json(path, u64::MAX).unwrap_or_else(|e| {
        crate::log::add(format!("store: what came from chats.json could not be read ({e})"));
        None
    });
    read(&path).or_else(|| read(&copy))
}

fn write_record(history: &Path, record: &Record) -> Result<(), String> {
    let bytes = serde_json::to_vec(record).map_err(|e| e.to_string())?;
    let path = history.join(RECORD);
    write_atomic(&path, &bytes).and_then(|()| write_atomic(&backup_path(&path), &bytes)).map_err(|e| save_error("the chats of the older version", e))
}

// ---------- the move ----------

/// Throw away what a move that was cut off left. Nothing else is ever in this folder.
pub(super) fn clear(root: &Path) -> io::Result<()> {
    let stage = root.join(STAGE);
    match stage.symlink_metadata() {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e),
        Ok(meta) => crate::tools::check_link(&stage, &meta)?,
    }
    while_held(|| std::fs::remove_dir_all(&stage))
}

/// Give every chat of `data` a file of its own. `lost`: chats of chats.json that this version cannot read, as
/// they stand there. When this fails nothing has changed.
pub(super) fn run(root: &Path, data: &Data, lost: &[Value]) -> Result<(), String> {
    let result = clear(root).map_err(|e| format!("a folder from the last try could not be removed: {}", e.kind()))
        .and_then(|()| write_all(root, data, lost))
        .and_then(|()| name_it(root));
    match &result {
        Ok(()) if data.rows.is_empty() => {}
        Ok(()) => crate::log::add(format!("store: {} chats have a file each now", data.rows.len() + lost.len())),
        #[cfg(test)]
        Err(e) if e == CUT_OFF => {}
        // Whatever cannot be removed now goes at the next start.
        Err(_) => { let _ = clear(root); }
    }
    result
}

/// The folder gets its name: from here on it is what counts.
fn name_it(root: &Path) -> Result<(), String> {
    #[cfg(test)]
    crash_at("name")?;
    let (stage, history) = (root.join(STAGE), files::folder(root));
    // A scanner that still looks at one of the new files keeps Windows from renaming the folder.
    let mut result = Ok(());
    for _ in 0..4 {
        result = while_held(|| std::fs::rename(&stage, &history));
        if !matches!(&result, Err(e) if matches!(e.raw_os_error(), Some(5 | 32 | 33))) { break; }
    }
    result.map_err(|e| format!("the new folder could not be named: {}", e.kind()))
}

fn write_all(root: &Path, data: &Data, lost: &[Value]) -> Result<(), String> {
    let failed = |e: io::Error| match e.kind() {
        io::ErrorKind::StorageFull => "there is not enough free space".to_owned(),
        kind => format!("a file could not be written: {kind}"),
    };
    let source = root.join(SOURCE);
    let size = std::fs::metadata(&source).map_or(0, |m| m.len());
    if free_space(root).is_some_and(|free| free < size * 3 / 2 + (64 << 20)) { return Err("there is not enough free space".into()); }
    let stage = root.join(STAGE);
    std::fs::create_dir_all(files::file(&stage, "x").parent().expect("a folder")).map_err(failed)?;

    let one = |chat: &Chat| -> Result<(Stamp, Gist), String> {
        #[cfg(test)]
        crash_at(&chat.id)?;
        let path = files::file(&stage, &chat.id);
        let bytes = files::encode(chat, &data.projects)?;
        let stamp = write_new(&path, &bytes).map_err(failed)?;
        // What a start would read: the same bytes, and from them the same chat.
        let ReadJson::Good(back, read, _) = read_json::<files::FileOf>(&path, "a new file", u64::MAX, |f| f.chat.id == chat.id)? else {
            return Err("a new file could not be read back".into());
        };
        if read != bytes || !same(chat, &back.chat) { return Err("a new file does not say what it should".into()); }
        Ok((stamp, gist(chat)))
    };
    let queue = Mutex::new(data.rows.iter().map(|r| &data.held[&r.id].chat));
    let done = Mutex::new(Ok(HashMap::with_capacity(data.rows.len())));
    std::thread::scope(|scope| for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get().min(4)) {
        scope.spawn(|| while let Some(chat) = { let next = queue.lock().unwrap().next(); next } {
            let result = one(chat);
            let mut done = done.lock().unwrap();
            match (&mut *done, result) {
                (Ok(all), Ok(result)) => { all.insert(chat.id.clone(), result); }
                (Ok(_), Err(e)) => { *done = Err(e); return; }
                (Err(_), _) => return,
            }
        });
    });
    let done: HashMap<String, (Stamp, Gist)> = done.into_inner().unwrap()?;
    for raw in lost {
        let id = raw["id"].as_str().filter(|id| files::fits(id) && !done.contains_key(*id)).map_or_else(new_id, str::to_owned);
        write_new(&files::file(&stage, &id), serde_json::json!({ "chat": raw }).to_string().as_bytes()).map_err(failed)?;
    }
    let there = std::fs::read_dir(files::file(&stage, "x").parent().expect("a folder")).map_err(failed)?.count();
    if done.len() != data.rows.len() || there != data.rows.len() + lost.len() { return Err("not every chat got its file".into()); }

    #[cfg(test)]
    crash_at("projects")?;
    files::save_projects(&stage, &data.projects)?;
    let rows: Vec<Row> = data.rows.iter().map(|r| Row { stamp: Some(done[&r.id].0), ..r.clone() }).collect();
    files::write_index(&stage, &files::encode_index(&rows));
    let chats = done.into_iter().map(|(id, (_, gist))| (id, gist)).collect();
    #[cfg(test)]
    crash_at("record")?;
    // The record says what chats.json was when it was read, not what another program made of it since.
    if JSON_IO.lock().unwrap().get(&source).is_some_and(|known| known.open(&source).is_none()) { return Err("the old file changed meanwhile".into()); }
    write_record(&stage, &Record { source: stamp(&source), chats, projects: data.projects.iter().map(|p| p.id.clone()).collect(), beside: false })
}

/// Whether two chats say the same. A number that is not whole may differ in its last digit once it was read.
fn same(a: &Chat, b: &Chat) -> bool {
    fn alike(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(x), Value::Number(y)) => x == y || x.as_f64().zip(y.as_f64()).is_some_and(|(x, y)| (x - y).abs() <= x.abs() * 1e-12),
            (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(x, y)| alike(x, y)),
            (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, x)| y.get(k).is_some_and(|y| alike(x, y))),
            _ => a == b,
        }
    }
    serde_json::to_value(a).ok().zip(serde_json::to_value(b).ok()).is_some_and(|(a, b)| alike(&a, &b))
}

/// A file of its own, on the disk when this returns.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<Stamp> {
    use std::io::Write;
    let mut file = while_held(|| std::fs::File::create_new(path))?;
    file.write_all(bytes).and_then(|()| file.sync_all())?;
    drop(file);
    Stamp::of(&path.metadata()?)
}

#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
    use windows::{core::HSTRING, Win32::Storage::FileSystem::GetDiskFreeSpaceExW};
    let mut free = 0;
    unsafe { GetDiskFreeSpaceExW(&HSTRING::from(dir.as_os_str()), Some(&mut free), None, None) }.ok()?;
    Some(free)
}

#[cfg(unix)]
fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let dir = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    let mut stat = std::mem::MaybeUninit::<libc::statvfs>::uninit();
    (unsafe { libc::statvfs(dir.as_ptr(), stat.as_mut_ptr()) } == 0).then(|| { let s = unsafe { stat.assume_init() }; s.f_bavail as u64 * s.f_frsize as u64 })
}

/// A chat as it is in chats.json, when that still is the file the move read.
pub(super) fn original(history: &Path, id: &str) -> Option<Chat> {
    let record = record(history)?;
    let source = history.parent()?.join(SOURCE);
    if !record.chats.contains_key(id) || record.source.is_none() || record.source != stamp(&source) { return None; }
    let whole: Whole = load_json(&source, u64::MAX).ok()??;
    let mut chat = whole.chats.into_iter().find(|c| c.id == id)?;
    chat.upgrade();
    Some(chat)
}

// ---------- after an older version ----------

/// Take in what an older version of the app changed in chats.json since the move, or since this looked last.
/// The record is written last, so a crash in between does it again, to the same end.
pub(super) fn take_in(root: &Path, data: &mut Data) {
    let (history, source) = (files::folder(root), root.join(SOURCE));
    let now = stamp(&source);
    let known = record(&history);
    if now.is_none() || known.as_ref().is_some_and(|k| k.source == now) { return; }
    // Read, never repaired: this file belongs to the older version.
    let read = |path: &Path| load_json::<Whole>(path, u64::MAX);
    let whole = match read(&source).and_then(|w| w.ok_or_else(|| "it is gone".into())).or_else(|e| read(&backup_path(&source)).ok().flatten().ok_or(e)) {
        Ok(whole) => whole,
        Err(e) => {
            crate::log::add(format!("store: chats.json of the older version could not be read ({e})"));
            notify("What an older version of Progravity did with your chats could not be read, so it is not here yet. Progravity tries again at the next start.");
            return;
        }
    };
    let mut chats = whole.chats;
    crate::chat::interaction::Input::restore_order(&mut chats);
    for chat in &mut chats { chat.upgrade(); chat.start_up(); }
    let gists: HashMap<String, Gist> = chats.iter().map(|c| (c.id.clone(), gist(c))).collect();

    let mut came: Vec<Chat> = vec![];
    // The chats that are here twice now: the second one's id, and the first one's.
    let mut copied = HashMap::new();
    // Chats whose messages stay the ones from here.
    let mut ours_stay = HashSet::new();
    let mut twice = |chat: Chat, says: &Gist, came: &mut Vec<Chat>| {
        let first = chat.id.clone();
        if let Some(second) = copy(chat, says, data) { copied.insert(second.id.clone(), first); came.push(second); }
    };
    for chat in chats {
        let theirs = &gists[&chat.id];
        let base = known.as_ref().and_then(|k| k.chats.get(&chat.id));
        if base == Some(theirs) || !files::fits(&chat.id) { continue; }
        let own = match ours(&history, data, &chat.id) {
            Ours::None => { came.push(chat); continue }
            Ours::Kept => None,
            Ours::Here(own) => Some(own),
        };
        let Some(own) = own else {
            twice(chat, theirs, &mut came);
            continue;
        };
        let mine = gist(&own);
        if mine == *theirs { continue; }
        let (mut new_words, mut new_set, own_words, own_set) = match base {
            Some(base) => (theirs.words != base.words, theirs.set != base.set, mine.words != base.words, mine.set != base.set),
            // Not known any more: what is not newer than here is what the move read.
            None => { let newer = chat.updated > own.updated; (newer, false, newer, true) }
        };
        // What a start that was cut off took in already is not new any more.
        new_words &= theirs.words != mine.words;
        new_set &= theirs.set != mine.set;
        // Do not move pending work into a folder it wasn't queued for.
        if own.project != chat.project && (own.input.has_pending() || chat.input.has_pending()) {
            twice(chat, theirs, &mut came);
            continue;
        }
        match (new_words, own_words) {
            // Only its title, place or flags changed there: they count when nobody changed them here too.
            (false, _) if new_set && !own_set => { ours_stay.insert(own.id.clone()); came.push(joined(*own, &chat, true)); }
            (false, _) => {}
            (true, false) => came.push(joined(chat, &own, own_set)),
            (true, true) => twice(chat, theirs, &mut came),
        }
    }
    let here: HashSet<&str> = data.projects.iter().map(|p| p.id.as_str()).collect();
    let mut same = HashMap::new();
    let mut projects = vec![];
    for project in whole.projects.into_iter().filter(|p| !here.contains(p.id.as_str()) && p.id != PLAIN) {
        // The same folder, added in both versions.
        if let Some(own) = data.projects.iter().find(|p| p.path.eq_ignore_ascii_case(&project.path)) { same.insert(project.id, own.id.clone()); continue; }
        let new = !known.as_ref().is_some_and(|k| k.projects.contains(&project.id));
        if new || came.iter().any(|c| c.project == project.id) { projects.push(project); }
    }
    for chat in &mut came { if let Some(own) = same.get(&chat.project) { chat.project.clone_from(own); } }

    let result = (|| {
        if !projects.is_empty() {
            data.projects.extend(projects);
            files::save_projects(&history, &data.projects)?;
        }
        // Subagents' chats first: the chat that started them says that they are whole.
        came.sort_by_key(|c| c.parent.is_none());
        for chat in &came {
            // The files of a second chat are copies of the first one's.
            let from = copied.get(&chat.id);
            if !ours_stay.contains(&chat.id) { crate::chat::recall::take_over(root, from.unwrap_or(&chat.id), &chat.id, chat.recall_archived)?; }
            if chat.project == PLAIN && chat.parent.is_none() {
                let folder = plain_folder(root, &chat.id);
                std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
                if let Some(Err(e)) = from.map(|from| copy_plain_files(&plain_folder(root, from), &folder)) {
                    crate::log::add(format!("store: the files of a chat that is here twice were not all copied ({e})"));
                }
            }
            let stamp = files::save(&history, chat, &data.projects)?;
            data.held.remove(&chat.id);
            let row = Row { stamp: Some(stamp), here: true, ..Row::of(chat) };
            match data.rows.iter_mut().find(|r| r.id == chat.id) { Some(old) => *old = row, None => data.rows.push(row) }
        }
        let projects = data.projects.iter().map(|p| p.id.clone()).collect();
        write_record(&history, &Record { source: now, chats: gists, projects, beside: false })
    })();
    if let Err(e) = result {
        crate::log::add(format!("store: the older version's chats are not all here yet ({e})"));
        notify("Not everything that an older version of Progravity did could be saved here. Progravity tries again at the next start.");
        return;
    }
    let twice = copied.len();
    let shown = came.iter().filter(|c| c.parent.is_none()).count();
    if shown == 0 { return; }
    let chats = |n: usize| if n == 1 { "1 chat".to_owned() } else { format!("{n} chats") };
    let mut text = format!("You used an older version of Progravity in between. What changed there is here now: {}.", chats(shown));
    if twice > 0 { text += &format!(" {} went on in both versions, so {} here twice; the older version's has that in its title.", if twice == 1 { "One".into() } else { twice.to_string() }, if twice == 1 { "it is" } else { "they are" }); }
    crate::log::add(format!("store: took in {} of an older version, {twice} twice", chats(came.len())));
    notify(&text);
}

/// Older messages, command outputs and pictures of the chats in chats.json: have them in `history` as well,
/// because the older version removes them with a chat that is deleted or makes room there. Until this is done
/// they are read where they were. Off the window's thread; once done, not again before chats.json changes.
pub fn bring_beside() {
    let Ok(root) = super::folder() else { return };
    let history = files::folder(&root);
    if !history.is_dir() { return; }
    let Some(known) = record(&history).filter(|known| !known.beside) else { return };
    match beside_of(&root, &history).and_then(|()| match record(&history) {
        Some(now) if now.source == known.source => write_record(&history, &Record { beside: true, ..now }).map_err(io::Error::other),
        _ => Ok(()),
    }) {
        Ok(()) => {}
        Err(e) => crate::log::add(format!("store: older messages and pictures stay where they were for now ({e})")),
    }
}

/// Makes a second file (or name) of the first path at the second.
type Copy = fn(&Path, &Path) -> io::Result<()>;

fn beside_of(root: &Path, history: &Path) -> io::Result<()> {
    // The room that is left is for saving chats.
    if free_space(root).is_some_and(|free| free < 256 << 20) { return Err(io::ErrorKind::StorageFull.into()); }
    // A file that a program holds just now keeps none of the others.
    let mut failed = Ok(());
    let folders: [(&str, Copy); 2] = [("recall", crate::chat::recall::copy_file), ("looks", second_name)];
    for (part, copy) in folders {
        let chats = match std::fs::read_dir(root.join(part)) { Err(e) if e.kind() == io::ErrorKind::NotFound => continue, dir => dir? };
        for chat in chats.flatten() {
            let name = chat.file_name();
            if !chat.file_type()?.is_dir() || !name.to_str().is_some_and(chat_kept) { continue; }
            for file in std::fs::read_dir(chat.path())?.flatten() {
                if !file.file_type()?.is_file() { continue; }
                if let Err(e) = bring(&file.path(), &history.join(part).join(&name).join(file.file_name()), copy) { failed = Err(e); }
            }
        }
    }
    failed
}

/// The same file at `path`, unless there is one already: that is newer.
fn bring(from: &Path, path: &Path, copy: Copy) -> io::Result<()> {
    if path.try_exists()? { return Ok(()); }
    std::fs::create_dir_all(path.parent().expect("a chat's folder"))?;
    // A name of its own, so that nobody who saves this file at the same time meets it.
    let mut stage = path.as_os_str().to_os_string();
    stage.push(".coming");
    let stage = PathBuf::from(stage);
    match std::fs::remove_file(&stage) { Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e), _ => {} }
    let done = while_held(|| copy(from, &stage)).and_then(|()| put_in_place(&stage, path, true));
    if done.is_ok() { return done; }
    let _ = std::fs::remove_file(&stage);
    if path.exists() { Ok(()) } else { done }
}

/// What this version has under a chat's id.
enum Ours { None, Here(Box<Chat>), Kept }

fn ours(history: &Path, data: &Data, id: &str) -> Ours {
    if data.row(id).is_some() {
        // One that cannot be read now is not replaced either.
        return data.held.get(id).map(|h| h.chat.clone()).or_else(|| files::read(history, id).ok().map(|(mut f, ..)| { f.chat.upgrade(); f.chat }))
            .map_or(Ours::Kept, |chat| Ours::Here(Box::new(chat)));
    }
    if crate::chat::bin::holds(id) { Ours::Kept } else { Ours::None }
}

/// `chat` in the state of one version, with what only the other one knows: the stricter of the two modes, and
/// with `set` the title, place and flags that the user changed there.
fn joined(mut chat: Chat, other: &Chat, set: bool) -> Chat {
    let mode = match (chat.permission, other.permission) {
        (Some(a), Some(b)) => Some(if a.rank() < b.rank() { a } else { b }),
        (a, b) => a.or(b),
    };
    if let Some(mode) = mode { chat.choose_mode(mode); }
    if set {
        chat.title.clone_from(&other.title);
        chat.title_source = other.title_source;
        if chat.project != other.project { chat.moved_to(&other.project); }
        (chat.pinned, chat.archived) = (other.pinned, other.archived);
    }
    chat
}

/// The older version's chat as a second one. Its id comes from what it says, so that doing this again after a
/// crash makes no third. It has no Gemini conversation of its own: that is the first one's.
fn copy(mut chat: Chat, says: &Gist, data: &Data) -> Option<Chat> {
    let id = says.words[..12].to_owned();
    if data.row(&id).is_some() || crate::chat::bin::holds(&id) { return None; }
    chat.id = id;
    let title: String = chat.title.chars().take(130).collect();
    chat.title = format!("{title} (older version)");
    chat.title_source = TitleSource::User;
    chat.worktree = None;
    chat.leave_gemini(Detached::Import);
    Some(chat)
}

/// Tests: the move fails at this step (a chat's id, "projects", "record" or "name"), or with `true` ends there as
/// if the app had been closed.
#[cfg(test)]
pub(super) static CRASH: Mutex<Option<(String, bool)>> = Mutex::new(None);
#[cfg(test)]
const CUT_OFF: &str = "cut off";
#[cfg(test)]
fn crash_at(step: &str) -> Result<(), String> {
    match CRASH.lock().unwrap().as_ref() {
        Some((at, cut)) if at == step => Err(if *cut { CUT_OFF } else { "there is not enough free space" }.into()),
        _ => Ok(()),
    }
}

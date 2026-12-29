//! Atomic JSON persistence, backup staging, and antivirus-retry helpers.
use super::*;

use std::{collections::BTreeMap, io::{self, Read}, path::Path};
use serde::de::DeserializeOwned;

/// What this process last read or wrote as each store file. Its lock covers validation, backup and
/// replacement as one operation across app threads.
pub(super) static JSON_IO: Mutex<BTreeMap<PathBuf, Known>> = Mutex::new(BTreeMap::new());
pub(super) static JSON_IO_TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) fn json_io_put(io: &mut BTreeMap<PathBuf, Known>, path: PathBuf, mut known: Known) {
    known.used = JSON_IO_TICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if !io.contains_key(&path) && io.len() >= 256 {
        let mut by_age: Vec<(u64, PathBuf)> = io.iter().map(|(k, v)| (v.used, k.clone())).collect();
        by_age.sort_unstable_by_key(|(used, _)| *used);
        for (_, old) in by_age.into_iter().take(64) {
            io.remove(&old);
        }
    }
    io.insert(path, known);
}

/// A store file whose content is known to be good. While its size and time have not changed, a save
/// need not read and check the whole file again.
pub(super) struct Known {
    pub(super) hash: u64,
    len: u64,
    modified: std::time::SystemTime,
    used: u64,
}

impl Known {
    pub(super) fn new(hash: u64, file: &std::fs::File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self { hash, len: meta.len(), modified: meta.modified()?, used: JSON_IO_TICK.fetch_add(1, std::sync::atomic::Ordering::Relaxed) })
    }
    /// The file, held against other writers, if it is still the known one.
    pub(super) fn open(&self, path: &Path) -> Option<std::fs::File> {
        let file = open_json(path).ok()?;
        let now = Self::new(self.hash, &file).ok()?;
        (now.len == self.len && now.modified == self.modified).then_some(file)
    }
}

pub(super) fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::hash::DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

/// The waits between tries when another program holds a file: about a second in all.
pub(super) const HELD_WAITS: [u64; 7] = [10, 20, 40, 80, 150, 300, 400];

/// Antivirus and backup software open a file just after it was written, and Windows then refuses to
/// read or replace it for a moment (access denied, sharing violation, lock violation). Try again for
/// about a second; a file held for longer is reported like any other error.
pub(crate) fn while_held<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    for wait in HELD_WAITS {
        match act() {
            Err(e) if cfg!(any(windows, test)) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) => {
                std::thread::sleep(std::time::Duration::from_millis(wait));
            }
            result => return result,
        }
    }
    act()
}

pub(super) enum ReadJson<T> {
    Missing,
    Good(T, Vec<u8>, std::fs::File),
    Corrupt(Vec<u8>, std::fs::File),
}

pub(super) fn store_name(path: &Path) -> &str {
    match path.file_name().and_then(std::ffi::OsStr::to_str) {
        Some(name @ ("chats.json" | "settings.json" | "connection.json" | "agents.json" | "project-actions.json" | "schedules.json" | "projects.json" | "notebooks.json")) => name,
        _ if path.parent().and_then(Path::file_name).is_some_and(|p| p == "check-results") => "saved check results",
        _ => "saved state",
    }
}

pub(super) fn unreadable(name: &str, error: io::Error) -> String {
    let kind = match error.raw_os_error() {
        Some(32 | 33) => "is locked",
        _ => "cannot be read",
    };
    format!("{name} {kind}. Close any other app using it or check file permissions, then try again.")
}

/// Open a store file for reading and keep other programs from writing it while it is open.
pub(crate) fn open_json(path: &Path) -> io::Result<std::fs::File> {
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        options.share_mode((FILE_SHARE_DELETE | FILE_SHARE_READ).0);
    }
    crate::tools::open_verified(&path.canonicalize()?, &options)
}

#[cfg(test)]
thread_local!(pub(super) static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

pub(super) fn read_json<T: DeserializeOwned>(path: &Path, name: &str, limit: u64, valid: impl Fn(&T) -> bool) -> Result<ReadJson<T>, String> {
    let meta = match while_held(|| path.symlink_metadata()) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ReadJson::Missing),
        Err(e) => return Err(unreadable(name, e)),
    };
    crate::tools::check_link(path, &meta).map_err(|e| unreadable(name, e))?;
    if !meta.is_file() { return Err(unreadable(name, io::Error::other("not a file"))); }
    #[cfg(test)]
    READS.set(READS.get() + 1);
    let (file, bytes) = while_held(|| {
        let file = open_json(path)?;
        let mut bytes = Vec::new();
        (&file).take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
        Ok((file, bytes))
    }).map_err(|e| unreadable(name, e))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{name} exceeds its size limit. Keep a copy and restore a smaller valid file, then try again."));
    }
    Ok(match serde_json::from_slice(&bytes) {
        Ok(data) if valid(&data) => ReadJson::Good(data, bytes, file),
        _ => ReadJson::Corrupt(bytes, file),
    })
}

pub(super) fn corrupt(name: &str) -> String {
    format!("{name} is corrupt. Keep a copy of the damaged file, restore a valid copy in .progravity, then try again.")
}

pub fn load_json<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>, String> {
    let name = store_name(path);
    match read_json(path, name, limit, |_| true)? {
        ReadJson::Missing => Ok(None),
        ReadJson::Good(data, ..) => Ok(Some(data)),
        ReadJson::Corrupt(..) => Err(corrupt(name)),
    }
}

/// [`load_json`] for a file that holds only history: a damaged one is set aside, and the user is told.
pub fn load_history<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>, String> {
    let name = store_name(path);
    match read_json::<T>(path, name, limit, |_| true)? {
        ReadJson::Missing => Ok(None),
        ReadJson::Good(data, ..) => Ok(Some(data)),
        ReadJson::Corrupt(..) => {
            set_aside(path)?;
            crate::log::add(format!("store: set a damaged {name} aside"));
            notify(&format!("The file with {} was damaged, so Progravity started without it. It is kept in Progravity's data folder.", contents(name)));
            Ok(None)
        }
    }
}

pub fn decode_json<T: DeserializeOwned>(file: impl Read, name: &str) -> Result<T, String> {
    serde_json::from_reader(file).map_err(|e| match e.io_error_kind() {
        Some(kind) => unreadable(name, kind.into()),
        None => corrupt(name),
    })
}

pub(super) fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.last-good")
}

/// Where a save puts a second name for the old file while it replaces it ([`Target::Keeping`]).
pub(super) fn backup_stage(path: &Path) -> PathBuf {
    path.with_extension("json.last-good.tmp")
}

/// Remove what a save that a crash or a power cut ended left beside a store file. Until then the file
/// may have two names, which every reader refuses.
pub(crate) fn clear_backup_stage(path: &Path) -> io::Result<()> {
    match while_held(|| std::fs::remove_file(backup_stage(path))) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

pub fn load_critical<T: DeserializeOwned>(path: &Path, valid: impl Fn(&T) -> bool) -> Result<Option<T>, String> {
    let mut io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    clear_backup_stage(path).map_err(|e| unreadable(name, e))?;
    match read_json(path, name, u64::MAX, &valid)? {
        ReadJson::Missing => Ok(None),
        ReadJson::Good(data, bytes, guard) => {
            if let Ok(known) = Known::new(content_hash(&bytes), &guard) { json_io_put(&mut io, path.into(), known); }
            match backup_path(path).symlink_metadata() {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    write_atomic_with(&backup_path(path), &bytes, Target::New).map_err(|e| save_error(name, e))?;
                }
                Err(e) => return Err(unreadable(&format!("{name} backup"), e)),
                Ok(_) => {}
            }
            Ok(Some(data))
        }
        ReadJson::Corrupt(bad, guard) => {
            let ReadJson::Good(data, bytes, _backup_guard) = read_json(&backup_path(path), &format!("{name} backup"), u64::MAX, valid)? else {
                return Err(corrupt(name));
            };
            let aside = set_aside_path(path);
            // Keep the original intact if writing either the preserved copy or restoration fails.
            write_atomic_with(&aside, &bad, Target::New)
                .and_then(|()| write_atomic_with(path, &bytes, Target::Existing(guard)))
                .map_err(|_| format!("{name} is corrupt and its backup could not be restored. Check free space and file permissions, then restart."))?;
            say_restored(name, "damaged", " The damaged file is kept in Progravity's data folder.");
            Ok(Some(data))
        }
    }
}

/// Chats only: a missing file beside its last good copy is no first run. Something took it (antivirus,
/// a cleaner), and the next save would replace that copy, the last one there is.
pub(super) fn restore_missing<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
    let _io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    let backup = backup_path(path);
    match read_json(&backup, &format!("{name} backup"), u64::MAX, |_| true)? {
        ReadJson::Missing => Ok(None),
        ReadJson::Good(data, bytes, _guard) => {
            write_atomic_with(path, &bytes, Target::New).map_err(|e| save_error(name, e))?;
            say_restored(name, "missing", "");
            Ok(Some(data))
        }
        ReadJson::Corrupt(_, guard) => {
            drop(guard);
            put_in_place(&backup, &set_aside_path(path), true).map_err(|e| save_error(name, e))?;
            notify(&format!("The file with {} is missing and its last good copy is damaged. That copy is kept in Progravity's data folder.", contents(name)));
            Ok(None)
        }
    }
}

/// Where a damaged store file goes: beside it, never replaced and never removed by the app.
pub(super) fn set_aside_path(path: &Path) -> PathBuf {
    path.with_extension(format!("json.bad-{}-{}", now(), new_id()))
}

/// Rename a store file and its last good copy out of the way, so the next start uses defaults. Nothing
/// is deleted: a copy that cannot be read here may still be read elsewhere.
pub(crate) fn set_aside(path: &Path) -> Result<(), String> {
    let _io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    let aside = set_aside_path(path);
    let mut backup_aside = aside.clone().into_os_string();
    backup_aside.push(".last-good");
    // The backup goes first: with the main file still there, a failure changes nothing for the next start.
    for (from, to) in [(backup_path(path), PathBuf::from(backup_aside)), (path.to_path_buf(), aside)] {
        match put_in_place(&from, &to, true) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(save_error(name, e)),
            _ => {}
        }
    }
    Ok(())
}

/// What a store file holds, in the user's words.
pub(super) fn contents(name: &str) -> &'static str {
    match name {
        "chats.json" => "your chats",
        "projects.json" => "your projects",
        "settings.json" => "your settings",
        "connection.json" => "the connection",
        "agents.json" => "the history of subagents",
        "schedules.json" => "your schedules",
        "notebooks.json" => "the list of your Gemini notebooks",
        _ => "saved state",
    }
}

pub(super) fn say_restored(name: &str, was: &str, more: &str) {
    crate::log::add_event(
        format!("store: restored {name} from its last good copy ({was})"),
        crate::log::Event::Code(crate::log::Code::StoreRestored),
    );
    notify(&format!("The file with {} was {was}, so Progravity restored its last good copy. The newest change may be missing.{more}", contents(name)));
}

pub fn save_critical<T: Serialize + DeserializeOwned>(
    path: &Path, value: &T, valid: impl Fn(&T) -> bool,
) -> Result<(), String> {
    save_critical_with_backup(path, value, valid, false)
}

/// A credential removal uses the same new state for both files so recovery cannot restore it.
pub fn save_critical_with_backup<T: Serialize + DeserializeOwned>(
    path: &Path, value: &T, valid: impl Fn(&T) -> bool, replace_backup: bool,
) -> Result<(), String> {
    save_as::<T>(path, value, valid, replace_backup)
}

/// Save `value`, which reads back as a `T`.
pub(super) fn save_as<T: DeserializeOwned>(path: &Path, value: &impl Serialize, valid: impl Fn(&T) -> bool, replace_backup: bool) -> Result<(), String> {
    let mut io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    let result = (|| {
        let bytes = serde_json::to_vec(value).map_err(|_| format!("{name} could not be encoded."))?;
        let hash = content_hash(&bytes);
        let backup = backup_path(path);
        clear_backup_stage(path).map_err(|e| save_error(name, e))?;
        // The file is read and checked again only when something else changed it since.
        let known = io.get(path).and_then(|known| Some((known.hash == hash, known.open(path)?)));
        let (same, previous) = match known {
            Some((same, guard)) => (same, Some(guard)),
            None => match read_json(path, name, u64::MAX, valid)? {
                ReadJson::Missing => (false, None),
                ReadJson::Good(_, previous, guard) => (previous == bytes, Some(guard)),
                ReadJson::Corrupt(..) => return Err(corrupt(name)),
            },
        };
        if same && !replace_backup && backup.is_file() {
            if let Some(Ok(known)) = previous.map(|guard| Known::new(hash, &guard)) { json_io_put(&mut io, path.into(), known); }
            return Ok(());
        }
        match previous {
            // The good version that is replaced becomes the backup.
            Some(guard) if !replace_backup => write_atomic_with(path, &bytes, Target::Keeping(guard, backup)),
            // A missing main file always means first run, even if an interrupted first save left a backup.
            previous => write_atomic(&backup, &bytes)
                .and_then(|()| write_atomic_with(path, &bytes, previous.map_or(Target::New, Target::Existing))),
        }.map_err(|e| save_error(name, e))?;
        match open_json(path).and_then(|file| Known::new(hash, &file)) {
            Ok(known) => { json_io_put(&mut io, path.into(), known); }
            Err(_) => { io.remove(path); }
        }
        Ok(())
    })();
    if let Err(error) = &result { report_error(error); }
    result
}

pub fn save_json<T: DeserializeOwned>(path: &Path, bytes: &[u8], limit: u64) -> Result<(), String> {
    let mut io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    let hash = content_hash(bytes);
    let result = (|| {
        // Reuse the cached handle/hash when unchanged by another process, avoiding a full
        // read + JSON parse of large files like agents.json on every write.
        let target = match io.get(path).and_then(|known| Some((known.hash == hash, known.open(path)?))) {
            Some((true, _)) => return Ok(()),
            Some((false, guard)) => Target::Existing(guard),
            None => match read_json::<T>(path, name, limit, |_| true)? {
                ReadJson::Missing => Target::New,
                ReadJson::Good(_, previous, guard) if previous == bytes => {
                    if let Ok(known) = Known::new(hash, &guard) {
                        json_io_put(&mut io, path.into(), known);
                    }
                    return Ok(());
                }
                ReadJson::Good(_, _, guard) => Target::Existing(guard),
                ReadJson::Corrupt(..) => return Err(corrupt(name)),
            },
        };
        write_atomic_with(path, bytes, target).map_err(|e| save_error(name, e))?;
        match while_held(|| open_json(path)).and_then(|file| Known::new(hash, &file)) {
            Ok(known) => {
                json_io_put(&mut io, path.into(), known);
            }
            Err(_) => { io.remove(path); }
        }
        Ok(())
    })();
    if let Err(error) = &result { report_error(error); }
    result
}

pub(super) fn save_error(name: &str, error: io::Error) -> String {
    let detail = error.raw_os_error().map_or_else(|| error.kind().to_string(), |code| format!("Windows error {code}"));
    format!("Could not save {name} ({detail}). Check free space and file access, then try again.")
}

pub fn report_error(error: &str) {
    crate::log::add_event(
        format!("store: {error}"),
        crate::log::Event::Code(crate::log::Code::StoreSaveFailed),
    );
    notify(error);
}

/// Notices from before the UI listened: what went wrong with a file at the start. None once it listens.
pub(super) static EARLY: Mutex<Option<Vec<String>>> = Mutex::new(Some(Vec::new()));

/// Show the user a line about their saved data (the UI's notice).
pub(crate) fn notify(text: &str) {
    use tauri::Emitter;
    #[cfg(test)]
    NOTICES.with_borrow_mut(|n| n.push(text.to_owned()));
    if let Some(early) = EARLY.lock().unwrap().as_mut() { early.push(text.to_owned()); return; }
    if let Some(app) = crate::chat::app() { let _ = app.emit_to("main", "store-error", text); }
}

/// Call after subscribing to store-error, so what happened while the app started is shown too.
#[tauri::command]
pub fn store_notices(webview: tauri::Webview) -> Result<Vec<String>, String> {
    crate::attach::main_only(&webview)?;
    Ok(EARLY.lock().unwrap().take().unwrap_or_default())
}

#[cfg(test)]
thread_local!(pub(super) static NOTICES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });

pub(super) enum Target {
    Unchecked,
    New,
    Existing(std::fs::File),
    /// Like `Existing`; the file that is replaced stays under this backup's name.
    Keeping(std::fs::File, PathBuf),
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, Target::Unchecked)
}

pub(super) fn write_atomic_with(path: &Path, bytes: &[u8], target: Target) -> io::Result<()> {
    use std::io::Write;
    if refused(path) { return Err(io::ErrorKind::PermissionDenied.into()); }
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = if matches!(path.extension().and_then(std::ffi::OsStr::to_str), Some("json" | "png")) {
        path.with_extension("tmp")
    } else {
        let mut stage = path.as_os_str().to_os_string();
        stage.push(".tmp");
        PathBuf::from(stage)
    };
    // Calls writing a given store are serialized. An interrupted save left only this stage.
    match while_held(|| std::fs::remove_file(&tmp)) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut file = while_held(|| std::fs::File::create_new(&tmp))?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| {
        let new = matches!(target, Target::New);
        let mut keep = None;
        if let Target::Existing(file) | Target::Keeping(file, _) = &target {
            crate::tools::check_file_handle(&path.canonicalize()?, file)?;
        }
        if let Target::Keeping(_, backup) = &target {
            let stage = backup_stage(path);
            second_name(path, &stage)?;
            keep = Some((stage, backup.clone()));
        }
        // The open handle held out writers until the stage was synced. Windows requires it to close
        // just before the file is replaced, even with share-delete.
        drop(target);
        let replaced = put_in_place(&tmp, path, new);
        if let Some((stage, backup)) = keep {
            match &replaced {
                // The save itself is done: an older backup is no reason to undo it.
                Ok(()) => if let Err(e) = put_in_place(&stage, &backup, false) {
                    crate::log::add(format!("store: {} keeps an older last good copy ({e})", store_name(path)));
                },
                Err(_) => { let _ = while_held(|| std::fs::remove_file(&stage)); }
            }
        }
        replaced
    });
    if result.is_err() { let _ = std::fs::remove_file(tmp); }
    result
}

/// Give the file at `path` the name `to` as well, so replacing `path` leaves the old file there. A
/// disk without hard links gets a copy.
pub(super) fn second_name(path: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(path, to).or_else(|_| copy_whole(path, to))
}

pub(super) fn copy_whole(path: &Path, to: &Path) -> io::Result<()> {
    std::fs::copy(path, to)?;
    std::fs::File::options().write(true).open(to)?.sync_all()
}

/// Rename a finished stage to its place. With `new` a file that is already there stays, and it fails.
pub(crate) fn put_in_place(stage: &Path, path: &Path, new: bool) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows::{core::HSTRING, Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH}};
        let flags = if new { MOVEFILE_WRITE_THROUGH } else { MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH };
        while_held(|| unsafe { MoveFileExW(&HSTRING::from(stage.as_os_str()), &HSTRING::from(path.as_os_str()), flags) }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff)))
    }
    #[cfg(not(windows))]
    {
        if !new { return std::fs::rename(stage, path); }
        std::fs::hard_link(stage, path)?;
        let _ = std::fs::remove_file(stage);
        Ok(())
    }
}
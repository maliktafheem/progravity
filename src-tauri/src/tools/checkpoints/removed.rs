//! Recovery copies for files removed by Undo or code rewind.
use super::{id_ok, FILES, MAX_UNDO_BYTES, SHARE_EDIT};
use crate::{
    chat,
    log::{self, Code, Event},
    store, tools,
};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    io::{self, Read, Write},
    path::{Path, PathBuf},
    sync::{Mutex, MutexGuard},
};

const RETENTION_MS: u64 = 30 * 24 * 60 * 60 * 1_000;
const MAX_RECORD_BYTES: u64 = 128 * 1024;
// The project file policy reserves this prefix, so the payload name cannot collide.
const METADATA: &str = ".progravity-edit-record.json";
static LOCK: Mutex<()> = Mutex::new(());

pub(crate) fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap()
}

#[derive(Clone, Copy)]
pub(super) struct Owner<'a> {
    pub data: &'a Path,
    pub chat: &'a str,
    pub reply: &'a str,
}

#[derive(Deserialize, Serialize)]
pub struct RemovedFile {
    id: String,
    chat: String,
    reply: String,
    path: PathBuf,
    size: usize,
    sha256: String,
    removed_at: u64,
}

#[derive(Deserialize, Serialize)]
struct Record {
    #[serde(flatten)]
    file: RemovedFile,
    workspace: PathBuf,
    workspace_identity: (u64, u64, u64),
}

#[cfg(windows)]
fn workspace_identity(root: &Path) -> io::Result<(u64, u64, u64)> {
    use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{
            GetFileInformationByHandle, FILE_FLAG_BACKUP_SEMANTICS, FILE_READ_ATTRIBUTES,
        },
    };
    let folder = fs::File::options()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(root)?;
    let mut info = Default::default();
    unsafe { GetFileInformationByHandle(HANDLE(folder.as_raw_handle()), &mut info) }
        .map_err(io::Error::other)?;
    let index = u64::from(info.nFileIndexHigh) << 32 | u64::from(info.nFileIndexLow);
    let created = u64::from(info.ftCreationTime.dwHighDateTime) << 32
        | u64::from(info.ftCreationTime.dwLowDateTime);
    Ok((u64::from(info.dwVolumeSerialNumber), index, created))
}

#[cfg(not(windows))]
fn workspace_identity(root: &Path) -> io::Result<(u64, u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::metadata(root)?;
    Ok((meta.dev(), meta.ino(), 0))
}

fn plain_dir(path: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            tools::check_link(path, &meta)?;
            if !meta.is_dir() {
                return Err(io::Error::other("Expected a recovery folder."));
            }
            Ok(true)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

fn storage(data: &Path) -> io::Result<PathBuf> {
    plain_dir(data)?;
    let dir = data.canonicalize()?.join("removed");
    plain_dir(&dir)?;
    Ok(dir)
}

fn chat_dir(data: &Path, chat: &str) -> io::Result<PathBuf> {
    if !id_ok(chat) {
        return Err(io::Error::other("Invalid chat identifier."));
    }
    let dir = storage(data)?.join(chat);
    plain_dir(&dir)?;
    Ok(dir)
}

fn digest(bytes: &[u8]) -> String {
    super::hash(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn payload(dir: &Path, path: &Path) -> Result<PathBuf, String> {
    tools::check_rel(path, false)?;
    Ok(dir.join(path.file_name().ok_or("The removed file has no name.")?))
}

fn write_synced(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = fs::File::create_new(path)?;
    tools::check_file_handle(path, &file)?;
    file.write_all(bytes)?;
    file.sync_all()
}

fn publish(stage: &Path, final_dir: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows::{
            core::HSTRING,
            Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_WRITE_THROUGH},
        };
        unsafe {
            MoveFileExW(
                &HSTRING::from(stage.as_os_str()),
                &HSTRING::from(final_dir.as_os_str()),
                MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(io::Error::other)
    }
    #[cfg(not(windows))]
    fs::rename(stage, final_dir)
}

pub(super) fn keep(
    owner: Owner<'_>,
    root: &Path,
    path: &Path,
    bytes: &[u8],
    delete: impl FnOnce() -> Result<(), String>,
) -> Result<String, String> {
    let _lock = lock();
    if !store::chat_exists(owner.chat) {
        return Err("The chat was deleted before a recovery copy could be kept.".into());
    }
    let (id, kept) = save(owner, root, path, bytes).map_err(|error| {
        format!("Could not keep a recovery copy. The file was left in place. {error}")
    })?;
    if let Err(error) = delete() {
        cleanup(&kept, "discarding a copy after removal failed", None);
        return Err(error);
    }
    Ok(id)
}

fn save(
    owner: Owner<'_>,
    root: &Path,
    path: &Path,
    bytes: &[u8],
) -> Result<(String, PathBuf), String> {
    let err = |error: io::Error| error.to_string();
    let dir = chat_dir(owner.data, owner.chat).map_err(err)?;
    let id = store::new_id();
    let stage = dir.join(format!(".pending-{id}"));
    let kept = dir.join(&id);
    let destination = payload(&stage, path)?;
    let record = Record {
        file: RemovedFile {
            id: id.clone(),
            chat: owner.chat.into(),
            reply: owner.reply.into(),
            path: path.into(),
            size: bytes.len(),
            sha256: digest(bytes),
            removed_at: store::now(),
        },
        workspace: root.into(),
        workspace_identity: workspace_identity(root).map_err(err)?,
    };
    let record = serde_json::to_vec(&record).map_err(|error| error.to_string())?;
    fs::create_dir_all(&dir).map_err(err)?;
    fs::create_dir(&stage).map_err(err)?;
    let result = write_synced(&destination, bytes)
        .and_then(|()| write_synced(&stage.join(METADATA), &record))
        .and_then(|()| publish(&stage, &kept));
    if result.is_err() {
        cleanup(&stage, "discarding an incomplete copy", None);
    }
    result.map_err(err)?;
    Ok((id, kept))
}

fn read_record(dir: &Path, chat: &str, id: &str) -> Result<Record, String> {
    if !plain_dir(dir).map_err(|e| e.to_string())? {
        return Err("This removed file is no longer available.".into());
    }
    let meta = dir.join(METADATA);
    let (file, size) = tools::open_plain_file(&meta, SHARE_EDIT)?;
    if size.len() > MAX_RECORD_BYTES {
        return Err("The recovery record is too large.".into());
    }
    let record: Record = store::decode_json(file.take(MAX_RECORD_BYTES), "removed file record")?;
    if record.file.chat != chat || record.file.id != id || record.file.size > MAX_UNDO_BYTES {
        return Err("Invalid removed file record.".into());
    }
    Ok(record)
}

fn entries(path: &Path) -> io::Result<Vec<fs::DirEntry>> {
    if !plain_dir(path)? {
        return Ok(Vec::new());
    }
    fs::read_dir(path)?.collect()
}

fn list(data: &Path, chat: &str) -> Result<Vec<RemovedFile>, String> {
    let dir = chat_dir(data, chat).map_err(|e| e.to_string())?;
    let mut records = Vec::new();
    for entry in entries(&dir).map_err(|e| e.to_string())? {
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| id_ok(id)) else {
            continue;
        };
        match read_record(&entry.path(), chat, id) {
            Ok(record) => records.push(record.file),
            Err(_) => crate::log::add("removed files: could not read a recovery record".into()),
        }
    }
    records.sort_unstable_by(|a, b| {
        b.removed_at
            .cmp(&a.removed_at)
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(records)
}

/// Where the file of a record belongs: in the chat's own folder, or in the other folder of its project that its path names.
fn place<'a>(record: &'a Record, project: &str, root: &Path) -> Result<(&'a Path, crate::agent_files::ProjectIgnores), String> {
    if record.workspace == root { return Ok((&record.file.path, crate::agent_files::ProjectIgnores::new(root))); }
    let rel = record.file.path.to_str().and_then(tools::other_path).filter(|_| super::other_folder(project, &record.workspace));
    Ok((Path::new(rel.ok_or(ELSEWHERE)?), crate::agent_files::ProjectIgnores::for_context(&record.workspace)?))
}
const ELSEWHERE: &str = "This removed file belongs to a different workspace.";

fn restore(
    data: &Path,
    chat: &str,
    id: &str,
    project: &str,
    root: &Path,
    before_change: impl FnOnce() -> Result<(), String>,
) -> Result<PathBuf, String> {
    if !id_ok(id) {
        return Err("Invalid removed file identifier.".into());
    }
    let dir = chat_dir(data, chat).map_err(|e| e.to_string())?.join(id);
    let record = read_record(&dir, chat, id)?;
    let (rel, ignores) = place(&record, project, root)?;
    let root = record.workspace.as_path();
    if workspace_identity(root).map_err(|e| e.to_string())? != record.workspace_identity { return Err(ELSEWHERE.into()); }
    let destination = tools::resolve_at(root, rel, true)?;
    ignores.check(&destination, false)?;
    match fs::symlink_metadata(&destination) {
        Ok(_) => return Err("A file or folder already exists at the restore path.".into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.to_string()),
    }
    let (file, meta) = tools::open_plain_file(&payload(&dir, &record.file.path)?, SHARE_EDIT)?;
    if meta.len() != record.file.size as u64 {
        return Err("The retained copy's size does not match its record.".into());
    }
    let mut bytes = Vec::new();
    file.take(record.file.size as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() != record.file.size || digest(&bytes) != record.file.sha256 {
        return Err("The retained copy does not match its record.".into());
    }
    before_change()?;
    tools::make_parents(root, destination.parent().ok_or("File has no parent.")?)?;
    if tools::resolve_at(root, rel, true)? != destination {
        return Err("The restore path changed.".into());
    }
    tools::commit_new(&destination, &bytes)?;
    tools::forget_file_version(&destination);
    if !cleanup(&dir, "retiring a restored copy", None) {
        return Err("The file was restored, but its recovery copy could not be removed.".into());
    }
    Ok(record.file.path)
}

fn cleanup(path: &Path, reason: &str, event: Option<Code>) -> bool {
    match fs::remove_dir_all(path) {
        Ok(()) => {
            if let Some(code) = event {
                log::add_event(format!("removed files: {reason}"), Event::Code(code));
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => true,
        Err(_) => {
            log::add_event(
                format!("removed files: cleanup failed while {reason}"),
                Event::Code(Code::RemovedCleanupFailed),
            );
            false
        }
    }
}

pub(crate) fn remove_chat(data: &Path, chat: &str) {
    match chat_dir(data, chat) {
        Ok(dir) => {
            cleanup(
                &dir,
                "cleaning up a deleted chat",
                Some(Code::RemovedChatCleaned),
            );
        }
        Err(_) => log::add_event(
            "removed files: could not access a deleted chat's recovery folder".into(),
            Event::Code(Code::RemovedCleanupFailed),
        ),
    }
}

fn sweep(data: &Path, now: u64) -> io::Result<()> {
    for owner in entries(&storage(data)?)? {
        let name = owner.file_name();
        let Some(chat) = name.to_str().filter(|id| id_ok(id)) else {
            continue;
        };
        let dir = owner.path();
        if !plain_dir(&dir)? {
            continue;
        }
        if !store::leavings_kept(chat) {
            cleanup(
                &dir,
                "cleaning up a deleted chat",
                Some(Code::RemovedChatCleaned),
            );
            continue;
        }
        for entry in entries(&dir)? {
            let name = entry.file_name();
            let Some(id) = name.to_str() else { continue };
            let path = entry.path();
            if !entry.file_type()?.is_dir() || !plain_dir(&path)? {
                continue;
            }
            if id.strip_prefix(".pending-").is_some_and(id_ok) {
                cleanup(&path, "discarding an incomplete copy", None);
            } else if id_ok(id)
                && read_record(&path, chat, id)
                    .is_ok_and(|record| now.saturating_sub(record.file.removed_at) >= RETENTION_MS)
            {
                cleanup(
                    &path,
                    "expiring a 30-day-old copy",
                    Some(Code::RemovedCopyExpired),
                );
            }
        }
    }
    Ok(())
}

pub(crate) fn startup_sweep() {
    let _lock = lock();
    if store::data_dir().is_ok_and(|data| sweep(&data, store::now()).is_err()) {
        log::add_event(
            "removed files: startup cleanup failed".into(),
            Event::Code(Code::RemovedCleanupFailed),
        );
    }
}

#[tauri::command]
pub async fn chat_removed_list(
    webview: tauri::Webview,
    chat: String,
) -> Result<Vec<RemovedFile>, String> {
    crate::attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _lock = lock();
        if store::chat_harness(&chat).is_some() || !store::chat_exists(&chat) {
            return Err("That chat no longer exists.".into());
        }
        list(&store::data_dir()?, &chat)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
pub async fn chat_restore_removed(
    webview: tauri::Webview,
    chat: String,
    id: String,
) -> Result<PathBuf, String> {
    crate::attach::main_only(&webview)?;
    put_back(chat, id).await
}

/// The command above, without its window check.
pub(crate) async fn put_back(chat: String, id: String) -> Result<PathBuf, String> {
    if store::chat_harness(&chat).is_some() {
        return Err("That chat no longer exists.".into());
    }
    tauri::async_runtime::spawn_blocking(move || {
        let _files = FILES.blocking_lock();
        let project = store::chat_project(&chat).ok_or("That chat no longer exists.")?;
        chat::while_idle(
            |_, active| active == project,
            "Wait for the project's running replies before restoring this file.",
            || {
                if chat::workspace_mutating(&project) {
                    return Err(
                        "Wait for the Git worktree operation before restoring this file.".into(),
                    );
                }
                let _lock = lock();
                let root = crate::files::workspace_root(&project, Some(&chat))?;
                let (_, owner) = store::workspace(&project, Some(&chat))?;
                let data = store::data_dir()?;
                let file = list(&data, &chat)?.into_iter().find(|file| file.id == id);
                let kept = read_record(&chat_dir(&data, &chat).map_err(|e| e.to_string())?.join(&id), &chat, &id).ok();
                let at = kept.as_ref().and_then(|record| Some(record.workspace.join(place(record, &project, &root).ok()?.0)));
                let there = |_: &RemovedFile| at.as_ref().is_some_and(|at| at.exists());
                let was_gone = file.as_ref().is_some_and(|file| !there(file));
                let restored = restore(&data, &chat, &id, &project, &root, || {
                    crate::checks::invalidate_workspace(&project, owner.as_deref())
                });
                // Also when only the copy could not be cleared away: the file itself is back.
                if let Some(file) = file.filter(|file| was_gone && there(file)) {
                    super::unmark_undone(&chat, &file.path, &file.reply);
                }
                restored
            },
        )?
    })
    .await
    .map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places<'a>(project: &'a str, root: &'a Path) -> super::super::Places<'a> {
        super::super::Places { project, root, ignores: crate::agent_files::ProjectIgnores::new(root) }
    }

    /// A new image Gemini saved is often over the 2 MB a text write may have (4.6 MB live,
    /// 2026-12-15): Undo still removes it with a copy, and Put back returns the same bytes.
    #[test]
    fn undo_removes_and_puts_back_a_new_file_over_two_megabytes() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let fixture = crate::test_dir::test_dir();
        let data = fixture.path();
        let workspace = data.join("project");
        fs::create_dir(&workspace).unwrap();
        let root = workspace.canonicalize().unwrap();
        store::load(data.join("chats.json")).unwrap();
        let project = store::add_project(workspace.to_string_lossy().into_owned());
        let chat = store::start_turn_for_account(None, &[], None, &project.id, "Big image", [
            store::Message { role: "user".into(), ..Default::default() },
            store::Message { role: "gemini".into(), id: "reply".into(), ..Default::default() },
        ], (None, crate::accounts::DEFAULT, None)).unwrap();
        let owner = Owner { data, chat: &chat, reply: "reply" };
        let bytes: Vec<u8> = (0..3 * 1024 * 1024).map(|i| (i % 251) as u8).collect();
        let path = root.join("hero.png");
        fs::write(&path, &bytes).unwrap();
        let change = super::super::Change { path: "hero.png".into(), folder: None, original: None, original_b64: None, previous: None, intended: super::super::hash(&bytes), mixed: false, deleted: false };
        let result = serde_json::to_value(super::super::undo_file(&places(&project.id, &root),
            change, false, owner, || Ok(()))).unwrap();
        assert_eq!(result["status"], "removed", "{result}");
        assert!(!path.exists());
        let id = result["kept"].as_str().unwrap();
        assert_eq!(restore(data, &chat, id, &project.id, &root, || Ok(())).unwrap(), Path::new("hero.png"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn undo_keeps_the_exact_bytes_until_restore_expiry_or_chat_deletion() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        let data = fixture.path();
        let workspace = data.join("project");
        fs::create_dir(&workspace).unwrap();
        let root = workspace.canonicalize().unwrap();
        store::load(data.join("chats.json")).unwrap();
        let project = store::add_project(workspace.to_string_lossy().into_owned());
        let chat = store::start_turn_for_account(
            None,
            &[],
            None,
            &project.id,
            "Removed files",
            [
                store::Message {
                    role: "user".into(),
                    ..Default::default()
                },
                store::Message {
                    role: "gemini".into(),
                    id: "reply".into(),
                    ..Default::default()
                },
            ],
            (None, crate::accounts::DEFAULT, None),
        )
        .unwrap();
        let owner = Owner {
            data,
            chat: &chat,
            reply: "reply",
        };
        let places = places(&project.id, &root);
        let path = root.join("new.txt");
        let bytes = b"outside edit\r\n\xff\0";
        let undo = || {
            super::super::undo_file(
                &places,
                super::super::Change {
                    path: "new.txt".into(),
                    folder: None,
                    original: None,
                    original_b64: None,
                    previous: None,
                    intended: super::super::hash(bytes),
                    mixed: false,
                    deleted: false,
                },
                false,
                owner,
                || Ok(()),
            )
        };
        let recover = |id, root: &Path| restore(data, &chat, id, &project.id, root, || Ok(()));
        fs::write(&path, bytes).unwrap();
        fs::write(data.join("removed"), b"blocked storage").unwrap();
        let error = serde_json::to_value(undo()).unwrap();
        assert_eq!(error["status"], "error");
        assert!(error["error"]
            .as_str()
            .unwrap()
            .contains("Could not keep a recovery copy"));
        assert!(error.get("kept").is_none());
        assert_eq!(fs::read(&path).unwrap(), bytes);
        fs::remove_file(data.join("removed")).unwrap();

        let result = serde_json::to_value(undo()).unwrap();
        let id = result["kept"].as_str().unwrap();
        assert_eq!(
            result,
            serde_json::json!({"path": "new.txt", "status": "removed", "kept": id})
        );
        let dir = chat_dir(data, &chat).unwrap();
        assert!(!path.exists());
        assert_eq!(fs::read(dir.join(id).join("new.txt")).unwrap(), bytes);
        let records = list(data, &chat).unwrap();
        assert_eq!(records.len(), 1);
        assert_eq!((&*records[0].id, &*records[0].reply), (id, "reply"));
        assert_eq!(records[0].size, bytes.len());
        assert_eq!(records[0].sha256, digest(bytes));
        assert!(recover(id, data)
            .unwrap_err()
            .contains("different workspace"));
        let moved = data.join("original-project");
        fs::rename(&workspace, &moved).unwrap();
        fs::create_dir(&workspace).unwrap();
        assert!(recover(id, &root)
            .unwrap_err()
            .contains("different workspace"));
        fs::remove_dir(&workspace).unwrap();
        fs::rename(&moved, &workspace).unwrap();

        fs::write(&path, b"an existing file").unwrap();
        assert!(recover(id, &root).unwrap_err().contains("already exists"));
        assert_eq!(fs::read(&path).unwrap(), b"an existing file");
        fs::remove_file(&path).unwrap();
        let outside = data.join("outside.txt");
        fs::write(&outside, b"outside").unwrap();
        fs::hard_link(&outside, &path).unwrap();
        assert!(recover(id, &root).is_err());
        assert_eq!(fs::read(&outside).unwrap(), b"outside");
        fs::remove_file(&path).unwrap();
        assert_eq!(recover(id, &root).unwrap(), Path::new("new.txt"));
        assert_eq!(fs::read(&path).unwrap(), bytes);
        assert!(!dir.join(id).exists());
        // Task 35 (b): a second Put back changes nothing. The recovery copy went with the first,
        // so the app cannot tell "already back" from "expired" and says the copy is gone.
        assert_eq!(recover(id, &root).unwrap_err(), "This removed file is no longer available.");
        assert_eq!(fs::read(&path).unwrap(), bytes, "the file put back is left as it is");
        assert!(list(data, &chat).unwrap().is_empty());

        assert_eq!(undo().status, "removed");
        let record = list(data, &chat).unwrap().pop().unwrap();
        sweep(data, record.removed_at + RETENTION_MS - 1).unwrap();
        assert!(dir.join(&record.id).exists());
        sweep(data, record.removed_at + RETENTION_MS).unwrap();
        assert!(!dir.join(&record.id).exists());

        fs::write(&path, bytes).unwrap();
        assert_eq!(undo().status, "removed");
        store::delete_chat(&chat).unwrap();
        assert!(!dir.exists());
    }
}

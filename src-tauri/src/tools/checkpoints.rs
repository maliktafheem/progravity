//! Write-ahead records for file tools. The project mutation can only start after its record is saved.
use super::{FILES, MAX_UNDO_BYTES, OWNER, REPLY, SHARE_EDIT};
use crate::{chat, store};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Seek},
    path::{Path, PathBuf},
};
use tauri::Emitter;

pub(crate) mod removed;

const MAX_TURNS: usize = 50;
const MAX_BYTES: u64 = 64 * 1024 * 1024;
const FULL: &str = "The checkpoint limit was reached. No file was changed.";

#[derive(Serialize, Deserialize, Default)]
struct Checkpoint {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<PathBuf>,
    files: Vec<Change>,
}

#[derive(Serialize, Deserialize)]
struct Change {
    path: PathBuf,
    original: Option<String>,
    previous: Option<[u8; 32]>,
    intended: [u8; 32],
}

fn hash(bytes: &[u8]) -> [u8; 32] {
    Sha256::digest(bytes).into()
}

fn directory() -> Result<PathBuf, String> {
    let data = store::data_dir()?;
    let dir = data.join("checkpoints");
    for path in [&data, &dir] {
        match fs::symlink_metadata(path) {
            Ok(meta) => super::check_link(path, &meta).map_err(|e| e.to_string())?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok(dir)
}

fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

fn record_path(dir: &Path, chat: &str, reply: &str) -> Result<PathBuf, String> {
    if !id_ok(chat) || !id_ok(reply) {
        return Err("Invalid checkpoint identifier.".into());
    }
    Ok(dir.join(format!("{chat}-{reply}.json")))
}

fn read(path: &Path) -> Result<Option<Checkpoint>, String> {
    match fs::symlink_metadata(path) {
        Ok(meta) => super::check_link(path, &meta).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    }
    let path = match path.canonicalize() {
        Ok(p) if p.file_name() == path.file_name() => p,
        Ok(_) => return Err("Invalid checkpoint path.".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let (file, meta) = super::open_plain_file(&path, SHARE_EDIT)?;
    if meta.len() > MAX_BYTES {
        return Err(FULL.into());
    }
    store::decode_json(std::io::BufReader::new(file), "Edit checkpoint").map(Some)
}

fn records(dir: &Path) -> std::io::Result<Vec<fs::DirEntry>> {
    match fs::read_dir(dir) {
        Ok(entries) => entries.collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
        Err(e) => Err(e),
    }
}

fn ids(name: &str) -> Option<(&str, &str)> {
    let (chat, reply) = name.strip_suffix(".json")?.split_once('-')?;
    (id_ok(chat) && id_ok(reply)).then_some((chat, reply))
}

/// Count serialized bytes on disk. Evict complete, inactive turns, oldest last write first.
fn make_room(
    dir: &Path,
    target: &Path,
    size: u64,
    max_bytes: u64,
    max_turns: usize,
    active: impl Fn(&str) -> bool,
) -> Result<(), String> {
    if size > max_bytes {
        return Err(FULL.into());
    }
    let (mut bytes, mut turns) = (size, 1);
    let mut removable = Vec::new();
    for entry in records(dir).map_err(|e| e.to_string())? {
        let name = entry.file_name();
        let Some((_, reply)) = name.to_str().and_then(ids) else {
            continue;
        };
        let path = entry.path();
        if path == target {
            continue;
        }
        let meta = entry.metadata().map_err(|e| e.to_string())?;
        turns += 1;
        bytes = bytes.saturating_add(meta.len());
        if !active(reply) {
            removable.push((
                meta.modified().map_err(|e| e.to_string())?,
                path,
                meta.len(),
            ));
        }
    }
    let reclaimable = removable.iter().map(|(_, _, len)| len).sum::<u64>();
    if bytes.saturating_sub(reclaimable) > max_bytes || turns - removable.len() > max_turns {
        return Err(FULL.into());
    }
    removable.sort_unstable();
    for (_, path, len) in removable {
        if bytes <= max_bytes && turns <= max_turns {
            break;
        }
        fs::remove_file(path).map_err(|e| e.to_string())?;
        bytes -= len;
        turns -= 1;
    }
    Ok(())
}

fn prepare(path: &Path, workspace: Option<&Path>, rel: &Path, old: Option<&str>, new: impl AsRef<[u8]>) -> Result<Vec<u8>, String> {
    let mut record = read(path)?.unwrap_or_default();
    if record.files.is_empty() { record.workspace = workspace.map(Path::to_path_buf); }
    if record.workspace.as_deref() != workspace {
        return Err("This reply's checkpoint belongs to a different workspace.".into());
    }
    let previous = old.map(|text| hash(text.as_bytes()));
    let intended = hash(new.as_ref());
    if let Some(change) = record.files.iter_mut().find(|change| change.path == rel) {
        if previous != change.previous && previous != Some(change.intended) {
            return Err("This file changed outside this turn. No file was changed.".into());
        }
        change.previous = previous;
        change.intended = intended;
    } else {
        record.files.push(Change {
            path: rel.into(),
            original: old.map(str::to_owned),
            previous,
            intended,
        });
    }
    serde_json::to_vec(&record).map_err(|e| e.to_string())
}

pub(super) fn before_write(path: &Path, old: Option<&str>, new: impl AsRef<[u8]>) -> Result<(), String> {
    let Ok(reply) = REPLY.try_with(Clone::clone) else {
        return Ok(());
    }; // direct, unadmitted test calls
    let dir = directory()?;
    let target = OWNER.with(|chat| record_path(&dir, chat, &reply))?;
    let root = super::project_root()?;
    let rel = path
        .strip_prefix(&root)
        .map_err(|_| "Path leaves the project.")?;
    let data = prepare(&target, Some(&root), rel, old, new)?;
    make_room(
        &dir,
        &target,
        data.len() as u64,
        MAX_BYTES,
        MAX_TURNS,
        chat::reply_is_running,
    )?;
    store::write_atomic(&target, &data)
        .map_err(|e| format!("Could not save the checkpoint. No file was changed. {e}"))?;
    // A step that ran late, after an Undo of an earlier reply: this edit is there again, and Undo covers it.
    let file = shown(rel);
    OWNER.with(|chat| if store::read_chat(chat, |c| c.messages.iter().any(|m| m.id == reply && m.undone.contains_key(&file))) == Some(true) {
        update_undone(chat, |messages| for m in messages.iter_mut().filter(|m| m.id == reply) { m.undone.remove(&file); });
    });
    Ok(())
}

#[derive(Serialize)]
pub struct UndoFile {
    path: PathBuf,
    pub(crate) status: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) kept: Option<String>,
}

struct RestoreTarget {
    path: PathBuf,
    file: Option<fs::File>,
    current: Option<[u8; 32]>,
    known: bool,
}

fn open_restore(
    root: &Path,
    ignores: &crate::agent_files::ProjectIgnores,
    change: &Change,
) -> Result<RestoreTarget, String> {
    let path = super::resolve_at(root, &change.path, true)?;
    ignores.check(&path, false)?;
    let mut opts = fs::File::options();
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{DELETE, FILE_GENERIC_READ};
        if change.original.is_none() {
            opts.access_mode(FILE_GENERIC_READ.0 | DELETE.0)
                .share_mode(1);
        } else {
            opts.read(true).share_mode(SHARE_EDIT);
        }
    }
    #[cfg(not(windows))]
    {
        opts.read(true);
    }
    let mut file = match super::open_verified(&path, &opts) {
        Ok(file) => Some(file),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(e.to_string()),
    };
    let current = if let Some(file) = &mut file {
        let mut data = Vec::new();
        file.take(MAX_UNDO_BYTES as u64 + 1)
            .read_to_end(&mut data)
            .map_err(|e| e.to_string())?;
        (data.len() <= MAX_UNDO_BYTES).then(|| hash(&data))
    } else {
        None
    };
    // Oversize contents have an unknown hash and can never pass any hash comparison.
    let known = file.is_none() || current.is_some();
    Ok(RestoreTarget { path, file, current, known })
}

type RestoreOutcome = (&'static str, Option<String>);

fn restore(
    root: &Path,
    ignores: &crate::agent_files::ProjectIgnores,
    change: &Change,
    force: bool,
    removal: removed::Owner<'_>,
    before_change: impl FnOnce() -> Result<(), String>,
) -> Result<RestoreOutcome, String> {
    let target = open_restore(root, ignores, change)?;
    if target.known && target.current == change.original.as_ref().map(|s| hash(s.as_bytes())) {
        return Ok(("unchanged", None));
    }
    if !force && (!target.known || (target.current != change.previous && target.current != Some(change.intended))) {
        return Ok(("conflict", None));
    }
    before_change()?;
    apply_restore(root, change, target, removal)
}

fn apply_restore(
    root: &Path, change: &Change, target: RestoreTarget, removal: removed::Owner<'_>,
) -> Result<RestoreOutcome, String> {
    let RestoreTarget { path, file, current, known } = target;
    if known && current == change.original.as_ref().map(|s| hash(s.as_bytes())) {
        return Ok(("unchanged", None));
    }
    if super::resolve_at(root, &change.path, true)? != path {
        return Err("The folder of a file changed while it was put back.".into());
    }
    match (change.original.as_deref(), file) {
        (Some(original), Some(file)) => super::commit_edit(&path, &file, original)?,
        (Some(original), None) => {
            let parent = path.parent().ok_or("File has no parent.")?;
            fs::create_dir_all(parent).map_err(|e| e.to_string())?;
            let path = super::resolve_at(root, &change.path, true)?;
            super::commit_new(&path, original.as_bytes())?;
        }
        (None, Some(mut file)) => {
            if !known {
                return Err("This file exceeds the checkpoint size limit and could not be kept.".into());
            }
            super::check_file_handle(&path, &file).map_err(|e| e.to_string())?;
            file.rewind().map_err(|e| e.to_string())?;
            let mut bytes = Vec::new();
            (&mut file).take(MAX_UNDO_BYTES as u64 + 1).read_to_end(&mut bytes)
                .map_err(|e| e.to_string())?;
            if bytes.len() > MAX_UNDO_BYTES || Some(hash(&bytes)) != current {
                return Err("The file changed before its copy could be kept.".into());
            }
            let kept = removed::keep(removal, root, &change.path, &bytes, || {
                delete_verified(&path, file)
            })?;
            super::forget_file_version(&path);
            return Ok(("removed", Some(kept)));
        }
        (None, None) => return Ok(("unchanged", None)),
    }
    super::forget_file_version(&path);
    Ok(("restored", None))
}

fn delete_verified(path: &Path, file: fs::File) -> Result<(), String> {
    super::check_file_handle(path, &file).map_err(|e| e.to_string())?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::{
            Foundation::HANDLE,
            Storage::FileSystem::{
                FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO,
            },
        };
        let info = FILE_DISPOSITION_INFO { DeleteFile: true };
        unsafe {
            SetFileInformationByHandle(
                HANDLE(file.as_raw_handle()),
                FileDispositionInfo,
                (&raw const info).cast(),
                size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        }
        .map_err(|e| e.to_string())?;
    }
    #[cfg(not(windows))]
    {
        drop(file);
        fs::remove_file(path).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// A changed file's path as `Message::undone` keeps it.
fn shown(path: &Path) -> String { path.to_string_lossy().replace('\\', "/") }

/// Files (each with the reply whose undo record put it back) are as they were before `from`: so the edits
/// of that reply and of every later one are gone from them. An edit undone earlier keeps its own mark.
fn mark_undone(chat: &str, from: &str, gone: &[(String, String)]) {
    if gone.is_empty() { return; }
    update_undone(chat, |messages| {
        for reply in messages.iter_mut().skip_while(|m| m.id != from).filter(|m| m.role == "gemini") {
            for (path, by) in gone { reply.undone.entry(path.clone()).or_insert_with(|| by.clone()); }
        }
    });
}

/// A file that the undo of `by` deleted is back with the text it had: the edits that undo took back count again.
fn unmark_undone(chat: &str, path: &Path, by: &str) {
    let path = shown(path);
    update_undone(chat, |messages| for reply in messages { reply.undone.retain(|file, undo| *file != path || undo != by); });
}

fn update_undone(chat: &str, change: impl FnOnce(&mut [store::Message])) {
    let saved = store::update_chat_kept(chat, |chat| {
        change(&mut chat.messages);
        Ok(chat.messages.iter().filter(|m| !m.undone.is_empty()).map(|m| (m.id.clone(), json!(m.undone))).collect::<serde_json::Map<_, _>>())
    });
    match saved {
        Ok((replies, written)) => {
            if let Err(e) = written { crate::log::add(format!("checkpoint: the undone edits were not saved yet ({e})")); }
            if let Some(app) = chat::app() { let _ = app.emit_to("main", "chat-undone", json!({ "chat": chat, "replies": replies })); }
        }
        Err(e) => crate::log::add(format!("checkpoint: the undone edits were not kept ({e})")),
    }
}

#[derive(Serialize)]
pub struct RewindTurn {
    index: usize,
    user_preview: String,
    reply_id: String,
    time: Option<u64>,
    checkpoint_files: Vec<PathBuf>,
    has_checkpoint: bool,
}

#[derive(Serialize)]
pub struct RewindPreview {
    turns: Vec<RewindTurn>,
    running: bool,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RewindMode { CodeOnly, ConversationOnly, Both, Fork }

#[derive(Serialize)]
pub struct RewindResult {
    ok: bool,
    applied: bool,
    files: Vec<UndoFile>,
    rolled_back_replies: usize,
    new_chat: Option<store::ChatSummary>,
    message: Option<String>,
    /// Queued messages the conversation rewind dropped, as (chat, queued ID).
    #[serde(skip)]
    withdrawn: Vec<(String, String)>,
}

fn turns(messages: &[store::Message]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut user = None;
    messages.iter().enumerate().filter_map(move |(index, message)| match message.role.as_str() {
        "user" => { user = Some(index); None }
        "gemini" => user.take().filter(|_| !message.id.is_empty()).map(|at| (at, index)),
        _ => None,
    })
}

fn workspace_matches(checkpoint: &Checkpoint, root: &Path, worktree: bool) -> bool {
    checkpoint.workspace.as_deref().map_or(!worktree, |saved| saved == root)
}

pub(crate) async fn read_preview(chat: String) -> Result<RewindPreview, String> {
    let _files = FILES.lock().await;
    let running = chat::chat_has_run(&chat);
    let saved = store::owner_chat(&chat).ok_or("That chat no longer exists.")?;
    let (project, worktree) = store::workspace(&saved.project, Some(&chat))?;
    let root = crate::files::workspace_root(&project.id, Some(&chat))?;
    let dir = directory()?;
    let turns = turns(&saved.messages).enumerate().map(|(index, (user, at))| {
        let reply = &saved.messages[at];
        let checkpoint = read(&record_path(&dir, &chat, &reply.id)?)?
            .filter(|checkpoint| workspace_matches(checkpoint, &root, worktree.is_some()));
        let files = checkpoint.into_iter().flat_map(|checkpoint| checkpoint.files)
            .filter(|file| super::check_rel(&file.path, false).is_ok() && !reply.undone.contains_key(&shown(&file.path))).map(|file| file.path).collect::<Vec<_>>();
        let asked = &saved.messages[user];
        // A message the app sent for background work: what the thread shows for it.
        let said = if asked.wake.is_empty() { asked.text.clone() } else { chat::wake::lines(&asked.wake) };
        let preview = said.split_whitespace().collect::<Vec<_>>().join(" ");
        Ok(RewindTurn {
            index, user_preview: preview.chars().take(160).collect(),
            reply_id: reply.id.clone(), time: saved.messages[user].time.or(reply.time),
            has_checkpoint: !files.is_empty(), checkpoint_files: files,
        })
    }).collect::<Result<Vec<_>, String>>()?;
    Ok(RewindPreview { turns, running })
}

#[tauri::command]
pub async fn chat_rewind_preview(webview: tauri::Webview, chat: String) -> Result<RewindPreview, String> {
    crate::attach::main_only(&webview)?;
    read_preview(chat).await
}

struct Rollback<'a> {
    root: &'a Path,
    dir: &'a Path,
    worktree: Option<&'a str>,
}

struct RewindTarget<'a> {
    reply: &'a str,
    inclusive: bool,
    mode: RewindMode,
    force: bool,
}

struct RestorePlan {
    journals: Vec<PathBuf>,
    ready: Vec<(Change, RestoreTarget, String)>,
}

fn preflight(
    workspace: &Rollback<'_>, owner: &str, messages: &[store::Message], force: bool,
    files: &mut Vec<UndoFile>,
) -> Result<RestorePlan, String> {
    let mut journals = Vec::new();
    let mut net = BTreeMap::<PathBuf, (Change, bool, &str)>::new();
    for msg in messages.iter().rev().filter(|m| m.role == "gemini" && !m.id.is_empty()) {
        let journal = record_path(workspace.dir, owner, &msg.id)?;
        let Some(checkpoint) = read(&journal)? else { continue };
        if !workspace_matches(&checkpoint, workspace.root, workspace.worktree.is_some()) {
            return Err("A checkpoint belongs to a different workspace.".into());
        }
        journals.push(journal);
        // What Undo already took back is not on the disk: what the file holds now came after it.
        for change in checkpoint.files.into_iter().filter(|c| !msg.undone.contains_key(&shown(&c.path))) {
            if let Some((newest, chain_broken, _)) = net.get_mut(&change.path) {
                if newest.original.as_ref().map(|text| hash(text.as_bytes())) != Some(change.intended) {
                    *chain_broken = true;
                }
                newest.original = change.original;
            } else {
                net.insert(change.path.clone(), (change, false, &msg.id));
            }
        }
    }
    let ignores = crate::agent_files::ProjectIgnores::new(workspace.root);
    let mut ready = Vec::new();
    for (_, (change, chain_broken, reply)) in net {
        let path = if super::check_rel(&change.path, false).is_ok() { change.path.clone() }
            else { PathBuf::from("[protected path]") };
        let (status, error) = match open_restore(workspace.root, &ignores, &change) {
            Ok(target) if !target.known => ("error", Some("This file exceeds the checkpoint size limit.".into())),
            Ok(target) if target.current == change.original.as_ref().map(|s| hash(s.as_bytes())) => {
                ready.push((change, target, reply.to_owned()));
                ("unchanged", None)
            }
            Ok(target) if !force && (chain_broken || (target.current != Some(change.intended)
                && target.current != change.previous)) => ("conflict", None),
            Ok(target) => {
                ready.push((change, target, reply.to_owned()));
                ("ready", None)
            }
            Err(_) => ("error", Some("This file failed workspace, link, or access checks.".into())),
        };
        files.push(UndoFile { path, status, error, kept: None });
    }
    if ready.len() != files.len() {
        return Err("Some files changed after Gemini edited them, or failed a safety check. Nothing was put back.".into());
    }
    Ok(RestorePlan { journals, ready })
}

type Dropped = (Vec<crate::attach::QueuedFile>, Vec<(String, String)>);

/// Rewinds the conversation; returns the queued files and messages that went with its input.
fn rewind_conversation(chat: &str, keep: usize, root: &Path) -> Result<Dropped, String> {
    let mut surviving = store::open_chat(chat)?;
    let since = surviving.messages[keep..].iter().filter_map(|m| m.time).min();
    surviving.messages.truncate(keep);
    surviving.compact_notes = None;
    surviving.goal = None;
    surviving.tokens_trimmed = 0;
    let reason = chat::handoff::Reason::Rewind;
    let preamble = (!surviving.messages.is_empty()).then(|| chat::handoff::at_rewind_point(&surviving, root, reason));
    let dropped = store::update_chat_atomic(chat, |chat| {
        let files = chat.input.queued_files().cloned().collect();
        let queued = chat.input.queued_ids().map(|queued| (chat.id.clone(), queued.to_owned())).collect();
        chat.messages.truncate(keep);
        chat.pending_bangs.retain(|entry| chat.messages.iter().any(|message| {
            message.role == "bang" && message.blocks["id"] == entry.id
        }));
        if let Some(url) = chat.url.take() { chat.previous_urls.push(url); }
        chat.hollow_token = None;
        chat.hollow_reply_id = None;
        chat.hollow_turn_index = 0;
        chat.compact_snapshot = None;
        chat.snapshot_attempted = None;
        chat.compact_notes = None;
        chat.fork_tokens = preamble.as_ref().map_or(0, |_| crate::tokens::conversation(surviving.context_share().0));
        chat.fork_reason = preamble.as_ref().map(|_| reason);
        chat.fork_preamble = preamble;
        chat.fork_from_url = None;
        chat.last_page = None;
        chat.input = Default::default();
        chat.tokens_trimmed = 0;
        chat.tokens_trimmed_estimated = false;
        chat.goal = None;
        chat.updated = store::now();
        if let Some(since) = since { chat.background.retain(|command| command.since < since); }
        Ok((files, queued))
    })?;
    if let Some(since) = since { crate::shell::taken_back(chat, since); }
    chat::wake::went_back(chat);
    Ok(dropped)
}

fn rewind(workspace: &Rollback<'_>, saved: &store::Chat, target: RewindTarget<'_>) -> Result<RewindResult, String> {
    let RewindTarget { reply, inclusive, mode, force } = target;
    let root = workspace.root;
    let (user, answer) = turns(&saved.messages).find(|&(_, at)| saved.messages[at].id == reply)
        .ok_or("That point in the chat is no longer kept, so you cannot go back to it.")?;
    let keep = if inclusive { answer + 1 } else { user };
    let mut result = RewindResult { ok: false, applied: false, files: vec![], rolled_back_replies: 0,
        new_chat: None, message: None, withdrawn: vec![] };
    if mode == RewindMode::Fork {
        let mut source = saved.clone();
        source.messages.truncate(keep);
        source.goal = None;
        source.compact_notes = None;
        source.tokens_trimmed = 0;
        let preamble = chat::handoff::at_rewind_point(&source, root, chat::handoff::Reason::Rewind);
        result.new_chat = Some(chat::fork_at(&source, preamble, None)?);
        result.ok = true;
        result.applied = true;
        return Ok(result);
    }
    let mut journals = Vec::new();
    let mut gone = Vec::new();
    // Kept only when the replies stay: a conversation rewind takes them out with their edits.
    let settle = |gone: &[_]| if let Some(first) = saved.messages[keep..].iter().find(|m| m.role == "gemini") {
        mark_undone(&saved.id, &first.id, gone);
    };
    if matches!(mode, RewindMode::CodeOnly | RewindMode::Both) {
        let plan = match preflight(workspace, &saved.id, &saved.messages[keep..], force, &mut result.files) {
            Ok(plan) => plan,
            Err(error) => {
                result.message = Some(error);
                return Ok(result);
            }
        };
        journals = plan.journals;
        if !plan.ready.is_empty() { crate::checks::invalidate_workspace(&saved.project, workspace.worktree)?; }
        let data = workspace.dir.parent().ok_or("The app data folder is unavailable.")?;
        for ((change, target, reply), row) in plan.ready.into_iter().zip(&mut result.files) {
            let removal = removed::Owner { data, chat: &saved.id, reply: &reply };
            match apply_restore(root, &change, target, removal) {
                Ok((status, kept)) => {
                    row.status = status;
                    row.kept = kept;
                    if matches!(status, "restored" | "removed") {
                        result.applied = true;
                    }
                    gone.push((shown(&change.path), reply));
                }
                Err(error) => {
                    settle(&gone);
                    row.status = "error";
                    row.error = Some(error);
                    result.message = Some("Not every file could be put back, so it stopped there. The chat is as it was.".into());
                    return Ok(result);
                }
            }
        }
        if mode == RewindMode::CodeOnly { settle(&gone); }
    }
    if matches!(mode, RewindMode::ConversationOnly | RewindMode::Both) {
        match rewind_conversation(&saved.id, keep, root) {
            Ok((files, queued)) => {
                files.iter().for_each(crate::attach::QueuedFile::discard);
                result.withdrawn = queued;
            }
            Err(error) => {
                // The replies stay, without the edits that are gone from the files.
                settle(&gone);
                result.message = Some(error);
                return Ok(result);
            }
        }
        result.applied = true;
    }
    result.rolled_back_replies = journals.len();
    for journal in journals {
        if fs::remove_file(&journal).is_err() {
            result.message = Some("It went back. Some undo records it used could not be removed.".into());
        }
    }
    result.ok = true;
    Ok(result)
}

#[tauri::command]
pub async fn chat_rewind(
    app: tauri::AppHandle, webview: tauri::Webview, chat: String, reply: String,
    inclusive: bool, mode: RewindMode, force: Option<bool>,
) -> Result<RewindResult, String> {
    crate::attach::main_only(&webview)?;
    let id = chat.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _files = FILES.blocking_lock();
        let action = || {
            let saved = store::owner_chat(&chat).ok_or("That chat no longer exists.")?;
            if saved.parent.is_some() { return Err("You can go back in main chats only, not in a subagent's.".into()); }
            if mode != RewindMode::Fork && chat::workspace_mutating(&saved.project) {
                return Err("Git is still working on this chat's worktree. Go back once it is done.".into());
            }
            let root = crate::files::workspace_root(&saved.project, Some(&chat))?;
            let (_, worktree) = store::workspace(&saved.project, Some(&chat))?;
            rewind(
                &Rollback { root: &root, dir: &directory()?, worktree: worktree.as_deref() },
                &saved, RewindTarget { reply: &reply, inclusive, mode, force: force.unwrap_or(false) },
            )
        };
        if mode == RewindMode::Fork { action() } else {
            let project = store::chat_project(&chat).ok_or("That chat no longer exists.")?;
            let changes_files = matches!(mode, RewindMode::CodeOnly | RewindMode::Both);
            chat::while_idle(
                |owner, active_project| owner == chat || (changes_files && active_project == project),
                "A reply that changes these files is still running. Go back once it is done.",
                action,
            )?
        }
    }).await.map_err(|_| "Going back could not finish.")??;
    if let Some(summary) = &result.new_chat { let _ = app.emit_to("main", "chat-organized", summary); }
    if result.ok && matches!(mode, RewindMode::ConversationOnly | RewindMode::Both) {
        crate::chat::interaction::withdrawn(&app, &result.withdrawn);
        crate::chat::interaction::queue_changed(&app);
    }
    if result.applied {
        let _ = app.emit_to("main", "chat-rewound", json!({ "chat": id, "mode": mode }));
    }
    Ok(result)
}

/// Tests only: rewind the conversation and the files to before `reply`, as `chat_rewind` does.
#[cfg(test)]
pub(crate) fn go_back_for_test(chat: &str, reply: &str) -> Option<String> {
    let saved = store::owner_chat(chat).unwrap();
    let root = crate::files::workspace_root(&saved.project, Some(chat)).unwrap();
    let done = chat::while_idle(|owner, _| owner == chat, "busy", || rewind(&Rollback { root: &root, dir: &directory().unwrap(), worktree: None },
        &saved, RewindTarget { reply, inclusive: false, mode: RewindMode::Both, force: false })).unwrap().unwrap();
    assert!(done.ok && done.applied, "{:?}", done.message);
    done.message
}

/// Tests only: rewind the conversation to before `reply`, as `chat_rewind` does.
#[cfg(test)]
pub(crate) fn rewind_for_test(chat: &str, reply: &str) {
    let saved = store::owner_chat(chat).unwrap();
    let root = crate::files::workspace_root(&saved.project, Some(chat)).unwrap();
    let dir = crate::test_dir::test_dir();
    let done = chat::while_idle(|owner, _| owner == chat, "busy", || rewind(&Rollback { root: &root, dir: dir.path(), worktree: None },
        &saved, RewindTarget { reply, inclusive: false, mode: RewindMode::ConversationOnly, force: false })).unwrap().unwrap();
    assert!(done.applied);
}

#[tauri::command]
pub async fn chat_checkpoints(
    webview: tauri::Webview,
    chat: String,
) -> Result<Vec<String>, String> {
    crate::attach::main_only(&webview)?;
    if store::chat_harness(&chat).is_some() || store::chat_project(&chat).is_none() {
        return Err("That chat no longer exists.".into());
    }
    let _files = FILES.lock().await;
    let mut replies: Vec<_> = records(&directory()?)
        .map_err(|e| e.to_string())?
        .into_iter()
        .filter_map(|e| {
            let name = e.file_name();
            let (owner, reply) = ids(name.to_str()?)?;
            (owner == chat).then(|| reply.to_string())
        })
        .collect();
    replies.sort_unstable();
    Ok(replies)
}

#[tauri::command]
pub async fn chat_undo_edits(
    webview: tauri::Webview,
    chat: String,
    reply: String,
    replace: Option<Vec<PathBuf>>,
) -> Result<Vec<UndoFile>, String> {
    crate::attach::main_only(&webview)?;
    undo_edits(chat, reply, replace).await
}

/// Undo one reply's file edits (the command above, without its window check; also the R12
/// "Undo with an outside save" scenario). `replace`: only these files, also when they changed since: the
/// user was shown them and said so.
pub(crate) async fn undo_edits(chat: String, reply: String, replace: Option<Vec<PathBuf>>) -> Result<Vec<UndoFile>, String> {
    if store::chat_harness(&chat).is_some() { return Err("That chat no longer exists.".into()); }
    tauri::async_runtime::spawn_blocking(move || {
        let _files = FILES.blocking_lock();
        let project = store::chat_project(&chat).ok_or("That chat no longer exists.")?;
        chat::while_idle(
            |_, id| id == project,
            "Wait for the project's running replies before undoing file edits.",
            || {
                if chat::workspace_mutating(&project) {
                    return Err("Wait for the Git worktree operation before undoing file edits.".into());
                }
                let root = crate::files::workspace_root(&project, Some(&chat))?;
                let (_, workspace_chat) = store::workspace(&project, Some(&chat))?;
                let checkpoint = read(&record_path(&directory()?, &chat, &reply)?)?
                    .ok_or("No checkpoint is available for this reply.")?;
                if checkpoint.workspace.as_ref().map_or_else(
                    || store::chat_worktree(&chat).is_some(),
                    |saved| saved != &root,
                ) {
                    return Err("This reply's checkpoint belongs to a different workspace.".into());
                }
                let ignores = crate::agent_files::ProjectIgnores::new(&root);
                let data = store::data_dir()?;
                let removal = removed::Owner { data: &data, chat: &chat, reply: &reply };
                // An edit that is undone already is left alone: a later reply may have changed that file again.
                let undone = store::chat(&chat).and_then(|c| c.messages.into_iter().find(|m| m.id == reply)).map(|m| m.undone).unwrap_or_default();
                let files: Vec<_> = checkpoint
                    .files
                    .into_iter()
                    .filter(|change| !undone.contains_key(&shown(&change.path)) && replace.as_ref().is_none_or(|files| files.contains(&change.path)))
                    .map(|change| undo_file(&root, &ignores, change, replace.is_some(), removal,
                        || crate::checks::invalidate_workspace(&project, workspace_chat.as_deref())))
                    .collect();
                let gone: Vec<_> = files.iter().filter(|f| matches!(f.status, "restored" | "removed" | "unchanged"))
                    .map(|f| (shown(&f.path), reply.clone())).collect();
                mark_undone(&chat, &reply, &gone);
                Ok(files)
            },
        )?
    })
    .await
    .map_err(|e| e.to_string())?
}

fn undo_file(
    root: &Path, ignores: &crate::agent_files::ProjectIgnores, change: Change,
    force: bool, removal: removed::Owner<'_>, before_change: impl FnOnce() -> Result<(), String>,
) -> UndoFile {
    let (status, kept, error) = match restore(root, ignores, &change, force, removal, before_change) {
        Ok((status, kept)) => (status, kept, None),
        Err(error) => ("error", None, Some(error)),
    };
    UndoFile { path: change.path, status, error, kept }
}

#[tauri::command]
pub async fn checkpoints_clear(webview: tauri::Webview) -> Result<usize, String> {
    crate::attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _files = FILES.blocking_lock();
        chat::while_idle(
            |_, _| true,
            "Wait for running replies before clearing checkpoint history.",
            || {
                let mut removed = 0;
                for entry in records(&directory()?).map_err(|e| e.to_string())? {
                    if entry.file_name().to_str().and_then(ids).is_some() {
                        fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
                        removed += 1;
                    }
                }
                Ok(removed)
            },
        )?
    })
    .await
    .map_err(|e| e.to_string())?
}

pub fn sweep() {
    let _files = FILES.blocking_lock();
    let Ok(dir) = directory() else {
        return;
    };
    let Ok(entries) = records(&dir) else {
        return;
    };
    for entry in entries {
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.ends_with(".tmp")
            || ids(name).is_some_and(|(chat, _)| !store::leavings_kept(chat))
        {
            if let Err(error) = fs::remove_file(entry.path()) {
                crate::log::add(format!("checkpoint: cleanup failed ({error})"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rewinding the conversation clears the chat's input, queued messages included. Each one is
    /// handed back, so `chat_rewind` can tell its schedule and a waiting local bridge client.
    #[test]
    fn a_conversation_rewind_reports_the_queued_messages_it_drops() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let fixture = crate::test_dir::test_dir();
        let (root, dir) = (fixture.path().join("project"), fixture.path().join("checkpoints"));
        for folder in [&root, &dir] { fs::create_dir(folder).unwrap(); }
        store::load(fixture.path().join("chats.json")).unwrap();
        let project = store::add_project(root.to_string_lossy().into_owned());
        let add_turn = |chat, reply: &str| store::start_turn(chat, &[], None, &project.id, "Rewind test", [
            store::Message { role: "user".into(), text: "Request".into(), ..Default::default() },
            store::Message { role: "gemini".into(), id: reply.into(), ..Default::default() },
        ], None).unwrap();
        let chat = add_turn(None, "first");
        add_turn(Some(&chat), "second");
        let queued = store::update_chat_atomic(&chat, |c| Ok(c.input.queue_for_test("Waiting"))).unwrap();
        let work = Rollback { root: &root, dir: &dir, worktree: None };
        let result = rewind(&work, &store::chat(&chat).unwrap(),
            RewindTarget { reply: "first", inclusive: true, mode: RewindMode::ConversationOnly, force: false }).unwrap();
        assert!(result.ok && result.applied);
        assert!(!store::chat(&chat).unwrap().input.has_queue());
        assert_eq!(result.withdrawn, [(chat, queued)]);
    }

    #[test]
    fn rewind_preflights_every_file_and_restores_the_net_state() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        let main = fixture.path().join("main");
        let worktree = fixture.path().join("isolated");
        let dir = fixture.path().join("checkpoints");
        for folder in [&main, &worktree, &dir] { fs::create_dir(folder).unwrap(); }
        let root = worktree.canonicalize().unwrap();
        let path = fixture.path().join("chats.json");
        store::load(path).unwrap();
        let project = store::add_project(main.to_string_lossy().into_owned());
        let add_turn = |chat, prompt: &str, reply: &str| store::start_turn_for_account(
            chat, &[], None, &project.id, "Rewind test", [
                store::Message { role: "user".into(), text: prompt.into(), ..Default::default() },
                store::Message { role: "gemini".into(), id: reply.into(), ..Default::default() },
            ], (None, crate::accounts::DEFAULT),
        ).unwrap();
        let chat = add_turn(None, "Surviving request", "first");
        add_turn(Some(&chat), "Discarded request", "second");
        store::update_chat_atomic(&chat, |c| {
            c.url = Some("/app/old".into());
            c.hollow_token = Some("test-token".into());
            c.hollow_reply_id = Some("old-reply".into());
            c.hollow_turn_index = 2;
            c.snapshot_attempted = Some("/app/old".into());
            c.goal = Some("Finish the discarded work".into());
            Ok(())
        }).unwrap();
        let record = |reply| record_path(&dir, &chat, reply).unwrap();
        let save = |reply, rel, old, new| {
            let path = record(reply);
            let bytes = prepare(&path, Some(&root), Path::new(rel), old, new).unwrap();
            store::write_atomic(&path, &bytes).unwrap();
        };
        save("first", "A.txt", None, "one");
        save("second", "A.txt", Some("one"), "two");
        save("second", "B.txt", None, "created");
        fs::write(root.join("A.txt"), "two").unwrap();
        fs::write(root.join("B.txt"), "outside edit").unwrap();
        fs::write(main.join("A.txt"), "main checkout").unwrap();
        let work = Rollback { root: &root, dir: &dir, worktree: Some(&chat) };
        let run = |reply, inclusive, mode, force| rewind(&work, &store::chat(&chat).unwrap(),
            RewindTarget { reply, inclusive, mode, force }).unwrap();

        let conflict = run("first", true, RewindMode::Both, false);
        assert!(!conflict.ok && !conflict.applied && conflict.rolled_back_replies == 0);
        assert_eq!(fs::read_to_string(root.join("A.txt")).unwrap(), "two");
        assert_eq!(store::chat(&chat).unwrap().messages.len(), 4);
        assert!(record("first").is_file() && record("second").is_file());

        let fork_result = run("first", true, RewindMode::Fork, false);
        let fork = store::chat(&fork_result.new_chat.unwrap().id).unwrap();
        let preamble = fork.fork_preamble.unwrap();
        assert!(preamble.contains("Surviving request") && !preamble.contains("Discarded request"));
        assert_eq!(store::chat(&chat).unwrap().messages.len(), 4);
        assert_eq!(fs::read_to_string(root.join("A.txt")).unwrap(), "two");

        let b = root.join("B.txt");
        fs::remove_file(&b).unwrap();
        fs::hard_link(main.join("A.txt"), &b).unwrap();
        assert!(!run("first", true, RewindMode::Both, true).ok);
        assert_eq!(fs::read_to_string(root.join("A.txt")).unwrap(), "two");
        fs::remove_file(&b).unwrap();
        fs::write(&b, "outside edit").unwrap();
        save("second", "../outside.txt", None, "invalid");
        assert!(!run("first", true, RewindMode::Both, true).ok);
        let mut clean = read(&record("second")).unwrap().unwrap();
        clean.files.retain(|change| change.path != Path::new("../outside.txt"));
        store::write_atomic(&record("second"), &serde_json::to_vec(&clean).unwrap()).unwrap();

        let rolled = run("second", false, RewindMode::Both, true);
        assert!(rolled.ok && rolled.applied && rolled.rolled_back_replies == 1);
        let row = rolled.files.iter().find(|row| row.path == Path::new("B.txt")).unwrap();
        assert_eq!(row.status, "removed");
        let kept = fixture.path().join("removed").join(&chat).join(row.kept.as_ref().unwrap());
        assert_eq!(fs::read(kept.join("B.txt")).unwrap(), b"outside edit");
        assert_eq!(fs::read_to_string(root.join("A.txt")).unwrap(), "one");
        assert!(!b.exists() && !record("second").exists());
        assert_eq!(fs::read_to_string(main.join("A.txt")).unwrap(), "main checkout");
        let saved = store::chat(&chat).unwrap();
        assert_eq!(saved.previous_urls, ["/app/old"]);
        assert!(saved.url.is_none() && saved.hollow_token.is_none() && saved.hollow_reply_id.is_none()
            && saved.hollow_turn_index == 0 && saved.snapshot_attempted.is_none());
        assert!(saved.goal.is_none());
        let preamble = saved.fork_preamble.unwrap();
        assert!(preamble.contains("Surviving request") && !preamble.contains("Discarded request"));
        assert_eq!(saved.messages.len(), 2);

        let rolled = run("first", false, RewindMode::Both, false);
        assert!(rolled.ok && rolled.rolled_back_replies == 1);
        assert!(!root.join("A.txt").exists() && !record("first").exists());
        let empty = store::chat(&chat).unwrap();
        assert!(empty.messages.is_empty() && empty.fork_preamble.is_none());
    }

    #[test]
    fn journal_recovers_both_sides_of_a_write_and_preserves_external_edits() {
        let dir = std::env::temp_dir().join(format!("progravity-checkpoint-{}", store::new_id()));
        fs::create_dir(&dir).unwrap();
        let root = dir.canonicalize().unwrap();
        let journal = root.join("chat-reply.json");
        let rel = Path::new("test.txt");
        let path = root.join(rel);
        let ignores = crate::agent_files::ProjectIgnores::new(&root);
        let removal = removed::Owner { data: &dir, chat: "chat", reply: "reply" };
        let restore_status = |change: &Change, force| {
            restore(&root, &ignores, change, force, removal, || Ok(())).map(|outcome| outcome.0)
        };
        store::write_atomic(
            &journal,
            &prepare(&journal, None, rel, Some("original"), "first").unwrap(),
        )
        .unwrap();
        fs::write(&path, "first").unwrap();
        store::write_atomic(
            &journal,
            &prepare(&journal, None, rel, Some("first"), "second").unwrap(),
        )
        .unwrap();
        assert!(prepare(&journal, None, rel, Some("outside"), "third").is_err());
        let record = read(&journal).unwrap().unwrap();
        for disk in ["first", "second"] {
            fs::write(&path, disk).unwrap();
            assert_eq!(
                restore_status(&record.files[0], false).unwrap(),
                "restored"
            );
            assert_eq!(fs::read_to_string(&path).unwrap(), "original");
            assert_eq!(
                restore_status(&record.files[0], false).unwrap(),
                "unchanged"
            );
        }
        fs::write(&path, "outside").unwrap();
        assert_eq!(
            restore_status(&record.files[0], false).unwrap(),
            "conflict"
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "outside");
        assert_eq!(
            restore_status(&record.files[0], true).unwrap(),
            "restored"
        );

        let created = Path::new("created.txt");
        store::write_atomic(&journal, &prepare(&journal, None, created, None, "new").unwrap()).unwrap();
        let record = read(&journal).unwrap().unwrap();
        assert_eq!(
            restore_status(&record.files[1], false).unwrap(),
            "unchanged"
        );
        fs::hard_link(&path, root.join(created)).unwrap();
        assert!(restore_status(&record.files[1], true).is_err());
        let forbidden = Change {
            path: ".env.local".into(),
            original: None,
            previous: None,
            intended: hash(b"new"),
        };
        assert!(restore_status(&forbidden, true).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn quota_drops_whole_inactive_turns_and_refuses_to_evict_running_ones() {
        let dir = std::env::temp_dir().join(format!("progravity-checkpoint-{}", store::new_id()));
        fs::create_dir(&dir).unwrap();
        let active = dir.join("chat-active.json");
        let old = dir.join("chat-old.json");
        let target = dir.join("chat-target.json");
        fs::write(&active, b"1234").unwrap();
        fs::write(&old, b"1234").unwrap();
        make_room(&dir, &target, 4, 8, 2, |reply| reply == "active").unwrap();
        assert!(!old.exists());
        assert_eq!(
            make_room(&dir, &target, 5, 8, 2, |_| true).unwrap_err(),
            FULL
        );
        assert!(active.exists());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn rewind_preflight_allows_unchanged_and_flags_between_turn_manual_edits() {
        let dir = crate::test_dir::test_dir();
        let root = dir.path().join("project");
        let journals = dir.path().join("checkpoints");
        fs::create_dir(&root).unwrap();
        fs::create_dir(&journals).unwrap();
        let root = root.canonicalize().unwrap();
        let rel = Path::new("app.txt");
        let file = root.join(rel);
        let j1 = record_path(&journals, "chat1", "r1").unwrap();
        let j2 = record_path(&journals, "chat1", "r2").unwrap();
        let msgs = vec![
            store::Message { id: "r1".into(), role: "gemini".into(), ..Default::default() },
            store::Message { id: "r2".into(), role: "gemini".into(), ..Default::default() },
        ];
        // Case 1: file already matches earliest original -> preflight succeeds as unchanged.
        fs::write(&file, "v0").unwrap();
        store::write_atomic(&j1, &prepare(&j1, Some(&root), rel, Some("v0"), "v1").unwrap()).unwrap();
        let mut out = vec![];
        let ws = Rollback { root: &root, dir: &journals, worktree: None };
        let plan = preflight(&ws, "chat1", &msgs[..1], false, &mut out).unwrap();
        assert_eq!(plan.ready.len(), 1);
        assert_eq!(out[0].status, "unchanged");
        drop(plan);

        // Case 2: manual edit occurred between r1 ("v1") and r2 ("v1-manual" -> "v2").
        fs::write(&file, "v2").unwrap();
        store::write_atomic(&j2, &prepare(&j2, Some(&root), rel, Some("v1-manual"), "v2").unwrap()).unwrap();
        let mut out = vec![];
        assert!(preflight(&ws, "chat1", &msgs, false, &mut out).is_err());
        assert_eq!(out[0].status, "conflict");
        // With force = true, preflight allows restoring back to "v0".
        let mut out = vec![];
        let plan = preflight(&ws, "chat1", &msgs, true, &mut out).unwrap();
        assert_eq!(plan.ready.len(), 1);
        assert_eq!(plan.ready[0].0.original.as_deref(), Some("v0"));
        drop(plan);

        // A second edit in one turn updates the journal's previous hash. That hash
        // is valid if the final edit never committed, but is not the start of the turn.
        fs::remove_file(&j2).unwrap();
        store::write_atomic(&j2, &prepare(&j2, Some(&root), rel, Some("v1"), "v2").unwrap()).unwrap();
        store::write_atomic(&j2, &prepare(&j2, Some(&root), rel, Some("v2"), "v3").unwrap()).unwrap();
        let mut out = vec![];
        let plan = preflight(&ws, "chat1", &msgs, false, &mut out).unwrap();
        assert_eq!(out[0].status, "ready");
        assert_eq!(plan.ready[0].0.original.as_deref(), Some("v0"));
    }
}

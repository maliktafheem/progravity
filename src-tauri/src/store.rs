//! Projects and chats, kept in one JSON file in the app's data folder. Bounded so it never grows
//! without limit; written atomically (temp file, then rename).
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{path::PathBuf, sync::Mutex};

/// A web page a reply cites (gemini/protocol.rs `web_sources`).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WebSource {
    pub url: String,
    pub title: String,
    pub site: String,
    /// The words on the page that back the answer, as Gemini quoted them (cited pages only).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub quote: String,
}

const MAX_CHATS: usize = 300;
const MAX_MESSAGES: usize = 200;
const MAX_PENDING_BANGS: usize = 5;
pub const MAX_CONTEXT_FOLDERS: usize = 5;
const MAX_CONTEXT_ALIAS: usize = 48;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ContextFolder {
    pub id: String,
    pub name: String,
    pub path: String,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub path: String,
    #[serde(default = "instructions_enabled")]
    pub instructions_enabled: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub context_folders: Vec<ContextFolder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_rules: Vec<crate::permissions::PermissionRule>,
    /// SHA-256 of the exact `.agents/hooks.json` / `.agents/mcp.json` text the owner approved.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub approved_configs: std::collections::BTreeMap<String, String>,
    /// The built-in home of chats without a project ([`PLAIN`]): each of its chats works in a
    /// folder of its own, `<path>/<chat id>`, deleted with the chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plain: bool,
}

fn instructions_enabled() -> bool { true }

/// The id of the built-in project that holds chats without a project (owner, 2026-12-19: "a user
/// can have a chat without a project as well"). The sidebar lists its chats as Chats.
pub const PLAIN: &str = "chats";
/// Where chats without a project keep their folders, in the app's data folder.
const PLAIN_DIR: &str = "chats";

/// Ids of new chats without a project whose first turn is being prepared: the folder exists before
/// the chat is saved, so the turn has its root. The first save under the id makes the chat
/// ([`prepare_chat`]). Locked after DATA, never before.
static RESERVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// An id and folder for a new chat without a project.
pub(crate) struct Reservation(String, PathBuf);
impl Reservation {
    pub fn id(&self) -> &str { &self.0 }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVED.lock().unwrap().retain(|r| r != &self.0);
        if chat_project(&self.0).is_none() { let _ = std::fs::remove_dir(&self.1); }
    }
}

pub(crate) fn reserve_plain_chat() -> Result<Reservation, String> {
    let id = new_id();
    let dir = plain_folder(&folder()?, &id);
    crate::files::check_folder_links(dir.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::create_dir(&dir).map_err(|e| format!("The chat's folder could not be made: {e}"))?;
    RESERVED.lock().unwrap().push(id.clone());
    Ok(Reservation(id, dir))
}

fn reserved(id: &str) -> bool {
    RESERVED.lock().unwrap().iter().any(|r| r == id)
}

/// The folder the store was loaded from: the app's data folder (a test's own folder in tests).
pub(crate) fn folder() -> Result<PathBuf, String> {
    let g = DATA.lock().unwrap();
    g.as_ref().and_then(|(path, _)| path.parent().map(Path::to_path_buf)).ok_or_else(|| "The app's data folder is unavailable.".into())
}

#[derive(Serialize, Deserialize, Clone, Default)]
pub struct Message {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time: Option<u64>,
    /// On a reply: when its turn ended, in ms, so the thread can say how long Gemini worked
    /// (`time` is when the message was sent). None on replies saved before it existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done: Option<u64>,
    /// Set on Gemini's replies, so tool events find their own reply (older chats have none).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub role: String, // "user", "gemini", or "bang"
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    /// Gemini's reply as simple blocks (see chat.js `blocks`), never raw HTML.
    #[serde(default, skip_serializing_if = "Value::is_null")]
    pub blocks: Value,
    /// Which parser made `blocks`: 0 before 2026-12-20, 2 for pulldown-cmark with maths and
    /// formatted table cells. Older replies are upgraded for display (`blocks::upgrade`).
    #[serde(default, skip_serializing_if = "is_zero_u8")]
    pub format: u8,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub tools: Vec<Value>,
    /// The work fold and the answer extracted from this reply's blocks.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segments: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_note: Option<String>,
    /// Gemini applied one of the account's own skills (Customize › Skills) in this reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skills: bool,
    /// The web pages Gemini's answer cites from its own Google Search, shown under the answer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<WebSource>,
    /// The pages Gemini's own Google Search found for this reply, and how many searches it ran.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub searched: Vec<WebSource>,
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub searches: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// The user's attachments: name, size and whether it is an image (attach.rs `record`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub instructions: Vec<crate::agent_files::Included>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub user_responses: Vec<Value>,
    /// On a reply: the upper estimate of what its turn added to Gemini's conversation (prompts,
    /// files, tool calls and the reply; tokens.rs). None on replies saved before counting existed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tokens_estimated: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<crate::chat::handoff::Handoff>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub receipt: Option<crate::chat::receipt::Receipt>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bang_context: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct BangEntry {
    pub id: String,
    pub command: String,
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub duration_ms: u64,
    pub time: u64,
    pub included: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ChatWorktree {
    pub root: String,
    pub path: String,
    pub branch: String,
    pub base: String,
}

#[derive(Serialize, Deserialize)]
pub struct ChatSummary {
    pub id: String,
    pub project: String,
    pub title: String,
    pub updated: u64,
    pub account_id: String,
    pub pinned: bool,
    pub archived: bool,
    pub waiting: bool,
    pub unread: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<ChatWorktree>,
    /// The app closed while Gemini was on this chat's last reply (found at start-up, until a new turn
    /// starts or the user keeps it paused). The app lists these and never resumes one by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Chat {
    pub id: String,
    pub project: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "TitleSource::is_prompt")]
    title_source: TitleSource,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub project_context_pending: bool,
    /// The app's system prompt version this chat's Gemini conversation has (prompt.rs; 0: none).
    #[serde(default)]
    pub prompt_version: u32,
    /// A subagent's chat: the chat that started it (agents.rs). Not listed in the sidebar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<ChatWorktree>,
    /// Gemini's path for this conversation, e.g. /app/0123abcd.
    pub url: Option<String>,
    /// Latest `detail[25]` continuation token for hollow-origin follow-ups in this conversation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hollow_token: Option<String>,
    /// Latest `r_<hex>` reply ID for hollow-origin follow-up attestation (`parentResponseId`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hollow_reply_id: Option<String>,
    /// Next turn index (`field 18.1.1`) for hollow-origin follow-ups in this conversation.
    #[serde(default, skip_serializing_if = "is_zero_u32")]
    pub hollow_turn_index: u32,
    /// Model and level of the latest finished reply (`{"mode","level"}`, nulls for the account's
    /// defaults), so a manual context snapshot generates on the chat's own choice.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_choice: Option<Value>,
    #[serde(default = "default_account")]
    pub account_id: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_urls: Vec<String>,
    /// The Gemini notebook this chat's conversations were moved into (notebooks.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notebook: Option<NotebookPlace>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_notes: Option<String>,
    /// Reviewed handoff preamble carried by a forked chat until its first turn starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_preamble: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_reason: Option<crate::chat::handoff::Reason>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fork_from_url: Option<String>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub fork_tokens: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compact_snapshot: Option<crate::chat::handoff::Snapshot>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_attempted: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_page: Option<usize>,
    #[serde(default, skip_serializing_if = "is_zero")]
    pub recall_archived: u64,
    /// The first user message, kept when it leaves the bounded transcript.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    pub updated: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    last_seen_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reply_finished_at: Option<u64>,
    pub messages: Vec<Message>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pending_bangs: Vec<BangEntry>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub agent_context: Vec<String>,
    #[serde(default)]
    pub input: crate::chat::interaction::Input,
    /// The share of the Gemini conversation held by messages trimmed at the history limit.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub tokens_trimmed: u64,
    /// Part of `tokens_trimmed` came from turns saved before counting existed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tokens_trimmed_estimated: bool,
    /// The reply the app closed on, found at start-up. Never saved: each start looks again.
    #[serde(skip)]
    interrupted: Option<String>,
    /// An interrupted reply the user chose to keep paused, so the next start does not list it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kept_paused: Option<String>,
}

/// Where a chat's Gemini conversations are: notebook `id`, with every conversation up to `url`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct NotebookPlace {
    pub id: String,
    pub url: String,
}

/// A chat whose Gemini conversations are not yet all in its project's notebook (notebooks.rs).
#[derive(Debug, PartialEq, Eq)]
pub struct NotebookWork {
    pub chat: String,
    pub project: String,
    /// The current conversation, then any earlier ones still to move.
    pub urls: Vec<String>,
    /// The notebook the chat's conversations went to before (another project's, or a deleted one).
    pub moved_to: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum TitleSource {
    #[default]
    Prompt,
    Gemini,
    User,
}

impl TitleSource {
    fn is_prompt(&self) -> bool { *self == Self::Prompt }
}

fn is_zero(n: &u64) -> bool { *n == 0 }
fn is_zero_u32(n: &u32) -> bool { *n == 0 }
fn is_zero_u8(n: &u8) -> bool { *n == 0 }
fn default_account() -> String { crate::accounts::DEFAULT.into() }

#[derive(Serialize, Deserialize, Default)]
struct Data {
    projects: Vec<Project>,
    chats: Vec<Chat>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    queue_pause: Option<String>,
}

static DATA: Mutex<Option<(PathBuf, Data)>> = Mutex::new(None);

/// The one folder with all of the app's data (owner, 2026-12-04): chats, settings, the connection,
/// subagent jobs, global agent files, the browser profile and pasted files, so uninstall leaves nothing.
pub fn data_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("USERPROFILE").ok_or("Windows user profile is unavailable.")?;
    let home = PathBuf::from(home);
    if !home.is_absolute() { return Err("Windows user profile must be an absolute path.".into()); }
    Ok(home.join(crate::agent_files::HOME_DIR))
}

pub fn load(path: PathBuf) -> Result<(), String> {
    let mut data: Data = load_critical(&path, |_| true)?.unwrap_or_default();
    crate::chat::interaction::Input::restore_order(&mut data.chats);
    for chat in &mut data.chats {
        crate::tokens::estimate_legacy(chat);
        chat.input.interrupt();
        crate::chat::receipt::restore_after_restart(chat);
        chat.note_interrupted();
    }
    data.queue_pause = data.chats.iter().any(|c| c.input.has_queue())
        .then(|| "The app restarted. Resume the queue when ready.".into());
    if let Some(dir) = path.parent() { ensure_plain(&mut data, dir); }
    *DATA.lock().unwrap() = Some((path, data));
    Ok(())
}

/// Add the built-in project for chats without a project, or bring its folder up to date.
fn ensure_plain(data: &mut Data, data_dir: &Path) {
    let dir = data_dir.join(PLAIN_DIR);
    if let Err(e) = std::fs::create_dir_all(&dir) { crate::log::add(format!("chats: could not make the folder for chats without a project ({e})")); }
    // An empty folder of no chat: a new chat whose first turn never started.
    for entry in crate::files::check_folder_links(&dir).and_then(|_| std::fs::read_dir(&dir)).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let known = name.to_str().is_some_and(|id| data.chats.iter().any(|c| c.id == id));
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
        None => data.projects.push(Project { id: PLAIN.into(), name: "Chats".into(), path, instructions_enabled: false,
            context_folders: Vec::new(), permission_rules: Vec::new(), approved_configs: Default::default(), plain: true }),
    }
}

fn valid_chat_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|c| c.is_ascii_alphanumeric())
}

/// The folder of a chat without a project; `id` is the top-level chat's.
fn plain_folder(data_dir: &Path, id: &str) -> PathBuf {
    data_dir.join(PLAIN_DIR).join(id)
}

/// Delete a chat's own folder (chats without a project). A chat moved into a project took its
/// files along, so most have none.
fn remove_plain_folder(data_dir: &Path, id: &str) {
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
        data.chats.iter().any(|c| c.id == id && c.parent.is_none() && c.project == PLAIN) || reserved(id)
    })
}

fn with<R>(f: impl FnOnce(&mut Data) -> R, save: bool) -> R {
    with_saved(f, save).0
}

/// Change the data and, with `save`, write it; the second value says whether the write worked.
fn with_saved<R>(f: impl FnOnce(&mut Data) -> R, save: bool) -> (R, Result<(), String>) {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let r = f(data);
    (r, if save { save_data(path, data) } else { Ok(()) })
}

fn save_data(path: &std::path::Path, data: &Data) -> Result<(), String> {
    save_critical(path, data, |_| true)
}

pub fn save_chats() -> Result<(), String> {
    with_saved(|_| (), true).1
}

use std::{io::{self, Read}, path::Path};
use serde::de::DeserializeOwned;

// Covers validation, backup and replacement as one operation across app threads.
static JSON_IO: Mutex<()> = Mutex::new(());

enum ReadJson<T> {
    Missing,
    Good(T, Vec<u8>, std::fs::File),
    Corrupt(Vec<u8>, std::fs::File),
}

fn store_name(path: &Path) -> &str {
    match path.file_name().and_then(std::ffi::OsStr::to_str) {
        Some(name @ ("chats.json" | "settings.json" | "connection.json" | "agents.json" | "project-actions.json" | "schedules.json")) => name,
        _ if path.parent().and_then(Path::file_name).is_some_and(|p| p == "check-results") => "saved check results",
        _ => "saved state",
    }
}

fn unreadable(name: &str, error: io::Error) -> String {
    let kind = match error.raw_os_error() {
        Some(32 | 33) => "is locked",
        _ => "cannot be read",
    };
    format!("{name} {kind}. Close any other app using it or check file permissions, then retry.")
}

fn read_json<T: DeserializeOwned>(path: &Path, name: &str, limit: u64, valid: impl Fn(&T) -> bool) -> Result<ReadJson<T>, String> {
    let meta = match path.symlink_metadata() {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(ReadJson::Missing),
        Err(e) => return Err(unreadable(name, e)),
    };
    crate::tools::check_link(path, &meta).map_err(|e| unreadable(name, e))?;
    if !meta.is_file() { return Err(unreadable(name, io::Error::other("not a file"))); }
    let canonical = path.canonicalize().map_err(|e| unreadable(name, e))?;
    let mut options = std::fs::File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows::Win32::Storage::FileSystem::{FILE_SHARE_DELETE, FILE_SHARE_READ};
        options.share_mode((FILE_SHARE_DELETE | FILE_SHARE_READ).0);
    }
    let file = crate::tools::open_verified(&canonical, &options)
        .map_err(|e| unreadable(name, e))?;
    let mut bytes = Vec::new();
    (&file).take(limit.saturating_add(1)).read_to_end(&mut bytes).map_err(|e| unreadable(name, e))?;
    if bytes.len() as u64 > limit {
        return Err(format!("{name} exceeds its size limit. Keep a copy and restore a smaller valid file, then retry."));
    }
    Ok(match serde_json::from_slice(&bytes) {
        Ok(data) if valid(&data) => ReadJson::Good(data, bytes, file),
        _ => ReadJson::Corrupt(bytes, file),
    })
}

fn corrupt(name: &str) -> String {
    format!("{name} is corrupt. Keep a copy of the damaged file, restore a valid copy in .progravity, then retry.")
}

pub fn load_json<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<Option<T>, String> {
    let name = store_name(path);
    match read_json(path, name, limit, |_| true)? {
        ReadJson::Missing => Ok(None),
        ReadJson::Good(data, ..) => Ok(Some(data)),
        ReadJson::Corrupt(..) => Err(corrupt(name)),
    }
}

pub fn decode_json<T: DeserializeOwned>(file: impl Read, name: &str) -> Result<T, String> {
    serde_json::from_reader(file).map_err(|e| match e.io_error_kind() {
        Some(kind) => unreadable(name, kind.into()),
        None => corrupt(name),
    })
}

fn backup_path(path: &Path) -> PathBuf {
    path.with_extension("json.last-good")
}

pub fn load_critical<T: DeserializeOwned>(path: &Path, valid: impl Fn(&T) -> bool) -> Result<Option<T>, String> {
    let _io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    match read_json(path, name, u64::MAX, &valid)? {
        ReadJson::Missing => Ok(None),
        ReadJson::Good(data, bytes, _guard) => {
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
            let aside = path.with_extension(format!("json.bad-{}-{}", now(), new_id()));
            // Keep the original intact if writing either the preserved copy or restoration fails.
            write_atomic_with(&aside, &bad, Target::New)
                .and_then(|()| write_atomic_with(path, &bytes, Target::Existing(guard)))
                .map_err(|_| format!("{name} is corrupt and its backup could not be restored. Check free space and file permissions, then restart."))?;
            crate::log::add_event(
                format!("store: restored {name} from its last good copy"),
                crate::log::Event::Code(crate::log::Code::StoreRestored),
            );
            Ok(Some(data))
        }
    }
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
    let _io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    let result = (|| {
        let bytes = serde_json::to_vec(value).map_err(|_| format!("{name} could not be encoded."))?;
        let backup = backup_path(path);
        let (previous, target) = match read_json(path, name, u64::MAX, valid)? {
            ReadJson::Missing => (bytes.clone(), Target::New),
            ReadJson::Good(_, previous, _) if !replace_backup && previous == bytes && backup.is_file() => return Ok(()),
            ReadJson::Good(_, previous, guard) => (previous, Target::Existing(guard)),
            ReadJson::Corrupt(..) => return Err(corrupt(name)),
        };
        // Stage a known-good version before replacing the main file. A missing main file
        // always means first run, even if an interrupted first save left a backup.
        let backup_bytes = if replace_backup { &bytes } else { &previous };
        write_atomic(&backup, backup_bytes).and_then(|()| write_atomic_with(path, &bytes, target))
            .map_err(|e| save_error(name, e))
    })();
    if let Err(error) = &result { report_error(error); }
    result
}

pub fn save_json<T: DeserializeOwned>(path: &Path, bytes: &[u8], limit: u64) -> Result<(), String> {
    let _io = JSON_IO.lock().unwrap();
    let name = store_name(path);
    let result = read_json::<T>(path, name, limit, |_| true).and_then(|current| {
        let target = match current {
            ReadJson::Missing => Target::New,
            ReadJson::Good(_, _, guard) => Target::Existing(guard),
            ReadJson::Corrupt(..) => return Err(corrupt(name)),
        };
        write_atomic_with(path, bytes, target).map_err(|e| save_error(name, e))
    });
    if let Err(error) = &result { report_error(error); }
    result
}

fn save_error(name: &str, error: io::Error) -> String {
    let detail = error.raw_os_error().map_or_else(|| error.kind().to_string(), |code| format!("Windows error {code}"));
    format!("Could not save {name} ({detail}). Check free space and file access, then retry.")
}

pub fn report_error(error: &str) {
    use tauri::Emitter;
    crate::log::add_event(
        format!("store: {error}"),
        crate::log::Event::Code(crate::log::Code::StoreSaveFailed),
    );
    if let Some(app) = crate::chat::app() { let _ = app.emit_to("main", "store-error", error); }
}

enum Target {
    Unchecked,
    New,
    Existing(std::fs::File),
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, Target::Unchecked)
}

fn write_atomic_with(path: &Path, bytes: &[u8], target: Target) -> io::Result<()> {
    use std::io::Write;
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
    match std::fs::remove_file(&tmp) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let mut file = std::fs::File::create_new(&tmp)?;
    let written = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = written.and_then(|_| {
        #[cfg(windows)]
        {
            use windows::{core::HSTRING, Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH}};
            let flags = match target {
                Target::New => MOVEFILE_WRITE_THROUGH,
                Target::Unchecked => MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                Target::Existing(file) => {
                    // Hold out writers until the stage is synced. Windows requires the target
                    // handle to close just before replacing the file, even with share-delete.
                    crate::tools::check_file_handle(&path.canonicalize()?, &file)?;
                    drop(file);
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH
                }
            };
            unsafe { MoveFileExW(&HSTRING::from(tmp.as_os_str()), &HSTRING::from(path.as_os_str()), flags) }
                .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))
        }
        #[cfg(not(windows))]
        {
            match target {
                Target::New => {
                    std::fs::hard_link(&tmp, path)?;
                    let _ = std::fs::remove_file(&tmp);
                    Ok(())
                }
                Target::Unchecked => std::fs::rename(&tmp, path),
                Target::Existing(file) => {
                    crate::tools::check_file_handle(&path.canonicalize()?, &file)?;
                    drop(file);
                    std::fs::rename(&tmp, path)
                }
            }
        }
    });
    if result.is_err() { let _ = std::fs::remove_file(tmp); }
    result
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

pub(crate) fn chat_is_archived(id: &str) -> bool {
    inspect_chats(|chats, _| chats.iter().any(|chat| chat.id == id && chat.archived))
}

pub(crate) fn chat_exists(id: &str) -> bool {
    inspect_chats(|chats, _| chats.iter().any(|chat| chat.id == id))
}

pub fn new_id() -> String {
    crate::server::random_token()[..12].replace(['-', '_'], "x")
}

pub fn projects() -> Vec<Project> {
    with(|d| d.projects.clone(), false)
}

pub fn project(id: &str) -> Option<Project> {
    with(|d| d.projects.iter().find(|p| p.id == id).cloned(), false)
}

/// Add a folder as a project (or return the existing one for the same folder).
pub fn add_project(path: String) -> Project {
    with(|d| {
        if let Some(p) = d.projects.iter().find(|p| p.path.eq_ignore_ascii_case(&path)) {
            return p.clone();
        }
        let name = std::path::Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(path.clone());
        let p = Project { id: new_id(), name, path, instructions_enabled: true, context_folders: Vec::new(),
            permission_rules: Vec::new(), approved_configs: Default::default(), plain: false };
        d.projects.push(p.clone());
        p
    }, true)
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
    if let Err(error) = save_data(path, data) {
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
        project.context_folders.push(ContextFolder { id: new_id(), name, path });
        Ok(true)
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
        .map(|p| p.context_folders.clone()).unwrap_or_default(), false)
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
    if let Err(e) = save_data(path, data) {
        data.projects[i].instructions_enabled = previous;
        return Err(e.to_string());
    }
    Ok(())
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
    if let Err(e) = save_data(path, data) {
        let project = data.projects.iter_mut().find(|p| p.id == id).expect("project just found");
        match previous {
            Some(hash) => { project.approved_configs.insert(name.to_owned(), hash); }
            None => { project.approved_configs.remove(name); }
        }
        return Err(e.to_string());
    }
    Ok(())
}

/// Forget a project and its chats (files on disk are untouched). Returns the queued messages that
/// went with them, as `delete_chat` does.
pub fn remove_project(id: &str, after_commit: impl FnOnce()) -> Result<Vec<(String, String)>, String> {
    if id == PLAIN { return Err("Chats without a project cannot be removed as a whole. Delete them one by one.".into()); }
    let dropped = remove(Some(id), |c| c.project == id)?;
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
    with(|d| {
        let mut v: Vec<&Chat> = d.chats.iter().filter(|c| {
            c.parent.is_none() && c.harness_run.is_none() && query.as_ref().map_or(!c.archived, |q| {
                let title = c.title.to_lowercase();
                q.split_whitespace().all(|word| title.contains(word))
            })
        }).collect();
        v.sort_by_key(|c| (!c.pinned, std::cmp::Reverse(c.updated)));
        v.into_iter().map(Chat::summary).collect()
    }, false)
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

pub fn chat(id: &str) -> Option<Chat> {
    let data = DATA.lock().unwrap();
    data.as_ref()?.1.chats.iter().find(|chat| chat.id == id).cloned()
}

pub fn chat_title(id: &str) -> Option<String> {
    let data = DATA.lock().unwrap();
    data.as_ref()?.1.chats.iter().find(|chat| chat.id == id).map(|chat| chat.title.clone())
}

pub fn chat_project(id: &str) -> Option<String> {
    let data = DATA.lock().unwrap();
    data.as_ref()?.1.chats.iter().find(|chat| chat.id == id).map(|chat| chat.project.clone())
}

pub(crate) fn chat_harness(id: &str) -> Option<String> {
    let data = DATA.lock().unwrap();
    data.as_ref()?.1.chats.iter().find(|chat| chat.id == id)?.harness_run.clone()
}

fn worktree_owner<'a>(data: &'a Data, chat: &'a Chat) -> Option<&'a Chat> {
    match &chat.parent {
        Some(parent) => data.chats.iter().find(|c| c.id == *parent && c.parent.is_none() && c.project == chat.project),
        None => Some(chat),
    }
}

pub fn chat_worktree(chat_id: &str) -> Option<ChatWorktree> {
    let g = DATA.lock().unwrap();
    let (_, data) = g.as_ref()?;
    let chat = data.chats.iter().find(|c| c.id == chat_id)?;
    worktree_owner(data, chat)?.worktree.clone()
}

pub fn chat_project_effective(chat_id: &str) -> Option<Project> {
    effective_workspace(chat_id).map(|(project, _)| project)
}

fn effective_workspace(chat_id: &str) -> Option<(Project, Option<String>)> {
    let g = DATA.lock().unwrap();
    let (path, data) = g.as_ref()?;
    let Some(chat) = data.chats.iter().find(|c| c.id == chat_id) else {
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
    })
}

pub fn create_worktree_chat(id: String, project: &str, title: &str, account: &str, worktree: ChatWorktree) -> Result<ChatSummary, String> {
    create_managed_chat(id, project, title, account, worktree, None)
}

pub(crate) fn create_managed_chat(id: String, project: &str, title: &str, account: &str, worktree: ChatWorktree,
    harness_run: Option<String>) -> Result<ChatSummary, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    if data.chats.iter().any(|c| c.id == id) { return Err("That chat already exists.".into()); }
    // Harness transcripts with pending workspace or history cleanup stay pinned.
    let expired = (data.chats.len() >= MAX_CHATS && harness_run.is_some())
        .then(|| data.chats.iter().enumerate()
            .filter(|(_, c)| c.harness_run.is_some() && c.worktree.is_none())
            .min_by_key(|(_, c)| c.updated).map(|(i, _)| i))
        .flatten();
    if data.chats.len() >= MAX_CHATS && expired.is_none() {
        return Err("Chat history is full. Remove a chat first.".into());
    }
    let (_, mut chat) = prepare_chat(data, None, &[], None, project, title, account)?;
    chat.id = id;
    chat.harness_run = harness_run;
    chat.rename(title)?;
    chat.worktree = Some(worktree);
    let summary = chat.summary_data();
    save_chat(path, data, expired, chat)?;
    Ok(summary)
}

pub(crate) fn is_worktree_workspace(root: &Path) -> bool {
    let g = DATA.lock().unwrap();
    let Some((path, data)) = g.as_ref() else { return false };
    let Some(data_dir) = path.parent() else { return false };
    data.chats.iter().filter(|chat| chat.parent.is_none()).any(|chat| {
        chat.worktree.as_ref().is_some_and(|worktree| {
            Path::new(&worktree.path) == root
                && checked_worktree_path(data_dir, chat, worktree).is_some()
        })
    })
}

fn checked_worktree_path(data_dir: &Path, chat: &Chat, worktree: &ChatWorktree) -> Option<()> {
    let root = Path::new(&worktree.path);
    #[cfg(windows)]
    if let Some(run) = &chat.harness_run {
        let data_dir = data_dir.canonicalize().ok()?;
        let relative = crate::harness::checkout_relative(&chat.project, run, &chat.id)?;
        let checkout = crate::tools::resolve_at(&data_dir, &relative, false).ok()?;
        return (checkout == root && Path::new(&worktree.root) == checkout && checkout.is_dir()).then_some(());
    }
    let checkout = crate::git::managed_worktree_root(data_dir, &chat.project, &chat.id, worktree).ok()?;
    let rel = root.strip_prefix(&checkout).ok()?;
    let resolved = crate::tools::resolve_at(&checkout, rel, false).ok()?;
    (resolved == root && resolved.is_dir()).then_some(())
}

pub(crate) fn with_recall_folder<T>(id: &str, f: impl FnOnce(&Path) -> T) -> Option<T> {
    let state = DATA.lock().unwrap();
    let (path, data) = state.as_ref()?;
    data.chats.iter().any(|c| c.id == id).then(|| f(path.parent().expect("chat store parent")))
}

pub fn context_share(id: &str) -> Option<(u64, bool)> {
    let data = DATA.lock().unwrap();
    let c = data.as_ref()?.1.chats.iter().find(|c| c.id == id)?;
    Some(c.context_share())
}

pub fn inspect_chats<T>(f: impl FnOnce(&[Chat], Option<&str>) -> T) -> T {
    with(|d| f(&d.chats, d.queue_pause.as_deref()), false)
}

pub fn queued_files() -> Vec<crate::attach::QueuedFile> {
    inspect_chats(|chats, _| chats.iter().flat_map(|c| c.input.queued_files().cloned()).collect())
}

pub fn pause_queue(reason: &str) -> Result<(), String> {
    let mut g = DATA.lock().unwrap();
    let Some((path, data)) = g.as_mut() else { return Ok(()); };
    if !data.chats.iter().any(|c| c.input.has_queue()) { return Ok(()); }
    // Keep it paused in memory even when the disk is unavailable.
    data.queue_pause = Some(reason.into());
    save_data(path, data).map_err(|e| e.to_string())
}

pub fn resume_queue(chat: Option<&str>) -> Result<(), String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    if chat.is_some_and(|id| !data.chats.iter().any(|c| c.id == id)) {
        return Err("That chat no longer exists.".into());
    }
    if data.chats.iter().any(|c| crate::chat::receipt::unresolved(c).is_some()) {
        return Err("Settle the uncertain delivery before resuming the queue.".into());
    }
    let pause = data.queue_pause.take();
    let mut previous = vec![];
    for c in &mut data.chats {
        if c.input.paused().is_some() {
            previous.push((c.id.clone(), c.input.clone()));
            c.input.resume();
        }
    }
    if pause.is_none() && previous.is_empty() { return Ok(()); }
    if let Err(e) = save_data(path, data) {
        data.queue_pause = pause;
        for (id, input) in previous {
            data.chats.iter_mut().find(|c| c.id == id).unwrap().input = input;
        }
        return Err(e.to_string());
    }
    Ok(())
}

pub fn has_uncertain_delivery() -> bool {
    DATA.lock().unwrap().as_ref().is_some_and(|(_, d)|
        d.chats.iter().any(|c| crate::chat::receipt::unresolved(c).is_some()))
}

/// Save the user's message and its reply together before sending. A failed save restores even
/// the history that would have been evicted by this turn.
/// `active`: chats with a running turn, never evicted at the history limit. `parent`: the chat
/// that started a new subagent chat.
#[cfg(test)]
pub fn start_turn(chat: Option<&str>, active: &[String], parent: Option<&str>, project: &str, title: &str, messages: [Message; 2], queued: Option<&str>) -> Result<String, String> {
    start_turn_for_account(chat, active, parent, project, title, messages, (queued, crate::accounts::DEFAULT))
}

pub fn start_turn_for_account(chat: Option<&str>, active: &[String], parent: Option<&str>, project: &str, title: &str, mut messages: [Message; 2], (queued, account): (Option<&str>, &str)) -> Result<String, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    if queued.is_some() && data.chats.iter().any(|c| crate::chat::receipt::unresolved(c).is_some()) {
        return Err("Settle the uncertain delivery before resuming the queue.".into());
    }
    let (index, mut next) = prepare_chat(data, chat, active, parent, project, title, account)?;
    if let Some(id) = queued { next.input.claim(id)?; }
    if next.url.is_some() && next.account_id != account && messages[0].handoff.is_none() {
        return Err("That Gemini conversation belongs to a different Google account.".into());
    }
    next.account_id = account.into();
    if parent.is_none() && messages[1].receipt.as_ref().is_none_or(|receipt| receipt.resend_of.is_none()) {
        next.pending_bangs.clear();
    }
    if messages[0].handoff.is_some() {
        next.compact_snapshot = None;
        next.snapshot_attempted = None;
        next.hollow_token = None;
        next.hollow_reply_id = None;
        next.hollow_turn_index = 0;
        next.turn_choice = None;
        if let Some(url) = next.url.take() {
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
    next.updated = now();
    for msg in &mut messages { msg.time.get_or_insert(next.updated); }
    next.messages.extend(messages);
    trim_messages(path, &mut next)?;
    save_chat(path, data, index, next)
}

fn trim_messages(path: &Path, next: &mut Chat) -> Result<(), String> {
    let mut over = next.messages.len().saturating_sub(MAX_MESSAGES);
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

pub fn enqueue_message(chat: Option<&str>, active: &[String], project: &Project, title: &str, account: &str,
                       enqueue: impl FnOnce(&mut Chat) -> Result<(), String>) -> Result<String, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let (index, mut next) = prepare_chat(data, chat, active, None, &project.id, title, account)?;
    enqueue(&mut next)?;
    save_chat(path, data, index, next)
}

fn prepare_chat(data: &Data, chat: Option<&str>, active: &[String], parent: Option<&str>,
                project: &str, title: &str, account: &str) -> Result<(Option<usize>, Chat), String> {
    if !data.projects.iter().any(|p| p.id == project) { return Err("That project no longer exists.".into()); }
    if parent.is_some_and(|id| !data.chats.iter().any(|c| c.id == id && c.project == project && c.parent.is_none())) {
        return Err("The subagent's parent chat no longer exists in this project.".into());
    }
    let mut fresh = None;
    if let Some(id) = chat {
        match data.chats.iter().position(|c| c.id == id && c.project == project) {
            Some(i) => return Ok((Some(i), data.chats[i].clone())),
            None if project == PLAIN && parent.is_none() && !data.chats.iter().any(|c| c.id == id) && reserved(id) => {
                fresh = Some(id.to_string());
            }
            None => return Err("That chat no longer exists.".into()),
        }
    }
    let oldest = if data.chats.len() >= MAX_CHATS {
        data.chats.iter().enumerate().filter(|(_, c)| (c.project != PLAIN || c.parent.is_some()) && !active.contains(&c.id) && Some(c.id.as_str()) != parent && !c.input.has_pending() &&
            c.worktree.is_none() && (c.harness_run.is_some() || crate::chat::receipt::unresolved(c).is_none()) && !data.chats.iter().any(|child| child.parent.as_ref() == Some(&c.id)))
            .min_by_key(|(_, c)| c.updated).map(|(i, _)| i)
    } else { None };
    if oldest.is_none() && data.chats.len() >= MAX_CHATS {
        return Err("Chat history is full. Finish or remove a chat first.".into());
    }
    Ok((oldest, Chat {
        id: fresh.unwrap_or_else(new_id), project: project.into(), title: title.into(), title_source: TitleSource::Prompt,
        pinned: false, archived: false, project_context_pending: false, prompt_version: 0, parent: parent.map(str::to_string), harness_run: None, worktree: None,
        url: None, hollow_token: None, hollow_reply_id: None, hollow_turn_index: 0, turn_choice: None, updated: now(), last_seen_at: None, reply_finished_at: None, messages: vec![], pending_bangs: vec![], agent_context: vec![], input: Default::default(), previous_urls: vec![], notebook: None,
        account_id: account.into(), compact_notes: None, fork_preamble: None, fork_reason: None, fork_from_url: None, fork_tokens: 0, compact_snapshot: None, snapshot_attempted: None, last_page: None, recall_archived: 0,
        goal: None, tokens_trimmed: 0, tokens_trimmed_estimated: false, interrupted: None, kept_paused: None,
    }))
}

pub(crate) fn save_bang(
    chat: Option<&str>, project: &str, title: &str, account: &str, active: &[String], entry: BangEntry,
) -> Result<ChatSummary, String> {
    let mut guard = DATA.lock().unwrap();
    let (path, data) = guard.as_mut().ok_or("Chats have not loaded.")?;
    let (index, mut next) = prepare_chat(data, chat, active, None, project, title, account)?;
    if next.parent.is_some() { return Err("Open a regular chat to run a local command.".into()); }
    if chat.is_none() { next.rename(title)?; }
    next.updated = entry.time;
    next.messages.push(Message {
        role: "bang".into(), text: entry.command.clone(), time: Some(entry.time),
        blocks: serde_json::json!({ "id": entry.id, "exit_code": entry.exit_code,
            "output": entry.output, "truncated": entry.truncated, "duration_ms": entry.duration_ms }),
        ..Default::default()
    });
    next.pending_bangs.push(entry);
    let excess = next.pending_bangs.len().saturating_sub(MAX_PENDING_BANGS);
    next.pending_bangs.drain(..excess);
    trim_messages(path, &mut next)?;
    let summary = next.summary_data();
    save_chat(path, data, index, next)?;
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

fn save_chat(path: &std::path::Path, data: &mut Data, index: Option<usize>, next: Chat) -> Result<String, String> {
    let id = next.id.clone();
    // A new chat without a project gets its folder before anything can work in it.
    let new = index.is_none_or(|i| data.chats[i].id != id);
    if new && next.project == PLAIN && next.parent.is_none() {
        let dir = plain_folder(path.parent().ok_or("The app data folder is unavailable.")?, &id);
        crate::files::check_folder_links(dir.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(&dir).map_err(|e| format!("The chat's folder could not be made: {e}"))?;
    }
    // A move and its children must survive a restart together.
    let mut children = Vec::new();
    if index.is_some_and(|i| !new && data.chats[i].project != next.project) {
        for (i, child) in data.chats.iter_mut().enumerate().filter(|(_, c)| c.parent.as_ref() == Some(&id)) {
            children.push((i, std::mem::replace(&mut child.project, next.project.clone())));
        }
    }
    let replaced = if let Some(i) = index {
        Some((i, std::mem::replace(&mut data.chats[i], next)))
    } else {
        data.chats.push(next);
        None
    };
    let pause = if data.chats.iter().any(|c| c.input.has_queue()) { None } else { data.queue_pause.take() };
    if let Err(e) = save_data(path, data) {
        if pause.is_some() { data.queue_pause = pause; }
        for (i, project) in children { data.chats[i].project = project; }
        if let Some((i, old)) = replaced { data.chats[i] = old; } else { data.chats.pop(); }
        return Err(e.to_string());
    }
    if let Some((_, old)) = replaced.filter(|(_, old)| old.id != id) {
        if let Some(root) = path.parent() {
            crate::chat::recall::remove(root, &old.id);
            if old.parent.is_none() { remove_plain_folder(root, &old.id); }
        }
    }
    Ok(id)
}

/// Create a fresh top-level chat in the source chat's project pre-loaded with a reviewed handoff preamble.
pub fn fork_chat(
    source_id: &str,
    active: &[String],
    title: String,
    preamble: String,
    from_url: Option<String>,
    from_tokens: u64,
) -> Result<ChatSummary, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let source = data
        .chats
        .iter()
        .find(|c| c.id == source_id)
        .ok_or("That chat no longer exists.")?;
    if source.parent.is_some() {
        return Err("Only top-level chats can be forked.".into());
    }
    let project = source.project.clone();
    let account = source.account_id.clone();
    let (index, mut next) = prepare_chat(data, None, active, None, &project, &title, &account)?;
    next.rename(&title)?;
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
            .and_then(|_| save_chat(path, data, index, next)) {
            remove_plain_folder(dir, &summary.id);
            return Err(e);
        }
    } else {
        save_chat(path, data, index, next)?;
    }
    Ok(summary)
}

/// Change the queued input of several chats in one write (a queue move across chats). `f` may change
/// only `input`; when it fails or the write fails, every chat's input is put back as it was.
pub fn update_inputs_atomic<T>(f: impl FnOnce(&mut [Chat]) -> Result<T, String>) -> Result<T, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let before: Vec<_> = data.chats.iter().map(|c| c.input.clone()).collect();
    let restore = |data: &mut Data| for (c, input) in data.chats.iter_mut().zip(before) { c.input = input; };
    let result = match f(&mut data.chats) {
        Ok(result) => result,
        Err(e) => { restore(data); return Err(e); }
    };
    if let Err(e) = save_data(path, data) {
        restore(data);
        return Err(e);
    }
    Ok(result)
}

/// Commit UI input and any associated reply change together before notifying the waiter or UI.
pub fn update_chat_atomic<T>(id: &str, f: impl FnOnce(&mut Chat) -> Result<T, String>) -> Result<T, String> {
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let i = data.chats.iter().position(|c| c.id == id).ok_or("That chat no longer exists.")?;
    let mut next = data.chats[i].clone();
    let result = f(&mut next)?;
    save_chat(path, data, Some(i), next)?;
    Ok(result)
}

pub fn hold_queue(id: &str) {
    with(|d| {
        if let Some(c) = d.chats.iter_mut().find(|c| c.id == id) {
            c.input.finish(Some("Chats could not be saved. Resume the queue when ready."));
        }
    }, false);
}

pub fn update_chat(id: &str, f: impl FnOnce(&mut Chat) -> Result<(), String>) -> Result<(), String> {
    let (updated, saved) = with_saved(|d| {
        let c = d.chats.iter_mut().find(|c| c.id == id).ok_or("That chat no longer exists.")?;
        f(c)?;
        c.updated = now();
        Ok::<(), String>(())
    }, true);
    updated.and(saved)
}

pub fn mark_seen(id: &str) -> Result<Option<Value>, String> {
    // Seeing a read chat changes nothing that matters (a later reply is newer still): no write,
    // since this runs on every chat switch and window focus.
    let unread = with(|d| d.chats.iter().find(|c| c.id == id).map(Chat::unread), false);
    if !unread.ok_or("That chat no longer exists.")? { return Ok(None); }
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

    fn summary_data(&self) -> ChatSummary {
        ChatSummary {
            id: self.id.clone(), project: self.project.clone(), title: self.title.clone(), updated: self.updated,
            account_id: self.account_id.clone(), pinned: self.pinned, archived: self.archived,
            waiting: self.input.waits(), unread: self.unread(), worktree: self.worktree.clone(),
            interrupted: self.interrupted_reply().is_some(),
        }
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
            None => m.blocks.as_array().map_or(m.blocks.is_null(), Vec::is_empty),
        };
        sent.then_some(m.id.as_str())
    }

    /// At start-up: remember a cut-off reply, unless the user kept this one paused before.
    fn note_interrupted(&mut self) {
        let cut = self.cut_off_reply().map(str::to_owned);
        if self.kept_paused.is_some() && self.kept_paused != cut { self.kept_paused = None; }
        let listed = self.parent.is_none() && self.harness_run.is_none() && !self.archived;
        self.interrupted = cut.filter(|id| listed && self.kept_paused.as_deref() != Some(id.as_str()));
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

    fn segment_start(&self) -> usize {
        self.messages.iter().rposition(|m| m.handoff.is_some()).unwrap_or(0)
    }

    pub fn context_share(&self) -> (u64, bool) {
        self.messages[self.segment_start()..].iter().fold((self.tokens_trimmed, self.tokens_trimmed_estimated), |(n, estimated), m| {
            (n.saturating_add(m.tokens.unwrap_or(0)), estimated || m.tokens_estimated)
        })
    }

    pub fn reply(&mut self, id: &str) -> Result<&mut Message, String> {
        self.messages.iter_mut().find(|m| !id.is_empty() && m.role == "gemini" && m.id == id)
            .ok_or_else(|| "That reply is no longer in the chat history.".into())
    }
}

/// Save a tool event with its reply, and what the call and its result added to the conversation.
pub fn add_tool(chat: &str, msg: &str, ev: Value, tokens: u64) -> Result<(), String> {
    update_chat(chat, |c| {
        let m = c.reply(msg)?;
        m.tools.push(ev);
        m.add_tokens(tokens);
        Ok(())
    })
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
    let data = DATA.lock().unwrap();
    let Some((_, d)) = data.as_ref() else { return vec![] };
    d.chats.iter().flat_map(|c| c.messages.iter().filter(|m| m.role == "gemini").flat_map(move |m| m.tools.iter()
        .filter(|t| t["name"] == "deep_research" && t["research"]["state"].as_str().is_some_and(|s| states.contains(&s)))
        .map(move |t| (c.id.clone(), m.id.clone(), t.clone()))))
        .collect()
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

impl Message {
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
    with(|d| d.chats.iter().filter(|c| c.account_id == account && c.harness_run.is_none()).filter_map(|c| {
        let url = c.url.clone()?;
        let project = c.parent.as_ref().and_then(|p| d.chats.iter().find(|o| o.id == *p)).map_or(&c.project, |o| &o.project).clone();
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
    }).collect(), false)
}

/// The Gemini conversations of the chats that match, current and earlier (harness runs delete their
/// own): what Gemini deletes when they are deleted here (notebooks.rs `forget`).
pub fn conversations(matches: impl Fn(&Chat) -> bool) -> Vec<String> {
    with(|d| d.chats.iter().filter(|c| c.harness_run.is_none() && matches(c))
        .flat_map(|c| c.url.iter().chain(&c.previous_urls).cloned().chain(
            c.messages.iter().flat_map(|m| &m.tools).filter(|t| t["name"] == "deep_research")
                .filter(|t| matches!(t["research"]["state"].as_str(), Some("planning" | "plan" | "changing" | "starting" | "running")))
                .filter_map(|t| t["research"]["conversation"].as_str()?.strip_prefix("c_"))
                .filter(|id| crate::binding::channel::is_hex_id(id)).map(|id| format!("/app/{id}"))
        )).collect(), false)
}

/// Record that the chat's conversations up to `url` are in `notebook`, without moving it in the list.
pub fn set_notebook(chat: &str, notebook: &str, url: &str) -> Result<(), String> {
    update_chat_atomic(chat, |c| {
        c.notebook = Some(NotebookPlace { id: notebook.into(), url: url.into() });
        Ok(())
    })
}

/// Delete a chat and its subagents' chats. Returns the queued messages that went with them, as
/// (chat, queued ID), for `chat::interaction::withdrawn`.
pub fn delete_chat(id: &str) -> Result<Vec<(String, String)>, String> {
    remove(None, |c| c.id == id || c.parent.as_deref() == Some(id))
}

fn remove(project: Option<&str>, matches: impl Fn(&Chat) -> bool) -> Result<Vec<(String, String)>, String> {
    let removed_files = crate::tools::checkpoints::removed::lock();
    let mut g = DATA.lock().unwrap();
    let (path, data) = g.as_mut().expect("store not loaded");
    let project = project.and_then(|id| data.projects.iter().position(|p| p.id == id))
        .map(|i| (i, data.projects.remove(i)));
    let mut removed = vec![];
    for i in (0..data.chats.len()).rev() {
        if matches(&data.chats[i]) { removed.push((i, data.chats.remove(i))); }
    }
    let pause = if data.chats.iter().any(|c| c.input.has_queue()) { None } else { data.queue_pause.take() };
    if let Err(e) = save_data(path, data) {
        if let Some((i, p)) = project { data.projects.insert(i, p); }
        for (i, c) in removed.into_iter().rev() { data.chats.insert(i, c); }
        if pause.is_some() { data.queue_pause = pause; }
        return Err(e.to_string());
    }
    let root = path.parent().map(std::path::Path::to_path_buf);
    drop(g);
    if let Some(root) = &root {
        for (_, chat) in &removed { crate::tools::checkpoints::removed::remove_chat(root, &chat.id); }
    }
    drop(removed_files);
    let mut dropped = vec![];
    for (_, c) in removed {
        crate::shell::forget_owned(&c.id);
        if let Some(root) = &root {
            crate::chat::recall::remove(root, &c.id);
            if c.parent.is_none() { remove_plain_folder(root, &c.id); }
        }
        // A workspace with its own folder has its own check history.
        if project.is_none() && (c.worktree.is_some() || c.project == PLAIN) {
            if let Err(error) = crate::checks::forget_chat(&c.project, &c.id) {
                crate::log::add(format!("checks: could not forget a deleted chat's runs ({error})"));
            }
        }
        for file in c.input.queued_files() { file.discard(); }
        dropped.extend(c.input.queued_ids().map(|queued| (c.id.clone(), queued.to_owned())));
    }
    Ok(dropped)
}

#[cfg(test)]
pub(crate) static TEST_STORE: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The note on card keys that starts a prompt (chat.rs), never a chat title.
pub const CARD_KEY_NOTE: &str = "For ask_user, step_for_you and exit_plan_mode: set key to";

#[cfg(test)]
mod tests {
    use super::{load_critical, save_critical};

    #[test]
    fn context_folder_aliases_are_safe_bounded_and_case_insensitively_unique() {
        use super::*;
        let occupied = |name: &str| ContextFolder { id: String::new(), name: name.into(), path: String::new() };
        for name in ["", ".", "..", "東京", "PRN", "nul.txt", "COM1.md", "LPT9"] {
            assert_eq!(context_alias(name, &[]), "folder", "{name}");
        }
        assert_eq!(context_alias("Design notes!", &[]), "Design-notes");
        assert_eq!(context_alias("Design notes", &[occupied("design-NOTES"), occupied("Design-notes-2")]), "Design-notes-3");
        let long = "A".repeat(60);
        let first = context_alias(&long, &[]);
        let second = context_alias(&long, &[occupied(&first)]);
        assert_eq!(first.len(), MAX_CONTEXT_ALIAS);
        assert_eq!(second.len(), MAX_CONTEXT_ALIAS);
        assert!(second.ends_with("-2"));
        assert!(valid_context_folder_name(&second));
    }

    #[test]
    fn context_folder_changes_are_validated_and_persisted_atomically() {
        use super::*;
        use std::fs;

        let _store = TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        let database = fixture.path().join("chats.json");
        load(database.clone()).unwrap();
        let project_root = fixture.path().join("workspace/project");
        let descendant = project_root.join("inside");
        let private = fixture.path().join(".progravity/EBWebView");
        for path in [&descendant, &private] { fs::create_dir_all(path).unwrap(); }
        let project = add_project(crate::browse::display_path(&project_root.canonicalize().unwrap()));
        let legacy = serde_json::to_value(&project).unwrap();
        assert!(legacy.get("context_folders").is_none());
        assert!(serde_json::from_value::<Project>(legacy).unwrap().context_folders.is_empty());

        let canonical = project_root.canonicalize().unwrap();
        let drive = canonical.ancestors().last().unwrap();
        for (path, reason) in [
            (drive, "filesystem root"),
            (project_root.as_path(), "outside the project"),
            (descendant.as_path(), "outside the project"),
            (project_root.parent().unwrap(), "outside the project"),
            (private.as_path(), "Progravity data folder"),
        ] {
            assert!(add_context_folder(&project.id, path).err().unwrap().contains(reason));
        }
        assert!(project_context_folders(&project.id).is_empty());

        let first_path = fixture.path().join("a/Reference notes");
        fs::create_dir_all(&first_path).unwrap();
        let first = add_context_folder(&project.id, &first_path).unwrap().context_folders.remove(0);
        assert_eq!(first.name, "Reference-notes");
        assert_eq!(first.path, crate::browse::display_path(&first_path.canonicalize().unwrap()));
        assert!(add_context_folder(&project.id, &first_path).err().unwrap().contains("already attached"));
        assert_eq!(resolve_context_folder(&project.id, &first.name), Some(first.clone()));
        assert!(resolve_context_folder(&project.id, "reference-notes").is_none());
        for index in 1..MAX_CONTEXT_FOLDERS {
            let path = fixture.path().join(index.to_string()).join("reference notes");
            fs::create_dir_all(&path).unwrap();
            let updated = add_context_folder(&project.id, &path).unwrap();
            assert_eq!(updated.context_folders[index].name, format!("reference-notes-{}", index + 1));
        }
        let extra = fixture.path().join("extra");
        fs::create_dir(&extra).unwrap();
        assert!(add_context_folder(&project.id, &extra).err().unwrap().contains("up to 5"));

        load(database.clone()).unwrap();
        assert_eq!(project_context_folders(&project.id).len(), MAX_CONTEXT_FOLDERS);
        let saved = fs::read(&database).unwrap();
        fs::remove_file(&database).unwrap();
        fs::create_dir(&database).unwrap();
        assert!(remove_context_folder(&project.id, &first.id).is_err());
        assert_eq!(resolve_context_folder(&project.id, &first.name), Some(first.clone()));
        fs::remove_dir(&database).unwrap();
        fs::write(&database, saved).unwrap();
        let updated = remove_context_folder(&project.id, &first.id).unwrap();
        assert_eq!(updated.context_folders.len(), MAX_CONTEXT_FOLDERS - 1);
        assert!(resolve_context_folder(&project.id, &first.name).is_none());
        assert!(first_path.is_dir());
        remove_project(&project.id, || {}).unwrap();
        assert!(project_context_folders(&project.id).is_empty());
    }

    #[test]
    fn unread_changes_only_with_saved_reply_completion_or_seen() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("chats.json");
        load(path.clone()).unwrap();
        let project = add_project(dir.0.display().to_string());
        let id = start_turn(None, &[], None, &project.id, "Prompt", Default::default(), None).unwrap();
        assert_eq!(chat_list()[0]["unread"], false, "older chats and unfinished replies are read");
        assert!(!update_chat_atomic(&id, |c| Ok(c.finish_reply(10, true))).unwrap());
        assert!(update_chat_atomic(&id, |c| Ok(c.finish_reply(10, false))).unwrap());
        load(path.clone()).unwrap();
        assert!(chat(&id).unwrap().unread(), "same-tick completion is persisted as unread");

        let tmp = path.with_extension("tmp");
        std::fs::create_dir(&tmp).unwrap();
        assert!(mark_seen(&id).is_err());
        assert!(chat(&id).unwrap().unread(), "failed save kept unread");
        std::fs::remove_dir(&tmp).unwrap();
        assert_eq!(mark_seen(&id).unwrap().unwrap()["unread"], false);
        load(path).unwrap();
        assert!(!chat(&id).unwrap().unread(), "seen is persisted");
    }

    #[test]
    fn chat_organization_migrates_and_commits_atomically() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("chats.json");
        load(path.clone()).unwrap();
        let from = add_project(dir.0.display().to_string());
        let to = add_project(dir.0.join("other").display().to_string());
        let messages = || [Message::default(), Message::default()];
        let id = start_turn(None, &[], None, &from.id, "First prompt", messages(), None).unwrap();
        let second = start_turn(None, &[], None, &from.id, "Other title", messages(), None).unwrap();
        let mut legacy: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        for chat in legacy["chats"].as_array_mut().unwrap() {
            chat.as_object_mut().unwrap().remove("pinned");
            chat.as_object_mut().unwrap().remove("archived");
        }
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        load(path.clone()).unwrap();
        let migrated = chat(&id).unwrap();
        assert!(!migrated.pinned && !migrated.archived);
        assert!(organize_chat(&id, |c| c.rename("   ")).is_err());
        organize_chat(&id, |c| {
            c.rename("  My Project Notes  ")?;
            c.save_gemini_title("Suggested title");
            c.updated = 0;
            c.pinned = true;
            c.agent_context.push("project:rule.md".into());
            Ok(())
        }).unwrap();
        assert_eq!(chat_list()[0]["id"], id);
        organize_chat(&id, |c| { c.archived = true; Ok(()) }).unwrap();
        assert_eq!(chat_list()[0]["id"], second);
        assert_eq!(chat_summaries(Some("  NOTES my  "))[0]["id"], id);
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        assert!(crate::chat::move_chat(&id, &to.id).is_err());
        assert_eq!(chat(&id).unwrap().project, from.id);
        std::fs::remove_dir(path.with_extension("tmp")).unwrap();
        assert!(crate::chat::move_chat(&id, "missing").is_err());
        crate::chat::move_chat(&id, &to.id).unwrap();
        load(path).unwrap();
        let restored = chat(&id).unwrap();
        assert_eq!(restored.project, to.id);
        assert!(restored.project_context_pending && restored.agent_context.is_empty());
        assert_eq!(restored.title, "My Project Notes");
        assert!(restored.pinned && restored.archived);
        assert_eq!(restored.messages.len(), 2);
        organize_chat(&id, |c| { c.pinned = false; c.archived = false; Ok(()) }).unwrap();
        assert_eq!(chat_list()[1]["id"], id);
        start_turn(Some(&id), &[], None, &to.id, "", messages(), None).unwrap();
        assert!(start_turn(Some(&id), &[], None, &from.id, "", messages(), None).is_err());
    }

    #[test]
    fn start_up_lists_cut_off_replies_once_and_keep_paused_sticks() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap();
        let dir = crate::agent_files::tests::Fixture::new();
        let path = dir.0.join("chats.json");
        load(path.clone()).unwrap();
        let project = add_project(dir.0.display().to_string()).id;
        let receipt = |delivery: &str| serde_json::json!({ "mode": "ask", "input_sha256": "h", "attempts": [], "delivery": delivery });
        let reply = |extra: Value| {
            let mut m = serde_json::json!({ "id": "r", "role": "gemini", "tools": [{ "name": "read_file" }] });
            m.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            m
        };
        let chat = |id: &str, last: Value, extra: Value| {
            let mut c = serde_json::json!({ "id": id, "project": project, "title": id, "updated": 1,
                "messages": [{ "role": "user", "text": "Do it." }, last] });
            c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            c
        };
        let none = serde_json::json!({});
        let mut chats: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        chats["chats"] = serde_json::json!([
            // Sent, steps saved, no end and no error: the app closed while Gemini worked.
            chat("cut", reply(serde_json::json!({ "receipt": receipt("delivered") })), none.clone()),
            // Saved before receipts and before end times: no answer means it was cut off.
            chat("legacy", reply(none.clone()), none.clone()),
            chat("legacy_answered", reply(serde_json::json!({ "blocks": [{ "t": "p", "c": [{ "s": "Done." }] }] })), none.clone()),
            chat("finished", reply(serde_json::json!({ "receipt": receipt("delivered"), "done": 5 })), none.clone()),
            chat("failed", reply(serde_json::json!({ "receipt": receipt("delivered"), "error": "Gemini stopped." })), none.clone()),
            // Never sent, or unsure whether it was (that one gets its own delivery card): not listed.
            chat("not_sent", reply(serde_json::json!({ "receipt": receipt("not_sent") })), none.clone()),
            chat("pending", reply(serde_json::json!({ "receipt": receipt("pending") })), none.clone()),
            chat("archived", reply(serde_json::json!({ "receipt": receipt("delivered") })), serde_json::json!({ "archived": true })),
            chat("child", reply(serde_json::json!({ "receipt": receipt("delivered") })), serde_json::json!({ "parent": "cut" })),
            chat("asked", serde_json::json!({ "role": "user", "text": "Hello" }), none.clone()),
        ]);
        std::fs::write(&path, serde_json::to_vec(&chats).unwrap()).unwrap();
        load(path.clone()).unwrap();
        let listed = || {
            let mut v: Vec<String> = chat_list().iter().filter(|c| c["interrupted"] == true)
                .map(|c| c["id"].as_str().unwrap().to_owned()).collect();
            v.sort();
            v
        };
        assert_eq!(listed(), ["cut", "legacy"]);

        // Keep paused: gone from the list now and after a restart; twice is harmless.
        organize_chat("cut", |c| c.keep_paused()).unwrap();
        organize_chat("cut", |c| c.keep_paused()).unwrap();
        assert_eq!(listed(), ["legacy"]);
        load(path.clone()).unwrap();
        assert_eq!(listed(), ["legacy"]);
        assert!(chat_list().iter().all(|c| c.get("interrupted").is_none() || c["id"] == "legacy"));

        // A new turn in the chat takes it off the list, while that turn runs and after.
        let messages = [Message::default(), Message { id: "r2".into(), role: "gemini".into(), ..Default::default() }];
        start_turn(Some("legacy"), &[], None, &project, "Continue where you stopped.", messages, None).unwrap();
        assert!(listed().is_empty());
        update_chat("legacy", |c| { c.reply("r2")?.done = Some(9); Ok(()) }).unwrap();
        load(path.clone()).unwrap();
        assert!(listed().is_empty());

        // A later cut-off reply in a chat kept paused before is listed again.
        update_chat("cut", |c| {
            c.messages.push(serde_json::from_value(serde_json::json!({ "role": "user", "text": "Next." })).unwrap());
            c.messages.push(serde_json::from_value(reply(serde_json::json!({ "id": "r3", "receipt": receipt("delivered") }))).unwrap());
            Ok(())
        }).unwrap();
        load(path).unwrap();
        assert_eq!(listed(), ["cut"]);
        assert!(organize_chat("missing", |c| c.keep_paused()).is_err());
    }

    #[test]
    fn gemini_title_is_saved_once_and_respects_user_renames() {
        let mut chat: super::Chat = serde_json::from_value(serde_json::json!({
            "id": "chat", "project": "project", "title": "First prompt", "updated": 0,
            "messages": [{"role": "user"}, {"role": "gemini", "id": "reply"}]
        })).unwrap();
        let mut renamed = chat.clone();
        renamed.title_source = super::TitleSource::User;
        renamed.title = "My title".into();
        renamed.save_gemini_title("Gemini suggestion");
        assert_eq!(renamed.title, "My title");
        chat.save_gemini_title("  ");
        assert!(chat.wants_gemini_title());
        chat.messages.extend([super::Message::default(), super::Message::default()]);
        chat.save_gemini_title("Later reply");
        assert_eq!(chat.title, "First prompt");
        chat.messages.truncate(2);
        chat.save_gemini_title("  Gemini title  ");
        let mut chat: super::Chat = serde_json::from_value(serde_json::to_value(chat).unwrap()).unwrap();
        chat.save_gemini_title("Another suggestion");
        assert_eq!(chat.title, "Gemini title");
    }

    #[test]
    fn a_card_key_gemini_puts_in_the_title_is_left_out() {
        let chat = |title: &str| {
            let mut c: super::Chat = serde_json::from_value(serde_json::json!({
                "id": "chat", "project": "project", "title": "First prompt", "updated": 0,
                "messages": [{"role": "user", "id": "HR2mVKMUcDhm"}, {"role": "gemini"}]
            })).unwrap();
            c.save_gemini_title(title);
            c.title
        };
        assert_eq!(chat("HR2mVKMUcDhm-1 Manual Step"), "Manual Step");
        assert_eq!(chat("Manual Step HR2mVKMUcDhm-12:"), "Manual Step");
        // Only this chat's own ids: a real word with a number stays, and so does a negative number.
        assert_eq!(chat("Construction-1 Plan"), "Construction-1 Plan");
        assert_eq!(chat("Temperature -5 Check"), "Temperature -5 Check");
        assert_eq!(chat("HR2mVKMUcDhm-1"), "First prompt");
        assert_eq!(chat("@Progravity (For ask_user, step_for_you and exit_plan_mode: set key to JLtCK4hmZ88x followed by a da"), "First prompt");
    }

    #[test]
    fn plain_chat_files_survive_failed_forks_and_history_eviction() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        load(dir.path().join("chats.json")).unwrap();
        let reserved_id = reserve_plain_chat().unwrap();
        let unused = chat_folder(reserved_id.id()).unwrap();
        drop(reserved_id);
        assert!(!unused.exists());
        let id = start_turn(None, &[], None, PLAIN, "plain", Default::default(), None).unwrap();
        let folder = chat_folder(&id).unwrap();
        let outside = dir.path().join("outside");
        std::fs::write(&outside, "private").unwrap();
        std::fs::hard_link(&outside, folder.join("copy")).unwrap();
        assert!(fork_chat(&id, &[], "fork".into(), "notes".into(), None, 0).is_err());
        assert_eq!(chat_list().len(), 1);
        assert_eq!(std::fs::read_dir(folder.parent().unwrap()).unwrap().count(), 1);
        std::fs::remove_file(folder.join("copy")).unwrap();
        std::fs::create_dir(folder.join(".agents")).unwrap();
        std::fs::write(folder.join(".agents/ignore"), "hidden").unwrap();
        assert!(fork_chat(&id, &[], "fork".into(), "notes".into(), None, 0).is_err());
        with(|d| d.chats.resize(MAX_CHATS, d.chats[0].clone()), false);
        assert!(start_turn(None, &[], None, PLAIN, "new", Default::default(), None).is_err());
        assert!(!valid_chat_id(".."));
        assert!(folder.join(".agents/ignore").exists());
    }

    #[test]
    fn chats_saved_by_an_older_version_keep_one_built_in_chats_project() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        // 1.0.7 drops the `plain` flag when it saves; a duplicate must collapse too.
        let old = serde_json::json!({ "id": "chats", "name": "Chats", "path": "x" });
        std::fs::write(&path, serde_json::json!({ "projects": [old, old], "chats": [] }).to_string()).unwrap();
        load(path).unwrap();
        let plain: Vec<_> = projects().into_iter().filter(|p| p.id == PLAIN).collect();
        assert_eq!(plain.len(), 1);
        assert!(plain[0].plain);
        assert_eq!(plain[0].path, dir.path().join(PLAIN_DIR).to_string_lossy());
    }

    #[test]
    fn notebook_work_lists_each_conversation_not_yet_in_its_projects_notebook() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        let chat = |id: &str, project: &str, extra: serde_json::Value| {
            let mut c = serde_json::json!({ "id": id, "project": project, "title": id, "updated": 0, "messages": [], "account_id": "a" });
            c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            c
        };
        let place = |id: &str, url: &str| serde_json::json!({ "id": id, "url": url });
        let chats = serde_json::json!({ "projects": [], "chats": [
            chat("new", "p", serde_json::json!({ "url": "/app/aa" })),
            chat("handoff", "p", serde_json::json!({ "url": "/app/b3", "previous_urls": ["/app/b1", "/app/b2"], "notebook": place("N", "/app/b1") })),
            chat("done", "p", serde_json::json!({ "url": "/app/cc", "notebook": place("N", "/app/cc") })),
            chat("moved", "q", serde_json::json!({ "url": "/app/d2", "previous_urls": ["/app/d1"], "notebook": place("N", "/app/d2") })),
            chat("unsent", "p", serde_json::json!({})),
            chat("other-account", "p", serde_json::json!({ "url": "/app/ee", "account_id": "b" })),
            chat("harness", "p", serde_json::json!({ "url": "/app/ff", "harness_run": "r" })),
            chat("subagent", "x", serde_json::json!({ "url": "/app/gg", "parent": "moved" })),
        ]});
        std::fs::write(&path, chats.to_string()).unwrap();
        load(path).unwrap();
        let ids = |p: &str| match p { "p" => Some("N".to_string()), "q" => Some("M".to_string()), _ => None };
        let work = notebook_work("a", ids);
        let found: Vec<(&str, &str, Vec<&str>, Option<&str>)> = work.iter()
            .map(|w| (w.chat.as_str(), w.project.as_str(), w.urls.iter().map(String::as_str).collect(), w.moved_to.as_deref())).collect();
        assert_eq!(found, [
            ("new", "p", vec!["/app/aa"], None),
            // Only what started after the last move, newest first.
            ("handoff", "p", vec!["/app/b3", "/app/b2"], Some("N")),
            // Moved to another project: all of it goes to that project's notebook.
            ("moved", "q", vec!["/app/d2", "/app/d1"], Some("N")),
            // A subagent's chat goes with its parent's project.
            ("subagent", "q", vec!["/app/gg"], None),
        ]);
        // A project without a notebook yet moves everything.
        assert_eq!(notebook_work("a", |_| None).len(), 5);
        set_notebook("new", "N", "/app/aa").unwrap();
        assert!(notebook_work("a", ids).iter().all(|w| w.chat != "new"));
    }

    #[test]
    fn handoff_and_retry_survive_restart_and_old_turns_leave_the_ring() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("progravity-handoff-{}", new_id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("chats.json");
        load(path.clone()).unwrap();
        let p = add_project(dir.display().to_string());
        let user = |text: &str| Message { role: "user".into(), text: text.into(), ..Default::default() };
        let reply = |id: &str, tokens| Message { id: id.into(), role: "gemini".into(), tokens: Some(tokens), ..Default::default() };
        let id = start_turn(None, &[], None, &p.id, "t", [user("Goal"), reply("old", 400_000)], None).unwrap();
        record_context_url(&id, "old", "/app/old", None).unwrap();
        crate::chat::recall::save_output(&id, "hello", "Hello from the project action.").unwrap();
        update_chat_atomic(&id, |c| {
            c.compact_notes = Some("Verify first".into());
            c.compact_snapshot = Some(crate::chat::handoff::Snapshot { url: "/app/old".into(), text: "Check the previous fixture.".into() });
            c.reply("old")?.tools.push(serde_json::json!({
                "name":"run_action","args":{"name":"hello"},"ok":true,"summary":"exit 0","recall_output":"hello"
            }));
            c.tokens_trimmed = 5000;
            c.tokens_trimmed_estimated = true;
            Ok(())
        }).unwrap();
        assert_eq!(context_share(&id), Some((405_000, true)));
        let h = crate::chat::handoff::prepare(&chat(&id).unwrap(), None, true, crate::accounts::DEFAULT, &dir).unwrap();
        assert_eq!(h.snapshot.as_deref(), Some("Check the previous fixture."));
        let label = h.preamble.find("Gemini's notes from the previous conversation").unwrap();
        assert!(h.preamble.find("Command (exit 0): Project action hello").unwrap() < label);
        assert!(label < h.preamble.find("Verify first").unwrap());
        let tmp = path.with_extension("tmp");
        std::fs::create_dir(&tmp).unwrap();
        assert!(start_turn(Some(&id), &[], None, &p.id, "",
            [Message { handoff: Some(h.clone()), ..user("unsaved") }, reply("unsaved", 0)], None).is_err());
        std::fs::remove_dir(tmp).unwrap();
        let before = chat(&id).unwrap();
        assert_eq!(before.url.as_deref(), Some("/app/old"));
        assert_eq!(before.compact_notes.as_deref(), Some("Verify first"));
        assert!(before.previous_urls.is_empty());
        assert_eq!(context_share(&id), Some((405_000, true)));
        let start = |text: &str, reply_id: &str, handoff| start_turn(Some(&id), &[], None, &p.id, "",
            [Message { handoff, ..user(text) }, reply(reply_id, 0)], None).unwrap();
        start("first attempt", "first", Some(h.clone()));
        load(path.clone()).unwrap();
        let c = chat(&id).unwrap();
        assert!(c.url.is_none() && c.compact_notes.is_none());
        assert_eq!(c.previous_urls, ["/app/old"]);
        assert_eq!(context_share(&id), Some((0, false)));
        let retry = crate::chat::handoff::prepare(&c, None, true, crate::accounts::DEFAULT, &dir).unwrap();
        assert_eq!(retry.preamble, h.preamble);
        assert_eq!(retry.preamble_tokens, h.preamble_tokens);
        assert_eq!(retry.previous.as_deref(), Some("/app/old"));
        assert_eq!(retry.snapshot, h.snapshot);
        start("retry", "retry", Some(retry));
        add_tokens(&id, "retry", 99).unwrap();
        record_context_url(&id, "retry", "/app/new", None).unwrap();
        load(path).unwrap();
        let c = chat(&id).unwrap();
        assert_eq!(c.url.as_deref(), Some("/app/new"));
        assert_eq!(c.previous_urls, ["/app/old"]);
        assert_eq!(c.messages.iter().filter(|m| m.handoff.is_some()).count(), 1);
        assert_eq!(context_share(&id), Some((99, false)));
        update_chat_atomic(&id, |c| { c.messages.resize(MAX_MESSAGES, reply("later", 0)); Ok(()) }).unwrap();
        start("follow up", "followup", None);
        assert_eq!(context_share(&id), Some((99, false)), "evicting old turns never adds them back");
        assert_eq!(chat(&id).unwrap().goal.as_deref(), Some("Goal"));
        let recall = crate::chat::recall::call(&id, &dir, &serde_json::json!({"query":"hello project action"}),
            std::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
        let item = &recall["items"][0]["id"];
        let result = crate::chat::recall::call(&id, &dir, &serde_json::json!({"id":item}),
            std::time::Instant::now() + std::time::Duration::from_secs(5)).unwrap();
        assert!(result["text"].as_str().unwrap().contains("Hello from the project action."));
        delete_chat(&id).unwrap();
        assert!(!dir.join("recall").join(&id).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn json_store_distinguishes_missing_corrupt_and_locked() {
        use std::os::windows::fs::OpenOptionsExt;
        let fixture = crate::agent_files::tests::Fixture::new();
        let path = fixture.0.join("settings.json");
        let load = || load_critical::<u32>(&path, |_| true);
        assert_eq!(load().unwrap(), None);
        std::fs::write(&path, b"{broken").unwrap();
        assert!(load().unwrap_err().contains("is corrupt"));
        assert!(save_critical(&path, &42_u32, |_| true).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
        let lock = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        let error = load().unwrap_err();
        assert!(error.contains("is locked"), "{error}");
        assert!(save_critical(&path, &42_u32, |_| true).is_err());
        drop(lock);
        assert_eq!(std::fs::read(&path).unwrap(), b"{broken");
    }

    #[cfg(windows)]
    #[test]
    fn last_good_copy_restores_only_a_corrupt_main_file() {
        use std::os::windows::fs::OpenOptionsExt;
        let fixture = crate::agent_files::tests::Fixture::new();
        let path = fixture.0.join("settings.json");
        let load = || load_critical::<u32>(&path, |_| true);
        save_critical(&path, &1_u32, |_| true).unwrap();
        save_critical(&path, &2_u32, |_| true).unwrap();
        assert_eq!(load().unwrap(), Some(2));
        let lock = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
        assert!(load().is_err(), "a backup must not hide a live lock");
        drop(lock);
        std::fs::write(&path, b"{broken").unwrap();
        assert_eq!(load().unwrap(), Some(1));
        assert_eq!(std::fs::read(&path).unwrap(), b"1");
        let preserved = std::fs::read_dir(&fixture.0).unwrap().flatten().find(|entry|
            entry.file_name().to_string_lossy().starts_with("settings.json.bad-")).unwrap();
        assert_eq!(std::fs::read(preserved.path()).unwrap(), b"{broken");
        std::fs::remove_file(&path).unwrap();
        assert_eq!(load().unwrap(), None, "a missing main file means first run");
    }

    #[test]
    fn failed_atomic_save_surfaces_and_keeps_the_main_file() {
        let fixture = crate::agent_files::tests::Fixture::new();
        let path = fixture.0.join("settings.json");
        save_critical(&path, &1_u32, |_| true).unwrap();
        std::fs::create_dir(path.with_extension("tmp")).unwrap();
        let error = save_critical(&path, &2_u32, |_| true).unwrap_err();
        assert!(error.contains("Could not save settings.json"), "{error}");
        assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(1));
    }

    #[test]
    fn chat_store_preserves_late_events_and_migrates_legacy_fields() {
        let _store = super::TEST_STORE.lock().unwrap();
        let dir = std::env::temp_dir().join(format!("progravity-store-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("chats.json");
        super::load(path.clone()).unwrap();
        let p = super::add_project(dir.display().to_string());
        let reply = |id: &str| super::Message { id: id.into(), role: "gemini".into(), ..Default::default() };
        let id = super::start_turn(None, &[], None, &p.id, "t", [reply("r1"), reply("r2")], None).unwrap();
        super::add_tool(&id, "r1", serde_json::json!({ "name": "late" }), 40).unwrap();
        assert!(super::add_tool(&id, "", serde_json::json!({}), 0).is_err());
        super::add_tokens(&id, "r1", 60).unwrap();
        super::record_context_url(&id, "r1", "/app/original", None).unwrap();
        let before_retry = super::add_tokens(&id, "r1", 25).unwrap();
        assert_eq!(before_retry, 100);
        let previous = Some(("/app/original", before_retry));
        super::record_context_url(&id, "r1", "/app/original", previous).unwrap();
        assert_eq!(super::context_share(&id), Some((125, false)), "uncertain retry keeps the original share");
        super::add_tokens(&id, "r1", 5).unwrap();
        super::record_context_url(&id, "r1", "/app/retry", previous).unwrap();
        super::record_context_url(&id, "r1", "/app/retry", previous).unwrap();
        assert_eq!(super::context_share(&id), Some((30, false)), "a confirmed retry drops the old share once and keeps new calls");
        super::add_tokens(&id, "r1", 75).unwrap();
        super::remove_tokens(&id, "r1", 75).unwrap();
        assert_eq!(super::context_share(&id), Some((30, false)), "a known unsent prompt leaves the prior reply and calls intact");
        // Before the input tools, chats had no input field and replies had no user_responses.
        let mut legacy: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        legacy["chats"][0].as_object_mut().unwrap().remove("input").unwrap();
        legacy["projects"][0].as_object_mut().unwrap().remove("instructions_enabled").unwrap();
        std::fs::write(&path, serde_json::to_vec(&legacy).unwrap()).unwrap();
        super::load(path.clone()).unwrap(); // what a restart reads back
        assert!(!super::chat(&id).unwrap().input.has_pending());
        assert!(super::project(&p.id).unwrap().instructions_enabled);
        super::set_project_instructions(&p.id, false).unwrap();
        super::load(path.clone()).unwrap();
        assert!(!super::project(&p.id).unwrap().instructions_enabled);
        let m = super::chat(&id).unwrap().messages;
        assert!(m[0].instructions.is_empty());
        assert_eq!((m[0].tools.len(), m[1].tools.len()), (1, 0), "a late event goes to its own reply, never the newest");
        super::update_chat(&id, |c| { c.messages.resize(super::MAX_MESSAGES, reply("old")); Ok(()) }).unwrap();
        super::start_turn(Some(&id), &[], None, &p.id, "", [reply("u"), reply("new")], None).unwrap();
        assert!(super::add_tool(&id, "r1", serde_json::json!({}), 0).is_err(), "trimmed reply");
        let c = super::chat(&id).unwrap();
        // r1 keeps its counted 30; r2's migrated estimate also survives trimming.
        assert_eq!(c.tokens_trimmed, 30 + m[1].tokens.unwrap());
        assert!(c.tokens_trimmed_estimated);
        assert!(super::add_tool("missing", "new", serde_json::json!({}), 0).is_err());
        // A concurrent second chat must never evict the first one's reply at the history limit.
        super::with(|d| {
            d.chats[0].updated = 0;
            let filler = super::Chat { id: "idle".into(), updated: 1, ..d.chats[0].clone() };
            d.chats.resize(super::MAX_CHATS, filler);
        }, false);
        super::start_turn(None, std::slice::from_ref(&id), None, &p.id, "second", [reply("u"), reply("second")], None).unwrap();
        assert!(super::chat(&id).is_some());
        assert!(super::start_turn(None, &[], Some("deleted"), &p.id, "", [reply("u"), reply("r")], None).is_err());
        let child = super::start_turn(None, &[], Some(&id), &p.id, "child", [reply("u"), reply("r")], None).unwrap();
        assert!(super::chat(&id).is_some(), "a worker cannot evict its own parent");
        assert!(super::chat_list().iter().all(|c| c["id"] != child));
        super::with(|d| d.chats.retain(|c| c.id == id), false);
        // A save that fails is reported (the folder is gone, and a file now sits where it was).
        std::fs::remove_dir_all(&dir).unwrap();
        std::fs::write(&dir, b"x").unwrap();
        assert!(super::set_project_instructions(&p.id, true).is_err());
        assert!(!super::project(&p.id).unwrap().instructions_enabled);
        assert!(super::add_tool(&id, "new", serde_json::json!({}), 0).is_err());
        assert!(super::start_turn(Some(&id), &[], None, &p.id, "", [reply("u2"), reply("unsent")], None).is_err());
        assert_eq!(super::chat(&id).unwrap().messages.last().unwrap().id, "new");
        assert!(super::start_turn(None, &[], None, &p.id, "", [reply("u3"), reply("unsent")], None).is_err());
        assert_eq!(super::chat_list().len(), 1);
        std::fs::remove_file(&dir).unwrap();
    }
}

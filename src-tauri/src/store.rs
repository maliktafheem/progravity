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

const MAX_MESSAGES: usize = 200;
const MAX_PENDING_BANGS: usize = 5;
pub const MAX_CONTEXT_FOLDERS: usize = 5;
const MAX_CONTEXT_ALIAS: usize = 48;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
pub struct ContextFolder {
    pub id: String,
    pub name: String,
    pub path: String,
    /// The user lets Gemini change files and run commands there. A new folder is to read only.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub write: bool,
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
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::permissions::saved_rules")]
    pub permission_rules: Vec<crate::permissions::PermissionRule>,
    /// Programs the user allowed in Auto, which asks about each once (shell/programs.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty", deserialize_with = "crate::shell::programs::saved")]
    pub known_programs: Vec<String>,
    /// SHA-256 of the exact `.agents/hooks.json` / `.agents/mcp.json` text the owner approved.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub approved_configs: std::collections::BTreeMap<String, String>,
    /// The chat where the user opens the project (main_chat.rs). It may be archived or in the bin: see [`main_chat`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_chat: Option<String>,
    /// What the user wants to reach in the project, one line. It stands above the main chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goal: Option<String>,
    /// The named action that runs by itself after a reply that changed files (chat/autocheck.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_check: Option<String>,
    /// Gemini hears of type errors right after an edit, from the language servers the user allowed (type_errors.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub type_errors: Option<crate::type_errors::Allowed>,
    /// Notes Gemini offered for memory and the user said no to (agent_files/memory.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub declined_notes: Vec<String>,
    /// The built-in home of chats without a project ([`PLAIN`]): each of its chats works in a
    /// folder of its own, `<path>/<chat id>`, deleted with the chat.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub plain: bool,
}

fn instructions_enabled() -> bool { true }

impl Project {
    /// A project at `path`, named after its folder, with nothing allowed or approved yet.
    pub(crate) fn new(id: String, path: String) -> Self {
        let name = Path::new(&path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(path.clone());
        Self { id, name, path, instructions_enabled: true, context_folders: Vec::new(),
            permission_rules: Vec::new(), known_programs: Vec::new(), approved_configs: Default::default(), main_chat: None, goal: None, auto_check: None, type_errors: None, declined_notes: Vec::new(), plain: false }
    }
}

/// The id of the built-in project that holds chats without a project. The sidebar
/// lists its chats as Chats.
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
    /// `blocks` is the text so far of a reply that has not ended: it is still running, or the app closed.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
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
    /// The reply has an error, but it ended in Gemini's conversation, which goes on from it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub continued: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub account_note: Option<String>,
    /// Gemini applied one of the account's own skills (Customize › Skills) in this reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub skills: bool,
    /// On a reply: documents that appeared or changed while it worked and that no step names (chat/made.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<String>,
    /// On a reply: its file edits that Undo took back, each path with the reply whose Undo did it
    /// (tools/checkpoints.rs `mark_undone`), so the receipt never claims a change that is gone.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub undone: std::collections::BTreeMap<String, String>,
    /// On a reply that worked in a copy of the project: what became of its changes (chat/apart.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apart: Option<crate::git::copies::State>,
    /// On a reply: the project files it read, wrote or was told about, each with the version its conversation knows
    /// from then on (chat/noticed.rs). Never leaves the store.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub knows: std::collections::BTreeMap<String, String>,
    /// On a reply: what changed in the project, or in its instructions and notes, that its message told Gemini about.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub noticed: Vec<crate::chat::noticed::Noticed>,
    /// On a reply: the project's automatic check that ran after it (chat/autocheck.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_check: Option<crate::chat::autocheck::Checked>,
    /// On a reply that offered a note for memory (`remember` with `suggest`): whether the user kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note_answer: Option<bool>,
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
    /// The app sent this message by itself because background work had news (chat/wake.rs): what the thread
    /// shows in its place. An older version shows `text`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub wake: Vec<crate::chat::wake::News>,
    /// In a subagent's chat: the user's own words to it (agents/words.rs). Its task and the app's messages are not.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub said: bool,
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
    /// Text the user took over from a page instead of a command's output: `command` says what it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub page: Option<String>,
    /// It came while a reply was being written, which stays the chat's last message: its own message is made right
    /// before the user's next one ([`Chat::file_bangs`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub later: bool,
    /// Gemini got it with a message the user sent into that reply.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub told: bool,
}

impl BangEntry {
    fn message(&self) -> Message {
        Message {
            role: "bang".into(), text: self.command.clone(), time: Some(self.time),
            blocks: serde_json::json!({ "id": self.id, "exit_code": self.exit_code,
                "output": self.output, "truncated": self.truncated, "duration_ms": self.duration_ms, "page": self.page }),
            ..Default::default()
        }
    }
}

/// A Git worktree that a chat works in: its own one on a branch, which the user made, or a copy of the project for as
/// long as another chat or subagent works in the project's folder (git/copies.rs).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct ChatWorktree {
    pub root: String,
    pub path: String,
    /// Empty: a copy.
    pub branch: String,
    pub base: String,
    /// The files of a copy that clash with the project, which Gemini settles there now.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub clashed: Vec<String>,
}
impl ChatWorktree {
    pub(crate) fn is_copy(&self) -> bool { self.branch.is_empty() }
}

#[derive(Serialize, Deserialize)]
pub struct CopyOf {
    /// The files that clash with the project, which Gemini settles in the copy.
    settles: Vec<String>,
    /// Why its changes did not come back.
    why: Option<String>,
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
    /// It works in a copy of the project, or its changes are still there (chat/apart.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<CopyOf>,
    /// The app closed while Gemini was on this chat's last reply (found at start-up, until a new turn
    /// starts or the user keeps it paused). The app lists these and never resumes one by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub interrupted: bool,
    /// The chat's own mode (`Chat::permission`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<crate::chat::Permission>,
    /// How Gemini answers here (`Chat::style`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// The chat's file could not be read: why, and where it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unread_file: Option<String>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Chat {
    pub id: String,
    pub project: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "TitleSource::is_prompt", deserialize_with = "saved_title_source")]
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
    /// What its Gemini conversation knows of being the project's main chat (main_chat.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub main_told: Option<String>,
    /// How Gemini answers here (prompts.rs `styles`). None: as it does without a style.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    /// The instructions, rules and notes its Gemini conversation has, by their names (chat/noticed.rs).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_told: Option<std::collections::BTreeMap<String, String>>,
    /// A subagent's chat: the chat that started it (agents.rs). Not listed in the sidebar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<ChatWorktree>,
    /// Gemini's path for this conversation, e.g. /app/0123abcd.
    pub url: Option<String>,
    /// `url` when Google has stopped its last reply, which was cut off here: the conversation takes the next message,
    /// also after the app started again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stopped_url: Option<String>,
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
    /// What Gemini may do here without asking, as the user chose for this chat (chat/chosen.rs). None before
    /// its first message.
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "saved_permission")]
    pub permission: Option<crate::chat::Permission>,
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
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "saved_fork_reason")]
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
    /// Commands that go on after a reply, until Gemini has heard their end (chat/wake.rs).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub background: Vec<crate::chat::wake::Kept>,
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
    /// It has no Gemini conversation to go on in: its next message starts one with a summary (handoff.rs).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "saved_detached")]
    pub detached: Option<Detached>,
}

/// Why a chat is without its Gemini conversations.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Detached {
    /// They were deleted with it, and it came back from the bin (chat/bin.rs).
    Bin,
    /// It came from an export, and they may belong to another computer's chat (portable.rs).
    Import,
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

/// chats.json as it is read.
#[derive(Deserialize, Default)]
struct Whole {
    /// The app version that saved the file. Older versions do not write it, and drop it.
    #[serde(default)]
    saved_by: Option<String>,
    projects: Vec<Project>,
    chats: Vec<Chat>,
}

/// chats.json as it is written.
#[derive(Serialize)]
struct WholeRef<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    saved_by: &'a Option<String>,
    projects: &'a [Project],
    chats: Vec<&'a Chat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    queue_pause: &'a Option<String>,
}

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

    /// A message somewhere waits for the user to say whether it reached Gemini.
    fn uncertain(&self) -> bool { self.rows.iter().any(|r| r.unresolved.is_some()) }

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
        let stamp = files::save(history, &slot.chat, &self.projects)?;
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
    let unsaved = data.held.values().any(|s| s.unsaved);
    if let Some(files) = &mut data.files { files.try_late = None; }
    if unsaved { let _ = data.save(path, &[]); }
    if data.files.as_ref().is_some_and(|f| f.index_due.is_some()) { tend::index_now(path, data); }
}

/// A saved word from a fixed list. One this version does not know (a newer one wrote it, and the user
/// went back) reads as `unknown` instead of making the whole file unreadable. `unknown` must be the
/// careful choice: never delivered, approved or allowed.
pub(crate) fn word_or<'de, D: serde::Deserializer<'de>, T: DeserializeOwned>(d: D, unknown: T) -> Result<T, D::Error> {
    Ok(serde_json::from_value(Value::deserialize(d)?).unwrap_or(unknown))
}

// The user's own title is the one Gemini never replaces.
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
    data.queue_pause = data.has_queue().then(|| "The app restarted. Press Continue to send what waits.".into());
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

use std::{collections::BTreeMap, io::{self, Read}, path::Path, time::{Duration, Instant}};
use serde::de::DeserializeOwned;

/// What this process last read or wrote as each store file. Its lock covers validation, backup and
/// replacement as one operation across app threads.
static JSON_IO: Mutex<BTreeMap<PathBuf, Known>> = Mutex::new(BTreeMap::new());

/// A store file whose content is known to be good. While its size and time have not changed, a save
/// need not read and check the whole file again.
struct Known {
    hash: u64,
    len: u64,
    modified: std::time::SystemTime,
}

impl Known {
    fn new(hash: u64, file: &std::fs::File) -> io::Result<Self> {
        let meta = file.metadata()?;
        Ok(Self { hash, len: meta.len(), modified: meta.modified()? })
    }
    /// The file, held against other writers, if it is still the known one.
    fn open(&self, path: &Path) -> Option<std::fs::File> {
        let file = open_json(path).ok()?;
        let now = Self::new(self.hash, &file).ok()?;
        (now.len == self.len && now.modified == self.modified).then_some(file)
    }
}

fn content_hash(bytes: &[u8]) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::hash::DefaultHasher::new();
    hasher.write(bytes);
    hasher.finish()
}

/// The waits between tries when another program holds a file: about a second in all.
const HELD_WAITS: [u64; 7] = [10, 20, 40, 80, 150, 300, 400];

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

enum ReadJson<T> {
    Missing,
    Good(T, Vec<u8>, std::fs::File),
    Corrupt(Vec<u8>, std::fs::File),
}

fn store_name(path: &Path) -> &str {
    match path.file_name().and_then(std::ffi::OsStr::to_str) {
        Some(name @ ("chats.json" | "settings.json" | "connection.json" | "agents.json" | "project-actions.json" | "schedules.json" | "projects.json" | "notebooks.json")) => name,
        _ if path.parent().and_then(Path::file_name).is_some_and(|p| p == "check-results") => "saved check results",
        _ => "saved state",
    }
}

fn unreadable(name: &str, error: io::Error) -> String {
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
thread_local!(static READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) });

fn read_json<T: DeserializeOwned>(path: &Path, name: &str, limit: u64, valid: impl Fn(&T) -> bool) -> Result<ReadJson<T>, String> {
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

fn corrupt(name: &str) -> String {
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
    if !matches!(read_json::<T>(path, name, limit, |_| true)?, ReadJson::Corrupt(..)) { return load_json(path, limit); }
    set_aside(path)?;
    crate::log::add(format!("store: set a damaged {name} aside"));
    notify(&format!("The file with {} was damaged, so Progravity started without it. It is kept in Progravity's data folder.", contents(name)));
    Ok(None)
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

/// Where a save puts a second name for the old file while it replaces it ([`Target::Keeping`]).
fn backup_stage(path: &Path) -> PathBuf {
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
            if let Ok(known) = Known::new(content_hash(&bytes), &guard) { io.insert(path.into(), known); }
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
fn restore_missing<T: DeserializeOwned>(path: &Path) -> Result<Option<T>, String> {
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
fn set_aside_path(path: &Path) -> PathBuf {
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
fn contents(name: &str) -> &'static str {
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

fn say_restored(name: &str, was: &str, more: &str) {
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
fn save_as<T: DeserializeOwned>(path: &Path, value: &impl Serialize, valid: impl Fn(&T) -> bool, replace_backup: bool) -> Result<(), String> {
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
            if let Some(Ok(known)) = previous.map(|guard| Known::new(hash, &guard)) { io.insert(path.into(), known); }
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
            Ok(known) => { io.insert(path.into(), known); }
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
                        if io.len() >= 256 { io.clear(); }
                        io.insert(path.into(), known);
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
                if io.len() >= 256 { io.clear(); }
                io.insert(path.into(), known);
            }
            Err(_) => { io.remove(path); }
        }
        Ok(())
    })();
    if let Err(error) = &result { report_error(error); }
    result
}

fn save_error(name: &str, error: io::Error) -> String {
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
static EARLY: Mutex<Option<Vec<String>>> = Mutex::new(Some(Vec::new()));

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
thread_local!(static NOTICES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) });

enum Target {
    Unchecked,
    New,
    Existing(std::fs::File),
    /// Like `Existing`; the file that is replaced stays under this backup's name.
    Keeping(std::fs::File, PathBuf),
}

pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    write_atomic_with(path, bytes, Target::Unchecked)
}

fn write_atomic_with(path: &Path, bytes: &[u8], target: Target) -> io::Result<()> {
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
                Err(_) => { let _ = std::fs::remove_file(&stage); }
            }
        }
        replaced
    });
    if result.is_err() { let _ = std::fs::remove_file(tmp); }
    result
}

/// Give the file at `path` the name `to` as well, so replacing `path` leaves the old file there. A
/// disk without hard links gets a copy.
fn second_name(path: &Path, to: &Path) -> io::Result<()> {
    std::fs::hard_link(path, to).or_else(|_| copy_whole(path, to))
}

fn copy_whole(path: &Path, to: &Path) -> io::Result<()> {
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

pub fn now() -> u64 {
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

pub fn resume_queue(chat: Option<&str>) -> Result<(), String> {
    let paused: Vec<String> = inspect_chats(|chats, _| chats.iter().filter(|c| c.input.paused().is_some()).map(|c| c.id.clone()).collect());
    let mut g = ready(&paused.iter().map(String::as_str).collect::<Vec<_>>())?;
    let (path, data) = g.as_mut().expect("store not loaded");
    if chat.is_some_and(|id| data.row(id).is_none()) { return Err(NO_CHAT.into()); }
    if data.uncertain() {
        return Err("Settle the uncertain delivery before resuming the queue.".into());
    }
    let pause = data.queue_pause.take();
    let mut previous = vec![];
    for id in &paused {
        let Some(mut chat) = data.chat(id).cloned() else { continue };
        chat.input.resume();
        previous.push((id.clone(), data.put(chat)));
    }
    if pause.is_none() && previous.is_empty() { return Ok(()); }
    if let Err(e) = data.save(path, &paused.iter().map(String::as_str).collect::<Vec<_>>()) {
        data.queue_pause = pause;
        for (id, old) in previous { data.put_old(&id, old); }
        return Err(e.to_string());
    }
    Ok(())
}

pub fn has_uncertain_delivery() -> bool {
    DATA.lock().unwrap().as_ref().is_some_and(|(_, d)| d.uncertain())
}

/// Save the user's message and its reply together before sending. After a failed save nothing has changed.
/// `_active`: chats with a running turn (from when a full history gave up its oldest chat; nothing needs it
/// now). `parent`: the chat that started a new subagent chat.
#[cfg(test)]
pub fn start_turn(chat: Option<&str>, active: &[String], parent: Option<&str>, project: &str, title: &str, messages: [Message; 2], queued: Option<&str>) -> Result<String, String> {
    start_turn_for_account(chat, active, parent, project, title, messages, (queued, crate::accounts::DEFAULT))
}

pub fn start_turn_for_account(chat: Option<&str>, _active: &[String], parent: Option<&str>, project: &str, title: &str, mut messages: [Message; 2], (queued, account): (Option<&str>, &str)) -> Result<String, String> {
    let mut g = ready(chat.as_slice())?;
    let (path, data) = g.as_mut().expect("store not loaded");
    if queued.is_some() && data.uncertain() {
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
        next.hollow_token = None;
        next.hollow_reply_id = None;
        next.hollow_turn_index = 0;
        next.turn_choice = None;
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
    next.updated = now();
    for msg in &mut messages { msg.time.get_or_insert(next.updated); }
    next.messages.extend(messages);
    trim_messages(path, &mut next)?;
    save_chat(path, data, next)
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
            None if project == PLAIN && parent.is_none() && data.row(id).is_none() && reserved(id) => {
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
        id: fresh, project: project.into(), title: title.into(), title_source: TitleSource::Prompt,
        pinned: false, archived: false, project_context_pending: false, prompt_version: 0, main_told: None, context_told: None, style: if parent.is_none() { crate::api::settings().answer_style } else { None }, parent: parent.map(str::to_string), harness_run: None, worktree: None,
        url: None, stopped_url: None, hollow_token: None, hollow_reply_id: None, hollow_turn_index: 0, turn_choice: None, permission: None, updated: now(), last_seen_at: None, reply_finished_at: None, messages: vec![], pending_bangs: vec![], agent_context: vec![], input: Default::default(), background: vec![], previous_urls: vec![], notebook: None,
        account_id: account.into(), compact_notes: None, fork_preamble: None, fork_reason: None, fork_from_url: None, fork_tokens: 0, compact_snapshot: None, snapshot_attempted: None, last_page: None, recall_archived: 0,
        goal: None, tokens_trimmed: 0, tokens_trimmed_estimated: false, interrupted: None, kept_paused: None, detached: None,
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
        .map(|id| read(&files::file(&history, id))["chat"].take()).collect();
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
    let mut g = DATA.lock().unwrap();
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
/// without serializing the chat or touching disk.
pub fn update_chat_memory<R>(id: &str, f: impl FnOnce(&mut Chat) -> Result<R, String>) -> Result<R, String> {
    let mut g = ready(&[id])?;
    let (_, data) = g.as_mut().expect("store not loaded");
    let mut chat = data.held.remove(id).ok_or(NO_CHAT)?.chat;
    let res = f(&mut chat);
    data.put(chat);
    res
}

/// Change a chat. When the file cannot be written, the change stays in memory and the next save writes it.
pub fn update_chat(id: &str, f: impl FnOnce(&mut Chat) -> Result<(), String>) -> Result<(), String> {
    let mut g = ready(&[id])?;
    let (path, data) = g.as_mut().expect("store not loaded");
    let mut chat = data.held.remove(id).ok_or(NO_CHAT)?.chat;
    let updated = f(&mut chat);
    if updated.is_ok() { chat.updated = now(); }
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

    /// Go on without the Gemini conversations it had: the next message starts a new one with a summary.
    pub(crate) fn leave_gemini(&mut self, why: Detached) {
        self.url = None;
        self.previous_urls.clear();
        self.notebook = None;
        self.hollow_token = None;
        self.hollow_reply_id = None;
        self.hollow_turn_index = 0;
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

/// Save a tool event with its reply, what the call and its result added to the conversation, and the
/// reply's text so far: a quit or a crash then keeps both (`Message::keep_text`).
pub fn add_step(chat: &str, msg: &str, ev: Value, tokens: u64, text: Option<(Value, Option<Value>)>) -> Result<(), String> {
    update_chat(chat, |c| {
        let m = c.reply(msg)?;
        // The reply already ended: its work fold lists the steps, so a late one joins it.
        if let Some(work) = m.segments.as_mut().and_then(|s| s["work"].as_array_mut()) {
            work.push(serde_json::json!({ "tool": m.tools.len() }));
        }
        m.tools.push(ev);
        m.add_tokens(tokens);
        if let Some(text) = text { m.keep_text(text); }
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

#[cfg(test)]
mod tests {
    use super::{load_critical, save_critical};

    /// Whether the store keeps the chats in chats.json ([`OldWay`]).
    pub(super) static OLD_WAY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

    /// While it lives the store works with chats.json, as after a move that failed. Made while TEST_STORE is held.
    struct OldWay;
    impl OldWay { fn new() -> Self { OLD_WAY.store(true, std::sync::atomic::Ordering::Relaxed); Self } }
    impl Drop for OldWay { fn drop(&mut self) { OLD_WAY.store(false, std::sync::atomic::Ordering::Relaxed); } }

    #[test]
    fn context_folder_aliases_are_safe_bounded_and_case_insensitively_unique() {
        use super::*;
        let occupied = |name: &str| ContextFolder { id: String::new(), name: name.into(), path: String::new(), write: false };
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
        refuse_saves_for_test(&database, true);
        assert!(remove_context_folder(&project.id, &first.id).is_err());
        assert_eq!(resolve_context_folder(&project.id, &first.name), Some(first.clone()));
        refuse_saves_for_test(&database, false);
        let updated = remove_context_folder(&project.id, &first.id).unwrap();
        assert_eq!(updated.context_folders.len(), MAX_CONTEXT_FOLDERS - 1);
        assert!(resolve_context_folder(&project.id, &first.name).is_none());
        assert!(first_path.is_dir());
        remove_project(&project.id, || {}).unwrap();
        assert!(project_context_folders(&project.id).is_empty());
    }

    /// Every row says what its chat says.
    fn rows_agree() {
        use super::*;
        let ids = inspect_chats(|chats, _| chats.iter().map(|c| c.id.clone()).collect::<Vec<_>>());
        for id in ids {
            let own = read_chat(&id, |c| serde_json::to_value(Row::of(c)).unwrap()).unwrap();
            assert_eq!(listed(&id, |row| serde_json::to_value(Row { stamp: None, ..row.clone() }).unwrap()).unwrap(), own);
        }
    }

    #[test]
    fn lists_never_differ_from_the_chats_also_after_a_failed_save() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        load(path.clone()).unwrap();
        let (a, b) = (add_project("/a".into()).id, add_project("/b".into()).id);
        let turn = || [Message { role: "user".into(), text: "ask".into(), ..Default::default() }, Message { role: "gemini".into(), id: new_id(), ..Default::default() }];
        let id = start_turn(None, &[], None, &a, "One", turn(), None).unwrap();
        let child = start_turn(None, &[], Some(&id), &a, "Child", turn(), None).unwrap();
        let reply = chat(&id).unwrap().messages[1].id.clone();
        rows_agree();
        let conversation = "c_00000000000000aa";
        add_tool(&id, &reply, serde_json::json!({ "name": "deep_research", "research": { "id": "r", "state": "running", "conversation": conversation } }), 5).unwrap();
        update_chat(&id, |c| { c.url = Some("/app/1".into()); c.previous_urls = vec!["/app/0".into()]; c.input.queue_for_test("later"); Ok(()) }).unwrap();
        rows_agree();
        assert_eq!(conversations(|c| c.id == id), ["/app/1", "/app/0", "/app/00000000000000aa"]);
        assert_eq!(research_steps(&["running"]).len(), 1);
        pause_queue("wait").unwrap();
        hold_queue(&id);
        rows_agree();
        assert!(inspect_chats(|chats, _| chats[0].input.paused().is_some()));

        refuse_saves_for_test(&path, true);
        let before = inspect_chats(|chats, _| serde_json::to_value(chats).unwrap());
        assert!(organize_chat(&id, |c| { c.pinned = true; c.project.clone_from(&b); Ok(()) }).is_err());
        assert!(resume_queue(None).is_err());
        assert!(start_turn(None, &[], None, &a, "Never", turn(), None).is_err());
        assert!(start_turn(Some(&id), &[], None, &a, "", turn(), None).is_err());
        assert!(bin_chat(&id).is_err());
        assert_eq!(inspect_chats(|chats, _| serde_json::to_value(chats).unwrap()), before, "a failed save changes nothing");
        rows_agree();
        assert!(update_chat(&id, |c| { c.title = "Kept".into(); Ok(()) }).is_err());
        assert_eq!(chat_title(&id).unwrap(), "Kept", "this one stays in memory for the next save");
        rows_agree();
        refuse_saves_for_test(&path, false);
        resume_queue(None).unwrap();
        rows_agree();
        organize_chat(&id, |c| { c.project.clone_from(&b); Ok(()) }).unwrap();
        assert_eq!(chat_project(&child).unwrap(), b, "subagents' chats move along");
        rows_agree();
        bin_chat(&id).unwrap();
        assert!(!has_chats() && conversations(|_| true).is_empty());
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

        refuse_saves_for_test(&path, true);
        assert!(mark_seen(&id).is_err());
        assert!(chat(&id).unwrap().unread(), "failed save kept unread");
        refuse_saves_for_test(&path, false);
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
        let mut legacy = saved_for_test(&path);
        for chat in legacy["chats"].as_array_mut().unwrap() {
            chat.as_object_mut().unwrap().remove("pinned");
            chat.as_object_mut().unwrap().remove("archived");
        }
        save_for_test(&path, &legacy);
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
        refuse_saves_for_test(&path, true);
        assert!(crate::chat::move_chat(&id, &to.id).is_err());
        assert_eq!(chat(&id).unwrap().project, from.id);
        refuse_saves_for_test(&path, false);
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
        let mut chats = saved_for_test(&path);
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
        save_for_test(&path, &chats);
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
    fn plain_chat_files_survive_failed_forks() {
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
        refuse_saves_for_test(&path, true);
        assert!(start_turn(Some(&id), &[], None, &p.id, "",
            [Message { handoff: Some(h.clone()), ..user("unsaved") }, reply("unsaved", 0)], None).is_err());
        refuse_saves_for_test(&path, false);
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
        assert!(!beside(&dir).join("recall").join(&id).exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// What a file holds, and how many names it has.
    fn file(path: &std::path::Path) -> String {
        crate::tools::entry_metadata(&path.canonicalize().unwrap()).expect("one name only");
        std::fs::read_to_string(path).unwrap()
    }

    #[test]
    fn missing_chats_come_back_from_the_last_good_copy_and_the_user_is_told() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _old = OldWay::new();
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        load(path.clone()).unwrap();
        assert!(!has_chats());
        let project = add_project(dir.path().display().to_string()).id;
        let id = start_turn(None, &[], None, &project, "Kept", Default::default(), None).unwrap();
        start_turn(None, &[], None, &project, "Newest", Default::default(), None).unwrap();
        NOTICES.with_borrow_mut(Vec::clear);
        std::fs::remove_file(&path).unwrap();
        load(path.clone()).unwrap();
        assert!(chat_exists(&id) && has_chats(), "the last good copy is one save behind");
        assert_eq!(chat_list().len(), 1);
        assert!(NOTICES.with_borrow(|n| n.last().unwrap().starts_with("The file with your chats was missing, so Progravity restored")));
        assert!(path.is_file(), "restored at once, before any save");
        // The next save keeps a good copy of it again.
        organize_chat(&id, |c| c.rename("Renamed")).unwrap();
        std::fs::write(&path, "{broken").unwrap();
        load(path.clone()).unwrap();
        assert_eq!(chat_title(&id).unwrap(), "Kept");
        assert!(NOTICES.with_borrow(|n| n.last().unwrap().contains("was damaged") && n.last().unwrap().contains("is kept")));

        // Without a good copy it is a first run, but the damaged copy is not replaced by it.
        std::fs::remove_file(&path).unwrap();
        std::fs::write(backup_path(&path), "{broken too").unwrap();
        load(path.clone()).unwrap();
        assert!(!has_chats());
        add_project(dir.path().display().to_string());
        assert!(std::fs::read_dir(dir.path()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("chats.json.bad-")
            && std::fs::read(e.path()).unwrap() == b"{broken too"));
        assert!(NOTICES.with_borrow(|n| n.last().unwrap().contains("its last good copy is damaged")));
        // Every other file keeps its first-run defaults.
        let settings = dir.path().join("settings.json");
        save_critical(&settings, &1_u32, |_| true).unwrap();
        std::fs::remove_file(&settings).unwrap();
        assert_eq!(load_critical::<u32>(&settings, |_| true).unwrap(), None);
    }

    #[test]
    fn a_damaged_file_is_set_aside_with_its_backup_and_never_deleted() {
        use super::*;
        let dir = crate::test_dir::test_dir();
        let kept = |name: &str| std::fs::read_dir(dir.path()).unwrap().flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(&format!("{name}.bad-")))
            .map(|e| std::fs::read_to_string(e.path()).unwrap()).collect::<std::collections::BTreeSet<_>>();
        for name in ["settings.json", "connection.json", "schedules.json"] {
            let path = dir.path().join(name);
            std::fs::write(&path, "{broken").unwrap();
            std::fs::write(backup_path(&path), "{broken too").unwrap();
            assert!(load_critical::<u32>(&path, |_| true).unwrap_err().contains("is corrupt"));
            set_aside(&path).unwrap();
            assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), None, "{name}: the next start uses defaults");
            save_critical(&path, &1_u32, |_| true).unwrap();
            assert_eq!(kept(name), ["{broken".to_owned(), "{broken too".to_owned()].into());
        }
        set_aside(&dir.path().join("agents.json")).unwrap(); // nothing there, nothing to do

        // Only history: set aside by itself, and said.
        let path = dir.path().join("agents.json");
        assert_eq!(load_history::<u32>(&path, 100).unwrap(), None);
        std::fs::write(&path, "7").unwrap();
        assert_eq!(load_history::<u32>(&path, 100).unwrap(), Some(7));
        assert!(kept("agents.json").is_empty());
        std::fs::write(&path, "{broken").unwrap();
        NOTICES.with_borrow_mut(Vec::clear);
        assert_eq!(load_history::<u32>(&path, 100).unwrap(), None);
        assert_eq!(kept("agents.json"), ["{broken".to_owned()].into());
        assert!(!path.exists());
        assert!(NOTICES.with_borrow(|n| n[0].starts_with("The file with the history of subagents was damaged, so Progravity started without it.")));
    }

    #[test]
    fn words_of_a_newer_version_read_as_the_careful_choice() {
        use super::*;
        use crate::chat::{receipt::Delivery, handoff::Reason};
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        let attempt = |evidence: &str| serde_json::json!({ "at_ms": 1, "mode": "future", "model": null, "connector": "future",
            "prompt_sha256": "h", "attachment_sha256": [], "conversation_path": null, "evidence": evidence });
        let reply = |id: &str, delivery: &str, attempts: Value| serde_json::json!({ "id": id, "role": "gemini", "done": 1,
            "receipt": { "mode": "future", "input_sha256": "h", "attempts": attempts, "delivery": delivery } });
        let queued = |id: &str, kind: &str, more: Value| {
            let mut q = serde_json::json!({ "id": id, "text": "later", "kind": kind, "config": { "mode": "M", "level": null, "permission": "future" } });
            q.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            q
        };
        let rule = |effect: &str, kind: &str| serde_json::json!({ "id": format!("{effect}-{kind}"), "effect": effect, "kind": kind, "pattern": "git push" });
        std::fs::write(&path, serde_json::json!({ "from_the_future": 1,
            "projects": [{ "id": "p", "name": "p", "path": "x", "permission_rules": [rule("allow", "command"), rule("future", "command"), rule("allow", "future"), rule("deny", "future")] }],
            "chats": [
                { "id": "plain", "project": "p", "title": "Known", "updated": 1, "messages": [{ "role": "user" }, reply("ok", "delivered", serde_json::json!([attempt("reply")]))] },
                { "id": "new", "project": "p", "title": "New words", "title_source": "future", "fork_reason": "future", "updated": 2, "messages": [
                    { "role": "user", "handoff": { "tokens": 1, "previous": null, "preamble_tokens": 1, "reason": "future", "preamble": "p" } },
                    reply("never", "future", serde_json::json!([])),
                    { "role": "user" }, reply("proven", "future", serde_json::json!([attempt("reply")])),
                    { "role": "user" }, reply("unclear", "future", serde_json::json!([attempt("future")]))],
                  "input": { "queue": [queued("k", "future", serde_json::json!({})), queued("b", "message", serde_json::json!({ "background": { "future": "x" } }))],
                    "steering": [], "paused": null, "request": { "id": "q", "reply": "unclear", "config": { "mode": null, "level": null }, "kind": "future", "text": "?" } } },
            ] }).to_string()).unwrap();
        load(path.clone()).unwrap();
        assert_eq!(chat_list().len(), 2, "one unknown word never hides a chat");
        let c = chat("new").unwrap();
        let delivery = |i: usize| c.messages[i].receipt.as_ref().unwrap().delivery;
        assert_eq!((delivery(1), delivery(3), delivery(5)), (Delivery::NotSent, Delivery::Delivered, Delivery::Uncertain));
        assert_eq!(c.messages[5].receipt.as_ref().unwrap().mode, crate::chat::Permission::Plan);
        assert_eq!(c.messages[0].handoff.as_ref().unwrap().reason, Reason::Auto);
        assert!(c.fork_reason.is_none() && c.title_source == TitleSource::User);
        assert!(!c.input.waits(), "a card this version cannot draw is not shown");
        assert!(c.input.paused().is_some() && c.input.has_queue_item("k") && c.input.has_queue_item("b"));
        let rules: Vec<_> = project("p").unwrap().permission_rules.iter().map(|r| (r.id.clone(), r.effect)).collect();
        use crate::permissions::RuleEffect::{Allow, Deny};
        assert_eq!(rules, [("allow-command".to_owned(), Allow), ("future-command".to_owned(), Deny)], "an unknown effect denies, an unknown kind cannot apply");
        save_chats().unwrap();
        load(path).unwrap();
        assert_eq!(chat_list().len(), 2);
    }

    #[test]
    fn another_version_leaves_a_copy_of_the_chats_from_before_it() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let _old = OldWay::new();
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        let copies = || { let mut v: Vec<_> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().into_string().unwrap())
            .filter(|n| n.contains("before")).collect(); v.sort(); v };
        load(path.clone()).unwrap();
        let project = add_project(dir.path().display().to_string()).id;
        load(path.clone()).unwrap();
        assert!(copies().is_empty(), "nothing to keep on a first run");
        start_turn(None, &[], None, &project, "Kept", Default::default(), None).unwrap();
        load(path.clone()).unwrap();
        assert!(copies().is_empty(), "the same version saved it");
        let saved_by = |version: Option<&str>| {
            let mut data: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            assert_eq!(data["saved_by"], VERSION);
            match version { Some(v) => data["saved_by"] = v.into(), None => { data.as_object_mut().unwrap().remove("saved_by"); } }
            data["newer"] = "field".into();
            std::fs::write(&path, data.to_string()).unwrap();
        };
        // Older copies: only the newest one stays beside the new one.
        for old in ["0.1.0", "0.2.0"] { std::fs::write(dir.path().join(format!("chats.json.before-{old}")), old).unwrap(); std::thread::sleep(std::time::Duration::from_millis(20)); }
        for before in [Some("99.0.0"), None] {
            saved_by(before);
            load(path.clone()).unwrap();
            let copy = std::fs::read_to_string(dir.path().join(format!("chats.json.before-{VERSION}"))).unwrap();
            assert!(copy.contains("\"newer\"") && copy.contains("Kept"), "as the other version left it");
            assert_eq!(copies(), ["chats.json.before-0.2.0".to_owned(), format!("chats.json.before-{VERSION}")]);
            save_chats().unwrap();
        }
        assert!(!std::fs::read_to_string(&path).unwrap().contains("\"newer\""));
    }

    #[test]
    fn a_save_keeps_the_replaced_file_as_the_backup_without_reading_it_again() {
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("settings.json");
        let backup = super::backup_path(&path);
        let save = |n: u32| save_critical(&path, &n, |_| true);
        save(1).unwrap();
        assert_eq!((file(&path), file(&backup)), ("1".into(), "1".into()));
        let reads = super::READS.get();
        for n in 2..5 {
            save(n).unwrap();
            assert_eq!((file(&path), file(&backup)), (n.to_string(), (n - 1).to_string()));
        }
        assert_eq!(super::READS.get(), reads, "the app's own file is not read again");
        let written = std::fs::metadata(&path).unwrap().modified().unwrap();
        save(4).unwrap();
        assert_eq!((std::fs::metadata(&path).unwrap().modified().unwrap(), file(&backup)), (written, "3".into()), "nothing changed, nothing written");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2, "no stage stays behind");
        // The first save after a start does not read the file again either: the load checked it.
        super::JSON_IO.lock().unwrap().remove(&path);
        assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(4));
        let reads = super::READS.get();
        save(5).unwrap();
        assert_eq!((super::READS.get(), file(&backup)), (reads, "4".into()));
        // A backup that went missing comes back, also when nothing changed.
        std::fs::remove_file(&backup).unwrap();
        save(5).unwrap();
        assert_eq!((file(&path), file(&backup)), ("5".into(), "5".into()));
    }

    #[test]
    fn a_file_another_program_changed_is_checked_before_it_is_replaced() {
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("settings.json");
        let backup = super::backup_path(&path);
        save_critical(&path, &1_u32, |_| true).unwrap();
        save_critical(&path, &2_u32, |_| true).unwrap();
        std::fs::write(&path, "4000").unwrap();
        save_critical(&path, &3_u32, |_| true).unwrap();
        assert_eq!((file(&path), file(&backup)), ("3".into(), "4000".into()), "the outside version is the last good one");
        std::fs::write(&path, "{broken").unwrap();
        assert!(save_critical(&path, &4_u32, |_| true).unwrap_err().contains("is corrupt"));
        assert_eq!((file(&path), file(&backup)), ("{broken".into(), "4000".into()), "nothing is replaced");
        std::fs::remove_file(&path).unwrap();
        save_critical(&path, &5_u32, |_| true).unwrap();
        assert_eq!((file(&path), file(&backup)), ("5".into(), "5".into()));
    }

    #[test]
    fn a_save_cut_off_halfway_leaves_a_file_that_loads_and_saves() {
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("settings.json");
        let backup = super::backup_path(&path);
        save_critical(&path, &1_u32, |_| true).unwrap();
        save_critical(&path, &2_u32, |_| true).unwrap();
        // The moment between the second name and the replacement.
        let cut_off = || super::second_name(&path, &super::backup_stage(&path)).unwrap();
        cut_off();
        assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(2));
        assert_eq!((file(&path), file(&backup)), ("2".into(), "1".into()));
        cut_off();
        save_critical(&path, &3_u32, |_| true).unwrap();
        assert_eq!((file(&path), file(&backup)), ("3".into(), "2".into()));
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
    fn old_steps_lose_their_file_text_at_load_except_in_harness_chats() {
        use super::*;
        let _store = TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        let path = dir.path().join("chats.json");
        let steps = serde_json::json!([
            { "name": "write_file", "args": { "path": "a.txt", "content": "whole text" }, "ok": true, "detail": "+whole text" },
            { "name": "edit_file", "args": { "path": "a.txt", "old_string": "whole", "new_string": "half" }, "ok": true },
            { "name": "edit_file", "args": { "path": "a.txt", "edits": [{ "old_string": "x" }] }, "ok": true },
            { "name": "write_file", "args": { "context_folder": "docs" }, "ok": false },
            { "name": "exec_command", "args": { "cmd": "npm test", "content": "kept" }, "ok": true },
            { "name": "write_file" },
            { "name": "edit_file", "args": { "files": [{ "path": "a.txt", "old_string": "x", "new_string": "y" }, { "path": "b.txt", "content": "whole text" }] }, "ok": true },
        ]);
        let chat = |id: &str| serde_json::json!({ "id": id, "project": "p", "title": id, "updated": 0,
            "messages": [{ "role": "user" }, { "role": "gemini", "id": "r", "done": 1, "tools": steps }] });
        let mut run = chat("run");
        run["harness_run"] = "h".into();
        std::fs::write(&path, serde_json::json!({ "projects": [], "chats": [chat("mine"), run] }).to_string()).unwrap();
        load(path.clone()).unwrap();
        let args = |id: &str| super::chat(id).unwrap().messages[1].tools.iter().map(|t| t["args"].clone()).collect::<Vec<_>>();
        let only = serde_json::json!({ "path": "a.txt" });
        assert_eq!(args("mine"), [only.clone(), only.clone(), only, serde_json::json!({ "context_folder": "docs" }),
            serde_json::json!({ "cmd": "npm test", "content": "kept" }), Value::Null, serde_json::json!({ "files": [{ "path": "a.txt" }, { "path": "b.txt" }] })]);
        assert_eq!(super::chat("mine").unwrap().messages[1].tools[0]["detail"], "+whole text");
        assert_eq!(args("run")[0]["content"], "whole text", "a harness run's evidence is whole");
        assert_eq!(args("run")[1]["new_string"], "half");
        save_chats().unwrap();
        let saved = saved_for_test(&path);
        assert!(!saved["chats"][0].to_string().contains("\"content\":\"whole text"));
        assert!(saved["chats"][1].to_string().contains("\"content\":\"whole text"));
    }

    #[test]
    fn a_file_held_for_a_moment_is_tried_again_and_a_lasting_lock_is_reported() {
        use std::io;
        for code in [5, 32, 33] {
            let mut tries = 0;
            let result = super::while_held(|| { tries += 1; if tries < 4 { Err(io::Error::from_raw_os_error(code)) } else { Ok(tries) } });
            assert_eq!(result.unwrap(), 4);
        }
        let started = std::time::Instant::now();
        let error = super::while_held(|| Err::<(), _>(io::Error::from_raw_os_error(32))).unwrap_err();
        assert_eq!(error.raw_os_error(), Some(32));
        assert!(started.elapsed() >= std::time::Duration::from_millis(900), "tried for about a second");
        // Any other error is final at once.
        let mut tries = 0;
        assert!(super::while_held(|| { tries += 1; Err::<(), _>(io::Error::from(io::ErrorKind::NotFound)) }).is_err());
        assert_eq!(tries, 1);
    }

    #[cfg(windows)]
    #[test]
    fn a_save_and_a_load_outlast_a_scanner_that_holds_the_file_for_a_moment() {
        use std::os::windows::fs::OpenOptionsExt;
        let fixture = crate::agent_files::tests::Fixture::new();
        let path = fixture.0.join("settings.json");
        save_critical(&path, &1_u32, |_| true).unwrap();
        let hold = || {
            let file = std::fs::File::options().read(true).share_mode(0).open(&path).unwrap();
            std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(200)); drop(file); })
        };
        let scanner = hold();
        save_critical(&path, &2_u32, |_| true).unwrap();
        scanner.join().unwrap();
        let scanner = hold();
        assert_eq!(load_critical::<u32>(&path, |_| true).unwrap(), Some(2));
        scanner.join().unwrap();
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
        let mut legacy = super::saved_for_test(&path);
        legacy["chats"][0].as_object_mut().unwrap().remove("input").unwrap();
        legacy["projects"][0].as_object_mut().unwrap().remove("instructions_enabled").unwrap();
        super::save_for_test(&path, &legacy);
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
        // However many chats there are, a new one takes none of them away.
        super::edit_for_test(|_, chats| {
            chats[0].updated = 0;
            for i in 1..320 { chats.push(super::Chat { id: format!("idle{i}"), updated: 1, messages: vec![], ..chats[0].clone() }); }
        });
        super::start_turn(None, std::slice::from_ref(&id), None, &p.id, "second", [reply("u"), reply("second")], None).unwrap();
        assert!(super::chat(&id).is_some());
        assert!(super::start_turn(None, &[], Some("deleted"), &p.id, "", [reply("u"), reply("r")], None).is_err());
        let child = super::start_turn(None, &[], Some(&id), &p.id, "child", [reply("u"), reply("r")], None).unwrap();
        assert_eq!(super::inspect_chats(|chats, _| chats.len()), 322);
        assert!(super::chat_list().iter().all(|c| c["id"] != child));
        super::edit_for_test(|_, chats| chats.retain(|c| c.id == id));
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

//! Persisted project, chat, message, and summary data types.
use super::*;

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

pub(super) const MAX_MESSAGES: usize = 200;
pub(super) const MAX_PENDING_BANGS: usize = 5;
pub const MAX_CONTEXT_FOLDERS: usize = 5;
pub(super) const MAX_CONTEXT_ALIAS: usize = 48;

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

pub(super) fn instructions_enabled() -> bool { true }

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
pub(super) const PLAIN_DIR: &str = "chats";

/// Ids of new chats without a project whose first turn is being prepared: the folder exists before
/// the chat is saved, so the turn has its root. The first save under the id makes the chat
/// ([`prepare_chat`]). Locked after DATA, never before.
pub(super) static RESERVED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// An id for a new chat, and its folder when it has no project.
pub(crate) struct Reservation(String, Option<PathBuf>);
impl Reservation {
    pub fn id(&self) -> &str { &self.0 }
}
impl Drop for Reservation {
    fn drop(&mut self) {
        RESERVED.lock().unwrap().retain(|r| r != &self.0);
        if let Some(dir) = self.1.as_ref().filter(|_| chat_project(&self.0).is_none()) { let _ = std::fs::remove_dir(dir); }
    }
}

pub(crate) fn reserve_plain_chat() -> Result<Reservation, String> {
    let id = new_id();
    let dir = plain_folder(&folder()?, &id);
    crate::files::check_folder_links(dir.parent().unwrap()).map_err(|e| e.to_string())?;
    std::fs::create_dir(&dir).map_err(|e| format!("The chat's folder could not be made: {e}"))?;
    RESERVED.lock().unwrap().push(id.clone());
    Ok(Reservation(id, Some(dir)))
}

/// A new chat of a project under an id from outside, which must look like one of ours and be free.
pub(crate) fn reserve_chat(id: &str) -> Result<Reservation, String> {
    let taken = || inspect_chats(|chats, _| chats.iter().any(|c| c.id.eq_ignore_ascii_case(id))) || crate::chat::bin::holds(id);
    if id.len() != 12 || !id.bytes().all(|b| b.is_ascii_alphanumeric()) || taken() { return Err("That chat id cannot be used.".into()); }
    let mut reserved = RESERVED.lock().unwrap();
    if reserved.iter().any(|r| r.eq_ignore_ascii_case(id)) { return Err("That chat id cannot be used.".into()); }
    reserved.push(id.into());
    Ok(Reservation(id.into(), None))
}

pub(super) fn reserved(id: &str) -> bool {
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
    pub(super) fn message(&self) -> Message {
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
    pub(crate) settles: Vec<String>,
    /// Why its changes did not come back.
    pub(crate) why: Option<String>,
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
    /// The other app its last message came from (`Chat::app`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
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
    pub(super) title_source: TitleSource,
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
    /// The other app that its last message came from (connected.rs). None: this window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<String>,
    /// What the user wants Gemini to go on to by itself (chat/goal.rs).
    #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "saved_aim")]
    pub aim: Option<crate::chat::goal::Goal>,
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
    pub(super) last_seen_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) reply_finished_at: Option<u64>,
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
    pub(super) interrupted: Option<String>,
    /// An interrupted reply the user chose to keep paused, so the next start does not list it again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(super) kept_paused: Option<String>,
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
pub(super) enum TitleSource {
    #[default]
    Prompt,
    Gemini,
    User,
}

impl TitleSource {
    pub(super) fn is_prompt(&self) -> bool { *self == Self::Prompt }
}

pub(super) fn is_zero(n: &u64) -> bool { *n == 0 }
pub(super) fn is_zero_u32(n: &u32) -> bool { *n == 0 }
pub(super) fn is_zero_u8(n: &u8) -> bool { *n == 0 }
pub(super) fn default_account() -> String { crate::accounts::DEFAULT.into() }

/// chats.json as it is read.
#[derive(Deserialize, Default)]
pub(super) struct Whole {
    /// The app version that saved the file. Older versions do not write it, and drop it.
    #[serde(default)]
    pub(super) saved_by: Option<String>,
    pub(super) projects: Vec<Project>,
    pub(super) chats: Vec<Chat>,
}

/// chats.json as it is written.
#[derive(Serialize)]
pub(super) struct WholeRef<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) saved_by: &'a Option<String>,
    pub(super) projects: &'a [Project],
    pub(super) chats: Vec<&'a Chat>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) queue_pause: &'a Option<String>,
}

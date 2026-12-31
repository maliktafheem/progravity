//! What is always in memory of a chat: the fields that lists, the queue, clean-ups and counts read. The
//! messages are not here. A row is made from its chat (`Row::of`) and never changed on its own, except in
//! the queue's move, which then changes the chats too.
use super::{Chat, ChatSummary, ChatWorktree, NotebookPlace};
use crate::chat::{interaction::Input, receipt};
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// A deep research step of a chat (research.rs): its state, and Gemini's conversation while it is open.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ResearchStep {
    pub state: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conversation: Option<String>,
}

/// A last reply that the user stopped, or that failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Broke { Stopped, Failed }

#[derive(Clone, Serialize, Deserialize)]
pub struct Row {
    pub id: String,
    pub project: String,
    pub title: String,
    pub updated: u64,
    pub account_id: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub archived: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub harness_run: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<ChatWorktree>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<crate::chat::Permission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub previous_urls: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notebook: Option<NotebookPlace>,
    #[serde(default)]
    pub input: Input,
    #[serde(default)]
    pub unread: bool,
    /// Messages in the chat, and those that left it (chat/recall.rs).
    #[serde(default)]
    pub messages: usize,
    #[serde(default)]
    pub recall_archived: u64,
    /// The reply whose delivery is uncertain (`receipt::unresolved`), and that the user has to settle. In a
    /// subagent's chat nobody can, and nothing goes on there: its task ended without a result.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unresolved: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) research: Vec<ResearchStep>,
    /// Conversations its messages were tried in, other than its own (`url`, `previous_urls`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) tried: Vec<String>,
    /// How the last reply ended, when it ended in an error (chat/wake.rs asks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) broke: Option<Broke>,
    /// The other app that its last message came from (`Chat::app`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) app: Option<String>,
    /// Its goal is at work (chat/goal.rs).
    #[serde(default)]
    pub(crate) aims: bool,
    /// The model and level of its last message (`Chat::turn_choice`): what a reply that starts by itself goes with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) choice: Option<Value>,
    /// The chat was left with work under way (`Chat::left_open`): the next start reads it.
    #[serde(default)]
    pub(super) open: bool,
    /// The chat's file that this row was made from (files.rs). None: not saved yet, or not read.
    #[serde(default)]
    pub(super) stamp: Option<super::files::Stamp>,
    /// This session wrote the chat's file, so it needs nothing that a chat from before gets when it is read.
    #[serde(skip)]
    pub(super) here: bool,
    /// Its last reply has no end yet, or something waits in it: memory keeps the chat ([`super::Data::free`]).
    #[serde(skip)]
    pub(super) busy: bool,
    /// Why the chat could not be read at the start, in the user's words.
    #[serde(skip)]
    pub(crate) unread_file: Option<String>,
    /// The reply the app closed on (`Chat::interrupted_reply`). Each start looks again.
    #[serde(skip)]
    pub(super) interrupted: Option<String>,
}

impl Row {
    pub(crate) fn of(c: &Chat) -> Self {
        let research = c.messages.iter().filter(|m| m.role == "gemini").flat_map(|m| &m.tools)
            .filter(|t| t["name"] == "deep_research").filter_map(|t| {
                let state = t["research"]["state"].as_str()?.to_owned();
                let open = matches!(state.as_str(), "planning" | "plan" | "changing" | "starting" | "running");
                let conversation = open.then(|| t["research"]["conversation"].as_str()?.strip_prefix("c_")
                    .filter(|id| crate::binding::channel::is_hex_id(id)).map(|id| format!("/app/{id}"))).flatten();
                Some(ResearchStep { state, conversation })
            }).collect();
        let mut tried: Vec<String> = c.messages.iter().filter_map(|m| m.receipt.as_ref()).flat_map(|r| &r.attempts)
            .filter_map(|a| a.conversation_path.clone()).filter(|path| c.url.as_ref() != Some(path) && !c.previous_urls.contains(path)).collect();
        tried.sort_unstable();
        tried.dedup();
        Self {
            id: c.id.clone(), project: c.project.clone(), title: c.title.clone(), updated: c.updated, account_id: c.account_id.clone(),
            pinned: c.pinned, archived: c.archived, parent: c.parent.clone(), harness_run: c.harness_run.clone(), worktree: c.worktree.clone(),
            permission: c.permission, style: c.style.clone(), url: c.url.clone(), previous_urls: c.previous_urls.clone(), notebook: c.notebook.clone(),
            input: c.input.clone(), unread: c.unread(), messages: c.messages.len(), recall_archived: c.recall_archived,
            broke: c.messages.iter().rfind(|m| m.role == "gemini").and_then(|m| m.error.as_deref())
                .map(|e| if e == crate::chat::STOPPED { Broke::Stopped } else { Broke::Failed }),
            app: c.app.clone(), aims: c.aim.as_ref().is_some_and(|g| g.state == crate::chat::goal::State::Active), choice: c.turn_choice.clone(),
            unresolved: receipt::unresolved(c).filter(|_| c.parent.is_none() && c.harness_run.is_none()).map(str::to_owned), research, tried, open: c.left_open(), busy: c.cut_off_reply().is_some() || c.left_open(), stamp: None, here: false, unread_file: None,
            interrupted: c.interrupted_reply().map(str::to_owned),
        }
    }

    /// Whether a list shows both the same way. The time of the last change alone makes no difference here.
    pub(super) fn lists_as(&self, other: &Self) -> bool {
        self.id == other.id
            && self.project == other.project
            && self.title == other.title
            && self.account_id == other.account_id
            && self.pinned == other.pinned
            && self.archived == other.archived
            && self.parent == other.parent
            && self.harness_run == other.harness_run
            && self.worktree == other.worktree
            && self.permission == other.permission
            && self.url == other.url
            && self.previous_urls == other.previous_urls
            && self.notebook == other.notebook
            && self.unread == other.unread
            && self.recall_archived == other.recall_archived
            && self.unresolved == other.unresolved
            && self.research == other.research
            && self.tried == other.tried
            && self.broke == other.broke
            && self.open == other.open
            && self.input.lists_as(&other.input)
    }

    /// Not in the sidebar: a subagent's chat, or a harness run's.
    pub(super) fn hidden(&self) -> bool { self.parent.is_some() || self.harness_run.is_some() }

    /// Its Gemini conversations, the current one first.
    pub(crate) fn conversations(&self) -> impl Iterator<Item = &String> { self.url.iter().chain(&self.previous_urls) }

    pub(super) fn summary(&self) -> Value { serde_json::json!(self.summary_data()) }

    pub(super) fn summary_data(&self) -> ChatSummary {
        ChatSummary {
            id: self.id.clone(), project: self.project.clone(), title: self.title.clone(), updated: self.updated,
            account_id: self.account_id.clone(), pinned: self.pinned, archived: self.archived,
            waiting: self.input.waits(), unread: self.unread, worktree: self.worktree.clone().filter(|w| !w.is_copy()),
            copy: super::copy_of(self).map(|copy| super::CopyOf { settles: copy.clashed.clone(), why: crate::chat::apart::why(&self.id) }),
            interrupted: self.interrupted.is_some(), permission: self.permission, style: self.style.clone(), app: self.app.clone(), unread_file: self.unread_file.clone(),
        }
    }
}

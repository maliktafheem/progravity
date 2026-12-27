//! A receipt contains observations and digests. It never stores drafts or file contents.
use super::{attach, store, AppHandle, Emitter, Permission};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{fs::File, io::Read};

// Words a newer version may have saved (`store::word_or`). An unknown delivery or evidence counts as
// open, so the load settles it from the evidence it knows: without proof it is uncertain, never delivered.
fn saved_mode<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Permission, D::Error> { store::word_or(d, Permission::Plan) }
fn saved_delivery<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Delivery, D::Error> { store::word_or(d, Delivery::Pending) }
fn saved_evidence<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Evidence, D::Error> { store::word_or(d, Evidence::Pending) }
fn saved_connector<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Connector, D::Error> { store::word_or(d, Connector::Unchecked) }

#[derive(Clone, Serialize, Deserialize)]
pub struct Receipt {
    #[serde(deserialize_with = "saved_mode")]
    pub mode: Permission,
    pub input_sha256: String,
    pub attempts: Vec<Attempt>,
    #[serde(default, deserialize_with = "saved_delivery")]
    pub delivery: Delivery,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resend_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resent_as: Option<String>,
}

impl Receipt {
    pub fn new(mode: Permission, text: &str) -> Self {
        Self {
            mode,
            input_sha256: digest(text.as_bytes()),
            attempts: vec![],
            delivery: Delivery::NotSent,
            resend_of: None,
            resent_as: None,
        }
    }

    fn refresh(&mut self, ended: bool) {
        if matches!(self.delivery, Delivery::MarkedDelivered | Delivery::Resent) {
            return;
        }
        self.delivery = if self
            .attempts
            .iter()
            .rev()
            .find(|a| a.evidence != Evidence::NotSent)
            .is_some_and(|a| a.evidence.unproven())
        {
            if ended {
                Delivery::Uncertain
            } else {
                Delivery::Pending
            }
        } else if self
            .attempts
            .iter()
            .any(|a| matches!(a.evidence, Evidence::Reply | Evidence::Tool))
        {
            Delivery::Delivered
        } else {
            Delivery::NotSent
        };
    }

    pub(super) fn original_attempt(&self) -> Option<&Attempt> {
        self.attempts
            .iter()
            .find(|a| !matches!(a.evidence, Evidence::NotSent | Evidence::Rejected))
    }

    pub(super) fn uncertain_path(&self) -> Option<&str> {
        self.attempts
            .iter()
            .rev()
            .find(|a| a.evidence.unproven())?
            .conversation_path
            .as_deref()
            .and_then(conversation_path)
    }
}

pub(crate) const UNCERTAIN: &str =
    "Delivery uncertain. Gemini may have received this message. Check the conversation before sending it again.";
pub(super) const SETTLE: &str =
    "Settle the uncertain delivery before sending another message in this chat.";
pub(super) const NOT_UNCERTAIN: &str = "That reply is no longer awaiting a delivery decision.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Delivery {
    #[default]
    NotSent,
    Pending,
    Delivered,
    Uncertain,
    MarkedDelivered,
    Resent,
}

pub(crate) fn unresolved(chat: &store::Chat) -> Option<&str> {
    chat.messages
        .iter()
        .rev()
        .find(|m| {
            m.role == "gemini" && m.receipt
                .as_ref()
                .is_some_and(|r| r.delivery == Delivery::Uncertain)
        })
        .map(|m| m.id.as_str())
}

pub(super) fn finish(chat: &mut store::Chat, reply: &str) -> Result<Option<Delivery>, String> {
    let m = chat.reply(reply)?;
    let Some(receipt) = &mut m.receipt else {
        return Ok(None);
    };
    if let Some(last) = receipt
        .attempts
        .iter_mut()
        .rev()
        .find(|a| a.evidence != Evidence::NotSent)
    {
        // Tool events are saved even if the page stopped responding or the app restarted.
        if last.evidence.unproven() && m.tools.len() > last.tools_before {
            last.evidence = Evidence::Tool;
        }
    }
    receipt.refresh(true);
    let delivery = receipt.delivery;
    if delivery == Delivery::Uncertain {
        m.error = Some(UNCERTAIN.into());
        chat.input.finish(Some(UNCERTAIN));
    } else if m.error.as_deref() == Some(UNCERTAIN) {
        m.error = None;
    }
    Ok(Some(delivery))
}

/// A tool call for this reply proves Gemini has the message. Steps are saved only when they finish,
/// so without this an app closed while Gemini's command ran came back as "Delivery uncertain".
fn note_call(chat: &mut store::Chat, reply: &str) -> bool {
    let Some(last) = chat.reply(reply).ok().and_then(|m| m.receipt.as_mut())
        .and_then(|r| r.attempts.iter_mut().rev().find(|a| a.evidence != Evidence::NotSent))
        .filter(|a| a.evidence.unproven()) else { return false };
    last.evidence = Evidence::Tool;
    true
}

pub(crate) fn call_arrived(chat: &str, reply: &str) {
    let unproven = store::read_chat(chat, |c| c.messages.iter().find(|m| m.id == reply).and_then(|m| m.receipt.as_ref())
        .and_then(|r| r.attempts.iter().rev().find(|a| a.evidence != Evidence::NotSent))
        .is_some_and(|a| a.evidence.unproven()));
    if unproven == Some(true) {
        if let Err(error) = store::update_chat_atomic(chat, |c| Ok(note_call(c, reply))) {
            crate::log::add(format!("receipt: a tool call's delivery proof was not saved ({error})"));
        }
    }
}

pub(super) fn finish_page_failure(chat: &mut store::Chat, reply: &str) -> Result<Option<Delivery>, String> {
    chat.reply(reply)?.error = Some(crate::gemini::PAGE_FAILED.into());
    finish(chat, reply)
}

/// The predecessor remains unsettled if the replacement failed before an actual Send.
pub(super) fn settle_predecessor(chat: &mut store::Chat, reply: &str, delivery: Option<Delivery>) {
    if !matches!(delivery, Some(Delivery::Delivered | Delivery::Uncertain)) {
        return;
    }
    let original = chat
        .messages
        .iter()
        .find(|m| m.id == reply)
        .and_then(|m| m.receipt.as_ref())
        .and_then(|r| r.resend_of.clone());
    let Some(original) = original else {
        return;
    };
    if let Ok(m) = chat.reply(&original) {
        if let Some(r) = m
            .receipt
            .as_mut()
            .filter(|r| r.delivery == Delivery::Uncertain)
        {
            r.delivery = Delivery::Resent;
            r.resent_as = Some(reply.into());
            if m.error.as_deref() == Some(UNCERTAIN) {
                m.error = None;
            }
        }
    }
}

/// Whether [`restore_after_restart`] has something to do in this chat.
pub(crate) fn left_open(chat: &store::Chat) -> bool {
    unresolved(chat).is_some() || chat.messages.iter().any(|m| m.receipt.as_ref().is_some_and(|r| r.delivery == Delivery::Pending))
}

pub(crate) fn restore_after_restart(chat: &mut store::Chat) {
    let pending: Vec<_> = chat
        .messages
        .iter()
        .filter(|m| {
            m.receipt.as_ref().is_some_and(|r| {
                r.delivery == Delivery::Pending
                    || (r.delivery == Delivery::Delivered && r.resend_of.is_some())
            })
        })
        .map(|m| m.id.clone())
        .collect();
    for id in pending {
        if let Ok(delivery) = finish(chat, &id) {
            settle_predecessor(chat, &id, delivery);
        }
    }
    if unresolved(chat).is_some() {
        chat.input.finish(Some(UNCERTAIN));
    }
}

pub(super) fn retry_source<'a>(
    chat: &'a store::Chat,
    reply: &str,
) -> Result<(&'a store::Message, &'a Receipt), String> {
    if unresolved(chat) != Some(reply) {
        return Err(NOT_UNCERTAIN.into());
    }
    let index = chat
        .messages
        .iter()
        .position(|m| m.id == reply && m.role == "gemini")
        .ok_or(NOT_UNCERTAIN)?;
    let input = index
        .checked_sub(1)
        .and_then(|i| chat.messages.get(i))
        .filter(|m| m.role == "user")
        .ok_or("The original message is no longer available.")?;
    Ok((
        input,
        chat.messages[index].receipt.as_ref().ok_or(NOT_UNCERTAIN)?,
    ))
}

pub(super) fn mark_delivered(chat: &mut store::Chat, reply: &str) -> Result<(), String> {
    let message = chat.reply(reply)?;
    let receipt = message
        .receipt
        .as_mut()
        .filter(|r| r.delivery == Delivery::Uncertain)
        .ok_or(NOT_UNCERTAIN)?;
    receipt.delivery = Delivery::MarkedDelivered;
    if message.error.as_deref() == Some(UNCERTAIN) {
        message.error = None;
    }
    Ok(())
}

/// Gemini's conversation was deleted with the chat (chat/bin.rs), so a message that may have reached it
/// can no longer be looked up there. It counts as unanswered: the user can send it again.
pub(crate) fn conversation_gone(message: &mut store::Message) {
    let Some(receipt) = &mut message.receipt else { return };
    for attempt in &mut receipt.attempts { attempt.conversation_path = None; }
    if matches!(receipt.delivery, Delivery::Uncertain | Delivery::Pending) {
        receipt.delivery = Delivery::NotSent;
        message.error = Some("Gemini's answer to this message never came back.".into());
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Attempt {
    pub at_ms: u64,
    #[serde(deserialize_with = "saved_mode")]
    pub mode: Permission,
    pub model: Option<Model>,
    #[serde(deserialize_with = "saved_connector")]
    pub connector: Connector,
    pub prompt_sha256: String,
    pub attachment_sha256: Vec<String>,
    pub conversation_path: Option<String>,
    #[serde(deserialize_with = "saved_evidence")]
    pub evidence: Evidence,
    #[serde(default)]
    pub tools_before: usize,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Model {
    pub mode: String,
    pub level: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Connector {
    Unchecked,
    Missing,
    Verified,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    NotSent,
    Pending,
    Clicked,
    Rejected,
    Dropped,
    Reply,
    Tool,
}

impl Evidence {
    pub(super) fn unproven(self) -> bool {
        matches!(self, Self::Pending | Self::Clicked)
    }
}

fn hex(hash: &[u8]) -> String {
    const DIGITS: &[u8] = b"0123456789abcdef";
    let mut text = String::with_capacity(hash.len() * 2);
    for byte in hash {
        text.push(char::from(DIGITS[(byte >> 4) as usize]));
        text.push(char::from(DIGITS[(byte & 15) as usize]));
    }
    text
}

fn digest(bytes: &[u8]) -> String {
    hex(&Sha256::digest(bytes))
}

fn digest_reader(mut reader: impl Read, canceled: impl Fn() -> bool) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut buf = [0; 64 * 1024];
    loop {
        if canceled() {
            return Err(std::io::ErrorKind::Interrupted.into());
        }
        let n = reader.read(&mut buf)?;
        if n == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buf[..n]);
    }
}

pub(super) fn fingerprint_uploads(
    files: &[attach::Attachment],
    canceled: impl Fn() -> bool,
) -> Result<(Vec<String>, Vec<File>), String> {
    let mut hashes = Vec::with_capacity(files.len());
    let mut guards = Vec::with_capacity(files.len());
    for file in files {
        let mut guard = attach::open_for_upload(file)?;
        hashes.push(
            digest_reader(&mut guard, &canceled)
                .map_err(|e| format!("Could not fingerprint an attachment ({e})."))?,
        );
        guards.push(guard);
    }
    Ok((hashes, guards))
}

pub(super) fn conversation_path(path: &str) -> Option<&str> {
    let id = path.strip_prefix("/app/")?;
    (!id.is_empty()
        && id.len() <= 128
        && id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_')))
    .then_some(path)
}

#[cfg(test)]
fn reply_proves_delivery(view: &Value) -> bool {
    let blocks = &view["blocks"];
    view["started"] == true
        && view["dropped"] != true
        && blocks.as_array().is_some_and(|blocks| !blocks.is_empty())
        && super::short_plain_reply(blocks)
            .is_none_or(|text| text.trim_end_matches('.') != "you stopped this response")
}

pub(super) struct Journal<'a> {
    app: &'a AppHandle,
    chat: &'a str,
    reply: &'a str,
    pub attempt: Attempt,
    index: Option<usize>,
    dirty: bool,
}

impl<'a> Journal<'a> {
    pub fn new(
        app: &'a AppHandle,
        chat: &'a str,
        reply: &'a str,
        mode: Permission,
        text: &str,
        path: Option<&str>,
    ) -> Self {
        let attempt = Attempt {
            at_ms: store::now(),
            mode,
            model: None,
            connector: Connector::Unchecked,
            prompt_sha256: digest(text.as_bytes()),
            attachment_sha256: vec![],
            conversation_path: path.and_then(conversation_path).map(str::to_owned),
            evidence: Evidence::NotSent,
            tools_before: 0,
        };
        Self {
            app,
            chat,
            reply,
            attempt,
            index: None,
            dirty: true,
        }
    }

    pub fn model(&mut self, value: &Value) {
        self.attempt.model = value["mode"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(|mode| Model {
                mode: mode.into(),
                level: value["level"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
            });
    }

    pub fn typed(&mut self, text: &str) {
        self.attempt.prompt_sha256 = digest(text.as_bytes());
    }

    /// With `keep`, what was observed stays in memory when the file cannot be written: otherwise a
    /// whole answer reads as an uncertain delivery because the disk was full when it began.
    fn save(&mut self, keep: bool) -> Result<(), String> {
        self.dirty = true;
        let attempt = self.attempt.clone();
        let (reply, at) = (self.reply, self.index);
        let record = |chat: &mut store::Chat| {
            // A new reply is on its way, which Google has not stopped.
            if attempt.evidence == Evidence::Pending { chat.stopped_url = None; }
            let receipt = chat
                .reply(reply)?
                .receipt
                .as_mut()
                .ok_or("The turn receipt is missing.")?;
            let index = at.unwrap_or(receipt.attempts.len());
            if let Some(current) = receipt.attempts.get_mut(index) {
                *current = attempt;
            } else {
                receipt.attempts.push(attempt);
            }
            receipt.refresh(false);
            Ok(index)
        };
        let (index, written) = if keep { store::update_chat_kept(self.chat, record)? }
            else { (store::update_chat_atomic(self.chat, record)?, Ok(())) };
        self.index = Some(index);
        written?;
        self.dirty = false;
        let _ = self.app.emit(
            "chat-receipt",
            serde_json::json!({ "chat": self.chat, "reply": self.reply }),
        );
        Ok(())
    }

    pub fn arm(&mut self, mode: Permission, retry: bool) -> Result<(), String> {
        if retry {
            self.index = None;
        }
        self.attempt.at_ms = store::now();
        self.attempt.mode = mode;
        self.attempt.evidence = Evidence::Pending;
        if let Err(error) = self.save(false) {
            self.attempt.evidence = Evidence::NotSent;
            return Err(format!(
                "The Send attempt could not be saved. No message was sent. {error}"
            ));
        }
        Ok(())
    }

    pub fn evidence(&mut self, evidence: Evidence) {
        if self.attempt.evidence == evidence {
            return;
        }
        self.attempt.evidence = evidence;
        if let Err(error) = self.save(true) {
            super::store_failed(self.app, &error);
        }
    }

}

impl Drop for Journal<'_> {
    fn drop(&mut self) {
        if self.dirty {
            if let Err(error) = self.save(true) {
                super::store_failed(self.app, &error);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprints_match_and_receipts_keep_only_hashes_and_observations() {
        let secret = "abc";
        let hash = digest_reader(secret.as_bytes(), || false).unwrap();
        assert_eq!(
            hash,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let receipt = serde_json::to_value(Receipt::new(Permission::AcceptEdits, secret)).unwrap();
        assert_eq!(receipt["input_sha256"], hash);
        assert_eq!(receipt["mode"], "accept_edits");
        assert_eq!(receipt["delivery"], "not_sent");
        assert!(!receipt.to_string().contains(&format!("\"{secret}\"")));
        assert_eq!(
            conversation_path("/app/conversation-id"),
            Some("/app/conversation-id")
        );
        assert_eq!(conversation_path("/app/id?key=value"), None);
        assert_eq!(conversation_path("/app"), None);
    }

    fn interrupted(evidence: &str, tools: usize) -> store::Chat {
        let tool_events: Vec<_> = (0..tools)
            .map(|_| serde_json::json!({ "name": "read_file" }))
            .collect();
        serde_json::from_value(serde_json::json!({
            "id": "chat", "project": "project", "title": "turn", "updated": 0,
            "messages": [{"role": "user", "text": "The original prompt."}, {
                "id": "reply", "role": "gemini", "tools": tool_events,
                "receipt": { "mode": "ask", "input_sha256": "hash", "delivery": "pending",
                    "attempts": [{ "at_ms": 1, "mode": "ask", "connector": "verified",
                        "prompt_sha256": "hash", "attachment_sha256": [], "evidence": evidence, "tools_before": 1,
                        "conversation_path": "/app/conversation" }] }
            }]
        })).unwrap()
    }

    #[test]
    fn restart_restores_uncertainty_and_keeps_verified_evidence_and_tools() {
        let page =
            |text| serde_json::json!({ "started": true, "blocks": [{"t":"p","c":[{"s":text}]}] });
        assert!(!reply_proves_delivery(&page("You stopped this response.")));
        assert!(reply_proves_delivery(&page("The answer is 42.")));
        for evidence in ["pending", "clicked"] {
            let mut chat = interrupted(evidence, 1);
            restore_after_restart(&mut chat);
            assert_eq!(unresolved(&chat), Some("reply"));
            assert_eq!(chat.messages[1].error.as_deref(), Some(UNCERTAIN));
            let (input, receipt) = retry_source(&chat, "reply").unwrap();
            assert_eq!(input.text, "The original prompt.");
            assert_eq!(receipt.uncertain_path(), Some("/app/conversation"));
            mark_delivered(&mut chat, "reply").unwrap();
            assert!(mark_delivered(&mut chat, "reply").is_err());
            assert!(retry_source(&chat, "reply").is_err());
            assert_eq!(unresolved(&chat), None);
            assert_eq!(chat.messages[1].tools.len(), 1);
        }
        for (evidence, tools, delivery) in [
            ("clicked", 2, Delivery::Delivered),
            ("reply", 1, Delivery::Delivered),
            ("rejected", 1, Delivery::NotSent),
            ("dropped", 1, Delivery::NotSent),
        ] {
            let mut chat = interrupted(evidence, tools);
            restore_after_restart(&mut chat);
            assert_eq!(unresolved(&chat), None);
            assert_eq!(
                chat.messages[1].receipt.as_ref().unwrap().delivery,
                delivery
            );
        }
    }

    #[test]
    fn a_tool_call_proves_delivery_before_its_step_is_saved() {
        // tools_before 1 and one saved step: no finished step since this Send.
        let mut chat = interrupted("pending", 1);
        assert!(note_call(&mut chat, "reply"));
        assert!(!note_call(&mut chat, "reply"));
        restore_after_restart(&mut chat);
        assert_eq!(unresolved(&chat), None);
        assert_eq!(chat.messages[1].receipt.as_ref().unwrap().delivery, Delivery::Delivered);
        assert!(chat.messages[1].error.is_none());
        for evidence in ["rejected", "dropped", "reply"] {
            assert!(!note_call(&mut interrupted(evidence, 1), "reply"));
        }
    }

    #[test]
    fn failed_page_uses_durable_delivery_evidence_without_resending() {
        for (evidence, tools, expected) in [
            ("not_sent", 0, Delivery::NotSent),
            ("pending", 1, Delivery::Uncertain),
            ("clicked", 1, Delivery::Uncertain),
            ("clicked", 2, Delivery::Delivered),
            ("reply", 1, Delivery::Delivered),
            ("rejected", 1, Delivery::NotSent),
            ("dropped", 1, Delivery::NotSent),
        ] {
            let mut chat = interrupted(evidence, tools);
            assert_eq!(finish_page_failure(&mut chat, "reply").unwrap(), Some(expected));
            assert_eq!(chat.messages[1].receipt.as_ref().unwrap().attempts.len(), 1);
            assert_eq!(chat.messages[1].tools.len(), tools);
            let error = if expected == Delivery::Uncertain { UNCERTAIN } else { crate::gemini::PAGE_FAILED };
            assert_eq!(chat.messages[1].error.as_deref(), Some(error));
        }
    }

    #[test]
    fn preflight_failure_keeps_the_old_uncertainty_and_a_send_moves_it() {
        let mut chat = interrupted("pending", 0);
        restore_after_restart(&mut chat);
        let mut retry = chat.messages[1].clone();
        retry.id = "retry".into();
        let receipt = retry.receipt.as_mut().unwrap();
        receipt.resend_of = Some("reply".into());
        receipt.attempts[0].evidence = Evidence::Rejected;
        chat.messages.push(chat.messages[0].clone());
        chat.messages.push(retry);
        let delivery = finish(&mut chat, "retry").unwrap();
        settle_predecessor(&mut chat, "retry", delivery);
        assert_eq!(unresolved(&chat), Some("reply"));
        chat.messages[3].receipt.as_mut().unwrap().attempts[0].evidence = Evidence::Clicked;
        let delivery = finish(&mut chat, "retry").unwrap();
        settle_predecessor(&mut chat, "retry", delivery);
        assert_eq!(unresolved(&chat), Some("retry"));
        assert_eq!(
            chat.messages[1]
                .receipt
                .as_ref()
                .unwrap()
                .resent_as
                .as_deref(),
            Some("retry")
        );
    }
}

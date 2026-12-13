//! Rust-side `processSession` WebChannel reply-frame parser and debug-capture secret redactor.
//!
//! Security invariant (AGENTS.md §1): Google cookies, WIZ tokens, `SAPISIDHASH` headers,
//! and WebChannel session IDs (`gsessionid`, `SID`) never leave the hollow WebView2 page
//! (`src-tauri/src/hollow.js`). This module handles only non-secret reply frames and redaction.
//! See `docs/decisions/0023-hollow-origin-process-session.md`.
use crate::binding::channel::{is_hex_id, Record as BindingRecord};
use serde::Serialize;
use serde_json::Value;

pub const HOLLOW_HOST_URL: &str = "https://gemini.google.com/app";

const CONNECTOR_PREFIX: &str = "custom_mcp__";
const CALLING_MARKER: &str = "Connecting to {tool_logo_placeholder} {tool_name_placeholder}";
pub(crate) const ACTION_CARD_PREFIX: &str = "http://googleusercontent.com/action_card_content/";

/// Custom MCP tool announcement observed in `detail[6][1]` of a `processSession` JSON frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToolAnnouncement {
    pub connector_id: String,
    pub title: String,
    pub marker: Option<String>,
    pub status: i64,
}

/// Gemini's tool consent card (`remy-confirmation-card-v2`) embedded in `detail[4][0][12]`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConsentCard {
    pub entry_title: String,
    pub prompt_text: String,
    pub details: Option<String>,
    pub options: Vec<String>,
}

/// Thinking level entry returned by `batchexecute?rpcids=otAQ7b`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ThinkingLevel {
    pub id: u32,
    pub label: String,
    pub subtitle: String,
}

/// Model option returned by `batchexecute?rpcids=otAQ7b`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelOption {
    pub hex_id: String,
    pub name: String,
    pub subtitle: String,
    pub mode: u32,
    pub available: bool,
    pub thinking_levels: Vec<ThinkingLevel>,
}

/// Custom MCP connector entry returned by `batchexecute?rpcids=cYRIkd`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedApp {
    pub connector_id: String,
    pub title: String,
}

/// Parsed fields from a single `processSession` JSON+protobuf content frame (`detail = response[3][3]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TurnFrame {
    pub position: (u64, usize),
    pub counter: Option<u64>,
    pub conversation: Option<String>,
    pub reply: Option<String>,
    pub done: bool,
    pub text: Option<String>,
    pub thoughts: Option<String>,
    pub generated_images: Vec<String>,
    pub tool_announcement: Option<ToolAnnouncement>,
    pub consent_card: Option<ConsentCard>,
    pub model_name: Option<String>,
    pub chat_title: Option<String>,
    pub continuation_token: Option<String>,
    pub linked_connectors: Vec<String>,
    pub tool_calls: Vec<(String, String, i64)>,
}

impl TurnFrame {
    pub(super) fn has_turn_content(&self) -> bool {
        self.text.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.thoughts.as_deref().is_some_and(|s| !s.trim().is_empty())
            || !self.generated_images.is_empty()
            || self.consent_card.is_some()
            || !self.tool_calls.is_empty()
            || self.tool_announcement.as_ref().is_some_and(|t| t.is_calling() || t.is_delivered())
    }

    /// Convert this JSON+protobuf frame into a `binding::channel::Record` using the exact same
    /// attribution invariants as `binding/channel.rs` (hex IDs, `outer_reply == inner_reply`,
    /// `status == 1`, exact `CALLING_MARKER`, and unique match against configured entry titles).
    pub fn to_binding_record<'a>(&'a self, titles: &[String]) -> Option<BindingRecord<'a>> {
        let counter = self.counter?;
        let conversation = self.conversation.as_deref()?;
        let reply = self.reply.as_deref()?;
        let entry = self.tool_announcement.as_ref().and_then(|tool| {
            if !tool.is_calling() {
                return None;
            }
            let suffix = tool.connector_id.strip_prefix(CONNECTOR_PREFIX)?;
            if suffix.is_empty()
                || !suffix
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
            {
                return None;
            }
            let mut matching = titles
                .iter()
                .enumerate()
                .filter(|(_, saved)| saved.as_str() == tool.title.as_str());
            let (idx, _) = matching.next()?;
            matching.next().is_none().then_some(idx)
        });
        Some(BindingRecord {
            position: self.position,
            counter,
            conversation,
            reply,
            entry,
        })
    }
}

// Measured live 2026-12-12 (docs/research/tool-call-attribution.md): each call gets one status 1
// frame before it is sent and one status 4 frame after its result came back; three parallel
// calls gave 1, 1, 1, then 4, 4, 4. Only status 1 announces a call.
impl ToolAnnouncement {
    pub(crate) fn is_calling(&self) -> bool {
        self.status == 1 && self.marker.as_deref() == Some(CALLING_MARKER)
    }

    fn is_delivered(&self) -> bool {
        self.status == 4 && self.marker.as_deref() == Some(CALLING_MARKER)
    }
}

/// Classified event parsed from a `processSession` downlink WebChannel frame.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WebChannelEvent {
    Ack,
    Content(Box<TurnFrame>),
    End,
    StatusError { code: i64, message: String },
}

/// Incremental streaming parser for Google WebChannel `<len>\n<json>` reply frames.
///
/// Handles arbitrary chunk splits and UTF-16 vs UTF-8 length differences by skipping the
/// leading length line and parsing each balanced JSON array.
#[derive(Default)]
pub struct WebChannelParser {
    buf: Vec<u8>,
    expecting_json: bool,
    depth: usize,
    in_string: bool,
    escaped: bool,
    pub last_id: u64,
}

const MAX_WC_FRAME: usize = 2 * 1024 * 1024;

impl WebChannelParser {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(
        &mut self,
        chunk: &[u8],
        mut on_event: impl FnMut(WebChannelEvent),
    ) -> Result<(), String> {
        for &b in chunk {
            if self.buf.len() >= MAX_WC_FRAME {
                return Err("WebChannel frame exceeded 2 MiB limit".into());
            }
            if !self.expecting_json {
                if b.is_ascii_digit() || b.is_ascii_whitespace() {
                    continue;
                }
                if b != b'[' {
                    return Err(format!("unexpected WebChannel prefix byte: 0x{b:02x}"));
                }
                self.expecting_json = true;
                self.depth = 1;
                self.in_string = false;
                self.escaped = false;
                self.buf.clear();
                self.buf.push(b);
                continue;
            }

            self.buf.push(b);
            if self.escaped {
                self.escaped = false;
                continue;
            }
            if self.in_string {
                match b {
                    b'\\' => self.escaped = true,
                    b'"' => self.in_string = false,
                    _ => {}
                }
                continue;
            }
            match b {
                b'"' => self.in_string = true,
                b'[' => self.depth += 1,
                b']' => {
                    self.depth = self
                        .depth
                        .checked_sub(1)
                        .ok_or_else(|| "unbalanced WebChannel JSON brackets".to_string())?;
                    if self.depth == 0 {
                        self.expecting_json = false;
                        let frame_bytes = std::mem::take(&mut self.buf);
                        self.dispatch_frame(&frame_bytes, &mut on_event)?;
                    }
                }
                _ => {}
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub fn is_incomplete(&self) -> bool {
        self.expecting_json
    }

    fn dispatch_frame(
        &mut self,
        bytes: &[u8],
        on_event: &mut impl FnMut(WebChannelEvent),
    ) -> Result<(), String> {
        let items: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid WebChannel JSON: {e}"))?;
        let Some(arr) = items.as_array() else {
            return Ok(());
        };
        for item in arr {
            let Some(pair) = item.as_array() else {
                continue;
            };
            if pair.len() < 2 {
                continue;
            }
            let seq = pair[0].as_u64().unwrap_or(self.last_id);
            if seq > self.last_id {
                self.last_id = seq;
            }
            if let Some(ev) = classify_payload(seq, &pair[1]) {
                on_event(ev);
            }
        }
        Ok(())
    }
}

fn extract_consent_card(cand: &[Value]) -> Option<ConsentCard> {
    let cards_container = cand.get(12)?.as_array()?.get(34)?.as_array()?;
    for entry in cards_container {
        let Some(wrapper) = entry.as_array() else {
            continue;
        };
        let is_action_card = wrapper
            .first()
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .is_some_and(|s| s.starts_with(ACTION_CARD_PREFIX));
        if !is_action_card {
            continue;
        }
        for slot in wrapper.iter().skip(1) {
            let Some(card) = slot.as_array() else {
                continue;
            };
            let Some(entry_title) = card.get(1).and_then(Value::as_str) else {
                continue;
            };
            let Some(prompt_text) = card.get(2).and_then(Value::as_str) else {
                continue;
            };
            let mut options = Vec::new();
            for idx in [6usize, 7, 8] {
                if let Some(label) = card
                    .get(idx)
                    .and_then(Value::as_array)
                    .and_then(|a| a.first())
                    .and_then(Value::as_array)
                    .and_then(|b| b.first())
                    .and_then(Value::as_str)
                {
                    options.push(label.to_string());
                }
            }
            let details = card
                .get(11)
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_array)
                .and_then(|b| b.get(2))
                .and_then(Value::as_str)
                .map(String::from);
            return Some(ConsentCard {
                entry_title: entry_title.to_string(),
                prompt_text: prompt_text.to_string(),
                details,
                options,
            });
        }
    }
    None
}

/// Parse the `otAQ7b` `batchexecute` response into structured model + thinking-level options.
pub fn parse_ot_aq7b_models(raw_body: &str) -> Vec<ModelOption> {
    let mut inner_json = None;
    for line in raw_body.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Ok(val) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(rows) = val.as_array() else {
            continue;
        };
        for row in rows {
            let Some(a) = row.as_array() else {
                continue;
            };
            if a.first().and_then(Value::as_str) == Some("wrb.fr")
                && a.get(1).and_then(Value::as_str) == Some("otAQ7b")
            {
                if let Some(s) = a.get(2).and_then(Value::as_str) {
                    inner_json = serde_json::from_str::<Value>(s).ok();
                    break;
                }
            }
        }
        if inner_json.is_some() {
            break;
        }
    }
    let Some(root) = inner_json.and_then(|v| v.as_array().cloned()) else {
        return Vec::new();
    };

    // Map mode id -> thinking levels from the policy table (e.g. ["neon_pro_policy", [...]]).
    let mut levels_by_mode: std::collections::HashMap<u32, Vec<ThinkingLevel>> =
        std::collections::HashMap::new();
    for slot in &root {
        let Some(policy) = slot.as_array() else {
            continue;
        };
        if policy.first().and_then(Value::as_str).is_none() {
            continue;
        }
        let Some(entries) = policy.get(1).and_then(Value::as_array) else {
            continue;
        };
        for entry in entries {
            let Some(e) = entry.as_array() else {
                continue;
            };
            let Some(mode) = e
                .first()
                .and_then(Value::as_array)
                .and_then(|hdr| hdr.get(1))
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
            else {
                continue;
            };
            let Some(lvls) = e.get(1).and_then(Value::as_array) else {
                continue;
            };
            let mut parsed = Vec::new();
            for lvl in lvls {
                let Some(la) = lvl.as_array() else {
                    continue;
                };
                if let (Some(id), Some(label)) = (
                    la.first().and_then(Value::as_u64).and_then(|n| u32::try_from(n).ok()),
                    la.get(1).and_then(Value::as_str),
                ) {
                    let subtitle = la.get(2).and_then(Value::as_str).unwrap_or("").to_string();
                    parsed.push(ThinkingLevel {
                        id,
                        label: label.to_string(),
                        subtitle,
                    });
                }
            }
            if !parsed.is_empty() {
                levels_by_mode.insert(mode, parsed);
            }
        }
    }

    // Top-level root[16] (field 17, 0-based index 16) lists restricted/unavailable mode IDs
    // on accounts without access (e.g. `[8, 0, 38]` on Pro accounts where mode 8 = 4 Carbon).
    let restricted_mode = root
        .get(16)
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_u64)
        .and_then(|n| u32::try_from(n).ok())
        .filter(|&n| n > 0);

    let mut out = Vec::new();
    if let Some(models) = root.get(15).and_then(Value::as_array) {
        for m in models {
            let Some(a) = m.as_array() else {
                continue;
            };
            let Some(hex_id) = a.first().and_then(Value::as_str) else {
                continue;
            };
            let name = a
                .get(19)
                .and_then(Value::as_str)
                .or_else(|| a.get(2).and_then(Value::as_str))
                .or_else(|| a.get(1).and_then(Value::as_str))
                .unwrap_or(hex_id)
                .to_string();
            // For Auto, a[11] repeats "Auto" while a[12] / a[2] holds "Adapts to your needs".
            let subtitle = [11usize, 12, 2]
                .into_iter()
                .filter_map(|idx| a.get(idx).and_then(Value::as_str))
                .find(|s| !s.is_empty() && !s.eq_ignore_ascii_case(&name))
                .or_else(|| a.get(11).and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            let mode = a
                .get(17)
                .and_then(Value::as_u64)
                .and_then(|n| u32::try_from(n).ok())
                .unwrap_or(0);
            let available = restricted_mode.is_none_or(|rm| rm != mode);
            let thinking_levels = levels_by_mode.get(&mode).cloned().unwrap_or_default();
            out.push(ModelOption {
                hex_id: hex_id.to_string(),
                name,
                subtitle,
                mode,
                available,
                thinking_levels,
            });
        }
    }
    out
}

/// Parse connected custom MCP apps (`custom_mcp__<id>`) from `batchexecute?rpcids=cYRIkd`.
pub fn parse_cyrikd_connectors(raw_body: &str) -> Vec<ConnectedApp> {
    let mut inner_json = None;
    for line in raw_body.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') {
            continue;
        }
        let Ok(Value::Array(items)) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        for item in items {
            let Some(arr) = item.as_array() else {
                continue;
            };
            if arr.first().and_then(Value::as_str) == Some("wrb.fr")
                && arr.get(1).and_then(Value::as_str) == Some("cYRIkd")
            {
                if let Some(s) = arr.get(2).and_then(Value::as_str) {
                    inner_json = Some(s.to_string());
                    break;
                }
            }
        }
        if inner_json.is_some() {
            break;
        }
    }
    let Some(inner_str) = inner_json else {
        return Vec::new();
    };
    let Ok(Value::Array(root)) = serde_json::from_str::<Value>(&inner_str) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    if let Some(connected) = root.first().and_then(Value::as_array) {
        for app in connected {
            let Some(arr) = app.as_array() else {
                continue;
            };
            let Some(id_pair) = arr.first().and_then(Value::as_array) else {
                continue;
            };
            let Some(cid) = id_pair.first().and_then(Value::as_str) else {
                continue;
            };
            if !cid.starts_with(CONNECTOR_PREFIX) {
                continue;
            }
            let title = id_pair
                .get(1)
                .and_then(Value::as_str)
                .or_else(|| arr.get(1).and_then(Value::as_str))
                .unwrap_or("")
                .to_string();
            if !title.is_empty() {
                out.push(ConnectedApp {
                    connector_id: cid.to_string(),
                    title,
                });
            }
        }
    }
    out
}

fn model_rank(name: &str) -> u8 {
    let lower = name.to_lowercase();
    if lower.contains("carbon") {
        0
    } else if lower.contains("neon") {
        1
    } else if lower.contains("hydrogen") {
        2
    } else if lower == "auto" {
        3
    } else {
        4
    }
}

/// Sort models in owner-specified order: Carbon, then Neon, then Hydrogen, then Auto.
pub fn sort_models(options: &[ModelOption]) -> Vec<ModelOption> {
    let mut sorted = options.to_vec();
    sorted.sort_by_key(|m| model_rank(&m.name));
    sorted
}

/// Format `otAQ7b` model options into the exact `{ "modes": [...] }` JSON schema the UI model
/// picker expects (matching `chat.js::readModes()`), ordered Carbon → Neon → Hydrogen → Auto.
pub fn models_menu(options: &[ModelOption], selected_label: Option<&str>) -> Value {
    let sorted = sort_models(options);
    let default_on = selected_label
        .and_then(|sel| {
            sorted
                .iter()
                .find(|m| m.available && m.name.eq_ignore_ascii_case(sel))
                .map(|m| m.name.as_str())
        })
        .or_else(|| sorted.iter().find(|m| m.available).map(|m| m.name.as_str()));

    let modes: Vec<Value> = sorted
        .iter()
        .map(|m| {
            let levels: Vec<Value> = m
                .thinking_levels
                .iter()
                .enumerate()
                .map(|(li, lvl)| {
                    serde_json::json!({
                        "label": lvl.label,
                        "hint": lvl.subtitle,
                        "on": li == 0,
                        "id": lvl.id,
                    })
                })
                .collect();
            let mut item = serde_json::json!({
                "label": m.name,
                "hint": m.subtitle,
                "on": m.available && default_on == Some(m.name.as_str()),
                "levels": levels,
                "hexId": m.hex_id,
                "mode": m.mode,
            });
            if !m.available {
                item["limited"] = serde_json::json!("Not available on this account");
            }
            item
        })
        .collect();
    serde_json::json!({ "modes": modes })
}

/// Resolve UI `{ mode, level }` labels strictly against `otAQ7b` options into
/// `(model_hex_id, mode, think)`. Never falls back silently on unknown or unavailable labels.
pub fn resolve_model_choice(
    options: &[ModelOption],
    mode_label: Option<&str>,
    level_label: Option<&str>,
) -> Result<(String, u32, u32), String> {
    let sorted = sort_models(options);
    let model = match mode_label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(wanted) => {
            let found = sorted
                .iter()
                .find(|m| m.name.eq_ignore_ascii_case(wanted))
                .ok_or_else(|| format!("Unknown model '{wanted}'."))?;
            if !found.available {
                return Err(format!("Model '{}' is not available on this account.", found.name));
            }
            found
        }
        None => sorted
            .iter()
            .find(|m| m.available && !m.name.eq_ignore_ascii_case("Auto"))
            .or_else(|| sorted.iter().find(|m| m.available))
            .ok_or_else(|| "No available Gemini models found.".to_string())?,
    };
    let think = match level_label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(wanted) => model
            .thinking_levels
            .iter()
            .find(|l| l.label.eq_ignore_ascii_case(wanted))
            .map(|l| l.id)
            .ok_or_else(|| format!("Unknown thinking level '{wanted}' for model '{}'.", model.name))?,
        None => model.thinking_levels.first().map(|l| l.id).unwrap_or(0),
    };
    Ok((model.hex_id.clone(), model.mode, think))
}

/// Detect a Gemini usage-limit signal from a WebChannel status error or reply text.
/// Returns a concise human-readable reason (e.g. `"Limit resets ..."` or `"Gemini usage limit reached."`).
pub fn detect_usage_limit(status_error: Option<&str>, text: &str) -> Option<String> {
    if let Some(err) = status_error {
        let lower = err.to_lowercase();
        if err.starts_with("8:")
            || lower.contains("resource_exhausted")
            || lower.contains("usage limit")
            || lower.contains("rate limit")
            || lower.contains("quota")
        {
            return Some(err.to_string());
        }
    }
    // Only treat reply text as a Gemini usage limit when the entire reply is Gemini's short
    // boilerplate limit message (never a normal answer that discusses API rate limits).
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.len() > 320 || trimmed.contains("```") {
        return None;
    }
    let lower = trimmed.to_lowercase();
    if lower.starts_with("you've reached your usage limit")
        || lower.starts_with("you have reached your usage limit")
        || lower.starts_with("you've reached the usage limit")
        || lower.starts_with("limit resets")
    {
        return Some(trimmed.lines().next().unwrap_or(trimmed).trim().to_string());
    }
    None
}

pub fn classify_payload(seq: u64, payload: &Value) -> Option<WebChannelEvent> {
    if let Some(obj) = payload.as_object() {
        if let Some(sm) = obj.get("__sm__").and_then(|v| v.get("status")) {
            return Some(parse_status_error(sm));
        }
        return None;
    }
    let arr = payload.as_array()?;
    if arr.is_empty() {
        return None;
    }
    if let Some(tag) = arr[0].as_str() {
        return match tag {
            "close" => Some(WebChannelEvent::End),
            _ => None, // "noop", "c" (session id stays in-page)
        };
    }

    let msg = arr[0].as_array()?;
    if msg.len() == 1 && msg[0].as_array().is_some_and(Vec::is_empty) {
        return Some(WebChannelEvent::Ack);
    }
    if msg.len() == 4
        && msg[0].is_null()
        && msg[1].is_null()
        && msg[2].is_null()
        && msg[3].as_array().is_some_and(Vec::is_empty)
    {
        return Some(WebChannelEvent::End);
    }

    let body = msg.get(1)?.as_array()?;
    let counter = body
        .first()
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let cands = body.get(6)?.as_array()?;
    let first = cands.first()?.as_array()?;
    let done = first.first().and_then(Value::as_i64) == Some(1);
    let outer_reply = first
        .get(1)
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str);
    let detail = first
        .get(3)
        .and_then(Value::as_array)
        .and_then(|wrap| wrap.get(3))
        .and_then(Value::as_array);

    let mut conversation = None;
    let mut reply = None;
    let mut text = None;
    let mut thoughts = None;
    let mut generated_images = Vec::new();
    let mut tool_announcement = None;
    let mut consent_card = None;
    let mut model_name = None;
    let mut chat_title = None;
    let mut continuation_token = None;
    let mut linked_connectors = Vec::new();
    let mut tool_calls = Vec::new();

    if let Some(d) = detail {
        // detail[1] = ["c_<conv>", "r_<reply>"]
        if let Some(ids) = d.get(1).and_then(Value::as_array) {
            if let Some(c) = ids
                .first()
                .and_then(Value::as_str)
                .and_then(|s| s.strip_prefix("c_"))
                .filter(|id| is_hex_id(id))
            {
                conversation = Some(c.to_string());
            }
            if let Some(inner_r) = ids.get(1).and_then(Value::as_str) {
                if outer_reply == Some(inner_r) {
                    if let Some(r) = inner_r.strip_prefix("r_").filter(|id| is_hex_id(id)) {
                        reply = Some(r.to_string());
                    }
                }
            }
        }

        // detail[4][0] = primary candidate (text at [1][0], thoughts at [37][0][0], consent card at [12][34], images at [12][7])
        if let Some(cand) = d
            .get(4)
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(Value::as_array)
        {
            if let Some(t) = cand
                .get(1)
                .and_then(Value::as_array)
                .and_then(|parts| parts.first())
                .and_then(Value::as_str)
            {
                text = Some(super::blocks::strip_citation_markers(t));
            }
            if let Some(th) = cand
                .get(37)
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_array)
                .and_then(|b| b.first())
                .and_then(Value::as_str)
            {
                if !th.is_empty() {
                    thoughts = Some(th.to_string());
                }
            }
            if let Some(imgs) = cand
                .get(12)
                .and_then(Value::as_array)
                .and_then(|s12| s12.get(7))
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(Value::as_array)
            {
                for img in imgs {
                    let url = img
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_array)
                        .and_then(|b| b.get(3))
                        .and_then(Value::as_array)
                        .and_then(|c| c.get(3))
                        .and_then(Value::as_str);
                    if let Some(url) = url {
                        if url.starts_with("https://") {
                            generated_images.push(url.to_string());
                        }
                    }
                }
            }
            consent_card = extract_consent_card(cand);
        }

        // detail[6][1] = [connector_id, [_, _, title, _, _, marker], status]
        if let Some(tool) = d
            .get(6)
            .and_then(Value::as_array)
            .and_then(|slot| slot.get(1))
            .and_then(Value::as_array)
        {
            if let (Some(connector_id), Some(display), Some(status)) = (
                tool.first().and_then(Value::as_str),
                tool.get(1).and_then(Value::as_array),
                tool.get(2).and_then(Value::as_i64),
            ) {
                if let Some(title) = display.get(2).and_then(Value::as_str) {
                    let marker = display.get(5).and_then(Value::as_str).map(String::from);
                    tool_announcement = Some(ToolAnnouncement {
                        connector_id: connector_id.to_string(),
                        title: title.to_string(),
                        marker,
                        status,
                    });
                }
            }
        }

        // detail[10][0] = auto-generated chat title
        if let Some(title) = d
            .get(10)
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
        {
            chat_title = Some(title.to_string());
        }

        // detail[24] = tool invocation metadata & linked custom MCP connectors
        if let Some(meta) = d.get(24).and_then(Value::as_array) {
            if let Some(calls) = meta.first().and_then(Value::as_array) {
                for call in calls {
                    if let Some(a) = call.as_array() {
                        if let (Some(cid), Some(name), Some(code)) = (
                            a.first().and_then(Value::as_str),
                            a.get(1).and_then(Value::as_str),
                            a.get(2).and_then(Value::as_i64),
                        ) {
                            tool_calls.push((cid.to_string(), name.to_string(), code));
                        }
                    }
                }
            }
            if let Some(linked) = meta.get(6).and_then(Value::as_array) {
                for item in linked {
                    if let Some(cid) = item
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                    {
                        if cid.starts_with(CONNECTOR_PREFIX) {
                            linked_connectors.push(cid.to_string());
                        }
                    }
                }
            }
        }

        // detail[25] (field 26) = continuation token for follow-up turns / "Allow once" cards
        if let Some(tok) = d.get(25).and_then(Value::as_str) {
            if !tok.is_empty() {
                continuation_token = Some(tok.to_string());
            }
        }

        // detail[42] = model label (e.g. "4 Hydrogen", "3.5 Flash-Lite")
        if let Some(model) = d.get(42).and_then(Value::as_str) {
            if !model.is_empty() {
                model_name = Some(model.to_string());
            }
        }
    }

    if !done
        && conversation.is_none()
        && reply.is_none()
        && text.is_none()
        && thoughts.is_none()
        && generated_images.is_empty()
        && tool_announcement.is_none()
        && tool_calls.is_empty()
        && consent_card.is_none()
        && chat_title.is_none()
        && continuation_token.is_none()
    {
        return None;
    }

    Some(WebChannelEvent::Content(Box::new(TurnFrame {
        position: (seq, 0),
        counter,
        conversation,
        reply,
        done,
        text,
        thoughts,
        generated_images,
        tool_announcement,
        consent_card,
        model_name,
        chat_title,
        continuation_token,
        linked_connectors,
        tool_calls,
    })))
}

fn parse_status_error(status: &Value) -> WebChannelEvent {
    let first = status
        .as_array()
        .and_then(|a| a.first())
        .and_then(Value::as_array)
        .and_then(|a| a.first());
    if let Some(tuple) = first.and_then(Value::as_array) {
        let code = tuple.first().and_then(Value::as_i64).unwrap_or(2);
        let message = tuple
            .get(1)
            .and_then(Value::as_str)
            .unwrap_or("unknown processSession error")
            .to_string();
        return WebChannelEvent::StatusError { code, message };
    }
    if let Some(err) = first.and_then(|v| v.get("error")) {
        let code = err.get("code").and_then(Value::as_i64).unwrap_or(400);
        let message = err
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("invalid payload")
            .to_string();
        return WebChannelEvent::StatusError { code, message };
    }
    // An unknown shape carries no frame text: the error is logged and saved with the reply, and
    // raw frames never are (AGENTS.md token confinement; security review 2026-12-13).
    WebChannelEvent::StatusError {
        code: 2,
        message: "unrecognised processSession status".into(),
    }
}

#[cfg(debug_assertions)]
#[cfg(test)]
fn decode_key_lower(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push(((hi << 4) | lo).to_ascii_lowercase());
                i += 3;
                continue;
            }
        }
        out.push(bytes[i].to_ascii_lowercase());
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(debug_assertions)]
#[cfg(test)]
fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Redact sensitive query parameters (`$httpHeaders`, `gsessionid`, `SID`, `at`, `key`, `f.sid`)
/// before logging or storing wire-capture records. Each key is percent-decoded before matching so
/// encodings like `%24httpHeaders` or `f%2Esid` are always caught.
#[cfg(debug_assertions)]
#[cfg(test)]
pub fn redact_url(raw_url: &str) -> String {
    let Some((base, query)) = raw_url.split_once('?') else {
        return raw_url.to_string();
    };
    let mut out = String::with_capacity(raw_url.len());
    out.push_str(base);
    out.push('?');
    for (idx, part) in query.split('&').enumerate() {
        if idx > 0 {
            out.push('&');
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        let decoded = decode_key_lower(k);
        if matches!(
            decoded.as_str(),
            "$httpheaders" | "gsessionid" | "sid" | "at" | "key" | "f.sid" | "authorization"
        ) {
            out.push_str(k);
            out.push_str("=<redacted>");
        } else {
            out.push_str(k);
            if !v.is_empty() || part.contains('=') {
                out.push('=');
                out.push_str(v);
            }
        }
    }
    out
}

/// Redact XSRF `at=` and `authorization=` parameters from form-encoded POST bodies.
/// Each key is percent-decoded before matching.
#[cfg(debug_assertions)]
#[cfg(test)]
pub fn redact_post_body(body: &str) -> String {
    let mut out = String::with_capacity(body.len());
    for (idx, part) in body.split('&').enumerate() {
        if idx > 0 {
            out.push('&');
        }
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        let decoded = decode_key_lower(k);
        if matches!(decoded.as_str(), "at" | "authorization" | "$httpheaders") {
            out.push_str(k);
            out.push_str("=<redacted>");
        } else {
            out.push_str(k);
            if !v.is_empty() || part.contains('=') {
                out.push('=');
                out.push_str(v);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::binding::{self, Caller, Capture};
    use crate::gemini::Page;
    use std::time::Instant;

    #[test]
    fn first_content_excludes_metadata_and_blank_text() {
        let payload = serde_json::json!([[
            null,
            [1, null, null, null, null, null, [[0, ["r_1234"], null,
                [null, null, null, [null, ["c_abcd", "r_1234"]]]]]]
        ]]);
        let Some(WebChannelEvent::Content(mut frame)) = classify_payload(1, &payload) else {
            panic!("expected a metadata frame");
        };
        frame.text = Some(" \n".into());
        frame.thoughts = Some(String::new());
        assert!(!frame.has_turn_content());

        frame.text = Some("Reply".into());
        assert!(frame.has_turn_content());
        frame.text = None;

        frame.thoughts = Some("Working through the question".into());
        assert!(frame.has_turn_content());
        frame.thoughts = None;

        frame.tool_calls.push(("connector".into(), "list_files".into(), 2));
        assert!(frame.has_turn_content());
    }

    #[tokio::test]
    async fn parses_real_signed_in_gate_a_and_gate_b_frames_and_binds_tool_call() {
        // Real frames captured from signed-in Windows Gate B (2026-12-06); continuation token at detail[25].
        let stream = concat!(
            "14\n[[1,[\"noop\"]]]",
            "12\n[[2,[[[]]]]]",
            "147\n[[3,[[null,[\"1\",null,null,null,null,null,[[0,[\"c93c6873-fb65-4dbb-bf5c-9440b9f4e200\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"\"]]]]]]]]]]",
            "147\n[[4,[[null,[\"2\",null,null,null,null,null,[[0,[\"r_bdee03d8498bbbc3\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"r_bdee03d8498bbbc3\"]]]]]]]]]]",
            "338\n[[5,[[null,[\"3\",null,null,null,null,null,[[0,[\"r_bdee03d8498bbbc3\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"r_bdee03d8498bbbc3\"],null,null,null,null,[null,[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\",[null,null,\"Progravity\",\"\",null,\"Connecting to {tool_logo_placeholder} {tool_name_placeholder}\"],1]]]]]]]]]]]",
            "269\n[[6,[[null,[\"4\",null,null,null,null,null,[[0,[\"r_bdee03d8498bbbc3\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"r_bdee03d8498bbbc3\"],null,null,null,null,[null,[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\",[null,null,\"Progravity\",\"\"],5]]]]]]]]]]]",
            "500\n[[9,[[null,[\"7\",null,null,null,null,null,[[1,[\"r_bdee03d8498bbbc3\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"r_bdee03d8498bbbc3\"],null,null,[[\"rc_0fe61e46a36fbee5\",[\"0\"]]],null,null,null,\"IN\",null,null,null,null,null,1,null,null,null,null,\"en\",null,null,null,1,[[[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\",\"list_files\",2]],[0,1,0],[0,0,0,0,0,0],0,[],null,[[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\"],[\"custom_mcp__c97c781042343a68000661e5dfab5fad066c77cafe0dc983\"]],null,null,0],null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,\"3.5 Flash-Lite\"]]]]]]]]]",
            "211\n[[10,[[null,[\"8\",null,null,null,null,null,[[0,[\"r_bdee03d8498bbbc3\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"r_bdee03d8498bbbc3\"],null,null,null,null,null,null,null,null,[\"Project File Count\"]]]]]]]]]]",
            "296\n[[11,[[null,[\"9\",null,null,null,null,null,[[0,[\"r_bdee03d8498bbbc3\"],null,[null,null,null,[null,[\"c_9b7a7cd47ecf5dbf\",\"r_bdee03d8498bbbc3\"],null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,\"AwAAAAAAAAAQANM7mBjXKZR5a9yDJBo\"]]]]]]]]]",
            "28\n[[13,[[null,null,null,[]]]]]"
        );

        let mut parser = WebChannelParser::new();
        let mut events = Vec::new();
        for chunk in stream.as_bytes().chunks(13) {
            parser.feed(chunk, |ev| events.push(ev)).unwrap();
        }
        assert!(!parser.is_incomplete());
        assert_eq!(parser.last_id, 13);
        assert!(matches!(events.first(), Some(WebChannelEvent::Ack)));
        assert!(matches!(events.last(), Some(WebChannelEvent::End)));

        let titles = std::array::from_fn::<_, { crate::server::ENTRIES }, _>(crate::server::name);
        let sent = Instant::now();
        let cap = Capture::open(Page::MAIN);
        cap.begin(sent, None);

        let mut final_text = None;
        let mut model = None;
        let mut title = None;
        let mut cont = None;
        let mut linked = Vec::new();
        let mut announced = Vec::new();
        let mut content_frames = Vec::new();

        for ev in &events {
            if let WebChannelEvent::Content(frame) = ev {
                if frame.has_turn_content() {
                    content_frames.push(frame.position.0);
                }
                if let Some(rec) = frame.to_binding_record(&titles) {
                    if let Some(e) = rec.entry {
                        announced.push(e);
                    }
                    cap.record(sent, Instant::now(), rec);
                }
                if let Some(t) = &frame.text {
                    final_text = Some(t.clone());
                }
                if let Some(m) = &frame.model_name {
                    model = Some(m.clone());
                }
                if let Some(ct) = &frame.chat_title {
                    title = Some(ct.clone());
                }
                if let Some(tok) = &frame.continuation_token {
                    cont = Some(tok.clone());
                }
                if !frame.linked_connectors.is_empty() {
                    linked = frame.linked_connectors.clone();
                }
            }
        }

        assert_eq!(content_frames, vec![5, 9]);
        assert_eq!(announced, vec![0]);
        assert_eq!(final_text.as_deref(), Some("0"));
        assert_eq!(model.as_deref(), Some("3.5 Flash-Lite"));
        assert_eq!(title.as_deref(), Some("Project File Count"));
        assert_eq!(cont.as_deref(), Some("AwAAAAAAAAAQANM7mBjXKZR5a9yDJBo"));
        assert_eq!(linked.len(), 2);

        let bound = binding::caller(0, Instant::now(), vec![Page::MAIN]).await;
        assert_eq!(bound, Caller::Page(Page::MAIN));
        cap.close();
    }

    #[test]
    fn parses_real_consent_card_and_detail_25_token_from_captured_turns() {
        // Inline fixtures matching verbatim Windows consent-turn1/turn2 frames (self-contained).
        let card_payload = r#"[null,"Progravity","Let Gemini use **write file**?",null,null,null,[["Always allow",[null,null,null,"Always allow"]]],[["Allow once",[null,null,null,"Allow once"]]],[["Don't allow",[null,null,null,"Don't allow"]]],2,"help",[[null,null,"* Path: card1.txt\n* Content: CARD-ONE\n",1]]]"#;
        let card_frame = {
            let mut slot12 = vec![Value::Null; 35];
            let card_val: Value = serde_json::from_str(card_payload).unwrap();
            slot12[34] = serde_json::json!([
                [["http://googleusercontent.com/action_card_content/286f86c1"], Value::Null, card_val]
            ]);
            let mut cand = vec![Value::Null; 13];
            cand[0] = serde_json::json!("rc_6bc4c7d9e0c7be59");
            cand[1] = serde_json::json!([" \n\nhttp://googleusercontent.com/action_card_content/286f86c1"]);
            cand[12] = Value::Array(slot12);
            let detail = serde_json::json!([
                Value::Null,
                ["c_241b8f40f4a4857a", "r_709e3cf1e3b32ca5"],
                Value::Null,
                Value::Null,
                [Value::Array(cand)]
            ]);
            let frame = serde_json::json!([[
                5,
                [[Value::Null, ["3", Value::Null, Value::Null, Value::Null, Value::Null, Value::Null, [[
                    1,
                    ["r_709e3cf1e3b32ca5"],
                    Value::Null,
                    [Value::Null, Value::Null, Value::Null, detail]
                ]]]]]
            ]]).to_string();
            format!("{}\n{frame}", frame.len())
        };
        let cont_frame = format!(
            "296\n[[7,[[null,[\"5\",null,null,null,null,null,[[0,[\"r_709e3cf1e3b32ca5\"],null,[null,null,null,[null,[\"c_241b8f40f4a4857a\",\"r_709e3cf1e3b32ca5\"],{}\"AwAAAAAAAAAQANM7mBjXKZSJtBeeJBo\"]]]]]]]]]",
            "null,".repeat(23)
        );
        let stream = format!("{card_frame}{cont_frame}");
        let mut parser = WebChannelParser::new();
        let mut card = None;
        let mut cont = None;
        parser
            .feed(stream.as_bytes(), |ev| {
                if let WebChannelEvent::Content(frame) = ev {
                    if frame.consent_card.is_some() {
                        card = frame.consent_card;
                    }
                    if frame.continuation_token.is_some() {
                        cont = frame.continuation_token;
                    }
                }
            })
            .unwrap();
        let card = card.expect("consent card parsed");
        assert_eq!(card.entry_title, "Progravity");
        assert_eq!(card.prompt_text, "Let Gemini use **write file**?");
        assert_eq!(card.details.as_deref(), Some("* Path: card1.txt\n* Content: CARD-ONE\n"));
        assert_eq!(card.options, vec!["Always allow", "Allow once", "Don't allow"]);
        assert_eq!(cont.as_deref(), Some("AwAAAAAAAAAQANM7mBjXKZSJtBeeJBo"));
    }

    #[test]
    fn parses_generated_image_url_from_live_image_reply_frame() {
        // Structure verified against docs/research/agent2-step2-2026-12-06/image-reply.frames.txt:
        // detail[4][0][12][7][0][i][0][3][3] holds the https://lh3.googleusercontent.com/gg-dl/... URL.
        let image_frame = r#"[[9,[[null,["7",null,null,null,null,null,[[1,["r_5244a3ffcac1deac"],null,[null,null,null,[null,["c_427d24f45fe44866","r_5244a3ffcac1deac"],null,null,[["rc_b4f9b0b11e10154f",["http://googleusercontent.com/image_generation_content/0"],null,null,null,null,null,null,[2],null,null,null,[null,null,null,null,null,null,null,[[[[null,null,null,[null,1,"watermarked_img_1.png","https://lh3.googleusercontent.com/gg-dl/example-image-id",null,"$AdToken",null,null,null,["1796546432",840499441],null,"image/png",null,null,null,[1408,768,"1127976"]]],["http://googleusercontent.com/image_generation_content/0_1108"],null,[22],null,null,null,null,"im_b3697e5607a77356"]],null,[1]]]]],null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,"Nano Banana 2 Lite"]]]]]]]]]"#;
        let title_frame = r#"[[10,[[null,["8",null,null,null,null,null,[[0,["r_5244a3ffcac1deac"],null,[null,null,null,[null,["c_427d24f45fe44866","r_5244a3ffcac1deac"],null,null,null,null,null,null,null,null,["Blue Sphere Generation"]]]]]]]]]]"#;
        let token_frame = r#"[[11,[[null,["9",null,null,null,null,null,[[0,["r_5244a3ffcac1deac"],null,[null,null,null,[null,["c_427d24f45fe44866","r_5244a3ffcac1deac"],null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,"AwAAAAexample"]]]]]]]]]"#;

        let mut wire = String::new();
        for f in [image_frame, title_frame, token_frame] {
            wire.push_str(&format!("{}
{}
", f.len(), f));
        }

        let mut parser = WebChannelParser::new();
        let mut images = Vec::new();
        let mut model = None;
        let mut title = None;
        let mut token = None;
        parser
            .feed(wire.as_bytes(), |ev| {
                if let WebChannelEvent::Content(frame) = ev {
                    if !frame.generated_images.is_empty() {
                        images = frame.generated_images;
                    }
                    if frame.model_name.is_some() {
                        model = frame.model_name;
                    }
                    if frame.chat_title.is_some() {
                        title = frame.chat_title;
                    }
                    if frame.continuation_token.is_some() {
                        token = frame.continuation_token;
                    }
                }
            })
            .unwrap();

        assert_eq!(
            images,
            vec!["https://lh3.googleusercontent.com/gg-dl/example-image-id".to_string()]
        );
        assert_eq!(model.as_deref(), Some("Nano Banana 2 Lite"));
        assert_eq!(title.as_deref(), Some("Blue Sphere Generation"));
        assert_eq!(token.as_deref(), Some("AwAAAAexample"));
    }

    #[test]
    fn parses_real_ot_aq7b_model_and_thinking_level_catalog() {
        let inner = serde_json::json!([
            1, null, null, null, null, null, null, null, null, null, null, null, null, null, null,
            [
                ["8c46e95b1a07cecc","Auto","Adapts to your needs",[],2,null,[],false,"",1,"Auto","Adapts to your needs","Adapts to your needs",null,null,false,"",6,null,"Auto"],
                ["56fdd199312815e2","4 Hydrogen","4 Hydrogen",[],2,null,[],false,"",20,"4 Hydrogen","Everyday help","4 Hydrogen",null,null,false,"",1,null,"4 Hydrogen"],
                ["e6fa609c3fa255c0","Neon","4 Neon",[],2,null,[],true,"Neon4p0",4,"Neon","Deeper analysis","4 Neon",null,null,true,"Neon4p0",3,null,"4 Neon"],
                ["95a4c0abcba24364","Carbon","4 Carbon",[],2,null,null,false,"",44,"Carbon","Code and complex work","4 Carbon",null,null,false,"",8,null,"4 Carbon"]
            ],
            null, null, null, null, null, null, null,
            ["neon_pro_policy", [
                [["", 1], [[1, "Low", "Fast and efficient"], [4, "Medium", "Balanced depth"], [2, "High", "Extra thorough"]]],
                [["", 3], [[1, "Low", "Fast and efficient"], [4, "Medium", "Balanced depth"], [2, "High", "Extra thorough"]]]
            ]]
        ]).to_string();
        let raw = format!(")]}}'\n\n100\n{}\n", serde_json::json!([["wrb.fr", "otAQ7b", inner, null, null, null, "generic"]]));
        let models = parse_ot_aq7b_models(&raw);
        assert_eq!(models.len(), 4);
        assert_eq!(models[0].hex_id, "8c46e95b1a07cecc");
        assert_eq!(models[0].name, "Auto");
        assert_eq!(models[1].hex_id, "56fdd199312815e2");
        assert_eq!(models[1].name, "4 Hydrogen");
        assert_eq!(models[1].mode, 1);
        assert_eq!(models[1].thinking_levels.len(), 3);
        assert_eq!(models[1].thinking_levels[0].label, "Low");
        assert_eq!(models[1].thinking_levels[1].id, 4);
        assert_eq!(models[1].thinking_levels[2].id, 2);
        assert_eq!(models[2].hex_id, "e6fa609c3fa255c0");
        assert_eq!(models[2].name, "4 Neon");
        assert_eq!(models[2].thinking_levels.len(), 3);
        assert_eq!(models[3].hex_id, "95a4c0abcba24364");
        assert_eq!(models[3].name, "4 Carbon");
    }


    #[tokio::test]
    async fn one_call_announces_once_although_it_reports_status_1_then_4() {
        // Verbatim structure of sample2.scrubbed.json hop 2: frame 5 (status 1) + frame 6 (status 4) + frame 7 (status 5, done).
        // Live 2026-12-12: status 1 comes before each call, status 4 after its result.
        let stream = concat!(
            "338\n[[5,[[null,[\"3\",null,null,null,null,null,[[0,[\"r_657da7bb5eeaaee4\"],null,[null,null,null,[null,[\"c_e769273041464312\",\"r_657da7bb5eeaaee4\"],null,null,null,null,[null,[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\",[null,null,\"Progravity\",\"\",null,\"Connecting to {tool_logo_placeholder} {tool_name_placeholder}\"],1]]]]]]]]]]]",
            "338\n[[6,[[null,[\"4\",null,null,null,null,null,[[0,[\"r_657da7bb5eeaaee4\"],null,[null,null,null,[null,[\"c_e769273041464312\",\"r_657da7bb5eeaaee4\"],null,null,null,null,[null,[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\",[null,null,\"Progravity\",\"\",null,\"Connecting to {tool_logo_placeholder} {tool_name_placeholder}\"],4]]]]]]]]]]]",
            "269\n[[7,[[null,[\"5\",null,null,null,null,null,[[0,[\"r_657da7bb5eeaaee4\"],null,[null,null,null,[null,[\"c_e769273041464312\",\"r_657da7bb5eeaaee4\"],null,null,null,null,[null,[\"custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398\",[null,null,\"Progravity\",\"\"],5]]]]]]]]]]]"
        );

        let mut parser = WebChannelParser::new();
        let mut events = Vec::new();
        parser.feed(stream.as_bytes(), |ev| events.push(ev)).unwrap();

        let titles = std::array::from_fn::<_, { crate::server::ENTRIES }, _>(crate::server::name);
        let sent = Instant::now();
        let sid = 9001u64;
        let cap = binding::HollowCapture::open(sid, Some(0));
        cap.begin(sent, None);

        let mut announced = Vec::new();
        for ev in &events {
            if let WebChannelEvent::Content(frame) = ev {
                if let Some(rec) = frame.to_binding_record(&titles) {
                    if let Some(entry) = rec.entry {
                        announced.push(entry);
                    }
                    cap.record(sent, Instant::now(), rec);
                }
            }
        }

        // Only status 1 announces; status 4 (result delivered) and status 5 (no marker) do not.
        assert_eq!(announced, vec![0]);
        let delivered = events.iter().find_map(|ev| match ev {
            WebChannelEvent::Content(f) if f.tool_announcement.as_ref().is_some_and(|t| t.status == 4) => Some(f),
            _ => None,
        });
        assert!(delivered.unwrap().has_turn_content(), "a status 4 frame still counts as turn activity");

        // The one call binds; a second, unannounced call fails closed.
        assert_eq!(
            binding::caller_with_hollow(0, Instant::now(), Vec::new(), vec![sid]).await.caller,
            Caller::Hollow(sid)
        );
        assert_eq!(
            binding::caller_with_hollow(0, Instant::now(), Vec::new(), vec![sid]).await.caller,
            Caller::Nobody
        );
        cap.close(true);
    }

    #[test]
    fn formats_ot_aq7b_models_into_ui_menu_and_resolves_choice() {
        let options = vec![
            ModelOption {
                hex_id: "56fdd199312815e2".into(),
                name: "4 Hydrogen".into(),
                subtitle: "Everyday help".into(),
                mode: 1,
                available: true,
                thinking_levels: vec![
                    ThinkingLevel { id: 1, label: "Low".into(), subtitle: "Faster".into() },
                    ThinkingLevel { id: 2, label: "High".into(), subtitle: "Deeper".into() },
                ],
            },
            ModelOption {
                hex_id: "c4rb0n".into(),
                name: "4 Carbon".into(),
                subtitle: "Ultra".into(),
                mode: 8,
                available: false,
                thinking_levels: vec![],
            },
            ModelOption {
                hex_id: "a1b2c3d4".into(),
                name: "4 Neon".into(),
                subtitle: "Deeper analysis".into(),
                mode: 2,
                available: true,
                thinking_levels: vec![
                    ThinkingLevel { id: 3, label: "Medium".into(), subtitle: "".into() },
                ],
            },
        ];
        // Owner order: Carbon (greyed out), then Neon (first available -> on: true), then Hydrogen.
        let menu = models_menu(&options, None);
        assert_eq!(menu["modes"][0]["label"], "4 Carbon");
        assert_eq!(menu["modes"][0]["on"], false);
        assert!(menu["modes"][0]["limited"].is_string());
        assert_eq!(menu["modes"][1]["label"], "4 Neon");
        assert_eq!(menu["modes"][1]["on"], true);
        assert_eq!(menu["modes"][2]["label"], "4 Hydrogen");
        assert_eq!(menu["modes"][2]["levels"][1]["label"], "High");

        assert_eq!(
            resolve_model_choice(&options, Some("4 Hydrogen"), Some("High")).unwrap(),
            ("56fdd199312815e2".into(), 1, 2)
        );
        assert_eq!(
            resolve_model_choice(&options, Some("4 Neon"), None).unwrap(),
            ("a1b2c3d4".into(), 2, 3)
        );
        // No silent fallbacks on unknown or unavailable models/levels.
        assert!(resolve_model_choice(&options, Some("4 Carbon"), None).is_err());
        assert!(resolve_model_choice(&options, Some("Hydrogen"), None).is_err());
        assert!(resolve_model_choice(&options, Some("4 Hydrogen"), Some("Ultra")).is_err());
    }

    #[test]
    fn parses_cyrikd_connected_custom_mcp_apps() {
        let inner = serde_json::json!([
            [
                [["notebooklm_mcp"], "Gemini Notebook", ""],
                [
                    ["custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398", "Progravity"],
                    "Progravity",
                    "",
                    null,
                    ""
                ],
                [
                    ["custom_mcp__c97c781042343a68000661e5dfab5fad066c77cafe0dc983", "Progravity 2"],
                    "Progravity 2",
                    "",
                    null,
                    ""
                ]
            ],
            []
        ])
        .to_string();
        let outer = serde_json::json!([["wrb.fr", "cYRIkd", inner, null, null, null, "generic"]]).to_string();
        let body = format!(")]}}'\n\n{}\n{outer}\n", outer.len());
        let apps = parse_cyrikd_connectors(&body);
        assert_eq!(
            apps,
            vec![
                ConnectedApp {
                    connector_id: "custom_mcp__fe1de003776333b7000661e29a889b1708e191846a070398".into(),
                    title: "Progravity".into(),
                },
                ConnectedApp {
                    connector_id: "custom_mcp__c97c781042343a68000661e5dfab5fad066c77cafe0dc983".into(),
                    title: "Progravity 2".into(),
                },
            ]
        );
    }

    #[test]
    fn an_unknown_status_shape_carries_no_frame_text_and_cannot_panic() {
        // Non-ASCII text across byte 200 panicked `String::truncate`, and the old fallback put the
        // frame itself into the reply error and hollow.log (security review 2026-12-13).
        let place = "Zürich, Österreich ".repeat(20);
        let payload = serde_json::json!({ "__sm__": { "status": [{ "where": place, "id": "frame-secret" }] } });
        let Some(WebChannelEvent::StatusError { code, message }) = classify_payload(1, &payload) else { panic!("a status error") };
        assert_eq!((code, message.as_str()), (2, "unrecognised processSession status"));
        assert!(!message.contains("frame-secret") && !message.contains("rich"));
    }

    #[test]
    fn parses_status_errors_and_rejects_malformed_frames() {
        let err_frame = r#"80
[[5,{"__sm__":{"status":[[[16,"Request is missing required authentication"]]]}}]]"#;
        let mut parser = WebChannelParser::new();
        let mut events = Vec::new();
        parser.feed(err_frame.as_bytes(), |ev| events.push(ev)).unwrap();
        assert_eq!(
            events,
            vec![WebChannelEvent::StatusError {
                code: 16,
                message: "Request is missing required authentication".into(),
            }]
        );
        assert!(WebChannelParser::new().feed(b"<html>", |_| {}).is_err());
    }

    // The redactors exist only in debug builds (capture tooling), so `cargo test --release` skips this.
    #[cfg(debug_assertions)]
    #[test]
    fn redacts_secrets_from_urls_and_post_bodies() {
        let u_enc = "https://geminiweb-pa.clients6.google.com/v1/processSession?VER=8&%24httpHeaders=Authorization%3ASAPISIDHASH%20999_deadbeef&RID=42";
        let r_enc = redact_url(u_enc);
        assert!(!r_enc.contains("SAPISIDHASH"));
        assert!(!r_enc.contains("deadbeef"));
        assert!(r_enc.contains("%24httpHeaders=<redacted>"));
        assert!(r_enc.contains("RID=42"));

        let u = "https://geminiweb-pa.clients6.google.com/v1/processSession?VER=8&gsessionid=SECRET1&SID=SECRET2&$httpHeaders=X-Goog-Api-Key%3AAIza123&RID=1234";
        let r = redact_url(u);
        assert!(!r.contains("SECRET1"));
        assert!(!r.contains("SECRET2"));
        assert!(!r.contains("AIza123"));
        assert!(r.contains("RID=1234"));
        assert!(r.contains("gsessionid=<redacted>"));

        let u_enc_more = "https://gemini.google.com/_/BardChatUi/data/batchexecute?f%2Esid=SECRET_FSID&%61t=SECRET_AT&RID=7";
        let r_enc_more = redact_url(u_enc_more);
        assert!(!r_enc_more.contains("SECRET_FSID"));
        assert!(!r_enc_more.contains("SECRET_AT"));
        assert!(r_enc_more.contains("f%2Esid=<redacted>"));
        assert!(r_enc_more.contains("%61t=<redacted>"));
        assert!(r_enc_more.contains("RID=7"));

        let b = "f.req=%5B%5D&at=AJvYcC_SECRET_TOKEN&%61t=ENC_AT_SECRET&%41uthorization=SAPISIDHASH_SECRET&count=1";
        let rb = redact_post_body(b);
        assert!(!rb.contains("AJvYcC_SECRET_TOKEN"));
        assert!(!rb.contains("ENC_AT_SECRET"));
        assert!(!rb.contains("SAPISIDHASH_SECRET"));
        assert!(rb.contains("at=<redacted>"));
        assert!(rb.contains("%61t=<redacted>"));
        assert!(rb.contains("%41uthorization=<redacted>"));
        assert!(rb.contains("count=1"));
    }
}

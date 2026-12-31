//! Rust-side `processSession` WebChannel reply-frame parser and debug-capture secret redactor.
//!
//! Security invariant: Google cookies, WIZ tokens, `SAPISIDHASH` headers,
//! and WebChannel session IDs (`gsessionid`, `SID`) never leave the hollow WebView2 page
//! (`src-tauri/src/hollow.js`). This module handles only non-secret reply frames and redaction.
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
    /// What Gemini's own Google Search gave this answer ([`web_findings`]).
    pub web: WebFindings,
    pub tool_announcement: Option<ToolAnnouncement>,
    pub consent_card: Option<ConsentCard>,
    pub model_name: Option<String>,
    pub chat_title: Option<String>,
    pub continuation_token: Option<String>,
    /// What Gemini's own Stop sends along with the ids of the reply. Kept in memory only, while Google writes it.
    pub routing: Option<String>,
    pub linked_connectors: Vec<String>,
    pub tool_calls: Vec<(String, String, i64)>,
    /// A slot this parser reads held a value of another type than Gemini has always sent there
    /// (task 30). The frame is still used for whatever did parse; a turn that ends with nothing
    /// usable and such frames gets a typed reason instead of an empty reply.
    pub unrecognised: bool,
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
        let entry = self.tool_announcement.as_ref().filter(|tool| tool.is_calling() || tool.is_delivered()).and_then(|tool| {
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
        let calling = self.tool_announcement.as_ref().is_some_and(ToolAnnouncement::is_calling);
        Some(BindingRecord {
            position: self.position,
            counter,
            conversation,
            reply,
            entry: entry.filter(|_| calling),
            delivered: entry.filter(|_| !calling),
        })
    }
}

// Measured live 2026-12-12: each call gets one status 1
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
    /// A data frame whose outline does not match any shape Gemini has been seen to send (task 30).
    /// It carries no frame text, so nothing of the frame can reach a log or the saved reply.
    Unrecognised,
}

/// The reason a turn gets when its reply frames came in shapes this parser does not recognise and
/// nothing usable was read from them (task 30). Fixed text: no frame content ever goes in it.
pub const CHANGED_SHAPE_REASON: &str =
    "Gemini's reply came in a shape Progravity does not recognise, so nothing of it could be read. Gemini may have changed its page; an update to Progravity may be needed.";

/// The reason a turn gets when the reply stream stopped partway through a frame (task 30).
pub const CUT_FRAME_REASON: &str = "Gemini's reply stopped partway through, before the reply was complete.";

/// The reason a turn gets when its reply ended without Gemini's mark that it is complete.
pub const ENDED_EARLY_REASON: &str = "Gemini's reply ended before it was complete.";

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
    /// A length line has begun and its frame has not started yet.
    announced: bool,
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
                if b.is_ascii_digit() {
                    self.announced = true;
                    continue;
                }
                if b.is_ascii_whitespace() {
                    continue;
                }
                if b != b'[' {
                    return Err(format!("unexpected WebChannel prefix byte: 0x{b:02x}"));
                }
                self.expecting_json = true;
                self.announced = false;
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

    /// True while a frame has started and not yet closed (a stream that ends here was cut).
    pub fn is_incomplete(&self) -> bool {
        self.expecting_json || self.announced
    }

    fn dispatch_frame(
        &mut self,
        bytes: &[u8],
        on_event: &mut impl FnMut(WebChannelEvent),
    ) -> Result<(), String> {
        let items: Value =
            serde_json::from_slice(bytes).map_err(|e| format!("invalid WebChannel JSON: {e}"))?;
        let Some(arr) = items.as_array().filter(|a| !a.is_empty()) else {
            UNRECOGNISED_WHY.set("batch");
            on_event(WebChannelEvent::Unrecognised);
            return Ok(());
        };
        for item in arr {
            let Some(pair) = item.as_array().filter(|pair| pair.len() >= 2) else {
                UNRECOGNISED_WHY.set("pair");
                on_event(WebChannelEvent::Unrecognised);
                continue;
            };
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

/// The parsed payload of `rpc`'s row in a `batchexecute` response, or a short code for the log:
/// Google can answer HTTP 200 with an error row (`[13]`) or without the row.
fn rpc_payload(raw_body: &str, rpc: &str) -> Result<Vec<Value>, String> {
    let mut why = "no_row".to_string();
    for line in raw_body.lines().map(str::trim).filter(|l| l.starts_with('[')) {
        let Ok(Value::Array(rows)) = serde_json::from_str::<Value>(line) else { continue };
        for row in rows.iter().filter(|r| r[0] == "wrb.fr" && r[1] == rpc) {
            match row[2].as_str().map(serde_json::from_str::<Value>) {
                Some(Ok(Value::Array(payload))) => return Ok(payload),
                Some(_) => why = "bad_payload".into(),
                None => why = row[5][0].as_i64().map_or("empty_row".into(), |code| format!("error_{code}")),
            }
        }
    }
    Err(why)
}

/// Parse the `otAQ7b` `batchexecute` response into structured model + thinking-level options. A
/// response with no model in it is an error (a short code), never an empty list.
pub fn parse_ot_aq7b_models(raw_body: &str) -> Result<Vec<ModelOption>, String> {
    let root = rpc_payload(raw_body, "otAQ7b")?;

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
    if out.is_empty() { return Err("no_models".into()); }
    Ok(out)
}

/// Parse connected custom MCP apps (`custom_mcp__<id>`) from `batchexecute?rpcids=cYRIkd`. A
/// response without the list of apps is an error (a short code), never an empty list.
pub fn parse_cyrikd_connectors(raw_body: &str) -> Result<Vec<ConnectedApp>, String> {
    let root = rpc_payload(raw_body, "cYRIkd")?;
    let connected = root.first().and_then(Value::as_array).ok_or("no_list")?;
    let mut out = Vec::new();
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
    Ok(out)
}

/// The menu order: strongest first, from Gemini's own list. `otAQ7b` lists the router first and
/// then its models from lightest to strongest (Auto, 4 Hydrogen, Neon, Carbon in the 2026-12
/// capture), so the menu is that list reversed: Carbon, Neon, Hydrogen, Auto. No model name is
/// known to the app, so a renamed, added or removed model takes its place by itself.
pub fn sort_models(options: &[ModelOption]) -> Vec<ModelOption> {
    options.iter().rev().cloned().collect()
}

/// Format `otAQ7b` model options into the exact `{ "modes": [...] }` JSON schema the UI model
/// picker expects (matching `chat.js::readModes()`), in `sort_models` order.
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
                .ok_or_else(|| format!("Gemini no longer lists the model '{wanted}'. Pick another model, then send again."))?;
            if !found.available {
                return Err(format!("The model '{}' is not available on this account. Pick another model, then send again.", found.name));
            }
            found
        }
        None => sorted
            .iter()
            .find(|m| m.available)
            .ok_or_else(|| "Gemini lists no model this account can use now. Try again later.".to_string())?,
    };
    let think = match level_label.map(str::trim).filter(|s| !s.is_empty()) {
        Some(wanted) => model
            .thinking_levels
            .iter()
            .find(|l| l.label.eq_ignore_ascii_case(wanted))
            .map(|l| l.id)
            .ok_or_else(|| format!("Gemini no longer offers the thinking level '{wanted}' for {}. Pick another level, then send again.", model.name))?,
        None => model.thinking_levels.first().map(|l| l.id).unwrap_or(0),
    };
    Ok((model.hex_id.clone(), model.mode, think))
}

/// The quickest model and level for a look (vision.rs): the lightest available model in Gemini's
/// own list that has thinking levels (4 Hydrogen in the 2026-12 capture), at its first level (Low).
/// The router (Auto) offers no levels, so it is never the one. Chosen by place, not name, so a
/// renamed model still works; fixed, because a look must finish in the 55 s a tool call gets.
pub fn look_model_choice(options: &[ModelOption]) -> Result<(String, u32, u32), String> {
    let model = options.iter()
        .find(|m| m.available && !m.thinking_levels.is_empty())
        .ok_or("No Gemini model is available for looks.")?;
    Ok((model.hex_id.clone(), model.mode, model.thinking_levels[0].id))
}

/// A usage limit Gemini reported only as a code.
const LIMIT_REACHED: &str = "nothing is left on your plan for now. Try again after the reset shown in Settings, Accounts and usage.";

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
            // Gemini's own sentence if it sent one, never a bare code (`8: RESOURCE_EXHAUSTED`).
            let said = err.split_once(": ").map_or(err, |(_, said)| said);
            return Some(if said.contains(' ') { said } else { LIMIT_REACHED }.to_string());
        }
    }
    // Only treat reply text as a Gemini usage limit when the entire reply is Gemini's short
    // boilerplate limit message (never a normal answer that discusses API rate limits).
    let trimmed = text.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 320 || trimmed.contains("```") {
        return None;
    }
    let lower = trimmed.to_lowercase().replace('\u{2019}', "'");
    if lower.starts_with("you've reached your usage limit")
        || lower.starts_with("you have reached your usage limit")
        || lower.starts_with("you've reached the usage limit")
        || lower.starts_with("limit resets")
    {
        return Some(trimmed.lines().next().unwrap_or(trimmed).trim().to_string());
    }
    None
}

thread_local! {
    static UNRECOGNISED_WHY: std::cell::Cell<&'static str> = const { std::cell::Cell::new("") };
}

/// Which check marked the last frame classified on this thread unrecognised: a fixed code, never
/// frame text, so `hollow.log` can say what changed (live 2026-12-14: every turn had some).
pub(crate) fn unrecognised_why() -> &'static str {
    UNRECOGNISED_WHY.get()
}

/// Notes `code` as the reason and returns the unrecognised event.
fn unknown(code: &'static str) -> Option<WebChannelEvent> {
    UNRECOGNISED_WHY.set(code);
    Some(WebChannelEvent::Unrecognised)
}

#[cfg(test)]
#[test]
fn an_unrecognised_frame_says_which_check_caught_it() {
    for (payload, code) in [
        (serde_json::json!({ "x": 1 }), "object"),
        (serde_json::json!(["mystery"]), "tag"),
        (serde_json::json!([[null, null]]), "body"),
        (serde_json::json!([[null, [1, null, null, null, null, null, null]]]), "candidates"),
    ] {
        assert!(matches!(classify_payload(1, &payload), Some(WebChannelEvent::Unrecognised)), "{payload}");
        assert_eq!(unrecognised_why(), code, "{payload}");
    }
    // A known slot with a value of another type names that slot (live 2026-12-14: "slot_types:9"
    // on a subagent turn, which did not say which slot).
    let mut detail = vec![Value::Null; 43];
    detail[1] = serde_json::json!(["c_abcd", "r_1234"]);
    detail[42] = serde_json::json!(5);
    let payload = serde_json::json!([[null, [1, null, null, null, null, null, [[1, ["r_1234"], null, [null, null, null, detail]]]]]]);
    assert!(matches!(classify_payload(1, &payload), Some(WebChannelEvent::Content(f)) if f.unrecognised), "{payload}");
    assert_eq!(unrecognised_why(), "slot_types_model");
}

#[cfg(test)]
#[test]
fn an_empty_image_list_and_a_tool_label_are_known_shapes() {
    let frame = |s12_7: Value, slot6: Value| {
        let cand = serde_json::json!(["rc_1", ["Hello"], null, null, null, null, null, null, null, null, null, null,
            [null, null, null, null, null, null, null, s12_7]]);
        let detail = serde_json::json!([null, ["c_abcd", "r_1234"], null, null, [cand], null, slot6]);
        classify_payload(1, &serde_json::json!([[null, [1, null, null, null, null, null, [[0, ["r_1234"], null, [null, null, null, detail]]]]]]))
    };
    let label = serde_json::json!([null, null, null, null, null, ["Listing files"]]);
    let Some(WebChannelEvent::Content(f)) = frame(serde_json::json!([]), label.clone()) else { panic!("content") };
    assert!(!f.unrecognised, "seen live on every turn: {}", unrecognised_why());
    assert_eq!(f.text.as_deref(), Some("Hello"));
    // Slot 11 may name the turn's connector; a candidate ID there, or a connector elsewhere, moved.
    let with = |slot: usize, v: Value| {
        let cand = serde_json::json!(["rc_1", ["Hello"]]);
        let mut detail = vec![Value::Null; 12];
        detail[1] = serde_json::json!(["c_abcd", "r_1234"]);
        detail[4] = serde_json::json!([cand]);
        detail[slot] = v;
        classify_payload(1, &serde_json::json!([[null, [1, null, null, null, null, null, [[0, ["r_1234"], null, [null, null, null, detail]]]]]]))
    };
    let conn = format!("{CONNECTOR_PREFIX}abc");
    for (slot, v, moved) in [
        (11, serde_json::json!([[null, [conn.clone()]]]), false),
        (11, serde_json::json!([[null, ["rc_2"]]]), true),
        (9, serde_json::json!([[null, [conn]]]), true),
    ] {
        let Some(WebChannelEvent::Content(f)) = with(slot, v.clone()) else { panic!("content") };
        assert_eq!(f.unrecognised, moved, "slot {slot}: {v}");
    }
    // Anything more in those slots is still a changed shape.
    for (s12_7, slot6, code) in [
        (serde_json::json!(["x"]), label.clone(), "image_slot"),
        (serde_json::json!([]), serde_json::json!([null, null, null, null, null, ["a"], 1]), "tool_slot"),
        (serde_json::json!([]), serde_json::json!([null, null, null, null, 1, ["a"]]), "tool_slot"),
        (serde_json::json!([]), serde_json::json!([null, null, null, null, null, [1]]), "tool_slot"),
    ] {
        let Some(WebChannelEvent::Content(f)) = frame(s12_7.clone(), slot6.clone()) else { panic!("content") };
        assert!(f.unrecognised, "{s12_7} {slot6}");
        assert_eq!(unrecognised_why(), code, "{s12_7} {slot6}");
    }
}

pub fn classify_payload(seq: u64, payload: &Value) -> Option<WebChannelEvent> {
    if let Some(obj) = payload.as_object() {
        if let Some(sm) = obj.get("__sm__").and_then(|v| v.get("status")) {
            return Some(parse_status_error(sm));
        }
        return unknown("object");
    }
    let Some(arr) = payload.as_array().filter(|a| !a.is_empty()) else {
        return unknown("empty");
    };
    if let Some(tag) = arr[0].as_str() {
        return match tag {
            "close" => Some(WebChannelEvent::End),
            "noop" | "c" => None, // the session id stays in-page
            _ => unknown("tag"),
        };
    }

    let Some(msg) = arr[0].as_array() else {
        return unknown("msg");
    };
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

    // The outline every content frame has had: [[null, [counter, …, [[done, [reply], _, [_, _, _, detail]]]]]].
    let Some(body) = msg.get(1).and_then(Value::as_array) else {
        return unknown("body");
    };
    let counter = body
        .first()
        .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));
    let Some(first) = body
        .get(6)
        .and_then(Value::as_array)
        .and_then(|cands| cands.first())
        .and_then(Value::as_array)
    else {
        return unknown("candidates");
    };
    let Some(done) = first.first().and_then(Value::as_i64).map(|d| d == 1) else {
        return unknown("done");
    };
    let outer_reply = first
        .get(1)
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str);
    let Some(detail) = first
        .get(3)
        .and_then(Value::as_array)
        .and_then(|wrap| wrap.get(3))
        .and_then(Value::as_array)
    else {
        return unknown("detail");
    };
    let mut why = if let Some(code) = unknown_slot_type(first, detail) {
        Some(code)
    } else if !detail.get(1).is_some_and(Value::is_array) {
        Some("ids_slot")
    } else {
        None
    };
    let has_candidate = detail.get(4).and_then(Value::as_array).and_then(|c| c.first()).is_some_and(Value::is_array);
    let mut conversation = None;
    let mut reply = None;
    let mut text = None;
    let mut thoughts = None;
    let mut generated_images = Vec::new();
    let mut web = WebFindings::default();
    let mut tool_announcement = None;
    let mut consent_card = None;
    let mut model_name = None;
    let mut chat_title = None;
    let mut continuation_token = None;
    let mut routing = None;
    let mut linked_connectors = Vec::new();
    let mut tool_calls = Vec::new();

    {
        let d = detail;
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
            web = web_findings(cand);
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

        // detail[20] = [routing], in the first frame that has the ids
        if let Some(to) = d.get(20).and_then(|r| r.get(0)).and_then(Value::as_str).filter(|to| (8..=512).contains(&to.len())) {
            routing = Some(to.to_string());
        }

        // detail[42] = model label (e.g. "4 Hydrogen", "3.5 Flash-Lite")
        if let Some(model) = d.get(42).and_then(Value::as_str) {
            if !model.is_empty() {
                model_name = Some(model.to_string());
            }
        }
    }

    // A slot that holds something but gave none of what it has always held changed its shape,
    // and a candidate or tool part found outside its slot means the slots moved.
    let cand = detail.get(4).and_then(Value::as_array).and_then(|c| c.first()).and_then(Value::as_array);
    let s12 = cand.and_then(|c| c.get(12));
    let held = |v: Option<&Value>| v.is_some_and(|v| !v.is_null());
    // Seen live 2026-12-14 on every turn, and harmless: an empty image list in the candidate's
    // image slot, and a tool slot holding only a list of strings at [5] (a label), with no
    // announcement at [1]. Anything else in those slots still counts as a changed shape.
    let images_held = |v: Option<&Value>| held(v) && !v.and_then(Value::as_array).is_some_and(Vec::is_empty);
    let label_only = |v: Option<&Value>| {
        v.and_then(Value::as_array).is_some_and(|slot| {
            slot.len() == 6
                && slot[..5].iter().all(Value::is_null)
                && slot[5].as_array().is_some_and(|l| l.iter().all(Value::is_string))
        })
    };
    let checks = [
        (has_candidate && text.is_none() && thoughts.is_none() && generated_images.is_empty() && consent_card.is_none(), "empty_candidate"),
        (held(detail.get(4)) && !has_candidate, "candidate_slot"),
        (held(detail.get(6)) && tool_announcement.is_none() && !label_only(detail.get(6)), "tool_slot"),
        // Status 1 and 4 have always come with the calling marker, and every announcement with a title.
        (tool_announcement.as_ref().is_some_and(|t| {
            t.title.is_empty() || (matches!(t.status, 1 | 4) && t.marker.as_deref() != Some(CALLING_MARKER))
        }), "tool_announcement"),
        (detail.get(24).and_then(|m| m.get(0)).and_then(Value::as_array).is_some_and(|c| !c.is_empty()) && tool_calls.is_empty(), "call_slot"),
        (held(s12.and_then(|s| s.get(34))) && consent_card.is_none(), "card_slot"),
        (images_held(s12.and_then(|s| s.get(7))) && generated_images.is_empty(), "image_slot"),
        // Slot 11 names the connector the turn used (seen live 2026-12-14, once per turn).
        (detail.iter().enumerate().any(|(i, v)| match i {
            4 | 6 | 24 => false,
            11 => holds_moved_part(v, false),
            _ => holds_moved_part(v, true),
        }), "moved_part"),
        (!ids_have_known_prefixes(detail.get(1)), "id_prefix"),
    ];
    if why.is_none() {
        why = checks.iter().find(|(hit, _)| *hit).map(|(_, code)| *code);
    }
    let unrecognised = why.is_some();
    if let Some(code) = why {
        UNRECOGNISED_WHY.set(code);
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
        return unrecognised.then_some(WebChannelEvent::Unrecognised);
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
        web,
        tool_announcement,
        consent_card,
        model_name,
        chat_title,
        continuation_token,
        routing,
        linked_connectors,
        tool_calls,
        unrecognised,
    })))
}

/// A candidate id (`rc_…`) or a connector id inside `v`: parts that belong in detail[4], [6] or [24].
fn holds_moved_part(v: &Value, connectors: bool) -> bool {
    match v {
        Value::String(s) => s.starts_with("rc_") || (connectors && s.starts_with(CONNECTOR_PREFIX)),
        Value::Array(a) => a.iter().any(|x| holds_moved_part(x, connectors)),
        Value::Object(o) => o.values().any(|x| holds_moved_part(x, connectors)),
        _ => false,
    }
}

/// detail[1] is `["c_<conversation>", "r_<reply>"]`; the reply may be empty early in a turn.
fn ids_have_known_prefixes(ids: Option<&Value>) -> bool {
    let Some(ids) = ids.and_then(Value::as_array) else { return true };
    let conv = ids.first().and_then(Value::as_str);
    let reply = ids.get(1).and_then(Value::as_str);
    conv.is_none_or(|c| c.starts_with("c_")) && reply.is_none_or(|r| r.is_empty() || r.starts_with("r_"))
}

/// Whether each slot `classify_payload` reads holds the type Gemini has always sent there, or
/// nothing (`null`, or the array ends before it: Gemini drops trailing empty slots). A slot of
/// another type means the frame's shape changed (task 30).
/// Which known slot holds a value of an unknown type, if any: the `why=` code names it.
fn unknown_slot_type(first: &[Value], detail: &[Value]) -> Option<&'static str> {
    fn is(v: Option<&Value>, ok: impl Fn(&Value) -> bool) -> bool {
        v.is_none_or(|v| v.is_null() || ok(v))
    }
    fn strings_or_null(v: &Value) -> bool {
        v.as_array().is_some_and(|a| a.iter().all(|x| x.is_null() || x.is_string()))
    }
    let cand = detail.get(4).and_then(Value::as_array).and_then(|c| c.first());
    let cand = cand.and_then(Value::as_array);
    let checks: [(&'static str, bool); 11] = [
        ("slot_types_reply", is(first.get(1), strings_or_null)),
        ("slot_types_ids", is(detail.get(1), strings_or_null)),
        ("slot_types_candidates", is(detail.get(4), |v| v.as_array().is_some_and(|c| c.iter().all(Value::is_array)))),
        ("slot_types_cand_id", cand.is_none_or(|c| is(c.get(1), |v| v.as_array().and_then(|a| a.first()).is_some_and(Value::is_string)))),
        ("slot_types_cand_images", cand.is_none_or(|c| is(c.get(12), Value::is_array))),
        // Without thoughts in the frame Gemini sends `[]`, or `[null, <searches>]` (live 2026-12-29, Neon High: 20 frames of
        // two replies; 229 of 376 replies of the days before had them).
        ("slot_types_cand_thoughts", cand.is_none_or(|c| is(c.get(37), |v| v.as_array().is_some_and(|a| match a.first() {
            None | Some(Value::Null) => true,
            Some(first) => first.as_array().and_then(|b| b.first()).is_some_and(Value::is_string),
        })))),
        ("slot_types_6", is(detail.get(6), Value::is_array)),
        ("slot_types_title", is(detail.get(10), |v| v.as_array().and_then(|a| a.first()).is_some_and(Value::is_string))),
        ("slot_types_24", is(detail.get(24), Value::is_array)),
        ("slot_types_token", is(detail.get(25), Value::is_string)),
        ("slot_types_model", is(detail.get(42), Value::is_string)),
    ];
    let code = checks.into_iter().find(|(_, ok)| !ok).map(|(code, _)| code)?;
    // A new shape here could hide thoughts, so the code says which one, in types only.
    Some(if code == "slot_types_cand_thoughts" { thoughts_shape(cand.and_then(|c| c.get(37))) } else { code })
}

/// The shape of a candidate's slot 37 that the thoughts check refused, as a fixed code.
fn thoughts_shape(slot: Option<&Value>) -> &'static str {
    let Some(list) = slot.and_then(Value::as_array) else { return "cand_thoughts_not_list" };
    match list.first() {
        None => "cand_thoughts_empty",
        Some(Value::Null) => "cand_thoughts_first_null",
        Some(Value::Array(first)) => match first.first() {
            None => "cand_thoughts_first_empty",
            Some(Value::Null) => "cand_thoughts_inner_null",
            Some(Value::Array(_)) => "cand_thoughts_inner_list",
            Some(_) => "cand_thoughts_inner_other",
        },
        Some(_) => "cand_thoughts_first_other",
    }
}

#[test]
fn a_refused_thoughts_slot_names_its_shape() {
    use serde_json::json;
    for (slot, code) in [(json!(5), "cand_thoughts_not_list"), (json!([]), "cand_thoughts_empty"), (json!([null, [1]]), "cand_thoughts_first_null"),
                         (json!([[]]), "cand_thoughts_first_empty"), (json!([[null]]), "cand_thoughts_inner_null"),
                         (json!([[["a"]]]), "cand_thoughts_inner_list"), (json!([[3]]), "cand_thoughts_inner_other"), (json!(["a"]), "cand_thoughts_first_other")] {
        assert_eq!(thoughts_shape(Some(&slot)), code, "{slot}");
    }
    // The shapes of a frame without thoughts are known ones.
    let detail = |slot: Value| {
        let mut cand = vec![Value::Null; 38];
        cand[1] = json!(["Hello"]);
        cand[37] = slot;
        vec![Value::Null, json!(["c_abcd", "r_1234"]), Value::Null, Value::Null, json!([cand])]
    };
    for slot in [json!([]), json!([null, [[1]]]), json!([["thinking"]])] { assert_eq!(unknown_slot_type(&[], &detail(slot.clone())), None, "{slot}"); }
    assert_eq!(unknown_slot_type(&[], &detail(json!([[3]]))), Some("cand_thoughts_inner_other"));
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
    // raw frames never are (tokens stay in the page; security review 2026-12-13).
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

/// One claim of an answer and the cited pages that back it, numbered from 1 into
/// [`WebFindings::sources`]. `text` is the claim exactly as it stands in the answer's Markdown.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Citation {
    pub text: String,
    pub sources: Vec<u8>,
}

/// What Gemini's own Google Search gave one answer.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct WebFindings {
    /// The pages the answer cites, each once, in order of first citation (at most 20).
    pub sources: Vec<crate::store::WebSource>,
    /// The answer's claims and their pages, for the marks in the text (blocks.rs `cite`).
    pub citations: Vec<Citation>,
    /// How many searches Gemini ran, and the pages they found (at most 30), cited or not.
    pub searches: u32,
    pub searched: Vec<crate::store::WebSource>,
}

impl WebFindings {
    pub fn is_empty(&self) -> bool {
        self.sources.is_empty() && self.searches == 0
    }

    /// A later reply of the same turn: its searches add up; its sources and claims replace the
    /// earlier ones only when it has some, as they belong to that reply's own text.
    pub fn merge(&mut self, later: &WebFindings) {
        self.searches += later.searches;
        for page in &later.searched {
            if self.searched.len() < MAX_SEARCHED && !self.searched.iter().any(|p| p.url == page.url) {
                self.searched.push(page.clone());
            }
        }
        if !later.sources.is_empty() {
            self.sources = later.sources.clone();
            self.citations = later.citations.clone();
        }
    }
}

const MAX_SOURCES: usize = 20;
const MAX_SEARCHED: usize = 30;

/// A web page from Gemini's data: http(s) only, without a `#:~:text=` quote fragment, lengths
/// capped. Without a site name the host stands in, without a title the site. Untrusted input.
fn web_page(url: Option<&Value>, title: Option<&Value>, site: Option<&Value>, quote: Option<&Value>) -> Option<crate::store::WebSource> {
    let url = url?.as_str()?;
    let url = url.split("#:~:").next().unwrap_or(url);
    let host = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?
        .split(['/', '?', '#']).next().filter(|h| !h.is_empty())?;
    if url.len() > 2048 { return None; }
    let text = |v: Option<&Value>, max: usize| v.and_then(Value::as_str).map(str::trim).filter(|t| !t.is_empty())
        .map(|t| t.chars().take(max).collect::<String>());
    let site = text(site, 80).unwrap_or_else(|| host.trim_start_matches("www.").to_string());
    Some(crate::store::WebSource {
        url: url.to_string(),
        title: text(title, 200).unwrap_or_else(|| site.clone()),
        site,
        quote: text(quote, 300).unwrap_or_default(),
    })
}

/// What an answer from Gemini's own Google Search carries (live 2026-12-20):
/// - `candidate[2][1]`: the claims, each `[[text, _, _, spans], [1], pages, "spp_…"]`, where `text`
///   is the claim as it stands in the answer and each page is `[url, title, favicon, quote, spans, _, site, ..]`;
/// - `candidate[37][1]`: one entry per search ("Searched the web"), its results at `[7]` as
///   `[favicon, url, title, ..]`. Gemini does not send the search words.
fn web_findings(cand: &[Value]) -> WebFindings {
    let mut web = WebFindings::default();
    // Each claim requires a text search when placing its marks, even for a repeated URL.
    for claim in cand.get(2).and_then(|c| c.get(1)).and_then(Value::as_array).into_iter().flatten().take(256) {
        let mut numbers: Vec<u8> = Vec::new();
        for page in claim.get(2).and_then(Value::as_array).into_iter().flatten() {
            let Some(found) = web_page(page.get(0), page.get(1), page.get(6), page.get(3)) else { continue };
            let at = match web.sources.iter().position(|s| s.url == found.url) {
                Some(at) => at,
                None if web.sources.len() < MAX_SOURCES => { web.sources.push(found); web.sources.len() - 1 }
                None => continue,
            };
            let n = at as u8 + 1;
            if !numbers.contains(&n) { numbers.push(n); }
        }
        let text = claim.get(0).and_then(|c| c.get(0)).and_then(Value::as_str).unwrap_or("");
        if !numbers.is_empty() && !text.trim().is_empty() && text.len() <= 4096 {
            web.citations.push(Citation { text: text.to_string(), sources: numbers });
        }
    }
    for search in cand.get(37).and_then(|c| c.get(1)).and_then(Value::as_array).into_iter().flatten() {
        let Some(results) = search.get(7).and_then(Value::as_array) else { continue };
        web.searches += 1;
        for r in results {
            if web.searched.len() == MAX_SEARCHED { break; }
            if let Some(page) = web_page(r.get(1), r.get(2), None, None) {
                if !web.searched.iter().any(|p| p.url == page.url) { web.searched.push(page); }
            }
        }
    }
    web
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

    // Real frames captured from signed-in Windows Gate B (2026-12-06); continuation token at detail[25].
    const GATE_B_STREAM: &str = concat!(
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

    const IMAGE_FRAME: &str = r#"[[9,[[null,["7",null,null,null,null,null,[[1,["r_5244a3ffcac1deac"],null,[null,null,null,[null,["c_427d24f45fe44866","r_5244a3ffcac1deac"],null,null,[["rc_b4f9b0b11e10154f",["http://googleusercontent.com/image_generation_content/0"],null,null,null,null,null,null,[2],null,null,null,[null,null,null,null,null,null,null,[[[[null,null,null,[null,1,"watermarked_img_1.png","https://lh3.googleusercontent.com/gg-dl/example-image-id",null,"$AdToken",null,null,null,["1796546432",840499441],null,"image/png",null,null,null,[1408,768,"1127976"]]],["http://googleusercontent.com/image_generation_content/0_1108"],null,[22],null,null,null,null,"im_b3697e5607a77356"]],null,[1]]]]],null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,"Nano Banana 2 Lite"]]]]]]]]]"#;

    const TITLE_FRAME: &str = r#"[[10,[[null,["8",null,null,null,null,null,[[0,["r_5244a3ffcac1deac"],null,[null,null,null,[null,["c_427d24f45fe44866","r_5244a3ffcac1deac"],null,null,null,null,null,null,null,null,["Blue Sphere Generation"]]]]]]]]]]"#;

    const TOKEN_FRAME: &str = r#"[[11,[[null,["9",null,null,null,null,null,[[0,["r_5244a3ffcac1deac"],null,[null,null,null,[null,["c_427d24f45fe44866","r_5244a3ffcac1deac"],null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,null,"AwAAAAexample"]]]]]]]]]"#;

    /// Inline fixtures matching verbatim Windows consent-turn1/turn2 frames (self-contained).
    fn consent_stream() -> String {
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
        format!("{card_frame}{cont_frame}")
    }

    #[tokio::test]
    async fn parses_real_signed_in_gate_a_and_gate_b_frames_and_binds_tool_call() {
        let stream = GATE_B_STREAM;

        let mut parser = WebChannelParser::new();
        let mut events = Vec::new();
        for chunk in stream.as_bytes().chunks(13) {
            parser.feed(chunk, |ev| events.push(ev)).unwrap();
        }
        assert!(!parser.is_incomplete());
        assert_eq!(parser.last_id, 13);
        assert!(matches!(events.first(), Some(WebChannelEvent::Ack)));
        assert!(matches!(events.last(), Some(WebChannelEvent::End)));

        let titles = std::array::from_fn::<_, { crate::server::MAX_ENTRIES }, _>(crate::server::name);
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
        let stream = consent_stream();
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
    fn reads_the_web_pages_an_answer_cites_once_each_and_only_http() {
        // The shape seen live on 2026-12-20 (questions about TypeScript, Node.js and Python releases).
        let page = |url: &str, title: &str, site: &str| serde_json::json!([url, title, "https://encrypted-tbn2.gstatic.com/favicon-tbn?q=x", "a quote", [], null, site, 0, ""]);
        let claim = |text: &str, pages: Vec<Value>| serde_json::json!([[text, null, null, [["0", "12"]]], [1], pages, "spp_1"]);
        let github = "https://github.com/microsoft/typescript/releases";
        let cand = serde_json::json!(["rc_1", ["text"], [null, [
            claim("First claim.", vec![page(github, "Releases · microsoft/TypeScript", "GitHub")]),
            claim("Second claim.", vec![page("https://dev.to/a/b#:~:text=Dozens%20of", "TypeScript 7.1 RC", "DEV Community"), page(github, "again", "GitHub")]),
            claim("Third claim.", vec![page("javascript:alert(1)", "bad", "x"), page("https://", "no host", "x"), page("https://www.example.org/x?y=1", " ", "")]),
            claim("Only bad pages.", vec![page("javascript:alert(1)", "bad", "x")]),
        ]]]);
        let got = web_findings(cand.as_array().unwrap());
        assert_eq!(got.sources.iter().map(|s| s.url.as_str()).collect::<Vec<_>>(), [github, "https://dev.to/a/b", "https://www.example.org/x?y=1"]);
        assert_eq!((got.sources[0].title.as_str(), got.sources[0].site.as_str(), got.sources[0].quote.as_str()), ("Releases · microsoft/TypeScript", "GitHub", "a quote"));
        assert_eq!((got.sources[2].title.as_str(), got.sources[2].site.as_str()), ("example.org", "example.org"), "no title or site: the host");
        assert_eq!(got.citations, vec![
            Citation { text: "First claim.".into(), sources: vec![1] },
            Citation { text: "Second claim.".into(), sources: vec![2, 1] },
            Citation { text: "Third claim.".into(), sources: vec![3] },
        ], "each claim numbers its pages into the list; a claim with no usable page has no mark");
        assert!(web_findings(serde_json::json!(["rc_1", ["text"], null]).as_array().unwrap()).is_empty());
        let repeated = vec![claim("c", vec![page(github, "t", "s")]); 300];
        assert_eq!(web_findings(serde_json::json!(["rc", ["t"], [null, repeated]]).as_array().unwrap()).citations.len(), 256);
        let many: Vec<Value> = (0..30).map(|i| claim("c", vec![page(&format!("https://e.com/{i}"), "t", "s")])).collect();
        let capped = web_findings(serde_json::json!(["rc", ["t"], [null, many]]).as_array().unwrap());
        assert_eq!((capped.sources.len(), capped.citations.len()), (20, 20), "pages past 20 get no number, so their claims no mark");
    }

    #[test]
    fn counts_gemini_searches_and_the_pages_they_found() {
        let result = |url: &str, title: &str| serde_json::json!(["https://encrypted-tbn0.gstatic.com/favicon", url, title]);
        let entry = |results: Vec<Value>| serde_json::json!([[], "Searched the web", "Google Search", "logo", [], null, null, results]);
        let mut cand: Vec<Value> = vec![Value::Null; 38];
        cand[37] = serde_json::json!([["thoughts"], [
            entry(vec![result("https://docs.python.org/3/whatsnew/3.15.html", "What's New In Python 3.15"), result("https://python.org/downloads/", "Download Python")]),
            entry(vec![result("https://python.org/downloads/", "Download Python again"), result("ftp://x", "bad")]),
            serde_json::json!([[], "Something else"]),
        ]]);
        let got = web_findings(&cand);
        assert_eq!(got.searches, 2, "an entry without results is not a search");
        assert_eq!(got.searched.iter().map(|p| (p.site.as_str(), p.title.as_str())).collect::<Vec<_>>(),
            [("docs.python.org", "What's New In Python 3.15"), ("python.org", "Download Python")]);
        let mut turn = WebFindings::default();
        turn.merge(&got);
        turn.merge(&WebFindings { searches: 1, searched: vec![got.searched[0].clone()], ..Default::default() });
        assert_eq!((turn.searches, turn.searched.len()), (3, 2), "searches add up, pages once each");
    }

    #[test]
    fn parses_generated_image_url_from_live_image_reply_frame() {
        // Structure verified against a captured image reply (2026-12-06):
        // detail[4][0][12][7][0][i][0][3][3] holds the https://lh3.googleusercontent.com/gg-dl/... URL.

        let mut wire = String::new();
        for f in [IMAGE_FRAME, TITLE_FRAME, TOKEN_FRAME] {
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
        let models = parse_ot_aq7b_models(&raw).unwrap();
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
        // The real list makes the menu's order (Carbon, Neon, Hydrogen, Auto) with no name known,
        // and looks take Hydrogen: Auto has no thinking levels.
        let menu = models_menu(&models, None);
        let labels: Vec<&str> = menu["modes"].as_array().unwrap().iter().map(|m| m["label"].as_str().unwrap()).collect();
        assert_eq!(labels, ["4 Carbon", "4 Neon", "4 Hydrogen", "Auto"]);
        assert!(models[0].thinking_levels.is_empty());
        assert_eq!(look_model_choice(&models).unwrap().0, "56fdd199312815e2");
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

        let titles = std::array::from_fn::<_, { crate::server::MAX_ENTRIES }, _>(crate::server::name);
        let sent = Instant::now();
        let sid = 9001u64;
        let cap = binding::HollowCapture::open(sid, Some(0));
        cap.begin(sent, None);

        let mut announced = Vec::new();
        for ev in &events {
            if let WebChannelEvent::Content(frame) = ev {
                if let Some(rec) = frame.to_binding_record(&titles) {
                    let entry = rec.entry;
                    cap.record(sent, Instant::now(), rec);
                    if let Some(entry) = entry {
                        announced.push(entry);
                        // The call comes between its announcement and its result, and binds.
                        assert_eq!(binding::caller_with_hollow(0, Instant::now(), Vec::new(), vec![sid]).await.caller, Caller::Hollow(sid));
                    }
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

        // A second, unannounced call fails closed.
        assert_eq!(
            binding::caller_with_hollow(0, Instant::now(), Vec::new(), vec![sid]).await.caller,
            Caller::Nobody
        );
        cap.close(true);
    }

    #[test]
    fn the_menu_and_the_look_model_follow_geminis_own_list_whatever_the_names() {
        let model = |hex: &str, name: &str, available: bool| ModelOption {
            hex_id: hex.into(), name: name.into(), subtitle: String::new(), mode: 1, available,
            thinking_levels: vec![
                ThinkingLevel { id: 7, label: "Low".into(), subtitle: String::new() },
                ThinkingLevel { id: 9, label: "High".into(), subtitle: String::new() },
            ],
        };
        // The router offers no thinking levels (mode 6 has no policy entry in the real capture).
        let router = |hex: &str, name: &str| ModelOption { thinking_levels: vec![], ..model(hex, name, true) };
        let names = |list: &[ModelOption]| sort_models(list).into_iter().map(|m| m.name).collect::<Vec<_>>();
        // Gemini's own order, as captured in 2026-12: router, then lightest to strongest.
        let live = [router("a", "Auto"), model("h", "4 Hydrogen", true), model("n", "Neon", true), model("c", "Carbon", false)];
        assert_eq!(names(&live), ["Carbon", "Neon", "4 Hydrogen", "Auto"]);
        assert_eq!(look_model_choice(&live).unwrap(), ("h".into(), 1, 7));
        // Helium in Hydrogen's place (2026-12-19): the same place in the menu and for looks, by itself.
        let helium = [router("a", "Auto"), model("he", "Helium", true), model("n", "Neon", true), model("c", "Carbon", false)];
        assert_eq!(names(&helium), ["Carbon", "Neon", "Helium", "Auto"]);
        assert_eq!(look_model_choice(&helium).unwrap().0, "he");
        let live = [model("other", "Renamed", true), model("preferred", "Auto", true)];
        assert_eq!(resolve_model_choice(&live, None, None).unwrap().0, "preferred");
        // Names the app has never seen keep Gemini's order too.
        let renamed = [router("r", "Smart"), model("x", "5 Xenon", true), model("k", "5 Krypton", true)];
        assert_eq!(names(&renamed), ["5 Krypton", "5 Xenon", "Smart"]);
        assert_eq!(look_model_choice(&renamed).unwrap().0, "x");
        // An unavailable lightest model hands looks to the next one; none at all is an error.
        let limited = [router("a", "Auto"), model("h", "4 Hydrogen", false), model("n", "Neon", true)];
        assert_eq!(look_model_choice(&limited).unwrap().0, "n");
        assert!(look_model_choice(&[router("a", "Auto"), model("n", "Neon", false)]).is_err());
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
                hex_id: "a1b2c3d4".into(),
                name: "4 Neon".into(),
                subtitle: "Deeper analysis".into(),
                mode: 2,
                available: true,
                thinking_levels: vec![
                    ThinkingLevel { id: 3, label: "Medium".into(), subtitle: "".into() },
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
        ];
        // Gemini lists Hydrogen, Neon, Carbon; the menu is strongest first: Carbon (greyed out), Neon
        // (first available -> on: true), then Hydrogen.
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
        let apps = parse_cyrikd_connectors(&body).unwrap();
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
    fn a_usage_limit_is_seen_with_either_apostrophe_and_only_as_the_whole_reply() {
        for text in ["You've reached your usage limit. Limit resets at 5 PM.", "You\u{2019}ve reached your usage limit. Limit resets at 5 PM.", "You\u{2019}ve reached the usage limit"] {
            assert_eq!(detect_usage_limit(None, text).as_deref(), Some(text));
        }
        assert_eq!(detect_usage_limit(None, "A client that says you\u{2019}ve reached your usage limit should wait."), None);
        assert_eq!(detect_usage_limit(Some("8: RESOURCE_EXHAUSTED"), "").as_deref(), Some(LIMIT_REACHED));
        assert_eq!(detect_usage_limit(Some("8: Limit resets at 5 PM"), "").as_deref(), Some("Limit resets at 5 PM"));
        assert_eq!(detect_usage_limit(Some("13: INTERNAL"), ""), None);
    }

    #[test]
    fn an_unreadable_list_is_an_error_and_never_an_empty_list() {
        for (row, code) in [
            (serde_json::json!(["wrb.fr", "RPC", null, null, null, [13, null, []], "generic"]), "error_13"),
            (serde_json::json!(["wrb.fr", "RPC", null, null, null, null, "generic"]), "empty_row"),
            (serde_json::json!(["wrb.fr", "RPC", "not JSON"]), "bad_payload"),
            (serde_json::json!(["wrb.fr", "other", "[]"]), "no_row"),
        ] {
            let body = |rpc: &str| format!(")]}}'\n\n9\n{}\n", serde_json::json!([row]).to_string().replace("RPC", rpc));
            assert_eq!(parse_ot_aq7b_models(&body("otAQ7b")).unwrap_err(), code);
            assert_eq!(parse_cyrikd_connectors(&body("cYRIkd")).unwrap_err(), code);
        }
        assert_eq!(parse_ot_aq7b_models("<html>").unwrap_err(), "no_row");
        // The row is there, but not in a shape that holds a list.
        assert_eq!(parse_ot_aq7b_models(r#"[["wrb.fr","otAQ7b","[1,null]"]]"#).unwrap_err(), "no_models");
        assert_eq!(parse_cyrikd_connectors(r#"[["wrb.fr","cYRIkd","[null,[]]"]]"#).unwrap_err(), "no_list");
        // A list without a custom app was read.
        assert_eq!(parse_cyrikd_connectors(r#"[["wrb.fr","cYRIkd","[[[[\"notebooklm_mcp\"],\"Gemini Notebook\",\"\"]],[]]"]]"#).unwrap(), []);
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

    // Task 30: Gemini's frames in changed shapes. Every fixture above and a set of simulator
    // frames are mutated in a loop: a field removed, a field of another type, an array shortened,
    // extra fields, reordered entries, and the frame cut short. None may panic; each mutation
    // either parses exactly as the original did, or is marked (an `Unrecognised` event, a content
    // frame marked `unrecognised`, a status error, or a parser error), so a turn built only of
    // such frames ends with a typed reason instead of an empty reply (hollow.rs).

    /// Every frame fixture: the real captured ones above and frames the simulator builds.
    fn shape_fixtures() -> Vec<Value> {
        let mut wire = String::from(GATE_B_STREAM);
        wire.push_str(&consent_stream());
        for f in [IMAGE_FRAME, TITLE_FRAME, TOKEN_FRAME] {
            wire.push_str(f);
        }
        use crate::gemini::sim::{Card, Downlink, Ev, Frame};
        let mut d = Downlink::new();
        let card = Card {
            entry_title: "Progravity".into(),
            tool: "write file".into(),
            details: "* Path: a.txt\n".into(),
            options: vec!["Always allow".into(), "Allow once".into(), "Don't allow".into()],
        };
        let sim = [
            d.chunk(&[Frame::of("5c0ffee0", "5e1f0001")]),
            d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").thoughts("Thinking it over")]),
            d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("Hello there.").model("3.5 Flash")]),
            d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("Calling.").tool(0, "Progravity", 1)]),
            d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("Allow?").card(card)]),
            d.chunk(&[Frame::of("5c0ffee0", "5e1f0001").text("Done.").title("Greeting").token("t1").done()]),
            d.status_error(8, "RESOURCE_EXHAUSTED"),
        ];
        for ev in sim {
            let Ev::Chunk(c) = ev else { unreachable!() };
            wire.push_str(&c);
        }
        let frames: Vec<Value> = serde_json::Deserializer::from_str(&wire)
            .into_iter::<Value>()
            .map(|v| v.expect("fixture JSON"))
            .filter(Value::is_array)
            .collect();
        assert!(frames.len() >= 20, "{} fixture frames", frames.len());
        frames
    }

    fn wire_of(frame: &Value) -> String {
        let json = frame.to_string();
        format!("{}\n{json}", json.len())
    }

    /// Feed `wire` in `step`-byte chunks; the events, the parser's error, and whether a frame is open.
    fn feed_all(wire: &str, step: usize) -> (Vec<WebChannelEvent>, Option<String>, bool) {
        let mut parser = WebChannelParser::new();
        let mut events = Vec::new();
        for chunk in wire.as_bytes().chunks(step) {
            if let Err(e) = parser.feed(chunk, |ev| events.push(ev)) {
                return (events, Some(e), parser.is_incomplete());
            }
        }
        (events, None, parser.is_incomplete())
    }

    fn marked(events: &[WebChannelEvent], err: &Option<String>) -> bool {
        err.is_some()
            || events.iter().any(|e| match e {
                WebChannelEvent::Unrecognised | WebChannelEvent::StatusError { .. } => true,
                WebChannelEvent::Content(f) => f.unrecognised,
                _ => false,
            })
    }

    /// The events with each frame's position cleared: a changed sequence number moves no content.
    fn normalized(events: &[WebChannelEvent]) -> Vec<WebChannelEvent> {
        events
            .iter()
            .cloned()
            .map(|e| match e {
                WebChannelEvent::Content(mut f) => {
                    f.position = (0, 0);
                    WebChannelEvent::Content(f)
                }
                other => other,
            })
            .collect()
    }

    /// What a turn shows from these events: text, thoughts, images, consent card and tool calls.
    /// (Ids, title, model and token are metadata: a frame that loses one still has its reply.)
    type Shown = (Option<String>, Option<String>, Vec<String>, Option<ConsentCard>, Vec<(String, String, i64)>);
    fn shown(events: &[WebChannelEvent]) -> Vec<Shown> {
        events
            .iter()
            .filter_map(|e| match e {
                WebChannelEvent::Content(f) => Some((
                    f.text.clone(),
                    f.thoughts.clone(),
                    f.generated_images.clone(),
                    f.consent_card.clone(),
                    f.tool_calls.clone(),
                )),
                _ => None,
            })
            .collect()
    }

    fn shows_something(events: &[WebChannelEvent]) -> bool {
        events.iter().any(|e| matches!(e, WebChannelEvent::Content(f) if f.has_turn_content()))
    }

    /// Paths (array indexes and object keys) to every array and object inside `v`.
    fn containers(v: &Value, path: &mut Vec<Value>, out: &mut Vec<Vec<Value>>) {
        match v {
            Value::Array(a) => {
                out.push(path.clone());
                for (i, x) in a.iter().enumerate() {
                    path.push(Value::from(i));
                    containers(x, path, out);
                    path.pop();
                }
            }
            Value::Object(o) => {
                out.push(path.clone());
                for (k, x) in o {
                    path.push(Value::from(k.as_str()));
                    containers(x, path, out);
                    path.pop();
                }
            }
            _ => {}
        }
    }

    fn at<'a>(v: &'a mut Value, path: &[Value]) -> &'a mut Value {
        path.iter().fold(v, |v, step| match step {
            Value::Number(n) => &mut v[n.as_u64().unwrap() as usize],
            Value::String(k) => &mut v[k.as_str()],
            _ => unreachable!(),
        })
    }

    /// The same value as another JSON type (a string for an array, a number for a string, ...).
    fn retyped(v: &Value) -> Value {
        match v {
            Value::String(_) => serde_json::json!(7),
            Value::Number(_) => serde_json::json!("7"),
            Value::Bool(_) => serde_json::json!("x"),
            Value::Array(_) => serde_json::json!("x"),
            Value::Object(_) => serde_json::json!([]),
            Value::Null => serde_json::json!({}),
        }
    }

    /// Every mutation of `frame`, each with the class it belongs to.
    fn mutations(frame: &Value) -> Vec<(&'static str, Value)> {
        let mut paths = Vec::new();
        containers(frame, &mut Vec::new(), &mut paths);
        let mut out = Vec::new();
        for path in paths {
            let mut push = |class, change: &dyn Fn(&mut Value)| {
                let mut m = frame.clone();
                change(at(&mut m, &path));
                if &m != frame {
                    out.push((class, m));
                }
            };
            match at(&mut frame.clone(), &path).clone() {
                Value::Array(a) => {
                    for i in 0..a.len() {
                        push("field removed", &|v| {
                            v.as_array_mut().unwrap().remove(i);
                        });
                        if !a[i].is_null() {
                            push("field of another type", &|v| v[i] = retyped(&v[i]));
                        }
                    }
                    for keep in [0, a.len() / 2] {
                        push("array shortened", &|v| v.as_array_mut().unwrap().truncate(keep));
                    }
                    push("extra fields", &|v| v.as_array_mut().unwrap().push(serde_json::json!("extra")));
                    push("extra fields", &|v| v.as_array_mut().unwrap().push(serde_json::json!([1, { "x": null }])));
                    push("reordered entries", &|v| v.as_array_mut().unwrap().reverse());
                    if a.len() >= 2 {
                        push("reordered entries", &|v| v.as_array_mut().unwrap().swap(0, 1));
                    }
                }
                Value::Object(o) => {
                    for k in o.keys() {
                        push("field removed", &|v| {
                            v.as_object_mut().unwrap().remove(k);
                        });
                        push("field of another type", &|v| v[k.as_str()] = retyped(&v[k.as_str()]));
                    }
                    push("extra fields", &|v| {
                        v.as_object_mut().unwrap().insert("extra".into(), serde_json::json!(1));
                    });
                }
                _ => unreachable!(),
            }
        }
        out
    }

    #[test]
    fn the_known_good_fixtures_parse_unmarked() {
        for frame in shape_fixtures() {
            let (events, err, open) = feed_all(&wire_of(&frame), usize::MAX);
            assert!(err.is_none() && !open, "a fixture frame failed to parse");
            assert!(
                !events.iter().any(|e| matches!(e, WebChannelEvent::Unrecognised)
                    || matches!(e, WebChannelEvent::Content(f) if f.unrecognised)),
                "a fixture frame was marked as a changed shape: {frame}"
            );
        }
    }

    #[test]
    fn every_changed_shape_parses_as_before_or_is_marked_and_none_panics() {
        let mut counts = std::collections::BTreeMap::<&str, (usize, usize, usize, usize, usize)>::new();
        let mut silent = Vec::new();
        for frame in shape_fixtures() {
            let (original, err, _) = feed_all(&wire_of(&frame), usize::MAX);
            assert!(err.is_none());
            let original = normalized(&original);
            for (class, mutated) in mutations(&frame) {
                let wire = wire_of(&mutated);
                let (events, err, open) = feed_all(&wire, usize::MAX);
                // Split chunks give the same result as one whole chunk.
                let (split, split_err, _) = feed_all(&wire, 7);
                assert_eq!((normalized(&split), split_err.is_some()), (normalized(&events), err.is_some()));
                assert!(!open, "a whole mutated frame left the parser open");
                let entry = counts.entry(class).or_default();
                entry.0 += 1;
                if marked(&events, &err) {
                    entry.1 += 1;
                } else if shows_something(&original) && !shows_something(&events) {
                    // A frame that lost its whole part (no candidate or connector id is left in it)
                    // reads like a metadata frame; only a part that is still there can be judged.
                    let wire = mutated.to_string();
                    if wire.contains("\"rc_") || wire.contains("\"custom_mcp__") {
                        silent.push(format!("{class}: {mutated}"));
                    } else {
                        entry.4 += 1;
                    }
                } else if shown(&events) != shown(&original) {
                    entry.2 += 1;
                } else if normalized(&events) != original {
                    entry.3 += 1;
                }
            }
        }
        for (class, (all, marked, partly, metadata, whole)) in &counts {
            println!(
                "{class}: {all} mutations, {marked} marked, {partly} still show part of the reply, \
                 {metadata} lost only metadata, {whole} lost a whole part, the rest parse as before"
            );
        }
        assert_eq!(counts.len(), 5, "every class was generated");
        assert!(silent.is_empty(), "{} silent changes, first: {:#?}", silent.len(), silent.iter().map(|s| s.chars().take(400).collect::<String>()).step_by(silent.len() / 40 + 1).collect::<Vec<_>>());
    }

    #[test]
    fn a_frame_cut_short_is_never_read_and_leaves_the_parser_open() {
        let fixtures = shape_fixtures();
        for (i, frame) in fixtures.iter().enumerate() {
            let wire = wire_of(frame);
            for cut in 1..wire.len() {
                let Some(prefix) = wire.get(..cut) else { continue };
                let (events, err, open) = feed_all(prefix, usize::MAX);
                assert!(events.is_empty(), "a cut frame gave an event");
                assert!(err.is_some() || open, "a cut frame left no sign it was cut");
                // The stream goes on with the next frame after the cut: still never silent (a cut
                // inside the length line only joins two length lines, which are never read).
                if !prefix.contains('[') {
                    continue;
                }
                let next = wire_of(&fixtures[(i + 1) % fixtures.len()]);
                let (events, err, open) = feed_all(&format!("{prefix}{next}"), 5);
                assert!(err.is_some() || open || marked(&events, &None) || events.is_empty(), "a cut frame was read as whole");
            }
        }
    }
}

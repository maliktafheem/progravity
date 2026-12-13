//! Build a fresh Gemini conversation's preamble from the local transcript and tool facts.
use crate::{store::Chat, tokens};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};

const LIMIT: u64 = 40_000;
pub(super) const NOTES_BYTES: usize = 8_000;
pub(super) const FORK_PREAMBLE_BYTES: usize = 120_000;

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Auto,
    Compact,
    Account,
    Fork,
    Rewind,
}

#[derive(Clone, Serialize)]
pub struct Preview {
    pub tokens: u64,
    pub preamble: String,
    pub preamble_tokens: u64,
    pub has_snapshot: bool,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Handoff {
    pub tokens: u64,
    pub previous: Option<String>,
    pub preamble_tokens: u64,
    pub reason: Reason,
    pub preamble: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Snapshot {
    pub url: String,
    pub text: String,
}

fn reason(manual: bool, threshold: Option<u32>, total: u64) -> Option<Reason> {
    if manual {
        Some(Reason::Compact)
    } else {
        threshold
            .filter(|&n| total >= u64::from(n))
            .map(|_| Reason::Auto)
    }
}

/// Force a context handoff when continuing a legacy page-engine chat (`url.is_some()` and
/// `hollow_token.is_none()`) on the hollow engine so prior conversation context is preserved.
pub(crate) fn prepare_legacy_hollow(chat: &Chat, project: &std::path::Path) -> Option<Handoff> {
    if chat.parent.is_some() || chat.url.is_none() || chat.hollow_token.is_some() || chat.messages.is_empty() {
        return None;
    }
    let total = tokens::conversation(chat.context_share().0);
    let root = crate::store::data_dir().ok();
    let scrub = crate::shell::history_scrubber(project);
    let snapshot = chat.compact_snapshot.as_ref().filter(|s| Some(&s.url) == chat.url.as_ref())
        .map(|s| scrub(&s.text));
    let (preamble, preamble_tokens) = preamble(chat, root.as_deref(), snapshot.as_deref(), Reason::Auto, scrub);
    Some(Handoff {
        tokens: total,
        previous: chat.url.clone(),
        preamble_tokens,
        reason: Reason::Auto,
        preamble,
        snapshot,
    })
}

pub(crate) fn preview(chat: &Chat, project: &std::path::Path, notes: Option<&str>) -> Preview {
    let mut temp = chat.clone();
    if let Some(n) = notes {
        temp.compact_notes = Some(n.to_owned());
    }
    let total = tokens::conversation(temp.context_share().0);
    let root = crate::store::data_dir().ok();
    let scrub = crate::shell::history_scrubber(project);
    let snapshot = temp
        .compact_snapshot
        .as_ref()
        .filter(|s| Some(&s.url) == temp.url.as_ref())
        .map(|s| scrub(&s.text));
    let has_snapshot = snapshot.as_deref().is_some_and(|s| !s.trim().is_empty());
    let (preamble, preamble_tokens) = preamble(&temp, root.as_deref(), snapshot.as_deref(), Reason::Fork, scrub);
    Preview { tokens: total, preamble, preamble_tokens, has_snapshot }
}

pub(super) fn prepare_resend(chat: &Chat, reply: &str) -> Result<Option<Handoff>, String> {
    let (message, receipt) = super::receipt::retry_source(chat, reply)?;
    if receipt.uncertain_path().is_some() {
        return Ok(None);
    }
    Ok(message.handoff.clone().or_else(|| {
        // Starting a fresh attempt moves the divider, even if that retry never reaches Gemini.
        chat.messages.windows(2).rev().find_map(|pair| {
            let retry = pair[1].receipt.as_ref()?;
            if retry.resend_of.as_deref() == Some(reply) {
                pair[0].handoff.clone()
            } else {
                None
            }
        })
    }))
}

pub(crate) fn at_rewind_point(
    chat: &Chat, project: &std::path::Path, reason: Reason,
) -> String {
    let scrub = crate::shell::history_scrubber(project);
    preamble(chat, None, None, reason, scrub).0
}

pub(crate) fn prepare(chat: &Chat, threshold: Option<u32>, user_message: bool, account: &str, project: &std::path::Path) -> Option<Handoff> {
    if chat.parent.is_some() {
        return None;
    }
    if user_message && chat.url.is_none() {
        if let Some(ref custom) = chat.fork_preamble {
            let trimmed = custom.trim();
            if !trimmed.is_empty() {
                return Some(Handoff {
                    tokens: chat.fork_tokens,
                    previous: chat.fork_from_url.clone(),
                    preamble_tokens: tokens::text(trimmed),
                    reason: chat.fork_reason.unwrap_or(Reason::Fork),
                    preamble: trimmed.to_owned(),
                    snapshot: None,
                });
            }
        }
    }
    let account_changed = chat.account_id != account && (chat.url.is_some() || chat.has_conversation());
    // Gemini saw an earlier message here, but the chat's address was never saved: the app quit
    // during the chat's first reply (the address is saved when a reply ends). A new Gemini chat
    // would know nothing of it, so it gets the history (handoff task 11).
    let seen_without_address = !account_changed && chat.url.is_none() && user_message
        && chat.messages.iter().any(|m| m.receipt.as_ref().is_some_and(|r| matches!(r.delivery,
            super::receipt::Delivery::Delivered | super::receipt::Delivery::MarkedDelivered | super::receipt::Delivery::Resent)));
    if !account_changed && chat.url.is_none() {
        // The previous attempt never established an address to continue.
        if let Some(saved) = chat.messages.iter().rev().find_map(|m| m.handoff.as_ref()) {
            return Some(saved.clone());
        }
    }
    if !user_message && !account_changed {
        return None;
    }
    if !account_changed && !seen_without_address && chat.compact_notes.is_none() && threshold.is_none() {
        return None;
    }
    let total = tokens::conversation(chat.context_share().0);
    let reason = if account_changed { Reason::Account }
        else if seen_without_address { reason(chat.compact_notes.is_some(), threshold, total).unwrap_or(Reason::Auto) }
        else { reason(chat.compact_notes.is_some(), threshold, total)? };
    let root = crate::store::data_dir().ok();
    let scrub = crate::shell::history_scrubber(project);
    let snapshot = chat.compact_snapshot.as_ref().filter(|s| Some(&s.url) == chat.url.as_ref())
        .map(|s| scrub(&s.text));
    let (preamble, preamble_tokens) = preamble(chat, root.as_deref(), snapshot.as_deref(), reason, scrub);
    Some(Handoff {
        tokens: total,
        previous: chat.url.clone(),
        preamble_tokens,
        reason,
        preamble,
        snapshot,
    })
}

fn tail(text: &str, chars: usize) -> &str {
    let start = text
        .char_indices()
        .rev()
        .nth(chars.saturating_sub(1))
        .map_or(0, |(i, _)| i);
    let tail = &text[start..];
    // A cut inside a line starts at the next whole line, if the tail has one.
    if start == 0 || text[..start].ends_with('\n') { return tail; }
    tail.split_once('\n').map_or(tail, |(_, rest)| rest)
}

/// Keep only the tool result fields the handoff needs once the result itself is gone.
pub(super) fn record(event: &mut Value, result: &Value) {
    match event["name"].as_str() {
        Some("read_many_files") if event["ok"] == true => {
            let paths: Vec<_> = result["files"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|f| f["content"].is_string())
                .filter_map(|f| f["path"].as_str())
                .collect();
            if !paths.is_empty() {
                event["read_paths"] = json!(paths);
            }
        }
        Some("exec_command" | "run_action" | "write_stdin") => {
            if let Some(id) = result["session_id"].as_u64() {
                event["command_session"] = json!(id);
            }
            // The trace keeps the start of long output. Save its tail separately in case this session fails.
            if let Some(output) = result["output"]
                .as_str()
                .filter(|s| s.chars().count() > 8000)
            {
                event["command_tail"] = json!(tail(output, 1200));
            }
            if result["stopped"] == true {
                event["command_stopped"] = Value::Bool(true);
                if let Some(message) = result["message"].as_str() {
                    event["command_stop_message"] = json!(message);
                }
            }
        }
        _ => {}
    }
}

#[derive(Default)]
struct Changes {
    path: String,
    added: u64,
    removed: u64,
    unread: bool,
    order: usize,
}

#[derive(Default)]
struct Command {
    cmd: String,
    status: String,
    failed: bool,
    tail: String,
    output_id: Option<String>,
    order: usize,
}

fn path_key(path: &str) -> String {
    let path = path.replace('\\', "/");
    let path = path.strip_prefix("./").unwrap_or(&path);
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.into()
    }
}

fn counts(summary: &str) -> Option<(u64, u64)> {
    let (plus, minus) = summary.strip_prefix('+')?.split_once(" −")?;
    Some((plus.parse().ok()?, minus.parse().ok()?))
}

fn command_status(command: &mut Command, event: &Value, order: usize) {
    let status = event["summary"].as_str().unwrap_or("status unknown");
    let output = event["command_tail"].as_str()
        .or_else(|| event["detail"].as_str())
        .unwrap_or("");
    if !output.is_empty() {
        command.tail = tail(output, 1200).into();
    }
    command.status = status.into();
    command.order = order;
    if let Some(id) = event["recall_output"].as_str() { command.output_id = Some(id.into()); }
    if event["command_stopped"] == true {
        let stopped = event["command_stop_message"].as_str().unwrap_or("stopped");
        command.status = if status.starts_with("exit ") {
            format!("{status}, {stopped}")
        } else {
            stopped.into()
        };
    }
    command.failed = event["ok"] == false
        || event["command_stopped"] == true
        || status.strip_prefix("exit ").is_some_and(|s| s != "0");
}

fn preamble(chat: &Chat, root: Option<&std::path::Path>, snapshot: Option<&str>, reason: Reason,
            scrub: impl Fn(&str) -> String) -> (String, u64) {
    let mut user = Vec::new();
    let mut index: Vec<(String, Vec<String>, Vec<String>)> = vec![];
    let mut read_order = Vec::new();
    let mut reads = HashSet::new();
    let mut changes = BTreeMap::<String, Changes>::new();
    let mut commands: Vec<Command> = Vec::new();
    let mut sessions = HashMap::<u64, usize>::new();
    let mut replies = Vec::new();
    let mut order = 0;
    let mut goal = chat.goal.clone();
    let mut plan = None;
    let archived = (0..chat.recall_archived).filter_map(|i| {
        root.and_then(|root| super::recall::archived(root, chat, i)).map(std::borrow::Cow::Owned)
    });
    for message in archived.chain(chat.messages.iter().map(std::borrow::Cow::Borrowed)) {
        order += 1;
        if message.role == "user" {
            index.push((short(message.text.lines().next().unwrap_or(""), 220).into(), vec![], vec![]));
            if goal.is_none() { goal = Some(message.text.clone()); }
            else if !message.text.is_empty() { user.push(format!("User message:\n{}", message.text)); }
            if let Some(bangs) = &message.bang_context { user.push(short(bangs, 2_048).to_owned()); }
        }
        for event in &message.tools {
            order += 1;
            for steer in event["steered"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s["text"].as_str())
            {
                user.push(format!("User steering:\n{steer}"));
            }
            let args = &event["args"];
            let path = args["path"].as_str().unwrap_or("");
            let summary = event["summary"].as_str().unwrap_or("");
            let ok = event["ok"] == true;
            if let Some((_, names, paths)) = index.last_mut() {
                if let Some(name) = event["name"].as_str().filter(|name| !names.iter().any(|n| n == name)) {
                    names.push(name.to_string());
                }
                for path in std::iter::once(path).chain(event["read_paths"].as_array().into_iter().flatten().filter_map(Value::as_str)) {
                    if !path.is_empty() && !paths.iter().any(|p| p == path) { paths.push(path.into()); }
                }
            }
            match event["name"].as_str() {
                Some("update_plan") if ok => plan = event["args"]["plan"].as_array().cloned(),
                Some("read_file") if ok => {
                    if !path.is_empty() {
                        reads.insert(path_key(path));
                        read_order.push(path.to_owned());
                    }
                }
                Some("read_many_files") if ok => {
                    for path in event["read_paths"].as_array().into_iter().flatten().filter_map(Value::as_str) {
                        reads.insert(path_key(path));
                        read_order.push(path.into());
                    }
                }
                Some("edit_file" | "write_file") if ok && !path.is_empty() => {
                    if let Some((added, removed)) = counts(summary) {
                        let key = path_key(path);
                        let unread = !reads.contains(&key);
                        let file = changes.entry(key).or_default();
                        file.path = path.into();
                        file.added += added;
                        file.removed += removed;
                        file.unread |= unread;
                        file.order = order;
                    }
                }
                Some("exec_command" | "run_action") => {
                    let cmd = if event["name"] == "run_action" {
                        format!("Project action {}", args["name"].as_str().unwrap_or(""))
                    } else {
                        args["cmd"].as_str().unwrap_or("").into()
                    };
                    let mut command = Command {
                        cmd,
                        ..Default::default()
                    };
                    command_status(&mut command, event, order);
                    if let Some(id) = event["command_session"].as_u64() {
                        sessions.insert(id, commands.len());
                    }
                    commands.push(command);
                }
                Some("write_stdin") => {
                    if let Some(id) = args["session_id"].as_u64() {
                        if let Some(&i) = sessions.get(&id) {
                            if ok {
                                command_status(&mut commands[i], event, order);
                            }
                        } else {
                            let mut command = Command {
                                cmd: format!("Shell session {id}"),
                                ..Default::default()
                            };
                            command_status(&mut command, event, order);
                            sessions.insert(id, commands.len());
                            commands.push(command);
                        }
                    }
                }
                _ => {}
            }
        }
        if message.role == "gemini" {
            let reply = if message.text.is_empty() {
                tokens::reply_text(&message.blocks)
            } else {
                message.text.clone()
            };
            if !reply.is_empty() {
                replies.push((index.len(), reply));
            }
        }
    }
    let index = index.into_iter().enumerate().map(|(i, (text, tools, paths))| {
        format!("Turn {} | {} | {} | {}", i + 1, text, short(&tools.join(", "), 180), short(&paths.join(", "), 340))
    }).collect::<Vec<_>>().join("\n");
    let last = replies.pop().map(|(_, text)| text).unwrap_or_default();
    let count = replies.len();
    let digest = replies.into_iter().enumerate().map(|(i, (turn, reply))| {
        let cap = if count - i <= 3 { 2_800 } else if count - i <= 12 { 1_200 } else { 480 };
        format!("Turn {turn}: {}", short(&reply, cap))
    }).collect::<Vec<_>>().join("\n\n");
    let mut changes: Vec<_> = changes.into_values().collect();
    changes.sort_by_key(|f| f.order);
    let changes = changes.into_iter().map(|f| {
        let read = if f.unread { "no" } else { "yes" };
        format!("{} (+{} −{}, read before editing: {read})", f.path, f.added, f.removed)
    }).collect::<Vec<_>>().join("\n");
    let mut distinct = HashSet::new();
    let mut reads = read_order.into_iter().rev().filter(|p| distinct.insert(path_key(p))).collect::<Vec<_>>();
    reads.reverse();
    commands.sort_by_key(|c| c.order);
    let mut successful = 0;
    let mut output_reads = 0;
    let commands = commands.into_iter().rev().map(|c| {
        let mut item = format!("Command ({}): {}", c.status, c.cmd);
        let show_success = c.status == "exit 0" && successful < 5;
        if c.failed || show_success {
            let stored = if output_reads < 15 {
                root.zip(c.output_id.as_deref()).and_then(|(root, id)| {
                    output_reads += 1;
                    super::recall::output_by_id(root, &chat.id, id)
                })
            } else { None };
            let output = stored.as_deref().unwrap_or(&c.tail);
            if !output.is_empty() {
                let label = if c.failed { "Failed output" } else { "Output tail" };
                let cap = if c.failed { 1200 } else { 400 };
                item.push_str(&format!("\n{label}:\n{}", tail(output, cap)));
                if show_success { successful += 1; }
            }
        }
        item
    }).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join("\n\n");
    let plan = plan.into_iter().flatten().map(|step| {
        format!("- [{}] {}", step["status"].as_str().unwrap_or(""), step["step"].as_str().unwrap_or(""))
    }).collect::<Vec<_>>().join("\n");
    // Allocate the newest state first, then spend what remains on increasingly old context.
    let fork = reason == Reason::Fork;
    let snapshot_title = if fork {
        "Gemini's notes from the source chat"
    } else {
        "Gemini's notes from the previous conversation; check them against files and recall"
    };
    let mut sections = [
        ("Original goal", goal.unwrap_or_default(), LIMIT - 100, false),
        ("Earlier turns (turn | user message | tools | files)", index, 5_000, true),
        ("Earlier Gemini replies", digest, 9_000, true),
        ("Changed files", changes, 3_000, true),
        ("Read files", reads.join("\n"), 2_000, true),
        ("Commands", commands, 5_000, true),
        (snapshot_title, snapshot.unwrap_or_default().into(), 3_000, false),
        ("Latest plan", plan, 2_000, true),
        ("Newest user messages", user.join("\n\n"), 4_000, true),
        ("Focus for this handoff", chat.compact_notes.clone().unwrap_or_default(), 3_000, false),
        ("Last Gemini reply", last, 4_000, true),
    ];
    let header = match reason {
        Reason::Fork => "This new conversation starts with a user-reviewed summary from a source chat. Use the summary as background for the user's next request. Re-read current files before editing.\n\n",
        Reason::Rewind => "The user chose an earlier point in the conversation. Continue from the turns summarized below. Re-read current files before editing. The new user message follows this handoff.\n\n",
        _ => "Context handoff from the previous Gemini conversation. Continue the same work. Use recall for earlier details. Re-read current files before editing. The new user message follows this handoff.\n\n",
    };
    let marker = if matches!(reason, Reason::Fork | Reason::Rewind) { "[Section trimmed.]" } else { "[Section trimmed. Use recall for details.]" };
    let end = "End of context handoff.\n\n";
    let mut left = LIMIT - tokens::text(header) - tokens::text(end) - 64;
    let mut parts = vec![String::new(); sections.len()];
    // Keep the goal whole whenever it fits alongside the current state. Every clipped section
    // points to recall, including an exceptionally large original message.
    for i in [10, 9, 7, 8, 6, 0, 5, 3, 4, 1, 2] {
        let (title, data, cap, tail) = &mut sections[i];
        if data.is_empty() { continue; }
        let text = scrub(data);
        let label = format!("{title}:\n");
        let overhead = tokens::text(&label) + tokens::text(marker) + 8;
        if left <= overhead { continue; }
        let keep = fit(&text, (left - overhead).min(*cap), *tail);
        let body = if keep.len() == text.len() { keep.to_owned() } else if *tail {
            format!("{marker}\n{keep}")
        } else { format!("{keep}\n{marker}") };
        parts[i] = format!("{label}{body}\n\n");
        left = left.saturating_sub(tokens::text(&parts[i]) + 4);
    }
    loop {
        let out = format!("{header}{}{end}", parts.join(""));
        let n = tokens::text(&out);
        if n <= LIMIT { return (out, n); }
        if let Some(i) = [2, 1, 4, 3, 5, 6, 8, 7, 9, 10, 0].into_iter().find(|&i| !parts[i].is_empty()) {
            parts[i].clear();
        }
    }
}

fn short(text: &str, bytes: usize) -> &str {
    &text[..text.floor_char_boundary(text.len().min(bytes))]
}

fn fit(text: &str, budget: u64, keep_tail: bool) -> &str {
    if tokens::text(text) <= budget {
        return text;
    }
    let slice = |bytes: usize| {
        if keep_tail {
            &text[text.ceil_char_boundary(text.len() - bytes)..]
        } else {
            &text[..text.floor_char_boundary(bytes)]
        }
    };
    let (mut good, mut bad) = (0, text.len());
    while bad - good > 1 {
        let bytes = good + (bad - good) / 2;
        if tokens::text(slice(bytes)) <= budget {
            good = bytes;
        } else {
            bad = bytes;
        }
    }
    slice(good)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_tail_starts_at_a_whole_line() {
        assert_eq!(super::tail("abc\ndef\nghi", 6), "ghi");
        assert_eq!(super::tail("abc\ndef", 4), "def");
        assert_eq!(super::tail("abcdef", 3), "def");
        assert_eq!(super::tail("ab", 5), "ab");
    }

    use super::*;

    fn sample(messages: Value) -> Chat {
        serde_json::from_value(json!({
            "id": "c", "project": "p", "title": "test", "url": "/app/old", "updated": 0, "messages": messages
        })).unwrap()
    }

    #[test]
    fn handoff_explains_a_command_dock_stop_and_accepts_old_traces() {
        let mut event = json!({"name": "write_stdin", "summary": "exit 1"});
        let mut command = Command::default();
        record(&mut event, &json!({"stopped": true}));
        command_status(&mut command, &event, 0);
        assert_eq!(command.status, "exit 1, stopped");

        let message = "The user stopped this command in Progravity.";
        record(&mut event, &json!({"stopped": true, "message": message}));
        command_status(&mut command, &event, 1);
        assert!(command.status.contains(message));
    }

    #[test]
    fn an_account_change_uses_the_handoff_even_with_compaction_off() {
        let mut c = sample(json!([{ "role": "user", "text": "Keep the regression fix" }]));
        c.url = Some("/app/previous".into());
        let h = prepare(&c, None, false, "other-account", std::path::Path::new("")).unwrap();
        assert_eq!(h.reason, Reason::Account);
        assert_eq!(h.previous.as_deref(), c.url.as_deref());
        assert!(h.preamble.contains("Keep the regression fix"));
        assert!(prepare(&c, None, true, crate::accounts::DEFAULT, std::path::Path::new("")).is_none());
    }

    #[test]
    fn threshold_uses_the_ring_and_manual_requests_override_off() {
        let mut c =
            sample(json!([{"role":"user","text":"goal"}, {"role":"gemini","tokens":40_000}]));
        let total = tokens::conversation(40_000) as u32;
        assert!(prepare(&c, Some(total + 1), true, crate::accounts::DEFAULT, std::path::Path::new("")).is_none());
        assert!(
            prepare(&c, Some(total), false, crate::accounts::DEFAULT, std::path::Path::new("")).is_none(),
            "media and card continuations stay in their conversation"
        );
        let h = prepare(&c, Some(total), true, crate::accounts::DEFAULT, std::path::Path::new("")).unwrap();
        assert_eq!(h.tokens, u64::from(total));
        assert_eq!(h.reason, Reason::Auto);
        assert!(prepare(&c, None, true, crate::accounts::DEFAULT, std::path::Path::new("")).is_none());
        c.url = None;
        assert!(prepare(&c, Some(total), true, crate::accounts::DEFAULT, std::path::Path::new("")).unwrap().previous.is_none());
        c.compact_notes = Some(String::new());
        assert_eq!(prepare(&c, None, true, crate::accounts::DEFAULT, std::path::Path::new("")).unwrap().reason, Reason::Compact);
        c.parent = Some("root".into());
        assert!(prepare(&c, Some(total), true, crate::accounts::DEFAULT, std::path::Path::new("")).is_none());

        let old: crate::api::Settings = serde_json::from_value(json!({})).unwrap();
        let off: crate::api::Settings = serde_json::from_value(json!({"compactAt": null})).unwrap();
        assert_eq!(old.compact_at, Some(400_000));
        assert_eq!(off.compact_at, None);
    }

    #[test]
    fn preamble_preserves_recorded_text_and_facts_without_file_contents() {
        let mut read = json!({"name":"read_many_files","ok":true});
        record(
            &mut read,
            &json!({"files":[{"path":"a.txt","content":"DO NOT COPY FILE"}]}),
        );
        let mut shell = json!({"name":"exec_command","ok":true,"args":{"cmd":"cargo test"},"summary":"still running"});
        record(&mut shell, &json!({"session_id":42,"running":true}));
        let mut failed = json!({"name":"write_stdin","args":{"session_id":42,"chars":"DO NOT COPY STDIN"},"ok":true,"summary":"exit 9"});
        record(
            &mut failed,
            &json!({"exit_code":9,"output":format!("DO NOT COPY HEAD{}\nerror at end", ".".repeat(9000))}),
        );
        let mut c = sample(json!([
            {"role":"user","text":"Goal  exactly\n"},
            {"role":"gemini","text":"Old reply","tools":[
                {"name":"update_plan","ok":true,"args":{"plan":[{"step":"Old plan","status":"pending"}]}},
                read, shell,
                {"name":"edit_file","ok":true,"args":{"path":"a.txt","new_string":"DO NOT COPY EDIT"},"summary":"+2 −1","detail":"DO NOT COPY DIFF"},
                {"name":"write_file","ok":true,"args":{"path":"new.txt"},"summary":"+1 −0"}
            ]},
            {"role":"user","text":"Follow-up\nwith  spaces"},
            {"role":"gemini","blocks":[{"t":"p","c":[{"s":"Previous reply."}]}],"tools":[
                {"name":"update_plan","ok":true,"args":{"plan":[{"step":"Read","status":"completed"},{"step":"Test","status":"in_progress"}]}},
                {"name":"edit_file","ok":true,"args":{"path":"a.txt"},"summary":"+4 −0","steered":[{"text":"Steering  text"}]},
                failed
            ]},
            {"role":"gemini","text":"Newest reply."}
        ]));
        c.compact_notes = Some("Check the failure first.".into());
        let (text, n) = preamble(&c, None, None, Reason::Compact, str::to_owned);
        for item in [
            "Goal  exactly\n",
            "Follow-up\nwith  spaces",
            "Steering  text",
            "[completed] Read",
            "[in_progress] Test",
            "a.txt (+6 −1, read before editing: yes)",
            "new.txt (+1 −0, read before editing: no)",
            "Command (exit 9): cargo test",
            "error at end",
            "Previous reply.",
            "Newest reply.",
            "Check the failure first.",
        ] {
            assert!(text.contains(item), "missing {item}");
        }
        for item in ["Old plan", "DO NOT COPY"] {
            assert!(!text.contains(item));
        }
        assert_eq!(n, tokens::text(&text));
    }

    #[test]
    fn cap_trims_oldest_first_and_keeps_the_goal_and_focus() {
        let mut c = sample(json!([
            {"role":"user","text":"Keep the original goal"},
            {"role":"user","text":"Oldest follow-up"},
            {"role":"user","text":format!("Clipped beginning {} Keep this tail", "漢字 😀 1234 ".repeat(8_000))},
            {"role":"user","text":"Keep the most recent follow-up"}
        ]));
        c.compact_notes = Some("Keep this focus".into());
        let (text, n) = preamble(&c, None, None, Reason::Compact, str::to_owned);
        assert!(n <= LIMIT && n == tokens::text(&text));
        for item in [
            "trimmed",
            "Keep the original goal",
            "Keep this tail",
            "Keep the most recent follow-up",
            "Keep this focus",
        ] {
            assert!(text.contains(item), "missing {item}");
        }
        let recent = text.split_once("Newest user messages:").unwrap().1;
        assert!(!recent.contains("Oldest follow-up"));
        assert!(!recent.contains("Clipped beginning"));
    }

    #[test]
    fn preview_overlays_notes_and_fork_preamble_prepares_fork_handoff() {
        let mut c = sample(json!([
            {"role":"user","text":"Investigate latency"},
            {"role":"gemini","text":"Checked cache layer."}
        ]));
        let dir = crate::test_dir::test_dir();
        let prev = preview(&c, dir.path(), Some("Focus on SQL query"));
        assert!(prev.preamble.contains("Investigate latency"));
        assert!(prev.preamble.contains("Focus on SQL query"));
        assert!(prev.preamble.contains("user-reviewed summary from a source chat"));
        assert!(!prev.preamble.contains("Use recall"));
        assert!(c.compact_notes.is_none());

        c.url = None;
        c.fork_preamble = Some("Custom forked summary".into());
        c.fork_from_url = Some("/app/abc123".into());
        c.fork_tokens = 12_345;
        let handoff = prepare(&c, None, true, crate::accounts::DEFAULT, dir.path()).unwrap();
        assert_eq!(handoff.reason, Reason::Fork);
        assert_eq!(handoff.preamble, "Custom forked summary");
        assert_eq!(handoff.previous.as_deref(), Some("/app/abc123"));
        assert_eq!(handoff.tokens, 12_345);
    }

    #[test]
    fn uncertain_fork_resend_reuses_the_reviewed_summary_only_for_a_fresh_conversation() {
        use super::super::receipt::{Attempt, Connector, Delivery, Evidence, Receipt};
        use crate::store::Message;
        let mut chat = sample(json!([]));
        chat.url = None;
        chat.fork_preamble = Some("Reviewed summary\n```text\nprior result\n```".into());
        let handoff = prepare(&chat, None, true, crate::accounts::DEFAULT, std::path::Path::new("")).unwrap();
        let request = "Investigate the remaining failure.";
        let mode = super::super::Permission::Ask;
        let mut receipt = Receipt::new(mode, request);
        receipt.delivery = Delivery::Uncertain;
        receipt.attempts.push(Attempt {
            at_ms: 0, mode, model: None, connector: Connector::Verified,
            prompt_sha256: String::new(), attachment_sha256: vec![], tools_before: 0,
            conversation_path: Some("/app".into()), evidence: Evidence::Clicked,
        });
        chat.fork_preamble = None;
        chat.messages = vec![
            Message { role: "user".into(), text: request.into(), handoff: Some(handoff.clone()), ..Default::default() },
            Message { role: "gemini".into(), id: "uncertain".into(), receipt: Some(receipt), ..Default::default() },
        ];
        assert!(prepare_resend(&chat, "other-turn").is_err());
        let retry = prepare_resend(&chat, "uncertain").unwrap().unwrap();
        assert_eq!(retry.reason, Reason::Fork);
        assert_eq!(retry.preamble, handoff.preamble);
        assert_eq!(super::super::turn_prompt(retry.preamble, request, None, &[]), format!("{}\n\n{request}", handoff.preamble));
        chat.messages[1].receipt.as_mut().unwrap().attempts[0].conversation_path = Some("/app/fork".into());
        assert!(prepare_resend(&chat, "uncertain").unwrap().is_none());

        chat.messages[1].receipt.as_mut().unwrap().attempts[0].conversation_path = None;
        let moved = chat.messages[0].handoff.take();
        let mut not_sent = Receipt::new(mode, request);
        not_sent.resend_of = Some("uncertain".into());
        chat.messages.extend([
            Message { role: "user".into(), text: request.into(), handoff: moved, ..Default::default() },
            Message { role: "gemini".into(), id: "retry-not-sent".into(), receipt: Some(not_sent), ..Default::default() },
        ]);
        assert_eq!(prepare_resend(&chat, "uncertain").unwrap().unwrap().preamble, handoff.preamble);
    }
}

//! What a long task did, on one card: how it ended, commands, files, waits. Made from the saved chat when it is asked
//! for, so there is nothing to keep and Gemini is not asked.
use super::{agents, handoff::Commands, interaction, store, wake, STOPPED};
use serde::Serialize;
use std::collections::BTreeMap;
use std::time::Duration;

/// Shorter tasks speak for themselves.
const LONG_MS: u64 = 30 * 60_000;
const LINES: usize = 8;

#[derive(Debug, PartialEq, Serialize)]
pub struct Report {
    /// "3 h 20 min".
    pub took: String,
    /// `code` spans, no other markup.
    pub lines: Vec<String>,
}

impl Report {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub(crate) fn markdown(&self) -> String {
        format!("**This took {}**\n\n{}", self.took, self.lines.iter().map(|l| format!("- {l}")).collect::<Vec<_>>().join("\n"))
    }
}

/// The chat's task since the user's last message, if it took long and nothing of it goes on by itself.
#[tauri::command]
pub fn chat_report(webview: tauri::Webview, chat: String) -> Result<Option<Report>, String> {
    super::attach::main_only(&webview)?;
    Ok(of_chat(&chat))
}

pub(crate) fn of_chat(id: &str) -> Option<Report> {
    if super::at_work(id) || wake::follows(id, true) { return None; }
    // A copy: what `of` asks others for reads the chats too.
    of(&store::chat(id)?, wake::wait_reason(id))
}

fn of(chat: &store::Chat, waits: Option<String>) -> Option<Report> {
    let from = chat.messages.iter().rposition(|m| m.role == "user" && m.wake.is_empty() && !interaction::from_app(&m.text))?;
    let task = &chat.messages[from..];
    let last = task.last().filter(|m| m.role == "gemini" && m.error.as_deref() != Some(STOPPED))?;
    let (since, until) = (task[0].time?, last.done?);
    let took = until.checked_sub(since).filter(|ms| *ms >= LONG_MS)?;

    let mut commands = Commands::default();
    let (mut files, mut ended, mut plan, mut away) = (BTreeMap::new(), vec![], None, vec![]);
    let (mut limit, mut work, mut broke) = (0, 0, 0);
    let mut before = None;
    for (at, message) in task.iter().enumerate() {
        if message.role == "user" && at > 0 {
            let waited = message.time.zip(before).map_or(0, |(now, then): (u64, u64)| now.saturating_sub(then));
            if message.wake.iter().any(|n| n.limit) { limit += waited; }
            else if message.wake.iter().any(|n| n.cut) { broke += 1; }
            else if !message.wake.is_empty() { work += waited; }
            ended.extend(message.wake.iter().map(|n| n.text.as_str()).filter(|t| crate::shell::is_end(t)));
        }
        if message.done.is_some() { before = message.done; }
        for event in &message.tools {
            commands.see(event, at);
            for edited in crate::tools::changes::edited(event) {
                if !edited.path.is_empty() && !message.undone.contains_key(edited.path.as_ref()) { files.entry(edited.path.to_lowercase()).or_insert(edited.path.into_owned()); }
            }
            if event["name"] == "update_plan" && event["ok"] == true { plan = event["args"]["plan"].as_array(); }
        }
        for answer in message.user_responses.iter().filter(|r| r["away"] == true).flat_map(|r| r["answers"].as_array().into_iter().flatten()) {
            away.extend(answer["selected"][0].as_str());
        }
    }

    let replies = task.iter().filter(|m| m.role == "gemini").count();
    let steps = plan.map(|p| (p.iter().filter(|s| s["status"] == "completed").count(), p.len())).filter(|(done, all)| done < all);
    let mut lines = vec![match (&last.error, waits, steps) {
        (_, Some(why), _) => why,
        (Some(error), ..) => format!("It ended with an error: {}", agents::one_line(error, 160)),
        (None, None, Some((done, all))) => format!("It ended with {done} of {all} steps done."),
        (None, None, None) => "It is finished.".into(),
    }];
    if replies > 1 { lines[0].push_str(&format!(" {replies} replies.")); }
    if !away.is_empty() { lines.push(format!("You were away, so the recommended choice counted: {}.", away.join(", "))); }
    let (ran, failing) = commands.standing();
    if ran > 0 {
        let failing: Vec<_> = failing.iter().map(|(cmd, status)| format!("{} ({status})", code(cmd))).collect();
        lines.push(format!("{}{}", many(ran, "command"), if failing.is_empty() { ", none fails now.".into() } else { format!(". The last run failed: {}.", listed(&failing)) }));
    }
    ended.sort_unstable();
    ended.dedup();
    if !ended.is_empty() { lines.push(format!("In the background: {}", ended.iter().take(3).map(|t| t.replace('`', "")).collect::<Vec<_>>().join(" "))); }
    if !files.is_empty() { lines.push(format!("{} changed: {}.", many(files.len(), "file"), listed(&files.values().map(|f| code(f)).collect::<Vec<_>>()))); }
    if let Some(check) = task.iter().rev().find_map(|m| m.auto_check.as_ref()) {
        use super::autocheck::State;
        match check.state {
            State::Passed => lines.push(format!("The check {} passed.", code(&check.name))),
            State::Failed => lines.push(format!("The check {} failed. {}", code(&check.name), agents::one_line(&check.why, 120)).trim_end().into()),
            _ => {}
        }
    }
    if let Some(line) = agents::ended_since(&chat.id, since) { lines.push(line); }
    let waited: Vec<_> = [(limit, "for the usage limit"), (work, "for commands and subagents")].iter().filter(|(ms, _)| *ms >= 60_000)
        .map(|(ms, why)| format!("{} {why}", crate::shell::ran(Duration::from_millis(*ms)))).collect();
    if !waited.is_empty() { lines.push(format!("It waited {}.", waited.join(" and "))); }
    if broke > 0 { lines.push(format!("Gemini broke off {}, and the work went on by itself.", if broke == 1 { "once".into() } else { format!("{broke} times") })); }
    lines.truncate(LINES);
    Some(Report { took: crate::shell::ran(Duration::from_millis(took)), lines })
}

fn many(n: usize, one: &str) -> String { format!("{n} {one}{}", if n == 1 { "" } else { "s" }) }
fn code(text: &str) -> String { format!("`{}`", agents::one_line(&text.replace('`', "'"), 60)) }

/// The first three, and how many more.
fn listed(items: &[String]) -> String {
    let shown = items.iter().take(3).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > 3 { format!("{shown} and {} more", items.len() - 3) } else { shown }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    const MIN: u64 = 60_000;

    fn chat(messages: Value) -> store::Chat {
        serde_json::from_value(json!({ "id": "report-test", "project": "p", "title": "T", "updated": 0, "messages": messages })).unwrap()
    }
    fn run(cmd: &str, summary: &str) -> Value { json!({ "name": "exec_command", "ok": true, "args": { "cmd": cmd }, "summary": summary }) }

    #[test]
    fn a_long_task_is_told_in_a_few_lines() {
        let edit = |path: &str| json!({ "name": "write_file", "ok": true, "args": { "path": path }, "summary": "+3 −1" });
        let messages = json!([
            { "role": "user", "text": "Before", "time": 0 },
            { "role": "gemini", "done": MIN, "tools": [run("old", "exit 1")] },
            { "role": "user", "text": "Train it", "time": 10 * MIN },
            { "role": "gemini", "done": 20 * MIN, "undone": { "gone.py": "r" }, "tools": [
                run("pytest", "exit 1"), run("pytest", "exit 0"), run("ruff check", "exit 1"),
                edit("a.py"), edit("A.py"), edit("b.py"), edit("c.py"), edit("d.py"), edit("gone.py"),
            ] },
            { "role": "user", "text": "w", "time": 21 * MIN, "wake": [{ "text": "Gemini broke the last reply off.", "cut": true }] },
            { "role": "gemini", "done": 30 * MIN, "user_responses": [{ "status": "answered", "away": true, "answers": [{ "question": "Which?", "selected": ["SQLite (Recommended)"] }] }] },
            { "role": "user", "text": "w", "time": 95 * MIN, "wake": [{ "text": "train.py ended after 1 h 5 min, exit code 0." }] },
            { "role": "gemini", "done": 100 * MIN },
            { "role": "user", "text": "My response to your request:\n{}", "time": 101 * MIN },
            { "role": "gemini", "done": 110 * MIN },
            { "role": "user", "text": "w", "time": 200 * MIN, "wake": [{ "text": "The usage limit cut the last reply off.", "limit": true }] },
            { "role": "gemini", "done": 210 * MIN, "auto_check": { "name": "test", "state": "failed", "why": "exit 1" } },
        ]);
        let report = of(&chat(messages.clone()), None).unwrap();
        assert_eq!(report.took, "3 h 20 min");
        assert_eq!(report.lines, [
            "It is finished. 5 replies.",
            "You were away, so the recommended choice counted: SQLite (Recommended).",
            "3 commands. The last run failed: `ruff check` (exit 1).",
            "In the background: train.py ended after 1 h 5 min, exit code 0.",
            "4 files changed: `a.py`, `b.py`, `c.py` and 1 more.",
            "The check `test` failed. exit 1",
            "It waited 1 h 30 min for the usage limit and 1 h 5 min for commands and subagents.",
            "Gemini broke off once, and the work went on by itself.",
        ]);
        assert!(report.markdown().starts_with("**This took 3 h 20 min**\n\n- It is finished. 5 replies.\n- You were away"));
        // What the user stopped, a short task and one that runs have none.
        for (at, field, value) in [(11, "error", json!(STOPPED)), (11, "done", json!(39 * MIN)), (11, "done", Value::Null)] {
            let mut other = messages.clone();
            other[at][field] = value;
            assert_eq!(of(&chat(other), None), None, "{field}");
        }
        let mut open = messages;
        open[11]["error"] = json!("Gemini said no.");
        assert_eq!(of(&chat(open.clone()), None).unwrap().lines[0], "It ended with an error: Gemini said no. 5 replies.");
        assert_eq!(of(&chat(open), Some("Waiting for your answer.".into())).unwrap().lines[0], "Waiting for your answer. 5 replies.");
    }
}

//! What the user writes to a subagent (the panel's view of it). A running one reads it with the result of its next
//! step, as a chat reads a message that is sent into its reply. Any other, finished ones included, goes on with it in
//! its own chat, and the chat that started it hears of the new result as of the first. What was not read yet waits in
//! its record, never in its chat's queue, so nothing but its own next turn can send it.
use super::*;

const MAX_WORDS: usize = 20_000;
/// So many may wait at once.
const MAX_WAITING: usize = 10;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Said { pub id: String, pub text: String }

/// For a turn that starts with the user's words.
pub(super) const FROM_USER: &str = "\n\nThe message below is from the user, who looks at your work in this chat. Where it differs from the task, the message counts, \
within the current mode. Answer it, or do what it says, and finish what is still open of the task. If that takes more than an answer, first call update_plan with \
the new steps added, and when everything is done and checked, make update_plan with every step completed your last tool call. The chat that started you gets only \
your last reply: let it give the whole result as it is now, with what came of the message.";

fn at(g: &Jobs, parent: &str, handle: &str) -> Result<usize, String> {
    g.list.iter().position(|j| j.parent == parent && j.handle == handle).ok_or_else(|| format!("No subagent {handle} in this chat."))
}

/// What the subagent has not read yet, as one text, and how many messages that is.
pub(super) fn waiting(j: &Job) -> Option<(String, usize)> {
    (!j.said.is_empty()).then(|| (j.said.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join("\n\n"), j.said.len()))
}

/// The same for a turn that runs, which reads them one by one.
pub(crate) fn unread(job: &str) -> Vec<Said> {
    JOBS.lock().unwrap().list.iter().find(|j| j.id == job).map(|j| j.said.clone()).unwrap_or_default()
}

/// They went along with a step's result.
pub(crate) fn heard(job: &str, words: &[Said]) {
    let mut g = JOBS.lock().unwrap();
    let Some(i) = g.list.iter().position(|j| j.id == job) else { return };
    g.list[i].said.retain(|s| !words.contains(s));
    let _ = save(&g); // its own chat has them with the step
    emit(&g.list[i]);
}

/// The turn that runs for `handle`, if one does.
fn job_of(parent: &str, handle: &str) -> Option<String> {
    let g = JOBS.lock().unwrap();
    at(&g, parent, handle).ok().map(|i| g.list[i].id.clone())
}

#[tauri::command]
pub async fn agents_write(webview: tauri::Webview, chat: String, handle: String, text: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if let Some(turn) = job_of(&chat, &handle).and_then(|job| chat::worker_turn(&job)) {
        chat::interaction::steer_allowed(turn, Some(&text), None).await?;
    }
    write(&chat, &handle, &text)
}

pub(crate) fn write(parent: &str, handle: &str, text: &str) -> Result<(), String> {
    let text = text.trim();
    if text.is_empty() { return Err("Write a message first.".into()); }
    if text.len() > MAX_WORDS { return Err("A message to a subagent can have 20,000 characters at most.".into()); }
    chat::interaction::check_queued_text(text)?;
    let now = store::chat(parent).ok_or("That chat no longer exists.")?.permission;
    let mut g = JOBS.lock().unwrap();
    let i = at(&g, parent, handle)?;
    let before = g.list[i].clone();
    if before.cancel && before.status.active() { return Err("This subagent is stopping. Write to it again in a moment.".into()); }
    if before.said.len() >= MAX_WAITING { return Err("It has not read your last messages yet. Wait until it has, or take one back.".into()); }
    // A paused one keeps the words until Continue.
    let wakes = !before.status.active() && !before.paused;
    if wakes {
        if !worker_relay_configured() { return Err("Subagents need the stable address with its subagent entries. Set it up in Settings, Connection.".into()); }
        if g.list.iter().filter(|j| j.parent == parent && j.status.active()).count() >= MAX_ACTIVE {
            return Err(format!("This chat already has {MAX_ACTIVE} subagents queued or running. Wait for some to finish."));
        }
        again(&mut g.list[i], now);
        // Its task had come to its end: the answer to this message is one, with or without a plan.
        g.list[i].idle = u32::from(before.status == Status::Done);
    }
    g.list[i].reads_only = false;
    g.list[i].said.push(Said { id: store::new_id(), text: text.into() });
    if let Err(e) = save(&g) { g.list[i] = before; return Err(e); }
    if wakes { crate::shell::untell(parent, &news_id(&before.id)); }
    emit(&g.list[i]);
    let job = before.id;
    drop(g);
    chat::worker_hears(&job);
    if wakes { wake(); }
    Ok(())
}

/// Takes back a message that the subagent has not read. One that started it again leaves it to go on by itself.
#[tauri::command(async)]
pub fn agents_unwrite(webview: tauri::Webview, chat: String, handle: String, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    take_back(&chat, &handle, &id)
}

pub(crate) fn take_back(parent: &str, handle: &str, id: &str) -> Result<(), String> {
    let mut g = JOBS.lock().unwrap();
    let i = at(&g, parent, handle)?;
    let before = g.list[i].said.clone();
    g.list[i].said.retain(|s| s.id != id);
    if g.list[i].said.len() == before.len() { return Err("The subagent has read that message.".into()); }
    if let Err(e) = save(&g) { g.list[i].said = before; return Err(e); }
    emit(&g.list[i]);
    Ok(())
}

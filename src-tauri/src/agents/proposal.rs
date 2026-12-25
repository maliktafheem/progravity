//! A list of subagents that the user sees before any of them starts, for a big job: `propose_agents`. The call
//! returns at once and the list waits in the chat like a question (chat/interaction.rs), also over a restart. The
//! user leaves out what they do not want and presses Start, and the app starts the rest itself, in the mode the chat
//! has then. Gemini hears of the choice with its next message.
use super::*;
use chat::interaction::Config;

/// One subagent of the list. Older and newer versions read each other's: a missing field is empty.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Planned {
    pub name: String,
    pub brief: String,
    /// The places in the list of those that are done before it, each before its own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reads_only: bool,
}

pub(super) fn definition() -> Value {
    json!({
        "name": "propose_agents",
        "title": "Propose subagents",
        "description": "Show the user the whole list of subagents for a big job before any starts: more than three, or work that takes long. Each has a name of a few words, a self-contained brief, and optionally after (names earlier in the list whose tasks must be done first, because this one needs their result or changes the same files), agent, model, level and reads_only as in start_agent. The user can leave some out and presses Start, then the app starts them itself. Nothing runs before. End your reply after this call, and do not call start_agent for the same tasks.",
        "inputSchema": { "type": "object", "required": ["agents"], "properties": { "agents": { "type": "array", "items": {
            "type": "object", "required": ["name", "brief"], "properties": {
                "name": { "type": "string" }, "brief": { "type": "string" }, "after": { "type": "array", "items": { "type": "string" } },
                "agent": { "type": "string" }, "model": { "type": "string" }, "level": { "type": "string" }, "reads_only": { "type": "boolean" } } } } } },
        "annotations": { "readOnlyHint": false, "destructiveHint": false, "idempotentHint": true, "openWorldHint": false }
    })
}

fn parse(info: &chat::RunInfo, args: &Value) -> Result<Vec<Planned>, String> {
    let items = args["agents"].as_array().ok_or("agents must be a list.")?;
    if !(1..=MAX_ACTIVE).contains(&items.len()) { return Err(format!("Propose 1 to {MAX_ACTIVE} subagents. Leave later work for a second list.")); }
    let menu = chat::models();
    let mut list: Vec<Planned> = vec![];
    for item in items {
        let name = one_line(text_arg(item, "name")?.ok_or("Every subagent needs a name.")?, MAX_NAME);
        let brief = text_arg(item, "brief")?.ok_or_else(|| format!("{name} needs a brief that says what to do."))?.to_string();
        if brief.chars().count() > MAX_BRIEF { return Err(format!("The brief of {name} is longer than {MAX_BRIEF} characters. Shorten it.")); }
        let place = |list: &[Planned], name: &str| list.iter().position(|p| p.name.eq_ignore_ascii_case(name.trim()));
        if place(&list, &name).is_some() { return Err(format!("Two subagents are called {name}. Give each its own name.")); }
        if !(item["after"].is_null() || item["after"].is_array()) { return Err(format!("after of {name} must be a list of names.")); }
        let after = item["after"].as_array().into_iter().flatten().map(|before| before.as_str().and_then(|b| place(&list, b))
            .ok_or_else(|| format!("{name} names {before} in after, which is not earlier in the list. List them in the order they can start."))).collect::<Result<_, _>>()?;
        let agent = text_arg(item, "agent")?.map(str::to_owned);
        let defined = agent.as_deref().map(|agent| crate::agent_files::definition(&info.project_id, agent)).transpose()?;
        let model = text_arg(item, "model")?.or_else(|| defined.as_ref().and_then(|d| d.model.as_deref()));
        let level = text_arg(item, "level")?.or_else(|| defined.as_ref().and_then(|d| d.level.as_deref()));
        let (model, level) = job_model(&menu, info.choice.as_ref(), model, level)?;
        list.push(Planned { name, brief, after, agent, model, level, reads_only: item["reads_only"] == true });
    }
    Ok(list)
}

pub(super) fn propose(info: &chat::RunInfo, turn: u64, args: &Value) -> Result<Value, String> {
    let list = parse(info, args)?;
    if !worker_relay_configured() { return Err(NOT_SET_UP.into()); }
    let count = list.len();
    let request = chat::interaction::offer_agents(turn, list)?;
    Ok(json!({ "requestId": request, "summary": format!("{count} subagent{} proposed", if count == 1 { "" } else { "s" }),
        "next": "The user sees the list with a Start button. End your reply now with a sentence about it. Nothing of it runs before they press Start. Then the app starts the subagents itself, and you get their answers." }))
}

/// Start those of the list that the user kept, all or none. Returns their handles in the order of the list.
fn start(parent: &str, asked: &Config, mode: Permission, list: &[Planned], keep: &[usize]) -> Result<Vec<String>, String> {
    if !worker_relay_configured() { return Err(NOT_SET_UP.into()); }
    let project = store::chat_project(parent).ok_or("That chat no longer exists.")?;
    let chosen: Vec<usize> = (0..list.len()).filter(|i| keep.contains(i)).collect();
    if chosen.is_empty() { return Err("Choose at least one subagent.".into()); }
    let definitions = chosen.iter().map(|&i| list[i].agent.as_deref().map(|agent| selected(&project, agent)).transpose()).collect::<Result<Vec<_>, _>>()?;
    let turn = chat::fresh_turn();
    let mut g = JOBS.lock().unwrap();
    let active = g.list.iter().filter(|j| j.parent == parent && j.status.active()).count();
    if active + chosen.len() > MAX_ACTIVE {
        return Err(format!("This chat already has {active} subagents queued or running, and {MAX_ACTIVE} is the most. Leave some out, or wait for some to finish."));
    }
    let first = g.next_number(parent);
    let handle = |at: usize| format!("agent-{}", first + at as u32);
    let held = g.held.contains(parent);
    let jobs: Vec<Job> = chosen.iter().zip(definitions).enumerate().map(|(at, (&i, definition))| {
        let p = &list[i];
        // One that was left out is no longer waited for.
        let after = p.after.iter().filter_map(|b| chosen.iter().position(|c| c == b)).map(handle).collect();
        Job { name: Some(p.name.clone()), definition, mode: p.model.clone(), level: p.level.clone(), after, held, turn, reads_only: p.reads_only, asked: Some(asked.clone()),
            ..Job::queued(handle(at), parent, &project, p.brief.clone(), mode) }
    }).collect();
    let handles: Vec<String> = jobs.iter().map(|j| j.handle.clone()).collect();
    g.add(jobs.clone())?;
    drop(g);
    log::add(format!("agents: {} started for chat {parent}", handles.join(", ")));
    for job in &jobs { emit(job); }
    wake();
    Ok(handles)
}

/// The user's answer to a list: `keep` names the places to start, None that nothing of it starts.
#[tauri::command(async)]
pub fn chat_agents_decide(webview: tauri::Webview, chat: String, request_id: String, keep: Option<Vec<usize>>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    decide(&chat, &request_id, keep.as_deref())
}

pub(crate) fn decide(chat: &str, request: &str, keep: Option<&[usize]>) -> Result<(), String> {
    let root = store::chat_project(chat).and_then(|project| crate::files::workspace_root(&project, Some(chat)).ok()).ok_or("The folder of this chat is unavailable.")?;
    let mut said = String::new();
    let mut shown = "Not started".to_owned();
    let (reply, asked) = chat::interaction::settle_agents(chat, request, |list, asked, mode| {
        let Some(keep) = keep else {
            said = "The user did not start the subagents you proposed. None of them runs.".into();
            return Ok(());
        };
        let handles = start(chat, asked, mode, list, keep)?;
        shown = format!("{} started", handles.join(", "));
        let mut names = handles.iter();
        let started: Vec<String> = list.iter().enumerate().filter(|(i, _)| keep.contains(i)).map(|(_, p)| format!("{} ({})", names.next().unwrap(), p.name)).collect();
        said = format!("The user pressed Start for the subagents you proposed. The app started {}.", started.join(", "));
        let out: Vec<&str> = list.iter().enumerate().filter(|(i, _)| !keep.contains(i)).map(|(_, p)| p.name.as_str()).collect();
        if !out.is_empty() { said.push_str(&format!(" The user left out: {}. Do not start these.", out.join(", "))); }
        Ok(())
    })?;
    // The step in the reply that proposed them shows what became of it, and the cards of what runs.
    match store::update_tool(chat, &reply, |t| t["requestId"] == request, |t| t["summary"] = json!(shown)) {
        Ok(step) => if let Some(app) = chat::app() {
            let _ = app.emit_to("main", "chat-tool-updated", json!({ "chat": chat, "reply": reply, "tool": step }));
        },
        Err(e) => log::add(format!("agents: the step of a list was not updated ({e})")),
    }
    crate::shell::tell(chat, &root, &format!("list-{request}"), said, None, asked);
    chat::interaction::wake_queue();
    Ok(())
}

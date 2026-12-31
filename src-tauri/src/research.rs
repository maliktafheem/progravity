//! deep_research: Gemini web's Deep research tool, which reads the web for 5 to 60 minutes on
//! Google's side and writes a sourced report (live 2026-12-19).
//! A research goes, in a Gemini chat of its own: the plan turn (the question, with any project files
//! as sources), a turn for each change the user asks for, then the Start research turn; a job then
//! reads the chat every two minutes, saves the report as a new project file for the reply that
//! asked, and tells the user. The plan waits for the user (Start, Change, Cancel on its card) when
//! they asked with /deepresearch or the chat is in Ask first, and starts at once
//! otherwise. Each stage lives in that reply's saved step, so a restart
//! goes on from it, and the next message in the chat tells Gemini where the report is.
use crate::{chat::{self, beside::{Kind, Slot}, Admit, Permission}, gemini::hollow, log, notifications, store};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Webview};

/// How often the job reads the research chat. Each read is one request to Google and wakes the
/// engine page for a moment, and a run takes 5 to 60 minutes.
const EVERY: Duration = Duration::from_secs(120);
/// How long the job reads before it gives up (Gemini says a run can take up to an hour).
const LIMIT: Duration = Duration::from_secs(75 * 60);
/// The words the app's /deepresearch instruction starts with (ui/src/logic.ts `COMMAND_ASKS`).
const COMMAND: &str = "Run a deep research with deep_research";
/// Project files one research can read: Gemini's limit for one message.
const MAX_FILES: usize = crate::attach::MAX_FILES;
/// A change to the plan, in the user's words.
const MAX_CHANGE: usize = 4000;
/// The stages before a report: the chat has a research in hand.
const OPEN: [&str; 5] = ["planning", "plan", "changing", "starting", "running"];

/// Chats with a research turn running (plan, change, start or reading): one at a time per chat.
static RUNNING: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Claim(String);

impl Claim {
    fn take(chat: &str) -> Option<Claim> {
        let mut running = RUNNING.lock().unwrap();
        if running.iter().any(|c| c == chat) { return None; }
        running.push(chat.to_string());
        Some(Claim(chat.to_string()))
    }
}

impl Drop for Claim {
    fn drop(&mut self) { RUNNING.lock().unwrap().retain(|c| *c != self.0); }
}

/// One research: where its step is saved, where its report goes, and where its Gemini chat stands.
#[derive(Clone, Default)]
struct Job {
    id: String,
    chat: String,
    reply: String,
    root: PathBuf,
    path: String,
    account: String,
    question: String,
    files: Vec<String>,
    plan: String,
    /// How long Gemini expects it to take ("Ready in a few mins").
    eta: String,
    /// The changes the user asked for, in order.
    changes: Vec<String>,
    /// Gemini's research chat: the next turn answers `research_reply` at index `turn`.
    conversation: String,
    research_reply: String,
    token: String,
    turn: u32,
    started_at: u64,
}

impl Job {
    /// The saved step's `research` record, from which a later step or start goes on.
    fn record(&self, state: &str) -> Value {
        json!({ "id": self.id, "state": state, "path": self.path, "root": self.root, "account": self.account,
                "question": self.question, "files": self.files, "plan": self.plan, "eta": self.eta, "changes": self.changes,
                "conversation": self.conversation, "reply": self.research_reply, "token": self.token, "turn": self.turn, "started_at": self.started_at })
    }

    fn from_record(chat: &str, reply: &str, r: &Value) -> Job {
        let text = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let list = |k: &str| r[k].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
        Job {
            id: text("id"), chat: chat.into(), reply: reply.into(), root: PathBuf::from(text("root")), path: text("path"),
            account: text("account"), question: text("question"), files: list("files"), plan: text("plan"), eta: text("eta"),
            changes: list("changes"), conversation: text("conversation"), research_reply: text("reply"),
            started_at: r["started_at"].as_u64().unwrap_or(0),
            token: text("token"), turn: r["turn"].as_u64().unwrap_or(1) as u32,
        }
    }
}

pub async fn call(a: &Admit, args: &Value) -> Result<Value, String> {
    if a.dest.worker.is_some() { return Err("Subagents cannot start deep_research. Return the question to the parent.".into()); }
    let question = args["question"].as_str().map(str::trim).filter(|q| !q.is_empty())
        .ok_or("question is missing. Say what to research, with what this chat already knows.")?.to_string();
    let asked = args["path"].as_str().map(str::trim).filter(|p| !p.is_empty())
        .ok_or("path is missing. Give a project-relative Markdown file for the report, such as docs/research/topic.md.")?;
    let files = files_arg(args)?;
    // Where the report would go now, so a bad path fails before Google's research starts.
    let checked = crate::tools::save_report(a.dest.chat.clone(), a.project.clone(), a.dest.msg.clone(), asked, vec![]).await?;
    let path = checked["path"].as_str().ok_or("path is not valid.")?.to_string();
    let claim = Claim::take(&a.dest.chat).ok_or("A deep research is already starting in this chat.")?;
    if !store::chat_research(&a.dest.chat, &OPEN).is_empty() {
        return Err("A deep research is already planned or running in this chat. The user starts, changes or cancels a plan on its card, and the app tells you when a report is in.".into());
    }
    let info = chat::run_info(a.dest.turn).ok_or(chat::STOPPED)?;
    // The card of the plan is in this window. Another app asked before it sent the command.
    let review = !crate::connected::has(&a.dest.chat) && (asked_by_command(&a.dest.chat, &a.dest.msg) || info.permission == Permission::Ask);
    // The files, checked and copied now, so a bad path fails before Google's research starts.
    let staged = stage(a.project.clone(), files.clone()).await?;
    let app = chat::app().ok_or("The Gemini engine is not initialized.")?;
    let slot = Slot::now(Kind::Long)?;
    let mut job = Job {
        id: crate::server::random_token(), chat: a.dest.chat.clone(), reply: a.dest.msg.clone(), root: a.project.clone(),
        path: path.clone(), account: crate::accounts::active_id(&app), question: question.clone(), files, ..Default::default()
    };
    let waiting = json!({
        "planning": true, "path": path, "summary": "Writing a research plan", "research": job.record("planning"),
        "note": if review { "Gemini's Deep Research is writing its plan. The user sees it on a card under your reply, where they start, change or cancel it. Do not wait for it or call deep_research again; tell the user in one sentence that the plan is coming." }
                else { "Deep research is planning and then starts by itself (5 to 60 minutes on Google's side). The app saves the report and tells the user. Do not wait for it or call deep_research again; tell the user it has started." },
    });
    let cancel = Arc::new(AtomicBool::new(false));
    let (started, answer) = tokio::sync::oneshot::channel::<Result<Value, String>>();
    let stop = cancel.clone();
    tauri::async_runtime::spawn(async move {
        let _claim = claim;
        let t0 = Instant::now();
        let live = || if stop.load(Ordering::SeqCst) { Err(chat::STOPPED.to_string()) } else { Ok(()) };
        let planned = async {
            let attachments = crate::vision::upload(&app, &staged.files, &live).await?;
            drop(staged);
            plan_turn(&app, &mut job, &question, attachments, &stop).await
        }.await;
        if stop.load(Ordering::SeqCst) {
            // Stopped while it planned: Gemini's chat is not needed.
            if !job.conversation.is_empty() { forget(&app, &job); }
            return;
        }
        if let Err(e) = planned {
            if !job.conversation.is_empty() { forget(&app, &job); }
            // The call may have answered already (its deadline), so its step says how it ended.
            if started.send(Err(e.clone())).is_err() { fail(&app, &job, &e, false).await; }
            return;
        }
        log::add(format!("research: plan in {} ms, {} chars", t0.elapsed().as_millis(), job.plan.len()));
        if stop.load(Ordering::SeqCst) || (started.is_closed() && cancelled(&job)) {
            forget(&app, &job);
            return;
        }
        if review {
            drop(slot);
            let result = json!({
                "planned": true, "path": job.path, "summary": "Research plan ready", "research": job.record("plan"),
                "note": "Gemini's research plan is on a card under your reply, where the user starts, changes or cancels it. Do not wait for it or call deep_research again; tell the user in one sentence that the plan is ready to review.",
            });
            if started.send(Ok(result)).is_err() {
                set(&app, &job, "plan", |ev| ev["summary"] = json!("Research plan ready")).await;
            }
            notifications::show(&app, &job.chat, notifications::Event::ResearchPlan);
            return;
        }
        let begun = { let _slot = slot; start_turn(&app, &mut job, &stop).await };
        match begun {
            Ok(_) if stop.load(Ordering::SeqCst) => forget(&app, &job),
            Ok(said) => {
                let result = json!({
                    "started": true, "path": job.path, "summary": "Research started", "research": job.record("running"),
                    "note": format!("Deep research started. It runs for 5 to 60 minutes on Google's side. The app saves the report as {} (a -2 sibling if that name is taken by then) and tells the user when it is in. Do not wait for it or call deep_research again for this question; tell the user it has started.", job.path),
                });
                let _ = started.send(Ok(result));
                log::add(format!("research: started in {} ms", t0.elapsed().as_millis()));
                watch(&app, job, said).await;
            }
            Err(_) if stop.load(Ordering::SeqCst) => forget(&app, &job),
            Err(e) => {
                // Start may have reached Gemini. Keep its conversation and reconcile as for a plan card.
                let summary = "Checking whether research started";
                let result = json!({ "summary": summary, "research": job.record("starting"),
                    "note": "The start response was lost. Progravity is checking the original research. Do not start another." });
                if started.send(Ok(result)).is_err() || !step_saved(&job) {
                    set(&app, &job, "starting", |ev| ev["summary"] = json!(summary)).await;
                }
                recover_start(&app, job, &e).await;
            }
        }
    });
    let end = a.deadline.checked_sub(Duration::from_secs(2)).unwrap_or(a.deadline);
    tokio::select! {
        biased;
        _ = chat::wait_for_stop(a.dest.turn) => {
            cancel.store(true, Ordering::SeqCst);
            Err(chat::STOPPED.into())
        }
        r = answer => r.unwrap_or_else(|_| Err("The research could not start.".into())),
        // Still planning or starting: the job goes on and its step says how it went.
        _ = tokio::time::sleep_until(end.into()) => Ok(waiting),
    }
}

/// `files`: project files the research reads as sources.
fn files_arg(args: &Value) -> Result<Vec<String>, String> {
    let bad = || format!("files must be a list of up to {MAX_FILES} project file paths.");
    match args.get("files") {
        None | Some(Value::Null) => Ok(vec![]),
        Some(list) => list.as_array().filter(|l| l.len() <= MAX_FILES)
            .and_then(|l| l.iter().map(|p| p.as_str().map(str::trim).filter(|p| !p.is_empty()).map(str::to_owned)).collect())
            .ok_or_else(bad),
    }
}

/// Whether the user's message this reply answers is the app's /deepresearch command.
fn asked_by_command(chat: &str, reply: &str) -> bool {
    store::chat(chat).is_some_and(|c| {
        let at = c.messages.iter().position(|m| m.id == reply).unwrap_or(c.messages.len());
        c.messages[..at].iter().rev().find(|m| m.role == "user").is_some_and(|m| m.text.starts_with(COMMAND))
    })
}

/// The project files, checked as file tools check them and copied out of verified handles.
async fn stage(root: PathBuf, files: Vec<String>) -> Result<crate::attach::MediaUploads, String> {
    tokio::task::spawn_blocking(move || {
        crate::tools::check_workspace_root(&root)?;
        let ignores = crate::agent_files::ProjectIgnores::new(&root);
        let found = files.iter()
            .map(|rel| crate::tools::media_path(&root, std::path::Path::new(rel), &ignores).and_then(|p| crate::attach::source(&root, p)))
            .collect::<Result<Vec<_>, _>>()?;
        crate::attach::MediaUploads::stage(found)
    }).await.map_err(|e| e.to_string())?
}

/// A plan turn: the first one (the question, with the files) or a change in the user's words.
/// Sets the job's plan and where its next turn goes.
async fn plan_turn(app: &AppHandle, job: &mut Job, prompt: &str, attachments: Vec<hollow::HollowAttachment>, stop: &AtomicBool) -> Result<(), String> {
    use hollow::HollowTurnRequest;
    let catalog = hollow::models(app).await?;
    let (model_hex_id, mode, think) = crate::gemini::protocol::look_model_choice(&catalog)?;
    let first = job.conversation.is_empty();
    let turn = HollowTurnRequest {
        prompt: prompt.to_string(), model_hex_id, mode, think, media_tool: 4, attachments, turn_index: job.turn,
        conversation_id: (!first).then(|| job.conversation.clone()),
        continuation_token: (!first && !job.token.is_empty()).then(|| job.token.clone()),
        parent_response_id: (!first).then(|| job.research_reply.clone()),
        timeout_secs: Some(180), ..Default::default()
    };
    let res = hollow::run_turn_streaming(app, turn, None, |_| {}, || stop.load(Ordering::SeqCst)).await?;
    if let Some(conversation) = &res.conversation_id { job.conversation = conversation.clone(); }
    crate::vision::check_reply(&res)?;
    if job.conversation.is_empty() { return Err("Gemini opened no chat for the research.".into()); }
    job.research_reply = res.reply_id.clone().ok_or("Gemini wrote no research plan.")?;
    job.token = res.continuation_token.clone().unwrap_or_default();
    job.turn += 1;
    let (plan, eta) = read_plan(app, job).await?;
    job.plan = plan;
    job.eta = eta;
    if job.plan.is_empty() { return Err("Gemini wrote no research plan.".into()); }
    hollow::append_hollow_log(&format!("research: plan {} chars, reply {} chars", job.plan.len(), res.text.len()));
    Ok(())
}

/// The plan as Gemini's page shows it, from the research chat: its title on the first line, then
/// its numbered steps; and how long Gemini expects it to take.
async fn read_plan(app: &AppHandle, job: &Job) -> Result<(String, String), String> {
    let res = hollow::run_step(app, "fetch_research_plan", json!({ "conversationId": job.conversation, "replyId": job.research_reply })).await?;
    if res["ok"] != true || res["state"] != "found" { return Err("Gemini did not return a research plan.".into()); }
    let text = |k: &str| res[k].as_str().unwrap_or("").trim().to_string();
    let (title, steps) = (text("title"), text("plan"));
    if steps.is_empty() { return Ok((String::new(), String::new())); }
    Ok((if title.is_empty() { steps } else { format!("{title}\n{steps}") }, text("eta")))
}

/// The Start research turn. Gemini's reply to it, for a failure message later.
async fn start_turn(app: &AppHandle, job: &mut Job, stop: &AtomicBool) -> Result<String, String> {
    use hollow::HollowTurnRequest;
    let catalog = hollow::models(app).await?;
    let (model_hex_id, mode, think) = crate::gemini::protocol::look_model_choice(&catalog)?;
    let go = HollowTurnRequest {
        prompt: "Start research".into(), model_hex_id, mode, think, media_tool: 5, turn_index: job.turn,
        conversation_id: Some(job.conversation.clone()), continuation_token: (!job.token.is_empty()).then(|| job.token.clone()),
        parent_response_id: Some(job.research_reply.clone()), timeout_secs: Some(180), ..Default::default()
    };
    let res = hollow::run_turn_streaming(app, go, None, |_| {}, || stop.load(Ordering::SeqCst)).await?;
    crate::vision::check_reply(&res)?;
    hollow::append_hollow_log(&format!("research: start {} chars", res.text.len()));
    job.research_reply = res.reply_id.clone().ok_or("Gemini did not start the research.")?;
    job.token = res.continuation_token.clone().unwrap_or_default();
    job.turn += 1;
    job.started_at = store::now();
    Ok(res.text.trim().chars().take(400).collect())
}

/// The research a card names, if it is in `state`.
fn find(chat: &str, reply: &str, id: &str, states: &[&str]) -> Result<Job, String> {
    let c = store::chat(chat).ok_or("That chat is gone.")?;
    let ev = c.messages.iter().filter(|m| m.role == "gemini" && m.id == reply).flat_map(|m| &m.tools)
        .find(|t| t["name"] == "deep_research" && t["research"]["id"] == id).ok_or("That research is no longer in the chat.")?;
    let state = ev["research"]["state"].as_str().unwrap_or("");
    if !states.contains(&state) { return Err("That research has moved on. Look at its card again.".into()); }
    Ok(Job::from_record(chat, reply, &ev["research"]))
}

fn check_root(job: &Job) -> Result<(), String> {
    let project = store::chat_project(&job.chat).ok_or("That chat is gone.")?;
    if crate::files::workspace_root(&project, Some(&job.chat))? != job.root {
        return Err("This chat has changed folders since the research was planned.".into());
    }
    Ok(())
}

// Only the card still showing this plan can consume it. A failed save must never start a turn.
fn begin(app: &AppHandle, job: &Job, state: &str, summary: &str) -> Result<(), String> {
    let ev = store::update_tool(&job.chat, &job.reply,
        |ev| ev["research"]["id"] == job.id && ev["research"]["state"] == "plan" && ev["research"]["reply"] == job.research_reply,
        |ev| {
            ev["summary"] = json!(summary);
            ev["research"]["state"] = json!(state);
            ev["research"]["error"] = Value::Null;
        })?;
    emit(app, job, ev);
    Ok(())
}

/// The turns of a waiting plan need the account it was made on, a place for it and no other turn of it.
fn ready(app: &AppHandle, job: &Job) -> Result<(Claim, Slot), String> {
    check_root(job)?;
    let claim = Claim::take(&job.chat).ok_or("This research is busy. Wait for its card to change.")?;
    let slot = Slot::now(Kind::Long)?;
    if crate::accounts::active_id(app) != job.account {
        return Err("This plan was made on another Google account. Switch back to it to go on.".into());
    }
    Ok((claim, slot))
}

/// Start a planned research (its card's Start research).
#[tauri::command]
pub async fn research_start(app: AppHandle, webview: Webview, chat: String, reply: String, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let mut job = find(&chat, &reply, &id, &["plan"])?;
    let (claim, slot) = ready(&app, &job)?;
    begin(&app, &job, "starting", "Starting the research")?;
    tauri::async_runtime::spawn(async move {
        let _claim = claim;
        let stop = AtomicBool::new(false);
        let begun = { let _slot = slot; start_turn(&app, &mut job, &stop).await };
        match begun {
            Ok(said) => {
                log::add("research: started from its plan".into());
                watch(&app, job, said).await;
            }
            // A lost response can also leave a Start running on Google's side.
            Err(e) => recover_start(&app, job, &format!("The research did not start: {e}")).await,
        }
    });
    Ok(())
}

/// Change a planned research in the user's words (its card's change box): Gemini rewrites the plan.
#[tauri::command]
pub async fn research_change(app: AppHandle, webview: Webview, chat: String, reply: String, id: String, text: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let text = text.trim().to_string();
    if text.is_empty() || text.len() > MAX_CHANGE { return Err("Say in a few words what to change in the plan.".into()); }
    let mut job = find(&chat, &reply, &id, &["plan"])?;
    let (claim, slot) = ready(&app, &job)?;
    begin(&app, &job, "changing", "Changing the plan")?;
    tauri::async_runtime::spawn(async move {
        let _claim = claim;
        let stop = AtomicBool::new(false);
        let mut revised = job.clone();
        let changed = { let _slot = slot; plan_turn(&app, &mut revised, &text, vec![], &stop).await };
        match changed {
            Ok(()) => {
                job = revised;
                job.changes.push(text);
                set(&app, &job, "plan", |ev| ev["summary"] = json!("Research plan ready")).await;
            }
            Err(e) => set(&app, &job, "plan", |ev| {
                ev["summary"] = json!("Research plan ready");
                ev["research"]["error"] = json!(format!("The plan did not change: {e}"));
            }).await,
        }
    });
    Ok(())
}

/// Cancel a research before or while it runs (its card's Cancel or Stop): Gemini's chat for it is
/// deleted, which ends a running one on Google's side too.
#[tauri::command]
pub async fn research_cancel(app: AppHandle, webview: Webview, chat: String, reply: String, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _finish = FINISH.lock().await;
    find(&chat, &reply, &id, &OPEN)?;
    let ev = store::update_tool(&chat, &reply, |ev| ev["research"]["id"] == id.as_str()
        && ev["research"]["state"].as_str().is_some_and(|s| OPEN.contains(&s)), |ev| {
        ev["ok"] = json!(false);
        ev["summary"] = json!("Research cancelled");
        ev["research"]["state"] = json!("cancelled");
    })?;
    let job = Job::from_record(&chat, &reply, &ev["research"]);
    emit(&app, &job, ev);
    CANCEL_WAKE.notify_waiters();
    log::add("research: cancelled by the user".into());
    if !job.conversation.is_empty() { forget(&app, &job); }
    Ok(())
}

// Serialize cancellation with the final write, never with the network read.
static FINISH: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

fn forget(app: &AppHandle, job: &Job) {
    if let Some(id) = job.conversation.strip_prefix("c_").filter(|id| crate::binding::channel::is_hex_id(id)) {
        crate::notebooks::forget_research(app, &job.account, format!("/app/{id}"));
    }
}

/// Whether the research was cancelled (its card) since `job` was read.
fn cancelled(job: &Job) -> bool {
    store::chat(&job.chat).is_some_and(|c| c.messages.iter().filter(|m| m.id == job.reply).flat_map(|m| &m.tools)
        .any(|t| t["research"]["id"] == job.id.as_str() && t["research"]["state"] == "cancelled"))
}

/// What the next message in a chat tells Gemini about its researches that ended since the last
/// one: where each report is, or why there is none. Each is told once.
pub fn note_for(chat: &str) -> (Option<String>, Vec<String>) {
    let ended: Vec<(String, Value)> = store::chat_research(chat, &["done", "failed"]).into_iter()
        .filter(|(_, ev)| ev["research"]["told"] != true).collect();
    if ended.is_empty() { return Default::default(); }
    let mut lines = Vec::new();
    let mut ids = Vec::new();
    for (_, ev) in ended {
        let r = &ev["research"];
        let asked: String = r["question"].as_str().unwrap_or("").chars().take(120).collect();
        lines.push(match (r["state"].as_str(), ev["saved"].as_str()) {
            (Some("done"), Some(saved)) => format!("The deep research \"{asked}\" finished: its report is saved as {saved}. Read it with read_file when the user's message is about it."),
            _ => format!("The deep research \"{asked}\" ended without a report: {}", ev["summary"].as_str().unwrap_or("")),
        });
        if let Some(id) = r["id"].as_str() { ids.push(id.to_owned()); }
    }
    (Some(format!("(From the app: {})", lines.join(" "))), ids)
}

pub fn mark_noted(chat: &mut store::Chat, ids: &[String]) {
    if ids.is_empty() { return; }
    for t in chat.messages.iter_mut().flat_map(|m| &mut m.tools) {
        if ids.iter().any(|id| t["research"]["id"] == *id) { t["research"]["told"] = json!(true); }
    }
}

static CANCEL_WAKE: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Read the research chat every two minutes until the report is in, then save it and tell the user.
async fn watch(app: &AppHandle, mut job: Job, said: String) {
    if job.started_at == 0 { job.started_at = store::now(); }
    set(app, &job, "running", |ev| ev["summary"] = json!("Researching")).await;
    let mut shown = String::new();
    loop {
        let cancel_wake = CANCEL_WAKE.notified();
        tokio::pin!(cancel_wake);
        cancel_wake.as_mut().enable();
        if !step_saved(&job) || cancelled(&job) {
            if !cancelled(&job) {
                log::add("research: its reply is gone, so the research was dropped".into());
                forget(app, &job);
            }
            return;
        }
        tokio::select! {
            _ = tokio::time::sleep(EVERY) => {}
            _ = cancel_wake => {}
        }
        if !step_saved(&job) || cancelled(&job) {
            // The chat or reply is gone (deleted, undone or rewound) or the user cancelled, and with it
            // what the report was for. Cancel deleted Gemini's chat already.
            if !cancelled(&job) {
                log::add("research: its reply is gone, so the research was dropped".into());
                forget(app, &job);
            }
            return;
        }
        let elapsed = Duration::from_millis(store::now().saturating_sub(job.started_at));
        if crate::accounts::active_id(app) != job.account {
            if elapsed > LIMIT {
                return fail(app, &job, "The research was started on another Google account. Its report is in that account's Gemini chats.", false).await;
            }
            continue;
        }
        let read = hollow::fetch_research(app, &job.conversation, &job.research_reply).await;
        if cancelled(&job) { return; }
        match read {
            Ok(hollow::ResearchState::Ready { markdown, sources }) => return finish(app, &job, &markdown, &sources).await,
            Ok(hollow::ResearchState::Stopped(reason)) => {
                let why = if reason.trim().is_empty() { said } else { reason };
                let text = if why.is_empty() { "Gemini ended the research without a report.".to_string() }
                    else { format!("Gemini ended the research without a report. It said: {why}") };
                fail(app, &job, &text, true).await;
                forget(app, &job);
                return;
            }
            Ok(hollow::ResearchState::Working { progress, sites }) => {
                let now = progress_text(&progress, sites);
                if now != shown {
                    update(app, &job, |ev| ev["summary"] = json!(now)).await;
                    shown = now;
                }
            }
            Ok(hollow::ResearchState::Missing) => {}
            // A read can fail now and then (the engine restarting, the network); the next one may not.
            Err(e) => log::add(format!("research: read failed ({})", e.chars().take(80).collect::<String>())),
        }
        if elapsed > LIMIT {
            let text = if said.is_empty() { "The research was not finished after 75 minutes. It may still finish in your Gemini chats.".to_string() }
                else { format!("The research was not finished after 75 minutes. It may still finish in your Gemini chats. Gemini said when it started: {said}") };
            return fail(app, &job, &text, false).await;
        }
    }
}

/// Whether the job's step is still in its reply.
fn step_saved(job: &Job) -> bool {
    store::chat(&job.chat).is_some_and(|c| c.messages.iter().any(|m| m.role == "gemini" && m.id == job.reply
        && m.tools.iter().any(|t| t["research"]["id"] == job.id.as_str())))
}

/// The step's short text while Gemini works: its current step and how many sites it has read.
fn progress_text(progress: &str, sites: u64) -> String {
    let step = progress.trim().trim_end_matches('.').trim();
    let step = if step.is_empty() { "Researching" } else { step };
    match sites {
        0 => step.to_string(),
        1 => format!("{step}, 1 site read"),
        n => format!("{step}, {n} sites read"),
    }
}

/// The report with its sources listed under it, numbered as its "[cite: N]" marks.
fn report(markdown: &str, sources: &[(u64, String, String)]) -> String {
    let mut out = markdown.trim_end().to_string();
    // A URL with a space or angle bracket would break the link.
    let listed: Vec<_> = sources.iter().filter(|(_, url, _)| !url.contains(|c: char| c.is_whitespace() || c == '<' || c == '>')).collect();
    if !listed.is_empty() {
        out.push_str("\n\n## Sources\n\n");
        for (n, url, title) in listed {
            let title = title.trim();
            let title = if title.is_empty() { url.as_str() } else { title };
            let title = title.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]");
            out.push_str(&format!("{n}. [{title}](<{url}>)\n"));
        }
    }
    out.push('\n');
    out
}

async fn finish(app: &AppHandle, job: &Job, markdown: &str, sources: &[(u64, String, String)]) {
    let _finish = FINISH.lock().await;
    if cancelled(job) || !step_saved(job) { return; }
    if let Err(e) = check_root(job) {
        return fail(app, job, &format!("{e} The report is still in your Gemini chats."), false).await;
    }
    let text = report(markdown, sources);
    match crate::tools::save_report(job.chat.clone(), job.root.clone(), job.reply.clone(), &job.path, text.clone().into_bytes()).await {
        Ok(saved) => {
            let rel = saved["path"].as_str().unwrap_or(&job.path).to_string();
            let n = sources.len();
            log::add(format!("research: report saved, {} chars, {n} sources", text.len()));
            const CAP: usize = 8000;
            let chars = text.chars().count();
            let detail = if chars > CAP { format!("{}\n[... {} more characters]", text.chars().take(CAP).collect::<String>(), chars - CAP) } else { text };
            set(app, job, "done", |ev| {
                ev["ok"] = json!(true);
                ev["summary"] = json!(format!("Report saved, {n} source{}", if n == 1 { "" } else { "s" }));
                ev["saved"] = json!(rel);
                ev["detail"] = json!(detail);
                ev["research"]["sources"] = json!(n);
            }).await;
            if find(&job.chat, &job.reply, &job.id, &["done"]).is_err() { return; }
            forget(app, job);
            notifications::show(app, &job.chat, notifications::Event::Research(true));
        }
        // Gemini's copy stays, so the report is not lost.
        Err(e) => fail(app, job, &format!("The report could not be saved ({e}). It is still in your Gemini chats."), false).await,
    }
}

/// End the job with `text` on its step. `gone`: Gemini's research chat was deleted.
async fn fail(app: &AppHandle, job: &Job, text: &str, gone: bool) {
    log::add(format!("research: ended without a report{}", if gone { "" } else { ", its chat kept" }));
    set(app, job, "failed", |ev| {
        ev["ok"] = json!(false);
        ev["summary"] = json!(text);
    }).await;
    notifications::show(app, &job.chat, notifications::Event::Research(false));
}

/// Gemini's research chat was deleted with the step's own chat (chat/bin.rs): an open research has ended,
/// and nothing of it can go on.
pub(crate) fn conversation_gone(ev: &mut Value) {
    if !ev["research"].is_object() { return; }
    if ev["research"]["state"].as_str().is_none_or(|s| OPEN.contains(&s)) {
        ev["ok"] = json!(false);
        ev["summary"] = json!("Research cancelled");
        ev["research"]["state"] = json!("cancelled");
    }
    if let Some(r) = ev["research"].as_object_mut() {
        for field in ["conversation", "reply", "token", "account"] { r.remove(field); }
    }
}

/// Keep internal continuation and workspace data out of card events and chat_get.
pub(crate) fn expose(ev: &mut Value) {
    if let Some(r) = ev.get_mut("research").and_then(Value::as_object_mut) {
        r.retain(|k, _| matches!(k.as_str(), "id" | "state" | "path" | "question" | "files" | "plan" |
            "eta" | "changes" | "error" | "sources"));
    }
}

fn emit(app: &AppHandle, job: &Job, mut ev: Value) {
    expose(&mut ev);
    let _ = app.emit_to("main", "chat-tool-updated", json!({ "chat": job.chat, "reply": job.reply, "tool": ev }));
}

/// Move the job's saved step to `state` with the job's record, and change the rest of it.
async fn set(app: &AppHandle, job: &Job, state: &str, change: impl Fn(&mut Value)) {
    let record = job.record(state);
    update(app, job, |ev| {
        // Keep what only the step has (the error line, told), then the job's own fields.
        let mut r = record.clone();
        if let (Some(r), Some(old)) = (r.as_object_mut(), ev["research"].as_object()) {
            for (k, v) in old { r.entry(k.clone()).or_insert_with(|| v.clone()); }
        }
        ev["research"] = r;
        change(ev);
    }).await;
}

/// Change the job's saved step and show the change. The call saves the step only after it
/// answers, so a change that comes first waits for it a little. A cancelled research's step stays
/// as the user left it.
async fn update(app: &AppHandle, job: &Job, change: impl Fn(&mut Value)) {
    for _ in 0..10 {
        let mut skipped = false;
        let found = store::update_tool(&job.chat, &job.reply, |ev| ev["research"]["id"] == job.id.as_str(), |ev| {
            if ev["research"]["state"] == "cancelled" { skipped = true; } else { change(ev); }
        });
        match found {
            Ok(_) if skipped => return,
            Ok(ev) => {
                emit(app, job, ev);
                return;
            }
            Err(_) if !store::chat_exists(&job.chat) => return,
            Err(_) => tokio::time::sleep(Duration::from_secs(3)).await,
        }
    }
    log::add("research: its step was not found in the reply".into());
}

/// Read the plan's conversation before offering Start again. An unavailable read proves nothing.
async fn recover_start(app: &AppHandle, mut job: Job, message: &str) {
    let since = Instant::now();
    loop {
        if cancelled(&job) || !step_saved(&job) { return; }
        let profile = crate::accounts::PROFILE_OPERATION.read().await;
        if crate::accounts::active_id(app) == job.account {
            let read = hollow::research_start_reply(app, &job.conversation, &job.research_reply).await;
            drop(profile);
            if cancelled(&job) || !step_saved(&job) { return; }
            match read {
                Ok(Some(reply)) => {
                    job.research_reply = reply;
                    job.token.clear();
                    job.turn += 1;
                    return watch(app, job, String::new()).await;
                }
                Ok(None) => return set(app, &job, "plan", |ev| {
                    ev["summary"] = json!("Research plan ready");
                    ev["research"]["error"] = json!(message);
                }).await,
                Err(_) => log::add("research: start not yet confirmed".into()),
            }
        } else {
            drop(profile);
        }
        if since.elapsed() >= LIMIT {
            return fail(app, &job, "Could not confirm whether the research started. Check your Gemini chats.", false).await;
        }
        tokio::time::sleep(EVERY).await;
    }
}

/// Go on with the researches the app was closed during.
pub fn resume(app: &AppHandle) {
    for (chat, reply, ev) in store::research_steps(&["planning", "changing", "starting", "running"]) {
        let job = Job::from_record(&chat, &reply, &ev["research"]);
        let state = ev["research"]["state"].as_str().unwrap_or("").to_string();
        let Some(claim) = Claim::take(&chat) else { continue };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _claim = claim;
            let again = |what: &str| format!("The app closed while {what}.");
            match state.as_str() {
                "running" if !job.conversation.is_empty() && !job.research_reply.is_empty() => {
                    log::add("research: going on after a restart".into());
                    watch(&app, job, String::new()).await;
                }
                "planning" if job.plan.is_empty() => fail(&app, &job, &again("Gemini wrote the research plan"), false).await,
                "changing" | "planning" => set(&app, &job, "plan", |ev| {
                    ev["summary"] = json!("Research plan ready");
                    ev["research"]["error"] = json!(again("the plan was changing"));
                }).await,
                "starting" if job.plan.is_empty() || job.conversation.is_empty() || job.research_reply.is_empty() =>
                    fail(&app, &job, "The app closed before the research start was confirmed. Check your Gemini chats.", false).await,
                "starting" => recover_start(&app, job, "The app closed before the research started. Start it again.").await,
                _ => fail(&app, &job, &again("the research was starting"), false).await,
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_lists_sources_by_mark() {
        let sources = vec![
            (1, "https://crates.io/crates/rusqlite".to_string(), "rusqlite - crates.io".to_string()),
            (2, "https://example.com/a b".to_string(), "Broken".to_string()),
            (3, "https://docs.rs/x".to_string(), "".to_string()),
            (4, "https://example.com/[x]".to_string(), "A [bracketed] title".to_string()),
        ];
        let text = report("# Title\n\nBody [cite: 1].\n\n", &sources);
        assert_eq!(text, "# Title\n\nBody [cite: 1].\n\n## Sources\n\n1. [rusqlite - crates.io](<https://crates.io/crates/rusqlite>)\n\
            3. [https://docs.rs/x](<https://docs.rs/x>)\n4. [A \\[bracketed\\] title](<https://example.com/[x]>)\n\n");
        assert_eq!(report("# Only\n", &[]), "# Only\n");
    }

    #[test]
    fn progress_reads_as_a_step() {
        assert_eq!(progress_text("Researching websites...", 12), "Researching websites, 12 sites read");
        assert_eq!(progress_text("", 1), "Researching, 1 site read");
        assert_eq!(progress_text(" Analyzing results. ", 0), "Analyzing results");
    }

    #[test]
    fn a_saved_record_gives_back_the_whole_job() {
        let job = Job {
            id: "j1".into(), chat: "c".into(), reply: "r".into(), root: PathBuf::from("C:\\p"), path: "docs/x.md".into(),
            account: "a".into(), question: "Compare A and B for our CLI".into(), files: vec!["notes.md".into()],
            plan: "(1) Find A".into(), eta: "Ready in a few mins".into(), changes: vec!["skip pricing".into()], conversation: "c_1".into(),
            research_reply: "r_1".into(), token: "t".into(), turn: 2, started_at: 1234,
        };
        let back = Job::from_record("c", "r", &job.record("plan"));
        assert_eq!(back.record("plan"), job.record("plan"));
        assert_eq!(job.record("plan")["state"], "plan");
        let mut event = json!({ "research": job.record("plan") });
        expose(&mut event);
        assert_eq!(event["research"]["plan"], job.plan);
        for field in ["token", "conversation", "root", "account", "reply"] {
            assert!(event["research"].get(field).is_none());
        }
    }

    #[test]
    fn the_next_message_tells_gemini_once_where_the_report_is() {
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let project = store::add_project(crate::browse::display_path(&root.canonicalize().unwrap())).id;
        let asked = |text: &str| {
            let user = store::Message { role: "user".into(), text: text.into(), ..Default::default() };
            let reply = store::Message { role: "gemini".into(), id: store::new_id(), ..Default::default() };
            let chat = store::start_turn(None, &[], None, &project, "", [user, reply], None).unwrap();
            let reply = store::chat(&chat).unwrap().messages.last().unwrap().id.clone();
            (chat, reply)
        };
        let (chat, reply) = asked(&format!("{COMMAND} and save its report as a new Markdown file:\n\nCompare A and B"));
        let (other, other_reply) = asked("Can you do a deep research on C?");
        assert!(asked_by_command(&chat, &reply), "the /deepresearch instruction waits for the user");
        assert!(!asked_by_command(&other, &other_reply), "plain words start at once outside Ask first");
        assert_eq!(note_for(&chat).0, None);
        store::add_tool(&chat, &reply, json!({ "name": "deep_research", "saved": "docs/research/a-b.md", "summary": "Report saved, 3 sources",
            "research": { "id": "j1", "state": "done", "question": "Compare A and B" } }), 0).unwrap();
        store::add_tool(&other, &other_reply, json!({ "name": "deep_research", "summary": "Research plan ready",
            "research": { "id": "j2", "state": "plan", "question": "C" } }), 0).unwrap();
        let (note, ids) = note_for(&chat);
        let note = note.unwrap();
        assert_eq!(note_for(&chat).0.as_ref(), Some(&note), "a failed send must not consume the note");
        store::update_chat_atomic(&chat, |c| { mark_noted(c, &ids); Ok(()) }).unwrap();
        assert!(note.contains("\"Compare A and B\" finished") && note.contains("docs/research/a-b.md") && note.contains("read_file"), "{note}");
        assert_eq!(note_for(&chat).0, None, "told once");
        assert_eq!(note_for(&other).0, None, "a waiting plan is not news");
        let job = Job { chat: other.clone(), root: root.canonicalize().unwrap(), ..Default::default() };
        check_root(&job).unwrap();
        let moved = Job { root: dir.path().to_owned(), ..job };
        assert!(check_root(&moved).is_err());
        store::update_tool(&other, &other_reply, |_| true, |t| t["research"]["conversation"] = json!("c_abc12345")).unwrap();
        assert_eq!(store::conversations(|c| c.id == other), ["/app/abc12345"]);
        let app = crate::gemini::sim::app();
        let mut plan = find(&other, &other_reply, "j2", &["plan"]).unwrap();
        plan.account = "original".into();
        forget(&app, &plan);
        let queue: Value = serde_json::from_slice(&std::fs::read(dir.path().join("notebooks.json")).unwrap()).unwrap();
        assert_eq!(queue["delete"], json!({ "original": ["/app/abc12345"] }));
        store::update_tool(&other, &other_reply, |_| true, |t| t["research"]["state"] = json!("cancelled")).unwrap();
        assert!(begin(&app, &plan, "starting", "Starting").is_err());
        assert!(cancelled(&plan));
    }

    #[test]
    fn files_are_a_short_list_of_paths() {
        assert_eq!(files_arg(&json!({})).unwrap(), Vec::<String>::new());
        assert_eq!(files_arg(&json!({ "files": [" notes.md ", "docs/a.pdf"] })).unwrap(), ["notes.md", "docs/a.pdf"]);
        assert!(files_arg(&json!({ "files": "notes.md" })).is_err());
        assert!(files_arg(&json!({ "files": [""] })).is_err());
        assert!(files_arg(&json!({ "files": vec!["a.md"; MAX_FILES + 1] })).is_err());
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // The simulator and store are process-wide.
    async fn an_interrupted_start_reads_the_plan_before_offering_another_start() {
        use crate::gemini::sim;
        let _scenario = sim::SCENARIO.lock().await;
        let _store = store::TEST_STORE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let dir = crate::test_dir::test_dir();
        store::load(dir.path().join("chats.json")).unwrap();
        let app = sim::app();
        let sim = sim::Sim::install(vec![]);
        let project = store::add_project(crate::browse::display_path(dir.path())).id;
        let reply = store::Message { role: "gemini".into(), id: "reply".into(), ..Default::default() };
        let chat = store::start_turn(None, &[], None, &project, "", [Default::default(), reply], None).unwrap();
        let job = Job { chat, reply: "reply".into(), id: "job".into(), account: crate::accounts::active_id(&app),
            plan: "Read".into(), conversation: "c_12345678".into(), research_reply: "r_12345678".into(), turn: 2, ..Default::default() };
        store::add_tool(&job.chat, &job.reply, json!({ "name": "deep_research", "research": job.record("starting") }), 0).unwrap();
        recover_start(&app, job.clone(), "Start again").await;
        let plan = find(&job.chat, &job.reply, &job.id, &["plan"]).unwrap();
        assert_eq!(plan.research_reply, job.research_reply);

        begin(&app, &plan, "starting", "Starting").unwrap();
        sim.set_research_start("r_abcdef12");
        // Drop the watcher as soon as its running state reaches disk.
        tokio::select! {
            _ = recover_start(&app, plan, "Start again") => panic!("the watcher ended"),
            _ = async {
                while store::research_steps(&["running"]).is_empty() { tokio::task::yield_now().await; }
            } => {}
            _ = tokio::time::sleep(Duration::from_secs(5)) => panic!("no running research"),
        }
        let running = find(&job.chat, &job.reply, &job.id, &["running"]).unwrap();
        assert_eq!(running.research_reply, "r_abcdef12");
        assert!(running.started_at > 0);
        assert_eq!(running.turn, 3);
        assert!(sim.sends().is_empty());
    }
}

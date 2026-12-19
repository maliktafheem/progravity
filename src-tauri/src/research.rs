//! deep_research: Gemini web's Deep research tool, which reads the web for 5 to 60 minutes on
//! Google's side and writes a sourced report (live 2026-12-19, docs/research/gemini-ideas-2026-12-19.md).
//! A tool call cannot wait that long, so the call starts it (the plan turn, then the Start research
//! turn, in a chat of its own) and returns; a job reads the chat every two minutes, saves the report as a
//! new project file for the reply that asked, and tells the user. The job's state lives in that
//! reply's saved step, so a run the app was closed during goes on at the next start.
use crate::{chat::{self, Admit}, gemini::hollow, log, notifications, store};
use serde_json::{json, Value};
use std::{path::PathBuf, sync::{atomic::{AtomicBool, Ordering}, Arc, Mutex}, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter};

/// How often the job reads the research chat. Each read is one request to Google and wakes the
/// engine page for a moment, and a run takes 5 to 60 minutes.
const EVERY: Duration = Duration::from_secs(120);
/// How long the job reads before it gives up (Gemini says a run can take up to an hour).
const LIMIT: Duration = Duration::from_secs(75 * 60);

/// Chats with a research running: one at a time per chat.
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

/// One research: where its step is saved and where its report goes.
struct Job {
    id: String,
    chat: String,
    reply: String,
    root: PathBuf,
    path: String,
    account: String,
    conversation: String,
    research_reply: String,
}

impl Job {
    /// The saved step's `research` record, from which a later start resumes the job.
    fn record(&self, state: &str) -> Value {
        json!({ "id": self.id, "state": state, "path": self.path, "root": self.root, "account": self.account,
                "conversation": self.conversation, "reply": self.research_reply })
    }
}

pub async fn call(a: &Admit, args: &Value) -> Result<Value, String> {
    if a.dest.worker.is_some() { return Err("deep_research runs only in the main chat. Return the question to the parent.".into()); }
    let question = args["question"].as_str().map(str::trim).filter(|q| !q.is_empty())
        .ok_or("question is missing. Say what to research.")?.to_string();
    let asked = args["path"].as_str().map(str::trim).filter(|p| !p.is_empty())
        .ok_or("path is missing. Give a project-relative Markdown file for the report, such as docs/research/topic.md.")?;
    // Where the report would go now, so a bad path fails before Google's research starts.
    let checked = crate::tools::save_report(a.dest.chat.clone(), a.project.clone(), a.dest.msg.clone(), asked, vec![]).await?;
    let path = checked["path"].as_str().ok_or("path is not valid.")?.to_string();
    let claim = Claim::take(&a.dest.chat).ok_or("A deep research is already running for this chat. The app tells the user when its report is in.")?;
    let app = chat::app().ok_or("The Gemini engine is not initialized.")?;
    let lent = chat::lend_page().ok_or("All extra Gemini pages are busy. Try again when a page is free.")?;
    let mut job = Job {
        id: crate::server::random_token(), chat: a.dest.chat.clone(), reply: a.dest.msg.clone(), root: a.project.clone(),
        path: path.clone(), account: crate::accounts::active_id(&app), conversation: String::new(), research_reply: String::new(),
    };
    let result = json!({
        "started": true, "path": path, "summary": "Research started", "research": job.record("starting"),
        "note": format!("Deep research started. It runs for 5 to 60 minutes on Google's side. The app saves the report as {path} (a -2 sibling if that name is taken by then) and tells the user when it is in. Do not wait for it or call deep_research again for this question; tell the user it has started."),
    });
    let cancelled = Arc::new(AtomicBool::new(false));
    let (started, answer) = tokio::sync::oneshot::channel();
    let stop = cancelled.clone();
    tauri::async_runtime::spawn(async move {
        let _claim = claim;
        let t0 = Instant::now();
        let begun = {
            let _keep_lent = lent;
            begin(&app, &question, &mut job, &stop).await
        };
        match begun {
            // Stopped while it started: Gemini's chat is not needed.
            Ok(_) if stop.load(Ordering::SeqCst) => crate::vision::forget(&app, &job.conversation, "research").await,
            Ok(said) => {
                let _ = started.send(Ok(()));
                log::add(format!("research: started in {} ms", t0.elapsed().as_millis()));
                watch(&app, job, said).await;
            }
            Err(e) => {
                // The call may have answered already (its deadline), so its step says how it ended.
                if started.send(Err(e.clone())).is_err() && !stop.load(Ordering::SeqCst) { fail(&app, &job, &e, false).await; }
            }
        }
    });
    let end = a.deadline.checked_sub(Duration::from_secs(2)).unwrap_or(a.deadline);
    tokio::select! {
        biased;
        _ = chat::wait_for_stop(a.dest.turn) => {
            cancelled.store(true, Ordering::SeqCst);
            Err(chat::STOPPED.into())
        }
        r = answer => match r {
            Ok(Ok(())) => Ok(result),
            Ok(Err(e)) => Err(e),
            Err(_) => Err("The research could not start.".into()),
        },
        // Still starting: the job goes on and its step says how it went.
        _ = tokio::time::sleep_until(end.into()) => Ok(result),
    }
}

/// The plan turn, then the Start research turn, in a saved chat of its own. Gemini's reply to the
/// second, for a failure message later.
async fn begin(app: &AppHandle, question: &str, job: &mut Job, stop: &AtomicBool) -> Result<String, String> {
    use hollow::HollowTurnRequest;
    let live = || if stop.load(Ordering::SeqCst) { Err(chat::STOPPED.to_string()) } else { Ok(()) };
    live()?;
    let catalog = hollow::models(app).await?;
    let (model_hex_id, mode, think) = crate::gemini::protocol::look_model_choice(&catalog)?;
    let plan = HollowTurnRequest {
        prompt: question.to_string(), model_hex_id: model_hex_id.clone(), mode, think, media_tool: 4,
        timeout_secs: Some(180), ..Default::default()
    };
    let first = hollow::run_turn_streaming(app, plan, None, |_| {}, || stop.load(Ordering::SeqCst)).await?;
    let Some(conversation) = first.conversation_id.clone() else {
        crate::vision::check_reply(&first)?;
        return Err("Gemini opened no chat for the research.".into());
    };
    job.conversation = conversation.clone();
    let second = async {
        crate::vision::check_reply(&first)?;
        live()?;
        let go = HollowTurnRequest {
            prompt: "Start research".into(), model_hex_id, mode, think, media_tool: 5,
            conversation_id: Some(conversation.clone()), continuation_token: first.continuation_token.clone(),
            parent_response_id: first.reply_id.clone(), turn_index: 1, timeout_secs: Some(180), ..Default::default()
        };
        let res = hollow::run_turn_streaming(app, go, None, |_| {}, || stop.load(Ordering::SeqCst)).await?;
        crate::vision::check_reply(&res)?;
        hollow::append_hollow_log(&format!("research: plan {} chars, start {} chars", first.text.len(), res.text.len()));
        res.reply_id.clone().ok_or_else(|| "Gemini did not start the research.".to_string()).map(|reply| (reply, res.text))
    }.await;
    match second {
        Ok((reply, said)) => {
            job.research_reply = reply;
            Ok(said.trim().chars().take(400).collect())
        }
        Err(e) => {
            crate::vision::forget(app, &conversation, "research").await;
            Err(e)
        }
    }
}

/// Read the research chat every two minutes until the report is in, then save it and tell the user.
async fn watch(app: &AppHandle, job: Job, said: String) {
    update(app, &job, |ev| ev["research"] = job.record("running")).await;
    let t0 = Instant::now();
    let mut shown = String::new();
    loop {
        tokio::time::sleep(EVERY).await;
        if !step_saved(&job) {
            // The chat or reply is gone (deleted, undone or rewound), and with it what the report was for.
            log::add("research: its reply is gone, so the research was dropped".into());
            crate::vision::forget(app, &job.conversation, "research").await;
            return;
        }
        let elapsed = t0.elapsed();
        if crate::accounts::active_id(app) != job.account {
            if elapsed > LIMIT {
                return fail(app, &job, "The research was started on another Google account. Its report is in that account's Gemini chats.", false).await;
            }
            continue;
        }
        match hollow::fetch_research(app, &job.conversation, &job.research_reply).await {
            Ok(hollow::ResearchState::Ready { markdown, sources }) => return finish(app, &job, &markdown, &sources).await,
            Ok(hollow::ResearchState::Stopped(reason)) => {
                let why = if reason.trim().is_empty() { said } else { reason };
                let text = if why.is_empty() { "Gemini ended the research without a report.".to_string() }
                    else { format!("Gemini ended the research without a report. It said: {why}") };
                crate::vision::forget(app, &job.conversation, "research").await;
                return fail(app, &job, &text, true).await;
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
    let text = report(markdown, sources);
    match crate::tools::save_report(job.chat.clone(), job.root.clone(), job.reply.clone(), &job.path, text.clone().into_bytes()).await {
        Ok(saved) => {
            let rel = saved["path"].as_str().unwrap_or(&job.path).to_string();
            let n = sources.len();
            log::add(format!("research: report saved, {} chars, {n} sources", text.len()));
            const CAP: usize = 8000;
            let chars = text.chars().count();
            let detail = if chars > CAP { format!("{}\n[... {} more characters]", text.chars().take(CAP).collect::<String>(), chars - CAP) } else { text };
            update(app, job, |ev| {
                ev["ok"] = json!(true);
                ev["summary"] = json!(format!("Report saved, {n} source{}", if n == 1 { "" } else { "s" }));
                ev["saved"] = json!(rel);
                ev["detail"] = json!(detail);
                ev["research"] = job.record("done");
            }).await;
            crate::vision::forget(app, &job.conversation, "research").await;
            notifications::show(app, &job.chat, notifications::Event::Research(true));
        }
        // Gemini's copy stays, so the report is not lost.
        Err(e) => fail(app, job, &format!("The report could not be saved ({e}). It is still in your Gemini chats."), false).await,
    }
}

/// End the job with `text` on its step. `gone`: Gemini's research chat was deleted.
async fn fail(app: &AppHandle, job: &Job, text: &str, gone: bool) {
    log::add(format!("research: ended without a report{}", if gone { "" } else { ", its chat kept" }));
    update(app, job, |ev| {
        ev["ok"] = json!(false);
        ev["summary"] = json!(text);
        ev["research"] = job.record("failed");
    }).await;
    notifications::show(app, &job.chat, notifications::Event::Research(false));
}

/// Change the job's saved step and show the change. The call saves the step only after it
/// answers, so a change that comes first waits for it a little.
async fn update(app: &AppHandle, job: &Job, change: impl Fn(&mut Value)) {
    for _ in 0..10 {
        let found = store::update_tool(&job.chat, &job.reply, |ev| ev["research"]["id"] == job.id.as_str(), &change);
        match found {
            Ok(ev) => {
                let _ = app.emit_to("main", "chat-tool-updated", json!({ "chat": job.chat, "reply": job.reply, "tool": ev }));
                return;
            }
            Err(_) if store::chat(&job.chat).is_none() => return,
            Err(_) => tokio::time::sleep(Duration::from_secs(3)).await,
        }
    }
    log::add("research: its step was not found in the reply".into());
}

/// Go on with the research the app was closed during.
pub fn resume(app: &AppHandle) {
    for (chat, reply, ev) in store::running_research() {
        let r = &ev["research"];
        let text = |k: &str| r[k].as_str().unwrap_or("").to_string();
        let job = Job {
            id: text("id"), chat: chat.clone(), reply, root: PathBuf::from(text("root")), path: text("path"),
            account: text("account"), conversation: text("conversation"), research_reply: text("reply"),
        };
        let Some(claim) = Claim::take(&chat) else { continue };
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            let _claim = claim;
            if job.conversation.is_empty() || job.research_reply.is_empty() {
                return fail(&app, &job, "The app closed while the research was starting.", false).await;
            }
            log::add("research: going on after a restart".into());
            watch(&app, job, String::new()).await;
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
}

//! `run_script`: Gemini writes a short JavaScript that calls its other tools, many in one step. A reply of Gemini's
//! ends after about ten rounds of tool calls, and a script is one round however many calls it makes. The script runs in
//! an engine that can do nothing itself (script/engine.rs). Each call it asks for goes the way of a call of Gemini's own:
//! the chat's mode, rules, hooks, approval cards, Undo and the record of steps, for the reply that started the script
//! and for no other (server.rs `nested`).
use crate::{binding::Caller, chat::{Admit, Dest}, gemini::Page};
use engine::{Answer, Said, Start};
use serde_json::{json, Map, Value};
use std::{io::{BufRead, BufReader, Read, Write}, sync::{Arc, Mutex}, time::Duration};
#[cfg(test)]
use std::time::Instant;
use tokio::{sync::{mpsc, watch, Notify, Semaphore}, task::JoinSet};

pub(crate) mod engine;

pub(crate) const TOOL: &str = "run_script";
/// From its start to its end, questions to the user included.
const LIFE: Duration = Duration::from_secs(600);
const CALLS: usize = 200;
const AT_ONCE: usize = 4;
/// What Gemini gets of a value and of the printed text, in characters each. The longest result of a tool is about as long.
const TEXT: usize = 60_000;
/// A line of the engine: a value it returns, or the arguments of a call.
const LINE: u64 = 32 * 1024 * 1024;
const CODE: usize = 40_000;

/// Gemini waits about a minute for a call, so an answer goes out this long before the call's own end.
const EARLY: Duration = Duration::from_secs(5);
#[cfg(test)]
static SHORT: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// A call that asks for a script comes back almost at once, while this is held.
#[cfg(test)]
pub(crate) fn short_wait() -> impl Drop {
    struct Short;
    impl Drop for Short { fn drop(&mut self) { SHORT.store(false, std::sync::atomic::Ordering::SeqCst); } }
    SHORT.store(true, std::sync::atomic::Ordering::SeqCst);
    Short
}

/// The tools a script may call. The others are meant for the user, cost usage, or start work of their own.
const TOOLS: [&str; 17] = ["list_files", "read_file", "read_many_files", "glob", "grep_search", "recall", "edit_file", "write_file", "exec_command", "write_stdin",
    "run_action", "list_actions", "web_fetch", "list_context_folders", "use_skill", "mcp_list_tools", "mcp_call"];

struct Script {
    id: String,
    turn: u64,
    /// What it does now, and at the end what came of it.
    state: watch::Sender<State>,
    stop: Notify,
}

#[derive(Clone, Default)]
struct State { calls: usize, failed: Vec<String>, now: String, end: Option<Result<Value, String>> }

/// The scripts of running replies, one for each at most.
static SCRIPTS: Mutex<Vec<Arc<Script>>> = Mutex::new(Vec::new());

/// Whether a script of this turn still makes calls.
pub(crate) fn runs(turn: u64) -> bool { of(turn).is_some() }

fn of(turn: u64) -> Option<Arc<Script>> { SCRIPTS.lock().unwrap().iter().find(|s| s.turn == turn).cloned() }

/// Who asks: the reply that started the script, and the way its calls came.
#[derive(Clone)]
struct From { caller: Caller, page: Page, dest: Dest, script: String }

pub(crate) async fn call(a: Admit, caller: Caller, page: Page, args: &Value) -> Result<Value, String> {
    let turn = a.dest.turn;
    let script = match (args["code"].as_str().filter(|c| !c.trim().is_empty()), args["script"].as_str()) {
        (Some(_), Some(_)) => return Err("Give either code for a new script, or script to hear of the running one.".into()),
        (None, None) => return Err("code is missing: the JavaScript to run.".into()),
        (None, Some(id)) => {
            let script = of(turn).filter(|s| s.id == id).ok_or_else(|| format!("No script {} runs in this reply. Start a new one with code.", crate::shell::one_line(&a.project, id, 20)))?;
            if args["stop"] == true { script.stop.notify_one(); }
            script
        }
        (Some(code), None) if code.chars().count() > CODE => return Err(format!("A script has at most {CODE} characters. Put long texts into files with write_file.")),
        (Some(code), None) => {
            let script = Arc::new(Script { id: crate::store::new_id(), turn, state: watch::Sender::default(), stop: Notify::new() });
            {
                let mut all = SCRIPTS.lock().unwrap();
                if let Some(other) = all.iter().find(|s| s.turn == turn) {
                    return Err(format!("Script {} still runs in this reply. Call run_script with script: \"{}\" to wait for it, or with stop: true as well to end it.", other.id, other.id));
                }
                all.push(script.clone());
            }
            let from = From { caller, page, dest: a.dest.clone(), script: script.id.clone() };
            let start = Start { code: code.to_owned(), names: TOOLS.map(str::to_owned).to_vec() };
            tokio::spawn(run(script.clone(), from, start));
            script
        }
    };
    let mut state = script.state.subscribe();
    let until = a.deadline - EARLY;
    #[cfg(test)]
    let until = if SHORT.load(std::sync::atomic::Ordering::SeqCst) { Instant::now() + Duration::from_millis(300) } else { until };
    let ended = tokio::time::timeout_at(until.into(), state.wait_for(|s| s.end.is_some())).await.is_ok();
    let State { calls, failed, now, end } = state.borrow().clone();
    if !ended {
        return Ok(json!({ "script": script.id, "running": true, "calls": calls, "now": now,
            "note": "Call run_script with script set to this id to wait for the rest. The script ends when your reply ends." }));
    }
    // An error goes back as a result too, so that its step knows which calls were the script's.
    let mut told = end.unwrap_or_else(|| Err("The script ended without a result.".into())).unwrap_or_else(|e| json!({ "error": e }));
    (told["script"], told["calls"]) = (json!(script.id), json!(calls));
    // A call the script did not look at can have failed too.
    if !failed.is_empty() && told["error"].is_null() { told["failed_calls"] = json!(failed.iter().take(10).collect::<Vec<_>>()); }
    Ok(told)
}

/// What the step shows: what it printed and what it came to, or its error.
pub(crate) fn detail(told: &Value) -> Option<Value> {
    let value = match &told["value"] { Value::Null => String::new(), Value::String(text) => text.clone(), other => serde_json::to_string_pretty(other).unwrap_or_default() };
    let text = [told["error"].as_str(), told["output"].as_str(), Some(&value)].into_iter().flatten().filter(|t| !t.is_empty()).map(str::trim_end).collect::<Vec<_>>().join("\n");
    (!text.is_empty()).then(|| json!(text))
}

/// The engine's process, or a thread in tests.
struct Engine { input: mpsc::Sender<Vec<u8>>, said: mpsc::Receiver<Said>, _job: Option<Arc<crate::shell::ProtocolJob>> }

impl Engine {
    #[cfg(not(test))]
    fn open() -> Result<Self, String> {
        let program = std::env::current_exe().map_err(|e| e.to_string())?;
        let child = crate::shell::spawn_protocol(&program, &[engine::ARGUMENT.into()], &std::env::temp_dir(), &Default::default())?;
        let mut stderr = child.stderr;
        tokio::task::spawn_blocking(move || std::io::copy(&mut stderr, &mut std::io::sink()));
        Ok(Self::over(Box::new(child.input), child.stdout, Some(child.job)))
    }

    #[cfg(test)]
    fn open() -> Result<Self, String> {
        let (from_app, to_script) = std::io::pipe().unwrap();
        let (from_script, to_app) = std::io::pipe().unwrap();
        std::thread::spawn(move || engine::run(BufReader::new(from_app), to_app));
        Ok(Self::over(Box::new(to_script), from_script, None))
    }

    fn over(input: Box<dyn Write + Send>, output: impl Read + Send + 'static, job: Option<Arc<crate::shell::ProtocolJob>>) -> Self {
        let (send, said) = mpsc::channel(1);
        tokio::task::spawn_blocking(move || {
            let mut output = BufReader::new(output);
            loop {
                let mut line = Vec::new();
                if (&mut output).take(LINE).read_until(b'\n', &mut line).is_err() || !line.ends_with(b"\n") { return; }
                let Ok(said) = serde_json::from_slice(&line) else { return };
                if send.blocking_send(said).is_err() { return; }
            }
        });
        // The engine can fill stdout with calls before reading a single reply.
        // Bound the queue too: a script may keep issuing calls past the cap.
        let (send, mut lines) = mpsc::channel::<Vec<u8>>(CALLS * 3);
        tokio::task::spawn_blocking(move || {
            let mut input = input;
            while let Some(line) = lines.blocking_recv() {
                if input.write_all(&line).and_then(|()| input.flush()).is_err() { break; }
            }
        });
        Self { input: send, said, _job: job }
    }

    fn send(&self, value: &impl serde::Serialize) -> Result<(), String> {
        let mut line = serde_json::to_vec(value).map_err(|e| e.to_string())?;
        line.push(b'\n');
        self.input.try_send(line).map_err(|e| match e {
            mpsc::error::TrySendError::Full(_) => format!("Too many pending answers. A script makes at most {CALLS} calls."),
            mpsc::error::TrySendError::Closed(_) => GONE.into(),
        })
    }
}

const GONE: &str = "The script ended early. It may have used too much memory. Do less in one script, or keep less of what the tools return.";

/// The script from its start to its end. It leaves the list before the end is told, so that the next one can start.
async fn run(script: Arc<Script>, from: From, start: Start) {
    let end = drive(&script, &from, start).await;
    SCRIPTS.lock().unwrap().retain(|s| !Arc::ptr_eq(s, &script));
    script.state.send_modify(|s| { s.now.clear(); s.end = Some(end); });
}

async fn drive(script: &Arc<Script>, from: &From, start: Start) -> Result<Value, String> {
    let mut engine = Engine::open()?;
    engine.send(&start)?;
    let until = tokio::time::Instant::now() + LIFE;
    // What Gemini has to know of a step whose result only the script saw.
    let mut news = News::default();
    let (mut running, few) = (JoinSet::new(), Arc::new(Semaphore::new(AT_ONCE)));
    let mut dispatched: usize = 0;
    let mut stopped_early = false;
    let end = loop {
        tokio::select! {
            biased;
            () = crate::chat::wait_for_stop(script.turn) => { stopped_early = true; break Err(crate::chat::STOPPED.to_owned()); }
            () = script.stop.notified() => { stopped_early = true; break Err("The script was stopped, as you asked.".into()); }
            () = tokio::time::sleep_until(until) => { stopped_early = true; break Err("The script ran longer than 10 minutes and was ended.".into()); }
            Some(answer) = running.join_next() => {
                let Ok((id, mut result)) = answer else { break Err(GONE.into()) };
                news.take_from(&mut result);
                if let Err(e) = engine.send(&Answer { id, result }) { break Err(e); }
            }
            said = engine.said.recv() => match said {
                Some(Said::Call { id, name, args }) => {
                    // Enforce host-side allowlist and call cap BEFORE spawning any task.
                    if !TOOLS.contains(&name.as_str()) {
                        let result = Err(format!("{name} is not available in scripts."));
                        if let Err(e) = engine.send(&Answer { id, result }) { break Err(e); }
                        continue;
                    }
                    if dispatched >= CALLS {
                        let result = Err(format!("A script makes at most {CALLS} calls."));
                        if let Err(e) = engine.send(&Answer { id, result }) { break Err(e); }
                        continue;
                    }
                    dispatched += 1;
                    let (script, from, few) = (script.clone(), from.clone(), few.clone());
                    running.spawn(async move {
                        let Ok(_place) = few.acquire_owned().await else { return (id, Err(GONE.into())) };
                        (id, one(&script, from, name, args).await)
                    });
                }
                Some(Said::Done { value, printed }) => break Ok((value, printed)),
                Some(Said::Failed { error, printed }) => break Err(format!("The script failed.\n{error}{}", if printed.is_empty() { String::new() } else { format!("\nIt printed before:\n{}", cut(printed)) })),
                None => break Err(GONE.into()),
            }
        }
    };
    drop(engine);
    // A call that still runs goes to its end unless the script was stopped; one waiting for its place never starts.
    few.close();
    if stopped_early {
        let _ = tokio::time::timeout(Duration::from_millis(500), async {
            while let Some(answer) = running.join_next().await {
                if let Ok((_, mut result)) = answer { news.take_from(&mut result); }
            }
        }).await;
        running.abort_all();
    } else {
        while let Some(answer) = running.join_next().await { if let Ok((_, mut result)) = answer { news.take_from(&mut result); } }
    }
    match end {
        Ok((value, printed)) => {
            let mut told = json!({});
            // What was cut goes as text.
            if !value.is_null() { let text = value.to_string(); told["value"] = if text.chars().count() > TEXT { json!(cut(text)) } else { value }; }
            if !printed.is_empty() { told["output"] = json!(cut(printed)); }
            for (key, text) in news.0 { told[key] = json!(cut(text)); }
            Ok(told)
        }
        // Gemini must know that a script which did not get to its end did something before.
        Err(error) => {
            let State { calls, failed, .. } = script.state.borrow().clone();
            let mut text = format!("{error}\nIt had made {calls} calls, {} of them failed. What the others did stays done.", failed.len());
            for (key, said) in news.0 { text.push_str(&format!("\n{key}: {}", cut(said))); }
            Err(text)
        }
    }
}

async fn one(script: &Script, from: From, tool: String, args: Map<String, Value>) -> Result<Value, String> {
    // It asks Gemini on another page, which costs usage as a message does.
    let result = if tool == "web_fetch" && args.contains_key("question") { Err("A question about a PDF is not for scripts. Call web_fetch on its own.".to_owned()) }
        else if script.state.borrow().calls >= CALLS { return Err(format!("A script makes at most {CALLS} calls.")) }
        else {
            script.state.send_modify(|s| { s.calls += 1; s.now = tool.clone(); });
            crate::server::nested(from.caller, from.page, from.dest, from.script, tool.clone(), Value::Object(args)).await
        };
    if let Err(e) = &result { script.state.send_modify(|s| s.failed.push(format!("{tool}: {}", e.chars().take(200).collect::<String>()))); }
    result
}

/// What the app says to Gemini beside a result: the folder's instructions, type errors and what a hook found. Only the
/// script saw that result, so its own result brings them along.
#[derive(Default)]
struct News(std::collections::BTreeMap<&'static str, String>);

impl News {
    fn take_from(&mut self, result: &mut Result<Value, String>) {
        let Some(result) = result.as_mut().ok().and_then(Value::as_object_mut) else { return };
        for key in ["instructions", "type_errors", "hook_feedback"] {
            let Some(Value::String(text)) = result.remove(key) else { continue };
            let all = self.0.entry(key).or_default();
            if all.contains(&text) { continue; }
            if !all.is_empty() { all.push('\n'); }
            all.push_str(&text);
        }
    }
}

fn cut(text: String) -> String {
    let more = text.chars().count().saturating_sub(TEXT);
    if more == 0 { return text; }
    format!("{}\n[{more} more characters are left out. Return less, or write it to a file.]", text.chars().take(TEXT).collect::<String>())
}

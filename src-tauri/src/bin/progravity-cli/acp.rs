//! Progravity as an agent inside another app (T3 Code, Zed, JetBrains and others) through the Agent Client Protocol,
//! version 1, on stdin and stdout. The app shows the chat and passes on what its user does. The work, the Google
//! sign-in and the chats stay in Progravity, which starts in the tray when it is closed.
use super::{Bridge, Error, Frame, Text, Value, awake, adapters::{requests, rpc, rpc_error}, bridge_call, invalid, json, output};
use std::{collections::{BTreeMap, HashMap}, path::Path, sync::{Arc, Mutex, atomic::{AtomicU64, Ordering}}, time::Duration};
use tokio::{sync::{mpsc, oneshot}, task::JoinSet, time::timeout};

/// A picture arrives inside its message.
const LINE: usize = 48 * 1024 * 1024;
/// Progravity takes up to 120,000 bytes in a message. Longer text goes along as a file.
const TEXT: usize = 100_000;
/// Progravity says every few seconds that it is still there.
const SILENCE: Duration = Duration::from_secs(60);
/// T3 Code sends what its user writes while Gemini works as a Stop and then the message, about 0.2 s later. So long
/// the reply goes on after a Stop, for words that are meant for it.
const STEER_WAIT: Duration = Duration::from_secs(2);
/// So long a new chat waits for the list of models. Without it the app has nothing to pick from, and works all the same.
const MODELS: Duration = Duration::from_secs(25);

const MODES: [(&str, &str, &str); 5] = [
    ("plan", "Plan", "Reads and plans. No edits, no commands."),
    ("ask", "Ask first", "Asks before each change and each command."),
    ("accept_edits", "Accept edits", "Edits files without asking. Commands still ask."),
    ("auto", "Auto", "Asks before risky commands and sensitive files."),
    ("full_access", "Full access", "Asks nothing. Allowed in Progravity's settings."),
];

/// For an app that decides by its own setting which questions reach the user. More modes here would only say the same
/// thing twice, in other words.
const PLAIN: [(&str, &str, &str); 2] = [
    ("ask", "Build", "Works as you set it here: supervised, or with less to approve."),
    ("plan", "Plan", "Reads and plans. No edits, no commands."),
];
/// T3 Code: Supervised, Auto-accept edits and Full access.
fn decides_itself(client: &str) -> bool { client.starts_with("t3-code") }

#[derive(Default)]
struct Session {
    cwd: String,
    /// The app calls it by this id already, and Progravity makes the chat with the first message.
    new: bool,
    mode: String,
    model: Option<String>,
    level: Option<String>,
    tools: BTreeMap<String, Value>,
    cancel: Option<oneshot::Sender<()>>,
    active: bool,
    closing: bool,
    /// Clients without forms must confirm a new folder in a user message.
    folder: Option<(String, String)>,
    task: Option<String>,
    /// When it was opened or written in last, by the app's count.
    used: u64,
    /// The app stopped the message just now: its next one may be words for the reply that still runs.
    held: Option<oneshot::Sender<Next>>,
}

/// A message of the app, before it goes to Progravity.
struct Next { id: Value, input: Value, files: Vec<Upload>, confirmed: Option<String>, text: String, cancel: oneshot::Receiver<()> }

/// How a message ended.
enum Ending {
    /// Its answer to the app.
    Done(Value, Result<(), Error>),
    /// Answered at the app's Stop, and stopped.
    Answered,
    /// Answered at the app's Stop, and the message after it is a message of its own.
    Next(Next),
}

#[derive(Default)]
struct App {
    name: Mutex<String>,
    /// The app can show a form, for Gemini's questions.
    forms: Mutex<bool>,
    /// Its own setting decides what it answers by itself.
    plain: Mutex<bool>,
    sessions: Mutex<HashMap<String, Session>>,
    /// What this side asked the app, until it answers.
    asked: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    next: AtomicU64,
    /// Rows of an earlier run of this program have other ids.
    run: String,
}

/// The question goes with whoever waits for its answer.
struct Asked<'a>(&'a App, String);
impl Drop for Asked<'_> { fn drop(&mut self) { self.0.asked.lock().unwrap().remove(&self.1); } }

impl App {
    fn id(&self) -> String { format!("{}-{}", self.run, self.next.fetch_add(1, Ordering::Relaxed)) }

    /// What Progravity offers, as this app shows it.
    async fn menu(&self) -> Result<Value, Error> {
        let mut menu = bridge_call("models_list", Value::Null).await?;
        menu["plain"] = json!(*self.plain.lock().unwrap());
        Ok(menu)
    }

    async fn ask(&self, key: &str, method: &str, mut params: Value) -> Value {
        let (id, (send, answer)) = (self.id(), oneshot::channel());
        params["sessionId"] = json!(key);
        self.asked.lock().unwrap().insert(id.clone(), send);
        let _asked = Asked(self, id.clone());
        if output(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).is_err() { return Value::Null; }
        answer.await.unwrap_or_default()
    }

    /// A permission prompt can be auto-accepted. Never use it for a personal decision.
    async fn decide(&self, key: &str, title: &str, body: &str, answers: &[&str]) -> Option<usize> {
        if !*self.forms.lock().unwrap() {
            let _ = say(key, format!("\n\n{body}\n\nThis app has no question forms. No action was approved. Send your decision as a new message, changing mode first if needed.\n\n"));
            return None;
        }
        self.choose(key, title, body, answers).await
    }

    /// One of several answers. A form where the app has them: many apps approve permission requests by themselves,
    /// and these questions are for a person. The last answer is the one that changes nothing.
    async fn choose(&self, key: &str, title: &str, body: &str, answers: &[&str]) -> Option<usize> {
        if *self.forms.lock().unwrap() {
            let schema = json!({"type":"object","required":["answer"],"properties":{"answer":{"type":"string","title":title,
                "oneOf":answers.iter().enumerate().map(|(i, name)| json!({"const":i.to_string(),"title":name})).collect::<Vec<_>>()}}});
            let result = self.ask(key, "elicitation/create", json!({"mode":"form","message":body,"requestedSchema":schema})).await["result"].take();
            return result["content"]["answer"].as_str().filter(|_| result["action"] == "accept")?.parse().ok().filter(|i| *i < answers.len());
        }
        let call = self.id();
        let row = json!({"toolCallId":call,"title":title,"kind":"other","status":"pending","content":[words(body)]});
        let mut shown = row.clone();
        shown["sessionUpdate"] = json!("tool_call");
        update(key, shown).ok()?;
        let options: Vec<_> = answers.iter().enumerate().map(|(i, name)|
            json!({"optionId":i.to_string(),"name":name,"kind":if i + 1 < answers.len() { "allow_once" } else { "reject_once" }})).collect();
        let answer = self.ask(key, "session/request_permission", json!({"toolCall":row,"options":options})).await;
        let picked = answer["result"]["outcome"]["optionId"].as_str().filter(|_| answer["result"]["outcome"]["outcome"] == "selected").and_then(|id| id.parse().ok()).filter(|i| *i < answers.len());
        update(key, json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":if picked.is_some() { "completed" } else { "failed" }})).ok()?;
        picked
    }
}

const SKILLS_NOTE: &str = "_Gemini also used a skill from your Google account for this reply. You can turn skills off in Gemini under Customize, Skills._";

fn update(session: &str, update: Value) -> Result<(), Error> {
    output(&json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session,"update":update}}))
}

/// The user's answer goes to Progravity on its own, so that the question closing here cannot cut it off, and one that
/// does not arrive is said: the task still waits for it there. False when it did not arrive.
async fn deliver(chat: &str, method: &str, params: Value) -> bool {
    let (chat, method) = (chat.to_owned(), method.to_owned());
    tokio::spawn(async move {
        match bridge_call(&method, params).await {
            Ok(_) => true,
            // The question had ended already, here or in Progravity.
            Err(error) if error.code == "gone" => false,
            Err(error) => {
                let _ = say(&chat, format!("\n\nProgravity did not get your answer ({}). Answer in Progravity's window, or press Stop and write again.\n\n", error.message));
                false
            }
        }
    }).await.unwrap_or(false)
}

fn say(session: &str, text: String) -> Result<(), Error> {
    if text.is_empty() { return Ok(()); }
    update(session, json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}}))
}

fn words(text: &str) -> Value { json!({"type":"content","content":{"type":"text","text":text}}) }

fn random_id() -> Result<String, Error> {
    const LETTERS: &[u8; 32] = b"abcdefghijklmnopqrstuvwxyz234567";
    let mut bytes = [0; 12];
    getrandom::fill(&mut bytes).map_err(|_| Error::new("internal", "Could not create a session id."))?;
    Ok(bytes.iter().map(|b| LETTERS[usize::from(b % 32)] as char).collect())
}

// ---------- choices ----------

fn mode_list(menu: &Value) -> impl Iterator<Item = &'static (&'static str, &'static str, &'static str)> {
    let full = menu["full_access"] == true;
    let list: &'static [_] = if menu["plain"] == true { &PLAIN } else { &MODES };
    list.iter().filter(move |(id, ..)| *id != "full_access" || full)
}

fn modes(s: &Session, menu: &Value) -> Value {
    json!({"currentModeId":s.mode,"availableModes":mode_list(menu).map(|(id, name, what)| json!({"id":id,"name":name,"description":what})).collect::<Vec<_>>()})
}

fn model<'a>(menu: &'a Value, name: Option<&str>) -> Option<&'a Value> {
    let all = || menu["modes"].as_array().into_iter().flatten();
    all().find(|m| name.map_or(m["on"] == true, |name| m["label"] == name)).or_else(|| all().next())
}

/// The pickers of the app: mode, model and how long Gemini thinks. The mode is there twice, because some apps show
/// only this list and some only their own mode picker.
fn options(s: &Session, menu: &Value) -> Value {
    let pick = |id: &str, name: &str, category: &str, now: Value, all: Vec<Value>|
        json!({"id":id,"name":name,"category":category,"type":"select","currentValue":now,"options":all});
    let mut list = vec![pick("mode", "Mode", "mode", json!(s.mode),
        mode_list(menu).map(|(id, name, what)| json!({"value":id,"name":name,"description":what})).collect())];
    if let Some(now) = model(menu, s.model.as_deref()) {
        list.push(pick("model", "Model", "model", now["label"].clone(), menu["modes"].as_array().into_iter().flatten()
            .map(|m| json!({"value":m["label"],"name":m["label"]})).collect()));
        let levels = now["levels"].as_array().cloned().unwrap_or_default();
        if !levels.is_empty() {
            let level = s.level.clone().map(Value::from).filter(|l| levels.contains(l))
                .or_else(|| levels.contains(&now["level"]).then(|| now["level"].clone())).unwrap_or_else(|| levels[0].clone());
            list.push(pick("thinking", "Thinking", "thought_level", level, levels.iter().map(|l| json!({"value":l,"name":l})).collect()));
        }
    }
    list.into()
}

/// Sets one picker. A choice that is not on the list is refused here, before a message goes out with it.
fn choose(s: &mut Session, menu: &Value, what: &str, value: &str) -> Result<(), Error> {
    let offered = options(s, menu);
    let known = offered.as_array().into_iter().flatten().find(|o| o["id"] == what)
        .is_some_and(|o| o["options"].as_array().into_iter().flatten().any(|c| c["value"] == value));
    if !known { return Err(invalid("That choice is not available in Progravity now.")); }
    match what {
        "mode" => s.mode = value.into(),
        "model" => { s.model = Some(value.into()); s.level = None; }
        _ => { s.level = Some(value.into()); }
    }
    bind(s, menu);
    Ok(())
}

/// What the app shows is what the next message goes with, also before the user picks anything: an app sends a choice
/// only when it differs from the one shown.
fn bind(s: &mut Session, menu: &Value) {
    for option in options(s, menu).as_array().into_iter().flatten() {
        let now = option["currentValue"].as_str().map(str::to_owned);
        match option["id"].as_str() { Some("model") => s.model = now, Some("thinking") => s.level = now, _ => {} }
    }
}

// ---------- steps ----------

/// How a step of Progravity reads in another app: its title, its kind and the file it is about.
fn describe(root: &str, tool: &str, args: &Value) -> (String, &'static str, Value) {
    let text = |key: &str| args[key].as_str().unwrap_or_default();
    let paths: Vec<&str> = args["files"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str().or_else(|| f.as_str()))
        .chain(args["path"].as_str()).filter(|p| !p.is_empty()).collect();
    let name = match paths[..] { [] => String::new(), [one] => one.into(), [first, ..] => format!("{first} and {} more", paths.len() - 1) };
    // A folder that the project may also use has its own root, which only Progravity knows.
    let at: Value = if args["context_folder"].is_string() { json!([]) } else { paths.iter().take(20).map(|p| json!({"path":full(root, p)})).collect() };
    let one = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
    match tool {
        "exec_command" => (one(text("cmd")), "execute", json!([])),
        "run_action" => (format!("Run {}", text("name")), "execute", json!([])),
        "write_stdin" => ("Type into a running command".into(), "execute", json!([])),
        "run_script" => ("Run a script of several steps".into(), "execute", json!([])),
        "edit_file" | "edit_many_files" => (format!("Edit {name}"), "edit", at),
        "write_file" => (format!("Write {name}"), "edit", at),
        "delete_file" => (format!("Delete {name}"), "delete", at),
        "move_file" => (format!("Move {} to {}", text("from"), text("to")), "move", json!([{"path":full(root, text("from"))}, {"path":full(root, text("to"))}])),
        "read_file" | "read_many_files" | "view_media" => (format!("Read {name}"), "read", at),
        "list_files" => (format!("List {}", if name.is_empty() { "the project" } else { &name }), "search", json!([])),
        "grep_search" | "glob" => (format!("Search for {}", one(text("pattern"))), "search", json!([])),
        "web_fetch" => (format!("Read {}", text("url")), "fetch", json!([])),
        "mcp_list_tools" => ("Look up more tools".into(), "other", json!([])),
        "mcp_call" => (format!("Use {} of {}", text("tool"), text("server")), "other", json!([])),
        _ => (tool.replace('_', " "), "other", at),
    }
}

fn full(root: &str, path: &str) -> String {
    let path = if cfg!(windows) { path.replace('/', "\\") } else { path.into() };
    Path::new(root).join(path).display().to_string()
}

fn raw_input(kind: &str, args: &Value) -> Value {
    let mut input = args.clone();
    if kind == "execute" && args["cmd"].is_string() { input["command"] = args["cmd"].clone(); }
    input
}

/// A finished edit as the two sides of what changed.
fn sides(root: &str, diff: &str) -> Vec<Value> {
    let mut files: Vec<(String, String, String)> = vec![];
    let mut inside = false;
    for line in diff.lines() {
        if let Some(path) = line.strip_prefix("+++ ").filter(|_| !inside) {
            files.push((path.trim_start_matches("b/").trim().into(), String::new(), String::new()));
            continue;
        }
        if line.starts_with("diff --git ") { inside = false; continue; }
        if line.starts_with("@@") { inside = true; continue; }
        let Some((_, old, new)) = files.last_mut().filter(|_| inside) else { continue };
        let (mark, text) = line.split_at_checked(1).unwrap_or((" ", ""));
        if mark == "\\" { continue; }
        if mark != "+" { old.push_str(text); old.push('\n'); }
        if mark != "-" { new.push_str(text); new.push('\n'); }
    }
    files.into_iter().filter(|(path, ..)| path != "/dev/null")
        .map(|(path, old, new)| json!({"type":"diff","path":full(root, &path),"oldText":old,"newText":new})).collect()
}

/// A step that the app shows and that is not over.
struct Row { title: String, call: String }

/// One message of the app, from its text to the end of the task.
struct Turn {
    app: Arc<App>,
    key: String,
    task: String,
    confirmed: Option<String>,
    root: String,
    text: Text,
    /// The reply's text as Progravity last had it.
    last: String,
    rows: Vec<Row>,
    /// Our questions to the app, by the number Progravity gave the approval.
    asks: HashMap<u64, String>,
    /// The row that says what it waits for.
    line: Option<(String, String)>,
    /// The question or plan the user has. An answer from elsewhere takes it back.
    request: Option<(String, tokio::task::AbortHandle)>,
    agents: HashMap<String, (String, String)>,
    /// When a usage limit ends, in milliseconds.
    resets: Option<u64>,
    /// Approvals that the app took back at its Stop, to ask again when its user's words go on in the reply.
    again: mpsc::UnboundedSender<(u64, Value)>,
    asked_again: mpsc::UnboundedReceiver<(u64, Value)>,
    /// The reply is being stopped: nothing is asked any more.
    stopping: Arc<std::sync::atomic::AtomicBool>,
}

impl Turn {
    fn new(app: Arc<App>, key: String, root: String, confirmed: Option<String>) -> Self {
        let (again, asked_again) = mpsc::unbounded_channel();
        Turn { app, key, task: String::new(), confirmed, root, text: Text::default(), last: String::new(), rows: vec![], asks: HashMap::new(),
            line: None, request: None, agents: HashMap::new(), resets: None, again, asked_again, stopping: Default::default() }
    }
}

impl Turn {
    fn id(&self) -> String { self.app.id() }

    fn row(&mut self, title: &str, kind: &str, at: Value, input: Value, content: Vec<Value>) -> Result<String, Error> {
        let call = self.id();
        update(&self.key, json!({"sessionUpdate":"tool_call","toolCallId":call,"title":title,"kind":kind,"status":"pending","locations":at,"rawInput":input,"content":content}))?;
        self.rows.push(Row { title: title.into(), call: call.clone() });
        Ok(call)
    }

    fn row_done(&self, call: &str, ok: bool, content: Option<Vec<Value>>, result: Value) -> Result<(), Error> {
        let mut change = json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":if ok { "completed" } else { "failed" }});
        if let Some(content) = content { change["content"] = content.into(); }
        if !result.is_null() { change["rawOutput"] = result; }
        update(&self.key, change)
    }

    /// Asks the app, in the background. The answer goes to `then`, and nothing does when the question is taken back.
    fn ask<F: std::future::Future<Output = ()> + Send + 'static>(&self, method: &str, mut params: Value, then: impl FnOnce(Value) -> F + Send + 'static) -> Result<String, Error> {
        let id = self.id();
        params["sessionId"] = json!(self.key);
        let (send, answer) = oneshot::channel();
        self.app.asked.lock().unwrap().insert(id.clone(), send);
        output(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))?;
        tokio::spawn(async move { if let Ok(answer) = answer.await { then(answer).await; } });
        Ok(id)
    }

    fn event(&mut self, event: &str, data: &Value) -> Result<(), Error> {
        let key = self.key.clone();
        match event {
            "folder" => {
                let (app, path, id) = (self.app.clone(), data["path"].as_str().unwrap_or_default().to_owned(), data["id"].clone());
                let confirmed = self.confirmed.take().is_some_and(|p| p == path);
                if !confirmed && !*app.forms.lock().unwrap() {
                    let code = format!("Allow {}", &random_id()?[..6]);
                    say(&key, format!("Let Gemini read and change files in this folder?\n\n    {path}\n\nTo allow it, resend your message with `{code}` on a separate first line. Otherwise leave this folder closed."))?;
                    if let Some(s) = app.sessions.lock().unwrap().get_mut(&key) { s.folder = Some((code, path)); }
                    return Err(Error::new("confirmation", ""));
                }
                self.wait("folder", async move {
                    let body = format!("Gemini has not worked in this folder yet:\n\n{path}\n\nIt will read and change files there, in the mode you choose here.");
                    let allow = confirmed || app.decide(&key, "Let Gemini work in this folder?", &body, &["Allow this folder", "Do not allow"]).await == Some(0);
                    deliver(&key, "folder_answer", json!({"id":id,"allow":allow})).await;
                });
            }
            "queued" => {
                if let Some(root) = data["root"].as_str() { self.root = root.into(); }
                self.task = data["queued"].as_str().ok_or_else(|| invalid("Missing queue id."))?.into();
                if let Some(s) = self.app.sessions.lock().unwrap().get_mut(&key) {
                    s.new = false;
                    s.task = Some(self.task.clone());
                }
            }
            "account" => {
                let task = self.task.clone();
                let (app, turn) = (self.app.clone(), data["turn"].clone());
                let (from, to) = (data["from"].as_str().unwrap_or_default(), data["to"].as_str().unwrap_or_default());
                let (body, switch) = (format!("{from} has reached Gemini's usage limit. {to} still has some left."), format!("Go on with {to}"));
                self.wait("account", async move {
                    let accept = app.decide(&key, "Go on with your other account?", &body, &[&switch, "Wait for the limit to reset"]).await == Some(0);
                    deliver(&key, "account_limit", json!({"chat":key,"task":task,"turn":turn,"accept":accept})).await;
                });
            }
            // A question or approval open here says by itself what the task waits for.
            "beat" if data["waits"]["rest"] == true && (self.request.is_some() || !self.asks.is_empty()) => {}
            // The app shows nothing else until its turn comes, or what the task waits for once the reply is over.
            "beat" if data["waits"].is_object() => {
                let waits = &data["waits"];
                let (title, why) = if let Some(commands) = waits["commands"].as_array() {
                    let list: Vec<String> = commands.iter().filter_map(Value::as_str).map(|c| format!("`{}`", c.split_whitespace().collect::<Vec<_>>().join(" ").replace('`', "'"))).collect();
                    let title = if list.len() == 1 { "Waiting for a command in the background".to_owned() } else { format!("Waiting for {} commands in the background", list.len()) };
                    (title, format!("{}\n\nGemini goes on by itself when it ends. Writing here does not stop it; Stop does.", list.join("\n")))
                } else if waits["rest"] == true {
                    ("Waiting for the rest of this task".to_owned(), "Subagents, checks or questions of this task are still open. Gemini goes on by itself.".into())
                } else if let Some(chat) = waits["chat"].as_str() {
                    ("Waiting in line behind another chat".to_owned(), format!("Gemini works on one chat at a time. This one starts by itself after \u{201c}{chat}\u{201d}."))
                } else if waits["user"] == true {
                    (waits["connect"].as_str().unwrap_or_default().to_owned(), "Progravity's window is open for that, because your Google sign-in and its setup stay there. This message goes on by itself afterwards.".into())
                } else if let Some(why) = waits["connect"].as_str() {
                    ("Waiting for Gemini".to_owned(), format!("{why} This message goes on by itself."))
                } else {
                    let at = waits["until"].as_u64().map(|at| format!(", at {} UTC", &iso(at / 1000)[11..16])).unwrap_or_default();
                    ("Waiting for Gemini's usage limit".to_owned(), format!("This account's Gemini usage is used up. Gemini goes on by itself when it resets{at}, \
                        or at once on another account when you switch in Progravity. Stop ends it."))
                };
                // Another command in the place of one says so, under the same title.
                let shows = format!("{title}\n{why}");
                if self.line.as_ref().is_some_and(|(shown, _)| *shown == shows) { return Ok(()); }
                if let Some((_, call)) = self.line.take() { self.row_done(&call, true, None, Value::Null)?; }
                let call = self.row(&title, "other", json!([]), json!({}), vec![words(&why)])?;
                self.rows.pop();
                self.line = Some((shows, call));
            }
            "started" => {
                let wake = data["wake"] == true;
                if let Some((_, call)) = self.line.take() { self.row_done(&call, true, Some(vec![words(if wake { "Gemini goes on." } else { "Its turn came." })]), Value::Null)?; }
                if wake {
                    say(&key, self.text.next(&self.last, true))?;
                    (self.text, self.last) = (Text::after(), String::new());
                }
            }
            "text" => {
                self.last = data["text"].as_str().unwrap_or_default().into();
                say(&key, self.text.next(&self.last, data["whole"] == true))?;
            }
            "tool" => self.tool(data)?,
            "approval" => match data["ask"]["id"].as_u64() {
                Some(id) => self.approval(id, data)?,
                // Answered in Progravity, or stopped. Its step says how it went.
                None => if let Some(gone) = data["id"].as_u64().and_then(|id| self.asks.remove(&id)) { self.app.asked.lock().unwrap().remove(&gone); },
            },
            "question" | "plan" | "step" | "agents" => self.question(event, data)?,
            "closed" => if let Some((_, asked)) = self.request.take_if(|(request, _)| data["request"] == request.as_str()) { asked.abort(); },
            "agent" => self.agent(data)?,
            "done" => {
                if let Some((_, call)) = self.line.take() { self.row_done(&call, true, None, Value::Null)?; }
                say(&key, self.text.next(data["text"].as_str().unwrap_or_default(), true))?;
                // As under the reply in Progravity: an account skill can change how Gemini works.
                if data["skills"] == true { say(&key, format!("\n\n{SKILLS_NOTE}"))?; }
                if let Some(title) = data["title"].as_str() { update(&key, json!({"sessionUpdate":"session_info_update","title":title}))?; }
                if data["context"].is_object() { update(&key, json!({"sessionUpdate":"usage_update","used":data["context"]["used"],"size":data["context"]["size"]}))?; }
            }
            "error" => say(&key, self.text.next(&self.last.clone(), true))?,
            _ => {}
        }
        Ok(())
    }

    fn tool(&mut self, data: &Value) -> Result<(), Error> {
        // What Gemini wrote before the step is complete.
        say(&self.key, self.text.next(&self.last, true))?;
        let (tool, args) = (data["name"].as_str().unwrap_or("tool"), &data["args"]);
        if tool == "update_plan" {
            let steps: Vec<_> = args["plan"].as_array().into_iter().flatten()
                .map(|s| json!({"content":s["step"],"priority":"medium","status":s["status"]})).collect();
            return update(&self.key, json!({"sessionUpdate":"plan","entries":steps}));
        }
        // The app showed these as a question of its own.
        if matches!(tool, "ask_user" | "exit_plan_mode" | "step_for_you") && data["ok"] == true { return Ok(()); }
        let (title, kind, at) = describe(&self.root, tool, args);
        // The question about it outlives Gemini's call, and the row with it.
        if data["waits"] == true && self.rows.iter().any(|r| r.title == title) { return Ok(()); }
        let call = match self.rows.iter().position(|r| r.title == title) {
            Some(at) => self.rows.remove(at).call,
            None => { let call = self.row(&title, kind, at, raw_input(kind, args), vec![])?; self.rows.pop(); call }
        };
        let detail = |v: &Value| v["detail"].as_str().unwrap_or_default().to_owned();
        let text = detail(data);
        let mut content: Vec<Value> = data["files"].as_array().into_iter().flatten().map(detail).chain([text.clone()])
            .filter(|d| kind == "edit" && d.contains("@@")).flat_map(|d| sides(&self.root, &d)).collect();
        if content.is_empty() && !text.is_empty() { content.push(words(&if kind == "execute" { format!("```\n{text}\n```") } else { text.clone() })); }
        let summary = data["summary"].as_str().unwrap_or_default();
        if content.is_empty() && !summary.is_empty() { content.push(words(summary)); }
        self.row_done(&call, data["ok"] == true, Some(content), json!({"summary":summary,"output":text}))
    }

    fn approval(&mut self, id: u64, data: &Value) -> Result<(), Error> {
        say(&self.key, self.text.next(&self.last, true))?;
        let ask = &data["ask"];
        let (tool, args) = (ask["tool"].as_str().unwrap_or("tool"), &ask["args"]);
        let (title, kind, at) = describe(&self.root, tool, args);
        let mut content = ask["diff"].as_array().cloned().unwrap_or_default();
        if ask["hidden"] == true { content.push(words("Lines with a path or account details are blanked here. Progravity shows them in full.")); }
        if ask["here"] == true {
            content.push(words("Review this in Progravity: your settings keep commands there."));
            return self.row(&title, kind, at, raw_input(kind, args), content).map(|_| ());
        }
        let call = self.row(&title, kind, at.clone(), raw_input(kind, args), content.clone())?;
        let (chat, task) = (self.key.clone(), self.task.clone());
        let (again, asked_data) = (self.again.clone(), data.clone());
        let asked = self.ask("session/request_permission", json!({
            "toolCall":{"toolCallId":call,"title":title,"kind":kind,"status":"pending","locations":at,"rawInput":raw_input(kind, args),"content":content},
            "options":[{"optionId":"allow","name":"Allow","kind":"allow_once"},{"optionId":"deny","name":"Deny","kind":"reject_once"}]
        }), move |answer| async move {
            let outcome = &answer["result"]["outcome"];
            // The app takes its questions back at a Stop. Words that go on in the reply ask it again, and a Stop ends it.
            if outcome["outcome"] == "cancelled" { let _ = again.send((id, asked_data)); return; }
            // No answer, an error or a closed app is a no.
            let allow = outcome["outcome"] == "selected" && outcome["optionId"] == "allow";
            deliver(&chat, "chat_approve", json!({"chat":chat,"task":task,"id":id,"allow":allow})).await;
        })?;
        self.asks.insert(id, asked);
        Ok(())
    }

    /// Asks the user in the background, one thing at a time.
    fn wait(&mut self, request: &str, question: impl std::future::Future<Output = ()> + Send + 'static) {
        if let Some((_, asked)) = self.request.replace((request.into(), tokio::spawn(question).abort_handle())) { asked.abort(); }
    }

    fn question(&mut self, kind: &str, data: &Value) -> Result<(), Error> {
        let Some(request) = data["request"].as_str().map(str::to_owned) else { return Ok(()) };
        say(&self.key, self.text.next(&self.last, true))?;
        let task = self.task.clone();
        let (app, chat, answered) = (self.app.clone(), self.key.clone(), request.clone());
        match kind {
            "question" => {
                let questions = data["questions"].as_array().cloned().unwrap_or_default();
                self.wait(&request, async move {
                    let answers = if *app.forms.lock().unwrap() { Ok(form(&questions)) } else { Err(()) };
                    let answers = match answers {
                        Ok(form) => answers_of(&questions, &app.ask(&chat, "elicitation/create", json!({"mode":"form","message":"Gemini has a question for you.","requestedSchema":form})).await["result"]),
                        Err(()) => one_by_one(&app, &chat, &questions).await,
                    };
                    match answers {
                        Some(answers) => deliver(&chat, "chat_answer", json!({"chat":chat,"task":task,"request":answered,"answers":answers})).await,
                        None => deliver(&chat, "chat_dismiss", json!({"chat":chat,"task":task,"request":answered})).await,
                    };
                });
            }
            "plan" => {
                let plan = data["plan"].as_str().unwrap_or_default().to_owned();
                // In the chat as well, where it stays.
                if *self.app.forms.lock().unwrap() { say(&self.key, format!("{}{plan}\n\n", if self.last.is_empty() { "" } else { "\n\n" }))?; }
                self.wait(&request, async move {
                    let plain = *app.plain.lock().unwrap();
                    let (answers, modes): (&[&str], &[&str]) = if plain { (&["Start", "Keep planning"], &["ask"]) }
                        else { (&["Start, and ask before each change", "Start, and edit without asking", "Keep planning"], &["ask", "accept_edits"]) };
                    let picked = app.decide(&chat, "Start with this plan?", &format!("Gemini's plan is ready.\n\n{plan}"), answers).await;
                    let mode = picked.and_then(|i| modes.get(i).copied());
                    // On its own too: the plan's end closes the question here while the new mode is still to show.
                    let _ = tokio::spawn(async move {
                        if !deliver(&chat, "chat_plan", json!({"chat":chat,"task":task,"request":answered,"mode":mode})).await { return; }
                        let (Some(mode), Ok(menu)) = (mode, app.menu().await) else { return };
                        let mut all = app.sessions.lock().unwrap();
                        let Some(s) = all.get_mut(&chat) else { return };
                        s.mode = mode.into();
                        let _ = update(&chat, json!({"sessionUpdate":"current_mode_update","currentModeId":mode}));
                        let _ = update(&chat, json!({"sessionUpdate":"config_option_update","configOptions":options(s, &menu)}));
                    }).await;
                });
            }
            "step" => {
                let (command, folder) = (data["step"]["command"].as_str().unwrap_or_default(), data["step"]["workdir"].as_str().unwrap_or("."));
                let body = format!("Run this yourself in {}, then say that it is done:\n\n```\n{command}\n```", if matches!(folder, "" | ".") { "the project folder" } else { folder });
                say(&self.key, format!("\n\n{body}\n\n"))?;
                self.wait(&request, async move {
                    let done = app.decide(&chat, "A step for you", &body, &["Done", "Skip it"]).await == Some(0);
                    deliver(&chat, "chat_step", json!({"chat":chat,"task":task,"request":answered,"done":done})).await;
                });
            }
            _ => {
                let agents = data["agents"].as_array().cloned().unwrap_or_default();
                let body = agents.iter().map(|a| format!("- **{}**: {}", a["name"].as_str().unwrap_or_default(), a["brief"].as_str().unwrap_or_default().chars().take(400).collect::<String>())).collect::<Vec<_>>().join("\n");
                self.wait(&request, async move {
                    let start = app.decide(&chat, "Start these subagents?", &body, &["Start them", "Do not start"]).await == Some(0);
                    deliver(&chat, "chat_agents", json!({"chat":chat,"task":task,"request":answered,"keep":start.then(|| (0..agents.len()).collect::<Vec<_>>())})).await;
                });
            }
        }
        Ok(())
    }

    fn agent(&mut self, data: &Value) -> Result<(), Error> {
        let handle = data["handle"].as_str().unwrap_or_default().to_owned();
        let status = match data["status"].as_str() {
            Some("queued") => "pending", Some("done") => "completed", Some("failed" | "cancelled" | "interrupted") => "failed", _ => "in_progress",
        };
        let note = match data["steps"].as_u64() { None | Some(0) => String::new(), Some(1) => "1 step".into(), Some(n) => format!("{n} steps") };
        if let Some((call, before)) = self.agents.get(&handle) {
            if before != &format!("{status}{note}") {
                update(&self.key, json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":status,"content":if note.is_empty() { json!([]) } else { json!([words(&note)]) }}))?;
            }
        }
        let call = match self.agents.get(&handle) {
            Some((call, _)) => call.clone(),
            None => {
                let call = self.id();
                let title = format!("Subagent {}: {}", data["name"].as_str().unwrap_or(&handle), data["task"].as_str().unwrap_or_default());
                update(&self.key, json!({"sessionUpdate":"tool_call","toolCallId":call,"title":title,"kind":"other","status":status}))?;
                call
            }
        };
        self.agents.insert(handle, (call, format!("{status}{note}")));
        Ok(())
    }

    /// Rows that nothing will finish any more.
    fn close(&mut self) {
        for id in self.asks.drain().map(|(_, id)| id) { self.app.asked.lock().unwrap().remove(&id); }
        for call in std::mem::take(&mut self.rows).into_iter().map(|r| r.call).chain(self.line.take().map(|(_, call)| call)) { let _ = self.row_done(&call, false, None, Value::Null); }
        if let Some((_, asked)) = self.request.take() { asked.abort(); }
    }
}

/// Gemini's questions as a form, one field each.
fn form(questions: &[Value]) -> Value {
    let mut fields = serde_json::Map::new();
    for (i, q) in questions.iter().enumerate() {
        let choices: Vec<_> = q["options"].as_array().into_iter().flatten().enumerate().map(|(n, o)| {
            let mut choice = json!({"const":n.to_string(),"title":o["label"]});
            if o["description"].is_string() { choice["description"] = o["description"].clone(); }
            choice
        }).collect();
        let field = if choices.is_empty() { json!({"type":"string","minLength":1}) }
            else if q["multiSelect"] == true { json!({"type":"array","minItems":1,"items":{"anyOf":choices}}) }
            else { json!({"type":"string","oneOf":choices}) };
        let mut field = field;
        (field["title"], field["description"]) = (q["header"].clone(), q["question"].clone());
        fields.insert(format!("q{}", i + 1), field);
    }
    json!({"type":"object","required":fields.keys().collect::<Vec<_>>(),"properties":fields})
}

/// The form's answers as Progravity takes them. None: the user closed it.
fn answers_of(questions: &[Value], result: &Value) -> Option<Vec<Value>> {
    if result["action"] != "accept" { return None; }
    questions.iter().enumerate().map(|(i, q)| {
        let answer = &result["content"][format!("q{}", i + 1)];
        if q["options"].as_array().is_none_or(Vec::is_empty) { return Some(json!({"options":[],"other":answer.as_str()?})); }
        let picked: Vec<&str> = answer.as_str().map(|one| vec![one]).unwrap_or_else(|| answer.as_array().into_iter().flatten().filter_map(Value::as_str).collect());
        let picked: Vec<usize> = picked.into_iter().map(|n| n.parse().ok()).collect::<Option<_>>()?;
        (!picked.is_empty()).then(|| json!({"options":picked,"other":null}))
    }).collect()
}

/// The questions for an app without forms, one after the other. None: one has no answers to pick, or the user closed it.
/// They can then write the answer as their next message.
async fn one_by_one(app: &App, chat: &str, questions: &[Value]) -> Option<Vec<Value>> {
    let mut given = vec![];
    for q in questions {
        let options: Vec<&Value> = q["options"].as_array().into_iter().flatten().collect();
        let mut names: Vec<&str> = options.iter().filter_map(|o| o["label"].as_str()).collect();
        let more = options.iter().filter_map(|o| Some(format!("- {}: {}", o["label"].as_str()?, o["description"].as_str()?))).collect::<Vec<_>>().join("\n");
        let body = format!("{}\n\n{more}", q["question"].as_str().unwrap_or_default());
        if names.is_empty() { let _ = say(chat, format!("\n\n{body}\n\n")); return None; }
        names.push("None of these");
        let picked = app.choose(chat, q["question"].as_str().unwrap_or("Gemini has a question for you."), &body, &names).await?;
        if picked == options.len() { return None; }
        given.push(json!({"options":[picked],"other":null}));
    }
    Some(given)
}

// ---------- messages ----------

struct Upload { name: String, data: String }

/// A `file:` address as a path of this computer, relative inside the project.
fn file_path(cwd: &str, uri: &str) -> String {
    let Some(rest) = uri.strip_prefix("file://") else { return uri.into() };
    let mut bytes = vec![];
    let mut left = rest.as_bytes();
    while let Some((&b, tail)) = left.split_first() {
        let hex = (b == b'%').then(|| tail.get(..2).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())).flatten();
        bytes.push(hex.unwrap_or(b));
        left = if hex.is_some() { &tail[2..] } else { tail };
    }
    let path = String::from_utf8_lossy(&bytes).into_owned();
    // file:///C:/x has a slash before the drive.
    let path = if path.starts_with('/') && path.as_bytes().get(2) == Some(&b':') { path[1..].to_owned() } else { path };
    let (cwd, slashed) = (cwd.replace('\\', "/"), path.replace('\\', "/"));
    let cwd = cwd.trim_end_matches('/');
    match slashed.get(..cwd.len()) {
        Some(start) if !cwd.is_empty() && (start == cwd || cfg!(windows) && start.eq_ignore_ascii_case(cwd)) && slashed[cwd.len()..].starts_with('/') => slashed[cwd.len() + 1..].into(),
        _ => path,
    }
}

/// The message as Progravity takes it: one text, and pictures and files beside it.
fn message(cwd: &str, params: &Value) -> Result<(String, Vec<Upload>), Error> {
    let parts = params["prompt"].as_array().ok_or_else(|| invalid("Provide prompt content."))?;
    let (mut text, mut files) = (vec![], vec![]);
    let ending = |mime: &Value| match mime.as_str().unwrap_or_default() { "image/jpeg" => "jpg", "image/webp" => "webp", "image/gif" => "gif", _ => "png" };
    for part in parts {
        match part["type"].as_str() {
            Some("text") => text.push(part["text"].as_str().ok_or_else(|| invalid("A prompt part is missing its text."))?.to_owned()),
            Some("image") => files.push(Upload { name: format!("image-{}.{}", files.len() + 1, ending(&part["mimeType"])),
                data: part["data"].as_str().ok_or_else(|| invalid("A picture is missing its data."))?.into() }),
            Some("resource_link") => text.push(format!("File: {}", file_path(cwd, part["uri"].as_str().unwrap_or_default()))),
            Some("resource") => {
                let resource = &part["resource"];
                let path = file_path(cwd, resource["uri"].as_str().unwrap_or_default());
                if let Some(content) = resource["text"].as_str() { text.push(format!("From {path}:\n```\n{content}\n```")); }
                else if let Some(data) = resource["blob"].as_str() {
                    files.push(Upload { name: path.rsplit(['/', '\\']).next().unwrap_or("file").into(), data: data.into() });
                }
            }
            _ => return Err(invalid("Progravity takes text, pictures and files here.")),
        }
    }
    let mut text = text.join("\n\n");
    if text.len() > TEXT {
        use base64::Engine;
        files.push(Upload { name: "message.txt".into(), data: base64::engine::general_purpose::STANDARD.encode(&text) });
        text = "My message is long, so it is in the attached file message.txt. Read it in full and do what it says.".into();
    }
    if text.trim().is_empty() && files.is_empty() { return Err(invalid("Write a message first.")); }
    Ok((text, files))
}

/// Hands a file to Progravity in pieces that fit a frame. Returns the id for the message.
async fn send_file(bridge: &mut Bridge, file: &Upload) -> Result<String, Error> {
    let (mut id, mut rest) = (Value::Null, file.data.trim());
    if !rest.is_ascii() { return Err(invalid("The file's data is not base64.")); }
    loop {
        let (piece, more) = rest.split_at(rest.len().min(768 * 1024)); // Whole groups of four.
        let done = bridge.call("file_add", json!({"name":file.name,"file":id,"data":piece,"last":more.is_empty()})).await?;
        if more.is_empty() { return done["attachment"].as_str().map(str::to_owned).ok_or_else(|| Error::new("internal", "The file did not arrive.")); }
        (id, rest) = (done["file"].clone(), more);
    }
}

/// The tools that the app offers its agent, for programs on this computer.
fn tool_servers(params: &Value) -> BTreeMap<String, Value> {
    params["mcpServers"].as_array().into_iter().flatten().filter(|s| s["type"].is_null() || s["type"] == "stdio").filter_map(|s| {
        let env: serde_json::Map<_, _> = s["env"].as_array().into_iter().flatten().filter_map(|e| Some((e["name"].as_str()?.to_owned(), e["value"].clone()))).collect();
        Some((s["name"].as_str()?.to_owned(), json!({"command":s["command"].as_str()?,"args":s["args"].as_array().cloned().unwrap_or_default(),"env":env})))
    }).take(8).collect()
}

/// Sends the message and shows what comes until the task is over.
async fn work(turn: &mut Turn, mut input: Value, files: Vec<Upload>) -> Result<(), Error> {
    awake().await?;
    let mut bridge = Bridge::connect().await?;
    let mut sent = vec![];
    for file in &files { sent.push(send_file(&mut bridge, file).await?); }
    input["files"] = json!(sent);
    let id = bridge.send("chat_send", input).await?;
    // Read on its own, so that asking again never cuts a frame in half. It ends with this message.
    let (frames_in, mut frames) = mpsc::unbounded_channel();
    let reader = tokio::spawn(async move {
        loop {
            let frame = bridge.read().await;
            let end = frame.is_err();
            if frames_in.send(frame).is_err() || end { break; }
        }
    });
    let _reader = Aborts(reader.abort_handle());
    loop {
        let next = tokio::select! {
            biased;
            again = turn.asked_again.recv() => Err(again),
            frame = timeout(SILENCE, frames.recv()) => Ok(frame),
        };
        let frame = match next {
            Err(Some((ask, data))) => {
                if !turn.stopping.load(Ordering::Relaxed) && turn.asks.remove(&ask).is_some() { turn.approval(ask, &data)?; }
                continue;
            }
            Err(None) => continue,
            Ok(frame) => frame.map_err(|_| Error::new("internal", "Progravity stopped answering. Look at this chat in Progravity."))?
                .unwrap_or_else(|| Err(Error::new("disabled", ""))),
        };
        match frame {
            Ok(Frame::Event { id: of, event, data }) if of == id => {
                if event == "error" && data["code"] == "usage_limit" { turn.resets = data["resets_at"].as_u64(); }
                turn.event(&event, &data)?;
            }
            Ok(Frame::Result { id: of, .. }) if of == id => return Ok(()),
            Ok(Frame::Error { id: of, error }) if of == id => return Err(error),
            Ok(_) => {}
            Err(_) => return Err(Error::new("disabled", "Progravity closed while it worked on this. Look at what changed, then write again. It starts by itself.")),
        }
    }
}

struct Aborts(tokio::task::AbortHandle);
impl Drop for Aborts { fn drop(&mut self) { self.0.abort(); } }

/// Seconds since 1970 as the protocol writes a time.
fn iso(seconds: u64) -> String {
    let (days, rest) = (seconds / 86400, seconds % 86400);
    // Days to a date, with years that start in March (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let (era, of_era) = (z / 146_097, z % 146_097);
    let year = (of_era - of_era / 1460 + of_era / 36_524 - of_era / 146_096) / 365;
    let day = of_era - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let (d, m) = (day - (153 * month + 2) / 5 + 1, if month < 10 { month + 3 } else { month - 9 });
    format!("{:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", era * 400 + year + u64::from(m <= 2), rest / 3600, rest / 60 % 60, rest % 60)
}

/// How the message ended, as the answer to it. -32000 would read as "sign in first", which only Progravity can do.
fn ended(id: Value, result: Result<(), Error>, resets: Option<u64>) -> Value {
    match result {
        Ok(()) => rpc(id, json!({"stopReason":"end_turn"})),
        Err(error) if error.code == "confirmation" => rpc(id, json!({"stopReason":"end_turn"})),
        Err(error) if error.code == "stopped" => rpc(id, json!({"stopReason":"cancelled"})),
        Err(error) if error.code == "usage_limit" => {
            let mut answer = rpc_error(id, -32003, &error.message);
            if let Some(at) = resets { answer["error"]["data"] = json!({"resetsAt":iso(at / 1000)}); }
            answer
        }
        Err(error) => rpc_error(id, -32603, &error.message),
    }
}

impl Session {
    fn confirmation(&mut self, text: &mut String) -> Option<String> {
        let (code, path) = self.folder.take()?;
        let (first, rest) = text.split_once('\n')?;
        if first.trim_end() != code { return None; }
        *text = rest.to_owned();
        Some(path)
    }
}

impl App {
    /// The app's messages in a session, from the first until the task is over. Words that its user writes into a
    /// running reply go on in it ([`Self::drive`]); a message that cannot gets a turn of its own afterwards.
    async fn serve(self: Arc<Self>, key: String, root: String, first: Next) {
        let (mut next, mut answer) = (Some(first), None);
        while let Some(message) = next.take() {
            let mut turn = Turn::new(self.clone(), key.clone(), root.clone(), message.confirmed.clone());
            let stopping = turn.stopping.clone();
            let (id, cancel, files) = (message.id.clone(), message.cancel, message.files);
            let ending = self.drive(&key, id, cancel, &stopping, work(&mut turn, message.input, files)).await;
            match ending {
                Ending::Done(id, result) => answer = Some(ended(id, result, turn.resets)),
                Ending::Answered => {}
                Ending::Next(message) => next = Some(message),
            }
            turn.close();
        }
        let mut sessions = self.sessions.lock().unwrap();
        if let Some(s) = sessions.get_mut(&key) {
            (s.active, s.cancel, s.task, s.held) = (false, None, None, None);
            if s.closing { sessions.remove(&key); }
        }
        drop(sessions);
        if let Some(answer) = answer { let _ = output(&answer); }
    }

    /// Watches for the app's Stop from the start through the last frame. Before the queue has the message, dropping
    /// the pipe withdraws it. Afterwards the Stop is answered at once and the reply goes on for a moment: T3 Code
    /// sends what its user writes as a Stop and then the message, which then reaches the reply as Steer does in
    /// Progravity's window. With no message, or one with files, the reply stops as before.
    async fn drive(&self, key: &str, mut id: Value, mut cancel: oneshot::Receiver<()>, stopping: &std::sync::atomic::AtomicBool,
                   work: impl std::future::Future<Output = Result<(), Error>>) -> Ending {
        let mut work = std::pin::pin!(work);
        loop {
            let finished = tokio::select! {
                biased;
                _ = &mut cancel => None,
                result = &mut work => Some(result),
            };
            if let Some(result) = finished { return Ending::Done(id, result); }
            let Some(task) = self.sessions.lock().unwrap().get(key).and_then(|s| s.task.clone()) else {
                return Ending::Done(id, Err(Error::new("stopped", "")));
            };
            let (held, mut words) = oneshot::channel();
            if let Some(s) = self.sessions.lock().unwrap().get_mut(key) { s.held = Some(held); }
            let _ = output(&ended(id.clone(), Err(Error::new("stopped", "")), None));
            let next = match timeout(STEER_WAIT, &mut words).await {
                Ok(next) => next.ok(),
                // A message that came in just now is on its way.
                Err(_) => if self.sessions.lock().unwrap().get_mut(key).is_some_and(|s| s.held.take().is_none()) { words.await.ok() } else { None },
            };
            match next {
                Some(message) if message.files.is_empty() && message.confirmed.is_none()
                    && bridge_call("chat_steer", json!({"chat":key,"task":task,"text":message.text})).await.is_ok() => {
                    (id, cancel) = (message.id, message.cancel);
                }
                next => {
                    stopping.store(true, Ordering::Relaxed);
                    let _ = timeout(Duration::from_secs(5), async {
                        let _ = bridge_call("chat_stop", json!({"chat":key,"task":task})).await;
                        // The same read goes on to the end of the reply.
                        work.as_mut().await
                    }).await;
                    return next.map_or(Ending::Answered, Ending::Next);
                }
            }
        }
    }

    fn prompt(self: &Arc<Self>, id: Value, params: &Value, tasks: &mut JoinSet<()>) -> Result<(), Error> {
        let key = params["sessionId"].as_str().unwrap_or_default().to_owned();
        let mut sessions = self.sessions.lock().unwrap();
        let s = sessions.get_mut(&key).ok_or_else(|| invalid("That session does not exist."))?;
        // Right after the app's Stop, the reply still runs and waits for these words.
        let held = s.held.take();
        if s.active && held.is_none() { return Err(Error::new("busy", "Gemini still works on the last message of this chat.")); }
        let (mut text, files) = message(&s.cwd, params)?;
        let confirmed = s.confirmation(&mut text);
        let (signal, cancel) = oneshot::channel();
        (s.active, s.cancel) = (true, Some(signal));
        s.used = self.next.fetch_add(1, Ordering::Relaxed);
        let input = json!({"app":*self.name.lock().unwrap(),"app_decides":*self.plain.lock().unwrap(),"project":s.cwd,"chat":(!s.new).then_some(&key),"new_chat":s.new.then_some(&key),
            "prompt":text,"mode":s.mode,"model":s.model,"level":s.level,"tools":s.tools});
        let root = s.cwd.clone();
        drop(sessions);
        let message = Next { id, input, files, confirmed, text, cancel };
        let message = match held { Some(held) => match held.send(message) { Ok(()) => return Ok(()), Err(message) => message }, None => message };
        let app = self.clone();
        tasks.spawn(async move { app.serve(key, root, message).await });
        Ok(())
    }

    /// The models, for a new chat. Progravity may have started just now, and reads them from Gemini first.
    async fn offered(&self) -> Result<Value, Error> {
        awake().await?;
        let until = tokio::time::Instant::now() + MODELS;
        loop {
            let menu = self.menu().await?;
            if menu["waits_for_user"] == true || menu["modes"].as_array().is_some_and(|m| !m.is_empty()) || tokio::time::Instant::now() > until { return Ok(menu); }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn open(&self, method: &str, params: &Value) -> Result<Value, Error> {
        let cwd = params["cwd"].as_str().filter(|cwd| Path::new(cwd).is_absolute()).ok_or_else(|| invalid("Provide the project folder as an absolute path."))?;
        let menu = self.offered().await?;
        let mut s = Session { cwd: cwd.into(), new: true, mode: "ask".into(), tools: tool_servers(params), ..Session::default() };
        let key = if method == "session/new" { random_id()? } else {
            let key = params["sessionId"].as_str().unwrap_or_default().to_owned();
            let mut page = bridge_call("chat_get", json!({"chat":key,"cwd":cwd})).await?;
            s.new = false;
            if let Some(mode) = page["mode"].as_str().filter(|mode| mode_list(&menu).any(|(id, ..)| id == mode)) { s.mode = mode.into(); }
            // Preserve the saved pair until this account's menu can validate it. Never
            // silently apply the old thinking level to a different model.
            s.model = page["choice"]["mode"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            s.level = page["choice"]["level"].as_str().filter(|s| !s.is_empty()).map(str::to_owned);
            // A model this account no longer offers, or a level its model has not, is not a reason to lose the chat:
            // what the menu has instead is shown, and the app sends its own choice next.
            if menu["modes"].as_array().is_some_and(|m| !m.is_empty()) {
                if let Some(name) = s.model.clone() { if choose(&mut s, &menu, "model", &name).is_err() { s.model = None; } }
                if let Some(level) = page["choice"]["level"].as_str().filter(|s| !s.is_empty()) { let _ = choose(&mut s, &menu, "thinking", level); }
            }
            if method == "session/load" {
                let mut pages = vec![];
                while pages.len() < 25 {
                    let (more, before) = (page["more"] == true, page["messages"][0]["id"].clone());
                    pages.push(page["messages"].take());
                    if !more || !before.is_string() { break; }
                    page = bridge_call("chat_get", json!({"chat":key,"cwd":cwd,"before":before})).await?;
                }
                for m in pages.iter().rev().flat_map(|p| p.as_array().into_iter().flatten()).filter(|m| m["text"].as_str().is_some_and(|t| !t.is_empty())) {
                    let kind = if m["role"] == "gemini" { "agent_message_chunk" } else { "user_message_chunk" };
                    update(&key, json!({"sessionUpdate":kind,"content":{"type":"text","text":m["text"]}}))?;
                }
            }
            key
        };
        bind(&mut s, &menu);
        let mut result = json!({"modes":modes(&s, &menu),"configOptions":options(&s, &menu)});
        if method == "session/new" { result["sessionId"] = json!(key); }
        let mut sessions = self.sessions.lock().unwrap();
        if sessions.get(&key).is_some_and(|s| s.active) { return Err(Error::new("busy", "Gemini still works on this chat.")); }
        if sessions.len() >= 64 && !sessions.contains_key(&key) {
            // An app that never closes its sessions keeps the ones at work, and loses the one left longest.
            let old = sessions.iter().filter(|(_, s)| !s.active).min_by_key(|(_, s)| s.used).map(|(id, _)| id.clone())
                .ok_or_else(|| Error::new("busy", "Gemini works on 64 chats of this app at once. Wait until one ends."))?;
            sessions.remove(&old);
        }
        s.used = self.next.fetch_add(1, Ordering::Relaxed);
        sessions.insert(key, s);
        Ok(result)
    }

    async fn list(&self, params: &Value) -> Result<Value, Error> {
        awake().await?;
        let projects = bridge_call("projects_list", json!({"paths":true})).await?;
        let path = |id: &Value| projects.as_array().into_iter().flatten().find(|p| p["id"] == *id).map(|p| p["path"].clone());
        let chats = match params["cwd"].as_str() {
            Some(cwd) => match bridge_call("chats_list", json!({"project":cwd})).await {
                // A folder that is no project here yet has no chats.
                Err(error) if error.code == "unknown_project" => json!([]),
                chats => chats?,
            },
            None => bridge_call("chats_list", json!({})).await?,
        };
        Ok(json!({"sessions":chats.as_array().into_iter().flatten().filter(|c| c["archived"] != true).filter_map(|c| Some(json!({
            "sessionId":c["id"],"cwd":path(&c["project"])?,"title":c["title"],"updatedAt":iso(c["updated"].as_u64()? / 1000)}))).collect::<Vec<_>>()}))
    }

    async fn set(&self, method: &str, params: &Value) -> Result<Value, Error> {
        let key = params["sessionId"].as_str().unwrap_or_default();
        let mode = method == "session/set_mode";
        let (what, value) = if mode { ("mode", &params["modeId"]) } else { (params["configId"].as_str().unwrap_or_default(), &params["value"]) };
        let value = value.as_str().ok_or_else(|| invalid("Provide a value."))?;
        // Progravity may have closed since the session opened.
        awake().await?;
        let menu = self.menu().await?;
        let task = {
            let sessions = self.sessions.lock().unwrap();
            let s = sessions.get(key).ok_or_else(|| invalid("That session does not exist."))?;
            if what == "mode" && s.active {
                choose(&mut Session::default(), &menu, what, value)?;
                Some(s.task.clone().ok_or_else(|| Error::new("busy", "Wait until this message is queued to change mode."))?)
            } else { None }
        };
        if let Some(task) = task { bridge_call("chat_mode", json!({"chat":key,"task":task,"mode":value})).await?; }
        let list = {
            let mut sessions = self.sessions.lock().unwrap();
            let s = sessions.get_mut(key).ok_or_else(|| invalid("That session does not exist."))?;
            choose(s, &menu, what, value)?;
            options(s, &menu)
        };
        // The two pickers of the mode say the same.
        if what == "mode" && !mode { update(key, json!({"sessionUpdate":"current_mode_update","currentModeId":value}))?; }
        if mode { update(key, json!({"sessionUpdate":"config_option_update","configOptions":list}))?; }
        Ok(if mode { json!({}) } else { json!({"configOptions":list}) })
    }

    fn cancel(&self, key: &str) {
        if let Some(cancel) = self.sessions.lock().unwrap().get_mut(key).and_then(|s| s.cancel.take()) { let _ = cancel.send(()); }
    }
}

pub(super) async fn run() -> Result<(), Error> {
    let mut messages = requests(LINE);
    let app = Arc::new(App { run: random_id()?[..6].into(), ..App::default() });
    let mut initialized = false;
    let mut tasks = JoinSet::new();
    loop {
        let request = tokio::select! {
            request = messages.recv() => request,
            _ = tasks.join_next(), if !tasks.is_empty() => continue,
        };
        let Some(request) = request else { break };
        let Ok(request) = request else { output(&rpc_error(Value::Null, -32700, "Invalid JSON-RPC frame."))?; continue };
        let (id, params) = (request["id"].clone(), &request["params"]);
        let Some(method) = request["method"].as_str().filter(|_| request["jsonrpc"] == "2.0") else {
            // The app's answer to one of our questions. One that was taken back meanwhile is nobody's.
            if request["jsonrpc"] != "2.0" || request.get("method").is_some() || request.get("result").is_some() == request.get("error").is_some() { output(&rpc_error(id, -32600, "Invalid JSON-RPC request."))?; }
            else if let Some(waiting) = id.as_str().and_then(|id| app.asked.lock().unwrap().remove(id)) { let _ = waiting.send(request); }
            continue;
        };
        if method == "session/cancel" { app.cancel(params["sessionId"].as_str().unwrap_or_default()); continue; }
        if request.get("id").is_none() { continue; }
        let reply = match method {
            "initialize" if initialized => Err(invalid("The connection is already initialized.")),
            "initialize" if params["protocolVersion"].as_u64().is_none_or(|v| v < 1) => Err(invalid("Progravity speaks version 1 of the Agent Client Protocol.")),
            "initialize" => {
                initialized = true;
                let info = &params["clientInfo"];
                *app.name.lock().unwrap() = info["title"].as_str().or_else(|| info["name"].as_str()).unwrap_or_default().into();
                *app.plain.lock().unwrap() = decides_itself(info["name"].as_str().unwrap_or_default());
                *app.forms.lock().unwrap() = params["clientCapabilities"]["elicitation"]["form"].is_object();
                Ok(json!({"protocolVersion":1,"agentInfo":{"name":"progravity","title":"Progravity","version":env!("CARGO_PKG_VERSION")},"authMethods":[],
                    "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"embeddedContext":true},
                        "sessionCapabilities":{"list":{},"resume":{},"close":{}}}}))
            }
            _ if !initialized => Err(invalid("Initialize the connection first.")),
            "session/new" | "session/load" | "session/resume" => app.open(method, params).await,
            "session/list" => app.list(params).await,
            "session/set_mode" | "session/set_config_option" => app.set(method, params).await,
            "session/close" => {
                let key = params["sessionId"].as_str().unwrap_or_default();
                app.cancel(key);
                let mut sessions = app.sessions.lock().unwrap();
                if let Some(s) = sessions.get_mut(key) {
                    if s.active { s.closing = true; } else { sessions.remove(key); }
                }
                Ok(json!({}))
            }
            "session/prompt" => match app.prompt(id.clone(), params, &mut tasks) { Ok(()) => continue, Err(error) => Err(error) },
            _ => { output(&rpc_error(id, -32601, "Unknown method."))?; continue }
        };
        output(&match reply {
            Ok(result) => rpc(id, result),
            Err(error) => rpc_error(id, if error.code == "invalid_request" { -32602 } else { -32603 }, &error.message),
        })?;
    }
    // The app is gone, and with it whoever answers here.
    for s in app.sessions.lock().unwrap().values_mut() { if let Some(cancel) = s.cancel.take() { let _ = cancel.send(()); } }
    let _ = timeout(Duration::from_secs(5), async { while tasks.join_next().await.is_some() {} }).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn menu() -> Value {
        json!({"full_access":false,"modes":[{"label":"4 Hydrogen","levels":["Low","High"],"on":false,"level":null},{"label":"4 Neon","levels":["Low","High"],"on":true,"level":"High"}]})
    }

    #[test]
    fn the_pickers_follow_what_gemini_offers() {
        let menu = menu();
        let mut s = Session { mode: "ask".into(), ..Session::default() };
        let now = |s: &Session| options(s, &menu).as_array().unwrap().iter().map(|o| o["currentValue"].as_str().unwrap().to_owned()).collect::<Vec<_>>();
        assert_eq!(now(&s), ["ask", "4 Neon", "High"], "what is chosen in Progravity");
        choose(&mut s, &menu, "model", "4 Hydrogen").unwrap();
        assert_eq!(now(&s), ["ask", "4 Hydrogen", "Low"]);
        choose(&mut s, &menu, "thinking", "High").unwrap();
        choose(&mut s, &menu, "mode", "plan").unwrap();
        assert_eq!(now(&s), ["plan", "4 Hydrogen", "High"]);
        for (what, value) in [("mode", "full_access"), ("model", "GPT"), ("thinking", "Max"), ("color", "red")] {
            assert!(choose(&mut s, &menu, what, value).is_err(), "{what} {value}");
        }
        assert_eq!(modes(&s, &menu)["availableModes"].as_array().unwrap().len(), 4);
        assert_eq!(modes(&s, &json!({"full_access":true}))["availableModes"].as_array().unwrap().len(), 5);
    }

    #[test]
    fn a_message_keeps_its_files_and_pictures() {
        let cwd = if cfg!(windows) { r"C:\work\app" } else { "/work/app" };
        let inside = if cfg!(windows) { "file:///c:/work/app/src/a%20b.rs" } else { "file:///work/app/src/a%20b.rs" };
        let (text, files) = message(cwd, &json!({"prompt":[{"type":"text","text":"Look"},{"type":"resource_link","uri":inside,"name":"a b.rs"},
            {"type":"resource","resource":{"uri":inside,"text":"fn a() {}"}},{"type":"image","mimeType":"image/jpeg","data":"aGVsbG8="}]})).unwrap();
        assert_eq!(text, "Look\n\nFile: src/a b.rs\n\nFrom src/a b.rs:\n```\nfn a() {}\n```");
        assert_eq!((files[0].name.as_str(), files[0].data.as_str()), ("image-1.jpg", "aGVsbG8="));
        assert_eq!(file_path(cwd, "file:///work/apple/x"), "/work/apple/x", "a folder whose name only starts the same");
        let (text, files) = message(cwd, &json!({"prompt":[{"type":"text","text":"x".repeat(TEXT + 1)}]})).unwrap();
        assert!(text.len() < 200 && files[0].name == "message.txt");
        assert!(message(cwd, &json!({"prompt":[]})).is_err());
        assert!(message(cwd, &json!({"prompt":[{"type":"audio","data":""}]})).is_err());
    }

    #[test]
    fn a_folder_confirmation_belongs_to_one_user_message() {
        let mut s = Session::default();
        let ask = || Some(("Allow abc".into(), "folder".into()));
        s.folder = ask();
        assert!(s.confirmation(&mut "Allow xyz\nwork".into()).is_none());
        let mut text = "Allow abc\r\nwork".to_owned();
        assert!(s.confirmation(&mut text).is_none());
        s.folder = ask();
        assert_eq!(s.confirmation(&mut text).as_deref(), Some("folder"));
        assert_eq!(text, "work");
    }

    #[test]
    fn questions_become_a_form_and_its_answers_come_back() {
        let questions = [json!({"header":"Store","question":"Which one?","options":[{"label":"SQLite","description":"One file"},{"label":"Files","description":null}],"multiSelect":false}),
            json!({"header":"Tests","question":"Which?","options":[{"label":"Unit"},{"label":"Live"}],"multiSelect":true})];
        let form = form(&questions);
        assert_eq!(form["properties"]["q1"]["oneOf"][0], json!({"const":"0","title":"SQLite","description":"One file"}));
        assert_eq!(form["properties"]["q2"]["items"]["anyOf"][1]["title"], "Live");
        let given = |content: Value| answers_of(&questions, &json!({"action":"accept","content":content}));
        assert_eq!(given(json!({"q1":"1","q2":["0","1"]})).unwrap(), [json!({"options":[1],"other":null}), json!({"options":[0,1],"other":null})]);
        assert!(given(json!({"q1":"1"})).is_none() && given(json!({"q1":"SQLite","q2":["0"]})).is_none());
        assert!(answers_of(&questions, &json!({"action":"decline"})).is_none());
    }

    #[test]
    fn a_step_shows_what_it_changes() {
        let root = String::from("project");
        let args = json!({"files":[{"path":"a.txt"},{"path":"new.txt"}]});
        assert_eq!(describe(&root, "edit_file", &args).0, "Edit a.txt and 1 more");
        let (title, kind, at) = describe(&root, "exec_command", &json!({"cmd":"npm\n  test"}));
        assert_eq!((title.as_str(), kind, at), ("npm test", "execute", json!([])));
        let both = sides(&root, "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n same\n--- old\n+++ new\n");
        assert_eq!((both.len(), both[0]["oldText"].as_str(), both[0]["newText"].as_str()), (1, Some("same\n-- old\n"), Some("same\n++ new\n")));
    }

    #[tokio::test(start_paused = true)]
    async fn stop_interrupts_preparation_before_the_message_is_queued() {
        let app = App::default();
        app.sessions.lock().unwrap().insert("chat".into(), Session { active: true, ..Session::default() });
        let (stop, cancel) = oneshot::channel();
        let preparing = async {
            stop.send(()).unwrap();
            tokio::time::sleep(Duration::from_secs(60)).await;
            panic!("the cancelled message would have been sent");
        };
        let start = tokio::time::Instant::now();
        let Ending::Done(_, result) = app.drive("chat", json!(1), cancel, &Default::default(), preparing).await else { panic!("not answered") };
        assert_eq!(result.unwrap_err().code, "stopped");
        assert_eq!(start.elapsed(), Duration::ZERO);
    }

    fn next_message(id: u64, files: usize) -> (Next, oneshot::Sender<()>) {
        let (stop, cancel) = oneshot::channel();
        let files = (0..files).map(|_| Upload { name: "a.png".into(), data: String::new() }).collect();
        (Next { id: json!(id), input: Value::Null, files, confirmed: None, text: "more".into(), cancel }, stop)
    }

    /// The app's Stop is answered at once, and the reply waits a moment for words meant for it. None came: it stops.
    #[tokio::test(start_paused = true)]
    async fn a_stop_with_no_words_after_it_stops_the_reply() {
        let app = App::default();
        app.sessions.lock().unwrap().insert("chat".into(), Session { active: true, task: Some("q".into()), ..Session::default() });
        let (stop, cancel) = oneshot::channel();
        let stopping = std::sync::atomic::AtomicBool::default();
        let replying = async { stop.send(()).unwrap(); std::future::pending::<Result<(), Error>>().await };
        let start = tokio::time::Instant::now();
        assert!(matches!(app.drive("chat", json!(1), cancel, &stopping, replying).await, Ending::Answered));
        assert!(start.elapsed() >= STEER_WAIT && stopping.load(Ordering::Relaxed), "it waited, then stopped");
        assert!(app.sessions.lock().unwrap()["chat"].held.is_none(), "no words are awaited any more");
    }

    /// Words with files cannot go into the running reply. It stops, and they are a message of their own.
    #[tokio::test(start_paused = true)]
    async fn words_with_files_after_a_stop_are_a_message_of_their_own() {
        let app = Arc::new(App::default());
        app.sessions.lock().unwrap().insert("chat".into(), Session { active: true, task: Some("q".into()), ..Session::default() });
        let (stop, cancel) = oneshot::channel();
        let stopping = std::sync::atomic::AtomicBool::default();
        // The app's next message comes while the reply waits.
        let other = app.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_millis(100)).await;
                let held = other.sessions.lock().unwrap().get_mut("chat").and_then(|s| s.held.take());
                if let Some(held) = held { assert!(held.send(next_message(2, 1).0).is_ok()); break; }
            }
        });
        let replying = async move { stop.send(()).unwrap(); std::future::pending::<Result<(), Error>>().await };
        let Ending::Next(next) = app.drive("chat", json!(1), cancel, &stopping, replying).await else { panic!("not handed on") };
        assert!(next.id == json!(2) && stopping.load(Ordering::Relaxed));
    }

    #[test]
    fn how_a_message_ends() {
        assert_eq!(ended(json!(1), Ok(()), None)["result"]["stopReason"], "end_turn");
        assert_eq!(ended(json!(1), Err(Error::new("stopped", "")), None)["result"]["stopReason"], "cancelled");
        let limit = ended(json!(1), Err(Error::new("usage_limit", "Gemini usage limit")), Some(1_798_761_599_000));
        assert_eq!((limit["error"]["code"].as_i64(), limit["error"]["data"]["resetsAt"].as_str()), (Some(-32003), Some("2026-12-31T23:59:59Z")));
        assert_eq!(ended(json!(1), Err(Error::new("folder", "No")), None)["error"]["code"], -32603, "not the code for signing in");
        assert_eq!((iso(951_782_400), iso(0)), ("2000-02-29T00:00:00Z".into(), "1970-01-01T00:00:00Z".into()));
    }

    #[test]
    fn only_programs_on_this_computer_are_offered_as_tools() {
        let servers = tool_servers(&json!({"mcpServers":[{"name":"t3-code","command":"/bin/t3","args":["mcp"],"env":[{"name":"KEY","value":"v"}]},{"type":"http","name":"web","url":"https://x.test"}]}));
        assert_eq!(servers.len(), 1);
        assert_eq!(servers["t3-code"], json!({"command":"/bin/t3","args":["mcp"],"env":{"KEY":"v"}}));
    }
}

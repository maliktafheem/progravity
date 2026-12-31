//! Progravity as an agent inside another app (T3 Code, Zed, JetBrains and others) through the Agent Client Protocol,
//! version 1, on stdin and stdout. The app shows the chat and passes on what its user does. The work, the Google
//! sign-in and the chats stay in Progravity, which starts in the tray when it is closed.
use super::{Error, Frame, Text, Value, adapters::{requests, rpc, rpc_error}, invalid, json};
#[cfg(not(test))]
use super::{Bridge, awake, bridge_call, open_task, output};
#[cfg(test)]
use tests::{Bridge, awake, bridge_call, open_task, output};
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
/// So long a message waits for the end of the work before it in its chat.
const STILL_OPEN: Duration = Duration::from_secs(10);
/// So long a message waits for Progravity after that ended by itself: a crash, or an update.
const BACK: Duration = Duration::from_secs(120);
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
    /// Its message has begun to be answered. Before that, words that follow it go with it.
    started: bool,
    /// The app stopped the message just now: its next one may be words for the reply that still runs.
    held: Option<oneshot::Sender<Next>>,
    /// A message that came while the reply before it was still ending.
    next: Option<Next>,
    /// How often words went into the running reply after a Stop. The app took its questions back with that Stop.
    words: u64,
    /// Words for a reply that was stopped before Gemini read them. They go with the next message.
    unread: Vec<String>,
    /// The answer style that the user chose before the first message.
    style: Option<String>,
    /// The app knows that the chat works in a copy of the folder.
    copy: bool,
}

/// A message of the app, before it goes to Progravity.
struct Next {
    id: Value,
    text: String,
    files: Vec<Upload>,
    confirmed: Option<String>,
    /// The command in it, until it is looked up, and what it adds to the message.
    command: Option<String>,
    extra: Value,
    cancel: oneshot::Receiver<()>,
}

impl Next {
    /// Puts what a command stands for in its place. False: the command is done, and nothing goes to Gemini.
    fn apply(&mut self, command: &str, does: &Value) -> bool {
        if does["said"] == true { return false; }
        if let (Some(send), Some(at)) = (does["send"].as_str(), self.text.rfind(command)) { self.text.replace_range(at..at + command.len(), send); }
        for key in ["goal", "makes"] { if does[key].is_string() { self.extra[key] = does[key].clone(); } }
        true
    }

    fn with_unread(&mut self, mut unread: Vec<String>) {
        unread.push(std::mem::take(&mut self.text));
        self.text = unread.join("\n\n");
    }

    /// This message together with the one before it, which Gemini never began to answer.
    fn after(mut self, text: String, mut files: Vec<Upload>, extra: Value, confirmed: Option<String>) -> Self {
        files.append(&mut self.files);
        self.files = files;
        if let Some(goal) = self.extra["goal"].as_str() { self.extra["goal"] = json!(format!("{text}\n\n{goal}")); }
        self.text = format!("{text}\n\n{}", self.text);
        for key in ["goal", "makes"] { if self.extra[key].is_null() && extra[key].is_string() { self.extra[key] = extra[key].clone(); } }
        self.confirmed = self.confirmed.or(confirmed);
        self
    }
}

/// How a message ended.
enum Ending {
    /// Its answer to the app.
    Done(Value, Result<(), Error>),
    /// Answered at the app's Stop, and stopped.
    Answered,
    /// Answered at the app's Stop, and the message after it is a message of its own.
    Next(Next),
    /// As before, but Gemini had not begun: both go as one message.
    Joined(Next),
}

#[derive(Default)]
struct App {
    name: Mutex<String>,
    /// The app can show a form, for Gemini's questions.
    forms: Mutex<bool>,
    /// Its own setting decides what it answers by itself.
    plain: Mutex<bool>,
    /// It has a place of its own for what Progravity itself has to say, and for a conversation that was shortened.
    notices: Mutex<bool>,
    compacts: Mutex<bool>,
    /// Words went into a running reply (`Session::words`).
    steered: tokio::sync::Notify,
    sessions: Mutex<HashMap<String, Session>>,
    /// What this side asked the app, until it answers.
    asked: Mutex<HashMap<String, oneshot::Sender<Value>>>,
    next: AtomicU64,
    /// Rows of an earlier run of this program have other ids.
    run: String,
}

/// The question goes with whoever waits for its answer.
struct Asked<'a>(&'a App, String);
impl Drop for Asked<'_> { fn drop(&mut self) { self.0.unask(&self.1); } }

impl App {
    fn id(&self) -> String { format!("{}-{}", self.run, self.next.fetch_add(1, Ordering::Relaxed)) }

    /// What Progravity offers, as this app shows it.
    async fn menu(&self) -> Result<Value, Error> {
        let mut menu = bridge_call("models_list", Value::Null).await?;
        menu["plain"] = json!(*self.plain.lock().unwrap());
        Ok(menu)
    }

    /// Nobody waits for this answer any more: the app takes the question away.
    fn unask(&self, id: &str) {
        if self.asked.lock().unwrap().remove(id).is_some() { let _ = output(&json!({"jsonrpc":"2.0","method":"$/cancel_request","params":{"requestId":id}})); }
    }

    /// How often words went into the running reply, and whether the app has stopped it now.
    fn stops(&self, key: &str) -> (u64, bool) { self.sessions.lock().unwrap().get(key).map_or((0, false), |s| (s.words, s.active && s.cancel.is_none())) }

    async fn ask(&self, key: &str, method: &str, mut params: Value) -> Value {
        params["sessionId"] = json!(key);
        loop {
            let words = self.stops(key).0;
            let (id, (send, answer)) = (self.id(), oneshot::channel());
            self.asked.lock().unwrap().insert(id.clone(), send);
            let _asked = Asked(self, id.clone());
            if output(&json!({"jsonrpc":"2.0","id":id,"method":method,"params":params})).is_err() { return Value::Null; }
            let answer = answer.await.unwrap_or_default();
            let result = &answer["result"];
            if result["action"] != "cancel" && result["outcome"]["outcome"] != "cancelled" { return answer; }
            // The user closed it, or the app took it back with its Stop, which may arrive right after. Words that go on
            // in the reply ask again; a real Stop ends whoever asks.
            if self.stops(key) == (words, false) { tokio::time::sleep(Duration::from_millis(300)).await; }
            if self.stops(key) == (words, false) { return answer; }
            loop {
                let steered = self.steered.notified();
                if self.stops(key).0 != words { break; }
                steered.await;
            }
        }
    }

    /// Something that Progravity itself has to say, beside Gemini's reply.
    fn note(&self, key: &str, title: &str, text: &str) -> Result<(), Error> {
        if *self.notices.lock().unwrap() { update(key, json!({"sessionUpdate":"notice","severity":"info","title":title,"description":text})) }
        else { say(key, format!("\n\n_{title}: {text}_\n\n")) }
    }

    /// The menus "/" and "$" of a chat.
    async fn commands(&self, key: &str, cwd: &str) {
        let Ok(list) = bridge_call("commands_list", json!({"cwd":cwd})).await else { return };
        let list: Vec<_> = list.as_array().into_iter().flatten().map(|c| {
            let mut shown = json!({"name":c["name"],"description":c["description"]});
            if c["hint"].as_str().is_some_and(|hint| !hint.is_empty()) { shown["input"] = json!({"hint":c["hint"]}); }
            shown
        }).collect();
        let _ = update(key, json!({"sessionUpdate":"available_commands_update","availableCommands":list}));
    }

    /// What a command does (Progravity's `command`), after its question to the user. `said`: it is done.
    async fn command(&self, key: &str, text: &str) -> Result<Value, Error> {
        awake().await?;
        let (cwd, chat) = self.sessions.lock().unwrap().get(key).map(|s| (s.cwd.clone(), (!s.new).then(|| key.to_owned()))).unwrap_or_default();
        let does = bridge_call("command", json!({"cwd":cwd,"chat":chat,"text":text})).await?;
        let said = json!({"said":true});
        if let Some(words) = does["say"].as_str() {
            if let (Some(style), Some(s)) = (does["style"].as_str(), self.sessions.lock().unwrap().get_mut(key)) { s.style = Some(style.into()); }
            if does["compacted"] == true && *self.compacts.lock().unwrap() { self.compacted(key, words)?; }
            else { say(key, format!("\n\n{words}\n\n"))?; }
            return Ok(said);
        }
        if let Some(asks) = does["asks"].as_str() {
            if self.decide(key, asks, does["about"].as_str().unwrap_or_default(), &["Yes", "No"]).await != Some(0) {
                say(key, "\n\nNothing was started.\n\n".into())?;
                return Ok(said);
            }
        }
        Ok(does)
    }

    fn compacted(&self, key: &str, summary: &str) -> Result<(), Error> {
        update(key, json!({"sessionUpdate":"compaction_update","compactionId":self.id(),"status":"completed","summary":summary}))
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

const SKILLS_NOTE: &str = "Gemini also used it for this reply. You can turn skills off in Gemini under Customize, Skills.";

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
        "write_stdin" => (match (args["kill"] == true, text("chars")) { (true, _) => "Stop a running command", (_, "") => "Wait for a running command", _ => "Type into a running command" }.into(), "execute", json!([])),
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

/// An app shows a step of this kind by its command, and a step without one stood there empty (T3 Code, live 2026-12-31).
fn raw_input(title: &str, kind: &str, args: &Value) -> Value {
    let mut input = args.clone();
    if kind == "execute" && input.is_object() { input["command"] = args["cmd"].as_str().unwrap_or(title).into(); }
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

/// A step that the app shows and that is not over. `by`: the number Progravity gave the call, once it runs.
struct Row { title: String, call: String, by: Option<u64> }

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
    /// The row that says what it waits for: its title, its call, what it says, and since when it says that.
    line: Option<(String, String, String, tokio::time::Instant)>,
    /// The question or plan the user has. An answer from elsewhere takes it back.
    request: Option<(String, tokio::task::AbortHandle)>,
    /// The subagents: each one's row, name and what the row says.
    agents: HashMap<String, (String, String, String)>,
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

/// How often the waiting row says something new.
const LINE_EVERY: Duration = Duration::from_secs(30);

impl Turn {
    fn id(&self) -> String { self.app.id() }

    fn row(&mut self, title: &str, kind: &str, at: Value, input: Value, content: Vec<Value>) -> Result<String, Error> {
        let call = self.id();
        update(&self.key, json!({"sessionUpdate":"tool_call","toolCallId":call,"title":title,"kind":kind,"status":"pending","locations":at,"rawInput":input,"content":content}))?;
        self.rows.push(Row { title: title.into(), call: call.clone(), by: None });
        Ok(call)
    }

    fn row_done(&self, call: &str, ok: bool, content: Option<Vec<Value>>, result: Value) -> Result<(), Error> {
        let mut change = json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":if ok { "completed" } else { "failed" }});
        if let Some(content) = content { change["content"] = content.into(); }
        if !result.is_null() { change["rawOutput"] = result; }
        update(&self.key, change)
    }

    /// What it waited for is over: Gemini goes on.
    fn unline(&mut self, now: Option<&str>) -> Result<(), Error> {
        let Some((_, call, ..)) = self.line.take() else { return Ok(()) };
        self.row_done(&call, true, now.map(|text| vec![words(text)]), Value::Null)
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
            "unfinished" => {
                let (app, body, id) = (self.app.clone(), data["body"].as_str().unwrap_or_default().to_owned(), data["id"].clone());
                self.wait("unfinished", async move {
                    let yes = app.decide(&key, "Go on with these subagents?", &format!("Subagents of this chat did not finish:\n\n{body}\n\nYour message goes out after your answer."), &["Yes, finish them", "Leave them"]).await == Some(0);
                    deliver(&key, "folder_answer", json!({"id":id,"allow":yes})).await;
                });
            }
            "queued" => {
                if let Some(root) = data["root"].as_str() { self.root = root.into(); }
                let mut copy = None;
                self.task = data["queued"].as_str().ok_or_else(|| invalid("Missing queue id."))?.into();
                if let Some(s) = self.app.sessions.lock().unwrap().get_mut(&key) {
                    s.new = false;
                    s.task = Some(self.task.clone());
                    if data["copy"] == true && !std::mem::replace(&mut s.copy, true) {
                        copy = Some(format!("Another chat works in the project folder, so this one works in its own copy: {}. Its changes come back into the project by themselves.", self.root));
                    }
                }
                if let Some(copy) = copy { self.app.note(&key, "A copy of the folder", &copy)?; }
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
                    ("Waiting for a free place".to_owned(), format!("Gemini works on as many chats as Progravity has places for. This one starts by itself when \u{201c}{chat}\u{201d} or another one ends."))
                } else if waits["user"] == true {
                    (waits["connect"].as_str().unwrap_or_default().to_owned(), "Progravity's window is open for that, because your Google sign-in and its setup stay there. This message goes on by itself afterwards.".into())
                } else if let Some(why) = waits["connect"].as_str() {
                    ("Waiting for Gemini".to_owned(), format!("{why} This message goes on by itself."))
                } else if let Some(status) = waits["status"].as_str() {
                    (status.trim_end_matches(['\u{2026}', '.']).to_owned(), "Gemini goes on by itself afterwards.".into())
                } else {
                    let at = waits["at"].as_str().map(|at| format!(", at {at}")).unwrap_or_default();
                    ("Waiting for Gemini's usage limit".to_owned(), format!("This account's Gemini usage is used up. Gemini goes on by itself when it resets{at}, \
                        or at once on another account when you switch in Progravity. Stop ends it."))
                };
                // One row for the whole wait. A command's last line changes all the time, and the app keeps every change.
                if let Some((_, call, says, since)) = self.line.as_mut().filter(|line| line.0 == title) {
                    if *says != why && since.elapsed() >= LINE_EVERY {
                        update(&key, json!({"sessionUpdate":"tool_call_update","toolCallId":call,"content":[words(&why)]}))?;
                        (*says, *since) = (why, tokio::time::Instant::now());
                    }
                    return Ok(());
                }
                self.unline(None)?;
                let call = self.row(&title, "other", json!([]), json!({}), vec![words(&why)])?;
                self.rows.pop();
                self.line = Some((title, call, why, tokio::time::Instant::now()));
            }
            "started" => {
                let wake = data["wake"] == true;
                self.unline(Some(if wake { "Gemini goes on." } else { "Its turn came." }))?;
                if let Some(s) = self.app.sessions.lock().unwrap().get_mut(&key) { s.started = true; }
                if wake {
                    say(&key, self.text.next(&self.last, true))?;
                    (self.text, self.last) = (Text::after(), String::new());
                }
            }
            "thought" => {
                self.unline(None)?;
                update(&key, json!({"sessionUpdate":"agent_thought_chunk","content":{"type":"text","text":format!("{}\n\n", data["text"].as_str().unwrap_or_default())}}))?;
            }
            "note" => self.app.note(&key, data["title"].as_str().unwrap_or("Progravity"), data["text"].as_str().unwrap_or_default())?,
            "context" => update(&key, json!({"sessionUpdate":"usage_update","used":data["used"],"size":data["size"]}))?,
            "compacted" => if *self.app.compacts.lock().unwrap() { self.app.compacted(&key, "Gemini goes on in a fresh conversation, from a summary of this chat.")?; },
            // The end of what Gemini did while this app could not show it.
            "meanwhile" => {
                self.unline(None)?;
                say(&key, format!("While this chat was closed, Gemini went on:\n\n{}\n\n---\n\n", data["text"].as_str().unwrap_or_default()))?;
            }
            "text" => {
                self.unline(None)?;
                self.last = data["text"].as_str().unwrap_or_default().into();
                say(&key, self.text.next(&self.last, data["whole"] == true))?;
            }
            "tool_started" => self.tool_started(data)?,
            "tool" => self.tool(data)?,
            "approval" => match data["ask"]["id"].as_u64() {
                Some(id) => self.approval(id, data)?,
                // Answered in Progravity, or stopped. Its step says how it went.
                None => if let Some(gone) = data["id"].as_u64().and_then(|id| self.asks.remove(&id)) { self.app.unask(&gone); },
            },
            "question" | "plan" | "step" | "agents" => self.question(event, data)?,
            "closed" => if let Some((_, asked)) = self.request.take_if(|(request, _)| data["request"] == request.as_str()) { asked.abort(); },
            "agent" => self.agent(data)?,
            "done" => {
                self.unline(None)?;
                say(&key, self.text.next(data["text"].as_str().unwrap_or_default(), true))?;
                // As under the reply in Progravity: an account skill can change how Gemini works.
                if data["skills"] == true { self.app.note(&key, "A skill from your Google account", SKILLS_NOTE)?; }
                if let Some(title) = data["title"].as_str() { update(&key, json!({"sessionUpdate":"session_info_update","title":title}))?; }
                if data["context"].is_object() { update(&key, json!({"sessionUpdate":"usage_update","used":data["context"]["used"],"size":data["context"]["size"]}))?; }
            }
            "error" => say(&key, self.text.next(&self.last.clone(), true))?,
            _ => {}
        }
        Ok(())
    }

    /// The call runs from now on. An approval has shown its row already.
    fn tool_started(&mut self, data: &Value) -> Result<(), Error> {
        self.unline(None)?;
        let (tool, args) = (data["name"].as_str().unwrap_or("tool"), &data["args"]);
        if tool == "update_plan" { return Ok(()); }
        say(&self.key, self.text.next(&self.last, true))?;
        let (title, kind, at) = describe(&self.root, tool, args);
        let known = self.rows.iter().position(|r| r.title == title && r.by.is_none());
        if known.is_none() { self.row(&title, kind, at, raw_input(&title, kind, args), vec![])?; }
        let at = known.unwrap_or(self.rows.len() - 1);
        self.rows[at].by = data["call"].as_u64();
        update(&self.key, json!({"sessionUpdate":"tool_call_update","toolCallId":self.rows[at].call,"status":"in_progress"}))
    }

    fn tool(&mut self, data: &Value) -> Result<(), Error> {
        self.unline(None)?;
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
        let by = data["call"].as_u64();
        let call = match self.rows.iter().position(|r| by.is_some() && r.by == by).or_else(|| self.rows.iter().position(|r| r.title == title && r.by.is_none())) {
            Some(at) => self.rows.remove(at).call,
            None => { let call = self.row(&title, kind, at, raw_input(&title, kind, args), vec![])?; self.rows.pop(); call }
        };
        let detail = |v: &Value| v["detail"].as_str().unwrap_or_default().to_owned();
        let text = detail(data);
        let mut content: Vec<Value> = data["files"].as_array().into_iter().flatten().map(detail).chain([text.clone()])
            .filter(|d| kind == "edit" && d.contains("@@")).flat_map(|d| sides(&self.root, &d)).collect();
        if content.is_empty() && !text.is_empty() { content.push(words(&if kind == "execute" { format!("```\n{text}\n```") } else { text.clone() })); }
        let summary = data["summary"].as_str().unwrap_or_default();
        if content.is_empty() && !summary.is_empty() { content.push(words(summary)); }
        self.row_done(&call, data["ok"] == true, Some(content), json!({"summary":summary,"output":text}))?;
        data["pictures"].as_array().into_iter().flatten().filter_map(Value::as_str).try_for_each(|picture| say(&self.key, format!("\n\n{picture}\n\n")))
    }

    fn approval(&mut self, id: u64, data: &Value) -> Result<(), Error> {
        say(&self.key, self.text.next(&self.last, true))?;
        let ask = &data["ask"];
        let (tool, args) = (ask["tool"].as_str().unwrap_or("tool"), &ask["args"]);
        let (mut title, kind, at) = describe(&self.root, tool, args);
        if let Some(handle) = ask["worker"].as_str() { title = format!("{}: {title}", self.agents.get(handle).map_or(handle, |(_, name, _)| name)); }
        let mut content = ask["diff"].as_array().cloned().unwrap_or_default();
        if ask["hidden"] == true { content.push(words("Lines with a path or account details are blanked here. Progravity shows them in full.")); }
        if ask["here"] == true {
            content.push(words("Review this in Progravity: your settings keep commands there."));
            return self.row(&title, kind, at, raw_input(&title, kind, args), content).map(|_| ());
        }
        let call = self.row(&title, kind, at.clone(), raw_input(&title, kind, args), content.clone())?;
        let (chat, task) = (self.key.clone(), self.task.clone());
        let (again, asked_data) = (self.again.clone(), data.clone());
        let asked = self.ask("session/request_permission", json!({
            "toolCall":{"toolCallId":call,"title":title,"kind":kind,"status":"pending","locations":at,"rawInput":raw_input(&title, kind, args),"content":content},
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
            _ if data["paused"] == true => "pending",
            Some("queued") => "pending", Some("done") => "completed", Some("failed" | "cancelled" | "interrupted") => "failed", _ => "in_progress",
        };
        let steps = match data["steps"].as_u64() { None | Some(0) => String::new(), Some(1) => "1 step".into(), Some(n) => format!("{n} steps") };
        // Why it waits or failed, or else its newest step.
        let says = if data["paused"] == true { "Paused in Progravity." } else { data["says"].as_str().unwrap_or_default() };
        let note = [steps.as_str(), says].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n");
        let shown = format!("{status}{note}");
        if self.agents.get(&handle).is_some_and(|(.., before)| *before == shown) { return Ok(()); }
        let content = if note.is_empty() { json!([]) } else { json!([words(&note)]) };
        let (call, name) = match self.agents.get(&handle) {
            Some((call, name, _)) => {
                update(&self.key, json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":status,"content":content}))?;
                (call.clone(), name.clone())
            }
            None => {
                let (call, name) = (self.id(), data["name"].as_str().unwrap_or(&handle).to_owned());
                let title = format!("Subagent {name}: {}", data["task"].as_str().unwrap_or_default());
                update(&self.key, json!({"sessionUpdate":"tool_call","toolCallId":call,"title":title,"kind":"other","status":status,"content":content}))?;
                (call, name)
            }
        };
        self.agents.insert(handle, (call, name, shown));
        Ok(())
    }

    /// Progravity ended by itself, and the task goes on there from its steps. Waits until it is back. False when the
    /// user quit it, or it does not come back.
    async fn back(&mut self) -> bool {
        // The user's quit empties the list of open tasks before the pipe ends.
        if !open_task(&self.key) { return false; }
        self.close();
        let _ = self.event("beat", &json!({"waits":{"status":"Progravity is starting again"}}));
        let key = &self.key;
        timeout(BACK, async {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                if !open_task(key) { return false; }
                if awake().await.is_ok() { return true; }
            }
        }).await == Ok(true)
    }

    /// Rows that nothing will finish any more.
    fn close(&mut self) {
        for id in self.asks.drain().map(|(_, id)| id) { self.app.unask(&id); }
        let _ = self.unline(None);
        for row in std::mem::take(&mut self.rows) { let _ = self.row_done(&row.call, false, None, Value::Null); }
        for (call, _, shown) in std::mem::take(&mut self.agents).into_values() {
            if shown.starts_with("completed") || shown.starts_with("failed") { continue; }
            let _ = update(&self.key, json!({"sessionUpdate":"tool_call_update","toolCallId":call,"status":"completed","content":[words("Your message ended while this subagent still worked.")]}));
        }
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
fn message(cwd: &str, params: &Value) -> Result<(String, Vec<Upload>, Option<String>), Error> {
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
    // An app may put text of its own before what its user wrote.
    let command = text.iter().rev().map(|part| part.trim()).find(|part| part.starts_with(['/', '$'])).map(str::to_owned);
    let mut text = text.join("\n\n");
    if text.len() > TEXT {
        use base64::Engine;
        files.push(Upload { name: "message.txt".into(), data: base64::engine::general_purpose::STANDARD.encode(&text) });
        text = "My message is long, so it is in the attached file message.txt. Read it in full and do what it says.".into();
    }
    if text.trim().is_empty() && files.is_empty() { return Err(invalid("Write a message first.")); }
    let command = command.filter(|c| text.contains(c));
    Ok((text, files, command))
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

async fn next_frame<T>(frames: &mut mpsc::UnboundedReceiver<T>) -> Result<Option<T>, tokio::time::error::Elapsed> {
    let slice = Duration::from_secs(10);
    let mut silent = Duration::ZERO;
    loop {
        let start = tokio::time::Instant::now();
        match timeout(slice, frames.recv()).await {
            Ok(frame) => return Ok(frame),
            Err(e) => {
                // Windows counts sleep in this clock. Give the pipe a full interval on resume.
                silent = if start.elapsed() > slice * 2 { Duration::ZERO } else { silent + slice };
                if silent >= SILENCE { return Err(e); }
            }
        }
    }
}

/// Sends the message and shows what comes until the task is over. The work before it in this chat may still be ending,
/// so it is sent again for some seconds then.
async fn work(turn: &mut Turn, input: Value, files: &[Upload]) -> Result<(), Error> {
    let start = tokio::time::Instant::now();
    let (mut input, mut files) = (input, files);
    let mut lost: Option<Error> = None;
    loop {
        match attempt(turn, input.clone(), files).await {
            Err(error) if error.code == "open" && start.elapsed() < STILL_OPEN => tokio::time::sleep(Duration::from_millis(500)).await,
            // Nothing goes on there after all, so the first reason stands.
            Err(error) if error.code == "gone" && lost.is_some() => return Err(lost.unwrap_or(error)),
            Err(error) if error.code == "lost" => {
                if !turn.back().await { return Err(error); }
                // One that Gemini never got goes out again as it is.
                if turn.app.sessions.lock().unwrap().get(&turn.key).is_some_and(|s| s.started) {
                    (input["attach"], input["chat"], input["files"], files) = (json!(true), json!(turn.key), json!([]), &[]);
                }
                lost = Some(error);
            }
            result => return result,
        }
    }
}

async fn attempt(turn: &mut Turn, mut input: Value, files: &[Upload]) -> Result<(), Error> {
    awake().await?;
    #[cfg(not(test))]
    let mut bridge = Bridge::connect().await?;
    #[cfg(test)]
    let mut bridge = tests::connect()?;
    let mut sent = vec![];
    for file in files { sent.push(send_file(&mut bridge, file).await?); }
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
            frame = next_frame(&mut frames) => Ok(frame),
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
            Err(_) => return Err(Error::new("lost", "Progravity closed while it worked on this. Look at what changed, then write again. It starts by itself.")),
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
        let mut next = Some(first);
        while let Some(mut message) = next.take() {
            let answer = match self.prepare(&key, &mut message).await {
                Ok(true) => {
                    let input = self.input(&key, &message);
                    let Next { id, text, files, confirmed, extra, cancel, .. } = message;
                    let mut turn = Turn::new(self.clone(), key.clone(), root.clone(), confirmed.clone());
                    let stopping = turn.stopping.clone();
                    let ending = self.drive(&key, id, cancel, &stopping, work(&mut turn, input, &files)).await;
                    turn.close();
                    match ending {
                        Ending::Done(id, result) => Some(ended(id, result, turn.resets)),
                        Ending::Answered => None,
                        Ending::Next(message) => { next = Some(message); None }
                        Ending::Joined(message) => { next = Some(message.after(text, files, extra, confirmed)); None }
                    }
                }
                Ok(false) => Some(ended(message.id, Ok(()), None)),
                Err(error) => Some(ended(message.id, Err(error), None)),
            };
            let mut sessions = self.sessions.lock().unwrap();
            if let Some(s) = sessions.get_mut(&key) {
                (s.task, s.started, s.held) = (None, false, None);
                next = next.or_else(|| s.next.take());
                if next.is_none() {
                    (s.active, s.cancel) = (false, None);
                    if s.closing { sessions.remove(&key); }
                }
            }
            drop(sessions);
            if let Some(answer) = answer { let _ = output(&answer); }
        }
    }

    /// Looks up the command in a message. False: it is done, and nothing goes to Gemini.
    async fn prepare(&self, key: &str, message: &mut Next) -> Result<bool, Error> {
        let Some(command) = message.command.take() else { return Ok(true) };
        let does = tokio::select! {
            biased;
            _ = &mut message.cancel => return Err(Error::new("stopped", "")),
            does = self.command(key, &command) => does?,
        };
        Ok(message.apply(&command, &does))
    }

    /// The message with the choices of its session, as Progravity takes it.
    fn input(&self, key: &str, message: &Next) -> Value {
        let sessions = self.sessions.lock().unwrap();
        let none = Session::default();
        let s = sessions.get(key).unwrap_or(&none);
        json!({"app":*self.name.lock().unwrap(),"app_decides":*self.plain.lock().unwrap(),"project":s.cwd,"chat":(!s.new).then_some(key),"new_chat":s.new.then_some(key),
            "prompt":message.text,"mode":s.mode,"model":s.model,"level":s.level,"tools":s.tools,"goal":message.extra["goal"],"makes":message.extra["makes"],
            "style":s.style.as_ref().filter(|_| s.new)})
    }

    /// Watches for the app's Stop from the start through the last frame. It is answered at once, and the reply goes on
    /// for a moment: T3 Code sends what its user writes as a Stop and then the message, which then reaches the reply as
    /// Steer does in Progravity's window. With no message the reply stops. One that cannot go into the reply (files, a
    /// goal) stops it too and is a message of its own, or goes with the first where Gemini had not begun. Before the
    /// queue has the message, nothing more of it is sent meanwhile, and dropping the pipe withdraws it.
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
            let (held, mut words) = oneshot::channel();
            let task = self.sessions.lock().unwrap().get_mut(key).and_then(|s| { s.held = Some(held); s.task.clone() });
            let _ = output(&ended(id.clone(), Err(Error::new("stopped", "")), None));
            let next = match timeout(STEER_WAIT, &mut words).await {
                Ok(next) => next.ok(),
                // A message that came in just now is on its way.
                Err(_) => if self.sessions.lock().unwrap().get_mut(key).is_some_and(|s| s.held.take().is_none()) { words.await.ok() } else { None },
            };
            let mut next = next;
            let mut goes_on = false;
            if let Some(message) = &mut next {
                if let Some(command) = message.command.take() {
                    // The reply goes on while the command does its part.
                    let mut over = None;
                    let does = {
                        let mut asked = std::pin::pin!(self.command(key, &command));
                        loop {
                            tokio::select! {
                                biased;
                                _ = &mut message.cancel => break None,
                                does = &mut asked => break Some(does),
                                result = &mut work, if task.is_some() && over.is_none() => over = Some(result),
                            }
                        }
                    };
                    let done = match does {
                        Some(Ok(does)) => !message.apply(&command, &does),
                        Some(Err(error)) => { let _ = say(key, format!("\n\n{}\n\n", error.message)); true }
                        // Stopped as well.
                        None => {
                            let _ = output(&ended(message.id.clone(), Err(Error::new("stopped", "")), None));
                            next = None;
                            false
                        }
                    };
                    match (next.take(), over) {
                        (Some(message), Some(result)) => return if done { Ending::Done(message.id, result) } else { Ending::Next(message) },
                        (None, Some(_)) => return Ending::Answered,
                        (message, None) => (next, goes_on) = (message, done),
                    }
                }
            }
            if let (Some(message), Some(task), false) = (&next, &task, goes_on) {
                goes_on = message.files.is_empty() && message.confirmed.is_none() && message.extra == json!({})
                    && bridge_call("chat_steer", json!({"chat":key,"task":task,"text":message.text})).await.is_ok();
            }
            if goes_on {
                if let Some(message) = next { (id, cancel) = (message.id, message.cancel); }
                if let Some(s) = self.sessions.lock().unwrap().get_mut(key) { s.words += 1; }
                self.steered.notify_waiters();
                continue;
            }
            stopping.store(true, Ordering::Relaxed);
            if let Some(task) = task {
                let _ = timeout(Duration::from_secs(5), async {
                    let stop = || bridge_call("chat_stop", json!({"chat":key,"task":task}));
                    let mut stopped = stop().await;
                    if stopped.is_err() { stopped = stop().await; }
                    let unread: Vec<String> = stopped.as_ref().ok().and_then(|s| serde_json::from_value(s["unread"].clone()).ok()).unwrap_or_default();
                    if let Some(message) = &mut next { message.with_unread(unread); }
                    else if let Some(s) = self.sessions.lock().unwrap().get_mut(key) { s.unread = unread; }
                    if stopped.is_err_and(|e| e.code == "disabled") && open_task(key) {
                        // It is starting again, and this task must not go on there.
                        let key = key.to_owned();
                        tokio::spawn(async move {
                            for _ in 0..BACK.as_secs() {
                                if bridge_call("chat_leave", json!({"chat":key})).await.is_ok() { break; }
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        });
                    }
                    // The same read goes on to the end of the reply.
                    work.as_mut().await
                }).await;
            }
            let began = self.sessions.lock().unwrap().get(key).is_some_and(|s| s.started);
            return match next { None => Ending::Answered, Some(message) if began => Ending::Next(message), Some(message) => Ending::Joined(message) };
        }
    }

    fn prompt(self: &Arc<Self>, id: Value, params: &Value, tasks: &mut JoinSet<()>) -> Result<(), Error> {
        let key = params["sessionId"].as_str().unwrap_or_default().to_owned();
        let mut sessions = self.sessions.lock().unwrap();
        let s = sessions.get_mut(&key).ok_or_else(|| invalid("That session does not exist."))?;
        // Right after the app's Stop, the reply still runs and waits for these words.
        let held = s.held.take();
        // Stopped, and still ending: the message waits for that.
        let ending = s.active && held.is_none();
        if ending && (s.cancel.is_some() || s.next.is_some()) { return Err(Error::new("busy", "Gemini still works on the last message of this chat.")); }
        let (mut text, files, command) = message(&s.cwd, params)?;
        let confirmed = s.confirmation(&mut text);
        let (signal, cancel) = oneshot::channel();
        (s.active, s.cancel) = (true, Some(signal));
        s.used = self.next.fetch_add(1, Ordering::Relaxed);
        let mut message = Next { id, text, files, confirmed, command, extra: json!({}), cancel };
        // One that only asks Progravity something brings Gemini nothing.
        if message.command.is_none() { message.with_unread(std::mem::take(&mut s.unread)); }
        if ending { s.next = Some(message); return Ok(()); }
        let root = s.cwd.clone();
        drop(sessions);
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

fn answered(id: Value, reply: Result<Value, Error>) -> Value {
    match reply {
        Ok(result) => rpc(id, result),
        Err(error) => rpc_error(id, if error.code == "invalid_request" { -32602 } else { -32603 }, &error.message),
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
                let can = &params["clientCapabilities"];
                *app.forms.lock().unwrap() = can["elicitation"]["form"].is_object();
                *app.notices.lock().unwrap() = can["session"]["notices"].is_object();
                *app.compacts.lock().unwrap() = can["session"]["compaction"].is_object();
                Ok(json!({"protocolVersion":1,"agentInfo":{"name":"progravity","title":"Progravity","version":env!("CARGO_PKG_VERSION")},"authMethods":[],
                    "agentCapabilities":{"loadSession":true,"promptCapabilities":{"image":true,"embeddedContext":true},
                        "sessionCapabilities":{"list":{},"resume":{},"close":{}}}}))
            }
            _ if !initialized => Err(invalid("Initialize the connection first.")),
            // Beside the others: Progravity may have to start first, and a Stop must not wait for that.
            "session/new" | "session/load" | "session/resume" | "session/list" | "session/set_mode" | "session/set_config_option" => {
                let (app, method, params) = (app.clone(), method.to_owned(), params.clone());
                tasks.spawn(async move {
                    let reply = match method.as_str() {
                        "session/list" => app.list(&params).await,
                        "session/set_mode" | "session/set_config_option" => app.set(&method, &params).await,
                        _ => app.open(&method, &params).await,
                    };
                    let opened = reply.as_ref().ok().filter(|_| matches!(method.as_str(), "session/new" | "session/load" | "session/resume"))
                        .and_then(|r| r["sessionId"].as_str().or(params["sessionId"].as_str()).map(str::to_owned));
                    let _ = output(&answered(id, reply));
                    if let Some(key) = opened { app.commands(&key, params["cwd"].as_str().unwrap_or_default()).await; }
                });
                continue;
            }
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
        output(&answered(id, reply))?;
    }
    // The app is gone, and with it whoever answers here.
    for s in app.sessions.lock().unwrap().values_mut() { if let Some(cancel) = s.cancel.take() { let _ = cancel.send(()); } }
    let _ = timeout(Duration::from_secs(5), async { while tasks.join_next().await.is_some() {} }).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge_proto::{self, Request};
    use tokio::io::{BufReader, DuplexStream};
    include!(concat!(env!("CARGO_MANIFEST_DIR"), "/src/chat/scenarios/known.rs"));

    pub(super) type Bridge = crate::Bridge<DuplexStream>;
    type Pipe = BufReader<DuplexStream>;
    // Each paused runtime runs on its own thread, including the adapter's spawned readers.
    thread_local! {
        static PIPES: std::cell::RefCell<Option<mpsc::UnboundedSender<Pipe>>> = const { std::cell::RefCell::new(None) };
        static OUTPUT: std::cell::RefCell<Vec<Value>> = const { std::cell::RefCell::new(Vec::new()) };
        /// Whether Progravity ended by itself.
        static OPEN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    pub(super) fn output(value: &Value) -> Result<(), Error> {
        OUTPUT.with_borrow_mut(|out| out.push(value.clone()));
        Ok(())
    }
    pub(super) async fn awake() -> Result<(), Error> { Ok(()) }
    pub(super) fn open_task(_: &str) -> bool { OPEN.get() }
    pub(super) fn connect() -> Result<Bridge, Error> {
        let (pipe, peer) = tokio::io::duplex(4096);
        let listen = PIPES.with_borrow(Clone::clone).ok_or_else(|| Error::new("disabled", "No test listener"))?;
        listen.send(BufReader::new(peer)).unwrap();
        Ok(Bridge { pipe: BufReader::new(pipe), sequence: 0 })
    }
    pub(super) async fn bridge_call(method: &str, params: Value) -> Result<Value, Error> {
        connect()?.call(method, params).await
    }

    fn listen() -> (Arc<App>, mpsc::UnboundedReceiver<Pipe>) {
        let (tx, rx) = mpsc::unbounded_channel();
        PIPES.set(Some(tx));
        OUTPUT.set(Vec::new());
        OPEN.set(false);
        let app = Arc::new(App::default());
        app.sessions.lock().unwrap().insert("chat".into(), Session::default());
        *app.forms.lock().unwrap() = true;
        (app, rx)
    }

    async fn read(pipe: &mut Pipe, method: &str) -> Request {
        let req: Request = bridge_proto::parse(&bridge_proto::read(pipe).await.unwrap().unwrap()).unwrap();
        assert_eq!(req.method, method);
        req
    }
    async fn write(pipe: &mut Pipe, frame: Value) { bridge_proto::write(pipe.get_mut(), &frame).await.unwrap(); }
    fn prompt(app: &Arc<App>, tasks: &mut JoinSet<()>, id: u32) -> Result<(), Error> {
        let mut parts = vec![json!({"type":"text","text":format!("words-{id}")})];
        if id == 1 { parts.push(json!({"type":"image","mimeType":"image/jpeg","data":"YQ=="})); }
        app.prompt(json!(id), &json!({"sessionId":"chat","prompt":parts}), tasks)
    }

    async fn begin(app: &Arc<App>, pipes: &mut mpsc::UnboundedReceiver<Pipe>, tasks: &mut JoinSet<()>) -> Pipe {
        prompt(app, tasks, 1).unwrap();
        let mut pipe = pipes.recv().await.unwrap();
        let req = read(&mut pipe, "file_add").await;
        assert_eq!(req.params["data"], "YQ==");
        write(&mut pipe, json!({"id":req.id,"result":{"attachment":"picture"}})).await;
        let req = read(&mut pipe, "chat_send").await;
        assert_eq!(req.params["files"], json!(["picture"]));
        assert_eq!(req.params["prompt"], "words-1");
        write(&mut pipe, json!({"id":req.id,"event":"queued","data":{"queued":"q"}})).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        assert_eq!(app.sessions.lock().unwrap()["chat"].task.as_deref(), Some("q"));
        pipe
    }

    fn response(id: u32) -> Value {
        OUTPUT.with_borrow(|out| {
            let mut answers = out.iter().filter(|v| v["id"] == id);
            let message = answers.next().unwrap().clone();
            assert!(answers.next().is_none());
            message
        })
    }

    #[tokio::test(start_paused = true)]
    async fn a_slow_pipe_then_a_lost_pipe_gives_one_reason() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_secs(50)).await;
            write(&mut pipe, json!({"id":"2","event":"beat","data":{}})).await;
        }
        drop(pipe);
        tasks.join_all().await;
        assert!(response(1)["error"]["message"].as_str().unwrap().contains("closed"));
    }

    /// A crash in the middle: the request stays open, and shows what goes on there. A message that never got to Gemini
    /// goes out again instead.
    #[tokio::test(start_paused = true)]
    async fn a_crash_of_progravity_does_not_end_the_message() {
        for started in [true, false] {
            let (app, mut pipes) = listen();
            OPEN.set(true);
            let mut tasks = JoinSet::new();
            let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
            if started {
                write(&mut pipe, json!({"id":"2","event":"started","data":{}})).await;
                write(&mut pipe, json!({"id":"2","event":"text","data":{"text":"Half an"}})).await;
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            drop(pipe);
            let mut pipe = pipes.recv().await.unwrap();
            if !started { let req = read(&mut pipe, "file_add").await; write(&mut pipe, json!({"id":req.id,"result":{"attachment":"picture"}})).await; }
            let req = read(&mut pipe, "chat_send").await;
            assert_eq!((req.params["attach"] == true, req.params["prompt"].as_str(), req.params["files"].as_array().unwrap().len()), (started, Some("words-1"), usize::from(!started)));
            for (event, data) in [("queued", json!({"queued":"q2"})), ("meanwhile", json!({"text":"Step one."})), ("started", json!({"wake":true})), ("done", json!({"text":"All done."}))] {
                write(&mut pipe, json!({"id":req.id,"event":event,"data":data})).await;
            }
            write(&mut pipe, json!({"id":req.id,"result":{}})).await;
            tasks.join_all().await;
            assert_eq!(response(1)["result"]["stopReason"], "end_turn");
            let said: String = shown("agent_message_chunk").iter().map(|v| v["content"]["text"].as_str().unwrap().to_owned()).collect();
            assert!(said.contains("Gemini went on:\n\nStep one.") && said.ends_with("All done."), "{said}");
            assert!(shown("tool_call").iter().any(|row| row["title"] == "Progravity is starting again"));
        }
    }

    #[tokio::test(start_paused = true)]
    async fn night_run_sleep_during_a_prompt() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
        tokio::time::advance(Duration::from_secs(7200)).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        if app.sessions.lock().unwrap()["chat"].active {
            write(&mut pipe, json!({"id":"2","event":"beat","data":{}})).await;
            write(&mut pipe, json!({"id":"2","result":{}})).await;
        }
        tasks.join_all().await;
        let reply = response(1);
        let lost = reply["error"]["message"].as_str().is_some_and(|s| s.contains("stopped answering"));
        assert_eq!(lost, KNOWN_FAULTS.contains(&"A12-06"), "A12-06: {reply}");
        if lost { return; }
        assert_eq!(reply["result"]["stopReason"], "end_turn", "{reply}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_prompt_during_slow_stop_is_kept() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
        app.cancel("chat");
        let mut stop = pipes.recv().await.unwrap();
        let req = read(&mut stop, "chat_stop").await;
        write(&mut stop, json!({"id":req.id,"result":{}})).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let accepted = prompt(&app, &mut tasks, 2);
        tokio::time::sleep(Duration::from_millis(2500)).await;
        write(&mut pipe, json!({"id":"2","error":{"code":"stopped","message":"Stopped."}})).await;
        let refused = accepted.as_ref().is_err_and(|e| e.code == "busy");
        assert_eq!(refused, KNOWN_FAULTS.contains(&"A4-04"), "A4-04");
        if refused {
            tasks.join_all().await;
            assert_eq!(response(1)["result"]["stopReason"], "cancelled");
            return;
        }
        accepted.unwrap();
        let mut next = pipes.recv().await.unwrap();
        let req = read(&mut next, "chat_send").await;
        assert_eq!(req.params["prompt"], "words-2");
        write(&mut next, json!({"id":req.id,"result":{}})).await;
        tasks.join_all().await;
        assert_eq!(response(1)["result"]["stopReason"], "cancelled");
        assert_eq!(response(2)["result"]["stopReason"], "end_turn");
    }

    #[tokio::test(start_paused = true)]
    async fn words_that_gemini_had_not_read_at_a_stop_go_with_the_next_message() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
        app.cancel("chat");
        answer(&mut pipes, "chat_stop", json!({"unread":["also count"]})).await;
        write(&mut pipe, json!({"id":"2","error":{"code":"stopped","message":"Stopped."}})).await;
        while tasks.join_next().await.is_some() {}
        for (id, words) in [(2, "also count\n\nwords-2"), (3, "words-3")] {
            prompt(&app, &mut tasks, id).unwrap();
            assert_eq!(answer(&mut pipes, "chat_send", json!({})).await["prompt"], words);
            while tasks.join_next().await.is_some() {}
        }
    }

    #[tokio::test(start_paused = true)]
    async fn steering_during_upload_keeps_both_messages_and_the_picture() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        prompt(&app, &mut tasks, 1).unwrap();
        let mut first = pipes.recv().await.unwrap();
        read(&mut first, "file_add").await;
        app.cancel("chat");
        tokio::time::sleep(Duration::from_millis(200)).await;
        prompt(&app, &mut tasks, 2).unwrap();
        let mut next = pipes.recv().await.unwrap();
        let req: Request = bridge_proto::parse(&bridge_proto::read(&mut next).await.unwrap().unwrap()).unwrap();
        let sent = if req.method == "file_add" {
            assert_eq!(req.params["data"], "YQ==");
            write(&mut next, json!({"id":req.id,"result":{"attachment":"picture"}})).await;
            read(&mut next, "chat_send").await
        } else { req };
        assert_eq!(sent.method, "chat_send");
        write(&mut next, json!({"id":sent.id,"result":{}})).await;
        tasks.join_all().await;
        assert_eq!(response(1)["result"]["stopReason"], "cancelled");
        assert_eq!(response(2)["result"]["stopReason"], "end_turn");
        let lost = sent.params["files"] == json!([]) && sent.params["prompt"] == "words-2";
        assert_eq!(lost, KNOWN_FAULTS.contains(&"A4-02"), "A4-02");
        if lost { return; }
        assert_eq!(sent.params["files"], json!(["picture"]));
        let words = sent.params["prompt"].as_str().unwrap();
        assert!(words.split_once("words-1").unwrap().1.contains("words-2"));
    }

    #[tokio::test(start_paused = true)]
    async fn steering_with_a_form_open_asks_again() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
        write(&mut pipe, json!({"id":"2","event":"step","data":{"request":"step","step":{"command":"test"}}})).await;
        tokio::time::sleep(Duration::from_millis(1)).await;
        app.cancel("chat");
        let (_, answer) = app.asked.lock().unwrap().drain().next().unwrap();
        answer.send(json!({"result":{"action":"cancel"}})).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        prompt(&app, &mut tasks, 2).unwrap();
        let mut skipped = false;
        loop {
            let mut call = pipes.recv().await.unwrap();
            let req: Request = bridge_proto::parse(&bridge_proto::read(&mut call).await.unwrap().unwrap()).unwrap();
            write(&mut call, json!({"id":req.id,"result":{}})).await;
            if req.method == "chat_steer" {
                assert_eq!(req.params["text"], "words-2");
                break;
            }
            assert_eq!(req.method, "chat_step");
            assert_eq!(req.params["done"], false);
            skipped = true;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
        let asked_again = app.asked.lock().unwrap().len();
        write(&mut pipe, json!({"id":"2","result":{}})).await;
        tasks.join_all().await;
        assert_eq!(response(2)["result"]["stopReason"], "end_turn");
        assert_eq!((skipped, asked_again), if KNOWN_FAULTS.contains(&"A4-10") { (true, 0) } else { (false, 1) }, "A4-10");
    }

    /// The parts of a chat that already works: words, `beside` the bridge's answers.
    async fn answer(pipes: &mut mpsc::UnboundedReceiver<Pipe>, method: &str, result: Value) -> Value {
        let mut call = pipes.recv().await.unwrap();
        let req = read(&mut call, method).await;
        write(&mut call, json!({"id":req.id,"result":result})).await;
        req.params
    }
    fn say_in(app: &Arc<App>, tasks: &mut JoinSet<()>, id: u32, text: &str) {
        app.prompt(json!(id), &json!({"sessionId":"chat","prompt":[{"type":"text","text":"About this app."},{"type":"text","text":text}]}), tasks).unwrap();
    }
    fn shown(kind: &str) -> Vec<Value> {
        OUTPUT.with_borrow(|out| out.iter().map(|v| v["params"]["update"].clone()).filter(|u| u["sessionUpdate"] == kind).collect())
    }

    #[tokio::test(start_paused = true)]
    async fn a_command_is_answered_without_gemini_also_while_it_works() {
        let (app, mut pipes) = listen();
        let mut tasks = JoinSet::new();
        say_in(&app, &mut tasks, 7, "/usage");
        assert_eq!(answer(&mut pipes, "command", json!({"say":"40% used"})).await["text"], "/usage");
        while tasks.join_next().await.is_some() {}
        assert_eq!(response(7)["result"]["stopReason"], "end_turn");
        assert!(shown("agent_message_chunk")[0]["content"]["text"].as_str().unwrap().contains("40% used"));

        let mut pipe = begin(&app, &mut pipes, &mut tasks).await;
        app.cancel("chat");
        tokio::time::sleep(Duration::from_millis(200)).await;
        say_in(&app, &mut tasks, 2, "/btw why?");
        answer(&mut pipes, "command", json!({"say":"Because."})).await;
        tokio::time::sleep(Duration::from_millis(10)).await;
        // A saved command goes into the reply as the words it stands for.
        app.cancel("chat");
        tokio::time::sleep(Duration::from_millis(200)).await;
        say_in(&app, &mut tasks, 3, "/fix it");
        answer(&mut pipes, "command", json!({"send":"Fix it well."})).await;
        assert_eq!(answer(&mut pipes, "chat_steer", json!({})).await["text"], "About this app.\n\nFix it well.");
        write(&mut pipe, json!({"id":"2","result":{}})).await;
        while tasks.join_next().await.is_some() {}
        let ends: Vec<_> = (1..4).map(|id| response(id)["result"]["stopReason"].clone()).collect();
        assert_eq!(ends, ["cancelled", "cancelled", "end_turn"]);
    }

    #[tokio::test(start_paused = true)]
    async fn a_picture_is_made_only_after_a_yes() {
        let (app, mut pipes) = listen();
        for (id, yes) in [(1, false), (2, true)] {
            let mut tasks = JoinSet::new();
            say_in(&app, &mut tasks, id, "/imagine a cat");
            answer(&mut pipes, "command", json!({"asks":"Make this image?","about":"a cat","makes":"image","send":"Generate an image: a cat"})).await;
            tokio::time::sleep(Duration::from_millis(1)).await;
            let (_, form) = app.asked.lock().unwrap().drain().next().unwrap();
            form.send(json!({"result":{"action":"accept","content":{"answer":if yes { "0" } else { "1" }}}})).unwrap();
            if yes {
                let sent = answer(&mut pipes, "chat_send", json!({})).await;
                assert!(sent["makes"] == "image" && sent["prompt"].as_str().unwrap().ends_with("Generate an image: a cat"), "{sent}");
            }
            while tasks.join_next().await.is_some() {}
            assert_eq!(response(id)["result"]["stopReason"], "end_turn");
        }
    }

    /// Two calls with the same words keep their own rows, and an approval's row is the one that then runs.
    #[tokio::test]
    async fn a_row_belongs_to_its_call() {
        let (app, _pipes) = listen();
        let mut turn = Turn::new(app, "chat".into(), "project".into(), None);
        let step = |call: u64| json!({"call":call,"name":"exec_command","args":{"cmd":"npm test"},"ok":call == 1});
        let ask = json!({"ask":{"id":5,"tool":"exec_command","args":{"cmd":"npm test"}}});
        turn.event("approval", &ask).unwrap();
        for (event, call) in [("tool_started", 1), ("tool_started", 2), ("tool", 2), ("tool", 1)] { turn.event(event, &step(call)).unwrap(); }
        let rows: Vec<_> = shown("tool_call").iter().map(|r| r["toolCallId"].clone()).collect();
        let ends: Vec<_> = shown("tool_call_update").iter().map(|r| (r["toolCallId"].clone(), r["status"].as_str().unwrap().to_owned())).collect();
        assert_eq!(rows.len(), 2);
        let row = |i: usize, status: &str| (rows[i].clone(), status.to_owned());
        assert_eq!(ends, [row(0, "in_progress"), row(1, "in_progress"), row(1, "failed"), row(0, "completed")]);
        turn.event("beat", &json!({"waits":{"status":"No answer. Trying again\u{2026}"}})).unwrap();
        assert_eq!(shown("tool_call").last().unwrap()["title"], "No answer. Trying again");
        turn.event("thought", &json!({"text":"Reading"})).unwrap();
        assert!(turn.line.is_none() && shown("agent_thought_chunk").len() == 1);
    }

    /// A wait is one row, however often the command's last line changes.
    #[tokio::test(start_paused = true)]
    async fn a_long_wait_is_one_row() {
        let (app, _pipes) = listen();
        let mut turn = Turn::new(app, "chat".into(), "project".into(), None);
        for tick in 0..13 {
            turn.event("beat", &json!({"waits":{"commands":[format!("npm test ({} s) tick {tick}", tick * 5)]}})).unwrap();
            tokio::time::advance(Duration::from_secs(5)).await;
        }
        turn.event("started", &json!({"wake":true})).unwrap();
        let told: Vec<_> = shown("tool_call_update").iter().map(|u| u["content"][0]["content"]["text"].as_str().unwrap().lines().next().unwrap().to_owned()).collect();
        assert_eq!((shown("tool_call").len(), told), (1, vec!["`npm test (30 s) tick 6`".into(), "`npm test (60 s) tick 12`".into(), "Gemini goes on.".to_owned()]));
    }

    /// A subagent's row says why it waits or what it did last, its approval names it, and none stays open.
    #[tokio::test]
    async fn a_subagents_row_says_where_it_stands() {
        let (app, _pipes) = listen();
        let mut turn = Turn::new(app, "chat".into(), "project".into(), None);
        for (handle, status, steps, says) in [("agent-1", "running", 0, json!(null)), ("agent-2", "queued", 0, json!("Starts after Fix cart.")),
            ("agent-1", "running", 2, json!("read_file a.ts: 40 lines")), ("agent-1", "running", 2, json!("read_file a.ts: 40 lines")), ("agent-3", "failed", 1, json!("It got no further."))] {
            turn.event("agent", &json!({"handle":handle,"name":if handle == "agent-1" { json!("Fix cart") } else { json!(null) },"task":"T","status":status,"steps":steps,"says":says})).unwrap();
        }
        turn.event("approval", &json!({"ask":{"id":5,"tool":"exec_command","worker":"agent-1","args":{"cmd":"npm test"}}})).unwrap();
        let rows = shown("tool_call");
        let text = |row: &Value| row["content"][0]["content"]["text"].as_str().unwrap_or_default().to_owned();
        assert_eq!((rows[0]["title"].as_str().unwrap(), text(&rows[1]), text(&rows[2])), ("Subagent Fix cart: T", "Starts after Fix cart.".into(), "1 step\nIt got no further.".into()));
        assert!(rows[3]["title"].as_str().unwrap().starts_with("Fix cart: "), "{}", rows[3]);
        let told = shown("tool_call_update");
        assert_eq!((told.len(), text(&told[0])), (1, "2 steps\nread_file a.ts: 40 lines".into()), "the same twice is told once");
        turn.close();
        let open: Vec<_> = shown("tool_call_update").into_iter().skip(1).filter(|u| [&rows[0], &rows[1]].iter().any(|r| r["toolCallId"] == u["toolCallId"])).collect();
        assert_eq!(open.len(), 2);
        assert!(open.iter().all(|u| u["status"] == "completed"));
    }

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
        let (text, files, _) = message(cwd, &json!({"prompt":[{"type":"text","text":"Look"},{"type":"resource_link","uri":inside,"name":"a b.rs"},
            {"type":"resource","resource":{"uri":inside,"text":"fn a() {}"}},{"type":"image","mimeType":"image/jpeg","data":"aGVsbG8="}]})).unwrap();
        assert_eq!(text, "Look\n\nFile: src/a b.rs\n\nFrom src/a b.rs:\n```\nfn a() {}\n```");
        assert_eq!((files[0].name.as_str(), files[0].data.as_str()), ("image-1.jpg", "aGVsbG8="));
        assert_eq!(file_path(cwd, "file:///work/apple/x"), "/work/apple/x", "a folder whose name only starts the same");
        let (text, files, _) = message(cwd, &json!({"prompt":[{"type":"text","text":"x".repeat(TEXT + 1)}]})).unwrap();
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
        for (args, says) in [(json!({"session_id":1,"chars":""}), "Wait for a running command"), (json!({"session_id":1,"kill":true}), "Stop a running command"), (json!({"session_id":1,"chars":"y\n"}), "Type into a running command")] {
            let (title, kind, _) = describe(&root, "write_stdin", &args);
            assert_eq!((title.as_str(), raw_input(&title, kind, &args)["command"].as_str()), (says, Some(says)));
        }
        let (title, kind, at) = describe(&root, "exec_command", &json!({"cmd":"npm\n  test"}));
        assert_eq!((title.as_str(), kind, at), ("npm test", "execute", json!([])));
        let both = sides(&root, "--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n same\n--- old\n+++ new\n");
        assert_eq!((both.len(), both[0]["oldText"].as_str(), both[0]["newText"].as_str()), (1, Some("same\n-- old\n"), Some("same\n++ new\n")));
    }

    #[tokio::test(start_paused = true)]
    async fn sleep_does_not_break_the_bridge() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let task = tokio::spawn(async move { next_frame(&mut rx).await });
        tokio::task::yield_now().await;
        tokio::time::advance(Duration::from_secs(7200)).await;
        tokio::task::yield_now().await;
        tx.send("beat").unwrap();
        assert_eq!(task.await.unwrap().unwrap(), Some("beat"));
        let (_tx, mut rx) = mpsc::unbounded_channel::<()>();
        assert!(next_frame(&mut rx).await.is_err());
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
        assert!(matches!(app.drive("chat", json!(1), cancel, &Default::default(), preparing).await, Ending::Answered));
        assert_eq!(response(1)["result"]["stopReason"], "cancelled");
        assert_eq!(start.elapsed().as_secs(), STEER_WAIT.as_secs(), "only for words that belong to it");
    }

    fn next_message(id: u64, files: usize) -> (Next, oneshot::Sender<()>) {
        let (stop, cancel) = oneshot::channel();
        let files = (0..files).map(|_| Upload { name: "a.png".into(), data: String::new() }).collect();
        (Next { id: json!(id), files, confirmed: None, text: "more".into(), command: None, extra: json!({}), cancel }, stop)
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
        app.sessions.lock().unwrap().insert("chat".into(), Session { active: true, started: true, task: Some("q".into()), ..Session::default() });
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

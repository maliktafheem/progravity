//! Owner-only desktop bridge. All requests use the registered chat and queue APIs.
use crate::{api, attach, connected, bridge_proto::{self as wire, Error, Frame, Request}, bridge_windows as win, chat, store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use std::{io, path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, time::Duration};
use tauri::{AppHandle, Emitter, Listener, Webview};
use tokio::{io::{AsyncWrite, BufReader}, net::windows::named_pipe::NamedPipeServer, sync::{mpsc, Semaphore}, task::{JoinHandle, JoinSet}, time::timeout};

mod commands;

/// One message holds one connection until its reply is done, and other apps queue several.
const CLIENT_LIMIT: usize = 32;
const AUTH_TIMEOUT: Duration = Duration::from_secs(5);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const TURN_TIMEOUT: Duration = Duration::from_secs(60 * 20);
/// How often a program that waits for a person hears that the app is still there. It also shows when the program is gone.
const BEAT: Duration = if cfg!(test) { Duration::from_millis(200) } else { Duration::from_secs(5) };
const UNAVAILABLE: &str = "The local bridge is disabled.";

struct Server {
    task: JoinHandle<()>,
    data: PathBuf,
    clients: Arc<AtomicUsize>,
}

static SERVER: Mutex<Option<Server>> = Mutex::new(None);
static CONFIGURE: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Clone, Serialize)]
pub struct LocalBridgeStatus {
    enabled: bool,
    allow_full_access: bool,
    /// Commands of another app's chats are approved in this window all the same.
    ask_here: bool,
    /// The program that other apps start, when it is there.
    program: Option<String>,
    running: bool,
    pipe_name: String,
    connected_clients: usize,
}

fn status() -> Result<LocalBridgeStatus, String> {
    let pipe_name = win::pipe_name(&win::current_sid()?);
    let (enabled, allow_full_access) = api::bridge_settings();
    let server = SERVER.lock().unwrap();
    let active = server.as_ref().filter(|server| !server.task.is_finished());
    let program = std::env::current_exe().ok().map(|exe| exe.with_file_name("progravity-cli.exe"))
        .filter(|path| path.is_file()).map(|path| crate::browse::display_path(&path));
    Ok(LocalBridgeStatus { enabled, allow_full_access, ask_here: api::settings().local_bridge_ask_here, program, running: active.is_some(), pipe_name,
        connected_clients: active.map_or(0, |server| server.clients.load(Ordering::Relaxed)) })
}

#[tauri::command]
pub fn local_bridge_status(webview: Webview) -> Result<LocalBridgeStatus, String> {
    attach::main_only(&webview)?;
    status()
}

#[tauri::command]
pub async fn local_bridge_set(app: AppHandle, webview: Webview, enabled: bool, allow_full_access: Option<bool>, ask_here: Option<bool>) -> Result<LocalBridgeStatus, String> {
    attach::main_only(&webview)?;
    let _configure = CONFIGURE.lock().await;
    let save = || api::update_settings(|s| {
        s.local_bridge_enabled = enabled;
        if let Some(allowed) = allow_full_access { s.local_bridge_allow_full_access = allowed; }
        if let Some(here) = ask_here { s.local_bridge_ask_here = here; }
    });
    if enabled && !status()?.running {
        stop().await;
        start(app.clone(), save)?;
    } else {
        save()?;
    }
    let withdrawn = chat::interaction::withdraw_bridge_turns(api::bridge_settings());
    if !enabled {
        // Clients whose waiting turn was withdrawn read why and hang up before the pipe closes.
        for _ in 0..20 {
            if withdrawn == 0 || status().map_or(true, |s| s.connected_clients == 0) { break; }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        stop().await;
    }
    let status = status()?;
    let _ = app.emit_to("main", "local-bridge-changed", &status);
    Ok(status)
}

pub fn init(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let _configure = CONFIGURE.lock().await;
        if api::bridge_settings().0 {
            if !status().is_ok_and(|s| s.running) && start(app.clone(), || Ok(())).is_err() {
                crate::log::add("local bridge: owner-only listener did not start".into());
            }
        } else if let Ok(data) = store::data_dir() { win::remove_token(&data); }
    });
}

fn start(app: AppHandle, persist: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
    let data = store::data_dir()?;
    let sid = win::current_sid()?;
    let name = win::pipe_name(&sid);
    let pipe = win::create_pipe(&name, &sid, true)?;
    let mut random = [0; 32];
    getrandom::fill(&mut random).map_err(|_| "Could not generate the local bridge token.")?;
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    win::save_token(&data, &sid, &token)?;
    if let Err(error) = persist() {
        win::remove_token(&data);
        return Err(error);
    }
    let hash = Sha256::digest(&token).into();
    let clients = Arc::new(AtomicUsize::new(0));
    let count = clients.clone();
    let task = tokio::spawn(async move { accept(app, name, sid, pipe, hash, count).await; });
    *SERVER.lock().unwrap() = Some(Server { task, data, clients });
    Ok(())
}

fn abort() -> Option<JoinHandle<()>> {
    let server = SERVER.lock().unwrap().take()?;
    server.task.abort();
    win::remove_token(&server.data);
    Some(server.task)
}

async fn stop() {
    if let Some(task) = abort() { let _ = task.await; }
}

pub fn shutdown() {
    drop(abort());
}

async fn accept(app: AppHandle, name: String, sid: String, mut pipe: NamedPipeServer, hash: [u8; 32], count: Arc<AtomicUsize>) {
    let clients = Arc::new(Semaphore::new(CLIENT_LIMIT));
    let mut tasks = JoinSet::new();
    loop {
        tokio::select! {
            _ = tasks.join_next(), if !tasks.is_empty() => {}
            connected = pipe.connect() => {
                if connected.is_err() { break; }
                let Ok(next) = win::create_pipe(&name, &sid, false) else { break };
                let connection = std::mem::replace(&mut pipe, next);
                let Ok(permit) = clients.clone().try_acquire_owned() else { continue };
                let count = count.clone();
                let app = app.clone();
                tasks.spawn(async move {
                    let _permit = permit;
                    let _ = serve(connection, hash, |request, writer| {
                        let app = app.clone();
                        async move { handle(app, request, writer).await }
                    }, count).await;
                });
            }
        }
    }
}

struct Connected(Arc<AtomicUsize>);
impl Drop for Connected {
    fn drop(&mut self) { self.0.fetch_sub(1, Ordering::Relaxed); }
}

type Writer = tokio::io::WriteHalf<NamedPipeServer>;

async fn serve<F, Fut>(pipe: NamedPipeServer, hash: [u8; 32], dispatch: F, count: Arc<AtomicUsize>) -> io::Result<()>
where
    F: Fn(Request, Writer) -> Fut,
    Fut: std::future::Future<Output = io::Result<Writer>>,
{
    let (reader, mut writer) = tokio::io::split(pipe);
    let mut reader = BufReader::new(reader);
    let Some(first) = timeout(AUTH_TIMEOUT, wire::read(&mut reader)).await?? else { return Ok(()) };
    let request: Request = wire::parse(&first)?;
    if request.method != "auth" || !valid_request_id(&request.id) { return Ok(()); }
    if !authenticated(&request, hash) {
        return send(&mut writer, &Frame::Error { id: request.id, error: Error::new("unauthorized", "Local bridge authentication failed.") }).await;
    }
    count.fetch_add(1, Ordering::Relaxed);
    let _connected = Connected(count);
    send(&mut writer, &Frame::Result { id: request.id, result: json!({"authenticated": true}) }).await?;
    let mut uploads = received::Uploads::default();
    while let Some(line) = timeout(TURN_TIMEOUT, wire::read(&mut reader)).await?? {
        let request: Request = wire::parse(&line)?;
        if !valid_request_id(&request.id) || request.method.len() > 64 {
            send(&mut writer, &Frame::Error { id: String::new(), error: invalid("Invalid request id or method.") }).await?;
            continue;
        }
        if request.method == "file_add" {
            let frame = match uploads.add(&request.params) {
                Ok(result) => Frame::Result { id: request.id, result },
                Err(error) => Frame::Error { id: request.id, error },
            };
            send(&mut writer, &frame).await?;
            continue;
        }
        let sending = request.method == "chat_send";
        if sending && !uploads.owns(&request.params) {
            send(&mut writer, &Frame::Error { id: request.id, error: invalid("Attach files on this connection first.") }).await?;
            continue;
        }
        if request.method == "command" || request.method == "chat_send" && request.params["app"].is_string() {
            // Control requests use a second connection. A closed pipe cancels this request,
            // even before a folder, sign-in or queue acknowledgement reaches the client.
            tokio::select! {
                biased;
                _ = tokio::io::AsyncBufReadExt::fill_buf(&mut reader) => return Ok(()),
                result = dispatch(request, writer) => writer = result?,
            }
        } else { writer = dispatch(request, writer).await?; }
        if sending { uploads = received::Uploads::default(); }
    }
    Ok(())
}

fn valid_request_id(id: &str) -> bool { !id.is_empty() && id.len() <= 128 }

fn authenticated(request: &Request, hash: [u8; 32]) -> bool {
    let Some(token) = request.params["token"].as_str().filter(|token| token.len() == 64) else { return false };
    let digest: [u8; 32] = Sha256::digest(token).into();
    bool::from(hash.ct_eq(&digest))
}

async fn send(writer: &mut (impl AsyncWrite + Unpin), frame: &Frame) -> io::Result<()> {
    timeout(SEND_TIMEOUT, wire::write(writer, frame)).await?
}

fn invalid(message: &str) -> Error { Error::new("invalid_request", message) }
fn busy(message: &str) -> Error { Error::new("busy", message) }

fn parameters<T: serde::de::DeserializeOwned>(value: Value) -> Result<T, Error> {
    serde_json::from_value(value).map_err(|_| invalid("Invalid parameters for this method."))
}

fn field<'a>(params: &'a Value, key: &str) -> Result<&'a str, Error> {
    params[key].as_str().filter(|s| !s.is_empty()).ok_or_else(|| invalid("A required parameter is missing."))
}

fn registered<'a>(projects: &'a [store::Project], requested: &str) -> Result<&'a store::Project, Error> {
    let direct = projects.iter().find(|project| project.id == requested);
    let project = direct.or_else(|| {
        let identity = plain_folder(requested)?;
        projects.iter().find(|project| project.path == identity)
    });
    project.ok_or_else(|| Error::new("unknown_project", "Choose a registered Progravity project."))
}

/// A folder on this computer named by its own path, as the store keeps it: no way through a link, a network share or `..`.
pub(crate) fn plain_folder(requested: &str) -> Option<String> {
    let path = Path::new(requested);
    use std::path::{Component, Prefix};
    let local_drive = matches!(path.components().next(), Some(Component::Prefix(prefix))
        if matches!(prefix.kind(), Prefix::Disk(_) | Prefix::VerbatimDisk(_)));
    if !local_drive || !path.is_absolute()
        || path.components().any(|part| part == std::path::Component::ParentDir)
        || crate::files::check_folder_links(path).is_err()
    { return None; }
    let canonical = path.canonicalize().ok()?;
    crate::tools::check_project_root(&canonical).ok()?;
    Some(crate::browse::display_path(&canonical))
}

/// The user chose a folder of its own for the chat (a worktree). A copy that the app made for work beside another chat
/// comes back by itself, so such a chat stays open to other apps.
fn apart(chat: &store::Chat) -> bool { chat.worktree.as_ref().is_some_and(|w| !w.is_copy()) }

fn chat_details(id: &str) -> Result<store::Chat, Error> {
    store::owner_chat(id).filter(|c| c.parent.is_none()).ok_or_else(|| invalid("Choose an existing chat."))
}

fn scrub(text: &str, root: &Path, limit: usize) -> String {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) { end -= 1; }
    let text = &text[..end];
    let private = crate::shell::private_output(root)(text);
    let accounts = chat::account_details();
    private.split_inclusive('\n').map(|line| {
        let lower = line.to_lowercase();
        if accounts.iter().any(|account| lower.contains(account)) {
            if line.ends_with('\n') { "[Account details hidden]\n" } else { "[Account details hidden]" }
        } else { line }
    }).collect()
}

/// The texts inside a call's arguments or a question, each hidden on its own so that the shape stays.
fn scrub_value(value: &Value, root: &Path, limit: usize) -> Value {
    match value {
        Value::String(text) => json!(scrub(text, root, limit)),
        Value::Array(items) => items.iter().take(200).map(|item| scrub_value(item, root, limit)).collect(),
        Value::Object(fields) => fields.iter().map(|(key, item)| (key.clone(), scrub_value(item, root, limit))).collect::<serde_json::Map<_, _>>().into(),
        other => other.clone(),
    }
}

fn safe_title(title: &str) -> String { scrub(title, Path::new(""), 640) }

fn summary(chat: &Value) -> Value {
    json!({"id": chat["id"], "project": chat["project"], "title": safe_title(chat["title"].as_str().unwrap_or_default()),
        "updated": chat["updated"], "archived": chat["archived"], "waiting": chat["waiting"]})
}

fn bridge_models() -> Value {
    let models = chat::models();
    let modes = models["modes"].as_array().into_iter().flatten().take(64).filter_map(|mode| {
        let label = mode["label"].as_str().or_else(|| mode["mode"].as_str())?;
        let levels: Vec<_> = mode["levels"].as_array().into_iter().flatten().take(16)
            .filter_map(|level| level.as_str().or_else(|| level["label"].as_str()).map(safe_title)).collect();
        // What Gemini has chosen now, for a program that shows a choice before the first message.
        let level = mode["levels"].as_array().into_iter().flatten().find(|level| level["on"] == true).and_then(|level| level["label"].as_str()).map(safe_title);
        Some(json!({"label": safe_title(label), "levels": levels, "on": mode["on"] == true, "level": level}))
    }).collect::<Vec<_>>();
    json!({"modes": modes, "full_access": api::bridge_settings().1})
}

fn call(app: Option<&AppHandle>, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "status" => Ok(json!({"connection": crate::connect::current(), "account": app.map(|app| safe_title(&crate::accounts::active_label(app))),
            "models": bridge_models()})),
        "models_list" => {
            let mut menu = bridge_models();
            menu["waits_for_user"] = json!(app.and_then(crate::startup::trouble).is_some_and(|(_, user)| user));
            Ok(menu)
        }
        // The folders only for a program that shows chats by folder, not for another model that lists projects.
        "projects_list" => Ok(json!(store::projects().iter().take(500).map(|p| {
            let mut project = json!({"id": p.id, "name": safe_title(&p.name)});
            if params["paths"] == true { project["path"] = json!(p.path); }
            project
        }).collect::<Vec<_>>())),
        "commands_list" => Ok(commands::list(&params)),
        "project_resolve" => Ok(json!({"id": registered(&store::projects(), field(&params, "project")?)?.id})),
        "chats_list" => {
            let projects = store::projects();
            let project = params["project"].as_str().map(|id| registered(&projects, id)).transpose()?;
            Ok(json!(store::chat_list().iter().filter(|c| project.is_none_or(|p| c["project"] == p.id)).take(200).map(summary).collect::<Vec<_>>()))
        }
        "chat_get" => {
            let chat = chat_details(field(&params, "chat")?)?;
            if let Some(cwd) = params.get("cwd") {
                if registered(&store::projects(), cwd.as_str().unwrap_or_default())?.id != chat.project || apart(&chat) {
                    return Err(invalid("Open this session in its own project folder."));
                }
            }
            let project = store::workspace_project(&chat.project, Some(&chat.id)).map_err(|_| Error::new("unknown_project", "The chat's project is unavailable."))?;
            let root = Path::new(&project.path);
            // Older ones page by page: `before` is the first message a program has.
            let end = params["before"].as_str().and_then(|id| chat.messages.iter().position(|m| m.id == id)).unwrap_or(chat.messages.len());
            let messages = chat.messages[..end].iter().rev().take(40).map(|message| {
                let reply = crate::agents::blocks_markdown(&message.blocks);
                let text = if message.role == "gemini" { &reply } else { &message.text };
                json!({"id": message.id, "role": message.role, "time": message.time, "text": scrub(text, root, 8192)})
            }).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>();
            Ok(json!({"chat": summary(&chat.summary()), "messages": messages, "more": end > 40, "mode": chat.permission, "choice": chat.turn_choice, "context": context(&chat)}))
        }
        "chat_stop" => {
            let chat = chat_details(field(&params, "chat")?)?;
            let unread = chat::stop_bridge_turn(&chat.id, field(&params, "task")?, true).map_err(|_| busy("That turn is no longer active."))?;
            Ok(json!({"unread": unread}))
        }
        "chat_approve" => {
            #[derive(Deserialize)]
            struct Approval { chat: String, id: u64, allow: bool, reason: Option<String> }
            let p: Approval = parameters(params)?;
            let chat = chat_details(&p.chat)?;
            let app = app.ok_or_else(|| Error::new("disabled", UNAVAILABLE))?;
            let ask = chat::open_asks(&chat.id).into_iter().find(|open| open["ask"]["id"] == p.id)
                .ok_or_else(|| Error::new("gone", "That question is no longer open."))?;
            // A no is always welcome.
            if p.allow && !connected::may_answer(&chat.id, ask["ask"]["tool"].as_str().unwrap_or_default()) {
                return Err(Error::new("ask_here", "Approve this in Progravity."));
            }
            chat::approve_from(app, Some(&chat.id), p.id, p.allow, p.reason.as_deref(), false).map_err(|_| invalid("That approval or reason is invalid."))?;
            Ok(json!({}))
        }
        "chat_answer" => {
            #[derive(Deserialize)]
            struct Answers { chat: String, request: String, answers: Vec<chat::interaction::Answer> }
            let p: Answers = parameters(params)?;
            chat::interaction::answer_question(&chat_details(&p.chat)?.id, &p.request, p.answers).map_err(|e| Error::new("gone", e))?;
            Ok(json!({}))
        }
        "chat_dismiss" => {
            chat::interaction::dismiss_request(&chat_details(field(&params, "chat")?)?.id, field(&params, "request")?).map_err(|e| Error::new("gone", e))?;
            Ok(json!({}))
        }
        "chat_step" => {
            chat::interaction::settle_step(&chat_details(field(&params, "chat")?)?.id, field(&params, "request")?, params["done"] == true).map_err(|e| Error::new("gone", e))?;
            Ok(json!({}))
        }
        // Without `keep` none of them starts.
        "chat_agents" => {
            let keep: Option<Vec<usize>> = parameters(params["keep"].clone())?;
            crate::agents::proposal::decide(&chat_details(field(&params, "chat")?)?.id, field(&params, "request")?, keep.as_deref()).map_err(|e| Error::new("gone", e))?;
            Ok(json!({}))
        }
        "account_limit" => {
            let app = app.ok_or_else(|| Error::new("disabled", UNAVAILABLE))?;
            crate::accounts::answer_limit(app, params["turn"].as_u64().unwrap_or_default(), params["accept"] == true).map_err(|e| Error::new("gone", e))?;
            Ok(json!({}))
        }
        // Stopped there while Progravity was starting again.
        "chat_leave" => {
            let chat = chat_details(field(&params, "chat")?)?.id;
            chat::stop_left_work(&chat, None).map_err(|e| Error::new("gone", e))?;
            Ok(json!({}))
        }
        "folder_answer" => {
            if connected::answer(field(&params, "id")?, params["allow"] == true) { Ok(json!({})) }
            else { Err(Error::new("gone", "Nobody waits for that answer any more.")) }
        }
        _ => Err(invalid("Unknown local bridge method.")),
    }
}

/// How full the chat's conversation is, as the app counts it, and where it goes on from a summary.
fn context(chat: &store::Chat) -> Value {
    let size = api::settings().compact_at.map_or(crate::tokens::WINDOW, u64::from);
    json!({"used": crate::tokens::conversation(chat.context_share().0), "size": size})
}

/// Files that arrive in pieces, because a frame holds 1 MiB.
mod received {
    use super::{Error, Value, attach, invalid, json};
    use base64::Engine;
    use std::{sync::Mutex, time::{Duration, Instant}};

    const MOST: usize = 20 * 1024 * 1024;
    struct Part { id: u64, name: String, bytes: Vec<u8>, at: Instant }

    /// Only this pipe can finish or claim its uploads. A failed prompt or disconnect releases them.
    #[derive(Default)]
    pub struct Uploads { partial: Vec<u64>, ready: Vec<String> }
    impl Uploads {
        pub fn owns(&self, params: &Value) -> bool {
            params["files"].as_array().into_iter().flatten().all(|v| self.ready.iter().any(|id| v == id))
        }

        pub fn add(&mut self, params: &Value) -> Result<Value, Error> {
            if !crate::api::bridge_settings().0 { return Err(Error::new("disabled", super::UNAVAILABLE)); }
            let file = params["file"].as_u64();
            if file.is_some_and(|id| !self.partial.contains(&id)) { return Err(invalid("That file belongs to another connection.")); }
            let result = add(super::field(params, "name")?, file, params["data"].as_str().unwrap_or_default(), params["last"] == true)?;
            if let Some(id) = result["file"].as_u64().filter(|_| file.is_none()) { self.partial.push(id); }
            if let Some(id) = result["attachment"].as_str() { self.ready.push(id.into()); }
            Ok(result)
        }
    }
    impl Drop for Uploads {
        fn drop(&mut self) {
            PARTS.lock().unwrap().1.retain(|p| !self.partial.contains(&p.id));
            for id in &self.ready { attach::drop_received(id); }
        }
    }
    static PARTS: Mutex<(u64, Vec<Part>)> = Mutex::new((0, Vec::new()));

    /// The next piece in base64. The first one opens the file, the last one gives the id for the message.
    pub fn add(name: &str, file: Option<u64>, data: &str, last: bool) -> Result<Value, Error> {
        let bytes = base64::engine::general_purpose::STANDARD.decode(data).map_err(|_| invalid("The file's data is not base64."))?;
        let mut parts = PARTS.lock().unwrap();
        let (next, open) = &mut *parts;
        open.retain(|p| p.at.elapsed() < Duration::from_secs(60));
        let at = match file {
            Some(id) => open.iter().position(|p| p.id == id).ok_or_else(|| invalid("That file is no longer being sent."))?,
            None if open.len() >= 8 => return Err(Error::new("busy", "Too many files are being sent at once.")),
            None => {
                *next += 1;
                open.push(Part { id: *next, name: name.chars().take(200).collect(), bytes: vec![], at: Instant::now() });
                open.len() - 1
            }
        };
        if open[at].bytes.len() + bytes.len() > MOST { open.remove(at); return Err(invalid("A file may have up to 20 MB.")); }
        open[at].bytes.extend(bytes);
        open[at].at = Instant::now();
        if !last { return Ok(json!({"file": open[at].id})); }
        let part = open.remove(at);
        drop(parts);
        attach::received(&part.name, &part.bytes).map(|id| json!({"attachment": id})).map_err(|e| invalid(&e))
    }

    #[test]
    fn a_file_in_pieces_is_bounded_and_belongs_together() {
        let first = add("a.png", None, "aGVs", false).unwrap()["file"].as_u64();
        assert!(add("a.png", first, "no base64!", false).is_err());
        assert!(add("a.png", Some(u64::MAX), "bG8=", true).is_err());
        let parts = PARTS.lock().unwrap();
        assert_eq!(parts.1.iter().find(|p| Some(p.id) == first).unwrap().bytes, b"hel");
    }
}

#[derive(Deserialize)]
struct TurnInput {
    project: String, chat: Option<String>, prompt: String, mode: Option<chat::Permission>, model: Option<String>, level: Option<String>,
    /// The app a person works in, when the program speaks for one (`progravity-cli acp`). Its request stays open
    /// until the task is over: through questions that wait for the user, and replies that go on by themselves.
    #[serde(default)]
    app: Option<String>,
    /// That app answers approvals by its own setting, which Progravity cannot read.
    #[serde(default)]
    app_decides: bool,
    /// The id that a new chat gets, because the app already calls it by that.
    #[serde(default)]
    new_chat: Option<String>,
    /// Progravity ended by itself in the middle of this app's task: show what goes on there now, and send nothing.
    #[serde(default)]
    attach: bool,
    /// From `file_add`.
    #[serde(default)]
    files: Vec<String>,
    /// Tools that the app offers, as MCP servers.
    #[serde(default)]
    tools: std::collections::BTreeMap<String, Value>,
    /// From a command (`commands.rs`): the goal that this message starts, what the user said yes to making, and the
    /// answer style of a new chat.
    #[serde(default)]
    goal: Option<String>,
    #[serde(default)]
    makes: Option<String>,
    #[serde(default)]
    style: Option<String>,
}

fn permission(requested: Option<chat::Permission>, allow_full_access: bool) -> Result<chat::Permission, Error> {
    let requested = requested.unwrap_or(chat::Permission::Plan);
    if requested == chat::Permission::FullAccess && !allow_full_access {
        return Err(Error::new("mode_disallowed", "Full access is disabled for the local bridge."));
    }
    Ok(requested)
}

async fn handle(app: AppHandle, request: Request, mut writer: Writer) -> io::Result<Writer> {
    let (enabled, full_access) = api::bridge_settings();
    let result = if !enabled {
        Err(Error::new("disabled", UNAVAILABLE))
    } else if request.method == "chat_send" {
        stream_request(&app, &request.id, request.params, full_access, &mut writer).await
    } else if matches!(request.method.as_str(), "chat_approve" | "chat_answer" | "chat_dismiss" | "chat_mode" | "chat_step" | "chat_agents" | "chat_plan" | "account_limit" | "chat_stop" | "chat_steer")
        && !owns_task(&request.method, &request.params) {
        Err(Error::new("gone", "That request no longer owns this chat."))
    } else if request.method == "chat_mode" {
        change_mode(request.params, full_access).await
    } else if request.method == "chat_steer" {
        steer(request.params).await
    } else if request.method == "command" {
        commands::run(&app, request.params).await
    } else if request.method == "chat_plan" {
        decide_plan(request.params, full_access).await
    } else {
        call(Some(&app), &request.method, request.params)
    };
    let frame = match result {
        Ok(result) => Frame::Result { id: request.id, result },
        Err(error) => Frame::Error { id: request.id, error },
    };
    send(&mut writer, &frame).await?;
    Ok(writer)
}

/// Replies travel over a second pipe. Only the original stream received this queue id.
fn owns_task(method: &str, params: &Value) -> bool {
    let Some(chat) = params["chat"].as_str() else { return false };
    let Some(task) = params["task"].as_str() else { return false };
    if !connected::owns(chat, task) { return false; }
    let turn = connected::turn(chat);
    match method {
        "chat_stop" => true,
        "account_limit" => turn.is_some() && turn == params["turn"].as_u64(),
        "chat_mode" => connected::has(chat),
        _ => turn.is_some() && (method == "chat_approve" || connected::has(chat)),
    }
}

fn permission_allowed(mode: chat::Permission) -> Result<(), Error> {
    let (enabled, full) = api::bridge_settings();
    if !enabled { return Err(Error::new("disabled", UNAVAILABLE)); }
    permission(Some(mode), full).map(|_| ())
}

async fn change_mode(params: Value, full_access: bool) -> Result<Value, Error> {
    let mode = permission(Some(parameters(params["mode"].clone())?), full_access)?;
    chat::bridge_mode(field(&params, "chat")?, field(&params, "task")?, mode).await.map_err(|e| invalid(&e))?;
    Ok(json!({}))
}

async fn steer(params: Value) -> Result<Value, Error> {
    let text = field(&params, "text")?.trim();
    if text.is_empty() { return Err(invalid("Provide a non-empty prompt.")); }
    let id = chat::bridge_steer(field(&params, "chat")?, field(&params, "task")?, text).await.map_err(|e| busy(&e))?;
    Ok(json!({"id": id}))
}

async fn decide_plan(params: Value, full_access: bool) -> Result<Value, Error> {
    #[derive(Deserialize)]
    struct Plan { chat: String, request: String, mode: Option<chat::Permission>, feedback: Option<String> }
    let p: Plan = parameters(params)?;
    let mode = p.mode.map(|mode| permission(Some(mode), full_access)).transpose()?;
    chat::interaction::decide_plan(&chat_details(&p.chat)?.id, &p.request, mode, p.feedback, None).await.map_err(|e| Error::new("gone", e))?;
    Ok(json!({}))
}

const EVENTS: [&str; 11] = ["chat-started", "chat", "chat-tool-started", "chat-tool", "chat-approval", "chat-input", "chat-withdrawn", "chat-tool-updated", "agent", "account-limit", "account-continued"];

struct Stream {
    app: AppHandle,
    listener_ids: Vec<tauri::EventId>,
    lost: Arc<tokio::sync::Notify>,
    events: mpsc::Receiver<(&'static str, Value)>,
}

impl Stream {
    fn new(app: &AppHandle, chat: &str) -> Self {
        let (sender, events) = mpsc::channel(256);
        let lost = Arc::new(tokio::sync::Notify::new());
        let listener_ids = EVENTS.into_iter().map(|name| {
            let sender = sender.clone();
            let lost = lost.clone();
            let chat = chat.to_owned();
            app.listen_any(name, move |event| {
                if event.payload().len() > wire::MAX_FRAME {
                    #[derive(Deserialize)]
                    struct Target<'a> { #[serde(borrow)] chat: Option<&'a str> }
                    if serde_json::from_str::<Target>(event.payload()).is_ok_and(|t| t.chat == Some(chat.as_str())) {
                        lost.notify_one();
                    }
                    return;
                }
                if let Ok(payload) = serde_json::from_str::<Value>(event.payload()) {
                    let of = if name == "agent" { &payload["parent"] } else { &payload["chat"] };
                    if of.as_str() == Some(&chat) && sender.try_send((name, payload)).is_err() {
                        lost.notify_one();
                    }
                }
            })
        }).collect();
        Self { app: app.clone(), listener_ids, events, lost }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        for id in self.listener_ids.drain(..) { self.app.unlisten(id); }
    }
}

async fn send_event(writer: &mut Writer, id: &str, event: &str, data: Value) -> Result<(), Error> {
    send(writer, &Frame::Event { id: id.into(), event: event.into(), data }).await
        .map_err(|_| Error::new("internal", "Could not send the local bridge event."))
}

/// Asks the user in their app before the message goes out. The question goes away with the app.
async fn agreed(event: &str, mut data: Value, id: &str, writer: &mut Writer) -> Result<bool, Error> {
    let mut ask = connected::Ask::new();
    data["id"] = json!(ask.id);
    send_event(writer, id, event, data).await?;
    let mut beat = tokio::time::interval(BEAT);
    loop {
        tokio::select! {
            biased;
            yes = &mut ask.answer => return Ok(yes == Ok(true)),
            _ = beat.tick() => send_event(writer, id, "beat", Value::Null).await?,
        }
    }
}

/// Whether Gemini may work in a new folder.
async fn folder(path: &str, id: &str, writer: &mut Writer) -> Result<store::Project, Error> {
    if !agreed("folder", json!({"path": path}), id, writer).await? { return Err(Error::new("folder", "You did not allow this folder, so Gemini did not start.")); }
    if plain_folder(path).as_deref() != Some(path) { return Err(invalid("The folder changed while you were asked.")); }
    connected::add_folder(path).map_err(|e| Error::new("folder", e))
}

/// Subagents of the chat that stopped, or whose changes are not in the project: only the user lets them go on, and the
/// app they sit in has no button for it.
async fn unfinished(chat: &str, root: &Path, id: &str, writer: &mut Writer) -> Result<(), Error> {
    let (handles, lines): (Vec<_>, Vec<_>) = crate::agents::unfinished(chat).into_iter().unzip();
    if handles.is_empty() { return Ok(()); }
    let yes = agreed("unfinished", json!({"body": scrub(&lines.join("\n"), root, 4096)}), id, writer).await?;
    let trouble = crate::agents::settle_unfinished(chat, &handles, yes).await;
    if !trouble.is_empty() { send_event(writer, id, "note", json!({"title":"Subagents", "text":scrub(&trouble.join(" "), root, 2048)})).await?; }
    Ok(())
}

/// Waits until Gemini can take a message: Progravity may have started just now for this app. Only the user can sign
/// in or finish the setup, and only in this window, so it opens for that and the message goes on afterwards.
async fn gemini(app: &AppHandle, model: bool, id: &str, writer: &mut Writer) -> Result<(), Error> {
    let mut opened = false;
    // The queue waits for the connection. Without a model nothing goes into it.
    while crate::connect::current() != "connected" || !model && chat::models()["modes"].as_array().is_none_or(Vec::is_empty) || crate::startup::trouble(app).is_some_and(|(_, user)| user) {
        let waits = chat::interaction::waits_for(app, "");
        opened = open_window(app, &waits, opened);
        send_event(writer, id, "beat", json!({"waits":waits})).await?;
        tokio::time::sleep(Duration::from_secs(2)).await;
    }
    Ok(())
}

/// What the task still waits for once its reply is over, so the app does not look stuck.
fn left(chat: &str) -> Value {
    if chat::wake::at_limit(chat) { return json!({"limit": true, "until": chat::interaction::held_until()}); }
    let commands = crate::shell::left_running(chat);
    if commands.is_empty() { json!({"rest": true}) } else { json!({"commands": commands}) }
}

/// Shows Progravity once for what only the user can do there.
fn open_window(app: &AppHandle, waits: &Value, opened: bool) -> bool {
    if opened || waits["user"] != true { return opened; }
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || crate::show_main(&handle));
    true
}

async fn stream_request(app: &AppHandle, id: &str, params: Value, full_access: bool, writer: &mut Writer) -> Result<Value, Error> {
    let input: TurnInput = parameters(params)?;
    if input.attach { return attach(app, id, input, writer).await; }
    let permission = permission(input.mode, full_access)?;
    if input.prompt.trim().is_empty() && input.files.is_empty() { return Err(invalid("Provide a non-empty prompt.")); }
    chat::interaction::check_queued_text(&input.prompt).map_err(|_| invalid("Gemini makes pictures, videos, music and deep research only from Progravity's own window."))?;
    let name = input.app.as_deref().map(connected::app_name);
    let known = registered(&store::projects(), &input.project).cloned();
    if input.chat.is_some() && known.is_err() { return Err(invalid("Open this session in its own project folder.")); }
    let project = match (known, &name) {
        (Err(error), Some(_)) if error.code == "unknown_project" => match connected::known_folder(&input.project) {
            Err(Some(why)) => return Err(Error::new("folder", why)),
            Ok(project) => project,
            Err(None) => {
                let path = plain_folder(&input.project).ok_or_else(|| invalid("Open this folder by its own local path."))?;
                folder(&path, id, writer).await?
            }
        },
        (known, _) => known?,
    };
    if let Some(chat) = &input.chat {
        let c = chat_details(chat)?;
        if c.project != project.id || c.archived || c.harness_run.is_some() || name.is_some() && apart(&c) {
            return Err(invalid("Choose an open chat in its own project folder."));
        }
    }
    let root = crate::files::workspace_root(&project.id, input.chat.as_deref())
        .map_err(|_| invalid("Choose an available project and chat."))?;
    if name.is_some() {
        gemini(app, input.model.is_some(), id, writer).await?;
        chat::clear_way(app, input.chat.as_deref()).map_err(|e| busy(&e))?;
    }
    permission_allowed(permission)?;
    if let Some(chat) = input.chat.as_deref().filter(|_| name.is_some()) { unfinished(chat, &root, id, writer).await?; }
    let goal = input.goal.map(|objective| commands::goal(objective, permission)).transpose()?;
    let text = goal.as_ref().map_or(input.prompt, chat::goal::Goal::first);
    // Its first message was taken back before the app heard of the chat.
    let chat = input.chat.or_else(|| input.new_chat.clone().filter(|id| store::read_chat(id, |c| c.project == project.id && c.messages.is_empty() && !c.input.has_other_work()) == Some(true)));
    let before = chat.as_deref().filter(|_| name.is_some()).and_then(chat::wake::meanwhile);
    let turn = chat::NewTurn { chat, project: project.id.clone(), text, files: input.files, media: vec![],
        mode: input.model, level: input.level, permission, worker: None, confirmed_media: input.makes.filter(|_| name.is_some()), resend: None };
    let (mut state, mut stream, mut showing) = chat::enqueue_background(app, turn, None, input.new_chat.as_deref(), None, chat::interaction::BackgroundOrigin::Bridge, |state| {
        let chat = state["chat"].as_str().ok_or("The queued chat is unavailable.")?;
        let queued = state["queued"].as_str().ok_or("The queued item is unavailable.")?;
        if let Some(name) = &name { connected::sent_from(chat, name, input.app_decides); } else { connected::sent_here(chat); }
        if let Some(style) = &input.style { crate::prompts::choose_style(app, chat, Some(style.clone()).filter(|s| !s.is_empty()))?; }
        Ok((state.clone(), Stream::new(app, chat), connected::Showing::chat(chat, queued, input.tools)))
    })
        // `open`: the app's message can wait for the end of the work before it.
        .map_err(|message| Error::new(if message == chat::TASK_OPEN { "open" } else { "busy" }, scrub(&message, &root, 512)))?;
    showing.cancel_on_drop = name.is_some();
    let chat = state["chat"].as_str().ok_or_else(|| invalid("The queued chat is unavailable."))?.to_owned();
    let queued = state["queued"].as_str().ok_or_else(|| invalid("The queued item is unavailable."))?.to_owned();
    if name.is_some() {
        state["root"] = json!(crate::browse::display_path(&root));
        state["copy"] = json!(store::read_chat(&chat, |c| c.worktree.is_some()));
    }
    if let Some(goal) = goal { goal.begin(&chat, &project.id).map_err(|e| busy(&e))?; }
    send_event(writer, id, "queued", state).await?;
    if let Some(blocks) = &before { send_event(writer, id, "meanwhile", json!({"text":scrub(&crate::agents::blocks_markdown(blocks), &root, 64 * 1024)})).await?; }
    let mut turn = Turn::new(app, id, &chat, &root, name.is_some());
    // A person who is asked something may be away for longer than any deadline.
    if name.is_some() {
        let result = turn.follow(&mut stream, writer, &queued, None).await;
        showing.cancel_on_drop = result.as_ref().is_err_and(|e| e.code == "internal");
        return result;
    }
    match timeout(TURN_TIMEOUT, turn.follow(&mut stream, writer, &queued, None)).await {
        Ok(result) => result,
        Err(_) => Err(busy("The turn did not finish before the local bridge deadline.")),
    }
}

/// The app is back after Progravity ended by itself. The task goes on in this request, from what is on record.
async fn attach(app: &AppHandle, id: &str, input: TurnInput, writer: &mut Writer) -> Result<Value, Error> {
    let gone = || Error::new("gone", "Nothing of this chat goes on.");
    let (Some(chat), Some(name)) = (input.chat.as_deref(), input.app.as_deref().map(connected::app_name)) else { return Err(invalid("Choose the chat that goes on.")) };
    let saved = chat_details(chat)?;
    if registered(&store::projects(), &input.project)?.id != saved.project || saved.archived || saved.harness_run.is_some() || apart(&saved) {
        return Err(gone());
    }
    let root = crate::files::workspace_root(&saved.project, Some(chat)).map_err(|_| gone())?;
    let before = chat::wake::meanwhile(chat);
    let queued = store::new_id();
    let (mut stream, mut showing, running) = chat::beside_runs(chat, |running| {
        if connected::shown(chat) || !chat::wake::shown_again(chat) { return Err(gone()); }
        connected::sent_from(chat, &name, input.app_decides);
        let made = (Stream::new(app, chat), connected::Showing::chat(chat, &queued, input.tools), running);
        connected::started(chat, made.2.as_ref().map_or(0, |(turn, _)| *turn));
        Ok(made)
    })?;
    showing.cancel_on_drop = true;
    send_event(writer, id, "queued", json!({"chat":chat, "queued":queued, "root":crate::browse::display_path(&root), "copy":saved.worktree.is_some()})).await?;
    if let Some(blocks) = before { send_event(writer, id, "meanwhile", json!({"text":scrub(&crate::agents::blocks_markdown(&blocks), &root, 64 * 1024)})).await?; }
    chat::interaction::wake_queue();
    let mut turn = Turn::new(app, id, chat, &root, true);
    let mut ended = Some((json!({"chat":chat, "text":""}), 0));
    if let Some((run, reply)) = running {
        (turn.active, turn.reply, ended) = (Some(run), reply, None);
        turn.event(writer, "started", json!({"reply":turn.reply, "wake":true})).await?;
    }
    // A question from before is still open.
    let shown = json!(saved.input.shown());
    turn.request(writer, if shown["request"].is_null() { &shown["step_request"] } else { &shown["request"] }).await?;
    let result = turn.follow(&mut stream, writer, &queued, ended).await;
    showing.cancel_on_drop = result.as_ref().is_err_and(|e| e.code == "internal");
    result
}

/// One request of a program, from its message to the end of the reply. For another app (`stays`), to the end of the
/// task: a question that waits for the user and a reply that follows by itself belong to it.
struct Turn<'a> {
    id: &'a str,
    chat: &'a str,
    root: &'a Path,
    stays: bool,
    app: &'a AppHandle,
    /// Progravity's window was shown for something that only the user can do there.
    opened: bool,
    active: Option<u64>,
    reply: String,
    text: String,
    /// The approvals that are open, by the place each has in the app (a turn, or a step that waits longer).
    asks: std::collections::BTreeMap<u64, u64>,
    /// The question or plan that is open.
    request: Option<String>,
    /// What Gemini thinks, as it was told last.
    thought: Value,
    /// When the app was told last how full the conversation is.
    counted: Option<tokio::time::Instant>,
    since: u64,
}

impl<'a> Turn<'a> {
    fn new(app: &'a AppHandle, id: &'a str, chat: &'a str, root: &'a Path, stays: bool) -> Self {
        Turn { id, chat, root, stays, app, opened: false, active: None, reply: String::new(), text: String::new(), asks: Default::default(),
            request: None, thought: Value::Null, counted: None, since: store::now() }
    }

    async fn event(&self, writer: &mut Writer, event: &str, mut data: Value) -> Result<(), Error> {
        data["chat"] = json!(self.chat);
        data["turn"] = json!(self.active);
        send_event(writer, self.id, event, data).await
    }

    /// Something the app itself has to say, beside Gemini's reply.
    async fn note(&self, writer: &mut Writer, title: &str, text: &str) -> Result<(), Error> {
        self.event(writer, "note", json!({"title":title, "text":scrub(text, self.root, 2048)})).await
    }

    /// How full the conversation is while Gemini works, every few seconds at most, and whether the usage is nearly gone.
    async fn count(&mut self, writer: &mut Writer) -> Result<(), Error> {
        if !self.stays || self.counted.is_some_and(|at| at.elapsed() < COUNTED) { return Ok(()); }
        self.counted = Some(tokio::time::Instant::now());
        if let Some(context) = store::read_chat(self.chat, context) { self.event(writer, "context", context).await?; }
        if let Some(text) = commands::little_left(self.chat) { self.note(writer, "Little usage left", &text).await?; }
        Ok(())
    }

    /// `ended`: the reply that ended while its task did not, and how often nothing more was in sight. A command that
    /// still runs keeps the request open until it ends: its own time limit bounds the wait, and a server does not count.
    async fn follow(&mut self, stream: &mut Stream, writer: &mut Writer, queued: &str, mut ended: Option<(Value, u8)>) -> Result<Value, Error> {
        let mut beat = tokio::time::interval(if cfg!(test) { Duration::from_millis(100) } else { Duration::from_secs(1) });
        beat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut said = tokio::time::Instant::now();
        loop {
            let (event, payload) = tokio::select! {
                biased;
                _ = stream.lost.notified() => return Err(Error::new("internal", "Chat events were lost. The turn may still be running. Check the chat before retrying.")),
                event = stream.events.recv() => event.ok_or_else(|| busy("The chat stream closed."))?,
                _ = beat.tick(), if self.stays => {
                    if said.elapsed() >= BEAT {
                        said = tokio::time::Instant::now();
                        let mut waits = if self.active.is_none() { chat::interaction::waits_for(self.app, self.chat) } else { Value::Null };
                        // Back after a restart it has no turn yet, and what goes on needs no free place.
                        if ended.is_some() && (waits.is_null() || waits["chat"].is_string()) && self.goes_on() { waits = left(self.chat); }
                        self.opened = open_window(self.app, &waits, self.opened);
                        send_event(writer, self.id, "beat", json!({"waits":scrub_value(&waits, self.root, 200)})).await?;
                    }
                    let Some((result, quiet)) = &mut ended else { continue };
                    *quiet = if self.goes_on() { 0 } else { *quiet + 1 };
                    if *quiet < 3 { continue; }
                    let result = std::mem::take(result);
                    return self.done(writer, result).await;
                }
            };
            let turn = payload["turn"].as_u64();
            match event {
                "chat-started" => {
                    let ours = payload["id"].as_str() == Some(queued);
                    if !ours {
                        let Some((result, ..)) = ended.take() else { continue };
                        // The user wrote in Progravity: that is a task of its own.
                        let steer = payload["id"].as_str().is_some_and(|id| connected::is_steer(self.chat, id));
                        if payload["wake"] != true && payload["answer"] != true && !steer { return self.done(writer, result).await; }
                    }
                    self.active = turn;
                    self.reply = payload["reply"].as_str().unwrap_or_default().to_owned();
                    self.text.clear();
                    self.event(writer, "started", json!({"reply":self.reply, "wake":!ours,
                        "mode":payload["permission"], "model":payload["mode"], "level":payload["level"]})).await?;
                    if self.stays && self.fresh() { self.event(writer, "compacted", json!({})).await?; }
                    self.count(writer).await?;
                }
                "chat-withdrawn" if self.active.is_none() && payload["id"].as_str() == Some(queued) => {
                    return Err(busy("The queued turn was removed before it started."));
                }
                "chat-input" => {
                    let input = &payload["input"];
                    if self.active.is_none() && input["paused"].as_str().is_some() {
                        // Left there, it would go out later with nobody waiting for it.
                        if self.stays { let _ = chat::stop_bridge_turn(self.chat, queued, false); }
                        return Err(busy("Progravity's queue is paused. Press Continue there, then send this again."));
                    }
                    // A step for the user has a place of its own there.
                    if self.active.is_some() { self.request(writer, if input["request"].is_null() { &input["step_request"] } else { &input["request"] }).await?; }
                }
                "chat-approval" if self.active.is_some() && (payload["detached"] == true || turn == self.active) => {
                    self.approval(writer, turn.unwrap_or_default(), &payload["ask"]).await?;
                }
                "agent" if self.stays && self.active.is_some() => {
                    let agent = &payload["agent"];
                    self.event(writer, "agent", json!({"handle":agent["handle"], "name":scrub_value(&agent["name"], self.root, 200), "status":agent["status"],
                        "task":scrub_value(&agent["task"], self.root, 400), "steps":agent["steps"], "paused":agent["paused"],
                        "says":scrub_value([&agent["error"], &agent["waiting"], &agent["recent_steps"].as_array().and_then(|s| s.last()).cloned().unwrap_or_default()].into_iter().find(|v| v.is_string()).unwrap_or(&Value::Null), self.root, 400)})).await?;
                }
                "account-limit" if self.stays && self.active.is_some() && payload["automatic"] != true => {
                    self.event(writer, "account", json!({"from":safe_title(payload["fromLabel"].as_str().unwrap_or_default()), "to":safe_title(payload["toLabel"].as_str().unwrap_or_default()), "reset":payload["reset"]})).await?;
                }
                "account-continued" if self.stays && self.active.is_some() => {
                    self.note(writer, "Another Google account", payload["note"].as_str().unwrap_or_default()).await?;
                }
                // A step that waited for the user has run, or was refused.
                "chat-tool-updated" if self.active.is_some() => self.tool(writer, &payload["tool"], &Value::Null).await?,
                "chat-tool-started" if self.stays && self.active.is_some() && turn == self.active => {
                    self.event(writer, "tool_started", json!({"call":payload["call"], "name":safe_title(payload["name"].as_str().unwrap_or("tool")),
                        "args":scrub_value(&payload["args"], self.root, 64 * 1024)})).await?;
                }
                "chat-tool" if self.active.is_some() && turn == self.active => {
                    self.tool(writer, &payload["tool"], &payload["call"]).await?;
                    self.count(writer).await?;
                }
                // Before Gemini answers: a file goes up, or a message that got no answer waits for its next try.
                "chat" if self.active.is_some() && turn == self.active && payload["wait"] == true => {
                    if self.stays { self.event(writer, "beat", json!({"waits":{"status":scrub_value(&payload["status"], self.root, 400)}})).await?; }
                }
                "chat" if self.active.is_some() && turn == self.active => {
                    let done = payload["done"].as_bool().unwrap_or(false);
                    let saved = done.then(|| store::chat(self.chat).and_then(|c| c.messages.into_iter().find(|m| m.id == self.reply))).flatten();
                    let blocks = saved.as_ref().map_or(&payload["blocks"], |message| &message.blocks);
                    // Without the line end: a program compares it with what it has, and it moves as the text grows.
                    let text = self.words(blocks);
                    if self.stays && payload["thought"] != self.thought {
                        self.thought = payload["thought"].clone();
                        if self.thought.is_string() { self.event(writer, "thought", json!({"text":scrub_value(&self.thought, self.root, 1024)})).await?; }
                    }
                    if !text.is_empty() && self.text != text {
                        self.text = text;
                        self.event(writer, "text", json!({"text":self.text})).await?;
                    }
                    if !done { continue; }
                    // At the usage limit the task goes on after the reset, or on another account: the app waits for it.
                    let limited = saved.as_ref().and_then(|m| m.error.as_deref()).is_some_and(|e| e.starts_with(chat::USAGE_LIMIT));
                    let follows = self.stays && (payload["goes_on"] == true || limited && self.goes_on());
                    if let Some(error) = saved.as_ref().and_then(|m| m.error.as_deref()).filter(|_| !follows) {
                        return Err(self.failed(writer, error).await?);
                    }
                    if saved.is_none() { return Err(Error::new("internal", "The reply could not be loaded.")); }
                    let skills = saved.as_ref().is_some_and(|m| m.skills);
                    let result = json!({"chat":self.chat, "turn":turn, "reply":self.reply, "text":self.text, "skills":skills});
                    if follows || self.stays && self.goes_on() {
                        // The task goes on, but this reply is whole: the app shows all of it now, not when the task ends.
                        self.event(writer, "text", json!({"text":self.text, "whole":true})).await?;
                        ended = Some((result, 0));
                    }
                    else { return self.done(writer, result).await; }
                }
                _ => {}
            }
        }
    }

    /// A block list as the app shows it. Its pictures are files of Progravity, which an app on this computer can open.
    fn words(&self, blocks: &Value) -> String {
        let mut pictures = vec![];
        let shown: Value = blocks.as_array().into_iter().flatten().map(|block| {
            let Some(file) = Some(block).filter(|b| self.stays && b["t"] == "img").and_then(|b| crate::vision::preview::kept(b["id"].as_str()?)) else { return block.clone() };
            pictures.push(picture(block["alt"].as_str().unwrap_or("Picture"), &file));
            json!({"t":"p", "c":[{"s":format!("\u{e000}{}\u{e001}", pictures.len() - 1)}]})
        }).collect();
        // The path is put in afterwards: a line with a path of this computer is hidden.
        let mut text = scrub(&crate::agents::blocks_markdown(&shown), self.root, 128 * 1024);
        for (i, picture) in pictures.iter().enumerate() { text = text.replace(&format!("\u{e000}{i}\u{e001}"), picture); }
        // Without the line end: a program compares it with what it has, and it moves as the text grows.
        text.trim_end().to_owned()
    }

    /// The reply goes on from a summary, because the conversation was full, the account changed or Gemini lost it.
    fn fresh(&self) -> bool {
        store::read_chat(self.chat, |c| {
            let at = c.messages.iter().rposition(|m| m.id == self.reply)?;
            c.messages[at.saturating_sub(1)].handoff.as_ref().map(|h| !matches!(h.reason, chat::handoff::Reason::Compact))
        }).flatten() == Some(true)
    }

    /// More of this task comes: the user is asked, or news of it starts the next reply, also when Gemini
    /// only left a command running.
    fn goes_on(&self) -> bool {
        chat::late::unfinished(self.chat) || store::chat(self.chat).is_some_and(|c| c.input.waits() || c.input.answered()
            // What the user wrote into the reply goes out after it.
            || c.input.said().any(|(id, _)| connected::is_steer(self.chat, id)))
            || chat::wake::follows(self.chat, true) || chat::at_work(self.chat)
    }

    async fn done(&self, writer: &mut Writer, mut result: Value) -> Result<Value, Error> {
        let report = self.stays.then(|| chat::report::of_chat(self.chat)).flatten().map(|r| scrub(&r.markdown(), self.root, 4096));
        if let Some(reason) = report.or_else(|| chat::wake::wait_reason(self.chat)) {
            result["text"] = json!(format!("{}\n\n{reason}", self.text));
            self.event(writer, "text", json!({"text": result["text"], "whole":true})).await?;
        }
        if let Some(chat) = store::chat(self.chat).filter(|_| self.stays) {
            if let Some(goal) = chat.aim.as_ref().filter(|g| g.state != chat::goal::State::Active && g.updated >= self.since) {
                self.note(writer, match goal.state { chat::goal::State::Met => "The goal is met", _ => "The goal rests" }, &goal.why).await?;
            }
            result["title"] = json!(safe_title(&chat.title));
            result["context"] = context(&chat);
        }
        self.event(writer, "done", result.clone()).await?;
        Ok(result)
    }

    async fn failed(&self, writer: &mut Writer, error: &str) -> Result<Error, Error> {
        let mut resets = None;
        let (code, message) = if let Some(limit) = error.strip_prefix(chat::USAGE_LIMIT) {
            // The app reads the time of the reset right after the reply.
            for _ in 0..50 {
                resets = chat::interaction::held_until();
                if !self.stays || resets.is_some() { break; }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            ("usage_limit", format!("Gemini usage limit: {limit}"))
        } else if error == chat::STOPPED { ("stopped", error.to_owned()) }
        else if self.stays && error == chat::receipt::UNCERTAIN {
            ("internal", "The connection broke while this was sent, so Gemini may already have it. Look at what changed, then write again to go on.".to_owned())
        } else { ("internal", error.to_owned()) };
        let message = scrub(&message, self.root, 1024);
        self.event(writer, "error", json!({"code":code, "message":message, "resets_at":resets})).await?;
        Ok(Error::new(code, message))
    }

    async fn request(&mut self, writer: &mut Writer, request: &Value) -> Result<(), Error> {
        let open = request["id"].as_str().filter(|_| request["staged"].is_null());
        if self.request.as_deref() == open { return Ok(()); }
        if let Some(gone) = self.request.take() { self.event(writer, "closed", json!({"request":gone})).await?; }
        self.request = open.map(str::to_owned);
        let Some(kind @ ("question" | "plan" | "step" | "agents")) = request["kind"].as_str().filter(|_| open.is_some()) else { return Ok(()) };
        let shown = scrub_value(request, self.root, 32 * 1024);
        self.event(writer, kind, json!({"preview":scrub(&request.to_string(), self.root, 8192), "request":shown["id"],
            "questions":shown["questions"], "plan":shown["plan"], "step":shown["step"], "agents":shown["agents"]})).await
    }

    async fn approval(&mut self, writer: &mut Writer, place: u64, ask: &Value) -> Result<(), Error> {
        let id = ask["id"].as_u64();
        let before = self.asks.remove(&place);
        let known = id.is_some_and(|id| before == Some(id) || self.asks.values().any(|open| *open == id));
        if let Some(id) = id { self.asks.insert(place, id); }
        if let Some(gone) = before.filter(|gone| !self.asks.values().any(|open| open == gone)) {
            self.event(writer, "approval", json!({"ask":null, "id":gone})).await?;
        }
        let Some(id) = id.filter(|_| !known) else { return Ok(()) };
        let tool = ask["tool"].as_str().unwrap_or("tool");
        let mut hidden = false;
        // A subagent may work in a copy of its own.
        let own = ask["worker"].as_str().map(|handle| crate::agents::folder(self.chat, handle));
        let diff = if let Some(root) = own.as_ref().map_or(Some(self.root), Option::as_deref).filter(|_| self.stays) {
            crate::tools::changes::preview(root, tool, &ask["args"]).into_iter()
                .map(|mut d| {
                    for key in ["oldText", "newText"] {
                        let shown = scrub_value(&d[key], self.root, 256 * 1024);
                        hidden |= shown != d[key];
                        d[key] = shown;
                    }
                    d
                }).collect::<Vec<_>>()
        } else { vec![] };
        let arguments = scrub_value(&ask["args"], self.root, 64 * 1024);
        hidden |= arguments != ask["args"];
        // Lines with a path or account details are blanked for the app, and it answers all the same: in its own full
        // access it does by itself, and a person there can look in Progravity first.
        let ask = json!({"id":id, "diff":diff, "tool":safe_title(tool), "args_preview":scrub(&ask["args"].to_string(), self.root, 4096),
            "args":arguments, "left_ms":ask["left_ms"].as_u64(), "worker":ask["worker"], "hidden":hidden,
            "here":!connected::may_answer(self.chat, tool)});
        self.event(writer, "approval", json!({"ask":ask, "id":id})).await
    }

    async fn tool(&self, writer: &mut Writer, tool: &Value, call: &Value) -> Result<(), Error> {
        // What it made, as the user would see it in this window.
        let pictures: Vec<_> = tool["images"].as_array().into_iter().flatten()
            .filter(|_| self.stays && tool["ok"] == true && tool["name"].as_str().is_some_and(|name| name.starts_with("generate_")))
            .filter_map(|id| Some(picture("What Gemini made", &crate::vision::preview::kept(id.as_str()?)?))).collect();
        let part = |value: &Value| scrub_value(value, self.root, 64 * 1024);
        self.event(writer, "tool", json!({"call":call, "pictures":pictures, "name":safe_title(tool["name"].as_str().unwrap_or("tool")), "ok":tool["ok"].as_bool(),
            "args":part(&tool["args"]), "summary":part(&tool["summary"]), "detail":part(&tool["detail"]), "files":part(&tool["files"]), "waits":tool["waits"].is_string()})).await
    }
}

/// How often an app hears how full the conversation is while Gemini works.
const COUNTED: Duration = Duration::from_secs(5);

/// A file of this computer as Markdown shows it.
fn picture(alt: &str, file: &Path) -> String {
    let alt: String = alt.chars().filter(|c| !matches!(c, '[' | ']' | '\n' | '\r')).collect();
    let shown = if file.extension().is_some_and(|e| e == "jpg") { "!" } else { "" };
    format!("{shown}[{alt}](<{}>)", crate::browse::display_path(file).replace('\\', "/"))
}

/// Tests only: a program that is connected, with the whole bridge behind it.
#[cfg(test)]
pub(crate) struct TestClient { pipe: BufReader<tokio::net::windows::named_pipe::NamedPipeClient>, next: u64 }

#[cfg(test)]
impl TestClient {
    pub async fn new(app: &AppHandle) -> Self {
        let (token, sid) = ("42".repeat(32), win::current_sid().unwrap());
        let name = format!("{}-test-{}", win::pipe_name(&sid), store::new_id());
        let pipe = win::create_pipe(&name, &sid, true).unwrap();
        let (app, hash) = (app.clone(), Sha256::digest(&token).into());
        tokio::spawn(async move {
            pipe.connect().await.unwrap();
            let _ = serve(pipe, hash, |request, writer| handle(app.clone(), request, writer), Default::default()).await;
        });
        let mut client = Self { pipe: BufReader::new(win::connect_pipe(&name, &sid).unwrap()), next: 0 };
        client.call("auth", json!({"token": token})).await.unwrap();
        client
    }

    pub async fn send(&mut self, method: &str, params: Value) {
        self.next += 1;
        wire::write(self.pipe.get_mut(), &Request { id: self.next.to_string(), method: method.into(), params }).await.unwrap();
    }

    /// The next event that says something, or how the request ended (`result`, or `failed` with its code and message).
    pub async fn next(&mut self) -> (String, Value) {
        let (mut due, began) = (tokio::time::Instant::now() + Duration::from_secs(20), std::time::Instant::now());
        loop {
            let mut read = std::pin::pin!(wire::read(&mut self.pipe));
            // A paused clock jumps while the pipe, which is real, is still on its way: real time has to pass as well.
            let line = loop {
                match tokio::time::timeout_at(due, &mut read).await {
                    Ok(line) => break line.unwrap().expect("the bridge hung up"),
                    Err(_) => assert!(began.elapsed() < Duration::from_secs(20), "nothing more came"),
                }
                std::thread::sleep(Duration::from_millis(5));
                due += Duration::from_millis(5);
            };
            match wire::parse::<Frame>(&line).unwrap() {
                Frame::Event { event, data, .. } if event == "beat" && data["waits"].is_null() => {}
                Frame::Event { event, data, .. } => return (event, data),
                Frame::Result { result, .. } => return ("result".into(), result),
                Frame::Error { error, .. } => return ("failed".into(), json!(error)),
            }
        }
    }

    pub async fn call(&mut self, method: &str, params: Value) -> Result<Value, Value> {
        self.send(method, params).await;
        match self.next().await { (kind, value) if kind == "result" => Ok(value), (_, error) => Err(error) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::BufReader;

    #[tokio::test]
    async fn a_slow_reader_is_told_when_its_chat_overflows() {
        use tauri::Emitter;
        let app = crate::gemini::sim::app();
        let stream = Stream::new(&app, "slow");
        for _ in 0..257 { app.emit("chat", json!({"chat":"slow"})).unwrap(); }
        timeout(Duration::from_secs(1), stream.lost.notified()).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Test fixture owns the shared chat store until all callers exit.
    async fn real_owner_pipe_authenticates_and_frames_registered_requests() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        store::load(fixture.path().join("chats.json")).unwrap();
        assert!(!win::background_enabled(fixture.path()));
        for enabled in [true, false] {
            std::fs::write(fixture.path().join("settings.json"), json!({"localBridgeEnabled":enabled}).to_string()).unwrap();
            assert_eq!(win::background_enabled(fixture.path()), enabled);
        }
        let root = fixture.path().join("example");
        std::fs::create_dir(&root).unwrap();
        let project = store::add_project(crate::browse::display_path(&root.canonicalize().unwrap()));
        let canonical = root.canonicalize().unwrap();
        std::fs::write(root.join("a.txt"), "one\r\ntwo\r\n").unwrap();
        let preview = |args: Value| crate::tools::changes::preview(&canonical, "edit_file", &args);
        let shown = preview(json!({"files":[{"path":"a.txt","edits":[{"old_string":"one\ntwo","new_string":"three"}]},{"path":"new.txt","content":"hi"}]}));
        assert_eq!((shown[0]["oldText"].as_str(), shown[0]["newText"].as_str()), (Some("one\ntwo\n"), Some("three\n")));
        assert_eq!((&shown[1]["oldText"], shown[1]["newText"].as_str()), (&Value::Null, Some("hi")));
        assert!(preview(json!({"path":"a.txt","old_string":"gone","new_string":"x"})).is_empty());
        std::fs::write(root.join(".env"), "one").unwrap();
        for path in [".env", "../settings.json", canonical.join("a.txt").to_str().unwrap()] {
            assert!(preview(json!({"path":path,"old_string":"one","new_string":"x"})).is_empty());
        }
        let projects = store::projects();
        assert_eq!(registered(&projects, canonical.to_str().unwrap()).unwrap().id, project.id);
        assert!(registered(&projects, root.join("..").join("example").to_str().unwrap()).is_err());
        let link = fixture.path().join("linked");
        assert!(crate::shell::capture_process(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"]).arg(&link).arg(&root)).unwrap().status.success());
        assert!(registered(&projects, link.to_str().unwrap()).is_err());
        assert!(connected::known_folder(link.to_str().unwrap()).is_err());
        assert!(connected::add_folder(link.to_str().unwrap()).is_err());
        std::fs::remove_dir(&link).unwrap();
        let token = "42".repeat(32);
        let hash = Sha256::digest(&token).into();
        let sid = win::current_sid().unwrap();
        win::save_token(fixture.path(), &sid, &token).unwrap();
        assert_eq!(win::read_token(fixture.path()).unwrap(), token);
        let name = format!("{}-test-{}", win::pipe_name(&sid), store::new_id());
        let clients = Arc::new(AtomicUsize::new(0));
        let wrong_token = "43".repeat(32);
        for (method, auth, ok) in [("status", token.as_str(), false), ("auth", wrong_token.as_str(), false), ("auth", token.as_str(), true)] {
            let pipe = win::create_pipe(&name, &sid, true).unwrap();
            assert!(win::create_pipe(&name, &sid, true).is_err());
            let count = clients.clone();
            let server = tokio::spawn(async move {
                pipe.connect().await.unwrap();
                serve(pipe, hash, |request, mut writer| async move {
                    let result = if request.method == "chat_send" {
                        let input: TurnInput = parameters(request.params).unwrap();
                        permission(input.mode, false).and_then(|_| {
                            registered(&store::projects(), &input.project)?;
                            Ok(json!({}))
                        })
                    } else {
                        call(None, &request.method, request.params)
                    };
                    if request.method == "chat_send" && result.is_ok() {
                        send(&mut writer, &Frame::Event { id:request.id.clone(), event:"done".into(), data:json!({"text":"test"}) }).await?;
                    }
                    let frame = match result {
                        Ok(result) => Frame::Result { id: request.id, result },
                        Err(error) => Frame::Error { id: request.id, error },
                    };
                    send(&mut writer, &frame).await?;
                    Ok(writer)
                }, count).await
            });
            let mut client = BufReader::new(win::connect_pipe(&name, &sid).unwrap());
            let send_request = |id: &str, method: &str, params| Request { id:id.into(), method:method.into(), params };
            let first = send_request("1", method, json!({"token":auth}));
            wire::write(client.get_mut(), &first).await.unwrap();
            let line = timeout(Duration::from_secs(3), wire::read(&mut client)).await.unwrap();
            if method != "auth" {
                assert!(line.is_err() || line.unwrap().is_none());
            } else {
                let frame = wire::parse::<Frame>(&line.unwrap().unwrap()).unwrap();
                assert_eq!(matches!(frame, Frame::Result { .. }), ok);
                if !ok { assert!(matches!(frame, Frame::Error { error, .. } if error.code == "unauthorized")); }
            }
            if ok {
                assert_eq!(clients.load(Ordering::Relaxed), 1);
                for (method, params, expected) in [
                    ("status", Value::Null, None), ("projects_list", Value::Null, None), ("chats_list", json!({"project":project.id}), None),
                    ("project_resolve", json!({"project":root.display().to_string()}), None),
                    ("chat_send", json!({"project":"unregistered","prompt":"make a plan"}), Some("unknown_project")),
                    ("chat_send", json!({"project":project.id,"prompt":"make a plan","mode":"full_access"}), Some("mode_disallowed")),
                    ("chat_send", json!({"project":project.id,"prompt":"make a plan"}), None),
                ] {
                    wire::write(client.get_mut(), &send_request("2", method, params)).await.unwrap();
                    let mut reply = wire::parse::<Frame>(&wire::read(&mut client).await.unwrap().unwrap()).unwrap();
                    if method == "chat_send" && expected.is_none() {
                        assert!(matches!(reply, Frame::Event { event, data, .. } if event == "done" && data["text"] == "test"));
                        reply = wire::parse(&wire::read(&mut client).await.unwrap().unwrap()).unwrap();
                    }
                    match (expected, reply) {
                        (Some(code), Frame::Error { error, .. }) => assert_eq!(error.code, code),
                        (None, Frame::Result { .. }) => {}
                        _ => panic!("unexpected frame for {method}"),
                    }
                }
            }
            drop(client);
            let _ = timeout(Duration::from_secs(3), server).await.unwrap();
            assert_eq!(clients.load(Ordering::Relaxed), 0);
        }
        win::remove_token(fixture.path());
        assert!(!fixture.path().join(win::TOKEN_FILE).exists());
    }
}

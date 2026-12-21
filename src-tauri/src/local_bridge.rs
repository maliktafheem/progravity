//! Owner-only desktop bridge. All requests use the registered chat and queue APIs.
use crate::{api, attach, bridge_proto::{self as wire, Error, Frame, Request}, bridge_windows as win, chat, store};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use std::{io, path::{Path, PathBuf}, sync::{Arc, Mutex, atomic::{AtomicUsize, Ordering}}, time::Duration};
use tauri::{AppHandle, Emitter, Listener, Webview};
use tokio::{io::{AsyncWrite, BufReader}, net::windows::named_pipe::NamedPipeServer, sync::{mpsc, Semaphore}, task::{JoinHandle, JoinSet}, time::timeout};

const CLIENT_LIMIT: usize = 8;
const AUTH_TIMEOUT: Duration = Duration::from_secs(5);
const SEND_TIMEOUT: Duration = Duration::from_secs(10);
const TURN_TIMEOUT: Duration = Duration::from_secs(60 * 20);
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
    running: bool,
    pipe_name: String,
    connected_clients: usize,
}

fn status() -> Result<LocalBridgeStatus, String> {
    let pipe_name = win::pipe_name(&win::current_sid()?);
    let (enabled, allow_full_access) = api::bridge_settings();
    let server = SERVER.lock().unwrap();
    let active = server.as_ref().filter(|server| !server.task.is_finished());
    Ok(LocalBridgeStatus { enabled, allow_full_access, running: active.is_some(), pipe_name,
        connected_clients: active.map_or(0, |server| server.clients.load(Ordering::Relaxed)) })
}

#[tauri::command]
pub fn local_bridge_status(webview: Webview) -> Result<LocalBridgeStatus, String> {
    attach::main_only(&webview)?;
    status()
}

#[tauri::command]
pub async fn local_bridge_set(app: AppHandle, webview: Webview, enabled: bool, allow_full_access: Option<bool>) -> Result<LocalBridgeStatus, String> {
    attach::main_only(&webview)?;
    let _configure = CONFIGURE.lock().await;
    let (_, allowed) = api::bridge_settings();
    let allowed = allow_full_access.unwrap_or(allowed);
    if enabled && !status()?.running {
        stop().await;
        start(app.clone(), || api::save_bridge_settings(enabled, allowed))?;
    } else {
        api::save_bridge_settings(enabled, allowed)?;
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
    while let Some(line) = timeout(TURN_TIMEOUT, wire::read(&mut reader)).await?? {
        let request: Request = wire::parse(&line)?;
        if !valid_request_id(&request.id) || request.method.len() > 64 {
            send(&mut writer, &Frame::Error { id: String::new(), error: invalid("Invalid request id or method.") }).await?;
            continue;
        }
        writer = dispatch(request, writer).await?;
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
        let identity = crate::browse::display_path(&canonical);
        projects.iter().find(|project| project.path == identity)
    });
    project.ok_or_else(|| Error::new("unknown_project", "Choose a registered Progravity project."))
}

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
        Some(json!({"label": safe_title(label), "levels": levels}))
    }).collect::<Vec<_>>();
    json!({"modes": modes})
}

fn call(app: Option<&AppHandle>, method: &str, params: Value) -> Result<Value, Error> {
    match method {
        "status" => Ok(json!({"connection": crate::connect::current(), "account": app.map(|app| safe_title(&crate::accounts::active_label(app))),
            "models": bridge_models()})),
        "models_list" => Ok(bridge_models()),
        "projects_list" => Ok(json!(store::projects().iter().take(500).map(|p| json!({"id": p.id, "name": safe_title(&p.name)})).collect::<Vec<_>>())),
        "project_resolve" => Ok(json!({"id": registered(&store::projects(), field(&params, "project")?)?.id})),
        "chats_list" => {
            let projects = store::projects();
            let project = params["project"].as_str().map(|id| registered(&projects, id)).transpose()?;
            Ok(json!(store::chat_list().iter().filter(|c| project.is_none_or(|p| c["project"] == p.id)).take(200).map(summary).collect::<Vec<_>>()))
        }
        "chat_get" => {
            let chat = chat_details(field(&params, "chat")?)?;
            let project = store::workspace_project(&chat.project, Some(&chat.id)).map_err(|_| Error::new("unknown_project", "The chat's project is unavailable."))?;
            let root = Path::new(&project.path);
            let messages = chat.messages.iter().rev().take(40).map(|message| {
                let reply = crate::tokens::reply_text(&message.blocks);
                let text = if message.role == "gemini" { &reply } else { &message.text };
                json!({"id": message.id, "role": message.role, "time": message.time, "text": scrub(text, root, 8192)})
            }).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>();
            Ok(json!({"chat": summary(&chat.summary()), "messages": messages}))
        }
        "chat_stop" => {
            let chat = chat_details(field(&params, "chat")?)?;
            let turn = params["turn"].as_u64();
            chat::stop_bridge_turn(&chat.id, turn, params["queued"].as_str()).map_err(|_| busy("That turn is no longer active."))?;
            Ok(json!({}))
        }
        "chat_approve" => {
            #[derive(Deserialize)]
            struct Approval { chat: String, id: u64, allow: bool, reason: Option<String> }
            let p: Approval = parameters(params)?;
            let chat = chat_details(&p.chat)?;
            let app = app.ok_or_else(|| Error::new("disabled", UNAVAILABLE))?;
            chat::approve_from(app, Some(&chat.id), p.id, p.allow, p.reason.as_deref(), false).map_err(|_| invalid("That approval or reason is invalid."))?;
            Ok(json!({}))
        }
        _ => Err(invalid("Unknown local bridge method.")),
    }
}

#[derive(Deserialize)]
struct TurnInput { project: String, chat: Option<String>, prompt: String, mode: Option<chat::Permission>, model: Option<String>, level: Option<String> }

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

const EVENTS: [&str; 6] = ["chat-started", "chat", "chat-tool", "chat-approval", "chat-input", "chat-withdrawn"];

struct Stream {
    app: AppHandle,
    listener_ids: Vec<tauri::EventId>,
    lost: Arc<tokio::sync::Notify>,
    events: mpsc::Receiver<(&'static str, Value)>,
}

impl Stream {
    fn new(app: &AppHandle, chat: &str) -> Self {
        let (sender, events) = mpsc::channel(32);
        let lost = Arc::new(tokio::sync::Notify::new());
        let listener_ids = EVENTS.into_iter().map(|name| {
            let sender = sender.clone();
            let lost = lost.clone();
            let chat = chat.to_owned();
            app.listen_any(name, move |event| {
                if event.payload().len() > wire::MAX_FRAME {
                    #[derive(Deserialize)]
                    struct Target<'a> { chat: &'a str }
                    if serde_json::from_str::<Target>(event.payload()).is_ok_and(|t| t.chat == chat) {
                        lost.notify_one();
                    }
                    return;
                }
                if let Ok(payload) = serde_json::from_str::<Value>(event.payload()) {
                    if payload["chat"].as_str() == Some(&chat) && sender.try_send((name, payload)).is_err() {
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

async fn stream_request(app: &AppHandle, id: &str, params: Value, full_access: bool, writer: &mut Writer) -> Result<Value, Error> {
    let input: TurnInput = parameters(params)?;
    let permission = permission(input.mode, full_access)?;
    let projects = store::projects();
    let project = registered(&projects, &input.project)?;
    if input.prompt.trim().is_empty() { return Err(invalid("Provide a non-empty prompt.")); }
    chat::interaction::check_queued_text(&input.prompt).map_err(|_| invalid("Media prompts require confirmation in the desktop composer."))?;
    let root = crate::files::workspace_root(&project.id, input.chat.as_deref())
        .map_err(|_| invalid("Choose an available project and chat."))?;
    let turn = chat::NewTurn { chat: input.chat, project: project.id.clone(), text: input.prompt, files: vec![], media: vec![],
        mode: input.model, level: input.level, permission, worker: None, confirmed_media: None, resend: None };
    let (state, mut stream) = chat::enqueue_background(app, turn, None, None, chat::interaction::BackgroundOrigin::Bridge, |state| {
        let chat = state["chat"].as_str().ok_or("The queued chat is unavailable.")?;
        Ok((state.clone(), Stream::new(app, chat)))
    })
        .map_err(|message| Error::new("busy", scrub(&message, &root, 512)))?;
    let chat = state["chat"].as_str().ok_or_else(|| invalid("The queued chat is unavailable."))?;
    let queued = state["queued"].as_str().ok_or_else(|| invalid("The queued item is unavailable."))?;
    send_event(writer, id, "queued", state.clone()).await?;
    match timeout(TURN_TIMEOUT, stream_turn(&mut stream, writer, id, chat, queued, &root)).await {
        Ok(result) => result,
        Err(_) => Err(busy("The turn did not finish before the local bridge deadline.")),
    }
}

async fn send_event(writer: &mut Writer, id: &str, event: &str, data: Value) -> Result<(), Error> {
    send(writer, &Frame::Event { id: id.into(), event: event.into(), data }).await
        .map_err(|_| Error::new("internal", "Could not send the local bridge event."))
}

async fn stream_turn(stream: &mut Stream, writer: &mut Writer, id: &str, chat: &str, queued: &str, root: &Path) -> Result<Value, Error> {
    let mut active = None;
    let mut reply = String::new();
    let mut last_text = String::new();
    loop {
        let (event, payload) = tokio::select! {
            biased;
            _ = stream.lost.notified() => return Err(Error::new("internal", "Chat events were lost. The turn may still be running. Check the chat before retrying.")),
            event = stream.events.recv() => event.ok_or_else(|| busy("The chat stream closed."))?,
        };
        if payload["chat"].as_str() != Some(chat) { continue; }
        let turn = payload["turn"].as_u64();
        if event == "chat-started" && payload["id"].as_str() == Some(queued) {
            active = turn;
            reply = payload["reply"].as_str().unwrap_or_default().to_owned();
            send_event(writer, id, "started", json!({"chat":chat, "turn":turn, "reply":reply,
                "mode":payload["permission"], "model":payload["mode"], "level":payload["level"]})).await?;
            continue;
        }
        if event == "chat-withdrawn" {
            if active.is_none() && payload["id"].as_str() == Some(queued) {
                return Err(busy("The queued turn was removed before it started."));
            }
            continue;
        }
        if event == "chat-input" {
            let input = &payload["input"];
            if active.is_none() && input["paused"].as_str().is_some() {
                return Err(busy("The chat queue paused before the turn started."));
            }
            if active.is_some() {
                let request = &input["request"];
                if let Some(kind @ ("question" | "plan")) = request["kind"].as_str() {
                    let preview = scrub(&request.to_string(), root, 8192);
                    send_event(writer, id, kind, json!({"chat":chat, "turn":active, "preview": preview})).await?;
                }
            }
            continue;
        }
        if active.is_none() || turn != active { continue; }
        match event {
            "chat" => {
                let done = payload["done"].as_bool().unwrap_or(false);
                let saved = done.then(|| store::chat(chat).and_then(|c| c.messages.into_iter().find(|m| m.id == reply))).flatten();
                let blocks = saved.as_ref().map_or(&payload["blocks"], |message| &message.blocks);
                let text = scrub(&crate::tokens::reply_text(blocks), root, 128 * 1024);
                if !text.is_empty() && last_text != text {
                    last_text = text;
                    send_event(writer, id, "text", json!({"chat":chat, "turn":turn, "text":last_text})).await?;
                }
                if done {
                    if let Some(error) = saved.as_ref().and_then(|m| m.error.as_deref()) {
                        let message = scrub(error, root, 1024);
                        send_event(writer, id, "error", json!({"chat":chat, "turn":turn, "message":message})).await?;
                        return Err(Error::new("internal", message));
                    }
                    if saved.is_none() { return Err(Error::new("internal", "The reply could not be loaded.")); }
                    let result = json!({"chat":chat, "turn":turn, "reply":reply, "text":last_text});
                    send_event(writer, id, "done", result.clone()).await?;
                    return Ok(result);
                }
            }
            "chat-tool" => {
                let tool = &payload["tool"];
                send_event(writer, id, "tool", json!({"chat":chat, "turn":turn,
                    "name":safe_title(tool["name"].as_str().unwrap_or("tool")), "ok":tool["ok"].as_bool()})).await?;
            }
            "chat-approval" => {
                let ask = &payload["ask"];
                let ask = ask["id"].as_u64().map(|ask_id| json!({"id":ask_id,
                    "tool":safe_title(ask["tool"].as_str().unwrap_or("tool")),
                    "args_preview":scrub(&ask["args"].to_string(), root, 4096), "left_ms":ask["left_ms"].as_u64()}));
                send_event(writer, id, "approval", json!({"chat":chat, "turn":turn, "ask":ask})).await?;
            }
            _ => {}
        }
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
        for _ in 0..33 { app.emit("chat", json!({"chat":"slow"})).unwrap(); }
        timeout(Duration::from_secs(1), stream.lost.notified()).await.unwrap();
    }

    #[tokio::test]
    #[allow(clippy::await_holding_lock)] // Test fixture owns the shared chat store until all callers exit.
    async fn real_owner_pipe_authenticates_and_frames_registered_requests() {
        let _store = store::TEST_STORE.lock().unwrap();
        let fixture = crate::test_dir::test_dir();
        store::load(fixture.path().join("chats.json")).unwrap();
        let root = fixture.path().join("example");
        std::fs::create_dir(&root).unwrap();
        let project = store::add_project(crate::browse::display_path(&root.canonicalize().unwrap()));
        let canonical = root.canonicalize().unwrap();
        let projects = store::projects();
        assert_eq!(registered(&projects, canonical.to_str().unwrap()).unwrap().id, project.id);
        assert!(registered(&projects, root.join("..").join("example").to_str().unwrap()).is_err());
        let link = fixture.path().join("linked");
        assert!(crate::shell::capture_process(std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"]).arg(&link).arg(&root)).unwrap().status.success());
        assert!(registered(&projects, link.to_str().unwrap()).is_err());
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

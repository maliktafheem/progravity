use super::{Bridge, DEFAULT_TIMEOUT, Error, Value, bridge_call, bridge_proto, invalid, json, output, turn};
use std::{collections::HashMap, io::{self, BufRead, Read}, sync::{Arc, Mutex}};
use tokio::{sync::{mpsc, oneshot}, task::JoinSet};

const TOOLS: [(&str, &str, &str); 5] = [
    ("progravity_status", "Show the desktop Gemini connection and selected account label.", "status"),
    ("progravity_projects", "List registered desktop projects.", "projects_list"),
    ("progravity_chats", "List desktop chats, optionally in one registered project.", "chats_list"),
    ("progravity_chat_read", "Read a bounded desktop chat transcript.", "chat_get"),
    ("progravity_ask", "Start a desktop turn within a registered Progravity project.", "chat_send"),
];
const MCP_VERSION: &str = "2025-11-25";

fn schema(tool: &str) -> Value {
    let text = json!({"type":"string"});
    let (properties, required) = match tool {
        "progravity_chats" => (json!({"project":text}), json!([])),
        "progravity_chat_read" => (json!({"chat":text}), json!(["chat"])),
        "progravity_ask" => (json!({
            "project":text, "prompt":text, "chat":text, "model":text, "level":text,
            "mode":{"type":"string","enum":["plan","ask","accept_edits","auto"]}
        }), json!(["project","prompt"])),
        _ => (json!({}), json!([])),
    };
    json!({"type":"object","properties":properties,"required":required,"additionalProperties":false})
}

fn rpc(id: Value, result: Value) -> Value { json!({"jsonrpc":"2.0","id":id,"result":result}) }
fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

fn requests() -> mpsc::Receiver<io::Result<Value>> {
    let (send, recv) = mpsc::channel(16);
    std::thread::spawn(move || {
        let mut reader = io::stdin().lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut reader).take((bridge_proto::MAX_FRAME + 1) as u64).read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) if line.last() == Some(&b'\n') => {
                    if send.blocking_send(bridge_proto::parse(&line)).is_err() { break; }
                }
                _ => {
                    let _ = send.blocking_send(Err(io::Error::new(io::ErrorKind::InvalidData, "Incomplete or oversized JSON-RPC frame.")));
                    break;
                }
            }
        }
    });
    recv
}

pub(super) async fn run(protocol: &str) -> Result<(), Error> {
    let mut messages = requests();
    if protocol == "acp" { return acp(&mut messages).await; }
    let mut initialized = false;
    while let Some(message) = messages.recv().await {
        let Ok(request) = message else { output(&rpc_error(Value::Null, -32700, "Invalid JSON-RPC frame."))?; continue };
        if request["jsonrpc"] != "2.0" || request["method"].as_str().is_none() {
            output(&rpc_error(request["id"].clone(), -32600, "Invalid JSON-RPC request."))?;
            continue;
        }
        if request.get("id").is_none() { continue; }
        let id = request["id"].clone();
        let reply = mcp_request(request, &mut initialized).await;
        output(&match reply {
            Ok(result) => rpc(id, result),
            Err((code, error)) => rpc_error(id, code, &error),
        })?;
    }
    Ok(())
}

async fn mcp_request(request: Value, initialized: &mut bool) -> Result<Value, (i32, String)> {
    let params = &request["params"];
    match request["method"].as_str() {
        Some("initialize") => {
            let version = params["protocolVersion"].as_str().ok_or((-32602, "Provide protocolVersion.".into()))?;
            *initialized = true;
            let version = match version { "2025-03-26" | "2025-06-18" | MCP_VERSION => version, _ => MCP_VERSION };
            Ok(json!({"protocolVersion":version,"capabilities":{"tools":{}},"serverInfo":{
                "name":"progravity","version":env!("CARGO_PKG_VERSION")
            }}))
        }
        Some("ping") => Ok(json!({})),
        _ if !*initialized => Err((-32000, "Initialize the MCP connection first.".into())),
        Some("tools/list") => Ok(json!({"tools":TOOLS.iter().map(|(name, description, _)| json!({
            "name":name,"description":description,"inputSchema":schema(name)
        })).collect::<Vec<_>>()})),
        Some("tools/call") => {
            let name = params["name"].as_str().ok_or((-32602, "Provide a tool name.".into()))?;
            let (_, _, method) = TOOLS.iter().find(|(tool, _, _)| *tool == name).ok_or((-32602, "Unknown tool.".into()))?;
            let arguments = params.get("arguments").cloned().unwrap_or_else(|| json!({}));
            if !arguments.is_object() { return Err((-32602, "Provide an arguments object.".into())); }
            let result = mcp_call(method, arguments).await;
            let (is_error, text) = match result {
                Ok(value) => (false, value["text"].as_str().map(str::to_owned).unwrap_or_else(|| value.to_string())),
                Err(error) => (true, error.message),
            };
            Ok(json!({"content":[{"type":"text","text":text}],"isError":is_error}))
        }
        _ => Err((-32601, "Unknown MCP method.".into())),
    }
}

async fn mcp_call(method: &str, args: Value) -> Result<Value, Error> {
    if method != "chat_send" { return bridge_call(method, args).await; }
    if args["mode"] == "full_access" { return Err(invalid("Choose plan, ask, accept_edits, or auto.")); }
    turn(Bridge::connect().await?, args, DEFAULT_TIMEOUT, |_, _| Ok(()), None).await
}

#[derive(Default)]
struct Session {
    project: String,
    chat: Option<String>,
    cancel: Option<oneshot::Sender<()>>,
    active: bool,
}
type Sessions = Arc<Mutex<HashMap<String, Session>>>;

async fn acp(messages: &mut mpsc::Receiver<io::Result<Value>>) -> Result<(), Error> {
    let sessions = Sessions::default();
    let mut initialized = false;
    let mut tasks = JoinSet::new();
    loop {
        let request = tokio::select! {
            request = messages.recv() => request,
            _ = tasks.join_next(), if !tasks.is_empty() => continue,
        };
        let Some(request) = request else { break };
        let Ok(request) = request else { output(&rpc_error(Value::Null, -32700, "Invalid JSON-RPC frame."))?; continue };
        let id = request["id"].clone();
        let params = &request["params"];
        if request["jsonrpc"] != "2.0" || request["method"].as_str().is_none() {
            output(&rpc_error(id, -32600, "Invalid JSON-RPC request."))?;
            continue;
        }
        if request["method"] == "session/cancel" {
            if let Some(id) = params["sessionId"].as_str() {
                if let Some(cancel) = sessions.lock().unwrap().get_mut(id).and_then(|session| session.cancel.take()) {
                    let _ = cancel.send(());
                }
            }
            continue;
        }
        if request.get("id").is_none() { continue; }
        let reply = match request["method"].as_str() {
            Some("initialize") => {
                if !params["protocolVersion"].as_u64().is_some_and(|version| version >= 1) {
                    rpc_error(id, -32602, "This adapter requires ACP v1.")
                } else {
                    initialized = true;
                    rpc(id, json!({"protocolVersion":1,"agentCapabilities":{"loadSession":false},
                        "authMethods":[],"agentInfo":{"name":"progravity","version":env!("CARGO_PKG_VERSION")}}))
                }
            }
            _ if !initialized => rpc_error(id, -32000, "Initialize the ACP connection first."),
            Some("session/new") => {
                match acp_new(params, &sessions).await {
                    Ok(session) => rpc(id, json!({"sessionId":session})),
                    Err(error) => rpc_error(id, -32602, &error.message),
                }
            }
            Some("session/prompt") => {
                match acp_prompt(id.clone(), params, &sessions, &mut tasks) {
                    Ok(()) => continue,
                    Err(error) => rpc_error(id, -32602, &error.message),
                }
            }
            _ => rpc_error(id, -32601, "Unknown ACP method."),
        };
        output(&reply)?;
    }
    for session in sessions.lock().unwrap().values_mut() {
        if let Some(cancel) = session.cancel.take() { let _ = cancel.send(()); }
    }
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while tasks.join_next().await.is_some() {}
    }).await;
    Ok(())
}

async fn acp_new(params: &Value, sessions: &Sessions) -> Result<String, Error> {
    let cwd = params["cwd"].as_str().filter(|cwd| !cwd.is_empty()).ok_or_else(|| invalid("Provide a registered project folder."))?;
    if params["mcpServers"].as_array().is_some_and(|servers| !servers.is_empty()) {
        return Err(invalid("Configure MCP servers in the Progravity desktop app."));
    }
    if sessions.lock().unwrap().len() >= 32 { return Err(invalid("Open up to 32 ACP sessions.")); }
    let project = bridge_call("project_resolve", json!({"project":cwd})).await?;
    let project = project["id"].as_str().ok_or_else(|| invalid("Choose a registered project."))?.to_owned();
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| Error::new("internal", "Could not create an ACP session id."))?;
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    sessions.lock().unwrap().insert(id.clone(), Session { project, ..Session::default() });
    Ok(id)
}

fn text_prompt(params: &Value) -> Result<String, Error> {
    let parts = params["prompt"].as_array().ok_or_else(|| invalid("Provide text prompt content."))?;
    let values = parts.iter().map(|part| {
        if part["type"] == "text" { part["text"].as_str().ok_or_else(|| invalid("A prompt part is missing its text.")) }
        else { Err(invalid("ACP prompts support text content.")) }
    }).collect::<Result<Vec<_>, _>>()?;
    let text = values.join("\n");
    if text.trim().is_empty() || text.len() > 32 * 1024 { return Err(invalid("Provide a prompt of 1 to 32768 bytes.")); }
    Ok(text)
}

fn acp_prompt(id: Value, params: &Value, sessions: &Sessions, tasks: &mut JoinSet<()>) -> Result<(), Error> {
    let key = params["sessionId"].as_str().ok_or_else(|| invalid("Provide an ACP session id."))?.to_owned();
    let text = text_prompt(params)?;
    let mut sessions_guard = sessions.lock().unwrap();
    let session = sessions_guard.get_mut(&key).ok_or_else(|| invalid("That ACP session does not exist."))?;
    if session.active { return Err(Error::new("busy", "The ACP session already has an active turn.")); }
    let (signal, cancel) = oneshot::channel();
    session.cancel = Some(signal);
    session.active = true;
    let project = session.project.clone();
    let chat = session.chat.clone();
    drop(sessions_guard);
    let sessions = sessions.clone();
    tasks.spawn(async move {
        let result = match Bridge::connect().await {
            Ok(bridge) => {
                let mut previous = String::new();
                turn(bridge, json!({"project":project,"chat":chat,"prompt":text,"mode":"plan"}), DEFAULT_TIMEOUT, |event, data| {
                    if event == "queued" {
                        if let Some(session) = sessions.lock().unwrap().get_mut(&key) {
                            session.chat = data["chat"].as_str().map(str::to_owned);
                        }
                    }
                    if event == "text" {
                        let text = data["text"].as_str().unwrap_or_default();
                        let delta = text.strip_prefix(&previous).unwrap_or(text);
                        if !delta.is_empty() {
                            output(&json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":key,
                                "update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":delta}}
                            }}))?;
                        }
                        previous = text.into();
                    }
                    Ok(())
                }, Some(cancel)).await
            }
            Err(error) => Err(error),
        };
        if let Some(session) = sessions.lock().unwrap().get_mut(&key) {
            session.active = false;
            session.cancel = None;
        }
        let _ = output(&match result {
            Ok(_) => rpc(id, json!({"stopReason":"end_turn"})),
            Err(ref error) if error.code == "cancelled" => rpc(id, json!({"stopReason":"cancelled"})),
            Err(error) => rpc_error(id, -32000, &error.message),
        });
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn mcp_handshake_and_tool_dispatch() {
        let mut initialized = false;
        let request = |method, params| json!({"jsonrpc":"2.0","id":1,"method":method,"params":params});
        assert_eq!(mcp_request(request("tools/list", json!({})), &mut initialized).await.unwrap_err().0, -32000);
        assert_eq!(mcp_request(request("initialize", json!({"protocolVersion":MCP_VERSION})), &mut initialized).await.unwrap()["protocolVersion"], MCP_VERSION);
        let list = mcp_request(request("tools/list", json!({})), &mut initialized).await.unwrap();
        assert_eq!(list["tools"].as_array().unwrap().len(), 5);
        let invalid = mcp_request(request("tools/call", json!({"name":"progravity_ask","arguments":{"mode":"full_access"}})), &mut initialized).await.unwrap();
        assert_eq!(invalid["isError"], true);
    }

    #[test]
    fn acp_prompt_is_text_and_session_is_required() {
        let mut tasks = JoinSet::new();
        let params = json!({"sessionId":"missing","prompt":[{"type":"text","text":"hello"}]});
        assert_eq!(text_prompt(&params).unwrap(), "hello");
        assert!(acp_prompt(json!(1), &params, &Sessions::default(), &mut tasks).is_err());
        assert!(text_prompt(&json!({"prompt":[{"type":"resource"}]})).is_err());
    }
}

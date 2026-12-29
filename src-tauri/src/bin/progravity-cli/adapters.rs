use super::{Bridge, DEFAULT_TIMEOUT, Error, Value, bridge_call, bridge_proto, invalid, json, output, turn};
use std::io::{self, BufRead, Read};
use tokio::sync::mpsc;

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

pub(super) fn rpc(id: Value, result: Value) -> Value { json!({"jsonrpc":"2.0","id":id,"result":result}) }
pub(super) fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}

/// The requests on stdin, one a line of up to `limit` bytes.
pub(super) fn requests(limit: usize) -> mpsc::Receiver<io::Result<Value>> {
    let (send, recv) = mpsc::channel(16);
    std::thread::spawn(move || {
        let mut reader = io::stdin().lock();
        let mut line = Vec::new();
        loop {
            line.clear();
            match (&mut reader).take((limit + 1) as u64).read_until(b'\n', &mut line) {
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

pub(super) async fn run() -> Result<(), Error> {
    let mut messages = requests(bridge_proto::MAX_FRAME);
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
            // The caller may be a model. Never forward ACP-only fields or bridge options outside this tool's schema.
            let allowed = schema(name);
            if arguments.as_object().unwrap().keys().any(|key| allowed["properties"].get(key).is_none()) {
                return Err((-32602, "Unknown tool argument.".into()));
            }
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
        for (name, arguments) in [("progravity_ask", json!({"app":"IDE","tools":{}})), ("progravity_projects", json!({"paths":true}))] {
            assert_eq!(mcp_request(request("tools/call", json!({"name":name,"arguments":arguments})), &mut initialized).await.unwrap_err().0, -32602);
        }
    }
}

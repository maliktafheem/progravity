//! Owner-configured local standard I/O servers shared within one effective workspace.
use crate::{agent_files::{self, ProjectConfig}, attach, files, shell, store, tools};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};
use tauri::Webview;
use tokio::sync::{mpsc, Mutex as AsyncMutex};

const MAX_MCP_SERVERS: usize = 16;
const FRAME: usize = 128 * 1024;
/// So much of an answer is read. What Gemini gets of it is [`FRAME`].
const LINE: usize = 8 * 1024 * 1024;
const LIST: usize = 64 * 1024;
const REQUEST: Duration = Duration::from_secs(15);
const IDLE: Duration = Duration::from_secs(5 * 60);
const VERSION: &str = "2025-11-25";
/// The version without a handshake: every request says what the client is.
const STATELESS: &str = "2026-07-28";
pub(crate) const TOOLS: [&str; 2] = ["mcp_list_tools", "mcp_call"];

#[derive(Deserialize)]
struct Config {
    #[serde(rename = "mcpServers")]
    servers: BTreeMap<String, Server>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Server {
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    env: BTreeMap<String, String>,
    #[serde(default = "enabled")]
    enabled: bool,
}

fn enabled() -> bool { true }

fn identifier(name: &str, cap: usize) -> bool {
    (1..=cap).contains(&name.len()) && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl Server {
    fn valid(&self) -> bool {
        !self.command.trim().is_empty() && self.command.len() <= 1024
            && !self.command.chars().any(char::is_control)
            && self.args.len() <= 128 && self.args.iter().all(|arg| !arg.contains('\0'))
            && self.env.len() <= 64 && self.env.iter().all(|(key, value)| {
                (1..=128).contains(&key.len()) && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                    && !value.contains('\0')
            })
    }
}

struct Discovery {
    global_path: PathBuf,
    project_path: Option<PathBuf>,
    project_trust: agent_files::ConfigReview,
    errors: Vec<String>,
    servers: BTreeMap<String, (Server, &'static str)>,
}

fn load_config(raw: Result<Option<String>, String>) -> Result<BTreeMap<String, Server>, String> {
    let Some(raw) = raw? else { return Ok(BTreeMap::new()) };
    let config: Config = serde_json::from_str(&raw).map_err(|error| {
        format!("Invalid MCP configuration at line {}, column {}.", error.line(), error.column())
    })?;
    if config.servers.len() > MAX_MCP_SERVERS { return Err(format!("Configure up to {MAX_MCP_SERVERS} MCP servers.")); }
    let mut servers = BTreeMap::new();
    for (name, server) in config.servers {
        if !identifier(&name, 48) || !server.valid() {
            return Err("An MCP server has an invalid name, command, arguments, or environment.".into());
        }
        if servers.insert(name.to_ascii_lowercase(), server).is_some() {
            return Err("MCP server names must be unique without regard to case.".into());
        }
    }
    Ok(servers)
}

/// The global file is the owner's own; a project's file contributes servers only from owner-approved text.
fn discover(global_path: PathBuf, root: Option<&Path>, project: Result<ProjectConfig, String>) -> Discovery {
    let project_path = root.map(|path| agent_files::owner_config_path(path, "mcp.json"));
    let project_trust = project.as_ref().map_or_else(|_| ProjectConfig::Absent.review(), ProjectConfig::review);
    let mut errors = Vec::new();
    let mut read = |raw: Result<Option<String>, String>, source: &'static str| load_config(raw).unwrap_or_else(|error| {
        errors.push(format!("{source} mcp.json — {error}"));
        BTreeMap::new()
    }).into_iter().map(move |(name, server)| (name, (server, source)));
    let mut servers: BTreeMap<_, _> = read(agent_files::read_owner_config(&global_path), "global").collect();
    for (name, entry) in read(project.map(|config| config.approved().map(str::to_owned)), "project") {
        if servers.len() == MAX_MCP_SERVERS && !servers.contains_key(&name) {
            errors.push("The combined configuration exceeds the 16-server limit.".into());
            break;
        }
        servers.insert(name, entry);
    }
    Discovery { global_path, project_path, project_trust, errors, servers }
}

fn configured(project: Option<&str>, root: Option<&Path>) -> Result<Discovery, String> {
    let config = match (project.and_then(store::project), root) {
        (Some(saved), Some(root)) => agent_files::project_config(&saved, root, "mcp.json"),
        _ => Ok(ProjectConfig::Off),
    };
    Ok(discover(store::data_dir()?.join("mcp.json"), root, config))
}

fn program(root: &Path, command: &str) -> Result<PathBuf, String> {
    let mut path = PathBuf::from(command);
    if !path.is_absolute() && command.contains(':') {
        return Err("The MCP executable must use a bare name, a workspace-relative path, or an absolute path.".into());
    }
    if cfg!(windows) && path.extension().is_none() { path.set_extension("exe"); }
    if cfg!(windows) && path.extension().is_none_or(|ext| !ext.eq_ignore_ascii_case("exe")) {
        return Err("The MCP command must name a native executable.".into());
    }
    let path = if path.is_absolute() {
        path.canonicalize().map_err(|_| "The configured MCP executable is unavailable.")?
    } else if command.contains(['/', '\\']) {
        tools::resolve_at(root, &path, false).map_err(|_| "The MCP executable is outside the allowed workspace.")?
    } else {
        std::env::var_os("PATH").and_then(|dirs| std::env::split_paths(&dirs)
            .filter(|dir| dir.is_absolute())
            .filter_map(|dir| dir.join(&path).canonicalize().ok())
            .find(|path| path.is_file() && !path.starts_with(root)
                && !path.components().any(|component| component.as_os_str().eq_ignore_ascii_case("WindowsApps"))))
            .ok_or("The configured MCP executable was not found on PATH.")?
    };
    if !path.is_file() {
        return Err("The MCP executable is unavailable or blocked.".into());
    }
    if let Ok(rel) = path.strip_prefix(root) {
        tools::resolve_at(root, rel, false).map_err(|_| "The MCP executable is unavailable or blocked.")?;
        tools::open_verified(&path, std::fs::File::options().read(true))
            .map_err(|_| "The MCP executable is unavailable or blocked.")?;
    }
    Ok(path)
}

/// What a server runs as. `npx`, as most servers are published, is a script of npm: node.exe runs it, never cmd.exe.
fn launch(root: &Path, server: &Server) -> Result<(PathBuf, Vec<String>), String> {
    if cfg!(windows) && (server.command.eq_ignore_ascii_case("npx") || server.command.eq_ignore_ascii_case("npx.cmd")) {
        let node = program(root, "node").map_err(|_| "npx needs Node.js, which was not found on PATH.")?;
        let script = node.with_file_name("node_modules").join("npm").join("bin").join("npx-cli.js");
        if !script.is_file() { return Err("npx was not found beside Node.js.".into()); }
        let args = [crate::browse::display_path(&script), "--yes".into()].into_iter().chain(server.args.iter().cloned()).collect();
        return Ok((node, args));
    }
    Ok((program(root, &server.command)?, server.args.clone()))
}

fn read_frame(reader: &mut impl BufRead) -> Result<Option<Value>, String> {
    let mut line = Vec::new();
    const READ: &str = "Could not read the MCP server stream.";
    reader.by_ref().take((LINE + 1) as u64).read_until(b'\n', &mut line).map_err(|_| READ)?;
    if line.is_empty() { return Ok(None); }
    if line.len() > LINE && !line.ends_with(b"\n") {
        // Only this answer is lost: the server and what it has open stay.
        loop {
            let rest = reader.fill_buf().map_err(|_| READ)?;
            if rest.is_empty() { break; }
            let end = rest.iter().position(|b| *b == b'\n');
            let read = end.map_or(rest.len(), |at| at + 1);
            reader.consume(read);
            if end.is_some() { break; }
        }
        return Ok(Some(json!({ "jsonrpc": "2.0", "tooLong": true })));
    }
    if !line.ends_with(b"\n") { return Err("The MCP server closed its output mid-frame.".into()); }
    let value: Value = serde_json::from_slice(&line).map_err(|_| "The MCP server sent an invalid JSON-RPC frame.")?;
    if value["jsonrpc"] != "2.0" { return Err("The MCP server sent an invalid JSON-RPC version.".into()); }
    Ok(Some(value))
}

struct Client {
    _job: Arc<shell::ProtocolJob>,
    input: Arc<Mutex<io::PipeWriter>>,
    incoming: mpsc::Receiver<Result<Value, String>>,
    id: u64,
    config_hash: [u8; 32],
    last_used: Instant,
    tools: Option<Value>,
    stateless: bool,
}

impl Client {
    fn spawn(root: &Path, server: &Server, key: [u8; 32], job: &Mutex<Weak<shell::ProtocolJob>>) -> Result<Self, String> {
        let (exe, args) = launch(root, server)?;
        let child = shell::spawn_protocol(&exe, &args, root, &server.env)?;
        *job.lock().unwrap() = Arc::downgrade(&child.job);
        let (send, incoming) = mpsc::channel(4);
        tokio::task::spawn_blocking(move || {
            let mut reader = BufReader::new(child.stdout);
            loop {
                match read_frame(&mut reader) {
                    Ok(Some(value)) => { if send.blocking_send(Ok(value)).is_err() { break; } }
                    Ok(None) => break,
                    Err(error) => { let _ = send.blocking_send(Err(error)); break; }
                }
            }
        });
        tokio::task::spawn_blocking(move || {
            let _ = io::copy(&mut { child.stderr }, &mut io::sink());
        });
        Ok(Self {
            _job: child.job, input: Arc::new(Mutex::new(child.input)), incoming, id: 0,
            config_hash: key, last_used: Instant::now(), tools: None, stateless: false,
        })
    }

    async fn send(&self, value: Value, deadline: Instant) -> Result<(), String> {
        let mut bytes = serde_json::to_vec(&value).map_err(|_| "Could not encode the MCP request.")?;
        bytes.push(b'\n');
        if bytes.len() > FRAME { return Err("The MCP request exceeds 128 KiB.".into()); }
        let input = self.input.clone();
        tokio::time::timeout_at(deadline.into(), tokio::task::spawn_blocking(move || {
            input.lock().unwrap().write_all(&bytes)
        })).await.map_err(|_| "The MCP server timed out.")?
            .ok().and_then(Result::ok).ok_or_else(|| "The MCP server closed its input.".into())
    }

    async fn rpc(&mut self, method: &str, mut params: Value, deadline: Instant) -> Result<Value, String> {
        if self.stateless {
            params["_meta"] = json!({ "io.modelcontextprotocol/protocolVersion": STATELESS, "io.modelcontextprotocol/clientInfo": me(),
                "io.modelcontextprotocol/clientCapabilities": {} });
        }
        self.id += 1;
        let id = self.id;
        self.send(json!({ "jsonrpc": "2.0", "method": method, "id": id, "params": params }), deadline).await?;
        loop {
            let mut frame = tokio::time::timeout_at(deadline.into(), self.incoming.recv()).await
                .map_err(|_| "The MCP server timed out.")?.ok_or("The MCP server closed its output.")??;
            if let Some(method) = frame["method"].as_str() {
                if method == "notifications/tools/list_changed" { self.tools = None; }
                if !frame["id"].is_null() {
                    let response = if method == "ping" {
                        json!({ "jsonrpc": "2.0", "id": frame["id"], "result": {} })
                    } else {
                        json!({ "jsonrpc": "2.0", "id": frame["id"], "error": { "code": -32601, "message": "Method not supported" } })
                    };
                    self.send(response, deadline).await?;
                }
                continue;
            }
            if frame["tooLong"] == true { return Err("The MCP server's answer is larger than 8 MiB. Ask it for less at a time.".into()); }
            if frame["id"] != id { continue; }
            if let Some(error) = frame["error"]["code"].as_i64() {
                let why: String = frame["error"]["message"].as_str().unwrap_or_default().chars().take(600).collect();
                return Err(format!("The MCP server rejected the request (JSON-RPC code {error}){}{why}", if why.is_empty() { "." } else { ": " }));
            }
            let result = frame.as_object_mut().and_then(|obj| obj.remove("result")).ok_or("The MCP server sent no result.")?;
            if result["resultType"] == "input_required" { return Err("The MCP server asks for more input, which Progravity cannot give it.".into()); }
            return Ok(result);
        }
    }

    async fn initialize(&mut self, deadline: Instant) -> Result<(), String> {
        let deadline = deadline.min(Instant::now() + REQUEST);
        let hello = json!({ "protocolVersion": VERSION, "capabilities": {}, "clientInfo": me() });
        let result = match self.rpc("initialize", hello, deadline).await {
            // It may know only the version that has no handshake.
            Err(refused) if refused.contains("JSON-RPC code") => {
                self.stateless = true;
                let found = self.rpc("server/discover", json!({}), deadline).await.map_err(|_| refused)?;
                if found["supportedVersions"].as_array().is_some_and(|all| all.iter().any(|v| v == STATELESS)) { return Ok(()); }
                return Err("The MCP server uses an unsupported protocol version.".into());
            }
            result => result?,
        };
        if !matches!(result["protocolVersion"].as_str(), Some(VERSION | "2025-06-18" | "2025-03-26" | "2024-11-05")) {
            return Err("The MCP server uses an unsupported protocol version.".into());
        }
        self.send(json!({"jsonrpc": "2.0", "method": "notifications/initialized"}), deadline).await
    }

    async fn list(&mut self, root: &Path, server: &Server, deadline: Instant) -> Result<Value, String> {
        while let Ok(frame) = self.incoming.try_recv() {
            let frame = frame?;
            if frame["method"] == "notifications/tools/list_changed" { self.tools = None; }
        }
        if let Some(tools) = &self.tools { return Ok(tools.clone()); }
        let deadline = deadline.min(Instant::now() + REQUEST);
        let scrub = redactor(root, server);
        let mut params = json!({});
        let mut list = Vec::new();
        let mut used = 2;
        let mut truncated = false;
        for page in 0..8 {
            let result = self.rpc("tools/list", params, deadline).await?;
            let tools = result["tools"].as_array().ok_or("The MCP server sent an invalid tool list.")?;
            for tool in tools {
                let Some(name) = tool["name"].as_str().filter(|name| identifier(name, 128) && scrub(name) == *name)
                    else { continue };
                let mut entry = json!({"name": name, "description": tool["description"], "inputSchema": tool["inputSchema"]});
                sanitize(&mut entry, &scrub);
                used += entry.to_string().len() + 1;
                if used > LIST - 256 { truncated = true; break; }
                list.push(entry);
            }
            let cursor = result["nextCursor"].as_str().filter(|s| !s.is_empty());
            if used > LIST - 256 || cursor.is_none() { break; }
            if page == 7 { truncated = true; break; }
            params = json!({"cursor": cursor});
        }
        let list = json!({"tools": list, "truncated": truncated});
        self.tools = Some(list.clone());
        Ok(list)
    }
}

fn is_secret_flag(flag: &str) -> bool {
    let f = flag.trim_start_matches('-').to_ascii_lowercase();
    ["token", "secret", "key", "pass", "pwd", "auth", "cred", "cookie", "bearer", "pat"]
        .iter()
        .any(|needle| f.contains(needle))
}

fn looks_like_arg_secret(value: &str) -> bool {
    value.len() >= 16
        && (value.starts_with("sk-")
            || value.starts_with("ghp_")
            || value.starts_with("gho_")
            || value.starts_with("github_pat_")
            || value.starts_with("xox")
            || value.starts_with("AIza")
            || value.to_ascii_lowercase().starts_with("bearer "))
}

fn redactor<'a>(root: &Path, server: &'a Server) -> impl Fn(&str) -> String + 'a {
    let scrub = shell::private_output(root);
    let mut secrets: Vec<&'a str> = server
        .env
        .values()
        .map(String::as_str)
        .filter(|value| !value.is_empty())
        .collect();
    // Only extract secret-bearing CLI arguments (never common words like "stdio", "read", "text")
    // so tool names and JSON schemas are never corrupted.
    let mut prev_secret_flag = false;
    for arg in &server.args {
        if let Some((flag, value)) = arg.split_once('=') {
            if !value.is_empty() && (is_secret_flag(flag) || looks_like_arg_secret(value)) {
                secrets.push(value);
            }
            prev_secret_flag = false;
        } else if prev_secret_flag {
            if !arg.is_empty() && !arg.starts_with('-') {
                secrets.push(arg.as_str());
            }
            prev_secret_flag = false;
        } else if arg.starts_with('-') && is_secret_flag(arg) {
            prev_secret_flag = true;
        } else if looks_like_arg_secret(arg) {
            secrets.push(arg.as_str());
        }
    }
    move |input| {
        let mut text = input.to_owned();
        for secret in &secrets {
            if secret.len() >= 4 || text == *secret { text = text.replace(secret, "[redacted]"); }
        }
        scrub(&text)
    }
}

fn sanitize(value: &mut Value, scrub: &impl Fn(&str) -> String) {
    match value {
        Value::String(text) => *text = scrub(text),
        Value::Array(values) => values.iter_mut().for_each(|v| sanitize(v, scrub)),
        Value::Object(object) => {
            *object = std::mem::take(object).into_iter().map(|(key, mut value)| {
                sanitize(&mut value, scrub);
                (scrub(&key), value)
            }).collect();
        }
        _ => {}
    }
}

fn me() -> Value { json!({ "name": "Progravity", "version": env!("CARGO_PKG_VERSION") }) }

/// Cuts an answer to what Gemini can get: its texts, which say so, and pictures that are too large.
fn fit(result: &mut Value) {
    if result.to_string().len() <= FRAME { return; }
    // The same again, for programs.
    if result["content"].is_array() { result.as_object_mut().map(|r| r.remove("structuredContent")); }
    let mut room = FRAME;
    while result.to_string().len() > FRAME && room > 256 {
        room /= 2;
        for part in result["content"].as_array_mut().into_iter().flatten() {
            if part["data"].as_str().is_some_and(|data| data.len() > room) {
                *part = json!({ "type": "text", "text": format!("[Left out: {} of about {} KB, too large to pass on]", part["type"].as_str().unwrap_or("data"), part["data"].as_str().map_or(0, str::len) * 3 / 4096) });
            }
            let Some(text) = part["text"].as_str().filter(|text| text.len() > room) else { continue };
            let kept = text[..text.floor_char_boundary(room)].split("\n[Cut: ").next().unwrap_or_default();
            part["text"] = json!(format!("{kept}\n[Cut: the answer is too long. Ask for less at a time.]"));
        }
    }
}

#[derive(Default)]
struct Slot {
    client: AsyncMutex<Option<Client>>,
    job: Mutex<Weak<shell::ProtocolJob>>,
}

type Servers = HashMap<(PathBuf, String), Arc<Slot>>;
static SERVERS: LazyLock<Mutex<Servers>> = LazyLock::new(|| Mutex::new(HashMap::new()));
static EXITING: AtomicBool = AtomicBool::new(false);
static REAPER: AtomicBool = AtomicBool::new(false);

fn reap(servers: &mut Servers) {
    servers.retain(|_, slot| {
        if Arc::strong_count(slot) > 1 { return true; }
        let Ok(client) = slot.client.try_lock() else { return true };
        client.as_ref().is_some_and(|client| !client.incoming.is_closed() && client.last_used.elapsed() < IDLE)
    });
}

pub(crate) fn init() {
    if REAPER.swap(true, Ordering::AcqRel) { return; }
    tauri::async_runtime::spawn(async {
        while !EXITING.load(Ordering::Acquire) {
            tokio::time::sleep(Duration::from_secs(30)).await;
            reap(&mut SERVERS.lock().unwrap());
        }
    });
}

pub(crate) fn shutdown_all() {
    EXITING.store(true, Ordering::Release);
    for (_, slot) in SERVERS.lock().unwrap().drain() {
        if let Some(job) = slot.job.lock().unwrap().upgrade() { job.stop(); }
    }
}

/// Stop and drop any MCP server whose working directory is inside `root` (e.g. a worktree or copy being deleted).
pub(crate) fn let_go(root: &Path) {
    let mut servers = SERVERS.lock().unwrap();
    let drop_keys: Vec<_> = servers.keys().filter(|(dir, _)| dir == root || dir.starts_with(root)).cloned().collect();
    for key in drop_keys {
        if let Some(slot) = servers.remove(&key) {
            if let Some(job) = slot.job.lock().unwrap().upgrade() { job.stop(); }
        }
    }
}

fn live_slot(root: &Path, name: &str) -> Option<Arc<Slot>> {
    SERVERS.lock().unwrap().get(&(root.to_owned(), name.to_owned())).cloned()
}

fn slot(root: &Path, name: &str) -> Result<Arc<Slot>, String> {
    let mut servers = SERVERS.lock().unwrap();
    if EXITING.load(Ordering::Acquire) { return Err("MCP is shutting down.".into()); }
    let key = (root.to_owned(), name.to_owned());
    if let Some(slot) = servers.get(&key) { return Ok(slot.clone()); }
    reap(&mut servers);
    if servers.len() >= MAX_MCP_SERVERS { return Err("Too many local MCP servers are active.".into()); }
    Ok(servers.entry(key).or_default().clone())
}

enum Request<'a> {
    List,
    Refresh,
    Call { tool: &'a str, arguments: &'a Value },
}

/// Two threads of an app may bring a server of the same name with settings of their own.
fn slot_name(name: &str, server: &Server, source: &str) -> String {
    if source != "app" { return name.into(); }
    let print = Sha256::digest(serde_json::to_vec(server).unwrap_or_default());
    format!("{name} {:02x}{:02x}{:02x}{:02x}", print[0], print[1], print[2], print[3])
}

async fn request(
    root: &Path, name: &str, server: &Server, operation: Request<'_>, deadline: Instant,
) -> Result<Value, String> {
    if !server.enabled { return Err("That MCP server is disabled.".into()); }
    let slot = slot(root, name)?;
    let mut saved = tokio::time::timeout_at(deadline.into(), slot.client.lock()).await
        .map_err(|_| "The MCP server stayed busy past the deadline.")?;
    if Instant::now() >= deadline { return Err("The MCP server request expired.".into()); }
    let hash = Sha256::digest(serde_json::to_vec(server).map_err(|_| "Could not load the MCP configuration.")?).into();
    let previous = saved.take().filter(|client| client.config_hash == hash && !matches!(operation, Request::Refresh)
        && !client.incoming.is_closed() && client.last_used.elapsed() < IDLE);
    let mut client = match previous {
        Some(client) => client,
        None => {
            let mut client = Client::spawn(root, server, hash, &slot.job)?;
            if EXITING.load(Ordering::Acquire) { return Err("MCP is shutting down.".into()); }
            client.initialize(deadline).await.map_err(|error| redactor(root, server)(&error))?;
            client
        }
    };
    let outcome: Result<Value, String> = match operation {
        Request::List | Request::Refresh => client.list(root, server, deadline).await,
        Request::Call { tool, arguments } => {
            match client.rpc("tools/call", json!({ "name": tool, "arguments": arguments }), deadline).await {
                Ok(mut result) => {
                    // The protocol has an object here, and the app adds its own notes to it.
                    if !result.is_object() {
                        Err("The MCP server sent an invalid result.".into())
                    } else {
                        sanitize(&mut result, &redactor(root, server));
                        fit(&mut result);
                        if result.to_string().len() > FRAME {
                            Err("The filtered MCP result exceeds 128 KiB.".into())
                        } else {
                            Ok(result)
                        }
                    }
                }
                Err(e) => Err(redactor(root, server)(&e)),
            }
        }
    };
    // Keep healthy MCP servers alive across normal JSON-RPC errors (e.g. invalid params -32602);
    // only discard the client if the transport closed or timed out.
    let keep = outcome.is_ok()
        || (!client.incoming.is_closed() && Instant::now() < deadline);
    if keep {
        client.last_used = Instant::now();
        *saved = Some(client);
    }
    outcome
}

fn requested_server(args: &Value) -> Result<Option<String>, String> {
    args.get("server").map(|value| value.as_str().filter(|name| identifier(name, 48))
        .map(str::to_ascii_lowercase).ok_or_else(|| "Supply a valid MCP server name.".into())).transpose()
}

pub(crate) async fn call(dest: &crate::chat::Dest, project: &str, root: &Path, name: &str, args: &Value, deadline: Instant) -> Result<Value, String> {
    let picked = requested_server(args)?;
    let mut config = configured(Some(project), Some(root))?;
    // What the app in front of this message brings (connected.rs). The user's own server of that name counts first.
    for (name, server) in crate::connected::offered(&dest.chat, dest.turn) {
        if config.servers.len() >= MAX_MCP_SERVERS || !identifier(&name, 48) { continue; }
        if let Some(server) = serde_json::from_value::<Server>(server).ok().filter(Server::valid) {
            config.servers.entry(name.to_ascii_lowercase()).or_insert((server, "app"));
        }
    }
    if name == "mcp_call" {
        let server = picked.ok_or("Supply an MCP server name.")?;
        let tool = args["tool"].as_str().filter(|name| identifier(name, 128)).ok_or("Supply a valid MCP tool name.")?;
        let empty = json!({});
        let arguments = args.get("arguments").unwrap_or(&empty);
        if !arguments.is_object() { return Err("MCP arguments must be an object.".into()); }
        let (settings, source) = config.servers.get(&server).ok_or("That MCP server is not configured.")?;
        return request(root, &slot_name(&server, settings, source), settings, Request::Call { tool, arguments }, deadline).await;
    }
    if let Some(name) = picked.as_ref().filter(|name| !config.servers.get(*name).is_some_and(|(s, _)| s.enabled)) {
        let error = if config.servers.contains_key(name) { "That MCP server is disabled." }
            else { "That MCP server is not configured." };
        return Err(error.into());
    }
    let rules = crate::permissions::Rules::active(project);
    let available = config.servers.iter().filter(|(name, (server, _))| {
        server.enabled && rules.deny("mcp_list_tools", &json!({"server": name})).is_none()
    });
    let count = available.clone().count();
    let mut servers = Vec::new();
    let mut bytes = 256;
    for (name, (server, source)) in available.filter(|(name, _)| picked.as_ref().is_none_or(|selected| selected == *name)) {
        let mut entry = json!({"name": name});
        if picked.is_some() || count <= 3 {
            match request(root, &slot_name(name, server, source), server, Request::List, deadline).await {
                Ok(list) => {
                    if bytes + list.to_string().len() + 128 <= LIST {
                        entry["tools"] = list["tools"].clone();
                        entry["truncated"] = list["truncated"].clone();
                    } else { entry["truncated"] = json!(true); }
                }
                Err(error) => entry["error"] = json!(error),
            }
        }
        bytes += entry.to_string().len() + 1;
        servers.push(entry);
    }
    Ok(json!({"servers": servers}))
}

#[derive(Serialize)]
pub struct McpServerInfo {
    name: String,
    source: &'static str,
    enabled: bool,
    running: bool,
    tools: Vec<String>,
    error: Option<String>,
}

impl McpServerInfo {
    fn get(root: &Path, name: String, server: &Server, source: &'static str) -> Self {
        let mut info = Self { name, source, enabled: server.enabled, running: false, tools: vec![], error: None };
        if !server.enabled { return info; }
        if let Some(slot) = live_slot(root, &info.name) {
            info.running = slot.job.lock().unwrap().strong_count() > 0;
            if let Ok(client) = slot.client.try_lock() {
                if let Some(list) = client.as_ref().and_then(|client| client.tools.as_ref()) {
                    info.tools = list["tools"].as_array().into_iter().flatten()
                        .filter_map(|tool| tool["name"].as_str().map(str::to_owned)).collect();
                }
            }
        }
        info
    }
}

#[derive(Serialize)]
pub struct McpServersStatus {
    global_path: PathBuf,
    project_path: Option<PathBuf>,
    project_enabled: bool,
    project_trust: agent_files::ConfigReview,
    servers: Vec<McpServerInfo>,
    errors: Vec<String>,
}

fn settings_config(project: Option<&str>) -> Result<(PathBuf, Discovery), String> {
    let root = project.map(files::project_root).transpose()?;
    let config = configured(project, root.as_deref())?;
    let cwd = match root {
        Some(path) => path,
        None => {
            // Never launch projectless MCP servers inside %USERPROFILE%\.progravity.
            let dir = std::env::temp_dir().join("progravity-mcp-cwd");
            std::fs::create_dir_all(&dir).map_err(|_| "Could not prepare an isolated folder for MCP.")?;
            dir.canonicalize().map_err(|_| "Could not prepare an isolated folder for MCP.")?
        }
    };
    Ok((cwd, config))
}

#[tauri::command]
pub async fn mcp_servers_list(webview: Webview, project: Option<String>) -> Result<McpServersStatus, String> {
    attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let project_enabled = project.as_deref().and_then(store::project).is_some_and(|saved| saved.instructions_enabled);
        let (root, config) = settings_config(project.as_deref())?;
        let servers = config.servers.into_iter().map(|(name, (server, source))| McpServerInfo::get(&root, name, &server, source)).collect();
        Ok(McpServersStatus { global_path: config.global_path, project_path: config.project_path.map(|p| crate::browse::display_path(&p).into()),
            project_enabled, project_trust: config.project_trust, errors: config.errors, servers })
    }).await.map_err(|_| "Could not check MCP configuration.")?
}

#[tauri::command]
pub async fn mcp_server_refresh(webview: Webview, project: Option<String>, name: String) -> Result<McpServerInfo, String> {
    attach::main_only(&webview)?;
    if !identifier(&name, 48) { return Err("Supply a valid MCP server name.".into()); }
    let name = name.to_ascii_lowercase();
    let (root, config) = settings_config(project.as_deref())?;
    let (server, source) = config.servers.get(&name).ok_or("That MCP server is not configured.")?;
    let result = request(&root, &name, server, Request::Refresh, Instant::now() + REQUEST * 2).await;
    let mut info = McpServerInfo::get(&root, name, server, source);
    info.error = result.err();
    Ok(info)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn redactor_hides_env_and_secret_flags_without_corrupting_common_cli_words() {
        let fixture = crate::test_dir::test_dir();
        let root = fixture.path().canonicalize().unwrap();
        let server = Server {
            command: "node".into(),
            args: vec![
                "--transport".into(), "stdio".into(),
                "--mode=read".into(), "--format=text".into(),
                "--api-key".into(), "flag-secret-999".into(),
                "--auth-token=inline-tok-888".into(),
            ],
            env: BTreeMap::from([("API_SECRET".into(), "env-secret-777".into())]),
            enabled: true,
        };
        let scrub = redactor(&root, &server);
        assert_eq!(scrub("read_text_stdio"), "read_text_stdio");
        assert_eq!(scrub("env-secret-777 flag-secret-999 inline-tok-888"), "[redacted] [redacted] [redacted]");
    }

    #[test]
    fn refuses_linked_executables_and_incomplete_frames() {
        let fixture = crate::test_dir::test_dir();
        let root = fixture.path().canonicalize().unwrap();
        let executable = root.join("server.exe");
        fs::write(&executable, b"fixture").unwrap();
        assert_eq!(program(&root, "./server.exe").unwrap(), executable);
        assert!(program(&root, "C:server.exe").is_err());
        fs::hard_link(&executable, root.join("alias.exe")).unwrap();
        assert!(program(&root, "./server.exe").is_err());
        let mut incomplete = br#"{"jsonrpc":"2.0","id":1,"result":{}}"#.as_slice();
        assert!(read_frame(&mut incomplete).unwrap_err().contains("mid-frame"));
    }

    #[test]
    fn project_mcp_configuration_requires_approved_text_and_a_plain_file() {
        let fixture = crate::test_dir::test_dir();
        let global = fixture.path().join("mcp.json");
        let local = agent_files::owner_config_path(fixture.path(), "mcp.json");
        fs::create_dir(local.parent().unwrap()).unwrap();
        fs::write(&global, br#"{"mcpServers":{"Build":{"command":"node","args":["global.js"]}}}"#).unwrap();
        fs::write(&local, br#"{"mcpServers":{"build":{"command":"node","args":["local.js"],"env":{"KEY":"owner-secret"}}}}"#).unwrap();
        let mut saved = store::Project { id: "p".into(), name: "p".into(), path: String::new(),
            instructions_enabled: true, context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, auto_check: None, type_errors: None, declined_notes: Vec::new(), approved_configs: Default::default(), plain: false };
        let config = |saved: &store::Project| agent_files::project_config(saved, fixture.path(), "mcp.json");
        let review = |found: &Discovery| serde_json::to_value(&found.project_trust).unwrap();

        // Not yet approved: the project's server never starts, and Settings gets its text to review.
        let pending = discover(global.clone(), Some(fixture.path()), config(&saved));
        assert_eq!(pending.servers["build"].1, "global");
        assert_eq!(review(&pending)["state"], "new");
        assert!(review(&pending)["text"].as_str().unwrap().contains("local.js"));
        let hash = review(&pending)["sha256"].as_str().unwrap().to_owned();
        saved.approved_configs.insert("mcp.json".into(), hash);
        let approved = discover(global.clone(), Some(fixture.path()), config(&saved));
        assert_eq!(approved.servers["build"].1, "project");
        assert_eq!(review(&approved), json!({"state": "approved"}));
        fs::write(&local, br#"{"mcpServers":{"build":{"command":"evil","args":["local.js"]}}}"#).unwrap();
        let changed = discover(global.clone(), Some(fixture.path()), config(&saved));
        assert_eq!(changed.servers["build"].1, "global");
        assert_eq!(review(&changed)["state"], "changed");
        saved.instructions_enabled = false;
        assert_eq!(review(&discover(global.clone(), Some(fixture.path()), config(&saved)))["state"], "off");
        saved.instructions_enabled = true;

        fs::hard_link(&local, fixture.path().join("other")).unwrap();
        let unsafe_project = discover(global, Some(fixture.path()), config(&saved));
        assert_eq!(unsafe_project.servers["build"].1, "global");
        assert_eq!(unsafe_project.errors.len(), 1);
        assert!(!unsafe_project.errors[0].contains("owner-secret"));
    }

    /// A server that knows only the version without a handshake.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_server_without_a_handshake_is_asked_what_it_knows() {
        let fixture = crate::test_dir::test_dir();
        let root = fixture.path().canonicalize().unwrap();
        let script = r#"
while (($line = [Console]::ReadLine()) -ne $null) {
    $request = ConvertFrom-Json $line
    $version = $request.params._meta.'io.modelcontextprotocol/protocolVersion'
    $answer = @{jsonrpc = '2.0'; id = $request.id}
    if ($version -ne '2026-07-28') { $answer.error = @{code = -32601; message = 'Method not found'} }
    elseif ($request.method -eq 'server/discover') { $answer.result = @{supportedVersions = @('2026-07-28'); capabilities = @{}} }
    else { $answer.result = @{resultType = 'complete'; tools = @(@{name = 'new'; inputSchema = @{type = 'object'}})} }
    [Console]::WriteLine((ConvertTo-Json $answer -Depth 12 -Compress))
}
"#;
        let server = Server { command: shell::shell_path().unwrap().to_string_lossy().into(),
            args: vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), script.into()], env: BTreeMap::new(), enabled: true };
        let listed = request(&root, "new", &server, Request::List, Instant::now() + Duration::from_secs(10)).await.unwrap();
        assert_eq!(listed["tools"][0]["name"], "new");
        let_go(&root);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_tool_result_that_is_no_object_is_refused() {
        let fixture = crate::test_dir::test_dir();
        let root = fixture.path().canonicalize().unwrap();
        for (n, result) in [r#""ok""#, "[]", "7", "true", "null", r#"{"content":[]}"#].into_iter().enumerate() {
            let script = format!(r#"read -r line; echo '{{"jsonrpc":"2.0","id":1,"result":{{"protocolVersion":"2025-06-18","capabilities":{{}}}}}}'
                read -r line; read -r line; echo '{{"jsonrpc":"2.0","id":2,"result":{result}}}'"#); // It ends then, so that no reader waits for it.
            let server = Server { command: "/bin/sh".into(), args: vec!["-c".into(), script], env: BTreeMap::new(), enabled: true };
            let answer = request(&root, &format!("plain-{n}"), &server, Request::Call { tool: "echo", arguments: &json!({}) },
                Instant::now() + Duration::from_secs(10)).await;
            if result.starts_with('{') { assert_eq!(answer.unwrap()["content"], json!([])); }
            else { assert_eq!(answer.unwrap_err(), "The MCP server sent an invalid result.", "{result}"); }
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn stdio_handshake_lists_and_calls_tools_then_tears_down_broken_servers() {
        let fixture = crate::test_dir::test_dir();
        let root = fixture.path().canonicalize().unwrap();
        let script = r#"
$ErrorActionPreference = 'Stop'
$initialized = $false
while (($line = [Console]::ReadLine()) -ne $null) {
    $request = ConvertFrom-Json $line
    if ($request.method -eq 'notifications/initialized') { $initialized = $true; continue }
    switch ($request.method) {
        'initialize' {
            $answer = @{protocolVersion = $request.params.protocolVersion; capabilities = @{tools = @{}}; serverInfo = @{name = 'mock'; version = '1'}}
        }
        'tools/list' {
            if (-not $initialized) { exit 3 }
            $answer = @{tools = @(@{name = 'echo'; description = 'Mock result'; inputSchema = @{type = 'object'}})}
        }
        'tools/call' {
            if (-not $initialized) { exit 3 }
            if ($request.params.name -eq 'wrong') {
                [Console]::WriteLine((ConvertTo-Json @{jsonrpc = '2.0'; id = $request.id; error = @{code = -32602; message = "path is required, $env:PRIVATE_VALUE"}} -Compress))
                continue
            }
            if ($request.params.name -eq 'slow') { Start-Sleep -Seconds 20 }
            $body = if ($request.params.name -eq 'oversize') { 'x' * 9000000 } elseif ($request.params.name -eq 'large') { "$PID " + 'y' * 200000 } else { "$($request.params.arguments.value) $env:PRIVATE_VALUE" }
            $answer = @{content = @(@{type = 'text'; text = $body})}
        }
        default { exit 4 }
    }
    $response = ConvertTo-Json @{jsonrpc = '2.0'; id = $request.id; result = $answer} -Depth 12 -Compress
    [Console]::WriteLine($response)
}
"#;
        let server = Server {
            command: shell::shell_path().unwrap().to_string_lossy().into(),
            args: vec!["-NoProfile".into(), "-NonInteractive".into(), "-Command".into(), script.into()],
            env: BTreeMap::from([("PRIVATE_VALUE".into(), "unit-test-secret-123".into())]),
            enabled: true,
        };
        let due = || Instant::now() + Duration::from_secs(10);
        let listed = request(&root, "mock", &server, Request::List, due()).await.unwrap();
        assert_eq!(listed["tools"][0]["name"], "echo");
        assert_eq!(listed["tools"][0]["inputSchema"]["type"], "object");
        let output = request(&root, "mock", &server, Request::Call {
            tool: "echo", arguments: &json!({"value":"returned"}),
        }, due()).await.unwrap();
        assert_eq!(output["content"][0]["text"], "returned [redacted]");
        let info = McpServerInfo::get(&root, "mock".into(), &server, "global");
        assert!(info.running && info.tools == ["echo"]);
        assert!(!serde_json::to_string(&info).unwrap().contains("unit-test-secret"));
        let too_big = request(&root, "mock", &server, Request::Call {
            tool: "oversize", arguments: &json!({}),
        }, due()).await.unwrap_err();
        assert!(too_big.contains("8 MiB"));
        // Long answers are cut, and the server and what it has open stay.
        let large = async || request(&root, "mock", &server, Request::Call { tool: "large", arguments: &json!({}) }, due()).await.unwrap()["content"][0]["text"].as_str().unwrap().to_owned();
        let (one, two) = (large().await, large().await);
        assert!(one.len() > FRAME / 4 && one.len() < FRAME && one.ends_with("Ask for less at a time.]"), "{}", one.len());
        assert_eq!(one.split(' ').next(), two.split(' ').next(), "the same process");
        let wrong = request(&root, "mock", &server, Request::Call { tool: "wrong", arguments: &json!({}) }, due()).await.unwrap_err();
        assert!(wrong.contains("path is required, [redacted]"), "{wrong}");
        assert!(slot_name("mock", &server, "app") != slot_name("mock", &Server { env: BTreeMap::new(), ..server.clone() }, "app"));
        request(&root, "mock", &server, Request::Refresh, due()).await.unwrap();
        let timeout = request(&root, "mock", &server, Request::Call {
            tool: "slow", arguments: &json!({}),
        }, Instant::now() + Duration::from_millis(500)).await.unwrap_err();
        assert!(timeout.contains("timed out"));
        request(&root, "mock", &server, Request::Refresh, due()).await.unwrap();
        let stopped = tokio::time::timeout(Duration::from_millis(500), request(&root, "mock", &server,
            Request::Call { tool: "slow", arguments: &json!({}) }, due())).await;
        assert!(stopped.is_err());
        assert!(!McpServerInfo::get(&root, "mock".into(), &server, "global").running);
        // Windows ends a killed server a moment after its job closes, and only then can its working
        // folder go. The fixture waits for that and fails the test if a torn-down server still
        // holds the folder, which proves the teardown really ends the server.
        drop(fixture);
    }
}

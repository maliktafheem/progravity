//! Type errors right after an edit. When Gemini changes a file, the language server of that language looks at it, and
//! the errors the edit brought go back with its result, so Gemini fixes them in the same reply.
//!
//! Off until the user turns it on for a project: a language server reads the whole project, and some run parts of it, as
//! they do in an editor. A server that lies in the project folder starts only while it is the file the user allowed.
//! One server for each language and folder, at most [`LIVE_AT_ONCE`], which ends after [`IDLE`] without an edit.
use crate::{attach, files, hooks::Scope, shell, store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap},
    io::{self, BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, LazyLock, Mutex, Weak},
    time::{Duration, Instant, SystemTime},
};
use tokio::sync::{mpsc, oneshot, Mutex as AsyncMutex};

/// So long an edit's result waits for a server that already looked at the project, and for one that starts.
const WARM: Duration = Duration::from_secs(3);
const COLD: Duration = Duration::from_secs(8);
/// A look that took longer than the edit could wait goes on so long, and Gemini hears of it with a later step.
const LATE: Duration = Duration::from_secs(120);
const IDLE: Duration = Duration::from_secs(10 * 60);
const LIVE_AT_ONCE: usize = 2;
/// Open files of one server. The one that was not looked at for the longest is closed.
const OPEN: usize = 12;
const FRAME: usize = 16 * 1024 * 1024;
const FILES: usize = 20_000;
/// More changed files than this, and the server starts anew.
const EVENTS: usize = 2_000;
const SHOWN: usize = 10;

/// What a project has turned on: `Project.type_errors`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Allowed {
    /// The servers inside the project folder, each as the user allowed it: its path there, and the hash of the file.
    #[serde(default)]
    pub programs: BTreeMap<String, String>,
}

struct Language {
    id: &'static str,
    name: &'static str,
    /// File name extensions, and what the server calls such a file.
    ends: &'static [(&'static str, &'static str)],
    /// Files besides its own that change what it says.
    configs: &'static [&'static str],
    /// How to get the server, for the settings.
    get: &'static str,
}

const LANGUAGES: [Language; 5] = [
    Language { id: "typescript", name: "TypeScript", configs: &["json"],
        ends: &[("ts", "typescript"), ("tsx", "typescriptreact"), ("mts", "typescript"), ("cts", "typescript"),
            ("js", "javascript"), ("jsx", "javascriptreact"), ("mjs", "javascript"), ("cjs", "javascript")],
        get: "Needs TypeScript 7 or newer, in the project or with npm install -g typescript" },
    Language { id: "python", name: "Python", configs: &["toml", "cfg", "json"], ends: &[("py", "python"), ("pyi", "python")],
        get: "Needs Pyright: npm install -g pyright" },
    Language { id: "rust", name: "Rust", configs: &["toml", "lock"], ends: &[("rs", "rust")],
        get: "Needs rust-analyzer: rustup component add rust-analyzer" },
    Language { id: "go", name: "Go", configs: &["mod", "sum", "work"], ends: &[("go", "go")],
        get: "Needs gopls: go install golang.org/x/tools/gopls@latest" },
    Language { id: "cpp", name: "C and C++", configs: &["json", "txt"],
        ends: &[("c", "c"), ("h", "cpp"), ("cc", "cpp"), ("cpp", "cpp"), ("cxx", "cpp"), ("hpp", "cpp"), ("hh", "cpp")],
        get: "Needs clangd, and a compile_commands.json in the project" },
];

fn language(path: &Path) -> Option<(&'static Language, &'static str)> {
    let end = path.extension()?.to_str()?.to_ascii_lowercase();
    LANGUAGES.iter().find_map(|l| l.ends.iter().find(|(e, _)| *e == end).map(|(_, kind)| (l, *kind)))
}

// ---------- which program ----------

struct Server {
    language: &'static Language,
    program: PathBuf,
    args: Vec<String>,
    /// The folder it looks at.
    home: PathBuf,
    /// Its path in the project, when it lies there.
    own: Option<String>,
}

#[derive(Debug, PartialEq)]
enum Missing { Program, Setup }

fn exe(name: &str) -> String { if cfg!(windows) { format!("{name}.exe") } else { name.into() } }

/// A program of the user's own: on PATH, and never one that the project brings.
fn on_path(name: &str, root: &Path) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).chain(user_bins()).filter(|dir| dir.is_absolute())
        .filter_map(|dir| dir.join(exe(name)).canonicalize().ok())
        .find(|p| p.is_file() && !p.starts_with(root) && !p.components().any(|c| c.as_os_str().eq_ignore_ascii_case("WindowsApps")))
}

/// Where the tools of these languages install programs, which is not always on PATH.
fn user_bins() -> Vec<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    home.into_iter().flat_map(|h| [h.join("go").join("bin"), h.join(".cargo").join("bin")]).collect()
}

/// The folders of `npm install -g`.
fn global_modules() -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("npm").join("node_modules")).into_iter().collect();
    if let Some(node) = std::env::var_os("PATH").and_then(|path| std::env::split_paths(&path).find(|dir| dir.join(exe("node")).is_file())) {
        if cfg!(windows) { dirs.push(node.join("node_modules")); }
        else if let Some(prefix) = node.parent() { dirs.push(prefix.join("lib").join("node_modules")); }
    }
    dirs
}

/// TypeScript 7's own program, given the folder that has the package `typescript`. Older versions have none.
fn typescript(modules: &Path) -> Option<PathBuf> {
    let package = modules.join("typescript");
    if !package.join("package.json").is_file() { return None; }
    let system = match std::env::consts::OS { "windows" => "win32", "macos" => "darwin", other => other };
    // pnpm keeps the platform's package beside the real one.
    let beside = package.canonicalize().ok().and_then(|p| p.parent().map(Path::to_owned));
    [Some(modules.to_owned()), beside].into_iter().flatten().flat_map(|dir| ["x64", "arm64"].map(|arch|
        dir.join("@typescript").join(format!("typescript-{system}-{arch}")).join("lib").join(exe("tsc")))).find(|p| p.is_file())
}

/// The nearest folder above `file`, up to `root`, for which `is` holds.
fn above(file: &Path, root: &Path, is: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    file.ancestors().skip(1).take_while(|dir| dir.starts_with(root)).find(|dir| is(dir)).map(Path::to_owned)
}

fn server(language: &'static Language, file: &Path, root: &Path) -> Result<Server, Missing> {
    let made = |program: PathBuf, args: &[&str], home: PathBuf| {
        let own = program.strip_prefix(root).ok().map(|rel| rel.to_string_lossy().replace('\\', "/"));
        Server { language, program, args: args.iter().map(|a| a.to_string()).collect(), home, own }
    };
    let has = |names: &'static [&'static str]| move |dir: &Path| names.iter().any(|name| dir.join(name).is_file());
    let nearest = |names| above(file, root, has(names));
    match language.id {
        "typescript" => {
            let modules = above(file, root, |dir| dir.join("node_modules").join("typescript").join("package.json").is_file());
            let config = nearest(&["tsconfig.json", "jsconfig.json"]);
            // A single script without any setup has no types to look at.
            let home = modules.clone().or(config).ok_or(Missing::Setup)?;
            let own = modules.and_then(|dir| typescript(&dir.join("node_modules"))).and_then(|p| p.canonicalize().ok()).filter(|p| p.starts_with(root));
            let program = own.or_else(|| global_modules().iter().find_map(|dir| typescript(dir)).and_then(|p| p.canonicalize().ok())).ok_or(Missing::Program)?;
            Ok(made(program, &["--lsp", "--stdio"], home))
        }
        "python" => {
            let home = nearest(&["pyproject.toml", "pyrightconfig.json", "setup.py", "setup.cfg", "requirements.txt"]).unwrap_or_else(|| root.to_owned());
            if let Some(p) = ["basedpyright-langserver", "pyright-langserver"].iter().find_map(|name| on_path(name, root)) { return Ok(made(p, &["--stdio"], home)); }
            if let Some(p) = on_path("ty", root) { return Ok(made(p, &["server"], home)); }
            let script = global_modules().into_iter().map(|dir| dir.join("pyright").join("langserver.index.js")).find(|p| p.is_file()).ok_or(Missing::Program)?;
            Ok(made(on_path("node", root).ok_or(Missing::Program)?, &[&crate::browse::display_path(&script), "--stdio"], home))
        }
        "rust" => {
            // The workspace, not one crate of it.
            let home = file.ancestors().skip(1).take_while(|dir| dir.starts_with(root)).filter(|dir| dir.join("Cargo.toml").is_file()).last().ok_or(Missing::Setup)?;
            Ok(made(on_path("rust-analyzer", root).ok_or(Missing::Program)?, &[], home.to_owned()))
        }
        "go" => {
            let home = nearest(&["go.work"]).or_else(|| nearest(&["go.mod"])).ok_or(Missing::Setup)?;
            Ok(made(on_path("gopls", root).ok_or(Missing::Program)?, &[], home))
        }
        _ => {
            // Without it clangd guesses, and what it says is mostly wrong.
            let home = above(file, root, |dir| ["compile_commands.json", "build/compile_commands.json", "compile_flags.txt"].iter().any(|name| dir.join(name).is_file()))
                .ok_or(Missing::Setup)?;
            Ok(made(on_path("clangd", root).ok_or(Missing::Program)?, &["--log=error"], home))
        }
    }
}

fn hash(program: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(program).map_err(|e| e.to_string())?;
    let (mut sha, mut part) = (Sha256::new(), vec![0; 1 << 20]);
    loop {
        let n = file.read(&mut part).map_err(|e| e.to_string())?;
        if n == 0 { break; }
        sha.update(&part[..n]);
    }
    Ok(sha.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The user allowed this program: one of their own by the switch, one of the project as the file it was then.
fn may_run(server: &Server, allowed: &Allowed) -> bool {
    match &server.own {
        None => true,
        Some(rel) => allowed.programs.get(rel).is_some_and(|sha| hash(&server.program).is_ok_and(|now| now == *sha)),
    }
}

// ---------- the protocol ----------

#[derive(Clone, Debug, PartialEq)]
struct Problem {
    line: u64,
    message: String,
    /// The line it stands on: with the message, that is how one is known again after the lines moved.
    text: String,
}

struct Doc {
    path: PathBuf,
    version: i64,
    sha: [u8; 32],
    text: String,
    known: Vec<Problem>,
    /// The chat that changed it last.
    chat: String,
}

struct Pushed { version: Option<i64>, at: u64, items: Vec<Value> }

struct Client {
    _job: Arc<shell::ProtocolJob>,
    input: Arc<Mutex<io::PipeWriter>>,
    incoming: mpsc::Receiver<Value>,
    language: &'static Language,
    home: PathBuf,
    id: u64,
    /// It answers when asked. The others tell by themselves.
    pull: bool,
    /// It has read the project: before that, no error means nothing.
    ready: bool,
    pushed: HashMap<PathBuf, Pushed>,
    count: u64,
    /// The longest unused first.
    docs: Vec<Doc>,
    tree: Tree,
}

fn read_frame(reader: &mut impl BufRead) -> Option<Value> {
    let mut length = None;
    loop {
        let mut line = Vec::new();
        reader.take(1024).read_until(b'\n', &mut line).ok().filter(|n| *n > 0)?;
        let line = std::str::from_utf8(&line).ok()?.trim();
        if line.is_empty() { break; }
        if let Some((name, value)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("content-length") { length = value.trim().parse::<usize>().ok(); }
        }
    }
    let mut body = vec![0; length.filter(|n| *n <= FRAME)?];
    reader.read_exact(&mut body).ok()?;
    serde_json::from_slice(&body).ok()
}

fn uri(path: &Path) -> Result<String, String> {
    // Not "\\?\C:\…", which is no address for a server.
    let shown = crate::browse::display_path(path);
    url::Url::from_file_path(&shown).map(String::from).map_err(|()| "The file has no address.".into())
}

/// The file a server speaks of, as this module names it.
fn from_uri(uri: &str) -> Option<PathBuf> {
    let path = url::Url::parse(uri).ok()?.to_file_path().ok()?;
    Some(key(&path))
}

/// Windows names one file in several ways.
fn key(path: &Path) -> PathBuf {
    let shown = crate::browse::display_path(path);
    if cfg!(windows) { PathBuf::from(shown.to_lowercase()) } else { PathBuf::from(shown) }
}

const CLOSED: &str = "The language server ended.";
const SLOW: &str = "The language server took too long.";

impl Client {
    fn spawn(server: &Server, slot: &Mutex<Weak<shell::ProtocolJob>>) -> Result<Self, String> {
        // Not in the project folder, which it would keep from being moved or deleted.
        let child = shell::spawn_protocol(&server.program, &server.args, &store::data_dir()?, &BTreeMap::new())
            .map_err(|_| "The language server could not start.")?;
        *slot.lock().unwrap() = Arc::downgrade(&child.job);
        let (send, incoming) = mpsc::channel(64);
        tokio::task::spawn_blocking(move || {
            let mut reader = BufReader::new(child.stdout);
            while let Some(frame) = read_frame(&mut reader) { if send.blocking_send(frame).is_err() { break; } }
        });
        tokio::task::spawn_blocking(move || { let _ = io::copy(&mut { child.stderr }, &mut io::sink()); });
        Ok(Self { _job: child.job, input: Arc::new(Mutex::new(child.input)), incoming, language: server.language, home: server.home.clone(), id: 0,
            pull: false, ready: server.language.id != "rust", pushed: HashMap::new(), count: 0, docs: vec![],
            tree: Tree::read(&server.home, server.language) })
    }

    async fn send(&self, mut value: Value) -> Result<(), String> {
        value["jsonrpc"] = json!("2.0");
        let body = value.to_string();
        let input = self.input.clone();
        tokio::task::spawn_blocking(move || {
            let mut input = input.lock().unwrap();
            write!(input, "Content-Length: {}\r\n\r\n", body.len()).and_then(|()| input.write_all(body.as_bytes())).and_then(|()| input.flush())
        }).await.ok().and_then(Result::ok).ok_or_else(|| CLOSED.into())
    }

    async fn tell(&self, method: &str, params: Value) -> Result<(), String> { self.send(json!({ "method": method, "params": params })).await }

    /// Its next message, once its own question is answered. None: something it told, which is noted.
    async fn next(&mut self, until: Instant) -> Result<Option<Value>, String> {
        let frame = tokio::time::timeout_at(until.into(), self.incoming.recv()).await.map_err(|_| SLOW)?.ok_or(CLOSED)?;
        let Some(method) = frame["method"].as_str() else { return Ok(Some(frame)) };
        if !frame["id"].is_null() {
            let answer = match method {
                "workspace/configuration" => json!({ "result": frame["params"]["items"].as_array().into_iter().flatten()
                    .map(|item| self.setting(item["section"].as_str().unwrap_or_default())).collect::<Vec<_>>() }),
                "workspace/workspaceFolders" => json!({ "result": [{ "uri": uri(&self.home)?, "name": "project" }] }),
                // It never changes a file through the app.
                "workspace/applyEdit" => json!({ "result": { "applied": false } }),
                "client/registerCapability" | "client/unregisterCapability" | "window/workDoneProgress/create" | "window/showMessageRequest"
                    | "workspace/diagnostic/refresh" => json!({ "result": null }),
                _ => json!({ "error": { "code": -32601, "message": "Not supported" } }),
            };
            let mut answer = answer;
            answer["id"] = frame["id"].clone();
            self.send(answer).await?;
        } else if method == "textDocument/publishDiagnostics" {
            if let Some(path) = frame["params"]["uri"].as_str().and_then(from_uri) {
                self.count += 1;
                self.pushed.insert(path, Pushed { version: frame["params"]["version"].as_i64(), at: self.count,
                    items: frame["params"]["diagnostics"].as_array().cloned().unwrap_or_default() });
            }
        } else if method == "experimental/serverStatus" {
            self.ready = frame["params"]["quiescent"] == true;
        }
        Ok(None)
    }

    fn setting(&self, section: &str) -> Value {
        match section {
            "python" => {
                // As an editor does: the project's environment says which packages there are.
                let own = [".venv", "venv"].iter().flat_map(|dir| [format!("{dir}/Scripts/python.exe"), format!("{dir}/bin/python")])
                    .map(|p| self.home.join(p)).find(|p| p.is_file());
                let mut all = json!({ "analysis": { "diagnosticMode": "openFilesOnly", "autoSearchPaths": true, "useLibraryCodeForTypes": true } });
                if let Some(p) = own { all["pythonPath"] = json!(crate::browse::display_path(&p)); }
                all
            }
            "rust-analyzer" => options(self.language),
            _ => Value::Null,
        }
    }

    /// Err: with the server's own code when it refused.
    async fn ask(&mut self, method: &str, params: Value, until: Instant) -> Result<Result<Value, i64>, String> {
        self.id += 1;
        let id = self.id;
        self.send(json!({ "id": id, "method": method, "params": params })).await?;
        loop {
            let Some(mut frame) = self.next(until).await? else { continue };
            if frame["id"] != id { continue; }
            if let Some(code) = frame["error"]["code"].as_i64() { return Ok(Err(code)); }
            return Ok(Ok(frame["result"].take()));
        }
    }

    async fn start(&mut self, until: Instant) -> Result<(), String> {
        let home = uri(&self.home)?;
        let told = self.ask("initialize", json!({
            "processId": std::process::id(), "clientInfo": { "name": "Progravity", "version": env!("CARGO_PKG_VERSION") },
            "rootUri": home, "workspaceFolders": [{ "uri": home, "name": "project" }], "initializationOptions": options(self.language),
            "capabilities": {
                "textDocument": { "synchronization": {}, "publishDiagnostics": { "versionSupport": true }, "diagnostic": {} },
                "workspace": { "configuration": true, "workspaceFolders": true, "didChangeWatchedFiles": { "dynamicRegistration": true } },
                "window": { "workDoneProgress": true }, "experimental": { "serverStatusNotification": true },
            },
        }), until).await?.map_err(|_| "The language server refused to start.")?;
        self.pull = !told["capabilities"]["diagnosticProvider"].is_null();
        self.tell("initialized", json!({})).await
    }

    /// The document is open with this text, and is the last of the list.
    async fn open(&mut self, path: &Path, kind: &'static str, text: &str, chat: &str) -> Result<bool, String> {
        let sha: [u8; 32] = Sha256::digest(text.as_bytes()).into();
        if let Some(i) = self.docs.iter().position(|d| d.path == path) {
            let mut doc = self.docs.remove(i);
            let same = doc.sha == sha;
            doc.chat = chat.into();
            if !same {
                doc.version += 1;
                (doc.sha, doc.text) = (sha, text.into());
                self.count += 1;
            }
            let change = json!({ "textDocument": { "uri": uri(path)?, "version": doc.version }, "contentChanges": [{ "text": text }] });
            self.docs.push(doc);
            if !same { self.tell("textDocument/didChange", change).await?; }
            return Ok(!same);
        }
        if self.docs.len() >= OPEN {
            let old = self.docs.remove(0);
            self.pushed.remove(&key(&old.path));
            self.tell("textDocument/didClose", json!({ "textDocument": { "uri": uri(&old.path)? } })).await?;
        }
        self.count += 1;
        self.docs.push(Doc { path: path.into(), version: 1, sha, text: text.into(), known: vec![], chat: chat.into() });
        self.tell("textDocument/didOpen", json!({ "textDocument": { "uri": uri(path)?, "languageId": kind, "version": 1, "text": text } })).await?;
        Ok(true)
    }

    /// The errors of an open document as it is now.
    async fn problems(&mut self, i: usize, until: Instant) -> Result<Vec<Problem>, String> {
        while !self.ready { self.next(until).await?; }
        let (path, version) = (self.docs[i].path.clone(), self.docs[i].version);
        let items = if self.pull {
            loop {
                match self.ask("textDocument/diagnostic", json!({ "textDocument": { "uri": uri(&path)? } }), until).await? {
                    Ok(mut answer) => break answer["items"].as_array_mut().map(std::mem::take).unwrap_or_default(),
                    // The project changed while it looked: ask again.
                    Err(-32803..=-32800) => tokio::time::sleep(Duration::from_millis(200)).await,
                    Err(_) => return Err("The language server could not look at the file.".into()),
                }
            }
        } else {
            let (path, since) = (key(&path), self.count);
            loop {
                let fresh = self.pushed.get(&path).is_some_and(|p| p.version.map_or(p.at > since, |v| v >= version));
                // Some tell syntax errors first and the types a moment later.
                let wait = if fresh { until.min(Instant::now() + Duration::from_millis(500)) } else { until };
                match self.next(wait).await { Err(e) if e == SLOW && fresh => break, Err(e) => return Err(e), Ok(_) => {} }
            }
            self.pushed.get(&path).map(|p| p.items.clone()).unwrap_or_default()
        };
        let lines: Vec<&str> = self.docs[i].text.lines().collect();
        let scrub = shell::private_output(&self.home);
        Ok(items.iter().filter(|d| d["severity"].as_u64().is_none_or(|s| s == 1)).map(|d| {
            let line = d["range"]["start"]["line"].as_u64().unwrap_or(0);
            let words = d["message"].as_str().or_else(|| d["message"]["value"].as_str()).unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
            let mut message: String = scrub(&words).chars().take(300).collect();
            if let Some(code) = d["code"].as_i64().map(|c| c.to_string()).or_else(|| d["code"].as_str().map(str::to_owned)) { message = format!("{message} ({code})"); }
            Problem { line: line + 1, message, text: lines.get(line as usize).map(|l| l.trim().to_owned()).unwrap_or_default() }
        }).collect())
    }

    /// What was changed besides Gemini's edits, by a command or the user. False: too much, so the server starts anew.
    async fn catch_up(&mut self) -> Result<bool, String> {
        let (home, language) = (self.home.clone(), self.language);
        let now = tokio::task::spawn_blocking(move || Tree::read(&home, language)).await.map_err(|e| e.to_string())?;
        let Some(events) = self.tree.changed(&now) else { return Ok(false) };
        self.tree = now;
        if !events.is_empty() {
            for (path, _) in &events {
                if let Some(i) = self.docs.iter().position(|d| d.path == *path) {
                    self.docs.remove(i);
                    self.pushed.remove(&key(path));
                    self.tell("textDocument/didClose", json!({ "textDocument": { "uri": uri(path)? } })).await?;
                }
            }
            let changes: Vec<_> = events.iter().filter_map(|(path, how)| Some(json!({ "uri": uri(path).ok()?, "type": how }))).collect();
            self.tell("workspace/didChangeWatchedFiles", json!({ "changes": changes })).await?;
        }
        Ok(true)
    }

    /// The edit took the file from `before` to `after`: the errors that came with it, in every file this chat has
    /// changed. Some(…, true): the file had errors that Gemini heard of, and has none now.
    async fn look(&mut self, edit: &Edit, until: Instant) -> Result<Found, String> {
        if let Some(before) = &edit.before {
            if self.open(&edit.path, edit.kind, before, &edit.chat).await? {
                let known = self.problems(self.docs.len() - 1, until).await?;
                self.docs.last_mut().expect("open").known = known;
            }
        }
        self.open(&edit.path, edit.kind, &edit.after, &edit.chat).await?;
        let last = self.docs.len() - 1;
        let now = self.problems(last, until).await?;
        let doc = &mut self.docs[last];
        let new = fresh(&doc.known, &now);
        let mut found = Found { left: now.len() - new.len(), fixed: !doc.known.is_empty() && now.is_empty(), files: vec![(edit.path.clone(), new)] };
        doc.known = now;
        // A changed name breaks the files that use it. Cheap where the server answers when asked.
        for i in (0..last).rev().filter(|_| self.pull).collect::<Vec<_>>() {
            if self.docs[i].chat != edit.chat { continue; }
            let Ok(now) = self.problems(i, until).await else { break };
            let new = fresh(&self.docs[i].known, &now);
            self.docs[i].known = now;
            if !new.is_empty() { found.files.push((self.docs[i].path.clone(), new)); }
        }
        Ok(found)
    }
}

fn options(language: &Language) -> Value {
    // The compiler run after each save takes minutes and holds up the project's own builds.
    if language.id == "rust" { json!({ "checkOnSave": false }) } else { json!({}) }
}

/// Those that were not there before, by message and line. One that only moved is no news.
fn fresh(known: &[Problem], now: &[Problem]) -> Vec<Problem> {
    let mut left: Vec<_> = known.iter().collect();
    now.iter().filter(|p| match left.iter().position(|k| k.message == p.message && k.text == p.text) {
        Some(i) => { left.swap_remove(i); false }
        None => true,
    }).cloned().collect()
}

// ---------- what changed on the disk ----------

#[derive(Default)]
struct Tree {
    files: HashMap<PathBuf, (Option<SystemTime>, u64)>,
    /// What says that packages were installed.
    packages: Vec<Option<SystemTime>>,
    /// Too many files to follow.
    cut: bool,
}

impl Tree {
    fn read(home: &Path, language: &Language) -> Self {
        const SKIP: [&str; 9] = [".git", "node_modules", "target", "dist", "build", "out", ".venv", "venv", "__pycache__"];
        const PACKAGES: [&str; 6] = ["node_modules/.package-lock.json", "node_modules/.modules.yaml", "node_modules/.yarn-state.yml",
            "node_modules/.bun-tag", ".venv/Lib/site-packages", "venv/Lib/site-packages"];
        let time = |p: &Path| std::fs::metadata(p).and_then(|m| m.modified()).ok();
        let mut tree = Tree { packages: PACKAGES.iter().map(|p| time(&home.join(p))).collect(), ..Default::default() };
        let mut dirs = vec![home.to_owned()];
        while let Some(dir) = dirs.pop() {
            for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
                let (Ok(kind), name) = (entry.file_type(), entry.file_name()) else { continue };
                if kind.is_dir() {
                    if !SKIP.iter().any(|s| name.eq_ignore_ascii_case(s)) { dirs.push(entry.path()); }
                    continue;
                }
                let path = entry.path();
                let Some(end) = path.extension().and_then(|e| e.to_str()) else { continue };
                if !kind.is_file() || !language.ends.iter().any(|(e, _)| end.eq_ignore_ascii_case(e)) && !language.configs.iter().any(|e| end.eq_ignore_ascii_case(e)) { continue; }
                if tree.files.len() >= FILES { return Tree { cut: true, ..tree }; }
                if let Ok(m) = entry.metadata() { tree.files.insert(path, (m.modified().ok(), m.len())); }
            }
        }
        tree
    }

    /// What `now` has changed: made (1), changed (2) or gone (3).
    fn changed(&self, now: &Tree) -> Option<Vec<(PathBuf, u8)>> {
        if self.packages != now.packages { return None; }
        if self.cut || now.cut { return Some(vec![]); }
        let mut events: Vec<_> = now.files.iter().filter_map(|(path, stamp)| match self.files.get(path) {
            None => Some((path.clone(), 1)),
            Some(old) => (old != stamp).then(|| (path.clone(), 2)),
        }).collect();
        events.extend(self.files.keys().filter(|p| !now.files.contains_key(*p)).map(|p| (p.clone(), 3)));
        (events.len() <= EVENTS).then_some(events)
    }
}

// ---------- the running servers ----------

#[derive(Default)]
struct Slot { client: AsyncMutex<Option<Client>>, job: Mutex<Weak<shell::ProtocolJob>>, used: Mutex<Option<Instant>>, program: Mutex<PathBuf> }

type Slots = HashMap<(PathBuf, &'static str), Arc<Slot>>;
static LIVE: LazyLock<Mutex<Slots>> = LazyLock::new(Default::default);

fn stop(slot: &Slot) { if let Some(job) = slot.job.lock().unwrap().upgrade() { job.stop(); } }

fn slot(server: &Server) -> Arc<Slot> {
    let mut live = LIVE.lock().unwrap();
    let at = (server.home.clone(), server.language.id);
    if !live.contains_key(&at) {
        while live.len() >= LIVE_AT_ONCE {
            let Some(old) = live.iter().filter(|(_, s)| Arc::strong_count(s) == 1).min_by_key(|(_, s)| *s.used.lock().unwrap()).map(|(k, _)| k.clone()) else { break };
            if let Some(old) = live.remove(&old) { stop(&old); }
        }
        // One loop while any runs.
        if live.is_empty() { tauri::async_runtime::spawn(reap()); }
    }
    let slot = live.entry(at).or_default().clone();
    *slot.used.lock().unwrap() = Some(Instant::now());
    slot
}

async fn reap() {
    loop {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let mut live = LIVE.lock().unwrap();
        live.retain(|_, s| Arc::strong_count(s) > 1 || s.used.lock().unwrap().is_some_and(|at| at.elapsed() < IDLE) || { stop(s); false });
        if live.is_empty() { return; }
    }
}

/// Ends the servers that look at this folder or lie in it: it is about to go, or packages are about to change.
pub(crate) fn let_go(root: &Path) {
    LIVE.lock().unwrap().retain(|(home, _), s| {
        let theirs = home.starts_with(root) || s.program.lock().unwrap().starts_with(root);
        if theirs { stop(s); }
        !theirs
    });
}

/// A command that installs packages replaces files that a server in the project keeps open on Windows.
pub(crate) fn before_command(root: &Path, command: &str) {
    if LIVE.lock().unwrap().is_empty() { return; }
    let installs = command.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| ["npm", "pnpm", "yarn", "bun"].iter().any(|p| w.eq_ignore_ascii_case(p)));
    if installs { let_go(root); }
}

pub(crate) fn shutdown_all() { LIVE.lock().unwrap().drain().for_each(|(_, s)| stop(&s)); }

// ---------- after an edit ----------

struct Edit { path: PathBuf, kind: &'static str, before: Option<String>, after: String, chat: String }

struct Found {
    /// Errors that were there before the edit.
    left: usize,
    fixed: bool,
    files: Vec<(PathBuf, Vec<Problem>)>,
}

/// What the chats' file tools changed and nobody has looked at yet.
static CHANGED: Mutex<Vec<Edit>> = Mutex::new(Vec::new());

/// A file tool wrote this file. `before`: None for a new one.
pub(crate) fn wrote(chat: &str, file: &Path, before: Option<&str>, after: &str) {
    let Some((_, kind)) = language(file) else { return };
    // A server for every copy would take too much memory. What comes back is checked in the project.
    if store::own_copy(chat).is_some() { return; }
    if !store::chat_project(chat).and_then(|id| store::project(&id)).is_some_and(|p| p.type_errors.is_some()) { return; }
    let mut changed = CHANGED.lock().unwrap();
    changed.retain(|e| e.chat != chat || e.path != file);
    if changed.len() >= 32 { changed.remove(0); }
    changed.push(Edit { path: file.into(), kind, before: before.map(str::to_owned), after: after.into(), chat: chat.into() });
}

/// The copy is being retired. Check its returned files in the receiving workspace.
pub(crate) fn returned(owner: &str, root: &Path, files: &[String], allowed: Allowed) {
    for name in files {
        let path = root.join(name);
        let Some((language, kind)) = language(&path) else { continue };
        let Ok((after, _)) = crate::tools::search::read_plain(&path) else { continue };
        let edit = Edit { path, kind, chat: owner.to_owned(), after, before: None };
        let (root, allowed) = (root.to_owned(), allowed.clone());
        tokio::spawn(async move {
            let now = Instant::now();
            look(language, edit, allowed, root, now, now).await;
        });
    }
}

/// Adds the errors that the edit brought to its result, as `type_errors`.
pub(crate) async fn after(scope: &Scope, deadline: Instant, result: &mut Value) {
    let mine: Vec<_> = CHANGED.lock().unwrap().extract_if(.., |e| e.chat == scope.chat).collect();
    let mut told = vec![];
    let started = Instant::now();
    for edit in mine {
        let Some((language, _)) = language(&edit.path) else { continue };
        let Some(allowed) = store::project(&scope.project).and_then(|p| p.type_errors) else { return };
        if let Some(text) = look(language, edit, allowed, scope.root.clone(), started, deadline).await { told.push(text); }
    }
    if !told.is_empty() && result.is_object() { result["type_errors"] = json!(told.join("\n")); }
}

async fn look(language: &'static Language, edit: Edit, allowed: Allowed, root: PathBuf, started: Instant, deadline: Instant) -> Option<String> {
    let (file, project) = (edit.path.clone(), root.clone());
    let server = tokio::task::spawn_blocking(move || server(language, &file, &project).ok()).await.ok().flatten()?;
    let slot = slot(&server);
    let warm = slot.client.try_lock().map_or(true, |c| c.is_some());
    let (tell, told) = oneshot::channel();
    let id = format!("type-errors {}", edit.path.display());
    // What an earlier edit of this file left to say is old now.
    shell::untell(&edit.chat, &id);
    tokio::spawn(async move {
        let answer = run(&slot, server, &edit, &allowed).await;
        *slot.used.lock().unwrap() = Some(Instant::now());
        let text = match answer {
            Ok(found) => say(&found, language.name, &root),
            Err(e) => { crate::log::add(format!("type errors: {} did not look ({e})", language.name)); None }
        };
        let Err(Some(text)) = tell.send(text) else { return };
        // The edit's result went out before. The file may have changed again since.
        if std::fs::read_to_string(&edit.path).is_ok_and(|now| now == edit.after) {
            shell::tell(&edit.chat, &root, &id, format!("Type errors after your edit, found a moment later. {text}"), None, Default::default());
        }
    });
    let until = deadline.min(started + if warm { WARM } else { COLD });
    tokio::time::timeout_at(until.into(), told).await.ok()?.ok()?
}

async fn run(slot: &Slot, server: Server, edit: &Edit, allowed: &Allowed) -> Result<Found, String> {
    let mut place = slot.client.lock().await;
    let until = Instant::now() + LATE;
    let mut kept = place.take();
    let fit = match &mut kept { Some(c) => !c.incoming.is_closed() && c.catch_up().await.unwrap_or(false), None => false };
    if !fit && kept.take().is_some() { stop(slot); }
    let mut client = match kept {
        Some(c) => c,
        None => {
            *slot.program.lock().unwrap() = server.program.clone();
            let (server, allowed) = (server, allowed.clone());
            let checked = tokio::task::spawn_blocking(move || may_run(&server, &allowed).then_some(server)).await.map_err(|e| e.to_string())?;
            let server = checked.ok_or("it changed since the user allowed it")?;
            let mut c = Client::spawn(&server, &slot.job)?;
            c.start(until).await?;
            c
        }
    };
    let found = client.look(edit, until).await;
    // One that is stuck or gone starts anew with the next edit.
    if found.is_ok() || (!client.ready && !client.incoming.is_closed() && Instant::now() >= until) { *place = Some(client); } else { stop(slot); }
    found
}

fn say(found: &Found, name: &str, root: &Path) -> Option<String> {
    let new: usize = found.files.iter().map(|(_, p)| p.len()).sum();
    let left = match found.left { 0 => String::new(), 1 => "\n1 older error is still in this file.".into(), n => format!("\n{n} older errors are still in this file.") };
    if new == 0 { return found.fixed.then(|| format!("{name}: no errors left in this file.")); }
    let shown = found.files.iter().flat_map(|(path, all)| {
        let path = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
        all.iter().map(move |p| format!("{path}:{} {}", p.line, p.message))
    });
    let lines: Vec<_> = shown.take(SHOWN).collect();
    let more = if new > lines.len() { format!("\nand {} more", new - lines.len()) } else { String::new() };
    Some(format!("{name} finds {new} new error{} after this edit. Fix {}, unless one of your next edits does.\n{}{more}{left}",
        if new == 1 { "" } else { "s" }, if new == 1 { "it" } else { "them" }, lines.join("\n")))
}

// ---------- settings ----------

/// One language of the project, for the settings.
#[derive(Serialize)]
pub struct LanguageShown { name: &'static str, state: &'static str, program: Option<String>, get: &'static str }

/// Files that show which languages the project has, not deeper than three folders.
fn samples(root: &Path) -> BTreeMap<&'static str, PathBuf> {
    let mut found = BTreeMap::new();
    let (mut dirs, mut seen) = (std::collections::VecDeque::from([(root.to_owned(), 0)]), 0);
    while let Some((dir, depth)) = dirs.pop_front() {
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            seen += 1;
            if seen > FILES { return found; }
            let (Ok(kind), path) = (entry.file_type(), entry.path()) else { continue };
            if kind.is_dir() {
                let name = entry.file_name().to_string_lossy().to_lowercase();
                if depth < 3 && !name.starts_with('.') && !["node_modules", "target", "dist", "build", "venv", "vendor"].contains(&name.as_str()) { dirs.push_back((path, depth + 1)); }
            } else if let Some((language, _)) = language(&path) {
                // One that a server can look at beats one that none can.
                if !found.contains_key(language.id) || server(language, &path, root).is_ok_and(|s| s.own.is_some()) && server(language, &found[language.id], root).is_err() {
                    found.insert(language.id, path);
                }
            }
        }
    }
    found
}

fn shown(root: &Path, allowed: Option<&Allowed>) -> Vec<LanguageShown> {
    let samples = samples(root);
    LANGUAGES.iter().filter_map(|l| {
        let (state, program) = match server(l, samples.get(l.id)?, root) {
            Ok(s) => (if allowed.is_none_or(|a| may_run(&s, a)) { "found" } else { "changed" }, Some(s.own.clone().unwrap_or_else(|| crate::browse::display_path(&s.program)))),
            Err(Missing::Program) => ("missing", None),
            // A script or a header alone says nothing about the project.
            Err(Missing::Setup) => return None,
        };
        Some(LanguageShown { name: l.name, state, program, get: l.get })
    }).collect()
}

#[tauri::command(async)]
pub fn type_errors_state(webview: tauri::Webview, project: String) -> Result<Vec<LanguageShown>, String> {
    attach::main_only(&webview)?;
    let root = files::project_root(&project)?;
    Ok(shown(&root, store::project(&project).and_then(|p| p.type_errors).as_ref()))
}

/// The user turns it on or off, or allows a server of the project as it is now.
#[tauri::command(async)]
pub fn project_type_errors(webview: tauri::Webview, project: String, on: bool) -> Result<store::Project, String> {
    attach::main_only(&webview)?;
    let root = files::project_root(&project)?;
    let allowed = on.then(|| allow(&root)).transpose()?;
    let_go(&root);
    store::set_type_errors(&project, allowed)
}

fn allow(root: &Path) -> Result<Allowed, String> {
    let mut programs = BTreeMap::new();
    for (id, file) in samples(root) {
        let language = LANGUAGES.iter().find(|l| l.id == id).expect("a known language");
        if let Ok(Server { own: Some(rel), program, .. }) = server(language, &file, root) { programs.insert(rel, hash(&program)?); }
    }
    Ok(Allowed { programs })
}

#[cfg(test)]
mod tests;

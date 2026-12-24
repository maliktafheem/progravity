#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
#[path = "../bridge_proto.rs"]
mod bridge_proto;
#[cfg(windows)]
#[path = "../bridge_windows.rs"]
#[allow(dead_code)] // The desktop binary shares the server half of this module.
mod bridge_windows;
#[cfg(windows)]
#[path = "progravity-cli/adapters.rs"]
mod adapters;
#[cfg(windows)]
#[path = "progravity-cli/tui.rs"]
mod tui;
#[cfg(windows)]
#[path = "progravity-cli/tui_state.rs"]
mod tui_state;

#[cfg(windows)]
use bridge_proto::{Error, Frame, Request};
#[cfg(windows)]
use serde_json::{Value, json};
#[cfg(windows)]
use std::{io::{self, Read, Write}, path::PathBuf, time::Duration};
#[cfg(windows)]
use tokio::{io::BufReader, net::windows::named_pipe::NamedPipeClient, time::timeout};

#[cfg(not(windows))]
fn main() {
    eprintln!("The Progravity local bridge requires Windows.");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    let runtime = match tokio::runtime::Builder::new_multi_thread().enable_all().worker_threads(2).build() {
        Ok(runtime) => runtime,
        Err(_) => { eprintln!("Could not start the local bridge client."); std::process::exit(1); }
    };
    if let Err(error) = runtime.block_on(run()) {
        eprintln!("{}", terminal_safe(&error.message));
        std::process::exit(1);
    }
}

#[cfg(windows)]
const UNAVAILABLE: &str = "Open Progravity and turn on Let other programs connect in Settings, Connection.";
#[cfg(windows)]
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(20 * 60);

#[cfg(windows)]
fn invalid(message: &str) -> Error { Error::new("invalid_request", message) }

#[cfg(windows)]
struct Bridge {
    pipe: BufReader<NamedPipeClient>,
    sequence: u64,
}

#[cfg(windows)]
impl Bridge {
    async fn connect() -> Result<Self, Error> {
        let data = std::env::var_os("USERPROFILE").map(PathBuf::from).filter(|path| path.is_absolute())
            .ok_or_else(|| Error::new("disabled", UNAVAILABLE))?.join(".progravity");
        let sid = bridge_windows::current_sid().map_err(|message| Error::new("unauthorized", message))?;
        let pipe = bridge_windows::connect_pipe(&bridge_windows::pipe_name(&sid), &sid)
            .map_err(|message| Error::new("disabled", message))?;
        let token = bridge_windows::read_token(&data).map_err(|_| Error::new("disabled", UNAVAILABLE))?;
        let mut bridge = Self { pipe: BufReader::new(pipe), sequence: 0 };
        bridge.call("auth", json!({"token": token})).await?;
        Ok(bridge)
    }

    async fn send(&mut self, method: &str, params: Value) -> Result<String, Error> {
        self.sequence += 1;
        let id = self.sequence.to_string();
        let request = Request { id: id.clone(), method: method.into(), params };
        timeout(Duration::from_secs(10), bridge_proto::write(self.pipe.get_mut(), &request)).await
            .map_err(|_| Error::new("busy", "Timed out writing to the local bridge."))?
            .map_err(|_| Error::new("internal", "Could not write to the local bridge."))?;
        Ok(id)
    }

    async fn read(&mut self) -> Result<Frame, Error> {
        let line = bridge_proto::read(&mut self.pipe).await.ok().flatten()
            .ok_or_else(|| Error::new("disabled", "The local bridge connection closed."))?;
        bridge_proto::parse(&line).map_err(|_| Error::new("internal", "The local bridge sent an invalid frame."))
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Error> {
        let expected = self.send(method, params).await?;
        match timeout(Duration::from_secs(10), self.read()).await
            .map_err(|_| Error::new("busy", "Timed out waiting for the local bridge."))?? {
            Frame::Result { id, result } if id == expected => Ok(result),
            Frame::Error { id, error } if id == expected => Err(error),
            _ => Err(Error::new("internal", "The local bridge sent an unexpected response.")),
        }
    }
}

#[cfg(windows)]
async fn bridge_call(method: &str, params: Value) -> Result<Value, Error> {
    Bridge::connect().await?.call(method, params).await
}

#[cfg(windows)]
async fn resolve_project(bridge: &mut Bridge, requested: &str) -> Result<String, Error> {
    match bridge.call("project_resolve", json!({"project": requested})).await {
        Ok(project) => return project["id"].as_str().map(str::to_owned).ok_or_else(|| invalid("The project response is invalid.")),
        Err(error) if error.code == "unknown_project" => {}
        Err(error) => return Err(error),
    }
    let projects = bridge.call("projects_list", Value::Null).await?;
    let mut matches = projects.as_array().into_iter().flatten().filter(|p| {
        p["name"].as_str().is_some_and(|name| name.eq_ignore_ascii_case(requested))
    });
    let first = matches.next().and_then(|p| p["id"].as_str());
    match (first, matches.next()) {
        (Some(id), None) => Ok(id.into()),
        _ => Err(Error::new("unknown_project", "Use a registered project id or a unique project name.")),
    }
}

#[cfg(windows)]
#[derive(Default)]
struct Target {
    chat: Option<String>,
    queued: Option<String>,
    turn: Option<u64>,
}

#[cfg(windows)]
impl Target {
    fn consider(&mut self, event: &str, data: &Value) {
        if event == "queued" || event == "started" { self.chat = data["chat"].as_str().map(str::to_owned); }
        if event == "queued" { self.queued = data["queued"].as_str().map(str::to_owned); }
        if event == "started" {
            self.turn = data["turn"].as_u64();
            self.queued = None;
        }
    }

    async fn stop(&self) {
        if let Some(chat) = &self.chat {
            if self.turn.is_none() && self.queued.is_none() { return; }
            let _ = bridge_call("chat_stop", json!({"chat":chat, "turn":self.turn, "queued":self.queued})).await;
        }
    }
}

#[cfg(windows)]
async fn turn(
    mut bridge: Bridge, params: Value, deadline: Duration, mut on_event: impl FnMut(&str, &Value) -> Result<(), Error>,
    cancel: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<Value, Error> {
    let id = bridge.send("chat_send", params).await?;
    let mut target = Target::default();
    let acknowledgement = timeout(deadline.min(Duration::from_secs(10)), bridge.read()).await
        .map_err(|_| Error::new("timeout", "Timed out waiting for queue admission."))??;
    match acknowledgement {
        Frame::Event { id: received, event, data } if id == received && event == "queued" => {
            target.consider(&event, &data);
            on_event(&event, &data)?;
        }
        Frame::Error { id: received, error } if id == received => return Err(error),
        _ => return Err(Error::new("internal", "The local bridge did not acknowledge queue admission.")),
    }
    let wait = async {
        loop {
            match bridge.read().await? {
                Frame::Event { id: received, event, data } if id == received => {
                    target.consider(&event, &data);
                    on_event(&event, &data)?;
                }
                Frame::Result { id: received, result } if id == received => return Ok(result),
                Frame::Error { id: received, error } if id == received => return Err(error),
                _ => return Err(Error::new("internal", "Unexpected local bridge response.")),
            }
        }
    };
    let cancelled = async {
        if let Some(cancel) = cancel {
            if cancel.await.is_ok() { return; }
        }
        std::future::pending::<()>().await;
    };
    let result = tokio::select! {
        outcome = timeout(deadline, wait) => outcome.unwrap_or_else(|_| Err(Error::new("timeout", "The local bridge turn timed out."))),
        _ = cancelled => Err(Error::new("cancelled", "The turn was cancelled.")),
    };
    if result.as_ref().is_err_and(|e| matches!(e.code.as_str(), "timeout" | "cancelled")) { target.stop().await; }
    result
}

#[cfg(windows)]
fn output(value: &Value) -> Result<(), Error> {
    let line = bridge_proto::encode(value).map_err(|_| Error::new("internal", "Could not encode the response."))?;
    let line = String::from_utf8(line).expect("JSON encoding is UTF-8");
    let line = escape_json_controls(&line);
    if line.len() > bridge_proto::MAX_FRAME + 1 {
        return Err(Error::new("internal", "The encoded response exceeds 1 MiB."));
    }
    let mut stdout = io::stdout().lock();
    stdout.write_all(line.as_bytes()).and_then(|_| stdout.flush()).map_err(|_| Error::new("internal", "Could not write stdout."))
}

#[cfg(windows)]
fn escape_json_controls(line: &str) -> std::borrow::Cow<'_, str> {
    use std::fmt::Write as _;
    if !line.contains(|c| matches!(c, '\u{7f}'..='\u{9f}')) {
        return line.into();
    }
    let mut escaped = String::with_capacity(line.len());
    for c in line.chars() {
        if matches!(c, '\u{7f}'..='\u{9f}') {
            write!(escaped, "\\u{:04x}", c as u32).expect("writing to a String cannot fail");
        } else {
            escaped.push(c);
        }
    }
    escaped.into()
}

#[cfg(windows)]
#[derive(Default)]
struct Options {
    project: Option<String>,
    chat: Option<String>,
    mode: Option<String>,
    model: Option<String>,
    level: Option<String>,
    timeout: Option<u64>,
    json: bool,
    prompt: Option<String>,
}

#[cfg(windows)]
fn options(args: impl IntoIterator<Item = String>) -> Result<Options, Error> {
    let mut args = args.into_iter();
    let mut options = Options::default();
    while let Some(flag) = args.next() {
        match flag.as_str() {
            "--json" => options.json = true,
            "--project" => options.project = Some(argument(&mut args)?),
            "--chat" => options.chat = Some(argument(&mut args)?),
            "--model" => options.model = Some(argument(&mut args)?),
            "--level" => options.level = Some(argument(&mut args)?),
            "--mode" => {
                let mode = argument(&mut args)?;
                if !matches!(mode.as_str(), "plan" | "ask" | "accept_edits" | "auto") {
                    return Err(invalid("Choose --mode plan, ask, accept_edits, or auto."));
                }
                options.mode = Some(mode);
            }
            "--timeout" => {
                options.timeout = Some(argument(&mut args)?.parse::<u64>().ok().filter(|value| (1..=1200).contains(value))
                    .ok_or_else(|| invalid("Choose a timeout of 1 to 1200 seconds."))?);
            }
            "--" => {
                if options.prompt.is_some() { return Err(invalid("Provide one prompt.")); }
                options.prompt = Some(args.collect::<Vec<_>>().join(" "));
                break;
            }
            value if value == "-" || !value.starts_with('-') => {
                if options.prompt.replace(value.into()).is_some() { return Err(invalid("Quote the prompt or put it after --.")); }
            }
            _ => return Err(invalid("Unknown option. Run progravity-cli --help.")),
        }
    }
    Ok(options)
}

#[cfg(windows)]
fn argument(args: &mut impl Iterator<Item = String>) -> Result<String, Error> {
    args.next().filter(|arg| !arg.starts_with("--")).ok_or_else(|| invalid("An option is missing its value."))
}

#[cfg(windows)]
fn prompt(value: Option<String>) -> Result<String, Error> {
    if let Some(value) = value.filter(|value| value != "-") { return Ok(value); }
    let mut text = String::new();
    io::stdin().take(32 * 1024 + 1).read_to_string(&mut text).map_err(|_| invalid("Could not read the prompt from stdin."))?;
    if text.len() > 32 * 1024 { return Err(invalid("Pass a prompt of at most 32 KiB.")); }
    Ok(text)
}

#[cfg(windows)]
async fn run() -> Result<(), Error> {
    let mut args = std::env::args().skip(1);
    let command = args.next().unwrap_or_else(|| "--help".into());
    match command.as_str() {
        "--help" | "-h" => {
            println!("progravity-cli status [--json]\nprogravity-cli projects [--json]\nprogravity-cli chats [--project <id>] [--json]\nprogravity-cli exec --project <id-or-name> [--chat <id>] [--mode plan|ask|accept_edits|auto] [--model <name>] [--level <name>] [--json] [--timeout <sec>] [prompt | -]\nprogravity-cli mcp\nprogravity-cli acp\nprogravity-cli tui [--project <id>] [--chat <id>]");
            return Ok(());
        }
        "mcp" | "acp" if args.len() == 0 => return adapters::run(&command).await,
        _ => {}
    }
    let options = options(args)?;
    if command == "tui" {
        if options.json || options.mode.is_some() || options.model.is_some() || options.level.is_some()
            || options.timeout.is_some() || options.prompt.is_some()
        {
            return Err(invalid("Use progravity-cli tui [--project <id>] [--chat <id>]."));
        }
        return tui::run(options.project, options.chat).await;
    }
    let mut bridge = Bridge::connect().await?;
    if command == "exec" {
        let project = resolve_project(&mut bridge, options.project.as_deref().ok_or_else(|| invalid("Provide --project."))?).await?;
        let prompt = prompt(options.prompt)?;
        let deadline = options.timeout.map_or(DEFAULT_TIMEOUT, Duration::from_secs);
        let mut printed = String::new();
        let result = turn(bridge, json!({"project":project,"chat":options.chat,"prompt":prompt,"mode":options.mode,
            "model":options.model,"level":options.level}), deadline, |event, data| {
            if options.json { return output(&json!({"event":event,"data":data})); }
            match event {
                "text" => {
                    let text = data["text"].as_str().unwrap_or_default();
                    if let Some(delta) = text.strip_prefix(&printed) {
                        print!("{}", terminal_safe(delta));
                        let _ = io::stdout().flush();
                    }
                    printed = text.into();
                }
                "tool" => eprintln!("[tool] {}", terminal_safe(data["name"].as_str().unwrap_or_default())),
                "approval" if data["ask"].is_object() => eprintln!("[approval] Review the pending request in Progravity."),
                "question" | "plan" => eprintln!("[{event}] Review the pending request in Progravity."),
                _ => {}
            }
            Ok(())
        }, None).await;
        if !options.json && !printed.is_empty() { println!(); }
        return result.map(|_| ());
    }
    let (method, params) = match command.as_str() {
        "status" => ("status", Value::Null),
        "projects" => ("projects_list", Value::Null),
        "chats" => ("chats_list", json!({"project":options.project})),
        _ => return Err(invalid("Unknown command. Run progravity-cli --help.")),
    };
    let result = bridge.call(method, params).await?;
    if options.json { return output(&result); }
    if command == "status" {
        println!("Gemini: {}\nAccount: {}", terminal_safe(result["connection"].as_str().unwrap_or("unknown")),
            terminal_safe(result["account"].as_str().unwrap_or_default()));
    } else {
        let name = if command == "projects" { "name" } else { "title" };
        for item in result.as_array().into_iter().flatten() {
            println!("{}  {}", terminal_safe(item["id"].as_str().unwrap_or_default()), terminal_safe(item[name].as_str().unwrap_or_default()));
        }
    }
    Ok(())
}

#[cfg(windows)]
fn terminal_safe(text: &str) -> String {
    text.chars().filter(|c| !c.is_control() || matches!(c, '\n' | '\t')).collect()
}

#[cfg(all(test, windows))]
#[test]
fn terminal_output_keeps_text_and_removes_control_characters() {
    assert_eq!(terminal_safe("reply\u{1b}[0m\u{9b}31m\r\u{8}\n\t"), "reply[0m31m\n\t");
    let model_text = json!("reply\u{1b}[0m\u{9b}31m");
    let frame = serde_json::to_string(&model_text).unwrap();
    let escaped = escape_json_controls(&frame);
    assert!(escaped.contains("\\u009b") && !escaped.chars().any(char::is_control));
    assert_eq!(serde_json::from_str::<Value>(&escaped).unwrap(), model_text);
}

use super::{Bridge, DEFAULT_TIMEOUT, Error, Value, bridge_call, invalid, json, resolve_project, turn, tui_state::{Action, Decoder, Key, State}};
use std::{io::{self, Write}, time::{Duration, Instant}};
use tokio::sync::{mpsc, oneshot};
use windows::Win32::{
    Foundation::HANDLE,
    System::Console::{CONSOLE_MODE, CONSOLE_SCREEN_BUFFER_INFO, ENABLE_ECHO_INPUT, ENABLE_EXTENDED_FLAGS, ENABLE_LINE_INPUT,
        ENABLE_PROCESSED_INPUT, ENABLE_PROCESSED_OUTPUT, ENABLE_QUICK_EDIT_MODE, ENABLE_VIRTUAL_TERMINAL_INPUT,
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, ENABLE_WINDOW_INPUT, GetConsoleMode, GetConsoleScreenBufferInfo,
        GetNumberOfConsoleInputEvents, GetStdHandle, INPUT_RECORD, KEY_EVENT, LEFT_CTRL_PRESSED, RIGHT_CTRL_PRESSED,
        ReadConsoleInputW, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, SetConsoleMode, WINDOW_BUFFER_SIZE_EVENT},
    UI::Input::KeyboardAndMouse::{VIRTUAL_KEY, VK_BACK, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_HOME, VK_LEFT,
        VK_NEXT, VK_PRIOR, VK_RETURN, VK_RIGHT, VK_UP},
};

fn console_error() -> Error { Error::new("internal", "The TUI requires an interactive Windows terminal.") }

fn paint(text: &str) -> Result<(), Error> {
    let mut stdout = io::stdout().lock();
    stdout.write_all(text.as_bytes()).and_then(|_| stdout.flush()).map_err(|_| console_error())
}

struct Console {
    input: HANDLE,
    output: HANDLE,
    old_input: CONSOLE_MODE,
    old_output: CONSOLE_MODE,
    alternate: bool,
    decoder: Decoder,
    last_unit: Instant,
    surrogate: Option<u16>,
}

impl Console {
    fn open() -> Result<Self, Error> {
        let (mut old_input, mut old_output) = (CONSOLE_MODE::default(), CONSOLE_MODE::default());
        let (input, output) = unsafe {
            let input = GetStdHandle(STD_INPUT_HANDLE).map_err(|_| console_error())?;
            let output = GetStdHandle(STD_OUTPUT_HANDLE).map_err(|_| console_error())?;
            GetConsoleMode(input, &mut old_input).map_err(|_| console_error())?;
            GetConsoleMode(output, &mut old_output).map_err(|_| console_error())?;
            (input, output)
        };
        let mut console = Self { input, output, old_input, old_output, alternate: false, decoder: Decoder::default(),
            last_unit: Instant::now(), surrogate: None };
        let input_mode = (old_input | ENABLE_VIRTUAL_TERMINAL_INPUT | ENABLE_WINDOW_INPUT | ENABLE_EXTENDED_FLAGS)
            & !(ENABLE_PROCESSED_INPUT | ENABLE_ECHO_INPUT | ENABLE_LINE_INPUT | ENABLE_QUICK_EDIT_MODE);
        unsafe {
            SetConsoleMode(output, old_output | ENABLE_VIRTUAL_TERMINAL_PROCESSING | ENABLE_PROCESSED_OUTPUT).map_err(|_| console_error())?;
            SetConsoleMode(input, input_mode).map_err(|_| console_error())?;
        }
        console.alternate = true;
        paint("\x1b[?1049h\x1b[?25l\x1b[?2004h")?;
        Ok(console)
    }

    fn size(&self) -> Result<(u16, u16), Error> {
        let mut info = CONSOLE_SCREEN_BUFFER_INFO::default();
        unsafe { GetConsoleScreenBufferInfo(self.output, &mut info).map_err(|_| console_error())?; }
        let window = info.srWindow;
        Ok(((window.Right - window.Left + 1).max(1) as u16, (window.Bottom - window.Top + 1).max(1) as u16))
    }

    fn input(&mut self) -> Result<Vec<Key>, Error> {
        let mut count = 0;
        unsafe { GetNumberOfConsoleInputEvents(self.input, &mut count).map_err(|_| console_error())?; }
        if count == 0 {
            return Ok(if self.last_unit.elapsed() >= Duration::from_millis(80) {
                self.decoder.flush_escape().into_iter().collect()
            } else { vec![] });
        }
        let mut events = [INPUT_RECORD::default(); 64];
        let limit = events.len().min(count as usize);
        unsafe { ReadConsoleInputW(self.input, &mut events[..limit], &mut count).map_err(|_| console_error())?; }
        let mut keys = Vec::new();
        for event in &events[..count as usize] {
            if u32::from(event.EventType) == WINDOW_BUFFER_SIZE_EVENT {
                let (cols, rows) = self.size()?;
                keys.push(Key::Resize(cols, rows));
                continue;
            }
            if u32::from(event.EventType) != KEY_EVENT { continue; }
            let data = unsafe { event.Event.KeyEvent };
            if !data.bKeyDown.as_bool() { continue; }
            let virtual_key = VIRTUAL_KEY(data.wVirtualKeyCode);
            for _ in 0..data.wRepeatCount.min(64) {
                let key = match virtual_key {
                    VK_UP => Some(Key::Up),
                    VK_DOWN => Some(Key::Down),
                    VK_LEFT => Some(Key::Left),
                    VK_RIGHT => Some(Key::Right),
                    VK_HOME => Some(Key::Home),
                    VK_END => Some(Key::End),
                    VK_PRIOR => Some(Key::PageUp),
                    VK_NEXT => Some(Key::PageDown),
                    VK_BACK => Some(Key::Backspace),
                    VK_DELETE => Some(Key::Delete),
                    VK_RETURN => Some(Key::Enter),
                    VK_ESCAPE => Some(Key::Escape),
                    VIRTUAL_KEY(0x43) if data.dwControlKeyState & (LEFT_CTRL_PRESSED | RIGHT_CTRL_PRESSED) != 0 => Some(Key::Cancel),
                    _ => self.character(unsafe { data.uChar.UnicodeChar }),
                };
                if let Some(key) = key { keys.push(key); }
            }
        }
        Ok(keys)
    }

    fn character(&mut self, unit: u16) -> Option<Key> {
        self.last_unit = Instant::now();
        if (0xd800..=0xdbff).contains(&unit) { self.surrogate = Some(unit); return None; }
        let ch = if let Some(high) = self.surrogate.take().filter(|_| (0xdc00..=0xdfff).contains(&unit)) {
            char::decode_utf16([high, unit]).next()?.ok()?
        } else { char::from_u32(u32::from(unit))? };
        self.decoder.push(ch)
    }
}

impl Drop for Console {
    fn drop(&mut self) {
        if self.alternate { let _ = paint("\x1b[?2004l\x1b[0m\x1b[?25h\x1b[?1049l"); }
        unsafe {
            let _ = SetConsoleMode(self.input, self.old_input);
            let _ = SetConsoleMode(self.output, self.old_output);
        }
    }
}

enum Update {
    Event(String, Value),
    Finished(Result<Value, Error>),
}

#[derive(Default)]
struct Session {
    state: State,
    project: Option<String>,
    chat: Option<String>,
    cancel: Option<oneshot::Sender<()>>,
    task: Option<String>,
}

impl Session {
    async fn setup(&mut self, requested: Option<String>, chat: Option<String>) -> Result<(), Error> {
        let mut bridge = Bridge::connect().await?;
        let status = bridge.call("status", Value::Null).await?;
        self.state.connection = label(&status["connection"], "Offline").into();
        let project = match requested {
            Some(requested) => Some(resolve_project(&mut bridge, &requested).await?),
            None => None,
        };
        if let Some(chat) = chat {
            let details = bridge.call("chat_get", json!({"chat":chat})).await?;
            let owner = details["chat"]["project"].as_str().ok_or_else(|| invalid("That chat has no registered project."))?;
            if project.as_deref().is_some_and(|project| project != owner) {
                return Err(invalid("Choose a chat in the selected project."));
            }
            self.select_project(owner).await?;
            self.load_chat(chat, &details);
        } else if let Some(project) = project {
            self.select_project(&project).await?;
        }
        Ok(())
    }

    async fn select_project(&mut self, requested: &str) -> Result<(), Error> {
        let mut bridge = Bridge::connect().await?;
        let id = resolve_project(&mut bridge, requested).await?;
        let projects = bridge.call("projects_list", Value::Null).await?;
        self.state.project = projects.as_array().into_iter().flatten().find(|p| p["id"] == id)
            .map_or(id.as_str(), |p| label(&p["name"], &id)).into();
        self.project = Some(id);
        self.new_chat();
        Ok(())
    }

    fn new_chat(&mut self) {
        self.chat = None;
        self.state.title = "New chat".into();
        self.state.clear_chat();
    }

    fn load_chat(&mut self, chat: String, value: &Value) {
        self.state.clear_chat();
        self.state.title = label(&value["chat"]["title"], "Chat").into();
        for message in value["messages"].as_array().into_iter().flatten() {
            let who = match message["role"].as_str() {
                Some("user") => "You",
                Some("bang") => "Shell",
                _ => "Gemini",
            };
            self.state.push(format!("{who}  {}", label(&message["text"], "")));
        }
        self.chat = Some(chat);
    }

    async fn action(&mut self, action: Action, updates: &mpsc::Sender<Update>) -> Result<bool, Error> {
        if self.state.active && matches!(&action, Action::Send(_) | Action::Projects(Some(_)) | Action::Chats(Some(_)) | Action::New) {
            return Err(invalid("Wait for this turn or enter /stop."));
        }
        match action {
            Action::Quit => return Ok(false),
            Action::Stop => {
                if let Some(cancel) = self.cancel.take() { let _ = cancel.send(()); }
                else { self.state.push("No turn is running in this terminal.".into()); }
            }
            Action::New => self.new_chat(),
            Action::Notice(message) => self.state.push(message.into()),
            Action::Projects(Some(project)) => self.select_project(&project).await?,
            Action::Projects(None) => {
                let projects = bridge_call("projects_list", Value::Null).await?;
                self.list(&projects, "name", "/projects <id>");
            }
            Action::Chats(Some(chat)) => {
                let value = bridge_call("chat_get", json!({"chat":chat})).await?;
                let owner = value["chat"]["project"].as_str().ok_or_else(|| invalid("That chat has no registered project."))?;
                if self.project.as_deref() != Some(owner) { self.select_project(owner).await?; }
                self.load_chat(chat, &value);
            }
            Action::Chats(None) => {
                let chats = bridge_call("chats_list", json!({"project":self.project})).await?;
                self.list(&chats, "title", "/chats <id>");
            }
            Action::Approve(id, allow) => {
                let chat = self.chat.as_deref().ok_or_else(|| invalid("That chat is unavailable."))?;
                bridge_call("chat_approve", json!({"chat":chat,"task":self.task,"id":id,"allow":allow})).await?;
                self.state.approval = None;
            }
            Action::Send(text) => self.send(text, updates)?,
        }
        Ok(true)
    }

    fn list(&mut self, values: &Value, name: &str, command: &str) {
        let mut lines = format!("Select with {command}");
        for item in values.as_array().into_iter().flatten().take(80) {
            lines.push_str(&format!("\n{}  {}", label(&item["id"], ""), label(&item[name], "")));
        }
        self.state.push(lines);
    }

    fn send(&mut self, text: String, updates: &mpsc::Sender<Update>) -> Result<(), Error> {
        let project = self.project.as_deref().ok_or_else(|| invalid("Select a project with /projects <id>."))?;
        self.state.push(format!("You  {text}"));
        if self.chat.is_none() { self.state.title = text.chars().take(60).collect(); }
        let params = json!({"project":project,"chat":self.chat,"prompt":text,"mode":self.state.mode});
        let (signal, receiver) = oneshot::channel();
        self.cancel = Some(signal);
        self.state.active = true;
        let updates = updates.clone();
        tokio::spawn(async move {
            let result = match Bridge::connect().await {
                Ok(bridge) => turn(bridge, params, DEFAULT_TIMEOUT, |event, value| {
                    match updates.try_send(Update::Event(event.into(), value.clone())) {
                        Ok(()) => Ok(()),
                        Err(mpsc::error::TrySendError::Full(_)) if event == "text" || event == "tool" => Ok(()),
                        Err(_) => Err(Error::new("internal", "The terminal stopped reading the turn.")),
                    }
                }, Some(receiver)).await,
                Err(error) => Err(error),
            };
            let _ = updates.send(Update::Finished(result)).await;
        });
        Ok(())
    }

    fn update(&mut self, update: Update) {
        let (event, data) = match update {
            Update::Event(event, data) => (event, data),
            Update::Finished(result) => {
                match result {
                    Ok(value) => self.state.reply = label(&value["text"], "").into(),
                    Err(error) => {
                        if error.code == "disabled" { self.state.connection = "Offline".into(); }
                        self.state.push(error.message);
                    }
                }
                self.state.finish_turn();
                self.cancel = None;
                return;
            }
        };
        match event.as_str() {
            "queued" => {
                self.chat = data["chat"].as_str().map(str::to_owned);
                self.task = data["queued"].as_str().map(str::to_owned);
            }
            "started" => {
                self.state.connection = "connected".into();
                self.state.model = label(&data["model"], "Default").into();
            }
            "text" => self.state.reply = label(&data["text"], "").into(),
            "tool" => self.state.push(format!("[{}]  {}", if data["ok"] == false { "failed" } else { "tool" }, label(&data["name"], "tool"))),
            "approval" => {
                let ask = &data["ask"];
                self.state.approval = ask["id"].as_u64().map(|id| {
                    (id, format!("{}  {}", label(&ask["tool"], "Tool"), label(&ask["args_preview"], "")))
                });
            }
            "question" | "plan" => self.state.push(format!("[{event}]  {}\nRespond in the Progravity desktop app.", label(&data["preview"], ""))),
            _ => {}
        }
    }
}

fn label<'a>(value: &'a Value, default: &'a str) -> &'a str { value.as_str().unwrap_or(default) }

pub(super) async fn run(project: Option<String>, chat: Option<String>) -> Result<(), Error> {
    let mut session = Session::default();
    session.setup(project, chat).await?;
    let mut console = Console::open()?;
    session.state.viewport = console.size()?;
    paint(&session.state.render())?;
    let (send, mut updates) = mpsc::channel(64);
    let mut tick = tokio::time::interval(Duration::from_millis(40));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tokio::select! {
            Some(update) = updates.recv() => {
                session.update(update);
                for _ in 0..15 {
                    let Ok(update) = updates.try_recv() else { break };
                    session.update(update);
                }
            }
            _ = tick.tick() => {
                let keys = console.input()?;
                if keys.is_empty() { continue; }
                for key in keys {
                    if let Some(action) = session.state.key(key) {
                        match session.action(action, &send).await {
                            Ok(true) => {}
                            Ok(false) => return Ok(()),
                            Err(error) => session.state.push(error.message),
                        }
                    }
                }
            }
        }
        paint(&session.state.render())?;
    }
}

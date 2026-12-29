use crate::{agent_files::{self, ProjectConfig}, attach, chat::Permission, files, shell, store, tools};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::{BTreeMap, HashSet}, path::{Path, PathBuf}, sync::{LazyLock, Mutex}, time::{Duration, Instant}};
use tauri::{Emitter, Webview};

const DEFAULT_TIMEOUT: u64 = 15_000;
const MAX_HOOKS_PER_EVENT: usize = 16;
const OUTPUT_LIMIT: usize = 8 * 1024;
const FEEDBACK_LIMIT: usize = 4 * 1024;

/// The user's whole message goes to a hook up to this size.
const PROMPT_LIMIT: usize = 64 * 1024;
const ANSWER_LIMIT: usize = 16 * 1024;
const ERROR_LIMIT: usize = 2 * 1024;
/// So long can the hooks of one moment take together, whatever each may take.
const ALL_HOOKS: Duration = Duration::from_secs(30);
/// So many times in a row hooks send a subagent back to work. For a chat it is the count of the check after edits.
pub(crate) const SENT_BACK: u32 = 3;

/// When a hook runs. The names are the keys of hooks.json.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
enum Event { SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PostToolUseFailure, Stop, SubagentStart, SubagentStop, Notification }

impl Event {
    const ALL: [Self; 9] = [Self::SessionStart, Self::UserPromptSubmit, Self::PreToolUse, Self::PostToolUse, Self::PostToolUseFailure,
        Self::Stop, Self::SubagentStart, Self::SubagentStop, Self::Notification];

    fn of_a_tool(self) -> bool { matches!(self, Self::PreToolUse | Self::PostToolUse | Self::PostToolUseFailure) }

    /// What it prints goes to Gemini with the message.
    fn adds(self) -> bool { matches!(self, Self::SessionStart | Self::UserPromptSubmit | Self::SubagentStart) }

    /// What a `matcher` is compared with, as the hook reads it.
    fn subject(self) -> &'static str {
        match self {
            Self::SessionStart => "source",
            Self::SubagentStart | Self::SubagentStop => "agent",
            Self::Notification => "kind",
            _ => "tool",
        }
    }
}

#[derive(Clone, Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Config {
    session_start: Vec<Hook>,
    user_prompt_submit: Vec<Hook>,
    pre_tool_use: Vec<Hook>,
    post_tool_use: Vec<Hook>,
    post_tool_use_failure: Vec<Hook>,
    stop: Vec<Hook>,
    subagent_start: Vec<Hook>,
    subagent_stop: Vec<Hook>,
    notification: Vec<Hook>,
    #[serde(skip)]
    invalid: bool,
}

impl Config {
    fn event(&self, event: Event) -> &[Hook] {
        match event {
            Event::SessionStart => &self.session_start,
            Event::UserPromptSubmit => &self.user_prompt_submit,
            Event::PreToolUse => &self.pre_tool_use,
            Event::PostToolUse => &self.post_tool_use,
            Event::PostToolUseFailure => &self.post_tool_use_failure,
            Event::Stop => &self.stop,
            Event::SubagentStart => &self.subagent_start,
            Event::SubagentStop => &self.subagent_stop,
            Event::Notification => &self.notification,
        }
    }

    fn validate(&mut self) -> Result<(), String> {
        for entries in [&mut self.session_start, &mut self.user_prompt_submit, &mut self.pre_tool_use, &mut self.post_tool_use,
            &mut self.post_tool_use_failure, &mut self.stop, &mut self.subagent_start, &mut self.subagent_stop, &mut self.notification] {
            if entries.len() > MAX_HOOKS_PER_EVENT {
                return Err(format!("Each event can have up to {MAX_HOOKS_PER_EVENT} hooks."));
            }
            for hook in entries {
                if hook.command.trim().is_empty() || hook.command.len() > 16 * 1024 || hook.command.contains('\0') {
                    return Err("Hook commands must contain 1 to 16 KiB of valid text.".into());
                }
                if hook.matcher.as_deref().is_some_and(|m| m != "*" && (m.len() > 512
                    || m.split('|').any(|name| name.is_empty()
                        || !name.bytes().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, b'_' | b'-')))))
                {
                    return Err("A hook matcher must be * or exact names separated by |.".into());
                }
                hook.timeout_ms = hook.timeout_ms.clamp(500, 30_000);
            }
        }
        Ok(())
    }
}

#[derive(Clone, Deserialize)]
struct Hook {
    matcher: Option<String>,
    command: String,
    #[serde(default = "default_timeout")]
    timeout_ms: u64,
}

fn default_timeout() -> u64 { DEFAULT_TIMEOUT }

impl Hook {
    fn matches(&self, tool: Option<&str>) -> bool {
        tool.is_none_or(|tool| self.matcher.as_deref().is_none_or(|matcher| {
            matcher == "*" || matcher.split('|').any(|name| name == tool)
        }))
    }
}

#[derive(Serialize)]
struct HookView {
    matcher: Option<String>,
    command_label: String,
    timeout_ms: u64,
}

type HooksConfigView = BTreeMap<Event, Vec<HookView>>;

fn view(config: &Config, source: &str) -> HooksConfigView {
    Event::ALL.into_iter().map(|event| (event, config.event(event).iter().enumerate().map(|(index, hook)| HookView {
        matcher: hook.matcher.clone(), command_label: label(source, index), timeout_ms: hook.timeout_ms,
    }).collect())).collect()
}

fn label(source: &str, at: usize) -> String { format!("{source} hooks.json #{}", at + 1) }

#[derive(Serialize)]
pub struct HooksStatus {
    global_path: PathBuf,
    project_path: Option<PathBuf>,
    project_enabled: bool,
    project_trust: agent_files::ConfigReview,
    global: HooksConfigView,
    project: HooksConfigView,
    errors: Vec<String>,
}

fn parse(text: &str) -> Result<Config, String> {
    let mut config: Config = serde_json::from_str(text).map_err(|error| {
        format!("Invalid hook configuration at line {}, column {}.", error.line(), error.column())
    })?;
    config.validate()?;
    Ok(config)
}

/// Keys that are no moment for a hook, so what stands there never runs. A misspelled guard must not go unnoticed.
fn unknown(text: &str) -> Vec<String> {
    let known: Vec<_> = Event::ALL.iter().map(|event| format!("{event:?}")).collect();
    serde_json::from_str::<BTreeMap<String, serde::de::IgnoredAny>>(text).unwrap_or_default().into_keys()
        .filter(|key| !known.contains(key)).map(|key| format!("\u{201c}{}\u{201d} is no moment for a hook, so it never runs.", prefix(&key, 60))).collect()
}

/// Global hooks are the owner's own file; project hooks load only from owner-approved text.
fn load_pair(global: &Path, project: Result<ProjectConfig, String>) -> ([Config; 2], Vec<String>) {
    let mut errors = Vec::new();
    let mut read = |text: Result<Option<String>, String>, name: &str| {
        let read = text.and_then(|text| {
            let Some(text) = text else { return Ok(Config::default()) };
            let config = parse(&text)?;
            errors.extend(unknown(&text).into_iter().map(|note| format!("{name} hooks.json: {note}")));
            Ok(config)
        });
        read.unwrap_or_else(|error: String| {
            errors.push(format!("{name} hooks.json: {error}"));
            Config { invalid: true, ..Config::default() }
        })
    };
    let global = read(agent_files::read_owner_config(global), "Global");
    let project = read(project.map(|config| config.approved().map(str::to_owned)), "Project");
    ([global, project], errors)
}

#[tauri::command]
pub async fn hooks_status(webview: Webview, project: Option<String>) -> Result<HooksStatus, String> {
    attach::main_only(&webview)?;
    tauri::async_runtime::spawn_blocking(move || {
        let global_path = store::data_dir()?.join("hooks.json");
        let (project_path, project_enabled, config) = if let Some(project) = project {
            let saved = store::project(&project).ok_or("That project no longer exists.")?;
            let root = files::project_root(&project)?;
            // Shown in Settings: without the `\\?\` prefix of a canonical Windows path.
            (Some(crate::browse::display_path(&agent_files::owner_config_path(&root, "hooks.json")).into()), saved.instructions_enabled,
                agent_files::project_config(&saved, &root, "hooks.json"))
        } else { (None, false, Ok(ProjectConfig::Absent)) };
        let project_trust = config.as_ref().map_or_else(|_| ProjectConfig::Absent.review(), ProjectConfig::review);
        let ([global, project], errors) = load_pair(&global_path, config);
        Ok(HooksStatus { global_path, project_path, project_enabled, project_trust, errors,
            global: view(&global, "Global"), project: view(&project, "Project") })
    }).await.map_err(|_| "Could not check hook configuration.")?
}

#[derive(Clone)]
pub(crate) struct Scope {
    pub(crate) project: String,
    pub(crate) root: PathBuf,
    pub(crate) chat: String,
    pub(crate) mode: Permission,
}

/// A moment in which hooks run, and what they are told about it.
struct Moment<'a> {
    event: Event,
    /// What a hook's `matcher` is compared with: the tool, or as [`Event::subject`] says.
    on: Option<&'a str>,
    args: Option<&'a Value>,
    more: Vec<(&'static str, Value)>,
}

impl<'a> Moment<'a> {
    fn new(event: Event, on: Option<&'a str>, more: Vec<(&'static str, Value)>) -> Self { Self { event, on, args: None, more } }

    fn of_tool(event: Event, tool: &'a str, args: Option<&'a Value>, error: Option<&str>) -> Self {
        let mut more = vec![];
        if event != Event::PreToolUse { more.push(("ok", json!(error.is_none()))); }
        if let Some(error) = error { more.push(("error", json!(error))); }
        Self { event, on: Some(tool), args, more }
    }
}

impl Scope {
    /// The hooks of this place can say something. Checked before anything waits for them.
    fn may_have(&self) -> bool {
        !off() && (store::project(&self.project).is_some_and(|p| p.approved_configs.contains_key("hooks.json"))
            || store::data_dir().is_ok_and(|dir| dir.join("hooks.json").exists()))
    }

    fn payload(&self, moment: &Moment) -> Vec<u8> {
        let workspace_name = self.root.file_name().and_then(|s| s.to_str()).unwrap_or("workspace");
        let mut value = json!({ "event": moment.event, "workspace_name": workspace_name, "chat": self.chat, "mode": self.mode });
        if let Some(on) = moment.on { value[moment.event.subject()] = json!(on); }
        for (key, more) in &moment.more { value[*key] = more.clone(); }
        if let Some(args) = moment.args.and_then(Value::as_object) {
            let scrub = shell::private_output(&self.root);
            let mut safe = serde_json::Map::new();
            for (key, value) in args.iter().take(32) {
                if key.len() > 64 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') { continue; }
                let string = value.as_str().filter(|text| text.len() <= 4 * 1024);
                let filtered = match key.as_str() {
                    "path" | "cwd" | "dir" | "workdir" | "from" | "to" => string.filter(|text| tools::check_rel(Path::new(text), false).is_ok())
                        .map(|text| json!(scrub(text))),
                    "cmd" | "name" | "server" | "tool" => string.map(|text| json!(scrub(text))),
                    "url" => string.and_then(|text| url::Url::parse(text).ok()).map(|url| json!(url.origin().ascii_serialization())),
                    _ => None,
                };
                safe.insert(key.clone(), filtered.unwrap_or_else(|| json!({ "bytes": value.to_string().len() })));
            }
            value["args"] = Value::Object(safe);
        }
        let mut payload = value.to_string();
        if payload.len() >= 16 * 1024 {
            value["args"] = json!({ "omitted": "Arguments exceeded the hook payload limit." });
            payload = value.to_string();
        }
        payload.push('\n');
        payload.into_bytes()
    }
}

fn configs(scope: &Scope) -> Result<[Config; 2], String> {
    tools::check_workspace_root(&scope.root)?;
    let global = store::data_dir()?.join("hooks.json");
    let project = if let Some(project) = store::project(&scope.project) {
        let saved_chat = store::chat_exists(&scope.chat).then_some(scope.chat.as_str());
        if files::workspace_root(&project.id, saved_chat)? != scope.root {
            return Err("The hook workspace changed.".into());
        }
        project_hooks(&project, &scope.root)
    } else { Ok(ProjectConfig::Off) };
    Ok(load_pair(&global, project).0)
}

/// A load error blocks tools only for a file the owner approved: an unapproved file runs nothing,
/// so a broken one in a cloned repository must not stop work (Settings still lists the error).
fn project_hooks(project: &store::Project, root: &Path) -> Result<ProjectConfig, String> {
    agent_files::project_config(project, root, "hooks.json").or_else(|error| {
        if project.approved_configs.contains_key("hooks.json") { Err(error) } else { Ok(ProjectConfig::Off) }
    })
}

/// What to say at the start of a turn when hooks the owner approved no longer run, because their
/// file changed or is gone (a `git pull` or a branch switch does that): once per change, until
/// the file is approved again.
pub(crate) fn paused_notice(project: &store::Project, root: &Path) -> Option<&'static str> {
    static SAID: LazyLock<Mutex<std::collections::HashMap<String, String>>> = LazyLock::new(Default::default);
    if !project.approved_configs.contains_key("hooks.json") { return None; }
    // An approved file that cannot be read blocks tools and says so there.
    let (state, notice) = match agent_files::project_config(project, root, "hooks.json").ok()? {
        ProjectConfig::Pending { sha256, .. } => (sha256, "This project's hooks changed, so they are paused and do not check this reply. Review them in Settings, Instructions."),
        ProjectConfig::Absent => (String::new(), "This project's approved hooks file is gone, so its hooks do not check this reply. See Settings, Instructions."),
        ProjectConfig::Approved(_) => { SAID.lock().unwrap().remove(&project.id); return None; }
        ProjectConfig::Off => return None,
    };
    (SAID.lock().unwrap().insert(project.id.clone(), state.clone()) != Some(state)).then_some(notice)
}

/// No hook runs without the app, but for the tests that turn them on.
fn off() -> bool {
    #[cfg(test)]
    if ON_IN_TESTS.load(std::sync::atomic::Ordering::Relaxed) { return false; }
    crate::chat::app().is_none()
}

#[cfg(test)]
pub(crate) static ON_IN_TESTS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[derive(Default)]
struct HookOutput {
    ran: bool,
    /// What hooks that ended with 2 said about something that already happened.
    feedback: String,
    /// What hooks printed for Gemini ([`Event::adds`]).
    added: String,
}

async fn execute(configs: &[Config; 2], scope: &Scope, moment: Moment<'_>, deadline: Instant) -> Result<HookOutput, String> {
    let event = moment.event;
    if matches!(event, Event::PreToolUse | Event::UserPromptSubmit) && configs.iter().any(|config| config.invalid) {
        return Err("A hook configuration could not be loaded. Check Settings, Instructions.".into());
    }
    let mut result = HookOutput::default();
    for (config, source) in configs.iter().zip(["Global", "Project"]) {
        for (index, hook) in config.event(event).iter().enumerate().filter(|(_, hook)| hook.matches(moment.on)) {
            result.ran = true;
            let started = Instant::now();
            let end = deadline.min(started + Duration::from_millis(hook.timeout_ms));
            let output = shell::capture_script(&hook.command, &scope.root, scope.payload(&moment), end, OUTPUT_LIMIT).await;
            let (status, output) = match output {
                Ok(output) => {
                    let status = match output.exit_code {
                        None => "timeout", Some(0) => "ok",
                        Some(2) if !matches!(event, Event::SessionStart | Event::SubagentStart | Event::Notification) => "blocked",
                        Some(_) => "error",
                    };
                    let said = if event.adds() && status == "ok" || output.stderr.trim().is_empty() { output.stdout } else { output.stderr };
                    let mut text = said;
                    if output.truncated { text.push_str("\n[Hook output truncated.]"); }
                    let output = if text.trim().is_empty() && status != "ok" {
                        match output.exit_code {
                            Some(code) => format!("Hook exited with code {code}."),
                            None => "Hook timed out.".into(),
                        }
                    } else { text };
                    (status, output)
                }
                Err(error) => ("error", error),
            };
            if let Some(app) = crate::chat::app() {
                let _ = app.emit_to("main", "hook-run", json!({
                    "chat": scope.chat, "event": event, "tool": moment.on.filter(|_| event.of_a_tool()), "command_label": label(source, index),
                    "status": status, "duration_ms": started.elapsed().as_millis() as u64,
                    "output_preview": prefix(&output, 512),
                }));
            }
            match (event, status) {
                (Event::PreToolUse, "blocked") => return Err(format!("Blocked by PreToolUse hook: {}", prefix(output.trim(), FEEDBACK_LIMIT))),
                (Event::PreToolUse, "timeout") => return Err("PreToolUse hook timed out.".into()),
                (Event::PreToolUse, "error") => return Err("PreToolUse hook failed. The tool was blocked.".into()),
                (Event::UserPromptSubmit, "blocked") => return Err(format!("Your UserPromptSubmit hook did not let this message go out: {}", prefix(output.trim(), FEEDBACK_LIMIT))),
                (Event::UserPromptSubmit, "timeout") => return Err("Your UserPromptSubmit hook took too long, so the message was not sent.".into()),
                (Event::UserPromptSubmit, "error") => return Err(format!("Your UserPromptSubmit hook failed, so the message was not sent. {}", prefix(output.trim(), 300))),
                (_, "blocked") => {
                    let text = format!("[{event:?} hook feedback]\n{}\n", output.trim());
                    let left = FEEDBACK_LIMIT.saturating_sub(result.feedback.len());
                    result.feedback.push_str(prefix(&text, left));
                }
                (_, "ok") if event.adds() && !output.trim().is_empty() => {
                    let text = format!("[Added by the user's {event:?} hook]\n{}\n", output.trim());
                    let left = OUTPUT_LIMIT.saturating_sub(result.added.len());
                    result.added.push_str(prefix(&text, left));
                }
                _ => {}
            }
            if !matches!(event, Event::PreToolUse | Event::UserPromptSubmit) && Instant::now() >= deadline { return Ok(result); }
        }
    }
    Ok(result)
}

fn prefix(text: &str, bytes: usize) -> &str { &text[..text.floor_char_boundary(bytes.min(text.len()))] }

async fn configured(scope: &Scope) -> Result<[Config; 2], String> {
    let scope = scope.clone();
    tokio::task::spawn_blocking(move || configs(&scope)).await.map_err(|_| "Could not check hooks.")?
}

pub(crate) async fn pre(scope: &Scope, tool: &str, args: &Value, deadline: Instant) -> Result<(), String> {
    if off() { return Ok(()); }
    pre_each(&configured(scope).await?, scope, tool, args, deadline).await
}

/// A change to several files runs the hooks for each of them, as if each had its own call.
async fn pre_each(configs: &[Config; 2], scope: &Scope, tool: &str, args: &Value, deadline: Instant) -> Result<(), String> {
    for (tool, args) in tools::changes::as_single_calls(tool, args) {
        execute(configs, scope, Moment::of_tool(Event::PreToolUse, tool, Some(&args), None), deadline).await?;
    }
    Ok(())
}

fn feedback(value: &mut Value, text: String) {
    if text.is_empty() { return; }
    if let Some(object) = value.as_object_mut() {
        object.insert("hook_feedback".into(), json!(text));
    } else {
        *value = json!({ "result": value.take(), "hook_feedback": text });
    }
}

pub(crate) async fn post(scope: &Scope, tool: &str, args: &Value, deadline: Instant, value: &mut Value) {
    if off() { return; }
    let Ok(config) = configured(scope).await else { return };
    let mut said = Vec::new();
    for (tool, args) in tools::changes::as_single_calls(tool, args) {
        let Ok(result) = execute(&config, scope, Moment::of_tool(Event::PostToolUse, tool, Some(&args), None), deadline).await else { continue };
        if result.ran && matches!(tool, "write_file" | "edit_file" | "edit_many_files" | "delete_file" | "move_file") {
            let beside = tools::other_root(&scope.project, tool, &args).ok().flatten();
            let base = beside.as_deref().unwrap_or(&scope.root);
            for key in ["path", "from", "to"] {
                if let Some(path) = args[key].as_str().and_then(|p| tools::resolve_at(base, Path::new(p), true).ok()) {
                    tools::forget_file_version(&path);
                }
            }
            if let Ok((_, workspace)) = store::workspace(&scope.project, Some(&scope.chat)) {
                if crate::checks::invalidate_workspace(&scope.project, workspace.as_deref()).is_err() {
                    crate::log::add("hooks: could not invalidate saved check results".into());
                }
            }
        }
        if !result.feedback.is_empty() { said.push(result.feedback); }
    }
    feedback(value, said.join("\n"));
}

/// A step that ran and failed. What a hook says about it goes to Gemini with the error.
pub(crate) async fn failed(scope: &Scope, tool: &str, args: &Value, deadline: Instant, error: &mut String) {
    if off() { return; }
    let Ok(config) = configured(scope).await else { return };
    let scrub = shell::private_output(&scope.root);
    let shown = scrub(prefix(error, ERROR_LIMIT));
    let mut said = String::new();
    for (tool, args) in tools::changes::as_single_calls(tool, args) {
        let moment = Moment::of_tool(Event::PostToolUseFailure, tool, Some(&args), Some(&shown));
        if let Ok(result) = execute(&config, scope, moment, deadline).await { said.push_str(&result.feedback); }
    }
    if !said.is_empty() { error.push_str("\n\n"); error.push_str(said.trim_end()); }
}

/// What the message about to go out is, to the hooks.
#[derive(Clone, Default)]
pub(crate) struct Outgoing {
    /// It starts a Gemini conversation: a new chat ("startup"), or one that goes on from a summary ("compact").
    pub starts: Option<&'static str>,
    /// The user's own words. None: the app wrote it, or a chat its subagent's task.
    pub prompt: Option<String>,
    /// The subagent that gets it.
    pub agent: Option<String>,
}

/// Before a message goes to Gemini. Ok: what hooks add to it. Err: it must not go out.
pub(crate) async fn before_message(scope: &Scope, message: &Outgoing, started: impl FnOnce()) -> Result<Option<String>, String> {
    if message.starts.is_none() && message.prompt.is_none() || !scope.may_have() { return Ok(None); }
    let config = configured(scope).await?;
    let first = match (&message.agent, message.starts) {
        (_, None) => None,
        (Some(agent), Some(_)) => Some(Moment::new(Event::SubagentStart, Some(agent), vec![])),
        (None, source) => Some(Moment::new(Event::SessionStart, source, vec![])),
    };
    let prompt = message.prompt.as_deref().map(|text| Moment::new(Event::UserPromptSubmit, None,
        vec![("prompt", json!(prefix(text, PROMPT_LIMIT))), ("prompt_truncated", json!(text.len() > PROMPT_LIMIT))]));
    if config.iter().any(|c| [&first, &prompt].into_iter().flatten().any(|m| !c.event(m.event).is_empty())) { started(); }
    let deadline = Instant::now() + ALL_HOOKS;
    let mut added = String::new();
    for moment in [first, prompt].into_iter().flatten() { added.push_str(&execute(&config, scope, moment, deadline).await?.added); }
    Ok((!added.is_empty()).then(|| added.trim_end().to_owned()))
}

/// How a reply, or a subagent's work, ended.
pub(crate) struct Ended {
    /// "finished", "failed" or "stopped".
    pub status: &'static str,
    pub answer: String,
    /// So many times in a row hooks have sent it back already.
    pub sent_back: u32,
}

impl Ended {
    fn moment<'a>(&self, event: Event, on: Option<&'a str>, scope: &Scope) -> Moment<'a> {
        let answer = shell::private_output(&scope.root)(prefix(&self.answer, ANSWER_LIMIT));
        Moment::new(event, on, vec![("status", json!(self.status)), ("last_message", json!(answer)), ("sent_back", json!(self.sent_back))])
    }
}

/// A subagent says that it is done. Some: what hooks have against that.
pub(crate) async fn subagent_stop(scope: &Scope, agent: &str, ended: &Ended) -> Option<String> {
    if !scope.may_have() { return None; }
    let config = configured(scope).await.ok()?;
    let said = execute(&config, scope, ended.moment(Event::SubagentStop, Some(agent), scope), Instant::now() + ALL_HOOKS).await.ok()?.feedback;
    (!said.is_empty()).then(|| said.trim_end().to_owned())
}

/// The app tells the user something about a chat they do not look at.
pub(crate) fn notified(chat: &str, kind: &'static str, text: String) {
    let Some(project) = store::chat_project(chat) else { return };
    let chat = chat.to_owned();
    tauri::async_runtime::spawn(async move {
        let scope = tokio::task::spawn_blocking(move || {
            let root = files::workspace_root(&project, Some(&chat)).ok()?;
            let (title, mode) = store::glance(&chat, |c| (c.title.clone(), c.permission.unwrap_or(Permission::Ask)))?;
            let scope = Scope { project, root, chat, mode };
            scope.may_have().then_some((scope, title))
        }).await.ok().flatten();
        let Some((scope, title)) = scope else { return };
        let Ok(config) = configured(&scope).await else { return };
        let _ = execute(&config, &scope, Moment::new(Event::Notification, Some(kind), vec![("title", json!(title)), ("text", json!(text))]),
            Instant::now() + ALL_HOOKS).await;
    });
}

static STOPPING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

/// The chats whose reply ended and whose Stop hooks still look at it: Gemini may go on by itself.
pub(crate) fn stopping() -> HashSet<String> { STOPPING.lock().unwrap().clone() }

/// A reply that has just ended, for the Stop hooks. While it lives, no other sequence of them runs in the chat.
pub(crate) struct Ending { scope: Scope, asked: crate::chat::interaction::Config }

impl Ending {
    pub(crate) fn claim(scope: Scope, asked: crate::chat::interaction::Config) -> Option<Self> {
        (scope.may_have() && STOPPING.lock().unwrap().insert(scope.chat.clone())).then_some(Self { scope, asked })
    }

    /// Runs the hooks. True: Gemini goes on with what they said.
    pub(crate) async fn run(self, reply: &str, ended: Ended) -> bool {
        const ASK: &str = "The user set up a hook that looks at your work when a reply ends, and it is not satisfied. Its output says why. \
Settle that within what the user asked for, then end your reply: the hook then looks again.";
        let scope = &self.scope;
        let Ok(config) = configured(scope).await else { return false };
        let Ok(result) = execute(&config, scope, ended.moment(Event::Stop, None, scope), Instant::now() + ALL_HOOKS).await else { return false };
        // The user went on meanwhile, or nothing of this reply is there to go on with.
        if result.feedback.is_empty() || ended.status != "finished" || !store::glance(&scope.chat, |c| c.messages.last().is_some_and(|m| m.id == reply)).unwrap_or(false) { return false; }
        crate::chat::wake::sent_back(&scope.chat, &scope.root, result.feedback.trim_end(), ASK, self.asked.clone())
    }
}

impl Drop for Ending {
    fn drop(&mut self) { STOPPING.lock().unwrap().remove(&self.scope.chat); }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn project_hooks_run_only_from_approved_text_and_reject_linked_files() {
        let fixture = crate::test_dir::test_dir();
        let global = fixture.path().join("hooks.json");
        let project = agent_files::owner_config_path(fixture.path(), "hooks.json");
        fs::create_dir(project.parent().unwrap()).unwrap();
        let body = json!({"PreToolUse": [
            {"matcher": "edit_file|write_file", "timeout_ms": 1, "command": "exit 2"},
            {"matcher": "*", "command": "exit 0"},
            {"matcher": "web_fetch", "command": "exit 0"}
        ]}).to_string();
        fs::write(&project, &body).unwrap();
        let mut saved = store::Project { id: "p".into(), name: "p".into(), path: String::new(),
            instructions_enabled: true, context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, auto_check: None, type_errors: None, declined_notes: Vec::new(), approved_configs: Default::default(), plain: false };
        let config = |saved: &store::Project| agent_files::project_config(saved, fixture.path(), "hooks.json");

        // A file the owner never approved (e.g. shipped by a cloned repository) never runs.
        let pending = config(&saved).unwrap();
        let ProjectConfig::Pending { sha256, changed: false, .. } = &pending else { panic!("expected a new file") };
        let hash = sha256.clone();
        assert!(load_pair(&global, Ok(pending)).0[1].pre_tool_use.is_empty());

        saved.approved_configs.insert("hooks.json".into(), hash);
        let ([_, local], errors) = load_pair(&global, config(&saved));
        assert!(errors.is_empty());
        assert_eq!(local.pre_tool_use[0].timeout_ms, 500);
        assert!(local.pre_tool_use[0].matches(Some("edit_file")));
        assert!(local.pre_tool_use[0].matches(Some("write_file")));
        assert!(!local.pre_tool_use[0].matches(Some("read_file")));
        assert!(local.pre_tool_use[1].matches(Some("read_file")));
        assert!(!local.pre_tool_use[2].matches(Some("web")));

        // One changed byte after approval pauses the file until the owner approves it again.
        fs::write(&project, body.replace("exit 0", "exit 1")).unwrap();
        assert!(matches!(config(&saved).unwrap(), ProjectConfig::Pending { changed: true, .. }));
        assert!(load_pair(&global, config(&saved)).0[1].pre_tool_use.is_empty());
        fs::write(&project, &body).unwrap();
        saved.instructions_enabled = false;
        assert!(matches!(config(&saved).unwrap(), ProjectConfig::Off));
        saved.instructions_enabled = true;
        assert!(config(&saved).unwrap().approved().is_some());

        fs::hard_link(&project, &global).unwrap();
        let (configs, errors) = load_pair(&global, config(&saved));
        assert_eq!(errors.len(), 2);
        assert!(configs.iter().all(|config| config.pre_tool_use.is_empty() && config.invalid));
        // An approved file that cannot be read fails closed; one never approved runs nothing and blocks nothing.
        assert!(project_hooks(&saved, fixture.path()).is_err());
        saved.approved_configs.clear();
        assert!(matches!(project_hooks(&saved, fixture.path()), Ok(ProjectConfig::Off)));
        assert!(tools::check_rel(Path::new(".agents/hooks.json"), false).is_err());
    }

    #[test]
    fn approved_hooks_that_stop_running_are_said_once_per_change() {
        let fixture = crate::test_dir::test_dir();
        let file = agent_files::owner_config_path(fixture.path(), "hooks.json");
        fs::create_dir(file.parent().unwrap()).unwrap();
        let write = |command: &str| fs::write(&file, json!({ "PreToolUse": [{ "command": command }] }).to_string()).unwrap();
        let mut project = store::Project { id: "paused-notice".into(), name: "p".into(), path: String::new(),
            instructions_enabled: true, context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, auto_check: None, type_errors: None, declined_notes: Vec::new(), approved_configs: Default::default(), plain: false };
        let approve = |project: &mut store::Project| {
            let ProjectConfig::Pending { sha256, .. } = agent_files::project_config(project, fixture.path(), "hooks.json").unwrap() else { panic!() };
            project.approved_configs.insert("hooks.json".into(), sha256);
        };
        write("exit 2");
        assert_eq!(paused_notice(&project, fixture.path()), None, "hooks nobody approved never ran");
        approve(&mut project);
        assert_eq!(paused_notice(&project, fixture.path()), None);
        write("exit 0");
        assert!(paused_notice(&project, fixture.path()).unwrap().contains("changed"));
        assert_eq!(paused_notice(&project, fixture.path()), None, "said once");
        write("exit 1");
        assert!(paused_notice(&project, fixture.path()).is_some(), "another change");
        fs::remove_file(&file).unwrap();
        assert!(paused_notice(&project, fixture.path()).unwrap().contains("gone"));
        // Back to the approved file, then changed the same way again.
        write("exit 2");
        assert_eq!(paused_notice(&project, fixture.path()), None);
        write("exit 1");
        assert!(paused_notice(&project, fixture.path()).is_some());
        project.instructions_enabled = false;
        assert_eq!(paused_notice(&project, fixture.path()), None, "turned off by the owner");
    }

    #[tokio::test]
    async fn scripts_block_in_full_access_timeout_and_append_post_feedback() {
        let fixture = crate::test_dir::test_dir();
        let root = fixture.path().canonicalize().unwrap();
        let scope = Scope { project: "test".into(), root, chat: "chat".into(), mode: Permission::FullAccess };
        let mut hook = Hook { command: "echo hook-denied; exit 2".into(), matcher: Some("write_file".into()), timeout_ms: 5000 };
        let due = || Instant::now() + Duration::from_secs(10);
        let args = json!({"path": "demo.txt", "content": "sensitive edit text", "token": "private"});
        let payload = String::from_utf8(scope.payload(&Moment::of_tool(Event::PreToolUse, "write_file", Some(&args), None))).unwrap();
        assert!(payload.contains("demo.txt") && payload.contains("full_access"));
        assert!(!payload.contains("sensitive edit text") && !payload.contains("\"private\""));
        let configs = [Config { pre_tool_use: vec![hook], ..Default::default() }, Config::default()];
        let error = execute(&configs, &scope, Moment::of_tool(Event::PreToolUse, "write_file", Some(&args), None), due()).await.err().unwrap();
        assert_eq!(error, "Blocked by PreToolUse hook: hook-denied");
        // A new file among several edits meets the hook for new files, and edits alone do not.
        let edit = json!({ "path": "a.txt", "old_string": "a", "new_string": "b" });
        let error = pre_each(&configs, &scope, "edit_file", &json!({ "files": [edit, args] }), due()).await.unwrap_err();
        assert_eq!(error, "Blocked by PreToolUse hook: hook-denied");
        assert_eq!(pre_each(&configs, &scope, "edit_file", &json!({ "files": [edit, edit] }), due()).await, Ok(()));
        let [mut config, empty] = configs;
        hook = config.pre_tool_use.pop().unwrap();
        config.post_tool_use.push(hook);
        let output = execute(&[config, empty], &scope, Moment::of_tool(Event::PostToolUse, "write_file", Some(&args), None), due()).await.unwrap();
        let mut value = json!({"ok": true});
        feedback(&mut value, output.feedback);
        assert_eq!(value["ok"], true);
        assert!(value["hook_feedback"].as_str().unwrap().contains("[PostToolUse hook feedback]\nhook-denied"));
        let command = if cfg!(windows) { "Start-Sleep -Seconds 15" } else { "sleep 15" };
        let configs = [Config { pre_tool_use: vec![Hook { command: command.into(), matcher: None, timeout_ms: 500 }],
            ..Default::default() }, Config::default()];
        let error = execute(&configs, &scope, Moment::of_tool(Event::PreToolUse, "write_file", None, None), due()).await.err().unwrap();
        assert_eq!(error, "PreToolUse hook timed out.");
        let configs = [Config { pre_tool_use: vec![Hook { command: "exit 1".into(), matcher: None, timeout_ms: 5000 }],
            ..Default::default() }, Config::default()];
        let error = execute(&configs, &scope, Moment::of_tool(Event::PreToolUse, "write_file", None, None), due()).await.err().unwrap();
        assert_eq!(error, "PreToolUse hook failed. The tool was blocked.");
        let global = fixture.path().join("invalid-hooks.json");
        fs::write(&global, "{").unwrap();
        let (configs, errors) = load_pair(&global, Ok(ProjectConfig::Off));
        assert_eq!(errors.len(), 1);
        let error = execute(&configs, &scope, Moment::of_tool(Event::PreToolUse, "write_file", None, None), due()).await.err().unwrap();
        assert!(error.contains("could not be loaded"));
    }

    #[test]
    fn every_moment_has_its_key_and_a_misspelled_one_is_named() {
        let names: Vec<_> = Event::ALL.iter().map(|event| format!("{event:?}")).collect();
        let text = json!(names.iter().map(|name| (name.clone(), json!([{ "matcher": "code-reviewer|general", "command": name }]))).collect::<serde_json::Map<_, _>>()).to_string();
        let config = parse(&text).unwrap();
        for (event, name) in Event::ALL.into_iter().zip(&names) {
            assert_eq!(config.event(event)[0].command, *name);
            assert_eq!(json!(event), json!(name), "the hook reads the same name");
        }
        assert!(unknown(&text).is_empty());
        assert_eq!(json!(view(&config, "Global")).as_object().unwrap().len(), 9);
        let fixture = crate::test_dir::test_dir();
        let global = fixture.path().join("hooks.json");
        fs::write(&global, r#"{ "PreToolUses": [{ "command": "exit 2" }], "Stop": [] }"#).unwrap();
        let (configs, errors) = load_pair(&global, Ok(ProjectConfig::Off));
        assert_eq!(errors, ["Global hooks.json: \u{201c}PreToolUses\u{201d} is no moment for a hook, so it never runs."]);
        assert!(!configs[0].invalid, "the rest of the file works");
        assert!(parse(r#"{ "Stop": [{ "matcher": "a b", "command": "x" }] }"#).is_err());
    }
}

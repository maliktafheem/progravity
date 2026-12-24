use crate::{agent_files::{self, ProjectConfig}, attach, chat::Permission, files, shell, store, tools};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::HashSet, path::{Path, PathBuf}, sync::{LazyLock, Mutex}, time::{Duration, Instant}};
use tauri::{Emitter, Webview};

const DEFAULT_TIMEOUT: u64 = 15_000;
const MAX_HOOKS_PER_EVENT: usize = 16;
const OUTPUT_LIMIT: usize = 8 * 1024;
const FEEDBACK_LIMIT: usize = 4 * 1024;

#[derive(Clone, Copy, Serialize)]
enum Event { PreToolUse, PostToolUse, Stop }

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "PascalCase")]
struct Config {
    pre_tool_use: Vec<Hook>,
    post_tool_use: Vec<Hook>,
    stop: Vec<Hook>,
    #[serde(skip)]
    invalid: bool,
}

impl Config {
    fn event(&self, event: Event) -> &[Hook] {
        match event {
            Event::PreToolUse => &self.pre_tool_use,
            Event::PostToolUse => &self.post_tool_use,
            Event::Stop => &self.stop,
        }
    }

    fn validate(&mut self) -> Result<(), String> {
        for entries in [&mut self.pre_tool_use, &mut self.post_tool_use, &mut self.stop] {
            if entries.len() > MAX_HOOKS_PER_EVENT {
                return Err(format!("Each event can have up to {MAX_HOOKS_PER_EVENT} hooks."));
            }
            for hook in entries {
                if hook.command.trim().is_empty() || hook.command.len() > 16 * 1024 || hook.command.contains('\0') {
                    return Err("Hook commands must contain 1 to 16 KiB of valid text.".into());
                }
                if hook.matcher.as_deref().is_some_and(|m| m != "*" && (m.len() > 512
                    || m.split('|').any(|name| name.is_empty()
                        || !name.bytes().all(|ch| ch.is_ascii_alphanumeric() || ch == b'_'))))
                {
                    return Err("A hook matcher must be * or exact tool names separated by |.".into());
                }
                hook.timeout_ms = hook.timeout_ms.clamp(500, 30_000);
            }
        }
        Ok(())
    }
}

#[derive(Deserialize)]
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

#[derive(Serialize)]
#[serde(rename_all = "PascalCase")]
struct HooksConfigView {
    pre_tool_use: Vec<HookView>,
    post_tool_use: Vec<HookView>,
    stop: Vec<HookView>,
}

impl HooksConfigView {
    fn new(config: &Config, source: &str) -> Self {
        let view = |event| config.event(event).iter().enumerate().map(|(index, hook)| HookView {
            matcher: hook.matcher.clone(), command_label: label(source, index), timeout_ms: hook.timeout_ms,
        }).collect();
        Self { pre_tool_use: view(Event::PreToolUse), post_tool_use: view(Event::PostToolUse), stop: view(Event::Stop) }
    }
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

/// Global hooks are the owner's own file; project hooks load only from owner-approved text.
fn load_pair(global: &Path, project: Result<ProjectConfig, String>) -> ([Config; 2], Vec<String>) {
    let mut errors = Vec::new();
    let mut read = |text: Result<Option<String>, String>, name: &str| text
        .and_then(|text| text.as_deref().map(parse).transpose()).map(Option::unwrap_or_default)
        .unwrap_or_else(|error| {
            errors.push(format!("{name} hooks.json — {error}"));
            Config { invalid: true, ..Config::default() }
        });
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
            global: HooksConfigView::new(&global, "Global"), project: HooksConfigView::new(&project, "Project") })
    }).await.map_err(|_| "Could not check hook configuration.")?
}

#[derive(Clone)]
pub(crate) struct Scope {
    pub(crate) project: String,
    pub(crate) root: PathBuf,
    pub(crate) chat: String,
    pub(crate) mode: Permission,
}

impl Scope {
    fn payload(&self, event: Event, tool: Option<&str>, args: Option<&Value>) -> Vec<u8> {
        let workspace_name = self.root.file_name().and_then(|s| s.to_str()).unwrap_or("workspace");
        let mut value = json!({ "event": event, "workspace_name": workspace_name, "chat": self.chat, "mode": self.mode });
        if let Some(tool) = tool { value["tool"] = json!(tool); }
        if matches!(event, Event::PostToolUse) { value["ok"] = json!(true); }
        if let Some(args) = args.and_then(Value::as_object) {
            let scrub = shell::private_output(&self.root);
            let mut safe = serde_json::Map::new();
            for (key, value) in args.iter().take(32) {
                if key.len() > 64 || !key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') { continue; }
                let string = value.as_str().filter(|text| text.len() <= 4 * 1024);
                let filtered = match key.as_str() {
                    "path" | "cwd" | "dir" => string.filter(|text| tools::check_rel(Path::new(text), false).is_ok())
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

struct HookOutput {
    ran: bool,
    feedback: String,
}

async fn execute(
    configs: &[Config; 2], scope: &Scope, event: Event, tool: Option<&str>, args: Option<&Value>,
    deadline: Instant,
) -> Result<HookOutput, String> {
    if matches!(event, Event::PreToolUse) && configs.iter().any(|config| config.invalid) {
        return Err("A hook configuration could not be loaded. Check Settings, Instructions.".into());
    }
    let mut result = HookOutput { ran: false, feedback: String::new() };
    for (config, source) in configs.iter().zip(["Global", "Project"]) {
        for (index, hook) in config.event(event).iter().enumerate().filter(|(_, hook)| hook.matches(tool)) {
            result.ran = true;
            let started = Instant::now();
            let end = deadline.min(started + Duration::from_millis(hook.timeout_ms));
            let output = shell::capture_script(&hook.command, &scope.root, scope.payload(event, tool, args), end, OUTPUT_LIMIT).await;
            let (status, output) = match output {
                Ok(output) => {
                    let mut text = if output.stderr.trim().is_empty() { output.stdout } else { output.stderr };
                    if output.truncated { text.push_str("\n[Hook output truncated.]"); }
                    let status = match output.exit_code {
                        None => "timeout", Some(0) => "ok", Some(2) => "blocked", Some(_) => "error",
                    };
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
                    "chat": scope.chat, "event": event, "tool": tool, "command_label": label(source, index),
                    "status": status, "duration_ms": started.elapsed().as_millis() as u64,
                    "output_preview": prefix(&output, 512),
                }));
            }
            match (event, status) {
                (Event::PreToolUse, "blocked") => return Err(format!("Blocked by PreToolUse hook: {}", prefix(output.trim(), FEEDBACK_LIMIT))),
                (Event::PreToolUse, "timeout") => return Err("PreToolUse hook timed out.".into()),
                (Event::PreToolUse, "error") => return Err("PreToolUse hook failed. The tool was blocked.".into()),
                (Event::PostToolUse, "blocked") => {
                    let text = format!("[PostToolUse hook feedback]\n{}\n", output.trim());
                    let left = FEEDBACK_LIMIT.saturating_sub(result.feedback.len());
                    result.feedback.push_str(prefix(&text, left));
                }
                _ => {}
            }
            if !matches!(event, Event::PreToolUse) && Instant::now() >= deadline { return Ok(result); }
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
    if crate::chat::app().is_none() { return Ok(()); }
    execute(&configured(scope).await?, scope, Event::PreToolUse, Some(tool), Some(args), deadline).await?;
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
    if crate::chat::app().is_none() { return; }
    let Ok(config) = configured(scope).await else { return };
    let Ok(result) = execute(&config, scope, Event::PostToolUse, Some(tool), Some(args), deadline).await else { return };
    if result.ran && matches!(tool, "write_file" | "edit_file") {
        let path = args["path"].as_str().and_then(|path| tools::resolve_at(&scope.root, Path::new(path), true).ok());
        if let Some(path) = path { tools::forget_file_version(&path); }
        if let Ok((_, workspace)) = store::workspace(&scope.project, Some(&scope.chat)) {
            if crate::checks::invalidate_workspace(&scope.project, workspace.as_deref()).is_err() {
                crate::log::add("hooks: could not invalidate saved check results".into());
            }
        }
    }
    feedback(value, result.feedback);
}

static STOPPING: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| Mutex::new(HashSet::new()));

struct StopGuard(String);

impl StopGuard {
    fn claim(chat: &str) -> Option<Self> {
        STOPPING.lock().unwrap().insert(chat.to_owned()).then(|| Self(chat.to_owned()))
    }
}

impl Drop for StopGuard {
    fn drop(&mut self) {
        STOPPING.lock().unwrap().remove(&self.0);
    }
}

pub(crate) fn stop(scope: Scope) {
    if crate::chat::app().is_none() { return; }
    let Some(guard) = StopGuard::claim(&scope.chat) else { return };
    tauri::async_runtime::spawn(async move {
        let _guard = guard;
        let deadline = Instant::now() + Duration::from_secs(30);
        if let Ok(config) = configured(&scope).await {
            let _ = execute(&config, &scope, Event::Stop, None, None, deadline).await;
        }
    });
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
            instructions_enabled: true, context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, approved_configs: Default::default(), plain: false };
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
            instructions_enabled: true, context_folders: vec![], permission_rules: vec![], known_programs: vec![], main_chat: None, goal: None, approved_configs: Default::default(), plain: false };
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
        let payload = String::from_utf8(scope.payload(Event::PreToolUse, Some("write_file"), Some(&args))).unwrap();
        assert!(payload.contains("demo.txt") && payload.contains("full_access"));
        assert!(!payload.contains("sensitive edit text") && !payload.contains("\"private\""));
        let configs = [Config { pre_tool_use: vec![hook], ..Default::default() }, Config::default()];
        let error = execute(&configs, &scope, Event::PreToolUse, Some("write_file"), Some(&args), due()).await.err().unwrap();
        assert_eq!(error, "Blocked by PreToolUse hook: hook-denied");
        let [mut config, empty] = configs;
        hook = config.pre_tool_use.pop().unwrap();
        config.post_tool_use.push(hook);
        let output = execute(&[config, empty], &scope, Event::PostToolUse, Some("write_file"), Some(&args), due()).await.unwrap();
        let mut value = json!({"ok": true});
        feedback(&mut value, output.feedback);
        assert_eq!(value["ok"], true);
        assert!(value["hook_feedback"].as_str().unwrap().contains("[PostToolUse hook feedback]\nhook-denied"));
        let command = if cfg!(windows) { "Start-Sleep -Seconds 15" } else { "sleep 15" };
        let configs = [Config { pre_tool_use: vec![Hook { command: command.into(), matcher: None, timeout_ms: 500 }],
            ..Default::default() }, Config::default()];
        let error = execute(&configs, &scope, Event::PreToolUse, Some("write_file"), None, due()).await.err().unwrap();
        assert_eq!(error, "PreToolUse hook timed out.");
        let configs = [Config { pre_tool_use: vec![Hook { command: "exit 1".into(), matcher: None, timeout_ms: 5000 }],
            ..Default::default() }, Config::default()];
        let error = execute(&configs, &scope, Event::PreToolUse, Some("write_file"), None, due()).await.err().unwrap();
        assert_eq!(error, "PreToolUse hook failed. The tool was blocked.");
        let global = fixture.path().join("invalid-hooks.json");
        fs::write(&global, "{").unwrap();
        let (configs, errors) = load_pair(&global, Ok(ProjectConfig::Off));
        assert_eq!(errors.len(), 1);
        let error = execute(&configs, &scope, Event::PreToolUse, Some("write_file"), None, due()).await.err().unwrap();
        assert!(error.contains("could not be loaded"));
    }

    #[test]
    fn stop_hooks_do_not_overlap_for_the_same_chat() {
        let first = StopGuard::claim("stop-fixture").unwrap();
        assert!(StopGuard::claim("stop-fixture").is_none());
        assert!(StopGuard::claim("other-stop-fixture").is_some());
        drop(first);
        assert!(StopGuard::claim("stop-fixture").is_some());
    }
}

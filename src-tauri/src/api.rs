//! Commands the app's own UI calls (main window only; Gemini's page has no IPC).
use crate::{connect, store};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Webview};
use tauri_plugin_opener::OpenerExt;

/// Harness² is the Progravity team's own tool for improving Progravity, not a user feature
/// (owner, 2026-12-13): the app shows and runs it only when started with PROGRAVITY_DEVELOPER=1.
pub(crate) fn developer() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(test) || *ON.get_or_init(|| std::env::var("PROGRAVITY_DEVELOPER").is_ok_and(|v| v == "1"))
}

pub(crate) fn developer_only() -> Result<(), String> {
    if developer() { Ok(()) } else { Err("Harness² is a developer tool. Start Progravity with PROGRAVITY_DEVELOPER=1 to use it.".into()) }
}

/// Delete every chat in the active Gemini account (Gemini's history, not Progravity's chats).
/// Developer mode only: no button; the team uses it to empty a test account (owner 2026-12-15).
#[tauri::command]
pub async fn gemini_chats_delete_all(app: AppHandle, webview: Webview) -> Result<usize, String> {
    crate::attach::main_only(&webview)?;
    if !developer() { return Err("Start Progravity with PROGRAVITY_DEVELOPER=1 to delete every Gemini chat.".into()); }
    crate::gemini::hollow::delete_all_chats(&app).await
}

/// Everything the sidebar needs on start.
#[tauri::command]
pub fn state_get(app: AppHandle) -> Value {
    let relay = crate::relay::current(&app);
    json!({ "projects": store::projects(), "chats": store::chat_list(), "connection": connect::current(),
            "relay": relay.relay, "relayNotice": relay.relay_notice, "tokenKept": relay.token_kept,
            "developer": developer() })
}

#[tauri::command]
pub fn chat_get(id: String) -> Result<Value, String> {
    let mut chat = store::owner_chat(&id).ok_or("That chat no longer exists.")?;
    for event in chat.messages.iter_mut().flat_map(|m| &mut m.tools) {
        crate::tools::check_plan_event(event);
        crate::research::expose(event);
    }
    // Internal hollow-origin continuation state stays strictly on disk and never reaches the UI.
    chat.hollow_token = None;
    chat.hollow_reply_id = None;
    chat.hollow_turn_index = 0;
    let unread = chat.unread();
    for m in chat.messages.iter_mut().filter(|m| m.format < crate::gemini::blocks::FORMAT) {
        crate::gemini::blocks::upgrade(&mut m.blocks);
        if let Some(segments) = m.segments.as_mut() { crate::gemini::blocks::upgrade(segments); }
    }
    let mut chat = json!(chat);
    chat["unread"] = json!(unread);
    crate::chat::interaction::expose_step(&mut chat["input"]);
    Ok(chat)
}

/// The main window reports the chat it shows (null: none, as on the Settings page). It counts as
/// seen while the window has focus; the window's focus event marks it seen otherwise
/// (`seen_on_focus`), so the order of the two events does not matter.
#[tauri::command]
pub fn chat_seen(app: AppHandle, webview: Webview, chat: Option<String>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let Some(id) = chat else {
        crate::notifications::set_viewed_chat(None);
        return Ok(());
    };
    if store::owner_chat(&id).is_none() { return Err("That chat no longer exists.".into()); }
    crate::notifications::set_viewed_chat(Some(id.clone()));
    if crate::notifications::main_focused() { seen_on_focus(&app); }
    Ok(())
}

/// The main window has focus: the chat it shows is seen.
pub fn seen_on_focus(app: &AppHandle) {
    let Some(id) = crate::notifications::viewed() else { return };
    match store::mark_seen(&id) {
        Ok(Some(summary)) => { let _ = app.emit("chat-organized", summary); }
        Ok(None) => {}
        Err(e) => crate::log::add(format!("unread: {e}")),
    }
}

#[tauri::command]
pub fn chat_search(webview: Webview, query: String) -> Result<Vec<Value>, String> {
    crate::attach::main_only(&webview)?;
    Ok(store::chat_summaries(Some(&query)))
}

fn organize(app: &AppHandle, summary: Value) -> Value {
    let _ = app.emit("chat-organized", &summary);
    crate::chat::interaction::queue_changed(app);
    crate::chat::attention_changed(app);
    summary
}

#[tauri::command]
pub fn chat_rename(app: AppHandle, webview: Webview, id: String, title: String) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    store::organize_chat(&id, |chat| chat.rename(&title)).map(|summary| organize(&app, summary))
}

#[tauri::command]
pub fn chat_pin(app: AppHandle, webview: Webview, id: String, pinned: bool) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    store::organize_chat(&id, |chat| { chat.pinned = pinned; Ok(()) }).map(|summary| organize(&app, summary))
}

/// Keep Paused on the start-up list of interrupted chats: each reply stays as it is and is not listed again.
#[tauri::command]
pub fn chat_keep_paused(app: AppHandle, webview: Webview, ids: Vec<String>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if ids.len() > 1000 { return Err("Too many chats at once.".into()); }
    for id in ids {
        let summary = store::organize_chat(&id, |chat| chat.keep_paused())?;
        organize(&app, summary);
    }
    Ok(())
}

#[tauri::command]
pub fn chat_archive(app: AppHandle, webview: Webview, id: String, archived: bool) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    crate::chat::organize_archive(&id, archived).map(|summary| organize(&app, summary))
}

#[tauri::command]
pub fn chat_move(app: AppHandle, webview: Webview, id: String, project: String) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    let _git = crate::git::mutation()?;
    let _files = crate::tools::FILES.try_lock().map_err(|_| "Wait for file operations to finish before moving the chat.")?;
    crate::chat::move_chat(&id, &project).map(|summary| organize(&app, summary))
}

/// How full the chat's Gemini conversation is: `{tokens, window, estimated}` (tokens.rs).
#[tauri::command]
pub async fn chat_context(id: String) -> Result<Value, String> {
    if store::chat_harness(&id).is_some() { return Err("That chat no longer exists.".into()); }
    let (tokens, estimated) = store::context_share(&id).ok_or("That chat no longer exists.")?;
    tauri::async_runtime::spawn_blocking(move || crate::tokens::chat(tokens, estimated)).await.map_err(|e| e.to_string())
}

#[tauri::command]
pub async fn chat_delete(app: AppHandle, webview: Webview, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let _git = crate::git::mutation()?;
    if store::chat_harness(&id).is_some() { return Err("Harness runs manage their own chats.".into()); }
    let saved = store::inspect_chats(|chats, _| chats.iter().find(|c| c.id == id)
        .map(|c| (c.project.clone(), c.worktree.clone())));
    let Some((project, worktree)) = saved else { return Ok(()) };
    let _idle = crate::chat::reserve_workspace(&project, Some(&id))?;
    if project == store::PLAIN { crate::terminal::close_for_removal(&project, Some(&id))?; }
    let chat = worktree.map(|worktree| (id.clone(), worktree)).into_iter().collect();
    let checkouts = crate::git::prepare_chat_deletion(&project, chat).await?;
    let conversations = store::conversations(|c| c.id == id || c.parent.as_deref() == Some(id.as_str()));
    let dropped = crate::notebooks::forget(&app, conversations, &[], || store::delete_chat(&id))?;
    crate::notebooks::kick(&app);
    crate::chat::interaction::withdrawn(&app, &dropped);
    crate::agents::forget(|job| job.parent == id);
    crate::git::cleanup_deleted_chats(&project, checkouts).await;
    crate::chat::interaction::queue_changed(&app);
    crate::chat::attention_changed(&app);
    tauri::async_runtime::spawn_blocking(crate::vision::preview::sweep);
    tauri::async_runtime::spawn_blocking(crate::tools::checkpoints::sweep);
    Ok(())
}

/// Add the folder chosen in the app's picker.
#[tauri::command]
pub async fn project_add(webview: tauri::Webview, path: String) -> Result<store::Project, String> {
    crate::attach::main_only(&webview)?;
    let root = std::fs::canonicalize(&path).map_err(|_| "This folder could not be opened.")?;
    if !root.is_dir() {
        return Err("Choose a folder for the project.".into());
    }
    crate::tools::check_project_root(&root)?;
    let home = std::env::var_os("USERPROFILE").and_then(|h| std::fs::canonicalize(h).ok());
    if too_wide(&root, home.as_deref()) {
        return Err("Choose a project folder, not a whole drive or your user folder: Gemini could then read everything in it.".into());
    }
    Ok(store::add_project(crate::browse::display_path(&root)))
}

/// A drive root or the user folder holds far more than a project, credentials included
/// (security review 2026-12-13). Folders inside them are fine.
fn too_wide(root: &std::path::Path, home: Option<&std::path::Path>) -> bool {
    root.parent().is_none() || home == Some(root)
}

#[test]
fn a_drive_root_or_the_user_folder_is_too_wide_for_a_project() {
    use std::path::Path;
    let home = Path::new(r"C:\Users\someone");
    assert!(too_wide(Path::new(r"C:\"), Some(home)));
    assert!(too_wide(Path::new(r"\\?\D:\"), Some(home)));
    assert!(too_wide(home, Some(home)));
    assert!(!too_wide(&home.join("code").join("app"), Some(home)));
    assert!(!too_wide(Path::new(r"D:\work"), None));
}

/// Forget a project and its chats and clean up their managed Git worktrees.
#[tauri::command]
pub async fn project_remove(app: AppHandle, webview: Webview, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    #[cfg(windows)]
    let (harness, results) = crate::harness::reserve_project_removal(&id).await?;
    let _work = crate::update::project_work()?;
    let _git = crate::git::mutation()?;
    let _idle = crate::chat::reserve_workspace(&id, None)?;
    if id == store::PLAIN { return Err("Delete chats without a project one by one.".into()); }
    crate::terminal::close_for_removal(&id, None)?;
    let chats = store::inspect_chats(|chats, _| chats.iter()
        .filter(|c| c.project == id && c.harness_run.is_none())
        .filter_map(|c| c.worktree.clone().map(|worktree| (c.id.clone(), worktree))).collect());
    let checkouts = crate::git::prepare_chat_deletion(&id, chats).await?;
    crate::checks::forget_project(&id)?;
    let conversations = store::conversations(|c| c.project == id);
    let dropped = crate::notebooks::forget(&app, conversations, std::slice::from_ref(&id), || store::remove_project(&id, || {
        #[cfg(windows)]
        {
            crate::harness::remove_results(results);
            drop(harness);
        }
    }))?;
    crate::notebooks::kick(&app);
    crate::chat::interaction::withdrawn(&app, &dropped);
    if crate::actions::forget_project(&id).is_err() {
        crate::log::add("actions: could not remove saved actions for a removed project".into());
    }
    crate::agents::forget(|job| job.project == id);
    crate::git::cleanup_deleted_chats(&id, checkouts).await;
    crate::chat::interaction::queue_changed(&app);
    crate::chat::attention_changed(&app);
    tauri::async_runtime::spawn_blocking(crate::vision::preview::sweep);
    tauri::async_runtime::spawn_blocking(crate::tools::checkpoints::sweep);
    Ok(())
}

/// Show a project's folder in File Explorer. Only a known project's folder, never a path from the UI.
#[tauri::command]
pub fn project_open(app: AppHandle, webview: Webview, id: String, chat: Option<String>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let root = crate::files::workspace_root(&id, chat.as_deref())?;
    app.opener().open_path(crate::browse::display_path(&root), None::<&str>).map_err(|e| e.to_string())
}

#[tauri::command]
pub fn project_context_folder_add(webview: Webview, project: String, path: String) -> Result<store::Project, String> {
    crate::attach::main_only(&webview)?;
    store::add_context_folder(&project, std::path::Path::new(&path))
}

#[tauri::command]
pub fn project_context_folder_remove(webview: Webview, project: String, id: String) -> Result<store::Project, String> {
    crate::attach::main_only(&webview)?;
    store::remove_context_folder(&project, &id)
}

#[tauri::command]
pub fn project_context_folder_open(app: AppHandle, webview: Webview, project: String, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let folder = store::project_context_folders(&project).into_iter().find(|folder| folder.id == id)
        .ok_or("That context folder is no longer attached.")?;
    let root = crate::files::saved_context_folder_root(&folder.path)?;
    app.opener().open_path(crate::browse::display_path(&root), None::<&str>).map_err(|e| e.to_string())
}

/// Show Progravity's own data folder (%USERPROFILE%\.progravity) in File Explorer.
#[tauri::command]
pub fn data_folder_open(app: AppHandle, webview: Webview) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let dir = store::data_dir()?;
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    app.opener().open_path(dir.to_string_lossy().into_owned(), None::<&str>).map_err(|e| e.to_string())
}

/// Open a link from Gemini's answer in the system browser (http and https only).
#[tauri::command]
pub fn open_link(app: AppHandle, url: String) -> Result<(), String> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err("Only web links can be opened.".into());
    }
    app.opener().open_url(url, None::<&str>).map_err(|e| e.to_string())
}

/// Settings the core needs before any window opens, in settings.json beside chats.json.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Graphics-card drawing for the app and Gemini's page. Off by default: it cost about 190 MB
    /// (commit), and in software the app still draws at 60 frames a second (measured 2026-12-01).
    pub hardware_acceleration: bool,
    /// How many subagents may run at once (1 to `MAX_SUBAGENTS`). Each runs on its own Gemini page with its own
    /// custom-app entry (ADR 0006), linked on first use.
    pub subagents: u8,
    #[serde(deserialize_with = "notification_settings")]
    pub notifications: Notifications,
    pub keep_awake: bool,
    /// Start a fresh Gemini conversation at this upper token estimate. None turns it off.
    pub compact_at: Option<u32>,
    pub compact_snapshot: bool,
    pub auto_switch_account: bool,
    pub update_check: bool,
    pub close_to_tray: bool,
    pub tray_note_shown: bool,
    /// Whether the user acknowledged the first-run data & risk notice (R7).
    pub privacy_accepted: bool,
    /// The first-run choice between the stable address and the quick tunnel is made (owner,
    /// 2026-12-14: privacy, then Cloudflare, then sign-in). Settings saved before 1.0.2 had no
    /// such step, so a missing value counts as made.
    #[serde(default = "made")]
    pub connection_chosen: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permission_rules: Vec<crate::permissions::PermissionRule>,
    #[serde(default)]
    pub local_bridge_enabled: bool,
    #[serde(default)]
    pub local_bridge_allow_full_access: bool,
    #[serde(default = "harness_window_default")]
    pub harness_window: u8,
    #[serde(default = "harness_weekly_default")]
    pub harness_weekly: u8,
    /// The model and thinking level of every Harness² chat, matched by name against Gemini's live
    /// menu (owner, 2026-12-19: Helium High for every role). A run records them when it starts.
    #[serde(default = "harness_model_default")]
    pub harness_model: String,
    #[serde(default = "harness_level_default")]
    pub harness_level: String,
    /// Keep Progravity's chats in Gemini notebooks, one per project (notebooks.rs). On by default
    /// (owner, 2026-12-19).
    pub notebooks: bool,
}

fn made() -> bool { true }
fn harness_window_default() -> u8 { 90 }
fn harness_weekly_default() -> u8 { 95 }
fn harness_model_default() -> String { "Helium".into() }
fn harness_level_default() -> String { "High".into() }

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyNotifications {
    Never,
    #[default]
    Background,
    Always,
}

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Notifications {
    pub replies: ReplyNotifications,
    pub approvals: bool,
    pub questions: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self { replies: ReplyNotifications::Background, approvals: true, questions: true }
    }
}

fn notification_settings<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Notifications, D::Error> {
    #[derive(serde::Deserialize)]
    #[serde(untagged)]
    enum Saved { Choices(Notifications), Legacy(bool) }

    use serde::Deserialize;
    Ok(match Saved::deserialize(deserializer)? {
        Saved::Choices(settings) => settings,
        Saved::Legacy(true) => Notifications::default(),
        Saved::Legacy(false) => Notifications { replies: ReplyNotifications::Never, approvals: false, questions: false },
    })
}

impl Default for Settings {
    fn default() -> Self { Settings { hardware_acceleration: false, subagents: 1, notifications: Notifications::default(), keep_awake: true, compact_at: Some(400_000), compact_snapshot: true, auto_switch_account: false, update_check: true, close_to_tray: true, tray_note_shown: false, privacy_accepted: false, connection_chosen: false, permission_rules: Vec::new(), local_bridge_enabled: false, local_bridge_allow_full_access: false, harness_window: harness_window_default(), harness_weekly: harness_weekly_default(), harness_model: harness_model_default(), harness_level: harness_level_default(), notebooks: true } }
}

/// The most subagents at once: one per extra relay entry (`gemini::PAGES` is the main page and three
/// more). Owner, 2026-12-06, kept 2 because a third parallel `start_agent` hung in Gemini's consent
/// card under the page engine; under the hollow engine three started in one step ran at once and
/// answered right (release build, 2026-12-12), so the owner's "fix and extend it" raised it to 3.
pub const MAX_SUBAGENTS: u8 = 3;

/// Subagents at once, as saved (1 to `MAX_SUBAGENTS`).
pub fn subagents() -> usize {
    usize::from(settings().subagents.clamp(1, MAX_SUBAGENTS))
}

fn settings_path() -> Result<std::path::PathBuf, String> {
    crate::store::data_dir().map(|d| d.join("settings.json"))
}

static SETTINGS: std::sync::Mutex<Option<Settings>> = std::sync::Mutex::new(None);
/// Signalled after every saved settings change.
static SAVED: tokio::sync::Notify = tokio::sync::Notify::const_new();

/// Until the first run's steps are done: the privacy notice accepted, and the stable address set up
/// (`relay_ready`) or the quick tunnel chosen. Nothing reaches Gemini or a tunnel before that.
pub async fn first_run_done(relay_ready: impl Fn() -> bool, relay_changes: &mut tokio::sync::watch::Receiver<()>) {
    loop {
        // Enabled before reading, so a save between the read and the wait still wakes it.
        let saved = SAVED.notified();
        tokio::pin!(saved);
        saved.as_mut().enable();
        let s = settings();
        if s.privacy_accepted && (s.connection_chosen || relay_ready()) { return; }
        tokio::select! {
            () = saved => {}
            _ = relay_changes.changed() => {}
        }
    }
}

pub fn load_settings() -> Result<(), String> {
    *SETTINGS.lock().unwrap() = Some(
        store::load_critical(&settings_path()?, |_| true)?.map(|mut s: Settings| {
            // A choice saved under the old limit of 3 stays valid for the next save.
            s.subagents = s.subagents.clamp(1, MAX_SUBAGENTS);
            s
        }).unwrap_or_default(),
    );
    Ok(())
}

/// Settings are validated on startup and published only after a successful save.
pub fn settings() -> Settings {
    loaded_settings().unwrap_or_default()
}

pub fn loaded_settings() -> Option<Settings> {
    SETTINGS.lock().unwrap().clone()
}

pub(crate) fn global_permission_rules() -> Vec<crate::permissions::PermissionRule> {
    SETTINGS.lock().unwrap().as_ref().map(|settings| settings.permission_rules.clone()).unwrap_or_default()
}

#[cfg(windows)]
pub(crate) fn bridge_settings() -> (bool, bool) {
    SETTINGS.lock().unwrap().as_ref().map_or((false, false), |s| (s.local_bridge_enabled, s.local_bridge_allow_full_access))
}

#[cfg(windows)]
pub(crate) fn save_bridge_settings(enabled: bool, allow_full_access: bool) -> Result<(), String> {
    let mut current = SETTINGS.lock().unwrap();
    let mut next = current.clone().ok_or("Settings have not loaded.")?;
    next.local_bridge_enabled = enabled;
    next.local_bridge_allow_full_access = allow_full_access;
    store::save_critical(&settings_path()?, &next, |_| true)?;
    *current = Some(next);
    Ok(())
}

pub(crate) fn update_global_rules(
    update: impl FnOnce(&mut Vec<crate::permissions::PermissionRule>) -> Result<bool, String>,
) -> Result<(), String> {
    let mut current = SETTINGS.lock().unwrap();
    let mut next = current.clone().ok_or("Settings have not loaded.")?;
    if update(&mut next.permission_rules)? {
        store::save_critical(&settings_path()?, &next, |_| true)?;
        *current = Some(next);
    }
    Ok(())
}

/// Claim the one-time notice before handing it to Windows.
pub fn claim_tray_note() -> Result<bool, String> {
    let mut current = SETTINGS.lock().unwrap();
    let current = current.as_mut().ok_or("Settings have not loaded.")?;
    claim_tray_note_in(current, &settings_path()?)
}

fn claim_tray_note_in(current: &mut Settings, path: &std::path::Path) -> Result<bool, String> {
    if current.tray_note_shown { return Ok(false); }
    let mut next = current.clone();
    next.tray_note_shown = true;
    store::save_critical_with_backup(path, &next, |_| true, true)?;
    *current = next;
    Ok(true)
}

#[test]
fn tray_note_is_claimed_only_after_saving() {
    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("settings.json");
    let mut settings = Settings::default();
    std::fs::create_dir(&path).unwrap();
    assert!(claim_tray_note_in(&mut settings, &path).is_err());
    assert!(!settings.tray_note_shown);

    std::fs::remove_dir(&path).unwrap();
    assert!(claim_tray_note_in(&mut settings, &path).unwrap());
    let mut reloaded: Settings = store::load_critical(&path, |_| true).unwrap().unwrap();
    assert!(reloaded.tray_note_shown);
    assert!(!claim_tray_note_in(&mut reloaded, &path).unwrap());
}

#[test]
fn the_connection_choice_is_made_for_older_settings_and_pending_on_a_first_run() {
    let legacy: Settings = serde_json::from_str(r#"{"privacyAccepted":true}"#).unwrap();
    assert!(legacy.connection_chosen);
    assert!(!Settings::default().connection_chosen);
    let fresh: Settings = serde_json::from_value(serde_json::to_value(Settings::default()).unwrap()).unwrap();
    assert!(!fresh.connection_chosen);
}

#[test]
fn privacy_accepted_defaults_false_and_round_trips() {
    let legacy: Settings = serde_json::from_str(r#"{"closeToTray":true}"#).unwrap();
    assert!(!legacy.privacy_accepted);

    let dir = crate::test_dir::test_dir();
    let path = dir.path().join("settings.json");
    let mut next = legacy;
    next.privacy_accepted = true;
    store::save_critical(&path, &next, |_| true).unwrap();
    let reloaded: Settings = store::load_critical(&path, |_| true).unwrap().unwrap();
    assert!(reloaded.privacy_accepted);
    assert!(reloaded.close_to_tray);
}

/// Saved settings, and whether this run draws with the graphics card (that changes on restart).
#[tauri::command]
pub fn settings_get() -> Value {
    json!({ "settings": settings(), "gpuNow": crate::gemini::gpu_on(), "subagentsAvailable": crate::agents::enabled() })
}

#[tauri::command]
pub fn settings_set(app: AppHandle, mut settings: Settings) -> Result<(), String> {
    if !(1..=MAX_SUBAGENTS).contains(&settings.subagents) { return Err(format!("Subagents at once must be 1 to {MAX_SUBAGENTS}.")); }
    if !(1..=100).contains(&settings.harness_window) || !(1..=100).contains(&settings.harness_weekly) {
        return Err("Harness usage limits must be between 1 and 100 percent.".into());
    }
    for name in [&settings.harness_model, &settings.harness_level] {
        if name.trim().is_empty() || name.len() > 64 || name.chars().any(char::is_control) {
            return Err("Choose a Gemini model and level for harness runs.".into());
        }
    }
    if settings.compact_at.is_some_and(|n| !(50_000..=900_000).contains(&n)) {
        return Err("Context handoff must be off or between 50,000 and 900,000 tokens.".into());
    }
    let previous = self::settings();
    let notebooks_on = settings.notebooks && !previous.notebooks;
    let more_workers = settings.subagents > previous.subagents;
    {
        let mut current = SETTINGS.lock().unwrap();
        settings.tray_note_shown = current.as_ref().is_some_and(|saved| saved.tray_note_shown);
        settings.permission_rules = current.as_ref().map(|saved| saved.permission_rules.clone()).unwrap_or_default();
        (settings.local_bridge_enabled, settings.local_bridge_allow_full_access) = current.as_ref()
            .map_or((false, false), |saved| (saved.local_bridge_enabled, saved.local_bridge_allow_full_access));
        store::save_critical(&settings_path()?, &settings, |_| true)?;
        *current = Some(settings);
    }
    SAVED.notify_waiters();
    crate::awake::refresh(&app);
    if more_workers && connect::current() == "connected" {
        let count = subagents();
        tauri::Manager::state::<crate::server::Shared>(&app).lock().unwrap().prepare_workers(count);
    }
    if notebooks_on { crate::notebooks::kick(&app); }
    Ok(())
}

/// Restart the app, for settings that apply on start. Not while Gemini writes a reply. Through
/// the normal exit, which stops the tunnel (`restart()` on the main thread skips it). The new
/// instance waits for the exact browser process that owns the profile.
#[tauri::command]
pub async fn app_restart(app: AppHandle) -> Result<(), String> {
    let reservation = crate::chat::reserve_restart()?;
    #[cfg(windows)]
    crate::gemini::prepare_restart(&app).await.map_err(|e| format!("Could not prepare the browser restart: {e}"))?;
    // Keep new turns out until the process exits. A failed preparation releases the reservation.
    std::mem::forget(reservation);
    app.request_restart();
    Ok(())
}

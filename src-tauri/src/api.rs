//! Commands the app's own UI calls (main window only; Gemini's page has no IPC).
use crate::{connect, store};
use serde_json::{json, Value};
use tauri::{AppHandle, Emitter, Webview};
use tauri_plugin_opener::OpenerExt;

/// Started with PROGRAVITY_DEVELOPER=1, for the Progravity team's own tools.
pub(crate) fn developer() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    cfg!(test) || *ON.get_or_init(|| std::env::var("PROGRAVITY_DEVELOPER").is_ok_and(|v| v == "1"))
}

/// Harness² is the team's own tool for improving Progravity, not a user feature: the app shows and
/// runs it only in developer mode, and only in a build that has it.
pub(crate) fn harness() -> bool {
    cfg!(harness) && developer()
}

pub(crate) fn harness_only() -> Result<(), String> {
    if harness() { Ok(()) } else { Err("Harness² is a developer tool. Start a development build of Progravity with PROGRAVITY_DEVELOPER=1 to use it.".into()) }
}

/// Delete every chat in the active Gemini account (Gemini's history, not Progravity's chats).
/// Developer mode only: no button; the team uses it to empty a test account.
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
            "relay": relay.relay, "relayNotice": relay.relay_notice, "tokenKept": relay.token_kept, "signIn": relay.sign_in,
            "developer": harness(), "running": crate::chat::running_reply() })
}

/// Make a saved message ready for the UI: its steps checked, its blocks in today's format.
pub(crate) fn expose_message(m: &mut store::Message) {
    for event in &mut m.tools {
        crate::tools::check_plan_event(event);
        crate::research::expose(event);
    }
    m.knows.clear();
    crate::gemini::blocks::refresh(&mut m.blocks, m.format);
    if let Some(segments) = m.segments.as_mut() { crate::gemini::blocks::refresh(segments, m.format); }
}

#[tauri::command(async)]
pub fn chat_get(id: String) -> Result<Value, String> {
    if !store::is_owners(&id) { return Err("That chat no longer exists.".into()); }
    let mut chat = store::open_chat(&id)?;
    chat.messages.iter_mut().for_each(expose_message);
    // The app closed in the middle of this reply: its text so far is there, and is not the whole answer.
    for m in chat.messages.iter_mut().filter(|m| m.partial && m.error.is_none() && !crate::chat::reply_is_running(&m.id)) {
        m.error = Some("The app closed before Gemini finished this reply.".into());
    }
    for m in &mut chat.messages {
        if let Some(check) = m.auto_check.as_mut().filter(|c| c.state == crate::chat::autocheck::State::Running && !crate::chat::autocheck::runs(&m.id)) {
            (check.state, check.why) = (crate::chat::autocheck::State::Stopped, "the app closed while it ran".into());
        }
    }
    // Internal hollow-origin continuation state stays strictly on disk and never reaches the UI.
    chat.hollow_token = None;
    chat.hollow_reply_id = None;
    chat.hollow_turn_index = 0;
    chat.context_told = None;
    let unread = chat.unread();
    let input = chat.input.shown();
    chat.background.clear();
    let mut chat = json!(chat);
    chat["unread"] = json!(unread);
    chat["asks"] = json!(crate::chat::open_asks(&id));
    chat["wakes"] = crate::chat::wake::state(&id);
    chat["input"] = input;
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
    if !store::is_owners(&id) { return Err("That chat no longer exists.".into()); }
    crate::notifications::set_viewed_chat(Some(id.clone()));
    if crate::notifications::main_focused() { seen_on_focus(&app); }
    Ok(())
}

/// The main window has focus: the chat it shows is seen.
pub fn seen_on_focus(app: &AppHandle) {
    let Some(id) = crate::notifications::viewed().filter(|id| store::is_unread(id)) else { return };
    let app = app.clone();
    // The window's thread waits for no disk.
    tauri::async_runtime::spawn_blocking(move || match store::mark_seen(&id) {
        Ok(Some(summary)) => { let _ = app.emit("chat-organized", summary); }
        Ok(None) => {}
        Err(e) => crate::log::add(format!("unread: {e}")),
    });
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

#[tauri::command(async)]
pub fn chat_rename(app: AppHandle, webview: Webview, id: String, title: String) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    store::organize_chat(&id, |chat| chat.rename(&title)).map(|summary| organize(&app, summary))
}

#[tauri::command(async)]
pub fn chat_pin(app: AppHandle, webview: Webview, id: String, pinned: bool) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    store::organize_chat(&id, |chat| { chat.pinned = pinned; Ok(()) }).map(|summary| organize(&app, summary))
}

/// The mode the user picked for a chat that runs no reply of its own (`chat_set_permission` changes a
/// running one, and the chat with it).
#[tauri::command(async)]
pub fn chat_choose_permission(app: AppHandle, webview: Webview, chat: String, permission: crate::chat::Permission) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    crate::chat::choose_permission(&chat, permission).map(|summary| organize(&app, summary))
}

/// Keep Paused on the start-up list of interrupted chats: each reply stays as it is and is not listed again.
#[tauri::command(async)]
pub fn chat_keep_paused(app: AppHandle, webview: Webview, ids: Vec<String>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if ids.len() > 1000 { return Err("Too many chats at once.".into()); }
    for id in ids {
        let summary = store::organize_chat(&id, |chat| chat.keep_paused())?;
        organize(&app, summary);
    }
    Ok(())
}

#[tauri::command(async)]
pub fn chat_archive(app: AppHandle, webview: Webview, id: String, archived: bool) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    crate::chat::organize_archive(&id, archived).map(|summary| organize(&app, summary))
}

#[tauri::command(async)]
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

/// Delete a chat: in Gemini at once (notebooks.rs), here into the bin for 30 days (chat/bin.rs).
#[tauri::command]
pub async fn chat_delete(app: AppHandle, webview: Webview, id: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    let _work = crate::update::project_work()?;
    let _git = crate::git::mutation()?;
    if store::chat_harness(&id).is_some() { return Err("Harness runs manage their own chats.".into()); }
    let saved = store::inspect_chats(|chats, _| chats.iter().find(|c| c.id == id)
        .map(|c| (c.project.clone(), c.worktree.clone().filter(|w| c.parent.is_none() && !w.is_copy()))));
    let Some((project, worktree)) = saved else { return Ok(()) };
    let _idle = crate::chat::reserve_workspace(&project, Some(&id))?;
    if project == store::PLAIN { crate::terminal::close_for_removal(&project, Some(&id))?; }
    let chat = worktree.map(|worktree| (id.clone(), worktree)).into_iter().collect();
    let checkouts = crate::git::prepare_chat_deletion(&project, chat).await?;
    let copies = crate::agents::copy::leaving(|chat, parent, _| chat == id || parent == id).await?;
    let conversations = store::conversations(|c| c.id == id || c.parent.as_deref() == Some(id.as_str()));
    let dropped = crate::notebooks::forget(&app, conversations, &[], || store::bin_chat(&id))?;
    crate::notebooks::kick(&app);
    crate::chat::interaction::withdrawn(&app, &dropped);
    crate::agents::forget(|job| job.parent == id);
    crate::agents::copy::gone(copies).await;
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
    Ok(store::add_project(project_folder(&path)?))
}

/// A folder that may be a project, as the store keeps it. Also for one that comes back with a chat from
/// the bin or out of an export, so none gets in by a way with fewer checks.
pub(crate) fn project_folder(path: &str) -> Result<String, String> {
    let root = std::fs::canonicalize(path).map_err(|_| "This folder could not be opened.")?;
    if !root.is_dir() {
        return Err("Choose a folder for the project.".into());
    }
    crate::tools::check_project_root(&root)?;
    not_too_wide(&root, "project")?;
    Ok(crate::browse::display_path(&root))
}

/// Asked when a folder is added (`root` is canonical); one added earlier stays.
fn not_too_wide(root: &std::path::Path, kind: &str) -> Result<(), String> {
    let home = std::env::var_os("USERPROFILE").and_then(|h| std::fs::canonicalize(h).ok());
    if too_wide(root, home.as_deref()) {
        return Err(format!("Choose a {kind} folder, not a whole drive or your user folder: Gemini could then read everything in it."));
    }
    Ok(())
}

/// A drive root, the user folder or a folder that holds it (`C:\Users`) holds far more than a
/// project, credentials included (security review 2026-12-13). Folders inside them are fine.
fn too_wide(root: &std::path::Path, home: Option<&std::path::Path>) -> bool {
    root.parent().is_none() || home.is_some_and(|home| home.starts_with(root))
}

#[test]
fn a_drive_root_or_the_user_folder_is_too_wide_for_a_project() {
    use std::path::Path;
    let (drives, users, elsewhere) = if cfg!(windows) { (&[r"C:\", r"\\?\D:\"][..], r"C:\Users", r"D:\work") }
        else { (&["/"][..], "/home", "/srv/work") };
    let home = Path::new(users).join("someone");
    for drive in drives { assert!(too_wide(Path::new(drive), Some(&home)) && too_wide(Path::new(drive), None), "{drive}"); }
    assert!(too_wide(&home, Some(&home)));
    assert!(too_wide(Path::new(users), Some(&home)), "a folder that holds the user folder");
    assert!(!too_wide(&home.join("code").join("app"), Some(&home)));
    assert!(!too_wide(&Path::new(users).join("some"), Some(&home)), "a name that only starts the same");
    assert!(!too_wide(Path::new(elsewhere), Some(&home)) && !too_wide(Path::new(elsewhere), None));
}

#[test]
fn a_context_folder_follows_the_same_width_rule() {
    let home = std::fs::canonicalize(std::env::var_os("USERPROFILE").unwrap()).unwrap();
    for wide in [home.as_path(), home.parent().unwrap()] {
        assert!(not_too_wide(wide, "context").unwrap_err().starts_with("Choose a context folder, not a whole drive"));
    }
    not_too_wide(&home.join("docs"), "context").unwrap();
}

/// Forget a project, delete its chats as `chat_delete` does and clean up their managed Git worktrees.
/// Returns the chats that went to the bin, for Undo.
#[tauri::command]
pub async fn project_remove(app: AppHandle, webview: Webview, id: String) -> Result<Vec<String>, String> {
    crate::attach::main_only(&webview)?;
    let started = store::now();
    #[cfg(harness)]
    let (harness, results, left) = crate::harness::reserve_project_removal(&id, developer()).await?;
    let _work = crate::update::project_work()?;
    let _git = crate::git::mutation()?;
    let _idle = crate::chat::reserve_workspace(&id, None)?;
    if id == store::PLAIN { return Err("Delete chats without a project one by one.".into()); }
    crate::terminal::close_for_removal(&id, None)?;
    let chats = store::inspect_chats(|chats, _| chats.iter()
        .filter(|c| c.project == id && c.harness_run.is_none() && c.parent.is_none())
        .filter_map(|c| c.worktree.clone().filter(|w| !w.is_copy()).map(|worktree| (c.id.clone(), worktree))).collect());
    let checkouts = crate::git::prepare_chat_deletion(&id, chats).await?;
    let copies = crate::agents::copy::leaving(|_, _, project| project == id).await?;
    // Its folder is known only while the project is.
    crate::agents::copy::gone(copies).await;
    let conversations = store::conversations(|c| c.project == id);
    #[cfg(harness)]
    let conversations = [conversations, left].concat();
    let dropped = crate::notebooks::forget(&app, conversations, std::slice::from_ref(&id), || store::remove_project(&id, || {
        #[cfg(harness)]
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
    Ok(crate::chat::bin::of_project(&id, started))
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
    // A folder that cannot be opened gets its own answer below.
    if let Ok(root) = std::fs::canonicalize(&path) { not_too_wide(&root, "context")?; }
    store::add_context_folder(&project, std::path::Path::new(&path))
}

#[tauri::command]
pub fn project_context_folder_remove(webview: Webview, project: String, id: String) -> Result<store::Project, String> {
    crate::attach::main_only(&webview)?;
    store::remove_context_folder(&project, &id)
}

#[tauri::command]
pub fn project_context_folder_write(webview: Webview, project: String, id: String, write: bool) -> Result<store::Project, String> {
    crate::attach::main_only(&webview)?;
    store::set_context_folder_write(&project, &id, write)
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
    let parsed = url::Url::parse(&url).map_err(|_| "Only web links can be opened.")?;
    if !matches!(parsed.scheme(), "https" | "http") || parsed.host_str().is_none() {
        return Err("Only web links can be opened.".into());
    }
    app.opener().open_url(parsed.as_str(), None::<&str>).map_err(|e| e.to_string())
}

/// Settings the core needs before any window opens, in settings.json beside chats.json.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Graphics-card drawing for the app and Gemini's page. Off by default: it cost about 190 MB
    /// (commit), and in software the app still draws at 60 frames a second (measured 2026-12-01).
    pub hardware_acceleration: bool,
    /// How many subagents may run at once (1 to `MAX_SUBAGENTS`). Each runs on its own Gemini page with its own
    /// custom-app entry, linked on first use.
    pub subagents: u8,
    #[serde(deserialize_with = "notification_settings")]
    pub notifications: Notifications,
    pub keep_awake: bool,
    /// For how many minutes what still runs after a reply keeps the computer awake (awake.rs). None: until it ends.
    pub awake_after: Option<u32>,
    /// Start a fresh Gemini conversation at this upper token estimate. None turns it off.
    pub compact_at: Option<u32>,
    pub compact_snapshot: bool,
    pub auto_switch_account: bool,
    pub update_check: bool,
    pub close_to_tray: bool,
    pub tray_note_shown: bool,
    /// Whether the user acknowledged the first-run data & risk notice (R7).
    pub privacy_accepted: bool,
    /// The first-run choice between the stable address and the quick tunnel is made
    /// (the order is privacy, then Cloudflare, then sign-in). Settings saved before 1.0.2 had no
    /// such step, so a missing value counts as made.
    #[serde(default = "made")]
    pub connection_chosen: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[serde(deserialize_with = "crate::permissions::saved_rules")]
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
    /// menu (Helium High for every role by default). A run records them when it starts.
    #[serde(default = "harness_model_default")]
    pub harness_model: String,
    #[serde(default = "harness_level_default")]
    pub harness_level: String,
    /// Keep Progravity's chats in Gemini notebooks, one per project (notebooks.rs). On by default,
    /// so Gemini's own history stays tidy.
    pub notebooks: bool,
    /// Background work that ends sends the chat's next message by itself (chat/wake.rs).
    pub wake_chats: bool,
    /// A reply that Gemini's usage limit ended goes on by itself after the reset (chat/wake.rs).
    pub go_on_after_limit: bool,
    /// Subagents that change files at the same time each work in a copy of the project (agents/copy.rs).
    pub own_copies: bool,
    /// Gemini may search the other chats of a project and read one (chat/recall.rs).
    pub look_in_chats: bool,
    /// Gemini may offer a note for memory, which the user keeps or not (agent_files/memory.rs).
    pub suggest_notes: bool,
    /// A shortcut that works in every program opens a message box (ask.rs).
    pub ask_anywhere: bool,
    pub ask_shortcut: String,
    /// How Gemini answers in new chats (prompts.rs `styles`). None: without a style.
    pub answer_style: Option<String>,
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

// A word a newer version may have saved (`store::word_or`).
fn saved_replies<'de, D: serde::Deserializer<'de>>(d: D) -> Result<ReplyNotifications, D::Error> { store::word_or(d, ReplyNotifications::Background) }

#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Notifications {
    #[serde(deserialize_with = "saved_replies")]
    pub replies: ReplyNotifications,
    pub approvals: bool,
    pub questions: bool,
    /// The notice that Gemini finished shows how its answer starts.
    pub preview: bool,
}

impl Default for Notifications {
    fn default() -> Self {
        Self { replies: ReplyNotifications::Background, approvals: true, questions: true, preview: false }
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
        Saved::Legacy(false) => Notifications { replies: ReplyNotifications::Never, approvals: false, questions: false, preview: false },
    })
}

impl Default for Settings {
    fn default() -> Self { Settings { answer_style: None, hardware_acceleration: false, subagents: 1, notifications: Notifications::default(), keep_awake: true, awake_after: None, compact_at: Some(400_000), compact_snapshot: true, auto_switch_account: false, update_check: true, close_to_tray: true, tray_note_shown: false, privacy_accepted: false, connection_chosen: false, permission_rules: Vec::new(), local_bridge_enabled: false, local_bridge_allow_full_access: false, harness_window: harness_window_default(), harness_weekly: harness_weekly_default(), harness_model: harness_model_default(), harness_level: harness_level_default(), notebooks: true, wake_chats: true, go_on_after_limit: true, own_copies: true, look_in_chats: true, suggest_notes: true, ask_anywhere: true, ask_shortcut: crate::ask::DEFAULT.into() } }
}

/// The most subagents at once: one per extra relay entry (`gemini::PAGES` is the main page and three
/// more). It was 2 while a third parallel `start_agent` hung in Gemini's consent
/// card under the page engine; under the hollow engine three started in one step ran at once and
/// answered right (release build, 2026-12-12), which raised it to 3.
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

/// Tests only: other settings, until the guard drops.
#[cfg(test)]
pub(crate) fn test_settings<F: FnOnce(&mut Settings)>(change: F) -> impl Drop + use<F> {
    struct Restore(Option<Settings>);
    impl Drop for Restore {
        fn drop(&mut self) { *SETTINGS.lock().unwrap() = self.0.take(); }
    }
    let mut current = SETTINGS.lock().unwrap();
    let before = Restore(current.clone());
    change(current.get_or_insert_default());
    before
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

pub(crate) fn update_settings(change: impl FnOnce(&mut Settings)) -> Result<(), String> {
    let mut current = SETTINGS.lock().unwrap();
    let mut next = current.clone().ok_or("Settings have not loaded.")?;
    change(&mut next);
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
    if settings.awake_after.is_some_and(|minutes| minutes > 12 * 60) { return Err("The computer can stay awake for up to 12 hours after a reply.".into()); }
    let previous = self::settings();
    let notebooks_on = settings.notebooks && !previous.notebooks;
    let more_workers = settings.subagents > previous.subagents;
    let limit_off = previous.go_on_after_limit && !settings.go_on_after_limit;
    {
        let mut current = SETTINGS.lock().unwrap();
        settings.tray_note_shown = current.as_ref().is_some_and(|saved| saved.tray_note_shown);
        settings.permission_rules = current.as_ref().map(|saved| saved.permission_rules.clone()).unwrap_or_default();
        (settings.local_bridge_enabled, settings.local_bridge_allow_full_access) = current.as_ref()
            .map_or((false, false), |saved| (saved.local_bridge_enabled, saved.local_bridge_allow_full_access));
        // Only their own commands change the shortcut, which has to be free first (ask.rs), and the style.
        if let Some(saved) = current.as_ref() {
            (settings.ask_anywhere, settings.ask_shortcut, settings.answer_style) = (saved.ask_anywhere, saved.ask_shortcut.clone(), saved.answer_style.clone());
        }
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
    if limit_off { crate::chat::wake::limit_off(); }
    crate::chat::interaction::wake_queue();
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

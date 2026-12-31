#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![recursion_limit = "256"] // tools::list() is one json! literal

mod agent_files;
mod actions;
mod awake;
mod accounts;
mod agents;
mod api;
mod ask;
mod attach;
#[cfg(windows)]
mod bridge_proto;
#[cfg(windows)]
#[allow(dead_code)] // The console binary shares the client half of this module.
mod bridge_windows;
mod binding;
mod browse;
mod chat;
mod checks;
mod chrome;
mod connect;
#[cfg_attr(not(windows), allow(dead_code))] // Only the local bridge uses it, which needs Windows.
mod connected;
mod crash;
mod diagnostics;
#[cfg(debug_assertions)]
mod devbridge;
#[cfg(debug_assertions)]
mod experiment;
mod files;
mod gemini;
mod git;
mod hooks;
#[cfg(harness)]
mod harness;
/// Harness² runs need Windows (PSEC containers) and a build that has them (build.rs), so elsewhere
/// no run chat can work; one that asked for a tool would be refused, as a run chat with no readable
/// role is where they exist.
#[cfg(not(harness))]
mod harness {
    pub(crate) fn role_refusal(_chat: &str, _tool: &str) -> Option<&'static str> {
        Some("This app has no Harness² runs.")
    }
    pub(crate) const PROMPT_BESIDE_CHECKOUT: &str = "system-prompt.md";
}
mod log;
mod main_chat;
#[cfg(windows)]
mod local_bridge;
mod mcp_client;
mod notifications;
mod permissions;
mod portable;
mod prompt;
mod prompts;
mod quit;
mod relay;
mod server;
mod schedules;
mod script;
mod shell;
mod startup;
mod storage;
mod store;
mod terminal;
#[cfg(test)]
mod test_dir;
mod tokens;
mod tools;
mod tray;
mod tunnel;
mod type_errors;
mod update;
mod notebooks;
mod research;
mod vision;
mod web_fetch;
mod winhttp;
#[cfg(test)]
mod write_audit;

use std::{sync::Arc, time::Duration};
use startup::{Progress, Reason, Step};
use tauri::{AppHandle, Manager, WindowEvent};

// Tauri checks the invoke origin before dispatch. This gate covers every registered app command.
fn allows_app_command(label: &str, command: &str, initialized: bool) -> bool {
    match label {
        "main" if matches!(command, "startup_get" | "startup_quit" | "startup_restart" | "startup_without_file" | "data_folder_open" | "diagnostic_report") => true,
        "main" => initialized && !tray::allows(command) && !ask::allows(command),
        "tray" => initialized && tray::allows(command),
        "ask" => initialized && ask::allows(command),
        _ => false,
    }
}

#[test]
fn app_commands_are_scoped_to_the_local_ui_surface() {
    for command in ["state_get", "chat_get", "chat_delete", "chat_stop", "chat_set_permission", "relay_setup", "relay_sign_in", "startup_retry", "update_status", "update_check", "update_install"] {
        assert!(allows_app_command("main", command, true));
        for label in ["tray", "gemini", "gemini-2", ""] {
            assert!(!allows_app_command(label, command, true));
        }
        assert!(!allows_app_command("main", command, false));
    }
    assert!(allows_app_command("main", "startup_get", false));
    assert!(allows_app_command("main", "startup_quit", false));
    for command in ["startup_restart", "startup_without_file", "data_folder_open"] {
        assert!(allows_app_command("main", command, false));
        for label in ["tray", "gemini", "gemini-2", ""] { assert!(!allows_app_command(label, command, false)); }
    }
    assert!(allows_app_command("main", "diagnostic_report", false));
    assert!(allows_app_command("main", "diagnostic_report", true));
    for label in ["tray", "gemini", "gemini-2", ""] {
        assert!(!allows_app_command(label, "diagnostic_report", false));
        assert!(!allows_app_command(label, "diagnostic_report", true));
    }
    assert!(allows_app_command("tray", "tray_chats", true));
    assert!(!allows_app_command("main", "tray_chats", true));
    assert!(!allows_app_command("tray", "tray_chats", false));
    for command in ["ask_state", "ask_send", "ask_open", "ask_resize", "ask_close"] {
        assert!(allows_app_command("ask", command, true) && !allows_app_command("ask", command, false));
        for label in ["main", "tray", "gemini", ""] { assert!(!allows_app_command(label, command, true), "{label} {command}"); }
    }
    for command in ["chat_send", "settings_set", "chat_approve", "ask_shortcut_set", "files_open"] { assert!(!allows_app_command("ask", command, true)); }
}

fn main() {
    #[cfg(windows)]
    if std::env::args_os().skip(1).any(|arg| arg == notifications::BACKGROUND)
        && !store::data_dir().is_ok_and(|data| bridge_windows::background_enabled(&data)) { return; }
    if script::engine::ran() { return; }
    crash::install();
    #[cfg(windows)]
    let restart_browser = gemini::restart_marker();
    let commands: fn(tauri::ipc::Invoke<tauri::Wry>) -> bool = tauri::generate_handler![
        api::state_get, store::store_notices,
        startup::startup_get,
        startup::startup_quit,
        diagnostics::diagnostic_report,
        startup::startup_restart, startup::startup_without_file,
        startup::startup_retry,
        accounts::accounts_get, accounts::account_add, accounts::account_switch, accounts::account_remove, accounts::account_limit_reply,
        agents::agents_list,
        agents::agents_go_on, agents::copy::agents_bring_back, agents::copy::agents_drop_copy, chat::apart::chat_copy_back, chat::apart::chat_copy_drop, agents::words::agents_write, agents::words::agents_unwrite, agents::agents_cancel, agents::order::agents_pause, agents::order::agents_looked, agents::proposal::chat_agents_decide,
        api::chat_get, api::chat_seen, chat::recall::chat_earlier, chat::aside::aside_ask, chat::aside::aside_list, chat::aside::aside_stop, chat::search::chat_find,
        api::chat_context,
        tools::checkpoints::chat_checkpoints, tools::checkpoints::chat_undo_edits, tools::checkpoints::checkpoints_clear,
        git::restore::restore_reply_files, tools::checkpoints::chat_rewind_preview, tools::checkpoints::chat_rewind,
        tools::checkpoints::removed::chat_removed_list, tools::checkpoints::removed::chat_restore_removed,
        vision::preview::look_image,
        api::chat_delete,
        research::research_start,
        research::research_change,
        research::research_cancel,
        api::chat_search, api::chat_rename, api::chat_pin, api::chat_choose_permission, api::chat_keep_paused, api::chat_archive, api::chat_move,
        shell::command_list, shell::command_output, shell::command_stop, shell::command_watch_end,
        terminal::terminal_open, terminal::terminal_write, terminal::terminal_resize, terminal::terminal_clear, terminal::terminal_busy, terminal::terminal_close,
        actions::actions_list, actions::action_add, actions::action_edit,
        actions::action_delete, actions::action_revoke, actions::actions_suggest,
        checks::checks_list, checks::check_get,
        api::project_add,
        main_chat::project_main, main_chat::project_main_set, main_chat::project_goal, chat::goal::goal_start, chat::goal::goal_change, chat::autocheck::project_auto_check, chat::autocheck::chat_check_allow, type_errors::type_errors_state, type_errors::project_type_errors, agent_files::memory::memory_suggested,
        api::project_context_folder_add,
        api::project_context_folder_remove,
        api::project_context_folder_write,
        api::project_context_folder_open,
        browse::browse_places, browse::browse_list, browse::browse_create_dir,
        api::project_remove,
        api::gemini_chats_delete_all,
        api::open_link,
        api::project_open,
        api::data_folder_open, storage::storage_report, storage::storage_clean,
        chat::bin::bin_list, chat::bin::bin_restore, chat::bin::bin_delete,
        portable::export_save, portable::import_check, portable::import_run,
        files::files_list, files::files_read, files::files_find, files::show::files_image, files::show::files_page, files::show::files_open,
        git::git_status, git::git_diff, git::git_review_bundle, git::git_commit, git::git_commit_stop, git::git_suggest_message, git::git_push,
        git::git_stage_file, git::git_unstage_file, git::git_stage_hunk, git::git_unstage_hunk,
        git::git_worktree_create, git::git_worktree_handoff, git::git_worktree_remove,
        git::prs::pr_status, git::prs::links::pr_states, git::prs::git_branch_create, git::prs::pr_open, git::prs::pr_comment, git::prs::pr_collect, git::prs::watch::pr_watch,
        agent_files::instructions_get_global, agent_files::instructions_set_global,
        agent_files::instructions_open_global, agent_files::instructions_get_local,
        agent_files::instructions_set_local, agent_files::context::agent_files_status,
        agent_files::agent_files_set_project_enabled, agent_files::project_config_trust,
        agent_files::memory::memory_get, agent_files::memory::memory_set,
        prompts::prompts_list, prompts::prompts_save, prompts::prompts_delete, prompts::prompts_expand, prompts::styles_list, prompts::styles_save, prompts::styles_delete, prompts::chat_style,
        api::settings_get,
        api::settings_set,
        permissions::permission_rules_list, permissions::permission_rule_add, permissions::permission_rule_remove, permissions::permission_program_forget,
        hooks::hooks_status,
        mcp_client::mcp_servers_list, mcp_client::mcp_server_refresh,
        #[cfg(windows)]
        local_bridge::local_bridge_status,
        #[cfg(windows)]
        local_bridge::local_bridge_set,
        notifications::take_open_chat,
        api::app_restart,
        update::update_status, update::update_notes, update::update_check, update::update_install,
        chat::chat_send,
        chat::chat_bang_run, chat::chat_bang_toggle,
        schedules::schedules_list, schedules::schedule_upsert, schedules::schedule_delete,
        schedules::schedule_toggle, schedules::schedule_run_now,
        #[cfg(harness)]
        harness::harness_run_start,
        #[cfg(harness)]
        harness::harness_run_list,
        #[cfg(harness)]
        harness::harness_run_pause,
        #[cfg(harness)]
        harness::harness_run_resume,
        #[cfg(harness)]
        harness::harness_run_stop,
        #[cfg(harness)]
        harness::owner::harness_run_result,
        #[cfg(harness)]
        harness::owner::harness_attempt_part,
        #[cfg(harness)]
        harness::owner::harness_apply_attempt,
        #[cfg(harness)]
        harness::owner::harness_discard_attempt,
        #[cfg(harness)]
        harness::owner::harness_adopt_file,
        #[cfg(harness)]
        harness::owner::harness_library_get,
        chat::chat_resend, chat::chat_mark_delivered, chat::chat_check_delivery,
        chat::chat_compact, chat::chat_handoff_preview, chat::chat_fork,
        chat::chat_stop, chat::chat_approve, chat::chat_set_permission, chat::usage_get,
        chat::interaction::chat_answer, chat::interaction::chat_plan_decide,
        chat::interaction::chat_step_decide,
        chat::interaction::chat_request_dismiss,
        chat::interaction::chat_queue, chat::interaction::chat_steer,
        chat::interaction::chat_queue_edit, chat::wake::chat_wake_go, chat::report::chat_report, chat::chat_typing, chat::interaction::chat_queue_move, chat::interaction::chat_queue_join, chat::interaction::chat_queue_resume, chat::interaction::chat_media_take, chat::interaction::queue_list,
        chat::models_get,
        attach::attach_pick, attach::attach_add, attach::attach_paste, attach::attach_read, attach::attach_remove,
        chrome::chrome_snap, chrome::context_menu_pick, chrome::spell_suggest, chrome::spell_add,
        tray::tray_action, tray::tray_resize, tray::tray_chats,
        ask::ask_state, ask::ask_send, ask::ask_open, ask::ask_resize, ask::ask_close, ask::ask_shortcut_get, ask::ask_shortcut_set, quit::quit_answer,
        relay::relay_setup, relay::relay_sign_in, relay::relay_sign_in_cancel, relay::relay_forget_token, relay::relay_link_again,
        gemini::gemini_open,
        gemini::gemini_set_visible,
    ];
    tauri::Builder::default()
        .manage(startup::Startup::new(store::now()))
        .manage(update::Updater::default())
        // A second launch would replace the Gemini entry under the first one; show the first instead.
        .plugin(tauri_plugin_single_instance::init(|app, args, _| notifications::second_launch(app, &args)))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().target("windows-x86_64").build())
        .setup(move |app| {
            if migrate_data(app.handle()).is_err() {
                show_startup_failure(app.handle(), "Could not prepare Progravity’s data folder", Reason::DataFolderUnavailable);
                return Ok(());
            }
            // Keep the single-instance lock while the browser exits, with the event loop free.
            #[cfg(windows)]
            if let Some(marker) = restart_browser {
                let app = app.handle().clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let waited = gemini::wait_for_previous_browser(&marker);
                    let handle = app.clone();
                    let _ = app.run_on_main_thread(move || {
                        if waited.is_err() {
                            gemini::remember_blocked_restart(marker);
                            show_startup_failure(&handle, "Could not restart Progravity", Reason::PreviousBrowserRunning);
                        } else if let Err((title, reason)) = start_app(&handle) {
                            show_startup_failure(&handle, title, reason);
                        }
                    });
                });
                return Ok(());
            }
            if let Err((title, reason)) = start_app(app.handle()) {
                show_startup_failure(app.handle(), title, reason);
            }
            Ok(())
        })
        // Hiding a window leaves Gemini's custom app connected for the session.
        .on_window_event(|window, event| {
            if window.label() == "tray" {
                // Showing the menu blurs it for a moment (focused true, false, true within 1 ms, seen
                // live), so it closes only when it is still unfocused a little later.
                if matches!(event, WindowEvent::Focused(false)) {
                    let window = window.clone();
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(150)).await;
                        if !window.is_focused().unwrap_or(false) { let _ = window.destroy(); }
                    });
                }
                return;
            }
            // The message box over other programs stays while the user copies something there.
            if window.label() == "ask" { return; }
            if window.label() == "main" {
                if let WindowEvent::Focused(focused) = event { notifications::set_main_focused(*focused); }
                if !startup::initialized(window.app_handle()) {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        window.app_handle().exit(1);
                    }
                    return;
                }
                if matches!(event, WindowEvent::Focused(true)) {
                    notifications::stop_flash(window);
                    update::came_back();
                    api::seen_on_focus(window.app_handle());
                }
                if let WindowEvent::ThemeChanged(theme) = event { gemini::update_captions(window.app_handle(), *theme); }
                if let WindowEvent::DragDrop(tauri::DragDropEvent::Drop { paths, .. }) = event { attach::dropped(paths); }
                chrome::main_event(event);
            }
            if let WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                if window.label() == "main" {
                    tray::close_main(window);
                } else {
                    // Each engine page's state (shown, image filter, sleep) changes in one place.
                    let page = gemini::Page::from_label(window.label()).unwrap_or(gemini::Page::MAIN);
                    let app = window.app_handle().clone();
                    tauri::async_runtime::spawn(async move { let _ = gemini::open_on(&app, page, false, false).await; });
                }
            }
        })
        .invoke_handler(move |invoke| {
            let webview = invoke.message.webview_ref();
            let command = invoke.message.command();
            let initialized = startup::initialized(webview.app_handle());
            if !allows_app_command(webview.label(), command, initialized) {
                invoke.resolver.reject("This command is not available in this window.");
                return true;
            }
            commands(invoke)
        })
        .build(tauri::generate_context!())
        .expect("failed to start Progravity")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { code: None, api, .. } = &event {
                if REBUILDING_MAIN.load(std::sync::atomic::Ordering::Acquire) { api.prevent_exit(); }
            }
            if let tauri::RunEvent::Exit = event {
                app.state::<server::Shared>().lock().unwrap().persist(); // when Google last read the tool lists
                store::close();
                shell::shutdown_all();
                terminal::close_all();
                mcp_client::shutdown_all();
                type_errors::shutdown_all();
                #[cfg(windows)]
                local_bridge::shutdown();
                awake::exit();
                attach::cleanup();
                tunnel::stop();
            }
        });
}

const OLD_APP_ID: &str = "com.geminionsteroids.app";
const DATA_MIGRATED: &str = ".appdata-migrated";

/// Move the data of earlier versions from the AppData folders into the one data folder. Runs before
/// any store or WebView opens it. An entry the data folder already has wins; its old copy stays.
fn migrate_data(app: &AppHandle) -> Result<(), String> {
    let data = store::data_dir()?;
    let roaming = app.path().data_dir().map_err(|e| e.to_string())?;
    let local = app.path().local_data_dir().map_err(|e| e.to_string())?;
    move_install_data(&data, [&roaming, &local], app.config().identifier.as_str())
}

fn move_install_data(data: &std::path::Path, bases: [&std::path::Path; 2], current_id: &str) -> Result<(), String> {
    use std::{fs, io::ErrorKind::NotFound};
    match checked_directory(data) {
        Ok(()) => {}
        Err(e) if e.kind() == NotFound => {
            fs::create_dir(data).map_err(|e| format!("Could not create {}: {e}", data.display()))?;
        }
        Err(e) => return Err(format!("Could not use {}: {e}", data.display())),
    }
    let marker = data.join(DATA_MIGRATED);
    match marker.symlink_metadata() {
        Ok(meta) if meta.is_file() => {
            tools::check_link(&marker, &meta).map_err(|e| e.to_string())?;
            return check_runtime_entries(data);
        }
        Ok(_) => return Err(format!("{} must be a file.", marker.display())),
        Err(e) if e.kind() == NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
    // Consider both locations for the newer identifier before looking at any older entries.
    for id in [current_id, OLD_APP_ID] {
        for base in bases {
            let old = base.join(id);
            let kept = move_entries(&old, data).map_err(|e| {
                let hint = match e.raw_os_error() {
                    Some(17) => " These folders are on different volumes. With both apps closed, copy the missing entries to the destination before retrying.",
                    Some(32 | 33) => " Close other versions of the app and try again.",
                    _ => "",
                };
                format!("Could not move {} to {}: {e}.{hint}", old.display(), data.display())
            })?;
            if kept { log::add(format!("data: left entries in {} that the data folder already has", old.display())); }
        }
    }
    check_runtime_entries(data)?;
    fs::File::create_new(&marker).and_then(|file| file.sync_all()).map_err(|e| {
        format!("Could not record completed migration at {}: {e}", marker.display())
    })?;
    Ok(())
}

fn check_runtime_entries(data: &std::path::Path) -> Result<(), String> {
    for name in ["EBWebView", "attachments", "chats.json", "chats.tmp", "settings.json",
        "settings.tmp", "connection.json", "connection.tmp", "agents.json", "agents.tmp",
        "notification-icon.png", "notification-icon.tmp"] {
        let path = data.join(name);
        if name.ends_with(".json") { store::clear_backup_stage(&path).map_err(|e| format!("Could not use {}: {e}", path.display()))?; }
        let result = match path.symlink_metadata() {
            Ok(meta) if matches!(name, "EBWebView" | "attachments") && meta.is_dir() => {
                tools::check_link(&path, &meta).map_err(|e| e.to_string())
            }
            Ok(meta) if !matches!(name, "EBWebView" | "attachments") && meta.is_file() => {
                let canonical = path.canonicalize().map_err(|e| e.to_string())?;
                tools::check_link(&path, &meta).map_err(|e| e.to_string())?;
                tools::entry_metadata(&canonical).map(|_| ())
            }
            Ok(_) => Err("Unexpected file type.".into()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(e.to_string()),
        };
        result.map_err(|e| format!("Could not use {}: {e}", path.display()))?;
    }
    Ok(())
}

fn checked_directory(path: &std::path::Path) -> std::io::Result<()> {
    let meta = path.symlink_metadata()?;
    tools::check_link(path, &meta)?;
    if !meta.is_dir() {
        return Err(std::io::Error::other("Expected a plain directory."));
    }
    Ok(())
}

/// Moves each entry of `old` that `new` lacks, then removes `old` if it is empty.
/// Returns whether `old` still has entries.
fn move_entries(old: &std::path::Path, new: &std::path::Path) -> std::io::Result<bool> {
    use std::{fs, io::ErrorKind::NotFound};
    #[cfg(windows)]
    use windows::{core::HSTRING, Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS}};
    match checked_directory(old) {
        Ok(()) => {}
        Err(e) if e.kind() == NotFound => return Ok(false),
        Err(e) => return Err(e),
    }
    let old = old.canonicalize()?;
    let new = new.canonicalize()?;
    if old == new { return Ok(true); }
    let mut kept = false;
    for entry in fs::read_dir(&old)? {
        let entry = entry?;
        if entry.file_name().eq_ignore_ascii_case(DATA_MIGRATED) {
            kept = true;
            continue;
        }
        let to = new.join(entry.file_name());
        match to.symlink_metadata() {
            Ok(_) => kept = true,
            Err(e) if e.kind() == NotFound => {
                let from = entry.path();
                tools::check_link(&from, &from.symlink_metadata()?)?;
                // Do not replace an entry that appeared since symlink_metadata.
                #[cfg(windows)]
                unsafe { MoveFileExW(&HSTRING::from(from.as_os_str()), &HSTRING::from(to.as_os_str()), MOVE_FILE_FLAGS(0)) }
                    .map_err(|e| std::io::Error::from_raw_os_error(e.code().0 & 0xffff))?;
                #[cfg(not(windows))]
                fs::rename(&from, &to)?;
            }
            Err(e) => return Err(e),
        }
    }
    if !kept { fs::remove_dir(old)?; }
    Ok(kept)
}

fn start_app(app: &AppHandle) -> Result<(), (&'static str, Reason)> {
    let data = store::data_dir().map_err(|_| ("Could not open the data folder", Reason::DataFolderUnavailable))?;
    api::load_settings().map_err(|e| ("Could not load settings.json", Reason::saved_state(&e)))?;
    agents::load(data.join("agents.json")).map_err(|e| ("Could not load agents.json", Reason::saved_state(&e)))?;
    let conn = server::load(data.join("connection.json"))
        .map_err(|e| ("Could not load connection.json", Reason::saved_state(&e)))?;
    store::load(data.join("chats.json")).map_err(|e| ("Could not load chats.json", Reason::saved_state(&e)))?;
    connected::recall();
    schedules::load(data.join("schedules.json")).map_err(|e| ("Could not load schedules.json", Reason::saved_state(&e)))?;
    // Started by another app that uses it: the user sees nothing of it, once its first questions are answered.
    let hidden = (std::env::args().skip(1).any(|arg| arg == notifications::BACKGROUND) && api::settings().local_bridge_enabled && api::settings().privacy_accepted).then_some(false);
    // Both windows share a browser and WebView2 requires the same arguments and folder for both.
    let profiles: Vec<_> = conn.lock().unwrap().saved.accounts().map(|account| account.profile).collect();
    for profile in profiles { gemini::trim_code_cache(&data, profile); }
    build_main_window(app, data.clone(), hidden).map_err(|_| ("Could not open Progravity", Reason::MainWindowFailed))?;
    tray::install(app).map_err(|_| ("Could not start the Progravity tray", Reason::MainWindowFailed))?;

    app.manage(conn.clone());
    #[cfg(windows)]
    if let Err(e) = shell::resume(&data) { log::add(format!("Commands cannot go on without the app now ({e}).")); }
    chat::journal::resume(chat::journal::path(&data));
    // Windows starts the app again after a crash, a hang or its own restart. The installer does that after an update.
    #[cfg(windows)]
    if !cfg!(debug_assertions) {
        use windows::Win32::System::Recovery::{RegisterApplicationRestart, RESTART_NO_PATCH};
        if let Err(e) = unsafe { RegisterApplicationRestart(&windows::core::HSTRING::from(notifications::BACKGROUND), RESTART_NO_PATCH) } {
            log::add(format!("Windows will not start the app again after a crash ({}).", e.code()));
        }
    }
    let (requests, changes) = tokio::sync::mpsc::channel(1);
    app.manage(accounts::Requests(requests));
    notifications::init(app, &data);
    attach::init(data.clone());
    // Defer maintenance sweeps off the cold-startup critical path (1 thread instead of 5 competing at t=0).
    let has_chats = store::has_chats();
    let sweep_data = data.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_secs(2));
        if let Err(e) = std::fs::remove_dir_all(sweep_data.join("startup-ui")) {
            if e.kind() != std::io::ErrorKind::NotFound {
                log::add(format!("startup: could not remove stale startup-ui: {e}"));
            }
        }
        chat::bin::sweep();
        if has_chats {
            store::bring_beside();
            vision::preview::sweep();
            tools::checkpoints::sweep();
            tools::checkpoints::removed::startup_sweep();
            chat::recall::sweep();
        }
    });
    chat::init(app);
    #[cfg(windows)]
    if shell::commands_running() { shell::shutdown_reason(app); awake::look(app); }
    #[cfg(harness)]
    harness::init(app);
    schedules::init(app);
    research::resume(app);
    mcp_client::init();
    #[cfg(windows)]
    local_bridge::init(app);
    agents::init(app);
    // Development shortcut: add a project folder without opening the picker.
    #[cfg(debug_assertions)]
    if let Some(p) = std::env::var_os("PROGRAVITY_PROJECT") {
        // Stored like project_add does (canonical, displayed form), so another spelling of the same folder is not a second project.
        if let Ok(root) = std::path::PathBuf::from(p).canonicalize() {
            if tools::check_project_root(&root).is_ok() { store::add_project(crate::browse::display_path(&root)); }
        }
    }
    startup::mark_initialized(app);
    ask::install(app);
    update::schedule(app.clone());
    update::schedule_cleanup();
    tray::wake(app);
    #[cfg(debug_assertions)]
    devbridge::start(app.clone());
    tauri::async_runtime::spawn(startup::report_slow_steps(app.clone()));
    let mut retry_models = startup::retries(app, Step::Models);
    let model_app = app.clone();
    tauri::async_runtime::spawn(async move {
        while retry_models.changed().await.is_ok() {
            chat::refresh_account(&model_app).await;
        }
    });
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut relay_changes = relay::CHANGED.subscribe();
        api::first_run_done(|| conn.lock().unwrap().saved.entry(0).relay.is_some(), &mut relay_changes).await;
        if let Err(reason) = run_connection(&app, conn, changes).await {
            report_connection_issue(&app, 0, reason);
        }
    });
    Ok(())
}

static REBUILDING_MAIN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn build_main_window(app: &AppHandle, data: std::path::PathBuf, visible: Option<bool>) -> tauri::Result<()> {
    let builder = main_builder(app)?
        .additional_browser_args(gemini::browser_args())
        .data_directory(data)
        .on_page_load(|_, load| {
            if load.event() == tauri::webview::PageLoadEvent::Started {
                attach::reset_draft();
                chrome::page_started();
                notifications::page_started();
            }
        });
    let builder = if let Some(visible) = visible { builder.visible(visible) } else { builder };
    let main = builder.build()?;
    chrome::install(&main)?;
    let handle = app.clone();
    gemini::watch_process(&main, move |kind| {
        use std::sync::atomic::Ordering;
        if !gemini::browser_exit(kind) || REBUILDING_MAIN.swap(true, Ordering::AcqRel) { return; }
        let app = handle.clone();
        tauri::async_runtime::spawn(async move {
            let result = async {
                let window = app.get_webview_window("main").ok_or("The main window is missing")?;
                let visible = window.is_visible().unwrap_or(true);
                for small in ["tray", "ask"] { if let Some(w) = app.get_webview_window(small) { let _ = w.destroy(); } }
                gemini::destroy_window(&window).await?;
                build_main_window(&app, store::data_dir()?, Some(visible)).map_err(|_| "Could not reopen the main window")?;
                Ok::<_, String>(())
            }.await;
            REBUILDING_MAIN.store(false, Ordering::Release);
            if result.is_err() {
                show_startup_failure(&app, "Could not recover the Progravity window", Reason::MainWindowRecoveryFailed);
            }
        });
    })?;
    Ok(())
}

fn main_builder(app: &AppHandle) -> tauri::Result<tauri::WebviewWindowBuilder<'_, tauri::Wry, AppHandle>> {
    let config = app.config().app.windows.iter().find(|w| w.label == "main")
        .ok_or(tauri::Error::WindowNotFound)?;
    tauri::WebviewWindowBuilder::from_config(app, config)
}

fn show_startup_failure(app: &AppHandle, title: &'static str, reason: Reason) {
    startup::fatal(app, title, reason);
    if app.get_webview_window("main").is_some() || build_startup_window(app).is_ok() {
        show_main(app);
        return;
    }
    #[cfg(windows)]
    {
        use windows::{core::{w, HSTRING}, Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK}};
        let message = HSTRING::from(format!("{title}.\n\n{}", reason.detail()));
        unsafe { MessageBoxW(None, &message, w!("Progravity"), MB_OK | MB_ICONERROR); }
    }
    app.exit(1);
}

fn build_startup_window(app: &AppHandle) -> Result<(), Box<dyn std::error::Error>> {
    // The normal profile may be busy or only partially migrated.
    let data = store::data_dir()?;
    checked_directory(&data)?;
    let profile = data.join("startup-ui");
    match std::fs::create_dir(&profile) {
        Ok(()) => (),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => checked_directory(&profile)?,
        Err(e) => return Err(e.into()),
    }
    match checked_directory(&profile.join("EBWebView")) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => (),
        other => other?,
    }
    main_builder(app)?.additional_browser_args(gemini::browser_args()).data_directory(profile).incognito(true).build()?;
    Ok(())
}

#[test]
fn data_moves_entry_by_entry_and_existing_entries_win() {
    let root = std::env::temp_dir().join(format!("progravity-data-{}", store::new_id()));
    let (old, new) = (root.join(OLD_APP_ID), root.join(".progravity"));
    std::fs::create_dir_all(&new).unwrap();
    assert!(!move_entries(&old, &new).unwrap(), "no old folder");
    std::fs::create_dir_all(old.join("EBWebView")).unwrap();
    std::fs::write(old.join("EBWebView").join("Cookies"), "sign-in").unwrap();
    std::fs::write(old.join("chats.json"), "old chats").unwrap();
    std::fs::write(new.join("AGENTS.md"), "global instructions").unwrap();
    assert!(!move_entries(&old, &new).unwrap(), "everything moved");
    assert!(!old.exists());
    assert_eq!(std::fs::read_to_string(new.join("EBWebView").join("Cookies")).unwrap(), "sign-in");
    assert_eq!(std::fs::read_to_string(new.join("chats.json")).unwrap(), "old chats");
    assert_eq!(std::fs::read_to_string(new.join("AGENTS.md")).unwrap(), "global instructions");
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join("chats.json"), "older chats").unwrap();
    std::fs::write(old.join("settings.json"), "settings").unwrap();
    assert!(move_entries(&old, &new).unwrap(), "chats.json already in the data folder");
    assert_eq!(std::fs::read_to_string(new.join("chats.json")).unwrap(), "old chats");
    assert_eq!(std::fs::read_to_string(old.join("chats.json")).unwrap(), "older chats");
    assert_eq!(std::fs::read_to_string(new.join("settings.json")).unwrap(), "settings");
    std::fs::remove_dir_all(root).unwrap();
}

#[cfg(all(test, windows))]
#[test]
fn locked_entry_stops_the_move_and_the_next_start_finishes_it() {
    use std::os::windows::fs::OpenOptionsExt;
    use windows::Win32::Storage::FileSystem::FILE_FLAG_BACKUP_SEMANTICS;
    let root = std::env::temp_dir().join(format!("progravity-locked-data-{}", store::new_id()));
    let (old, new) = (root.join(OLD_APP_ID), root.join(".progravity"));
    std::fs::create_dir_all(old.join("EBWebView")).unwrap();
    std::fs::create_dir_all(&new).unwrap();
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0)
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0).open(old.join("EBWebView")).unwrap();
    assert!(move_entries(&old, &new).is_err());
    assert!(old.join("EBWebView").exists() && !new.join("EBWebView").exists());
    drop(lock);
    assert!(!move_entries(&old, &new).unwrap());
    assert!(!old.exists() && new.join("EBWebView").exists());
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn migration_checks_both_newer_folders_first_and_never_resurrects_a_conflict() {
    use std::fs;
    let fixture = agent_files::tests::Fixture::new();
    let roaming = fixture.0.join("roaming");
    let local = fixture.0.join("local");
    let data = fixture.0.join(".progravity");
    let current_id = "com.progravity.app";
    let legacy = roaming.join(OLD_APP_ID);
    let current = local.join(current_id);
    for dir in [&legacy, &current] { fs::create_dir_all(dir).unwrap(); }
    fs::write(current.join("chats.json"), "new").unwrap();
    fs::write(legacy.join("chats.json"), "old").unwrap();
    fs::create_dir(current.join("settings.json")).unwrap();
    assert!(move_install_data(&data, [&roaming, &local], current_id).unwrap_err().contains("settings.json"));
    assert!(!data.join(DATA_MIGRATED).exists());
    fs::remove_dir(data.join("settings.json")).unwrap();
    move_install_data(&data, [&roaming, &local], current_id).unwrap();
    assert_eq!(fs::read_to_string(data.join("chats.json")).unwrap(), "new");
    // A save cut off halfway left chats.json with a second name.
    fs::hard_link(data.join("chats.json"), data.join("chats.json.last-good.tmp")).unwrap();
    move_install_data(&data, [&roaming, &local], current_id).unwrap();
    assert!(!data.join("chats.json.last-good.tmp").exists());
    fs::remove_file(data.join("chats.json")).unwrap();
    move_install_data(&data, [&roaming, &local], current_id).unwrap();
    assert!(!data.join("chats.json").exists());
    assert_eq!(fs::read_to_string(legacy.join("chats.json")).unwrap(), "old");
}

#[test]
fn migration_rejects_junctions_without_moving_their_targets() {
    use std::fs;
    let fixture = agent_files::tests::Fixture::new();
    let old = fixture.0.join("old");
    let new = fixture.0.join("new");
    let target = fixture.0.join("unrelated");
    for dir in [&new, &target] { fs::create_dir(dir).unwrap(); }
    fs::write(target.join("chats.json"), "untouched").unwrap();
    let junction = |link: &std::path::Path| {
        #[cfg(windows)]
        assert!(shell::capture_process(std::process::Command::new("cmd").args(["/C", "mklink", "/J"])
            .arg(link).arg(&target)).unwrap().status.success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&target, link).unwrap();
    };
    junction(&old);
    assert!(move_entries(&old, &new).is_err());
    assert!(move_install_data(&old, [&new, &new], "com.progravity.app").is_err());
    #[cfg(windows)] fs::remove_dir(&old).unwrap();
    #[cfg(unix)] fs::remove_file(&old).unwrap();
    fs::create_dir(&old).unwrap();
    junction(&old.join("EBWebView"));
    assert!(move_entries(&old, &new).is_err());
    assert!(target.join("chats.json").is_file());
    assert!(fs::read_dir(&new).unwrap().next().is_none());
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.unminimize();
        let _ = w.show();
        let _ = w.set_focus();
    }
}

type RelaySlots = Arc<tokio::sync::Semaphore>;
type RelayStatus = tokio::sync::watch::Receiver<Result<(), String>>;

fn start_transport(app: &AppHandle, conn: &server::Shared, i: usize, r: &relay::Conf, slots: RelaySlots)
    -> (tokio::task::JoinHandle<()>, RelayStatus)
{
    let (tx, up) = tokio::sync::watch::channel(Err(relay::CONNECTING.to_string()));
    let tx = Arc::new(tx);
    let mut g = conn.lock().unwrap();
    if g.saved.entry(i).relay.as_ref().is_some_and(|saved| saved.secret == r.secret) {
        g.live[i].origin = Some(r.origin.clone());
        g.live[i].transport = Arc::downgrade(&tx);
    }
    let task = tokio::spawn(relay::keep(app.clone(), i, r.clone(), server::router(conn.clone(), i), tx, slots));
    (task, up)
}

/// An extra Worker can be installed or updated while entry 1 serves its parent.
/// Join its socket before reuse, an account switch or a shared relay update.
async fn serve_extra(app: AppHandle, conn: server::Shared, i: usize, slots: RelaySlots,
                     mut stop: tokio::sync::oneshot::Receiver<()>) {
    let mut update = false;
    loop {
        let conf = conn.lock().unwrap().saved.entry(i).relay.clone();
        let r = match conf {
            Some(r) if !update => r,
            _ => match relay::provision(&app, i).await {
                Ok(r) => r,
                Err(reason) => {
                    report_connection_issue(&app, i, reason);
                    if reason == Reason::RelayNameTaken {
                        conn.lock().unwrap().name_taken(i);
                        let _ = tauri::Emitter::emit(&app, "relay-info", relay::current(&app));
                    } else { conn.lock().unwrap().failed_extra(i, false); }
                    chat::interaction::wake_queue();
                    agents::wake();
                    return;
                }
            },
        };
        if stop.try_recv().is_ok() { return; }
        let (transport, up) = start_transport(&app, &conn, i, &r, slots.clone());
        let result = tokio::select! {
            _ = &mut stop => Ok(()),
            result = run_relay(&app, &conn, i, r, up) => result,
        };
        if transport.await.is_err() { log::add(format!("connection {}: transport stopped", i + 1)); }
        match result {
            Err(Reason::RelayOutdated) if !update => { update = true; continue; }
            Err(reason) => {
                let refused = reason == Reason::CustomAppRefused;
                if !refused { report_connection_issue(&app, i, reason); }
                conn.lock().unwrap().failed_extra(i, refused);
                chat::interaction::wake_queue();
                agents::wake();
            }
            Ok(()) => {}
        }
        return;
    }
}

/// Local server on a random loopback port, then forever a public address in front of it and the
/// custom-app entries in Gemini pointing at it: the stable address once it is set up (run_relay,
/// one relay and one entry per Gemini page), else a quick tunnel for entry 1 only, where
/// a new tunnel (new URL) means a new entry.
async fn run_connection(app: &AppHandle, conn: server::Shared, mut changes: tokio::sync::mpsc::Receiver<accounts::Request>) -> Result<(), Reason> {
    connect::status(app, "starting");
    startup::work(app, startup::connection_step(app), "Starting the project tools", 5);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.map_err(|_| Reason::LocalServerFailed)?;
    let port = listener.local_addr().map_err(|_| Reason::LocalServerFailed)?.port();
    let router = server::loopback_router(conn.clone(), port);
    let app_handle = app.clone();
    tokio::spawn(async move {
        if axum::serve(listener, router).await.is_err() {
            chat::chat_stop(None);
            startup::fatal(&app_handle, "The local tool server stopped", Reason::LocalServerFailed);
        }
    });
    log::add(format!("server on 127.0.0.1:{port}"));
    let mut changed = relay::CHANGED.subscribe();
    let mut recovered = gemini::recovery_changes();
    let mut retry = startup::retries(app, Step::Tools);
    let mut update_attempted = false;
    let mut slots: [Option<RelaySlots>; server::MAX_ENTRIES] = std::array::from_fn(|_| None);
    let new_slots = || Arc::new(tokio::sync::Semaphore::new(relay::SLOTS));
    loop {
        recovered.borrow_and_update();
        let (first, update_pending) = {
            let g = conn.lock().unwrap();
            changed.borrow_and_update();
            (g.saved.entry(0).relay.clone(), relay::update_pending(&g.saved))
        };
        if let Some(first) = first {
            let (transport, up) = start_transport(app, &conn, 0, &first, slots[0].get_or_insert_with(new_slots).clone());
            let mut others = std::collections::BTreeMap::new();
            let mut account_change = None;
            let mut result = {
                let primary = run_relay(app, &conn, 0, first, up);
                tokio::pin!(primary);
                loop {
                    // During an account continuation RUN can still hold a turn. The new
                    // account must finish sign-in before any secondary linking starts.
                    let wanted = if others.is_empty() && connect::current() != "connected" {
                        Vec::new()
                    } else { chat::wanted_entries(&conn) };
                    for &i in &wanted {
                        others.entry(i).or_insert_with(|| {
                            let (stop, stopped) = tokio::sync::oneshot::channel();
                            let slot = slots[i].get_or_insert_with(new_slots).clone();
                            let task = tokio::spawn(serve_extra(app.clone(), conn.clone(), i, slot, stopped));
                            (stop, task)
                        });
                    }
                    let idle: Vec<_> = others.keys().copied().filter(|i| !wanted.contains(i)).collect();
                    for i in idle {
                        let (stop, task) = others.remove(&i).unwrap();
                        let _ = stop.send(());
                        let _ = task.await;
                    }
                    tokio::select! {
                        biased;
                        Some(request) = changes.recv() => {
                            account_change = Some(request);
                            break Ok(());
                        }
                        _ = changed.changed() => {
                            update_attempted = false;
                            startup::work(app, startup::connection_step(app), "Applying the connection settings", 5);
                            break Ok(());
                        },
                        _ = std::future::ready(()), if update_pending => break Err(Reason::RelayOutdated),
                        result = &mut primary => break result,
                        _ = server::DEMAND.notified() => {}
                        _ = tokio::time::sleep(Duration::from_secs(5)), if !others.is_empty() || conn.lock().unwrap().cooling() => {}
                    }
                }
            };
            for (stop, task) in others.into_values() {
                let _ = stop.send(());
                let _ = task.await;
            }
            if transport.await.is_err() { result = Err(Reason::ConnectionStopped); }
            if let Some(request) = account_change {
                // Wait for detached requests authenticated under the old account to finish.
                for slot in slots.iter().flatten() { let _ = slot.acquire_many(relay::SLOTS as u32).await; }
                accounts::apply(app, &conn, request).await;
            } else if let Err(reason) = result {
                if reason == Reason::RelayOutdated {
                    // No transports or linking tasks are left using the Workers during the update.
                    retry.borrow_and_update();
                    let mut failure = Reason::RelayUpdateFailed;
                    loop {
                        if !update_attempted {
                            match relay::update_outdated(app, &changed).await {
                                Ok(()) => { update_attempted = !changed.has_changed().unwrap_or(false); break; }
                                Err(reason) => failure = reason,
                            }
                        }
                        report_connection_issue(app, 0, failure);
                        tokio::select! {
                            Some(request) = changes.recv() => {
                                accounts::apply(app, &conn, request).await;
                                break;
                            }
                            result = changed.changed() => {
                                result.map_err(|_| Reason::ConnectionStopped)?;
                                update_attempted = false;
                                break;
                            }
                            result = retry.changed(), if failure.retryable() => {
                                result.map_err(|_| Reason::ConnectionStopped)?;
                                update_attempted = false;
                            }
                        }
                    }
                    continue;
                }
                if reason == Reason::EngineOpenFailed {
                    connect::status(app, reason.detail());
                    startup::set(app, Step::Tools, Progress::Waiting);
                } else {
                    report_connection_issue(app, 0, reason);
                }
                tokio::select! {
                    Some(request) = changes.recv() => accounts::apply(app, &conn, request).await,
                    result = changed.changed() => result.map_err(|_| Reason::ConnectionStopped)?,
                    result = recovered.changed() => result.map_err(|_| Reason::ConnectionStopped)?,
                }
            }
            continue;
        }
        tokio::select! {
            biased;
            Some(request) = changes.recv() => {
                tunnel::stop();
                accounts::apply(app, &conn, request).await;
            }
            _ = changed.changed() => {
                startup::work(app, startup::connection_step(app), "Applying the connection settings", 5);
                tunnel::stop();
            }
            result = run_tunnel(app, &conn, port) => result?,
        }
    }
}

async fn run_tunnel(app: &AppHandle, conn: &server::Shared, port: u16) -> Result<(), Reason> {
    let mut retry = startup::retries(app, Step::Tools);
    let mut recovered = gemini::recovery_changes();
    loop {
        retry.borrow_and_update();
        recovered.borrow_and_update();
        let (origin, mut exited) = match tunnel::start(app, port).await {
            Ok(transport) => { startup::set(app, Step::Connection, Progress::Done); transport }
            Err(reason) => {
                tunnel::stop();
                gemini::hollow::append_hollow_log(&format!("tunnel e1 failed={reason:?}"));
                report_connection_issue(app, 0, reason);
                if reason.retryable() {
                    startup::pause(&mut retry, tunnel::retry_pause(reason)).await;
                } else {
                    return std::future::pending().await;
                }
                continue;
            }
        };
        // Let sign-in finish even if cloudflared exits. Observe its exit before touching settings.
        if let Err(reason) = sign_in(app).await {
            tunnel::stop();
            if reason == Reason::EngineOpenFailed {
                recovered.changed().await.map_err(|_| Reason::ConnectionStopped)?;
                continue;
            }
            return Err(reason);
        }
        let (id, secret) = {
            let mut g = conn.lock().unwrap();
            if let Err(e) = g.set_tunnel_origin(origin.clone()) {
                tunnel::stop();
                return Err(Reason::saved_state(&e));
            }
            (g.saved.entry(0).client_id.clone(), g.saved.entry(0).client_secret.clone())
        };
        let url = format!("{origin}/mcp");
        let mut repair = conn.lock().unwrap().live[0].repair.subscribe();
        let mut link_verified = None;
        for round in 0usize.. {
            retry.borrow_and_update();
            let attempt = async {
                let engine = Arc::new(chat::settings_engine().await);
                engine.check().map_err(|_| Reason::EngineWakeFailed)?;
                connect_gemini(&engine, app, 0, &url, (&id, &secret), &mut link_verified).await
            };
            let result = tokio::select! {
                biased;
                _ = &mut exited => break,
                result = attempt => result,
            };
            match result {
                Ok(()) => {
                    startup::set(app, Step::Tools, Progress::Done);
                    connect::status(app, "connected");
                    if !tunnel_needs_repair(&mut exited, &mut repair, refresh_connection(app)).await? { break; }
                    gemini::hollow::append_hollow_log("link e1 repair");
                    connect::status(app, "repairing Gemini’s custom app");
                    link_verified = None;
                }
                Err(reason) => {
                    report_connection_issue(app, 0, reason);
                    let recovering = matches!(reason, Reason::EngineOpenFailed | Reason::EngineWakeFailed);
                    if !recovering && !reason.retryable() {
                        tunnel::stop();
                        return std::future::pending().await;
                    }
                    let wait = async {
                        if recovering {
                            recovered.changed().await.map_err(|_| Reason::ConnectionStopped)
                        } else {
                            startup::pause(&mut retry, [60, 300, 900][round.min(2)]).await;
                            Ok(())
                        }
                    };
                    tokio::select! {
                        _ = &mut exited => break,
                        result = wait => result?,
                    }
                }
            }
        }
        chat::chat_stop(None);
        tunnel::stop();
        report_connection_issue(app, 0, Reason::TunnelClosed);
        startup::pause(&mut retry, 3).await;
    }
}

async fn refresh_connection(app: &AppHandle) {
    chat::refresh_account(app).await;
    notebooks::kick(app);
}

// Keep watching the public address while the model and usage requests are outstanding.
async fn tunnel_needs_repair(
    exited: &mut tokio::task::JoinHandle<()>,
    repair: &mut tokio::sync::watch::Receiver<bool>,
    refresh: impl std::future::Future<Output = ()>,
) -> Result<bool, Reason> {
    tokio::pin!(refresh);
    let mut refreshed = false;
    loop {
        tokio::select! {
            biased;
            _ = &mut *exited => return Ok(false),
            result = repair.wait_for(|pending| *pending) => return result.map(|_| true).map_err(|_| Reason::ConnectionStopped),
            _ = &mut refresh, if !refreshed => refreshed = true,
        }
    }
}

#[tokio::test]
async fn tunnel_observes_grant_rejection_and_exit_even_during_a_stalled_refresh() {
    let (grant, mut repair) = tokio::sync::watch::channel(false);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let mut exited = tokio::spawn(async move { stopped.await.unwrap(); });
    let refresh = async { grant.send_replace(true); std::future::pending().await };
    assert_eq!(tunnel_needs_repair(&mut exited, &mut repair, refresh).await, Ok(true));
    grant.send_replace(false);
    stop.send(()).unwrap();
    assert_eq!(tunnel_needs_repair(&mut exited, &mut repair, async {}).await, Ok(false));
}

/// What entry `i`'s connection is doing: the app's connection status for entry 1, a log line for
/// the others (each entry has its own readiness).
fn say(app: &AppHandle, i: usize, s: &str) {
    if i == 0 { connect::status(app, s) } else { log::add(format!("connection {}: {s}", i + 1)) }
}

fn report_connection_issue(app: &AppHandle, i: usize, reason: Reason) {
    let status = match reason {
        Reason::RelayRefused => relay::SETUP_AGAIN.to_owned(),
        Reason::RelayUnavailable => "waiting for the stable address".to_owned(),
        _ => format!("failed: {}", reason.detail()),
    };
    say(app, i, &status);
    if i == 0 { startup::fail(app, startup::connection_step(app), reason); }
}

async fn sign_in(app: &AppHandle) -> Result<(), Reason> {
    startup::set(app, Step::Tools, Progress::Waiting);
    let engine = Arc::new(chat::engine().await);
    connect::signed_in(&engine, app).await
}

/// Stable address of entry `i`: its relay connection keeps itself up, and its entry is linked
/// once per relay address. After a restart Google only refreshes its token, so this is connected
/// at once.
async fn run_relay(app: &AppHandle, conn: &server::Shared, i: usize, r: relay::Conf, mut up: tokio::sync::watch::Receiver<Result<(), String>>) -> Result<(), Reason> {
    let mut repair = conn.lock().unwrap().live[i].repair.subscribe();
    let url = format!("{}/mcp", r.origin);
    // Linked with an older tool list counts as not linked (relay::Conf::tools).
    let mut linked = r.linked.as_deref() == Some(url.as_str()) && r.tools.as_deref() == Some(tools::fingerprint());
    if i == 0 {
        if !crate::accounts::needs_sign_in(app) {
            // Overlap relay WebSocket handshake with hollow WebView2 bootstrap on normal startup.
            let (up_res, sign_res) = tokio::join!(
                async {
                    wait_up(app, i, &mut up).await?;
                    startup::set(app, Step::Connection, Progress::Done);
                    Ok::<(), Reason>(())
                },
                sign_in(app),
            );
            up_res?;
            sign_res?;
        } else {
            wait_up(app, i, &mut up).await?;
            startup::set(app, Step::Connection, Progress::Done);
            sign_in(app).await?;
        }
        // Recheck after the user finishes. No transport event can interrupt sign-in.
    }
    let mut retry = startup::retries(app, Step::Tools);
    loop {
        let mut link_verified = None;
        'retry: for round in 0usize.. {
            retry.borrow_and_update();
            // Gemini can only link (or use) us while the relay connection is up.
            wait_up(app, i, &mut up).await?;
            if linked && !*repair.borrow_and_update() { break 'retry; }
            // Serialize settings changes. An extra entry waits for its own page, so a parent
            // can be waiting in another page when its first subagent needs to link.
            let attempt = async {
                if i == 0 { startup::work(app, Step::Tools, "Waiting to open Gemini’s Connected Apps", 60); }
                let engine = Arc::new(if i == 0 { chat::settings_engine().await }
                    else { chat::settings_engine_on(gemini::Page::from_entry(i)).await });
                engine.check().map_err(|_| Reason::EngineWakeFailed)?;
                let (id, secret) = {
                    let mut g = conn.lock().unwrap();
                    // A refresh during a chat can resolve the 401 before we get the engine.
                    if linked && !*repair.borrow_and_update() { return Ok(Some(())); }
                    if !g.saved.entry(i).relay.as_ref().is_some_and(|saved| saved.secret == r.secret) { return Ok(None); }
                    if linked {
                        // Keep the pending repair on disk if the link is interrupted.
                        g.save_link(i, None).map_err(|e| Reason::saved_state(&e))?;
                        link_verified = None;
                        linked = false;
                        gemini::hollow::append_hollow_log(&format!("link e{} repair", i + 1));
                    }
                    (g.saved.entry(i).client_id.clone(), g.saved.entry(i).client_secret.clone())
                };
                connect_gemini(&engine, app, i, &url, (&id, &secret), &mut link_verified).await.map(Some)
            };
            // A dropped transport must be reported even while Google is waiting for sign-in or OAuth.
            // Dispatched page steps keep their guard until WebView2 finishes them.
            // A change from the up value just consumed by wait_up takes precedence.
            let result = tokio::select! {
                biased;
                changed = up.changed() => {
                    changed.map_err(|_| Reason::ConnectionStopped)?;
                    continue 'retry;
                }
                result = attempt => result,
            };
            match result {
                Ok(Some(())) => linked = true,
                Ok(None) => return Ok(()),
                Err(reason) => {
                    if i == 0 && reason == Reason::EngineWakeFailed { return Err(reason); }
                    if i != 0 && (reason == Reason::CustomAppRefused || !reason.retryable() && reason != Reason::EngineWakeFailed) {
                        return Err(reason);
                    }
                    report_connection_issue(app, i, reason);
                    if !reason.retryable() && reason != Reason::EngineWakeFailed { return std::future::pending().await; }
                    let pause = [60, 300, 900][round.min(2)];
                    let wait = async {
                        if i == 0 { startup::pause(&mut retry, pause).await; }
                        else { tokio::time::sleep(Duration::from_secs(pause)).await; }
                    };
                    tokio::select! {
                        changed = up.changed() => { changed.map_err(|_| Reason::ConnectionStopped)?; }
                        _ = wait => {}
                    }
                }
            }
        }
        say(app, i, "connected");
        chat::interaction::wake_queue();
        agents::wake();
        if i == 0 {
            accounts::linked(app);
            server::DEMAND.notify_one();
            report_relay_transport(app, i, up.borrow().as_ref().err().map(String::as_str), !*repair.borrow());
        }
        let refresh = refresh_connection(app);
        tokio::pin!(refresh);
        let mut refreshed = i != 0;
        // Google does not refresh after a 401 (seen 2026-11-30). The server signals when its
        // latest access token is refused.
        loop {
            tokio::select! {
                _ = &mut refresh, if !refreshed => refreshed = true,
                changed = up.changed() => {
                    changed.map_err(|_| Reason::ConnectionStopped)?;
                    let now = up.borrow_and_update().clone();
                    if matches!(&now, Err(error) if error == relay::OUTDATED) { return Err(Reason::RelayOutdated); }
                    let linked = !*repair.borrow();
                    report_relay_transport(app, i, now.as_ref().err().map(String::as_str), linked);
                    if now.is_ok() && linked {
                        say(app, i, "connected");
                        if i == 0 { server::DEMAND.notify_one(); }
                        chat::interaction::wake_queue();
                        agents::wake();
                    }
                }
                changed = repair.changed() => {
                    changed.map_err(|_| Reason::ConnectionStopped)?;
                    let pending = *repair.borrow_and_update();
                    report_relay_transport(app, i, up.borrow().as_ref().err().map(String::as_str), !pending);
                    if pending {
                        say(app, i, "repairing Gemini’s custom app");
                        break;
                    }
                }
            }
        }
    }
}

/// Until the relay connection is up, showing why it is not.
async fn wait_up(app: &AppHandle, i: usize, up: &mut tokio::sync::watch::Receiver<Result<(), String>>) -> Result<(), Reason> {
    loop {
        // Cloned out first: holding the watch's borrow across the await would block its sender.
        let now = up.borrow_and_update().clone();
        let Err(e) = now else { return Ok(()) };
        if e == relay::OUTDATED { return Err(Reason::RelayOutdated); }
        if i != 0 && e == relay::SETUP_AGAIN { return Err(Reason::RelayRefused); }
        report_relay_transport(app, i, Some(&e), false);
        up.changed().await.map_err(|_| Reason::ConnectionStopped)?;
    }
}

fn relay_problem(error: &str) -> Option<Reason> {
    match error {
        relay::CONNECTING | relay::PUBLISHING => None,
        relay::SETUP_AGAIN => Some(Reason::RelayRefused),
        relay::OUTDATED => Some(Reason::RelayOutdated),
        // Cloudflare is there, so another network does not help.
        _ if relay::refused_by_cloudflare(error) => Some(Reason::RelayAllowance),
        _ => Some(Reason::RelayUnavailable),
    }
}

fn report_relay_transport(app: &AppHandle, i: usize, error: Option<&str>, linked: bool) {
    if error == Some(relay::OUTDATED) { return; } // run_relay wakes the connection owner.
    if let Some(reason) = error.and_then(relay_problem) {
        report_connection_issue(app, i, reason);
        return;
    }
    match error {
        Some(relay::PUBLISHING) if i == 0 => {
            startup::work(app, startup::connection_step(app), "Waiting for Cloudflare to publish the stable address", 33);
            say(app, i, relay::PUBLISHING);
        }
        None if i == 0 && linked => startup::set(app, Step::Tools, Progress::Done),
        _ if i == 0 => startup::work(app, startup::connection_step(app), "Connecting to the stable address", 5),
        _ => {}
    }
}

#[test]
fn startup_distinguishes_relay_setup_from_an_outage() {
    assert_eq!(relay_problem(relay::CONNECTING), None);
    assert_eq!(relay_problem(relay::PUBLISHING), None);
    assert_eq!(relay_problem(relay::SETUP_AGAIN), Some(Reason::RelayRefused));
    assert_eq!(relay_problem(relay::OUTDATED), Some(Reason::RelayOutdated));
    assert_eq!(relay_problem("the relay answered 429"), Some(Reason::RelayAllowance));
    assert_eq!(relay_problem("dns"), Some(Reason::RelayUnavailable), "a reconnect that failed");
}

/// Link entry `i`, save the proof, then close the temporary real Gemini page.
async fn connect_gemini(engine: &Arc<chat::Engine>, app: &AppHandle, i: usize, url: &str, credentials: (&str, &str), link_verified: &mut Option<u64>) -> Result<(), Reason> {
    gemini::hollow::append_hollow_log(&format!("link e{} start", i + 1));
    let result: Result<(), Reason> = async {
        let (id, secret) = credentials;
        say(app, i, "connecting Gemini");
        if i == 0 { startup::work(app, Step::Tools, "Linking Gemini’s custom app", 60); }
        let page = engine.page();
        let attempt = if let Some(attempt) = *link_verified {
            attempt
        } else {
            let first = async {
                connect::prepare(engine, app, i).await?;
                connect::add(engine, app, i, url, id, secret).await
            }.await;
            let attempt = match first {
                Ok(attempt) => attempt,
                Err(reason) if matches!(reason, Reason::CustomAppRefused | Reason::CustomAppLinkFailed) => {
                    // One retry from a fresh page clears half-finished dialogs. Google refused entry 5 once and took
                    // it on the retry (2026-12-29), so only a refusal of the retry counts as its limit.
                    gemini::hollow::append_hollow_log(&format!("link e{} retry={reason:?}", i + 1));
                    if i == 0 { startup::work(app, Step::Tools, "Retrying Gemini’s custom app setup", 60); }
                    gemini::eval_on(app, page, format!("location.href = '{}'", connect::CHAT_URL), None).await.ok();
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    connect::prepare(engine, app, i).await?;
                    connect::add(engine, app, i, url, id, secret).await?
                }
                Err(reason) => return Err(reason),
            };
            *link_verified = Some(attempt);
            attempt
        };
        {
            let state = app.state::<server::Shared>();
            let mut g = state.lock().unwrap();
            if !g.confirm_link(i, attempt, url).map_err(|e| Reason::saved_state(&e))? {
                *link_verified = None;
                return Err(Reason::CustomAppLinkFailed);
            }
        }
        Ok(())
    }.await;
    let page = engine.page();
    match result {
        Ok(()) => {
            gemini::hollow::append_hollow_log(&format!("link e{} verified", i + 1));
            // Close only this temporary real Gemini page now that the custom app is linked, and clear
            // hollow connector caches so cYRIkd discovers the newly linked connector immediately.
            gemini::hollow::clear_caches();
            let _ = gemini::close_real_page(app, page).await;
            Ok(())
        }
        Err(reason) => {
            gemini::hollow::append_hollow_log(&format!("link e{} failed={reason:?}", i + 1));
            if !matches!(reason, Reason::SignInRequired | Reason::RobotCheck) {
                let _ = gemini::close_real_page(app, page).await;
            }
            Err(reason)
        }
    }
}

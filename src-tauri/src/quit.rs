//! Quit from the tray, or by closing the window when the app does not stay in the tray. While a reply
//! or a command runs, the main window asks once first.
use serde::Serialize;
use std::{sync::Mutex, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, Webview};

/// What a quit would end: chats Gemini works in (a subagent counts for its chat), and whether a shell
/// command runs.
#[derive(Clone, Debug, PartialEq, Serialize)]
struct Work { chats: usize, commands: bool }

/// When the window was last asked. Asked again within this time, the app quits: the question may not
/// have reached anyone.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
const ASK_AGAIN: Duration = Duration::from_secs(60);

fn asks(work: &Work, asked: Option<Instant>, now: Instant) -> bool {
    (work.chats > 0 || work.commands) && asked.is_none_or(|at| now.duration_since(at) >= ASK_AGAIN)
}

pub fn request(app: &AppHandle) {
    let work = Work { chats: crate::chat::working_chats(), commands: crate::shell::commands_running() };
    {
        let mut asked = ASKED.lock().unwrap();
        if asks(&work, *asked, Instant::now()) {
            *asked = Some(Instant::now());
            crate::show_main(app);
            let _ = app.emit_to("main", "quit-asked", work);
            return;
        }
    }
    now(app);
}

fn now(app: &AppHandle) {
    crate::chat::keep_all_text();
    if let Some(main) = app.get_webview_window("main") { let _ = main.hide(); }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::gemini::hollow::QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::gemini::hollow::stop_all(&app).await;
        app.exit(0);
    });
}

/// The answer to `quit-asked`: quit anyway, or keep running (a later Quit then asks again).
#[tauri::command]
pub fn quit_answer(app: AppHandle, webview: Webview, quit: bool) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if quit { now(&app); } else { *ASKED.lock().unwrap() = None; }
    Ok(())
}

#[test]
fn quit_asks_once_and_only_while_something_runs() {
    let (idle, chats, command) = (Work { chats: 0, commands: false }, Work { chats: 2, commands: false }, Work { chats: 0, commands: true });
    let start = Instant::now();
    assert!(!asks(&idle, None, start));
    assert!(asks(&chats, None, start) && asks(&command, None, start));
    assert!(!asks(&chats, Some(start), start + Duration::from_secs(5)), "Quit again while asked: it quits");
    assert!(asks(&chats, Some(start), start + ASK_AGAIN), "an old question does not count");
    assert_eq!(serde_json::to_value(&chats).unwrap(), serde_json::json!({ "chats": 2, "commands": false }));
}

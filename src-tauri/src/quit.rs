//! Quit from the tray, or by closing the window when the app does not stay in the tray. While a reply
//! or a command runs, the main window asks once first.
use serde::Serialize;
use std::{sync::Mutex, time::{Duration, Instant}};
use tauri::{AppHandle, Emitter, Manager, Webview};

/// What a quit would end: chats Gemini works in (a subagent counts for its chat), whether a command that ends with
/// the app runs, and one in the user's own terminal. `runners`: commands that can go on without the app.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
struct Work {
    chats: usize,
    commands: bool,
    terminal: bool,
    waiting: Vec<String>,
    until: Option<u64>,
    runners: Vec<String>,
}

/// When the window was last asked. Asked again within this time, the app quits: the question may not
/// have reached anyone.
static ASKED: Mutex<Option<Instant>> = Mutex::new(None);
const ASK_AGAIN: Duration = Duration::from_secs(60);

fn asks(work: &Work, asked: Option<Instant>, now: Instant) -> bool {
    if !work.runners.is_empty() { return true; }
    (work.chats > 0 || work.commands || work.terminal || !work.waiting.is_empty()) && asked.is_none_or(|at| now.duration_since(at) >= ASK_AGAIN)
}

pub fn request(app: &AppHandle) {
    let mut waiting = crate::chat::wake::looking();
    waiting.extend(crate::shell::news().into_keys());
    waiting.retain(|chat| crate::chat::wake::follows(chat, true));
    let work = Work {
        chats: crate::chat::working_chats(), commands: crate::shell::blocks_update(),
        terminal: crate::terminal::any_command_running(), waiting: waiting.into_iter().collect(),
        until: crate::chat::interaction::held_until(), runners: crate::shell::runners(),
    };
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
    crate::chat::journal::quit();
    crate::chat::keep_all_text();
    if let Some(main) = app.get_webview_window("main") { let _ = main.hide(); }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::gemini::hollow::QUITTING.store(true, std::sync::atomic::Ordering::Relaxed);
        crate::shell::shutdown_all();
        crate::gemini::hollow::stop_all(&app).await;
        let _ = tokio::time::timeout(Duration::from_secs(2), async {
            while crate::shell::blocks_update() { tokio::time::sleep(Duration::from_millis(50)).await; }
        }).await;
        app.exit(0);
    });
}

/// The answer to `quit-asked`: quit anyway, or keep running (a later Quit then asks again).
#[tauri::command]
pub fn quit_answer(app: AppHandle, webview: Webview, quit: bool, leave_running: Option<bool>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if quit {
        crate::shell::leave_runners(leave_running == Some(true));
        now(&app);
    } else { *ASKED.lock().unwrap() = None; }
    Ok(())
}

#[test]
fn quit_asks_once_and_only_while_something_runs() {
    let (idle, chats, command) = (Work::default(), Work { chats: 2, ..Default::default() }, Work { commands: true, ..Default::default() });
    let start = Instant::now();
    assert!(!asks(&idle, None, start));
    assert!(asks(&chats, None, start) && asks(&command, None, start));
    assert!(!asks(&chats, Some(start), start + Duration::from_secs(5)), "Quit again while asked: it quits");
    assert!(asks(&chats, Some(start), start + ASK_AGAIN), "an old question does not count");
    assert!(asks(&Work { waiting: vec!["task".into()], ..Default::default() }, None, start));
    assert!(asks(&Work { terminal: true, ..Default::default() }, None, start));
    assert!(asks(&Work { runners: vec!["test".into()], ..Default::default() }, Some(start), start));
}

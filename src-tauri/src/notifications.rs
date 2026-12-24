//! Windows toasts and their activation arguments. Only the chat title and fixed text leave the app.
use crate::api::{Notifications, ReplyNotifications};
use std::{path::Path, sync::{Mutex, atomic::{AtomicBool, Ordering::Relaxed}}};
use tauri::{AppHandle, Emitter, Manager, UserAttentionType};

const OPEN_ARG: &str = "--open-chat=";
const CHAT_URI: &str = "progravity-chat:";
#[cfg(windows)]
const OPEN_MAIN_URI: &str = "progravity-chat:tray";
static MAIN_FOCUSED: AtomicBool = AtomicBool::new(false);
static VIEWED_CHAT: Mutex<Option<String>> = Mutex::new(None);
static OPEN_CHAT: Mutex<(bool, Option<String>)> = Mutex::new((false, None));
#[cfg(windows)]
static CRITICAL_FLASH: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

fn valid_id(id: &str) -> bool {
    id.len() == 12 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn open_arg(arg: &str) -> Option<&str> {
    let value = arg.strip_prefix(OPEN_ARG)?;
    let id = value.strip_prefix(CHAT_URI).unwrap_or(value);
    valid_id(id).then_some(id)
}

pub fn init(app: &AppHandle, data: &Path) {
    let id = std::env::args_os()
        .skip(1)
        .find_map(|arg| open_arg(arg.to_str()?).map(str::to_owned));
    if let Some(chat) = id {
        OPEN_CHAT.lock().unwrap().1.get_or_insert(chat);
    }
    #[cfg(windows)]
    if let Err(e) = win::register(&app.config().identifier, data) {
        crate::log::add(format!("notifications: registration failed ({e})"));
    }
    #[cfg(not(windows))]
    let _ = (app, data);
}

pub fn second_launch(app: &AppHandle, args: &[String]) {
    let app = app.clone();
    let chat = args
        .iter()
        .skip(1)
        .find_map(|arg| open_arg(arg))
        .map(str::to_owned);
    let handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(chat) = chat {
            open_chat(&handle, chat);
        } else {
            crate::show_main(&handle);
        }
    });
}

pub fn open_chat(app: &AppHandle, chat: String) {
    if crate::store::chat_harness(&chat).is_some() { return; }
    crate::show_main(app);
    let mut open = OPEN_CHAT.lock().unwrap();
    if open.0 {
        if crate::store::is_owners(&chat) {
            let _ = app.emit_to("main", "open-chat", serde_json::json!({ "chat": chat }));
        }
    } else {
        open.1 = Some(chat);
    }
}

pub fn page_started() {
    set_viewed_chat(None);
    OPEN_CHAT.lock().unwrap().0 = false;
}

/// Call after subscribing to open-chat, so a launch can be delivered even while the UI loads.
#[tauri::command]
pub fn take_open_chat() -> Option<String> {
    let mut open = OPEN_CHAT.lock().unwrap();
    open.0 = true;
    open.1
        .take()
        .filter(|id| crate::store::is_owners(id))
}

pub fn set_viewed_chat(chat: Option<String>) {
    *VIEWED_CHAT.lock().unwrap() = chat;
}

// Starts hold the run lock, so they must not query Tauri's window synchronously.
pub fn main_focused() -> bool { MAIN_FOCUSED.load(Relaxed) }

pub fn set_main_focused(focused: bool) { MAIN_FOCUSED.store(focused, Relaxed); }

pub fn viewed() -> Option<String> { VIEWED_CHAT.lock().unwrap().clone() }

pub fn viewed_chat(chat: &str) -> bool {
    VIEWED_CHAT.lock().unwrap().as_deref() == Some(chat)
}

fn tray_note_enabled(settings: Notifications) -> bool {
    settings.replies != ReplyNotifications::Never || settings.approvals || settings.questions
}

pub fn show_tray_note(_app: &AppHandle) {
    #[cfg(windows)]
    {
        use crate::log::{record, Code, Event};
        match crate::api::claim_tray_note() {
            Ok(true) => {}
            Ok(false) => return,
            Err(_) => {
                record(Event::Code(Code::TrayNoteSaveFailed));
                return;
            }
        }
        if !tray_note_enabled(crate::api::settings().notifications) {
            record(Event::Code(Code::TrayNoteDisabled));
            return;
        }
        // Close runs on the main thread after hiding the window, so there is no taskbar flash.
        match win::show(
            &_app.config().identifier,
            OPEN_MAIN_URI,
            "Progravity is still running",
            "Open it from the tray icon. To quit, use Quit in the tray menu, or change this in Settings, General.",
        ) {
            Ok(true) => {}
            Ok(false) => record(Event::Code(Code::TrayNoteDisabled)),
            Err(_) => record(Event::Code(Code::TrayNoteFailed)),
        }
    }
}

#[derive(Clone, Copy)]
pub enum Event<'a> {
    Finished,
    Approval(&'a str),
    Question,
    Plan,
    Step,
    Failed(&'a str),
    AccountLimit,
    /// A deep_research report came in (true) or the research ended without one (false).
    Research(bool),
    /// A deep research plan waits for the user to start or change it.
    ResearchPlan,
    /// Background work has news, and Gemini goes on only when the user says so (chat/wake.rs).
    Waits,
    /// Every check of a pull request passed that Gemini was to fix (git/prs/watch.rs).
    Checks,
}

fn should_show(event: Event<'_>, settings: Notifications, foreground: bool, viewed: bool) -> bool {
    match event {
        Event::Finished | Event::Failed(_) | Event::Research(_) | Event::Checks => match settings.replies {
            ReplyNotifications::Never => false,
            ReplyNotifications::Background => !foreground,
            ReplyNotifications::Always => !foreground || !viewed,
        },
        Event::Approval(_) => settings.approvals && !foreground,
        Event::Question | Event::Plan | Event::Step | Event::ResearchPlan | Event::Waits => settings.questions && !foreground,
        Event::AccountLimit => false,
    }
}

fn attention(event: &Event<'_>) -> UserAttentionType {
    match event {
        Event::Finished | Event::Failed(_) | Event::Research(_) | Event::Checks => UserAttentionType::Informational,
        _ => UserAttentionType::Critical,
    }
}

pub fn stop_flash(window: &tauri::Window) {
    #[cfg(windows)]
    {
        CRITICAL_FLASH.store(false, std::sync::atomic::Ordering::Relaxed);
        win::stop_flash(window);
    }
    #[cfg(not(windows))]
    let _ = window.request_user_attention(None);
}

fn body(event: Event<'_>) -> Option<&'static str> {
    Some(match event {
        Event::Finished => "Gemini finished.",
        Event::Approval("exec_command" | "run_action" | "write_stdin") => {
            "Gemini needs your approval to run a command."
        }
        Event::Approval(_) => "Gemini needs your approval to use a tool.",
        Event::Question => "Gemini has a question for you.",
        Event::Plan => "Gemini needs your approval for its plan.",
        Event::Step => "Gemini has a step for you.",
        // Error details can include page text or filenames. Only fixed summaries go in a toast.
        Event::Failed(error) if error.starts_with("Gemini did not start answering") => {
            "Gemini stopped: no reply started."
        }
        Event::Failed(error) if error.starts_with("Gemini stopped without answering") => {
            "Gemini stopped: no answer."
        }
        Event::Failed(_) => "Gemini stopped: the reply failed.",
        Event::Research(true) => "Deep research finished. The report is in the project.",
        Event::Research(false) => "Deep research ended without a report.",
        Event::ResearchPlan => "Your research plan is ready. Start it or change it.",
        Event::Waits => "Background work ended. Its result waits for you.",
        Event::Checks => "All checks of the pull request passed.",
        Event::AccountLimit => return None,
    })
}

pub fn show(app: &AppHandle, chat: &str, event: Event<'_>) {
    if crate::store::chat_harness(chat).is_some() { return; }
    #[cfg(windows)]
    {
        // Copy only the safe summary before crossing to the UI thread.
        let attention = attention(&event);
        let message = body(event);
        // Retain the category only. The error and tool text can borrow the caller's stack.
        let event_kind = match event {
            Event::Failed(_) => Event::Failed(""),
            Event::Approval(_) => Event::Approval(""),
            Event::Finished => Event::Finished,
            Event::Question => Event::Question,
            Event::Plan => Event::Plan,
            Event::Step => Event::Step,
            Event::AccountLimit => Event::AccountLimit,
            Event::Research(done) => Event::Research(done),
            Event::ResearchPlan => Event::ResearchPlan,
            Event::Waits => Event::Waits,
            Event::Checks => Event::Checks,
        };
        let handle = app.clone();
        let chat = chat.to_owned();
        let _ = app.run_on_main_thread(move || {
            let Some(window) = handle.get_webview_window("main") else {
                return;
            };
            let (Ok(visible), Ok(minimized), Ok(focused)) = (
                window.is_visible(),
                window.is_minimized(),
                win::foreground(&window),
            ) else {
                return;
            };
            let foreground = visible && !minimized && focused;
            if !foreground {
                if matches!(attention, UserAttentionType::Critical) {
                    CRITICAL_FLASH.store(true, Relaxed);
                    let _ = window.request_user_attention(Some(attention));
                } else if !CRITICAL_FLASH.load(Relaxed) {
                    let _ = window.request_user_attention(Some(attention));
                }
            }
            let Some(message) = message else { return; };
            if !should_show(event_kind, crate::api::settings().notifications, foreground, viewed_chat(&chat)) {
                return;
            }
            let Some(title) = crate::store::title_alone(&chat) else {
                return;
            };
            if valid_id(&chat) {
                if let Err(e) = win::show(&handle.config().identifier, &format!("{CHAT_URI}{chat}"), &title, message) {
                    crate::log::add(format!("notifications: toast failed ({e})"));
                }
            }
        });
    }
    #[cfg(not(windows))]
    let _ = (
        app,
        chat,
        body(event),
        should_show(event, Notifications::default(), false, false),
    );
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::{
        ffi::{OsStr, OsString},
        os::windows::ffi::OsStrExt,
    };
    use windows::{
        core::{HSTRING, PCWSTR},
        Data::Xml::Dom::XmlDocument,
        Win32::{
            System::{
                Registry::{
                    RegCloseKey, RegCreateKeyExW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
                    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
                },
                WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED},
            },
            UI::{
                Shell::SetCurrentProcessExplicitAppUserModelID,
                WindowsAndMessaging::{FlashWindowEx, GetForegroundWindow, FLASHWINFO, FLASHW_STOP},
            },
        },
        UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    };

    pub fn foreground(window: &tauri::WebviewWindow) -> tauri::Result<bool> {
        let foreground = unsafe { GetForegroundWindow() };
        Ok(window.hwnd()?.0 == foreground.0)
    }

    pub fn stop_flash(window: &tauri::Window) {
        if let Ok(hwnd) = window.hwnd() {
            // Tao skips all attention requests for the active window, including cancellation.
            let info = FLASHWINFO { cbSize: std::mem::size_of::<FLASHWINFO>() as u32,
                hwnd, dwFlags: FLASHW_STOP, ..Default::default() };
            let _ = unsafe { FlashWindowEx(&info) };
        }
    }

    fn set_values(key: &str, values: &[(&str, &OsStr)]) -> windows::core::Result<()> {
        let mut handle = HKEY::default();
        let key = HSTRING::from(key);
        unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                &key,
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                None,
                &mut handle,
                None,
            )
            .ok()?;
            let result = values.iter().try_for_each(|(name, value)| {
                let bytes: Vec<u8> = value
                    .encode_wide()
                    .chain([0])
                    .flat_map(u16::to_le_bytes)
                    .collect();
                RegSetValueExW(handle, &HSTRING::from(*name), None, REG_SZ, Some(&bytes)).ok()
            });
            let _ = RegCloseKey(handle);
            result
        }
    }

    pub fn register(id: &str, data: &Path) -> Result<(), Box<dyn std::error::Error>> {
        unsafe {
            SetCurrentProcessExplicitAppUserModelID(&HSTRING::from(id))?;
        }
        let icon = data.join("notification-icon.png");
        // Rewritten when the app's icon changes, so an upgrade shows the new one.
        const ICON: &[u8] = include_bytes!("../icons/icon.png");
        if std::fs::read(&icon).ok().as_deref() != Some(ICON) {
            crate::store::write_atomic(&icon, ICON)?;
        }
        let mut command = OsString::from("\"");
        command.push(std::env::current_exe()?);
        command.push(format!("\" \"{OPEN_ARG}%1\""));
        let protocol = CHAT_URI.trim_end_matches(':');
        set_values(
            &format!("Software\\Classes\\{protocol}"),
            &[
                ("", OsStr::new("URL:Progravity chat")),
                ("URL Protocol", OsStr::new("")),
            ],
        )?;
        set_values(
            &format!("Software\\Classes\\{protocol}\\shell\\open\\command"),
            &[("", &command)],
        )?;
        set_values(
            &format!("Software\\Classes\\AppUserModelId\\{id}"),
            &[
                ("DisplayName", OsStr::new("Progravity")),
                ("IconUri", icon.as_os_str()),
                // A stub identity keeps protocol toasts in Action Center without a COM server.
                (
                    "CustomActivator",
                    OsStr::new("{AC1155F9-630D-43FD-9D35-568ED7555C21}"),
                ),
            ],
        )?;
        Ok(())
    }

    pub fn show(id: &str, launch: &str, title: &str, body: &str) -> windows::core::Result<bool> {
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED)?;
        }
        let result = (|| {
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id))?;
            if launch == OPEN_MAIN_URI && notifier.Setting()? != NotificationSetting::Enabled {
                return Ok(false);
            }
            let title: String = title
                .chars()
                .filter(|ch| !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}'))
                .collect();
            let title = title
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;");
            let xml = XmlDocument::new()?;
            xml.LoadXml(&HSTRING::from(format!(
                r#"<toast activationType="protocol" launch="{launch}"><visual><binding template="ToastGeneric"><text>{title}</text><text>{body}</text></binding></visual></toast>"#
            )))?;
            let toast = ToastNotification::CreateToastNotification(&xml)?;
            notifier.Show(&toast)?;
            Ok(true)
        })();
        unsafe {
            RoUninitialize();
        }
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toast_choices_and_legacy_settings() {
        use ReplyNotifications::{Always, Background, Never};
        let default = Notifications::default();
        let old: crate::api::Settings = serde_json::from_str(r#"{"notifications":false}"#).unwrap();
        assert_eq!(old.notifications.replies, Never);
        assert!(!old.notifications.approvals && !old.notifications.questions && old.keep_awake);
        assert!(!tray_note_enabled(old.notifications));
        assert!(tray_note_enabled(default));
        let legacy_on: crate::api::Settings = serde_json::from_str(r#"{"notifications":true}"#).unwrap();
        assert_eq!(legacy_on.notifications.replies, Background);
        assert!(legacy_on.notifications.approvals && legacy_on.notifications.questions);
        let new: crate::api::Settings = serde_json::from_str(
            r#"{"notifications":{"replies":"always","approvals":false,"questions":true},"keepAwake":false}"#,
        ).unwrap();
        let value = serde_json::to_value(&new).unwrap();
        assert_eq!(value["notifications"]["replies"], "always");
        assert_eq!(value["keepAwake"], false);
        assert_eq!(new.notifications.replies, Always);
        assert!(!should_show(Event::Finished, default, true, false));
        assert!(should_show(Event::Finished, default, false, true));
        assert!(!should_show(Event::Finished, old.notifications, false, false));
        assert!(should_show(Event::Failed(""), new.notifications, true, false));
        assert!(!should_show(Event::Failed(""), new.notifications, true, true));
        assert!(!should_show(Event::Approval("edit_file"), new.notifications, false, false));
        assert!(should_show(Event::Question, new.notifications, false, false));
        assert!(!should_show(Event::Plan, new.notifications, true, false));
        assert!(should_show(Event::Step, new.notifications, false, false));
    }

    #[test]
    fn notification_decisions_and_text() {
        let cases = [
            (Event::Finished, "Gemini finished."),
            (
                Event::Approval("exec_command"),
                "Gemini needs your approval to run a command.",
            ),
            (
                Event::Approval("edit_file"),
                "Gemini needs your approval to use a tool.",
            ),
            (Event::Question, "Gemini has a question for you."),
            (Event::Plan, "Gemini needs your approval for its plan."),
            (
                Event::Failed("Gemini did not start answering: private reply"),
                "Gemini stopped: no reply started.",
            ),
            (
                Event::Failed("private prompt"),
                "Gemini stopped: the reply failed.",
            ),
        ];
        for (event, expected) in cases {
            assert_eq!(body(event), Some(expected));
        }
        assert!(matches!(attention(&Event::Finished), UserAttentionType::Informational));
        assert!(matches!(attention(&Event::Failed("private detail")), UserAttentionType::Informational));
        assert!(matches!(attention(&Event::AccountLimit), UserAttentionType::Critical));
        let saved: crate::api::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(saved.notifications.replies, ReplyNotifications::Background);
        assert!(saved.notifications.approvals && saved.notifications.questions && saved.keep_awake);
        assert!(
            serde_json::from_str::<crate::api::Settings>(r#"{"notifications":"false"}"#).is_err()
        );
    }

    #[test]
    fn activation_takes_only_plain_chat_ids() {
        for arg in [
            "--open-chat=a1b2c3d4e5f6",
            "--open-chat=progravity-chat:a1b2c3d4e5f6",
        ] {
            assert_eq!(open_arg(arg), Some("a1b2c3d4e5f6"));
        }
        for arg in [
            "a1b2c3d4e5f6",
            "--open-chat=",
            "--open-chat=..\\b2c3d4e5f6",
            "--open-chat=progravity-chat:a1b2c3d4e5f6?x=y",
            "--open-chat=progravity-chat:tray",
            "--open-chat=a1b2c3d4e5fé",
        ] {
            assert_eq!(open_arg(arg), None, "{arg}");
        }
    }
}

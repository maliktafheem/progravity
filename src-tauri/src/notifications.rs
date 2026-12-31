//! Windows toasts and their activation arguments. Only the chat title and fixed text leave the app, and the start of
//! an answer when the user switched that on (`Notifications::preview`).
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

/// Another app started Progravity because it needs it (`progravity-cli acp`): in the tray, without its window.
pub const BACKGROUND: &str = "--background";

pub fn second_launch(app: &AppHandle, args: &[String]) {
    if args.iter().skip(1).any(|arg| arg == BACKGROUND) { return; }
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
        // Dispatch WinRT toast off the UI thread so COM activation never blocks the message loop.
        let id = _app.config().identifier.clone();
        std::thread::spawn(move || match win::show(
            &id,
            OPEN_MAIN_URI,
            "Progravity is still running",
            "Open it from the tray icon. To quit, use Quit in the tray menu, or change this in Settings, General.",
        ) {
            Ok(true) => {}
            Ok(false) => record(Event::Code(Code::TrayNoteDisabled)),
            Err(_) => record(Event::Code(Code::TrayNoteFailed)),
        });
    }
}

/// A new version of the app is out. The title bar offers it, so this is only for a user who looks at something else.
pub fn show_update(_app: &AppHandle, _version: &str) {
    #[cfg(windows)]
    {
        if main_focused() || !tray_note_enabled(crate::api::settings().notifications) { return; }
        let id = _app.config().identifier.clone();
        let title = format!("Progravity {_version} is out");
        std::thread::spawn(move || {
            if win::show(&id, OPEN_MAIN_URI, &title, "Open Progravity and press Update at the top to install it.").is_err() {
                crate::log::add("notifications: the update could not be shown".into());
            }
        });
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
    /// The project's automatic check failed, and Gemini does not go on with it (chat/autocheck.rs).
    CheckFailed,
}

/// A text as it may stand in a toast's XML.
#[cfg(any(windows, test))]
fn xml_text(text: &str) -> String {
    let text: String = text.chars().filter(|ch| !ch.is_control() && !matches!(ch, '\u{fffe}' | '\u{ffff}')).collect();
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn should_show(event: Event<'_>, settings: Notifications, foreground: bool, viewed: bool) -> bool {
    match event {
        Event::Finished | Event::Failed(_) | Event::Research(_) | Event::Checks | Event::CheckFailed => match settings.replies {
            ReplyNotifications::Never => false,
            ReplyNotifications::Background => !foreground,
            ReplyNotifications::Always => !foreground || !viewed,
        },
        Event::Approval(_) => settings.approvals && !foreground,
        Event::Question | Event::Plan | Event::Step | Event::ResearchPlan | Event::Waits => settings.questions && !foreground,
        Event::AccountLimit => false,
    }
}

/// What a Notification hook's matcher is compared with.
fn kind(event: Event<'_>) -> &'static str {
    match event {
        Event::Finished => "finished",
        Event::Failed(_) => "failed",
        Event::CheckFailed => "check_failed",
        Event::Approval(_) => "approval",
        Event::Question => "question",
        Event::Plan | Event::ResearchPlan => "plan",
        Event::Step => "step",
        Event::Waits => "waits",
        Event::Research(_) => "research",
        Event::Checks => "checks",
        Event::AccountLimit => "account_limit",
    }
}

fn attention(event: &Event<'_>) -> UserAttentionType {
    match event {
        Event::Finished | Event::Failed(_) | Event::Research(_) | Event::Checks | Event::CheckFailed => UserAttentionType::Informational,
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
        Event::Waits => "Gemini waits for you before it goes on.",
        Event::Checks => "All checks of the pull request passed.",
        Event::CheckFailed => "Gemini finished, but the check after its edits failed.",
        Event::AccountLimit => return None,
    })
}

/// Tests only: every notice, whatever the settings say.
#[cfg(test)]
pub(crate) static SHOWN: std::sync::Mutex<Vec<(String, Option<&'static str>)>> = std::sync::Mutex::new(vec![]);
/// Tests only: the start of the answer that the newest "finished" notice of a chat took along.
#[cfg(test)]
pub(crate) static PREVIEWED: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(vec![]);

/// The start of an answer for a notification: on one line, cut at a word, nothing that Windows would refuse.
fn preview(lines: &[String]) -> Option<String> {
    const MOST: usize = 140;
    let text: String = lines.join(" ").chars().filter(|c| !matches!(c, '\u{fffe}' | '\u{ffff}')).map(|c| if c.is_control() { ' ' } else { c }).collect();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() { return None; }
    let Some((end, _)) = text.char_indices().nth(MOST) else { return Some(text) };
    let cut = &text[..end];
    // A language without spaces is cut where the room ends.
    Some(format!("{}…", cut.rfind(' ').filter(|at| *at > end / 2).map_or(cut, |at| &cut[..at]).trim_end()))
}

/// Gemini finished. With the user's yes in Settings, the notice shows how its answer starts.
pub fn show_finished(app: &AppHandle, chat: &str, answer: impl FnOnce() -> Vec<String>) {
    let start = crate::api::settings().notifications.preview.then(|| preview(&answer())).flatten();
    show_with(app, chat, Event::Finished, start);
}

pub fn show(app: &AppHandle, chat: &str, event: Event<'_>) { show_with(app, chat, event, None); }

fn show_with(app: &AppHandle, chat: &str, event: Event<'_>, start: Option<String>) {
    // The app the user works in tells them about its chats.
    if crate::store::chat_harness(chat).is_some() || crate::connected::tells_itself(chat) && !matches!(event, Event::Waits) { return; }
    #[cfg(test)]
    {
        SHOWN.lock().unwrap().push((chat.into(), body(event)));
        if let Some(start) = &start { PREVIEWED.lock().unwrap().push((chat.into(), start.clone())); }
    }
    // The user's own way of being told, for example on a phone. It has the words of the notice and no more.
    if let (false, Some(text)) = (main_focused(), body(event)) {
        crate::hooks::notified(chat, kind(event), start.as_ref().map_or_else(|| text.into(), |start| format!("{text} {start}")));
    }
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
            Event::CheckFailed => Event::CheckFailed,
        };
        let handle = app.clone();
        let chat = chat.to_owned();
        // Read chat title and notification settings off the UI main thread so it never blocks on DATA.
        let notify_settings = crate::api::settings().notifications;
        let title = message.and_then(|_| crate::store::title_alone(&chat));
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
            let (Some(message), Some(title)) = (message, title) else { return; };
            if !should_show(event_kind, notify_settings, foreground, viewed_chat(&chat)) {
                return;
            }
            if valid_id(&chat) {
                let id = handle.config().identifier.clone();
                let launch = format!("{CHAT_URI}{chat}");
                let body = start.unwrap_or_else(|| message.to_owned());
                std::thread::spawn(move || {
                    if let Err(e) = win::show(&id, &launch, &title, &body) {
                        crate::log::add(format!("notifications: toast failed ({e})"));
                    }
                });
            }
        });
    }
    #[cfg(not(windows))]
    let _ = (
        app,
        chat,
        start,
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
                    RegCloseKey, RegCreateKeyExW, RegGetValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
                    KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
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

    fn value_matches(key: &HSTRING, name: &str, expected: &[u16]) -> bool {
        let mut buf = vec![0u16; expected.len().max(64)];
        let mut bytes = (buf.len() * 2) as u32;
        let ok = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                key,
                &HSTRING::from(name),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
            .is_ok()
        };
        if !ok { return false; }
        let units = (bytes as usize) / 2;
        units == expected.len() && buf[..units] == *expected
    }

    fn set_values(key: &str, values: &[(&str, &OsStr)]) -> windows::core::Result<()> {
        let key = HSTRING::from(key);
        let encoded: Vec<(&str, Vec<u16>)> = values
            .iter()
            .map(|(name, value)| (*name, value.encode_wide().chain([0]).collect()))
            .collect();
        // Skip HKCU writes on startup when every value is already registered verbatim.
        if encoded.iter().all(|(name, wide)| value_matches(&key, name, wide)) {
            return Ok(());
        }
        let mut handle = HKEY::default();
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
            let result = encoded.iter().try_for_each(|(name, wide)| {
                let bytes: Vec<u8> = wide.iter().flat_map(|u| u.to_le_bytes()).collect();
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
        let init_hr = unsafe { RoInitialize(RO_INIT_SINGLETHREADED) };
        let initialized = match init_hr {
            Ok(()) => true,
            // RPC_E_CHANGED_MODE (0x80010106): thread already has a WinRT/COM apartment; reuse it without uninitializing.
            Err(e) if e.code().0 as u32 == 0x80010106 => false,
            Err(e) => return Err(e),
        };
        let result = (|| {
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(id))?;
            if launch == OPEN_MAIN_URI && notifier.Setting()? != NotificationSetting::Enabled {
                return Ok(false);
            }
            let (title, body) = (super::xml_text(title), super::xml_text(body));
            let xml = XmlDocument::new()?;
            xml.LoadXml(&HSTRING::from(format!(
                r#"<toast activationType="protocol" launch="{launch}"><visual><binding template="ToastGeneric"><text>{title}</text><text>{body}</text></binding></visual></toast>"#
            )))?;
            let toast = ToastNotification::CreateToastNotification(&xml)?;
            notifier.Show(&toast)?;
            Ok(true)
        })();
        if initialized {
            unsafe {
                RoUninitialize();
            }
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
    fn a_preview_is_one_short_line_that_windows_can_show() {
        let lines = |t: &[&str]| t.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(preview(&lines(&["The build works.", "  Two\ttests\u{7} were wrong."])).unwrap(), "The build works. Two tests were wrong.");
        assert_eq!(preview(&lines(&["", " \u{ffff}"])), None);
        let long = preview(&[format!("{} end", "word ".repeat(60))]).unwrap();
        assert!(long.ends_with("word…") && long.chars().count() <= 141, "{long}");
        // Without spaces it is cut where the room ends, never inside a character.
        assert_eq!(preview(&["日".repeat(200)]).unwrap().chars().count(), 141);
        assert_eq!(xml_text("a <b> & \u{1b}[1m\"c\""), "a &lt;b&gt; &amp; [1m\"c\"");
        // Nobody gets it without having switched it on.
        assert!(!Notifications::default().preview);
        let saved: crate::api::Settings = serde_json::from_str(r#"{"notifications":{"replies":"always","approvals":true,"questions":true}}"#).unwrap();
        assert!(!saved.notifications.preview);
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

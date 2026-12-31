use tauri::{
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, Webview, WebviewUrl, WebviewWindow,
    WebviewWindowBuilder,
};
use crate::chat::{standing::Is, StandingChat};

pub fn allows(command: &str) -> bool {
    matches!(command, "tray_action" | "tray_resize" | "tray_chats")
}

static CHANGED: tokio::sync::Notify = tokio::sync::Notify::const_new();

pub fn wake(_app: &AppHandle) { CHANGED.notify_one(); }

#[derive(Debug, PartialEq, Eq)]
enum MainClose {
    Quit,
    Hide,
    HideAndNotify,
}

fn main_close(close_to_tray: bool, tray_note_shown: bool) -> MainClose {
    match (close_to_tray, tray_note_shown) {
        (false, _) => MainClose::Quit,
        (true, true) => MainClose::Hide,
        (true, false) => MainClose::HideAndNotify,
    }
}

pub fn close_main(window: &tauri::Window) {
    let settings = crate::api::settings();
    let action = main_close(settings.close_to_tray, settings.tray_note_shown);
    if action == MainClose::Quit {
        quit(window.app_handle());
    } else if window.hide().is_ok() {
        crate::notifications::set_main_focused(false);
        if action == MainClose::HideAndNotify {
            crate::notifications::show_tray_note(window.app_handle());
        }
    }
}

fn quit(app: &AppHandle) {
    crate::quit::request(app);
}

fn tooltip(chats: &[StandingChat]) -> String {
    let count = |is| chats.iter().filter(|c| c.standing.is == is).count();
    let part = |n, one: &str, many: &str| match n { 0 => None, 1 => Some(format!("1 chat {one}")), n => Some(format!("{n} chats {many}")) };
    let parts: Vec<_> = [part(count(Is::You), "waits for you", "wait for you"), part(count(Is::Failed), "failed", "failed"), part(count(Is::Works), "works", "work")].into_iter().flatten().collect();
    if parts.is_empty() { "Progravity".into() } else { format!("Progravity: {}", parts.join(", ")) }
}

pub fn install(app: &AppHandle) -> tauri::Result<()> {
    let mut tray = TrayIconBuilder::with_id("main")
        .tooltip("Progravity")
        .on_tray_icon_event(|tray, event| {
            let TrayIconEvent::Click {
                button,
                button_state: MouseButtonState::Up,
                position,
                ..
            } = event
            else {
                return;
            };
            let app = tray.app_handle();
            if !crate::startup::initialized(app) { return; }
            match button {
                MouseButton::Left => crate::show_main(app),
                MouseButton::Right => {
                    let app = app.clone();
                    tauri::async_runtime::spawn(async move {
                        // WebView2 window creation from Windows event callbacks can deadlock.
                        static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
                        let _opening = OPENING.lock().await;
                        if let Err(error) = open(&app, position) {
                            crate::log::add(format!("tray: {error}"));
                        }
                    });
                }
                _ => {}
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    let tray = tray.build(app)?;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while !crate::startup::initialized(&app) {
            CHANGED.notified().await;
        }
        let mut previous = vec![];
        loop {
            let chats = crate::chat::standing_chats();
            if chats != previous {
                let _ = tray.set_tooltip(Some(tooltip(&chats)));
                let _ = app.emit_to("tray", "tray-chats-changed", ());
                let _ = app.emit_to("main", "chat-stands", crate::chat::standing::all());
                previous = chats;
            }
            CHANGED.notified().await;
        }
    });
    Ok(())
}

fn open(app: &AppHandle, cursor: PhysicalPosition<f64>) -> Result<(), String> {
    if let Some(popup) = app.get_webview_window("tray") {
        return popup.set_focus().map_err(|e| e.to_string());
    }
    let monitor = app
        .monitor_from_point(cursor.x, cursor.y)
        .map_err(|e| e.to_string())?
        .ok_or("The tray monitor could not be found.")?;
    let area = monitor.work_area();
    let size = LogicalSize::new(240.0, 120.0).to_physical::<u32>(monitor.scale_factor());
    let width = size.width.min(area.size.width);
    let height = size.height.min(area.size.height);
    let x = (cursor.x.round() as i32 - width as i32).clamp(
        area.position.x,
        area.position.x + (area.size.width - width) as i32,
    );
    let y = (cursor.y.round() as i32 - height as i32).clamp(
        area.position.y,
        area.position.y + (area.size.height - height) as i32,
    );
    let popup =
        WebviewWindowBuilder::new(app, "tray", WebviewUrl::App("index.html?view=tray".into()))
            .title("Progravity")
            .decorations(false)
            .shadow(true)
            .inner_size(240.0, 120.0)
            .resizable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .focused(true)
            .visible(false)
            .browser_accelerator_keys(false)
            .general_autofill_enabled(false)
            .initialization_script("addEventListener('contextmenu', e => e.preventDefault());")
            .additional_browser_args(crate::gemini::browser_args())
            .data_directory(crate::store::data_dir()?)
            .build()
            .map_err(|e| e.to_string())?;
    let show = || -> tauri::Result<()> {
        close_on_escape(&popup)?;
        popup.set_position(PhysicalPosition::new(x, y))?;
        popup.set_size(tauri::PhysicalSize::new(width, height))?;
        popup.show()?;
        popup.set_focus()
    };
    if let Err(error) = show() {
        let _ = popup.destroy();
        return Err(error.to_string());
    }
    Ok(())
}

#[cfg(windows)]
fn close_on_escape(popup: &WebviewWindow) -> tauri::Result<()> {
    use webview2_com::{
        AcceleratorKeyPressedEventHandler,
        Microsoft::Web::WebView2::Win32::{
            COREWEBVIEW2_KEY_EVENT_KIND, COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN,
        },
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
    let window = popup.clone();
    popup.with_webview(move |wv| unsafe {
        let handler = AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                let (mut key, mut kind) = (0, COREWEBVIEW2_KEY_EVENT_KIND::default());
                args.VirtualKey(&mut key)?;
                args.KeyEventKind(&mut kind)?;
                if key == u32::from(VK_ESCAPE.0) && kind == COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN {
                    args.SetHandled(true)?;
                    let window = window.clone();
                    tauri::async_runtime::spawn(async move {
                        let _ = window.destroy();
                    });
                }
            }
            Ok(())
        }));
        if let Err(error) = wv.controller().add_AcceleratorKeyPressed(&handler, &mut 0) {
            crate::log::add(format!("tray: Escape handler: {error}"));
        }
    })
}

#[cfg(not(windows))]
fn close_on_escape(_: &WebviewWindow) -> tauri::Result<()> {
    Ok(())
}

fn tray_window(webview: &Webview) -> Result<tauri::Window, String> {
    if webview.label() != "tray" {
        return Err("This command is only available in the tray.".into());
    }
    Ok(webview.window())
}

#[tauri::command]
pub fn tray_chats(webview: Webview) -> Result<Vec<StandingChat>, String> {
    tray_window(&webview)?;
    Ok(crate::chat::standing_chats())
}

#[tauri::command]
pub fn tray_action(webview: Webview, action: String, chat: Option<String>) -> Result<(), String> {
    let window = tray_window(&webview)?;
    match action.as_str() {
        "open" => {
            crate::show_main(webview.app_handle());
            let _ = window.destroy();
        }
        "open-chat" => {
            let chat = chat.filter(|id| crate::chat::standing_chats().iter().any(|c| c.chat == *id))
                .ok_or("Nothing goes on in that chat any more.")?;
            crate::notifications::open_chat(webview.app_handle(), chat);
            let _ = window.destroy();
        }
        "quit" => quit(webview.app_handle()),
        "ask" => {
            crate::ask::toggle(webview.app_handle());
            let _ = window.destroy();
        }
        // Esc in the menu.
        "close" => { let _ = window.destroy(); }
        _ => return Err("Unknown tray action.".into()),
    }
    Ok(())
}

#[tauri::command]
pub fn tray_resize(webview: Webview, height: f64) -> Result<(), String> {
    let window = tray_window(&webview)?;
    if !height.is_finite() {
        return Err("Invalid tray height.".into());
    }
    let resize = || -> tauri::Result<()> {
        let Some(monitor) = window.current_monitor()? else {
            return Ok(());
        };
        let area = monitor.work_area();
        let position = window.outer_position()?;
        let size = window.inner_size()?;
        let bottom = position.y + window.outer_size()?.height as i32;
        let height = ((height.clamp(60.0, 520.0) * monitor.scale_factor()).round() as i32)
            .min((bottom - area.position.y).max(1));
        window.set_size(tauri::PhysicalSize::new(size.width, height as u32))?;
        window.set_position(PhysicalPosition::new(position.x, bottom - height))
    };
    resize().map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn main_close_uses_saved_settings() {
        use super::{main_close, MainClose::*};
        let old: crate::api::Settings = serde_json::from_str("{}").unwrap();
        assert_eq!(main_close(old.close_to_tray, old.tray_note_shown), HideAndNotify);
        assert_eq!(main_close(true, true), Hide);
        assert_eq!(main_close(false, false), Quit);
        let saved: crate::api::Settings =
            serde_json::from_str(r#"{"closeToTray":false,"trayNoteShown":true}"#).unwrap();
        assert_eq!(main_close(saved.close_to_tray, saved.tray_note_shown), Quit);
        let json = serde_json::to_value(saved).unwrap();
        assert_eq!(json["closeToTray"], false);
        assert_eq!(json["trayNoteShown"], true);
    }

    #[test]
    fn tray_commands_and_waiting_tooltip() {
        assert!(super::allows("tray_action"));
        assert!(super::allows("tray_resize"));
        assert!(super::allows("tray_chats"));
        assert!(!super::allows("project_add"));
        assert!(!super::allows("plugin:opener|open_url"));
        use super::{Is, StandingChat};
        let chats = |all: &[Is]| all.iter().map(|&is| StandingChat { chat: String::new(), title: String::new(),
            standing: crate::chat::standing::Standing { is, why: String::new(), until: None } }).collect::<Vec<_>>();
        assert_eq!(super::tooltip(&[]), "Progravity");
        assert_eq!(super::tooltip(&chats(&[Is::You, Is::Waits])), "Progravity: 1 chat waits for you");
        assert_eq!(super::tooltip(&chats(&[Is::You, Is::You, Is::Failed, Is::Works])), "Progravity: 2 chats wait for you, 1 chat failed, 1 chat works");
    }
}

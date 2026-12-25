//! Ask from anywhere: a shortcut that works in every program opens a small message box over it. What is written there
//! starts a new chat like any other, and the box closes again. The box is a window of its own that exists only while
//! it is open, and can reach only the commands below.
use crate::{api, chat, store};
use serde_json::{json, Value};
use std::sync::Mutex;
use tauri::{AppHandle, LogicalSize, Manager, PhysicalPosition, Webview, WebviewUrl, WebviewWindowBuilder};

pub fn allows(command: &str) -> bool { matches!(command, "ask_state" | "ask_send" | "ask_open" | "ask_resize" | "ask_close") }

/// No program known to us uses it, and Windows does not either: Alt+Space alone opens a window's menu, and Ctrl+Alt
/// types letters on many keyboards.
pub const DEFAULT: &str = "Alt+Shift+Space";
const LABEL: &str = "ask";
const WIDTH: f64 = 640.0;

const ALT: u32 = 1;
const CTRL: u32 = 2;
const SHIFT: u32 = 4;

/// A combination as Windows takes it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Combo { mods: u32, key: u32 }

impl std::fmt::Display for Combo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for (bit, name) in [(CTRL, "Ctrl+"), (ALT, "Alt+"), (SHIFT, "Shift+")] { if self.mods & bit != 0 { f.write_str(name)?; } }
        match self.key {
            0x20 => f.write_str("Space"),
            f_key @ 0x70..=0x7B => write!(f, "F{}", f_key - 0x6F),
            key => write!(f, "{}", char::from_u32(key).unwrap_or('?')),
        }
    }
}

/// `text` as a combination that takes nothing away from Windows or from what most programs share.
fn parse(text: &str) -> Result<Combo, String> {
    let (mut mods, mut key) = (0, None);
    for part in text.split('+').map(str::trim) {
        let bit = match part.to_ascii_lowercase().as_str() { "ctrl" => CTRL, "alt" => ALT, "shift" => SHIFT, _ => 0 };
        if bit != 0 { mods |= bit; continue; }
        let code = match (part.as_bytes(), part.strip_prefix(['F', 'f']).and_then(|n| n.parse::<u32>().ok())) {
            (_, Some(n @ 1..=12)) => 0x6F + n,
            ([c], _) if c.is_ascii_alphanumeric() => u32::from(c.to_ascii_uppercase()),
            _ if part.eq_ignore_ascii_case("space") => 0x20,
            _ => return Err("Use a letter, a digit, Space or F1 to F12 with it.".into()),
        };
        if key.replace(code).is_some() { return Err("Use one key with Ctrl, Alt and Shift.".into()); }
    }
    let key = key.ok_or("Press a key together with Ctrl, Alt or Shift.")?;
    if mods.count_ones() < 2 { return Err("Use at least two of Ctrl, Alt and Shift, so no other program loses a shortcut.".into()); }
    if mods == CTRL | SHIFT { return Err("Many programs use Ctrl+Shift with a key. Add Alt, or use Alt+Shift.".into()); }
    Ok(Combo { mods, key })
}

/// Why the saved combination does not work now.
static PROBLEM: Mutex<Option<String>> = Mutex::new(None);
const TAKEN: &str = "Another program uses this combination. Choose another one.";

/// The shortcut as Settings shows it.
fn state() -> Value {
    let s = api::settings();
    json!({ "on": s.ask_anywhere, "shortcut": s.ask_shortcut, "problem": *PROBLEM.lock().unwrap() })
}

/// Listen for the saved combination, once the app runs.
pub fn install(app: &AppHandle) {
    keys::start(app.clone());
    let s = api::settings();
    let wanted = s.ask_anywhere.then(|| parse(&s.ask_shortcut));
    let problem = match wanted {
        None => None,
        Some(Err(e)) => Some(e),
        Some(Ok(combo)) => (!keys::listen(Some(combo))).then(|| TAKEN.to_owned()),
    };
    if problem.is_some() { crate::log::add("ask: the shortcut is taken".into()); }
    *PROBLEM.lock().unwrap() = problem;
}

#[tauri::command]
pub fn ask_shortcut_get(webview: Webview) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    Ok(state())
}

/// The user switches it on or off or picks another combination. One that another program has is not taken, and the
/// one before goes on.
#[tauri::command(async)]
pub fn ask_shortcut_set(webview: Webview, on: bool, shortcut: String) -> Result<Value, String> {
    crate::attach::main_only(&webview)?;
    change(on, &shortcut, keys::listen)
}

fn change(on: bool, shortcut: &str, listen: impl Fn(Option<Combo>) -> bool) -> Result<Value, String> {
    let combo = parse(shortcut)?;
    let before = api::settings();
    if !listen(on.then_some(combo)) {
        if before.ask_anywhere { if let Ok(old) = parse(&before.ask_shortcut) { listen(Some(old)); } }
        return Err(TAKEN.into());
    }
    api::update_settings(|s| (s.ask_anywhere, s.ask_shortcut) = (on, combo.to_string()))?;
    *PROBLEM.lock().unwrap() = None;
    Ok(state())
}

/// The combination was pressed, or "Ask Gemini" in the tray menu: open the box, or close it when it is in front.
pub fn toggle(app: &AppHandle) {
    if !crate::startup::initialized(app) { crate::show_main(app); return; }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        static OPENING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());
        let _opening = OPENING.lock().await;
        if let Some(window) = app.get_webview_window(LABEL) {
            let _ = if window.is_focused().unwrap_or(false) { window.destroy() } else { window.set_focus() };
            return;
        }
        if let Err(e) = open(&app) { crate::log::add(format!("ask: {e}")); }
    });
}

/// In the upper part of the screen where the pointer is.
fn open(app: &AppHandle) -> Result<(), String> {
    let text = |e: tauri::Error| e.to_string();
    let monitor = app.cursor_position().ok().and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or(app.primary_monitor().map_err(text)?).ok_or("No screen was found.")?;
    let area = monitor.work_area();
    let size = LogicalSize::new(WIDTH, 132.0).to_physical::<u32>(monitor.scale_factor());
    let width = size.width.min(area.size.width);
    let x = area.position.x + (area.size.width - width) as i32 / 2;
    let y = area.position.y + (f64::from(area.size.height) * 0.22) as i32;
    let window = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("index.html?view=ask".into()))
        .title("Ask Gemini")
        .decorations(false)
        .shadow(true)
        .inner_size(WIDTH, 132.0)
        .resizable(false)
        .always_on_top(true)
        .skip_taskbar(true)
        .focused(true)
        .visible(false)
        .browser_accelerator_keys(false)
        .general_autofill_enabled(false)
        .initialization_script("addEventListener('contextmenu', e => e.preventDefault());")
        .additional_browser_args(crate::gemini::browser_args())
        .data_directory(store::data_dir()?)
        .build().map_err(text)?;
    let show = || -> tauri::Result<()> {
        window.set_position(PhysicalPosition::new(x, y))?;
        window.set_size(tauri::PhysicalSize::new(width, size.height))?;
        window.show()?;
        window.set_focus()
    };
    show().map_err(|e| { let _ = window.destroy(); e.to_string() })
}

fn own(webview: &Webview) -> Result<tauri::Window, String> {
    if webview.label() != LABEL { return Err("This command is only available in the message box.".into()); }
    Ok(webview.window())
}

/// The projects to choose from, the chats without a project first.
#[tauri::command]
pub fn ask_state(webview: Webview) -> Result<Value, String> {
    own(&webview)?;
    Ok(json!({ "projects": store::projects().iter().filter(|p| p.id != store::PLAIN)
        .map(|p| json!({ "id": p.id, "name": p.name })).collect::<Vec<_>>() }))
}

/// Send the message as a new chat. It starts at once, or when the reply that runs now ends.
#[tauri::command(async)]
pub fn ask_send(app: AppHandle, webview: Webview, project: String, text: String, mode: Option<String>, level: Option<String>, permission: chat::Permission) -> Result<Value, String> {
    own(&webview)?;
    chat::ask_anywhere(&app, project, text, mode, level, permission)
}

/// Show a chat that was started here in the app's own window.
#[tauri::command]
pub fn ask_open(webview: Webview, chat: Option<String>) -> Result<(), String> {
    let window = own(&webview)?;
    match chat { Some(chat) => crate::notifications::open_chat(webview.app_handle(), chat), None => crate::show_main(webview.app_handle()) }
    let _ = window.destroy();
    Ok(())
}

#[tauri::command]
pub fn ask_close(webview: Webview) -> Result<(), String> {
    let _ = own(&webview)?.destroy();
    Ok(())
}

/// The box fits its text and its list of projects.
#[tauri::command]
pub fn ask_resize(webview: Webview, height: f64) -> Result<(), String> {
    let window = own(&webview)?;
    if !height.is_finite() { return Err("Invalid height.".into()); }
    let resize = || -> tauri::Result<()> {
        let Some(monitor) = window.current_monitor()? else { return Ok(()) };
        let area = monitor.work_area();
        let room = (area.position.y + area.size.height as i32 - window.outer_position()?.y).max(1);
        let height = ((height.clamp(60.0, 640.0) * monitor.scale_factor()).round() as i32).min(room);
        window.set_size(tauri::PhysicalSize::new(window.inner_size()?.width, height as u32))
    };
    resize().map_err(|e| e.to_string())
}

/// A shortcut for the whole system belongs to the thread that registered it, which then waits for its message.
#[cfg(windows)]
mod keys {
    use super::Combo;
    use std::sync::{mpsc, Mutex, OnceLock};
    use windows::Win32::{Foundation::{LPARAM, WPARAM}, System::Threading::GetCurrentThreadId, UI::{
        Input::KeyboardAndMouse::{RegisterHotKey, UnregisterHotKey, HOT_KEY_MODIFIERS, MOD_NOREPEAT},
        WindowsAndMessaging::{GetMessageW, PeekMessageW, PostThreadMessageW, MSG, PM_NOREMOVE, WM_APP, WM_HOTKEY},
    }};

    const ID: i32 = 1;
    static THREAD: OnceLock<u32> = OnceLock::new();
    type Job = (Option<Combo>, mpsc::Sender<bool>);
    static JOB: Mutex<Option<Job>> = Mutex::new(None);

    pub fn start(app: tauri::AppHandle) {
        let (ready, id) = mpsc::channel();
        let thread = std::thread::Builder::new().name("shortcut".into()).spawn(move || unsafe {
            let mut msg = MSG::default();
            // This makes the thread's message queue, so nothing posted to it is lost.
            let _ = PeekMessageW(&mut msg, None, WM_APP, WM_APP, PM_NOREMOVE);
            let _ = ready.send(GetCurrentThreadId());
            let mut held = false;
            while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
                if msg.message == WM_HOTKEY { super::toggle(&app); }
                if msg.message != WM_APP { continue; }
                let Some((want, answer)) = JOB.lock().unwrap().take() else { continue };
                if held { let _ = UnregisterHotKey(None, ID); }
                let taken = want.map(|c| RegisterHotKey(None, ID, HOT_KEY_MODIFIERS(c.mods) | MOD_NOREPEAT, c.key).is_ok());
                held = taken == Some(true);
                let _ = answer.send(taken != Some(false));
            }
        });
        if thread.is_ok() { if let Ok(id) = id.recv() { let _ = THREAD.set(id); } }
    }

    /// Listen for `want` from now on, or for nothing. False when another program has it.
    pub fn listen(want: Option<Combo>) -> bool {
        static ONE: Mutex<()> = Mutex::new(());
        let _one = ONE.lock().unwrap();
        let Some(thread) = THREAD.get() else { return want.is_none() };
        let (answer, heard) = mpsc::channel();
        *JOB.lock().unwrap() = Some((want, answer));
        unsafe { PostThreadMessageW(*thread, WM_APP, WPARAM(0), LPARAM(0)) }.is_ok()
            && heard.recv_timeout(std::time::Duration::from_secs(2)).unwrap_or(false)
    }
}

#[cfg(not(windows))]
mod keys {
    pub fn start(_: tauri::AppHandle) {}
    pub fn listen(_: Option<super::Combo>) -> bool { true }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_combination_never_takes_what_windows_or_most_programs_use() {
        for (text, as_kept) in [(DEFAULT, DEFAULT), ("shift + alt+space", DEFAULT), ("alt+ctrl+g", "Ctrl+Alt+G"), ("Ctrl+Alt+Shift+F12", "Ctrl+Alt+Shift+F12"), ("Alt+Shift+7", "Alt+Shift+7")] {
            assert_eq!(parse(text).unwrap().to_string(), as_kept);
        }
        assert_eq!(parse(DEFAULT).unwrap(), Combo { mods: ALT | SHIFT, key: 0x20 });
        for bad in ["", "Space", "Ctrl+C", "Alt+Space", "Alt+F4", "Shift+A", "Ctrl+Shift+T", "Ctrl+Alt", "Ctrl+Alt+Delete", "Ctrl+Alt+Tab", "Win+Alt+K", "Ctrl+Alt+A+B", "Ctrl+Alt+F13", "Ctrl+Alt+é"] {
            assert!(parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_combination_that_is_taken_leaves_the_one_before() {
        let _settings = api::test_settings(|s| (s.ask_anywhere, s.ask_shortcut) = (true, DEFAULT.into()));
        let heard = Mutex::new(vec![]);
        let listen = |free: bool| { let heard = &heard; move |c: Option<Combo>| { heard.lock().unwrap().push(c.map(|c| c.to_string())); free } };
        assert_eq!(change(true, "Ctrl+Alt+G", listen(false)).unwrap_err(), TAKEN);
        assert_eq!(std::mem::take(&mut *heard.lock().unwrap()), [Some("Ctrl+Alt+G".into()), Some(DEFAULT.into())]);
        assert_eq!(api::settings().ask_shortcut, DEFAULT);
        assert!(change(true, "Ctrl+Shift+G", listen(true)).is_err());
        assert!(heard.lock().unwrap().is_empty(), "a refused one is not even tried");
    }

    #[test]
    fn the_box_reaches_its_own_commands_only() {
        for command in ["ask_state", "ask_send", "ask_open", "ask_resize", "ask_close"] { assert!(allows(command)); }
        for command in ["ask_shortcut_set", "chat_send", "settings_set", "tray_action"] { assert!(!allows(command)); }
    }
}

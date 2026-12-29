use serde::Deserialize;
use tauri::{Webview, WebviewWindow, WindowEvent};

#[derive(Deserialize)]
pub struct SnapRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[cfg(any(windows, test))]
impl SnapRect {
    fn physical(&self, scale: f64) -> Option<[i32; 4]> {
        let edges = [self.x, self.y, self.x + self.width, self.y + self.height]
            .map(|edge| (edge * scale).round());
        if !edges
            .into_iter()
            .all(|edge| (0.0..=f64::from(i32::MAX)).contains(&edge))
        {
            return None;
        }
        let [left, top, right, bottom] = edges.map(|edge| edge as i32);
        (right > left && bottom > top).then_some([left, top, right - left, bottom - top])
    }
}

#[tauri::command]
pub fn chrome_snap(webview: Webview, rect: Option<SnapRect>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    #[cfg(windows)]
    return native::snap(&webview, rect);
    #[cfg(not(windows))]
    {
        let _ = rect;
        Ok(())
    }
}

#[tauri::command]
pub fn context_menu_pick(webview: Webview, id: u64, command: Option<i32>) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    #[cfg(windows)]
    native::finish(Some((id, command)));
    #[cfg(not(windows))]
    let _ = (id, command);
    Ok(())
}

/// Spelling suggestions for a word the user right-clicked in a text field: WebView2 hands its own
/// suggestions to a custom menu without their text (seen live, 2026-12-04), so the menu asks
/// Windows' spell checker in the user's language. Empty when the word is spelled right.
#[tauri::command]
pub async fn spell_suggest(webview: Webview, word: String) -> Result<Vec<String>, String> {
    crate::attach::main_only(&webview)?;
    if word.is_empty() || word.chars().count() > 64 || word.chars().any(char::is_whitespace) { return Ok(vec![]); }
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || spelling::suggest(&word)).await.map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    Ok(vec![])
}

/// "Add to dictionary": Windows' own user dictionary, shared with other apps.
#[tauri::command]
pub async fn spell_add(webview: Webview, word: String) -> Result<(), String> {
    crate::attach::main_only(&webview)?;
    if word.is_empty() || word.chars().count() > 64 || word.chars().any(char::is_whitespace) { return Err("Not a word.".into()); }
    #[cfg(windows)]
    return tauri::async_runtime::spawn_blocking(move || spelling::add(&word)).await.map_err(|e| e.to_string())?;
    #[cfg(not(windows))]
    Ok(())
}

#[cfg(windows)]
mod spelling {
    use windows::{
        core::{HSTRING, PWSTR},
        Win32::{
            Globalization::{GetUserDefaultLocaleName, ISpellChecker, ISpellCheckerFactory, SpellCheckerFactory},
            System::Com::{CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
        },
    };

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe { CoUninitialize(); }
            }
        }
    }

    fn checker() -> Result<(ComGuard, ISpellChecker), String> {
        unsafe {
            // A blocking-pool thread: balance CoInitializeEx with CoUninitialize unless already in another apartment.
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let guard = ComGuard(hr.is_ok());
            let factory: ISpellCheckerFactory = CoCreateInstance(&SpellCheckerFactory, None, CLSCTX_INPROC_SERVER).map_err(|e| e.message())?;
            let mut buf = [0u16; 85];
            let n = GetUserDefaultLocaleName(&mut buf);
            let user = HSTRING::from_wide(&buf[..(n.max(1) - 1) as usize]);
            for lang in [user, HSTRING::from("en-US")] {
                if factory.IsSupported(&lang).is_ok_and(|b| b.as_bool()) {
                    return factory.CreateSpellChecker(&lang).map(|c| (guard, c)).map_err(|e| e.message());
                }
            }
            Err("No spell checker for this language.".into())
        }
    }

    pub fn suggest(word: &str) -> Result<Vec<String>, String> {
        let (_com, c) = checker()?;
        let word = HSTRING::from(word);
        unsafe {
            let mut error = None;
            if c.Check(&word).map_err(|e| e.message())?.Next(&mut error).is_err() || error.is_none() { return Ok(vec![]); }
            let list = c.Suggest(&word).map_err(|e| e.message())?;
            let mut out = vec![];
            while out.len() < 5 {
                let (mut one, mut got) = ([PWSTR::null()], 0u32);
                if list.Next(&mut one, Some(&mut got)).is_err() || got == 0 { break; }
                out.push(webview2_com::take_pwstr(one[0]));
            }
            Ok(out)
        }
    }

    pub fn add(word: &str) -> Result<(), String> {
        let (_com, c) = checker()?;
        unsafe { c.Add(&HSTRING::from(word)).map_err(|e| e.message()) }
    }
}

pub fn install(window: &WebviewWindow) -> tauri::Result<()> {
    #[cfg(windows)]
    native::install(window)?;
    #[cfg(not(windows))]
    let _ = window;
    Ok(())
}

pub fn page_started() {
    #[cfg(windows)]
    {
        native::finish(None);
        native::remove_snap();
    }
}

pub fn main_event(event: &WindowEvent) {
    #[cfg(windows)]
    match event {
        WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. } => native::raise_snap(),
        WindowEvent::Focused(false) => native::finish(None),
        _ => {}
    }
    #[cfg(not(windows))]
    let _ = event;
}

#[cfg(windows)]
#[path = "chrome/native.rs"]
mod native;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scales_both_edges_and_rejects_invalid_rectangles() {
        let mut rect = SnapRect {
            x: 10.4,
            y: 1.0,
            width: 45.8,
            height: 35.0,
        };
        assert_eq!(rect.physical(1.25), Some([13, 1, 57, 44]));
        assert_eq!(rect.physical(1.5), Some([16, 2, 68, 52]));
        rect.width = 0.1;
        assert_eq!(rect.physical(1.5), None);
        rect.x = f64::NAN;
        assert_eq!(rect.physical(1.5), None);
    }
}

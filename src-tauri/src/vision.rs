//! Live looks: Gemini sees a project image or PDF (view_media) or a screenshot (screenshot) during
//! a reply and gets its answer as the tool result. Tool results reach Gemini as text only, and its
//! page takes no input during a reply (both measured, docs/research/token-counting.md), so a free
//! extra page opens the file in a temporary chat, which stays out of the history, asks the
//! question and reads the answer. Measured 2026-12-04 on 4 Hydrogen Low: 9-11 s from a cold page,
//! exact for a screenshot's text, a scanned two-page PDF and shapes with their colours and places.
use crate::{attach::MediaUploads, chat::{self, Admit}, gemini::Page, log};
use serde_json::{json, Value};
use std::{sync::{atomic::{AtomicBool, Ordering}, Arc}, time::{Duration, Instant}};

/// Time kept for the result's way back to Gemini before its tool-call deadline.
const MARGIN: Duration = Duration::from_secs(2);

pub(crate) mod preview;

/// Set when the tool call stops waiting for its look (Stop, the deadline, or Gemini dropping the
/// request). A step already running in the page cannot be recalled, so the look runs in its own
/// task that keeps the page until that step ends, and then stops before the next one.
struct Cancel(Arc<AtomicBool>);

impl Drop for Cancel {
    fn drop(&mut self) { self.0.store(true, Ordering::SeqCst); }
}

fn screenshot_window(args: &Value) -> Result<Option<String>, String> {
    args.get("window").map(|value| {
        value.as_str().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned)
            .ok_or_else(|| "window must be a nonempty title fragment. Omit it to capture every screen.".into())
    }).transpose()
}

async fn stage(a: &Admit, tool: &str, args: &Value) -> Result<(MediaUploads, Value), String> {
    if tool == "screenshot" {
        let window = screenshot_window(args)?;
        // PrintWindow can stay blocked after the caller's deadline. One window capture may run
        // at a time, on a thread that does not hold up Tokio's shutdown. Desktop capture is separate.
        static WINDOW: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        static DESKTOP: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
        let slot = if window.is_some() { &WINDOW } else { &DESKTOP };
        return capture_on_thread(slot, window, capture::png)?.await.map_err(|e| e.to_string())?;
    }
    let rel = args["path"].as_str().ok_or("path is missing.")?.to_string();
    let (root, shown) = (a.project.clone(), rel.clone());
    let staged = tokio::task::spawn_blocking(move || {
        crate::tools::check_workspace_root(&root)?;
        let ignores = crate::agent_files::ProjectIgnores::new(&root);
        MediaUploads::stage(vec![crate::tools::project_media(&root, &rel, &ignores)?])
    }).await.map_err(|e| e.to_string())??;
    Ok((staged, json!({ "path": shown })))
}

type StagedCapture = Result<(MediaUploads, Value), String>;

fn capture_on_thread(slot: &'static tokio::sync::Semaphore, window: Option<String>,
                     capture: impl FnOnce(Option<&str>) -> Result<(String, Vec<u8>), String> + Send + 'static)
                     -> Result<tokio::sync::oneshot::Receiver<StagedCapture>, String> {
    let permit = slot.try_acquire().map_err(|_| "A previous screenshot is still being captured.")?;
    let (send, receive) = tokio::sync::oneshot::channel();
    std::thread::Builder::new().name("screenshot".into()).spawn(move || {
        let _permit = permit;
        let result = capture(window.as_deref()).and_then(|(title, png)| {
            if send.is_closed() { return Err(chat::STOPPED.into()); }
            Ok((MediaUploads::written("screenshot.png", &png)?, json!({ "window": title })))
        });
        let _ = send.send(result);
    }).map_err(|e| e.to_string())?;
    Ok(receive)
}

/// A look whose tool call had to answer before Gemini finished. It keeps its page and runs on; the
/// next call with the same chat, tool, file or window and question takes its answer, so a slow look
/// never fails on the 55 s a tool call gets (owner, 2026-12-14). Dropped with its turn.
struct Pending {
    key: String,
    turn: u64,
    look: tokio::task::JoinHandle<Result<String, String>>,
    cancel: Cancel,
    previews: tokio::task::JoinHandle<Vec<String>>,
    result: Value,
    page: Page,
    t0: Instant,
}

static PENDING: std::sync::Mutex<Vec<Pending>> = std::sync::Mutex::new(Vec::new());

/// The look waiting under `key` for this turn, after dropping those of finished turns.
fn take_pending(key: &str, turn: u64) -> Option<Pending> {
    let mut pending = PENDING.lock().unwrap();
    for stale in pending.extract_if(.., |p| !chat::turn_active(p.turn)).collect::<Vec<_>>() {
        // Its cancel flag drops here; the previews nobody will show are removed once drawn.
        tokio::spawn(async move { if let Ok(images) = stale.previews.await { preview::remove(&images); } });
    }
    let i = pending.iter().position(|p| p.key == key && p.turn == turn)?;
    Some(pending.swap_remove(i))
}

fn look_key(chat: &str, tool: &str, args: &Value, question: &str) -> String {
    json!([chat, tool, args.get("path"), args.get("window"), question]).to_string()
}

/// view_media with a question, and screenshot.
pub async fn call(a: &Admit, tool: &str, args: &Value) -> Result<Value, String> {
    let question = args["question"].as_str().map(str::trim).filter(|q| !q.is_empty())
        .ok_or(if tool == "screenshot" { "question is missing. Say what you need to know from the screenshot." }
               else { "question is missing. Say what you need to know about the file, or set attach to true to get the file with the next message." })?
        .to_string();
    let end = a.deadline.checked_sub(MARGIN).unwrap_or(a.deadline);
    let key = look_key(&a.dest.chat, tool, args, &question);
    let mut p = match take_pending(&key, a.dest.turn) {
        Some(p) => p,
        None => start(a, tool, args, question, end, key).await?,
    };
    let answer = tokio::select! {
        biased;
        _ = chat::wait_for_stop(a.dest.turn) => Err(chat::STOPPED.to_string()),
        r = tokio::time::timeout_at(end.into(), &mut p.look) => match r {
            Ok(Ok(answer)) => answer,
            Ok(Err(e)) => Err(format!("The look failed ({e}).")),
            Err(_) => {
                let secs = p.t0.elapsed().as_secs();
                let mut result = p.result.clone();
                result["running"] = json!(true);
                result["note"] = json!(format!("Gemini has been looking for {secs} s and is not done yet. Call {tool} again with exactly the same arguments to get the answer."));
                log::add(format!("look: {} still looking after {secs} s", p.page.label()));
                PENDING.lock().unwrap().push(p);
                return Ok(result);
            }
        },
    };
    let Pending { cancel, previews, mut result, page, t0, .. } = p;
    drop(cancel);
    log::add(format!("look: {} {} in {} ms", page.label(), if answer.is_ok() { "answered" } else { "failed" }, t0.elapsed().as_millis()));
    // Usually done long before the answer; a failed look keeps none.
    let images = tokio::time::timeout(Duration::from_secs(3), previews).await.ok().and_then(Result::ok).unwrap_or_default();
    let answer = match answer {
        Ok(answer) => answer,
        Err(e) => {
            preview::remove(&images);
            return Err(e);
        }
    };
    result["answer"] = json!(answer);
    if !images.is_empty() { result["images"] = json!(images); }
    Ok(result)
}

/// Stage the file or screenshot and start the look on a lent page.
async fn start(a: &Admit, tool: &str, args: &Value, question: String, end: Instant, key: String) -> Result<Pending, String> {
    let (files, result) = tokio::select! {
        biased;
        _ = chat::wait_for_stop(a.dest.turn) => return Err(chat::STOPPED.into()),
        _ = tokio::time::sleep_until(end.into()) => return Err("Preparing the file for Gemini took too long.".into()),
        staged = stage(a, tool, args) => staged?,
    };
    let lent = chat::lend_page().ok_or("All extra Gemini pages are busy. Try again when a page is free.")?;
    // The trace shows what Gemini saw. Drawn while Gemini looks, from the same staged copy.
    let files = Arc::new(files);
    let previews = {
        let (chat, files) = (a.dest.chat.clone(), files.clone());
        tokio::task::spawn_blocking(move || preview::make(&chat, &files.files))
    };
    let page = lent.page();
    let t0 = Instant::now();
    let cancelled = Arc::new(AtomicBool::new(false));
    let cancel = Cancel(cancelled.clone());
    let turn = a.dest.turn;
    let look = tokio::spawn(async move {
        let app = chat::app().ok_or("The Gemini engine is not initialized.")?;
        let live = || {
            if cancelled.load(Ordering::SeqCst) || !chat::turn_active(turn) {
                Err("The look was cancelled.".to_string())
            } else { Ok(()) }
        };
        live()?;
        let _keep_lent = lent;
        ask(&app, page, &files, &question, t0, live).await
    });
    Ok(Pending { key, turn, look, cancel, previews, result, page, t0 })
}

/// Ask Gemini `question` about `files` in a temporary chat on `page`; its answer as Markdown.
/// Every step checks `cancelled` first.
async fn ask(app: &tauri::AppHandle, page: Page, files: &MediaUploads,
             question: &str, t0: Instant, live: impl Fn() -> Result<(), String>) -> Result<String, String> {
    use crate::gemini::hollow::{self, HollowAttachment, HollowTurnRequest};

    live()?;
    let catalog = hollow::models(app).await?;
    let (model_hex_id, mode, think) = crate::gemini::protocol::look_model_choice(&catalog)?;
    let mut attachments: Vec<HollowAttachment> = Vec::new();
    for f in &files.files {
        live()?;
        let bytes = std::fs::read(&f.path)
            .map_err(|e| format!("Could not read media file '{}': {e}", f.name))?;
        let lower = f.name.to_lowercase();
        let mime = if lower.ends_with(".png") { "image/png" }
            else if lower.ends_with(".jpg") || lower.ends_with(".jpeg") { "image/jpeg" }
            else if lower.ends_with(".webp") { "image/webp" }
            else if lower.ends_with(".pdf") { "application/pdf" }
            else if f.image { "image/png" }
            else { "application/octet-stream" };
        attachments.push(hollow::upload_bytes(app, &f.name, mime, &bytes).await?);
    }
    live()?;
    let req = HollowTurnRequest {
        prompt: question.to_string(),
        model_hex_id,
        mode,
        think,
        temporary: true,
        attachments,
        // Only a guard against a stream that never ends: a slow look carries over between calls.
        timeout_secs: Some(600),
        ..Default::default()
    };
    let res = hollow::run_turn_streaming(app, req, None, |_| {}, || live().is_err()).await?;
    if res.stopped {
        return Err("Stopped.".into());
    }
    if let Some(limit) = res.usage_limit {
        return Err(format!("Gemini usage limit: {limit}"));
    }
    if !res.ok {
        return Err(res.status_error.unwrap_or_else(|| "Gemini reported an error while looking. Try again.".into()));
    }
    let blocks = crate::gemini::blocks::markdown_to_blocks(&res.text);
    let answer = look_answer(&blocks)?;
    log::add(format!(
        "look: hollow {} on {} in {} ms",
        page.label(),
        res.model_name.as_deref().unwrap_or("?"),
        t0.elapsed().as_millis()
    ));
    Ok(answer)
}

fn look_answer(blocks: &Value) -> Result<String, String> {
    if chat::gemini_failed(blocks) { return Err("Gemini reported an error while looking. Try again.".into()); }
    let answer = crate::agents::blocks_text(blocks);
    if answer.trim().is_empty() { return Err("Gemini returned an empty answer.".into()); }
    Ok(answer)
}

#[cfg(windows)]
mod capture {
    use windows::Win32::{
        Foundation::{HWND, LPARAM, RECT},
        Graphics::{Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS}, Gdi::*},
        Storage::Xps::{PrintWindow, PRINT_WINDOW_FLAGS},
        UI::{HiDpi::{GetWindowDpiAwarenessContext, SetThreadDpiAwarenessContext}, WindowsAndMessaging::*},
    };
    use windows::core::BOOL;

    /// Draw a window even when other windows cover it, including GPU-drawn content.
    const PW_RENDERFULLCONTENT: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
    // An RGB PNG of this many pixels fits the 100 MB attachment limit even if it compresses poorly.
    const MAX_PIXELS: u64 = 32_000_000;

    fn capture_bytes(w: i32, h: i32) -> Result<usize, String> {
        if w <= 0 || h <= 0 { return Err("The capture area has no size.".into()); }
        let pixels = u64::from(w as u32) * u64::from(h as u32);
        if pixels > MAX_PIXELS {
            return Err("The capture area exceeds 32 megapixels. Choose a smaller window.".into());
        }
        Ok(pixels as usize * 4)
    }

    fn desktop_bounds() -> Result<RECT, String> {
        unsafe extern "system" fn each(_: HMONITOR, _: HDC, rect: *mut RECT, data: LPARAM) -> BOOL {
            let bounds = unsafe { &mut *(data.0 as *mut Option<RECT>) };
            let rect = unsafe { *rect };
            *bounds = Some(match *bounds {
                Some(b) => RECT { left: b.left.min(rect.left), top: b.top.min(rect.top),
                                  right: b.right.max(rect.right), bottom: b.bottom.max(rect.bottom) },
                None => rect,
            });
            true.into()
        }
        let mut bounds: Option<RECT> = None;
        // Virtual-screen coordinates can be negative. System metrics are not per-monitor DPI aware.
        if !unsafe { EnumDisplayMonitors(None, None, Some(each), LPARAM(&raw mut bounds as isize)) }.as_bool() {
            return Err("Windows could not enumerate the displays.".into());
        }
        bounds.ok_or_else(|| "No desktop displays were found.".into())
    }

    /// Visible top-level windows with a title, front to back.
    fn windows() -> Vec<(HWND, String)> {
        unsafe extern "system" fn each(hwnd: HWND, list: LPARAM) -> BOOL {
            let list = unsafe { &mut *(list.0 as *mut Vec<(HWND, String)>) };
            let mut cloaked = 0u32;
            // Windows keeps some apps' windows "visible" but cloaked (hidden by the system).
            let hidden = unsafe { DwmGetWindowAttribute(hwnd, DWMWA_CLOAKED, (&raw mut cloaked).cast(), 4) }.is_ok() && cloaked != 0;
            if unsafe { IsWindowVisible(hwnd) }.as_bool() && !hidden {
                let mut buf = [0u16; 512];
                let n = unsafe { GetWindowTextW(hwnd, &mut buf) };
                if n > 0 { list.push((hwnd, String::from_utf16_lossy(&buf[..n as usize]))); }
            }
            true.into()
        }
        let mut list = vec![];
        let _ = unsafe { EnumWindows(Some(each), LPARAM(&raw mut list as isize)) };
        list
    }

    /// A PNG of the first window whose title contains `window` (any case), or of every screen.
    /// Returns the window's title (empty for the screen) and the picture.
    pub fn png(window: Option<&str>) -> Result<(String, Vec<u8>), String> {
        let Some(window) = window else {
            let r = desktop_bounds()?;
            let (w, h) = (r.right - r.left, r.bottom - r.top);
            return Ok((String::new(), encode(grab(None, r.left, r.top, w, h)?, w, h, None)?));
        };
        let wanted = window.to_lowercase();
        let list = windows();
        let Some((hwnd, title)) = list.iter().find(|(_, t)| t.to_lowercase().contains(&wanted)) else {
            return Err("No visible window matches the requested title. Ask the user for its title.".into());
        };
        if unsafe { IsIconic(*hwnd) }.as_bool() {
            return Err(format!("\"{title}\" is minimized. Ask the user to restore it, then try again."));
        }
        // What the user sees: the visible frame, without the invisible resize borders, at the size
        // the app draws. PrintWindow draws an app that is not DPI aware at its own smaller size, which
        // Windows then scales up on screen (2026-12-04: a black band filled the rest).
        let (mut outer, mut frame, mut drawn) = (RECT::default(), RECT::default(), RECT::default());
        unsafe { GetWindowRect(*hwnd, &mut outer) }.map_err(|e| e.to_string())?;
        if unsafe { DwmGetWindowAttribute(*hwnd, DWMWA_EXTENDED_FRAME_BOUNDS, (&raw mut frame).cast(), size_of::<RECT>() as u32) }.is_err() {
            frame = outer;
        }
        let rgb = unsafe {
            let before = SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(*hwnd));
            let result = GetWindowRect(*hwnd, &mut drawn).map_err(|e| e.to_string())
                .and_then(|()| grab(Some(*hwnd), 0, 0, drawn.right - drawn.left, drawn.bottom - drawn.top));
            if !before.0.is_null() { SetThreadDpiAwarenessContext(before); }
            result?
        };
        let (w, h) = (drawn.right - drawn.left, drawn.bottom - drawn.top);
        Ok((title.clone(), encode(rgb, w, h, Some(visible_part(outer, frame, w, h)))?))
    }

    /// The part of a window drawn at `w` x `h` that is its visible `frame` on screen (both screen
    /// rectangles in physical pixels).
    fn visible_part(outer: RECT, frame: RECT, w: i32, h: i32) -> RECT {
        let (ow, oh) = (f64::from((outer.right - outer.left).max(1)), f64::from((outer.bottom - outer.top).max(1)));
        let x = |v: i32| ((f64::from(v - outer.left) * f64::from(w) / ow).round() as i32).clamp(0, w);
        let y = |v: i32| ((f64::from(v - outer.top) * f64::from(h) / oh).round() as i32).clamp(0, h);
        let r = RECT { left: x(frame.left), top: y(frame.top), right: x(frame.right), bottom: y(frame.bottom) };
        if r.right - r.left < 1 || r.bottom - r.top < 1 { RECT { left: 0, top: 0, right: w, bottom: h } } else { r }
    }

    /// Copy a window (PrintWindow) or a part of the screen (BitBlt) as RGB rows.
    fn grab(hwnd: Option<HWND>, x: i32, y: i32, w: i32, h: i32) -> Result<Vec<u8>, String> {
        let bytes = capture_bytes(w, h)?;
        let mut bgra = Vec::<u8>::new();
        unsafe {
            let screen = GetDC(None);
            if screen.is_invalid() { return Err("The screen device context is unavailable.".into()); }
            let dc = CreateCompatibleDC(Some(screen));
            let bitmap = if dc.is_invalid() { HBITMAP::default() } else { CreateCompatibleBitmap(screen, w, h) };
            let copied = !bitmap.is_invalid() && {
                let old = SelectObject(dc, bitmap.into());
                let drawn = !old.is_invalid() && match hwnd {
                    Some(hwnd) => PrintWindow(hwnd, dc, PW_RENDERFULLCONTENT).as_bool(),
                    None => BitBlt(dc, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT).is_ok(),
                };
                let restored = !old.is_invalid() && !SelectObject(dc, old).is_invalid();
                let mut info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32,
                    biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
                if drawn && restored {
                    bgra.resize(bytes, 0);
                    GetDIBits(screen, bitmap, 0, h as u32, Some(bgra.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS) == h
                } else { false }
            };
            if !dc.is_invalid() { let _ = DeleteDC(dc); }
            if !bitmap.is_invalid() { let _ = DeleteObject(bitmap.into()); }
            ReleaseDC(None, screen);
            if !copied { return Err("The screenshot could not be taken.".into()); }
        }
        let pixels = bgra.len() / 4;
        for i in 0..pixels {
            let rgb = [bgra[4 * i + 2], bgra[4 * i + 1], bgra[4 * i]];
            bgra[3 * i..3 * i + 3].copy_from_slice(&rgb);
        }
        bgra.truncate(pixels * 3);
        Ok(bgra)
    }

    /// RGB rows of `w` x `h` as a PNG, cut to `part` when given.
    fn encode(rgb: Vec<u8>, w: i32, h: i32, part: Option<RECT>) -> Result<Vec<u8>, String> {
        let p = part.unwrap_or(RECT { left: 0, top: 0, right: w, bottom: h });
        let (cw, ch) = (p.right - p.left, p.bottom - p.top);
        let rgb = if (cw, ch) == (w, h) { rgb } else {
            let row = w as usize * 3;
            (p.top as usize..p.bottom as usize).flat_map(|y| {
                let start = y * row + p.left as usize * 3;
                rgb[start..start + cw as usize * 3].iter().copied()
            }).collect()
        };
        let mut out = vec![];
        let mut encoder = png::Encoder::new(&mut out, cw as u32, ch as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(png::Compression::Fast);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgb).map_err(|e| e.to_string())?;
        writer.finish().map_err(|e| e.to_string())?;
        Ok(out)
    }

    #[test]
    fn a_window_is_cut_to_its_visible_frame_at_the_size_it_drew() {
        let r = |left, top, right, bottom| RECT { left, top, right, bottom };
        // DPI aware at 125 %: 7-pixel invisible borders left, right and bottom.
        let part = visible_part(r(100, 50, 814, 457), r(107, 50, 807, 450), 714, 407);
        assert_eq!((part.left, part.top, part.right, part.bottom), (7, 0, 707, 400));
        // Not DPI aware: drawn at 80 % of its size on screen.
        let part = visible_part(r(-700, 0, 0, 400), r(-690, 0, -10, 390), 560, 320);
        assert_eq!((part.left, part.top, part.right, part.bottom), (8, 0, 552, 312));
        // A frame Windows could not give: the whole drawing.
        let part = visible_part(r(0, 0, 10, 10), r(5, 5, 5, 5), 10, 10);
        assert_eq!((part.left, part.top, part.right, part.bottom), (0, 0, 10, 10));
        let png = encode(vec![9; 4 * 3 * 3], 4, 3, Some(r(1, 1, 3, 3))).unwrap();
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']));
    }

    #[test]
    fn capture_size_is_bounded_before_allocation() {
        assert_eq!(capture_bytes(7680, 2160).unwrap(), 66_355_200);
        assert!(capture_bytes(0, 10).is_err());
        assert!(capture_bytes(8000, 4001).is_err());
        assert!(capture_bytes(i32::MAX, i32::MAX).is_err());
    }
}

#[cfg(not(windows))]
mod capture {
    pub fn png(_: Option<&str>) -> Result<(String, Vec<u8>), String> {
        Err("Screenshots work on Windows only.".into())
    }
}

#[cfg(all(test, windows))]
#[test]
fn takes_the_screen_and_keeps_unmatched_window_titles_private() {
    let (title, png) = capture::png(None).unwrap();
    assert!(title.is_empty());
    assert!(png.starts_with(&[0x89, b'P', b'N', b'G']), "a PNG file");
    let e = capture::png(Some("no window has this title 7f3a")).unwrap_err();
    assert_eq!(e, "No visible window matches the requested title. Ask the user for its title.");
}

#[test]
fn a_bad_window_argument_never_captures_the_desktop() {
    assert_eq!(screenshot_window(&json!({})).unwrap(), None);
    assert_eq!(screenshot_window(&json!({ "window": " title " })).unwrap().as_deref(), Some("title"));
    for window in [json!(" "), Value::Null, json!(42)] {
        assert!(screenshot_window(&json!({ "window": window })).is_err());
    }
}

#[tokio::test]
async fn a_dropped_capture_keeps_its_slot_until_the_native_call_returns() {
    static SLOT: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);
    let (finish, finished) = std::sync::mpsc::channel();
    let waiting = capture_on_thread(&SLOT, None, move |_| {
        finished.recv().unwrap();
        Err("capture completed".into())
    }).unwrap();
    drop(waiting);
    assert!(capture_on_thread(&SLOT, None, |_| panic!("second capture started")).is_err());
    finish.send(()).unwrap();
    let _available = tokio::time::timeout(Duration::from_secs(2), SLOT.acquire()).await.unwrap().unwrap();
}

#[test]
fn a_gemini_error_does_not_count_as_a_successful_look() {
    let blocks = |text| json!([{ "t": "p", "c": [{ "s": text }] }]);
    assert!(look_answer(&blocks("Sorry, something went wrong. Please try your request again.")).is_err());
    assert!(look_answer(&json!([])).is_err());
    assert_eq!(look_answer(&blocks("The bottom square is blue.")).unwrap(), "The bottom square is blue.");
}

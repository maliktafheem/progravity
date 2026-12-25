use super::SnapRect;
use serde::Serialize;
use serde_json::json;
use std::{
    cell::{Cell, RefCell},
    mem::size_of,
    time::Duration,
};
use tauri::{AppHandle, Emitter, EventTarget, Manager, Webview, WebviewWindow};
use webview2_com::{
    take_pwstr, ContextMenuRequestedEventHandler, Microsoft::Web::WebView2::Win32::*,
};
use windows::{
    core::{w, Interface, PWSTR},
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{GetStockObject, ValidateRect, HBRUSH, NULL_BRUSH},
        System::{LibraryLoader::GetModuleHandleW, Threading::GetCurrentThreadId},
        UI::{
            Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK},
            Input::KeyboardAndMouse::{
                ReleaseCapture, SetCapture, TrackMouseEvent, TME_LEAVE, TME_NONCLIENT,
                TRACKMOUSEEVENT,
            },
            WindowsAndMessaging::*,
        },
    },
};

struct Overlay {
    parent: HWND,
    child: HWND,
    app: AppHandle,
    hover: bool,
    pressed: bool,
}

thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
    static REGISTERED: Cell<bool> = const { Cell::new(false) };
    static MENU_ID: Cell<u64> = const { Cell::new(0) };
    static PENDING: RefCell<Option<Pending>> = const { RefCell::new(None) };
    static WIN_EVENT_HOOKS: RefCell<Vec<HWINEVENTHOOK>> = const { RefCell::new(Vec::new()) };
}

pub fn install(window: &WebviewWindow) -> tauri::Result<()> {
    let main = window.clone();
    window.with_webview(move |wv| unsafe {
        let register = || -> windows::core::Result<()> {
            let controller = wv.controller();
            let core: ICoreWebView2_11 = controller.CoreWebView2()?.cast()?;
            let handler = ContextMenuRequestedEventHandler::create(Box::new(move |_, args| {
                if let Some(args) = args {
                    request_menu(&main, &controller, args)?;
                }
                Ok(())
            }));
            core.add_ContextMenuRequested(&handler, &mut 0)
        };
        if let Err(error) = register() {
            crate::log::add(format!("chrome: context menu: {error}"));
        }
        // WebView2's host is a child of our HWND. Unhook any prior hooks (e.g. main window rebuild)
        // before installing new ones so HWINEVENTHOOK handles never leak.
        WIN_EVENT_HOOKS.with_borrow_mut(|hooks| {
            for hook in hooks.drain(..) {
                let _ = UnhookWinEvent(hook);
            }
            for (first, last) in [
                (EVENT_OBJECT_CREATE, EVENT_OBJECT_REORDER),
                (EVENT_OBJECT_PARENTCHANGE, EVENT_OBJECT_PARENTCHANGE),
            ] {
                let hook = SetWinEventHook(
                    first,
                    last,
                    None,
                    Some(children_changed),
                    std::process::id(),
                    GetCurrentThreadId(),
                    WINEVENT_OUTOFCONTEXT,
                );
                if hook.is_invalid() {
                    crate::log::add("chrome: could not watch child window order".into());
                } else {
                    hooks.push(hook);
                }
            }
        });
        remove_snap();
    })
}

unsafe extern "system" fn children_changed(
    _: HWINEVENTHOOK,
    _: u32,
    hwnd: HWND,
    object: i32,
    child: i32,
    _: u32,
    _: u32,
) {
    if object != OBJID_WINDOW.0 || child != 0 || hwnd.0.is_null() {
        return;
    }
    let relevant = OVERLAY.with_borrow(|overlay| {
        overlay.as_ref().is_some_and(|overlay| {
            hwnd == overlay.parent
                || (hwnd != overlay.child && GetParent(hwnd).ok() == Some(overlay.parent))
        })
    });
    if relevant {
        raise_snap();
    }
}

pub fn snap(webview: &Webview, rect: Option<SnapRect>) -> Result<(), String> {
    let Some(rect) = rect else {
        remove_snap();
        return Ok(());
    };
    let window = webview.window();
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let [x, y, width, height] = rect
        .physical(scale)
        .ok_or("Invalid maximize button bounds.")?;
    let parent = window.hwnd().map_err(|e| e.to_string())?;
    let mut client = RECT::default();
    unsafe { GetClientRect(parent, &mut client) }.map_err(|e| e.to_string())?;
    if x >= client.right || y >= client.bottom {
        remove_snap();
        return Ok(());
    }
    let result = || -> windows::core::Result<()> {
        if OVERLAY.with_borrow(|overlay| overlay.as_ref().is_some_and(|o| o.parent != parent)) {
            remove_snap();
        }
        let child =
            match OVERLAY.with_borrow(|overlay| overlay.as_ref().map(|overlay| overlay.child)) {
                Some(child) => child,
                None => unsafe {
                    let instance = HINSTANCE(GetModuleHandleW(None)?.0);
                    if !REGISTERED.get() {
                        let class = WNDCLASSW {
                            lpfnWndProc: Some(overlay_proc),
                            hInstance: instance,
                            hbrBackground: HBRUSH(GetStockObject(NULL_BRUSH).0),
                            hCursor: LoadCursorW(None, IDC_ARROW)?,
                            lpszClassName: w!("ProgravitySnapButton"),
                            ..Default::default()
                        };
                        if RegisterClassW(&class) == 0 {
                            return Err(windows::core::Error::from_thread());
                        }
                        REGISTERED.set(true);
                    }
                    let child = CreateWindowExW(
                        WINDOW_EX_STYLE(0),
                        w!("ProgravitySnapButton"),
                        w!(""),
                        WS_CHILD | WS_CLIPSIBLINGS,
                        x,
                        y,
                        width,
                        height,
                        Some(parent),
                        None,
                        Some(instance),
                        None,
                    )?;
                    OVERLAY.replace(Some(Overlay {
                        parent,
                        child,
                        app: webview.app_handle().clone(),
                        hover: false,
                        pressed: false,
                    }));
                    child
                },
            };
        unsafe {
            SetWindowPos(
                child,
                Some(HWND_TOP),
                x,
                y,
                width.min(client.right - x),
                height.min(client.bottom - y),
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            )
        }
    };
    result().map_err(|e| e.to_string())
}

pub fn raise_snap() {
    let handles = OVERLAY.with_borrow(|overlay| overlay.as_ref().map(|o| (o.parent, o.child)));
    if let Some((parent, child)) = handles {
        unsafe {
            if GetWindow(parent, GW_CHILD).ok() != Some(child) {
                let _ = SetWindowPos(
                    child,
                    Some(HWND_TOP),
                    0,
                    0,
                    0,
                    0,
                    SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE,
                );
            }
        }
    }
}

pub fn remove_snap() {
    if let Some(overlay) = OVERLAY.take() {
        unsafe {
            let _ = DestroyWindow(overlay.child);
        }
        if overlay.hover || overlay.pressed {
            emit_snap(&overlay.app, false, false);
        }
    }
}

fn emit_snap(app: &AppHandle, hover: bool, pressed: bool) {
    let _ = app.emit_to(
        EventTarget::webview_window("main"),
        "chrome-snap",
        json!({ "hover": hover, "pressed": pressed }),
    );
}

fn overlay_state(hwnd: HWND, hover: bool, pressed: bool) {
    let app = OVERLAY.with_borrow_mut(|overlay| {
        let o = overlay.as_mut().filter(|o| o.child == hwnd)?;
        if (o.hover, o.pressed) == (hover, pressed) {
            return None;
        }
        (o.hover, o.pressed) = (hover, pressed);
        Some(o.app.clone())
    });
    if let Some(app) = app {
        emit_snap(&app, hover, pressed);
    }
}

fn cursor_in(hwnd: HWND) -> bool {
    let (mut cursor, mut rect) = (POINT::default(), RECT::default());
    unsafe {
        GetCursorPos(&mut cursor).is_ok()
            && GetWindowRect(hwnd, &mut rect).is_ok()
            && (rect.left..rect.right).contains(&cursor.x)
            && (rect.top..rect.bottom).contains(&cursor.y)
    }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let pressed = || OVERLAY.with_borrow(|overlay| overlay.as_ref().is_some_and(|o| o.pressed));
    match message {
        WM_NCHITTEST => return LRESULT(HTMAXBUTTON as isize),
        WM_ERASEBKGND => return LRESULT(1),
        WM_PAINT => {
            let _ = ValidateRect(Some(hwnd), None);
        }
        WM_NCMOUSEMOVE => {
            let mut track = TRACKMOUSEEVENT {
                cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_NONCLIENT | TME_LEAVE,
                hwndTrack: hwnd,
                dwHoverTime: 0,
            };
            let _ = TrackMouseEvent(&mut track);
            overlay_state(hwnd, true, pressed());
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        WM_NCMOUSELEAVE => overlay_state(hwnd, false, pressed()),
        WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK => {
            SetCapture(hwnd);
            overlay_state(hwnd, true, true);
        }
        WM_MOUSEMOVE if pressed() => overlay_state(hwnd, cursor_in(hwnd), true),
        WM_CAPTURECHANGED => overlay_state(hwnd, cursor_in(hwnd), false),
        WM_CANCELMODE => {
            if pressed() {
                let _ = ReleaseCapture();
            }
            overlay_state(hwnd, false, false);
        }
        WM_LBUTTONUP | WM_NCLBUTTONUP => {
            let inside = cursor_in(hwnd);
            if pressed() {
                let _ = ReleaseCapture();
                if inside {
                    if let Ok(parent) = GetParent(hwnd) {
                        let command = if IsZoomed(parent).as_bool() {
                            SC_RESTORE
                        } else {
                            SC_MAXIMIZE
                        };
                        let _ = PostMessageW(
                            Some(parent),
                            WM_SYSCOMMAND,
                            WPARAM(command as usize),
                            LPARAM(0),
                        );
                    }
                }
            }
            overlay_state(hwnd, inside, false);
        }
        _ => return DefWindowProcW(hwnd, message, wparam, lparam),
    }
    LRESULT(0)
}

struct Pending {
    id: u64,
    args: ICoreWebView2ContextMenuRequestedEventArgs,
    deferral: ICoreWebView2Deferral,
    enabled: Vec<i32>,
}

impl Drop for Pending {
    fn drop(&mut self) {
        unsafe {
            let _ = self.deferral.Complete();
        }
    }
}

pub fn finish(pick: Option<(u64, Option<i32>)>) {
    if let Some(pending) = PENDING.take() {
        if let Some((id, Some(command))) = pick {
            if id == pending.id && pending.enabled.contains(&command) {
                unsafe {
                    let _ = pending.args.SetSelectedCommandId(command);
                }
            }
        }
    }
}

#[derive(Serialize)]
struct MenuItem {
    id: i32,
    name: String,
    label: String,
    enabled: bool,
    separator: bool,
}

unsafe fn menu_items(
    list: ICoreWebView2ContextMenuItemCollection,
    enabled: bool,
    out: &mut Vec<MenuItem>,
) -> windows::core::Result<()> {
    let mut count = 0;
    list.Count(&mut count)?;
    for index in 0..count {
        let item = list.GetValueAtIndex(index)?;
        let mut kind = COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND::default();
        item.Kind(&mut kind)?;
        let mut active = Default::default();
        item.IsEnabled(&mut active)?;
        let active = enabled && active.as_bool();
        match kind {
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SUBMENU => {
                menu_items(item.Children()?, active, out)?
            }
            COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_COMMAND
            | COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR => {
                let separator = kind == COREWEBVIEW2_CONTEXT_MENU_ITEM_KIND_SEPARATOR;
                let (mut id, mut name, mut label) = (0, PWSTR::null(), PWSTR::null());
                item.CommandId(&mut id)?;
                item.Name(&mut name)?;
                let name = take_pwstr(name);
                item.Label(&mut label)?;
                out.push(MenuItem {
                    id,
                    name,
                    label: take_pwstr(label),
                    enabled: active && !separator,
                    separator,
                });
            }
            _ => {}
        }
    }
    Ok(())
}

unsafe fn request_menu(
    main: &WebviewWindow,
    controller: &ICoreWebView2Controller,
    args: ICoreWebView2ContextMenuRequestedEventArgs,
) -> windows::core::Result<()> {
    finish(None);
    args.SetHandled(true)?;
    let id = MENU_ID.get() + 1;
    MENU_ID.set(id);
    let mut pending = Pending {
        id,
        deferral: args.GetDeferral()?,
        args,
        enabled: Vec::new(),
    };
    let args = &pending.args;
    let target = args.ContextMenuTarget()?;
    let (mut point, mut kind) = (
        POINT::default(),
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND::default(),
    );
    let (mut editable, mut has_link, mut has_selection) =
        (Default::default(), Default::default(), Default::default());
    args.Location(&mut point)?;
    target.Kind(&mut kind)?;
    target.IsEditable(&mut editable)?;
    target.HasLinkUri(&mut has_link)?;
    target.HasSelection(&mut has_selection)?;
    let link = if has_link.as_bool() {
        let mut value = PWSTR::null();
        target.LinkUri(&mut value)?;
        Some(take_pwstr(value))
    } else {
        None
    };
    let selection = if has_selection.as_bool() {
        let mut value = PWSTR::null();
        target.SelectionText(&mut value)?;
        Some(take_pwstr(value))
    } else {
        None
    };
    let kind = match kind {
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_IMAGE => "image",
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_SELECTED_TEXT => "selectedText",
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_AUDIO => "audio",
        COREWEBVIEW2_CONTEXT_MENU_TARGET_KIND_VIDEO => "video",
        _ => "page",
    };
    let mut items = Vec::new();
    menu_items(args.MenuItems()?, true, &mut items)?;
    pending
        .enabled
        .extend(items.iter().filter(|item| item.enabled).map(|item| item.id));
    // Location is already in device-independent pixels (measured live at 125 %: a right-click at
    // 515 physical px arrived as 412), so only the page zoom remains to undo.
    let mut scale = 1.0;
    controller.ZoomFactor(&mut scale)?;
    PENDING.replace(Some(pending));
    if main.emit_to(EventTarget::webview_window("main"), "context-menu", json!({
        "id": id, "x": f64::from(point.x) / scale, "y": f64::from(point.y) / scale,
        "editable": editable.as_bool(), "link": link, "selection": selection, "kind": kind, "items": items,
    })).is_err() {
        finish(None);
        return Ok(());
    }
    let app = main.app_handle().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(60)).await;
        let _ = app.run_on_main_thread(move || {
            if PENDING.with_borrow(|pending| pending.as_ref().is_some_and(|p| p.id == id)) {
                finish(None);
            }
        });
    });
    Ok(())
}

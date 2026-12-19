use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Theme, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

/// Detect the real OS light/dark theme directly from OS settings (avoids WebView2 transparent window reporting light).
pub fn detect_system_theme() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        use windows::core::w;
        use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};

        let mut data: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
                w!("AppsUseLightTheme"),
                RRF_RT_REG_DWORD,
                None,
                Some(&mut data as *mut u32 as *mut std::ffi::c_void),
                Some(&mut size),
            )
        };
        if status.is_ok() && data == 0 {
            return "dark";
        }
        "light"
    }

    #[cfg(target_os = "macos")]
    {
        if let Ok(output) = std::process::Command::new("defaults")
            .args(["read", "-g", "AppleInterfaceStyle"])
            .output()
        {
            let s = String::from_utf8_lossy(&output.stdout);
            if s.trim().eq_ignore_ascii_case("dark") {
                return "dark";
            }
        }
        "light"
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "light"
    }
}

pub fn resolve_effective_theme(pref: &str) -> &'static str {
    match pref {
        "dark" => "dark",
        "light" => "light",
        _ => detect_system_theme(),
    }
}

/// Apply resolved theme to native window frames (including Windows dark title bar) and broadcast to all WebViews.
pub fn apply_theme_to_all_windows(app: &AppHandle, pref: &str) -> &'static str {
    let resolved = resolve_effective_theme(pref);
    let native_theme = if resolved == "dark" {
        Theme::Dark
    } else {
        Theme::Light
    };

    let app_clone = app.clone();
    let _ = app.run_on_main_thread(move || {
        for label in ["toolbar", "result", "settings"] {
            if let Some(w) = app_clone.get_webview_window(label) {
                let _ = w.set_theme(Some(native_theme));
            }
        }
    });

    let _ = app.emit("theme:resolved", resolved);
    resolved
}

/// Clamp and position a floating window near cursor `(cursor_x, cursor_y)` in physical screen pixels,
/// keeping it cleanly inside the monitor's bounds across multi-display and high-DPI setups.
pub fn position_near_cursor(
    app: &AppHandle,
    label: &'static str,
    cursor_x: i32,
    cursor_y: i32,
    logical_w: f64,
    logical_h: f64,
    prefer_above: bool,
    steal_focus: bool,
) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = app_handle.get_webview_window(label) else {
            return;
        };

        let mut scale = win.scale_factor().unwrap_or(1.0);
        let mut mon_x = 0i32;
        let mut mon_y = 0i32;
        let mut mon_w = 1920i32;
        let mut mon_h = 1080i32;

        if let Ok(monitors) = app_handle.available_monitors() {
            for m in monitors {
                let pos = m.position();
                let size = m.size();
                let in_x = cursor_x >= pos.x && cursor_x < pos.x + size.width as i32;
                let in_y = cursor_y >= pos.y && cursor_y < pos.y + size.height as i32;
                if in_x && in_y {
                    scale = m.scale_factor();
                    mon_x = pos.x;
                    mon_y = pos.y;
                    mon_w = size.width as i32;
                    mon_h = size.height as i32;
                    break;
                }
            }
        }

        let phys_w = (logical_w * scale).round() as i32;
        let phys_h = (logical_h * scale).round() as i32;
        let margin = (12.0 * scale).round() as i32;
        let taskbar_pad = (52.0 * scale).round() as i32;
        let gap = (14.0 * scale).round() as i32;

        let mut x = cursor_x - phys_w / 2;
        let mut y = if prefer_above {
            cursor_y - phys_h - gap
        } else {
            cursor_y + gap
        };

        if prefer_above && y < mon_y + margin {
            y = cursor_y + gap;
        } else if !prefer_above && y + phys_h > mon_y + mon_h - taskbar_pad {
            y = cursor_y - phys_h - gap;
        }

        let min_x = mon_x + margin;
        let max_x = (mon_x + mon_w - phys_w - margin).max(min_x);
        let min_y = mon_y + margin;
        let max_y = (mon_y + mon_h - phys_h - taskbar_pad).max(min_y);

        x = x.clamp(min_x, max_x);
        y = y.clamp(min_y, max_y);

        let _ = win.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
        let _ = win.set_position(PhysicalPosition::new(x, y));

        if steal_focus {
            let _ = win.show();
            let _ = win.set_focus();
        } else {
            show_without_stealing_focus(&win, x, y, phys_w, phys_h);
        }
    });
}

#[cfg(target_os = "windows")]
pub fn configure_no_activate_window(win: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        GetWindowLongPtrW, SetWindowLongPtrW, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
        WS_EX_TOPMOST,
    };

    if let Ok(raw) = win.hwnd() {
        unsafe {
            let hwnd = HWND(raw.0);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            let updated = ex
                | (WS_EX_NOACTIVATE.0 as isize)
                | (WS_EX_TOOLWINDOW.0 as isize)
                | (WS_EX_TOPMOST.0 as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn configure_no_activate_window(_win: &WebviewWindow) {}

/// Grip rectangle reported by the toolbar webview, in CSS pixels relative to
/// the viewport (top-left origin). Only used on macOS by the native mouse-down
/// monitor that starts the window drag synchronously.
#[cfg(target_os = "macos")]
static TOOLBAR_DRAG_REGION: std::sync::Mutex<Option<[f64; 4]>> = std::sync::Mutex::new(None);

#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct NsPoint {
    x: f64,
    y: f64,
}
#[cfg(target_os = "macos")]
unsafe impl objc2::Encode for NsPoint {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "CGPoint",
        &[objc2::Encoding::Double, objc2::Encoding::Double],
    );
}
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct NsSize {
    width: f64,
    height: f64,
}
#[cfg(target_os = "macos")]
unsafe impl objc2::Encode for NsSize {
    const ENCODING: objc2::Encoding = objc2::Encoding::Struct(
        "CGSize",
        &[objc2::Encoding::Double, objc2::Encoding::Double],
    );
}
#[cfg(target_os = "macos")]
#[repr(C)]
#[derive(Clone, Copy)]
struct NsRect {
    origin: NsPoint,
    size: NsSize,
}
#[cfg(target_os = "macos")]
unsafe impl objc2::Encode for NsRect {
    const ENCODING: objc2::Encoding =
        objc2::Encoding::Struct("CGRect", &[NsPoint::ENCODING, NsSize::ENCODING]);
}

#[cfg(target_os = "macos")]
pub fn set_toolbar_drag_region(x: f64, y: f64, width: f64, height: f64) {
    if let Ok(mut slot) = TOOLBAR_DRAG_REGION.lock() {
        *slot = Some([x, y, width, height]);
    }
}

/// Intercept left mouse-downs on the toolbar's drag grip natively and start
/// the window drag right there, synchronously, using the real NSEvent.
///
/// The JS `startDragging()` command goes through async IPC: by the time it
/// runs on the main thread the mouse-down has already been dispatched, and on
/// the first click of an inactive app it has also been consumed by activation.
/// `performWindowDragWithEvent:` then gets a stale/wrong event, which made the
/// first click jump the window and required a second click to actually drag.
/// A local NSEvent monitor runs before AppKit dispatches the event, so we can
/// activate the app, make the toolbar key and hand the exact mouse-down event
/// to AppKit's native drag loop in one step. Clicks outside the grip are
/// passed through untouched so toolbar buttons keep working normally.
#[cfg(target_os = "macos")]
pub fn install_toolbar_drag_monitor(win: &WebviewWindow) {
    use block2::RcBlock;
    use objc2::runtime::AnyObject;

    let Ok(ns_window) = win.ns_window() else {
        return;
    };
    let window_ptr = ns_window as usize;

    let handler = RcBlock::new(move |event: *mut AnyObject| -> *mut AnyObject {
        unsafe {
            if event.is_null() {
                return event;
            }
            let target = window_ptr as *mut AnyObject;
            let event_window: *mut AnyObject = objc2::msg_send![event, window];
            if event_window != target {
                return event;
            }
            let Some([gx, gy, gw, gh]) = TOOLBAR_DRAG_REGION.lock().ok().and_then(|g| *g) else {
                return event;
            };
            let loc: NsPoint = objc2::msg_send![event, locationInWindow];
            let frame: NsRect = objc2::msg_send![target, frame];
            // AppKit window coordinates are bottom-left based; the webview
            // reports its grip rect with a top-left origin.
            let x = loc.x;
            let y = frame.size.height - loc.y;
            let pad = 2.0;
            if x < gx - pad || x > gx + gw + pad || y < gy - pad || y > gy + gh + pad {
                return event;
            }

            // Mirror what AppKit does for a click on a background window's
            // titlebar: activate the app, make the clicked window key, then
            // run the native drag loop with this exact mouse-down event.
            let ns_app: *mut AnyObject =
                objc2::msg_send![objc2::class!(NSApplication), sharedApplication];
            let active: bool = objc2::msg_send![ns_app, isActive];
            if !active {
                let _: () = objc2::msg_send![ns_app, activateIgnoringOtherApps: true];
            }
            let _: () = objc2::msg_send![target, makeKeyWindow];
            let _: () = objc2::msg_send![target, performWindowDragWithEvent: event];
            std::ptr::null_mut()
        }
    });

    unsafe {
        // NSEventMaskLeftMouseDown == 1 << NSEventTypeLeftMouseDown (1)
        let mask: u64 = 1 << 1;
        let _monitor: *mut AnyObject = objc2::msg_send![
            objc2::class!(NSEvent),
            addLocalMonitorForEventsMatchingMask: mask,
            handler: &*handler
        ];
        // The monitor is owned by AppKit for the lifetime of the process;
        // keep the block alive as well.
        std::mem::forget(handler);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn install_toolbar_drag_monitor(_win: &WebviewWindow) {}

#[cfg(not(target_os = "macos"))]
pub fn set_toolbar_drag_region(_x: f64, _y: f64, _width: f64, _height: f64) {}

#[cfg(target_os = "windows")]
fn show_without_stealing_focus(win: &WebviewWindow, x: i32, y: i32, w: i32, h: i32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };

    configure_no_activate_window(win);
    if let Ok(raw) = win.hwnd() {
        unsafe {
            let hwnd = HWND(raw.0);
            let _ = SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                x,
                y,
                w,
                h,
                SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    } else {
        let _ = win.show();
    }
}

#[cfg(not(target_os = "windows"))]
fn show_without_stealing_focus(win: &WebviewWindow, _x: i32, _y: i32, _w: i32, _h: i32) {
    let _ = win.show();
}

#[cfg(target_os = "windows")]
fn force_hide_window(win: &WebviewWindow) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_HIDE};

    if let Ok(raw) = win.hwnd() {
        unsafe {
            let _ = ShowWindow(HWND(raw.0), SW_HIDE);
        }
    }
    let _ = win.hide();
}

#[cfg(not(target_os = "windows"))]
fn force_hide_window(win: &WebviewWindow) {
    let _ = win.hide();
}

pub fn hide_toolbar(app: &AppHandle) {
    // Immediate async Win32 hide so outside clicks never wait behind main-thread queue
    #[cfg(target_os = "windows")]
    if let Some(win) = app.get_webview_window("toolbar") {
        if let Ok(raw) = win.hwnd() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(
                    windows::Win32::Foundation::HWND(raw.0),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
    }

    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("toolbar") {
            force_hide_window(&win);
        }
    });
}

pub fn hide_result(app: &AppHandle) {
    #[cfg(target_os = "windows")]
    if let Some(win) = app.get_webview_window("result") {
        if let Ok(raw) = win.hwnd() {
            unsafe {
                let _ = windows::Win32::UI::WindowsAndMessaging::ShowWindowAsync(
                    windows::Win32::Foundation::HWND(raw.0),
                    windows::Win32::UI::WindowsAndMessaging::SW_HIDE,
                );
            }
        }
    }

    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("result") {
            force_hide_window(&win);
        }
    });
}

/// Open Settings lazily: if already open, focus it; otherwise build on-demand off the IPC thread.
/// When closed, Settings genuinely destroys its WebView2/WKWebView process (0 idle Settings RAM).
pub fn open_settings_window(app: &AppHandle, theme_pref: &str) {
    let resolved = resolve_effective_theme(theme_pref);
    let native_theme = if resolved == "dark" {
        Theme::Dark
    } else {
        Theme::Light
    };

    if app.get_webview_window("settings").is_some() {
        let app_handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(win) = app_handle.get_webview_window("settings") {
                let _ = win.set_theme(Some(native_theme));
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
        });
        return;
    }

    let app_handle = app.clone();
    std::thread::spawn(move || {
        if let Some(win) = app_handle.get_webview_window("settings") {
            let _ = win.show();
            let _ = win.set_focus();
            return;
        }
        let Ok(win) = WebviewWindowBuilder::new(
            &app_handle,
            "settings",
            WebviewUrl::App("index.html?view=settings".into()),
        )
        .title("轻划 PickBar · 设置")
        .inner_size(580.0, 660.0)
        .min_inner_size(490.0, 520.0)
        .center()
        .resizable(true)
        .visible(true)
        .focused(true)
        .build()
        else {
            return;
        };

        let _ = win.set_theme(Some(native_theme));

        // On close: clean up any hidden inline QR login webview, then let Settings destroy itself to free 100% RAM!
        let h_close = app_handle.clone();
        win.on_window_event(move |ev| {
            if let tauri::WindowEvent::CloseRequested { .. } = ev {
                if let Some(lw) = h_close.get_webview_window("doubao-login") {
                    if !lw.is_visible().unwrap_or(true) {
                        crate::doubao::cancel_login_window(
                            &h_close,
                            &h_close.state::<crate::AppState>().doubao,
                        );
                    }
                }
            }
        });
    });
}

/// Position a floating window (such as standalone Quick Input) neatly near the center of the active monitor.
pub fn position_center_active_monitor(
    app: &AppHandle,
    label: &'static str,
    logical_w: f64,
    logical_h: f64,
) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = app_handle.get_webview_window(label) else {
            return;
        };

        let mut scale = win.scale_factor().unwrap_or(1.0);
        let mut mon_x = 0i32;
        let mut mon_y = 0i32;
        let mut mon_w = 1920i32;
        let mut mon_h = 1080i32;

        if let Ok(Some(m)) = app_handle.primary_monitor() {
            scale = m.scale_factor();
            mon_x = m.position().x;
            mon_y = m.position().y;
            mon_w = m.size().width as i32;
            mon_h = m.size().height as i32;
        }

        // Prefer the monitor under the current mouse cursor on Windows
        #[cfg(target_os = "windows")]
        {
            let mut pt = windows::Win32::Foundation::POINT::default();
            if unsafe { windows::Win32::UI::WindowsAndMessaging::GetCursorPos(&mut pt) }.is_ok() {
                if let Ok(monitors) = app_handle.available_monitors() {
                    for m in monitors {
                        let pos = m.position();
                        let size = m.size();
                        if pt.x >= pos.x
                            && pt.x < pos.x + size.width as i32
                            && pt.y >= pos.y
                            && pt.y < pos.y + size.height as i32
                        {
                            scale = m.scale_factor();
                            mon_x = pos.x;
                            mon_y = pos.y;
                            mon_w = size.width as i32;
                            mon_h = size.height as i32;
                            break;
                        }
                    }
                }
            }
        }

        let phys_w = (logical_w * scale).round() as i32;
        let phys_h = (logical_h * scale).round() as i32;
        let x = mon_x + (mon_w - phys_w) / 2;
        let y = mon_y + ((mon_h - phys_h) as f64 * 0.36).round() as i32;

        let _ = win.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
        let _ = win.set_position(PhysicalPosition::new(x, y));
        let _ = win.show();
        let _ = win.set_focus();
    });
}

/// Position and show the fullscreen screenshot selection overlay across the full virtual desktop
/// (exact physical coordinates, topmost above taskbar, zero DPI drift).
pub fn position_capture_window(
    app: &AppHandle,
    origin_x: i32,
    origin_y: i32,
    width: u32,
    height: u32,
) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = app_handle.get_webview_window("capture") else {
            return;
        };

        #[cfg(target_os = "windows")]
        {
            use windows::Win32::Foundation::HWND;
            use windows::Win32::UI::WindowsAndMessaging::{
                SetWindowPos, HWND_TOPMOST, SWP_SHOWWINDOW,
            };

            if let Ok(raw) = win.hwnd() {
                unsafe {
                    let _ = SetWindowPos(
                        HWND(raw.0),
                        HWND_TOPMOST,
                        origin_x,
                        origin_y,
                        width as i32,
                        height as i32,
                        SWP_SHOWWINDOW,
                    );
                }
            } else {
                let _ = win.set_position(PhysicalPosition::new(origin_x, origin_y));
                let _ = win.set_size(PhysicalSize::new(width, height));
            }
            let _ = win.show();
            let _ = win.set_focus();
        }

        #[cfg(not(target_os = "windows"))]
        {
            let _ = win.set_position(PhysicalPosition::new(origin_x, origin_y));
            let _ = win.set_size(PhysicalSize::new(width, height));
            let _ = win.set_always_on_top(true);
            let _ = win.show();
            let _ = win.set_focus();
        }
    });
}

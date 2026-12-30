use tauri::{
    AppHandle, Emitter, Manager, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};
#[cfg(not(target_os = "windows"))]
use tauri::{LogicalPosition, LogicalSize};
#[cfg(not(target_os = "macos"))]
use tauri::{PhysicalPosition, PhysicalSize};

/// Suppress `WindowEvent::Resized` persistence briefly around programmatic window
/// positioning/sizing so asynchronous OS DPI/layout resize notifications never
/// overwrite the user's saved dimensions (or lock in default sizes).
fn suppress_programmatic_result_resize(app: &AppHandle, logical_w: f64, logical_h: f64) {
    let st = app.state::<crate::AppState>();
    *st.ignore_result_resize_until.lock().unwrap() =
        Some(std::time::Instant::now() + std::time::Duration::from_millis(300));
    *st.last_result_logical_size.lock().unwrap() = (logical_w.round(), logical_h.round());
}

/// Global display bounds expressed in LOGICAL POINTS, in the same coordinate
/// space as `CGEventGetLocation` (main display top-left = origin, Y grows down,
/// negative coords allowed for displays placed left/above the main one).
///
/// This is deliberately NOT `available_monitors()`: on macOS that API reports
/// PHYSICAL pixels (2x on Retina). Mixing those physical bounds with logical
/// cursor points is what pushed floating windows far away from the selection
/// on mixed-DPI setups (2x Retina built-in + 1x external monitor).
#[cfg(target_os = "macos")]
fn macos_display_bounds() -> Vec<(i32, i32, i32, i32)> {
    use core_graphics::display::CGDisplay;

    let mut out = Vec::new();
    for id in CGDisplay::active_displays().unwrap_or_default() {
        let b = CGDisplay::new(id).bounds();
        out.push((
            b.origin.x as i32,
            b.origin.y as i32,
            b.size.width as i32,
            b.size.height as i32,
        ));
    }
    out
}

/// Pick the display rectangle containing `(x, y)` (logical points). Falls back
/// to the main display, then to a conservative 1920x1080 at the origin.
#[cfg(target_os = "macos")]
fn macos_monitor_for_point(x: i32, y: i32) -> (i32, i32, i32, i32) {
    use core_graphics::display::CGDisplay;

    let displays = macos_display_bounds();
    for &(mx, my, mw, mh) in &displays {
        if x >= mx && x < mx + mw && y >= my && y < my + mh {
            return (mx, my, mw, mh);
        }
    }
    if let Ok(ids) = CGDisplay::active_displays() {
        for id in ids {
            let d = CGDisplay::new(id);
            if d.is_main() {
                let b = d.bounds();
                return (
                    b.origin.x as i32,
                    b.origin.y as i32,
                    b.size.width as i32,
                    b.size.height as i32,
                );
            }
        }
    }
    (0, 0, 1920, 1080)
}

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

/// Clamp and position a floating window near cursor `(cursor_x, cursor_y)`,
/// keeping it cleanly inside the monitor's bounds across multi-display and
/// high-DPI setups.
///
/// Coordinate contract:
/// - Windows: `cursor_x/y` are PHYSICAL pixels (`GetCursorPos`/UIA), and Tauri's
///   `available_monitors()` bounds are physical pixels too — everything stays
///   in physical space.
/// - macOS: `cursor_x/y` are LOGICAL points from `CGEventGetLocation`, so the
///   display bounds must also be logical points (`macos_monitor_for_point`)
///   and the window is positioned with `LogicalPosition`/`LogicalSize`. Mixing
///   physical bounds/pixels with logical cursor points was the cause of the
///   toolbar landing far from the selection on Retina + 1x multi-display setups.
pub fn position_near_cursor(
    app: &AppHandle,
    label: &'static str,
    cursor_x: i32,
    cursor_y: i32,
    logical_w: f64,
    logical_h: f64,
    cursor_gap: f64,
    prefer_above: bool,
    steal_focus: bool,
) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = app_handle.get_webview_window(label) else {
            return;
        };

        #[cfg(target_os = "macos")]
        {
            // Everything below is in LOGICAL POINTS — the same space as the
            // CGEvent cursor anchor. Never multiply by scale here.
            let (mon_x, mon_y, mon_w, mon_h) = macos_monitor_for_point(cursor_x, cursor_y);
            let margin = 12.0f64;
            let menu_pad = 26.0f64; // top menu bar / safe inset, in points
            let gap = cursor_gap.clamp(0.0, 120.0);
            let max_w = (mon_w as f64 - margin * 2.0).max(1.0);
            let max_h = (mon_h as f64 - margin - menu_pad * 2.0).max(1.0);
            let w = logical_w.max(1.0).min(max_w);
            let h = logical_h.max(1.0).min(max_h);

            let mut x = cursor_x as f64 - w / 2.0;
            let mut y = if prefer_above {
                cursor_y as f64 - h - gap
            } else {
                cursor_y as f64 + gap
            };

            if prefer_above && y < mon_y as f64 + margin + menu_pad {
                y = cursor_y as f64 + gap;
            } else if !prefer_above && y + h > (mon_y + mon_h) as f64 - menu_pad {
                y = cursor_y as f64 - h - gap;
            }

            let min_x = mon_x as f64 + margin;
            let max_x = (mon_x + mon_w) as f64 - w - margin;
            let max_x = max_x.max(min_x);
            let min_y = mon_y as f64 + margin + menu_pad;
            let max_y = (mon_y + mon_h) as f64 - h - menu_pad;
            let max_y = max_y.max(min_y);

            x = x.clamp(min_x, max_x);
            y = y.clamp(min_y, max_y);

            // Move to the target display BEFORE resizing. The hidden window is
            // created on the main (Retina 2x) display; resizing it while it
            // still lives there bakes a 2x physical size into the WKWebView,
            // which then renders at double size and gets clipped to the
            // top-left quarter once the window is moved to a 1x display (and
            // the result window can be oversized on Retina too). Positioning
            // first lets Tauri update the window's scale factor to the target
            // monitor so the following logical resize produces a viewport
            // that exactly matches the window frame on every display.
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, w, h);
            }
            let _ = win.set_position(LogicalPosition::new(x, y));
            let _ = win.set_size(LogicalSize::new(w, h));

            if steal_focus {
                let _ = win.show();
                let _ = win.set_focus();
            } else {
                show_without_stealing_focus(&win, 0, 0, 0, 0);
            }
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, w, h);
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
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

            let margin = (12.0 * scale).round() as i32;
            let taskbar_pad = (52.0 * scale).round() as i32;
            let gap = (cursor_gap.clamp(0.0, 120.0) * scale).round() as i32;

            let max_phys_w = (mon_w - margin * 2).max(1);
            let max_phys_h = (mon_h - margin - taskbar_pad).max(1);
            let phys_w = ((logical_w * scale).round() as i32).min(max_phys_w);
            let phys_h = ((logical_h * scale).round() as i32).min(max_phys_h);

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

            let eff_logical_w = phys_w as f64 / scale;
            let eff_logical_h = phys_h as f64 / scale;
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, eff_logical_w, eff_logical_h);
            }
            let _ = win.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
            let _ = win.set_position(PhysicalPosition::new(x, y));

            if steal_focus {
                let _ = win.show();
                let _ = win.set_focus();
            } else {
                show_without_stealing_focus(&win, x, y, phys_w, phys_h);
            }
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, eff_logical_w, eff_logical_h);
            }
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
            let visible: bool = objc2::msg_send![target, isVisible];
            if !visible {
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
///
/// Same coordinate contract as `position_near_cursor`: physical pixels on
/// Windows, logical points on macOS. On macOS the monitor under the cursor is
/// resolved via CoreGraphics (logical bounds) instead of `primary_monitor()`
/// (physical bounds), so the window is centered on the correct display with a
/// consistent unit.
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

        #[cfg(target_os = "macos")]
        {
            use core_graphics::display::CGDisplay;
            use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};

            let mouse = CGEventSource::new(CGEventSourceStateID::HIDSystemState)
                .ok()
                .and_then(|src| core_graphics::event::CGEvent::new(src).ok())
                .map(|e| e.location());
            let (mx, my, mw, mh) = mouse
                .map(|m| macos_monitor_for_point(m.x as i32, m.y as i32))
                .unwrap_or_else(|| {
                    if let Ok(ids) = CGDisplay::active_displays() {
                        for id in ids {
                            let d = CGDisplay::new(id);
                            if d.is_main() {
                                let b = d.bounds();
                                return (
                                    b.origin.x as i32,
                                    b.origin.y as i32,
                                    b.size.width as i32,
                                    b.size.height as i32,
                                );
                            }
                        }
                    }
                    (0, 0, 1920, 1080)
                });

            let margin = 12.0f64;
            let menu_pad = 26.0f64;
            let max_w = (mw as f64 - margin * 2.0).max(1.0);
            let max_h = (mh as f64 - margin - menu_pad * 2.0).max(1.0);
            let w = logical_w.max(1.0).min(max_w);
            let h = logical_h.max(1.0).min(max_h);
            let min_x = mx as f64 + margin;
            let max_x = (mx as f64 + mw as f64 - w - margin).max(min_x);
            let min_y = my as f64 + margin + menu_pad;
            let max_y = (my as f64 + mh as f64 - h - menu_pad).max(min_y);
            let x = (mx as f64 + (mw as f64 - w) / 2.0).clamp(min_x, max_x);
            let y = (my as f64 + (mh as f64 - h) * 0.36).clamp(min_y, max_y);

            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, w, h);
            }
            let _ = win.set_position(LogicalPosition::new(x, y));
            let _ = win.set_size(LogicalSize::new(w, h));
            let _ = win.show();
            let _ = win.set_focus();
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, w, h);
            }
        }

        #[cfg(not(target_os = "macos"))]
        {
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

            let margin = (12.0 * scale).round() as i32;
            let taskbar_pad = (52.0 * scale).round() as i32;
            let max_phys_w = (mon_w - margin * 2).max(1);
            let max_phys_h = (mon_h - margin - taskbar_pad).max(1);
            let phys_w = ((logical_w * scale).round() as i32).min(max_phys_w);
            let phys_h = ((logical_h * scale).round() as i32).min(max_phys_h);

            let min_x = mon_x + margin;
            let max_x = (mon_x + mon_w - phys_w - margin).max(min_x);
            let min_y = mon_y + margin;
            let max_y = (mon_y + mon_h - phys_h - taskbar_pad).max(min_y);
            let x = (mon_x + (mon_w - phys_w) / 2).clamp(min_x, max_x);
            let y = (mon_y + ((mon_h - phys_h) as f64 * 0.36).round() as i32).clamp(min_y, max_y);

            let eff_logical_w = phys_w as f64 / scale;
            let eff_logical_h = phys_h as f64 / scale;
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, eff_logical_w, eff_logical_h);
            }
            let _ = win.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
            let _ = win.set_position(PhysicalPosition::new(x, y));
            let _ = win.show();
            let _ = win.set_focus();
            if label == "result" {
                suppress_programmatic_result_resize(&app_handle, eff_logical_w, eff_logical_h);
            }
        }
    });
}

#[cfg(target_os = "macos")]
fn set_capture_alpha(win: &WebviewWindow, alpha: f64) {
    if let Ok(ns_window) = win.ns_window() {
        unsafe {
            let obj = ns_window as *mut objc2::runtime::AnyObject;
            let _: () = objc2::msg_send![obj, setAlphaValue: alpha];
        }
    }
}

/// Synchronously toggle whether the capture window swallows mouse events.
/// Tauri's `set_ignore_cursor_events` dispatches asynchronously to the main
/// queue, which makes the alpha-0 -> opaque hand-off racy; setting the
/// NSWindow flag directly inside our main-thread closure keeps both changes
/// atomic from the window server's point of view.
#[cfg(target_os = "macos")]
fn set_capture_mouse_ignored(win: &WebviewWindow, ignore: bool) {
    if let Ok(ns_window) = win.ns_window() {
        unsafe {
            let obj = ns_window as *mut objc2::runtime::AnyObject;
            let _: () = objc2::msg_send![obj, setIgnoresMouseEvents: ignore];
        }
    }
}

/// Position the fullscreen screenshot selection overlay across the full virtual desktop
/// (exact physical coordinates, topmost above taskbar, zero DPI drift).
///
/// On macOS the window is ordered front at alpha 0 (and ignores the mouse)
/// instead of being shown directly: a WKWebView paints its white default
/// backing / an empty page for the first frame(s) after `show()`, which reads
/// as a full-screen flash. Keeping it invisible but on-screen lets the webview
/// render the dimmed screenshot; `reveal_capture_window` then flips alpha to 1
/// in a single step once that frame is actually painted.
pub fn position_capture_window(
    app: &AppHandle,
    origin_x: i32,
    origin_y: i32,
    width: u32,
    height: u32,
    scale: f32,
    menu_inset: i32,
) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = app_handle.get_webview_window("capture") else {
            return;
        };

        #[cfg(target_os = "windows")]
        {
            let _ = (scale, menu_inset);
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

        #[cfg(target_os = "macos")]
        {
            // `width`/`height` are PHYSICAL pixels (decoded PNG), while macOS window
            // coordinates and CoreGraphics display bounds are LOGICAL points. Convert
            // the physical size back to logical points by dividing by the display's
            // scale (2x Retina main screen, 1x external monitor). Passing physical
            // pixels as logical points enlarged the overlay 2x on the Retina screen.
            let scale = if scale > 0.0 { scale } else { 1.0 };
            let logical_w = ((width as f32 / scale).round() as u32).max(1);
            let logical_h = ((height as f32 / scale).round() as u32).max(1);
            // tao converts a LogicalPosition y through
            // setFrameTopLeftPoint(x, main_h - y), so the value it receives is a
            // TOP-DOWN screen coordinate. CGDisplay bounds origins are in the same
            // global display coordinate space (main display top-left = 0,0), so
            // origin_y can be passed directly. The earlier main_h-based formula
            // treated origin_y as a Quartz bottom-left value; that only happens to
            // work on the main display (origin_y == 0) and shifted the overlay
            // ~36pt on secondary displays, painting a second menu-bar row.
            // `menu_inset` is the number of logical points stripped from the top
            // of the capture, so the visible image starts that far below origin_y.
            let pass_y = origin_y + menu_inset;
            let _ = win.set_position(LogicalPosition::new(origin_x, pass_y));
            let _ = win.set_size(LogicalSize::new(logical_w, logical_h));
            let _ = win.set_always_on_top(true);
            // Start invisible so nothing is on screen until the real screenshot
            // frame has been painted; see the doc comment above.
            set_capture_mouse_ignored(&win, true);
            set_capture_alpha(&win, 0.0);
            let _ = win.show();
        }

        #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
        {
            let _ = (scale, menu_inset);
            let _ = win.set_position(LogicalPosition::new(origin_x, origin_y));
            let _ = win.set_size(LogicalSize::new(width, height));
            let _ = win.set_always_on_top(true);
            let _ = win.show();
            let _ = win.set_focus();
        }
    });
}

/// Reveal the capture overlay after its first real frame (the dimmed desktop
/// screenshot) has been painted. On macOS this flips the alpha-0 window from
/// `position_capture_window` to fully opaque in one step and only then gives
/// it keyboard focus / mouse input; other platforms just focus it (they were
/// already shown by `position_capture_window`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn reveal_capture_window(app: &AppHandle) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        let Some(win) = app_handle.get_webview_window("capture") else {
            return;
        };
        #[cfg(target_os = "macos")]
        {
            set_capture_mouse_ignored(&win, false);
            set_capture_alpha(&win, 1.0);
        }
        let _ = win.set_focus();
    });
}

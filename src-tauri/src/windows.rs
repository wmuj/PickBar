use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewWindow};

/// Clamp and position a floating window near cursor `(cursor_x, cursor_y)` in physical screen pixels,
/// keeping it cleanly inside the monitor's bounds across multi-display and high-DPI setups.
pub fn position_near_cursor(
    app: &AppHandle,
    win: &WebviewWindow,
    cursor_x: i32,
    cursor_y: i32,
    logical_w: f64,
    logical_h: f64,
    prefer_above: bool,
) {
    let mut scale = win.scale_factor().unwrap_or(1.0);
    let mut mon_x = 0i32;
    let mut mon_y = 0i32;
    let mut mon_w = 1920i32;
    let mut mon_h = 1080i32;

    if let Ok(monitors) = app.available_monitors() {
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

    // Flip vertically if clipped
    if prefer_above && y < mon_y + margin {
        y = cursor_y + gap;
    } else if !prefer_above && y + phys_h > mon_y + mon_h - taskbar_pad {
        y = cursor_y - phys_h - gap;
    }

    // Clamp horizontally & vertically inside monitor work area
    let min_x = mon_x + margin;
    let max_x = (mon_x + mon_w - phys_w - margin).max(min_x);
    let min_y = mon_y + margin;
    let max_y = (mon_y + mon_h - phys_h - taskbar_pad).max(min_y);

    x = x.clamp(min_x, max_x);
    y = y.clamp(min_y, max_y);

    let _ = win.set_size(PhysicalSize::new(phys_w as u32, phys_h as u32));
    let _ = win.set_position(PhysicalPosition::new(x, y));

    show_without_stealing_focus(win, x, y, phys_w, phys_h);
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
            let updated =
                ex | (WS_EX_NOACTIVATE.0 as isize) | (WS_EX_TOOLWINDOW.0 as isize) | (WS_EX_TOPMOST.0 as isize);
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, updated);
        }
    }
}

#[cfg(not(target_os = "windows"))]
pub fn configure_no_activate_window(_win: &WebviewWindow) {}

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

pub fn hide_toolbar(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("toolbar") {
        let _ = win.hide();
    }
}

pub fn hide_result(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("result") {
        let _ = win.hide();
    }
}

pub fn open_settings_window(app: &AppHandle) {
    if let Some(win) = app.get_webview_window("settings") {
        let _ = win.show();
        let _ = win.unminimize();
        let _ = win.set_focus();
    }
}

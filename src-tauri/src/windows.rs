use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Theme, WebviewWindow};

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

pub fn open_settings_window(app: &AppHandle) {
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("settings") {
            let _ = win.show();
            let _ = win.unminimize();
            let _ = win.set_focus();
        }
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

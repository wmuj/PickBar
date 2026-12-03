use crate::selection::{normalize_selected_text, SelectionControl, SelectionPayload, SelectionSignal};
use once_cell::sync::OnceCell;
use std::sync::atomic::{AtomicIsize, AtomicU32, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};
use windows::core::Interface;
use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW,
    GetClipboardSequenceNumber, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{
    GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GMEM_MOVEABLE,
};
use windows::Win32::System::Threading::{
    GetCurrentProcessId, GetCurrentThreadId, OpenProcess, QueryFullProcessImageNameW,
    PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationValuePattern,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, GetDoubleClickTime, SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT,
    KEYEVENTF_KEYUP, VIRTUAL_KEY, VK_CONTROL, VK_LCONTROL, VK_LMENU, VK_LSHIFT, VK_MENU,
    VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_SHIFT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, GetAncestor, GetClassNameW, GetCursorInfo, GetCursorPos, GetForegroundWindow,
    GetMessageW, GetWindowThreadProcessId, LoadCursorW, PostThreadMessageW, SendMessageTimeoutW,
    SetForegroundWindow, SetWindowsHookExW, UnhookWindowsHookEx, WindowFromPoint, CURSORINFO,
    GA_ROOT, HHOOK, HTCLIENT, IDC_IBEAM, MSG, MSLLHOOKSTRUCT, SMTO_ABORTIFHUNG, WH_MOUSE_LL,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEWHEEL, WM_NCHITTEST, WM_QUIT, WM_RBUTTONDOWN,
};

#[derive(Clone, Copy)]
struct CandidateEvent {
    down_x: i32,
    down_y: i32,
    up_x: i32,
    up_y: i32,
    is_double_click: bool,
    gen_id: u64,
}

static CANDIDATE_TX: OnceCell<mpsc::Sender<CandidateEvent>> = OnceCell::new();
static OUTSIDE_TX: OnceCell<mpsc::Sender<()>> = OnceCell::new();
static HOOK_THREAD_ID: AtomicU32 = AtomicU32::new(0);
static LAST_TARGET_HWND: AtomicIsize = AtomicIsize::new(0);
static EVENT_GEN: AtomicU64 = AtomicU64::new(0);

struct MouseTrack {
    down_pos: Option<(i32, i32)>,
    down_time: Option<Instant>,
    down_in_self: bool,
    last_up_pos: Option<(i32, i32)>,
    last_up_time: Option<Instant>,
    double_click_ms: u64,
}

static MOUSE_STATE: OnceCell<std::sync::Mutex<MouseTrack>> = OnceCell::new();

fn is_point_in_own_process(x: i32, y: i32) -> bool {
    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        if hwnd.0.is_null() {
            return false;
        }
        // WebView2 child render HWNDs belong to msedgewebview2.exe; walk up to the host root HWND.
        let root = GetAncestor(hwnd, GA_ROOT);
        let check = if root.0.is_null() { hwnd } else { root };
        let mut pid = 0u32;
        GetWindowThreadProcessId(check, Some(&mut pid));
        pid == GetCurrentProcessId()
    }
}

fn is_ibeam_cursor() -> bool {
    unsafe {
        let mut ci = CURSORINFO {
            cbSize: std::mem::size_of::<CURSORINFO>() as u32,
            ..Default::default()
        };
        if GetCursorInfo(&mut ci).is_err() {
            return false;
        }
        let Ok(ibeam) = LoadCursorW(None, IDC_IBEAM) else {
            return false;
        };
        ci.hCursor == ibeam
    }
}

fn is_point_in_client_area(x: i32, y: i32) -> bool {
    unsafe {
        let hwnd = WindowFromPoint(POINT { x, y });
        if hwnd.0.is_null() {
            return false;
        }
        let lparam = LPARAM(((y & 0xFFFF) << 16 | (x & 0xFFFF)) as isize);
        let mut res: usize = 0;
        let ok = SendMessageTimeoutW(
            hwnd,
            WM_NCHITTEST,
            WPARAM(0),
            lparam,
            SMTO_ABORTIFHUNG,
            25,
            Some(&mut res),
        );
        if ok.0 == 0 {
            // If window didn't respond within 25ms, treat as client so we don't block
            return true;
        }
        res as u32 == HTCLIENT
    }
}

unsafe extern "system" fn mouse_hook_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code >= 0 {
        let msg = wparam.0 as u32;
        let info = &*(lparam.0 as *const MSLLHOOKSTRUCT);
        let x = info.pt.x;
        let y = info.pt.y;

        if let Some(state_lock) = MOUSE_STATE.get() {
            if let Ok(mut st) = state_lock.try_lock() {
                match msg {
                    WM_LBUTTONDOWN => {
                        let in_self = is_point_in_own_process(x, y);
                        st.down_in_self = in_self;
                        st.down_pos = Some((x, y));
                        st.down_time = Some(Instant::now());
                        if !in_self {
                            EVENT_GEN.fetch_add(1, Ordering::SeqCst);
                            if let Some(tx) = OUTSIDE_TX.get() {
                                let _ = tx.send(());
                            }
                        }
                    }
                    WM_LBUTTONUP => {
                        let was_in_self = st.down_in_self;
                        let down = st.down_pos.take();
                        let down_time = st.down_time.take();
                        st.down_in_self = false;

                        if !was_in_self && !is_point_in_own_process(x, y) {
                            let now = Instant::now();
                            let held_ms = down_time
                                .map(|t| now.duration_since(t).as_millis() as u64)
                                .unwrap_or(0);

                            // Require deliberate drag (>= 16px AND >= 70ms hold) to prevent click-jitter popups
                            let is_drag = down
                                .map(|(dx, dy)| {
                                    let dist_sq = ((x - dx) as i64).pow(2) + ((y - dy) as i64).pow(2);
                                    dist_sq >= 256 && held_ms >= 70
                                })
                                .unwrap_or(false);

                            // Require tight double-click (<= 420ms & <= 5px)
                            let is_dbl = match (st.last_up_pos, st.last_up_time) {
                                (Some((px, py)), Some(pt)) => {
                                    let dt = now.duration_since(pt).as_millis() as u64;
                                    let dist_sq = ((x - px) as i64).pow(2) + ((y - py) as i64).pow(2);
                                    dt <= st.double_click_ms.min(420) && dist_sq <= 25
                                }
                                _ => false,
                            };

                            st.last_up_pos = Some((x, y));
                            st.last_up_time = Some(now);

                            if is_drag || is_dbl {
                                let (dx, dy) = down.unwrap_or((x, y));
                                let gen_id = EVENT_GEN.fetch_add(1, Ordering::SeqCst) + 1;
                                if let Some(tx) = CANDIDATE_TX.get() {
                                    let _ = tx.send(CandidateEvent {
                                        down_x: dx,
                                        down_y: dy,
                                        up_x: x,
                                        up_y: y,
                                        is_double_click: is_dbl && !is_drag,
                                        gen_id,
                                    });
                                }
                            }
                        }
                    }
                    WM_RBUTTONDOWN | WM_MOUSEWHEEL => {
                        if !is_point_in_own_process(x, y) {
                            EVENT_GEN.fetch_add(1, Ordering::SeqCst);
                            if let Some(tx) = OUTSIDE_TX.get() {
                                let _ = tx.send(());
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
    }
    CallNextHookEx(HHOOK::default(), code, wparam, lparam)
}

pub fn start_listener(
    control: Arc<SelectionControl>,
    on_signal: Arc<dyn Fn(SelectionSignal) + Send + Sync + 'static>,
) {
    let (cand_tx, cand_rx) = mpsc::channel::<CandidateEvent>();
    let (out_tx, out_rx) = mpsc::channel::<()>();
    if CANDIDATE_TX.set(cand_tx).is_err() || OUTSIDE_TX.set(out_tx).is_err() {
        return;
    }

    let dbl_ms = unsafe { GetDoubleClickTime().clamp(250, 420) as u64 };
    let _ = MOUSE_STATE.set(std::sync::Mutex::new(MouseTrack {
        down_pos: None,
        down_time: None,
        down_in_self: false,
        last_up_pos: None,
        last_up_time: None,
        double_click_ms: dbl_ms,
    }));

    // Dedicated zero-lag fast thread for immediate OutsideClick dismissal
    let on_outside = on_signal.clone();
    thread::Builder::new()
        .name("pickbar-outside-dismiss".to_string())
        .spawn(move || {
            while out_rx.recv().is_ok() {
                while out_rx.try_recv().is_ok() {}
                on_outside(SelectionSignal::OutsideClick);
            }
        })
        .ok();

    // Thread 1: Low-level mouse hook message pump (cleanly unhooked on stop_listener)
    thread::Builder::new()
        .name("pickbar-mouse-hook".to_string())
        .spawn(|| unsafe {
            HOOK_THREAD_ID.store(GetCurrentThreadId(), Ordering::SeqCst);
            let Ok(hook) = SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), None, 0) else {
                return;
            };
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, HWND::default(), 0, 0).as_bool() {}
            let _ = UnhookWindowsHookEx(hook);
            HOOK_THREAD_ID.store(0, Ordering::SeqCst);
        })
        .ok();

    // Thread 2: COM / UIA + clipboard-safe selection reader
    thread::Builder::new()
        .name("pickbar-selection-worker".to_string())
        .spawn(move || {
            unsafe {
                let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            }
            let uia: Option<IUIAutomation> =
                unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };

            while let Ok(mut ev) = cand_rx.recv() {
                if !control.enabled.load(Ordering::SeqCst) {
                    continue;
                }
                while let Ok(newer) = cand_rx.try_recv() {
                    ev = newer;
                }

                // Double-click only counts as word-selection when hovering text (I-beam cursor)
                if ev.is_double_click && !is_ibeam_cursor() {
                    continue;
                }

                // Ignore drags on window titlebars, resize borders, or scrollbars
                if !is_point_in_client_area(ev.down_x, ev.down_y) {
                    continue;
                }

                // Wait briefly for target app to finalize selection
                thread::sleep(Duration::from_millis(55));

                // If user clicked/scrolled again while waiting, abort immediately!
                if EVENT_GEN.load(Ordering::SeqCst) != ev.gen_id {
                    continue;
                }

                if let Some(payload) = read_foreground_selection(
                    uia.as_ref(),
                    ev.up_x,
                    ev.up_y,
                    &control.excluded_apps.lock().unwrap(),
                ) {
                    // Re-check generation after slow clipboard/UIA read so stale popups never appear
                    if EVENT_GEN.load(Ordering::SeqCst) == ev.gen_id {
                        on_signal(SelectionSignal::Selected(payload));
                    }
                }
            }
        })
        .ok();
}

pub fn stop_listener() {
    let tid = HOOK_THREAD_ID.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn capture_selection_now() -> Option<SelectionPayload> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let uia: Option<IUIAutomation> =
        unsafe { CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok() };
    let mut pt = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut pt);
    }
    read_foreground_selection(uia.as_ref(), pt.x, pt.y, &[])
}

fn read_foreground_selection(
    uia: Option<&IUIAutomation>,
    x: i32,
    y: i32,
    excluded_apps: &[String],
) -> Option<SelectionPayload> {
    let fg = unsafe { GetForegroundWindow() };
    if fg.0.is_null() {
        return None;
    }

    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(fg, Some(&mut pid));
        if pid == 0 || pid == GetCurrentProcessId() {
            return None;
        }
    }
    LAST_TARGET_HWND.store(fg.0 as isize, Ordering::SeqCst);

    // Ignore Windows Desktop & Taskbar
    let class_name = get_window_class(fg);
    if matches!(
        class_name.as_str(),
        "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
    ) {
        return None;
    }

    let app_name = get_process_exe_name(pid);
    let lower_app = app_name.to_lowercase();
    let app_stem = lower_app.trim_end_matches(".exe");
    if excluded_apps.iter().any(|ex| {
        let e = ex.trim().to_lowercase();
        let e_stem = e.trim_end_matches(".exe").trim_end_matches(".app");
        !e_stem.is_empty() && (lower_app == e || app_stem == e_stem)
    }) {
        return None;
    }

    // Tier 1: Zero-clipboard UI Automation TextPattern
    let mut editable = false;
    if let Some(automation) = uia {
        if let Some((uia_text, is_edit)) = try_read_via_uia(automation) {
            editable = is_edit;
            if let Some(clean) = normalize_selected_text(&uia_text) {
                return Some(SelectionPayload {
                    text: clean,
                    x,
                    y,
                    editable,
                    app_name,
                });
            }
        }
    }

    // Tier 2: Clipboard-preserving Ctrl+C fallback (for Chromium/PDF/Electron/legacy apps)
    if let Some(clip_text) = try_read_via_ctrl_c() {
        if let Some(clean) = normalize_selected_text(&clip_text) {
            return Some(SelectionPayload {
                text: clean,
                x,
                y,
                editable,
                app_name,
            });
        }
    }

    None
}

fn try_read_via_uia(automation: &IUIAutomation) -> Option<(String, bool)> {
    unsafe {
        let elem = automation.GetFocusedElement().ok()?;
        let mut editable = false;

        if let Ok(ct) = elem.CurrentControlType() {
            if ct == UIA_EditControlTypeId || ct == UIA_DocumentControlTypeId {
                editable = true;
            }
        }
        if let Ok(vp_unk) = elem.GetCurrentPattern(UIA_ValuePatternId) {
            if let Ok(vp) = vp_unk.cast::<IUIAutomationValuePattern>() {
                if let Ok(ro) = vp.CurrentIsReadOnly() {
                    editable = !ro.as_bool();
                }
            }
        }

        let tp_unk = elem.GetCurrentPattern(UIA_TextPatternId).ok()?;
        let tp: IUIAutomationTextPattern = tp_unk.cast().ok()?;
        let ranges = tp.GetSelection().ok()?;
        let len = ranges.Length().ok()?;
        if len <= 0 {
            return None;
        }
        let mut combined = String::new();
        for i in 0..len.min(4) {
            if let Ok(range) = ranges.GetElement(i) {
                if let Ok(bstr) = range.GetText(6500) {
                    let s = bstr.to_string();
                    if !s.is_empty() {
                        if !combined.is_empty() {
                            combined.push('\n');
                        }
                        combined.push_str(&s);
                    }
                }
            }
        }
        if combined.trim().is_empty() {
            None
        } else {
            Some((combined, editable))
        }
    }
}

fn is_modifier_down() -> bool {
    unsafe {
        let keys = [
            VK_CONTROL,
            VK_LCONTROL,
            VK_RCONTROL,
            VK_MENU,
            VK_LMENU,
            VK_RMENU,
            VK_SHIFT,
            VK_LSHIFT,
            VK_RSHIFT,
        ];
        keys.iter()
            .any(|k| (GetAsyncKeyState(k.0 as i32) as u16 & 0x8000) != 0)
    }
}

fn send_ctrl_chord(vk: VIRTUAL_KEY) {
    let inputs = [
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    wScan: 0,
                    dwFlags: Default::default(),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: Default::default(),
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: vk,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VK_CONTROL,
                    wScan: 0,
                    dwFlags: KEYEVENTF_KEYUP,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        },
    ];
    unsafe {
        SendInput(&inputs, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Safe allowlist of HGLOBAL-backed clipboard formats (text, images, Explorer file drops, HTML, RTF).
/// Avoids non-HGLOBAL GDI handles and arbitrary third-party OLE delayed-render formats.
fn is_safe_hglobal_format(fmt: u32) -> bool {
    // Standard HGLOBAL formats: CF_TEXT(1), CF_OEMTEXT(7), CF_DIB(8), CF_UNICODETEXT(13), CF_HDROP(15), CF_LOCALE(16), CF_DIBV5(17)
    if matches!(fmt, 1 | 7 | 8 | 13 | 15 | 16 | 17) {
        return true;
    }
    if fmt < 0xC000 {
        return false;
    }
    let mut name_buf = [0u16; 128];
    let len = unsafe { GetClipboardFormatNameW(fmt, &mut name_buf) };
    if len <= 0 {
        return false;
    }
    let name = String::from_utf16_lossy(&name_buf[..len as usize]);
    matches!(
        name.as_str(),
        "HTML Format"
            | "Rich Text Format"
            | "PNG"
            | "image/png"
            | "Preferred DropEffect"
            | "FileNameW"
            | "FileName"
    )
}

struct ClipboardSnapshot {
    formats: Vec<(u32, Vec<u8>)>,
    /// True if clipboard contained a giant (>32 MB) payload we chose not to clone/disturb
    aborted_huge: bool,
}

const MAX_CLIPBOARD_SNAPSHOT_BYTES: usize = 32 * 1024 * 1024;

fn snapshot_clipboard() -> Option<ClipboardSnapshot> {
    unsafe {
        // Retry briefly if another app holds the clipboard lock
        let mut opened = false;
        for _ in 0..4 {
            if OpenClipboard(HWND::default()).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(8));
        }
        if !opened {
            return None;
        }

        let mut formats = Vec::new();
        let mut total_bytes = 0usize;
        let mut aborted_huge = false;
        let mut fmt = EnumClipboardFormats(0);

        while fmt != 0 {
            if is_safe_hglobal_format(fmt) {
                if let Ok(handle) = GetClipboardData(fmt) {
                    if !handle.0.is_null() {
                        let hglobal = HGLOBAL(handle.0);
                        let sz = GlobalSize(hglobal);
                        if sz > 0 {
                            if total_bytes + sz > MAX_CLIPBOARD_SNAPSHOT_BYTES {
                                aborted_huge = true;
                                break;
                            }
                            let ptr = GlobalLock(hglobal);
                            if !ptr.is_null() {
                                let slice = std::slice::from_raw_parts(ptr as *const u8, sz);
                                formats.push((fmt, slice.to_vec()));
                                total_bytes += sz;
                                let _ = GlobalUnlock(hglobal);
                            }
                        }
                    }
                }
            }
            fmt = EnumClipboardFormats(fmt);
        }

        let _ = CloseClipboard();
        Some(ClipboardSnapshot {
            formats,
            aborted_huge,
        })
    }
}

fn restore_clipboard(snap: ClipboardSnapshot) {
    if snap.aborted_huge {
        return;
    }
    unsafe {
        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(HWND::default()).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        if !opened {
            return;
        }

        if EmptyClipboard().is_ok() {
            for (fmt, data) in snap.formats {
                if data.is_empty() {
                    continue;
                }
                if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, data.len()) {
                    let dst = GlobalLock(hmem);
                    if !dst.is_null() {
                        std::ptr::copy_nonoverlapping(data.as_ptr(), dst as *mut u8, data.len());
                        let _ = GlobalUnlock(hmem);
                        if SetClipboardData(fmt, HANDLE(hmem.0)).is_err() {
                            let _ = GlobalFree(hmem);
                        }
                    } else {
                        let _ = GlobalFree(hmem);
                    }
                }
            }
        }

        let _ = CloseClipboard();
    }
}

fn try_read_via_ctrl_c() -> Option<String> {
    for _ in 0..8 {
        if !is_modifier_down() {
            break;
        }
        thread::sleep(Duration::from_millis(15));
    }
    if is_modifier_down() {
        return None;
    }

    // Snapshot all text, images (CF_DIB/PNG), copied files (CF_HDROP), HTML & RTF before touching clipboard
    let snap = snapshot_clipboard();
    if let Some(ref s) = snap {
        if s.aborted_huge {
            return None;
        }
    }

    let seq_before = unsafe { GetClipboardSequenceNumber() };

    send_ctrl_chord(VIRTUAL_KEY(0x43)); // 'C'

    let mut changed = false;
    for _ in 0..14 {
        thread::sleep(Duration::from_millis(10));
        if unsafe { GetClipboardSequenceNumber() } != seq_before {
            changed = true;
            break;
        }
    }

    if !changed {
        return None;
    }

    let captured = arboard::Clipboard::new().ok().and_then(|mut cb| cb.get_text().ok());

    if let Some(s) = snap {
        restore_clipboard(s);
    }

    captured
}

pub fn paste_replacement(text: &str) -> Result<(), String> {
    let snap = snapshot_clipboard();
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法访问剪贴板: {}", e))?;
    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("写入剪贴板失败: {}", e))?;

    let target_raw = LAST_TARGET_HWND.load(Ordering::SeqCst);
    if target_raw != 0 {
        unsafe {
            let _ = SetForegroundWindow(HWND(target_raw as *mut std::ffi::c_void));
        }
    }

    thread::sleep(Duration::from_millis(80));
    send_ctrl_chord(VIRTUAL_KEY(0x56)); // 'V'

    if let Some(s) = snap {
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(240));
            restore_clipboard(s);
        });
    }
    Ok(())
}

fn get_window_class(hwnd: HWND) -> String {
    let mut buf = [0u16; 128];
    let len = unsafe { GetClassNameW(hwnd, &mut buf) };
    if len <= 0 {
        return String::new();
    }
    String::from_utf16_lossy(&buf[..len as usize])
}

fn get_process_exe_name(pid: u32) -> String {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 260];
        let mut size = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_FORMAT(0),
            windows::core::PWSTR(buf.as_mut_ptr()),
            &mut size,
        )
        .is_ok();
        let _ = windows::Win32::Foundation::CloseHandle(handle);
        if !ok || size == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..size as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string()
    }
}

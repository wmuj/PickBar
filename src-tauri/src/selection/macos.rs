use crate::selection::{normalize_selected_text, SelectionControl, SelectionPayload, SelectionSignal};
use std::ffi::{c_char, c_void, CStr};
use std::io::Write;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFNumberRef = *const c_void;
type CFRunLoopRef = *const c_void;
type CFRunLoopSourceRef = *const c_void;
type CFMachPortRef = *const c_void;
type AXUIElementRef = *const c_void;
type CGEventRef = *const c_void;
type CGEventTapProxy = *const c_void;
type CGEventMask = u64;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_SCROLL_WHEEL: u32 = 22;
const K_CG_EVENT_KEY_DOWN: u32 = 10;
/// CGEventField::kCGKeyboardEventKeycode
const K_CG_KEYBOARD_EVENT_KEYCODE: u32 = 9;
/// kVK_Escape
const K_VK_ESCAPE: i64 = 0x35;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: u32 = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: u32 = 0xFFFF_FFFF;
const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: i32 = 3;
const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: u32 = 1 << 0;
const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: u32 = 1 << 4;

static TAP_RUNLOOP: AtomicUsize = AtomicUsize::new(0);

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
}

#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGEventTapCreate(
        tap: u32,
        place: u32,
        options: u32,
        events_of_interest: CGEventMask,
        callback: extern "C" fn(CGEventTapProxy, u32, CGEventRef, *mut c_void) -> CGEventRef,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: u32) -> i64;
    fn CGEventCreate(source: *const c_void) -> CGEventRef;
    fn CGEventCreateKeyboardEvent(
        source: *const c_void,
        virtual_key: u16,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventPost(tap: u32, event: CGEventRef);
    fn CGWindowListCopyWindowInfo(option: u32, relative_to_window: u32) -> CFArrayRef;
    fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFArrayGetCount(the_array: CFArrayRef) -> isize;
    fn CFArrayGetValueAtIndex(the_array: CFArrayRef, idx: isize) -> *const c_void;
    fn CFDictionaryGetValue(the_dict: CFDictionaryRef, key: *const c_void) -> *const c_void;
    fn CFNumberGetValue(number: CFNumberRef, the_type: i32, value_ptr: *mut c_void) -> bool;
    fn CFStringCreateWithCString(
        alloc: *const c_void,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCStringPtr(the_string: CFStringRef, encoding: u32) -> *const c_char;
    fn CFStringGetLength(the_string: CFStringRef) -> isize;
    fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFMachPortCreateRunLoopSource(
        allocator: *const c_void,
        port: CFMachPortRef,
        order: isize,
    ) -> CFRunLoopSourceRef;
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);
    static kCFRunLoopCommonModes: CFStringRef;
}

enum MacHookAction {
    SelectionCandidate { x: i32, y: i32 },
    OutsideClick,
    /// Escape key pressed while the OCR overlay may be active.
    Escape,
}

struct TapContext {
    tx: mpsc::Sender<MacHookAction>,
    tap: CFMachPortRef,
    down_pos: Option<(f64, f64)>,
    down_time: Option<Instant>,
    down_in_self: bool,
    last_up_pos: Option<(f64, f64)>,
    last_up_time: Option<Instant>,
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Append a sanitized lifecycle event to a local debug log. Never records the
/// selected text itself, only which stage of the selection pipeline was reached.
///
/// Opt-in: the selection event tap sees every mouse-up, so logging by default
/// would add a filesystem write to the normal input path. Set
/// `PICKBAR_DEBUG_SELECTION=1` when troubleshooting permissions or selection.
pub(crate) fn debug_log(msg: &str) {
    if std::env::var_os("PICKBAR_DEBUG_SELECTION").is_none() {
        return;
    }
    let Ok(home) = std::env::var("HOME") else { return };
    let path = std::path::Path::new(&home)
        .join("Library/Application Support/com.pickbar.desktop/selection-debug.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > 200_000 {
            let _ = std::fs::remove_file(&path);
        }
    }
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(f, "{} {}", ts, msg);
    }
}

fn make_cf_string(cstr_with_nul: &[u8]) -> CFStringRef {
    unsafe {
        CFStringCreateWithCString(
            ptr::null(),
            cstr_with_nul.as_ptr() as *const c_char,
            K_CF_STRING_ENCODING_UTF8,
        )
    }
}

/// Inspect topmost visible on-screen window under `(x, y)` to check whether it belongs to PickBar.
fn is_point_in_own_process(x: f64, y: f64) -> bool {
    unsafe {
        let arr = CGWindowListCopyWindowInfo(
            K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
            0,
        );
        if arr.is_null() {
            return false;
        }
        let k_pid = make_cf_string(b"kCGWindowOwnerPID\0");
        let k_bounds = make_cf_string(b"kCGWindowBounds\0");
        let k_alpha = make_cf_string(b"kCGWindowAlpha\0");
        let own_pid = std::process::id() as i32;

        let count = CFArrayGetCount(arr);
        let mut hit_own = false;
        for i in 0..count {
            let dict = CFArrayGetValueAtIndex(arr, i) as CFDictionaryRef;
            if dict.is_null() {
                continue;
            }
            let bounds_val = CFDictionaryGetValue(dict, k_bounds as *const c_void) as CFDictionaryRef;
            if bounds_val.is_null() {
                continue;
            }
            let mut rect = CGRect::default();
            if !CGRectMakeWithDictionaryRepresentation(bounds_val, &mut rect) {
                continue;
            }
            if rect.size.width <= 1.0 || rect.size.height <= 1.0 {
                continue;
            }
            // Skip invisible overlays
            let alpha_val = CFDictionaryGetValue(dict, k_alpha as *const c_void) as CFNumberRef;
            if !alpha_val.is_null() {
                let mut alpha_i: i32 = 1;
                if CFNumberGetValue(alpha_val, K_CF_NUMBER_SINT32_TYPE, &mut alpha_i as *mut i32 as *mut c_void) {
                    if alpha_i == 0 {
                        continue;
                    }
                }
            }
            let inside = x >= rect.origin.x
                && x <= rect.origin.x + rect.size.width
                && y >= rect.origin.y
                && y <= rect.origin.y + rect.size.height;
            if inside {
                let pid_val = CFDictionaryGetValue(dict, k_pid as *const c_void) as CFNumberRef;
                if !pid_val.is_null() {
                    let mut pid: i32 = 0;
                    if CFNumberGetValue(pid_val, K_CF_NUMBER_SINT32_TYPE, &mut pid as *mut i32 as *mut c_void) {
                        hit_own = pid == own_pid;
                    }
                }
                break;
            }
        }

        if !k_pid.is_null() {
            CFRelease(k_pid);
        }
        if !k_bounds.is_null() {
            CFRelease(k_bounds);
        }
        if !k_alpha.is_null() {
            CFRelease(k_alpha);
        }
        CFRelease(arr);
        hit_own
    }
}

extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: u32,
    event: CGEventRef,
    user_info: *mut c_void,
) -> CGEventRef {
    if user_info.is_null() {
        return event;
    }
    let ctx = unsafe { &mut *(user_info as *mut TapContext) };

    // macOS silently disables a HID event tap when its callback takes too long
    // (or on user-input events). Without re-enabling it the selection listener
    // dies permanently after the first slowdown while still reporting "OK".
    if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT
        || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT
    {
        debug_log("event tap disabled -> re-enable");
        if !ctx.tap.is_null() {
            unsafe { CGEventTapEnable(ctx.tap, true) };
        }
        return event;
    }

    let loc = unsafe { CGEventGetLocation(event) };

    match event_type {
        K_CG_EVENT_LEFT_MOUSE_DOWN => {
            let in_self = is_point_in_own_process(loc.x, loc.y);
            ctx.down_in_self = in_self;
            ctx.down_pos = Some((loc.x, loc.y));
            ctx.down_time = Some(Instant::now());
            if !in_self {
                let _ = ctx.tx.send(MacHookAction::OutsideClick);
            }
        }
        K_CG_EVENT_LEFT_MOUSE_UP => {
            let was_in_self = ctx.down_in_self;
            let down = ctx.down_pos.take();
            let down_time = ctx.down_time.take();
            ctx.down_in_self = false;

            let now = Instant::now();
            let held_ms = down_time
                .map(|t| now.duration_since(t).as_millis() as u64)
                .unwrap_or(0);
            let is_drag = down
                .map(|(dx, dy)| (loc.x - dx).hypot(loc.y - dy) >= 12.0 && held_ms >= 65)
                .unwrap_or(false);
            let is_dbl = match (ctx.last_up_pos, ctx.last_up_time) {
                (Some((px, py)), Some(pt)) => {
                    now.duration_since(pt).as_millis() <= 420
                        && (loc.x - px).hypot(loc.y - py) <= 6.0
                }
                _ => false,
            };
            ctx.last_up_pos = Some((loc.x, loc.y));
            ctx.last_up_time = Some(now);
            debug_log(&format!(
                "mouse up was_in_self={} drag={} dbl={} at=({}, {})",
                was_in_self,
                is_drag,
                is_dbl,
                loc.x.round() as i32,
                loc.y.round() as i32
            ));
            if !was_in_self && (is_drag || is_dbl) {
                debug_log("mouse candidate -> worker");
                let _ = ctx.tx.send(MacHookAction::SelectionCandidate {
                    x: loc.x.round() as i32,
                    y: loc.y.round() as i32,
                });
            }
        }
        K_CG_EVENT_RIGHT_MOUSE_DOWN | K_CG_EVENT_SCROLL_WHEEL => {
            if !is_point_in_own_process(loc.x, loc.y) {
                let _ = ctx.tx.send(MacHookAction::OutsideClick);
            }
        }
        // Carbon's RegisterEventHotKey does not reliably deliver modifier-less
        // hotkeys (Escape) through the global-shortcut plugin. We already have a
        // listen-only HID event tap, so detect Escape here and let the app cancel
        // the capture overlay. No-op when nothing is being captured.
        K_CG_EVENT_KEY_DOWN => {
            let keycode = unsafe { CGEventGetIntegerValueField(event, K_CG_KEYBOARD_EVENT_KEYCODE) };
            if keycode == K_VK_ESCAPE {
                let _ = ctx.tx.send(MacHookAction::Escape);
            }
        }
        _ => {}
    }

    event
}

pub fn start_listener(
    control: Arc<SelectionControl>,
    on_signal: Arc<dyn Fn(SelectionSignal) + Send + Sync + 'static>,
) {
    let (tx, rx) = mpsc::channel::<MacHookAction>();
    debug_log(&format!(
        "start_listener trusted={} enabled={}",
        is_accessibility_trusted(),
        control.enabled.load(Ordering::SeqCst)
    ));

    // Thread 1: CGEventTap loop (cleanly stopped via stop_listener -> CFRunLoopStop)
    thread::Builder::new()
        .name("pickbar-macos-tap".to_string())
        .spawn(move || unsafe {
            let ctx = Box::into_raw(Box::new(TapContext {
                tx,
                tap: ptr::null(),
                down_pos: None,
                down_time: None,
                down_in_self: false,
                last_up_pos: None,
                last_up_time: None,
            }));
            let mask: CGEventMask = (1u64 << K_CG_EVENT_LEFT_MOUSE_DOWN)
                | (1u64 << K_CG_EVENT_LEFT_MOUSE_UP)
                | (1u64 << K_CG_EVENT_RIGHT_MOUSE_DOWN)
                | (1u64 << K_CG_EVENT_SCROLL_WHEEL)
                | (1u64 << K_CG_EVENT_KEY_DOWN);

            let tap = CGEventTapCreate(
                K_CG_HID_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                mask,
                event_tap_callback,
                ctx as *mut c_void,
            );
            if tap.is_null() {
                debug_log("CGEventTapCreate FAILED (null) - check Accessibility/Input Monitoring");
                drop(Box::from_raw(ctx));
                return;
            }
            (*ctx).tap = tap;
            debug_log("CGEventTapCreate OK");
            let source = CFMachPortCreateRunLoopSource(ptr::null(), tap, 0);
            if !source.is_null() {
                let rl = CFRunLoopGetCurrent();
                TAP_RUNLOOP.store(rl as usize, Ordering::SeqCst);
                CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
                CFRunLoopRun();
                TAP_RUNLOOP.store(0, Ordering::SeqCst);
                CFRelease(source);
            }
            CFRelease(tap);
            drop(Box::from_raw(ctx));
        })
        .ok();

    // Thread 2: Selection worker
    thread::Builder::new()
        .name("pickbar-macos-worker".to_string())
        .spawn(move || {
            while let Ok(action) = rx.recv() {
                match action {
                    MacHookAction::OutsideClick => {
                        on_signal(SelectionSignal::OutsideClick);
                    }
                    MacHookAction::Escape => {
                        debug_log("escape key -> cancel capture signal");
                        on_signal(SelectionSignal::Escape);
                    }
                    MacHookAction::SelectionCandidate { x, y } => {
                        if !control.enabled.load(Ordering::SeqCst) {
                            debug_log("candidate skipped: selection disabled");
                            continue;
                        }
                        thread::sleep(Duration::from_millis(55));
                        let app_name = read_focused_app_name().unwrap_or_default();
                        if is_app_excluded(&app_name, &control.excluded_apps.lock().unwrap()) {
                            debug_log(&format!("candidate skipped: excluded app `{}`", app_name));
                            continue;
                        }
                        let selected = read_selected_text_macos();
                        debug_log(&format!(
                            "read_selected_text {} app=`{}`",
                            if selected.is_some() { "OK" } else { "EMPTY" },
                            app_name
                        ));
                        if let Some((text, editable)) = selected {
                            if let Some(clean) = normalize_selected_text(&text) {
                                debug_log("emit Selected signal");
                                on_signal(SelectionSignal::Selected(SelectionPayload {
                                    text: clean,
                                    x,
                                    y,
                                    editable,
                                    app_name,
                                }));
                            }
                        }
                    }
                }
            }
        })
        .ok();
}

pub fn stop_listener() {
    let rl = TAP_RUNLOOP.swap(0, Ordering::SeqCst);
    if rl != 0 {
        unsafe {
            CFRunLoopStop(rl as CFRunLoopRef);
        }
    }
}

fn is_app_excluded(app_name: &str, excluded: &[String]) -> bool {
    let lower = app_name.trim().to_lowercase();
    if lower.is_empty() {
        return false;
    }
    excluded.iter().any(|ex| {
        let stem = ex
            .trim()
            .to_lowercase()
            .trim_end_matches(".exe")
            .trim_end_matches(".app")
            .to_string();
        !stem.is_empty() && (lower == stem || lower.contains(&stem))
    })
}

pub fn capture_selection_now() -> Option<SelectionPayload> {
    let loc = unsafe {
        let ev = CGEventCreate(ptr::null());
        if ev.is_null() {
            CGPoint { x: 400.0, y: 300.0 }
        } else {
            let p = CGEventGetLocation(ev);
            CFRelease(ev);
            p
        }
    };
    let app_name = read_focused_app_name().unwrap_or_default();
    let (text, editable) = read_selected_text_macos()?;
    let clean = normalize_selected_text(&text)?;
    Some(SelectionPayload {
        text: clean,
        x: loc.x.round() as i32,
        y: loc.y.round() as i32,
        editable,
        app_name,
    })
}

fn cf_string_to_rust(cf_str: CFStringRef) -> Option<String> {
    if cf_str.is_null() {
        return None;
    }
    unsafe {
        let fast = CFStringGetCStringPtr(cf_str, K_CF_STRING_ENCODING_UTF8);
        if !fast.is_null() {
            return CStr::from_ptr(fast).to_str().ok().map(|s| s.to_string());
        }
        let len = CFStringGetLength(cf_str);
        let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
        let mut buf = vec![0u8; max_size as usize];
        if CFStringGetCString(
            cf_str,
            buf.as_mut_ptr() as *mut c_char,
            max_size,
            K_CF_STRING_ENCODING_UTF8,
        ) {
            return CStr::from_ptr(buf.as_ptr() as *const c_char)
                .to_str()
                .ok()
                .map(|s| s.to_string());
        }
        None
    }
}

fn read_focused_app_name() -> Option<String> {
    unsafe {
        if !AXIsProcessTrusted() {
            return None;
        }
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return None;
        }
        let attr_app = make_cf_string(b"AXFocusedApplication\0");
        let mut focused_app: CFTypeRef = ptr::null();
        let err1 = AXUIElementCopyAttributeValue(sys, attr_app, &mut focused_app);
        CFRelease(attr_app);
        CFRelease(sys);
        if err1 != 0 || focused_app.is_null() {
            return None;
        }
        let attr_title = make_cf_string(b"AXTitle\0");
        let mut title_val: CFTypeRef = ptr::null();
        let err2 = AXUIElementCopyAttributeValue(focused_app, attr_title, &mut title_val);
        CFRelease(attr_title);
        CFRelease(focused_app);
        if err2 != 0 || title_val.is_null() {
            return None;
        }
        let out = cf_string_to_rust(title_val);
        CFRelease(title_val);
        out
    }
}

fn read_via_ax() -> Option<(String, bool)> {
    unsafe {
        if !AXIsProcessTrusted() {
            return None;
        }
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return None;
        }
        let attr_focused = make_cf_string(b"AXFocusedUIElement\0");
        let mut focused: CFTypeRef = ptr::null();
        let err1 = AXUIElementCopyAttributeValue(sys, attr_focused, &mut focused);
        CFRelease(attr_focused);
        CFRelease(sys);
        if err1 != 0 || focused.is_null() {
            return None;
        }

        // Check if focused element is an editable text input
        let mut editable = false;
        let attr_role = make_cf_string(b"AXRole\0");
        let mut role_val: CFTypeRef = ptr::null();
        if AXUIElementCopyAttributeValue(focused, attr_role, &mut role_val) == 0 && !role_val.is_null() {
            if let Some(role) = cf_string_to_rust(role_val) {
                if matches!(
                    role.as_str(),
                    "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField"
                ) {
                    editable = true;
                }
            }
            CFRelease(role_val);
        }
        CFRelease(attr_role);

        let attr_sel = make_cf_string(b"AXSelectedText\0");
        let mut sel_val: CFTypeRef = ptr::null();
        let err2 = AXUIElementCopyAttributeValue(focused, attr_sel, &mut sel_val);
        CFRelease(attr_sel);
        CFRelease(focused);
        if err2 != 0 || sel_val.is_null() {
            return None;
        }

        let out = cf_string_to_rust(sel_val);
        CFRelease(sel_val);
        out.map(|s| (s, editable))
    }
}

fn send_cmd_key(keycode: u16) {
    unsafe {
        let down = CGEventCreateKeyboardEvent(ptr::null(), keycode, true);
        let up = CGEventCreateKeyboardEvent(ptr::null(), keycode, false);
        if !down.is_null() {
            CGEventSetFlags(down, K_CG_EVENT_FLAG_MASK_COMMAND);
            CGEventPost(K_CG_HID_EVENT_TAP, down);
            CFRelease(down);
        }
        if !up.is_null() {
            CGEventSetFlags(up, K_CG_EVENT_FLAG_MASK_COMMAND);
            CGEventPost(K_CG_HID_EVENT_TAP, up);
            CFRelease(up);
        }
    }
}

fn read_selected_text_macos() -> Option<(String, bool)> {
    if let Some((ax_text, editable)) = read_via_ax() {
        if !ax_text.trim().is_empty() {
            return Some((ax_text, editable));
        }
    }

    // Clipboard-preserving Cmd+C fallback (preserves both text and images!)
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let prev_text = clipboard.get_text().ok();
    let prev_img = if prev_text.is_none() {
        clipboard.get_image().ok().map(|img| {
            arboard::ImageData {
                width: img.width,
                height: img.height,
                bytes: std::borrow::Cow::Owned(img.bytes.into_owned()),
            }
        })
    } else {
        None
    };

    let sentinel = format!("__pickbar_probe_{}__", uuid::Uuid::new_v4());
    let _ = clipboard.set_text(sentinel.clone());

    send_cmd_key(8); // 'C'
    thread::sleep(Duration::from_millis(90));

    let captured = clipboard.get_text().ok();
    if let Some(old) = prev_text {
        let _ = clipboard.set_text(old);
    } else if let Some(img) = prev_img {
        let _ = clipboard.set_image(img);
    } else {
        let _ = clipboard.clear();
    }

    captured.filter(|s| s != &sentinel).map(|s| (s, false))
}

pub fn paste_replacement(text: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法访问剪贴板: {}", e))?;
    let prev_text = clipboard.get_text().ok();
    let prev_img = if prev_text.is_none() {
        clipboard.get_image().ok().map(|img| arboard::ImageData {
            width: img.width,
            height: img.height,
            bytes: std::borrow::Cow::Owned(img.bytes.into_owned()),
        })
    } else {
        None
    };

    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("写入剪贴板失败: {}", e))?;

    thread::sleep(Duration::from_millis(80));
    send_cmd_key(9); // 'V'

    thread::spawn(move || {
        thread::sleep(Duration::from_millis(240));
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Some(old) = prev_text {
                let _ = cb.set_text(old);
            } else if let Some(img) = prev_img {
                let _ = cb.set_image(img);
            }
        }
    });
    Ok(())
}

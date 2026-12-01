use crate::selection::{normalize_selected_text, SelectionControl, SelectionPayload, SelectionSignal};
use std::ffi::{c_char, c_void, CStr};
use std::ptr;
use std::sync::atomic::Ordering;
use std::sync::{mpsc, Arc};
use std::thread;
use std::time::{Duration, Instant};

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFRunLoopRef = *const c_void;
type CFRunLoopSourceRef = *const c_void;
type CFMachPortRef = *const c_void;
type AXUIElementRef = *const c_void;
type CGEventRef = *const c_void;
type CGEventTapProxy = *const c_void;
type CGEventMask = u64;

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}

const K_CG_HID_EVENT_TAP: u32 = 0;
const K_CG_HEAD_INSERT_EVENT_TAP: u32 = 0;
const K_CG_EVENT_TAP_OPTION_LISTEN_ONLY: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
const K_CG_EVENT_SCROLL_WHEEL: u32 = 22;
const K_CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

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
    fn CGEventCreate(source: *const c_void) -> CGEventRef;
    fn CGEventCreateKeyboardEvent(
        source: *const c_void,
        virtual_key: u16,
        key_down: bool,
    ) -> CGEventRef;
    fn CGEventSetFlags(event: CGEventRef, flags: u64);
    fn CGEventPost(tap: u32, event: CGEventRef);
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    fn CFRelease(cf: CFTypeRef);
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
    static kCFRunLoopCommonModes: CFStringRef;
}

enum MacHookAction {
    SelectionCandidate { x: i32, y: i32 },
    OutsideClick,
}

struct TapContext {
    tx: mpsc::Sender<MacHookAction>,
    down_pos: Option<(f64, f64)>,
    last_up_pos: Option<(f64, f64)>,
    last_up_time: Option<Instant>,
}

pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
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
    let loc = unsafe { CGEventGetLocation(event) };

    match event_type {
        K_CG_EVENT_LEFT_MOUSE_DOWN => {
            ctx.down_pos = Some((loc.x, loc.y));
            let _ = ctx.tx.send(MacHookAction::OutsideClick);
        }
        K_CG_EVENT_LEFT_MOUSE_UP => {
            let now = Instant::now();
            let is_drag = ctx
                .down_pos
                .take()
                .map(|(dx, dy)| (loc.x - dx).hypot(loc.y - dy) >= 8.0)
                .unwrap_or(false);
            let is_dbl = match (ctx.last_up_pos, ctx.last_up_time) {
                (Some((px, py)), Some(pt)) => {
                    now.duration_since(pt).as_millis() <= 450
                        && (loc.x - px).hypot(loc.y - py) <= 6.0
                }
                _ => false,
            };
            ctx.last_up_pos = Some((loc.x, loc.y));
            ctx.last_up_time = Some(now);
            if is_drag || is_dbl {
                let _ = ctx.tx.send(MacHookAction::SelectionCandidate {
                    x: loc.x.round() as i32,
                    y: loc.y.round() as i32,
                });
            }
        }
        K_CG_EVENT_RIGHT_MOUSE_DOWN | K_CG_EVENT_SCROLL_WHEEL => {
            let _ = ctx.tx.send(MacHookAction::OutsideClick);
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

    // Thread 1: CGEventTap loop
    thread::Builder::new()
        .name("pickbar-macos-tap".to_string())
        .spawn(move || unsafe {
            let ctx = Box::into_raw(Box::new(TapContext {
                tx,
                down_pos: None,
                last_up_pos: None,
                last_up_time: None,
            }));
            let mask: CGEventMask = (1u64 << K_CG_EVENT_LEFT_MOUSE_DOWN)
                | (1u64 << K_CG_EVENT_LEFT_MOUSE_UP)
                | (1u64 << K_CG_EVENT_RIGHT_MOUSE_DOWN)
                | (1u64 << K_CG_EVENT_SCROLL_WHEEL);

            let tap = CGEventTapCreate(
                K_CG_HID_EVENT_TAP,
                K_CG_HEAD_INSERT_EVENT_TAP,
                K_CG_EVENT_TAP_OPTION_LISTEN_ONLY,
                mask,
                event_tap_callback,
                ctx as *mut c_void,
            );
            if tap.is_null() {
                drop(Box::from_raw(ctx));
                return;
            }
            let source = CFMachPortCreateRunLoopSource(ptr::null(), tap, 0);
            if !source.is_null() {
                let rl = CFRunLoopGetCurrent();
                CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
                CGEventTapEnable(tap, true);
                CFRunLoopRun();
                CFRelease(source);
            }
            CFRelease(tap);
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
                    MacHookAction::SelectionCandidate { x, y } => {
                        if !control.enabled.load(Ordering::SeqCst) {
                            continue;
                        }
                        thread::sleep(Duration::from_millis(50));
                        if let Some(text) = read_selected_text_macos() {
                            if let Some(clean) = normalize_selected_text(&text) {
                                on_signal(SelectionSignal::Selected(SelectionPayload {
                                    text: clean,
                                    x,
                                    y,
                                    editable: false,
                                    app_name: String::new(),
                                }));
                            }
                        }
                    }
                }
            }
        })
        .ok();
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
    let text = read_selected_text_macos()?;
    let clean = normalize_selected_text(&text)?;
    Some(SelectionPayload {
        text: clean,
        x: loc.x.round() as i32,
        y: loc.y.round() as i32,
        editable: false,
        app_name: String::new(),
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

fn read_via_ax() -> Option<String> {
    unsafe {
        if !AXIsProcessTrusted() {
            return None;
        }
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return None;
        }
        let attr_focused = CFStringCreateWithCString(
            ptr::null(),
            b"AXFocusedUIElement\0".as_ptr() as *const c_char,
            K_CF_STRING_ENCODING_UTF8,
        );
        let mut focused: CFTypeRef = ptr::null();
        let err1 = AXUIElementCopyAttributeValue(sys, attr_focused, &mut focused);
        CFRelease(attr_focused);
        CFRelease(sys);
        if err1 != 0 || focused.is_null() {
            return None;
        }

        let attr_sel = CFStringCreateWithCString(
            ptr::null(),
            b"AXSelectedText\0".as_ptr() as *const c_char,
            K_CF_STRING_ENCODING_UTF8,
        );
        let mut sel_val: CFTypeRef = ptr::null();
        let err2 = AXUIElementCopyAttributeValue(focused, attr_sel, &mut sel_val);
        CFRelease(attr_sel);
        CFRelease(focused);
        if err2 != 0 || sel_val.is_null() {
            return None;
        }

        let out = cf_string_to_rust(sel_val);
        CFRelease(sel_val);
        out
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

fn read_selected_text_macos() -> Option<String> {
    if let Some(ax_text) = read_via_ax() {
        if !ax_text.trim().is_empty() {
            return Some(ax_text);
        }
    }

    // Clipboard-preserving Cmd+C fallback (keycode 8 = 'C' on macOS)
    let mut clipboard = arboard::Clipboard::new().ok()?;
    let prev = clipboard.get_text().ok();
    let sentinel = format!("__pickbar_probe_{}__", uuid::Uuid::new_v4());
    let _ = clipboard.set_text(sentinel.clone());

    send_cmd_key(8);
    thread::sleep(Duration::from_millis(90));

    let captured = clipboard.get_text().ok();
    if let Some(old) = prev {
        let _ = clipboard.set_text(old);
    }

    captured.filter(|s| s != &sentinel)
}

pub fn paste_replacement(text: &str) -> Result<(), String> {
    let mut clipboard = arboard::Clipboard::new().map_err(|e| format!("无法访问剪贴板: {}", e))?;
    let prev = clipboard.get_text().ok();
    clipboard
        .set_text(text.to_string())
        .map_err(|e| format!("写入剪贴板失败: {}", e))?;

    thread::sleep(Duration::from_millis(80));
    send_cmd_key(9); // keycode 9 = 'V' on macOS

    if let Some(old) = prev {
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(220));
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(old);
            }
        });
    }
    Ok(())
}

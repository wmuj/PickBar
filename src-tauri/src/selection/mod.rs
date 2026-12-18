use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};

#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "macos")]
mod macos;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectionPayload {
    pub text: String,
    pub x: i32,
    pub y: i32,
    pub editable: bool,
    pub app_name: String,
}

#[derive(Debug, Clone)]
pub enum SelectionSignal {
    Selected(SelectionPayload),
    OutsideClick,
    /// Escape pressed (used to cancel an active capture overlay on macOS).
    Escape,
}

pub struct SelectionControl {
    pub enabled: Arc<AtomicBool>,
    pub excluded_apps: Arc<Mutex<Vec<String>>>,
}

impl SelectionControl {
    pub fn new(enabled: bool, excluded_apps: Vec<String>) -> Self {
        Self {
            enabled: Arc::new(AtomicBool::new(enabled)),
            excluded_apps: Arc::new(Mutex::new(excluded_apps)),
        }
    }
}

/// Filter out whitespace-only, overly long, or single punctuation noise.
pub fn normalize_selected_text(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let char_count = trimmed.chars().count();
    if char_count == 1 && !trimmed.chars().next().unwrap().is_alphanumeric() {
        return None;
    }
    if char_count > 6000 {
        let truncated: String = trimmed.chars().take(6000).collect();
        return Some(truncated);
    }
    Some(trimmed.to_string())
}

pub fn start_listener(
    control: Arc<SelectionControl>,
    on_signal: Arc<dyn Fn(SelectionSignal) + Send + Sync + 'static>,
) {
    #[cfg(target_os = "windows")]
    windows::start_listener(control, on_signal);

    #[cfg(target_os = "macos")]
    macos::start_listener(control, on_signal);

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (control, on_signal);
    }
}

pub fn stop_listener() {
    #[cfg(target_os = "windows")]
    windows::stop_listener();

    #[cfg(target_os = "macos")]
    macos::stop_listener();
}

pub fn capture_selection_now() -> Option<SelectionPayload> {
    #[cfg(target_os = "windows")]
    {
        windows::capture_selection_now()
    }
    #[cfg(target_os = "macos")]
    {
        macos::capture_selection_now()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        None
    }
}

pub fn paste_replacement(text: &str) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows::paste_replacement(text)
    }
    #[cfg(target_os = "macos")]
    {
        macos::paste_replacement(text)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = text;
        Err("当前平台暂不支持原位粘贴".to_string())
    }
}

/// Sanitized lifecycle log shared by the macOS listener and the app callback.
pub fn debug_log(msg: &str) {
    #[cfg(target_os = "macos")]
    macos::debug_log(msg);

    #[cfg(not(target_os = "macos"))]
    let _ = msg;
}

pub fn has_accessibility_permission() -> bool {
    #[cfg(target_os = "macos")]
    {
        macos::is_accessibility_trusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

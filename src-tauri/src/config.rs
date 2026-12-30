use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use tauri::{AppHandle, Manager};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum BackendKind {
    Doubao,
    Bilibili,
    OpenAiCompatible,
}

impl Default for BackendKind {
    fn default() -> Self {
        Self::Doubao
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DoubaoTransport {
    /// Try pure HTTP first (0 background browser); auto-fallback to on-demand WebView on risk control, auto-destroyed when idle.
    Auto,
    /// Strict pure HTTP only (never spawns a signing WebView).
    PureHttpOnly,
    /// Always use on-demand hidden WebView fetch (auto-destroyed after idle timeout).
    OnDemandWebView,
}

impl Default for DoubaoTransport {
    fn default() -> Self {
        Self::Auto
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenAiConfig {
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

impl Default for OpenAiConfig {
    fn default() -> Self {
        Self {
            base_url: "https://ark.cn-beijing.volces.com/api/v3".to_string(),
            api_key: String::new(),
            model: "doubao-seed-1-6-flash-250615".to_string(),
        }
    }
}

fn default_capture_shortcut() -> String {
    "Alt+S".to_string()
}

fn default_input_shortcut() -> String {
    "Alt+Q".to_string()
}

fn default_tts_voice() -> String {
    "auto".to_string()
}

fn default_bilibili_model() -> String {
    "Index-Translate-35B-A3B".to_string()
}

pub const DEFAULT_TOOLBAR_OFFSET: i32 = 14;
pub const TOOLBAR_OFFSET_MIN: i32 = 4;
pub const TOOLBAR_OFFSET_MAX: i32 = 80;

pub fn clamp_toolbar_offset(offset: i32) -> i32 {
    offset.clamp(TOOLBAR_OFFSET_MIN, TOOLBAR_OFFSET_MAX)
}

fn default_toolbar_offset() -> i32 {
    DEFAULT_TOOLBAR_OFFSET
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppConfig {
    pub enabled: bool,
    pub backend: BackendKind,
    pub doubao_transport: DoubaoTransport,
    #[serde(default = "default_bilibili_model")]
    pub bilibili_model: String,
    pub default_target_lang: String,
    pub theme: String,
    pub shortcut: String,
    #[serde(default = "default_capture_shortcut")]
    pub capture_shortcut: String,
    #[serde(default = "default_input_shortcut")]
    pub input_shortcut: String,
    #[serde(default = "default_tts_voice")]
    pub tts_voice: String,
    #[serde(default)]
    pub tts_rate: i32,
    pub auto_launch: bool,
    pub enabled_actions: Vec<String>,
    #[serde(default = "default_toolbar_offset")]
    pub toolbar_offset: i32,
    pub excluded_apps: Vec<String>,
    pub openai: OpenAiConfig,
    #[serde(default)]
    pub custom_prompts: HashMap<String, String>,
    #[serde(default)]
    pub result_width: Option<f64>,
    #[serde(default)]
    pub result_height: Option<f64>,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            backend: BackendKind::Doubao,
            doubao_transport: DoubaoTransport::Auto,
            bilibili_model: default_bilibili_model(),
            default_target_lang: "auto".to_string(),
            theme: "system".to_string(),
            shortcut: "Alt+D".to_string(),
            capture_shortcut: default_capture_shortcut(),
            input_shortcut: default_input_shortcut(),
            tts_voice: default_tts_voice(),
            tts_rate: 0,
            auto_launch: false,
            enabled_actions: vec![
                "translate".to_string(),
                "explain".to_string(),
                "summarize".to_string(),
                "search".to_string(),
                "polish".to_string(),
                "copy".to_string(),
            ],
            toolbar_offset: DEFAULT_TOOLBAR_OFFSET,
            excluded_apps: vec![
                "keepass.exe".to_string(),
                "keepassxc.exe".to_string(),
                "1password.exe".to_string(),
                "bitwarden.exe".to_string(),
                "mstsc.exe".to_string(),
            ],
            openai: OpenAiConfig::default(),
            custom_prompts: HashMap::new(),
            result_width: None,
            result_height: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoSession {
    pub cookies: HashMap<String, String>,
    pub device_id: String,
    pub web_id: String,
    pub fp: String,
    pub updated_at: u64,
}

impl DoubaoSession {
    pub fn is_logged_in(&self) -> bool {
        let has_sid = self
            .cookies
            .get("sessionid")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        let has_sid_tt = self
            .cookies
            .get("sid_tt")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        has_sid || has_sid_tt
    }

    pub fn cookie_header(&self) -> String {
        let mut pairs: Vec<String> = self
            .cookies
            .iter()
            .filter(|(_, v)| !v.is_empty())
            .map(|(k, v)| format!("{}={}", k, v))
            .collect();
        pairs.sort();
        pairs.join("; ")
    }

    pub fn csrf_token(&self) -> String {
        self.cookies
            .get("passport_csrf_token")
            .or_else(|| self.cookies.get("passport_csrf_token_default"))
            .cloned()
            .unwrap_or_default()
    }

    pub fn ms_token(&self) -> String {
        self.cookies.get("msToken").cloned().unwrap_or_default()
    }

    pub fn effective_fp(&self) -> String {
        if !self.fp.is_empty() {
            return self.fp.clone();
        }
        self.cookies
            .get("s_v_web_id")
            .cloned()
            .unwrap_or_else(|| "verify_pickbar_default_fp".to_string())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DoubaoStatus {
    pub logged_in: bool,
    pub cookie_count: usize,
    pub login_window_open: bool,
    pub worker_window_alive: bool,
    pub last_channel: String,
    pub updated_at: u64,
}

fn config_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("Failed to resolve config dir: {}", e))?;
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| format!("Failed to create config dir: {}", e))?;
    }
    Ok(dir)
}

pub fn load_config(app: &AppHandle) -> AppConfig {
    let Ok(dir) = config_dir(app) else {
        return AppConfig::default();
    };
    let path = dir.join("config.json");
    let mut cfg = fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<AppConfig>(&s).ok())
        .unwrap_or_default();

    // Seamlessly migrate untouched v0.1.0 5-action default list to include search & speak
    let legacy_default = ["translate", "explain", "summarize", "polish", "copy"];
    if cfg.enabled_actions.len() == legacy_default.len()
        && cfg
            .enabled_actions
            .iter()
            .zip(legacy_default.iter())
            .all(|(a, b)| a == b)
    {
        cfg.enabled_actions = AppConfig::default().enabled_actions;
    }
    cfg.tts_rate = crate::tts::clamp_tts_rate(cfg.tts_rate);
    cfg.toolbar_offset = clamp_toolbar_offset(cfg.toolbar_offset);
    cfg
}

pub fn save_config(app: &AppHandle, cfg: &AppConfig) -> Result<(), String> {
    let dir = config_dir(app)?;
    let path = dir.join("config.json");
    let json = serde_json::to_string_pretty(cfg).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn load_doubao_session(app: &AppHandle) -> DoubaoSession {
    let Ok(dir) = config_dir(app) else {
        return DoubaoSession::default();
    };
    let path = dir.join("doubao_session.json");
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<DoubaoSession>(&s).ok())
        .unwrap_or_default()
}

pub fn save_doubao_session(app: &AppHandle, session: &DoubaoSession) -> Result<(), String> {
    let dir = config_dir(app)?;
    let path = dir.join("doubao_session.json");
    let json = serde_json::to_string_pretty(session).map_err(|e| e.to_string())?;
    fs::write(path, json).map_err(|e| e.to_string())
}

pub fn clear_doubao_session(app: &AppHandle) -> Result<(), String> {
    let dir = config_dir(app)?;
    let path = dir.join("doubao_session.json");
    if path.exists() {
        let _ = fs::remove_file(path);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deserializes_legacy_config_without_tts_rate() {
        let legacy_json = r#"{
            "enabled": true,
            "backend": "doubao",
            "doubaoTransport": "auto",
            "defaultTargetLang": "auto",
            "theme": "system",
            "shortcut": "Alt+D",
            "autoLaunch": false,
            "enabledActions": ["translate"],
            "excludedApps": [],
            "openai": {
                "baseUrl": "https://api.openai.com/v1",
                "apiKey": "",
                "model": "gpt-4o-mini"
            }
        }"#;
        let parsed: AppConfig =
            serde_json::from_str(legacy_json).expect("legacy config should parse");
        assert_eq!(parsed.tts_rate, 0);
        assert_eq!(parsed.tts_voice, "auto");
        assert_eq!(parsed.toolbar_offset, DEFAULT_TOOLBAR_OFFSET);
    }

    #[test]
    fn clamps_toolbar_offset_bounds() {
        assert_eq!(clamp_toolbar_offset(-10), TOOLBAR_OFFSET_MIN);
        assert_eq!(clamp_toolbar_offset(14), 14);
        assert_eq!(clamp_toolbar_offset(42), 42);
        assert_eq!(clamp_toolbar_offset(500), TOOLBAR_OFFSET_MAX);
    }
}

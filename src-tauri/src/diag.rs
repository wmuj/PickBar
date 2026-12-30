use crate::config::{AppConfig, DoubaoStatus};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_LOG_LINES: usize = 80;

pub struct DiagLog {
    lines: Mutex<VecDeque<String>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCheckResult {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub release_url: String,
    pub notes: String,
}

impl DiagLog {
    pub fn new() -> Self {
        let log = Self {
            lines: Mutex::new(VecDeque::with_capacity(MAX_LOG_LINES)),
        };
        log.push("PickBar runtime initialized");
        log
    }

    /// Record a strictly sanitized operational event (never cookies, API keys, or user text).
    pub fn push(&self, msg: &str) {
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let entry = format!("[{}] {}", ts, msg);
        let mut g = self.lines.lock().unwrap();
        if g.len() >= MAX_LOG_LINES {
            g.pop_front();
        }
        g.push_back(entry);
    }

    pub fn build_report(
        &self,
        cfg: &AppConfig,
        status: &DoubaoStatus,
        history_total: usize,
        history_starred: usize,
    ) -> String {
        let recent: Vec<String> = {
            let g = self.lines.lock().unwrap();
            g.iter().rev().take(25).cloned().collect::<Vec<_>>().into_iter().rev().collect()
        };

        format!(
            "=== PickBar 脱敏诊断报告（不含任何 Cookie、API Key 或划词内容）===\n\
             Version: v{}\n\
             Platform: {} / {}\n\
             Backend: {:?} | DoubaoTransport: {:?} | BilibiliModel: {}\n\
             DoubaoLoggedIn: {} (cookies: {}, lastChannel: {}, workerAlive: {})\n\
             Theme: {} | TargetLang: {} | TtsVoice: {} (rate: {})\n\
             AutoLaunch: config={} | system={}\n\
             Shortcuts: select=`{}` capture=`{}` input=`{}`\n\
             EnabledActions: {:?} | ToolbarOffset: {}px\n\
             ExcludedAppsCount: {}\n\
             History: {} total ({} starred)\n\
             --- Recent Events ({}) ---\n{}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            cfg.backend,
            cfg.doubao_transport,
            crate::doubao::effective_bilibili_model(&cfg.bilibili_model),
            status.logged_in,
            status.cookie_count,
            status.last_channel,
            status.worker_window_alive,
            cfg.theme,
            cfg.default_target_lang,
            cfg.tts_voice,
            crate::tts::clamp_tts_rate(cfg.tts_rate),
            cfg.auto_launch,
            crate::autostart::status(),
            cfg.shortcut,
            cfg.capture_shortcut,
            cfg.input_shortcut,
            cfg.enabled_actions,
            crate::config::clamp_toolbar_offset(cfg.toolbar_offset),
            cfg.excluded_apps.len(),
            history_total,
            history_starred,
            recent.len(),
            recent.join("\n")
        )
    }
}

pub fn is_newer_semver(current: &str, latest: &str) -> bool {
    let parse = |s: &str| -> (u32, u32, u32) {
        let clean = s.trim().trim_start_matches('v').split('-').next().unwrap_or("");
        let mut parts = clean.split('.').map(|p| p.parse::<u32>().unwrap_or(0));
        (
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
            parts.next().unwrap_or(0),
        )
    };
    parse(latest) > parse(current)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semver_versions_accurately() {
        assert!(is_newer_semver("0.2.0", "v0.2.1"));
        assert!(is_newer_semver("0.2.0", "v1.0.0"));
        assert!(!is_newer_semver("0.2.0", "v0.2.0"));
        assert!(!is_newer_semver("0.2.0", "v0.1.9"));
    }
}

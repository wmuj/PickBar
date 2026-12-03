use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager};
use uuid::Uuid;

const MAX_UNSTARRED_HISTORY: usize = 300;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistoryItem {
    pub id: String,
    pub created_at: u64,
    pub mode: String, // "text" | "input" | "vision"
    pub action: String,
    pub source_text: String,
    pub result_text: String,
    pub target_lang: String,
    pub starred: bool,
}

pub struct HistoryStore {
    items: Mutex<Vec<HistoryItem>>,
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn history_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("无法获取配置目录: {}", e))?;
    if !dir.exists() {
        fs::create_dir_all(&dir).map_err(|e| format!("创建配置目录失败: {}", e))?;
    }
    Ok(dir.join("history.json"))
}

impl HistoryStore {
    pub fn load(app: &AppHandle) -> Self {
        let items = history_file_path(app)
            .ok()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| serde_json::from_str::<Vec<HistoryItem>>(&s).ok())
            .unwrap_or_default();
        Self {
            items: Mutex::new(items),
        }
    }

    #[cfg(test)]
    pub fn new_empty() -> Self {
        Self {
            items: Mutex::new(Vec::new()),
        }
    }

    fn persist(app: &AppHandle, items: &[HistoryItem]) {
        if let Ok(path) = history_file_path(app) {
            if let Ok(json) = serde_json::to_string_pretty(items) {
                let _ = fs::write(path, json);
            }
        }
    }

    fn record_inner(
        &self,
        mode: &str,
        action: &str,
        source_text: &str,
        result_text: &str,
        target_lang: &str,
    ) -> Option<Vec<HistoryItem>> {
        let src = source_text.trim();
        let res = result_text.trim();
        if res.is_empty() {
            return None;
        }
        let clipped_src: String = src.chars().take(1200).collect();
        let clipped_res: String = res.chars().take(4000).collect();

        let mut guard = self.items.lock().unwrap();
        let now = now_unix_secs();

        // Deduplicate existing identical (action, source_text) while preserving starred state
        let mut was_starred = false;
        if !clipped_src.is_empty() {
            if let Some(pos) = guard
                .iter()
                .position(|it| it.action == action && it.source_text == clipped_src)
            {
                was_starred = guard[pos].starred;
                guard.remove(pos);
            }
        }

        guard.insert(
            0,
            HistoryItem {
                id: Uuid::new_v4().to_string(),
                created_at: now,
                mode: mode.to_string(),
                action: action.to_string(),
                source_text: clipped_src,
                result_text: clipped_res,
                target_lang: target_lang.to_string(),
                starred: was_starred,
            },
        );

        // Enforce cap on unstarred entries; starred vocabulary entries are NEVER evicted
        let mut unstarred_seen = 0usize;
        guard.retain(|it| {
            if it.starred {
                true
            } else {
                unstarred_seen += 1;
                unstarred_seen <= MAX_UNSTARRED_HISTORY
            }
        });

        Some(guard.clone())
    }

    pub fn record(
        &self,
        app: &AppHandle,
        mode: &str,
        action: &str,
        source_text: &str,
        result_text: &str,
        target_lang: &str,
    ) {
        if let Some(snapshot) = self.record_inner(mode, action, source_text, result_text, target_lang) {
            Self::persist(app, &snapshot);
            let _ = app.emit("history:changed", snapshot.len());
        }
    }

    pub fn list(&self, query: Option<&str>, starred_only: bool, limit: usize) -> Vec<HistoryItem> {
        let q = query.unwrap_or("").trim().to_lowercase();
        let guard = self.items.lock().unwrap();
        guard
            .iter()
            .filter(|it| !starred_only || it.starred)
            .filter(|it| {
                q.is_empty()
                    || it.source_text.to_lowercase().contains(&q)
                    || it.result_text.to_lowercase().contains(&q)
            })
            .take(limit.clamp(1, 500))
            .cloned()
            .collect()
    }

    pub fn counts(&self) -> (usize, usize) {
        let guard = self.items.lock().unwrap();
        let total = guard.len();
        let starred = guard.iter().filter(|it| it.starred).count();
        (total, starred)
    }

    pub fn toggle_star(&self, app: &AppHandle, id: &str) -> Option<bool> {
        let mut guard = self.items.lock().unwrap();
        let item = guard.iter_mut().find(|it| it.id == id)?;
        item.starred = !item.starred;
        let next = item.starred;
        let snapshot = guard.clone();
        drop(guard);
        Self::persist(app, &snapshot);
        let _ = app.emit("history:changed", snapshot.len());
        Some(next)
    }

    pub fn delete(&self, app: &AppHandle, id: &str) {
        let mut guard = self.items.lock().unwrap();
        guard.retain(|it| it.id != id);
        let snapshot = guard.clone();
        drop(guard);
        Self::persist(app, &snapshot);
        let _ = app.emit("history:changed", snapshot.len());
    }

    pub fn clear(&self, app: &AppHandle, include_starred: bool) {
        let mut guard = self.items.lock().unwrap();
        if include_starred {
            guard.clear();
        } else {
            guard.retain(|it| it.starred);
        }
        let snapshot = guard.clone();
        drop(guard);
        Self::persist(app, &snapshot);
        let _ = app.emit("history:changed", snapshot.len());
    }

    pub fn export_formatted(&self, format: &str, starred_only: bool) -> String {
        let items = self.list(None, starred_only, 500);
        match format {
            "anki_tsv" => {
                let mut out = String::new();
                for it in items {
                    let front = it.source_text.replace('\t', " ").replace('\n', "<br>");
                    let back = it.result_text.replace('\t', " ").replace('\n', "<br>");
                    out.push_str(&format!("{}\t{}\tpickbar-{}\n", front, back, it.action));
                }
                out
            }
            _ => {
                let mut out = String::from("# 轻划 PickBar 生词与查词记录\n\n");
                for it in items {
                    let star = if it.starred { "★ " } else { "" };
                    let title = if it.source_text.is_empty() {
                        "[截图识图]".to_string()
                    } else {
                        it.source_text.replace('\n', " ")
                    };
                    out.push_str(&format!(
                        "## {}{}\n\n{}\n\n---\n\n",
                        star, title, it.result_text
                    ));
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn records_dedups_preserves_star_and_exports_anki_tsv() {
        let store = HistoryStore::new_empty();
        store.record_inner("text", "translate", "ephemeral", "短暂的", "zh");
        {
            let mut g = store.items.lock().unwrap();
            g[0].starred = true;
        }
        // Re-recording the same word should update translation while preserving star!
        store.record_inner("text", "translate", "ephemeral", "短暂的；瞬息的", "zh");
        let list = store.list(None, true, 50);
        assert_eq!(list.len(), 1);
        assert!(list[0].starred);
        assert_eq!(list[0].result_text, "短暂的；瞬息的");

        let tsv = store.export_formatted("anki_tsv", true);
        assert!(tsv.contains("ephemeral\t短暂的；瞬息的\tpickbar-translate"));
    }
}

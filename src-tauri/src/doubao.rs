use crate::config::{
    clear_doubao_session, save_doubao_session, AppConfig, BackendKind, DoubaoSession, DoubaoStatus,
    DoubaoTransport,
};
use crate::prompts::{
    build_action_prompt, build_doubao_completion_payload, target_language_label, BuiltPrompt,
};
use crate::tts::TtsCache;
use futures_util::StreamExt;
use reqwest::header::{
    HeaderMap, HeaderValue, ACCEPT, ACCEPT_ENCODING, AUTHORIZATION, CONTENT_TYPE, COOKIE, ORIGIN,
    REFERER, USER_AGENT,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Emitter, Manager, WebviewUrl, WebviewWindowBuilder};
use tokio::sync::{mpsc, watch};
use url::Url;
use uuid::Uuid;

pub const DOUBAO_BASE_URL: &str = "https://www.doubao.com";
/// Direct zero-buffer SSE streaming API gateway used by official Doubao desktop picker.
pub const DOUBAO_STREAM_API_URL: &str = "https://api5-normal-lq.doubao.com";
pub const DOUBAO_CHAT_URL: &str = "https://www.doubao.com/chat/";
pub const DOUBAO_EXTENSION_BOT_ID: &str = "7338286299411103781";
pub const WORKER_IDLE_DESTROY_SECS: u64 = 90;

const CHROME_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/136.0.0.0 Safari/537.36";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QrLoginEvent {
    pub stage: String, // "idle" | "loading" | "ready" | "scanned" | "expired" | "captcha" | "success" | "error"
    pub data_url: Option<String>,
    pub hint: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamEventPayload {
    pub request_id: String,
    pub kind: String, // "start" | "delta" | "done" | "error" | "status"
    pub text: Option<String>,
    pub channel: Option<String>,
    pub conversation_id: Option<String>,
    pub error_code: Option<String>, // "not_logged_in" | "auth_expired" | "risk_control" | "api_error"
    pub error: Option<String>,
}

#[derive(Debug, Clone)]
pub struct WorkerChunkMsg {
    pub event: String,
    pub data: String,
    pub done: bool,
    pub error: Option<String>,
    pub http_status: Option<u16>,
}

#[derive(Debug)]
enum DoubaoStreamErr {
    AuthExpired(String),
    RiskControl(i64, String),
    Transport(String),
    Cancelled,
}

#[derive(Debug, Clone)]
pub struct CachedVisionImage {
    pub png_bytes: Vec<u8>,
    pub data_url: String,
    pub width: u32,
    pub height: u32,
    pub uploaded_uri: Option<String>,
    pub uploaded_cdn_url: Option<String>,
}

pub struct DoubaoRuntime {
    /// Standard HTTP client (respects proxy env, used for OpenAI-compatible APIs).
    pub http: reqwest::Client,
    /// Direct zero-proxy HTTP client for domestic Doubao SSE gateway (avoids local proxy buffering).
    pub doubao_http: reqwest::Client,
    pub session: Mutex<DoubaoSession>,
    pub last_channel: Mutex<String>,
    pub worker_last_used: AtomicU64,
    pub worker_active_requests: AtomicU64,
    pub worker_ready: AtomicBool,
    pub pending_clear_browsing_data: AtomicBool,
    pub worker_channels: Mutex<HashMap<String, mpsc::UnboundedSender<WorkerChunkMsg>>>,
    pub active_cancel: Mutex<Option<watch::Sender<bool>>>,
    pub result_cache: Mutex<VecDeque<(String, String)>>,
    pub tts_cache: TtsCache,
    pub last_vision: Mutex<Option<CachedVisionImage>>,
}

impl DoubaoRuntime {
    pub fn new(initial_session: DoubaoSession) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(120))
            .connect_timeout(Duration::from_secs(12))
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .expect("failed to build reqwest client");

        let doubao_http = reqwest::Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(120))
            .connect_timeout(Duration::from_secs(10))
            .pool_idle_timeout(Duration::from_secs(60))
            .build()
            .expect("failed to build direct doubao reqwest client");

        Self {
            http,
            doubao_http,
            session: Mutex::new(initial_session),
            last_channel: Mutex::new("none".to_string()),
            worker_last_used: AtomicU64::new(0),
            worker_active_requests: AtomicU64::new(0),
            worker_ready: AtomicBool::new(false),
            pending_clear_browsing_data: AtomicBool::new(false),
            worker_channels: Mutex::new(HashMap::new()),
            active_cancel: Mutex::new(None),
            result_cache: Mutex::new(VecDeque::with_capacity(64)),
            tts_cache: TtsCache::new(),
            last_vision: Mutex::new(None),
        }
    }

    pub fn cache_get(&self, key: &str) -> Option<String> {
        let guard = self.result_cache.lock().unwrap();
        guard.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    pub fn cache_put(&self, key: String, val: String) {
        if val.trim().is_empty() {
            return;
        }
        let mut guard = self.result_cache.lock().unwrap();
        if let Some(pos) = guard.iter().position(|(k, _)| k == &key) {
            guard.remove(pos);
        }
        if guard.len() >= 64 {
            guard.pop_front();
        }
        guard.push_back((key, val));
    }

    pub fn status(&self, app: &AppHandle) -> DoubaoStatus {
        let s = self.session.lock().unwrap();
        let last_ch = self.last_channel.lock().unwrap().clone();
        DoubaoStatus {
            logged_in: s.is_logged_in(),
            cookie_count: s.cookies.len(),
            login_window_open: app.get_webview_window("doubao-login").is_some(),
            worker_window_alive: app.get_webview_window("doubao-worker").is_some(),
            last_channel: last_ch,
            updated_at: s.updated_at,
        }
    }

    pub fn emit_status(&self, app: &AppHandle) {
        let st = self.status(app);
        let _ = app.emit("doubao:status-changed", st);
    }

    pub fn cancel_current_stream(&self) {
        if let Some(tx) = self.active_cancel.lock().unwrap().take() {
            let _ = tx.send(true);
        }
    }

    pub fn register_new_cancel_token(&self) -> watch::Receiver<bool> {
        let mut guard = self.active_cancel.lock().unwrap();
        if let Some(prev) = guard.take() {
            let _ = prev.send(true);
        }
        let (tx, rx) = watch::channel(false);
        *guard = Some(tx);
        rx
    }

    pub fn update_meta(&self, app: &AppHandle, device_id: Option<String>, web_id: Option<String>, fp: Option<String>) {
        let mut changed = false;
        {
            let mut s = self.session.lock().unwrap();
            if let Some(d) = device_id.filter(|v| !v.trim().is_empty()) {
                if s.device_id != d {
                    s.device_id = d;
                    changed = true;
                }
            }
            if let Some(w) = web_id.filter(|v| !v.trim().is_empty()) {
                if s.web_id != w {
                    s.web_id = w;
                    changed = true;
                }
            }
            if let Some(f) = fp.filter(|v| !v.trim().is_empty()) {
                if s.fp != f {
                    s.fp = f;
                    changed = true;
                }
            }
            if changed && s.is_logged_in() {
                let _ = save_doubao_session(app, &s);
            }
        }
    }

    pub fn push_worker_chunk(&self, request_id: &str, msg: WorkerChunkMsg) {
        if let Some(tx) = self.worker_channels.lock().unwrap().get(request_id) {
            let _ = tx.send(msg);
        }
    }

    pub fn destroy_worker_window(&self, app: &AppHandle) {
        if let Some(win) = app.get_webview_window("doubao-worker") {
            let _ = win.destroy();
        }
        self.worker_ready.store(false, Ordering::SeqCst);
        self.emit_status(app);
    }
}

fn now_unix_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Start background watchdog that auto-destroys the on-demand signing WebView after idle timeout.
pub fn spawn_worker_idle_watchdog(app: AppHandle, rt: Arc<DoubaoRuntime>) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(15));
        loop {
            interval.tick().await;
            if app.get_webview_window("doubao-worker").is_none() {
                continue;
            }
            if rt.worker_active_requests.load(Ordering::SeqCst) > 0 {
                continue;
            }
            let last = rt.worker_last_used.load(Ordering::SeqCst);
            let now = now_unix_secs();
            if last > 0 && now.saturating_sub(last) >= WORKER_IDLE_DESTROY_SECS {
                rt.destroy_worker_window(&app);
            }
        }
    });
}

const LOGIN_META_INIT_SCRIPT: &str = r#"
(() => {
  if (window.__PICKBAR_META_WATCHER__) return;
  window.__PICKBAR_META_WATCHER__ = true;
  const emitEvent = (event, payload) => {
    try {
      if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {
        window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event, payload }).catch(() => {});
      }
    } catch (_) {}
  };
  const report = () => {
    try {
      let deviceId = '';
      let webId = '';
      try {
        const sam = JSON.parse(localStorage.getItem('samantha_web_web_id') || '{}');
        deviceId = sam.web_id || '';
      } catch (_) {}
      try {
        const tea = JSON.parse(localStorage.getItem('__tea_cache_tokens_497858') || '{}');
        webId = tea.web_id || '';
      } catch (_) {}
      const fpMatch = document.cookie.match(/(?:^|;\s*)s_v_web_id=([^;]+)/);
      const fp = fpMatch ? fpMatch[1] : '';
      if (deviceId || webId || fp) {
        emitEvent('doubao:internal-meta', { deviceId, webId, fp });
      }
    } catch (_) {}
  };
  setInterval(report, 1500);
  setTimeout(report, 700);
})();
"#;

const LOGIN_AUTO_PROMPT_SCRIPT: &str = r#"
(() => {
  if (window.__PICKBAR_QR_SCRAPER__) return;
  window.__PICKBAR_QR_SCRAPER__ = true;

  let lastDataUrl = '';
  let lastStage = '';
  let lastHint = '';
  let clickedLoginBtn = false;

  const emitQr = (stage, dataUrl, hint) => {
    const nextUrl = dataUrl || '';
    if (stage === lastStage && nextUrl === lastDataUrl && hint === lastHint && stage !== 'scanned') return;
    lastStage = stage;
    lastHint = hint;
    if (dataUrl) lastDataUrl = dataUrl;
    try {
      if (window.__TAURI_INTERNALS__ && window.__TAURI_INTERNALS__.invoke) {
        window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {
          event: 'doubao:qr-update',
          payload: {
            stage,
            dataUrl: dataUrl || null,
            hint
          }
        }).catch(() => {});
      }
    } catch (_) {}
  };

  const rasterizeSvgToPng = async (svg) => {
    const clone = svg.cloneNode(true);
    clone.setAttribute('xmlns', 'http://www.w3.org/2000/svg');
    clone.setAttribute('xmlns:xlink', 'http://www.w3.org/1999/xlink');
    // Remove any cross-origin <image> inside SVG so canvas drawing never taints
    for (const im of clone.querySelectorAll('image')) {
      const href = im.getAttribute('href') || im.getAttribute('xlink:href') || '';
      if (href && !href.startsWith('data:')) im.remove();
    }
    const xml = new XMLSerializer().serializeToString(clone);
    const blob = new Blob([xml], { type: 'image/svg+xml;charset=utf-8' });
    const url = URL.createObjectURL(blob);
    try {
      const img = new Image();
      await new Promise((resolve, reject) => {
        img.onload = resolve;
        img.onerror = reject;
        img.src = url;
      });
      const c = document.createElement('canvas');
      c.width = 324;
      c.height = 324;
      const ctx = c.getContext('2d');
      ctx.fillStyle = '#ffffff';
      ctx.fillRect(0, 0, 324, 324);
      ctx.drawImage(img, 0, 0, 324, 324);
      return c.toDataURL('image/png');
    } catch (_) {
      return null;
    } finally {
      URL.revokeObjectURL(url);
    }
  };

  const toDataUrlFromImg = async (img) => {
    const src = img.currentSrc || img.src || '';
    if (!src) return null;
    if (src.startsWith('data:image/')) return src;
    try {
      const c = document.createElement('canvas');
      const w = img.naturalWidth || img.width || 220;
      const h = img.naturalHeight || img.height || 220;
      if (w < 80 || h < 80) return null;
      c.width = w;
      c.height = h;
      const ctx = c.getContext('2d');
      ctx.drawImage(img, 0, 0, w, h);
      return c.toDataURL('image/png');
    } catch (_) {
      return null;
    }
  };

  const findQrInDom = async () => {
    // 1. Doubao official QR is rendered as a ~162x162 <svg> with clipPath circles/rects
    const svgs = Array.from(document.querySelectorAll('svg'));
    for (const svg of svgs) {
      const rect = svg.getBoundingClientRect();
      const w = rect.width || parseFloat(svg.getAttribute('width') || '0');
      const h = rect.height || parseFloat(svg.getAttribute('height') || '0');
      if (w >= 110 && h >= 110 && w <= 420 && h <= 420 && Math.abs(w - h) <= 24) {
        const htmlLen = svg.outerHTML ? svg.outerHTML.length : 0;
        if (htmlLen > 1200) {
          const png = await rasterizeSvgToPng(svg);
          if (png && png.length > 500) return png;
        }
      }
    }

    // 2. Fallback: square <canvas>
    const canvases = Array.from(document.querySelectorAll('canvas'));
    for (const cv of canvases) {
      const rect = cv.getBoundingClientRect();
      const w = rect.width || cv.width || 0;
      const h = rect.height || cv.height || 0;
      if (w >= 110 && h >= 110 && w <= 420 && h <= 420 && Math.abs(w - h) <= 24) {
        try {
          const url = cv.toDataURL('image/png');
          if (url && url.length > 500) return url;
        } catch (_) {}
      }
    }

    // 3. Fallback: square <img>
    const imgs = Array.from(document.querySelectorAll('img'));
    for (const img of imgs) {
      const rect = img.getBoundingClientRect();
      const w = rect.width || img.naturalWidth || img.width || 0;
      const h = rect.height || img.naturalHeight || img.height || 0;
      if (w < 110 || h < 110 || w > 420 || h > 420 || Math.abs(w - h) > 24) continue;
      const src = img.currentSrc || img.src || '';
      if (src.startsWith('data:image/') || src.includes('qr')) {
        const dataUrl = await toDataUrlFromImg(img);
        if (dataUrl && dataUrl.length > 500) return dataUrl;
      }
    }

    return null;
  };

  let tickCount = 0;
  let busy = false;
  const poll = async () => {
    if (busy) return;
    busy = true;
    tickCount++;
    try {
      const bodyText = document.body ? (document.body.innerText || '') : '';

      // Auto-click top-right "登录" button once to summon the QR dialog
      if (!clickedLoginBtn && !bodyText.includes('扫码登录')) {
        const btns = Array.from(document.querySelectorAll('button'));
        const loginBtn = btns.find((b) => (b.textContent || '').trim() === '登录');
        if (loginBtn) {
          clickedLoginBtn = true;
          emitQr('loading', null, '正在打开豆包官方二维码…');
          loginBtn.click();
          return;
        }
      }

      // Detect scanned / confirm state
      if (bodyText.includes('已扫码') || bodyText.includes('请在手机上确认') || bodyText.includes('确认登录')) {
        emitQr('scanned', lastDataUrl, '已扫码，请在手机豆包/飞书 App 上点击确认');
        return;
      }

      // Detect expired QR and auto-click refresh overlay if present
      if (bodyText.includes('二维码已失效') || bodyText.includes('二维码已过期') || bodyText.includes('点击刷新')) {
        emitQr('expired', lastDataUrl, '二维码已过期，正在自动刷新…');
        const refreshEl = Array.from(document.querySelectorAll('button, div, span')).find((el) => {
          const t = (el.textContent || '').trim();
          return t === '点击刷新' || t === '刷新' || t === '重新获取';
        });
        if (refreshEl) refreshEl.click();
        return;
      }

      // Extract real official QR image as crisp PNG
      const qrDataUrl = await findQrInDom();
      if (qrDataUrl) {
        emitQr('ready', qrDataUrl, '请打开手机 豆包 / 飞书 App 扫码登录');
      } else if (tickCount > 20 && !lastDataUrl) {
        emitQr('loading', null, '官网加载较慢，也可点击下方「改用网页 / 手机号」登录');
      }
    } catch (_) {
    } finally {
      busy = false;
    }
  };

  setInterval(() => { void poll(); }, 700);
  setTimeout(() => { void poll(); }, 600);
})();
"#;

/// Open an isolated Doubao official web login window.
/// When `inline_hidden` is true, keeps the window invisible and streams the live official QR code
/// directly into the Settings page; destroys the WebView the instant auth cookies land (0 idle RAM).
pub fn open_login_window(
    app: &AppHandle,
    rt: Arc<DoubaoRuntime>,
    force_fresh: bool,
    inline_hidden: bool,
) -> Result<(), String> {
    if let Some(existing) = app.get_webview_window("doubao-login") {
        if inline_hidden {
            // Restart fresh inline QR session cleanly
            let _ = existing.destroy();
        } else {
            let _ = existing.show();
            let _ = existing.unminimize();
            let _ = existing.set_focus();
            return Ok(());
        }
    }

    if inline_hidden {
        let _ = app.emit(
            "doubao:qr-update",
            QrLoginEvent {
                stage: "loading".to_string(),
                data_url: None,
                hint: "正在获取官方豆包二维码…".to_string(),
            },
        );
    }

    let was_already_logged_in = rt.session.lock().unwrap().is_logged_in();
    let should_clear = force_fresh || rt.pending_clear_browsing_data.swap(false, Ordering::SeqCst);

    let url = Url::parse(DOUBAO_CHAT_URL).map_err(|e| e.to_string())?;
    let init_script = format!("{}\n{}", LOGIN_META_INIT_SCRIPT, LOGIN_AUTO_PROMPT_SCRIPT);
    let win = WebviewWindowBuilder::new(app, "doubao-login", WebviewUrl::External(url))
        .title("轻划 PickBar · 登录豆包（扫码成功后自动关闭释放内存）")
        .inner_size(980.0, 700.0)
        .min_inner_size(640.0, 540.0)
        .center()
        .resizable(true)
        .visible(!inline_hidden)
        .skip_taskbar(inline_hidden)
        .focused(!inline_hidden)
        .user_agent(CHROME_UA)
        .initialization_script(&init_script)
        .build()
        .map_err(|e| format!("无法打开豆包登录窗口: {}", e))?;

    let is_dark = crate::windows::detect_system_theme() == "dark";
    let _ = win.set_theme(Some(if is_dark {
        tauri::Theme::Dark
    } else {
        tauri::Theme::Light
    }));

    if should_clear {
        let _ = win.clear_all_browsing_data();
        let _ = win.navigate(Url::parse(DOUBAO_CHAT_URL).unwrap());
    }

    rt.emit_status(app);

    // Watch cookies natively (captures HttpOnly `sessionid` via WebView2 / WKWebView cookie store)
    let app_handle = app.clone();
    let rt_clone = rt.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        let auto_close = inline_hidden || !was_already_logged_in || force_fresh;
        let mut settled_ticks = 0u8;

        loop {
            let Some(login_win) = app_handle.get_webview_window("doubao-login") else {
                rt_clone.emit_status(&app_handle);
                break;
            };

            let collected = collect_doubao_cookies(&login_win);
            let has_auth = collected.get("sessionid").map(|v| !v.is_empty()).unwrap_or(false)
                || collected.get("sid_tt").map(|v| !v.is_empty()).unwrap_or(false);

            if has_auth {
                settled_ticks += 1;
                if settled_ticks >= 2 {
                    {
                        let mut sess = rt_clone.session.lock().unwrap();
                        sess.cookies = collected;
                        if sess.fp.is_empty() {
                            if let Some(fp) = sess.cookies.get("s_v_web_id").cloned() {
                                sess.fp = fp;
                            }
                        }
                        if sess.device_id.is_empty() {
                            sess.device_id = format!("{}", 7100000000000000u64 + (now_unix_secs() % 89999999999999));
                        }
                        if sess.web_id.is_empty() {
                            sess.web_id = format!("{}", 7600000000000000000u64 + (now_unix_secs() % 899999999999999));
                        }
                        sess.updated_at = now_unix_secs();
                        let _ = save_doubao_session(&app_handle, &sess);
                    }

                    let _ = app_handle.emit(
                        "doubao:qr-update",
                        QrLoginEvent {
                            stage: "success".to_string(),
                            data_url: None,
                            hint: "登录成功，临时登录页已自动销毁释放内存".to_string(),
                        },
                    );

                    if auto_close {
                        let _ = login_win.destroy();
                        rt_clone.emit_status(&app_handle);
                        break;
                    } else {
                        rt_clone.emit_status(&app_handle);
                    }
                }
            } else {
                settled_ticks = 0;
            }

            tokio::time::sleep(Duration::from_millis(700)).await;
        }
    });

    Ok(())
}

/// Switch an active hidden inline QR session into a visible full web login window (e.g., for SMS / Feishu / captcha).
pub fn reveal_login_window(app: &AppHandle, rt: Arc<DoubaoRuntime>) -> Result<(), String> {
    if let Some(win) = app.get_webview_window("doubao-login") {
        let _ = win.set_skip_taskbar(false);
        let _ = win.center();
        let _ = win.show();
        let _ = win.set_focus();
        rt.emit_status(app);
        return Ok(());
    }
    open_login_window(app, rt, false, false)
}

/// Immediately destroy any active temporary login WebView and reset inline QR UI.
pub fn cancel_login_window(app: &AppHandle, rt: &DoubaoRuntime) {
    if let Some(win) = app.get_webview_window("doubao-login") {
        let _ = win.destroy();
    }
    let _ = app.emit(
        "doubao:qr-update",
        QrLoginEvent {
            stage: "idle".to_string(),
            data_url: None,
            hint: String::new(),
        },
    );
    rt.emit_status(app);
}

/// Open verification window when ByteDance returns captcha challenge (710022004).
pub fn open_captcha_window(app: &AppHandle, rt: Arc<DoubaoRuntime>) -> Result<(), String> {
    open_login_window(app, rt, false, false)
}

pub fn logout_doubao(app: &AppHandle, rt: &DoubaoRuntime) -> Result<(), String> {
    if let Some(w) = app.get_webview_window("doubao-login") {
        let _ = w.clear_all_browsing_data();
        let _ = w.destroy();
    }
    if let Some(w) = app.get_webview_window("doubao-worker") {
        let _ = w.clear_all_browsing_data();
        let _ = w.destroy();
    }
    rt.worker_ready.store(false, Ordering::SeqCst);
    rt.pending_clear_browsing_data.store(true, Ordering::SeqCst);
    {
        let mut s = rt.session.lock().unwrap();
        *s = DoubaoSession::default();
    }
    *rt.last_channel.lock().unwrap() = "none".to_string();
    clear_doubao_session(app)?;
    rt.emit_status(app);
    Ok(())
}

fn collect_doubao_cookies(win: &tauri::WebviewWindow) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for raw in [
        "https://www.doubao.com/",
        "https://www.doubao.com/chat/",
        "https://passport.doubao.com/",
    ] {
        if let Ok(url) = Url::parse(raw) {
            if let Ok(list) = win.cookies_for_url(url) {
                for c in list {
                    let name = c.name().to_string();
                    let val = c.value().to_string();
                    if !name.is_empty() && !val.is_empty() {
                        map.insert(name, val);
                    }
                }
            }
        }
    }
    map
}

/// Unified entry point to run an AI action and stream results to the Result window.
pub async fn run_ai_stream(
    app: AppHandle,
    rt: Arc<DoubaoRuntime>,
    cfg: AppConfig,
    request_id: String,
    action: String,
    text: String,
    target_lang: String,
    followup: Option<String>,
    conversation_id: Option<String>,
    bypass_cache: bool,
) {
    let mut cancel_rx = rt.register_new_cancel_token();
    let prompt = build_action_prompt(&action, &text, &target_lang, followup.as_deref());

    let emit = |payload: StreamEventPayload| {
        let _ = app.emit("ai:stream", payload);
    };

    emit(StreamEventPayload {
        request_id: request_id.clone(),
        kind: "start".to_string(),
        text: None,
        channel: None,
        conversation_id: None,
        error_code: None,
        error: None,
    });

    // 0ms instant hit from in-memory LRU cache for repeated lookups / language switches
    let is_cacheable = followup.is_none() && !bypass_cache && action != "search";
    let cache_key = format!("{:?}|{}|{}|{}", cfg.backend, action, target_lang, text.trim());
    if is_cacheable {
        if let Some(cached) = rt.cache_get(&cache_key) {
            emit(StreamEventPayload {
                request_id: request_id.clone(),
                kind: "delta".to_string(),
                text: Some(cached),
                channel: Some("cache".to_string()),
                conversation_id: None,
                error_code: None,
                error: None,
            });
            emit(StreamEventPayload {
                request_id,
                kind: "done".to_string(),
                text: None,
                channel: Some("cache".to_string()),
                conversation_id: None,
                error_code: None,
                error: None,
            });
            return;
        }
    }

    match cfg.backend {
        BackendKind::OpenAiCompatible => {
            if cfg.openai.api_key.trim().is_empty()
                && !cfg.openai.base_url.contains("127.0.0.1")
                && !cfg.openai.base_url.contains("localhost")
            {
                emit(StreamEventPayload {
                    request_id,
                    kind: "error".to_string(),
                    text: None,
                    channel: Some("openai".to_string()),
                    conversation_id: None,
                    error_code: Some("api_error".to_string()),
                    error: Some("请先在设置中填写 API Key（或切换回免 Key 的豆包扫码模式）".to_string()),
                });
                return;
            }
            match stream_openai_compatible(&rt.http, &cfg, &prompt, &request_id, &app, &mut cancel_rx).await {
                Ok(full_text) => {
                    if is_cacheable {
                        rt.cache_put(cache_key, full_text.clone());
                    }
                    if followup.is_none() {
                        app.state::<crate::AppState>().history.record(
                            &app,
                            "text",
                            &action,
                            &text,
                            &full_text,
                            &target_lang,
                        );
                    }
                    app.state::<crate::AppState>()
                        .diag
                        .push(&format!("ai_stream ok via openai action={}", action));
                    *rt.last_channel.lock().unwrap() = "openai".to_string();
                    emit(StreamEventPayload {
                        request_id,
                        kind: "done".to_string(),
                        text: None,
                        channel: Some("openai".to_string()),
                        conversation_id: None,
                        error_code: None,
                        error: None,
                    });
                }
                Err(DoubaoStreamErr::Cancelled) => {}
                Err(e) => {
                    emit(StreamEventPayload {
                        request_id,
                        kind: "error".to_string(),
                        text: None,
                        channel: Some("openai".to_string()),
                        conversation_id: None,
                        error_code: Some("api_error".to_string()),
                        error: Some(format!("{:?}", e)),
                    });
                }
            }
        }
        BackendKind::Doubao => {
            let session = rt.session.lock().unwrap().clone();
            if !session.is_logged_in() {
                emit(StreamEventPayload {
                    request_id,
                    kind: "error".to_string(),
                    text: None,
                    channel: Some("doubao".to_string()),
                    conversation_id: None,
                    error_code: Some("not_logged_in".to_string()),
                    error: Some("尚未登录豆包账号，点击下方按钮扫码登录（登录后自动关闭登录窗，0 后台常驻）".to_string()),
                });
                return;
            }

            let try_http_first = matches!(
                cfg.doubao_transport,
                DoubaoTransport::Auto | DoubaoTransport::PureHttpOnly
            );
            let allow_webview_fallback = matches!(
                cfg.doubao_transport,
                DoubaoTransport::Auto | DoubaoTransport::OnDemandWebView
            );

            if try_http_first {
                match stream_doubao_pure_http(
                    &app,
                    &rt,
                    &session,
                    &prompt,
                    &request_id,
                    conversation_id.as_deref(),
                    &mut cancel_rx,
                )
                .await
                {
                    Ok((full_text, conv_id)) => {
                        if is_cacheable {
                            rt.cache_put(cache_key, full_text.clone());
                        }
                        if followup.is_none() {
                            app.state::<crate::AppState>().history.record(
                                &app,
                                "text",
                                &action,
                                &text,
                                &full_text,
                                &target_lang,
                            );
                        }
                        app.state::<crate::AppState>()
                            .diag
                            .push(&format!("ai_stream ok via doubao_http action={}", action));
                        *rt.last_channel.lock().unwrap() = "doubao_http".to_string();
                        rt.emit_status(&app);
                        emit(StreamEventPayload {
                            request_id,
                            kind: "done".to_string(),
                            text: None,
                            channel: Some("doubao_http".to_string()),
                            conversation_id: conv_id,
                            error_code: None,
                            error: None,
                        });
                        return;
                    }
                    Err(DoubaoStreamErr::Cancelled) => return,
                    Err(DoubaoStreamErr::AuthExpired(msg)) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_http".to_string()),
                            conversation_id: None,
                            error_code: Some("auth_expired".to_string()),
                            error: Some(format!("豆包登录态已失效，请重新扫码登录（{}）", msg)),
                        });
                        return;
                    }
                    Err(DoubaoStreamErr::RiskControl(code, msg)) => {
                        if !allow_webview_fallback {
                            emit(StreamEventPayload {
                                request_id,
                                kind: "error".to_string(),
                                text: None,
                                channel: Some("doubao_http".to_string()),
                                conversation_id: None,
                                error_code: Some("risk_control".to_string()),
                                error: Some(format!("纯 HTTP 触发风控 ({})：{}", code, msg)),
                            });
                            return;
                        }
                        emit(StreamEventPayload {
                            request_id: request_id.clone(),
                            kind: "status".to_string(),
                            text: Some("纯 HTTP 遇签名校验，正按需切换内置签名通道（闲置 90s 自动释放）…".to_string()),
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: None,
                            error_code: None,
                            error: None,
                        });
                    }
                    Err(DoubaoStreamErr::Transport(msg)) => {
                        if !allow_webview_fallback {
                            emit(StreamEventPayload {
                                request_id,
                                kind: "error".to_string(),
                                text: None,
                                channel: Some("doubao_http".to_string()),
                                conversation_id: None,
                                error_code: Some("api_error".to_string()),
                                error: Some(msg),
                            });
                            return;
                        }
                        emit(StreamEventPayload {
                            request_id: request_id.clone(),
                            kind: "status".to_string(),
                            text: Some("切换按需内置签名通道中…".to_string()),
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: None,
                            error_code: None,
                            error: None,
                        });
                    }
                }
            }

            if allow_webview_fallback {
                match stream_doubao_via_worker(
                    &app,
                    &rt,
                    &session,
                    &prompt,
                    &request_id,
                    conversation_id.as_deref(),
                    &mut cancel_rx,
                )
                .await
                {
                    Ok((full_text, conv_id)) => {
                        if is_cacheable {
                            rt.cache_put(cache_key, full_text.clone());
                        }
                        if followup.is_none() {
                            app.state::<crate::AppState>().history.record(
                                &app,
                                "text",
                                &action,
                                &text,
                                &full_text,
                                &target_lang,
                            );
                        }
                        app.state::<crate::AppState>()
                            .diag
                            .push(&format!("ai_stream ok via doubao_webview action={}", action));
                        *rt.last_channel.lock().unwrap() = "doubao_webview".to_string();
                        rt.emit_status(&app);
                        emit(StreamEventPayload {
                            request_id,
                            kind: "done".to_string(),
                            text: None,
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: conv_id,
                            error_code: None,
                            error: None,
                        });
                    }
                    Err(DoubaoStreamErr::Cancelled) => {}
                    Err(DoubaoStreamErr::AuthExpired(msg)) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: None,
                            error_code: Some("auth_expired".to_string()),
                            error: Some(format!("豆包登录态已失效，请重新扫码（{}）", msg)),
                        });
                    }
                    Err(DoubaoStreamErr::RiskControl(code, msg)) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: None,
                            error_code: Some("risk_control".to_string()),
                            error: Some(format!(
                                "触发豆包安全验证（{}），请点击下方按钮完成一次滑块验证即可恢复。{}",
                                code, msg
                            )),
                        });
                    }
                    Err(DoubaoStreamErr::Transport(msg)) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: None,
                            error_code: Some("api_error".to_string()),
                            error: Some(msg),
                        });
                    }
                }
            }
        }
    }
}

/// Quick health probe for Settings page ("测活").
pub async fn probe_doubao(app: &AppHandle, rt: Arc<DoubaoRuntime>) -> Result<String, String> {
    let session = rt.session.lock().unwrap().clone();
    if !session.is_logged_in() {
        return Err("尚未登录豆包账号".to_string());
    }
    let prompt = BuiltPrompt {
        system: String::new(),
        user: "只回复OK".to_string(),
        native_cmd: None,
        ability_type: None,
        ability_param: None,
        reference_text: None,
    };
    let (_tx, mut rx) = watch::channel(false);
    let probe_id = format!("probe_{}", Uuid::new_v4().simple());
    match stream_doubao_pure_http(app, &rt, &session, &prompt, &probe_id, None, &mut rx).await {
        Ok(_) => Ok("纯 HTTP 直连畅通（api5-normal-lq 零缓冲真流式 · 0 后台浏览器）".to_string()),
        Err(DoubaoStreamErr::RiskControl(code, _)) => {
            Ok(format!("Cookie 有效（纯 HTTP 遇风控 {}，划词时将自动按需走内置签名通道）", code))
        }
        Err(DoubaoStreamErr::AuthExpired(m)) => Err(format!("登录态已过期：{}", m)),
        Err(DoubaoStreamErr::Transport(m)) => Err(m),
        Err(DoubaoStreamErr::Cancelled) => Err("已取消".to_string()),
    }
}

// ---------------------------------------------------------------------------
// Channel 1: Pure HTTP direct streaming to Doubao (0 background browser)
// ---------------------------------------------------------------------------

async fn stream_doubao_pure_http(
    app: &AppHandle,
    rt: &DoubaoRuntime,
    session: &DoubaoSession,
    prompt: &BuiltPrompt,
    request_id: &str,
    conversation_id: Option<&str>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, Option<String>), DoubaoStreamErr> {
    let device_id = if session.device_id.is_empty() {
        "714003710229497".to_string()
    } else {
        session.device_id.clone()
    };
    let web_id = if session.web_id.is_empty() {
        "7604137868021548590".to_string()
    } else {
        session.web_id.clone()
    };
    let fp = session.effective_fp();
    let tab_id = Uuid::new_v4().to_string();

    let mut params: Vec<(&str, String)> = vec![
        ("aid", "582478".to_string()),
        ("real_aid", "582478".to_string()),
        ("device_id", device_id.clone()),
        ("tea_uuid", device_id),
        ("web_id", web_id),
        ("device_platform", "web".to_string()),
        ("language", "zh".to_string()),
        ("region", "CN".to_string()),
        ("sys_region", "CN".to_string()),
        ("pkg_type", "release_version".to_string()),
        ("version_code", "20800".to_string()),
        ("pc_version", "2.1.7".to_string()),
        ("chromium_version", "136.0.7103.93".to_string()),
        ("client_platform", "pc_client".to_string()),
        ("runtime", "web".to_string()),
        ("runtime_version", "3.5.4".to_string()),
        ("samantha_web", "1".to_string()),
        ("use-olympus-account", "1".to_string()),
        ("fp", fp.clone()),
        ("web_tab_id", tab_id),
    ];
    let ms_token = session.ms_token();
    if !ms_token.is_empty() {
        params.push(("msToken", ms_token));
    }

    let url = Url::parse_with_params(&format!("{}/chat/completion", DOUBAO_STREAM_API_URL), &params)
        .map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;

    let payload = build_doubao_completion_payload(
        prompt,
        DOUBAO_EXTENSION_BOT_ID,
        &fp,
        true,
        conversation_id,
    );

    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(CHROME_UA));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ORIGIN, HeaderValue::from_static(DOUBAO_BASE_URL));
    headers.insert(REFERER, HeaderValue::from_static(DOUBAO_CHAT_URL));
    headers.insert("agw-js-conv", HeaderValue::from_static("str, str"));
    if let Ok(ck) = HeaderValue::from_str(&session.cookie_header()) {
        headers.insert(COOKIE, ck);
    }
    let csrf = session.csrf_token();
    if !csrf.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&csrf) {
            headers.insert("x-tt-passport-csrf-token", v);
        }
    }

    let resp = tokio::select! {
        _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
        r = rt.doubao_http.post(url).headers(headers).json(&payload).send() => {
            r.map_err(|e| DoubaoStreamErr::Transport(format!("网络请求失败: {}", e)))?
        }
    };

    // Rotate msToken if server returned a fresh one
    if let Some(new_ms) = resp.headers().get("x-ms-token").and_then(|v| v.to_str().ok()) {
        if !new_ms.is_empty() {
            let mut s = rt.session.lock().unwrap();
            s.cookies.insert("msToken".to_string(), new_ms.to_string());
            let _ = save_doubao_session(app, &s);
        }
    }

    let status = resp.status();
    if !status.is_success() {
        let body = resp.text().await.unwrap_or_default();
        if status.as_u16() == 401 {
            return Err(DoubaoStreamErr::AuthExpired(format!("HTTP 401 {}", &body[..body.len().min(160)])));
        }
        if status.as_u16() == 403 || status.as_u16() == 429 {
            return Err(DoubaoStreamErr::RiskControl(
                status.as_u16() as i64,
                body[..body.len().min(160)].to_string(),
            ));
        }
        return Err(DoubaoStreamErr::Transport(format!(
            "HTTP {}: {}",
            status,
            &body[..body.len().min(200)]
        )));
    }

    let content_type = resp
        .headers()
        .get(CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_lowercase();

    if !content_type.contains("text/event-stream") {
        let body = resp.text().await.unwrap_or_default();
        if let Ok(obj) = serde_json::from_str::<Value>(&body) {
            let code = obj.get("code").and_then(Value::as_i64).unwrap_or(0);
            let msg = obj
                .get("msg")
                .or_else(|| obj.get("message"))
                .and_then(Value::as_str)
                .unwrap_or(&body)
                .to_string();
            if code == 710022004 || code == 710022002 {
                return Err(DoubaoStreamErr::RiskControl(code, msg));
            }
            if code == 710012001 || code == 401 || msg.contains("登录") {
                return Err(DoubaoStreamErr::AuthExpired(msg));
            }
            return Err(DoubaoStreamErr::Transport(format!("code={} {}", code, msg)));
        }
        return Err(DoubaoStreamErr::RiskControl(
            0,
            format!("非流式响应({})", &body[..body.len().min(120)]),
        ));
    }

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut current_event = String::new();
    let mut parser = DoubaoSseState::default();
    let mut full_text = String::new();

    loop {
        let next_chunk = tokio::select! {
            _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
            item = stream.next() => item,
        };
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let bytes = chunk_res.map_err(|e| DoubaoStreamErr::Transport(format!("流读取中断: {}", e)))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').trim().to_string();
            buffer.drain(..=pos);

            if line.is_empty() {
                current_event.clear();
                continue;
            }
            if let Some(ev) = line.strip_prefix("event:") {
                current_event = ev.trim().to_string();
                continue;
            }
            if let Some(data_str) = line.strip_prefix("data:") {
                let data_str = data_str.trim();
                if data_str.is_empty() || data_str == "{}" {
                    continue;
                }
                match parser.process_event(&current_event, data_str) {
                    Ok(Some(delta)) => {
                        full_text.push_str(&delta);
                        if !request_id.starts_with("probe_") {
                            let _ = app.emit(
                                "ai:stream",
                                StreamEventPayload {
                                    request_id: request_id.to_string(),
                                    kind: "delta".to_string(),
                                    text: Some(delta),
                                    channel: Some("doubao_http".to_string()),
                                    conversation_id: None,
                                    error_code: None,
                                    error: None,
                                },
                            );
                        }
                    }
                    Ok(None) => {}
                    Err(e) => return Err(e),
                }
            }
        }
    }

    if full_text.is_empty() {
        return Err(DoubaoStreamErr::RiskControl(
            0,
            "未收到模型返回文本（可能需要网页签名）".to_string(),
        ));
    }
    Ok((full_text, parser.conversation_id))
}

// ---------------------------------------------------------------------------
// Channel 2: On-demand hidden WebView fetch fallback (auto-destroyed when idle)
// ---------------------------------------------------------------------------

async fn ensure_worker_window(app: &AppHandle, rt: &DoubaoRuntime) -> Result<tauri::WebviewWindow, DoubaoStreamErr> {
    if let Some(win) = app.get_webview_window("doubao-worker") {
        return Ok(win);
    }

    let url = Url::parse(DOUBAO_CHAT_URL).map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;
    let win = WebviewWindowBuilder::new(app, "doubao-worker", WebviewUrl::External(url))
        .title("PickBar Worker")
        .inner_size(900.0, 600.0)
        .visible(false)
        .skip_taskbar(true)
        .decorations(false)
        .focused(false)
        .user_agent(CHROME_UA)
        .initialization_script(LOGIN_META_INIT_SCRIPT)
        .build()
        .map_err(|e| DoubaoStreamErr::Transport(format!("创建按需签名通道失败: {}", e)))?;

    rt.emit_status(app);

    // Wait briefly for ByteDance's SPA & fetch hook to initialize
    tokio::time::sleep(Duration::from_millis(2600)).await;
    rt.worker_ready.store(true, Ordering::SeqCst);
    Ok(win)
}

async fn stream_doubao_via_worker(
    app: &AppHandle,
    rt: &DoubaoRuntime,
    session: &DoubaoSession,
    prompt: &BuiltPrompt,
    request_id: &str,
    conversation_id: Option<&str>,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<(String, Option<String>), DoubaoStreamErr> {
    rt.worker_active_requests.fetch_add(1, Ordering::SeqCst);
    rt.worker_last_used.store(now_unix_secs(), Ordering::SeqCst);

    struct ActiveGuard<'a>(&'a DoubaoRuntime, String);
    impl<'a> Drop for ActiveGuard<'a> {
        fn drop(&mut self) {
            self.0.worker_channels.lock().unwrap().remove(&self.1);
            self.0.worker_last_used.store(now_unix_secs(), Ordering::SeqCst);
            self.0.worker_active_requests.fetch_sub(1, Ordering::SeqCst);
        }
    }
    let _guard = ActiveGuard(rt, request_id.to_string());

    let win = ensure_worker_window(app, rt).await?;

    let (tx, mut rx) = mpsc::unbounded_channel::<WorkerChunkMsg>();
    rt.worker_channels
        .lock()
        .unwrap()
        .insert(request_id.to_string(), tx);

    let fp = session.effective_fp();
    let payload = build_doubao_completion_payload(
        prompt,
        DOUBAO_EXTENSION_BOT_ID,
        &fp,
        true,
        conversation_id,
    );
    let payload_str = serde_json::to_string(&payload).map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;

    let web_id = if session.web_id.is_empty() {
        session.device_id.clone()
    } else {
        session.web_id.clone()
    };
    let tab_id = Uuid::new_v4().to_string();
    let query_url = format!(
        "/chat/completion?aid=497858&device_id={}&device_platform=web&fp={}&language=zh&pc_version=3.19.4&pkg_type=release_version&real_aid=497858&samantha_web=1&tea_uuid={}&use-olympus-account=1&version_code=20800&web_id={}&web_tab_id={}",
        session.device_id, fp, web_id, web_id, tab_id
    );

    let js = format!(
        r#"
(async () => {{
  const reqId = {req_id};
  const url = {url};
  const bodyStr = {body};
  const send = (payload) => {{
    try {{
      window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {{
        event: 'doubao:internal-worker-chunk',
        payload: {{ requestId: reqId, ...payload }}
      }}).catch(() => {{}});
    }} catch (_) {{}}
  }};
  try {{
    const csrfMatch = document.cookie.match(/(?:^|;\s*)passport_csrf_token=([^;]+)/);
    const headers = {{ 'Content-Type': 'application/json', 'agw-js-conv': 'str' }};
    if (csrfMatch && csrfMatch[1]) headers['x-tt-passport-csrf-token'] = csrfMatch[1];
    const res = await fetch(url, {{ method: 'POST', headers, body: bodyStr, credentials: 'include' }});
    if (!res.ok) {{
      const txt = await res.text().catch(() => '');
      send({{ event: '', data: '', done: true, error: txt.slice(0, 300), httpStatus: res.status }});
      return;
    }}
    const ct = (res.headers.get('content-type') || '').toLowerCase();
    if (!ct.includes('text/event-stream')) {{
      const txt = await res.text().catch(() => '');
      send({{ event: 'NON_SSE', data: txt.slice(0, 500), done: true, error: null, httpStatus: res.status }});
      return;
    }}
    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buf = '';
    let curEv = '';
    while (true) {{
      const {{ done, value }} = await reader.read();
      if (done) break;
      buf += decoder.decode(value, {{ stream: true }});
      const lines = buf.split('\n');
      buf = lines.pop() || '';
      for (const raw of lines) {{
        const line = raw.trim();
        if (!line) {{ curEv = ''; continue; }}
        if (line.startsWith('event:')) {{ curEv = line.slice(6).trim(); continue; }}
        if (line.startsWith('data:')) {{
          const d = line.slice(5).trim();
          if (d && d !== '{{}}') send({{ event: curEv, data: d, done: false, error: null, httpStatus: null }});
        }}
      }}
    }}
    send({{ event: '', data: '', done: true, error: null, httpStatus: null }});
  }} catch (e) {{
    send({{ event: '', data: '', done: true, error: String(e && e.message || e), httpStatus: null }});
  }}
}})();
"#,
        req_id = serde_json::to_string(request_id).unwrap(),
        url = serde_json::to_string(&query_url).unwrap(),
        body = serde_json::to_string(&payload_str).unwrap()
    );

    win.eval(&js)
        .map_err(|e| DoubaoStreamErr::Transport(format!("执行内置签名通道失败: {}", e)))?;

    let mut parser = DoubaoSseState::default();
    let mut full_text = String::new();

    loop {
        let msg = tokio::select! {
            _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
            _ = tokio::time::sleep(Duration::from_secs(60)) => {
                return Err(DoubaoStreamErr::Transport("内置签名通道响应超时".to_string()));
            }
            m = rx.recv() => m,
        };
        let Some(m) = msg else {
            break;
        };

        if let Some(err) = m.error {
            if m.http_status == Some(401) {
                return Err(DoubaoStreamErr::AuthExpired(err));
            }
            return Err(DoubaoStreamErr::Transport(err));
        }

        if m.event == "NON_SSE" {
            if let Ok(obj) = serde_json::from_str::<Value>(&m.data) {
                let code = obj.get("code").and_then(Value::as_i64).unwrap_or(0);
                let msg = obj
                    .get("msg")
                    .or_else(|| obj.get("message"))
                    .and_then(Value::as_str)
                    .unwrap_or(&m.data)
                    .to_string();
                if code == 710022004 || code == 710022002 {
                    return Err(DoubaoStreamErr::RiskControl(code, msg));
                }
                if code == 710012001 || msg.contains("登录") {
                    return Err(DoubaoStreamErr::AuthExpired(msg));
                }
            }
            return Err(DoubaoStreamErr::Transport(format!("豆包返回非流式响应: {}", m.data)));
        }

        if !m.data.is_empty() {
            match parser.process_event(&m.event, &m.data) {
                Ok(Some(delta)) => {
                    full_text.push_str(&delta);
                    let _ = app.emit(
                        "ai:stream",
                        StreamEventPayload {
                            request_id: request_id.to_string(),
                            kind: "delta".to_string(),
                            text: Some(delta),
                            channel: Some("doubao_webview".to_string()),
                            conversation_id: None,
                            error_code: None,
                            error: None,
                        },
                    );
                }
                Ok(None) => {}
                Err(e) => return Err(e),
            }
        }

        if m.done {
            break;
        }
    }

    if full_text.is_empty() {
        return Err(DoubaoStreamErr::AuthExpired(
            "内置通道未收到内容，可能需要重新扫码登录豆包".to_string(),
        ));
    }

    Ok((full_text, parser.conversation_id))
}

// ---------------------------------------------------------------------------
// SSE incremental parser shared by both Pure HTTP and On-Demand WebView
// ---------------------------------------------------------------------------

#[derive(Default)]
struct DoubaoSseState {
    thinking_markers: u32,
    in_thinking: bool,
    conversation_id: Option<String>,
}

impl DoubaoSseState {
    fn process_event(&mut self, event_name: &str, data_str: &str) -> Result<Option<String>, DoubaoStreamErr> {
        let Ok(obj) = serde_json::from_str::<Value>(data_str) else {
            return Ok(None);
        };

        if event_name == "SSE_ACK" {
            if let Some(cid) = obj
                .get("ack_client_meta")
                .and_then(|m| m.get("conversation_id"))
                .and_then(Value::as_str)
            {
                let trimmed = cid.trim();
                if !trimmed.is_empty() && trimmed != "0" {
                    self.conversation_id = Some(trimmed.to_string());
                }
            }
            return Ok(None);
        }

        if event_name == "gateway-error" {
            let code = obj.get("code").and_then(Value::as_i64).unwrap_or(0);
            let msg = obj
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("gateway error")
                .to_string();
            return Err(DoubaoStreamErr::AuthExpired(format!("code={} {}", code, msg)));
        }

        if event_name == "STREAM_ERROR" || obj.get("error_code").is_some() {
            let code = obj.get("error_code").and_then(Value::as_i64).unwrap_or(0);
            let msg = obj
                .get("error_msg")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            if code == 710022004 || code == 710022002 {
                return Err(DoubaoStreamErr::RiskControl(code, msg));
            }
            if code == 710012001 {
                return Err(DoubaoStreamErr::AuthExpired(msg));
            }
            if code != 0 {
                return Err(DoubaoStreamErr::Transport(format!("错误 {}: {}", code, msg)));
            }
        }

        // Compact CHUNK_DELTA: {"text": "..."}
        if let Some(t) = obj.get("text").and_then(Value::as_str) {
            if !t.is_empty() && !self.in_thinking {
                return Ok(Some(t.to_string()));
            }
            return Ok(None);
        }

        // Patch operations & content_block arrays
        let mut collected = String::new();
        if let Some(ops) = obj.get("patch_op").and_then(Value::as_array) {
            for op in ops {
                let pv = match op.get("patch_value") {
                    Some(v) => v,
                    None => continue,
                };
                if let Some(blocks) = pv.get("content_block").and_then(Value::as_array) {
                    self.extract_blocks(blocks, &mut collected);
                }
                if op.get("patch_object").and_then(Value::as_i64) == Some(102) {
                    if let Some(raw) = pv.get("content").and_then(Value::as_str) {
                        if let Ok(inner) = serde_json::from_str::<Value>(raw) {
                            if let Some(t) = inner.get("text").and_then(Value::as_str) {
                                if !self.in_thinking {
                                    collected.push_str(t);
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(blocks) = obj
            .get("content")
            .and_then(|c| c.get("content_block"))
            .and_then(Value::as_array)
        {
            self.extract_blocks(blocks, &mut collected);
        }

        if collected.is_empty() {
            Ok(None)
        } else {
            Ok(Some(collected))
        }
    }

    fn extract_blocks(&mut self, blocks: &[Value], out: &mut String) {
        for cb in blocks {
            let bt = cb.get("block_type").and_then(Value::as_i64).unwrap_or(0);
            if bt == 10040 {
                self.thinking_markers += 1;
                self.in_thinking = self.thinking_markers == 1;
                continue;
            }
            if bt == 10000 {
                if let Some(t) = cb
                    .get("content")
                    .and_then(|c| c.get("text_block"))
                    .and_then(|tb| tb.get("text"))
                    .and_then(Value::as_str)
                {
                    if !self.in_thinking && !t.is_empty() {
                        out.push_str(t);
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Channel 3: Optional OpenAI-compatible API backend (Volcano Ark, DeepSeek, etc.)
// ---------------------------------------------------------------------------

async fn stream_openai_compatible(
    http: &reqwest::Client,
    cfg: &AppConfig,
    prompt: &BuiltPrompt,
    request_id: &str,
    app: &AppHandle,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<String, DoubaoStreamErr> {
    let base = cfg.openai.base_url.trim_end_matches('/');
    let endpoint = if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{}/chat/completions", base)
    };

    let mut messages = Vec::new();
    if !prompt.system.is_empty() {
        messages.push(json!({ "role": "system", "content": prompt.system }));
    }
    messages.push(json!({ "role": "user", "content": prompt.user }));

    let mut body = json!({
        "model": cfg.openai.model,
        "messages": messages,
        "stream": true,
        "temperature": 0.3
    });

    // Disable thinking chain on Volcano Engine Ark for instant translation latency
    if base.contains("volces.com") {
        body["thinking"] = json!({ "type": "disabled" });
    }

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    if !cfg.openai.api_key.trim().is_empty() {
        if let Ok(v) = HeaderValue::from_str(&format!("Bearer {}", cfg.openai.api_key.trim())) {
            headers.insert(AUTHORIZATION, v);
        }
    }

    let resp = tokio::select! {
        _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
        r = http.post(&endpoint).headers(headers).json(&body).send() => {
            r.map_err(|e| DoubaoStreamErr::Transport(format!("请求 API 失败: {}", e)))?
        }
    };

    if !resp.status().is_success() {
        let st = resp.status();
        let err_txt = resp.text().await.unwrap_or_default();
        return Err(DoubaoStreamErr::Transport(format!(
            "API 返回 {}: {}",
            st,
            &err_txt[..err_txt.len().min(220)]
        )));
    }

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut full_text = String::new();

    loop {
        let next_chunk = tokio::select! {
            _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
            item = stream.next() => item,
        };
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let bytes = chunk_res.map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));

        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').trim().to_string();
            buffer.drain(..=pos);

            let Some(data) = line.strip_prefix("data:") else {
                continue;
            };
            let data = data.trim();
            if data == "[DONE]" {
                return Ok(full_text);
            }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(delta) = v
                    .get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("delta"))
                    .and_then(|d| d.get("content"))
                    .and_then(Value::as_str)
                {
                    if !delta.is_empty() {
                        full_text.push_str(delta);
                        let _ = app.emit(
                            "ai:stream",
                            StreamEventPayload {
                                request_id: request_id.to_string(),
                                kind: "delta".to_string(),
                                text: Some(delta.to_string()),
                                channel: Some("openai".to_string()),
                                conversation_id: None,
                                error_code: None,
                                error: None,
                            },
                        );
                    }
                }
            }
        }
    }

    Ok(full_text)
}

// ---------------------------------------------------------------------------
// Vision OCR & Screenshot Translation (Pure HTTP 2-step upload + api5-normal-lq)
// ---------------------------------------------------------------------------

fn build_vision_prompt(action: &str, target_lang: &str, followup: Option<&str>) -> String {
    if let Some(q) = followup.map(str::trim).filter(|s| !s.is_empty()) {
        return q.to_string();
    }
    let lang_name = target_language_label(target_lang);
    match action {
        "ocr_extract" => {
            "请精准提取图片中的全部文字内容（OCR），严格保持原有段落、代码或公式结构与标点，只输出提取出的文字本身，不要附带说明或客套。".to_string()
        }
        "ocr_explain" => {
            "请仔细查看这张截图，用简洁清晰的中文解释图中的核心内容、术语、代码、图表或问题要点。".to_string()
        }
        _ => format!(
            "请识别图片中的所有文字并自然、准确地翻译为{}。保留原有段落或列表结构；若为单个英文单词或术语，按简明词典格式给出音标与释义。不要多余客套。",
            lang_name
        ),
    }
}

fn build_doubao_query_params(session: &DoubaoSession) -> Vec<(&'static str, String)> {
    let device_id = if session.device_id.is_empty() {
        "714003710229497".to_string()
    } else {
        session.device_id.clone()
    };
    let web_id = if session.web_id.is_empty() {
        "7604137868021548590".to_string()
    } else {
        session.web_id.clone()
    };
    let fp = session.effective_fp();
    let mut params: Vec<(&'static str, String)> = vec![
        ("aid", "582478".to_string()),
        ("real_aid", "582478".to_string()),
        ("device_id", device_id.clone()),
        ("tea_uuid", device_id),
        ("web_id", web_id),
        ("device_platform", "web".to_string()),
        ("language", "zh".to_string()),
        ("region", "CN".to_string()),
        ("sys_region", "CN".to_string()),
        ("pkg_type", "release_version".to_string()),
        ("version_code", "20800".to_string()),
        ("pc_version", "2.1.7".to_string()),
        ("chromium_version", "136.0.7103.93".to_string()),
        ("client_platform", "pc_client".to_string()),
        ("runtime", "web".to_string()),
        ("runtime_version", "3.5.4".to_string()),
        ("samantha_web", "1".to_string()),
        ("use-olympus-account", "1".to_string()),
        ("fp", fp),
        ("web_tab_id", Uuid::new_v4().to_string()),
    ];
    let ms = session.ms_token();
    if !ms.is_empty() {
        params.push(("msToken", ms));
    }
    params
}

async fn upload_doubao_image(
    rt: &DoubaoRuntime,
    session: &DoubaoSession,
    png_bytes: Vec<u8>,
) -> Result<(String, String), DoubaoStreamErr> {
    let params = build_doubao_query_params(session);
    let upload_url = Url::parse_with_params(
        &format!("{}/samantha/pages/upload_image", DOUBAO_BASE_URL),
        &params,
    )
    .map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;

    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(CHROME_UA));
    headers.insert(ORIGIN, HeaderValue::from_static(DOUBAO_BASE_URL));
    headers.insert(REFERER, HeaderValue::from_static(DOUBAO_CHAT_URL));
    if let Ok(ck) = HeaderValue::from_str(&session.cookie_header()) {
        headers.insert(COOKIE, ck);
    }
    let csrf = session.csrf_token();
    if !csrf.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&csrf) {
            headers.insert("x-tt-passport-csrf-token", v);
        }
    }

    let part = reqwest::multipart::Part::bytes(png_bytes)
        .file_name("shot.png")
        .mime_str("image/png")
        .map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;
    let form = reqwest::multipart::Form::new()
        .part("data", part)
        .text("file_type", "png");

    let r1 = rt
        .doubao_http
        .post(upload_url)
        .headers(headers.clone())
        .multipart(form)
        .send()
        .await
        .map_err(|e| DoubaoStreamErr::Transport(format!("上传截图失败: {}", e)))?;

    let j1: Value = r1
        .json()
        .await
        .map_err(|e| DoubaoStreamErr::Transport(format!("解析上传响应失败: {}", e)))?;
    let code1 = j1.get("code").and_then(Value::as_i64).unwrap_or(-1);
    if code1 != 0 {
        let msg = j1
            .get("msg")
            .and_then(Value::as_str)
            .unwrap_or("上传图片失败")
            .to_string();
        if code1 == 710012001 || msg.contains("登录") {
            return Err(DoubaoStreamErr::AuthExpired(msg));
        }
        return Err(DoubaoStreamErr::Transport(format!("上传截图失败: {}", msg)));
    }
    let uri_short = j1
        .get("data")
        .and_then(|d| d.get("uri"))
        .and_then(Value::as_str)
        .ok_or_else(|| DoubaoStreamErr::Transport("上传响应缺少 uri".to_string()))?
        .to_string();

    // Step 2: Resolve CDN URL
    let url2 = Url::parse_with_params(
        &format!("{}/alice/message/get_file_url", DOUBAO_BASE_URL),
        &params,
    )
    .map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;

    let mut headers2 = headers;
    headers2.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    let r2 = rt
        .doubao_http
        .post(url2)
        .headers(headers2)
        .json(&json!({
            "uris": [uri_short],
            "type": "image",
            "format": "png",
            "expire_second": 3600
        }))
        .send()
        .await
        .map_err(|e| DoubaoStreamErr::Transport(format!("获取图片链接失败: {}", e)))?;

    let j2: Value = r2
        .json()
        .await
        .map_err(|e| DoubaoStreamErr::Transport(format!("解析图片链接失败: {}", e)))?;
    let finfo = j2
        .get("data")
        .and_then(|d| d.get("file_urls"))
        .and_then(|f| f.get(0))
        .ok_or_else(|| DoubaoStreamErr::Transport("未返回图片 CDN 链接".to_string()))?;

    let full_uri = finfo
        .get("uri")
        .and_then(Value::as_str)
        .unwrap_or(&uri_short)
        .to_string();
    let cdn_url = finfo
        .get("main_url")
        .and_then(Value::as_str)
        .ok_or_else(|| DoubaoStreamErr::Transport("缺少图片 main_url".to_string()))?
        .to_string();

    Ok((full_uri, cdn_url))
}

/// Stream multimodal screenshot OCR / translation / explanation directly via Doubao's native vision API
/// (or OpenAI-compatible vision API when selected).
pub async fn run_vision_stream(
    app: AppHandle,
    rt: Arc<DoubaoRuntime>,
    cfg: AppConfig,
    request_id: String,
    action: String,
    target_lang: String,
    followup: Option<String>,
    conversation_id: Option<String>,
) {
    let mut cancel_rx = rt.register_new_cancel_token();
    let emit = |payload: StreamEventPayload| {
        let _ = app.emit("ai:stream", payload);
    };

    emit(StreamEventPayload {
        request_id: request_id.clone(),
        kind: "start".to_string(),
        text: None,
        channel: None,
        conversation_id: None,
        error_code: None,
        error: None,
    });

    let Some(cached_img) = rt.last_vision.lock().unwrap().clone() else {
        emit(StreamEventPayload {
            request_id,
            kind: "error".to_string(),
            text: None,
            channel: Some("doubao_vision".to_string()),
            conversation_id: None,
            error_code: Some("api_error".to_string()),
            error: Some("没有可用的截图数据，请重新按快捷键截图".to_string()),
        });
        return;
    };

    let prompt_text = build_vision_prompt(&action, &target_lang, followup.as_deref());

    if cfg.backend == BackendKind::OpenAiCompatible {
        match stream_openai_vision(
            &rt.http,
            &cfg,
            &cached_img.data_url,
            &prompt_text,
            &request_id,
            &app,
            &mut cancel_rx,
        )
        .await
        {
            Ok(full_text) => {
                if followup.is_none() {
                    app.state::<crate::AppState>().history.record(
                        &app,
                        "vision",
                        &action,
                        "[截图识图]",
                        &full_text,
                        &target_lang,
                    );
                }
                app.state::<crate::AppState>()
                    .diag
                    .push(&format!("vision ok via openai action={}", action));
                emit(StreamEventPayload {
                    request_id,
                    kind: "done".to_string(),
                    text: None,
                    channel: Some("openai".to_string()),
                    conversation_id: None,
                    error_code: None,
                    error: None,
                })
            }
            Err(DoubaoStreamErr::Cancelled) => {}
            Err(e) => emit(StreamEventPayload {
                request_id,
                kind: "error".to_string(),
                text: None,
                channel: Some("openai".to_string()),
                conversation_id: None,
                error_code: Some("api_error".to_string()),
                error: Some(format!("{:?}", e)),
            }),
        }
        return;
    }

    let session = rt.session.lock().unwrap().clone();
    if !session.is_logged_in() {
        emit(StreamEventPayload {
            request_id,
            kind: "error".to_string(),
            text: None,
            channel: Some("doubao_vision".to_string()),
            conversation_id: None,
            error_code: Some("not_logged_in".to_string()),
            error: Some("尚未登录豆包账号，请先扫码登录即可免费使用截图识图翻译".to_string()),
        });
        return;
    }

    // Reuse uploaded URI if switching mode/language on the same screenshot (0 re-upload delay!)
    let (uri, cdn_url) = match (cached_img.uploaded_uri, cached_img.uploaded_cdn_url) {
        (Some(u), Some(c)) => (u, c),
        _ => {
            emit(StreamEventPayload {
                request_id: request_id.clone(),
                kind: "status".to_string(),
                text: Some("正在上传截图至豆包识图引擎…".to_string()),
                channel: Some("doubao_vision".to_string()),
                conversation_id: None,
                error_code: None,
                error: None,
            });
            match upload_doubao_image(&rt, &session, cached_img.png_bytes).await {
                Ok((u, c)) => {
                    if let Some(slot) = rt.last_vision.lock().unwrap().as_mut() {
                        slot.uploaded_uri = Some(u.clone());
                        slot.uploaded_cdn_url = Some(c.clone());
                    }
                    (u, c)
                }
                Err(DoubaoStreamErr::AuthExpired(msg)) => {
                    emit(StreamEventPayload {
                        request_id,
                        kind: "error".to_string(),
                        text: None,
                        channel: Some("doubao_vision".to_string()),
                        conversation_id: None,
                        error_code: Some("auth_expired".to_string()),
                        error: Some(format!("豆包登录态已过期，请重新扫码（{}）", msg)),
                    });
                    return;
                }
                Err(e) => {
                    emit(StreamEventPayload {
                        request_id,
                        kind: "error".to_string(),
                        text: None,
                        channel: Some("doubao_vision".to_string()),
                        conversation_id: None,
                        error_code: Some("api_error".to_string()),
                        error: Some(format!("{:?}", e)),
                    });
                    return;
                }
            }
        }
    };

    emit(StreamEventPayload {
        request_id: request_id.clone(),
        kind: "status".to_string(),
        text: Some("豆包正在识图解析…".to_string()),
        channel: Some("doubao_vision".to_string()),
        conversation_id: None,
        error_code: None,
        error: None,
    });

    let active_conv = conversation_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty() && *s != "0");
    let need_create = active_conv.is_none();
    let fp = session.effective_fp();
    let now_ms = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0);

    let mut blocks: Vec<Value> = Vec::new();
    if need_create {
        blocks.push(json!({
            "block_type": 10052,
            "content": {
                "attachment_block": {
                    "attachments": [{
                        "type": 1,
                        "identifier": Uuid::new_v4().to_string(),
                        "image": {
                            "name": "shot.png",
                            "uri": uri,
                            "image_ori": {
                                "url": cdn_url,
                                "width": cached_img.width,
                                "height": cached_img.height,
                                "format": "png",
                                "url_formats": {}
                            }
                        },
                        "parse_state": 0,
                        "review_state": 0
                    }]
                },
                "pc_event_block": ""
            },
            "block_id": Uuid::new_v4().to_string(),
            "parent_id": "",
            "meta_info": [],
            "append_fields": [],
            "is_finish": true,
            "patch_type": 2
        }));
    }
    blocks.push(json!({
        "block_type": 10000,
        "content": { "text_block": { "text": prompt_text } },
        "block_id": Uuid::new_v4().to_string(),
        "parent_id": "",
        "meta_info": [],
        "append_fields": [],
        "is_finish": true,
        "patch_type": 2
    }));

    let payload = json!({
        "client_meta": {
            "local_conversation_id": if need_create { "0" } else { "" },
            "conversation_id": active_conv.unwrap_or("0"),
            "bot_id": DOUBAO_EXTENSION_BOT_ID
        },
        "messages": [{
            "local_message_id": Uuid::new_v4().to_string(),
            "content_block": blocks,
            "message_status": 0
        }],
        "option": {
            "send_message_scene": "",
            "create_time_ms": now_ms,
            "need_create_conversation": need_create,
            "sse_recv_event_options": { "support_chunk_delta": true },
            "support_lazy_fetch_stream": true,
            "message_storage_type": 1,
            "need_deep_think": 0
        },
        "chat_ability": {},
        "ext": {
            "answer_with_suggest": "0",
            "is_finish": "1",
            "use_deep_think": "0",
            "fp": fp
        }
    });

    let params = build_doubao_query_params(&session);
    let url = match Url::parse_with_params(
        &format!("{}/chat/completion", DOUBAO_STREAM_API_URL),
        &params,
    ) {
        Ok(u) => u,
        Err(e) => {
            emit(StreamEventPayload {
                request_id,
                kind: "error".to_string(),
                text: None,
                channel: Some("doubao_vision".to_string()),
                conversation_id: None,
                error_code: Some("api_error".to_string()),
                error: Some(e.to_string()),
            });
            return;
        }
    };

    let mut headers = HeaderMap::new();
    headers.insert(USER_AGENT, HeaderValue::from_static(CHROME_UA));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    headers.insert(ACCEPT_ENCODING, HeaderValue::from_static("identity"));
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ORIGIN, HeaderValue::from_static(DOUBAO_BASE_URL));
    headers.insert(REFERER, HeaderValue::from_static(DOUBAO_CHAT_URL));
    headers.insert("agw-js-conv", HeaderValue::from_static("str, str"));
    if let Ok(ck) = HeaderValue::from_str(&session.cookie_header()) {
        headers.insert(COOKIE, ck);
    }
    let csrf = session.csrf_token();
    if !csrf.is_empty() {
        if let Ok(v) = HeaderValue::from_str(&csrf) {
            headers.insert("x-tt-passport-csrf-token", v);
        }
    }

    let resp = tokio::select! {
        _ = cancel_rx.changed() => return,
        r = rt.doubao_http.post(url).headers(headers).json(&payload).send() => match r {
            Ok(resp) => resp,
            Err(e) => {
                emit(StreamEventPayload {
                    request_id,
                    kind: "error".to_string(),
                    text: None,
                    channel: Some("doubao_vision".to_string()),
                    conversation_id: None,
                    error_code: Some("api_error".to_string()),
                    error: Some(format!("识图请求失败: {}", e)),
                });
                return;
            }
        }
    };

    if !resp.status().is_success() {
        let st = resp.status();
        let body = resp.text().await.unwrap_or_default();
        emit(StreamEventPayload {
            request_id,
            kind: "error".to_string(),
            text: None,
            channel: Some("doubao_vision".to_string()),
            conversation_id: None,
            error_code: Some(if st.as_u16() == 401 { "auth_expired" } else { "api_error" }.to_string()),
            error: Some(format!("识图接口返回 {}: {}", st, &body[..body.len().min(180)])),
        });
        return;
    }

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut current_event = String::new();
    let mut parser = DoubaoSseState::default();
    let mut full_text = String::new();

    loop {
        let next_chunk = tokio::select! {
            _ = cancel_rx.changed() => return,
            item = stream.next() => item,
        };
        let Some(chunk_res) = next_chunk else {
            break;
        };
        let Ok(bytes) = chunk_res else {
            break;
        };
        buffer.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').trim().to_string();
            buffer.drain(..=pos);
            if line.is_empty() {
                current_event.clear();
                continue;
            }
            if let Some(ev) = line.strip_prefix("event:") {
                current_event = ev.trim().to_string();
                continue;
            }
            if let Some(data_str) = line.strip_prefix("data:") {
                let data_str = data_str.trim();
                if data_str.is_empty() || data_str == "{}" {
                    continue;
                }
                match parser.process_event(&current_event, data_str) {
                    Ok(Some(delta)) => {
                        full_text.push_str(&delta);
                        emit(StreamEventPayload {
                            request_id: request_id.clone(),
                            kind: "delta".to_string(),
                            text: Some(delta),
                            channel: Some("doubao_vision".to_string()),
                            conversation_id: None,
                            error_code: None,
                            error: None,
                        });
                    }
                    Ok(None) => {}
                    Err(DoubaoStreamErr::AuthExpired(msg)) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_vision".to_string()),
                            conversation_id: None,
                            error_code: Some("auth_expired".to_string()),
                            error: Some(format!("豆包登录态已过期：{}", msg)),
                        });
                        return;
                    }
                    Err(DoubaoStreamErr::RiskControl(code, msg)) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_vision".to_string()),
                            conversation_id: None,
                            error_code: Some("risk_control".to_string()),
                            error: Some(format!("触发豆包安全验证 ({})：{}", code, msg)),
                        });
                        return;
                    }
                    Err(e) => {
                        emit(StreamEventPayload {
                            request_id,
                            kind: "error".to_string(),
                            text: None,
                            channel: Some("doubao_vision".to_string()),
                            conversation_id: None,
                            error_code: Some("api_error".to_string()),
                            error: Some(format!("{:?}", e)),
                        });
                        return;
                    }
                }
            }
        }
    }

    if followup.is_none() && !full_text.trim().is_empty() {
        app.state::<crate::AppState>().history.record(
            &app,
            "vision",
            &action,
            "[截图识图]",
            &full_text,
            &target_lang,
        );
    }
    app.state::<crate::AppState>()
        .diag
        .push(&format!("vision ok via doubao_vision action={}", action));

    emit(StreamEventPayload {
        request_id,
        kind: "done".to_string(),
        text: None,
        channel: Some("doubao_vision".to_string()),
        conversation_id: parser.conversation_id,
        error_code: None,
        error: None,
    });
}

async fn stream_openai_vision(
    http: &reqwest::Client,
    cfg: &AppConfig,
    image_data_url: &str,
    prompt_text: &str,
    request_id: &str,
    app: &AppHandle,
    cancel_rx: &mut watch::Receiver<bool>,
) -> Result<String, DoubaoStreamErr> {
    let base = cfg.openai.base_url.trim_end_matches('/');
    let endpoint = if base.ends_with("/chat/completions") {
        base.to_string()
    } else {
        format!("{}/chat/completions", base)
    };

    let body = json!({
        "model": cfg.openai.model,
        "stream": true,
        "messages": [{
            "role": "user",
            "content": [
                { "type": "text", "text": prompt_text },
                { "type": "image_url", "image_url": { "url": image_data_url } }
            ]
        }]
    });

    let mut headers = HeaderMap::new();
    headers.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    headers.insert(ACCEPT, HeaderValue::from_static("text/event-stream"));
    if !cfg.openai.api_key.trim().is_empty() {
        if let Ok(v) = HeaderValue::from_str(&format!("Bearer {}", cfg.openai.api_key.trim())) {
            headers.insert(AUTHORIZATION, v);
        }
    }

    let resp = tokio::select! {
        _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
        r = http.post(&endpoint).headers(headers).json(&body).send() => {
            r.map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?
        }
    };
    if !resp.status().is_success() {
        let st = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(DoubaoStreamErr::Transport(format!("API 返回 {}: {}", st, &txt[..txt.len().min(200)])));
    }

    let mut stream = resp.bytes_stream();
    let mut buffer = String::new();
    let mut full_text = String::new();
    loop {
        let next_chunk = tokio::select! {
            _ = cancel_rx.changed() => return Err(DoubaoStreamErr::Cancelled),
            item = stream.next() => item,
        };
        let Some(chunk_res) = next_chunk else { break; };
        let bytes = chunk_res.map_err(|e| DoubaoStreamErr::Transport(e.to_string()))?;
        buffer.push_str(&String::from_utf8_lossy(&bytes));
        while let Some(pos) = buffer.find('\n') {
            let line = buffer[..pos].trim_end_matches('\r').trim().to_string();
            buffer.drain(..=pos);
            let Some(data) = line.strip_prefix("data:") else { continue; };
            let data = data.trim();
            if data == "[DONE]" { return Ok(full_text); }
            if let Ok(v) = serde_json::from_str::<Value>(data) {
                if let Some(delta) = v
                    .get("choices")
                    .and_then(|c| c.get(0))
                    .and_then(|c| c.get("delta"))
                    .and_then(|d| d.get("content"))
                    .and_then(Value::as_str)
                {
                    if !delta.is_empty() {
                        full_text.push_str(delta);
                        let _ = app.emit("ai:stream", StreamEventPayload {
                            request_id: request_id.to_string(),
                            kind: "delta".to_string(),
                            text: Some(delta.to_string()),
                            channel: Some("openai".to_string()),
                            conversation_id: None,
                            error_code: None,
                            error: None,
                        });
                    }
                }
            }
        }
    }
    Ok(full_text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_doubao_chunk_delta_and_skips_thinking() {
        let mut st = DoubaoSseState::default();
        assert_eq!(
            st.process_event("CHUNK_DELTA", r#"{"text":"你好"}"#).unwrap(),
            Some("你好".to_string())
        );
        // Enter thinking
        let _ = st.process_event(
            "STREAM_MSG_NOTIFY",
            r#"{"patch_op":[{"patch_value":{"content_block":[{"block_type":10040,"content":{}}]}}]}"#,
        );
        assert_eq!(
            st.process_event("CHUNK_DELTA", r#"{"text":"思考中"}"#).unwrap(),
            None
        );
        // Exit thinking
        let _ = st.process_event(
            "STREAM_MSG_NOTIFY",
            r#"{"patch_op":[{"patch_value":{"content_block":[{"block_type":10040,"content":{}}]}}]}"#,
        );
        assert_eq!(
            st.process_event("CHUNK_DELTA", r#"{"text":"世界"}"#).unwrap(),
            Some("世界".to_string())
        );
    }

    #[test]
    fn detects_risk_control_error() {
        let mut st = DoubaoSseState::default();
        let err = st
            .process_event(
                "STREAM_ERROR",
                r#"{"error_code":710022004,"error_msg":"captcha required"}"#,
            )
            .unwrap_err();
        assert!(matches!(err, DoubaoStreamErr::RiskControl(710022004, _)));
    }

    #[test]
    fn parses_patch_op_text_blocks_and_gateway_errors() {
        let mut st = DoubaoSseState::default();
        let out = st
            .process_event(
                "STREAM_MSG_NOTIFY",
                r#"{"patch_op":[{"patch_value":{"content_block":[{"block_type":10000,"content":{"text_block":{"text":"尽职调查"}}}]}}]}"#,
            )
            .unwrap();
        assert_eq!(out, Some("尽职调查".to_string()));

        let err = st
            .process_event("gateway-error", r#"{"code":710012001,"message":"expired"}"#)
            .unwrap_err();
        assert!(matches!(err, DoubaoStreamErr::AuthExpired(_)));
    }
}

mod config;
mod doubao;
mod prompts;
mod screenshot;
mod selection;
mod tts;
mod windows;

use config::{load_config, load_doubao_session, save_config, AppConfig, DoubaoStatus};
use doubao::{
    cancel_login_window, logout_doubao, open_captcha_window, open_login_window, probe_doubao,
    reveal_login_window, run_ai_stream, run_vision_stream, spawn_worker_idle_watchdog,
    CachedVisionImage, DoubaoRuntime, QrLoginEvent, WorkerChunkMsg,
};
use prompts::resolve_target_language;
use screenshot::{capture_virtual_screen, crop_session_region, ScreenCaptureSession};
use selection::{
    capture_selection_now, has_accessibility_permission, paste_replacement, start_listener,
    stop_listener, SelectionControl, SelectionPayload, SelectionSignal,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tts::synthesize_doubao_tts;
use uuid::Uuid;

pub struct AppState {
    pub config: Mutex<AppConfig>,
    pub doubao: Arc<DoubaoRuntime>,
    pub selection_ctrl: Arc<SelectionControl>,
    pub last_selection: Mutex<Option<SelectionPayload>>,
    pub active_capture: Mutex<Option<ScreenCaptureSession>>,
    pub result_pinned: AtomicBool,
    pub is_quitting: AtomicBool,
    pub tray_enabled_item: Mutex<Option<CheckMenuItem<tauri::Wry>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunActionRequest {
    pub action: String,
    pub text: String,
    pub target_lang: Option<String>,
    pub followup: Option<String>,
    pub conversation_id: Option<String>,
    pub bypass_cache: Option<bool>,
    pub editable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultOpenPayload {
    pub request_id: String,
    pub mode: String, // "text" | "vision"
    pub action: String,
    pub text: String,
    pub target_lang: String,
    pub editable: bool,
    pub is_word: bool,
    pub image_data_url: Option<String>,
}

// ---------------------------------------------------------------------------
// Clean App Shutdown (never hangs in background)
// ---------------------------------------------------------------------------

pub fn quit_pickbar(app: &AppHandle) {
    let state = app.state::<AppState>();
    if state.is_quitting.swap(true, Ordering::SeqCst) {
        return;
    }

    // 1. Stop native selection hook immediately
    stop_listener();
    state.selection_ctrl.enabled.store(false, Ordering::SeqCst);
    state.doubao.cancel_current_stream();

    // 2. Destroy all windows cleanly on the main thread
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        for label in [
            "capture",
            "doubao-worker",
            "doubao-login",
            "toolbar",
            "result",
            "settings",
        ] {
            if let Some(w) = app_handle.get_webview_window(label) {
                let _ = w.destroy();
            }
        }
        app_handle.exit(0);
    });

    // 3. Hard safety net in case WebView2 teardown stalls
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(350));
        std::process::exit(0);
    });
}

// ---------------------------------------------------------------------------
// Tauri IPC Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> AppConfig {
    state.config.lock().unwrap().clone()
}

#[tauri::command]
fn get_effective_theme(state: State<'_, AppState>) -> String {
    let pref = state.config.lock().unwrap().theme.clone();
    windows::resolve_effective_theme(&pref).to_string()
}

#[tauri::command]
fn update_config(
    app: AppHandle,
    state: State<'_, AppState>,
    next: AppConfig,
) -> Result<AppConfig, String> {
    let old = state.config.lock().unwrap().clone();
    save_config(&app, &next)?;

    state.selection_ctrl.enabled.store(next.enabled, Ordering::SeqCst);
    *state.selection_ctrl.excluded_apps.lock().unwrap() = next.excluded_apps.clone();

    if let Some(item) = state.tray_enabled_item.lock().unwrap().as_ref() {
        let _ = item.set_checked(next.enabled);
    }

    if old.auto_launch != next.auto_launch {
        let autolaunch = app.autolaunch();
        if next.auto_launch {
            let _ = autolaunch.enable();
        } else {
            let _ = autolaunch.disable();
        }
    }

    if old.shortcut != next.shortcut {
        let _ = register_manual_shortcut(&app, &old.shortcut, &next.shortcut);
    }

    if old.capture_shortcut != next.capture_shortcut {
        let _ = register_capture_shortcut(&app, &old.capture_shortcut, &next.capture_shortcut);
    }

    *state.config.lock().unwrap() = next.clone();
    let _ = app.emit("config:changed", &next);
    windows::apply_theme_to_all_windows(&app, &next.theme);
    Ok(next)
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    quit_pickbar(&app);
}

#[tauri::command]
fn get_doubao_status(app: AppHandle, state: State<'_, AppState>) -> DoubaoStatus {
    state.doubao.status(&app)
}

#[tauri::command]
async fn open_doubao_login(
    app: AppHandle,
    state: State<'_, AppState>,
    force_fresh: Option<bool>,
) -> Result<(), String> {
    let rt = state.doubao.clone();
    let fresh = force_fresh.unwrap_or(false);
    tokio::task::spawn_blocking(move || open_login_window(&app, rt, fresh, false))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn start_inline_doubao_qr(
    app: AppHandle,
    state: State<'_, AppState>,
    force_fresh: Option<bool>,
) -> Result<(), String> {
    let rt = state.doubao.clone();
    let fresh = force_fresh.unwrap_or(false);
    tokio::task::spawn_blocking(move || open_login_window(&app, rt, fresh, true))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn reveal_doubao_login(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let rt = state.doubao.clone();
    tokio::task::spawn_blocking(move || reveal_login_window(&app, rt))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn cancel_doubao_login(app: AppHandle, state: State<'_, AppState>) {
    cancel_login_window(&app, &state.doubao);
}

#[tauri::command]
fn doubao_qr_update(app: AppHandle, stage: String, data_url: Option<String>, hint: String) {
    let _ = app.emit(
        "doubao:qr-update",
        QrLoginEvent {
            stage,
            data_url,
            hint,
        },
    );
}

#[tauri::command]
async fn open_doubao_captcha(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    let rt = state.doubao.clone();
    tokio::task::spawn_blocking(move || open_captcha_window(&app, rt))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn logout_doubao_account(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    logout_doubao(&app, &state.doubao)
}

#[tauri::command]
fn destroy_doubao_worker(app: AppHandle, state: State<'_, AppState>) {
    state.doubao.destroy_worker_window(&app);
}

#[tauri::command]
async fn test_doubao_connection(app: AppHandle, state: State<'_, AppState>) -> Result<String, String> {
    probe_doubao(&app, state.doubao.clone()).await
}

#[tauri::command]
fn doubao_report_meta(
    app: AppHandle,
    state: State<'_, AppState>,
    device_id: Option<String>,
    web_id: Option<String>,
    fp: Option<String>,
) {
    state.doubao.update_meta(&app, device_id, web_id, fp);
}

#[tauri::command]
fn doubao_worker_chunk(
    state: State<'_, AppState>,
    request_id: String,
    event: String,
    data: String,
    done: bool,
    error: Option<String>,
    http_status: Option<u16>,
) {
    state.doubao.push_worker_chunk(
        &request_id,
        WorkerChunkMsg {
            event,
            data,
            done,
            error,
            http_status,
        },
    );
}

#[tauri::command]
fn trigger_toolbar_action(
    app: AppHandle,
    state: State<'_, AppState>,
    req: RunActionRequest,
) -> Result<String, String> {
    windows::hide_toolbar(&app);

    if req.action == "copy" {
        let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
        cb.set_text(req.text).map_err(|e| e.to_string())?;
        return Ok("copied".to_string());
    }

    let cfg = state.config.lock().unwrap().clone();
    windows::apply_theme_to_all_windows(&app, &cfg.theme);

    let target_lang = resolve_target_language(
        &req.text,
        req.target_lang.as_deref(),
        &cfg.default_target_lang,
    );
    let request_id = Uuid::new_v4().to_string();
    let editable = req.editable.unwrap_or(false);
    let is_word = req.action == "translate"
        && target_lang == "zh"
        && prompts::is_single_english_word(&req.text);

    let (cx, cy) = state
        .last_selection
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| (s.x, s.y))
        .unwrap_or((640, 360));
    let target_h = if is_word { 320.0 } else { 360.0 };

    let already_visible = app
        .get_webview_window("result")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    if !already_visible {
        windows::position_near_cursor(&app, "result", cx, cy, 460.0, target_h, false, true);
    }

    let open_payload = ResultOpenPayload {
        request_id: request_id.clone(),
        mode: "text".to_string(),
        action: req.action.clone(),
        text: req.text.clone(),
        target_lang: target_lang.clone(),
        editable,
        is_word,
        image_data_url: None,
    };
    let _ = app.emit("result:open", open_payload);

    let app_clone = app.clone();
    let rt_clone = state.doubao.clone();
    let req_id_clone = request_id.clone();
    let conv_id = req.conversation_id;
    let bypass_cache = req.bypass_cache.unwrap_or(false);
    tauri::async_runtime::spawn(async move {
        run_ai_stream(
            app_clone,
            rt_clone,
            cfg,
            req_id_clone,
            req.action,
            req.text,
            target_lang,
            req.followup,
            conv_id,
            bypass_cache,
        )
        .await;
    });

    Ok(request_id)
}

#[tauri::command]
async fn synthesize_speech(state: State<'_, AppState>, text: String) -> Result<String, String> {
    let session = state.doubao.session.lock().unwrap().clone();
    let voice_pref = state.config.lock().unwrap().tts_voice.clone();
    synthesize_doubao_tts(&session, &state.doubao.tts_cache, &text, &voice_pref).await
}

#[tauri::command]
async fn start_screen_capture(
    app: AppHandle,
    hide_settings: Option<bool>,
) -> Result<(), String> {
    if hide_settings.unwrap_or(false) {
        let app_hide = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(w) = app_hide.get_webview_window("settings") {
                let _ = w.hide();
            }
        });
        tokio::time::sleep(Duration::from_millis(180)).await;
    }
    tokio::task::spawn_blocking(move || open_capture_overlay(&app))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_capture_session(state: State<'_, AppState>) -> Option<ScreenCaptureSession> {
    state.active_capture.lock().unwrap().clone()
}

#[tauri::command]
fn show_capture_window(app: AppHandle, state: State<'_, AppState>) {
    let bounds = state
        .active_capture
        .lock()
        .unwrap()
        .as_ref()
        .map(|s| (s.origin_x, s.origin_y, s.width, s.height));
    if let Some((ox, oy, w, h)) = bounds {
        windows::position_capture_window(&app, ox, oy, w, h);
    }
}

#[tauri::command]
fn cancel_screen_capture(app: AppHandle, state: State<'_, AppState>) {
    *state.active_capture.lock().unwrap() = None;
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app_handle.get_webview_window("capture") {
            let _ = w.destroy();
        }
    });
}

#[tauri::command]
fn submit_screen_capture(
    app: AppHandle,
    state: State<'_, AppState>,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    action: String,
    anchor_x: i32,
    anchor_y: i32,
) -> Result<String, String> {
    let sess = state
        .active_capture
        .lock()
        .unwrap()
        .take()
        .ok_or_else(|| "截图会话已过期，请重新截图".to_string())?;

    let cropped = crop_session_region(&sess, x, y, width, height)?;

    // Destroy temporary capture overlay immediately -> 0 idle RAM
    let app_destroy = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(w) = app_destroy.get_webview_window("capture") {
            let _ = w.destroy();
        }
    });

    *state.doubao.last_vision.lock().unwrap() = Some(CachedVisionImage {
        png_bytes: cropped.png_bytes,
        data_url: cropped.data_url.clone(),
        width: cropped.width,
        height: cropped.height,
        uploaded_uri: None,
        uploaded_cdn_url: None,
    });

    let cfg = state.config.lock().unwrap().clone();
    windows::apply_theme_to_all_windows(&app, &cfg.theme);

    let target_lang = if cfg.default_target_lang == "auto" {
        "zh".to_string()
    } else {
        cfg.default_target_lang.clone()
    };
    let request_id = Uuid::new_v4().to_string();

    windows::position_near_cursor(&app, "result", anchor_x, anchor_y, 480.0, 420.0, false, true);

    let open_payload = ResultOpenPayload {
        request_id: request_id.clone(),
        mode: "vision".to_string(),
        action: action.clone(),
        text: String::new(),
        target_lang: target_lang.clone(),
        editable: false,
        is_word: false,
        image_data_url: Some(cropped.data_url),
    };
    let _ = app.emit("result:open", open_payload);

    let app_clone = app.clone();
    let rt_clone = state.doubao.clone();
    let req_id_clone = request_id.clone();
    tauri::async_runtime::spawn(async move {
        run_vision_stream(
            app_clone,
            rt_clone,
            cfg,
            req_id_clone,
            action,
            target_lang,
            None,
            None,
        )
        .await;
    });

    Ok(request_id)
}

#[tauri::command]
fn rerun_vision_action(
    app: AppHandle,
    state: State<'_, AppState>,
    action: String,
    target_lang: Option<String>,
    followup: Option<String>,
    conversation_id: Option<String>,
) -> Result<String, String> {
    let data_url = state
        .doubao
        .last_vision
        .lock()
        .unwrap()
        .as_ref()
        .map(|v| v.data_url.clone())
        .ok_or_else(|| "没有可用的截图缓存，请重新按快捷键截图".to_string())?;

    let cfg = state.config.lock().unwrap().clone();
    let resolved_lang = target_lang
        .filter(|s| !s.trim().is_empty() && s != "auto")
        .unwrap_or_else(|| {
            if cfg.default_target_lang == "auto" {
                "zh".to_string()
            } else {
                cfg.default_target_lang.clone()
            }
        });
    let request_id = Uuid::new_v4().to_string();

    let open_payload = ResultOpenPayload {
        request_id: request_id.clone(),
        mode: "vision".to_string(),
        action: action.clone(),
        text: String::new(),
        target_lang: resolved_lang.clone(),
        editable: false,
        is_word: false,
        image_data_url: Some(data_url),
    };
    let _ = app.emit("result:open", open_payload);

    let app_clone = app.clone();
    let rt_clone = state.doubao.clone();
    let req_id_clone = request_id.clone();
    tauri::async_runtime::spawn(async move {
        run_vision_stream(
            app_clone,
            rt_clone,
            cfg,
            req_id_clone,
            action,
            resolved_lang,
            followup,
            conversation_id,
        )
        .await;
    });

    Ok(request_id)
}

#[tauri::command]
fn cancel_ai_stream(state: State<'_, AppState>) {
    state.doubao.cancel_current_stream();
}

#[tauri::command]
fn set_result_pinned(app: AppHandle, state: State<'_, AppState>, pinned: bool) {
    state.result_pinned.store(pinned, Ordering::SeqCst);
    let app_handle = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_handle.get_webview_window("result") {
            let _ = win.set_always_on_top(true);
        }
    });
}

#[tauri::command]
fn hide_toolbar_window(app: AppHandle) {
    windows::hide_toolbar(&app);
}

#[tauri::command]
fn hide_result_window(app: AppHandle, state: State<'_, AppState>) {
    state.doubao.cancel_current_stream();
    state.result_pinned.store(false, Ordering::SeqCst);
    windows::hide_result(&app);
}

#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(text).map_err(|e| e.to_string())
}

#[tauri::command]
fn replace_selection_text(
    app: AppHandle,
    state: State<'_, AppState>,
    text: String,
) -> Result<(), String> {
    state.doubao.cancel_current_stream();
    windows::hide_toolbar(&app);
    windows::hide_result(&app);
    paste_replacement(&text)
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
    windows::apply_theme_to_all_windows(&app, &pref);
    windows::open_settings_window(&app);
}

#[tauri::command]
fn get_platform_info() -> serde_json::Value {
    serde_json::json!({
        "os": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "accessibilityTrusted": has_accessibility_permission(),
        "version": env!("CARGO_PKG_VERSION")
    })
}

#[tauri::command]
fn get_latest_selection(state: State<'_, AppState>) -> Option<SelectionPayload> {
    state.last_selection.lock().unwrap().clone()
}

// ---------------------------------------------------------------------------
// Helper routines
// ---------------------------------------------------------------------------

fn open_capture_overlay(app: &AppHandle) -> Result<(), String> {
    windows::hide_toolbar(app);
    windows::hide_result(app);

    if let Some(existing) = app.get_webview_window("capture") {
        let _ = existing.destroy();
        std::thread::sleep(Duration::from_millis(60));
    }

    // Brief pause so floating toolbar/result windows disappear from the desktop screenshot
    std::thread::sleep(Duration::from_millis(70));

    let sess = capture_virtual_screen()?;
    let (ox, oy, w, h) = (sess.origin_x, sess.origin_y, sess.width, sess.height);
    *app.state::<AppState>().active_capture.lock().unwrap() = Some(sess);

    WebviewWindowBuilder::new(
        app,
        "capture",
        WebviewUrl::App("index.html?view=capture".into()),
    )
    .title("轻划 · 截图识图")
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(false)
    .shadow(false)
    .visible(false)
    .build()
    .map_err(|e| format!("无法打开截图遮罩窗: {}", e))?;

    // Safety fallback in case CaptureView img onLoad fires before IPC listener is ready
    let app_fb = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_millis(320)).await;
        if let Some(win) = app_fb.get_webview_window("capture") {
            if !win.is_visible().unwrap_or(false) {
                windows::position_capture_window(&app_fb, ox, oy, w, h);
            }
        }
    });

    Ok(())
}

fn present_toolbar_for_selection(app: &AppHandle, payload: SelectionPayload) {
    let state = app.state::<AppState>();
    let cfg = state.config.lock().unwrap().clone();
    *state.last_selection.lock().unwrap() = Some(payload.clone());

    windows::apply_theme_to_all_windows(app, &cfg.theme);

    let visible_count = cfg.enabled_actions.len().max(1);
    let width = (visible_count as f64 * 66.0 + 44.0).clamp(180.0, 520.0);
    let height = 46.0;

    let _ = app.emit("toolbar:selection", &payload);
    windows::position_near_cursor(app, "toolbar", payload.x, payload.y, width, height, true, false);
}

fn spawn_system_theme_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last_resolved = String::new();
        let mut interval = tokio::time::interval(Duration::from_secs(4));
        loop {
            interval.tick().await;
            let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
            let resolved = windows::resolve_effective_theme(&pref);
            if resolved != last_resolved {
                last_resolved = resolved.to_string();
                windows::apply_theme_to_all_windows(&app, &pref);
            }
        }
    });
}

fn register_manual_shortcut(app: &AppHandle, old: &str, next: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    if !old.trim().is_empty() {
        let _ = gs.unregister(old);
    }
    let trimmed = next.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let app_handle = app.clone();
    gs.on_shortcut(trimmed, move |_app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            let h = app_handle.clone();
            std::thread::spawn(move || {
                if let Some(payload) = capture_selection_now() {
                    present_toolbar_for_selection(&h, payload);
                }
            });
        }
    })
    .map_err(|e| format!("注册快捷键 {} 失败: {}", trimmed, e))
}

fn register_capture_shortcut(app: &AppHandle, old: &str, next: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    if !old.trim().is_empty() {
        let _ = gs.unregister(old);
    }
    let trimmed = next.trim();
    if trimmed.is_empty() {
        return Ok(());
    }
    let app_handle = app.clone();
    gs.on_shortcut(trimmed, move |_app, _shortcut, event| {
        if event.state() == ShortcutState::Pressed {
            let h = app_handle.clone();
            std::thread::spawn(move || {
                let _ = open_capture_overlay(&h);
            });
        }
    })
    .map_err(|e| format!("注册截图快捷键 {} 失败: {}", trimmed, e))
}

fn setup_tray(app: &AppHandle, initial_enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let toggle_item = CheckMenuItem::with_id(
        app,
        "toggle_enabled",
        "启用划词工具栏",
        true,
        initial_enabled,
        None::<&str>,
    )?;
    let capture_item = MenuItem::with_id(
        app,
        "capture_ocr",
        "截图识图 / OCR (Alt+S)",
        true,
        None::<&str>,
    )?;
    let login_item = MenuItem::with_id(app, "doubao_login", "扫码登录豆包账号", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "open_settings", "偏好设置", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出轻划 PickBar", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &toggle_item,
            &capture_item,
            &login_item,
            &settings_item,
            &sep,
            &quit_item,
        ],
    )?;

    *app.state::<AppState>().tray_enabled_item.lock().unwrap() = Some(toggle_item);

    let icon_bytes = include_bytes!("../icons/tray.png");
    let icon = Image::from_bytes(icon_bytes)?;

    TrayIconBuilder::with_id("pickbar-tray")
        .icon(icon)
        .tooltip("轻划 PickBar · 极简 AI 划词助手")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "toggle_enabled" => {
                let state = app.state::<AppState>();
                let mut cfg = state.config.lock().unwrap().clone();
                cfg.enabled = !cfg.enabled;
                let _ = save_config(app, &cfg);
                state.selection_ctrl.enabled.store(cfg.enabled, Ordering::SeqCst);
                if let Some(item) = state.tray_enabled_item.lock().unwrap().as_ref() {
                    let _ = item.set_checked(cfg.enabled);
                }
                if !cfg.enabled {
                    windows::hide_toolbar(app);
                }
                *state.config.lock().unwrap() = cfg.clone();
                let _ = app.emit("config:changed", &cfg);
            }
            "capture_ocr" => {
                let app_handle = app.clone();
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(120));
                    let _ = open_capture_overlay(&app_handle);
                });
            }
            "doubao_login" => {
                let app_handle = app.clone();
                let rt = app.state::<AppState>().doubao.clone();
                windows::open_settings_window(&app_handle);
                std::thread::spawn(move || {
                    let _ = open_login_window(&app_handle, rt, false, true);
                });
            }
            "open_settings" => {
                let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
                windows::apply_theme_to_all_windows(app, &pref);
                windows::open_settings_window(app);
            }
            "quit" => {
                quit_pickbar(app);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                let app = tray.app_handle();
                let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
                windows::apply_theme_to_all_windows(app, &pref);
                windows::open_settings_window(app);
            }
        })
        .build(app)?;

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
            windows::apply_theme_to_all_windows(app, &pref);
            windows::open_settings_window(app);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(
            tauri_plugin_autostart::MacosLauncher::LaunchAgent,
            None,
        ))
        .setup(|app| {
            let handle = app.handle().clone();
            let cfg = load_config(&handle);
            let session = load_doubao_session(&handle);
            let is_logged_in = session.is_logged_in();

            let doubao_rt = Arc::new(DoubaoRuntime::new(session));
            let selection_ctrl = Arc::new(SelectionControl::new(
                cfg.enabled,
                cfg.excluded_apps.clone(),
            ));

            app.manage(AppState {
                config: Mutex::new(cfg.clone()),
                doubao: doubao_rt.clone(),
                selection_ctrl: selection_ctrl.clone(),
                last_selection: Mutex::new(None),
                active_capture: Mutex::new(None),
                result_pinned: AtomicBool::new(false),
                is_quitting: AtomicBool::new(false),
                tray_enabled_item: Mutex::new(None),
            });

            // Hide settings to tray on X click, EXCEPT when the app is actually quitting!
            if let Some(settings_win) = app.get_webview_window("settings") {
                let w = settings_win.clone();
                let h = handle.clone();
                settings_win.on_window_event(move |ev| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
                        if !h.state::<AppState>().is_quitting.load(Ordering::SeqCst) {
                            api.prevent_close();
                            // Destroy any hidden inline QR login webview when user closes settings
                            if let Some(lw) = h.get_webview_window("doubao-login") {
                                if !lw.is_visible().unwrap_or(true) {
                                    cancel_login_window(&h, &h.state::<AppState>().doubao);
                                }
                            }
                            let _ = w.hide();
                        }
                    }
                });
            }

            if let Some(toolbar_win) = app.get_webview_window("toolbar") {
                windows::configure_no_activate_window(&toolbar_win);
            }

            // Apply true OS dark/light theme immediately to all windows & start watcher
            windows::apply_theme_to_all_windows(&handle, &cfg.theme);
            spawn_system_theme_watcher(handle.clone());

            // Setup tray icon & menu
            setup_tray(&handle, cfg.enabled)?;

            // Register fallback manual shortcut & screenshot OCR shortcut
            let _ = register_manual_shortcut(&handle, "", &cfg.shortcut);
            if cfg.capture_shortcut.trim() != cfg.shortcut.trim() {
                let _ = register_capture_shortcut(&handle, "", &cfg.capture_shortcut);
            }

            // Start idle watchdog for on-demand signing worker (auto-destroys after 90s idle)
            spawn_worker_idle_watchdog(handle.clone(), doubao_rt.clone());

            // Listen to internal events emitted via plugin:event|emit from temporary doubao-login / doubao-worker windows
            let h_meta = handle.clone();
            let rt_meta = doubao_rt.clone();
            handle.listen("doubao:internal-meta", move |ev| {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(ev.payload()) {
                    rt_meta.update_meta(
                        &h_meta,
                        v.get("deviceId").and_then(|x| x.as_str()).map(|s| s.to_string()),
                        v.get("webId").and_then(|x| x.as_str()).map(|s| s.to_string()),
                        v.get("fp").and_then(|x| x.as_str()).map(|s| s.to_string()),
                    );
                }
            });

            let rt_chunk = doubao_rt.clone();
            handle.listen("doubao:internal-worker-chunk", move |ev| {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(ev.payload()) {
                    if let Some(req_id) = v.get("requestId").and_then(|x| x.as_str()) {
                        rt_chunk.push_worker_chunk(
                            req_id,
                            WorkerChunkMsg {
                                event: v.get("event").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                data: v.get("data").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                                done: v.get("done").and_then(|x| x.as_bool()).unwrap_or(false),
                                error: v.get("error").and_then(|x| x.as_str()).map(|s| s.to_string()),
                                http_status: v.get("httpStatus").and_then(|x| x.as_u64()).map(|n| n as u16),
                            },
                        );
                    }
                }
            });

            // Start cross-platform global text selection listener
            let app_for_sel = handle.clone();
            start_listener(
                selection_ctrl,
                Arc::new(move |signal| {
                    if app_for_sel
                        .state::<AppState>()
                        .active_capture
                        .lock()
                        .unwrap()
                        .is_some()
                    {
                        return;
                    }
                    match signal {
                        SelectionSignal::Selected(payload) => {
                            present_toolbar_for_selection(&app_for_sel, payload);
                        }
                        SelectionSignal::OutsideClick => {
                            windows::hide_toolbar(&app_for_sel);
                            let st = app_for_sel.state::<AppState>();
                            if !st.result_pinned.load(Ordering::SeqCst) {
                                windows::hide_result(&app_for_sel);
                                st.doubao.cancel_current_stream();
                            }
                        }
                    }
                }),
            );

            // First-run onboarding: if Doubao isn't logged in and no OpenAI key configured, show Settings cleanly
            let has_openai_key = !cfg.openai.api_key.trim().is_empty();
            if !is_logged_in && !has_openai_key {
                windows::open_settings_window(&handle);
            }

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_config,
            get_effective_theme,
            update_config,
            quit_app,
            get_doubao_status,
            open_doubao_login,
            start_inline_doubao_qr,
            reveal_doubao_login,
            cancel_doubao_login,
            doubao_qr_update,
            open_doubao_captcha,
            logout_doubao_account,
            destroy_doubao_worker,
            test_doubao_connection,
            doubao_report_meta,
            doubao_worker_chunk,
            trigger_toolbar_action,
            synthesize_speech,
            start_screen_capture,
            get_capture_session,
            show_capture_window,
            cancel_screen_capture,
            submit_screen_capture,
            rerun_vision_action,
            cancel_ai_stream,
            set_result_pinned,
            hide_toolbar_window,
            hide_result_window,
            copy_text,
            replace_selection_text,
            open_settings,
            get_platform_info,
            get_latest_selection,
        ])
        .run(tauri::generate_context!())
        .expect("error while running PickBar");
}

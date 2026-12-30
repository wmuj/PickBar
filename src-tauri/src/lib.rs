mod autostart;
mod config;
mod diag;
mod doubao;
mod history;
mod prompts;
mod screenshot;
mod selection;
mod tts;
mod windows;

use config::{load_config, load_doubao_session, save_config, AppConfig, DoubaoStatus};
use diag::{is_newer_semver, DiagLog, UpdateCheckResult};
use doubao::{
    cancel_login_window, is_bilibili_translate_url, logout_doubao, open_captcha_window,
    open_login_window, probe_bilibili, probe_doubao, reveal_login_window, run_ai_stream,
    run_vision_stream, spawn_worker_idle_watchdog, CachedVisionImage, DoubaoRuntime, QrLoginEvent,
    WorkerChunkMsg,
};
use history::{HistoryItem, HistoryStore};
use prompts::resolve_target_language;
use screenshot::{capture_virtual_screen, crop_session_region, ScreenCaptureSession};
use selection::{
    capture_selection_now, has_accessibility_permission, paste_replacement, start_listener,
    stop_listener, SelectionControl, SelectionPayload, SelectionSignal,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Listener, Manager, State, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tts::synthesize_doubao_tts;
use uuid::Uuid;

pub struct AppState {
    pub config: Mutex<AppConfig>,
    pub doubao: Arc<DoubaoRuntime>,
    pub selection_ctrl: Arc<SelectionControl>,
    pub history: Arc<HistoryStore>,
    pub diag: Arc<DiagLog>,
    pub last_selection: Mutex<Option<SelectionPayload>>,
    pub active_capture: Mutex<Option<ScreenCaptureSession>>,
    pub result_pinned: AtomicBool,
    pub ignore_result_resize_until: Mutex<Option<std::time::Instant>>,
    pub last_result_logical_size: Mutex<(f64, f64)>,
    pub result_resize_gen: AtomicU64,
    pub is_quitting: AtomicBool,
    pub tray_enabled_item: Mutex<Option<CheckMenuItem<tauri::Wry>>>,
}

const RESULT_MIN_WIDTH: f64 = 360.0;
const RESULT_MAX_WIDTH: f64 = 1400.0;
const RESULT_MIN_HEIGHT: f64 = 220.0;
const RESULT_MAX_HEIGHT: f64 = 1000.0;

fn resolve_result_size(cfg: &AppConfig, default_w: f64, default_h: f64) -> (f64, f64) {
    let w = cfg
        .result_width
        .filter(|v| v.is_finite())
        .unwrap_or(default_w)
        .clamp(RESULT_MIN_WIDTH, RESULT_MAX_WIDTH);
    let h = cfg
        .result_height
        .filter(|v| v.is_finite())
        .unwrap_or(default_h)
        .clamp(RESULT_MIN_HEIGHT, RESULT_MAX_HEIGHT);
    (w, h)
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
    pub mode: Option<String>,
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
    pub pinned: bool,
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
    let real = autostart::is_enabled();
    let mut cfg = state.config.lock().unwrap();
    cfg.auto_launch = real;
    cfg.clone()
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
    mut next: AppConfig,
) -> Result<AppConfig, String> {
    let old = state.config.lock().unwrap().clone();
    next.result_width = old.result_width;
    next.result_height = old.result_height;
    next.tts_rate = tts::clamp_tts_rate(next.tts_rate);
    next.toolbar_offset = config::clamp_toolbar_offset(next.toolbar_offset);

    if old.auto_launch != next.auto_launch {
        let action = if next.auto_launch { "enable" } else { "disable" };
        let result = if next.auto_launch {
            autostart::enable()
        } else {
            autostart::disable()
        };
        match &result {
            Ok(()) => state.diag.push(&format!("autostart {} ok", action)),
            Err(err) => state
                .diag
                .push(&format!("autostart {} failed: {}", action, err)),
        }
        result?;
    }

    save_config(&app, &next)?;

    state.selection_ctrl.enabled.store(next.enabled, Ordering::SeqCst);
    *state.selection_ctrl.excluded_apps.lock().unwrap() = next.excluded_apps.clone();

    if let Some(item) = state.tray_enabled_item.lock().unwrap().as_ref() {
        let _ = item.set_checked(next.enabled);
    }

    if old.shortcut != next.shortcut {
        let _ = register_manual_shortcut(&app, &old.shortcut, &next.shortcut);
    }

    if old.capture_shortcut != next.capture_shortcut {
        let _ = register_capture_shortcut(&app, &old.capture_shortcut, &next.capture_shortcut);
    }

    if old.input_shortcut != next.input_shortcut {
        let _ = register_input_shortcut(&app, &old.input_shortcut, &next.input_shortcut);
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
async fn test_bilibili_connection(
    state: State<'_, AppState>,
    model: Option<String>,
) -> Result<String, String> {
    let target_model = model
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| state.config.lock().unwrap().bilibili_model.clone());
    probe_bilibili(state.doubao.clone(), &target_model).await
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
    let (target_w, target_h) = resolve_result_size(&cfg, 460.0, if is_word { 320.0 } else { 360.0 });

    let already_visible = app
        .get_webview_window("result")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    if !already_visible {
        windows::position_near_cursor(
            &app,
            "result",
            cx,
            cy,
            target_w,
            target_h,
            config::DEFAULT_TOOLBAR_OFFSET as f64,
            false,
            true,
        );
    }

    let open_payload = ResultOpenPayload {
        request_id: request_id.clone(),
        mode: req.mode.unwrap_or_else(|| "text".to_string()),
        action: req.action.clone(),
        text: req.text.clone(),
        target_lang: target_lang.clone(),
        editable,
        is_word,
        image_data_url: None,
        pinned: state.result_pinned.load(Ordering::SeqCst),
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
async fn synthesize_speech(
    state: State<'_, AppState>,
    text: String,
    rate: Option<i32>,
) -> Result<String, String> {
    let session = state.doubao.session.lock().unwrap().clone();
    let (voice_pref, configured_rate) = {
        let cfg = state.config.lock().unwrap();
        (cfg.tts_voice.clone(), cfg.tts_rate)
    };
    let effective_rate = rate.unwrap_or(configured_rate);
    synthesize_doubao_tts(
        &session,
        &state.doubao.tts_cache,
        &text,
        &voice_pref,
        effective_rate,
    )
    .await
}

/// macOS shows the menu bar of the *frontmost* application. A borderless
/// fullscreen capture window would activate PickBar, replacing the current
/// app's menu bar with PickBar's own while the captured screenshot still
/// contains the previous menu bar — which reads as a duplicated "second row".
/// As an accessory app PickBar never owns the menu bar, so the desktop keeps
/// its original appearance (keeping the active app's menu bar) and no masking strip
/// is needed. Set once at startup: toggling the policy on every OCR invocation
/// makes macOS re-activate another application and visibly reshuffles windows
/// on secondary displays.
#[cfg(target_os = "macos")]
fn configure_activation_policy(app: &AppHandle) {
    let _ = app.set_activation_policy(tauri::ActivationPolicy::Accessory);
}

#[cfg(not(target_os = "macos"))]
fn configure_activation_policy(_app: &AppHandle) {}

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
    // macOS: the overlay window is already on screen at alpha 0 (see
    // windows::position_capture_window); flip it opaque now that the webview
    // has painted the real screenshot frame.
    #[cfg(target_os = "macos")]
    {
        let _ = &state;
        windows::reveal_capture_window(&app);
    }
    #[cfg(not(target_os = "macos"))]
    {
        let bounds = state
            .active_capture
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| (s.origin_x, s.origin_y, s.width, s.height, s.scale, s.menu_inset));
        if let Some((ox, oy, w, h, scale, mi)) = bounds {
            windows::position_capture_window(&app, ox, oy, w, h, scale, mi);
        }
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

    let (target_w, target_h) = resolve_result_size(&cfg, 480.0, 420.0);
    windows::position_near_cursor(
        &app,
        "result",
        anchor_x,
        anchor_y,
        target_w,
        target_h,
        config::DEFAULT_TOOLBAR_OFFSET as f64,
        false,
        true,
    );

    let open_payload = ResultOpenPayload {
        request_id: request_id.clone(),
        mode: "vision".to_string(),
        action: action.clone(),
        text: String::new(),
        target_lang: target_lang.clone(),
        editable: false,
        is_word: false,
        image_data_url: Some(cropped.data_url),
        pinned: state.result_pinned.load(Ordering::SeqCst),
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
        pinned: state.result_pinned.load(Ordering::SeqCst),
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
fn set_result_pinned(app: AppHandle, pinned: bool) -> bool {
    set_result_pinned_state(&app, pinned);
    if pinned {
        let app_handle = app.clone();
        let _ = app.run_on_main_thread(move || {
            if let Some(win) = app_handle.get_webview_window("result") {
                let _ = win.set_always_on_top(true);
            }
        });
    }
    pinned
}

#[tauri::command]
fn hide_toolbar_window(app: AppHandle) {
    windows::hide_toolbar(&app);
}

/// The toolbar frontend reports where its drag grip currently sits so the
/// macOS native drag monitor knows which clicks should start a window drag.
#[tauri::command]
fn set_toolbar_drag_region(x: f64, y: f64, width: f64, height: f64) {
    windows::set_toolbar_drag_region(x, y, width, height);
}

#[tauri::command]
fn hide_result_window(app: AppHandle) {
    hide_result_and_unpin(&app, true);
}

#[tauri::command]
fn copy_text(text: String) -> Result<(), String> {
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(text).map_err(|e| e.to_string())
}

#[tauri::command]
fn replace_selection_text(app: AppHandle, text: String) -> Result<(), String> {
    windows::hide_toolbar(&app);
    hide_result_and_unpin(&app, true);
    paste_replacement(&text)
}

#[tauri::command]
fn open_settings(app: AppHandle) {
    let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
    windows::apply_theme_to_all_windows(&app, &pref);
    windows::open_settings_window(&app, &pref);
}

#[tauri::command]
fn open_quick_input(app: AppHandle) {
    open_quick_input_window(&app);
}

#[tauri::command]
fn list_history(
    state: State<'_, AppState>,
    query: Option<String>,
    starred_only: Option<bool>,
    limit: Option<usize>,
) -> Vec<HistoryItem> {
    state
        .history
        .list(query.as_deref(), starred_only.unwrap_or(false), limit.unwrap_or(100))
}

#[tauri::command]
fn toggle_history_star(app: AppHandle, state: State<'_, AppState>, id: String) -> Option<bool> {
    state.history.toggle_star(&app, &id)
}

#[tauri::command]
fn delete_history_item(app: AppHandle, state: State<'_, AppState>, id: String) {
    state.history.delete(&app, &id);
}

#[tauri::command]
fn clear_history(app: AppHandle, state: State<'_, AppState>, include_starred: Option<bool>) {
    state.history.clear(&app, include_starred.unwrap_or(false));
}

#[tauri::command]
fn export_history(
    state: State<'_, AppState>,
    format: String,
    starred_only: Option<bool>,
) -> Result<String, String> {
    let exported = state
        .history
        .export_formatted(&format, starred_only.unwrap_or(false));
    if exported.trim().is_empty() {
        return Err("暂无可导出的历史或生词记录".to_string());
    }
    let mut cb = arboard::Clipboard::new().map_err(|e| e.to_string())?;
    cb.set_text(exported.clone()).map_err(|e| e.to_string())?;
    Ok(exported)
}

#[tauri::command]
fn get_diagnostic_report(app: AppHandle, state: State<'_, AppState>) -> String {
    let cfg = state.config.lock().unwrap().clone();
    let status = state.doubao.status(&app);
    let (total, starred) = state.history.counts();
    state.diag.build_report(&cfg, &status, total, starred)
}

#[tauri::command]
async fn check_for_updates(
    state: State<'_, AppState>,
    repo: Option<String>,
) -> Result<UpdateCheckResult, String> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let slug = repo
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "wmuj/PickBar".to_string());
    let url = format!("https://api.github.com/repos/{}/releases/latest", slug);
    let resp = state
        .doubao
        .http
        .get(&url)
        .header("User-Agent", format!("PickBar/{}", current))
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("网络检查失败（可稍后重试）：{}", e))?;

    if resp.status().as_u16() == 404 {
        return Ok(UpdateCheckResult {
            current_version: current.clone(),
            latest_version: current,
            has_update: false,
            release_url: format!("https://github.com/{}/releases", slug),
            notes: "当前为最新本地构建版（仓库尚未发布公开 Release）。".to_string(),
        });
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub Releases 返回 HTTP {}", resp.status()));
    }

    let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
    let tag = v
        .get("tag_name")
        .and_then(|x| x.as_str())
        .unwrap_or(&current)
        .to_string();
    let html_url = v
        .get("html_url")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let notes = v
        .get("body")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .chars()
        .take(240)
        .collect::<String>();

    let has_update = is_newer_semver(&current, &tag);
    Ok(UpdateCheckResult {
        current_version: current,
        latest_version: tag,
        has_update,
        release_url: html_url,
        notes,
    })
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

fn set_result_pinned_state(app: &AppHandle, pinned: bool) {
    app.state::<AppState>()
        .result_pinned
        .store(pinned, Ordering::SeqCst);
    let _ = app.emit("result:pinned", pinned);
}

fn hide_result_and_unpin(app: &AppHandle, cancel_stream: bool) {
    if cancel_stream {
        app.state::<AppState>().doubao.cancel_current_stream();
    }
    set_result_pinned_state(app, false);
    windows::hide_result(app);
}

fn reconcile_autostart_at_startup(app: &AppHandle, cfg: &mut AppConfig) {
    let status = autostart::status();
    let state = app.state::<AppState>();
    match status {
        autostart::AutostartStatus::Enabled => {
            if !cfg.auto_launch {
                cfg.auto_launch = true;
                state.diag.push("autostart: OS enabled; synced autoLaunch=true");
                *state.config.lock().unwrap() = cfg.clone();
                let _ = save_config(app, cfg);
            }
        }
        autostart::AutostartStatus::Missing | autostart::AutostartStatus::StalePath => {
            if cfg.auto_launch {
                if cfg!(debug_assertions) {
                    // Never rewrite the real Run key / LaunchAgent from a dev build;
                    // otherwise `pnpm tauri dev` would repoint an installed release's
                    // autostart to target/debug/pickbar.exe. Manual toggling still works.
                    state.diag.push(&format!(
                        "autostart: debug build skips auto-repair ({})",
                        status
                    ));
                } else {
                    match autostart::enable() {
                        Ok(()) => state.diag.push(&format!(
                            "autostart: repaired {} entry for current exe",
                            status
                        )),
                        Err(err) => {
                            state
                                .diag
                                .push(&format!("autostart: repair failed ({}): {}", status, err));
                            cfg.auto_launch = false;
                            *state.config.lock().unwrap() = cfg.clone();
                            let _ = save_config(app, cfg);
                        }
                    }
                }
            }
        }
        autostart::AutostartStatus::DisabledBySystem => {
            state
                .diag
                .push("autostart: disabled by system (StartupApproved); keeping disabled");
            if cfg.auto_launch {
                cfg.auto_launch = false;
                *state.config.lock().unwrap() = cfg.clone();
                let _ = save_config(app, cfg);
            }
        }
        autostart::AutostartStatus::Unsupported => {}
    }
}

fn open_quick_input_window(app: &AppHandle) {
    windows::hide_toolbar(app);
    let state = app.state::<AppState>();
    let cfg = state.config.lock().unwrap().clone();
    windows::apply_theme_to_all_windows(app, &cfg.theme);

    let target_lang = if cfg.default_target_lang == "auto" {
        "zh".to_string()
    } else {
        cfg.default_target_lang.clone()
    };

    let (target_w, target_h) = resolve_result_size(&cfg, 500.0, 440.0);
    windows::position_center_active_monitor(app, "result", target_w, target_h);

    let open_payload = ResultOpenPayload {
        request_id: Uuid::new_v4().to_string(),
        mode: "input".to_string(),
        action: "translate".to_string(),
        text: String::new(),
        target_lang,
        editable: false,
        is_word: false,
        image_data_url: None,
        pinned: state.result_pinned.load(Ordering::SeqCst),
    };
    let _ = app.emit("result:open", open_payload);
}

fn open_capture_overlay(app: &AppHandle) -> Result<(), String> {
    crate::selection::debug_log("open_capture_overlay enter");
    windows::hide_toolbar(app);
    hide_result_and_unpin(app, true);

    if let Some(existing) = app.get_webview_window("capture") {
        let _ = existing.destroy();
        std::thread::sleep(Duration::from_millis(45));
    }

    // Brief pause so floating toolbar/result windows disappear from the desktop screenshot
    #[cfg(target_os = "macos")]
    std::thread::sleep(Duration::from_millis(140));
    #[cfg(not(target_os = "macos"))]
    std::thread::sleep(Duration::from_millis(55));

    let t0 = std::time::Instant::now();
    let sess = capture_virtual_screen().map_err(|e| {
        crate::selection::debug_log(&format!("capture_virtual_screen FAILED: {}", e));
        e
    })?;
    crate::selection::debug_log(&format!(
        "capture_virtual_screen OK {}x{} scale={}",
        sess.width, sess.height, sess.scale
    ));
    let capture_ms = t0.elapsed().as_millis();
    let (ox, oy, w, h, scale, mi) = (
        sess.origin_x,
        sess.origin_y,
        sess.width,
        sess.height,
        sess.scale,
        sess.menu_inset,
    );
    let capture_preview_url = sess.preview_url.clone();
    app.state::<AppState>()
        .diag
        .push(&format!("screen_capture {}x{} in {}ms", w, h, capture_ms));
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
    .map_err(|e| {
        let msg = format!("无法打开截图遮罩窗: {}", e);
        crate::selection::debug_log(&format!("capture window build FAILED: {}", msg));
        msg
    })?;
    crate::selection::debug_log("capture window built");

    // macOS: order the overlay front right away at alpha 0 so WKWebView starts
    // rendering the screenshot while still invisible. CaptureView calls
    // show_capture_window once the first real frame is painted; that flips the
    // window opaque in one step, so no blank/white/black frame is ever shown.
    #[cfg(target_os = "macos")]
    windows::position_capture_window(app, ox, oy, w, h, scale, mi);

    // Safety fallback in case the webview never reports a painted frame.
    let app_fb = app.clone();
    tauri::async_runtime::spawn(async move {
        #[cfg(target_os = "macos")]
        {
            tokio::time::sleep(Duration::from_millis(1500)).await;
            let same_session = app_fb
                .state::<AppState>()
                .active_capture
                .lock()
                .map(|g| {
                    g.as_ref()
                        .map(|s| s.preview_url == capture_preview_url)
                        .unwrap_or(false)
                })
                .unwrap_or(false);
            if same_session && app_fb.get_webview_window("capture").is_some() {
                windows::reveal_capture_window(&app_fb);
            }
        }
        #[cfg(not(target_os = "macos"))]
        {
            let _ = &capture_preview_url;
            tokio::time::sleep(Duration::from_millis(260)).await;
            if let Some(win) = app_fb.get_webview_window("capture") {
                if !win.is_visible().unwrap_or(false) {
                    windows::position_capture_window(&app_fb, ox, oy, w, h, scale, mi);
                }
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
    // Reserve 20pt on the left for the drag grip (18pt handle + 2pt pill gap)
    // and keep 56pt height / 560pt max width so neither rounded edges nor the
    // first/last action button get clipped on macOS or Windows.
    let width = (visible_count as f64 * 66.0 + 44.0 + 20.0).clamp(180.0, 560.0);
    let height = 56.0;

    let _ = app.emit("toolbar:selection", &payload);
    let toolbar_gap = config::clamp_toolbar_offset(cfg.toolbar_offset) as f64;
    windows::position_near_cursor(
        app,
        "toolbar",
        payload.x,
        payload.y,
        width,
        height,
        toolbar_gap,
        true,
        false,
    );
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
            crate::selection::debug_log("capture shortcut pressed");
            let h = app_handle.clone();
            std::thread::spawn(move || {
                if let Err(e) = open_capture_overlay(&h) {
                    crate::selection::debug_log(&format!("open_capture_overlay FAILED: {}", e));
                }
            });
        }
    })
    .map_err(|e| format!("注册截图快捷键 {} 失败: {}", trimmed, e))
}

fn register_input_shortcut(app: &AppHandle, old: &str, next: &str) -> Result<(), String> {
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
            open_quick_input_window(&app_handle);
        }
    })
    .map_err(|e| format!("注册独立查词快捷键 {} 失败: {}", trimmed, e))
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
    let input_item = MenuItem::with_id(
        app,
        "quick_input",
        "独立输入查词 / 翻译 (Alt+Q)",
        true,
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
    let settings_item = MenuItem::with_id(app, "open_settings", "偏好设置与生词本", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出轻划 PickBar", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &toggle_item,
            &input_item,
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
            "quick_input" => {
                open_quick_input_window(app);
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
                let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
                let rt = app.state::<AppState>().doubao.clone();
                windows::open_settings_window(&app_handle, &pref);
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(200));
                    let _ = open_login_window(&app_handle, rt, false, true);
                });
            }
            "open_settings" => {
                let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
                windows::apply_theme_to_all_windows(app, &pref);
                windows::open_settings_window(app, &pref);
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
                windows::open_settings_window(app, &pref);
            }
        })
        .build(app)?;

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .register_uri_scheme_protocol("pickbarcap", |ctx, _req| {
            let app = ctx.app_handle();
            let (bytes, mime) = app
                .state::<AppState>()
                .active_capture
                .lock()
                .unwrap()
                .as_ref()
                .map(|s| (s.preview_bytes.clone(), s.preview_mime))
                .unwrap_or_else(|| (Vec::new(), "application/octet-stream"));
            tauri::http::Response::builder()
                .status(if bytes.is_empty() { 404 } else { 200 })
                .header("Content-Type", mime)
                .header("Access-Control-Allow-Origin", "*")
                .header("Cache-Control", "no-store")
                .body(bytes)
                .unwrap()
        })
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let pref = app.state::<AppState>().config.lock().unwrap().theme.clone();
            windows::apply_theme_to_all_windows(app, &pref);
            windows::open_settings_window(app, &pref);
        }))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .setup(|app| {
            let handle = app.handle().clone();
            configure_activation_policy(&handle);
            let mut cfg = load_config(&handle);
            let session = load_doubao_session(&handle);
            let is_logged_in = session.is_logged_in();

            let doubao_rt = Arc::new(DoubaoRuntime::new(session));
            let selection_ctrl = Arc::new(SelectionControl::new(
                cfg.enabled,
                cfg.excluded_apps.clone(),
            ));
            let history_store = Arc::new(HistoryStore::load(&handle));
            let diag_log = Arc::new(DiagLog::new());

            app.manage(AppState {
                config: Mutex::new(cfg.clone()),
                doubao: doubao_rt.clone(),
                selection_ctrl: selection_ctrl.clone(),
                history: history_store,
                diag: diag_log,
                last_selection: Mutex::new(None),
                active_capture: Mutex::new(None),
                result_pinned: AtomicBool::new(false),
                ignore_result_resize_until: Mutex::new(None),
                last_result_logical_size: Mutex::new((
                    cfg.result_width.unwrap_or(460.0),
                    cfg.result_height.unwrap_or(340.0),
                )),
                result_resize_gen: AtomicU64::new(0),
                is_quitting: AtomicBool::new(false),
                tray_enabled_item: Mutex::new(None),
            });

            reconcile_autostart_at_startup(&handle, &mut cfg);

            if let Some(toolbar_win) = app.get_webview_window("toolbar") {
                windows::configure_no_activate_window(&toolbar_win);
                windows::install_toolbar_drag_monitor(&toolbar_win);
            }

            if let Some(result_win) = app.get_webview_window("result") {
                let h_res = handle.clone();
                let win_ref = result_win.clone();
                result_win.on_window_event(move |ev| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
                        let quitting = h_res
                            .state::<AppState>()
                            .is_quitting
                            .load(Ordering::SeqCst);
                        if !quitting {
                            api.prevent_close();
                            hide_result_and_unpin(&h_res, true);
                        }
                        return;
                    }
                    if let tauri::WindowEvent::Resized(phys) = ev {
                        let st = h_res.state::<AppState>();
                        let suppressed = st
                            .ignore_result_resize_until
                            .lock()
                            .unwrap()
                            .map(|until| std::time::Instant::now() < until)
                            .unwrap_or(false);
                        if suppressed {
                            return;
                        }
                        if !win_ref.is_visible().unwrap_or(false) {
                            return;
                        }
                        let scale = win_ref.scale_factor().unwrap_or(1.0);
                        if !scale.is_finite() || scale <= 0.0 {
                            return;
                        }
                        let raw_w = (phys.width as f64 / scale).round();
                        let raw_h = (phys.height as f64 / scale).round();
                        if raw_w < 300.0 || raw_h < 180.0 {
                            return;
                        }
                        let w = raw_w.clamp(RESULT_MIN_WIDTH, RESULT_MAX_WIDTH);
                        let h = raw_h.clamp(RESULT_MIN_HEIGHT, RESULT_MAX_HEIGHT);
                        {
                            let mut last = st.last_result_logical_size.lock().unwrap();
                            if (w - last.0).abs() <= 1.0 && (h - last.1).abs() <= 1.0 {
                                return;
                            }
                            *last = (w, h);
                        }
                        let gen = st.result_resize_gen.fetch_add(1, Ordering::SeqCst) + 1;
                        let h_save = h_res.clone();
                        tauri::async_runtime::spawn(async move {
                            tokio::time::sleep(Duration::from_millis(240)).await;
                            let st = h_save.state::<AppState>();
                            if st.result_resize_gen.load(Ordering::SeqCst) != gen {
                                return;
                            }
                            let snapshot = {
                                let mut cfg = st.config.lock().unwrap();
                                if cfg.result_width == Some(w) && cfg.result_height == Some(h) {
                                    return;
                                }
                                cfg.result_width = Some(w);
                                cfg.result_height = Some(h);
                                cfg.clone()
                            };
                            if save_config(&h_save, &snapshot).is_ok() {
                                let _ = h_save.emit("config:changed", &snapshot);
                            }
                        });
                    }
                });
            }

            // Apply true OS dark/light theme immediately to all windows & start watcher
            windows::apply_theme_to_all_windows(&handle, &cfg.theme);
            spawn_system_theme_watcher(handle.clone());

            // Setup tray icon & menu
            setup_tray(&handle, cfg.enabled)?;

            // Register fallback manual shortcut, screenshot OCR shortcut & standalone quick input shortcut
            let _ = register_manual_shortcut(&handle, "", &cfg.shortcut);
            if cfg.capture_shortcut.trim() != cfg.shortcut.trim() {
                let _ = register_capture_shortcut(&handle, "", &cfg.capture_shortcut);
            }
            if cfg.input_shortcut.trim() != cfg.shortcut.trim()
                && cfg.input_shortcut.trim() != cfg.capture_shortcut.trim()
            {
                let _ = register_input_shortcut(&handle, "", &cfg.input_shortcut);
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
                    // Escape must bypass the "capture overlay active" guard below,
                    // otherwise the signal that cancels the overlay is dropped by
                    // the overlay itself.
                    if matches!(signal, SelectionSignal::Escape) {
                        let app_esc = app_for_sel.clone();
                        let _ = app_for_sel.run_on_main_thread(move || {
                            *app_esc.state::<AppState>().active_capture.lock().unwrap() = None;
                            if let Some(w) = app_esc.get_webview_window("capture") {
                                let _ = w.destroy();
                            }
                        });
                        return;
                    }
                    if app_for_sel
                        .state::<AppState>()
                        .active_capture
                        .lock()
                        .unwrap()
                        .is_some()
                    {
                        crate::selection::debug_log("signal dropped: capture overlay active");
                        return;
                    }
                    match signal {
                        SelectionSignal::Selected(payload) => {
                            crate::selection::debug_log("show toolbar for selection");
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
                        SelectionSignal::Escape => {}
                    }
                }),
            );

            // First-run onboarding: lazily open Settings only when the selected backend isn't ready yet
            let backend_ready = match cfg.backend {
                config::BackendKind::Bilibili => true,
                config::BackendKind::Doubao => is_logged_in,
                config::BackendKind::OpenAiCompatible => {
                    !cfg.openai.api_key.trim().is_empty()
                        || cfg.openai.base_url.contains("127.0.0.1")
                        || cfg.openai.base_url.contains("localhost")
                        || is_bilibili_translate_url(&cfg.openai.base_url)
                }
            };
            if !backend_ready {
                windows::open_settings_window(&handle, &cfg.theme);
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
            test_bilibili_connection,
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
            open_quick_input,
            list_history,
            toggle_history_star,
            delete_history_item,
            clear_history,
            export_history,
            get_diagnostic_report,
            check_for_updates,
            cancel_ai_stream,
            set_result_pinned,
            hide_toolbar_window,
            set_toolbar_drag_region,
            hide_result_window,
            copy_text,
            replace_selection_text,
            open_settings,
            get_platform_info,
            get_latest_selection,
        ])
        .build(tauri::generate_context!())
        .expect("error while building PickBar")
        .run(|app, event| {
            // Because Settings genuinely destroys on close to free RAM, prevent accidental app exit unless user clicked Quit.
            if let tauri::RunEvent::ExitRequested { api, .. } = event {
                if !app.state::<AppState>().is_quitting.load(Ordering::SeqCst) {
                    api.prevent_exit();
                }
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_and_clamps_result_window_size() {
        let mut cfg = AppConfig::default();
        assert_eq!(resolve_result_size(&cfg, 460.0, 320.0), (460.0, 320.0));

        cfg.result_width = Some(640.0);
        cfg.result_height = Some(520.0);
        assert_eq!(resolve_result_size(&cfg, 460.0, 320.0), (640.0, 520.0));

        cfg.result_width = Some(100.0);
        cfg.result_height = Some(9999.0);
        assert_eq!(
            resolve_result_size(&cfg, 460.0, 320.0),
            (RESULT_MIN_WIDTH, RESULT_MAX_HEIGHT)
        );

        cfg.result_width = Some(f64::NAN);
        cfg.result_height = Some(f64::INFINITY);
        assert_eq!(resolve_result_size(&cfg, 500.0, 440.0), (500.0, 440.0));
    }
}

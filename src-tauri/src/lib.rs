mod config;
mod doubao;
mod prompts;
mod selection;
mod windows;

use config::{load_config, load_doubao_session, save_config, AppConfig, DoubaoStatus};
use doubao::{
    logout_doubao, open_captcha_window, open_login_window, probe_doubao, run_ai_stream,
    spawn_worker_idle_watchdog, DoubaoRuntime, WorkerChunkMsg,
};
use prompts::resolve_target_language;
use selection::{
    capture_selection_now, has_accessibility_permission, paste_replacement, start_listener,
    SelectionControl, SelectionPayload, SelectionSignal,
};
use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_autostart::ManagerExt;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use uuid::Uuid;

pub struct AppState {
    pub config: Mutex<AppConfig>,
    pub doubao: Arc<DoubaoRuntime>,
    pub selection_ctrl: Arc<SelectionControl>,
    pub last_selection: Mutex<Option<SelectionPayload>>,
    pub result_pinned: AtomicBool,
    pub tray_enabled_item: Mutex<Option<CheckMenuItem<tauri::Wry>>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunActionRequest {
    pub action: String,
    pub text: String,
    pub target_lang: Option<String>,
    pub followup: Option<String>,
    pub editable: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ResultOpenPayload {
    pub request_id: String,
    pub action: String,
    pub text: String,
    pub target_lang: String,
    pub editable: bool,
    pub is_word: bool,
}

// ---------------------------------------------------------------------------
// Tauri IPC Commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_config(state: State<'_, AppState>) -> AppConfig {
    state.config.lock().unwrap().clone()
}

#[tauri::command]
fn update_config(app: AppHandle, state: State<'_, AppState>, next: AppConfig) -> Result<AppConfig, String> {
    let old = state.config.lock().unwrap().clone();
    save_config(&app, &next)?;

    state.selection_ctrl.enabled.store(next.enabled, Ordering::SeqCst);
    *state.selection_ctrl.excluded_apps.lock().unwrap() = next.excluded_apps.clone();

    if let Some(item) = state.tray_enabled_item.lock().unwrap().as_ref() {
        let _ = item.set_checked(next.enabled);
    }

    // Sync autostart when toggled
    if old.auto_launch != next.auto_launch {
        let autolaunch = app.autolaunch();
        if next.auto_launch {
            let _ = autolaunch.enable();
        } else {
            let _ = autolaunch.disable();
        }
    }

    // Re-register global shortcut when modified
    if old.shortcut != next.shortcut {
        let _ = register_manual_shortcut(&app, &old.shortcut, &next.shortcut);
    }

    *state.config.lock().unwrap() = next.clone();
    let _ = app.emit("config:changed", &next);
    Ok(next)
}

#[tauri::command]
fn get_doubao_status(app: AppHandle, state: State<'_, AppState>) -> DoubaoStatus {
    state.doubao.status(&app)
}

#[tauri::command]
fn open_doubao_login(app: AppHandle, state: State<'_, AppState>, force_fresh: Option<bool>) -> Result<(), String> {
    open_login_window(&app, state.doubao.clone(), force_fresh.unwrap_or(false))
}

#[tauri::command]
fn open_doubao_captcha(app: AppHandle, state: State<'_, AppState>) -> Result<(), String> {
    open_captcha_window(&app, state.doubao.clone())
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

    // Position and show the compact Result popover near the selection cursor
    if let Some(result_win) = app.get_webview_window("result") {
        let (cx, cy) = state
            .last_selection
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| (s.x, s.y))
            .unwrap_or((640, 360));
        let target_h = if is_word { 320.0 } else { 360.0 };
        if !result_win.is_visible().unwrap_or(false) {
            windows::position_near_cursor(&app, &result_win, cx, cy, 460.0, target_h, false);
        }
        let _ = result_win.show();
        let _ = result_win.set_focus();
    }

    let open_payload = ResultOpenPayload {
        request_id: request_id.clone(),
        action: req.action.clone(),
        text: req.text.clone(),
        target_lang: target_lang.clone(),
        editable,
        is_word,
    };
    let _ = app.emit("result:open", open_payload);

    let app_clone = app.clone();
    let rt_clone = state.doubao.clone();
    let req_id_clone = request_id.clone();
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
    if let Some(win) = app.get_webview_window("result") {
        let _ = win.set_always_on_top(true);
    }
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
fn replace_selection_text(app: AppHandle, state: State<'_, AppState>, text: String) -> Result<(), String> {
    state.doubao.cancel_current_stream();
    windows::hide_toolbar(&app);
    windows::hide_result(&app);
    paste_replacement(&text)
}

#[tauri::command]
fn open_settings(app: AppHandle) {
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

fn present_toolbar_for_selection(app: &AppHandle, payload: SelectionPayload) {
    let state = app.state::<AppState>();
    let cfg = state.config.lock().unwrap().clone();
    *state.last_selection.lock().unwrap() = Some(payload.clone());

    let visible_count = cfg.enabled_actions.len().max(1);
    // Compact single-row pill width sized neatly to enabled actions
    let width = (visible_count as f64 * 66.0 + 44.0).clamp(180.0, 440.0);
    let height = 46.0;

    let _ = app.emit("toolbar:selection", &payload);
    if let Some(toolbar) = app.get_webview_window("toolbar") {
        windows::position_near_cursor(app, &toolbar, payload.x, payload.y, width, height, true);
    }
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

fn setup_tray(app: &AppHandle, initial_enabled: bool) -> Result<(), Box<dyn std::error::Error>> {
    let toggle_item = CheckMenuItem::with_id(
        app,
        "toggle_enabled",
        "启用划词工具栏",
        true,
        initial_enabled,
        None::<&str>,
    )?;
    let login_item = MenuItem::with_id(app, "doubao_login", "扫码登录豆包账号", true, None::<&str>)?;
    let settings_item = MenuItem::with_id(app, "open_settings", "偏好设置", true, None::<&str>)?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出轻划 PickBar", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[&toggle_item, &login_item, &settings_item, &sep, &quit_item],
    )?;

    *app.state::<AppState>().tray_enabled_item.lock().unwrap() = Some(toggle_item);

    let icon_bytes = include_bytes!("../icons/tray.png");
    let icon = Image::from_bytes(icon_bytes)?;

    TrayIconBuilder::new()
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
            "doubao_login" => {
                let state = app.state::<AppState>();
                let _ = open_login_window(app, state.doubao.clone(), false);
            }
            "open_settings" => {
                windows::open_settings_window(app);
            }
            "quit" => {
                let state = app.state::<AppState>();
                state.doubao.destroy_worker_window(app);
                app.exit(0);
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
                windows::open_settings_window(tray.app_handle());
            }
        })
        .build(app)?;

    Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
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
                result_pinned: AtomicBool::new(false),
                tray_enabled_item: Mutex::new(None),
            });

            // Keep settings window alive in tray when user clicks X
            if let Some(settings_win) = app.get_webview_window("settings") {
                let w = settings_win.clone();
                settings_win.on_window_event(move |ev| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = ev {
                        api.prevent_close();
                        let _ = w.hide();
                    }
                });
            }

            // Configure toolbar as non-activating overlay on Windows
            if let Some(toolbar_win) = app.get_webview_window("toolbar") {
                windows::configure_no_activate_window(&toolbar_win);
            }

            // Setup tray icon & menu
            setup_tray(&handle, cfg.enabled)?;

            // Register fallback manual shortcut
            let _ = register_manual_shortcut(&handle, "", &cfg.shortcut);

            // Start idle watchdog for on-demand signing worker (auto-destroys after 90s idle)
            spawn_worker_idle_watchdog(handle.clone(), doubao_rt);

            // Start cross-platform global text selection listener
            let app_for_sel = handle.clone();
            start_listener(
                selection_ctrl,
                Arc::new(move |signal| match signal {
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
            update_config,
            get_doubao_status,
            open_doubao_login,
            open_doubao_captcha,
            logout_doubao_account,
            destroy_doubao_worker,
            test_doubao_connection,
            doubao_report_meta,
            doubao_worker_chunk,
            trigger_toolbar_action,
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

pub mod brain_supervisor;
pub mod driver;
pub mod keyring_store;
pub mod protocol;
pub mod safety_client;
pub mod ws_client;

use base64::Engine;
use brain_supervisor::{run_brain_cli_json_with_store, BrainLaunchConfig, BrainSupervisor};
use driver::create_platform_driver;
use keyring_store::{scrub_secrets, OsKeyringStore, SecretStore};
use protocol::{
    ExecutionMode, PerceptionScope, SessionSetConfigPayload, StopReason, VoiceState,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tauri::menu::{MenuBuilder, MenuItemBuilder};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};
use ws_client::{spawn_ws_client, AppStateSnapshot, EventSink, OpenfallCore};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LogicalRect {
    pub x: f64,
    pub y: f64,
    #[serde(alias = "width")]
    pub w: f64,
    #[serde(alias = "height")]
    pub h: f64,
}

impl LogicalRect {
    pub fn contains(&self, px: f64, py: f64) -> bool {
        px >= self.x && px <= self.x + self.w && py >= self.y && py <= self.y + self.h
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PermissionStatus {
    pub accessibility: bool,
    pub screen_recording: bool,
    pub mic: bool,
    pub os: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OnnxModelInfo {
    pub key: String,
    #[serde(default)]
    pub repo_id: String,
    #[serde(default)]
    pub revision: String,
    #[serde(default)]
    pub installed: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RoutineSummary {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_key: Option<String>,
    #[serde(default)]
    pub step_count: usize,
    #[serde(default)]
    pub steps: Vec<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppNote {
    pub app_key: String,
    #[serde(default)]
    pub notes: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct DesktopNonSecretPrefs {
    onboarding_completed: bool,
    drive_opt_in: bool,
    tts_enabled: bool,
    live_mode: bool,
    provider: Option<String>,
    model: Option<String>,
    decide_model: Option<String>,
    stt_backend: Option<String>,
    perception_scope: Option<PerceptionScope>,
}

fn prefs_path() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)?;
    Some(home.join(".openfall").join("desktop_prefs.json"))
}

fn load_non_secret_prefs() -> DesktopNonSecretPrefs {
    let Some(path) = prefs_path() else {
        return DesktopNonSecretPrefs::default();
    };
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_non_secret_prefs(state: &AppStateSnapshot) {
    let Some(path) = prefs_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    // Strictly non-secret preferences only; API keys live exclusively in OS keyring.
    let prefs = DesktopNonSecretPrefs {
        onboarding_completed: state.onboarding_completed,
        drive_opt_in: state.drive_opt_in,
        tts_enabled: state.tts_enabled,
        live_mode: state.live_mode,
        provider: Some(state.provider.clone()),
        model: Some(state.model.clone()),
        decide_model: Some(state.decide_model.clone()),
        stt_backend: Some(state.stt_backend.clone()),
        perception_scope: Some(state.perception_scope),
    };
    if let Ok(json) = serde_json::to_string_pretty(&prefs) {
        let _ = std::fs::write(path, json);
    }
}

struct TauriEventSink {
    app: AppHandle,
}

impl EventSink for TauriEventSink {
    fn emit_json(&self, event_name: &str, payload: Value) {
        let _ = self.app.emit(event_name, payload);
    }
}

pub struct ManagedApp {
    pub core: Arc<OpenfallCore>,
    pub secrets: Arc<dyn SecretStore>,
    pub supervisor: Arc<BrainSupervisor>,
    pub confirm_pill_bounds: Mutex<Option<LogicalRect>>,
    pub overlay_ignoring_cursor: AtomicBool,
    pub ptt_active: AtomicBool,
    pub ptt_latched: AtomicBool,
    pub ptt_press_at: Mutex<Option<std::time::Instant>>,
}

fn handle_ptt_press(app: &AppHandle, managed: &ManagedApp) {
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.show();
    }
    if !managed.ptt_active.load(Ordering::SeqCst) {
        *managed.ptt_press_at.lock().unwrap() = Some(std::time::Instant::now());
        managed.ptt_latched.store(false, Ordering::SeqCst);
        managed.ptt_active.store(true, Ordering::SeqCst);
        let _ = managed.core.set_voice_state(VoiceState::PttStart);
    } else {
        managed.ptt_latched.store(false, Ordering::SeqCst);
        managed.ptt_active.store(false, Ordering::SeqCst);
        *managed.ptt_press_at.lock().unwrap() = None;
        let _ = managed.core.set_voice_state(VoiceState::PttStop);
    }
}

fn handle_ptt_release(managed: &ManagedApp) {
    if !managed.ptt_active.load(Ordering::SeqCst) {
        return;
    }
    let elapsed_ms = managed
        .ptt_press_at
        .lock()
        .unwrap()
        .map(|t| t.elapsed().as_millis())
        .unwrap_or(u128::MAX);
    if !managed.ptt_latched.load(Ordering::SeqCst) && elapsed_ms >= 260 {
        managed.ptt_latched.store(false, Ordering::SeqCst);
        managed.ptt_active.store(false, Ordering::SeqCst);
        *managed.ptt_press_at.lock().unwrap() = None;
        let _ = managed.core.set_voice_state(VoiceState::PttStop);
    } else if elapsed_ms < 260 {
        // Quick tap latches PTT on until the next Ctrl+Space press or HUD Stop click.
        managed.ptt_latched.store(true, Ordering::SeqCst);
    }
}

impl ManagedApp {
    fn refresh_configured_secrets(&self) {
        if let Ok(keys) = self.secrets.list_configured_keys() {
            self.core.state.lock().unwrap().configured_secrets = keys;
            self.core.emit_state_sync();
        }
    }
}

#[tauri::command]
fn get_state(state: State<'_, Arc<ManagedApp>>) -> AppStateSnapshot {
    state.core.state.lock().unwrap().clone()
}

#[tauri::command]
fn set_mode(
    state: State<'_, Arc<ManagedApp>>,
    mode: ExecutionMode,
    drive_opt_in: Option<bool>,
) -> Result<(), String> {
    state.core.set_mode(mode, drive_opt_in)?;
    let snap = state.core.state.lock().unwrap().clone();
    save_non_secret_prefs(&snap);
    Ok(())
}

#[tauri::command]
fn send_user_text(
    state: State<'_, Arc<ManagedApp>>,
    text: String,
    task_id: Option<String>,
) -> Result<(), String> {
    state.core.send_user_text(text, task_id)
}

#[tauri::command]
fn set_voice_state(managed: State<'_, Arc<ManagedApp>>, state: VoiceState) -> Result<(), String> {
    match state {
        VoiceState::PttStart | VoiceState::LiveStart => {
            managed.ptt_active.store(true, Ordering::SeqCst);
            managed.ptt_latched.store(true, Ordering::SeqCst);
            *managed.ptt_press_at.lock().unwrap() = Some(std::time::Instant::now());
        }
        VoiceState::PttStop | VoiceState::LiveStop => {
            managed.ptt_active.store(false, Ordering::SeqCst);
            managed.ptt_latched.store(false, Ordering::SeqCst);
            *managed.ptt_press_at.lock().unwrap() = None;
        }
        _ => {}
    }
    managed.core.set_voice_state(state)
}

#[tauri::command]
fn send_audio_chunk(
    state: State<'_, Arc<ManagedApp>>,
    pcm_b64: String,
    rms: f64,
    seq: u32,
) -> Result<(), String> {
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(pcm_b64.as_bytes())
        .map_err(|e| format!("invalid base64 audio chunk: {e}"))?;
    state.core.send_audio_chunk(&bytes, rms, seq)
}

#[tauri::command]
fn respond_confirm(
    state: State<'_, Arc<ManagedApp>>,
    confirm_id: String,
    approved: bool,
    reason: Option<String>,
) -> Result<(), String> {
    state.core.respond_confirm(confirm_id, approved, reason)
}

#[tauri::command]
fn trigger_stop(
    state: State<'_, Arc<ManagedApp>>,
    reason: StopReason,
    emergency: bool,
) -> Result<(), String> {
    state.ptt_active.store(false, Ordering::SeqCst);
    state.ptt_latched.store(false, Ordering::SeqCst);
    *state.ptt_press_at.lock().unwrap() = None;
    state.core.trigger_stop(reason, emergency)
}

#[allow(clippy::too_many_arguments)]
#[tauri::command]
fn set_config(
    state: State<'_, Arc<ManagedApp>>,
    provider: Option<String>,
    model: Option<String>,
    decide_model: Option<String>,
    stt_backend: Option<String>,
    tts_enabled: Option<bool>,
    perception_scope: Option<PerceptionScope>,
    live_mode: Option<bool>,
    drive_opt_in: Option<bool>,
) -> Result<(), String> {
    let cfg = SessionSetConfigPayload {
        provider,
        model,
        decide_model,
        stt_backend,
        tts_enabled,
        perception_scope,
    };
    state.core.set_config(cfg, live_mode, drive_opt_in)?;
    let snap = state.core.state.lock().unwrap().clone();
    save_non_secret_prefs(&snap);
    Ok(())
}

#[tauri::command]
fn save_secret(
    state: State<'_, Arc<ManagedApp>>,
    key_name: String,
    value: String,
) -> Result<(), String> {
    state
        .secrets
        .set_secret(&key_name, &value)
        .map_err(|e| scrub_secrets(&e.to_string()))?;
    state.refresh_configured_secrets();
    if std::env::var("OPENFALL_NO_SPAWN_BRAIN").as_deref() != Ok("1") {
        let _ = state.supervisor.restart(state.secrets.as_ref());
    }
    Ok(())
}

#[tauri::command]
fn delete_secret(state: State<'_, Arc<ManagedApp>>, key_name: String) -> Result<(), String> {
    state
        .secrets
        .delete_secret(&key_name)
        .map_err(|e| scrub_secrets(&e.to_string()))?;
    state.refresh_configured_secrets();
    if std::env::var("OPENFALL_NO_SPAWN_BRAIN").as_deref() != Ok("1") {
        let _ = state.supervisor.restart(state.secrets.as_ref());
    }
    Ok(())
}

#[tauri::command]
fn list_secrets(state: State<'_, Arc<ManagedApp>>) -> Result<Vec<String>, String> {
    state
        .secrets
        .list_configured_keys()
        .map_err(|e| scrub_secrets(&e.to_string()))
}

#[tauri::command]
fn list_running_apps(
    state: State<'_, Arc<ManagedApp>>,
) -> Result<Vec<driver::PrivateTarget>, String> {
    state.core.list_running_apps()
}

#[tauri::command]
fn select_private_target(
    state: State<'_, Arc<ManagedApp>>,
    target: Option<driver::PrivateTarget>,
) -> Result<(), String> {
    state.core.select_private_target(target)
}

#[tauri::command]
fn set_confirm_pill_bounds(
    app: AppHandle,
    state: State<'_, Arc<ManagedApp>>,
    bounds: Option<LogicalRect>,
) -> Result<(), String> {
    let is_none = bounds.is_none();
    *state.confirm_pill_bounds.lock().unwrap() = bounds;
    if is_none {
        if let Some(overlay) = app.get_webview_window("overlay") {
            let _ = overlay.set_ignore_cursor_events(true);
            state.overlay_ignoring_cursor.store(true, Ordering::SeqCst);
        }
    }
    Ok(())
}

fn parse_onnx_list(val: Value) -> Result<Vec<OnnxModelInfo>, String> {
    if val.is_array() {
        serde_json::from_value(val).map_err(|e| e.to_string())
    } else if let Some(arr) = val.get("models").cloned() {
        serde_json::from_value(arr).map_err(|e| e.to_string())
    } else {
        Err("unexpected onnx list JSON structure".to_string())
    }
}

#[tauri::command]
async fn list_onnx_models(state: State<'_, Arc<ManagedApp>>) -> Result<Vec<OnnxModelInfo>, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(&["onnx", "list", "--json"], Some(secrets.as_ref()))
            .map_err(|e| e.to_string())?;
        parse_onnx_list(val)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn download_onnx_model(
    state: State<'_, Arc<ManagedApp>>,
    model_key: String,
) -> Result<OnnxModelInfo, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(
            &["onnx", "download", &model_key, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        serde_json::from_value(val).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn remove_onnx_model(
    state: State<'_, Arc<ManagedApp>>,
    model_key: String,
) -> Result<OnnxModelInfo, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(
            &["onnx", "remove", &model_key, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        serde_json::from_value(val).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

fn parse_routine_list(val: Value) -> Result<Vec<RoutineSummary>, String> {
    if val.is_array() {
        serde_json::from_value(val).map_err(|e| e.to_string())
    } else if let Some(arr) = val.get("routines").cloned() {
        serde_json::from_value(arr).map_err(|e| e.to_string())
    } else {
        Err("unexpected routines list JSON structure".to_string())
    }
}

#[tauri::command]
async fn list_routines(state: State<'_, Arc<ManagedApp>>) -> Result<Vec<RoutineSummary>, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val =
            run_brain_cli_json_with_store(&["routines", "list", "--json"], Some(secrets.as_ref()))
                .map_err(|e| e.to_string())?;
        parse_routine_list(val)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn save_routine(
    state: State<'_, Arc<ManagedApp>>,
    routine: Value,
) -> Result<RoutineSummary, String> {
    let secrets = Arc::clone(&state.secrets);
    let json_str = serde_json::to_string(&routine).map_err(|e| e.to_string())?;
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(
            &["routines", "save", "--data", &json_str, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        serde_json::from_value(val).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn delete_routine(state: State<'_, Arc<ManagedApp>>, name: String) -> Result<(), String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        run_brain_cli_json_with_store(
            &["routines", "delete", &name, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn run_routine(state: State<'_, Arc<ManagedApp>>, name: String) -> Result<(), String> {
    state
        .core
        .send_user_text(format!("run {}", name.trim()), None)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalModelsDiscovery {
    pub ollama: Vec<String>,
    pub lmstudio: Vec<String>,
}

#[tauri::command]
async fn list_routine_proposals(
    state: State<'_, Arc<ManagedApp>>,
) -> Result<Vec<RoutineSummary>, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(
            &["routines", "proposals", "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        parse_routine_list(val)
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn dismiss_routine_proposal(
    state: State<'_, Arc<ManagedApp>>,
    name: String,
) -> Result<(), String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        run_brain_cli_json_with_store(
            &["routines", "dismiss-proposal", "--name", &name, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn discover_local_models(
    state: State<'_, Arc<ManagedApp>>,
) -> Result<LocalModelsDiscovery, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(&["models", "discover"], Some(secrets.as_ref()))
            .map_err(|e| e.to_string())?;
        serde_json::from_value(val).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn get_app_notes(
    state: State<'_, Arc<ManagedApp>>,
    app_key: String,
) -> Result<AppNote, String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        let val = run_brain_cli_json_with_store(
            &["routines", "notes-get", &app_key, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        serde_json::from_value(val).map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
async fn set_app_notes(
    state: State<'_, Arc<ManagedApp>>,
    app_key: String,
    notes: String,
) -> Result<(), String> {
    let secrets = Arc::clone(&state.secrets);
    tokio::task::spawn_blocking(move || {
        run_brain_cli_json_with_store(
            &["routines", "notes-set", &app_key, "--notes", &notes, "--json"],
            Some(secrets.as_ref()),
        )
        .map_err(|e| e.to_string())?;
        Ok(())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn check_permissions() -> PermissionStatus {
    #[cfg(target_os = "macos")]
    {
        PermissionStatus {
            accessibility: driver::macos::ax::is_accessibility_trusted(),
            screen_recording: driver::macos::capture::has_screen_capture_permission(),
            mic: true,
            os: "macos".to_string(),
        }
    }
    #[cfg(not(target_os = "macos"))]
    {
        PermissionStatus {
            accessibility: true,
            screen_recording: true,
            mic: true,
            os: std::env::consts::OS.to_string(),
        }
    }
}

#[tauri::command]
fn complete_onboarding(app: AppHandle, state: State<'_, Arc<ManagedApp>>) -> Result<(), String> {
    {
        let mut st = state.core.state.lock().unwrap();
        st.onboarding_completed = true;
        save_non_secret_prefs(&st);
    }
    state.core.emit_state_sync();
    if let Some(win) = app.get_webview_window("onboarding") {
        let _ = win.hide();
    }
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.show();
    }
    Ok(())
}

#[tauri::command]
fn open_window(app: AppHandle, label: String) -> Result<(), String> {
    if !matches!(label.as_str(), "hud" | "overlay" | "onboarding" | "settings") {
        return Err(format!("unknown window label: {label}"));
    }
    let win = app
        .get_webview_window(&label)
        .ok_or_else(|| format!("window {label} not found"))?;
    win.show().map_err(|e| e.to_string())?;
    if label != "overlay" {
        let _ = win.set_focus();
    }
    Ok(())
}



fn setup_tray(app: &AppHandle, managed: Arc<ManagedApp>) -> tauri::Result<()> {
    let mode_dry = MenuItemBuilder::with_id("mode_dry_run", "Mode: Dry-run").build(app)?;
    let mode_bg = MenuItemBuilder::with_id("mode_background", "Mode: Background").build(app)?;
    let mode_drive = MenuItemBuilder::with_id("mode_drive", "Mode: Drive").build(app)?;
    let mode_guide = MenuItemBuilder::with_id("mode_guide", "Mode: Guide").build(app)?;
    let toggle_hud = MenuItemBuilder::with_id("toggle_hud", "Show / Hide Openfall").build(app)?;
    let open_settings = MenuItemBuilder::with_id("open_settings", "Settings...").build(app)?;
    let open_onboarding =
        MenuItemBuilder::with_id("open_onboarding", "Setup Wizard...").build(app)?;
    let stop_now = MenuItemBuilder::with_id("emergency_stop", "Emergency Stop").build(app)?;
    let quit_item = MenuItemBuilder::with_id("quit", "Quit Openfall").build(app)?;

    let menu = MenuBuilder::new(app)
        .items(&[
            &mode_dry,
            &mode_bg,
            &mode_drive,
            &mode_guide,
            &toggle_hud,
            &open_settings,
            &open_onboarding,
            &stop_now,
            &quit_item,
        ])
        .build()?;

    let mut builder = TrayIconBuilder::new()
        .menu(&menu)
        .tooltip("Openfall")
        .on_menu_event(move |app_handle, event| {
            let id = event.id().as_ref();
            match id {
                "mode_dry_run" => {
                    let _ = managed.core.set_mode(ExecutionMode::DryRun, None);
                }
                "mode_background" => {
                    let _ = managed.core.set_mode(ExecutionMode::Background, None);
                }
                "mode_drive" => {
                    if let Err(e) = managed.core.set_mode(ExecutionMode::Drive, None) {
                        managed.core.emit_error("drive_not_opted_in", &e, false);
                    }
                }
                "mode_guide" => {
                    let _ = managed.core.set_mode(ExecutionMode::Guide, None);
                }
                "toggle_hud" => {
                    if let Some(hud) = app_handle.get_webview_window("hud") {
                        if hud.is_visible().unwrap_or(true) {
                            let _ = hud.hide();
                        } else {
                            let _ = hud.show();
                            let _ = hud.set_focus();
                        }
                    }
                }
                "open_settings" => {
                    if let Some(w) = app_handle.get_webview_window("settings") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
                "open_onboarding" => {
                    if let Some(w) = app_handle.get_webview_window("onboarding") {
                        let _ = w.show();
                        let _ = w.set_focus();
                    }
                }
                "emergency_stop" => {
                    let _ = managed.core.trigger_stop(StopReason::HudStop, true);
                }
                "quit" => {
                    managed.supervisor.stop();
                    app_handle.exit(0);
                }
                _ => {}
            }
        });

    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder.build(app)?;
    Ok(())
}

fn spawn_overlay_clickthrough_watcher(app: AppHandle, managed: Arc<ManagedApp>) {
    std::thread::Builder::new()
        .name("openfall-overlay-hit-test".to_string())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(25));
            let bounds_opt = managed.confirm_pill_bounds.lock().unwrap().clone();
            let Some(overlay) = app.get_webview_window("overlay") else {
                continue;
            };
            let should_ignore = if let Some(rect) = bounds_opt {
                if let Ok(phys_pos) = overlay.cursor_position() {
                    let scale = overlay.scale_factor().unwrap_or(1.0);
                    let lx = phys_pos.x / scale;
                    let ly = phys_pos.y / scale;
                    !rect.contains(lx, ly)
                } else {
                    true
                }
            } else {
                true
            };

            let prev = managed.overlay_ignoring_cursor.load(Ordering::SeqCst);
            if should_ignore != prev {
                if overlay.set_ignore_cursor_events(should_ignore).is_ok() {
                    managed
                        .overlay_ignoring_cursor
                        .store(should_ignore, Ordering::SeqCst);
                }
            }
        })
        .ok();
}

fn start_native_hooks(app: AppHandle, managed: Arc<ManagedApp>) {
    #[cfg(target_os = "windows")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        driver::windows::input::start_passive_hooks(tx);
        let m = Arc::clone(&managed);
        let app_win = app.clone();
        std::thread::Builder::new()
            .name("openfall-win-hook-dispatch".to_string())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    match ev {
                        driver::windows::input::WindowsHookEvent::EscPressed => {
                            let _ = m.core.sink.emit_json(
                                "openfall://guide_clear",
                                serde_json::json!({ "reason": "single_esc" }),
                            );
                        }
                        driver::windows::input::WindowsHookEvent::DoubleEscEmergency => {
                            m.ptt_active.store(false, Ordering::SeqCst);
                            m.ptt_latched.store(false, Ordering::SeqCst);
                            *m.ptt_press_at.lock().unwrap() = None;
                            let _ = m.core.trigger_stop(StopReason::DoubleEsc, true);
                        }
                        driver::windows::input::WindowsHookEvent::HumanTakeover => {
                            let _ = m.core.trigger_stop(StopReason::HumanTakeover, false);
                        }
                        driver::windows::input::WindowsHookEvent::CtrlSpaceDown => {
                            handle_ptt_press(&app_win, &m);
                        }
                        driver::windows::input::WindowsHookEvent::CtrlSpaceUp => {
                            handle_ptt_release(&m);
                        }
                    }
                }
            })
            .ok();
    }

    #[cfg(target_os = "macos")]
    {
        let (tx, rx) = std::sync::mpsc::channel();
        driver::macos::input::start_passive_event_tap(tx);
        let m = Arc::clone(&managed);
        let app_mac = app.clone();
        std::thread::Builder::new()
            .name("openfall-macos-hook-dispatch".to_string())
            .spawn(move || {
                while let Ok(ev) = rx.recv() {
                    match ev {
                        driver::macos::input::MacosHookEvent::EscPressed => {
                            let _ = m.core.sink.emit_json(
                                "openfall://guide_clear",
                                serde_json::json!({ "reason": "single_esc" }),
                            );
                        }
                        driver::macos::input::MacosHookEvent::DoubleEscEmergency => {
                            m.ptt_active.store(false, Ordering::SeqCst);
                            m.ptt_latched.store(false, Ordering::SeqCst);
                            *m.ptt_press_at.lock().unwrap() = None;
                            let _ = m.core.trigger_stop(StopReason::DoubleEsc, true);
                        }
                        driver::macos::input::MacosHookEvent::HumanTakeover => {
                            let _ = m.core.trigger_stop(StopReason::HumanTakeover, false);
                        }
                        driver::macos::input::MacosHookEvent::CtrlSpaceDown => {
                            handle_ptt_press(&app_mac, &m);
                        }
                        driver::macos::input::MacosHookEvent::CtrlSpaceUp => {
                            handle_ptt_release(&m);
                        }
                    }
                }
            })
            .ok();
    }

    let _ = (&app, &managed);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let ptt_shortcut = Shortcut::new(Some(Modifiers::CONTROL), Code::Space);
    let mode_toggle_shortcut = if cfg!(target_os = "macos") {
        Shortcut::new(Some(Modifiers::SUPER), Code::KeyD)
    } else {
        Shortcut::new(Some(Modifiers::CONTROL), Code::KeyD)
    };

    let builder = tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    let Some(managed) = app.try_state::<Arc<ManagedApp>>() else {
                        return;
                    };
                    if shortcut == &ptt_shortcut {
                        match event.state() {
                            ShortcutState::Pressed => handle_ptt_press(app, &managed),
                            ShortcutState::Released => handle_ptt_release(&managed),
                        }
                    } else if shortcut == &mode_toggle_shortcut
                        && event.state() == ShortcutState::Pressed
                    {
                        let switched_to_text = {
                            let mut st = managed.core.state.lock().unwrap();
                            st.voice_input_mode = if st.voice_input_mode == "voice" {
                                "text".to_string()
                            } else {
                                "voice".to_string()
                            };
                            st.voice_input_mode == "text"
                        };
                        if let Some(hud) = app.get_webview_window("hud") {
                            let _ = hud.show();
                            if switched_to_text {
                                let _ = hud.set_focus();
                            }
                        }
                        managed.core.emit_state_sync();
                    }
                })
                .build(),
        )
        .setup(move |app| {
            let handle = app.handle().clone();
            let sink: Arc<dyn EventSink> = Arc::new(TauriEventSink {
                app: handle.clone(),
            });
            let drv = create_platform_driver();
            let core = Arc::new(OpenfallCore::new(drv, sink));
            let secrets: Arc<dyn SecretStore> = Arc::new(OsKeyringStore::new());

            let prefs = load_non_secret_prefs();
            {
                let mut st = core.state.lock().unwrap();
                st.onboarding_completed = prefs.onboarding_completed;
                st.drive_opt_in = prefs.drive_opt_in;
                st.tts_enabled = prefs.tts_enabled;
                st.live_mode = prefs.live_mode;
                if let Some(p) = prefs.provider {
                    st.privacy_label = format!("Screen -> {p}");
                    st.provider = p;
                }
                if let Some(m) = prefs.model {
                    st.model = m;
                }
                if let Some(dm) = prefs.decide_model {
                    st.decide_model = dm;
                }
                if let Some(stt) = prefs.stt_backend {
                    st.stt_backend = stt;
                }
                if let Some(scope) = prefs.perception_scope {
                    st.perception_scope = scope;
                }
                if let Ok(keys) = secrets.list_configured_keys() {
                    st.configured_secrets = keys;
                }
            }
            core.safety.lock().unwrap().set_drive_opt_in(prefs.drive_opt_in);

            let supervisor = Arc::new(
                BrainSupervisor::new(BrainLaunchConfig::default())
                    .expect("valid loopback brain config"),
            );
            *core.session_token.lock().unwrap() = Some(supervisor.session_token().to_string());

            if std::env::var("OPENFALL_NO_SPAWN_BRAIN").as_deref() != Ok("1") {
                if let Err(e) = supervisor.start(secrets.as_ref()) {
                    core.emit_error("brain_spawn", &e.to_string(), false);
                }
            }

            let ws_url = supervisor.ws_url();
            let core_ws = Arc::clone(&core);
            tauri::async_runtime::spawn(async move {
                spawn_ws_client(core_ws, ws_url);
            });

            let managed = Arc::new(ManagedApp {
                core: Arc::clone(&core),
                secrets,
                supervisor: Arc::clone(&supervisor),
                confirm_pill_bounds: Mutex::new(None),
                overlay_ignoring_cursor: AtomicBool::new(true),
                ptt_active: AtomicBool::new(false),
                ptt_latched: AtomicBool::new(false),
                ptt_press_at: Mutex::new(None),
            });

            if let Some(overlay) = handle.get_webview_window("overlay") {
                let _ = overlay.set_ignore_cursor_events(true);
            }
            if let Some(panel) = handle.get_webview_window("hud") {
                if let (Ok(Some(monitor)), Ok(size)) =
                    (panel.primary_monitor(), panel.outer_size())
                {
                    let area = monitor.work_area();
                    let margin = (16.0 * monitor.scale_factor()).round() as i32;
                    let x = area.position.x + (area.size.width as i32 - size.width as i32 - margin).max(0);
                    let y = area.position.y + margin;
                    let _ = panel.set_position(tauri::PhysicalPosition::new(x, y));
                }
                if prefs.onboarding_completed {
                    let _ = panel.show();
                }
            }
            if !prefs.onboarding_completed {
                if let Some(ob) = handle.get_webview_window("onboarding") {
                    let _ = ob.show();
                }
            }

            let _ = setup_tray(&handle, Arc::clone(&managed));
            spawn_overlay_clickthrough_watcher(handle.clone(), Arc::clone(&managed));
            start_native_hooks(handle.clone(), Arc::clone(&managed));

            // On Windows/macOS, native low-level hooks capture Ctrl+Space key-down/key-up reliably.
            // Registering Ctrl+Space via RegisterHotKey as well causes immediate Released events on Windows.
            #[cfg(not(any(target_os = "windows", target_os = "macos")))]
            let _ = handle.global_shortcut().register(ptt_shortcut);
            let _ = handle.global_shortcut().register(mode_toggle_shortcut);

            // Background perception + confirmation expiry loop
            let core_bg = Arc::clone(&core);
            tauri::async_runtime::spawn(async move {
                let mut tick = tokio::time::interval(Duration::from_millis(500));
                loop {
                    tick.tick().await;
                    let expired = core_bg.safety.lock().unwrap().prune_expired();
                    if !expired.is_empty() {
                        {
                            let mut st = core_bg.state.lock().unwrap();
                            if let Some(active_cid) = st.active_confirm_id.as_deref() {
                                if expired.iter().any(|c| c == active_cid) {
                                    st.active_confirm_id = None;
                                }
                            }
                        }
                        for cid in expired {
                            let _ = core_bg.send_envelope(
                                protocol::MessageType::SafetyConfirmResponse,
                                &protocol::SafetyConfirmResponsePayload {
                                    confirm_id: cid,
                                    approved: false,
                                    reason: Some(
                                        "confirmation timed out (30s fail-closed)".into(),
                                    ),
                                },
                            );
                        }
                        core_bg.emit_state_sync();
                    }
                    let connected = core_bg.state.lock().unwrap().connected;
                    if connected {
                        let c = Arc::clone(&core_bg);
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = c.capture_and_send_perception();
                        })
                        .await;
                    }
                }
            });

            app.manage(managed);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_mode,
            send_user_text,
            set_voice_state,
            send_audio_chunk,
            respond_confirm,
            trigger_stop,
            set_config,
            save_secret,
            delete_secret,
            list_secrets,
            list_running_apps,
            select_private_target,
            set_confirm_pill_bounds,
            list_onnx_models,
            download_onnx_model,
            remove_onnx_model,
            list_routines,
            save_routine,
            delete_routine,
            run_routine,
            list_routine_proposals,
            dismiss_routine_proposal,
            discover_local_models,
            get_app_notes,
            set_app_notes,
            check_permissions,
            complete_onboarding,
            open_window,
        ])
        .build(tauri::generate_context!())
        .expect("error building Openfall Tauri application");

    builder.run(|app_handle, event| {
        if let tauri::RunEvent::Exit = event {
            if let Some(managed) = app_handle.try_state::<Arc<ManagedApp>>() {
                let _ = managed.core.driver.release_all_held_keys();
                managed.supervisor.stop();
            }
        }
    });
}

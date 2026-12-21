pub mod brain_supervisor;
pub mod agent;
pub mod model_provider;
pub mod native_storage;
pub mod native_speech;
pub mod preferences;
pub mod voice_endpoint;
pub mod local_model;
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
use preferences::{DesktopPreferences, PreferencePatch, DEFAULT_SHORTCUT};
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
    #[serde(default)]
    custom_endpoint: Option<String>,
    model: Option<String>,
    decide_model: Option<String>,
    stt_backend: Option<String>,
    perception_scope: Option<PerceptionScope>,
    #[serde(default)]
    preferences: DesktopPreferences,
}

fn prefs_path() -> Option<PathBuf> {
    if let Some(home) = std::env::var_os("OPENFALL_HOME") {
        return Some(PathBuf::from(home).join("desktop_prefs.json"));
    }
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
        custom_endpoint: state.custom_endpoint.clone(),
        model: Some(state.model.clone()),
        decide_model: Some(state.decide_model.clone()),
        stt_backend: Some(state.stt_backend.clone()),
        perception_scope: Some(state.perception_scope),
        preferences: state.preferences.clone(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&prefs) {
        let temporary = path.with_extension(format!("{}.tmp", uuid::Uuid::new_v4()));
        if std::fs::write(&temporary, json).and_then(|_| std::fs::rename(&temporary, &path)).is_err() {
            let _ = std::fs::remove_file(temporary);
        }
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
    pub native: Option<Arc<agent::NativeAgent>>,
    pub secrets: Arc<dyn SecretStore>,
    pub supervisor: Arc<BrainSupervisor>,
    pub confirm_pill_bounds: Mutex<Option<LogicalRect>>,
    pub overlay_ignoring_cursor: AtomicBool,
    pub ptt_active: AtomicBool,
    pub ptt_latched: AtomicBool,
    pub ptt_press_at: Mutex<Option<std::time::Instant>>,
    preferences_lock: tokio::sync::Mutex<()>,
    voice_endpoint: Mutex<voice_endpoint::VoiceEndpoint>,
}

fn default_ptt_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::CONTROL), Code::Space)
}

fn uses_default_ptt(managed: &ManagedApp) -> bool {
    managed.core.state.lock().unwrap().preferences.shortcut.parse::<Shortcut>().ok() == Some(default_ptt_shortcut())
}

fn text_shortcut() -> Shortcut {
    Shortcut::new(Some(if cfg!(target_os = "macos") { Modifiers::SUPER } else { Modifiers::CONTROL }), Code::KeyD)
}

fn validate_shortcut(value: &str) -> Result<Shortcut, String> {
    let shortcut: Shortcut = value.parse().map_err(|_| "Press a valid key combination, such as Ctrl+Shift+O.".to_string())?;
    if !shortcut.mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER) {
        return Err("Include Ctrl, Alt or Command in the shortcut.".into());
    }
    if shortcut == text_shortcut() || shortcut.key == Code::Escape {
        return Err("That shortcut is reserved for Openfall's text or stop controls.".into());
    }
    Ok(shortcut)
}

fn uses_plugin_shortcut(shortcut: Shortcut) -> bool {
    !cfg!(any(target_os = "windows", target_os = "macos")) || shortcut != default_ptt_shortcut()
}

fn maybe_listen_on_open(managed: &ManagedApp) {
    let should_listen = {
        let state = managed.core.state.lock().unwrap();
        state.onboarding_completed && state.preferences.voice_enabled && state.preferences.listen_on_open
            && !state.ptt_active && state.status_state == "idle"
    };
    if should_listen && !managed.ptt_active.swap(true, Ordering::SeqCst) {
        managed.ptt_latched.store(true, Ordering::SeqCst);
        *managed.ptt_press_at.lock().unwrap() = Some(std::time::Instant::now());
        if let Err(error) = managed.voice_state(VoiceState::PttStart) {
            managed.ptt_active.store(false, Ordering::SeqCst);
            managed.core.emit_error("voice_start", &error, false);
        }
    }
}

fn handle_ptt_press(app: &AppHandle, managed: &ManagedApp) {
    let setup_focused = app.get_webview_window("onboarding")
        .is_some_and(|window| window.is_focused().unwrap_or(false));
    if !managed.core.state.lock().unwrap().onboarding_completed || setup_focused {
        let _ = app.emit("openfall://shortcut_test", true);
        return;
    }
    if let Some(hud) = app.get_webview_window("hud") {
        let _ = hud.show();
        if !managed.core.state.lock().unwrap().preferences.voice_enabled {
            let _ = hud.set_focus();
            return;
        }
    }
    if !managed.ptt_active.load(Ordering::SeqCst) {
        *managed.ptt_press_at.lock().unwrap() = Some(std::time::Instant::now());
        managed.ptt_latched.store(false, Ordering::SeqCst);
        managed.ptt_active.store(true, Ordering::SeqCst);
        let _ = managed.voice_state(VoiceState::PttStart);
    } else {
        managed.ptt_latched.store(false, Ordering::SeqCst);
        managed.ptt_active.store(false, Ordering::SeqCst);
        *managed.ptt_press_at.lock().unwrap() = None;
        let _ = managed.voice_state(VoiceState::PttStop);
    }
}

fn handle_ptt_release(managed: &ManagedApp) {
    if !managed.core.state.lock().unwrap().onboarding_completed { return; }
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
        let _ = managed.voice_state(VoiceState::PttStop);
    } else if elapsed_ms < 260 {
        // Quick tap latches PTT on until the next Ctrl+Space press or HUD Stop click.
        managed.ptt_latched.store(true, Ordering::SeqCst);
    }
}

impl ManagedApp {
    fn user_text(&self, text: String, task_id: Option<String>) -> Result<(), String> {
        if let Some(native) = &self.native { native.send_text(text) }
        else { self.core.send_user_text(text, task_id) }
    }

    fn voice_state(&self, state: VoiceState) -> Result<(), String> {
        if matches!(state, VoiceState::PttStart | VoiceState::LiveStart) {
            *self.voice_endpoint.lock().unwrap() = voice_endpoint::VoiceEndpoint::default();
        }
        if let Some(native) = &self.native { native.voice_state(state) }
        else { self.core.set_voice_state(state) }
    }

    fn audio_chunk(&self, bytes: &[u8], rms: f64, seq: u32) -> Result<(), String> {
        if let Some(native) = &self.native {
            native.audio_chunk(bytes, rms, seq)?;
            if self.ptt_active.load(Ordering::SeqCst) && !bytes.is_empty() {
                let endpoint = self.voice_endpoint.lock().unwrap().observe(rms, bytes.len() / 2);
                if endpoint != voice_endpoint::Endpoint::Listening && self.ptt_active.swap(false, Ordering::SeqCst) {
                    self.ptt_latched.store(false, Ordering::SeqCst);
                    *self.ptt_press_at.lock().unwrap() = None;
                    if endpoint == voice_endpoint::Endpoint::Complete { self.voice_state(VoiceState::PttStop)?; }
                    else {
                        self.core.trigger_stop(StopReason::UserCancel, true)?;
                        self.core.emit_error("speech_empty", "I didn't hear a request. Tap the microphone and try again.", false);
                    }
                }
            }
            Ok(())
        } else { self.core.send_audio_chunk(bytes, rms, seq) }
    }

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
async fn set_preferences(app: AppHandle, state: State<'_, Arc<ManagedApp>>, patch: PreferencePatch) -> Result<DesktopPreferences, String> {
    let _lock = state.preferences_lock.lock().await;
    let previous = state.core.state.lock().unwrap().preferences.clone();
    let mut next = previous.with_patch(patch)?;
    let old_shortcut = validate_shortcut(&previous.shortcut).unwrap_or_else(|_| default_ptt_shortcut());
    let new_shortcut = validate_shortcut(&next.shortcut)?;
    next.shortcut = new_shortcut.to_string();
    if old_shortcut != new_shortcut {
        if state.ptt_active.load(Ordering::SeqCst) { return Err("Stop listening before changing your shortcut.".into()); }
        if uses_plugin_shortcut(new_shortcut) {
            app.global_shortcut().register(new_shortcut).map_err(|_| "That shortcut is unavailable. Choose a different combination.".to_string())?;
        }
        if uses_plugin_shortcut(old_shortcut) {
            if let Err(error) = app.global_shortcut().unregister(old_shortcut) {
                if uses_plugin_shortcut(new_shortcut) { let _ = app.global_shortcut().unregister(new_shortcut); }
                return Err(error.to_string());
            }
        }
    }
    if !next.voice_enabled && state.ptt_active.swap(false, Ordering::SeqCst) {
        state.ptt_latched.store(false, Ordering::SeqCst);
        *state.ptt_press_at.lock().unwrap() = None;
        state.core.trigger_stop(StopReason::UserCancel, true)?;
    }
    let snapshot = {
        let mut snapshot = state.core.state.lock().unwrap();
        snapshot.preferences = next.clone();
        if !next.auto_updates { snapshot.available_update=None; }
        snapshot.clone()
    };
    save_non_secret_prefs(&snapshot);
    state.core.emit_state_sync();
    if next.auto_updates && !previous.auto_updates { let core=Arc::clone(&state.core);tauri::async_runtime::spawn(async move{refresh_available_update(&core).await;}); }
    Ok(next)
}

#[tauri::command]
async fn test_speech(pcm_base64: String, language: String) -> Result<String, String> {
    if !preferences::supported_language(&language) { return Err("Unsupported speech language.".into()); }
    if pcm_base64.len() > 900_000 { return Err("Keep the microphone test under 20 seconds.".into()); }
    let pcm = base64::engine::general_purpose::STANDARD.decode(pcm_base64).map_err(|_| "Invalid microphone audio.")?;
    native_speech::transcribe(pcm, &language).await
}

#[tauri::command]
async fn check_updates() -> Result<serde_json::Value, String> {
    let version = env!("CARGO_PKG_VERSION");
    let url = "https://github.com/oceands/Openfall/releases/latest";
    let response = model_provider::http_client().get("https://api.github.com/repos/oceands/Openfall/releases/latest")
        .header("User-Agent", "Openfall-Desktop").timeout(Duration::from_secs(10)).send().await
        .map_err(|_| "Couldn't reach the release server. Try again when you're online.".to_string())?;
    if response.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(serde_json::json!({"current_version":version,"latest_version":null,"update_available":false,"release_url":url,"message":"No public release is available yet."}));
    }
    let release: Value = response.error_for_status().map_err(|_| "The release server could not return an update.")?.json().await.map_err(|_| "Invalid release response.")?;
    let latest = release["tag_name"].as_str().ok_or("No release version was returned.")?;
    let parts = |value: &str| value.trim_start_matches('v').split('-').next().unwrap_or("").split('.').map(|p| p.parse::<u64>().unwrap_or(0)).collect::<Vec<_>>();
    let available = parts(latest) > parts(version);
    Ok(serde_json::json!({"current_version":version,"latest_version":latest,"update_available":available,"release_url":url,"message":if available {"A newer release is available."} else {"You're up to date."}}))
}

async fn refresh_available_update(core:&OpenfallCore){
    if !core.state.lock().unwrap().preferences.auto_updates{return;}
    if let Ok(update)=check_updates().await {
        let mut state=core.state.lock().unwrap();
        if !state.preferences.auto_updates{return;}
        state.available_update=if update["update_available"].as_bool()==Some(true){Some(update)}else{None};
        drop(state);core.emit_state_sync();
    }
}

#[tauri::command]
fn open_update_release()->Result<(),String>{
    const RELEASE:&str="https://github.com/oceands/Openfall/releases/latest";
    #[cfg(windows)] { driver::windows::run_windows_open_app(RELEASE).map(|_|()).map_err(|e|e.to_string()) }
    #[cfg(target_os="macos")] { std::process::Command::new("open").arg(RELEASE).spawn().map(|_|()).map_err(|_|"Couldn't open the release page.".into()) }
    #[cfg(not(any(windows,target_os="macos")))] { Err("Open the release page in your browser.".into()) }
}

#[tauri::command]
async fn set_system_appearance(dark:bool)->Result<(),String>{
    tokio::task::spawn_blocking(move||{
        #[cfg(windows)] {
            use std::os::windows::process::CommandExt;
            use windows::Win32::{Foundation::{LPARAM,WPARAM},UI::WindowsAndMessaging::{SendMessageTimeoutW,HWND_BROADCAST,WM_SETTINGCHANGE,SMTO_ABORTIFHUNG}};
            let value=if dark{"0"}else{"1"};
            for name in ["AppsUseLightTheme","SystemUsesLightTheme"]{
                let status=std::process::Command::new("reg.exe").args(["add",r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize","/v",name,"/t","REG_DWORD","/d",value,"/f"]).creation_flags(0x08000000).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().map_err(|_|"Couldn't change the appearance setting.")?;
                if !status.success(){return Err("Windows didn't accept the appearance setting.".to_owned());}
            }
            let theme:Vec<u16>="ImmersiveColorSet\0".encode_utf16().collect();
            unsafe{let _=SendMessageTimeoutW(HWND_BROADCAST,WM_SETTINGCHANGE,WPARAM(0),LPARAM(theme.as_ptr() as isize),SMTO_ABORTIFHUNG,250,None);}
            Ok(())
        }
        #[cfg(target_os="macos")] {
            let script=if dark{"tell application \"System Events\" to tell appearance preferences to set dark mode to true"}else{"tell application \"System Events\" to tell appearance preferences to set dark mode to false"};
            let status=std::process::Command::new("osascript").args(["-e",script]).status().map_err(|_|"Couldn't open system appearance settings.")?;
            if status.success(){Ok(())}else{Err("Allow Openfall to change Appearance in System Settings.".into())}
        }
        #[cfg(not(any(windows,target_os="macos")))] { Err("Appearance demo is supported on Windows and macOS.".into()) }
    }).await.map_err(|_|"Couldn't change system appearance.")?
}

#[tauri::command]
fn set_mode(
    state: State<'_, Arc<ManagedApp>>,
    mode: ExecutionMode,
    drive_opt_in: Option<bool>,
) -> Result<(), String> {
    if state.native.is_some() && state.core.state.lock().unwrap().mode != mode {
        state.core.trigger_stop(StopReason::UserCancel, true)?;
    }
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
    state.user_text(text, task_id)
}

#[tauri::command]
fn resume_task(state: State<'_, Arc<ManagedApp>>) -> Result<(), String> {
    state.native.as_ref().ok_or("Resume requires the native agent.")?.resume_task()
}

#[tauri::command]
fn set_voice_state(managed: State<'_, Arc<ManagedApp>>, state: VoiceState) -> Result<(), String> {
    if matches!(state, VoiceState::PttStart | VoiceState::LiveStart) && !managed.core.state.lock().unwrap().preferences.voice_enabled {
        return Err("Voice is turned off in Settings.".into());
    }
    match state {
        VoiceState::PttStart | VoiceState::LiveStart => {
            managed.ptt_active.store(true, Ordering::SeqCst);
            managed.ptt_latched.store(true, Ordering::SeqCst);
            *managed.ptt_press_at.lock().unwrap() = Some(std::time::Instant::now());
        }
        VoiceState::PttStop | VoiceState::LiveStop => {
            if !managed.ptt_active.swap(false, Ordering::SeqCst) { return Ok(()); }
            managed.ptt_latched.store(false, Ordering::SeqCst);
            *managed.ptt_press_at.lock().unwrap() = None;
        }
        _ => {}
    }
    managed.voice_state(state)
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
    state.audio_chunk(&bytes, rms, seq)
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
    custom_endpoint: Option<String>,
    decide_model: Option<String>,
    stt_backend: Option<String>,
    tts_enabled: Option<bool>,
    perception_scope: Option<PerceptionScope>,
    live_mode: Option<bool>,
    drive_opt_in: Option<bool>,
) -> Result<(), String> {
    if state.native.is_some() {
        if live_mode == Some(true) || tts_enabled == Some(true) {
            return Err("Live audio and spoken replies are available in the legacy engine only.".into());
        }
        if provider.is_some() || model.is_some() || custom_endpoint.is_some() || perception_scope.is_some() {
            state.core.trigger_stop(StopReason::UserCancel, true)?;
        }
    }
    if let Some(endpoint) = custom_endpoint {
        let endpoint = if endpoint.trim().is_empty() { None } else { Some(model_provider::validate_custom_endpoint(&endpoint)?) };
        let mut snapshot=state.core.state.lock().unwrap();
        if snapshot.custom_endpoint!=endpoint {
            // A saved key belongs to the old destination. Require an explicit new key for a changed endpoint.
            state.secrets.delete_secret("OPENFALL_CUSTOM_API_KEY").map_err(|e| e.to_string())?;
            snapshot.custom_endpoint=endpoint;
        }
    }
    let cfg = SessionSetConfigPayload {
        provider,
        model,
        decide_model,
        stt_backend,
        tts_enabled,
        perception_scope,
    };
    state.core.set_config(cfg, live_mode, drive_opt_in)?;
    state.refresh_configured_secrets();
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
    if state.native.is_none() && std::env::var("OPENFALL_NO_SPAWN_BRAIN").as_deref() != Ok("1") {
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
    if state.native.is_none() && std::env::var("OPENFALL_NO_SPAWN_BRAIN").as_deref() != Ok("1") {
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
    if state.native.is_some() { return Ok(vec![native_speech::info()]); }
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
    if state.native.is_some() { return native_speech::download(&model_key).await; }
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
    if state.native.is_some() { return native_speech::remove(&model_key).await; }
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
    if state.native.is_some() { return native_storage::list("routines"); }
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
    if state.native.is_some() { return native_storage::save_routine(routine); }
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
    if state.native.is_some() { return native_storage::delete("routines", &name); }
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
    state.user_text(format!("run {}", name.trim()), None)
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
    if state.native.is_some() { return native_storage::list("proposals"); }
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
    if state.native.is_some() { return native_storage::delete("proposals", &name); }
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
    if let Some(native) = &state.native {
        let ollama = model_provider::ModelConfig {provider:"ollama".into(),model:String::new(),endpoint:None};
        let lmstudio = model_provider::ModelConfig {provider:"lmstudio".into(),model:String::new(),endpoint:None};
        let (ollama, lmstudio)=tokio::join!(model_provider::discover_models(&native.client,&ollama,native.secrets.as_ref()),model_provider::discover_models(&native.client,&lmstudio,native.secrets.as_ref()));
        return Ok(LocalModelsDiscovery{ollama:ollama.unwrap_or_default(),lmstudio:lmstudio.unwrap_or_default()});
    }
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
    if state.native.is_some() { return native_storage::get_notes(&app_key); }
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
    if state.native.is_some() { return native_storage::set_notes(&app_key,&notes); }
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
async fn test_connection(state: State<'_, Arc<ManagedApp>>, provider: Option<String>, model: Option<String>, endpoint: Option<String>, api_key: Option<String>) -> Result<Vec<String>, String> {
    if let Some(native)=&state.native {
        let mut config = native.config();
        let previous_endpoint = config.endpoint.clone();
        let verify_model = model.is_some();
        if let Some(provider) = provider { config.provider = provider; config.endpoint = endpoint; config.model = model.unwrap_or_default(); }
        let key = if config.provider == "custom" && config.endpoint != previous_endpoint { Some(api_key.as_deref().unwrap_or_default()) } else { api_key.as_deref() };
        let found = model_provider::discover_models_with_key(&native.client, &config, native.secrets.as_ref(), key).await?;
        if verify_model && matches!(config.provider.as_str(), "codex" | "claude") {
            model_provider::complete(&native.client, &config, native.secrets.as_ref(), "Connection check only. Return {\"kind\":\"done\",\"text\":\"Ready\"}. Do not use any tools.", None).await?;
        }
        Ok(found)
    }
    else { Err("Use the native engine for connection testing.".into()) }
}

#[tauri::command]
async fn connect_account(provider: String) -> Result<(), String> {
    model_provider::connect_account(&provider).await
}

#[tauri::command]
async fn local_setup_info() -> Result<local_model::LocalSetupInfo, String> { local_model::info().await }

#[tauri::command]
async fn download_local_model(state: State<'_, Arc<ManagedApp>>, model: String) -> Result<(), String> {
    local_model::download(&model, |progress| { state.core.sink.emit_json("openfall://local_model_progress", progress); }).await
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
    let window_label = if label == "settings" { "hud" } else { label.as_str() };
    let win = app
        .get_webview_window(window_label)
        .ok_or_else(|| format!("window {label} not found"))?;
    win.show().map_err(|e| e.to_string())?;
    if label != "overlay" {
        let _ = win.set_focus();
    }
    if label == "settings" {
        win.emit("openfall://open_settings", true).map_err(|error| error.to_string())?;
    } else if label == "hud" {
        if let Some(managed) = app.try_state::<Arc<ManagedApp>>() { maybe_listen_on_open(&managed); }
    }
    Ok(())
}



fn setup_tray(app: &AppHandle, managed: Arc<ManagedApp>) -> tauri::Result<()> {
    let mut header = tauri::menu::IconMenuItemBuilder::with_id("tray_header", "Openfall").enabled(false);
    if let Some(icon)=app.default_window_icon().cloned(){header=header.icon(icon);}
    let header=header.build(app)?;
    let ask=MenuItemBuilder::with_id("ask", "Ask Openfall").build(app)?;
    let listen=MenuItemBuilder::with_id("listen", "Start listening").build(app)?;
    let settings=MenuItemBuilder::with_id("open_settings", "Settings…").build(app)?;
    let quit=MenuItemBuilder::with_id("quit","Quit Openfall").build(app)?;
    let menu=MenuBuilder::new(app).item(&header).separator().items(&[&ask,&listen]).separator().item(&settings).separator().item(&quit).build()?;
    let mut builder=TrayIconBuilder::new().menu(&menu).tooltip("Openfall · Your desktop assistant").on_menu_event(move|app_handle,event|{
        match event.id().as_ref(){
            "ask"=>{
                if !managed.core.state.lock().unwrap().onboarding_completed {
                    if let Some(window)=app_handle.get_webview_window("onboarding"){let _=window.show();let _=window.set_focus();}
                }else if let Some(hud)=app_handle.get_webview_window("hud"){
                    managed.core.state.lock().unwrap().voice_input_mode="text".into();managed.core.emit_state_sync();let _=hud.show();let _=hud.set_focus();
                }
            }
            "listen"=>{if !managed.ptt_active.load(Ordering::SeqCst){handle_ptt_press(app_handle,&managed);}}
            "open_settings"=>{if let Some(hud)=app_handle.get_webview_window("hud"){let _=hud.show();let _=hud.set_focus();let _=hud.emit("openfall://open_settings",true);}}
            "quit"=>{let _=managed.core.trigger_stop(StopReason::HudStop,true);managed.supervisor.stop();app_handle.exit(0);}
            _=>{}
        }
    });
    if let Some(icon)=app.default_window_icon().cloned(){builder=builder.icon(icon);}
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
                    let origin = overlay
                        .inner_position()
                        .or_else(|_| overlay.outer_position())
                        .unwrap_or(tauri::PhysicalPosition::new(0, 0));
                    let lx = (phys_pos.x - f64::from(origin.x)) / scale;
                    let ly = (phys_pos.y - f64::from(origin.y)) / scale;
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
                            if uses_default_ptt(&m) { handle_ptt_press(&app_win, &m); }
                        }
                        driver::windows::input::WindowsHookEvent::CtrlSpaceUp => {
                            if uses_default_ptt(&m) { handle_ptt_release(&m); }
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
                            if uses_default_ptt(&m) { handle_ptt_press(&app_mac, &m); }
                        }
                        driver::macos::input::MacosHookEvent::CtrlSpaceUp => {
                            if uses_default_ptt(&m) { handle_ptt_release(&m); }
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
    let mode_toggle_shortcut = text_shortcut();

    let builder = tauri::Builder::default()
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    let Some(managed) = app.try_state::<Arc<ManagedApp>>() else {
                        return;
                    };
                    let current_ptt = managed.core.state.lock().unwrap().preferences.shortcut.parse::<Shortcut>().ok();
                    if current_ptt.as_ref() == Some(shortcut) {
                        if event.state() == ShortcutState::Pressed { handle_ptt_press(app, &managed); }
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

            let use_legacy=std::env::var("OPENFALL_LEGACY_BRAIN").as_deref()==Ok("1");
            let prefs = load_non_secret_prefs();
            {
                let mut st = core.state.lock().unwrap();
                st.native_engine = !use_legacy;
                st.preferences = prefs.preferences.clone();
                st.onboarding_completed = prefs.onboarding_completed;
                st.custom_endpoint = prefs.custom_endpoint;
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
                if !use_legacy {
                    st.connected=true;
                    st.session_id=Some(uuid::Uuid::new_v4().to_string());
                    st.live_mode=false;
                    st.tts_enabled=false;
                    st.decide_model="local".into();
                    if !matches!(st.stt_backend.as_str(),"local_whisper"|"whisper_cpp"|"cloud") { st.stt_backend="local_whisper".into(); }
                    st.providers_available.extend(["codex".into(),"claude".into(),"custom".into()]);
                    st.onnx_models=if native_speech::info().installed { vec!["whisper:tiny".into()] } else { Vec::new() };
                    st.privacy_label=ws_client::format_privacy_label(st.perception_scope,&st.provider,None);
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

            let native=if use_legacy {
                if std::env::var("OPENFALL_NO_SPAWN_BRAIN").as_deref()!=Ok("1") {
                    if let Err(e)=supervisor.start(secrets.as_ref()) { core.emit_error("brain_spawn",&e.to_string(),false); }
                }
                let ws_url=supervisor.ws_url();
                let core_ws=Arc::clone(&core);
                tauri::async_runtime::spawn(async move { spawn_ws_client(core_ws,ws_url); });
                None
            } else { Some(Arc::new(agent::NativeAgent::new(Arc::clone(&core),Arc::clone(&secrets)))) };

            let managed = Arc::new(ManagedApp {
                core: Arc::clone(&core),
                native,
                secrets,
                supervisor: Arc::clone(&supervisor),
                confirm_pill_bounds: Mutex::new(None),
                overlay_ignoring_cursor: AtomicBool::new(true),
                ptt_active: AtomicBool::new(false),
                ptt_latched: AtomicBool::new(false),
                ptt_press_at: Mutex::new(None),
                preferences_lock: tokio::sync::Mutex::new(()),
                voice_endpoint: Mutex::new(voice_endpoint::VoiceEndpoint::default()),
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
                    let x = area.position.x + ((area.size.width as i32 - size.width as i32) / 2).max(0);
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
            let configured = validate_shortcut(&core.state.lock().unwrap().preferences.shortcut).unwrap_or_else(|_| default_ptt_shortcut());
            if uses_plugin_shortcut(configured) && handle.global_shortcut().register(configured).is_err() {
                core.state.lock().unwrap().preferences.shortcut = DEFAULT_SHORTCUT.into();
            }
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
                    let connected = { let st=core_bg.state.lock().unwrap(); st.connected && !st.native_engine };
                    if connected {
                        let c = Arc::clone(&core_bg);
                        let _ = tokio::task::spawn_blocking(move || {
                            let _ = c.capture_and_send_perception();
                        })
                        .await;
                    } else if {let state=core_bg.state.lock().unwrap();state.native_engine&&state.status_state=="idle"&&!state.ptt_active} {
                        let driver=Arc::clone(&core_bg.driver);
                        let _=tokio::task::spawn_blocking(move||{let _=driver.active_app_identity();}).await;
                    }
                }
            });

            let update_core=Arc::clone(&core);
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_secs(20)).await;
                loop { refresh_available_update(&update_core).await;tokio::time::sleep(Duration::from_secs(6*60*60)).await; }
            });
            maybe_listen_on_open(&managed);
            app.manage(managed);
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_state,
            set_mode,
            send_user_text,
            resume_task,
            set_voice_state,
            send_audio_chunk,
            respond_confirm,
            trigger_stop,
            set_config,
            set_preferences,
            test_speech,
            check_updates,
            open_update_release,
            set_system_appearance,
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
            test_connection,
            connect_account,
            local_setup_info,
            download_local_model,
            check_permissions,
            complete_onboarding,
            open_window,
        ])
        .on_window_event(|window, event| {
            if window.label() == "onboarding" {
                if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    let _ = window.hide();
                }
            }
        })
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

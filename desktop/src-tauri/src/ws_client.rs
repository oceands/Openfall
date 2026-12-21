use crate::brain_supervisor::is_loopback_host;
use crate::driver::{DriverError, OsDriver, PerceptionSnapshot, PrivateTarget};
use crate::keyring_store::scrub_secrets;
use crate::protocol::{
    encode_binary_frame, validate_json_str, A11yElement, ActionCommandPayload, ActionResultPayload,
    BinaryFrameType, ClientCapabilities, CommandAction, CommandKind, CursorState,
    CursorStatePayload, Envelope, ErrorPayload, ExecutionMode, GuideAnnotatePayload,
    GuideClearPayload, MessageType, PerceptionScope, SafetyConfirmRequestPayload,
    SafetyConfirmResponsePayload, SessionAckPayload, SessionHelloPayload, SessionSetConfigPayload,
    SessionSetModePayload, SessionStopPayload, SpeechSayPayload, StatusUpdatePayload, StopReason,
    TelemetryClockPayload, TranscriptPartialPayload, UserTextPayload, UserVoiceStatePayload,
    VoiceState, FLAG_IS_END_OR_KEYFRAME, FLAG_PRIVATE_APP_SCOPE,
};
use crate::safety_client::{SafetyClient, SafetyDecision};
use futures_util::{SinkExt, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStateSnapshot {
    pub connected: bool,
    #[serde(default)]
    pub preferences: crate::preferences::DesktopPreferences,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub available_update: Option<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub mode: ExecutionMode,
    pub drive_opt_in: bool,
    pub provider: String,
    #[serde(default)]
    pub custom_endpoint: Option<String>,
    #[serde(default)]
    pub native_engine: bool,
    pub model: String,
    pub decide_model: String,
    pub stt_backend: String,
    pub tts_enabled: bool,
    pub perception_scope: PerceptionScope,
    pub live_mode: bool,
    pub onboarding_completed: bool,
    pub privacy_label: String,
    pub status_state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_step: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_total: Option<u32>,
    pub is_elevated_admin_warning: bool,
    pub cursor: CursorStatePayload,
    pub configured_secrets: Vec<String>,
    pub providers_available: Vec<String>,
    pub onnx_models: Vec<String>,
    pub voice_input_mode: String,
    pub ptt_active: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_confirm_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bound_target: Option<PrivateTarget>,
    pub a11y_elements: Vec<A11yElement>,
}

pub fn format_privacy_label(
    scope: PerceptionScope,
    provider: &str,
    target: Option<&PrivateTarget>,
) -> String {
    match scope {
        PerceptionScope::PrivateApp => match target {
            Some(t) => format!("Private: {} -> {provider}", t.app_name),
            None => format!("Private App -> {provider}"),
        },
        PerceptionScope::FullscreenPixels => format!("Screen -> {provider}"),
    }
}

impl Default for AppStateSnapshot {
    fn default() -> Self {
        Self {
            connected: false,
            preferences: crate::preferences::DesktopPreferences::default(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            available_update: None,
            session_id: None,
            mode: ExecutionMode::Background,
            drive_opt_in: false,
            provider: "demo".to_string(),
            custom_endpoint: None,
            native_engine: false,
            model: "demo:scripted".to_string(),
            decide_model: "local".to_string(),
            stt_backend: "batch".to_string(),
            tts_enabled: false,
            perception_scope: PerceptionScope::FullscreenPixels,
            live_mode: false,
            onboarding_completed: false,
            privacy_label: "Screen -> demo".to_string(),
            status_state: "idle".to_string(),
            active_task_id: None,
            active_step: None,
            step_index: None,
            step_total: None,
            is_elevated_admin_warning: false,
            cursor: CursorStatePayload {
                state: CursorState::Idle,
                x: None,
                y: None,
                label: None,
            },
            configured_secrets: Vec::new(),
            providers_available: vec![
                "demo".to_string(),
                "openai".to_string(),
                "anthropic".to_string(),
                "gemini".to_string(),
                "openrouter".to_string(),
                "ollama".to_string(),
                "lmstudio".to_string(),
            ],
            onnx_models: vec![
                "parakeet:v3".to_string(),
                "canary:180m-flash".to_string(),
                "whisper:small".to_string(),
                "whisper:turbo".to_string(),
            ],
            voice_input_mode: "voice".to_string(),
            ptt_active: false,
            active_confirm_id: None,
            bound_target: None,
            a11y_elements: Vec::new(),
        }
    }
}

pub trait EventSink: Send + Sync {
    fn emit_json(&self, event_name: &str, payload: Value);
}

#[derive(Debug, Default)]
pub struct NoopEventSink;
impl EventSink for NoopEventSink {
    fn emit_json(&self, _event_name: &str, _payload: Value) {}
}

#[derive(Debug, Default)]
pub struct RecordingEventSink {
    pub events: Mutex<Vec<(String, Value)>>,
}

impl EventSink for RecordingEventSink {
    fn emit_json(&self, event_name: &str, payload: Value) {
        self.events
            .lock()
            .unwrap()
            .push((event_name.to_string(), payload));
    }
}

#[derive(Debug, Clone)]
pub enum OutboundWsMsg {
    Text(String),
    Binary(Vec<u8>),
}

/// Validates that a WebSocket URL strictly targets a loopback host (`127.0.0.1`, `::1`, `localhost`).
pub fn validate_loopback_ws_url(url: &str) -> Result<String, String> {
    let trimmed = url.trim();
    let rest = trimmed
        .strip_prefix("ws://")
        .or_else(|| trimmed.strip_prefix("wss://"))
        .ok_or_else(|| format!("invalid ws scheme in URL: {url}"))?;
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("invalid authority in URL: {url}"));
    }
    let host = if authority.starts_with('[') {
        let end = authority
            .find(']')
            .ok_or_else(|| format!("malformed IPv6 host in URL: {url}"))?;
        let after_bracket = &authority[end + 1..];
        if !after_bracket.is_empty() {
            let port_str = after_bracket
                .strip_prefix(':')
                .ok_or_else(|| format!("invalid suffix after IPv6 literal in URL: {url}"))?;
            if port_str.is_empty() || port_str.parse::<u16>().is_err() {
                return Err(format!("invalid port in URL: {url}"));
            }
        }
        &authority[1..end]
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if port_str.is_empty() || port_str.parse::<u16>().is_err() {
            return Err(format!("invalid port in URL: {url}"));
        }
        h
    } else {
        authority
    };
    if !is_loopback_host(host) {
        return Err(format!("non-loopback WebSocket host rejected: {host}"));
    }
    Ok(trimmed.to_string())
}

pub struct OpenfallCore {
    pub state: Mutex<AppStateSnapshot>,
    pub safety: Mutex<SafetyClient>,
    pub driver: Arc<dyn OsDriver>,
    pub sink: Arc<dyn EventSink>,
    pub private_target: Mutex<Option<PrivateTarget>>,
    pub background_target: Mutex<Option<PrivateTarget>>,
    pub latest_a11y: Mutex<HashMap<String, A11yElement>>,
    pub ws_tx: Mutex<Option<mpsc::UnboundedSender<OutboundWsMsg>>>,
    pub session_token: Mutex<Option<String>>,
}

impl OpenfallCore {
    pub fn new(driver: Arc<dyn OsDriver>, sink: Arc<dyn EventSink>) -> Self {
        Self {
            state: Mutex::new(AppStateSnapshot::default()),
            safety: Mutex::new(SafetyClient::new(false)),
            driver,
            sink,
            private_target: Mutex::new(None),
            background_target: Mutex::new(None),
            latest_a11y: Mutex::new(HashMap::new()),
            ws_tx: Mutex::new(None),
            session_token: Mutex::new(None),
        }
    }

    pub fn emit_state_sync(&self) {
        let snap = self.state.lock().unwrap().clone();
        if let Ok(val) = serde_json::to_value(snap) {
            self.sink.emit_json("openfall://state_sync", val);
        }
    }

    pub fn emit_error(&self, code: &str, message: &str, fatal: bool) {
        let clean = scrub_secrets(message);
        let payload = ErrorPayload {
            code: code.to_string(),
            message: clean,
            fatal,
            reply_to: None,
        };
        if let Ok(val) = serde_json::to_value(payload) {
            self.sink.emit_json("openfall://error", val);
        }
    }

    pub fn send_envelope<P: Serialize>(&self, msg_type: MessageType, payload: &P) -> Result<(), String> {
        let session_id = self.state.lock().unwrap().session_id.clone();
        let env = Envelope::new(msg_type, session_id, None, payload).map_err(|e| e.to_string())?;
        let raw = env.to_json_string().map_err(|e| e.to_string())?;
        let tx = self.ws_tx.lock().unwrap().clone();
        if let Some(sender) = tx {
            sender
                .send(OutboundWsMsg::Text(raw))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn send_binary(&self, bytes: Vec<u8>) -> Result<(), String> {
        let tx = self.ws_tx.lock().unwrap().clone();
        if let Some(sender) = tx {
            sender
                .send(OutboundWsMsg::Binary(bytes))
                .map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    pub fn build_hello_payload(&self) -> SessionHelloPayload {
        let st = self.state.lock().unwrap();
        let token = self.session_token.lock().unwrap().clone();
        SessionHelloPayload {
            client_name: "openfall-desktop".to_string(),
            client_version: env!("CARGO_PKG_VERSION").to_string(),
            os: std::env::consts::OS.to_string(),
            capabilities: ClientCapabilities {
                drive_opt_in: st.drive_opt_in,
                tts_enabled: st.tts_enabled,
                live_mode: st.live_mode,
                local_onnx_stt: true,
            },
            mode: st.mode,
            provider: st.provider.clone(),
            model: st.model.clone(),
            decide_model: st.decide_model.clone(),
            perception_scope: Some(st.perception_scope),
            stt_backend: Some(st.stt_backend.clone()),
            session_token: token,
        }
    }

    pub fn set_mode(&self, mode: ExecutionMode, drive_opt_in: Option<bool>) -> Result<(), String> {
        let mut fell_back = false;
        if let Some(opt_in) = drive_opt_in {
            self.safety.lock().unwrap().set_drive_opt_in(opt_in);
            let mut st = self.state.lock().unwrap();
            st.drive_opt_in = opt_in;
            if !opt_in && st.mode == ExecutionMode::Drive {
                st.mode = ExecutionMode::Background;
                fell_back = true;
            }
        }
        if fell_back {
            let _ = self.send_envelope(
                MessageType::SessionSetMode,
                &SessionSetModePayload {
                    mode: ExecutionMode::Background,
                    drive_opt_in: Some(false),
                },
            );
        }
        if let Err(e) = self
            .safety
            .lock()
            .unwrap()
            .validate_mode_transition(mode, drive_opt_in)
        {
            if fell_back {
                self.emit_state_sync();
            }
            return Err(e.to_string());
        }
        {
            let mut st = self.state.lock().unwrap();
            st.mode = mode;
        }
        let _ = self.send_envelope(
            MessageType::SessionSetMode,
            &SessionSetModePayload { mode, drive_opt_in },
        );
        self.emit_state_sync();
        Ok(())
    }

    pub fn set_config(&self, cfg: SessionSetConfigPayload, live_mode: Option<bool>, drive_opt_in: Option<bool>) -> Result<(), String> {
        if let Some(opt_in) = drive_opt_in {
            self.safety.lock().unwrap().set_drive_opt_in(opt_in);
        }
        let mut need_private_bind = false;
        {
            let mut st = self.state.lock().unwrap();
            if let Some(p) = &cfg.provider {
                st.provider = p.clone();
            }
            if let Some(m) = &cfg.model {
                st.model = m.clone();
            }
            if let Some(dm) = &cfg.decide_model {
                st.decide_model = dm.clone();
            }
            if let Some(stt) = &cfg.stt_backend {
                st.stt_backend = stt.clone();
            }
            if let Some(tts) = cfg.tts_enabled {
                st.tts_enabled = tts;
            }
            if let Some(scope) = cfg.perception_scope {
                st.perception_scope = scope;
                if scope == PerceptionScope::FullscreenPixels {
                    st.a11y_elements.clear();
                    st.bound_target = None;
                    *self.private_target.lock().unwrap() = None;
                } else {
                    need_private_bind = self.private_target.lock().unwrap().is_none();
                }
            }
            if let Some(live) = live_mode {
                st.live_mode = live;
            }
            if let Some(opt_in) = drive_opt_in {
                st.drive_opt_in = opt_in;
                if !opt_in && st.mode == ExecutionMode::Drive {
                    st.mode = ExecutionMode::Background;
                }
            }
            let current_bound = self.private_target.lock().unwrap().clone();
            st.bound_target = current_bound.clone();
            st.privacy_label =
                format_privacy_label(st.perception_scope, &st.provider, current_bound.as_ref());
        }
        if need_private_bind {
            let candidate = self
                .driver
                .active_app_identity()
                .ok()
                .flatten()
                .filter(|t| t.pid != std::process::id())
                .or_else(|| {
                    self.driver
                        .list_running_apps()
                        .ok()
                        .and_then(|apps| apps.into_iter().next())
                });
            if let Some(target) = candidate {
                *self.private_target.lock().unwrap() = Some(target.clone());
                let mut st = self.state.lock().unwrap();
                st.bound_target = Some(target.clone());
                st.privacy_label =
                    format_privacy_label(st.perception_scope, &st.provider, Some(&target));
            }
        }
        let _ = self.send_envelope(MessageType::SessionSetConfig, &cfg);
        self.emit_state_sync();
        Ok(())
    }

    pub fn send_user_text(&self, text: String, task_id: Option<String>) -> Result<(), String> {
        // Capture fresh perception right before sending user text when possible
        let _ = self.capture_and_send_perception();
        self.send_envelope(MessageType::UserText, &UserTextPayload { text, task_id })
    }

    pub fn set_voice_state(&self, state: VoiceState) -> Result<(), String> {
        {
            let mut st = self.state.lock().unwrap();
            match state {
                VoiceState::PttStart | VoiceState::LiveStart => {
                    st.ptt_active = true;
                    st.cursor.state = CursorState::Listening;
                }
                VoiceState::VadSpeechStart => {
                    st.cursor.state = CursorState::Listening;
                }
                VoiceState::PttStop | VoiceState::LiveStop => {
                    st.ptt_active = false;
                    if st.cursor.state == CursorState::Listening {
                        st.cursor.state = CursorState::Thinking;
                    }
                }
                VoiceState::VadSpeechEnd => {
                    if st.cursor.state == CursorState::Listening {
                        st.cursor.state = CursorState::Thinking;
                    }
                }
            }
        }
        self.emit_state_sync();
        self.send_envelope(MessageType::UserVoiceState, &UserVoiceStatePayload { state })
    }

    pub fn send_audio_chunk(&self, pcm_bytes: &[u8], rms: f64, seq: u32) -> Result<(), String> {
        let vad_active = rms >= 0.015;
        self.sink.emit_json(
            "openfall://audio_level",
            serde_json::json!({ "level": rms, "vad_active": vad_active }),
        );
        let frame = encode_binary_frame(BinaryFrameType::PcmAudio, 0, 16000, seq, pcm_bytes)
            .map_err(|e| e.to_string())?;
        self.send_binary(frame)
    }

    pub fn respond_confirm(
        &self,
        confirm_id: String,
        approved: bool,
        reason: Option<String>,
    ) -> Result<(), String> {
        let res = self
            .safety
            .lock()
            .unwrap()
            .resolve_confirm(&confirm_id, approved);
        {
            let mut st = self.state.lock().unwrap();
            if st.active_confirm_id.as_deref() == Some(confirm_id.as_str()) {
                st.active_confirm_id = None;
            }
        }
        match &res {
            Err(crate::safety_client::SafetyError::ConfirmationNotFound(_)) if !approved => {
                // Already timed out or cleared; fail-closed silently without spurious error toast
            }
            Err(e) => {
                self.emit_error("confirm_error", &e.to_string(), false);
            }
            Ok(_) => {}
        }
        self.emit_state_sync();
        let final_approved = res.unwrap_or(false);
        self.send_envelope(
            MessageType::SafetyConfirmResponse,
            &SafetyConfirmResponsePayload {
                confirm_id,
                approved: final_approved,
                reason,
            },
        )
    }

    pub fn trigger_stop(&self, reason: StopReason, emergency: bool) -> Result<(), String> {
        if emergency || self.state.lock().unwrap().native_engine {
            let _ = self.driver.release_all_held_keys();
            self.safety.lock().unwrap().clear_all_confirmations();
        }
        {
            let mut st = self.state.lock().unwrap();
            st.ptt_active = false;
            st.active_confirm_id = None;
            st.status_state = if reason == StopReason::HumanTakeover {
                "paused_human".to_string()
            } else {
                "idle".to_string()
            };
            st.active_task_id = None;
            st.active_step = None;
            st.cursor.state = if reason == StopReason::HumanTakeover {
                CursorState::PausedHuman
            } else {
                CursorState::Idle
            };
        }
        if reason == StopReason::SingleEsc {
            let clear = GuideClearPayload {
                reason: "single_esc".to_string(),
            };
            if let Ok(val) = serde_json::to_value(clear) {
                self.sink.emit_json("openfall://guide_clear", val);
            }
        }
        let _ = self.send_envelope(
            MessageType::SessionStop,
            &SessionStopPayload { reason, emergency },
        );
        self.emit_state_sync();
        Ok(())
    }

    pub fn bind_private_target_if_needed(&self) -> Result<Option<PrivateTarget>, DriverError> {
        let scope = self.state.lock().unwrap().perception_scope;
        if scope != PerceptionScope::PrivateApp {
            return Ok(None);
        }
        let mut guard = self.private_target.lock().unwrap();
        let mut newly_bound: Option<PrivateTarget> = None;
        if guard.is_none() {
            let active = self
                .driver
                .active_app_identity()?
                .filter(|t| t.pid != std::process::id());
            let picked = match active {
                Some(t) => Some(t),
                None => self.driver.list_running_apps()?.into_iter().next(),
            };
            if let Some(t) = picked {
                *guard = Some(t.clone());
                newly_bound = Some(t);
            }
        }
        let bound = guard.clone();
        drop(guard);
        if let Some(t) = newly_bound {
            {
                let mut st = self.state.lock().unwrap();
                st.bound_target = Some(t.clone());
                st.privacy_label =
                    format_privacy_label(st.perception_scope, &st.provider, Some(&t));
            }
            self.emit_state_sync();
        }
        Ok(bound)
    }

    pub fn select_private_target(&self, target: Option<PrivateTarget>) -> Result<(), String> {
        *self.private_target.lock().unwrap() = target.clone();
        {
            let mut st = self.state.lock().unwrap();
            st.bound_target = target.clone();
            st.privacy_label =
                format_privacy_label(st.perception_scope, &st.provider, target.as_ref());
        }
        self.emit_state_sync();
        Ok(())
    }

    pub fn list_running_apps(&self) -> Result<Vec<PrivateTarget>, String> {
        self.driver.list_running_apps().map_err(|e| e.to_string())
    }

    pub fn capture_and_send_perception(&self) -> Result<(), String> {
        let scope = self.state.lock().unwrap().perception_scope;
        let target = self
            .bind_private_target_if_needed()
            .map_err(|e| e.to_string())?;
        let snap = match self.driver.capture_perception(scope, target.as_ref()) {
            Ok(s) => s,
            Err(DriverError::TargetMismatch { expected, actual }) => {
                let msg = format!("Private target mismatch (expected {expected}, active {actual})");
                self.emit_error("target_mismatch", &msg, false);
                return Err(msg);
            }
            Err(e) => return Err(e.to_string()),
        };
        self.publish_snapshot(snap)
    }

    pub fn publish_snapshot(&self, snap: PerceptionSnapshot) -> Result<(), String> {
        let is_private = snap.frame_meta.scope == PerceptionScope::PrivateApp;
        let elevated = snap.frame_meta.is_elevated_admin;
        let frame_seq = snap.frame_meta.frame_seq as u32;

        {
            let mut st = self.state.lock().unwrap();
            if st.is_elevated_admin_warning != elevated {
                st.is_elevated_admin_warning = elevated;
                drop(st);
                self.emit_state_sync();
            }
        }

        self.send_envelope(MessageType::PerceptionFrameMeta, &snap.frame_meta)?;

        if let Some(jpeg) = snap.jpeg_bytes {
            let mut flags = FLAG_IS_END_OR_KEYFRAME;
            if is_private {
                flags |= FLAG_PRIVATE_APP_SCOPE;
            }
            let frame = encode_binary_frame(BinaryFrameType::JpegVideo, flags, 0, frame_seq, &jpeg)
                .map_err(|e| e.to_string())?;
            self.send_binary(frame)?;
        }

        if let Some(tree) = snap.a11y_tree {
            {
                let mut map = self.latest_a11y.lock().unwrap();
                map.clear();
                for el in &tree.elements {
                    if !el.is_password {
                        map.insert(el.tag.clone(), el.clone());
                    }
                }
            }
            {
                let mut st = self.state.lock().unwrap();
                st.a11y_elements = tree
                    .elements
                    .iter()
                    .filter(|e| !e.is_password)
                    .cloned()
                    .collect();
            }
            self.send_envelope(MessageType::PerceptionA11yTree, &tree)?;
            self.emit_state_sync();
        }

        Ok(())
    }

    pub fn handle_inbound_json(&self, raw: &str) -> Result<(), String> {
        let env = validate_json_str(raw).map_err(|e| e.to_string())?;
        match env.msg_type {
            MessageType::SessionAck => {
                let ack: SessionAckPayload = env.parse_payload().map_err(|e| e.to_string())?;
                {
                    let mut st = self.state.lock().unwrap();
                    st.connected = true;
                    st.session_id = Some(ack.session_id.clone());
                    st.mode = ack.mode;
                    st.privacy_label = ack.privacy_label.clone();
                    st.providers_available = ack.providers_available.clone();
                    st.onnx_models = ack.onnx_models.clone();
                }
                if let Ok(v) = serde_json::to_value(&ack) {
                    self.sink.emit_json("openfall://ack", v);
                }
                self.emit_state_sync();
            }
            MessageType::TranscriptPartial => {
                let p: TranscriptPartialPayload = env.parse_payload().map_err(|e| e.to_string())?;
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://transcript", v);
                }
            }
            MessageType::StatusUpdate => {
                let p: StatusUpdatePayload = env.parse_payload().map_err(|e| e.to_string())?;
                {
                    let mut st = self.state.lock().unwrap();
                    st.status_state = p.state.clone();
                    st.active_task_id = p.task_id.clone();
                    st.active_step = p.active_step.clone();
                    st.step_index = p.step_index;
                    st.step_total = p.step_total;
                    st.privacy_label = p.privacy_label.clone();
                    if let Some(w) = p.is_elevated_admin_warning {
                        st.is_elevated_admin_warning = w;
                    }
                }
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://status", v);
                }
                self.emit_state_sync();
            }
            MessageType::CursorState => {
                let p: CursorStatePayload = env.parse_payload().map_err(|e| e.to_string())?;
                {
                    self.state.lock().unwrap().cursor = p.clone();
                }
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://cursor", v);
                }
                self.emit_state_sync();
            }
            MessageType::GuideAnnotate => {
                let mut p: GuideAnnotatePayload = env.parse_payload().map_err(|e| e.to_string())?;
                let map = self.latest_a11y.lock().unwrap();
                for ann in &mut p.annotations {
                    if ann.bounds.is_none() {
                        if let Some(tag) = &ann.target_tag {
                            if let Some(el) = map.get(tag) {
                                ann.bounds = Some(el.bounds.clone());
                            }
                        }
                    }
                }
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://guide", v);
                }
            }
            MessageType::GuideClear => {
                let p: GuideClearPayload = env.parse_payload().map_err(|e| e.to_string())?;
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://guide_clear", v);
                }
            }
            MessageType::SafetyConfirmRequest => {
                let p: SafetyConfirmRequestPayload =
                    env.parse_payload().map_err(|e| e.to_string())?;
                self.safety.lock().unwrap().register_confirm_request(p.clone());
                {
                    self.state.lock().unwrap().active_confirm_id = Some(p.confirm_id.clone());
                }
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://confirm_request", v);
                }
                self.emit_state_sync();
            }
            MessageType::ActionCommand => {
                let p: ActionCommandPayload = env.parse_payload().map_err(|e| e.to_string())?;
                self.execute_action_command(p);
            }
            MessageType::TelemetryClock => {
                let p: TelemetryClockPayload = env.parse_payload().map_err(|e| e.to_string())?;
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://telemetry", v);
                }
            }
            MessageType::Error => {
                let mut p: ErrorPayload = env.parse_payload().map_err(|e| e.to_string())?;
                p.message = scrub_secrets(&p.message);
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://error", v);
                }
            }
            MessageType::SpeechSay => {
                let mut p: SpeechSayPayload = env.parse_payload().map_err(|e| e.to_string())?;
                p.text = scrub_secrets(&p.text);
                {
                    self.state.lock().unwrap().active_step = Some(p.text.clone());
                }
                if let Ok(v) = serde_json::to_value(&p) {
                    self.sink.emit_json("openfall://speech_say", v);
                }
                self.emit_state_sync();
            }
            MessageType::LiveEvent | MessageType::Pong => {}
            _ => {}
        }
        Ok(())
    }

    pub fn execute_action_command(&self, payload: ActionCommandPayload) -> ActionResultPayload {
        let start = Instant::now();
        let active_mode = self.state.lock().unwrap().mode;
        let scope = self.state.lock().unwrap().perception_scope;
        let activity_label = payload.narration.as_deref()
            .map(scrub_secrets)
            .unwrap_or_else(|| format!("{:?}", payload.command.kind));
        self.sink.emit_json("openfall://action_activity", serde_json::json!({
            "action_id": &payload.action_id,
            "task_id": &payload.task_id,
            "label": &activity_label,
            "mode": payload.mode,
            "phase": "started",
        }));

        // Resolve tag -> bounds/coords and target label from latest a11y map
        let mut resolved_cmd: CommandAction = payload.command.clone();
        let mut target_label: Option<String> = None;
        let tag_opt = payload
            .target_tag
            .as_ref()
            .or(resolved_cmd.target_tag.as_ref());

        if let Some(tag) = tag_opt {
            if let Some(el) = self.latest_a11y.lock().unwrap().get(tag) {
                target_label = Some(format!("{} {}", el.role, el.name));
                if resolved_cmd.x.is_none() && resolved_cmd.y.is_none() {
                    resolved_cmd.x = Some(el.bounds.x + el.bounds.w / 2.0);
                    resolved_cmd.y = Some(el.bounds.y + el.bounds.h / 2.0);
                }
            } else if let Some(b) = &payload.target_bounds {
                if resolved_cmd.x.is_none() && resolved_cmd.y.is_none() {
                    resolved_cmd.x = Some(b.x + b.w / 2.0);
                    resolved_cmd.y = Some(b.y + b.h / 2.0);
                }
            }
        } else if let Some(b) = &payload.target_bounds {
            if resolved_cmd.x.is_none() && resolved_cmd.y.is_none() {
                resolved_cmd.x = Some(b.x + b.w / 2.0);
                resolved_cmd.y = Some(b.y + b.h / 2.0);
            }
        }

        let decision = self.safety.lock().unwrap().authorize_action(
            &payload,
            active_mode,
            target_label.as_deref(),
        );

        let result_payload = match decision {
            Err(safety_err) => {
                let msg = safety_err.to_string();
                self.emit_error("safety_blocked", &msg, false);
                ActionResultPayload {
                    action_id: payload.action_id,
                    task_id: Some(payload.task_id),
                    ok: false,
                    executed: false,
                    mode: payload.mode,
                    message: msg,
                    error_code: Some("safety_blocked".to_string()),
                    duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                    human_takeover: None,
                }
            }
            Ok(SafetyDecision::DryRunNoOp) => {
                let step_label = format!("Dry-run: {:?}", resolved_cmd.kind);
                let cursor_payload = CursorStatePayload {
                    state: CursorState::Acting,
                    x: resolved_cmd.x.or(Some(660.0)),
                    y: resolved_cmd.y.or(Some(350.0)),
                    label: Some(step_label.clone()),
                };
                {
                    let mut st = self.state.lock().unwrap();
                    st.cursor = cursor_payload.clone();
                    st.active_step = Some(step_label.clone());
                }
                if let Ok(v) = serde_json::to_value(&cursor_payload) {
                    self.sink.emit_json("openfall://cursor", v);
                }
                self.emit_state_sync();
                ActionResultPayload {
                    action_id: payload.action_id,
                    task_id: Some(payload.task_id),
                    ok: true,
                    executed: false,
                    mode: ExecutionMode::DryRun,
                    message: format!("dry_run simulated {:?}", resolved_cmd.kind),
                    error_code: None,
                    duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                    human_takeover: Some(false),
                }
            }
            Ok(SafetyDecision::Execute)
                if matches!(
                    resolved_cmd.kind,
                    CommandKind::Say | CommandKind::Done | CommandKind::Abort
                ) =>
            {
                let msg_text = resolved_cmd
                    .text
                    .as_deref()
                    .map(scrub_secrets)
                    .unwrap_or_default();
                if !msg_text.is_empty() {
                    {
                        self.state.lock().unwrap().active_step = Some(msg_text.clone());
                    }
                    if matches!(resolved_cmd.kind, CommandKind::Say | CommandKind::Done) {
                        self.sink.emit_json(
                            "openfall://speech_say",
                            serde_json::json!({ "text": msg_text, "interrupt": false }),
                        );
                    }
                    self.emit_state_sync();
                }
                ActionResultPayload {
                    action_id: payload.action_id,
                    task_id: Some(payload.task_id),
                    ok: true,
                    executed: true,
                    mode: active_mode,
                    message: if msg_text.is_empty() {
                        format!("{:?}", resolved_cmd.kind)
                    } else {
                        msg_text
                    },
                    error_code: None,
                    duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                    human_takeover: Some(false),
                }
            }
            Ok(SafetyDecision::Execute) => {
                let target = if scope == PerceptionScope::PrivateApp {
                    let bound = self.private_target.lock().unwrap().clone();
                    if bound.is_none() {
                        let msg = "private_app mode has no bound PrivateTarget (fail-closed)"
                            .to_string();
                        self.emit_error("target_mismatch", &msg, false);
                        let result = ActionResultPayload {
                                action_id: payload.action_id,
                                task_id: Some(payload.task_id),
                                ok: false,
                                executed: false,
                                mode: active_mode,
                                message: msg,
                                error_code: Some("target_mismatch".to_string()),
                                duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                                human_takeover: None,
                        };
                        self.emit_action_activity(&result, &activity_label);
                        let _ = self.send_envelope(MessageType::ActionResult, &result);
                        return result;
                    }
                    bound
                } else if active_mode == ExecutionMode::Background && self.state.lock().unwrap().native_engine {
                    self.background_target.lock().unwrap().clone()
                } else {
                    None
                };
                match self
                    .driver
                    .execute_action(active_mode, &resolved_cmd, target.as_ref())
                {
                    Ok(outcome) => {
                        if outcome.human_takeover {
                            let _ = self.trigger_stop(StopReason::HumanTakeover, false);
                        }
                        ActionResultPayload {
                            action_id: payload.action_id,
                            task_id: Some(payload.task_id),
                            ok: if self.state.lock().unwrap().native_engine { outcome.executed && !outcome.human_takeover } else { true },
                            executed: outcome.executed,
                            mode: active_mode,
                            message: outcome.message,
                            error_code: if outcome.human_takeover {
                                Some("human_takeover".to_string())
                            } else {
                                None
                            },
                            duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                            human_takeover: Some(outcome.human_takeover),
                        }
                    }
                    Err(DriverError::TargetMismatch { expected, actual }) => {
                        let msg = format!("target mismatch: expected {expected}, active {actual}");
                        self.emit_error("target_mismatch", &msg, false);
                        ActionResultPayload {
                            action_id: payload.action_id,
                            task_id: Some(payload.task_id),
                            ok: false,
                            executed: false,
                            mode: active_mode,
                            message: msg,
                            error_code: Some("target_mismatch".to_string()),
                            duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                            human_takeover: None,
                        }
                    }
                    Err(e) => {
                        let msg = scrub_secrets(&e.to_string());
                        self.emit_error("driver_error", &msg, false);
                        ActionResultPayload {
                            action_id: payload.action_id,
                            task_id: Some(payload.task_id),
                            ok: false,
                            executed: false,
                            mode: active_mode,
                            message: msg,
                            error_code: Some("driver_error".to_string()),
                            duration_ms: start.elapsed().as_secs_f64() * 1000.0,
                            human_takeover: None,
                        }
                    }
                }
            }
        };

        self.emit_action_activity(&result_payload, &activity_label);
        let _ = self.send_envelope(MessageType::ActionResult, &result_payload);
        result_payload
    }

    fn emit_action_activity(&self, result: &ActionResultPayload, label: &str) {
        self.sink.emit_json("openfall://action_activity", serde_json::json!({
            "action_id": &result.action_id,
            "task_id": &result.task_id,
            "label": label,
            "mode": result.mode,
            "phase": "finished",
            "ok": result.ok,
            "executed": result.executed,
            "duration_ms": result.duration_ms,
            "human_takeover": result.human_takeover,
        }));
    }
}

/// Spawns the loopback WebSocket client loop connecting to Brain (`ws://127.0.0.1:<port>/v1/session`).
pub fn spawn_ws_client(core: Arc<OpenfallCore>, ws_url: String) {
    tokio::spawn(async move {
        let valid_url = match validate_loopback_ws_url(&ws_url) {
            Ok(u) => u,
            Err(e) => {
                core.emit_error("non_loopback_ws", &e, true);
                return;
            }
        };

        loop {
            match connect_async(&valid_url).await {
                Ok((ws_stream, _)) => {
                    let (mut write, mut read) = ws_stream.split();
                    let (tx, mut rx) = mpsc::unbounded_channel::<OutboundWsMsg>();
                    *core.ws_tx.lock().unwrap() = Some(tx);

                    let hello = core.build_hello_payload();
                    let _ = core.send_envelope(MessageType::SessionHello, &hello);

                    let write_task = tokio::spawn(async move {
                        while let Some(msg) = rx.recv().await {
                            let ws_msg = match msg {
                                OutboundWsMsg::Text(t) => Message::Text(t.into()),
                                OutboundWsMsg::Binary(b) => Message::Binary(b.into()),
                            };
                            if write.send(ws_msg).await.is_err() {
                                break;
                            }
                        }
                    });

                    while let Some(item) = read.next().await {
                        match item {
                            Ok(Message::Text(txt)) => {
                                if let Err(e) = core.handle_inbound_json(&txt) {
                                    core.emit_error("protocol_error", &e, false);
                                }
                            }
                            Ok(Message::Close(_)) => break,
                            Err(_) => break,
                            _ => {}
                        }
                    }

                    write_task.abort();
                    *core.ws_tx.lock().unwrap() = None;
                    {
                        let mut st = core.state.lock().unwrap();
                        st.connected = false;
                        st.session_id = None;
                    }
                    core.emit_state_sync();
                }
                Err(_) => {}
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    });
}

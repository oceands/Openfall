use crate::driver::{DriverError, OsDriver, PerceptionSnapshot, PrivateTarget};
use crate::keyring_store::scrub_secrets;
use crate::protocol::{
    A11yElement, ActionCommandPayload, ActionResultPayload, CommandAction, CursorState,
    CursorStatePayload, ErrorPayload, ExecutionMode, GuideClearPayload, PerceptionScope,
    SessionSetConfigPayload, StopReason, VoiceState,
};
use crate::safety_client::{SafetyClient, SafetyDecision};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppStateSnapshot {
    pub connected: bool,
    #[serde(default)]
    pub preferences: crate::preferences::DesktopPreferences,
    #[serde(default)]
    pub app_version: String,
    #[serde(default)]
    pub available_update: Option<serde_json::Value>,
    pub mode: ExecutionMode,
    pub drive_opt_in: bool,
    pub provider: String,
    #[serde(default)]
    pub custom_endpoint: Option<String>,
    pub model: String,
    pub stt_backend: String,
    pub perception_scope: PerceptionScope,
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
            connected: true,
            preferences: crate::preferences::DesktopPreferences::default(),
            app_version: env!("CARGO_PKG_VERSION").into(),
            available_update: None,
            mode: ExecutionMode::Background,
            drive_opt_in: false,
            provider: "demo".to_string(),
            custom_endpoint: None,
            model: "demo:scripted".to_string(),
            stt_backend: "local_whisper".to_string(),
            perception_scope: PerceptionScope::FullscreenPixels,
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

pub struct OpenfallCore {
    pub state: Mutex<AppStateSnapshot>,
    pub safety: Mutex<SafetyClient>,
    pub driver: Arc<dyn OsDriver>,
    pub sink: Arc<dyn EventSink>,
    pub private_target: Mutex<Option<PrivateTarget>>,
    pub background_target: Mutex<Option<PrivateTarget>>,
    pub latest_a11y: Mutex<HashMap<String, A11yElement>>,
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
        self.emit_state_sync();
        Ok(())
    }

    pub fn set_config(
        &self,
        cfg: SessionSetConfigPayload,
        drive_opt_in: Option<bool>,
    ) -> Result<(), String> {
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
            if let Some(stt) = &cfg.stt_backend {
                st.stt_backend = stt.clone();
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
        self.emit_state_sync();
        Ok(())
    }

    pub fn set_voice_state(&self, state: VoiceState) -> Result<(), String> {
        {
            let mut st = self.state.lock().unwrap();
            match state {
                VoiceState::PttStart => {
                    st.ptt_active = true;
                    st.cursor.state = CursorState::Listening;
                }
                VoiceState::PttStop => {
                    st.ptt_active = false;
                    if st.cursor.state == CursorState::Listening {
                        st.cursor.state = CursorState::Thinking;
                    }
                }
            }
        }
        self.emit_state_sync();
        Ok(())
    }

    pub fn emit_audio_level(&self, rms: f64) {
        self.sink.emit_json(
            "openfall://audio_level",
            serde_json::json!({"level": rms, "vad_active": rms >= 0.015}),
        );
    }

    pub fn respond_confirm(
        &self,
        confirm_id: String,
        approved: bool,
        _reason: Option<String>,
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
        Ok(())
    }

    pub fn trigger_stop(&self, reason: StopReason, _emergency: bool) -> Result<(), String> {
        let _ = self.driver.release_all_held_keys();
        self.safety.lock().unwrap().clear_all_confirmations();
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

    pub fn publish_snapshot(&self, snap: &PerceptionSnapshot) {
        let elements = snap
            .a11y_tree
            .as_ref()
            .map(|tree| {
                tree.elements
                    .iter()
                    .filter(|element| !element.is_password)
                    .cloned()
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        *self.latest_a11y.lock().unwrap() = elements
            .iter()
            .map(|element| (element.tag.clone(), element.clone()))
            .collect();
        {
            let mut state = self.state.lock().unwrap();
            state.a11y_elements = elements;
            state.is_elevated_admin_warning = snap.frame_meta.is_elevated_admin;
        }
        self.emit_state_sync();
    }

    pub fn execute_action_command(&self, payload: ActionCommandPayload) -> ActionResultPayload {
        let start = Instant::now();
        let active_mode = self.state.lock().unwrap().mode;
        let scope = self.state.lock().unwrap().perception_scope;
        let activity_label = payload
            .narration
            .as_deref()
            .map(scrub_secrets)
            .unwrap_or_else(|| format!("{:?}", payload.command.kind));
        self.sink.emit_json(
            "openfall://action_activity",
            serde_json::json!({
                "action_id": &payload.action_id,
                "task_id": &payload.task_id,
                "label": &activity_label,
                "mode": payload.mode,
                "phase": "started",
            }),
        );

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
            Ok(SafetyDecision::Execute) => {
                let target = if scope == PerceptionScope::PrivateApp {
                    let bound = self.private_target.lock().unwrap().clone();
                    if bound.is_none() {
                        let msg =
                            "private_app mode has no bound PrivateTarget (fail-closed)".to_string();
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
                        return result;
                    }
                    bound
                } else if active_mode == ExecutionMode::Background {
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
                            ok: outcome.executed && !outcome.human_takeover,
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
        result_payload
    }

    fn emit_action_activity(&self, result: &ActionResultPayload, label: &str) {
        self.sink.emit_json(
            "openfall://action_activity",
            serde_json::json!({
                "action_id": &result.action_id,
                "task_id": &result.task_id,
                "label": label,
                "mode": result.mode,
                "phase": "finished",
                "ok": result.ok,
                "executed": result.executed,
                "duration_ms": result.duration_ms,
                "human_takeover": result.human_takeover,
            }),
        );
    }
}

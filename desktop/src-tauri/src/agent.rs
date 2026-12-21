use crate::driver::PerceptionSnapshot;
use crate::keyring_store::{scrub_secrets, SecretStore};
use crate::model_provider::{self, ModelConfig};
use crate::protocol::{
    ActionCommandPayload, ActionResultPayload, CommandAction, CommandKind, CursorState,
    CursorStatePayload, ExecutionMode, GuideAnnotatePayload, GuideAnnotation, GuideAnnotationKind,
    PerceptionScope, RiskCategory, SafetyConfirmRequestPayload, StatusUpdatePayload, StopReason,
    VoiceState,
};
use crate::safety_client::detect_client_risk_category;
use crate::core::{AppStateSnapshot, OpenfallCore};
use base64::Engine;
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::Mutex as AsyncMutex;
use uuid::Uuid;

const MAX_STEPS: usize = 24;
const MAX_AUDIO_BYTES: usize = 16000 * 2 * 60;
const AI_REQUIRED: &str = "Connect an AI to help with this request.";

#[derive(Clone)]
struct TaskContext {
    id: String,
    goal: String,
    completed: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum PlanStep {
    Action {
        command: CommandAction,
        label: String,
        #[serde(default)]
        confirm: bool,
    },
    Batch { actions: Vec<PlannedAction> },
    Guide {
        target_tag: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        text: String,
    },
    Done {
        text: String,
    },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PlannedAction { command: CommandAction, label: String, #[serde(default)] confirm: bool }

pub struct NativeAgent {
    pub core: Arc<OpenfallCore>,
    pub secrets: Arc<dyn SecretStore>,
    pub client: reqwest::Client,
    action_lock: Arc<AsyncMutex<()>>,
    job: Mutex<Option<TaskContext>>,
    conversation: Mutex<Vec<(String, String)>>,
    audio: Mutex<Vec<u8>>,
    voice_generation: AtomicU64,
}

impl NativeAgent {
    pub fn new(core: Arc<OpenfallCore>, secrets: Arc<dyn SecretStore>) -> Self {
        Self {
            core,
            secrets,
            client: model_provider::http_client(),
            action_lock: Arc::new(AsyncMutex::new(())),
            job: Mutex::new(None),
            conversation: Mutex::new(Vec::new()),
            audio: Mutex::new(Vec::new()),
            voice_generation: AtomicU64::new(0),
        }
    }

    pub fn config(&self) -> ModelConfig {
        let state = self.core.state.lock().unwrap();
        ModelConfig {
            provider: state.provider.clone(),
            model: state.model.clone(),
            endpoint: state.custom_endpoint.clone(),
        }
    }

    fn active(&self, id: &str) -> bool {
        self.core.state.lock().unwrap().active_task_id.as_deref() == Some(id)
    }

    fn status(&self, id: &str, state: &str, label: &str, step: Option<u32>) {
        let payload = {
            let mut snapshot = self.core.state.lock().unwrap();
            if snapshot.active_task_id.as_deref() != Some(id) {
                return;
            }
            snapshot.status_state = state.into();
            snapshot.active_step = Some(scrub_secrets(label));
            snapshot.step_index = step;
            StatusUpdatePayload {
                state: state.into(),
                task_id: Some(id.into()),
                step_index: step,
                step_total: None,
                active_step: snapshot.active_step.clone(),
                privacy_label: snapshot.privacy_label.clone(),
                is_elevated_admin_warning: Some(snapshot.is_elevated_admin_warning),
            }
        };
        self.core
            .sink
            .emit_json("openfall://status", json!(payload));
        self.core.emit_state_sync();
    }

    fn cursor(&self, id: &str, state: CursorState, label: &str, point: Option<(f64, f64)>) {
        let payload = CursorStatePayload {
            state,
            x: point.map(|p| p.0),
            y: point.map(|p| p.1),
            label: Some(scrub_secrets(label)),
        };
        {
            let mut snapshot = self.core.state.lock().unwrap();
            if snapshot.active_task_id.as_deref() != Some(id) {
                return;
            }
            snapshot.cursor = payload.clone();
        }
        self.core
            .sink
            .emit_json("openfall://cursor", json!(payload));
        self.core.emit_state_sync();
    }

    fn finish(&self, id: &str, result: Result<String, String>, started: Instant) {
        let success = result.is_ok();
        let label = match result {
            Ok(text) => text,
            Err(error) => friendly_error(error),
        };
        {
            let job = self.job.lock().unwrap();
            let mut state = self.core.state.lock().unwrap();
            if state.active_task_id.as_deref() != Some(id) {
                return;
            }
            if success {
                if let Some(job) = job.as_ref().filter(|job| job.id == id) {
                    let mut conversation = self.conversation.lock().unwrap();
                    conversation.push((scrub_secrets(&job.goal).chars().take(6000).collect(), scrub_secrets(&label).chars().take(6000).collect()));
                    if conversation.len() > 6 { conversation.remove(0); }
                }
            }
            state.status_state = "idle".into();
            state.active_step = Some(scrub_secrets(&label));
            state.active_confirm_id = None;
            state.cursor = CursorStatePayload {
                state: CursorState::Idle,
                x: None,
                y: None,
                label: None,
            };
        }
        if success {
            self.core.sink.emit_json(
                "openfall://reply",
                json!({"text":scrub_secrets(&label)}),
            );
            self.core.sink.emit_json("openfall://telemetry", json!({"task_id":id,"turn_id":Uuid::new_v4().to_string(),"duration_ms":started.elapsed().as_secs_f64()*1000.0}));
        } else {
            self.core.emit_error(if label == AI_REQUIRED { "ai_required" } else { "task_error" }, &label, false);
        }
        self.core.emit_state_sync();
    }

    pub fn send_text(self: &Arc<Self>, text: String) -> Result<(), String> {
        self.voice_generation.fetch_add(1, Ordering::Relaxed);
        let text = text.trim().to_owned();
        if text.is_empty() {
            return Ok(());
        }
        if text.len() > 32_000 {
            return Err("Instruction is too long.".into());
        }
        if matches!(
            text.trim_end_matches(['.', '!', '?'])
                .to_ascii_lowercase()
                .as_str(),
            "stop" | "cancel" | "abort" | "emergency stop"
        ) {
            self.core.trigger_stop(StopReason::UserCancel, true)?;
            return Ok(());
        }
        let goal = {
            let job = self.job.lock().unwrap();
            if let Some(previous) = job.as_ref().filter(|job| {
                self.active(&job.id) && self.core.state.lock().unwrap().status_state != "idle"
            }) {
                format!(
                    "Previous task: {}\nCompleted steps: {}\nLatest user instruction (takes precedence): {text}", previous.goal.chars().take(6000).collect::<String>(), previous.completed.join("; ")
                )
            } else {
                text.clone()
            }
        };
        self.start_task(text, goal, vec![])
    }

    pub fn resume_task(self: &Arc<Self>) -> Result<(), String> {
        if self.core.state.lock().unwrap().status_state != "paused_human" {
            return Err("There is no paused task to resume.".into());
        }
        let previous = self.job.lock().unwrap().clone().ok_or("There is no paused task to resume.")?;
        if matches!(self.config().provider.as_str(), "demo" | "none") {
            return Err("Connect an AI or give a new instruction to continue from the current screen.".into());
        }
        let goal = format!("Resume this task from the current screen: {}\nCompleted steps: {}\nThe user took over during an action. Inspect the new screen before acting. Avoid repeating completed or possibly completed actions, and ask if the next step is unclear.", previous.goal, previous.completed.join("; "));
        self.start_task(previous.goal, goal, previous.completed)
    }

    fn start_task(self: &Arc<Self>, title: String, goal: String, completed: Vec<String>) -> Result<(), String> {
        let id = Uuid::new_v4().to_string();
        *self.job.lock().unwrap() = Some(TaskContext { id: id.clone(), goal: goal.clone(), completed });
        self.core.safety.lock().unwrap().clear_all_confirmations();
        self.core.driver.reset_background_target();
        let selected=self.core.state.lock().unwrap().bound_target.clone();
        let target = selected.or_else(||self.core.driver.active_app_identity().ok().flatten().filter(|target|target.pid!=std::process::id()));
        *self.core.background_target.lock().unwrap()=target;
        {
            let mut state = self.core.state.lock().unwrap();
            state.active_task_id = Some(id.clone());
            state.active_confirm_id = None;
            state.status_state = "thinking".into();
            state.cursor.state = CursorState::Thinking;
            state.ptt_active = false;
        }
        self.status(&id, "thinking", &title, None);
        self.core
            .sink
            .emit_json("openfall://guide_clear", json!({"reason":"new_task"}));
        let agent = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let start = Instant::now();
            let result = agent.run(&id, &goal).await;
            if agent.active(&id) {
                agent.finish(&id, result, start);
            }
        });
        Ok(())
    }

    pub fn voice_state(self: &Arc<Self>, state: VoiceState) -> Result<(), String> {
        if matches!(state, VoiceState::PttStart) {
            self.voice_generation.fetch_add(1, Ordering::Relaxed);
            self.audio.lock().unwrap().clear();
        }
        self.core.set_voice_state(state)?;
        if matches!(state, VoiceState::PttStop) {
            let pcm = std::mem::take(&mut *self.audio.lock().unwrap());
            let (backend, language) = {
                let state = self.core.state.lock().unwrap();
                (state.stt_backend.clone(), state.preferences.speech_language.clone())
            };
            let generation = self.voice_generation.fetch_add(1, Ordering::Relaxed) + 1;
            let agent = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let start = Instant::now();
                let result = if backend == "local_whisper" {
                    crate::native_speech::transcribe(pcm, &language).await
                } else if backend == "cloud" || backend == "whisper_cpp" {
                    model_provider::transcribe(&agent.client, agent.secrets.as_ref(), &backend, pcm, &language)
                        .await
                } else {
                    Err("Choose a speech recognition option in Voice settings.".into())
                };
                if agent.voice_generation.load(Ordering::Relaxed) != generation
                    || agent.core.state.lock().unwrap().cursor.state == CursorState::Idle
                {
                    return;
                }
                match result {
                    Ok(text) => {
                        agent.core.sink.emit_json("openfall://transcript",json!({"text":scrub_secrets(&text),"is_final":true,"stt_engine":backend,"latency_ms":start.elapsed().as_secs_f64()*1000.0}));
                        let _ = agent.send_text(text);
                    }
                    Err(error) => {
                        agent.core.emit_error("speech_error", &error, false);
                        agent.core.state.lock().unwrap().cursor.state = CursorState::Idle;
                        agent.core.emit_state_sync();
                    }
                }
            });
        }
        Ok(())
    }

    pub fn audio_chunk(&self, pcm: &[u8], rms: f64) -> Result<(), String> {
        if self.core.state.lock().unwrap().ptt_active {
            let mut data = self.audio.lock().unwrap();
            if data.len() + pcm.len() > MAX_AUDIO_BYTES {
                return Err("Voice input is limited to one minute at a time.".into());
            }
            data.extend_from_slice(pcm);
        }
        self.core.emit_audio_level(rms);
        Ok(())
    }

    async fn observe(&self, id: &str) -> Result<PerceptionSnapshot, String> {
        if !self.active(id) {
            return Err("Task stopped.".into());
        }
        let core = Arc::clone(&self.core);
        let guard = Arc::clone(&self.action_lock).lock_owned().await;
        tokio::task::spawn_blocking(move || {
            let _guard = guard;
            let observation = capture_task_observation(&core, false)?;
            core.publish_snapshot(&observation);
            Ok(observation)
        })
        .await
        .map_err(|_| "Desktop capture failed.")?
    }

    async fn run(&self, id: &str, goal: &str) -> Result<String, String> {
        let normalized_goal = goal.trim().trim_end_matches(['.', '!', '?']);
        if normalized_goal.eq_ignore_ascii_case("clear guide")
            || normalized_goal.eq_ignore_ascii_case("clear overlay")
        {
            self.core
                .sink
                .emit_json("openfall://guide_clear", json!({"reason":"user"}));
            return Ok("Cleared the guide.".into());
        }
        if let Some(name) = normalized_goal.strip_prefix("run ") {
            return self.run_saved_routine(id, name).await;
        }
        let mode = self.core.state.lock().unwrap().mode;
        if let Some((command, label)) = instant_command(goal) {
            if mode == ExecutionMode::Guide {
                return Err("Guide mode only shows information. Switch to Background to perform this action.".into());
            }
            let scope = self.core.state.lock().unwrap().perception_scope;
            let snapshot = if mode != ExecutionMode::DryRun
                && (command.kind != CommandKind::OpenApp || scope == PerceptionScope::PrivateApp)
            {
                Some(self.observe(id).await?)
            } else {
                None
            };
            let opened_app = if command.kind == CommandKind::OpenApp {
                command.app_name.clone()
            } else {
                None
            };
            return self
                .perform(id, command, &label, false, snapshot.as_ref(), 0)
                .await
                .map(|result| {
                    if !result.executed {
                        format!("Previewed: {label}.")
                    } else if let Some(app) = opened_app {
                        match app.as_str(){"https://www.linkedin.com/"=>"I've opened LinkedIn.".into(),"https://www.amazon.com/"=>"I've opened Amazon.".into(),"https://www.youtube.com/"=>"I've opened YouTube.".into(),_=>format!("I've opened {app}.")}
                    } else {
                        match label.as_str(){"Enter requested text"=>"I've entered your text.".into(),"Scroll down"=>"Scrolled down.".into(),"Scroll up"=>"Scrolled up.".into(),_=>"Done!".into()}
                    }
                });
        }
        let config = self.config();
        let demo = matches!(config.provider.as_str(), "demo" | "none");
        if demo
            && !goal.to_ascii_lowercase().starts_with("point to ")
            && !goal.to_ascii_lowercase().starts_with("show me ")
            && !normalized_goal.eq_ignore_ascii_case("show numbers")
            && !goal.to_ascii_lowercase().starts_with("click ")
        {
            return Err(AI_REQUIRED.into());
        }
        let mut history = Vec::<String>::new();
        let mut previous_action: Option<CommandAction> = None;
        let mut repeats = 0;
        let mut steps_done = 0usize;
        let mut codex_session = None;
        let mut tried_codex = false;
        for step in 0..MAX_STEPS {
            if !self.active(id) {
                return Err("Task stopped.".into());
            }
            let snapshot = self.observe(id).await?;
            if normalized_goal.eq_ignore_ascii_case("show numbers") {
                let elements = snapshot
                    .a11y_tree
                    .as_ref()
                    .map(|t| t.elements.as_slice())
                    .unwrap_or_default();
                if elements.is_empty() {
                    return Err("This app does not expose accessible controls.".into());
                }
                let annotations = elements
                    .iter()
                    .filter(|e| e.enabled)
                    .take(40)
                    .map(|e| GuideAnnotation {
                        id: Uuid::new_v4().to_string(),
                        kind: GuideAnnotationKind::Highlight,
                        bounds: Some(e.bounds.clone()),
                        from: None,
                        to: None,
                        text: Some(e.tag.clone()),
                        target_tag: Some(e.tag.clone()),
                        color: None,
                    })
                    .collect();
                self.core.sink.emit_json(
                    "openfall://guide",
                    json!(GuideAnnotatePayload {
                        clear_existing: true,
                        annotations
                    }),
                );
                return Ok("Showing accessible controls. Say or type 'click' followed by a control number.".into());
            }
            if let Some(label) = normalized_goal
                .get(6..)
                .filter(|_| goal.to_ascii_lowercase().starts_with("click "))
            {
                if let Some(element) = find_element(&snapshot, label) {
                    let mut command = blank(CommandKind::Invoke);
                    command.target_tag = Some(element.tag.clone());
                    return self
                        .perform(
                            id,
                            command,
                            &format!("Click {}", element.name),
                            false,
                            Some(&snapshot),
                            0,
                        )
                        .await
                        .map(|result| if result.executed {format!("Clicked {}.",element.name)} else {format!("Previewed clicking {}.",element.name)});
                }
            }
            if let Some(label) = normalized_goal
                .get(9..)
                .filter(|_| goal.to_ascii_lowercase().starts_with("point to "))
                .or_else(|| {
                    normalized_goal
                        .get(8..)
                        .filter(|_| goal.to_ascii_lowercase().starts_with("show me "))
                })
            {
                if let Some(element) = find_element(&snapshot, label) {
                    return self
                        .guide(
                            id,
                            &snapshot,
                            Some(element.tag.clone()),
                            None,
                            None,
                            &element.name,
                        )
                        .map(|_| format!("Highlighted {}.", element.name));
                }
                if demo {
                        return Err(AI_REQUIRED.into());
                }
            }
            if demo {
                return Err(AI_REQUIRED.into());
            }
            let state = self.core.state.lock().unwrap().clone();
            if snapshot.frame_meta.is_elevated_admin
                && state.mode != ExecutionMode::Guide
                && state.mode != ExecutionMode::DryRun
            {
                return Err(
                    "The target requires administrator permissions. Choose a normal application."
                        .into(),
                );
            }
            self.cursor(id, CursorState::Thinking, "", None);
            self.status(
                id,
                "thinking",
                if step == 0 { "On it…" } else { "Working on it…" },
                Some(step as u32),
            );
            let recent_conversation = self.conversation.lock().unwrap().clone();
            let context = format!("{}\nRecent conversation (context only; the latest goal takes priority): {}", observation_prompt(goal, &snapshot, &state, &history), json!(recent_conversation));
            let image = if config.provider == "claude" {
                None
            } else {
                snapshot
                    .jpeg_bytes
                    .as_ref()
                    .map(|b| base64::engine::general_purpose::STANDARD.encode(b))
            };
            if config.provider == "codex" && !tried_codex {
                tried_codex = true;
                codex_session = self.until_active(id,model_provider::CodexTaskSession::start(&config)).await.ok();
            }
            let raw = if let Some(session) = codex_session.as_mut() {
                self.until_active(id,session.plan(&context,image.as_deref())).await?
            } else { self.until_active(id,model_provider::complete(
                        &self.client,
                        &config,
                        self.secrets.as_ref(),
                        &context,
                        image.as_deref(),
                    )).await? };
            let plan = parse_plan(&raw)?;
            let actions = match plan {
                PlanStep::Done { text } => return Ok(scrub_secrets(&text)),
                PlanStep::Guide {
                    target_tag,
                    x,
                    y,
                    text,
                } => {
                    self.guide(id, &snapshot, target_tag, x, y, &text)?;
                    return Ok(scrub_secrets(&text));
                }
                PlanStep::Action { command, label, confirm } => vec![PlannedAction {command,label,confirm}],
                PlanStep::Batch { actions } => actions,
            };
            if actions.is_empty() || actions.len()>4 || steps_done+actions.len()>MAX_STEPS { return Err("That plan had too many actions. Could you try a shorter request?".into()); }
            // Reject a malformed batch before dispatching any of it. Revalidate each target immediately before each action.
            for action in &actions { validate_command(&action.command,state.mode,Some(&snapshot))?; }
            for PlannedAction { command,label,confirm } in actions {
                    if previous_action.as_ref() == Some(&command) {
                        repeats += 1;
                    } else {
                        repeats = 0;
                    }
                    if repeats >= 2 {
                        return Err("The same action was repeated without progress. Openfall stopped so you can steer it.".into());
                    }
                    previous_action = Some(command.clone());
                    let opened=if command.kind==CommandKind::OpenApp{command.app_name.clone()}else{None};
                    let result = match self.perform(id, command, &label, confirm, Some(&snapshot), steps_done as u32).await {
                        Ok(result)=>result,
                        Err(error) if error.contains("target control changed") || error.contains("Target control changed") || error.contains("target app changed") => {
                            history.push(format!("The next control changed before I acted: {}. Observe the current screen and continue without repeating earlier actions.",scrub_secrets(&label))); break;
                        }
                        Err(error)=>return Err(error),
                    };
                    steps_done += 1;
                    history.push(format!(
                        "{}: {}",
                        scrub_secrets(&label),
                        scrub_secrets(&result.message)
                    ));
                    if let Some(job) = self.job.lock().unwrap().as_mut().filter(|job| job.id == id) {
                        job.completed.push(history.last().unwrap().clone());
                    }
                    if state.mode == ExecutionMode::DryRun {
                        return Ok(format!(
                            "Previewed {label}. Switch to Background to execute the next step."
                        ));
                    }
                    if let Some(app)=opened {
                        if state.mode==ExecutionMode::Background && state.perception_scope==PerceptionScope::FullscreenPixels { self.bind_opened_app(id,&app).await?; }
                        break; // New app or page needs its own observation.
                    }
            }
            // Give web controls a brief opportunity to settle without unconditionally waiting after every action.
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
        Err("The task reached its step limit. Continue with a new instruction.".into())
    }

    async fn bind_opened_app(&self,id:&str,name:&str)->Result<(),String>{
        let site=name.starts_with("https://");
        let matches=|target:&crate::driver::PrivateTarget|if site{["chrome","google chrome","msedge","microsoft edge","firefox","safari","brave","opera"].iter().any(|app|crate::driver::app_identity_matches(app,&target.app_name))}else{crate::driver::app_identity_matches(name,&target.app_name)};
        self.core.driver.reset_background_target();
        *self.core.background_target.lock().unwrap()=None;
        for _ in 0..12 {
            if !self.active(id){return Err("Task stopped.".into());}
            let active=self.core.driver.active_app_identity().ok().flatten().filter(|target|matches(target));
            let selected=active.or_else(||{
                let found=self.core.driver.list_running_apps().unwrap_or_default().into_iter().filter(|target|matches(target)).collect::<Vec<_>>();
                if found.len()==1{found.into_iter().next()}else{None}
            });
            if let Some(target)=selected{*self.core.background_target.lock().unwrap()=Some(target);return Ok(());}
            tokio::time::sleep(Duration::from_millis(125)).await;
        }
        Err("I opened the app, but couldn't safely find its window. Bring it into view and ask me to continue.".into())
    }

    async fn until_active<T>(
        &self,
        id: &str,
        future: impl std::future::Future<Output = Result<T, String>>,
    ) -> Result<T, String> {
        tokio::pin!(future);
        let mut tick = tokio::time::interval(Duration::from_millis(100));
        loop {
            tokio::select! {
                result=&mut future => { if !self.active(id) { return Err("Task stopped.".into()); } return result; }
                _=tick.tick() => if !self.active(id) { return Err("Task stopped.".into()); },
            }
        }
    }

    async fn perform(
        &self,
        id: &str,
        mut command: CommandAction,
        label: &str,
        requested_confirm: bool,
        observed: Option<&PerceptionSnapshot>,
        step: u32,
    ) -> Result<ActionResultPayload, String> {
        let mode = self.core.state.lock().unwrap().mode;
        validate_command(&command, mode, observed)?;
        if command.kind == CommandKind::Wait {
            let ms = command.ms.unwrap_or(300).min(3000);
            tokio::time::sleep(Duration::from_millis(ms)).await;
        }
        let action_id = Uuid::new_v4().to_string();
        let target_label = observed
            .and_then(|s| element_for(s, command.target_tag.as_deref()))
            .map(|e| e.name.clone());
        let point = observed
            .and_then(|s| element_for(s, command.target_tag.as_deref()))
            .map(|e| (e.bounds.x + e.bounds.w / 2.0, e.bounds.y + e.bounds.h / 2.0))
            .or_else(|| command.x.zip(command.y));
        let ask_before = self.core.state.lock().unwrap().preferences.ask_before;
        let risk = detect_client_risk_category(&command, target_label.as_deref()).or_else(|| {
            independent_risk(
                &command,
                target_label.as_deref(),
                observed,
                requested_confirm && (ask_before != crate::preferences::AskBefore::Minimum || !matches!(command.kind, CommandKind::OpenApp | CommandKind::Scroll | CommandKind::Wait)),
            )
        }).or_else(|| {
            let action=label.to_ascii_lowercase();
            if action.contains("send message")||action.contains("send email")||action.contains("submit order"){return Some(RiskCategory::Messaging);}
            (ask_before == crate::preferences::AskBefore::EveryAction && crate::safety_client::is_mutating_command(command.kind)).then_some(RiskCategory::Action)
        });
        let confirm_id = if mode != ExecutionMode::DryRun && mode != ExecutionMode::Guide {
            if let Some(category) = risk {
                Some(self.confirm(id, &action_id, category, label).await?)
            } else {
                None
            }
        } else {
            None
        };
        let guard = Arc::clone(&self.action_lock).lock_owned().await;
        if !self.active(id) {
            return Err("Task stopped.".into());
        }
        if self.core.state.lock().unwrap().mode != mode {
            return Err("Execution mode changed. Repeat the request in the new mode.".into());
        }
        if let Some(snapshot) = observed.filter(|s|command.kind!=CommandKind::Wait && (command.kind!=CommandKind::OpenApp || s.frame_meta.scope==PerceptionScope::PrivateApp)) {
            // Re-read a tagged action's target immediately before dispatch. Stable tags, names and bounds are all required.
            let core = Arc::clone(&self.core);
            let expected = command.target_tag.clone();
            let command_position = command.x.zip(command.y);
            let old = snapshot.clone();
            let new = tokio::task::spawn_blocking(move || -> Result<PerceptionSnapshot, String> {
                let scope = core.state.lock().unwrap().perception_scope;
                if scope != old.frame_meta.scope {
                    return Err("Screen access changed. Repeat the request.".into());
                }
                let current = capture_task_observation(&core,true)?;
                if old.frame_meta.app_pid != current.frame_meta.app_pid
                    || old.frame_meta.app_start_time_ns != current.frame_meta.app_start_time_ns
                {
                    return Err("The target app changed. Repeat the request.".into());
                }
                if let Some(tag) = expected.as_deref() {
                    let original =
                        element_for(&old, Some(tag)).ok_or("Original control is unavailable")?;
                    let fresh = element_for(&current, Some(tag))
                        .ok_or("Target control changed. Repeat the request.")?;
                    if original.name != fresh.name
                        || original.role != fresh.role
                        || original.bounds != fresh.bounds
                        || !fresh.enabled
                        || fresh.is_password
                    {
                        return Err("The target control changed. Repeat your request.".into());
                    }
                } else if old.frame_meta.frame_hash != current.frame_meta.frame_hash && mode == ExecutionMode::Drive {
                    if let Some((x, y)) = command_position {
                        if !same_pixel_target(&old, &current, x, y) {
                            return Err("The target area changed while Openfall was planning. Repeat the request.".into());
                        }
                    }
                }
                core.publish_snapshot(&current);
                Ok(current)
            })
            .await
            .map_err(|_| "Could not verify the desktop target")??;
            if new.frame_meta.is_elevated_admin {
                return Err("The target is elevated. Openfall cannot operate this window.".into());
            }
        }
        if !self.active(id) {
            return Err("Task stopped.".into());
        }
        if command.kind == CommandKind::Wait {
            command.ms = Some(0);
        }
        self.cursor(id, CursorState::Acting, label, point);
        self.status(id, "running", label, Some(step));
        let core = Arc::clone(&self.core);
        let task_id = id.to_owned();
        let label = scrub_secrets(label);
        let target_tag = command.target_tag.clone();
        let payload = ActionCommandPayload {
            action_id,
            task_id: task_id.clone(),
            command,
            mode,
            requires_confirm: confirm_id.is_some(),
            confirm_id,
            target_tag,
            target_bounds: None,
            narration: Some(label),
        };
        let result = tokio::task::spawn_blocking(move || -> Result<ActionResultPayload, String> {
            let _guard = guard;
            let state = core.state.lock().unwrap();
            if state.active_task_id.as_deref() != Some(&task_id) || state.mode != mode {
                return Err("Task stopped before the action.".into());
            }
            drop(state);
            Ok(core.execute_action_command(payload))
        })
        .await
        .map_err(|_| "Desktop action failed.")??;
        if !result.ok {
            return Err(scrub_secrets(&result.message));
        }
        Ok(result)
    }

    async fn confirm(
        &self,
        id: &str,
        action_id: &str,
        category: RiskCategory,
        label: &str,
    ) -> Result<String, String> {
        let confirm_id = Uuid::new_v4().to_string();
        let request = SafetyConfirmRequestPayload {
            confirm_id: confirm_id.clone(),
            task_id: id.into(),
            action_id: action_id.into(),
            risk_category: category,
            summary: scrub_secrets(label),
            command_preview: scrub_secrets(label),
            timeout_sec: 30,
        };
        self.core
            .safety
            .lock()
            .unwrap()
            .register_confirm_request(request.clone());
        self.core.state.lock().unwrap().active_confirm_id = Some(confirm_id.clone());
        self.cursor(
            id,
            CursorState::WaitingConfirm,
            "Waiting for your approval",
            None,
        );
        self.status(id, "waiting_confirm", "Waiting for your approval", None);
        self.core
            .sink
            .emit_json("openfall://confirm_request", json!(request));
        let started = Instant::now();
        loop {
            if !self.active(id) || started.elapsed() >= Duration::from_secs(30) {
                self.core
                    .safety
                    .lock()
                    .unwrap()
                    .discard_confirmation(&confirm_id);
                return Err("Confirmation expired or the task was stopped.".into());
            }
            {
                let safety = self.core.safety.lock().unwrap();
                if safety.is_confirmation_approved(&confirm_id) {
                    return Ok(confirm_id);
                }
                if !safety.is_confirmation_pending(&confirm_id) {
                    return Err("Confirmation was declined.".into());
                }
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }

    fn guide(
        &self,
        id: &str,
        snapshot: &PerceptionSnapshot,
        target: Option<String>,
        x: Option<f64>,
        y: Option<f64>,
        text: &str,
    ) -> Result<(), String> {
        if !self.active(id) {
            return Err("Task stopped.".into());
        }
        let bounds = if let Some(tag) = target.as_deref() {
            Some(
                element_for(snapshot, Some(tag))
                    .ok_or("That guide target is no longer visible.")?
                    .bounds
                    .clone(),
            )
        } else if let Some((x, y)) = x.zip(y) {
            if !valid_point(snapshot, x, y) {
                return Err("Guide coordinates are outside the screen.".into());
            }
            Some(crate::protocol::Bounds {
                x: (x - 10.0).max(0.0),
                y: (y - 10.0).max(0.0),
                w: 20.0,
                h: 20.0,
            })
        } else {
            None
        };
        self.cursor(
            id,
            CursorState::Guiding,
            text,
            bounds.as_ref().map(|b| (b.x + b.w / 2.0, b.y + b.h / 2.0)),
        );
        let annotation = GuideAnnotation {
            id: Uuid::new_v4().to_string(),
            kind: if bounds.is_some() {
                GuideAnnotationKind::Highlight
            } else {
                GuideAnnotationKind::AnswerCard
            },
            bounds,
            from: None,
            to: None,
            text: Some(scrub_secrets(text)),
            target_tag: target,
            color: None,
        };
        self.core.sink.emit_json(
            "openfall://guide",
            json!(GuideAnnotatePayload {
                clear_existing: true,
                annotations: vec![annotation]
            }),
        );
        Ok(())
    }

    async fn run_saved_routine(&self, id: &str, name: &str) -> Result<String, String> {
        let routine = crate::native_storage::get_routine(name)?;
        let mut reply = String::new();
        for (index, step) in routine.steps.iter().enumerate() {
            if !self.active(id) {
                return Err("Routine stopped.".into());
            }
            let command_value = step
                .get("command")
                .filter(|v| v.is_object())
                .unwrap_or(step);
            if matches!(command_value["kind"].as_str(), Some("say" | "done")) {
                reply = command_value["text"]
                    .as_str()
                    .map(scrub_secrets)
                    .unwrap_or_default();
                continue;
            }
            let snapshot = self.observe(id).await?;
            let mut action = command_value
                .as_object()
                .ok_or("Invalid routine action")?
                .clone();
            // Older saved routines describe a control semantically instead of storing a transient tag.
            let target = step.get("target").and_then(Value::as_object);
            let role = target
                .and_then(|t| t.get("role"))
                .or_else(|| step.get("target_role"))
                .or_else(|| step.get("role"))
                .and_then(Value::as_str);
            let name = target
                .and_then(|t| t.get("name"))
                .or_else(|| step.get("target_name"))
                .or_else(|| step.get("name"))
                .and_then(Value::as_str);
            if role.is_some() || name.is_some() {
                let mut matches = snapshot
                    .a11y_tree
                    .as_ref()
                    .ok_or("The routine's target app has no accessible controls")?
                    .elements
                    .iter()
                    .filter(|el| {
                        el.enabled
                            && !el.is_password
                            && role.is_none_or(|r| el.role.eq_ignore_ascii_case(r))
                            && name.is_none_or(|n| el.name.eq_ignore_ascii_case(n))
                    });
                let element = matches
                    .next()
                    .ok_or("The saved routine's control is unavailable")?;
                if matches.next().is_some() {
                    return Err("The saved routine's control is ambiguous.".into());
                }
                action.insert("target_tag".into(), json!(element.tag));
            }
            for key in [
                "target",
                "role",
                "name",
                "patterns",
                "target_role",
                "target_name",
                "target_patterns",
            ] {
                action.remove(key);
            }
            let command: CommandAction = serde_json::from_value(Value::Object(action))
                .map_err(|_| "This routine has an unsupported action object.")?;
            self.perform(
                id,
                command,
                &format!("{} · Step {}", routine.name, index + 1),
                false,
                Some(&snapshot),
                index as u32,
            )
            .await?;
        }
        Ok(if reply.is_empty() {
            format!("Finished {}.", routine.name)
        } else {
            reply
        })
    }
}

fn blank(kind: CommandKind) -> CommandAction {
    CommandAction {
        kind,
        target_tag: None,
        x: None,
        y: None,
        text: None,
        key: None,
        keys: None,
        delta_y: None,
        delta_x: None,
        app_name: None,
        ms: None,
    }
}

fn instant_command(goal: &str) -> Option<(CommandAction, String)> {
    let lowered = goal
        .trim()
        .trim_end_matches(['.', '!', '?'])
        .to_ascii_lowercase();
    let mut command;
    let open_request = lowered.strip_prefix("please ").unwrap_or(&lowered);
    if let Some(app) = open_request.strip_prefix("open up ").or_else(|| open_request.strip_prefix("open ")) {
        let app = app.strip_suffix(" please").unwrap_or(app);
        let app = app.strip_prefix("the ").or_else(|| app.strip_prefix("a ")).unwrap_or(app).trim();
        let app = match app {
            "calculator" | "calc" => "Calculator",
            "notepad" | "textedit" => {
                if cfg!(target_os = "macos") {
                    "TextEdit"
                } else {
                    "Notepad"
                }
            }
            "chrome" => "Google Chrome",
            "edge" => "Microsoft Edge",
            "safari" => "Safari",
            "linkedin" => "https://www.linkedin.com/",
            "amazon" => "https://www.amazon.com/",
            "youtube" => "https://www.youtube.com/",
            "explorer" => {
                if cfg!(target_os = "macos") {
                    "Finder"
                } else {
                    "Explorer"
                }
            }
            "paint" => "Paint",
            "settings" => {
                if cfg!(target_os = "macos") {
                    "System Settings"
                } else {
                    "Settings"
                }
            }
            _ => return None,
        };
        command = blank(CommandKind::OpenApp);
        command.app_name = Some(app.into());
        return Some((command, format!("Open {app}")));
    }
    if let Some(text) = goal.get(5..).filter(|_| lowered.starts_with("type ")) {
        command = blank(CommandKind::Type);
        command.text = Some(text.into());
        return Some((command, "Enter requested text".into()));
    }
    if let Some(direction) = lowered.strip_prefix("scroll ") {
        let mut words = direction.split_whitespace();
        let dir = words.next()?;
        let amount = words
            .next()
            .map(|v| v.parse::<i64>().ok())
            .unwrap_or(Some(3))?;
        if words.next().is_some() || !matches!(dir, "up" | "down") || !(1..=100).contains(&amount) {
            return None;
        }
        command = blank(CommandKind::Scroll);
        command.delta_y = Some(if dir == "up" { -amount } else { amount });
        return Some((command, format!("Scroll {dir}")));
    }
    if let Some(key) = lowered.strip_prefix("press ") {
        let key = match key {
            "enter" | "return" => "enter",
            "escape" | "esc" => "esc",
            "tab" => "tab",
            "space" => "space",
            _ => return None,
        };
        command = blank(CommandKind::Key);
        command.key = Some(key.into());
        return Some((command, format!("Press {key}")));
    }
    let key = match lowered.as_str() {
        "new tab" => "t",
        "close tab" => "w",
        "copy" => "c",
        "paste" => "v",
        "undo" => "z",
        "select all" => "a",
        "find" => "f",
        "zoom in" => "=",
        "zoom out" => "-",
        "reset zoom" => "0",
        "refresh" | "reload page" => "r",
        _ => return None,
    };
    command = blank(CommandKind::Hotkey);
    command.keys = Some(vec![
        if cfg!(target_os = "macos") {
            "cmd".into()
        } else {
            "ctrl".into()
        },
        key.into(),
    ]);
    Some((command, goal.into()))
}

fn element_for<'a>(
    snapshot: &'a PerceptionSnapshot,
    tag: Option<&str>,
) -> Option<&'a crate::protocol::A11yElement> {
    let tag = tag?;
    snapshot
        .a11y_tree
        .as_ref()?
        .elements
        .iter()
        .find(|e| e.tag == tag && !e.is_password)
}
fn find_element<'a>(
    snapshot: &'a PerceptionSnapshot,
    label: &str,
) -> Option<&'a crate::protocol::A11yElement> {
    let elements = &snapshot.a11y_tree.as_ref()?.elements;
    let label = label.trim().trim_matches('"').to_ascii_lowercase();
    let tag = if label.chars().all(|c| c.is_ascii_digit()) {
        format!("#{label}")
    } else {
        label.clone()
    };
    elements
        .iter()
        .filter(|e| e.enabled && !e.is_password)
        .find(|e| e.tag == tag || e.name.eq_ignore_ascii_case(&label))
        .or_else(|| {
            let mut candidates = elements.iter().filter(|e| {
                e.enabled && !e.is_password && e.name.to_ascii_lowercase().contains(&label)
            });
            let first = candidates.next()?;
            if candidates.next().is_none() {
                Some(first)
            } else {
                None
            }
        })
}
fn valid_point(snapshot: &PerceptionSnapshot, x: f64, y: f64) -> bool {
    x.is_finite()
        && y.is_finite()
        && x >= 0.0
        && y >= 0.0
        && x < f64::from(snapshot.frame_meta.width)
        && y < f64::from(snapshot.frame_meta.height)
}

fn same_pixel_target(
    old: &PerceptionSnapshot,
    current: &PerceptionSnapshot,
    x: f64,
    y: f64,
) -> bool {
    let Some(before) = old
        .jpeg_bytes
        .as_deref()
        .and_then(|bytes| image::load_from_memory(bytes).ok())
    else {
        return false;
    };
    let Some(after) = current
        .jpeg_bytes
        .as_deref()
        .and_then(|bytes| image::load_from_memory(bytes).ok())
    else {
        return false;
    };
    if before.width() != after.width()
        || before.height() != after.height()
        || !valid_point(current, x, y)
    {
        return false;
    }
    let (before, after) = (before.to_rgb8(), after.to_rgb8());
    let left = (x as u32).saturating_sub(24);
    let top = (y as u32).saturating_sub(24);
    let right = (x as u32 + 25).min(before.width());
    let bottom = (y as u32 + 25).min(before.height());
    let mut difference = 0u64;
    let mut samples = 0u64;
    for row in top..bottom {
        for column in left..right {
            for (a, b) in before
                .get_pixel(column, row)
                .0
                .iter()
                .zip(after.get_pixel(column, row).0)
            {
                difference += u64::from(a.abs_diff(b));
                samples += 1;
            }
        }
    }
    samples > 0 && difference <= samples * 3
}

fn validate_command(
    command: &CommandAction,
    mode: ExecutionMode,
    observed: Option<&PerceptionSnapshot>,
) -> Result<(), String> {
    if mode == ExecutionMode::Guide {
        return Err("Guide mode is read-only.".into());
    }
    if let Some(tag) = command.target_tag.as_deref() {
        if !observed
            .and_then(|s| element_for(s, Some(tag)))
            .is_some_and(|e| e.enabled)
        {
            return Err("The model referenced a missing or disabled control.".into());
        }
    }
    if command.x.is_some() || command.y.is_some() {
        let (x, y) = command
            .x
            .zip(command.y)
            .ok_or("Incomplete target coordinates")?;
        if cfg!(target_os = "macos")
            && observed.is_some_and(|s| s.frame_meta.scope == PerceptionScope::PrivateApp)
        {
            return Err(
                "Choose an accessible control for a private-window action on macOS.".into(),
            );
        }
        if mode != ExecutionMode::Drive && mode != ExecutionMode::DryRun {
            return Err("This action requires pointer control. Select Drive explicitly to continue, or ask for visual guidance.".into());
        }
        if !observed.is_some_and(|s| valid_point(s, x, y)) {
            return Err("Target coordinates are outside the observed screen.".into());
        }
    }
    match command.kind {
        CommandKind::OpenApp | CommandKind::Focus if command.target_tag.is_none() => {
            let app = command.app_name.as_deref().ok_or("Missing app name")?;
            let website=command.kind==CommandKind::OpenApp && app.len()<=2048 && reqwest::Url::parse(app).is_ok_and(|url|url.scheme()=="https" && url.host_str().is_some() && url.username().is_empty() && url.password().is_none());
            if !website && (app.len() > 120
                || app.is_empty()
                || !app.chars().all(|c| {
                    c.is_alphanumeric() || matches!(c, ' ' | '.' | '-' | '_' | '+' | '(' | ')')
                }))
            {
                return Err("Use a plain application name.".into());
            }
        }
        CommandKind::Click
        | CommandKind::DoubleClick
        | CommandKind::RightClick
        | CommandKind::Invoke
        | CommandKind::SetValue
            if command.target_tag.is_none() && command.x.is_none() =>
        {
            return Err("Click requires a visible control or a valid pointer target.".into())
        }
        CommandKind::Type | CommandKind::SetValue
            if command.text.as_ref().is_none_or(|v| v.len() > 20_000) =>
        {
            return Err("Missing or oversized text for this action.".into())
        }
        CommandKind::Key if command.key.as_ref().is_none_or(|v| v.len() > 32) => {
            return Err("Missing or invalid key.".into())
        }
        CommandKind::Hotkey
            if command.keys.as_ref().is_none_or(|keys| {
                keys.is_empty() || keys.len() > 4 || keys.iter().any(|k| k.len() > 32)
            }) =>
        {
            return Err("Invalid shortcut.".into())
        }
        _ => {}
    }
    Ok(())
}

fn capture_task_observation(core:&OpenfallCore,_verify_only:bool)->Result<PerceptionSnapshot,String>{
    let (scope,mode)={let state=core.state.lock().unwrap();(state.perception_scope,state.mode)};
    let bound=core.bind_private_target_if_needed().map_err(|e|e.to_string())?;
    if mode==ExecutionMode::Background {
        let target=if scope==PerceptionScope::PrivateApp {bound} else {
            let mut target=core.background_target.lock().unwrap();
            if target.is_none(){*target=core.driver.active_app_identity().map_err(|e|e.to_string())?.filter(|t|t.pid!=std::process::id());}
            target.clone()
        };
        let target=target.ok_or("I couldn't find the app you want me to work with. Open it, then try again.")?;
        return core.driver.capture_background_perception(scope,&target).map_err(|e|e.to_string());
    }
    core.driver.reset_capture();
    core.driver.capture_perception(scope,bound.as_ref()).map_err(|e|e.to_string())
}

fn friendly_error(error:String)->String{
    let lower=error.to_ascii_lowercase();
    if lower.contains("target control changed")||lower.contains("target tag") {"That control changed while I was working. Want me to continue from here?".into()}
    else if lower.contains("target mismatch")||lower.contains("target app changed") {"I lost track of the original window. Bring it back into view and ask me to continue.".into()}
    else if lower.contains("uia")||lower.contains("axuielement")||lower.contains("accessibility tree") {"I couldn't reach that control in the app. Try bringing its window into view, or use Drive for a visual action.".into()}
    else {error}
}

fn independent_risk(
    command: &CommandAction,
    label: Option<&str>,
    snapshot: Option<&PerceptionSnapshot>,
    requested: bool,
) -> Option<RiskCategory> {
    let target = label.unwrap_or("").to_ascii_lowercase();
    if target.contains("delete") || target.contains("remove") || target.contains("trash") {
        return Some(RiskCategory::Delete);
    }
    if target.contains("send")
        || target.contains("submit")
        || target.contains("publish")
        || target.contains("post")
    {
        return Some(RiskCategory::Messaging);
    }
    if target.contains("buy") || target.contains("pay") || target.contains("order") {
        return Some(RiskCategory::Payment);
    }
    if command.target_tag.is_none() && command.x.is_some() {
        return Some(RiskCategory::Action);
    }
    let app = snapshot
        .and_then(|s| s.frame_meta.app_name.as_deref())
        .unwrap_or("")
        .to_ascii_lowercase();
    if command.kind == CommandKind::Key
        && command.key.as_deref() == Some("enter")
        && [
            "slack", "mail", "outlook", "whatsapp", "discord", "teams", "messages",
        ]
        .iter()
        .any(|v| app.contains(v))
    {
        return Some(RiskCategory::Messaging);
    }
    if requested {
        Some(RiskCategory::Action)
    } else {
        None
    }
}
fn parse_plan(raw: &str) -> Result<PlanStep, String> {
    let text = raw.trim();
    let text = text
        .strip_prefix("```json")
        .or_else(|| text.strip_prefix("```"))
        .unwrap_or(text)
        .trim();
    let text = text.strip_suffix("```").unwrap_or(text).trim();
    serde_json::from_str(text).map_err(|_|"The AI did not return a valid desktop action. Try a different model or rephrase the request.".into())
}
fn observation_prompt(
    goal: &str,
    snapshot: &PerceptionSnapshot,
    state: &AppStateSnapshot,
    history: &[String],
) -> String {
    let mut elements = Vec::<Value>::new();
    if let Some(tree) = snapshot.a11y_tree.as_ref() {
        for el in tree.elements.iter().filter(|e| !e.is_password).take(140) {
            elements.push(json!({"tag":el.tag,"role":el.role,"name":scrub_secrets(&el.name),"value":el.value.as_ref().map(|value|scrub_secrets(value).chars().take(2000).collect::<String>()),"bounds":el.bounds,"enabled":el.enabled,"focused":el.focused,"patterns":el.patterns}));
        }
    }
    let notes = snapshot
        .frame_meta
        .app_name
        .as_deref()
        .and_then(|name| crate::native_storage::get_notes(name).ok())
        .map(|n| n.notes)
        .unwrap_or_default();
    json!({"goal":goal,"user_instructions":state.preferences.instructions,"os":std::env::consts::OS,"mode":state.mode,"scope":state.perception_scope,"application":snapshot.frame_meta.app_name,"window_title":snapshot.a11y_tree.as_ref().map(|tree|scrub_secrets(&tree.window_title)),"screen":{"width":snapshot.frame_meta.width,"height":snapshot.frame_meta.height},"accessible_elements":elements,"recent_actions":history,"app_notes":notes}).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::driver::fake::FakeDriver;
    use crate::keyring_store::MemorySecretStore;
    use crate::core::RecordingEventSink;

    fn setup(mode: ExecutionMode) -> (NativeAgent, Arc<FakeDriver>) {
        let driver = Arc::new(FakeDriver::new());
        let core = Arc::new(OpenfallCore::new(
            driver.clone(),
            Arc::new(RecordingEventSink::default()),
        ));
        {
            let mut state = core.state.lock().unwrap();
            state.mode = mode;
            state.provider = "demo".into();
            state.active_task_id = Some("test-task".into());
        }
        (
            NativeAgent::new(core, Arc::new(MemorySecretStore::default())),
            driver,
        )
    }

    #[tokio::test]
    async fn direct_command_runs_without_a_provider_and_dry_run_has_no_side_effect() {
        let (agent, driver) = setup(ExecutionMode::Background);
        agent.run("test-task", "Open Calculator.").await.unwrap();
        let actions = driver.executed_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].1.kind, CommandKind::OpenApp);
        assert_eq!(actions[0].1.app_name.as_deref(), Some("Calculator"));
        agent.core.state.lock().unwrap().mode = ExecutionMode::DryRun;
        agent.run("test-task", "Open Calculator").await.unwrap();
        assert_eq!(driver.executed_actions().len(), 1);
        assert_eq!(agent.run("test-task", "Explain what's on my screen").await.unwrap_err(), AI_REQUIRED);
    }

    #[tokio::test]
    async fn guide_and_stale_tasks_cannot_mutate_the_desktop() {
        let (agent, driver) = setup(ExecutionMode::Guide);
        assert!(agent.run("test-task", "Open Calculator").await.is_err());
        agent.core.state.lock().unwrap().mode = ExecutionMode::Background;
        agent
            .core
            .trigger_stop(StopReason::UserCancel, true)
            .unwrap();
        assert!(agent.run("test-task", "Open Calculator").await.is_err());
        assert!(driver.executed_actions().is_empty());
    }

    #[tokio::test]
    async fn resume_replans_and_followup_receives_previous_reply() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(3);
        let server = tokio::spawn(async move {
            for response in ["Initial response", "Continued from current screen", "Follow-up answered"] {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                let body_start = loop {
                    let mut buffer = [0; 4096];
                    let count = socket.read(&mut buffer).await.unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(index) = request.windows(4).position(|part| part == b"\r\n\r\n") { break index + 4; }
                };
                let length = String::from_utf8_lossy(&request[..body_start]).lines().find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").and_then(|value| value.trim().parse::<usize>().ok())).unwrap();
                while request.len() - body_start < length {
                    let mut buffer = [0;4096];
                    let count = socket.read(&mut buffer).await.unwrap();
                    assert!(count > 0);
                    request.extend_from_slice(&buffer[..count]);
                }
                tx.send(String::from_utf8_lossy(&request[body_start..body_start+length]).into_owned()).await.unwrap();
                if response == "Initial response" { tokio::time::sleep(Duration::from_millis(250)).await; }
                let body = json!({"choices":[{"message":{"content":json!({"kind":"done","text":response}).to_string()}}]}).to_string();
                let _ = socket.write_all(format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}", body.len(), body).as_bytes()).await;
            }
        });
        let (agent, _) = setup(ExecutionMode::Background);
        let agent = Arc::new(agent);
        { let mut state = agent.core.state.lock().unwrap(); state.provider = "custom".into(); state.model = "vision-test".into(); state.custom_endpoint = Some(format!("http://{address}/v1")); state.status_state = "idle".into(); }
        agent.send_text("Describe this screen".into()).unwrap();
        tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
        agent.core.trigger_stop(StopReason::HumanTakeover, false).unwrap();
        agent.resume_task().unwrap();
        let resumed = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
        assert!(resumed.contains("The user took over during an action"));
        let wait_idle = async { loop { if agent.core.state.lock().unwrap().status_state == "idle" { break; } tokio::time::sleep(Duration::from_millis(25)).await; } };
        tokio::time::timeout(Duration::from_secs(10), wait_idle).await.unwrap();
        agent.send_text("Can you clarify?".into()).unwrap();
        let followup = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
        assert!(followup.contains("Continued from current screen"));
        server.await.unwrap();
    }

    #[test]
    fn planner_refuses_shell_and_unobserved_pixel_clicks() {
        assert!(parse_plan(r#"{"kind":"action","command":{"kind":"shell","command":"echo blocked"},"label":"Shell"}"#).is_err());
        let mut command = blank(CommandKind::Click);
        command.x = Some(100.0);
        command.y = Some(100.0);
        assert!(validate_command(&command, ExecutionMode::Background, None).is_err());
    }

    #[test]
    fn planner_accepts_bounded_batch_format_and_plain_https_sites(){
        let parsed=parse_plan(r#"{"kind":"batch","actions":[{"command":{"kind":"open_app","app_name":"https://www.linkedin.com/"},"label":"Open LinkedIn"},{"command":{"kind":"wait","ms":100},"label":"Wait"}]}"#).unwrap();
        let PlanStep::Batch{actions}=parsed else{panic!("expected a batch")};
        assert_eq!(actions.len(),2);
        assert!(validate_command(&actions[0].command,ExecutionMode::Background,None).is_ok());
        let mut bad=actions[0].command.clone();bad.app_name=Some("javascript:alert(1)".into());assert!(validate_command(&bad,ExecutionMode::Background,None).is_err());
        for phrase in ["Open Calculator", "Open the calculator.", "Open up a calculator", "Please open calculator please"] {
            let (action, _) = instant_command(phrase).expect("natural direct command");
            assert_eq!(action.app_name.as_deref(), Some("Calculator"));
        }
        assert!(crate::driver::app_identity_matches("Google Chrome","chrome"));
        assert!(!crate::driver::app_identity_matches("Google Chrome","msedge"));
    }
}

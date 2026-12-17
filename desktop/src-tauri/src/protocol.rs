use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::Value;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub const PROTOCOL_VERSION: u8 = 1;
pub const PROTOCOL_SCHEMA_JSON: &str = include_str!("../../../protocol/openfall-protocol.v1.json");

pub const BINARY_HEADER_LEN: usize = 13;
pub const BINARY_FRAME_VERSION: u8 = 0x01;
pub const MAX_BINARY_PAYLOAD_LEN: u32 = 16_777_216;
pub const FLAG_IS_END_OR_KEYFRAME: u8 = 0x01;
pub const FLAG_PRIVATE_APP_SCOPE: u8 = 0x02;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtocolError {
    InvalidJson(String),
    SchemaValidation(String),
    PayloadMismatch(String),
    InvalidBinaryFrame(String),
}

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProtocolError::InvalidJson(m) => write!(f, "invalid JSON: {m}"),
            ProtocolError::SchemaValidation(m) => write!(f, "schema validation failed: {m}"),
            ProtocolError::PayloadMismatch(m) => write!(f, "payload mismatch: {m}"),
            ProtocolError::InvalidBinaryFrame(m) => write!(f, "invalid binary frame: {m}"),
        }
    }
}

impl std::error::Error for ProtocolError {}

static COMPILED_SCHEMA: OnceLock<jsonschema::JSONSchema> = OnceLock::new();

fn compiled_schema() -> &'static jsonschema::JSONSchema {
    COMPILED_SCHEMA.get_or_init(|| {
        let schema_val: Value =
            serde_json::from_str(PROTOCOL_SCHEMA_JSON).expect("valid embedded protocol schema");
        jsonschema::JSONSchema::compile(&schema_val)
            .expect("compile embedded Draft 2020-12 protocol schema")
    })
}

/// Validates a JSON envelope value against `protocol/openfall-protocol.v1.json`.
pub fn validate_json_envelope(value: &Value) -> Result<(), ProtocolError> {
    let validator = compiled_schema();
    if let Err(errors) = validator.validate(value) {
        let msgs: Vec<String> = errors.map(|e| format!("{e} at {}", e.instance_path)).collect();
        return Err(ProtocolError::SchemaValidation(msgs.join("; ")));
    }
    Ok(())
}

/// Validates a serialized JSON string against `protocol/openfall-protocol.v1.json`.
pub fn validate_json_str(raw: &str) -> Result<Envelope, ProtocolError> {
    let val: Value =
        serde_json::from_str(raw).map_err(|e| ProtocolError::InvalidJson(e.to_string()))?;
    validate_json_envelope(&val)?;
    let env: Envelope =
        serde_json::from_value(val).map_err(|e| ProtocolError::InvalidJson(e.to_string()))?;
    env.validate_typed_payload()?;
    Ok(env)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    DryRun,
    Background,
    Drive,
    Guide,
}

impl Default for ExecutionMode {
    fn default() -> Self {
        Self::Background
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PerceptionScope {
    FullscreenPixels,
    PrivateApp,
}

impl Default for PerceptionScope {
    fn default() -> Self {
        Self::FullscreenPixels
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CursorState {
    Idle,
    Listening,
    Thinking,
    Acting,
    Guiding,
    WaitingConfirm,
    PausedHuman,
}

impl Default for CursorState {
    fn default() -> Self {
        Self::Idle
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskCategory {
    Messaging,
    Email,
    Delete,
    Payment,
    Credentials,
    Destructive,
    LiveTool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VoiceState {
    PttStart,
    PttStop,
    VadSpeechStart,
    VadSpeechEnd,
    LiveStart,
    LiveStop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StopReason {
    HudStop,
    SingleEsc,
    DoubleEsc,
    HumanTakeover,
    UserCancel,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    Click,
    DoubleClick,
    RightClick,
    #[serde(rename = "type")]
    Type,
    Key,
    Hotkey,
    Scroll,
    Focus,
    Invoke,
    SetValue,
    Shell,
    OpenApp,
    Wait,
    Say,
    Done,
    Abort,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GuideAnnotationKind {
    Arrow,
    Circle,
    Highlight,
    AnswerCard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LiveProvider {
    GeminiLive,
    OpenaiRealtime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageType {
    #[serde(rename = "session.hello")]
    SessionHello,
    #[serde(rename = "session.set_mode")]
    SessionSetMode,
    #[serde(rename = "session.set_config")]
    SessionSetConfig,
    #[serde(rename = "perception.frame_meta")]
    PerceptionFrameMeta,
    #[serde(rename = "perception.a11y_tree")]
    PerceptionA11yTree,
    #[serde(rename = "user.text")]
    UserText,
    #[serde(rename = "user.voice_state")]
    UserVoiceState,
    #[serde(rename = "safety.confirm_response")]
    SafetyConfirmResponse,
    #[serde(rename = "action.result")]
    ActionResult,
    #[serde(rename = "session.stop")]
    SessionStop,
    #[serde(rename = "ping")]
    Ping,
    #[serde(rename = "session.ack")]
    SessionAck,
    #[serde(rename = "transcript.partial")]
    TranscriptPartial,
    #[serde(rename = "status.update")]
    StatusUpdate,
    #[serde(rename = "cursor.state")]
    CursorState,
    #[serde(rename = "action.command")]
    ActionCommand,
    #[serde(rename = "safety.confirm_request")]
    SafetyConfirmRequest,
    #[serde(rename = "guide.annotate")]
    GuideAnnotate,
    #[serde(rename = "guide.clear")]
    GuideClear,
    #[serde(rename = "speech.say")]
    SpeechSay,
    #[serde(rename = "live.event")]
    LiveEvent,
    #[serde(rename = "telemetry.clock")]
    TelemetryClock,
    #[serde(rename = "error")]
    Error,
    #[serde(rename = "pong")]
    Pong,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct A11yElement {
    pub tag: String,
    pub role: String,
    pub name: String,
    /// Must serialize as `null` when absent (not omitted).
    pub value: Option<String>,
    pub bounds: Bounds,
    pub enabled: bool,
    pub focused: bool,
    pub is_password: bool,
    pub patterns: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CommandAction {
    pub kind: CommandKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keys: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_y: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub delta_x: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideAnnotation {
    pub id: String,
    pub kind: GuideAnnotationKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub from: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<Point>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClockMetrics {
    pub t_audio_capture_ms: f64,
    pub t_stt_ms: f64,
    pub t_perception_ms: f64,
    pub t_decide_ms: f64,
    pub t_plan_first_line_ms: f64,
    pub t_exec_ms: f64,
    pub t_total_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ClientCapabilities {
    pub drive_opt_in: bool,
    pub tts_enabled: bool,
    pub live_mode: bool,
    pub local_onnx_stt: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionHelloPayload {
    pub client_name: String,
    pub client_version: String,
    pub os: String,
    pub capabilities: ClientCapabilities,
    pub mode: ExecutionMode,
    pub provider: String,
    pub model: String,
    pub decide_model: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub perception_scope: Option<PerceptionScope>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stt_backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_token: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionSetModePayload {
    pub mode: ExecutionMode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub drive_opt_in: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct SessionSetConfigPayload {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub decide_model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stt_backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tts_enabled: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub perception_scope: Option<PerceptionScope>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceptionFrameMetaPayload {
    pub frame_seq: u64,
    pub width: u32,
    pub height: u32,
    pub scope: PerceptionScope,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_start_time_ns: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub app_name: Option<String>,
    pub is_elevated_admin: bool,
    pub frame_hash: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub changed_regions: Option<Vec<Bounds>>,
    pub filtered_animated_banner: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PerceptionA11yTreePayload {
    pub frame_seq: u64,
    pub app_pid: u32,
    pub app_start_time_ns: u64,
    pub app_name: String,
    pub window_title: String,
    pub is_elevated_admin: bool,
    pub elements: Vec<A11yElement>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserTextPayload {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UserVoiceStatePayload {
    pub state: VoiceState,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafetyConfirmResponsePayload {
    pub confirm_id: String,
    pub approved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionResultPayload {
    pub action_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub ok: bool,
    pub executed: bool,
    pub mode: ExecutionMode,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_code: Option<String>,
    pub duration_ms: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub human_takeover: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionStopPayload {
    pub reason: StopReason,
    pub emergency: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PingPayload {
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionAckPayload {
    pub session_id: String,
    pub server_version: String,
    pub mode: ExecutionMode,
    pub privacy_label: String,
    pub providers_available: Vec<String>,
    pub onnx_models: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TranscriptPartialPayload {
    pub text: String,
    pub is_final: bool,
    pub stt_engine: String,
    pub latency_ms: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StatusUpdatePayload {
    pub state: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_index: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub step_total: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub active_step: Option<String>,
    pub privacy_label: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_elevated_admin_warning: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CursorStatePayload {
    pub state: CursorState,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ActionCommandPayload {
    pub action_id: String,
    pub task_id: String,
    pub command: CommandAction,
    pub mode: ExecutionMode,
    pub requires_confirm: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub confirm_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub target_bounds: Option<Bounds>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub narration: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SafetyConfirmRequestPayload {
    pub confirm_id: String,
    pub task_id: String,
    pub action_id: String,
    pub risk_category: RiskCategory,
    pub summary: String,
    pub command_preview: String,
    pub timeout_sec: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideAnnotatePayload {
    pub clear_existing: bool,
    pub annotations: Vec<GuideAnnotation>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuideClearPayload {
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpeechSayPayload {
    pub text: String,
    pub interrupt: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LiveEventPayload {
    pub provider: LiveProvider,
    pub event_type: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    pub gated: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TelemetryClockPayload {
    pub task_id: String,
    pub turn_id: String,
    pub clocks: ClockMetrics,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ErrorPayload {
    pub code: String,
    pub message: String,
    pub fatal: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PongPayload {
    pub seq: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Envelope {
    pub v: u8,
    #[serde(rename = "type")]
    pub msg_type: MessageType,
    pub id: String,
    pub ts_ns: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reply_to: Option<String>,
    pub payload: Value,
}

impl Envelope {
    pub fn new<P: Serialize>(
        msg_type: MessageType,
        session_id: Option<String>,
        reply_to: Option<String>,
        payload: &P,
    ) -> Result<Self, ProtocolError> {
        let payload_val =
            serde_json::to_value(payload).map_err(|e| ProtocolError::InvalidJson(e.to_string()))?;
        let env = Self {
            v: PROTOCOL_VERSION,
            msg_type,
            id: Uuid::new_v4().to_string(),
            ts_ns: current_ts_ns(),
            session_id,
            reply_to,
            payload: payload_val,
        };
        let as_val =
            serde_json::to_value(&env).map_err(|e| ProtocolError::InvalidJson(e.to_string()))?;
        validate_json_envelope(&as_val)?;
        Ok(env)
    }

    pub fn parse_payload<T: DeserializeOwned>(&self) -> Result<T, ProtocolError> {
        serde_json::from_value(self.payload.clone())
            .map_err(|e| ProtocolError::PayloadMismatch(e.to_string()))
    }

    pub fn validate_typed_payload(&self) -> Result<(), ProtocolError> {
        match self.msg_type {
            MessageType::SessionHello => {
                self.parse_payload::<SessionHelloPayload>()?;
            }
            MessageType::SessionSetMode => {
                self.parse_payload::<SessionSetModePayload>()?;
            }
            MessageType::SessionSetConfig => {
                self.parse_payload::<SessionSetConfigPayload>()?;
            }
            MessageType::PerceptionFrameMeta => {
                self.parse_payload::<PerceptionFrameMetaPayload>()?;
            }
            MessageType::PerceptionA11yTree => {
                self.parse_payload::<PerceptionA11yTreePayload>()?;
            }
            MessageType::UserText => {
                self.parse_payload::<UserTextPayload>()?;
            }
            MessageType::UserVoiceState => {
                self.parse_payload::<UserVoiceStatePayload>()?;
            }
            MessageType::SafetyConfirmResponse => {
                self.parse_payload::<SafetyConfirmResponsePayload>()?;
            }
            MessageType::ActionResult => {
                self.parse_payload::<ActionResultPayload>()?;
            }
            MessageType::SessionStop => {
                self.parse_payload::<SessionStopPayload>()?;
            }
            MessageType::Ping => {
                self.parse_payload::<PingPayload>()?;
            }
            MessageType::SessionAck => {
                self.parse_payload::<SessionAckPayload>()?;
            }
            MessageType::TranscriptPartial => {
                self.parse_payload::<TranscriptPartialPayload>()?;
            }
            MessageType::StatusUpdate => {
                self.parse_payload::<StatusUpdatePayload>()?;
            }
            MessageType::CursorState => {
                self.parse_payload::<CursorStatePayload>()?;
            }
            MessageType::ActionCommand => {
                self.parse_payload::<ActionCommandPayload>()?;
            }
            MessageType::SafetyConfirmRequest => {
                self.parse_payload::<SafetyConfirmRequestPayload>()?;
            }
            MessageType::GuideAnnotate => {
                self.parse_payload::<GuideAnnotatePayload>()?;
            }
            MessageType::GuideClear => {
                self.parse_payload::<GuideClearPayload>()?;
            }
            MessageType::SpeechSay => {
                self.parse_payload::<SpeechSayPayload>()?;
            }
            MessageType::LiveEvent => {
                self.parse_payload::<LiveEventPayload>()?;
            }
            MessageType::TelemetryClock => {
                self.parse_payload::<TelemetryClockPayload>()?;
            }
            MessageType::Error => {
                self.parse_payload::<ErrorPayload>()?;
            }
            MessageType::Pong => {
                self.parse_payload::<PongPayload>()?;
            }
        }
        Ok(())
    }

    pub fn to_json_string(&self) -> Result<String, ProtocolError> {
        let val =
            serde_json::to_value(self).map_err(|e| ProtocolError::InvalidJson(e.to_string()))?;
        validate_json_envelope(&val)?;
        serde_json::to_string(&val).map_err(|e| ProtocolError::InvalidJson(e.to_string()))
    }
}

/// Safe monotonic-bounded timestamp in nanoseconds (< 2^53).
/// Uses a process start baseline so `ts_ns` stays well under JS MAX_SAFE_INTEGER.
pub fn current_ts_ns() -> u64 {
    static START_EPOCH_NS: OnceLock<u128> = OnceLock::new();
    let now_ns = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let base = *START_EPOCH_NS.get_or_init(|| now_ns);
    let delta = now_ns.saturating_sub(base);
    (delta as u64).min(9_007_199_254_740_991)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum BinaryFrameType {
    JpegVideo = 0x01,
    PcmAudio = 0x02,
}

impl TryFrom<u8> for BinaryFrameType {
    type Error = ProtocolError;

    fn try_from(value: u8) -> Result<Self, Self::Error> {
        match value {
            0x01 => Ok(Self::JpegVideo),
            0x02 => Ok(Self::PcmAudio),
            other => Err(ProtocolError::InvalidBinaryFrame(format!(
                "unsupported frame_type: 0x{other:02x}"
            ))),
        }
    }
}

/// Exact 13-byte big-endian `>BBBHII` binary frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BinaryFrameHeader {
    pub version: u8,
    pub frame_type: BinaryFrameType,
    pub flags: u8,
    pub meta: u16,
    pub seq: u32,
    pub payload_len: u32,
}

impl BinaryFrameHeader {
    pub fn new(
        frame_type: BinaryFrameType,
        flags: u8,
        meta: u16,
        seq: u32,
        payload_len: u32,
    ) -> Result<Self, ProtocolError> {
        if payload_len > MAX_BINARY_PAYLOAD_LEN {
            return Err(ProtocolError::InvalidBinaryFrame(format!(
                "payload_len {payload_len} exceeds max {MAX_BINARY_PAYLOAD_LEN}"
            )));
        }
        Ok(Self {
            version: BINARY_FRAME_VERSION,
            frame_type,
            flags,
            meta,
            seq,
            payload_len,
        })
    }

    pub fn encode_header(&self) -> [u8; BINARY_HEADER_LEN] {
        let mut buf = [0u8; BINARY_HEADER_LEN];
        buf[0] = self.version;
        buf[1] = self.frame_type as u8;
        buf[2] = self.flags;
        let meta_be = self.meta.to_be_bytes();
        buf[3] = meta_be[0];
        buf[4] = meta_be[1];
        buf[5..9].copy_from_slice(&self.seq.to_be_bytes());
        buf[9..13].copy_from_slice(&self.payload_len.to_be_bytes());
        buf
    }

    pub fn decode_header(bytes: &[u8]) -> Result<Self, ProtocolError> {
        if bytes.len() < BINARY_HEADER_LEN {
            return Err(ProtocolError::InvalidBinaryFrame(format!(
                "buffer too short: {} < {BINARY_HEADER_LEN}",
                bytes.len()
            )));
        }
        let version = bytes[0];
        if version != BINARY_FRAME_VERSION {
            return Err(ProtocolError::InvalidBinaryFrame(format!(
                "invalid version {version}, expected {BINARY_FRAME_VERSION}"
            )));
        }
        let frame_type = BinaryFrameType::try_from(bytes[1])?;
        let flags = bytes[2];
        let meta = u16::from_be_bytes([bytes[3], bytes[4]]);
        let seq = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
        let payload_len = u32::from_be_bytes([bytes[9], bytes[10], bytes[11], bytes[12]]);
        if payload_len > MAX_BINARY_PAYLOAD_LEN {
            return Err(ProtocolError::InvalidBinaryFrame(format!(
                "payload_len {payload_len} exceeds max {MAX_BINARY_PAYLOAD_LEN}"
            )));
        }
        Ok(Self {
            version,
            frame_type,
            flags,
            meta,
            seq,
            payload_len,
        })
    }
}

pub fn encode_binary_frame(
    frame_type: BinaryFrameType,
    flags: u8,
    meta: u16,
    seq: u32,
    payload: &[u8],
) -> Result<Vec<u8>, ProtocolError> {
    let payload_len = u32::try_from(payload.len()).map_err(|_| {
        ProtocolError::InvalidBinaryFrame("payload length overflows u32".to_string())
    })?;
    let header = BinaryFrameHeader::new(frame_type, flags, meta, seq, payload_len)?;
    let mut out = Vec::with_capacity(BINARY_HEADER_LEN + payload.len());
    out.extend_from_slice(&header.encode_header());
    out.extend_from_slice(payload);
    Ok(out)
}

pub fn decode_binary_frame(bytes: &[u8]) -> Result<(BinaryFrameHeader, &[u8]), ProtocolError> {
    let header = BinaryFrameHeader::decode_header(bytes)?;
    let actual_payload_len = bytes.len() - BINARY_HEADER_LEN;
    if actual_payload_len != header.payload_len as usize {
        return Err(ProtocolError::InvalidBinaryFrame(format!(
            "payload length mismatch: header says {}, actual is {actual_payload_len}",
            header.payload_len
        )));
    }
    Ok((header, &bytes[BINARY_HEADER_LEN..]))
}

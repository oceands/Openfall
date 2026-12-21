pub mod capture;
pub mod fake;
pub mod macos;
pub mod windows;

use crate::protocol::{
    A11yElement, CommandAction, ExecutionMode, PerceptionA11yTreePayload,
    PerceptionFrameMetaPayload, PerceptionScope,
};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// Tagged extra info / user data constant used to distinguish Openfall's own
/// `SendInput` / `CGEvent` synthetic events from human input (`0x4F50464C` = "OPFL").
pub const OPENFALL_INPUT_TAG: u64 = 0x4F50_464C;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PrivateTarget {
    pub pid: u32,
    #[serde(serialize_with = "serialize_process_time", deserialize_with = "deserialize_process_time")]
    pub start_time_ns: u64,
    pub app_name: String,
}

// JavaScript numbers cannot represent nanosecond process identities exactly.
fn serialize_process_time<S: serde::Serializer>(value: &u64, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

fn deserialize_process_time<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum ProcessTime { Text(String), Number(u64) }
    match ProcessTime::deserialize(deserializer)? {
        ProcessTime::Text(value) => value.parse().map_err(serde::de::Error::custom),
        ProcessTime::Number(value) => Ok(value),
    }
}

#[cfg(test)]
#[test]
fn process_target_identity_round_trips_without_js_precision_loss() {
    let target = PrivateTarget { pid: 1, start_time_ns: 1_797_855_021_123_456_700, app_name: "Test".into() };
    let json = serde_json::to_value(&target).unwrap();
    assert_eq!(json["start_time_ns"], "1797855021123456700");
    assert_eq!(serde_json::from_value::<PrivateTarget>(json).unwrap(), target);
}

#[derive(Debug, Clone)]
pub struct PerceptionSnapshot {
    pub frame_meta: PerceptionFrameMetaPayload,
    pub jpeg_bytes: Option<Vec<u8>>,
    pub a11y_tree: Option<PerceptionA11yTreePayload>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActionOutcome {
    pub executed: bool,
    pub message: String,
    pub human_takeover: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DriverError {
    TargetMismatch { expected: String, actual: String },
    UnsupportedMode(String),
    ActionFailed(String),
    CaptureFailed(String),
    PlatformUnavailable(String),
    PasswordFieldBlocked,
}

impl std::fmt::Display for DriverError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            DriverError::TargetMismatch { expected, actual } => {
                write!(f, "private target mismatch: expected {expected}, got {actual}")
            }
            DriverError::UnsupportedMode(m) => write!(f, "unsupported mode: {m}"),
            DriverError::ActionFailed(m) => write!(f, "action failed: {m}"),
            DriverError::CaptureFailed(m) => write!(f, "capture failed: {m}"),
            DriverError::PlatformUnavailable(m) => write!(f, "platform unavailable: {m}"),
            DriverError::PasswordFieldBlocked => {
                write!(f, "refused access to password field")
            }
        }
    }
}

impl std::error::Error for DriverError {}

pub trait OsDriver: Send + Sync {
    fn reset_capture(&self) {}
    fn reset_background_target(&self) {}

    fn capture_perception(
        &self,
        scope: PerceptionScope,
        target: Option<&PrivateTarget>,
    ) -> Result<PerceptionSnapshot, DriverError>;

    fn capture_background_perception(&self, scope: PerceptionScope, target: &PrivateTarget) -> Result<PerceptionSnapshot, DriverError> {
        self.capture_perception(scope, Some(target))
    }

    fn execute_action(
        &self,
        mode: ExecutionMode,
        cmd: &CommandAction,
        target: Option<&PrivateTarget>,
    ) -> Result<ActionOutcome, DriverError>;

    fn release_all_held_keys(&self) -> Result<(), DriverError>;

    fn is_elevated_admin_foreground(&self) -> Result<bool, DriverError>;

    fn active_app_identity(&self) -> Result<Option<PrivateTarget>, DriverError>;

    fn list_running_apps(&self) -> Result<Vec<PrivateTarget>, DriverError> {
        Ok(Vec::new())
    }
}

pub fn app_identity_matches(requested: &str, actual:&str)->bool {
    let normalize=|value:&str|value.trim_end_matches(".exe").chars().filter(|c|c.is_alphanumeric()).flat_map(char::to_lowercase).collect::<String>();
    let actual=normalize(actual);
    let asked=normalize(requested);
    if asked==actual {return true;}
    match asked.as_str(){
        "googlechrome"|"chrome" => matches!(actual.as_str(),"chrome"|"googlechrome"),
        "microsoftedge"|"edge" => matches!(actual.as_str(),"msedge"|"microsoftedge"),
        "calculator"|"calc" => matches!(actual.as_str(),"calculator"|"calculatorapp"|"calc"),
        "fileexplorer"|"explorer"|"finder" => matches!(actual.as_str(),"explorer"|"finder"),
        "settings"|"systemsettings"|"windowssettings" => matches!(actual.as_str(),"systemsettings"|"settings"),
        _=>false,
    }
}

/// Fail-closed PrivateTarget verification: checks BOTH `pid` AND `start_time_ns`.
pub fn check_target_match(
    expected: &PrivateTarget,
    actual: Option<&PrivateTarget>,
) -> Result<(), DriverError> {
    match actual {
        Some(act) if act.pid == expected.pid && act.start_time_ns == expected.start_time_ns => {
            Ok(())
        }
        Some(act) => Err(DriverError::TargetMismatch {
            expected: format!("{}:{}:{}", expected.app_name, expected.pid, expected.start_time_ns),
            actual: format!("{}:{}:{}", act.app_name, act.pid, act.start_time_ns),
        }),
        None => Err(DriverError::TargetMismatch {
            expected: format!("{}:{}:{}", expected.app_name, expected.pid, expected.start_time_ns),
            actual: "<none>".to_string(),
        }),
    }
}

/// Sanitizes an A11y element list so password controls NEVER leak plaintext values
/// and are strictly excluded from interactive tag maps & overlay bounds.
pub fn filter_and_tag_a11y_elements(raw: Vec<A11yElement>) -> Vec<A11yElement> {
    let mut out = Vec::new();
    let mut idx = 1usize;
    for mut el in raw {
        if el.is_password {
            continue;
        }
        el.tag = format!("#{idx}");
        idx += 1;
        out.push(el);
    }
    out
}

pub fn create_platform_driver() -> Arc<dyn OsDriver> {
    #[cfg(target_os = "windows")]
    {
        Arc::new(windows::WindowsDriver::new())
    }
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::MacosDriver::new())
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Arc::new(fake::FakeDriver::new())
    }
}

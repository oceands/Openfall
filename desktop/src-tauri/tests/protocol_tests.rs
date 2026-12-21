use openfall_desktop_lib::protocol::{CommandAction, CommandKind, ExecutionMode, VoiceState};
use serde_json::json;

#[test]
fn command_and_mode_contract_round_trip() {
    let action: CommandAction = serde_json::from_value(json!({"kind":"set_value","target_tag":"#1","text":"Hello"})).unwrap();
    assert_eq!(action.kind, CommandKind::SetValue);
    assert_eq!(serde_json::to_value(action).unwrap(), json!({"kind":"set_value","target_tag":"#1","text":"Hello"}));
    assert_eq!(serde_json::to_value(ExecutionMode::DryRun).unwrap(), "dry_run");
    assert_eq!(serde_json::to_value(VoiceState::PttStart).unwrap(), "ptt_start");
}

#[test]
fn no_legacy_protocol_or_shell_actions_deserialize() {
    for invalid in [json!({"kind":"shell","command":"echo hello"}),json!({"kind":"shell","command":"rm -rf /"}),json!({"kind":"say","text":"hello"}),json!({"kind":"click","extra":true})] {
        assert!(serde_json::from_value::<CommandAction>(invalid).is_err());
    }
    assert!(serde_json::from_value::<VoiceState>(json!("live_start")).is_err());
}

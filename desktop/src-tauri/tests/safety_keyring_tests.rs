use openfall_desktop_lib::keyring_store::{
    scrub_secrets, scrub_secrets_with_values, MemorySecretStore, SecretStore,
};
use openfall_desktop_lib::protocol::{
    ActionCommandPayload, CommandAction, CommandKind, ExecutionMode, RiskCategory,
    SafetyConfirmRequestPayload,
};
use openfall_desktop_lib::safety_client::{
    DoubleEscDetector, SafetyClient, SafetyDecision, SafetyError,
};
use std::time::{Duration, Instant};

#[test]
fn test_memory_secret_store_and_scrubbing() {
    let store = MemorySecretStore::new();
    assert!(store.set_secret("bad key!", "123").is_err());

    store.set_secret("OPENAI_API_KEY", "sk-test-1234567890abcdef").unwrap();
    store
        .set_secret("ANTHROPIC_API_KEY", "sk-ant-api03-secretvalue123")
        .unwrap();

    let keys = store.list_configured_keys().unwrap();
    assert_eq!(
        keys,
        vec![
            "ANTHROPIC_API_KEY".to_string(),
            "OPENAI_API_KEY".to_string()
        ]
    );

    // Verify scrubbing redacts Bearer tokens, prefixed keys, env vars, and registered runtime secrets
    let raw_log = "Authorization: Bearer my_secret_token_999 OPENAI_API_KEY=sk-test-1234567890abcdef AIzaSyD-1234567890abcdefg sk-or-v1-abcdefghij";
    let scrubbed = scrub_secrets(raw_log);
    assert!(!scrubbed.contains("my_secret_token_999"));
    assert!(!scrubbed.contains("sk-test-1234567890abcdef"));
    assert!(!scrubbed.contains("AIzaSyD-1234567890abcdefg"));
    assert!(!scrubbed.contains("sk-or-v1-abcdefghij"));
    assert!(scrubbed.contains("[REDACTED]"));

    let custom_scrub = scrub_secrets_with_values("leaked custom_val_xyz here", &["custom_val_xyz"]);
    assert_eq!(custom_scrub, "leaked [REDACTED] here");

    store.delete_secret("OPENAI_API_KEY").unwrap();
    assert_eq!(store.get_secret("OPENAI_API_KEY").unwrap(), None);
}

#[test]
fn test_safety_client_modes_and_confirm_gate() {
    let mut safety = SafetyClient::new(false);

    // 1. Drive opt-in required
    assert_eq!(
        safety.validate_mode_transition(ExecutionMode::Drive, None),
        Err(SafetyError::DriveNotOptedIn)
    );
    assert!(safety
        .validate_mode_transition(ExecutionMode::Background, None)
        .is_ok());

    // 2. Guide refuses mutating commands and allows Wait
    let click_guide = ActionCommandPayload {
        action_id: "a1".into(),
        task_id: "t1".into(),
        command: CommandAction {
            kind: CommandKind::Click,
            target_tag: Some("#1".into()),
            x: None,
            y: None,
            text: None,
            key: None,
            keys: None,
            delta_y: None,
            delta_x: None,
            app_name: None,
            ms: None,
        },
        mode: ExecutionMode::Guide,
        requires_confirm: false,
        confirm_id: None,
        target_tag: Some("#1".into()),
        target_bounds: None,
        narration: None,
    };
    assert!(matches!(
        safety.authorize_action(&click_guide, ExecutionMode::Guide, None),
        Err(SafetyError::GuideModeMutationRefused(_))
    ));

    let wait_guide = ActionCommandPayload {
        command: CommandAction {
            kind: CommandKind::Wait,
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
        },
        ..click_guide.clone()
    };
    assert_eq!(
        safety.authorize_action(&wait_guide, ExecutionMode::Guide, None),
        Ok(SafetyDecision::Execute)
    );

    // 3. DryRun returns DryRunNoOp for normal actions
    let normal_click = ActionCommandPayload {
        mode: ExecutionMode::DryRun,
        ..click_guide.clone()
    };
    assert_eq!(
        safety.authorize_action(&normal_click, ExecutionMode::DryRun, None),
        Ok(SafetyDecision::DryRunNoOp)
    );

    // 5. Confirmation gate: 30s fail-closed & single-use token
    let now = Instant::now();
    safety.register_confirm_request_at(
        SafetyConfirmRequestPayload {
            confirm_id: "cfg-1".into(),
            task_id: "t1".into(),
            action_id: "a2".into(),
            risk_category: RiskCategory::Email,
            summary: "Send email".into(),
            command_preview: "CLICK #4".into(),
            timeout_sec: 30,
        },
        now,
    );

    // Unapproved risky command blocked before approval
    let risky = ActionCommandPayload {
        action_id: "a2".into(),
        task_id: "t1".into(),
        command: CommandAction {
            kind: CommandKind::Click,
            target_tag: Some("#4".into()),
            x: None,
            y: None,
            text: None,
            key: None,
            keys: None,
            delta_y: None,
            delta_x: None,
            app_name: None,
            ms: None,
        },
        mode: ExecutionMode::Background,
        requires_confirm: true,
        confirm_id: Some("cfg-1".into()),
        target_tag: Some("#4".into()),
        target_bounds: None,
        narration: None,
    };
    assert!(matches!(
        safety.authorize_action(&risky, ExecutionMode::Background, Some("button Send Email")),
        Err(SafetyError::UnapprovedRiskyAction { .. })
    ));

    // Approve within 30s -> runs ONCE without double prompting, second attempt rejected
    assert_eq!(
        safety.resolve_confirm_at("cfg-1", true, now + Duration::from_secs(5)),
        Ok(true)
    );
    assert_eq!(
        safety.authorize_action(&risky, ExecutionMode::Background, Some("button Send Email")),
        Ok(SafetyDecision::Execute)
    );
    assert!(matches!(
        safety.authorize_action(&risky, ExecutionMode::Background, Some("button Send Email")),
        Err(SafetyError::UnapprovedRiskyAction { .. })
    ));

    // Expired confirmation fails closed
    safety.register_confirm_request_at(
        SafetyConfirmRequestPayload {
            confirm_id: "cfg-exp".into(),
            task_id: "t1".into(),
            action_id: "a3".into(),
            risk_category: RiskCategory::Payment,
            summary: "Pay".into(),
            command_preview: "CLICK #5".into(),
            timeout_sec: 30,
        },
        now,
    );
    assert!(matches!(
        safety.resolve_confirm_at("cfg-exp", true, now + Duration::from_secs(31)),
        Err(SafetyError::ConfirmationExpired(_))
    ));
}

#[test]
fn test_double_esc_detector_window() {
    let mut det = DoubleEscDetector::new();
    let t0 = Instant::now();
    assert!(!det.record_esc_at(t0));
    // Within 400ms -> emergency!
    assert!(det.record_esc_at(t0 + Duration::from_millis(250)));

    // Outside 400ms -> resets, does not fire
    assert!(!det.record_esc_at(t0 + Duration::from_millis(1000)));
    assert!(!det.record_esc_at(t0 + Duration::from_millis(1450)));
}

use openfall_desktop_lib::driver::capture::{downscale_rgba, CapturePipeline};
use openfall_desktop_lib::driver::fake::FakeDriver;
use openfall_desktop_lib::driver::{DriverError, OsDriver, PrivateTarget};
use openfall_desktop_lib::protocol::{
    ActionCommandPayload, CommandAction, CommandKind, CursorState, Envelope, ExecutionMode,
    MessageType, PerceptionScope, RiskCategory, SafetyConfirmRequestPayload, SessionAckPayload,
    StopReason,
};
use openfall_desktop_lib::ws_client::{OpenfallCore, OutboundWsMsg, RecordingEventSink};
use std::sync::Arc;
use tokio::sync::mpsc;

#[test]
fn test_capture_pipeline_downscale_change_gate_and_banner_filter() {
    // 1. Downscale 3840x2160 -> 1920x1080
    let big_rgba = vec![80u8; 3840 * 2160 * 4];
    let (w, h, scaled) = downscale_rgba(3840, 2160, &big_rgba).unwrap();
    assert_eq!(w, 1920);
    assert_eq!(h, 1080);
    assert_eq!(scaled.len(), 1920 * 1080 * 4);

    // 2. Change gating & animated banner filter
    let mut pipe = CapturePipeline::new();
    let fw = 640u32;
    let fh = 360u32;
    let mut frame = vec![40u8; (fw * fh * 4) as usize];

    let f1 = pipe.process_rgba(fw, fh, &frame).unwrap();
    assert!(f1.jpeg_bytes.is_some());
    assert!(!f1.filtered_animated_banner);

    // Identical frame -> gated out
    let f2 = pipe.process_rgba(fw, fh, &frame).unwrap();
    assert!(f2.jpeg_bytes.is_none());
    assert!(!f2.filtered_animated_banner);

    // Mutate only top-left corner cell (<1% area) for 4 consecutive frames (animated banner/ad ticker)
    let mut last_filtered = false;
    for tick in 1u8..=5 {
        for y in 0..32 {
            for x in 0..32 {
                let p = ((y * fw as usize) + x) * 4;
                frame[p] = tick.wrapping_mul(50);
                frame[p + 1] = tick.wrapping_mul(30);
                frame[p + 2] = 200;
            }
        }
        let fx = pipe.process_rgba(fw, fh, &frame).unwrap();
        if fx.filtered_animated_banner {
            assert!(fx.jpeg_bytes.is_none());
            last_filtered = true;
        }
    }
    assert!(last_filtered, "animated small-region churn should be suppressed");
}

#[test]
fn test_fake_driver_modes_private_target_and_password_exclusion() {
    let drv = FakeDriver::new();
    let target = drv.active_app_identity().unwrap().unwrap();

    // Fullscreen: pixels only (no a11y_tree)
    let full = drv
        .capture_perception(PerceptionScope::FullscreenPixels, None)
        .unwrap();
    assert!(full.a11y_tree.is_none());
    assert!(full.jpeg_bytes.is_some());

    // PrivateApp: parallel frame + a11y_tree, password element strictly excluded
    let priv_snap = drv
        .capture_perception(PerceptionScope::PrivateApp, Some(&target))
        .unwrap();
    let tree = priv_snap.a11y_tree.unwrap();
    assert_eq!(tree.elements.len(), 2);
    assert!(!tree.elements.iter().any(|e| e.is_password));
    assert!(!tree.elements.iter().any(|e| e.name.contains("Password")));

    // Fail-closed on PID or start_time_ns mismatch
    let stale_target = PrivateTarget {
        pid: target.pid,
        start_time_ns: target.start_time_ns + 999,
        app_name: target.app_name.clone(),
    };
    assert!(matches!(
        drv.capture_perception(PerceptionScope::PrivateApp, Some(&stale_target)),
        Err(DriverError::TargetMismatch { .. })
    ));

    // Mode checks
    let click = CommandAction {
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
        command: None,
        ms: None,
    };
    let dry = drv
        .execute_action(ExecutionMode::DryRun, &click, Some(&target))
        .unwrap();
    assert!(!dry.executed);

    assert!(matches!(
        drv.execute_action(ExecutionMode::Guide, &click, Some(&target)),
        Err(DriverError::UnsupportedMode(_))
    ));

    let bg = drv
        .execute_action(ExecutionMode::Background, &click, Some(&target))
        .unwrap();
    assert!(bg.executed);

    // Human takeover in Drive mode
    drv.set_human_takeover(true);
    let drive_res = drv
        .execute_action(ExecutionMode::Drive, &click, Some(&target))
        .unwrap();
    assert!(!drive_res.executed);
    assert!(drive_res.human_takeover);
}

#[test]
fn test_openfall_core_e2e_confirm_action_and_emergency_stop() {
    let drv = Arc::new(FakeDriver::new());
    drv.hold_key("ctrl");
    drv.set_elevated_admin(true);

    let sink = Arc::new(RecordingEventSink::default());
    let core = Arc::new(OpenfallCore::new(drv.clone(), sink.clone()));
    let (tx, mut rx) = mpsc::unbounded_channel();
    *core.ws_tx.lock().unwrap() = Some(tx);

    // 1. Ack from Brain
    let ack_env = Envelope::new(
        MessageType::SessionAck,
        Some("sess-1".into()),
        None,
        &SessionAckPayload {
            session_id: "sess-1".into(),
            server_version: "0.1.0".into(),
            mode: ExecutionMode::Background,
            privacy_label: "Screen -> demo".into(),
            providers_available: vec!["demo".into()],
            onnx_models: vec!["parakeet:v3".into()],
        },
    )
    .unwrap();
    core.handle_inbound_json(&ack_env.to_json_string().unwrap())
        .unwrap();
    assert!(core.state.lock().unwrap().connected);

    // 2. Capture perception & verify elevated admin warning propagates
    core.capture_and_send_perception().unwrap();
    assert!(core.state.lock().unwrap().is_elevated_admin_warning);

    // 3. Confirm request -> respond_confirm(approved=true) -> action.command executes once
    let req_env = Envelope::new(
        MessageType::SafetyConfirmRequest,
        Some("sess-1".into()),
        None,
        &SafetyConfirmRequestPayload {
            confirm_id: "c-100".into(),
            task_id: "t-1".into(),
            action_id: "a-1".into(),
            risk_category: RiskCategory::Email,
            summary: "Send email".into(),
            command_preview: "CLICK #1".into(),
            timeout_sec: 30,
        },
    )
    .unwrap();
    core.handle_inbound_json(&req_env.to_json_string().unwrap())
        .unwrap();
    core.respond_confirm("c-100".into(), true, None).unwrap();

    let cmd_env = Envelope::new(
        MessageType::ActionCommand,
        Some("sess-1".into()),
        None,
        &ActionCommandPayload {
            action_id: "a-1".into(),
            task_id: "t-1".into(),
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
                command: None,
                ms: None,
            },
            mode: ExecutionMode::Background,
            requires_confirm: true,
            confirm_id: Some("c-100".into()),
            target_tag: Some("#1".into()),
            target_bounds: None,
            narration: None,
        },
    )
    .unwrap();
    core.handle_inbound_json(&cmd_env.to_json_string().unwrap())
        .unwrap();
    assert_eq!(drv.executed_actions().len(), 1);

    // 4. Emergency double-Esc stop releases held keys and emits session.stop(emergency=true)
    core.trigger_stop(StopReason::DoubleEsc, true).unwrap();
    assert!(drv.held_keys().is_empty());
    assert_eq!(core.state.lock().unwrap().cursor.state, CursorState::Idle);

    let mut saw_stop = false;
    while let Ok(msg) = rx.try_recv() {
        if let OutboundWsMsg::Text(txt) = msg {
            if txt.contains("\"type\":\"session.stop\"") && txt.contains("\"emergency\":true") {
                saw_stop = true;
            }
        }
    }
    assert!(saw_stop, "expected emergency session.stop outbound message");

    let recorded = sink.events.lock().unwrap();
    assert!(recorded.iter().any(|(name, _)| name == "openfall://ack"));
    assert!(recorded
        .iter()
        .any(|(name, _)| name == "openfall://confirm_request"));
    let activity: Vec<_> = recorded
        .iter()
        .filter(|(name, payload)| name == "openfall://action_activity" && payload["action_id"] == "a-1")
        .map(|(_, payload)| payload)
        .collect();
    assert_eq!(activity.len(), 2);
    assert_eq!(activity[0]["phase"], "started");
    assert_eq!(activity[0]["task_id"], "t-1");
    assert_eq!(activity[1]["phase"], "finished");
    assert_eq!(activity[1]["ok"], true);
    assert_eq!(activity[1]["executed"], true);
    assert!(activity[1]["duration_ms"].as_f64().is_some());
}

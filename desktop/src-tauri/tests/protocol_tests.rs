use openfall_desktop_lib::protocol::{
    decode_binary_frame, encode_binary_frame, validate_json_envelope, validate_json_str,
    A11yElement, ActionCommandPayload, ActionResultPayload, BinaryFrameHeader, BinaryFrameType,
    Bounds, ClientCapabilities, ClockMetrics, CommandAction, CommandKind, CursorState,
    CursorStatePayload, Envelope, ErrorPayload, ExecutionMode, GuideAnnotatePayload,
    GuideAnnotation, GuideAnnotationKind, GuideClearPayload, LiveEventPayload, LiveProvider,
    MessageType, PerceptionA11yTreePayload, PerceptionFrameMetaPayload, PerceptionScope,
    PingPayload, Point, PongPayload, RiskCategory, SafetyConfirmRequestPayload,
    SafetyConfirmResponsePayload, SessionAckPayload, SessionHelloPayload, SessionSetConfigPayload,
    SessionSetModePayload, SessionStopPayload, SpeechSayPayload, StatusUpdatePayload, StopReason,
    TelemetryClockPayload, TranscriptPartialPayload, UserTextPayload, UserVoiceStatePayload,
    VoiceState, BINARY_HEADER_LEN, FLAG_IS_END_OR_KEYFRAME, FLAG_PRIVATE_APP_SCOPE,
    MAX_BINARY_PAYLOAD_LEN,
};
use openfall_desktop_lib::ws_client::validate_loopback_ws_url;
use serde_json::json;

#[test]
fn test_all_24_envelope_types_validate_against_schema() {
    let envelopes = vec![
        Envelope::new(
            MessageType::SessionHello,
            None,
            None,
            &SessionHelloPayload {
                client_name: "openfall-desktop".into(),
                client_version: "0.1.0".into(),
                os: "windows".into(),
                capabilities: ClientCapabilities {
                    drive_opt_in: false,
                    tts_enabled: false,
                    live_mode: true,
                    local_onnx_stt: true,
                },
                mode: ExecutionMode::Background,
                provider: "demo".into(),
                model: "demo:scripted".into(),
                decide_model: "local".into(),
                perception_scope: Some(PerceptionScope::FullscreenPixels),
                stt_backend: Some("batch".into()),
                session_token: Some("tok_123".into()),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::SessionSetMode,
            Some("s1".into()),
            None,
            &SessionSetModePayload {
                mode: ExecutionMode::Guide,
                drive_opt_in: Some(false),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::SessionSetConfig,
            Some("s1".into()),
            None,
            &SessionSetConfigPayload {
                provider: Some("openai".into()),
                model: Some("gpt-4o-mini".into()),
                decide_model: Some("local".into()),
                stt_backend: Some("onnx".into()),
                tts_enabled: Some(false),
                perception_scope: Some(PerceptionScope::PrivateApp),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::PerceptionFrameMeta,
            Some("s1".into()),
            None,
            &PerceptionFrameMetaPayload {
                frame_seq: 1,
                width: 1920,
                height: 1080,
                scope: PerceptionScope::FullscreenPixels,
                app_pid: None,
                app_start_time_ns: None,
                app_name: None,
                is_elevated_admin: false,
                frame_hash: "abc123".into(),
                changed_regions: Some(vec![Bounds {
                    x: 0.0,
                    y: 0.0,
                    w: 100.0,
                    h: 100.0,
                }]),
                filtered_animated_banner: false,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::PerceptionA11yTree,
            Some("s1".into()),
            None,
            &PerceptionA11yTreePayload {
                frame_seq: 1,
                app_pid: 99,
                app_start_time_ns: 123456,
                app_name: "Notepad".into(),
                window_title: "Untitled".into(),
                is_elevated_admin: false,
                elements: vec![A11yElement {
                    tag: "#1".into(),
                    role: "button".into(),
                    name: "Save".into(),
                    value: None,
                    bounds: Bounds {
                        x: 10.0,
                        y: 20.0,
                        w: 60.0,
                        h: 24.0,
                    },
                    enabled: true,
                    focused: false,
                    is_password: false,
                    patterns: vec!["invoke".into()],
                }],
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::UserText,
            Some("s1".into()),
            None,
            &UserTextPayload {
                text: "click save".into(),
                task_id: Some("t1".into()),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::UserVoiceState,
            Some("s1".into()),
            None,
            &UserVoiceStatePayload {
                state: VoiceState::PttStart,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::SafetyConfirmResponse,
            Some("s1".into()),
            None,
            &SafetyConfirmResponsePayload {
                confirm_id: "c1".into(),
                approved: true,
                reason: None,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::ActionResult,
            Some("s1".into()),
            None,
            &ActionResultPayload {
                action_id: "a1".into(),
                task_id: Some("t1".into()),
                ok: true,
                executed: true,
                mode: ExecutionMode::Background,
                message: "done".into(),
                error_code: None,
                duration_ms: 4.5,
                human_takeover: Some(false),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::SessionStop,
            Some("s1".into()),
            None,
            &SessionStopPayload {
                reason: StopReason::DoubleEsc,
                emergency: true,
            },
        )
        .unwrap(),
        Envelope::new(MessageType::Ping, None, None, &PingPayload { seq: 1 }).unwrap(),
        Envelope::new(
            MessageType::SessionAck,
            Some("s1".into()),
            None,
            &SessionAckPayload {
                session_id: "s1".into(),
                server_version: "0.1.0".into(),
                mode: ExecutionMode::Background,
                privacy_label: "Screen -> demo".into(),
                providers_available: vec!["demo".into()],
                onnx_models: vec!["parakeet:v3".into()],
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::TranscriptPartial,
            Some("s1".into()),
            None,
            &TranscriptPartialPayload {
                text: "hello".into(),
                is_final: false,
                stt_engine: "streaming".into(),
                latency_ms: 12.0,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::StatusUpdate,
            Some("s1".into()),
            None,
            &StatusUpdatePayload {
                state: "thinking".into(),
                task_id: Some("t1".into()),
                step_index: Some(1),
                step_total: Some(3),
                active_step: Some("Click Save".into()),
                privacy_label: "Screen -> demo".into(),
                is_elevated_admin_warning: Some(false),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::CursorState,
            Some("s1".into()),
            None,
            &CursorStatePayload {
                state: CursorState::Acting,
                x: Some(100.0),
                y: Some(200.0),
                label: Some("Clicking".into()),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::ActionCommand,
            Some("s1".into()),
            None,
            &ActionCommandPayload {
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
                    command: None,
                    ms: None,
                },
                mode: ExecutionMode::Background,
                requires_confirm: false,
                confirm_id: None,
                target_tag: Some("#1".into()),
                target_bounds: None,
                narration: Some("Clicking button".into()),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::SafetyConfirmRequest,
            Some("s1".into()),
            None,
            &SafetyConfirmRequestPayload {
                confirm_id: "c1".into(),
                task_id: "t1".into(),
                action_id: "a1".into(),
                risk_category: RiskCategory::Email,
                summary: "Send email".into(),
                command_preview: "CLICK #1".into(),
                timeout_sec: 30,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::GuideAnnotate,
            Some("s1".into()),
            None,
            &GuideAnnotatePayload {
                clear_existing: true,
                annotations: vec![GuideAnnotation {
                    id: "g1".into(),
                    kind: GuideAnnotationKind::Arrow,
                    bounds: None,
                    from: Some(Point { x: 10.0, y: 10.0 }),
                    to: Some(Point { x: 100.0, y: 100.0 }),
                    text: Some("Click here".into()),
                    target_tag: Some("#1".into()),
                    color: Some("#38bdf8".into()),
                }],
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::GuideClear,
            Some("s1".into()),
            None,
            &GuideClearPayload {
                reason: "single_esc".into(),
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::SpeechSay,
            Some("s1".into()),
            None,
            &SpeechSayPayload {
                text: "Done".into(),
                interrupt: false,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::LiveEvent,
            Some("s1".into()),
            None,
            &LiveEventPayload {
                provider: LiveProvider::GeminiLive,
                event_type: "tool_call".into(),
                tool_name: Some("act".into()),
                text: None,
                gated: true,
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::TelemetryClock,
            Some("s1".into()),
            None,
            &TelemetryClockPayload {
                task_id: "t1".into(),
                turn_id: "turn1".into(),
                clocks: ClockMetrics {
                    t_audio_capture_ms: 1.0,
                    t_stt_ms: 2.0,
                    t_perception_ms: 3.0,
                    t_decide_ms: 4.0,
                    t_plan_first_line_ms: 5.0,
                    t_exec_ms: 6.0,
                    t_total_ms: 21.0,
                },
            },
        )
        .unwrap(),
        Envelope::new(
            MessageType::Error,
            Some("s1".into()),
            None,
            &ErrorPayload {
                code: "err".into(),
                message: "oops".into(),
                fatal: false,
                reply_to: None,
            },
        )
        .unwrap(),
        Envelope::new(MessageType::Pong, None, None, &PongPayload { seq: 1 }).unwrap(),
    ];

    assert_eq!(envelopes.len(), 24);
    for env in envelopes {
        let json_str = env.to_json_string().unwrap();
        let parsed = validate_json_str(&json_str).unwrap();
        assert_eq!(parsed.msg_type, env.msg_type);
    }
}

#[test]
fn test_a11y_element_value_serializes_null_while_other_options_omit() {
    let elem = A11yElement {
        tag: "#1".into(),
        role: "button".into(),
        name: "OK".into(),
        value: None,
        bounds: Bounds {
            x: 1.0,
            y: 2.0,
            w: 3.0,
            h: 4.0,
        },
        enabled: true,
        focused: false,
        is_password: false,
        patterns: vec!["invoke".into()],
    };
    let val = serde_json::to_value(&elem).unwrap();
    assert!(val.get("value").is_some());
    assert!(val.get("value").unwrap().is_null());

    let cmd = CommandAction {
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
        command: None,
        ms: Some(100),
    };
    let cmd_val = serde_json::to_value(&cmd).unwrap();
    assert!(cmd_val.get("target_tag").is_none());
    assert!(cmd_val.get("command").is_none());
}

#[test]
fn test_deny_unknown_fields_and_schema_rejects_extra_props() {
    let bad = json!({
        "v": 1,
        "type": "ping",
        "id": "123",
        "ts_ns": 100,
        "payload": { "seq": 1, "extra_field": true }
    });
    assert!(validate_json_envelope(&bad).is_err());

    let bad_top = json!({
        "v": 1,
        "type": "ping",
        "id": "123",
        "ts_ns": 100,
        "unexpected": 42,
        "payload": { "seq": 1 }
    });
    assert!(validate_json_envelope(&bad_top).is_err());
    assert!(serde_json::from_value::<Envelope>(bad_top).is_err());
}

#[test]
fn test_binary_frame_header_13_byte_big_endian_and_bounds() {
    let payload = b"jpeg-bytes-here";
    let frame = encode_binary_frame(
        BinaryFrameType::JpegVideo,
        FLAG_IS_END_OR_KEYFRAME | FLAG_PRIVATE_APP_SCOPE,
        0,
        0x0102_0304,
        payload,
    )
    .unwrap();

    assert_eq!(frame.len(), BINARY_HEADER_LEN + payload.len());
    assert_eq!(frame[0], 0x01); // version
    assert_eq!(frame[1], 0x01); // jpeg_video
    assert_eq!(frame[2], 0x03); // flags
    assert_eq!(&frame[3..5], &[0x00, 0x00]); // meta=0
    assert_eq!(&frame[5..9], &[0x01, 0x02, 0x03, 0x04]); // seq BE
    assert_eq!(
        &frame[9..13],
        &(payload.len() as u32).to_be_bytes()
    );

    let (hdr, body) = decode_binary_frame(&frame).unwrap();
    assert_eq!(hdr.frame_type, BinaryFrameType::JpegVideo);
    assert_eq!(hdr.seq, 0x0102_0304);
    assert_eq!(body, payload);

    // PCM16 audio frame with 16000 Hz meta
    let pcm = vec![0u8; 640];
    let audio_frame =
        encode_binary_frame(BinaryFrameType::PcmAudio, 0, 16000, 7, &pcm).unwrap();
    let (ahdr, abody) = decode_binary_frame(&audio_frame).unwrap();
    assert_eq!(ahdr.frame_type, BinaryFrameType::PcmAudio);
    assert_eq!(ahdr.meta, 16000);
    assert_eq!(abody.len(), 640);

    // Reject short buffer
    assert!(decode_binary_frame(&frame[..12]).is_err());
    // Reject bad version
    let mut bad_ver = frame.clone();
    bad_ver[0] = 2;
    assert!(decode_binary_frame(&bad_ver).is_err());
    // Reject bad frame_type
    let mut bad_type = frame.clone();
    bad_type[1] = 0x09;
    assert!(decode_binary_frame(&bad_type).is_err());
    // Reject payload length mismatch
    let mut truncated = frame.clone();
    truncated.pop();
    assert!(decode_binary_frame(&truncated).is_err());
    // Reject > MAX_BINARY_PAYLOAD_LEN
    assert!(BinaryFrameHeader::new(
        BinaryFrameType::JpegVideo,
        0,
        0,
        1,
        MAX_BINARY_PAYLOAD_LEN + 1
    )
    .is_err());
}

#[test]
fn test_loopback_ws_url_enforcement() {
    assert!(validate_loopback_ws_url("ws://127.0.0.1:8765/v1/session").is_ok());
    assert!(validate_loopback_ws_url("ws://[::1]:8765/v1/session").is_ok());
    assert!(validate_loopback_ws_url("ws://localhost:8765/v1/session").is_ok());
    assert!(validate_loopback_ws_url("ws://192.168.1.10:8765/v1/session").is_err());
    assert!(validate_loopback_ws_url("wss://evil.example.com/v1/session").is_err());
}

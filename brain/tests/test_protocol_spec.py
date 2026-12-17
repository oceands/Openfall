"""Protocol Draft 2020-12 schema, 13-byte binary framing, and BrainConfig tests."""

from __future__ import annotations

import json
import struct

import pytest
from jsonschema import Draft202012Validator, ValidationError

from openfall_brain.config import BrainConfig, load_config, validate_loopback_host
from openfall_brain.protocol import (
    BINARY_HEADER_STRUCT,
    FLAG_KEYFRAME_OR_END,
    FLAG_PRIVATE_APP_SCOPE,
    FRAME_TYPE_JPEG,
    FRAME_TYPE_PCM,
    MAX_BINARY_PAYLOAD_LEN,
    ProtocolError,
    decode_binary_frame,
    encode_binary_frame,
    load_protocol_schema,
    make_action_command,
    make_envelope,
    make_session_ack,
    validate_envelope,
)


def test_protocol_schema_is_valid_draft_2020_12() -> None:
    schema = load_protocol_schema()
    assert schema["$schema"] == "https://json-schema.org/draft/2020-12/schema"
    assert schema["additionalProperties"] is False
    Draft202012Validator.check_schema(schema)


def test_envelope_constructors_and_validation() -> None:
    ack = make_session_ack(
        session_id="sess_1",
        server_version="0.1.0",
        mode="background",
        privacy_label="Screen -> demo",
        providers_available=["demo", "ollama"],
        onnx_models=[],
    )
    validate_envelope(ack)

    cmd = make_action_command(
        session_id="sess_1",
        action_id="act_1",
        task_id="task_1",
        command={"kind": "click", "target_tag": "#1"},
        mode="background",
        requires_confirm=False,
        target_tag="#1",
        target_bounds={"x": 10.0, "y": 20.0, "w": 80.0, "h": 30.0},
    )
    validate_envelope(cmd)

    # A11yElement allows value: null
    a11y = make_envelope(
        "perception.a11y_tree",
        {
            "frame_seq": 1,
            "app_pid": 1234,
            "app_start_time_ns": 999999,
            "app_name": "Notepad",
            "window_title": "Untitled",
            "is_elevated_admin": False,
            "elements": [
                {
                    "tag": "#1",
                    "role": "button",
                    "name": "Save",
                    "value": None,
                    "bounds": {"x": 10, "y": 20, "w": 60, "h": 24},
                    "enabled": True,
                    "focused": False,
                    "is_password": False,
                    "patterns": ["invoke"],
                }
            ],
        },
    )
    validate_envelope(a11y)


def test_envelope_rejects_unknown_fields_and_bad_types() -> None:
    bad_env = {
        "v": 1,
        "type": "ping",
        "id": "p1",
        "ts_ns": 10,
        "payload": {"seq": 1},
        "unexpected_extra": True,
    }
    with pytest.raises(ValidationError):
        validate_envelope(bad_env)

    bad_payload = {
        "v": 1,
        "type": "ping",
        "id": "p2",
        "ts_ns": 10,
        "payload": {"seq": 1, "extra": "nope"},
    }
    with pytest.raises(ValidationError):
        validate_envelope(bad_payload)


def test_binary_frame_roundtrip_and_strict_header() -> None:
    pcm = b"\x01\x02\x03\x04" * 80
    encoded = encode_binary_frame(
        FRAME_TYPE_PCM,
        pcm,
        flags=FLAG_KEYFRAME_OR_END | FLAG_PRIVATE_APP_SCOPE,
        meta=16000,
        seq=42,
    )
    assert len(encoded) == 13 + len(pcm)
    version, ftype, flags, meta, seq, plen = BINARY_HEADER_STRUCT.unpack_from(encoded, 0)
    assert (version, ftype, flags, meta, seq, plen) == (1, 2, 3, 16000, 42, len(pcm))

    decoded = decode_binary_frame(encoded)
    assert decoded.version == 1
    assert decoded.frame_type == FRAME_TYPE_PCM
    assert decoded.meta == 16000
    assert decoded.seq == 42
    assert decoded.payload == pcm

    # JPEG frame
    jpg = b"\xff\xd8\xff\xd9"
    dec_jpg = decode_binary_frame(encode_binary_frame(FRAME_TYPE_JPEG, jpg, seq=7))
    assert dec_jpg.frame_type == FRAME_TYPE_JPEG
    assert dec_jpg.payload == jpg


def test_binary_frame_rejects_invalid_headers() -> None:
    with pytest.raises(ProtocolError):
        decode_binary_frame(b"\x01\x01\x00\x00\x00")  # too short

    bad_ver = struct.pack(">BBBHII", 2, 1, 0, 0, 1, 0)
    with pytest.raises(ProtocolError):
        decode_binary_frame(bad_ver)

    bad_type = struct.pack(">BBBHII", 1, 9, 0, 0, 1, 0)
    with pytest.raises(ProtocolError):
        decode_binary_frame(bad_type)

    bad_len = struct.pack(">BBBHII", 1, 1, 0, 0, 1, 5) + b"abc"
    with pytest.raises(ProtocolError):
        decode_binary_frame(bad_len)

    oversized = struct.pack(">BBBHII", 1, 1, 0, 0, 1, MAX_BINARY_PAYLOAD_LEN + 1)
    with pytest.raises(ProtocolError):
        decode_binary_frame(oversized)


def test_brain_config_loopback_and_no_secrets_on_disk(tmp_path, monkeypatch) -> None:
    assert validate_loopback_host("127.0.0.1") == "127.0.0.1"
    assert validate_loopback_host("::1") == "::1"
    assert validate_loopback_host("localhost") == "localhost"

    with pytest.raises(ValueError):
        BrainConfig(ws_host="0.0.0.0")
    with pytest.raises(ValueError):
        BrainConfig(ws_host="192.168.1.50")

    monkeypatch.setenv("OPENAI_API_KEY", "sk-test-secret-key-12345")
    monkeypatch.setenv("OPENFALL_SESSION_TOKEN", "session-secret-xyz")
    monkeypatch.setenv("OPENFALL_PROVIDER", "openai")

    cfg_path = tmp_path / "config.json"
    cfg = load_config(cfg_path)
    assert cfg.provider == "openai"
    assert cfg.get_api_key("openai") == "sk-test-secret-key-12345"
    assert cfg.session_token == "session-secret-xyz"

    cfg.save_non_secret(cfg_path)
    saved_text = cfg_path.read_text(encoding="utf-8")
    assert "sk-test-secret-key-12345" not in saved_text
    assert "session-secret-xyz" not in saved_text
    parsed = json.loads(saved_text)
    assert parsed["provider"] == "openai"

"""Openfall v1 protocol envelope validation and 13-byte binary frame codec."""

from __future__ import annotations

import json
import os
import struct
import time
import uuid
from dataclasses import dataclass
from enum import Enum
from functools import lru_cache
from pathlib import Path
from typing import Any

from jsonschema import Draft202012Validator, FormatChecker

PROTOCOL_VERSION = 1
FRAME_TYPE_JPEG = 0x01
FRAME_TYPE_PCM = 0x02
FLAG_KEYFRAME_OR_END = 0x01
FLAG_PRIVATE_APP_SCOPE = 0x02
MAX_BINARY_PAYLOAD_LEN = 16_777_216
MAX_JS_SAFE_INT = 9_007_199_254_740_991

BINARY_HEADER_STRUCT = struct.Struct(">BBBHII")
assert BINARY_HEADER_STRUCT.size == 13

_PROCESS_START_NS = time.monotonic_ns()


class ProtocolError(ValueError):
    """Raised on binary framing or envelope contract errors."""


class ExecutionMode(str, Enum):
    DRY_RUN = "dry_run"
    BACKGROUND = "background"
    DRIVE = "drive"
    GUIDE = "guide"


class PerceptionScope(str, Enum):
    FULLSCREEN_PIXELS = "fullscreen_pixels"
    PRIVATE_APP = "private_app"


class CursorState(str, Enum):
    IDLE = "idle"
    LISTENING = "listening"
    THINKING = "thinking"
    ACTING = "acting"
    GUIDING = "guiding"
    WAITING_CONFIRM = "waiting_confirm"
    PAUSED_HUMAN = "paused_human"


class RiskCategory(str, Enum):
    MESSAGING = "messaging"
    EMAIL = "email"
    DELETE = "delete"
    PAYMENT = "payment"
    CREDENTIALS = "credentials"
    DESTRUCTIVE = "destructive"
    LIVE_TOOL = "live_tool"


def now_ts_ns() -> int:
    """Monotonic nanoseconds since process start (guaranteed < 2^53)."""
    delta = time.monotonic_ns() - _PROCESS_START_NS
    return min(max(0, delta), MAX_JS_SAFE_INT)


def find_protocol_schema_path() -> Path:
    """Locate ``protocol/openfall-protocol.v1.json``."""
    env_override = os.environ.get("OPENFALL_PROTOCOL_PATH")
    if env_override:
        p = Path(env_override)
        if p.is_file():
            return p
    here = Path(__file__).resolve()
    for parent in here.parents:
        candidate = parent / "protocol" / "openfall-protocol.v1.json"
        if candidate.is_file():
            return candidate
    cwd_candidate = Path.cwd() / "protocol" / "openfall-protocol.v1.json"
    if cwd_candidate.is_file():
        return cwd_candidate
    raise FileNotFoundError("Could not locate protocol/openfall-protocol.v1.json")


@lru_cache(maxsize=1)
def load_protocol_schema() -> dict[str, Any]:
    path = find_protocol_schema_path()
    return json.loads(path.read_text(encoding="utf-8"))


@lru_cache(maxsize=1)
def get_envelope_validator() -> Draft202012Validator:
    schema = load_protocol_schema()
    Draft202012Validator.check_schema(schema)
    return Draft202012Validator(schema, format_checker=FormatChecker())


def validate_envelope(envelope: dict[str, Any]) -> None:
    """Validate an envelope against the Draft 2020-12 protocol schema."""
    get_envelope_validator().validate(envelope)


def make_envelope(
    msg_type: str,
    payload: dict[str, Any],
    *,
    session_id: str | None = None,
    reply_to: str | None = None,
    msg_id: str | None = None,
    ts_ns: int | None = None,
    validate: bool = True,
) -> dict[str, Any]:
    """Construct and optionally validate a v1 protocol envelope."""
    env: dict[str, Any] = {
        "v": PROTOCOL_VERSION,
        "type": msg_type,
        "id": msg_id or uuid.uuid4().hex,
        "ts_ns": now_ts_ns() if ts_ns is None else ts_ns,
        "payload": payload,
    }
    if session_id:
        env["session_id"] = session_id
    if reply_to:
        env["reply_to"] = reply_to
    if validate:
        validate_envelope(env)
    return env


def make_session_ack(
    *,
    session_id: str,
    server_version: str,
    mode: str,
    privacy_label: str,
    providers_available: list[str],
    onnx_models: list[str],
    reply_to: str | None = None,
) -> dict[str, Any]:
    return make_envelope(
        "session.ack",
        {
            "session_id": session_id,
            "server_version": server_version,
            "mode": mode,
            "privacy_label": privacy_label,
            "providers_available": providers_available,
            "onnx_models": onnx_models,
        },
        session_id=session_id,
        reply_to=reply_to,
    )


def make_transcript_partial(
    *,
    session_id: str,
    text: str,
    is_final: bool,
    stt_engine: str,
    latency_ms: float,
) -> dict[str, Any]:
    return make_envelope(
        "transcript.partial",
        {
            "text": text,
            "is_final": is_final,
            "stt_engine": stt_engine,
            "latency_ms": max(0.0, float(latency_ms)),
        },
        session_id=session_id,
    )


def make_status_update(
    *,
    session_id: str,
    state: str,
    privacy_label: str,
    task_id: str | None = None,
    step_index: int | None = None,
    step_total: int | None = None,
    active_step: str | None = None,
    is_elevated_admin_warning: bool | None = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "state": state,
        "privacy_label": privacy_label,
    }
    if task_id:
        payload["task_id"] = task_id
    if step_index is not None:
        payload["step_index"] = step_index
    if step_total is not None:
        payload["step_total"] = step_total
    if active_step is not None:
        payload["active_step"] = active_step
    if is_elevated_admin_warning is not None:
        payload["is_elevated_admin_warning"] = is_elevated_admin_warning
    return make_envelope("status.update", payload, session_id=session_id)


def make_cursor_state(
    *,
    session_id: str,
    state: str | CursorState,
    x: float | None = None,
    y: float | None = None,
    label: str | None = None,
) -> dict[str, Any]:
    state_str = state.value if isinstance(state, CursorState) else state
    payload: dict[str, Any] = {"state": state_str}
    if x is not None:
        payload["x"] = float(x)
    if y is not None:
        payload["y"] = float(y)
    if label is not None:
        payload["label"] = label
    return make_envelope("cursor.state", payload, session_id=session_id)


def make_action_command(
    *,
    session_id: str,
    action_id: str,
    task_id: str,
    command: dict[str, Any],
    mode: str,
    requires_confirm: bool,
    confirm_id: str | None = None,
    target_tag: str | None = None,
    target_bounds: dict[str, float] | None = None,
    narration: str | None = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "action_id": action_id,
        "task_id": task_id,
        "command": command,
        "mode": mode,
        "requires_confirm": requires_confirm,
    }
    if confirm_id:
        payload["confirm_id"] = confirm_id
    if target_tag:
        payload["target_tag"] = target_tag
    if target_bounds is not None:
        payload["target_bounds"] = target_bounds
    if narration is not None:
        payload["narration"] = narration
    return make_envelope("action.command", payload, session_id=session_id)


def make_safety_confirm_request(
    *,
    session_id: str,
    confirm_id: str,
    task_id: str,
    action_id: str,
    risk_category: str,
    summary: str,
    command_preview: str,
    timeout_sec: int = 30,
) -> dict[str, Any]:
    return make_envelope(
        "safety.confirm_request",
        {
            "confirm_id": confirm_id,
            "task_id": task_id,
            "action_id": action_id,
            "risk_category": risk_category,
            "summary": summary,
            "command_preview": command_preview,
            "timeout_sec": max(1, int(timeout_sec)),
        },
        session_id=session_id,
    )


def make_guide_annotate(
    *,
    session_id: str,
    annotations: list[dict[str, Any]],
    clear_existing: bool = False,
) -> dict[str, Any]:
    return make_envelope(
        "guide.annotate",
        {
            "clear_existing": clear_existing,
            "annotations": annotations,
        },
        session_id=session_id,
    )


def make_guide_clear(*, session_id: str, reason: str) -> dict[str, Any]:
    return make_envelope("guide.clear", {"reason": reason}, session_id=session_id)


def make_speech_say(*, session_id: str, text: str, interrupt: bool = False) -> dict[str, Any]:
    return make_envelope("speech.say", {"text": text, "interrupt": interrupt}, session_id=session_id)


def make_live_event(
    *,
    session_id: str,
    provider: str,
    event_type: str,
    gated: bool,
    tool_name: str | None = None,
    text: str | None = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "provider": provider,
        "event_type": event_type,
        "gated": gated,
    }
    if tool_name is not None:
        payload["tool_name"] = tool_name
    if text is not None:
        payload["text"] = text
    return make_envelope("live.event", payload, session_id=session_id)


def make_telemetry_clock(
    *,
    session_id: str,
    task_id: str,
    turn_id: str,
    clocks: dict[str, float],
) -> dict[str, Any]:
    return make_envelope(
        "telemetry.clock",
        {
            "task_id": task_id,
            "turn_id": turn_id,
            "clocks": clocks,
        },
        session_id=session_id,
    )


def make_error(
    *,
    code: str,
    message: str,
    fatal: bool = False,
    session_id: str | None = None,
    reply_to: str | None = None,
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "code": code,
        "message": message,
        "fatal": fatal,
    }
    if reply_to:
        payload["reply_to"] = reply_to
    return make_envelope("error", payload, session_id=session_id, reply_to=reply_to)


def make_pong(*, seq: int, session_id: str | None = None, reply_to: str | None = None) -> dict[str, Any]:
    return make_envelope("pong", {"seq": int(seq)}, session_id=session_id, reply_to=reply_to)


@dataclass(frozen=True)
class BinaryFrame:
    version: int
    frame_type: int
    flags: int
    meta: int
    seq: int
    payload: bytes


def encode_binary_frame(
    frame_type: int,
    payload: bytes,
    *,
    flags: int = 0,
    meta: int = 0,
    seq: int = 0,
    version: int = PROTOCOL_VERSION,
) -> bytes:
    """Encode a 13-byte big-endian (>BBBHII) binary frame + payload."""
    if version != PROTOCOL_VERSION:
        raise ProtocolError(f"Unsupported binary frame version: {version}")
    if frame_type not in (FRAME_TYPE_JPEG, FRAME_TYPE_PCM):
        raise ProtocolError(f"Unsupported binary frame_type: {frame_type}")
    if not (0 <= flags <= 0xFF):
        raise ProtocolError(f"Invalid flags byte: {flags}")
    if not (0 <= meta <= 0xFFFF):
        raise ProtocolError(f"Invalid meta u16: {meta}")
    if not (0 <= seq <= 0xFFFFFFFF):
        raise ProtocolError(f"Invalid seq u32: {seq}")
    payload_len = len(payload)
    if payload_len > MAX_BINARY_PAYLOAD_LEN:
        raise ProtocolError(
            f"Binary payload length {payload_len} exceeds maximum {MAX_BINARY_PAYLOAD_LEN}"
        )
    header = BINARY_HEADER_STRUCT.pack(version, frame_type, flags, meta, seq, payload_len)
    return header + payload


def decode_binary_frame(data: bytes | bytearray | memoryview) -> BinaryFrame:
    """Decode and strictly validate a 13-byte big-endian (>BBBHII) binary frame."""
    buf = memoryview(data)
    if len(buf) < BINARY_HEADER_STRUCT.size:
        raise ProtocolError(
            f"Binary frame too short: {len(buf)} bytes (minimum {BINARY_HEADER_STRUCT.size})"
        )
    version, frame_type, flags, meta, seq, payload_len = BINARY_HEADER_STRUCT.unpack_from(buf, 0)
    if version != PROTOCOL_VERSION:
        raise ProtocolError(f"Invalid binary frame version: {version}")
    if frame_type not in (FRAME_TYPE_JPEG, FRAME_TYPE_PCM):
        raise ProtocolError(f"Invalid binary frame_type: {frame_type}")
    if payload_len > MAX_BINARY_PAYLOAD_LEN:
        raise ProtocolError(
            f"Binary payload length {payload_len} exceeds maximum {MAX_BINARY_PAYLOAD_LEN}"
        )
    actual_len = len(buf) - BINARY_HEADER_STRUCT.size
    if actual_len != payload_len:
        raise ProtocolError(
            f"Binary payload length mismatch: header declares {payload_len}, actual {actual_len}"
        )
    payload = bytes(buf[BINARY_HEADER_STRUCT.size :])
    return BinaryFrame(
        version=version,
        frame_type=frame_type,
        flags=flags,
        meta=meta,
        seq=seq,
        payload=payload,
    )

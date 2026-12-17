"""Tests for Live Mode clients (Gemini Live & OpenAI Realtime) and LiveToolGate routing."""

from __future__ import annotations

import asyncio
from dataclasses import dataclass
import json
import os
from pathlib import Path
import sys
from typing import Any

import pytest

SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(SRC_DIR) not in sys.path:
    sys.path.insert(0, str(SRC_DIR))

from openfall_brain.live import CANONICAL_TOOL_NAMES, GeminiLiveClient, OpenAiRealtimeClient


@dataclass
class _FakeGateDecision:
    allowed: bool
    requires_confirm: bool
    risk_category: str | None
    reason: str
    sanitized_args: dict[str, Any]


class _StubLiveToolGate:
    """Deterministic LiveToolGate matching SPEC §3.2 contract for isolated tests."""

    def __init__(self) -> None:
        self.calls: list[tuple[str, dict[str, Any], str]] = []

    def evaluate_tool_call(
        self,
        tool_name: str,
        args: dict[str, Any],
        mode: Any,
        context: Any = None,
    ) -> _FakeGateDecision:
        mode_val = mode.value if hasattr(mode, "value") else str(mode)
        self.calls.append((tool_name, dict(args), mode_val))

        cmd = str(args.get("command") or "")
        if "rm -rf /" in cmd:
            return _FakeGateDecision(
                allowed=False,
                requires_confirm=False,
                risk_category="destructive",
                reason="Blocked destructive shell pattern: rm -rf /",
                sanitized_args=dict(args),
            )
        if mode_val == "guide" and tool_name == "act":
            return _FakeGateDecision(
                allowed=False,
                requires_confirm=False,
                risk_category=None,
                reason="Guide mode refuses mutating actions",
                sanitized_args=dict(args),
            )
        text = str(args.get("text") or args.get("goal") or "").lower()
        if any(tok in text for tok in ("send email", "payment", "delete")):
            return _FakeGateDecision(
                allowed=True,
                requires_confirm=True,
                risk_category="email" if "email" in text else "payment",
                reason="Confirmation required for sensitive action",
                sanitized_args=dict(args),
            )
        return _FakeGateDecision(
            allowed=True,
            requires_confirm=False,
            risk_category=None,
            reason="ok",
            sanitized_args=dict(args),
        )


def _get_live_gate() -> Any:
    try:
        from openfall_brain.safety.policy import LiveToolGate

        return LiveToolGate()
    except ImportError:
        return _StubLiveToolGate()


class _FakeWebSocket:
    def __init__(self, inbound_messages: list[str]) -> None:
        self.sent: list[dict[str, Any]] = []
        self._queue: asyncio.Queue[str | None] = asyncio.Queue()
        for msg in inbound_messages:
            self._queue.put_nowait(msg)
        self.closed = False

    def push_server_message(self, payload: dict[str, Any]) -> None:
        self._queue.put_nowait(json.dumps(payload))

    def finish(self) -> None:
        self._queue.put_nowait(None)

    async def send(self, data: str) -> None:
        self.sent.append(json.loads(data))

    async def close(self) -> None:
        self.closed = True
        self._queue.put_nowait(None)

    def __aiter__(self) -> _FakeWebSocket:
        return self

    async def __anext__(self) -> str:
        item = await self._queue.get()
        if item is None:
            raise StopAsyncIteration
        return item


@pytest.mark.asyncio
async def test_gemini_live_registers_5_tools_and_gates_calls() -> None:
    ws = _FakeWebSocket([])
    events: list[dict[str, Any]] = []
    executed: list[tuple[str, dict[str, Any]]] = []
    gate = _get_live_gate()

    async def on_event(ev: dict[str, Any]) -> None:
        events.append(ev)

    async def on_exec(name: str, args: dict[str, Any], decision: Any) -> dict[str, Any]:
        executed.append((name, args))
        return {"ok": True}

    async def fake_connect(url: str, **kwargs: Any) -> _FakeWebSocket:
        return ws

    client = GeminiLiveClient(
        api_key="AIzaFakeKeyDoNotLeak",
        model="gemini-2.0-flash-live",
        tool_gate=gate,
        on_event=on_event,
        mode="background",
        ws_connect=fake_connect,
        on_tool_execute=on_exec,
    )
    await client.start()

    setup_msg = ws.sent[0]
    decls = setup_msg["setup"]["tools"][0]["functionDeclarations"]
    assert tuple(d["name"] for d in decls) == CANONICAL_TOOL_NAMES

    await client.send_audio(b"\x01\x02" * 160)
    await client.send_image(b"\xff\xd8\xff\xd9")
    await client.send_text("hello")
    assert len(ws.sent) == 4

    # 1. Safe 'find' tool call -> executed
    ws.push_server_message(
        {
            "toolCall": {
                "functionCalls": [
                    {"id": "c1", "name": "find", "args": {"query": "Search box"}},
                    {"id": "c2", "name": "act", "args": {"kind": "shell", "command": "rm -rf /"}},
                    {"id": "c3", "name": "act", "args": {"kind": "click", "text": "send email now"}},
                ]
            }
        }
    )
    ws.finish()
    await asyncio.sleep(0.05)
    await client.stop()

    assert executed == [("find", {"query": "Search box"})]
    tool_resp = next(m["toolResponse"]["functionResponses"] for m in ws.sent if "toolResponse" in m)
    by_id = {r["id"]: r["response"] for r in tool_resp}
    assert by_id["c1"]["ok"] is True
    assert by_id["c2"]["ok"] is False
    assert by_id["c3"]["requires_confirm"] is True

    event_types = [e["event_type"] for e in events]
    assert "tool_call" in event_types
    assert "tool_blocked" in event_types
    assert "tool_confirm_required" in event_types
    assert "AIzaFakeKeyDoNotLeak" not in json.dumps(events)


@pytest.mark.asyncio
async def test_openai_realtime_registers_5_tools_and_enforces_guide_mode() -> None:
    ws = _FakeWebSocket([])
    events: list[dict[str, Any]] = []
    executed: list[tuple[str, dict[str, Any]]] = []
    captured_headers: dict[str, str] = {}
    gate = _get_live_gate()

    async def on_event(ev: dict[str, Any]) -> None:
        events.append(ev)

    async def on_exec(name: str, args: dict[str, Any], decision: Any) -> dict[str, Any]:
        executed.append((name, args))
        return {"ok": True}

    async def fake_connect(url: str, **kwargs: Any) -> _FakeWebSocket:
        hdrs = kwargs.get("additional_headers") or kwargs.get("extra_headers") or {}
        captured_headers.update(hdrs)
        return ws

    client = OpenAiRealtimeClient(
        api_key="sk-test-openai-live-secret",
        model="gpt-4o-realtime-preview",
        tool_gate=gate,
        on_event=on_event,
        mode="guide",
        ws_connect=fake_connect,
        on_tool_execute=on_exec,
    )
    await client.start()

    assert captured_headers.get("Authorization") == "Bearer sk-test-openai-live-secret"
    tools = ws.sent[0]["session"]["tools"]
    assert tuple(t["name"] for t in tools) == CANONICAL_TOOL_NAMES

    await client.send_audio(b"\x00\x00" * 160)
    await client.send_image(b"\xff\xd8\xff\xd9")
    await client.send_text("explain this button")

    ws.push_server_message({"type": "session.created"})
    ws.push_server_message(
        {
            "type": "response.function_call_arguments.done",
            "call_id": "call_1",
            "name": "act",
            "arguments": json.dumps({"kind": "click", "target_tag": "#1"}),
        }
    )
    ws.push_server_message(
        {
            "type": "response.function_call_arguments.done",
            "call_id": "call_2",
            "name": "say",
            "arguments": json.dumps({"text": "Click the blue button."}),
        }
    )
    ws.finish()
    await asyncio.sleep(0.05)
    await client.stop()

    # In guide mode, 'act' must be blocked while 'say' is allowed
    assert executed == [("say", {"text": "Click the blue button."})]
    blocked_events = [e for e in events if e["event_type"] == "tool_blocked"]
    assert len(blocked_events) == 1
    assert blocked_events[0]["tool_name"] == "act"
    assert blocked_events[0]["gated"] is True
    assert "sk-test-openai-live-secret" not in json.dumps(events)


@pytest.mark.asyncio
async def test_live_confirm_callback_gates_mutating_tools_and_allows_when_approved() -> None:
    ws = _FakeWebSocket([])
    events: list[dict[str, Any]] = []
    executed: list[str] = []
    gate = _get_live_gate()

    async def on_event(ev: dict[str, Any]) -> None:
        events.append(ev)

    async def on_confirm(req: dict[str, Any]) -> bool:
        return req["tool_name"] == "task"

    async def on_exec(name: str, args: dict[str, Any]) -> dict[str, Any]:
        executed.append(name)
        return {"ok": True, "tool": name}

    async def fake_connect(url: str, **kwargs: Any) -> _FakeWebSocket:
        return ws

    from openfall_brain.protocol import ExecutionMode
    from openfall_brain.safety.policy import SafetyContext

    client = GeminiLiveClient(
        api_key="AIzaFakeConfirmKey1234567890",
        model="gemini-2.0-flash-live",
        tool_gate=gate,
        on_event=on_event,
        mode=ExecutionMode.BACKGROUND,
        context=SafetyContext(active_app="Settings"),
        ws_connect=fake_connect,
        on_confirm_request=on_confirm,
        on_tool_execute=on_exec,
    )
    await client.start()

    ws.push_server_message(
        {
            "toolCall": {
                "functionCalls": [
                    {"id": "t1", "name": "check", "args": {"query": "is button visible"}},
                    {"id": "t2", "name": "act", "args": {"kind": "click", "text": "delete file"}},
                    {"id": "t3", "name": "task", "args": {"goal": "open settings"}},
                ]
            }
        }
    )
    ws.finish()
    await asyncio.sleep(0.05)
    await client.stop()

    assert executed == ["check", "task"]
    tool_resp = next(m["toolResponse"]["functionResponses"] for m in ws.sent if "toolResponse" in m)
    by_id = {r["id"]: r["response"] for r in tool_resp}
    assert by_id["t1"]["ok"] is True
    assert by_id["t2"]["requires_confirm"] is True
    assert by_id["t3"]["ok"] is True


@pytest.mark.asyncio
async def test_openai_realtime_deduplicates_call_id_across_done_events() -> None:
    ws = _FakeWebSocket([])
    events: list[dict[str, Any]] = []
    executed: list[tuple[str, dict[str, Any]]] = []
    confirm_requests: list[dict[str, Any]] = []
    gate = _get_live_gate()

    async def on_event(ev: dict[str, Any]) -> None:
        events.append(ev)

    async def on_confirm(req: dict[str, Any]) -> bool:
        confirm_requests.append(req)
        return True

    async def on_exec(name: str, args: dict[str, Any]) -> dict[str, Any]:
        executed.append((name, args))
        return {"ok": True}

    async def fake_connect(url: str, **kwargs: Any) -> _FakeWebSocket:
        return ws

    from openfall_brain.protocol import ExecutionMode
    from openfall_brain.safety.policy import SafetyContext

    client = OpenAiRealtimeClient(
        api_key="sk-test-dedup-key-1234567890",
        model="gpt-4o-realtime-preview",
        tool_gate=gate,
        on_event=on_event,
        mode=ExecutionMode.BACKGROUND,
        context=SafetyContext(active_app="Notes"),
        on_confirm_request=on_confirm,
        on_tool_execute=on_exec,
        ws_connect=fake_connect,
    )
    await client.start()

    dup_args = json.dumps({"kind": "click", "target_tag": "#2"})
    ws.push_server_message(
        {
            "type": "response.function_call_arguments.done",
            "call_id": "call_dup_1",
            "name": "act",
            "arguments": dup_args,
        }
    )
    ws.push_server_message(
        {
            "type": "response.output_item.done",
            "item": {
                "type": "function_call",
                "call_id": "call_dup_1",
                "name": "act",
                "arguments": dup_args,
            },
        }
    )
    ws.finish()
    await asyncio.sleep(0.05)
    await client.stop()

    assert len(confirm_requests) == 1
    assert confirm_requests[0]["call_id"] == "call_dup_1"
    assert len(executed) == 1
    assert executed[0] == ("act", {"kind": "click", "target_tag": "#2"})
    tool_outputs = [m for m in ws.sent if m.get("type") == "conversation.item.create" and m.get("item", {}).get("type") == "function_call_output"]
    assert len(tool_outputs) == 1


@pytest.mark.asyncio
async def test_live_clients_include_desktop_system_instructions_and_playback() -> None:
    import os
    from openfall_brain.audio.playback import PcmAudioPlayer, parse_pcm_sample_rate, wrap_pcm16_wav

    ws_gemini = _FakeWebSocket([])
    ws_openai = _FakeWebSocket([])
    gate = _get_live_gate()

    async def noop_event(ev: dict[str, Any]) -> None:
        del ev

    async def connect_g(url: str, **kwargs: Any) -> _FakeWebSocket:
        del url, kwargs
        return ws_gemini

    async def connect_o(url: str, **kwargs: Any) -> _FakeWebSocket:
        del url, kwargs
        return ws_openai

    g_client = GeminiLiveClient(
        api_key="AIzaFakeSetupKey1234567890",
        model="gemini-2.0-flash-live",
        tool_gate=gate,
        on_event=noop_event,
        ws_connect=connect_g,
    )
    await g_client.start()
    assert "systemInstruction" in ws_gemini.sent[0]["setup"]
    assert "Openfall Live" in ws_gemini.sent[0]["setup"]["systemInstruction"]["parts"][0]["text"]
    await g_client.stop()

    o_client = OpenAiRealtimeClient(
        api_key="sk-fake-setup-1234567890",
        model="gpt-4o-realtime-preview",
        tool_gate=gate,
        on_event=noop_event,
        ws_connect=connect_o,
    )
    await o_client.start()
    assert "Openfall Live" in ws_openai.sent[0]["session"]["instructions"]
    await o_client.stop()

    played: list[tuple[bytes, int]] = []
    player = PcmAudioPlayer(play_sink=lambda pcm, rate: played.append((pcm, rate)))
    player.enqueue(b"\x01\x02" * 40, sample_rate=parse_pcm_sample_rate("audio/pcm;rate=24000"))
    await asyncio.sleep(0.05)
    assert played == [(b"\x01\x02" * 40, 24000)]
    wav = wrap_pcm16_wav(b"\x01\x02" * 40, sample_rate=24000)
    assert wav[:4] == b"RIFF"
    player.close()


@pytest.mark.skipif(
    not os.environ.get("OPENFALL_LIVE_SMOKE"),
    reason="Set OPENFALL_LIVE_SMOKE=1 to run live API smoke test",
)
@pytest.mark.asyncio
async def test_live_api_opt_in_smoke() -> None:
    import os

    gemini_key = os.environ.get("GEMINI_API_KEY", "").strip()
    assert gemini_key, "OPENFALL_LIVE_SMOKE=1 requires GEMINI_API_KEY"
    events: list[dict[str, Any]] = []
    client = GeminiLiveClient(
        api_key=gemini_key,
        model="gemini-2.0-flash-live",
        tool_gate=_get_live_gate(),
        on_event=lambda ev: asyncio.sleep(0, result=events.append(ev)),
    )
    await client.start()
    await asyncio.sleep(1.5)
    await client.stop()
    assert any(e.get("event_type") == "setup_complete" for e in events)

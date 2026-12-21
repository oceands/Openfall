"""End-to-end WebSocket server & BrainSession tests."""

from __future__ import annotations

import asyncio
import json
from collections.abc import AsyncIterator
from typing import Any

import pytest
import websockets

from openfall_brain.config import BrainConfig
from openfall_brain.protocol import (
    FRAME_TYPE_PCM,
    encode_binary_frame,
    make_envelope,
    validate_envelope,
)
from openfall_brain.providers.base import LlmProvider
from openfall_brain.server.session import BrainSession
from openfall_brain.server.ws_server import OpenfallWsServer


def _hello(
    *,
    token: str | None = None,
    mode: str = "background",
    drive_opt_in: bool = False,
    provider: str = "demo",
) -> dict[str, Any]:
    payload: dict[str, Any] = {
        "client_name": "pytest",
        "client_version": "0.1.0",
        "os": "windows",
        "capabilities": {
            "drive_opt_in": drive_opt_in,
            "tts_enabled": False,
            "live_mode": False,
            "local_onnx_stt": False,
        },
        "mode": mode,
        "provider": provider,
        "model": "scripted",
        "decide_model": "local",
    }
    if token is not None:
        payload["session_token"] = token
    return make_envelope("session.hello", payload)


async def _recv_until(ws, predicate, timeout: float = 3.0) -> list[dict[str, Any]]:
    seen: list[dict[str, Any]] = []
    deadline = asyncio.get_running_loop().time() + timeout
    while asyncio.get_running_loop().time() < deadline:
        remaining = max(0.05, deadline - asyncio.get_running_loop().time())
        raw = await asyncio.wait_for(ws.recv(), timeout=remaining)
        env = json.loads(raw)
        validate_envelope(env)
        seen.append(env)
        if predicate(env):
            return seen
    raise AssertionError(f"Timed out waiting for message; seen={[m['type'] for m in seen]}")


@pytest.mark.asyncio
async def test_ws_auth_rejects_bad_token_with_1008(monkeypatch) -> None:
    monkeypatch.setenv("OPENFALL_SESSION_TOKEN", "expected-secret-token")
    cfg = BrainConfig(ws_port=0)
    async with OpenfallWsServer(cfg) as srv:
        url = f"ws://127.0.0.1:{srv.bound_port}/v1/session"
        async with websockets.connect(url, proxy=None) as ws:
            await ws.send(json.dumps(_hello(token="wrong-token")))
            msg = json.loads(await ws.recv())
            assert msg["type"] == "error"
            assert msg["payload"]["code"] == "unauthorized"
            with pytest.raises(websockets.ConnectionClosed) as exc_info:
                await ws.recv()
            assert exc_info.value.rcvd is not None and exc_info.value.rcvd.code == 1008


@pytest.mark.asyncio
async def test_ws_drive_opt_in_rejected_and_falls_back(monkeypatch) -> None:
    monkeypatch.setenv("OPENFALL_SESSION_TOKEN", "tok-123")
    cfg = BrainConfig(ws_port=0)
    async with OpenfallWsServer(cfg) as srv:
        url = f"ws://127.0.0.1:{srv.bound_port}/v1/session"
        async with websockets.connect(url, proxy=None) as ws:
            await ws.send(json.dumps(_hello(token="tok-123", mode="drive", drive_opt_in=False)))
            seen = await _recv_until(ws, lambda m: m["type"] == "session.ack")
            assert seen[0]["type"] == "error"
            assert seen[0]["payload"]["code"] == "drive_not_opted_in"
            assert seen[1]["type"] == "session.ack"
            assert seen[1]["payload"]["mode"] == "background"


@pytest.mark.asyncio
async def test_ws_confirmation_ordering_and_a11y_bounds_resolution() -> None:
    cfg = BrainConfig(ws_port=0, confirm_timeout_sec=2)
    async with OpenfallWsServer(cfg) as srv:
        url = f"ws://127.0.0.1:{srv.bound_port}/v1/session"
        async with websockets.connect(url, proxy=None) as ws:
            await ws.send(json.dumps(_hello()))
            await _recv_until(ws, lambda m: m["type"] == "session.ack")

            # Send a11y tree with a password field (value must be scrubbed) and an Email Send button
            await ws.send(
                json.dumps(
                    make_envelope(
                        "perception.a11y_tree",
                        {
                            "frame_seq": 1,
                            "app_pid": 4242,
                            "app_start_time_ns": 1000,
                            "app_name": "Gmail",
                            "window_title": "Compose",
                            "is_elevated_admin": False,
                            "elements": [
                                {
                                    "tag": "#1",
                                    "role": "button",
                                    "name": "Send email",
                                    "value": None,
                                    "bounds": {"x": 500, "y": 400, "w": 90, "h": 34},
                                    "enabled": True,
                                    "focused": False,
                                    "is_password": False,
                                    "patterns": ["invoke"],
                                },
                                {
                                    "tag": "#2",
                                    "role": "textbox",
                                    "name": "Password",
                                    "value": "secret-leak",
                                    "bounds": {"x": 100, "y": 100, "w": 200, "h": 30},
                                    "enabled": True,
                                    "focused": False,
                                    "is_password": True,
                                    "patterns": ["value"],
                                },
                            ],
                        },
                    )
                )
            )

            await ws.send(json.dumps(make_envelope("user.text", {"text": "send email"})))
            seen = await _recv_until(ws, lambda m: m["type"] == "safety.confirm_request")
            # Ensure action.command was NOT emitted before confirmation
            assert not any(m["type"] == "action.command" and m["payload"]["requires_confirm"] for m in seen)

            confirm_req = seen[-1]
            cid = confirm_req["payload"]["confirm_id"]
            assert confirm_req["payload"]["risk_category"] == "email"

            # Approve confirmation
            await ws.send(
                json.dumps(
                    make_envelope(
                        "safety.confirm_response",
                        {"confirm_id": cid, "approved": True},
                    )
                )
            )
            after = await _recv_until(ws, lambda m: m["type"] == "action.command")
            cmd_msg = after[-1]
            assert cmd_msg["payload"]["confirm_id"] == cid
            assert cmd_msg["payload"]["requires_confirm"] is True
            assert cmd_msg["payload"]["target_bounds"] == {
                "x": 500.0,
                "y": 400.0,
                "w": 90.0,
                "h": 34.0,
            }


@pytest.mark.asyncio
async def test_ws_confirmation_timeout_fails_closed() -> None:
    cfg = BrainConfig(ws_port=0, confirm_timeout_sec=1)
    async with OpenfallWsServer(cfg) as srv:
        url = f"ws://127.0.0.1:{srv.bound_port}/v1/session"
        async with websockets.connect(url, proxy=None) as ws:
            await ws.send(json.dumps(_hello()))
            await _recv_until(ws, lambda m: m["type"] == "session.ack")
            await ws.send(
                json.dumps(
                    make_envelope(
                        "perception.a11y_tree",
                        {
                            "frame_seq": 1,
                            "app_pid": 5151,
                            "app_start_time_ns": 1000,
                            "app_name": "Finder",
                            "window_title": "Files",
                            "is_elevated_admin": False,
                            "elements": [
                                {
                                    "tag": "#1",
                                    "role": "button",
                                    "name": "Delete file",
                                    "value": None,
                                    "bounds": {"x": 50, "y": 50, "w": 80, "h": 30},
                                    "enabled": True,
                                    "focused": False,
                                    "is_password": False,
                                    "patterns": ["invoke"],
                                }
                            ],
                        },
                    )
                )
            )
            await ws.send(json.dumps(make_envelope("user.text", {"text": "delete file"})))
            await _recv_until(ws, lambda m: m["type"] == "safety.confirm_request")
            seen = await _recv_until(
                ws,
                lambda m: m["type"] == "status.update" and m["payload"]["state"] == "cancelled",
                timeout=3.0,
            )
            assert not any(
                m["type"] == "action.command" and m["payload"]["command"]["kind"] == "click"
                for m in seen
            )


class _SlowSecondLineProvider(LlmProvider):
    name = "slow_test"

    def __init__(self, release_second: asyncio.Event) -> None:
        super().__init__(model="slow")
        self._release_second = release_second

    async def stream_plan_lines(
        self, prompt: str, perception: dict[str, Any] | None = None
    ) -> AsyncIterator[str]:
        del prompt, perception
        yield "CLICK 10 20"
        await self._release_second.wait()
        yield 'DONE "finished"'

    async def complete_json(self, prompt: str, schema: dict[str, Any]) -> dict[str, Any]:
        del prompt, schema
        return {"route": "plan", "confidence": 1.0, "rationale": "ok"}


@pytest.mark.asyncio
async def test_streaming_planner_emits_first_line_before_second_arrives() -> None:
    release_second = asyncio.Event()
    emitted: list[dict[str, Any]] = []
    session = BrainSession(
        config=BrainConfig(),
        emit=lambda msg: emitted.append(msg),
        provider_override=_SlowSecondLineProvider(release_second),
    )
    await session.handle_envelope(_hello())
    await session.handle_envelope(make_envelope("user.text", {"text": "do two steps"}))

    # Poll briefly until first action.command arrives while second line is still blocked
    for _ in range(50):
        if any(m["type"] == "action.command" for m in emitted):
            break
        await asyncio.sleep(0.01)

    cmds = [m for m in emitted if m["type"] == "action.command"]
    assert len(cmds) == 1
    assert cmds[0]["payload"]["command"]["kind"] == "click"

    release_second.set()
    for _ in range(50):
        if any(m["type"] == "telemetry.clock" for m in emitted):
            break
        await asyncio.sleep(0.01)

    assert any(
        m["type"] == "action.command" and m["payload"]["command"]["kind"] == "done"
        for m in emitted
    )
    await session.close()


@pytest.mark.asyncio
async def test_binary_pcm_frame_and_ping_pong() -> None:
    cfg = BrainConfig(ws_port=0)
    async with OpenfallWsServer(cfg) as srv:
        url = f"ws://127.0.0.1:{srv.bound_port}/v1/session"
        async with websockets.connect(url, proxy=None) as ws:
            await ws.send(json.dumps(_hello()))
            await _recv_until(ws, lambda m: m["type"] == "session.ack")
            await ws.send(json.dumps(make_envelope("ping", {"seq": 9})))
            seen = await _recv_until(ws, lambda m: m["type"] == "pong")
            assert seen[-1]["payload"]["seq"] == 9

            pcm = b"\x00\x10" * 320
            await ws.send(encode_binary_frame(FRAME_TYPE_PCM, pcm, meta=16000, seq=1))
            await ws.send(json.dumps(make_envelope("user.voice_state", {"state": "ptt_start"})))
            await _recv_until(
                ws, lambda m: m["type"] == "cursor.state" and m["payload"]["state"] == "listening"
            )
            await ws.send(json.dumps(make_envelope("user.voice_state", {"state": "ptt_stop"})))
            await _recv_until(
                ws, lambda m: m["type"] == "cursor.state" and m["payload"]["state"] == "idle"
            )


@pytest.mark.asyncio
async def test_session_handle_text_stt_backend_wiring_and_live_callbacks(monkeypatch) -> None:
    session = BrainSession(config=BrainConfig())
    events = await session.handle_text("Click submit", task_id="task_headless_1")
    assert any(m["type"] == "action.command" for m in events)
    assert any(m["type"] == "telemetry.clock" for m in events)

    # Wiring stt_backend via session.set_config attaches recognizers
    await session.handle_envelope(_hello())
    await session.handle_envelope(make_envelope("session.set_config", {"stt_backend": "batch"}))
    assert session.streaming_stt.stt_engine == "batch"
    assert session.streaming_stt._recognizer is not None

    await session.handle_envelope(make_envelope("session.set_config", {"stt_backend": "parakeet:v3"}))
    assert session.streaming_stt.stt_engine == "parakeet:v3"
    assert session.streaming_stt._recognizer is not None

    await session.handle_envelope(make_envelope("session.set_config", {"stt_backend": "streaming"}))
    assert session.streaming_stt.stt_engine == "streaming"
    assert session.streaming_stt._recognizer is not None

    await session.handle_envelope(make_envelope("session.set_config", {"stt_backend": "local_onnx"}))
    assert session.streaming_stt.stt_engine == "local_onnx"
    assert session.streaming_stt._recognizer is not None

    await session.handle_envelope(make_envelope("session.set_config", {"stt_backend": "cloud"}))
    assert session.streaming_stt.stt_engine == "cloud"
    assert session.streaming_stt._recognizer is not None

    # Live client receives mode, context, on_confirm_request, and on_tool_execute
    captured_kwargs: dict[str, Any] = {}

    class _FakeLiveClient:
        def __init__(self, api_key: str, model: str, tool_gate: Any, on_event: Any, **kwargs: Any) -> None:
            del api_key, model, tool_gate, on_event
            captured_kwargs.update(kwargs)
            self.mode = kwargs.get("mode", "background")

        async def start(self) -> None:
            return None

        async def stop(self) -> None:
            return None

    import openfall_brain.live.gemini_live as gemini_live_mod

    monkeypatch.setattr(gemini_live_mod, "GeminiLiveClient", _FakeLiveClient)
    await session.handle_envelope(make_envelope("session.set_mode", {"mode": "guide"}))
    await session.handle_envelope(make_envelope("user.voice_state", {"state": "live_start"}))

    assert captured_kwargs["mode"] == "guide"
    assert captured_kwargs["context"] is not None
    assert callable(captured_kwargs["on_confirm_request"])
    assert callable(captured_kwargs["on_tool_execute"])
    await session.close()


class _TwoTurnProvider(LlmProvider):
    name = "two_turn_test"

    def __init__(self) -> None:
        super().__init__(model="multi")
        self.seen_prompts: list[str] = []

    async def stream_plan_lines(
        self, prompt: str, perception: dict[str, Any] | None = None
    ) -> AsyncIterator[str]:
        self.seen_prompts.append(prompt)
        if len(self.seen_prompts) == 1:
            yield "CLICK 100 200"
        else:
            yield 'TYPE "hello"'
            yield 'DONE "multi-turn complete"'

    async def complete_json(self, prompt: str, schema: dict[str, Any]) -> dict[str, Any]:
        del prompt, schema
        return {"route": "plan", "confidence": 1.0, "rationale": "ok"}


@pytest.mark.asyncio
async def test_multi_turn_planner_waits_for_action_result_and_replans() -> None:
    provider = _TwoTurnProvider()
    cfg = BrainConfig(max_plan_turns=4)
    emitted: list[dict[str, Any]] = []
    session = BrainSession(
        config=cfg,
        emit=lambda msg: emitted.append(msg),
        provider_override=provider,
    )
    await session.handle_envelope(_hello())
    await session.handle_envelope(make_envelope("user.text", {"text": "search docs"}))

    # Wait for Turn 1 action.command
    for _ in range(60):
        if any(m["type"] == "action.command" for m in emitted):
            break
        await asyncio.sleep(0.01)

    first_cmd = next(m for m in emitted if m["type"] == "action.command")
    assert first_cmd["payload"]["command"]["kind"] == "click"
    action_id = first_cmd["payload"]["action_id"]

    # Send action.result + fresh frame meta to unblock Turn 2 immediately
    await session.handle_envelope(
        make_envelope(
            "action.result",
            {
                "action_id": action_id,
                "task_id": first_cmd["payload"]["task_id"],
                "ok": True,
                "executed": True,
                "mode": "background",
                "message": "clicked search box",
                "duration_ms": 4.2,
            },
        )
    )
    await session.handle_envelope(
        make_envelope(
            "perception.frame_meta",
            {
                "frame_seq": 2,
                "width": 1280,
                "height": 720,
                "scope": "fullscreen_pixels",
                "is_elevated_admin": False,
                "frame_hash": "deadbeef02",
                "filtered_animated_banner": False,
            },
        )
    )

    for _ in range(80):
        if any(
            m["type"] == "action.command" and m["payload"]["command"]["kind"] == "done"
            for m in emitted
        ):
            break
        await asyncio.sleep(0.01)

    assert len(provider.seen_prompts) == 2
    assert "clicked search box" in provider.seen_prompts[1]
    kinds = [m["payload"]["command"]["kind"] for m in emitted if m["type"] == "action.command"]
    assert kinds == ["click", "type", "done"]
    await session.close()


@pytest.mark.asyncio
async def test_session_injects_app_notes_and_stale_and_risky_pixel(tmp_path) -> None:
    from openfall_brain.providers.base import format_perception_prompt
    from openfall_brain.routines.store import RoutineStore

    store = RoutineStore(root_dir=tmp_path)
    store.set_app_notes("Notepad", "Press Ctrl+S only after checking title; token=sk-secret-value-12345")

    captured: list[str] = []

    class _NoteCapturingProvider(LlmProvider):
        name = "note_test"

        def __init__(self) -> None:
            super().__init__(model="notes")
            self.turn = 0

        async def stream_plan_lines(
            self, prompt: str, perception: dict[str, Any] | None = None
        ) -> AsyncIterator[str]:
            self.turn += 1
            captured.append(format_perception_prompt(prompt, perception))
            if self.turn == 1:
                yield "CLICK 10 20"
            else:
                yield "CLICK 150 215"
                yield 'DONE "finished"'

        async def complete_json(self, prompt: str, schema: dict[str, Any]) -> dict[str, Any]:
            del prompt, schema
            return {"route": "plan", "confidence": 1.0, "rationale": "ok"}

    emitted: list[dict[str, Any]] = []
    session = BrainSession(
        config=BrainConfig(max_plan_turns=3, mode="drive"),
        emit=lambda msg: emitted.append(msg),
        provider_override=_NoteCapturingProvider(),
        routine_store=store,
    )
    await session.handle_envelope(_hello(mode="drive", drive_opt_in=True))
    await session.handle_envelope(
        make_envelope(
            "perception.frame_meta",
            {
                "frame_seq": 1,
                "width": 1280,
                "height": 720,
                "scope": "private_app",
                "app_name": "Notepad",
                "is_elevated_admin": False,
                "frame_hash": "samehash01",
                "filtered_animated_banner": False,
            },
        )
    )
    await session.handle_envelope(
        make_envelope(
            "perception.a11y_tree",
            {
                "frame_seq": 1,
                "app_pid": 111,
                "app_start_time_ns": 999,
                "app_name": "Notepad",
                "window_title": "Untitled - Notepad",
                "is_elevated_admin": False,
                "elements": [
                    {
                        "tag": "#5",
                        "role": "button",
                        "name": "Delete All",
                        "value": None,
                        "bounds": {"x": 100, "y": 200, "w": 120, "h": 40},
                        "enabled": True,
                        "focused": False,
                        "is_password": False,
                        "patterns": ["invoke"],
                    }
                ],
            },
        )
    )

    await session.handle_envelope(make_envelope("user.text", {"text": "test notes and pixel"}))
    for _ in range(60):
        if any(m["type"] == "action.command" for m in emitted):
            break
        await asyncio.sleep(0.01)

    first_cmd = next(m for m in emitted if m["type"] == "action.command")
    await session.handle_envelope(
        make_envelope(
            "action.result",
            {
                "action_id": first_cmd["payload"]["action_id"],
                "task_id": first_cmd["payload"]["task_id"],
                "ok": True,
                "executed": True,
                "mode": "drive",
                "message": "clicked",
                "duration_ms": 2.0,
            },
        )
    )
    # Keep same frame_hash to trigger stale hint on Turn 2
    await session.handle_envelope(
        make_envelope(
            "perception.frame_meta",
            {
                "frame_seq": 2,
                "width": 1280,
                "height": 720,
                "scope": "private_app",
                "app_name": "Notepad",
                "is_elevated_admin": False,
                "frame_hash": "samehash01",
                "filtered_animated_banner": False,
            },
        )
    )

    # Turn 2 attempts pixel click on Delete All -> must trigger safety.confirm_request!
    for _ in range(80):
        if any(m["type"] == "safety.confirm_request" for m in emitted):
            break
        await asyncio.sleep(0.01)

    assert len(captured) >= 2
    assert "Press Ctrl+S only after checking title" in captured[0]
    assert "sk-secret-value-12345" not in captured[0]
    assert "screen appeared unchanged" in captured[1].lower()

    cfm = next(m for m in emitted if m["type"] == "safety.confirm_request")
    await session.handle_envelope(
        make_envelope(
            "safety.confirm_response",
            {"confirm_id": cfm["payload"]["confirm_id"], "approved": False},
        )
    )
    await session.close()


@pytest.mark.asyncio
async def test_session_repeat_again_and_private_mode_auto_proposes_routine(tmp_path) -> None:
    from openfall_brain.routines.store import RoutineStore

    store = RoutineStore(root_dir=tmp_path)

    class _SemanticMultiStepProvider(LlmProvider):
        name = "semantic_test"

        async def stream_plan_lines(
            self, prompt: str, perception: dict[str, Any] | None = None
        ) -> AsyncIterator[str]:
            del prompt, perception
            yield 'SET_VALUE #1 "draft note"'
            yield "INVOKE #2"
            yield 'DONE "saved draft"'

        async def complete_json(self, prompt: str, schema: dict[str, Any]) -> dict[str, Any]:
            del prompt, schema
            return {"route": "plan", "confidence": 1.0, "rationale": "ok"}

    emitted: list[dict[str, Any]] = []
    session = BrainSession(
        config=BrainConfig(perception_scope="private_app", max_plan_turns=1),
        emit=lambda msg: emitted.append(msg),
        provider_override=_SemanticMultiStepProvider(model="sem"),
        routine_store=store,
    )
    await session.handle_envelope(_hello())
    await session.handle_envelope(
        make_envelope(
            "session.set_config",
            {"perception_scope": "private_app"},
        )
    )
    await session.handle_envelope(
        make_envelope(
            "perception.a11y_tree",
            {
                "frame_seq": 1,
                "app_pid": 200,
                "app_start_time_ns": 555,
                "app_name": "NotesApp",
                "window_title": "Editor",
                "is_elevated_admin": False,
                "elements": [
                    {
                        "tag": "#1",
                        "role": "textbox",
                        "name": "Body",
                        "value": None,
                        "bounds": {"x": 10, "y": 10, "w": 200, "h": 80},
                        "enabled": True,
                        "focused": True,
                        "is_password": False,
                        "patterns": ["value"],
                    },
                    {
                        "tag": "#2",
                        "role": "button",
                        "name": "Save",
                        "value": None,
                        "bounds": {"x": 10, "y": 100, "w": 80, "h": 30},
                        "enabled": True,
                        "focused": False,
                        "is_password": False,
                        "patterns": ["invoke"],
                    },
                ],
            },
        )
    )

    await session.handle_envelope(make_envelope("user.text", {"text": "save note draft"}))
    for _ in range(60):
        if any(m["type"] == "telemetry.clock" for m in emitted):
            break
        await asyncio.sleep(0.01)

    proposals = store.list_proposals()
    assert len(proposals) == 1
    assert proposals[0]["app_key"] == "notesapp"
    assert len(proposals[0]["steps"]) == 2

    # Instant "again" repeats the last executed command with zero AI calls
    prev_cmds = len([m for m in emitted if m["type"] == "action.command"])
    await session.handle_envelope(make_envelope("user.text", {"text": "again"}))
    for _ in range(60):
        if len([m for m in emitted if m["type"] == "action.command"]) > prev_cmds:
            break
        await asyncio.sleep(0.01)

    cmds_after = [m for m in emitted if m["type"] == "action.command"]
    assert len(cmds_after) == prev_cmds + 1
    assert cmds_after[-1]["payload"]["command"]["kind"] == "invoke"
    await session.close()

"""Thin websockets client for Gemini Multimodal Live API."""

from __future__ import annotations

import asyncio
import base64
from collections.abc import Awaitable, Callable
import json
from typing import Any

from openfall_brain.live import (
    CANONICAL_TOOL_NAMES,
    CANONICAL_TOOLS,
    build_live_system_instruction,
    build_safety_context,
    connect_ws,
    invoke_confirm_callback,
    invoke_tool_execute_callback,
    scrub_live_text,
)

try:
    from openfall_brain.protocol import ExecutionMode
except Exception:  # pragma: no cover
    ExecutionMode = str  # type: ignore[misc, assignment]

try:
    from openfall_brain.safety.policy import SafetyContext
except Exception:  # pragma: no cover
    SafetyContext = Any  # type: ignore[misc, assignment]


GEMINI_LIVE_WS_URL = (
    "wss://generativelanguage.googleapis.com/ws/"
    "google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent"
)


class GeminiLiveClient:
    """Thin async websockets client for Gemini Live with LiveToolGate enforcement."""

    provider_name = "gemini_live"

    def __init__(
        self,
        api_key: str,
        model: str,
        tool_gate: Any,
        on_event: Callable[[dict[str, Any]], Awaitable[None]],
        *,
        mode: ExecutionMode | str = getattr(ExecutionMode, "BACKGROUND", "background"),
        context: SafetyContext | None = None,
        on_confirm_request: Callable[[dict[str, Any]], Awaitable[bool]] | None = None,
        on_tool_execute: Callable[[str, dict[str, Any]], Awaitable[Any]] | None = None,
        ws_connect: Callable[..., Any] | None = None,
        endpoint_url: str | None = None,
        system_instruction: str | None = None,
    ) -> None:
        self._api_key = api_key
        self.model = model
        self._tool_gate = tool_gate
        self.tool_gate = tool_gate
        self.on_event = on_event
        self.mode = mode
        self.context = context
        self._ws_connect = ws_connect
        self._endpoint_url = endpoint_url
        self._on_tool_execute = on_tool_execute
        self._on_confirm_request = on_confirm_request
        self.system_instruction = system_instruction or build_live_system_instruction(
            mode.value if hasattr(mode, "value") else str(mode)
        )

        self._ws: Any = None
        self._recv_task: asyncio.Task[None] | None = None
        self._running = False

    @property
    def is_running(self) -> bool:
        return self._running and self._ws is not None

    def _build_url(self) -> str:
        base = self._endpoint_url or GEMINI_LIVE_WS_URL
        sep = "&" if "?" in base else "?"
        return f"{base}{sep}key={self._api_key}"

    def _build_setup_message(self) -> dict[str, Any]:
        model_name = self.model if self.model.startswith("models/") else f"models/{self.model}"
        return {
            "setup": {
                "model": model_name,
                "systemInstruction": {
                    "parts": [{"text": self.system_instruction}],
                },
                "generationConfig": {
                    "responseModalities": ["AUDIO", "TEXT"],
                },
                "tools": [
                    {
                        "functionDeclarations": [
                            {
                                "name": tool["name"],
                                "description": tool["description"],
                                "parameters": tool["parameters"],
                            }
                            for tool in CANONICAL_TOOLS
                        ]
                    }
                ],
            }
        }

    async def start(self) -> None:
        if self._running:
            return
        self._ws = await connect_ws(self._build_url(), ws_connect=self._ws_connect)
        self._running = True
        await self._send_json(self._build_setup_message())
        self._recv_task = asyncio.create_task(self._recv_loop())

    async def send_audio(self, pcm16: bytes) -> None:
        self._ensure_started()
        encoded = base64.b64encode(pcm16).decode("ascii")
        await self._send_json(
            {
                "realtimeInput": {
                    "mediaChunks": [
                        {
                            "mimeType": "audio/pcm;rate=16000",
                            "data": encoded,
                        }
                    ]
                }
            }
        )

    async def send_image(self, jpeg_bytes: bytes) -> None:
        self._ensure_started()
        encoded = base64.b64encode(jpeg_bytes).decode("ascii")
        await self._send_json(
            {
                "realtimeInput": {
                    "mediaChunks": [
                        {
                            "mimeType": "image/jpeg",
                            "data": encoded,
                        }
                    ]
                }
            }
        )

    async def send_text(self, text: str) -> None:
        self._ensure_started()
        await self._send_json(
            {
                "clientContent": {
                    "turns": [{"role": "user", "parts": [{"text": text}]}],
                    "turnComplete": True,
                }
            }
        )

    async def stop(self) -> None:
        self._running = False
        task = self._recv_task
        self._recv_task = None
        if task is not None and not task.done():
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass
        ws = self._ws
        self._ws = None
        if ws is not None:
            try:
                await ws.close()
            except Exception:
                pass

    def _ensure_started(self) -> None:
        if not self._running or self._ws is None:
            raise RuntimeError("GeminiLiveClient is not started")

    async def _send_json(self, payload: dict[str, Any]) -> None:
        self._ensure_started()
        await self._ws.send(json.dumps(payload))

    async def _recv_loop(self) -> None:
        try:
            async for raw in self._ws:
                if not self._running:
                    break
                if isinstance(raw, bytes):
                    raw = raw.decode("utf-8", errors="replace")
                try:
                    msg = json.loads(raw)
                except json.JSONDecodeError:
                    continue
                if isinstance(msg, dict):
                    await self._handle_server_message(msg)
        except asyncio.CancelledError:
            raise
        except Exception as exc:
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "error",
                    "text": scrub_live_text(str(exc), self._api_key),
                    "gated": False,
                }
            )

    async def _handle_server_message(self, msg: dict[str, Any]) -> None:
        if "setupComplete" in msg:
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "setup_complete",
                    "gated": False,
                }
            )

        server_content = msg.get("serverContent")
        if isinstance(server_content, dict):
            model_turn = server_content.get("modelTurn")
            if isinstance(model_turn, dict):
                for part in model_turn.get("parts") or []:
                    if not isinstance(part, dict):
                        continue
                    if "text" in part:
                        await self.on_event(
                            {
                                "provider": self.provider_name,
                                "event_type": "text",
                                "text": str(part["text"]),
                                "gated": False,
                            }
                        )
                    inline = part.get("inlineData")
                    if isinstance(inline, dict) and inline.get("data"):
                        await self.on_event(
                            {
                                "provider": self.provider_name,
                                "event_type": "audio",
                                "data": inline.get("data"),
                                "mime_type": inline.get("mimeType", "audio/pcm"),
                                "gated": False,
                            }
                        )
            if server_content.get("turnComplete"):
                await self.on_event(
                    {
                        "provider": self.provider_name,
                        "event_type": "turn_complete",
                        "gated": False,
                    }
                )

        tool_call = msg.get("toolCall")
        if isinstance(tool_call, dict):
            calls = tool_call.get("functionCalls") or []
            responses = []
            for call in calls:
                if isinstance(call, dict):
                    responses.append(await self._process_tool_call(call))
            if responses:
                await self._send_json({"toolResponse": {"functionResponses": responses}})

    async def _process_tool_call(self, call: dict[str, Any]) -> dict[str, Any]:
        call_id = str(call.get("id") or "")
        tool_name = str(call.get("name") or "")
        raw_args = call.get("args")
        args = dict(raw_args) if isinstance(raw_args, dict) else {}

        mode_str = self.mode.value if hasattr(self.mode, "value") else str(self.mode)
        ctx = build_safety_context(mode_str, self.context)
        if tool_name not in CANONICAL_TOOL_NAMES:
            reason = f"Unknown Live tool '{tool_name}'"
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "tool_blocked",
                    "tool_name": tool_name,
                    "text": reason,
                    "gated": True,
                }
            )
            return {"id": call_id, "name": tool_name, "response": {"ok": False, "error": reason}}

        decision = self._tool_gate.evaluate_tool_call(tool_name, args, self.mode, ctx)
        if not decision.allowed:
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "tool_blocked",
                    "tool_name": tool_name,
                    "text": decision.reason,
                    "gated": True,
                    "risk_category": decision.risk_category,
                }
            )
            return {
                "id": call_id,
                "name": tool_name,
                "response": {
                    "ok": False,
                    "blocked": True,
                    "reason": decision.reason,
                    "risk_category": decision.risk_category,
                },
            }

        sanitized_args = dict(getattr(decision, "sanitized_args", None) or args)
        if decision.requires_confirm:
            approved = False
            if self._on_confirm_request is not None:
                try:
                    approved = await invoke_confirm_callback(
                        self._on_confirm_request,
                        tool_name=tool_name,
                        args=sanitized_args,
                        decision=decision,
                        call_id=call_id,
                        provider=self.provider_name,
                    )
                except Exception:
                    approved = False
            if not approved:
                await self.on_event(
                    {
                        "provider": self.provider_name,
                        "event_type": "tool_confirm_required",
                        "tool_name": tool_name,
                        "text": decision.reason,
                        "gated": True,
                        "risk_category": decision.risk_category,
                        "args": sanitized_args,
                    }
                )
                return {
                    "id": call_id,
                    "name": tool_name,
                    "response": {
                        "ok": False,
                        "requires_confirm": True,
                        "risk_category": decision.risk_category,
                        "reason": decision.reason,
                    },
                }

        await self.on_event(
            {
                "provider": self.provider_name,
                "event_type": "tool_call",
                "tool_name": tool_name,
                "text": decision.reason,
                "gated": bool(decision.requires_confirm),
                "risk_category": decision.risk_category,
                "args": sanitized_args,
            }
        )

        if self._on_tool_execute is not None:
            result = await invoke_tool_execute_callback(
                self._on_tool_execute,
                tool_name=tool_name,
                args=sanitized_args,
                decision=decision,
            )
        else:
            result = {"ok": True, "tool": tool_name, "args": sanitized_args}

        return {"id": call_id, "name": tool_name, "response": result}


__all__ = ["GEMINI_LIVE_WS_URL", "GeminiLiveClient"]

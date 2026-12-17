"""Thin websockets client for OpenAI Realtime API."""

from __future__ import annotations

import asyncio
import base64
from collections import deque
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


OPENAI_REALTIME_WS_URL = "wss://api.openai.com/v1/realtime"


class OpenAiRealtimeClient:
    """Thin async websockets client for OpenAI Realtime with LiveToolGate enforcement."""

    provider_name = "openai_realtime"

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
        self._seen_call_ids: deque[str] = deque(maxlen=512)
        self._seen_call_id_set: set[str] = set()

    @property
    def is_running(self) -> bool:
        return self._running and self._ws is not None

    def _build_url(self) -> str:
        base = self._endpoint_url or OPENAI_REALTIME_WS_URL
        sep = "&" if "?" in base else "?"
        return f"{base}{sep}model={self.model}"

    def _build_session_update(self) -> dict[str, Any]:
        return {
            "type": "session.update",
            "session": {
                "instructions": self.system_instruction,
                "modalities": ["text", "audio"],
                "input_audio_format": "pcm16",
                "output_audio_format": "pcm16",
                "tools": [
                    {
                        "type": "function",
                        "name": tool["name"],
                        "description": tool["description"],
                        "parameters": tool["parameters"],
                    }
                    for tool in CANONICAL_TOOLS
                ],
                "tool_choice": "auto",
            },
        }

    async def start(self) -> None:
        if self._running:
            return
        headers = {
            "Authorization": f"Bearer {self._api_key}",
            "OpenAI-Beta": "realtime=v1",
        }
        self._ws = await connect_ws(self._build_url(), headers=headers, ws_connect=self._ws_connect)
        self._running = True
        await self._send_json(self._build_session_update())
        self._recv_task = asyncio.create_task(self._recv_loop())

    async def send_audio(self, pcm16: bytes) -> None:
        self._ensure_started()
        encoded = base64.b64encode(pcm16).decode("ascii")
        await self._send_json({"type": "input_audio_buffer.append", "audio": encoded})

    async def send_image(self, jpeg_bytes: bytes) -> None:
        self._ensure_started()
        encoded = base64.b64encode(jpeg_bytes).decode("ascii")
        await self._send_json(
            {
                "type": "conversation.item.create",
                "item": {
                    "type": "message",
                    "role": "user",
                    "content": [
                        {
                            "type": "input_image",
                            "image_url": f"data:image/jpeg;base64,{encoded}",
                        }
                    ],
                },
            }
        )

    async def send_text(self, text: str) -> None:
        self._ensure_started()
        await self._send_json(
            {
                "type": "conversation.item.create",
                "item": {
                    "type": "message",
                    "role": "user",
                    "content": [{"type": "input_text", "text": text}],
                },
            }
        )
        await self._send_json({"type": "response.create"})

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
            raise RuntimeError("OpenAiRealtimeClient is not started")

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
        msg_type = str(msg.get("type") or "")

        if msg_type in ("session.created", "session.updated"):
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "session_ready",
                    "gated": False,
                }
            )
            return

        if msg_type in ("response.text.delta", "response.audio_transcript.delta"):
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "text",
                    "text": str(msg.get("delta") or ""),
                    "gated": False,
                }
            )
            return

        if msg_type == "response.audio.delta":
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "audio",
                    "data": msg.get("delta") or "",
                    "mime_type": "audio/pcm",
                    "gated": False,
                }
            )
            return

        if msg_type == "response.function_call_arguments.done":
            await self._process_function_call(
                call_id=str(msg.get("call_id") or ""),
                tool_name=str(msg.get("name") or ""),
                raw_arguments=msg.get("arguments"),
            )
            return

        if msg_type == "response.output_item.done":
            item = msg.get("item")
            if isinstance(item, dict) and item.get("type") == "function_call":
                await self._process_function_call(
                    call_id=str(item.get("call_id") or ""),
                    tool_name=str(item.get("name") or ""),
                    raw_arguments=item.get("arguments"),
                )
            return

        if msg_type == "response.done":
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "turn_complete",
                    "gated": False,
                }
            )
            return

        if msg_type == "error":
            err = msg.get("error") if isinstance(msg.get("error"), dict) else {}
            err_msg = str(err.get("message") or msg.get("message") or "Realtime error")
            await self.on_event(
                {
                    "provider": self.provider_name,
                    "event_type": "error",
                    "text": scrub_live_text(err_msg, self._api_key),
                    "gated": False,
                }
            )

    async def _process_function_call(
        self,
        *,
        call_id: str,
        tool_name: str,
        raw_arguments: Any,
    ) -> None:
        if call_id:
            if call_id in self._seen_call_id_set:
                return
            if len(self._seen_call_ids) == self._seen_call_ids.maxlen and self._seen_call_ids:
                evicted = self._seen_call_ids.popleft()
                self._seen_call_id_set.discard(evicted)
            self._seen_call_ids.append(call_id)
            self._seen_call_id_set.add(call_id)

        if isinstance(raw_arguments, dict):
            args = dict(raw_arguments)
        elif isinstance(raw_arguments, str) and raw_arguments.strip():
            try:
                parsed = json.loads(raw_arguments)
                args = dict(parsed) if isinstance(parsed, dict) else {}
            except json.JSONDecodeError:
                args = {}
        else:
            args = {}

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
            await self._send_tool_output(call_id, {"ok": False, "error": reason})
            return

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
            await self._send_tool_output(
                call_id,
                {
                    "ok": False,
                    "blocked": True,
                    "reason": decision.reason,
                    "risk_category": decision.risk_category,
                },
            )
            return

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
                await self._send_tool_output(
                    call_id,
                    {
                        "ok": False,
                        "requires_confirm": True,
                        "risk_category": decision.risk_category,
                        "reason": decision.reason,
                    },
                )
                return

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

        await self._send_tool_output(call_id, result)

    async def _send_tool_output(self, call_id: str, output: dict[str, Any]) -> None:
        await self._send_json(
            {
                "type": "conversation.item.create",
                "item": {
                    "type": "function_call_output",
                    "call_id": call_id,
                    "output": json.dumps(output),
                },
            }
        )
        await self._send_json({"type": "response.create"})


__all__ = ["OPENAI_REALTIME_WS_URL", "OpenAiRealtimeClient"]

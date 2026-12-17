"""Native Live Mode WebSocket clients (Gemini Live & OpenAI Realtime)."""

from __future__ import annotations

from dataclasses import dataclass
from typing import Any

try:
    import websockets
except ImportError:  # pragma: no cover
    websockets = None  # type: ignore[assignment]

CANONICAL_TOOL_NAMES: tuple[str, ...] = ("act", "find", "check", "say", "task")

LIVE_SYSTEM_INSTRUCTION = """You are Openfall Live, a fast voice-and-vision desktop assistant.
Use the canonical tools cleanly:
- `find` / `check`: inspect accessibility elements or verify current UI state before acting.
- `act`: execute one UI step (`click`, `invoke`, `type`, `set_value`, `key`, `hotkey`, `scroll`, `open_app`).
- `task`: delegate multi-step desktop goals to the Openfall planner.
- `say`: speak short, direct updates back to the user.

Safety & mode rules:
- In `guide` mode you are strictly read-only: only inspect with `find`/`check` or respond with `say`; never invoke mutating actions.
- Never inspect, read back, or repeat password fields.
- Keep spoken answers concise and action-oriented."""


def build_live_system_instruction(mode: str, app_name: str = "", app_notes: str = "") -> str:
    parts = [LIVE_SYSTEM_INSTRUCTION, f"Active execution mode: {mode}."]
    if app_name.strip():
        parts.append(f"Active target application: {app_name.strip()}.")
    if app_notes.strip():
        parts.append(f"Saved app notes:\n{app_notes.strip()[:800]}")
    return "\n".join(parts)

CANONICAL_TOOLS: tuple[dict[str, Any], ...] = (
    {
        "name": "act",
        "description": "Perform a desktop UI action (click, type, key, hotkey, scroll, invoke, set_value, focus, open_app, shell, wait).",
        "parameters": {
            "type": "object",
            "properties": {
                "kind": {
                    "type": "string",
                    "enum": [
                        "click",
                        "double_click",
                        "right_click",
                        "type",
                        "key",
                        "hotkey",
                        "scroll",
                        "focus",
                        "invoke",
                        "set_value",
                        "shell",
                        "open_app",
                        "wait",
                    ],
                },
                "target_tag": {"type": "string"},
                "x": {"type": "number"},
                "y": {"type": "number"},
                "text": {"type": "string"},
                "key": {"type": "string"},
                "keys": {"type": "array", "items": {"type": "string"}},
                "delta_x": {"type": "integer"},
                "delta_y": {"type": "integer"},
                "app_name": {"type": "string"},
                "command": {"type": "string"},
                "ms": {"type": "integer"},
            },
            "required": ["kind"],
        },
    },
    {
        "name": "find",
        "description": "Find matching accessibility elements on the current screen or foreground app.",
        "parameters": {
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "role": {"type": "string"},
                "name": {"type": "string"},
            },
            "required": ["query"],
        },
    },
    {
        "name": "check",
        "description": "Perform a read-only check on the current screen or target element state.",
        "parameters": {
            "type": "object",
            "properties": {
                "query": {"type": "string"},
                "target_tag": {"type": "string"},
                "expected": {"type": "string"},
            },
            "required": ["query"],
        },
    },
    {
        "name": "say",
        "description": "Speak or display a short response to the user.",
        "parameters": {
            "type": "object",
            "properties": {
                "text": {"type": "string"},
                "interrupt": {"type": "boolean"},
            },
            "required": ["text"],
        },
    },
    {
        "name": "task",
        "description": "Run a multi-step user goal or a named saved routine.",
        "parameters": {
            "type": "object",
            "properties": {
                "goal": {"type": "string"},
                "routine_name": {"type": "string"},
            },
            "required": ["goal"],
        },
    },
)


@dataclass(slots=True)
class _FallbackSafetyContext:
    mode: str = "background"
    app_name: str = ""
    window_title: str = ""
    elements: tuple[dict[str, Any], ...] = ()
    is_elevated_admin: bool = False


def build_safety_context(mode: str, context: Any) -> Any:
    if context is not None:
        return context
    try:
        from openfall_brain.safety.policy import SafetyContext

        return SafetyContext()
    except Exception:
        return _FallbackSafetyContext(mode=mode)


def scrub_live_text(text: str, api_key: str = "") -> str:
    if api_key:
        text = text.replace(api_key, "[REDACTED]")
    try:
        from openfall_brain.safety.redact import scrub_text

        return scrub_text(text)
    except Exception:
        return text


async def connect_ws(url: str, *, headers: dict[str, str] | None = None, ws_connect: Any = None) -> Any:
    connector = ws_connect
    if connector is None:
        if websockets is None:
            raise RuntimeError("websockets package is required for Live mode")
        connector = websockets.connect

    if not headers:
        return await connector(url)
    try:
        return await connector(url, additional_headers=headers)
    except TypeError:
        return await connector(url, extra_headers=headers)


async def invoke_confirm_callback(
    cb: Any,
    *,
    tool_name: str,
    args: dict[str, Any],
    decision: Any,
    call_id: str,
    provider: str,
) -> bool:
    import inspect

    req_payload = {
        "provider": provider,
        "call_id": call_id,
        "tool_name": tool_name,
        "args": args,
        "risk_category": getattr(decision, "risk_category", None),
        "reason": getattr(decision, "reason", ""),
    }
    try:
        sig = inspect.signature(cb)
        positional = [
            p
            for p in sig.parameters.values()
            if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
        ]
        has_varargs = any(p.kind == inspect.Parameter.VAR_POSITIONAL for p in sig.parameters.values())
        if not has_varargs and len(positional) == 3:
            res = cb(tool_name, args, decision)
        else:
            res = cb(req_payload)
    except (ValueError, TypeError):
        res = cb(req_payload)
    if inspect.isawaitable(res):
        res = await res
    return bool(res)


async def invoke_tool_execute_callback(
    cb: Any,
    *,
    tool_name: str,
    args: dict[str, Any],
    decision: Any,
) -> dict[str, Any]:
    import inspect

    try:
        sig = inspect.signature(cb)
        positional = [
            p
            for p in sig.parameters.values()
            if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
        ]
        has_varargs = any(p.kind == inspect.Parameter.VAR_POSITIONAL for p in sig.parameters.values())
        if not has_varargs and len(positional) == 3:
            res = cb(tool_name, args, decision)
        else:
            res = cb(tool_name, args)
    except (ValueError, TypeError):
        res = cb(tool_name, args)
    if inspect.isawaitable(res):
        res = await res
    if isinstance(res, dict):
        return res
    return {"ok": True, "result": res}


from openfall_brain.live.gemini_live import GeminiLiveClient  # noqa: E402
from openfall_brain.live.openai_realtime import OpenAiRealtimeClient  # noqa: E402

__all__ = [
    "CANONICAL_TOOLS",
    "CANONICAL_TOOL_NAMES",
    "LIVE_SYSTEM_INSTRUCTION",
    "GeminiLiveClient",
    "OpenAiRealtimeClient",
    "build_live_system_instruction",
]

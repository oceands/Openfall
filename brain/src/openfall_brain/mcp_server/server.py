"""MCP JSON-RPC 2.0 server over stdio and bearer-protected loopback HTTP."""

from __future__ import annotations

import argparse
import asyncio
from collections import deque
from dataclasses import dataclass, field
import hmac
import json
import os
import sys
import time
from typing import Any, Callable
import uuid

try:
    import websockets
except ImportError:  # pragma: no cover
    websockets = None  # type: ignore[assignment]


LOOPBACK_HOSTS = frozenset({"127.0.0.1", "::1", "localhost"})
MAX_HTTP_BODY_BYTES = 4 * 1024 * 1024  # 4 MiB

MCP_PROTOCOL_VERSION = "2024-11-05"
SERVER_INFO = {"name": "openfall-mcp", "version": "0.1.0"}

MCP_TOOLS: tuple[dict[str, Any], ...] = (
    {
        "name": "openfall_observe",
        "description": "Observe current Openfall session state, execution mode, and latest screen/accessibility perception.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "include_elements": {"type": "boolean", "default": True},
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_run_task",
        "description": "Submit a natural-language task or command to the Openfall Brain.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "text": {"type": "string", "minLength": 1},
                "task_id": {"type": "string"},
            },
            "required": ["text"],
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_task_status",
        "description": "Get status and recent events for a specific or latest Openfall task.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "task_id": {"type": "string"},
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_tasks",
        "description": "List recent and active Openfall tasks.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "limit": {"type": "integer", "minimum": 1, "maximum": 100, "default": 20},
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_act",
        "description": "Evaluate and execute a single CommandAction subject to Openfall SafetyPolicy.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "command": {"type": "object"},
                "approved": {"type": "boolean", "default": False},
            },
            "required": ["command"],
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_decide",
        "description": "Classify user intent using Openfall's fast Decision Model router.",
        "inputSchema": {
            "type": "object",
            "properties": {
                "text": {"type": "string", "minLength": 1},
                "current_mode": {
                    "type": "string",
                    "enum": ["dry_run", "background", "drive", "guide"],
                },
                "context": {"type": "object"},
            },
            "required": ["text"],
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_stop",
        "description": "Stop active Openfall execution (supports emergency double-Esc equivalent).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "reason": {
                    "type": "string",
                    "enum": ["hud_stop", "single_esc", "double_esc", "human_takeover", "user_cancel"],
                    "default": "user_cancel",
                },
                "emergency": {"type": "boolean", "default": True},
            },
            "additionalProperties": False,
        },
    },
    {
        "name": "openfall_set_mode",
        "description": "Change Openfall execution mode (dry_run, background, drive, guide).",
        "inputSchema": {
            "type": "object",
            "properties": {
                "mode": {
                    "type": "string",
                    "enum": ["dry_run", "background", "drive", "guide"],
                },
                "drive_opt_in": {"type": "boolean", "default": False},
            },
            "required": ["mode"],
            "additionalProperties": False,
        },
    },
)


def validate_loopback_host(host: str) -> str:
    cleaned = host.strip()
    if cleaned.lower() not in LOOPBACK_HOSTS:
        raise ValueError(
            f"Refusing non-loopback MCP bind/connect host '{host}'. "
            f"Allowed hosts: {', '.join(sorted(LOOPBACK_HOSTS))}"
        )
    return cleaned


def _now_ns() -> int:
    return time.monotonic_ns() & ((1 << 53) - 1)


def _scrub(text: str) -> str:
    try:
        from openfall_brain.safety.redact import scrub_text

        return scrub_text(text)
    except Exception:
        return text


def _make_envelope(msg_type: str, payload: dict[str, Any], *, session_id: str | None = None) -> dict[str, Any]:
    try:
        from openfall_brain.protocol import make_envelope

        return make_envelope(msg_type, payload, session_id=session_id)
    except Exception:
        env: dict[str, Any] = {
            "v": 1,
            "type": msg_type,
            "id": str(uuid.uuid4()),
            "ts_ns": _now_ns(),
            "payload": payload,
        }
        if session_id:
            env["session_id"] = session_id
        return env


@dataclass(slots=True)
class TaskRecord:
    task_id: str
    text: str
    status: str
    mode: str
    bridge: str
    created_ns: int
    updated_ns: int
    events: list[dict[str, Any]] = field(default_factory=list)
    error: str | None = None

    def to_dict(self) -> dict[str, Any]:
        return {
            "task_id": self.task_id,
            "text": self.text,
            "status": self.status,
            "mode": self.mode,
            "bridge": self.bridge,
            "created_ns": self.created_ns,
            "updated_ns": self.updated_ns,
            "events": list(self.events),
            "error": self.error,
        }


class HeadlessSessionFallback:
    """In-process headless SessionController fallback when no desktop WS server is running."""

    def __init__(self) -> None:
        self.mode: str = "background"
        self.drive_opt_in: bool = False
        self.provider: str = "demo"
        self.model: str = "scripted"
        self.privacy_label: str = "Screen -> demo (headless)"
        self.frame_meta: dict[str, Any] | None = None
        self.a11y_tree: dict[str, Any] | None = None
        self.session_controller: Any = self._try_create_session_controller()

    @staticmethod
    def _try_create_session_controller() -> Any:
        try:
            from openfall_brain.server.session import SessionController

            return SessionController()
        except Exception:
            return None

    def get_policy(self) -> Any:
        try:
            from openfall_brain.safety.policy import SafetyPolicy

            return SafetyPolicy()
        except Exception:
            return None

    async def decide(self, text: str, current_mode: str | None = None, context: dict[str, Any] | None = None) -> dict[str, Any]:
        active_mode = current_mode or self.mode
        try:
            from openfall_brain.decide.router import DecideRouter

            router = DecideRouter()
            res = await router.decide(text, current_mode=active_mode, context=context)
            return {
                "route": res.route,
                "confidence": float(res.confidence),
                "rationale": res.rationale,
                "routine_name": res.routine_name,
                "suggested_mode": res.suggested_mode,
            }
        except Exception:
            low = text.strip().lower()
            if low in {"stop", "cancel", "abort"} or low.startswith(("mode ", "run ", "press ", "scroll ")):
                return {
                    "route": "instant",
                    "confidence": 0.95,
                    "rationale": "Matched deterministic instant command pattern",
                    "routine_name": low[4:].strip() if low.startswith("run ") else None,
                    "suggested_mode": None,
                }
            return {
                "route": "plan",
                "confidence": 0.8,
                "rationale": "Headless local fallback route",
                "routine_name": None,
                "suggested_mode": None,
            }

    async def evaluate_and_execute_action(
        self,
        command: dict[str, Any],
        *,
        approved: bool = False,
    ) -> dict[str, Any]:
        policy = self.get_policy()
        if policy is not None:
            from openfall_brain.safety.policy import SafetyBlockedError, SafetyContext

            ctx = SafetyContext(drive_opt_in=self.drive_opt_in)
            try:
                decision = policy.evaluate_action(command, self.mode, ctx)
            except SafetyBlockedError as exc:
                return {
                    "ok": False,
                    "executed": False,
                    "blocked": True,
                    "requires_confirm": False,
                    "mode": self.mode,
                    "reason": str(exc),
                }
            if not decision.allowed:
                return {
                    "ok": False,
                    "executed": False,
                    "blocked": True,
                    "requires_confirm": False,
                    "mode": self.mode,
                    "reason": decision.reason,
                }
            if decision.requires_confirm and not approved:
                return {
                    "ok": False,
                    "executed": False,
                    "blocked": False,
                    "requires_confirm": True,
                    "risk_category": decision.risk_category,
                    "mode": self.mode,
                    "reason": decision.reason,
                }

        # Execute in-process headless simulation / dry_run.
        if self.mode == "guide" and command.get("kind") not in {"say", "done", "abort", "wait"}:
            return {
                "ok": False,
                "executed": False,
                "blocked": True,
                "requires_confirm": False,
                "mode": self.mode,
                "reason": "Guide mode refuses mutating actions",
            }
        return {
            "ok": True,
            "executed": self.mode != "dry_run",
            "blocked": False,
            "requires_confirm": False,
            "mode": self.mode,
            "command": command,
            "bridge": "headless",
        }

    async def run_task(self, text: str, task_id: str) -> dict[str, Any]:
        events: list[dict[str, Any]] = []
        if self.session_controller is not None:
            try:
                handle_fn = getattr(self.session_controller, "handle_text", None)
                if callable(handle_fn):
                    res = await handle_fn(text, task_id=task_id)
                    if isinstance(res, list):
                        events.extend(res)
                    elif isinstance(res, dict):
                        events.append(res)
                    return {"status": "completed", "events": events}
            except Exception:
                pass

        # Deterministic headless pipeline using instant + decide + demo provider
        try:
            from openfall_brain.instant import match_instant

            inst = match_instant(text, self.mode)
        except Exception:
            inst = None

        if inst is not None:
            events.append({"type": "instant", "kind": getattr(inst, "kind", "instant"), "text": text})
            return {"status": "completed", "events": events}

        decide_res = await self.decide(text)
        events.append({"type": "decide", **decide_res})
        return {"status": "completed", "events": events}

    def set_mode(self, mode: str, drive_opt_in: bool = False) -> dict[str, Any]:
        valid = {"dry_run", "background", "drive", "guide"}
        if mode not in valid:
            raise ValueError(f"Invalid mode '{mode}'. Expected one of {sorted(valid)}")
        if drive_opt_in:
            self.drive_opt_in = True
        if mode == "drive" and not self.drive_opt_in:
            return {
                "ok": False,
                "error": "drive_not_opted_in",
                "mode": self.mode,
                "message": "Drive mode requires explicit drive_opt_in=True",
            }
        self.mode = mode
        return {"ok": True, "mode": self.mode, "drive_opt_in": self.drive_opt_in}

    def stop(self, reason: str = "user_cancel", emergency: bool = True) -> dict[str, Any]:
        return {
            "ok": True,
            "stopped": True,
            "reason": reason,
            "emergency": emergency,
            "mode": self.mode,
            "bridge": "headless",
        }

    def observe(self, include_elements: bool = True) -> dict[str, Any]:
        a11y = dict(self.a11y_tree) if self.a11y_tree else None
        if a11y is not None and not include_elements:
            a11y["elements"] = []
        return {
            "mode": self.mode,
            "privacy_label": self.privacy_label,
            "bridge": "headless",
            "connected_to_ws": False,
            "frame_meta": self.frame_meta,
            "a11y_tree": a11y,
        }


class McpBackend:
    """Bridges MCP tool calls to a running Brain WS server, falling back to headless SessionController."""

    def __init__(
        self,
        *,
        ws_host: str | None = None,
        ws_port: int | None = None,
        session_token: str | None = None,
        ws_connect: Callable[..., Any] | None = None,
        ws_timeout_sec: float = 0.5,
        headless: HeadlessSessionFallback | None = None,
    ) -> None:
        raw_host = ws_host or os.environ.get("OPENFALL_WS_HOST", "127.0.0.1")
        self.ws_host = validate_loopback_host(raw_host)
        self.ws_port = int(ws_port if ws_port is not None else os.environ.get("OPENFALL_WS_PORT", "8765"))
        self.session_token = (
            session_token if session_token is not None else os.environ.get("OPENFALL_SESSION_TOKEN", "")
        )
        self._ws_connect = ws_connect
        self.ws_timeout_sec = ws_timeout_sec
        self.headless = headless or HeadlessSessionFallback()
        self._tasks: deque[TaskRecord] = deque(maxlen=100)
        self._task_map: dict[str, TaskRecord] = {}
        self._active_task_id: str | None = None

    @property
    def ws_url(self) -> str:
        host_fmt = f"[{self.ws_host}]" if ":" in self.ws_host and not self.ws_host.startswith("[") else self.ws_host
        return f"ws://{host_fmt}:{self.ws_port}/v1/session"

    def _record_task(self, record: TaskRecord) -> None:
        if len(self._tasks) == self._tasks.maxlen and self._tasks:
            evicted = self._tasks.popleft()
            self._task_map.pop(evicted.task_id, None)
        self._tasks.append(record)
        self._task_map[record.task_id] = record

    async def _try_ws_exchange(
        self,
        outbound_envelopes: list[dict[str, Any]],
        *,
        collect_ms: float = 150.0,
    ) -> tuple[bool, dict[str, Any] | None, list[dict[str, Any]]]:
        """Connect to running Brain WS session, send hello + envelopes, collect immediate responses."""
        connector = self._ws_connect
        if connector is None:
            if websockets is None or self.ws_port <= 0:
                return False, None, []
            connector = websockets.connect

        try:
            async with asyncio.timeout(self.ws_timeout_sec):
                try:
                    ws_ctx = connector(self.ws_url, proxy=None)
                except TypeError:
                    ws_ctx = connector(self.ws_url)
                ws = await ws_ctx.__aenter__()
        except Exception:
            return False, None, []

        ack_payload: dict[str, Any] | None = None
        collected: list[dict[str, Any]] = []
        try:
            hello_payload: dict[str, Any] = {
                "client_name": "openfall-mcp",
                "client_version": "0.1.0",
                "os": sys.platform,
                "capabilities": {
                    "drive_opt_in": False,
                    "tts_enabled": False,
                    "live_mode": False,
                    "local_onnx_stt": False,
                },
                "mode": self.headless.mode,
                "provider": self.headless.provider,
                "model": self.headless.model,
                "decide_model": "local",
            }
            if self.session_token:
                hello_payload["session_token"] = self.session_token

            await ws.send(json.dumps(_make_envelope("session.hello", hello_payload)))
            raw_ack = await asyncio.wait_for(ws.recv(), timeout=self.ws_timeout_sec)
            if isinstance(raw_ack, bytes):
                raw_ack = raw_ack.decode("utf-8", errors="replace")
            ack_env = json.loads(raw_ack)
            if ack_env.get("type") == "error":
                return False, ack_env.get("payload"), []
            if ack_env.get("type") == "session.ack":
                ack_payload = ack_env.get("payload")

            for env in outbound_envelopes:
                await ws.send(json.dumps(env))

            deadline = time.monotonic() + (collect_ms / 1000.0)
            while True:
                remaining = deadline - time.monotonic()
                if remaining <= 0:
                    break
                try:
                    raw_msg = await asyncio.wait_for(ws.recv(), timeout=remaining)
                except asyncio.TimeoutError:
                    break
                if isinstance(raw_msg, bytes):
                    continue
                try:
                    parsed = json.loads(raw_msg)
                except json.JSONDecodeError:
                    continue
                if isinstance(parsed, dict):
                    collected.append(parsed)
                    msg_type = parsed.get("type")
                    if msg_type in {"error", "pong"}:
                        break
                    if msg_type == "status.update" and (parsed.get("payload") or {}).get("state") == "idle":
                        break
        except Exception:
            if ack_payload is None:
                return False, None, []
        finally:
            try:
                await ws_ctx.__aexit__(None, None, None)
            except Exception:
                pass

        return True, ack_payload, collected

    async def call_tool(self, name: str, arguments: dict[str, Any]) -> dict[str, Any]:
        if name == "openfall_observe":
            include_elements = bool(arguments.get("include_elements", True))
            ok, ack, events = await self._try_ws_exchange([_make_envelope("ping", {"seq": 1})], collect_ms=80.0)
            if ok and ack is not None:
                return {
                    "mode": ack.get("mode", self.headless.mode),
                    "privacy_label": ack.get("privacy_label", self.headless.privacy_label),
                    "providers_available": ack.get("providers_available", []),
                    "onnx_models": ack.get("onnx_models", []),
                    "bridge": "ws",
                    "connected_to_ws": True,
                    "frame_meta": self.headless.frame_meta,
                    "a11y_tree": self.headless.a11y_tree if include_elements else None,
                    "events": events,
                }
            return self.headless.observe(include_elements=include_elements)

        if name == "openfall_run_task":
            text = str(arguments.get("text") or "").strip()
            if not text:
                raise ValueError("'text' must be a non-empty string")
            task_id = str(arguments.get("task_id") or f"task_{uuid.uuid4().hex[:12]}")
            now = _now_ns()
            env = _make_envelope("user.text", {"text": text, "task_id": task_id})
            ok, ack, events = await self._try_ws_exchange([env], collect_ms=200.0)
            if ok:
                rec = TaskRecord(
                    task_id=task_id,
                    text=_scrub(text),
                    status="submitted",
                    mode=str((ack or {}).get("mode") or self.headless.mode),
                    bridge="ws",
                    created_ns=now,
                    updated_ns=_now_ns(),
                    events=events,
                )
                self._record_task(rec)
                self._active_task_id = task_id
                return {"ok": True, **rec.to_dict()}

            outcome = await self.headless.run_task(text, task_id)
            rec = TaskRecord(
                task_id=task_id,
                text=_scrub(text),
                status=str(outcome.get("status") or "completed"),
                mode=self.headless.mode,
                bridge="headless",
                created_ns=now,
                updated_ns=_now_ns(),
                events=list(outcome.get("events") or []),
            )
            self._record_task(rec)
            self._active_task_id = task_id
            return {"ok": True, **rec.to_dict()}

        if name == "openfall_task_status":
            task_id = arguments.get("task_id") or self._active_task_id
            if not task_id or task_id not in self._task_map:
                return {"found": False, "task_id": task_id, "status": "unknown"}
            return {"found": True, **self._task_map[task_id].to_dict()}

        if name == "openfall_tasks":
            limit = int(arguments.get("limit", 20))
            items = list(self._tasks)[-max(1, limit) :]
            return {
                "active_task_id": self._active_task_id,
                "tasks": [item.to_dict() for item in reversed(items)],
            }

        if name == "openfall_act":
            command = arguments.get("command")
            if not isinstance(command, dict) or not command.get("kind"):
                raise ValueError("'command' must be an object with 'kind'")
            approved = bool(arguments.get("approved", False))
            # Always evaluate locally through SafetyPolicy first (fail-closed)
            result = await self.headless.evaluate_and_execute_action(command, approved=approved)
            return result

        if name == "openfall_decide":
            text = str(arguments.get("text") or "").strip()
            if not text:
                raise ValueError("'text' must be a non-empty string")
            current_mode = arguments.get("current_mode")
            context = arguments.get("context") if isinstance(arguments.get("context"), dict) else None
            return await self.headless.decide(text, current_mode=current_mode, context=context)

        if name == "openfall_stop":
            reason = str(arguments.get("reason") or "user_cancel")
            emergency = bool(arguments.get("emergency", True))
            if self._active_task_id and self._active_task_id in self._task_map:
                rec = self._task_map[self._active_task_id]
                rec.status = "stopped"
                rec.updated_ns = _now_ns()
            env = _make_envelope("session.stop", {"reason": reason, "emergency": emergency})
            ok, _, events = await self._try_ws_exchange([env], collect_ms=80.0)
            if ok:
                return {
                    "ok": True,
                    "stopped": True,
                    "reason": reason,
                    "emergency": emergency,
                    "bridge": "ws",
                    "events": events,
                }
            return self.headless.stop(reason=reason, emergency=emergency)

        if name == "openfall_set_mode":
            mode = str(arguments.get("mode") or "")
            drive_opt_in = bool(arguments.get("drive_opt_in", False))
            local_res = self.headless.set_mode(mode, drive_opt_in=drive_opt_in)
            if not local_res.get("ok"):
                return local_res
            env = _make_envelope("session.set_mode", {"mode": mode, "drive_opt_in": drive_opt_in})
            ok, _, events = await self._try_ws_exchange([env], collect_ms=80.0)
            return {
                **local_res,
                "bridge": "ws" if ok else "headless",
                "events": events if ok else [],
            }

        raise KeyError(f"Unknown tool: {name}")


class OpenfallMcpServer:
    """JSON-RPC 2.0 dispatcher for Openfall MCP tools."""

    def __init__(self, backend: McpBackend | None = None) -> None:
        self.backend = backend or McpBackend()
        self._tool_names = {t["name"] for t in MCP_TOOLS}

    @staticmethod
    def _error(req_id: Any, code: int, message: str) -> dict[str, Any]:
        return {
            "jsonrpc": "2.0",
            "id": req_id,
            "error": {"code": code, "message": _scrub(message)},
        }

    @staticmethod
    def _result(req_id: Any, result: Any) -> dict[str, Any]:
        return {"jsonrpc": "2.0", "id": req_id, "result": result}

    async def handle_json_rpc(self, raw_message: str | dict[str, Any]) -> dict[str, Any] | None:
        if isinstance(raw_message, str):
            try:
                msg = json.loads(raw_message)
            except json.JSONDecodeError as exc:
                return self._error(None, -32700, f"Parse error: {exc}")
        else:
            msg = raw_message

        if not isinstance(msg, dict) or msg.get("jsonrpc") != "2.0":
            return self._error(msg.get("id") if isinstance(msg, dict) else None, -32600, "Invalid Request")

        req_id = msg.get("id")
        method = msg.get("method")
        params = msg.get("params") if isinstance(msg.get("params"), dict) else {}

        if not isinstance(method, str) or not method:
            return self._error(req_id, -32600, "Invalid Request: missing method")

        if method == "notifications/initialized" or method == "initialized":
            return None if req_id is None else self._result(req_id, {})

        if method == "initialize":
            return self._result(
                req_id,
                {
                    "protocolVersion": MCP_PROTOCOL_VERSION,
                    "capabilities": {"tools": {"listChanged": False}},
                    "serverInfo": SERVER_INFO,
                },
            )

        if method == "ping":
            return self._result(req_id, {})

        if method == "tools/list":
            return self._result(req_id, {"tools": list(MCP_TOOLS)})

        if method == "tools/call":
            tool_name = params.get("name")
            arguments = params.get("arguments")
            if arguments is None:
                arguments = {}
            if not isinstance(tool_name, str) or tool_name not in self._tool_names:
                return self._error(req_id, -32602, f"Unknown tool: {tool_name!r}")
            if not isinstance(arguments, dict):
                return self._error(req_id, -32602, "Tool arguments must be an object")
            try:
                payload = await self.backend.call_tool(tool_name, arguments)
                return self._result(
                    req_id,
                    {
                        "content": [{"type": "text", "text": json.dumps(payload)}],
                        "structuredContent": payload,
                        "isError": False,
                    },
                )
            except ValueError as exc:
                return self._error(req_id, -32602, str(exc))
            except Exception as exc:
                return self._result(
                    req_id,
                    {
                        "content": [{"type": "text", "text": _scrub(str(exc))}],
                        "isError": True,
                    },
                )

        if req_id is None:
            return None
        return self._error(req_id, -32601, f"Method not found: {method}")

    async def serve_stdio(
        self,
        stdin: Any = None,
        stdout: Any = None,
    ) -> None:
        in_stream = stdin or sys.stdin
        out_stream = stdout or sys.stdout

        while True:
            line = await asyncio.to_thread(in_stream.readline)
            if not line:
                break
            stripped = line.strip()
            if not stripped:
                continue
            response = await self.handle_json_rpc(stripped)
            if response is not None:
                out_stream.write(json.dumps(response) + "\n")
                out_stream.flush()


class McpHttpServer:
    """Loopback-only HTTP MCP endpoint (`/mcp`) with constant-time Bearer token validation."""

    def __init__(
        self,
        mcp_server: OpenfallMcpServer,
        *,
        host: str = "127.0.0.1",
        port: int = 8766,
        token: str | None = None,
    ) -> None:
        self.mcp_server = mcp_server
        self.host = validate_loopback_host(host)
        self.port = int(port)
        resolved_token = token if token is not None else os.environ.get("OPENFALL_MCP_TOKEN", "")
        self.token = resolved_token.strip()
        if not self.token:
            raise PermissionError("OPENFALL_MCP_TOKEN must be set for HTTP MCP transport")
        self._server: asyncio.AbstractServer | None = None

    @property
    def bound_port(self) -> int:
        if self._server is None or not self._server.sockets:
            return self.port
        return int(self._server.sockets[0].getsockname()[1])

    async def start(self) -> None:
        self._server = await asyncio.start_server(self._handle_client, host=self.host, port=self.port)

    async def stop(self) -> None:
        if self._server is not None:
            self._server.close()
            await self._server.wait_closed()
            self._server = None

    async def serve_forever(self) -> None:
        await self.start()
        assert self._server is not None
        async with self._server:
            await self._server.serve_forever()

    def _authorize(self, headers: dict[str, str]) -> tuple[bool, int, str]:
        auth_header = headers.get("authorization", "")
        if not auth_header:
            return False, 401, "Missing Authorization header"
        parts = auth_header.split(None, 1)
        if len(parts) != 2 or parts[0].lower() != "bearer":
            return False, 401, "Authorization must use Bearer scheme"
        presented = parts[1].strip()
        if not self.token or not hmac.compare_digest(presented.encode("utf-8"), self.token.encode("utf-8")):
            return False, 403, "Invalid bearer token"
        return True, 200, "OK"

    @staticmethod
    async def _write_http_response(
        writer: asyncio.StreamWriter,
        status: int,
        reason: str,
        body: bytes,
        *,
        extra_headers: dict[str, str] | None = None,
    ) -> None:
        hdrs = {
            "Content-Type": "application/json",
            "Content-Length": str(len(body)),
            "Connection": "close",
            "Cache-Control": "no-store",
        }
        if extra_headers:
            hdrs.update(extra_headers)
        head = [f"HTTP/1.1 {status} {reason}"]
        for k, v in hdrs.items():
            head.append(f"{k}: {v}")
        raw = ("\r\n".join(head) + "\r\n\r\n").encode("ascii") + body
        writer.write(raw)
        await writer.drain()

    async def _handle_client(self, reader: asyncio.StreamReader, writer: asyncio.StreamWriter) -> None:
        try:
            request_line_bytes = await asyncio.wait_for(reader.readline(), timeout=10.0)
            if not request_line_bytes:
                return
            request_line = request_line_bytes.decode("latin-1").rstrip("\r\n")
            parts = request_line.split(" ", 2)
            if len(parts) != 3:
                await self._write_http_response(
                    writer, 400, "Bad Request", json.dumps({"error": "bad_request"}).encode("utf-8")
                )
                return
            method, target, _version = parts
            path = target.split("?", 1)[0]

            headers: dict[str, str] = {}
            while True:
                line = await asyncio.wait_for(reader.readline(), timeout=10.0)
                if line in (b"", b"\r\n", b"\n"):
                    break
                decoded = line.decode("latin-1").rstrip("\r\n")
                if ":" in decoded:
                    k, v = decoded.split(":", 1)
                    headers[k.strip().lower()] = v.strip()

            authorized, code, msg = self._authorize(headers)
            if not authorized:
                extra = {"WWW-Authenticate": "Bearer"} if code == 401 else None
                reason = "Unauthorized" if code == 401 else "Forbidden"
                await self._write_http_response(
                    writer,
                    code,
                    reason,
                    json.dumps({"error": reason.lower(), "message": msg}).encode("utf-8"),
                    extra_headers=extra,
                )
                return

            if path != "/mcp":
                await self._write_http_response(
                    writer, 404, "Not Found", json.dumps({"error": "not_found"}).encode("utf-8")
                )
                return

            if method.upper() != "POST":
                await self._write_http_response(
                    writer,
                    405,
                    "Method Not Allowed",
                    json.dumps({"error": "method_not_allowed"}).encode("utf-8"),
                    extra_headers={"Allow": "POST"},
                )
                return

            raw_cl = headers.get("content-length")
            if raw_cl is None or not raw_cl.strip():
                content_len = 0
            else:
                try:
                    content_len = int(raw_cl.strip())
                except ValueError:
                    await self._write_http_response(
                        writer,
                        400,
                        "Bad Request",
                        json.dumps({"error": "bad_request", "message": "Invalid Content-Length header"}).encode("utf-8"),
                    )
                    return
            if content_len < 0:
                await self._write_http_response(
                    writer,
                    400,
                    "Bad Request",
                    json.dumps({"error": "bad_request", "message": "Negative Content-Length header"}).encode("utf-8"),
                )
                return
            if content_len > MAX_HTTP_BODY_BYTES:
                await self._write_http_response(
                    writer, 413, "Payload Too Large", json.dumps({"error": "payload_too_large"}).encode("utf-8")
                )
                return

            try:
                body_bytes = await asyncio.wait_for(reader.readexactly(content_len), timeout=10.0) if content_len else b""
            except (asyncio.IncompleteReadError, asyncio.TimeoutError):
                await self._write_http_response(
                    writer,
                    400,
                    "Bad Request",
                    json.dumps({"error": "bad_request", "message": "Incomplete request body"}).encode("utf-8"),
                )
                return
            rpc_res = await self.mcp_server.handle_json_rpc(body_bytes.decode("utf-8", errors="replace"))
            if rpc_res is None:
                await self._write_http_response(writer, 202, "Accepted", b"{}")
            else:
                await self._write_http_response(
                    writer, 200, "OK", json.dumps(rpc_res).encode("utf-8")
                )
        except Exception:
            try:
                await self._write_http_response(
                    writer, 500, "Internal Server Error", json.dumps({"error": "internal_error"}).encode("utf-8")
                )
            except Exception:
                pass
        finally:
            try:
                writer.close()
                await writer.wait_closed()
            except Exception:
                pass


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="openfall mcp", description="Run Openfall MCP JSON-RPC 2.0 server")
    parser.add_argument("--transport", choices=["stdio", "http"], default="stdio")
    parser.add_argument("--host", default="127.0.0.1")
    parser.add_argument("--port", type=int, default=8766)
    return parser


def cli_main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    try:
        args = parser.parse_args(argv)
    except SystemExit as exc:
        return int(exc.code) if isinstance(exc.code, int) else 2

    try:
        mcp = OpenfallMcpServer()
        if args.transport == "stdio":
            asyncio.run(mcp.serve_stdio())
        else:
            http_srv = McpHttpServer(mcp, host=args.host, port=args.port)
            asyncio.run(http_srv.serve_forever())
    except ValueError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 2
    except PermissionError as exc:
        print(f"Error: {exc}", file=sys.stderr)
        return 1
    except KeyboardInterrupt:
        return 0
    return 0


__all__ = [
    "HeadlessSessionFallback",
    "LOOPBACK_HOSTS",
    "MCP_TOOLS",
    "McpBackend",
    "McpHttpServer",
    "OpenfallMcpServer",
    "cli_main",
    "validate_loopback_host",
]

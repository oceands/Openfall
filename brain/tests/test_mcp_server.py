"""Tests for Openfall MCP JSON-RPC 2.0 server (stdio, loopback HTTP, WS bridge + headless)."""

from __future__ import annotations

import asyncio
import io
import json
from pathlib import Path
import sys
from typing import Any

import pytest

SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(SRC_DIR) not in sys.path:
    sys.path.insert(0, str(SRC_DIR))

from openfall_brain.mcp_server.server import (
    MCP_TOOLS,
    McpBackend,
    McpHttpServer,
    OpenfallMcpServer,
    validate_loopback_host,
)


def _rpc(method: str, params: dict[str, Any] | None = None, req_id: int = 1) -> dict[str, Any]:
    msg: dict[str, Any] = {"jsonrpc": "2.0", "id": req_id, "method": method}
    if params is not None:
        msg["params"] = params
    return msg


async def _raw_http_post(
    host: str,
    port: int,
    path: str,
    body: bytes,
    headers: dict[str, str] | None = None,
) -> tuple[int, dict[str, Any]]:
    reader, writer = await asyncio.open_connection(host, port)
    hdrs = {
        "Host": f"{host}:{port}",
        "Content-Type": "application/json",
        "Content-Length": str(len(body)),
        "Connection": "close",
    }
    if headers:
        hdrs.update(headers)
    raw = [f"POST {path} HTTP/1.1"]
    for k, v in hdrs.items():
        raw.append(f"{k}: {v}")
    writer.write(("\r\n".join(raw) + "\r\n\r\n").encode("ascii") + body)
    await writer.drain()
    resp_bytes = await reader.read()
    writer.close()
    await writer.wait_closed()

    head, _, resp_body = resp_bytes.partition(b"\r\n\r\n")
    status_line = head.decode("latin-1").splitlines()[0]
    status_code = int(status_line.split(" ")[1])
    return status_code, json.loads(resp_body.decode("utf-8"))


@pytest.mark.asyncio
async def test_mcp_lists_all_8_tools_and_runs_headless() -> None:
    backend = McpBackend(ws_host="127.0.0.1", ws_port=0)
    server = OpenfallMcpServer(backend=backend)

    init_res = await server.handle_json_rpc(_rpc("initialize", {}, 1))
    assert init_res is not None
    assert init_res["result"]["serverInfo"]["name"] == "openfall-mcp"

    list_res = await server.handle_json_rpc(_rpc("tools/list", {}, 2))
    assert list_res is not None
    tool_names = [t["name"] for t in list_res["result"]["tools"]]
    assert tool_names == [
        "openfall_observe",
        "openfall_run_task",
        "openfall_task_status",
        "openfall_tasks",
        "openfall_act",
        "openfall_decide",
        "openfall_stop",
        "openfall_set_mode",
    ]
    assert len(MCP_TOOLS) == 8

    obs = await server.handle_json_rpc(_rpc("tools/call", {"name": "openfall_observe", "arguments": {}}, 3))
    assert obs["result"]["structuredContent"]["bridge"] == "headless"

    run = await server.handle_json_rpc(
        _rpc("tools/call", {"name": "openfall_run_task", "arguments": {"text": "scroll down"}}, 4)
    )
    task_id = run["result"]["structuredContent"]["task_id"]
    assert run["result"]["structuredContent"]["status"] == "completed"

    st = await server.handle_json_rpc(
        _rpc("tools/call", {"name": "openfall_task_status", "arguments": {"task_id": task_id}}, 5)
    )
    assert st["result"]["structuredContent"]["found"] is True

    tasks = await server.handle_json_rpc(_rpc("tools/call", {"name": "openfall_tasks", "arguments": {}}, 6))
    assert any(t["task_id"] == task_id for t in tasks["result"]["structuredContent"]["tasks"])

    dec = await server.handle_json_rpc(
        _rpc("tools/call", {"name": "openfall_decide", "arguments": {"text": "stop"}}, 7)
    )
    assert "route" in dec["result"]["structuredContent"]

    # Drive mode requires opt-in
    denied_mode = await server.handle_json_rpc(
        _rpc("tools/call", {"name": "openfall_set_mode", "arguments": {"mode": "drive"}}, 8)
    )
    assert denied_mode["result"]["structuredContent"]["ok"] is False

    guide_mode = await server.handle_json_rpc(
        _rpc("tools/call", {"name": "openfall_set_mode", "arguments": {"mode": "guide"}}, 9)
    )
    assert guide_mode["result"]["structuredContent"]["ok"] is True

    # Mutating action blocked in guide mode
    blocked_act = await server.handle_json_rpc(
        _rpc(
            "tools/call",
            {"name": "openfall_act", "arguments": {"command": {"kind": "click", "target_tag": "#1"}}},
            10,
        )
    )
    assert blocked_act["result"]["structuredContent"]["blocked"] is True

    stop_res = await server.handle_json_rpc(
        _rpc("tools/call", {"name": "openfall_stop", "arguments": {"reason": "user_cancel", "emergency": True}}, 11)
    )
    assert stop_res["result"]["structuredContent"]["stopped"] is True


@pytest.mark.asyncio
async def test_mcp_stdio_roundtrip() -> None:
    backend = McpBackend(ws_host="127.0.0.1", ws_port=0)
    server = OpenfallMcpServer(backend=backend)

    requests = "\n".join(
        [
            json.dumps(_rpc("ping", {}, 1)),
            json.dumps(_rpc("notifications/initialized", {})).replace(', "id": 1', ""),
            json.dumps(_rpc("tools/list", {}, 2)),
        ]
    ) + "\n"
    stdin = io.StringIO(requests)
    stdout = io.StringIO()

    await server.serve_stdio(stdin=stdin, stdout=stdout)
    lines = [json.loads(line) for line in stdout.getvalue().strip().splitlines()]
    assert len(lines) == 2
    assert lines[0]["id"] == 1
    assert lines[1]["id"] == 2
    assert len(lines[1]["result"]["tools"]) == 8


@pytest.mark.asyncio
async def test_mcp_http_enforces_loopback_and_bearer_auth() -> None:
    with pytest.raises(ValueError):
        validate_loopback_host("0.0.0.0")
    with pytest.raises(ValueError):
        validate_loopback_host("192.168.1.50")

    mcp = OpenfallMcpServer(backend=McpBackend(ws_host="127.0.0.1", ws_port=0))
    with pytest.raises(PermissionError):
        McpHttpServer(mcp, host="127.0.0.1", port=0, token="")

    http_srv = McpHttpServer(mcp, host="127.0.0.1", port=0, token="mcp-secret-token")
    await http_srv.start()
    try:
        port = http_srv.bound_port
        payload = json.dumps(_rpc("tools/list", {}, 1)).encode("utf-8")

        # Missing Authorization -> 401
        code1, _ = await _raw_http_post("127.0.0.1", port, "/mcp", payload)
        assert code1 == 401

        # Wrong Bearer token -> 403
        code2, _ = await _raw_http_post(
            "127.0.0.1", port, "/mcp", payload, headers={"Authorization": "Bearer wrong-token"}
        )
        assert code2 == 403

        # Valid Bearer token -> 200
        code3, body3 = await _raw_http_post(
            "127.0.0.1",
            port,
            "/mcp",
            payload,
            headers={"Authorization": "Bearer mcp-secret-token"},
        )
        assert code3 == 200
        assert len(body3["result"]["tools"]) == 8

        # Malformed Content-Length -> 400 Bad Request (not 500)
        code4, body4 = await _raw_http_post(
            "127.0.0.1",
            port,
            "/mcp",
            b"",
            headers={"Authorization": "Bearer mcp-secret-token", "Content-Length": "not-an-int"},
        )
        assert code4 == 400
        assert body4["error"] == "bad_request"

        # Negative Content-Length -> 400 Bad Request (not 500)
        code5, body5 = await _raw_http_post(
            "127.0.0.1",
            port,
            "/mcp",
            b"",
            headers={"Authorization": "Bearer mcp-secret-token", "Content-Length": "-5"},
        )
        assert code5 == 400
        assert body5["error"] == "bad_request"
    finally:
        await http_srv.stop()


@pytest.mark.asyncio
async def test_mcp_ws_bridge_real_openfall_ws_server(monkeypatch: pytest.MonkeyPatch) -> None:
    from openfall_brain.config import BrainConfig
    from openfall_brain.server.ws_server import OpenfallWsServer

    monkeypatch.setenv("OPENFALL_SESSION_TOKEN", "real-ws-bridge-token")
    cfg = BrainConfig(
        ws_host="127.0.0.1",
        ws_port=0,
        provider="demo",
        model="scripted",
        decide_model="local",
    )
    async with OpenfallWsServer(cfg) as ws_srv:
        assert ws_srv.bound_port is not None
        backend = McpBackend(
            ws_host="127.0.0.1",
            ws_port=ws_srv.bound_port,
            session_token="real-ws-bridge-token",
            ws_timeout_sec=1.5,
        )
        obs = await backend.call_tool("openfall_observe", {})
        assert obs["bridge"] == "ws"
        assert obs["connected_to_ws"] is True

        res = await backend.call_tool("openfall_run_task", {"text": "open notepad and type hello"})
        assert res["ok"] is True
        assert res["bridge"] == "ws"
        assert not any(ev.get("type") == "error" for ev in res["events"])
        assert any(ev.get("type") in {"action.command", "status.update", "telemetry.clock"} for ev in res["events"])


@pytest.mark.asyncio
async def test_mcp_ws_bridge_forwards_to_running_brain() -> None:
    received: list[dict[str, Any]] = []

    class _FakeWsCtx:
        def __init__(self, url: str) -> None:
            self.url = url
            self._responses = [
                json.dumps(
                    {
                        "v": 1,
                        "type": "session.ack",
                        "id": "a1",
                        "ts_ns": 1,
                        "payload": {
                            "session_id": "s1",
                            "server_version": "0.1.0",
                            "mode": "background",
                            "privacy_label": "Screen -> demo",
                            "providers_available": ["demo:scripted"],
                            "onnx_models": [],
                        },
                    }
                ),
                json.dumps(
                    {
                        "v": 1,
                        "type": "status.update",
                        "id": "u1",
                        "ts_ns": 2,
                        "payload": {"state": "running", "privacy_label": "Screen -> demo"},
                    }
                ),
            ]

        async def __aenter__(self) -> _FakeWsCtx:
            return self

        async def __aexit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
            return None

        async def send(self, raw: str) -> None:
            received.append(json.loads(raw))

        async def recv(self) -> str:
            if not self._responses:
                await asyncio.sleep(0.2)
                raise asyncio.TimeoutError
            return self._responses.pop(0)

    backend = McpBackend(
        ws_host="127.0.0.1",
        ws_port=8765,
        session_token="sess-tok",
        ws_connect=lambda url: _FakeWsCtx(url),
    )
    res = await backend.call_tool("openfall_run_task", {"text": "open settings"})
    assert res["bridge"] == "ws"
    assert received[0]["type"] == "session.hello"
    assert received[0]["payload"]["session_token"] == "sess-tok"
    assert received[1]["type"] == "user.text"
    assert received[1]["payload"]["text"] == "open settings"

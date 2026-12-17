"""Loopback WebSocket server (`ws://127.0.0.1:8765/v1/session`) for Openfall Brain."""

from __future__ import annotations

import asyncio
import json
from typing import Any, Callable

import websockets
from jsonschema import ValidationError
from websockets.asyncio.server import Server, ServerConnection

from openfall_brain.config import BrainConfig, validate_loopback_host
from openfall_brain.protocol import make_error
from openfall_brain.safety.redact import scrub_text
from openfall_brain.server.session import BrainSession


class OpenfallWsServer:
    """Loopback-only WebSocket server hosting ``/v1/session``."""

    def __init__(
        self,
        config: BrainConfig | None = None,
        *,
        session_factory: Callable[..., BrainSession] | None = None,
    ) -> None:
        self.config = config or BrainConfig()
        self.host = validate_loopback_host(self.config.ws_host)
        self.port = int(self.config.ws_port)
        self._session_factory = session_factory
        self._server: Server | None = None
        self.bound_port: int | None = None

    async def _handle_connection(self, ws: ServerConnection) -> None:
        # Enforce path `/v1/session` if present
        req_path = getattr(getattr(ws, "request", None), "path", "/v1/session")
        if req_path and req_path.split("?", 1)[0] not in {"/v1/session", "/"}:
            await ws.close(code=1008, reason="Invalid session path")
            return

        async def _emit(envelope: dict[str, Any]) -> None:
            try:
                await ws.send(json.dumps(envelope, separators=(",", ":")))
            except websockets.ConnectionClosed:
                pass

        if self._session_factory is not None:
            session = self._session_factory(config=self.config, emit=_emit)
        else:
            session = BrainSession(config=self.config, emit=_emit)

        try:
            async for message in ws:
                if isinstance(message, (bytes, bytearray)):
                    await session.handle_binary_frame(bytes(message))
                    continue
                try:
                    envelope = json.loads(message)
                except json.JSONDecodeError as exc:
                    await _emit(
                        make_error(
                            code="invalid_json",
                            message=f"Malformed JSON envelope: {exc.msg}",
                            fatal=False,
                            session_id=session.session_id,
                        )
                    )
                    continue
                try:
                    keep_open = await session.handle_envelope(envelope)
                except ValidationError as exc:
                    await _emit(
                        make_error(
                            code="schema_validation_failed",
                            message=scrub_text(exc.message),
                            fatal=False,
                            session_id=session.session_id,
                            reply_to=envelope.get("id") if isinstance(envelope, dict) else None,
                        )
                    )
                    continue
                if not keep_open:
                    await ws.close(code=1008, reason="Policy violation")
                    return
        finally:
            await session.close()

    async def start(self) -> int:
        self._server = await websockets.serve(
            self._handle_connection,
            self.host,
            self.port,
            max_size=17_000_000,
        )
        sockets = self._server.sockets
        if sockets:
            self.bound_port = int(sockets[0].getsockname()[1])
        else:
            self.bound_port = self.port
        return self.bound_port

    async def stop(self) -> None:
        if self._server is not None:
            self._server.close()
            await self._server.wait_closed()
            self._server = None

    async def __aenter__(self) -> "OpenfallWsServer":
        await self.start()
        return self

    async def __aexit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        await self.stop()


async def serve_forever(config: BrainConfig | None = None) -> None:
    cfg = config or BrainConfig()
    async with OpenfallWsServer(cfg) as srv:
        print(f"Openfall Brain listening on ws://{srv.host}:{srv.bound_port}/v1/session", flush=True)
        stop_event = asyncio.Event()
        await stop_event.wait()

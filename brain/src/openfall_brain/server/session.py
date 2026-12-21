"""Openfall Brain session controller: perception, instant/decide/plan, safety confirms, 6-clock telemetry."""

from __future__ import annotations

import asyncio
import base64
import hmac
import inspect
import sys
import time
import uuid
from typing import Any, Awaitable, Callable

from openfall_brain.audio.playback import PcmAudioPlayer, parse_pcm_sample_rate
from openfall_brain.audio.stt_batch import BatchSttEngine
from openfall_brain.audio.stt_streaming import PartialRecognizer, StreamingSttSession
from openfall_brain.audio.tts import TtsSpeaker
from openfall_brain.clock import ClockRecorder, TurnClock
from openfall_brain.commands import ParsedCommand, ParsedGuide, parse_plan_line
from openfall_brain.config import BrainConfig
from openfall_brain.decide.router import DecideRouter
from openfall_brain.instant import match_instant
from openfall_brain.protocol import (
    FRAME_TYPE_JPEG,
    FRAME_TYPE_PCM,
    CursorState,
    ExecutionMode,
    ProtocolError,
    decode_binary_frame,
    make_action_command,
    make_cursor_state,
    make_error,
    make_guide_annotate,
    make_guide_clear,
    make_live_event,
    make_pong,
    make_safety_confirm_request,
    make_session_ack,
    make_speech_say,
    make_status_update,
    make_telemetry_clock,
    make_transcript_partial,
    validate_envelope,
)
from openfall_brain.providers.base import LlmProvider, ProviderError
from openfall_brain.providers.registry import create_provider, list_available_providers
from openfall_brain.routines.store import RoutineStore
from openfall_brain.safety.policy import LiveToolGate, SafetyBlockedError, SafetyContext, SafetyPolicy
from openfall_brain.safety.redact import scrub_text

EmitFn = Callable[[dict[str, Any]], Awaitable[None] | None]


class BrainSession:
    """Single WebSocket (or headless) session orchestrating perception, safety, and streaming plans."""

    def __init__(
        self,
        *,
        config: BrainConfig | None = None,
        emit: EmitFn | None = None,
        provider_override: LlmProvider | None = None,
        decide_router_override: DecideRouter | None = None,
        tts_speaker: TtsSpeaker | None = None,
        streaming_stt: StreamingSttSession | None = None,
        clock_recorder: ClockRecorder | None = None,
        routine_store: RoutineStore | None = None,
        audio_player: PcmAudioPlayer | None = None,
        server_version: str = "0.1.0",
    ) -> None:
        self.config = config or BrainConfig()
        self._emit_cb = emit
        self.emitted_messages: list[dict[str, Any]] = []
        self.session_id = f"sess_{uuid.uuid4().hex[:12]}"
        self.server_version = server_version
        self.client_os: str = sys.platform

        self.authenticated = self.config.session_token is None
        self.hello_received = False

        self.mode: str = self.config.mode
        self.provider_name: str = self.config.provider
        self.model_name: str = self.config.model
        self.decide_model_name: str = self.config.decide_model
        self.perception_scope: str = self.config.perception_scope
        self.stt_backend: str = self.config.stt_backend
        self.drive_opt_in: bool = self.config.drive_opt_in

        self._provider_override = provider_override
        self._decide_router_override = decide_router_override
        self.policy = SafetyPolicy()
        self.live_gate = LiveToolGate(self.policy)
        self.tts = tts_speaker or TtsSpeaker(enabled=self.config.tts_enabled)
        self.routine_store = routine_store or RoutineStore()
        self._live_audio_player = audio_player or PcmAudioPlayer()
        self._external_streaming_stt = streaming_stt is not None
        self.streaming_stt = streaming_stt or StreamingSttSession(stt_engine=self.stt_backend)
        if not self._external_streaming_stt:
            self._configure_stt_backend(self.stt_backend)
        self.clock_recorder = clock_recorder or (
            ClockRecorder(self.config.telemetry_path) if self.config.telemetry_path else None
        )

        self.latest_frame_meta: dict[str, Any] | None = None
        self.latest_a11y_tree: dict[str, Any] | None = None
        self.latest_jpeg_bytes: bytes | None = None

        self._active_task: asyncio.Task[None] | None = None
        self._active_task_id: str | None = None
        self._current_prompt: str = ""
        self._last_dispatched_action_id: str | None = None
        self._last_executed_command: dict[str, Any] | None = None
        self._pending_confirms: dict[str, asyncio.Future[bool]] = {}
        self._pending_action_results: dict[str, asyncio.Future[dict[str, Any]]] = {}
        self._perception_event = asyncio.Event()
        self._live_client: Any = None
        self._closed = False

    @property
    def privacy_label(self) -> str:
        return f"Screen -> {self.provider_name}"

    async def _emit(self, envelope: dict[str, Any]) -> None:
        self.emitted_messages.append(envelope)
        if not self._closed and self._emit_cb is not None:
            res = self._emit_cb(envelope)
            if inspect.isawaitable(res):
                await res

    def _current_a11y_elements(self) -> list[dict[str, Any]]:
        if not isinstance(self.latest_a11y_tree, dict):
            return []
        return list(self.latest_a11y_tree.get("elements") or [])

    def _build_safety_context(self, target_tag: str | None = None) -> SafetyContext:
        active_app = ""
        window_title = ""
        if isinstance(self.latest_a11y_tree, dict):
            active_app = str(self.latest_a11y_tree.get("app_name", ""))
            window_title = str(self.latest_a11y_tree.get("window_title", ""))
        elif isinstance(self.latest_frame_meta, dict):
            active_app = str(self.latest_frame_meta.get("app_name", ""))

        target_name = ""
        target_role = ""
        target_is_password = False
        if target_tag:
            for elem in self._current_a11y_elements():
                if elem.get("tag") == target_tag:
                    target_name = str(elem.get("name", ""))
                    target_role = str(elem.get("role", ""))
                    target_is_password = bool(elem.get("is_password", False))
                    break

        return SafetyContext(
            active_app=active_app,
            window_title=window_title,
            target_name=target_name,
            target_role=target_role,
            target_is_password=target_is_password,
            perception_scope=self.perception_scope,
            drive_opt_in=self.drive_opt_in,
            user_intent=self._current_prompt,
        )

    def _active_app_name(self) -> str:
        if isinstance(self.latest_a11y_tree, dict) and self.latest_a11y_tree.get("app_name"):
            return str(self.latest_a11y_tree["app_name"]).strip()
        if isinstance(self.latest_frame_meta, dict) and self.latest_frame_meta.get("app_name"):
            return str(self.latest_frame_meta["app_name"]).strip()
        return ""

    def _lookup_app_notes(self, app_name: str) -> str:
        if not app_name:
            return ""
        for candidate in (app_name, app_name.lower()):
            try:
                notes = str(self.routine_store.get_app_notes(candidate).get("notes") or "").strip()
            except ValueError:
                continue
            if notes:
                return scrub_text(notes)[:1500]
        return ""

    def _build_perception_dict(self) -> dict[str, Any]:
        perception: dict[str, Any] = {
            "mode": self.mode,
            "scope": self.perception_scope,
            "os": self.client_os,
        }
        if self.latest_frame_meta is not None:
            perception["frame_meta"] = self.latest_frame_meta
        if self.latest_a11y_tree is not None:
            perception["a11y_tree"] = self.latest_a11y_tree
        if self.latest_jpeg_bytes is not None:
            perception["image_b64"] = base64.b64encode(self.latest_jpeg_bytes).decode("ascii")
        notes = self._lookup_app_notes(self._active_app_name())
        if notes:
            perception["app_notes"] = notes
        return perception

    def _resolve_provider(self) -> LlmProvider:
        if self._provider_override is not None:
            return self._provider_override
        return create_provider(self.provider_name, self.model_name, config=self.config)

    def _resolve_decide_router(self) -> DecideRouter:
        if self._decide_router_override is not None:
            return self._decide_router_override
        return DecideRouter(decide_model=self.decide_model_name, config=self.config)

    def _build_stt_recognizer(self, stt_backend: str) -> PartialRecognizer | None:
        raw_backend = stt_backend.strip()
        backend = raw_backend.lower()

        onnx_models = {"parakeet:v3", "canary:180m-flash", "whisper:small", "whisper:turbo"}
        if backend in {"onnx", "local_onnx"} or backend.startswith("onnx:") or backend in onnx_models:
            model_key: str | None = None
            if backend.startswith("onnx:"):
                model_key = raw_backend.split(":", 1)[1].strip() or None
            elif backend in onnx_models:
                model_key = backend

            async def _onnx_recognize(pcm_bytes: bytes, sample_rate: int, is_final: bool) -> str:
                if not is_final:
                    return ""
                from openfall_brain.audio.local_onnx import LocalOnnxStt

                stt = LocalOnnxStt()
                return await asyncio.to_thread(
                    stt.transcribe_pcm, pcm_bytes, sample_rate=sample_rate, model_key=model_key
                )

            return _onnx_recognize

        if (
            backend in {"streaming", "auto", "batch", "cloud", "whisper_cpp", "whisper.cpp", "openai", "gemini"}
            or backend.startswith("openai:")
            or backend.startswith("gemini:")
        ):
            openai_model = "gpt-4o-mini-transcribe"
            gemini_model = "gemini-2.5-flash"
            engine_mode = backend
            if backend.startswith("openai:"):
                engine_mode = "openai"
                openai_model = raw_backend.split(":", 1)[1].strip() or openai_model
            elif backend.startswith("gemini:"):
                engine_mode = "gemini"
                gemini_model = raw_backend.split(":", 1)[1].strip() or gemini_model

            batch_engine = BatchSttEngine(
                backend=engine_mode,
                whisper_cpp_url=self.config.whisper_cpp_url,
                openai_api_key=self.config.get_api_key("openai"),
                gemini_api_key=self.config.get_api_key("gemini"),
                openai_base_url=self.config.openai_base_url,
                gemini_base_url=self.config.gemini_base_url,
                openai_model=openai_model,
                gemini_model=gemini_model,
            )

            async def _stt_recognize(pcm_bytes: bytes, sample_rate: int, is_final: bool) -> str:
                if not is_final:
                    if backend == "streaming" and batch_engine.has_cloud_backend() and len(pcm_bytes) >= sample_rate:
                        try:
                            return await batch_engine.transcribe(pcm_bytes, sample_rate=sample_rate)
                        except Exception:
                            return ""
                    return ""
                if (
                    backend in {"auto", "batch", "streaming"}
                    and not batch_engine.has_cloud_backend()
                ):
                    try:
                        from openfall_brain.audio.local_onnx import LocalOnnxStt

                        stt = LocalOnnxStt()
                        if any(m.installed for m in stt.list_models()):
                            return await asyncio.to_thread(
                                stt.transcribe_pcm, pcm_bytes, sample_rate=sample_rate
                            )
                    except Exception:
                        pass
                return await batch_engine.transcribe(pcm_bytes, sample_rate=sample_rate)

            return _stt_recognize

        return None

    def _configure_stt_backend(self, stt_backend: str) -> None:
        self.stt_backend = stt_backend
        self.streaming_stt.stt_engine = stt_backend
        recognizer = self._build_stt_recognizer(stt_backend)
        if recognizer is not None:
            self.streaming_stt._recognizer = recognizer
        elif not self._external_streaming_stt:
            self.streaming_stt._recognizer = None

    @staticmethod
    def _list_onnx_models_optional() -> list[str]:
        try:
            from openfall_brain.audio.local_onnx import LocalOnnxStt

            models = LocalOnnxStt().list_models()
            return [str(m.get("key", m.get("id", ""))) for m in models if isinstance(m, dict)]
        except Exception:
            return []

    async def cancel_active_task(self, reason: str = "cancelled") -> None:
        for cid, fut in list(self._pending_confirms.items()):
            if not fut.done():
                fut.set_result(False)
            self._pending_confirms.pop(cid, None)
        for aid, afut in list(self._pending_action_results.items()):
            if not afut.done():
                afut.cancel()
            self._pending_action_results.pop(aid, None)

        task = self._active_task
        if task is not None and not task.done():
            task.cancel()
            try:
                await task
            except asyncio.CancelledError:
                pass
        self._active_task = None
        self._active_task_id = None
        await self.tts.stop()
        await self._emit(
            make_cursor_state(
                session_id=self.session_id,
                state=CursorState.PAUSED_HUMAN if reason == "human_takeover" else CursorState.IDLE,
            )
        )
        await self._emit(
            make_status_update(
                session_id=self.session_id,
                state="paused_human" if reason == "human_takeover" else "idle",
                privacy_label=self.privacy_label,
                active_step=reason,
            )
        )

    async def close(self) -> None:
        self._closed = True
        self._live_audio_player.close()
        await self._stop_live_client()
        await self.cancel_active_task("session_closed")

    async def handle_envelope(self, raw_envelope: dict[str, Any]) -> bool:
        """Process one inbound protocol JSON envelope.

        Returns ``False`` if the connection must be closed with WS 1008 (auth failure).
        """
        validate_envelope(raw_envelope)
        msg_type = raw_envelope["type"]
        payload = raw_envelope["payload"]
        msg_id = raw_envelope["id"]

        if msg_type == "session.hello":
            expected = self.config.session_token
            provided = payload.get("session_token") or ""
            if expected is not None and not hmac.compare_digest(str(provided), expected):
                await self._emit(
                    make_error(
                        code="unauthorized",
                        message="Invalid or missing OPENFALL_SESSION_TOKEN",
                        fatal=True,
                        session_id=self.session_id,
                        reply_to=msg_id,
                    )
                )
                return False

            self.authenticated = True
            self.hello_received = True
            if payload.get("os"):
                self.client_os = str(payload["os"])
            caps = payload["capabilities"]
            self.drive_opt_in = bool(caps.get("drive_opt_in", False))
            self.tts.enabled = bool(caps.get("tts_enabled", False))
            self.provider_name = str(payload.get("provider", self.provider_name))
            self.model_name = str(payload.get("model", self.model_name))
            self.decide_model_name = str(payload.get("decide_model", self.decide_model_name))
            if payload.get("perception_scope"):
                self.perception_scope = str(payload["perception_scope"])
            if payload.get("stt_backend"):
                self._configure_stt_backend(str(payload["stt_backend"]))

            requested_mode = str(payload.get("mode", ExecutionMode.BACKGROUND.value))
            if requested_mode == ExecutionMode.DRIVE.value and not self.drive_opt_in:
                self.mode = ExecutionMode.BACKGROUND.value
                await self._emit(
                    make_error(
                        code="drive_not_opted_in",
                        message="Drive mode requires capabilities.drive_opt_in=true; falling back to background.",
                        fatal=False,
                        session_id=self.session_id,
                        reply_to=msg_id,
                    )
                )
            else:
                self.mode = requested_mode

            await self._emit(
                make_session_ack(
                    session_id=self.session_id,
                    server_version=self.server_version,
                    mode=self.mode,
                    privacy_label=self.privacy_label,
                    providers_available=list_available_providers(self.config),
                    onnx_models=self._list_onnx_models_optional(),
                    reply_to=msg_id,
                )
            )
            return True

        if not self.authenticated:
            await self._emit(
                make_error(
                    code="unauthorized",
                    message="session.hello with valid session_token is required first",
                    fatal=True,
                    session_id=self.session_id,
                    reply_to=msg_id,
                )
            )
            return False

        if msg_type == "ping":
            await self._emit(
                make_pong(seq=payload["seq"], session_id=self.session_id, reply_to=msg_id)
            )
            return True

        if msg_type == "session.set_mode":
            await self._apply_mode(
                str(payload["mode"]),
                drive_opt_in_override=payload.get("drive_opt_in"),
                reply_to=msg_id,
            )
            return True

        if msg_type == "session.set_config":
            if payload.get("provider"):
                self.provider_name = str(payload["provider"])
            if payload.get("model"):
                self.model_name = str(payload["model"])
            if payload.get("decide_model"):
                self.decide_model_name = str(payload["decide_model"])
            if payload.get("stt_backend"):
                self._configure_stt_backend(str(payload["stt_backend"]))
            if "tts_enabled" in payload:
                self.tts.enabled = bool(payload["tts_enabled"])
            if payload.get("perception_scope"):
                self.perception_scope = str(payload["perception_scope"])
            await self._emit(
                make_status_update(
                    session_id=self.session_id,
                    state="idle",
                    privacy_label=self.privacy_label,
                    active_step="config_updated",
                )
            )
            return True

        if msg_type == "perception.frame_meta":
            self.latest_frame_meta = dict(payload)
            self._perception_event.set()
            if payload.get("is_elevated_admin"):
                await self._emit(
                    make_status_update(
                        session_id=self.session_id,
                        state="idle" if self._active_task is None else "acting",
                        privacy_label=self.privacy_label,
                        is_elevated_admin_warning=True,
                    )
                )
            return True

        if msg_type == "perception.a11y_tree":
            sanitized_tree = dict(payload)
            sanitized_elements: list[dict[str, Any]] = []
            for elem in payload.get("elements") or []:
                cleaned = dict(elem)
                if cleaned.get("is_password"):
                    cleaned["value"] = None
                sanitized_elements.append(cleaned)
            sanitized_tree["elements"] = sanitized_elements
            self.latest_a11y_tree = sanitized_tree
            self._perception_event.set()
            if payload.get("is_elevated_admin"):
                await self._emit(
                    make_status_update(
                        session_id=self.session_id,
                        state="idle" if self._active_task is None else "acting",
                        privacy_label=self.privacy_label,
                        is_elevated_admin_warning=True,
                    )
                )
            return True

        if msg_type == "safety.confirm_response":
            cid = str(payload["confirm_id"])
            fut = self._pending_confirms.get(cid)
            if fut is not None and not fut.done():
                fut.set_result(bool(payload["approved"]))
            return True

        if msg_type == "session.stop":
            reason = str(payload.get("reason", "user_cancel"))
            self._live_audio_player.interrupt()
            await self._stop_live_client()
            await self.cancel_active_task(reason=reason)
            if reason == "single_esc":
                await self._emit(make_guide_clear(session_id=self.session_id, reason="single_esc"))
            return True

        if msg_type == "user.voice_state":
            await self._handle_voice_state(str(payload["state"]))
            return True

        if msg_type == "user.text":
            text = str(payload["text"]).strip()
            task_id = str(payload.get("task_id") or f"task_{uuid.uuid4().hex[:10]}")
            await self._start_user_text_task(text, task_id)
            return True

        if msg_type == "action.result":
            aid = str(payload.get("action_id", ""))
            fut = self._pending_action_results.pop(aid, None)
            if fut is not None and not fut.done():
                fut.set_result(dict(payload))
            if payload.get("human_takeover"):
                await self.cancel_active_task(reason="human_takeover")
            return True

        return True

    async def handle_binary_frame(self, data: bytes) -> None:
        if not self.authenticated:
            return
        try:
            frame = decode_binary_frame(data)
        except ProtocolError as exc:
            await self._emit(
                make_error(
                    code="bad_binary_frame",
                    message=str(exc),
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            return

        if frame.frame_type == FRAME_TYPE_JPEG:
            self.latest_jpeg_bytes = frame.payload
            if self._live_client is not None:
                try:
                    await self._live_client.send_image(frame.payload)
                except Exception:
                    pass
        elif frame.frame_type == FRAME_TYPE_PCM:
            if self._live_client is not None:
                try:
                    await self._live_client.send_audio(frame.payload)
                except Exception:
                    pass
                return
            _, chunk = await self.streaming_stt.push_pcm(frame.payload)
            if chunk is not None:
                await self._emit(
                    make_transcript_partial(
                        session_id=self.session_id,
                        text=chunk.text,
                        is_final=chunk.is_final,
                        stt_engine=chunk.stt_engine,
                        latency_ms=chunk.latency_ms,
                    )
                )

    async def _apply_mode(
        self,
        new_mode: str,
        *,
        drive_opt_in_override: bool | None = None,
        reply_to: str | None = None,
    ) -> bool:
        if drive_opt_in_override is True:
            self.drive_opt_in = True
        if new_mode == ExecutionMode.DRIVE.value and not self.drive_opt_in:
            await self._emit(
                make_error(
                    code="drive_not_opted_in",
                    message="Drive mode requires drive_opt_in=true.",
                    fatal=False,
                    session_id=self.session_id,
                    reply_to=reply_to,
                )
            )
            return False
        self.mode = new_mode
        if self._live_client is not None:
            self._live_client.mode = self.mode
        await self._emit(
            make_status_update(
                session_id=self.session_id,
                state="idle",
                privacy_label=self.privacy_label,
                active_step=f"mode:{self.mode}",
            )
        )
        return True

    async def _handle_voice_state(self, state: str) -> None:
        if state in {"ptt_start", "vad_speech_start"}:
            self._live_audio_player.interrupt()
            self.streaming_stt.start_ptt()
            await self._emit(make_cursor_state(session_id=self.session_id, state=CursorState.LISTENING))
        elif state in {"ptt_stop", "vad_speech_end"}:
            try:
                chunk = await self.streaming_stt.stop_ptt()
            except Exception as exc:
                await self._emit(
                    make_error(
                        code="stt_failed",
                        message=scrub_text(str(exc)),
                        fatal=False,
                        session_id=self.session_id,
                    )
                )
                await self._emit(make_cursor_state(session_id=self.session_id, state=CursorState.IDLE))
                return
            if chunk is not None and chunk.text:
                await self._emit(
                    make_transcript_partial(
                        session_id=self.session_id,
                        text=chunk.text,
                        is_final=True,
                        stt_engine=chunk.stt_engine,
                        latency_ms=chunk.latency_ms,
                    )
                )
                if not chunk.text.startswith("[listening "):
                    await self._start_user_text_task(chunk.text, f"task_{uuid.uuid4().hex[:10]}")
                    return
            await self._emit(make_cursor_state(session_id=self.session_id, state=CursorState.IDLE))
        elif state == "live_start":
            await self._start_live_client()
        elif state == "live_stop":
            await self._stop_live_client()

    async def _start_live_client(self) -> None:
        try:
            from openfall_brain.live import build_live_system_instruction
            from openfall_brain.live.gemini_live import GeminiLiveClient
            from openfall_brain.live.openai_realtime import OpenAiRealtimeClient
        except ImportError:
            await self._emit(
                make_error(
                    code="live_unavailable",
                    message="Live mode module is not available.",
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            return

        await self._stop_live_client()

        async def _on_live_event(evt: dict[str, Any]) -> None:
            if evt.get("event_type") == "audio" and evt.get("data"):
                try:
                    pcm = base64.b64decode(str(evt["data"]))
                    rate = parse_pcm_sample_rate(evt.get("mime_type"))
                    self._live_audio_player.enqueue(pcm, sample_rate=rate)
                except Exception:
                    pass
            await self._emit(
                make_live_event(
                    session_id=self.session_id,
                    provider=str(evt.get("provider", "gemini_live")),
                    event_type=str(evt.get("event_type", "event")),
                    gated=bool(evt.get("gated", True)),
                    tool_name=evt.get("tool_name"),
                    text=scrub_text(str(evt["text"])) if evt.get("text") else None,
                )
            )

        live_confirm_ids: dict[int, str] = {}

        async def _on_live_confirm(
            tool_name: str, sanitized_args: dict[str, Any], decision: Any
        ) -> bool:
            risk = str(getattr(decision, "risk_category", None) or "live_tool")
            cid = await self._await_confirmation(
                task_id=f"live_{self.session_id}",
                action_id=f"live_act_{uuid.uuid4().hex[:8]}",
                risk_category=risk,
                summary=f"Confirm live tool '{tool_name}'",
                command_preview=f"{tool_name} {scrub_text(str(sanitized_args))}",
            )
            if cid is None:
                await self._emit(
                    make_cursor_state(session_id=self.session_id, state=CursorState.IDLE)
                )
                return False
            live_confirm_ids[id(decision)] = cid
            return True

        async def _on_live_tool_execute(
            tool_name: str, sanitized_args: dict[str, Any], decision: Any
        ) -> dict[str, Any]:
            confirm_id = live_confirm_ids.pop(id(decision), None)
            if tool_name == "say":
                text = str(sanitized_args.get("text") or "").strip()
                if text:
                    await self.tts.speak(text)
                    await self._emit(
                        make_speech_say(
                            session_id=self.session_id,
                            text=scrub_text(text),
                            interrupt=False,
                        )
                    )
                return {"ok": True, "tool": "say", "text": scrub_text(text)}

            if tool_name in {"find", "check"}:
                query = str(sanitized_args.get("query") or sanitized_args.get("target") or "").lower()
                matches = []
                for elem in self._current_a11y_elements():
                    if elem.get("is_password"):
                        continue
                    hay = f"{elem.get('tag', '')} {elem.get('role', '')} {elem.get('name', '')}".lower()
                    if not query or query in hay:
                        matches.append(
                            {
                                "tag": elem.get("tag"),
                                "role": elem.get("role"),
                                "name": elem.get("name"),
                                "bounds": elem.get("bounds"),
                            }
                        )
                return {"ok": True, "tool": tool_name, "matches": matches[:20]}

            if tool_name == "act":
                cmd: dict[str, Any] = {
                    "kind": str(sanitized_args.get("kind") or sanitized_args.get("action") or "invoke")
                }
                for key in (
                    "target_tag",
                    "x",
                    "y",
                    "text",
                    "key",
                    "keys",
                    "delta_y",
                    "delta_x",
                    "app_name",
                    "command",
                    "ms",
                ):
                    if key in sanitized_args and sanitized_args[key] is not None:
                        cmd[key] = sanitized_args[key]
                target_tag = cmd.get("target_tag")
                parsed_bounds = None
                if target_tag:
                    for elem in self._current_a11y_elements():
                        if elem.get("tag") == target_tag:
                            parsed_bounds = elem.get("bounds")
                            break
                action_id = f"live_act_{uuid.uuid4().hex[:8]}"
                await self._emit(
                    make_action_command(
                        session_id=self.session_id,
                        action_id=action_id,
                        task_id=f"live_{self.session_id}",
                        command=cmd,
                        mode=self.mode,
                        requires_confirm=bool(confirm_id),
                        confirm_id=confirm_id,
                        target_tag=target_tag,
                        target_bounds=parsed_bounds,
                    )
                )
                return {"ok": True, "tool": "act", "action_id": action_id, "command": cmd}

            if tool_name == "task":
                goal = str(sanitized_args.get("goal") or sanitized_args.get("text") or "").strip()
                if goal:
                    await self.handle_text(goal)
                return {"ok": True, "tool": "task", "goal": scrub_text(goal)}

            return {"ok": False, "error": f"Unsupported live tool: {tool_name}"}

        live_context = self._build_safety_context()
        active_app = self._active_app_name()
        live_instruction = build_live_system_instruction(
            self.mode,
            app_name=active_app,
            app_notes=self._lookup_app_notes(active_app),
        )
        if self.provider_name == "openai":
            key = self.config.get_api_key("openai") or ""
            self._live_client = OpenAiRealtimeClient(
                api_key=key,
                model=self.model_name,
                tool_gate=self.live_gate,
                on_event=_on_live_event,
                mode=self.mode,
                context=live_context,
                on_confirm_request=_on_live_confirm,
                on_tool_execute=_on_live_tool_execute,
                system_instruction=live_instruction,
            )
        else:
            key = self.config.get_api_key("gemini") or ""
            self._live_client = GeminiLiveClient(
                api_key=key,
                model=self.model_name,
                tool_gate=self.live_gate,
                on_event=_on_live_event,
                mode=self.mode,
                context=live_context,
                on_confirm_request=_on_live_confirm,
                on_tool_execute=_on_live_tool_execute,
                system_instruction=live_instruction,
            )
        try:
            await self._live_client.start()
        except Exception as exc:
            await self._emit(
                make_error(
                    code="live_start_failed",
                    message=scrub_text(str(exc)),
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            self._live_client = None

    async def _stop_live_client(self) -> None:
        client = self._live_client
        self._live_client = None
        if client is not None:
            try:
                await client.stop()
            except Exception:
                pass

    async def handle_text(
        self,
        text: str,
        task_id: str | None = None,
    ) -> list[dict[str, Any]]:
        """Run a text utterance through the Brain pipeline and return emitted envelopes."""
        cleaned = text.strip()
        resolved_task_id = str(task_id or f"task_{uuid.uuid4().hex[:10]}")
        start_idx = len(self.emitted_messages)
        await self._start_user_text_task(cleaned, resolved_task_id)
        task = self._active_task
        if task is not None:
            await task
        return list(self.emitted_messages[start_idx:])

    async def _start_user_text_task(self, text: str, task_id: str) -> None:
        # Cancel any single-flight previous task before starting a new one
        if self._active_task is not None and not self._active_task.done():
            await self.cancel_active_task(reason="superseded")

        # Handle instant stop synchronously without spawning an async task
        instant = match_instant(
            text,
            current_mode=self.mode,
            client_os=self.client_os,
            a11y_elements=self._current_a11y_elements(),
        )
        if instant is not None and instant.kind == "stop":
            await self.cancel_active_task(reason=instant.stop_reason or "user_cancel")
            return

        self._active_task_id = task_id
        self._active_task = asyncio.create_task(self._run_task(text, task_id))

    async def _await_confirmation(
        self,
        *,
        task_id: str,
        action_id: str,
        risk_category: str,
        summary: str,
        command_preview: str,
    ) -> str | None:
        confirm_id = f"cfm_{uuid.uuid4().hex[:10]}"
        loop = asyncio.get_running_loop()
        fut: asyncio.Future[bool] = loop.create_future()
        self._pending_confirms[confirm_id] = fut

        await self._emit(
            make_cursor_state(
                session_id=self.session_id,
                state=CursorState.WAITING_CONFIRM,
                label=summary,
            )
        )
        await self._emit(
            make_safety_confirm_request(
                session_id=self.session_id,
                confirm_id=confirm_id,
                task_id=task_id,
                action_id=action_id,
                risk_category=risk_category,
                summary=summary,
                command_preview=command_preview,
                timeout_sec=self.config.confirm_timeout_sec,
            )
        )
        try:
            approved = await asyncio.wait_for(fut, timeout=float(self.config.confirm_timeout_sec))
            return confirm_id if approved else None
        except asyncio.TimeoutError:
            return None
        finally:
            self._pending_confirms.pop(confirm_id, None)

    async def _dispatch_command(
        self,
        *,
        task_id: str,
        command: dict[str, Any],
        target_tag: str | None = None,
        target_bounds: dict[str, float] | None = None,
        narration: str | None = None,
    ) -> bool:
        """Validate, optionally confirm, and emit one ``action.command``. Returns False if aborted."""
        ctx = self._build_safety_context(target_tag)
        try:
            decision = self.policy.evaluate_action(command, self.mode, ctx)
        except SafetyBlockedError as exc:
            await self._emit(
                make_error(
                    code="safety_blocked",
                    message=str(exc),
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            return False

        if not decision.allowed:
            await self._emit(
                make_error(
                    code="action_refused",
                    message=decision.reason,
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            return False

        action_id = f"act_{uuid.uuid4().hex[:10]}"
        self._last_dispatched_action_id = None
        confirm_id: str | None = None
        requires_confirm = bool(decision.requires_confirm)
        risk_category = decision.risk_category or "destructive"
        confirm_summary = decision.summary

        if (
            not requires_confirm
            and command.get("kind") in {"click", "double_click", "right_click"}
            and command.get("target_tag") is None
            and command.get("x") is not None
            and command.get("y") is not None
        ):
            risk = await self._resolve_decide_router().is_risky_pixel(
                command,
                self._build_perception_dict(),
                user_intent=self._current_prompt,
            )
            if risk.verdict:
                requires_confirm = True
                risk_category = risk.risk_category or "destructive"
                confirm_summary = risk.rationale

        if requires_confirm:
            confirm_id = await self._await_confirmation(
                task_id=task_id,
                action_id=action_id,
                risk_category=risk_category,
                summary=confirm_summary,
                command_preview=decision.command_preview,
            )
            if confirm_id is None:
                await self._emit(
                    make_status_update(
                        session_id=self.session_id,
                        state="cancelled",
                        task_id=task_id,
                        privacy_label=self.privacy_label,
                        active_step="Confirmation denied or timed out",
                    )
                )
                return False

        kind = command.get("kind")
        if kind == "say" and command.get("text"):
            spoken = await self.tts.speak(str(command["text"]))
            if spoken or command.get("text"):
                await self._emit(
                    make_speech_say(
                        session_id=self.session_id,
                        text=scrub_text(str(command["text"])),
                        interrupt=False,
                    )
                )

        if self._emit_cb is not None and kind not in {"say", "done", "abort"}:
            loop = asyncio.get_running_loop()
            self._pending_action_results[action_id] = loop.create_future()
            self._last_dispatched_action_id = action_id

        if kind not in {"say", "done", "abort", "wait"}:
            self._last_executed_command = dict(command)

        cursor_x = (
            (target_bounds["x"] + target_bounds["w"] / 2.0)
            if target_bounds
            else (float(command["x"]) if command.get("x") is not None else None)
        )
        cursor_y = (
            (target_bounds["y"] + target_bounds["h"] / 2.0)
            if target_bounds
            else (float(command["y"]) if command.get("y") is not None else None)
        )
        await self._emit(
            make_cursor_state(
                session_id=self.session_id,
                state=CursorState.ACTING,
                x=cursor_x,
                y=cursor_y,
                label=narration or str(kind),
            )
        )
        await self._emit(
            make_action_command(
                session_id=self.session_id,
                action_id=action_id,
                task_id=task_id,
                command=command,
                mode=self.mode,
                requires_confirm=requires_confirm,
                confirm_id=confirm_id,
                target_tag=target_tag,
                target_bounds=target_bounds,
                narration=narration,
            )
        )
        return True

    async def _await_turn_feedback(
        self,
        action_ids: list[str],
        *,
        timeout_sec: float = 0.6,
    ) -> list[dict[str, Any]]:
        results: list[dict[str, Any]] = []
        futs = [
            (aid, self._pending_action_results[aid])
            for aid in action_ids
            if aid in self._pending_action_results
        ]
        if futs:
            try:
                await asyncio.wait_for(
                    asyncio.gather(*(f for _, f in futs), return_exceptions=True),
                    timeout=timeout_sec,
                )
            except asyncio.TimeoutError:
                pass
            for aid, fut in futs:
                self._pending_action_results.pop(aid, None)
                if fut.done() and not fut.cancelled():
                    try:
                        results.append(fut.result())
                    except Exception:
                        pass

        # Give the client a brief window to stream a fresh post-action perception frame.
        if self._emit_cb is not None:
            try:
                await asyncio.wait_for(self._perception_event.wait(), timeout=0.8)
            except asyncio.TimeoutError:
                pass
        return results

    async def _run_routine_optional(self, routine_name: str, task_id: str) -> None:
        try:
            from openfall_brain.routines.replay import replay_routine
        except ImportError:
            await self._emit(
                make_error(
                    code="routines_unavailable",
                    message=f"Routine '{routine_name}' cannot run without routines module.",
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            return

        elements = self._current_a11y_elements()
        steps = replay_routine(
            routine_name,
            elements,
            ExecutionMode(self.mode),
            self.policy,
        )
        for step in steps:
            cmd = step.get("command") if isinstance(step, dict) else None
            if not isinstance(cmd, dict):
                continue
            ok = await self._dispatch_command(
                task_id=task_id,
                command=cmd,
                target_tag=step.get("target_tag"),
                target_bounds=step.get("target_bounds"),
                narration=step.get("narration"),
            )
            if not ok:
                break

    async def _run_task(self, text: str, task_id: str) -> None:
        turn_id = f"turn_{uuid.uuid4().hex[:8]}"
        clock = TurnClock(task_id=task_id, turn_id=turn_id)
        self._current_prompt = text
        last_summary: str | None = None
        try:
            await self._emit(
                make_cursor_state(session_id=self.session_id, state=CursorState.THINKING)
            )
            await self._emit(
                make_status_update(
                    session_id=self.session_id,
                    state="thinking",
                    task_id=task_id,
                    privacy_label=self.privacy_label,
                    active_step=scrub_text(text),
                )
            )

            # 1. Instant local command path (~1 ms, 0 AI calls)
            with clock.measure_stage("t_decide_ms"):
                instant = match_instant(
                    text,
                    current_mode=self.mode,
                    client_os=self.client_os,
                    a11y_elements=self._current_a11y_elements(),
                )
            if instant is not None:
                with clock.measure_stage("t_exec_ms"):
                    if instant.kind == "set_mode" and instant.mode:
                        await self._apply_mode(instant.mode)
                    elif instant.kind == "clear_guide":
                        await self._emit(
                            make_guide_clear(session_id=self.session_id, reason="instant_command")
                        )
                    elif instant.kind == "run_routine" and instant.routine_name:
                        await self._run_routine_optional(instant.routine_name, task_id)
                    elif instant.kind == "repeat":
                        if self._last_executed_command is not None:
                            await self._dispatch_command(
                                task_id=task_id,
                                command=dict(self._last_executed_command),
                            )
                        else:
                            await self._emit(
                                make_speech_say(
                                    session_id=self.session_id,
                                    text="No previous command to repeat.",
                                    interrupt=False,
                                )
                            )
                    elif instant.kind == "command" and instant.command:
                        await self._dispatch_command(
                            task_id=task_id,
                            command=instant.command,
                            target_tag=instant.target_tag,
                            target_bounds=instant.target_bounds,
                        )
                clock.mark_first_plan_line()
                clocks = clock.finish()
                if self.clock_recorder is not None:
                    self.clock_recorder.record(task_id=task_id, turn_id=turn_id, clocks=clocks)
                await self._emit(
                    make_telemetry_clock(
                        session_id=self.session_id,
                        task_id=task_id,
                        turn_id=turn_id,
                        clocks=clocks,
                    )
                )
                return

            # 2. Fast Decision Model
            router = self._resolve_decide_router()
            with clock.measure_stage("t_decide_ms"):
                decision = await router.decide(
                    text,
                    current_mode=self.mode,
                    context={
                        "app_name": (self.latest_a11y_tree or {}).get("app_name")
                        or (self.latest_frame_meta or {}).get("app_name")
                    },
                )

            if decision.route == "routine" and decision.routine_name:
                with clock.measure_stage("t_exec_ms"):
                    await self._run_routine_optional(decision.routine_name, task_id)
                clock.mark_first_plan_line()
            else:
                # 3. Multi-turn Observe -> Act -> Wait -> Replan loop
                provider = self._resolve_provider()
                max_turns = (
                    1
                    if getattr(provider, "name", "") == "demo"
                    else max(1, int(getattr(self.config, "max_plan_turns", 6)))
                )
                turn_prompt = text
                exec_total_ms = 0.0
                history_lines: list[str] = []
                recorded_semantic_steps: list[dict[str, Any]] = []
                completed_cleanly = True

                for turn_idx in range(max_turns):
                    perception = self._build_perception_dict()
                    if decision.route == "guide":
                        perception["mode"] = "guide"
                    a11y_elements = self._current_a11y_elements()
                    prev_frame_hash = (
                        str(self.latest_frame_meta.get("frame_hash"))
                        if isinstance(self.latest_frame_meta, dict)
                        and self.latest_frame_meta.get("frame_hash")
                        else None
                    )

                    self._perception_event.clear()
                    turn_action_ids: list[str] = []
                    turn_commands: list[str] = []
                    saw_terminal = False
                    saw_mutating = False
                    aborted_turn = False

                    async for line in provider.stream_plan_lines(turn_prompt, perception):
                        clock.mark_first_plan_line()
                        parsed = parse_plan_line(line, a11y_elements=a11y_elements)
                        if parsed is None:
                            continue
                        t_step_ns = time.perf_counter_ns()
                        if isinstance(parsed, ParsedGuide):
                            if parsed.annotation.get("kind") == "answer_card" and parsed.annotation.get("text"):
                                last_summary = str(parsed.annotation["text"])
                            await self._emit(
                                make_cursor_state(
                                    session_id=self.session_id,
                                    state=CursorState.GUIDING,
                                )
                            )
                            await self._emit(
                                make_guide_annotate(
                                    session_id=self.session_id,
                                    clear_existing=False,
                                    annotations=[parsed.annotation],
                                )
                            )
                        elif isinstance(parsed, ParsedCommand):
                            cmd_kind = str(parsed.command.get("kind", "")).lower()
                            if cmd_kind in {"say", "done"} and parsed.command.get("text"):
                                last_summary = str(parsed.command["text"])
                            if cmd_kind in {"done", "abort"}:
                                saw_terminal = True
                            elif cmd_kind not in {"say", "wait"}:
                                saw_mutating = True
                            ok = await self._dispatch_command(
                                task_id=task_id,
                                command=parsed.command,
                                target_tag=parsed.target_tag,
                                target_bounds=parsed.target_bounds,
                                narration=parsed.narration,
                            )
                            exec_total_ms += max(0.0, (time.perf_counter_ns() - t_step_ns) / 1_000_000.0)
                            if not ok:
                                aborted_turn = True
                                completed_cleanly = False
                                break
                            if self.perception_scope == "private_app":
                                from openfall_brain.routines import build_semantic_step

                                sem_step = build_semantic_step(
                                    parsed.command,
                                    a11y_elements=a11y_elements,
                                    target_tag=parsed.target_tag,
                                )
                                if sem_step is not None:
                                    recorded_semantic_steps.append(sem_step)
                            if self._last_dispatched_action_id:
                                turn_action_ids.append(self._last_dispatched_action_id)
                            turn_commands.append(line.strip())
                            continue
                        exec_total_ms += max(0.0, (time.perf_counter_ns() - t_step_ns) / 1_000_000.0)

                    if aborted_turn or saw_terminal or not saw_mutating or (turn_idx + 1 >= max_turns):
                        break

                    action_results = await self._await_turn_feedback(turn_action_ids)
                    result_desc = ", ".join(
                        f"{r.get('action_id')}: ok={r.get('ok')} msg={r.get('message', '')!r}"
                        for r in action_results
                    ) or "dispatched"
                    history_lines.append(
                        f"Turn {turn_idx + 1} executed [{'; '.join(turn_commands)}] -> {result_desc}"
                    )

                    curr_frame_hash = (
                        str(self.latest_frame_meta.get("frame_hash"))
                        if isinstance(self.latest_frame_meta, dict)
                        and self.latest_frame_meta.get("frame_hash")
                        else None
                    )
                    stale_check = await router.is_stale(prev_frame_hash, curr_frame_hash)
                    stale_hint = ""
                    if stale_check.verdict:
                        stale_hint = (
                            "\nNote: The screen appeared unchanged after the previous step; "
                            "try focusing the target, using an alternate shortcut, or scrolling."
                        )

                    if (
                        self.decide_model_name.lower() != "local"
                        or self._decide_router_override is not None
                    ):
                        done_check = await router.is_done(
                            text, history_lines, self._build_perception_dict()
                        )
                        if done_check.verdict and done_check.confidence >= 0.85:
                            last_summary = done_check.rationale
                            await self._dispatch_command(
                                task_id=task_id,
                                command={"kind": "done", "text": done_check.rationale},
                            )
                            break

                    turn_prompt = (
                        f"Original goal: {text}\n"
                        + "\n".join(history_lines)
                        + stale_hint
                        + "\nObserve the updated screen and emit the next DSL commands, "
                        'or emit DONE "summary" if the goal is complete.'
                    )

                clock.set_stage_ms("t_exec_ms", exec_total_ms)
                if completed_cleanly and self.perception_scope == "private_app" and len(recorded_semantic_steps) >= 2:
                    from openfall_brain.routines import propose_semantic_routine

                    proposal = propose_semantic_routine(
                        text,
                        self._active_app_name(),
                        recorded_semantic_steps,
                    )
                    if proposal is not None:
                        try:
                            saved_prop = self.routine_store.save_proposal(proposal)
                            last_summary = (
                                f"Routine suggested: {saved_prop['name']} "
                                "(review in Settings -> Routines)"
                            )
                        except Exception:
                            pass

            clocks = clock.finish()
            if self.clock_recorder is not None:
                self.clock_recorder.record(task_id=task_id, turn_id=turn_id, clocks=clocks)
            await self._emit(
                make_telemetry_clock(
                    session_id=self.session_id,
                    task_id=task_id,
                    turn_id=turn_id,
                    clocks=clocks,
                )
            )
            await self._emit(make_cursor_state(session_id=self.session_id, state=CursorState.IDLE))
            await self._emit(
                make_status_update(
                    session_id=self.session_id,
                    state="idle",
                    task_id=task_id,
                    privacy_label=self.privacy_label,
                    active_step=last_summary,
                )
            )
        except asyncio.CancelledError:
            raise
        except ProviderError as exc:
            await self._emit(
                make_error(
                    code="provider_error",
                    message=str(exc),
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            await self._emit(make_cursor_state(session_id=self.session_id, state=CursorState.IDLE))
        except Exception as exc:  # pragma: no cover - defensive guard
            await self._emit(
                make_error(
                    code="internal_error",
                    message=scrub_text(str(exc)),
                    fatal=False,
                    session_id=self.session_id,
                )
            )
            await self._emit(make_cursor_state(session_id=self.session_id, state=CursorState.IDLE))
        finally:
            self._current_prompt = ""
            if self._active_task_id == task_id:
                self._active_task = None
                self._active_task_id = None


SessionController = BrainSession

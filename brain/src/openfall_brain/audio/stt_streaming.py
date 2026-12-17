"""Streaming STT session emitting live ``transcript.partial`` chunks during PTT/VAD."""

from __future__ import annotations

import inspect
import time
from dataclasses import dataclass
from typing import Awaitable, Callable

from openfall_brain.audio.vad import BYTES_PER_FRAME, EnergyFluxVad, VadEvent

PartialRecognizer = Callable[[bytes, int, bool], str | Awaitable[str]]


@dataclass(frozen=True)
class TranscriptChunk:
    text: str
    is_final: bool
    stt_engine: str
    latency_ms: float


class StreamingSttSession:
    """Buffers PCM16LE audio during PTT/VAD and emits partial & final transcripts."""

    def __init__(
        self,
        *,
        stt_engine: str = "streaming",
        sample_rate: int = 16_000,
        partial_interval_frames: int = 5,
        vad: EnergyFluxVad | None = None,
        recognizer: PartialRecognizer | None = None,
    ) -> None:
        self.stt_engine = stt_engine
        self.sample_rate = sample_rate
        self.partial_interval_frames = max(1, partial_interval_frames)
        self.vad = vad or EnergyFluxVad()
        self._recognizer = recognizer
        self._buffer = bytearray()
        self._ptt_active = False
        self._frame_count = 0
        self._start_ns = 0
        self._last_text = ""

    @property
    def is_capturing(self) -> bool:
        return self._ptt_active or self.vad.is_speech

    def start_ptt(self) -> None:
        self._ptt_active = True
        self._buffer.clear()
        self._frame_count = 0
        self._last_text = ""
        self._start_ns = time.perf_counter_ns()
        self.vad.reset()

    async def _run_recognizer(self, pcm_bytes: bytes, *, is_final: bool) -> str:
        if self._recognizer is not None:
            res = self._recognizer(pcm_bytes, self.sample_rate, is_final)
            if inspect.isawaitable(res):
                return str(await res)
            return str(res)
        # Built-in fallback partial placeholder if no recognizer callback is attached
        if not pcm_bytes:
            return ""
        duration_s = len(pcm_bytes) / float(self.sample_rate * 2)
        return f"[listening {duration_s:.1f}s]" if not is_final else ""

    async def push_pcm(self, pcm16_bytes: bytes) -> tuple[VadEvent, TranscriptChunk | None]:
        """Feed PCM16LE bytes; returns VAD event and optional ``TranscriptChunk``."""
        if not pcm16_bytes:
            return VadEvent(rms=0.0, spectral_flux=0.0, is_speech=self.vad.is_speech), None

        if self._start_ns == 0:
            self._start_ns = time.perf_counter_ns()

        # Analyze last 20ms frame slice for VAD responsiveness
        vad_slice = pcm16_bytes[-BYTES_PER_FRAME:]
        vad_event = self.vad.process_frame(vad_slice)

        if self._ptt_active or vad_event.is_speech or vad_event.transition == "speech_start":
            self._buffer.extend(pcm16_bytes)
            self._frame_count += 1

        if vad_event.transition == "speech_end" and not self._ptt_active and self._buffer:
            final_chunk = await self.finalize()
            return vad_event, final_chunk

        if (self._ptt_active or vad_event.is_speech) and (
            self._frame_count % self.partial_interval_frames == 0
        ):
            text = (await self._run_recognizer(bytes(self._buffer), is_final=False)).strip()
            if text and text != self._last_text:
                self._last_text = text
                latency_ms = max(0.0, (time.perf_counter_ns() - self._start_ns) / 1_000_000.0)
                return vad_event, TranscriptChunk(
                    text=text,
                    is_final=False,
                    stt_engine=self.stt_engine,
                    latency_ms=round(latency_ms, 3),
                )

        return vad_event, None

    async def stop_ptt(self) -> TranscriptChunk | None:
        self._ptt_active = False
        return await self.finalize()

    async def finalize(self) -> TranscriptChunk | None:
        if not self._buffer:
            self._start_ns = 0
            return None
        pcm = bytes(self._buffer)
        t0 = self._start_ns or time.perf_counter_ns()
        self._buffer.clear()
        self._frame_count = 0
        self._start_ns = 0
        self.vad.reset()

        text = (await self._run_recognizer(pcm, is_final=True)).strip()
        latency_ms = max(0.0, (time.perf_counter_ns() - t0) / 1_000_000.0)
        return TranscriptChunk(
            text=text,
            is_final=True,
            stt_engine=self.stt_engine,
            latency_ms=round(latency_ms, 3),
        )

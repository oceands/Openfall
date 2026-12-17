"""Batch STT fallback and loopback ``whisper.cpp`` HTTP client."""

from __future__ import annotations

import io
import wave
from typing import Callable

import httpx

from openfall_brain.config import validate_loopback_url


def pcm16_to_wav_bytes(pcm16_bytes: bytes, sample_rate: int = 16_000, channels: int = 1) -> bytes:
    """Wrap raw PCM16LE mono samples into an in-memory RIFF/WAVE container."""
    buf = io.BytesIO()
    with wave.open(buf, "wb") as wf:
        wf.setnchannels(channels)
        wf.setsampwidth(2)
        wf.setframerate(sample_rate)
        wf.writeframes(pcm16_bytes)
    return buf.getvalue()


class WhisperCppClient:
    """Loopback-only HTTP client for ``whisper.cpp`` server ``/inference`` endpoint."""

    def __init__(
        self,
        *,
        url: str = "http://127.0.0.1:8080/inference",
        client: httpx.AsyncClient | None = None,
        timeout_sec: float = 30.0,
    ) -> None:
        self.url = validate_loopback_url(url)
        self._external_client = client
        self.timeout_sec = timeout_sec

    async def transcribe_pcm(self, pcm16_bytes: bytes, sample_rate: int = 16_000) -> str:
        if not pcm16_bytes:
            return ""
        wav_bytes = pcm16_to_wav_bytes(pcm16_bytes, sample_rate=sample_rate)
        files = {"file": ("audio.wav", wav_bytes, "audio/wav")}
        data = {"response_format": "json"}

        async def _post(client: httpx.AsyncClient) -> str:
            resp = await client.post(self.url, files=files, data=data)
            resp.raise_for_status()
            payload = resp.json()
            return str(payload.get("text", "")).strip()

        if self._external_client is not None:
            return await _post(self._external_client)
        async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
            return await _post(client)


class BatchSttEngine:
    """Batch STT fallback supporting ``whisper.cpp`` loopback or an injectable callback."""

    def __init__(
        self,
        *,
        whisper_cpp_url: str = "http://127.0.0.1:8080/inference",
        http_client: httpx.AsyncClient | None = None,
        fallback_transcriber: Callable[[bytes, int], str] | None = None,
    ) -> None:
        self.whisper_client = WhisperCppClient(url=whisper_cpp_url, client=http_client)
        self._fallback = fallback_transcriber

    async def transcribe(self, pcm16_bytes: bytes, sample_rate: int = 16_000) -> str:
        if not pcm16_bytes:
            return ""
        if self._fallback is not None:
            return self._fallback(pcm16_bytes, sample_rate).strip()
        return await self.whisper_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)

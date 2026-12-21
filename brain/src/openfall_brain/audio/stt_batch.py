"""Batch and cloud STT adapters (OpenAI, Gemini, and loopback ``whisper.cpp``)."""

from __future__ import annotations

import base64
import io
from typing import Callable
import wave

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


class OpenAiSttClient:
    """Zero-SDK HTTP client for OpenAI ``/v1/audio/transcriptions``."""

    def __init__(
        self,
        *,
        api_key: str,
        model: str = "gpt-4o-mini-transcribe",
        base_url: str = "https://api.openai.com/v1",
        client: httpx.AsyncClient | None = None,
        timeout_sec: float = 30.0,
    ) -> None:
        if not api_key or not api_key.strip():
            raise ValueError("Missing API key for OpenAI STT")
        self.api_key = api_key.strip()
        self.model = model
        self.base_url = base_url.rstrip("/")
        self._external_client = client
        self.timeout_sec = timeout_sec

    async def transcribe_pcm(self, pcm16_bytes: bytes, sample_rate: int = 16_000) -> str:
        if not pcm16_bytes:
            return ""
        wav_bytes = pcm16_to_wav_bytes(pcm16_bytes, sample_rate=sample_rate)
        url = f"{self.base_url}/audio/transcriptions"
        headers = {"Authorization": f"Bearer {self.api_key}"}
        files = {"file": ("audio.wav", wav_bytes, "audio/wav")}
        data = {"model": self.model}

        async def _post(client: httpx.AsyncClient) -> str:
            resp = await client.post(url, headers=headers, files=files, data=data)
            resp.raise_for_status()
            payload = resp.json()
            return str(payload.get("text", "")).strip()

        if self._external_client is not None:
            return await _post(self._external_client)
        async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
            return await _post(client)


class GeminiSttClient:
    """Zero-SDK HTTP client for Gemini audio transcription via ``generateContent``."""

    def __init__(
        self,
        *,
        api_key: str,
        model: str = "gemini-2.5-flash",
        base_url: str = "https://generativelanguage.googleapis.com/v1beta",
        client: httpx.AsyncClient | None = None,
        timeout_sec: float = 30.0,
    ) -> None:
        if not api_key or not api_key.strip():
            raise ValueError("Missing API key for Gemini STT")
        self.api_key = api_key.strip()
        self.model = model
        self.base_url = base_url.rstrip("/")
        self._external_client = client
        self.timeout_sec = timeout_sec

    async def transcribe_pcm(self, pcm16_bytes: bytes, sample_rate: int = 16_000) -> str:
        if not pcm16_bytes:
            return ""
        wav_bytes = pcm16_to_wav_bytes(pcm16_bytes, sample_rate=sample_rate)
        audio_b64 = base64.b64encode(wav_bytes).decode("ascii")
        url = f"{self.base_url}/models/{self.model}:generateContent"
        headers = {
            "Content-Type": "application/json",
            "x-goog-api-key": self.api_key,
        }
        body = {
            "contents": [
                {
                    "role": "user",
                    "parts": [
                        {
                            "text": (
                                "Transcribe the spoken audio verbatim. "
                                "Return only the transcript text with no commentary."
                            )
                        },
                        {
                            "inlineData": {
                                "mimeType": "audio/wav",
                                "data": audio_b64,
                            }
                        },
                    ],
                }
            ],
            "generationConfig": {"temperature": 0.0},
        }

        async def _post(client: httpx.AsyncClient) -> str:
            resp = await client.post(url, headers=headers, json=body)
            resp.raise_for_status()
            payload = resp.json()
            candidates = payload.get("candidates") or []
            if not candidates:
                return ""
            parts = (candidates[0].get("content") or {}).get("parts") or []
            return "".join(str(p.get("text", "")) for p in parts if "text" in p).strip()

        if self._external_client is not None:
            return await _post(self._external_client)
        async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
            return await _post(client)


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
    """STT engine supporting OpenAI, Gemini, loopback ``whisper.cpp``, or a callback."""

    def __init__(
        self,
        *,
        backend: str = "auto",
        whisper_cpp_url: str = "http://127.0.0.1:8080/inference",
        openai_api_key: str | None = None,
        gemini_api_key: str | None = None,
        openai_base_url: str = "https://api.openai.com/v1",
        gemini_base_url: str = "https://generativelanguage.googleapis.com/v1beta",
        openai_model: str = "gpt-4o-mini-transcribe",
        gemini_model: str = "gemini-2.5-flash",
        http_client: httpx.AsyncClient | None = None,
        fallback_transcriber: Callable[[bytes, int], str] | None = None,
    ) -> None:
        self.backend = (backend or "auto").strip().lower()
        self.whisper_client = WhisperCppClient(url=whisper_cpp_url, client=http_client)
        self.openai_client = (
            OpenAiSttClient(
                api_key=openai_api_key,
                model=openai_model,
                base_url=openai_base_url,
                client=http_client,
            )
            if openai_api_key and openai_api_key.strip()
            else None
        )
        self.gemini_client = (
            GeminiSttClient(
                api_key=gemini_api_key,
                model=gemini_model,
                base_url=gemini_base_url,
                client=http_client,
            )
            if gemini_api_key and gemini_api_key.strip()
            else None
        )
        self._fallback = fallback_transcriber

    def has_cloud_backend(self) -> bool:
        return self.openai_client is not None or self.gemini_client is not None

    async def transcribe(self, pcm16_bytes: bytes, sample_rate: int = 16_000) -> str:
        if not pcm16_bytes:
            return ""
        if self._fallback is not None:
            return self._fallback(pcm16_bytes, sample_rate).strip()

        mode = self.backend
        if mode.startswith("openai"):
            if self.openai_client is None:
                raise RuntimeError("OpenAI STT selected but OPENAI_API_KEY is not configured")
            return await self.openai_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
        if mode.startswith("gemini"):
            if self.gemini_client is None:
                raise RuntimeError("Gemini STT selected but GEMINI_API_KEY is not configured")
            return await self.gemini_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
        if mode == "cloud":
            if self.openai_client is not None:
                return await self.openai_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
            if self.gemini_client is not None:
                return await self.gemini_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
            raise RuntimeError(
                "Cloud STT selected, but neither OPENAI_API_KEY nor GEMINI_API_KEY is configured "
                "(Anthropic does not provide a Speech-to-Text API)."
            )
        if mode in {"whisper_cpp", "whisper.cpp"}:
            try:
                return await self.whisper_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
            except httpx.ConnectError as exc:
                raise RuntimeError(
                    f"whisper.cpp server is not reachable at {self.whisper_client.url}. "
                    "Start whisper.cpp or switch STT Backend in Settings -> Voice."
                ) from exc

        # Auto / batch / streaming: prefer configured cloud STT, else loopback whisper.cpp
        if self.openai_client is not None:
            return await self.openai_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
        if self.gemini_client is not None:
            return await self.gemini_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
        try:
            return await self.whisper_client.transcribe_pcm(pcm16_bytes, sample_rate=sample_rate)
        except httpx.ConnectError as exc:
            raise RuntimeError(
                "No Speech-to-Text backend available: Anthropic has no voice STT API, "
                "no OpenAI/Gemini key is set, no offline ONNX STT model is installed, and "
                "whisper.cpp is not running on 127.0.0.1:8080. Install an ONNX model in "
                "Settings -> Voice, add an OpenAI/Gemini key, or use Text mode (Ctrl+D)."
            ) from exc

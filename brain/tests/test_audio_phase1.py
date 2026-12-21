"""Phase 1 audio pipeline tests (VAD, streaming STT, whisper.cpp loopback, TTS off by default)."""

from __future__ import annotations

import math
import os
from pathlib import Path
import struct
import subprocess
import sys

import httpx
import pytest

import openfall_brain.audio as audio_pkg
from openfall_brain.audio.stt_batch import (
    BatchSttEngine,
    GeminiSttClient,
    OpenAiSttClient,
    WhisperCppClient,
)
from openfall_brain.audio.stt_streaming import StreamingSttSession
from openfall_brain.audio.tts import TtsSpeaker
from openfall_brain.audio.vad import SAMPLES_PER_FRAME, EnergyFluxVad, VadConfig


def _tone_frame(freq_hz: float = 440.0, amp: float = 0.35, sample_rate: int = 16_000) -> bytes:
    samples = [
        int(max(-1.0, min(1.0, amp * math.sin(2.0 * math.pi * freq_hz * i / sample_rate))) * 32767)
        for i in range(SAMPLES_PER_FRAME)
    ]
    return struct.pack(f"<{SAMPLES_PER_FRAME}h", *samples)


def _silence_frame() -> bytes:
    return b"\x00\x00" * SAMPLES_PER_FRAME


def test_audio_package_does_not_eagerly_import_local_onnx() -> None:
    assert hasattr(audio_pkg, "EnergyFluxVad")
    src_dir = str(Path(__file__).resolve().parents[1] / "src")
    env = os.environ.copy()
    existing_pp = env.get("PYTHONPATH", "")
    env["PYTHONPATH"] = src_dir if not existing_pp else f"{src_dir}{os.pathsep}{existing_pp}"
    proc = subprocess.run(
        [
            sys.executable,
            "-c",
            "import openfall_brain.audio, sys; assert 'openfall_brain.audio.local_onnx' not in sys.modules",
        ],
        env=env,
        capture_output=True,
        text=True,
        check=False,
    )
    assert proc.returncode == 0, proc.stderr or proc.stdout


def test_vad_energy_spectral_flux_and_hysteresis() -> None:
    vad = EnergyFluxVad(VadConfig(start_trigger_frames=2, end_trigger_frames=3))
    ev0 = vad.process_frame(_silence_frame())
    assert not ev0.is_speech and ev0.rms == 0.0

    ev1 = vad.process_frame(_tone_frame(440.0))
    assert not ev1.is_speech and ev1.transition is None

    ev2 = vad.process_frame(_tone_frame(660.0))
    assert ev2.is_speech and ev2.transition == "speech_start"
    assert ev2.spectral_flux > 0.0

    # Needs 3 silence frames to release hysteresis
    assert vad.process_frame(_silence_frame()).is_speech
    assert vad.process_frame(_silence_frame()).is_speech
    ev_end = vad.process_frame(_silence_frame())
    assert not ev_end.is_speech and ev_end.transition == "speech_end"


@pytest.mark.asyncio
async def test_streaming_stt_emits_partial_and_final() -> None:
    def fake_rec(pcm: bytes, sr: int, is_final: bool) -> str:
        assert sr == 16_000
        return "open settings" if is_final else "open"

    stt = StreamingSttSession(partial_interval_frames=2, recognizer=fake_rec)
    stt.start_ptt()
    _, c1 = await stt.push_pcm(_tone_frame())
    assert c1 is None
    _, c2 = await stt.push_pcm(_tone_frame())
    assert c2 is not None and c2.text == "open" and not c2.is_final

    final = await stt.stop_ptt()
    assert final is not None and final.text == "open settings" and final.is_final


@pytest.mark.asyncio
async def test_whisper_cpp_loopback_validation_and_inference() -> None:
    with pytest.raises(ValueError):
        WhisperCppClient(url="http://192.168.1.10:8080/inference")

    def handler(request: httpx.Request) -> httpx.Response:
        assert request.url.host == "127.0.0.1"
        assert b"RIFF" in request.content
        return httpx.Response(200, json={"text": "hello openfall"})

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        wc = WhisperCppClient(url="http://127.0.0.1:8080/inference", client=client)
        text = await wc.transcribe_pcm(_tone_frame())
        assert text == "hello openfall"


@pytest.mark.asyncio
async def test_tts_off_by_default_and_callback_when_enabled() -> None:
    spoken: list[str] = []
    tts_off = TtsSpeaker(callback=lambda txt, _: spoken.append(txt))
    assert tts_off.enabled is False
    assert await tts_off.speak("Should not speak") is False
    assert spoken == []

    tts_on = TtsSpeaker(enabled=True, callback=lambda txt, _: spoken.append(txt))
    assert await tts_on.speak("Ready") is True
    assert spoken == ["Ready"]


@pytest.mark.asyncio
async def test_openai_and_gemini_cloud_stt_and_auto_selection() -> None:
    seen_hosts: list[str] = []

    def handler(request: httpx.Request) -> httpx.Response:
        seen_hosts.append(request.url.host)
        if request.url.host == "api.openai.com":
            assert request.headers.get("authorization") == "Bearer sk-openai-test"
            assert b"gpt-4o-mini-transcribe" in request.content
            return httpx.Response(200, json={"text": "open settings via openai"})
        if request.url.host == "generativelanguage.googleapis.com":
            assert request.headers.get("x-goog-api-key") == "gem-test-key"
            return httpx.Response(
                200,
                json={"candidates": [{"content": {"parts": [{"text": "open settings via gemini"}]}}]},
            )
        return httpx.Response(200, json={"text": "whisper local"})

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        oa = OpenAiSttClient(api_key="sk-openai-test", client=client)
        assert await oa.transcribe_pcm(_tone_frame()) == "open settings via openai"

        gm = GeminiSttClient(api_key="gem-test-key", client=client)
        assert await gm.transcribe_pcm(_tone_frame()) == "open settings via gemini"

        auto_oa = BatchSttEngine(
            backend="auto",
            openai_api_key="sk-openai-test",
            gemini_api_key="gem-test-key",
            http_client=client,
        )
        assert await auto_oa.transcribe(_tone_frame()) == "open settings via openai"

        auto_gm = BatchSttEngine(
            backend="auto",
            gemini_api_key="gem-test-key",
            http_client=client,
        )
        assert await auto_gm.transcribe(_tone_frame()) == "open settings via gemini"

        auto_local = BatchSttEngine(backend="auto", http_client=client)
        assert await auto_local.transcribe(_tone_frame()) == "whisper local"

    assert seen_hosts == [
        "api.openai.com",
        "generativelanguage.googleapis.com",
        "api.openai.com",
        "generativelanguage.googleapis.com",
        "127.0.0.1",
    ]

    # Actionable errors when no cloud STT keys and whisper.cpp is unreachable
    def fail_connect(request: httpx.Request) -> httpx.Response:
        raise httpx.ConnectError("All connection attempts failed", request=request)

    async with httpx.AsyncClient(transport=httpx.MockTransport(fail_connect)) as fail_client:
        auto_missing = BatchSttEngine(backend="auto", http_client=fail_client)
        with pytest.raises(RuntimeError, match="Anthropic has no voice STT API"):
            await auto_missing.transcribe(_tone_frame())

        cloud_missing = BatchSttEngine(backend="cloud", http_client=fail_client)
        with pytest.raises(RuntimeError, match="neither OPENAI_API_KEY nor GEMINI_API_KEY"):
            await cloud_missing.transcribe(_tone_frame())

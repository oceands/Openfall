"""Tests for on-device ONNX STT manager (Phase 2)."""

from __future__ import annotations

import hashlib
import json
from pathlib import Path
import sys
from typing import Any

import pytest

SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(SRC_DIR) not in sys.path:
    sys.path.insert(0, str(SRC_DIR))

from openfall_brain.audio import local_onnx
from openfall_brain.audio.local_onnx import (
    ChecksumVerificationError,
    LocalOnnxStt,
    ModelArtifact,
    ModelNotInstalledError,
    OnnxModelSpec,
    SUPPORTED_MODELS,
    UnknownModelError,
    build_pinned_hf_url,
    cli_main,
)


class _FakeStreamResponse:
    def __init__(self, payload: bytes, status_code: int = 200) -> None:
        self._payload = payload
        self.status_code = status_code

    async def __aenter__(self) -> _FakeStreamResponse:
        return self

    async def __aexit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        return None

    def raise_for_status(self) -> None:
        if self.status_code >= 400:
            raise RuntimeError(f"HTTP {self.status_code}")

    async def aiter_bytes(self, chunk_size: int = 65536):
        for i in range(0, len(self._payload), chunk_size):
            yield self._payload[i : i + chunk_size]


class _FakeAsyncClient:
    def __init__(self, payloads_by_url: dict[str, bytes], recorded_calls: list[dict[str, Any]], **kwargs: Any) -> None:
        self._payloads = payloads_by_url
        self._recorded = recorded_calls
        self._kwargs = kwargs

    async def __aenter__(self) -> _FakeAsyncClient:
        return self

    async def __aexit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        return None

    def stream(self, method: str, url: str) -> _FakeStreamResponse:
        self._recorded.append({"method": method, "url": url, "kwargs": self._kwargs})
        if url not in self._payloads:
            return _FakeStreamResponse(b"", status_code=404)
        return _FakeStreamResponse(self._payloads[url], status_code=200)


def _make_test_catalog(blob: bytes, sha_override: str | None = None) -> tuple[dict[str, OnnxModelSpec], str]:
    sha = sha_override or hashlib.sha256(blob).hexdigest()
    rev = "a" * 40
    spec = OnnxModelSpec(
        key="parakeet:v3",
        repo_id="openfall-test/parakeet-v3-onnx",
        revision=rev,
        onnx_asr_name="nemo-parakeet-tdt-0.6b-v3",
        languages=("en",),
        description="Test Parakeet",
        artifacts=(ModelArtifact(filename="model.onnx", sha256=sha, size_bytes=len(blob)),),
    )
    url = build_pinned_hf_url(spec.repo_id, spec.revision, "model.onnx")
    return {"parakeet:v3": spec}, url


def test_supported_models_have_pinned_revisions_and_sha256() -> None:
    assert set(SUPPORTED_MODELS.keys()) == {
        "parakeet:v3",
        "canary:180m-flash",
        "whisper:small",
        "whisper:turbo",
    }
    for key, spec in SUPPORTED_MODELS.items():
        assert spec.key == key
        assert "/" in spec.repo_id
        assert len(spec.revision) == 40
        int(spec.revision, 16)  # valid hex commit SHA
        assert len(spec.artifacts) >= 1
        for art in spec.artifacts:
            assert len(art.sha256) == 64
            int(art.sha256, 16)
            url = build_pinned_hf_url(spec.repo_id, spec.revision, art.filename)
            assert url == f"https://huggingface.co/{spec.repo_id}/resolve/{spec.revision}/{art.filename}"


def test_build_pinned_hf_url_rejects_mutable_revisions_and_traversal() -> None:
    with pytest.raises(ValueError):
        build_pinned_hf_url("org/repo", "main", "model.onnx")
    with pytest.raises(ValueError):
        build_pinned_hf_url("org/repo", "a" * 40, "../secret.onnx")
    with pytest.raises(ValueError):
        build_pinned_hf_url("bad/repo/extra", "a" * 40, "model.onnx")


def test_download_verifies_sha256_and_installs_atomically(tmp_path: Path) -> None:
    blob = b"fake-onnx-model-bytes-123456"
    catalog, url = _make_test_catalog(blob)
    calls: list[dict[str, Any]] = []

    stt = LocalOnnxStt(
        models_dir=tmp_path / "onnx",
        catalog=catalog,
        http_client_factory=lambda **kw: _FakeAsyncClient({url: blob}, calls, **kw),
    )

    before = stt.list_models()
    assert len(before) == 1
    assert before[0]["installed"] is False

    info = stt.download_model("parakeet:v3")
    assert info["installed"] is True
    assert info["key"] == "parakeet:v3"
    assert info["size_bytes"] == len(blob)
    assert info["sha256"] == hashlib.sha256(blob).hexdigest()
    assert len(calls) == 1
    assert calls[0]["kwargs"].get("follow_redirects") is True
    assert calls[0]["url"] == url

    model_path = Path(info["path"])
    assert (model_path / "model.onnx").read_bytes() == blob
    assert (model_path / "manifest.json").is_file()

    removed = stt.remove_model("parakeet:v3")
    assert removed["installed"] is False
    assert not model_path.exists()


def test_download_checksum_mismatch_aborts_cleanly(tmp_path: Path) -> None:
    blob = b"corrupted-payload"
    catalog, url = _make_test_catalog(blob, sha_override="0" * 64)
    calls: list[dict[str, Any]] = []

    stt = LocalOnnxStt(
        models_dir=tmp_path / "onnx",
        catalog=catalog,
        http_client_factory=lambda **kw: _FakeAsyncClient({url: blob}, calls, **kw),
    )

    with pytest.raises(ChecksumVerificationError):
        stt.download_model("parakeet:v3")

    assert stt.is_installed("parakeet:v3") is False
    assert not stt.model_dir("parakeet:v3").exists()


def test_transcribe_pcm_uses_loaded_recognizer(tmp_path: Path) -> None:
    blob = b"onnx-weights"
    catalog, url = _make_test_catalog(blob)
    calls: list[dict[str, Any]] = []
    seen_audio: list[tuple[Any, int]] = []

    class _FakeRecognizer:
        def recognize(self, audio: Any, sample_rate: int = 16000) -> str:
            seen_audio.append((audio, sample_rate))
            return "open terminal"

    stt = LocalOnnxStt(
        models_dir=tmp_path / "onnx",
        catalog=catalog,
        http_client_factory=lambda **kw: _FakeAsyncClient({url: blob}, calls, **kw),
        onnx_asr_loader=lambda spec, path: _FakeRecognizer(),
    )

    with pytest.raises(ModelNotInstalledError):
        stt.transcribe_pcm(b"\x00\x00" * 160)

    stt.download_model("parakeet:v3")
    text = stt.transcribe_pcm(b"\x01\x00\xff\x7f" * 80, sample_rate=16000)
    assert text == "open terminal"
    assert len(seen_audio) == 1
    assert seen_audio[0][1] == 16000
    assert stt.transcribe_pcm(b"") == ""


def test_unknown_model_raises(tmp_path: Path) -> None:
    stt = LocalOnnxStt(models_dir=tmp_path)
    with pytest.raises(UnknownModelError):
        stt.get_model_status("nonexistent:v1")


def test_cli_main_list_status_and_unknown_json(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    rc = cli_main(["list", "--json", "--models-dir", str(tmp_path)])
    assert rc == 0
    out = json.loads(capsys.readouterr().out)
    assert isinstance(out, list)
    assert {item["key"] for item in out} == set(SUPPORTED_MODELS.keys())

    rc2 = cli_main(["status", "whisper:small", "--json", "--models-dir", str(tmp_path)])
    assert rc2 == 0
    st = json.loads(capsys.readouterr().out)
    assert st["key"] == "whisper:small"
    assert st["installed"] is False

    rc3 = cli_main(["download", "bad:model", "--json", "--models-dir", str(tmp_path)])
    assert rc3 == 2
    err = json.loads(capsys.readouterr().out)
    assert err["error"] == "unknown_model"


def test_real_httpx_async_client_follows_redirect_and_verifies_sha256(tmp_path: Path) -> None:
    import httpx

    blob = b"redirected-onnx-payload-bytes"
    catalog, pinned_url = _make_test_catalog(blob)
    cdn_url = "https://cdn-lfs.huggingface.co/repos/ab/cd/model.onnx"

    def handler(request: httpx.Request) -> httpx.Response:
        if str(request.url) == pinned_url:
            return httpx.Response(302, headers={"Location": cdn_url})
        if str(request.url) == cdn_url:
            return httpx.Response(200, content=blob)
        return httpx.Response(404)

    transport = httpx.MockTransport(handler)
    stt = LocalOnnxStt(
        models_dir=tmp_path / "onnx",
        catalog=catalog,
        http_client_factory=lambda **kw: httpx.AsyncClient(transport=transport, **kw),
    )

    info = stt.download_model("parakeet:v3")
    assert info["installed"] is True
    assert info["size_bytes"] == len(blob)
    assert (Path(info["path"]) / "model.onnx").read_bytes() == blob

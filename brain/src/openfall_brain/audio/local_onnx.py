"""On-device ONNX Speech-to-Text manager with pinned Hugging Face revisions and SHA-256 verification."""

from __future__ import annotations

import argparse
import asyncio
import concurrent.futures
from dataclasses import dataclass
from datetime import datetime, timezone
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import sys
from typing import Any, Callable
import uuid

try:
    import httpx
except ImportError:  # pragma: no cover
    httpx = None  # type: ignore[assignment]

try:
    import numpy as np
except ImportError:  # pragma: no cover
    np = None  # type: ignore[assignment]

try:
    import onnx_asr
except ImportError:  # pragma: no cover
    onnx_asr = None  # type: ignore[assignment]


_COMMIT_RE = re.compile(r"^[0-9a-f]{40}$")
_SAFE_REPO_RE = re.compile(r"^[A-Za-z0-9._-]+/[A-Za-z0-9._-]+$")
_SHA256_RE = re.compile(r"^[0-9a-f]{64}$")


class LocalOnnxError(RuntimeError):
    """Base error for local ONNX STT operations."""


class UnknownModelError(LocalOnnxError, ValueError):
    """Raised when an unsupported ONNX model key is requested."""


class ChecksumVerificationError(LocalOnnxError, ValueError):
    """Raised when a downloaded artifact fails SHA-256 verification."""


class ModelNotInstalledError(LocalOnnxError, FileNotFoundError):
    """Raised when transcription is requested for an uninstalled ONNX model."""


class OnnxRuntimeUnavailableError(LocalOnnxError):
    """Raised when onnx-asr is not installed."""


@dataclass(frozen=True, slots=True)
class ModelArtifact:
    filename: str
    sha256: str
    size_bytes: int

    def to_dict(self) -> dict[str, Any]:
        return {
            "filename": self.filename,
            "sha256": self.sha256,
            "size_bytes": self.size_bytes,
        }


@dataclass(frozen=True, slots=True)
class OnnxModelSpec:
    key: str
    repo_id: str
    revision: str
    onnx_asr_name: str
    languages: tuple[str, ...]
    description: str
    artifacts: tuple[ModelArtifact, ...]

    @property
    def primary_sha256(self) -> str | None:
        return self.artifacts[0].sha256 if self.artifacts else None

    @property
    def total_size_bytes(self) -> int:
        return sum(a.size_bytes for a in self.artifacts)


# Exactly 4 supported models with pinned Hugging Face repo IDs,
# immutable 40-char commit revisions, and verified SHA-256 checksums.
SUPPORTED_MODELS: dict[str, OnnxModelSpec] = {
    "parakeet:v3": OnnxModelSpec(
        key="parakeet:v3",
        repo_id="istupakov/parakeet-tdt-0.6b-v3-onnx",
        revision="12905fe4f1766394867ef901b8ef4673a1f4fe2b",
        onnx_asr_name="nemo-parakeet-tdt-0.6b-v3",
        languages=("en", "multilingual"),
        description="NVIDIA Parakeet TDT 0.6B v3 INT8 ONNX (fast multilingual)",
        artifacts=(
            ModelArtifact(
                filename="encoder-model.int8.onnx",
                sha256="e8d4ad9e39f32d3fa75d7b688bd125fb9e4e471f84ef633254d8407982c80642",
                size_bytes=636_386_400,
            ),
            ModelArtifact(
                filename="decoder_joint-model.int8.onnx",
                sha256="f47653b884df8e3ff8fb8153140398c2e3cbc76ef90d1265e2051041e6822c2c",
                size_bytes=30_045_854,
            ),
            ModelArtifact(
                filename="nemo128.onnx",
                sha256="52a876971ab68a567d3654ae5790234601146ca2808381204e00fdc5b99a3c07",
                size_bytes=138_778,
            ),
            ModelArtifact(
                filename="vocab.txt",
                sha256="d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
                size_bytes=93_939,
            ),
            ModelArtifact(
                filename="config.json",
                sha256="eaab520009b972fb278a2ecdadb80661031aac7d14cda8b23b6a89eefe1ddd1c",
                size_bytes=221,
            ),
        ),
    ),
    "canary:180m-flash": OnnxModelSpec(
        key="canary:180m-flash",
        repo_id="istupakov/canary-180m-flash-onnx",
        revision="a5a8427ca53ed2a2f3e7ef61b7bb5fe9c77b50cb",
        onnx_asr_name="nemo-canary-180m-flash",
        languages=("en", "de", "es", "fr"),
        description="NVIDIA Canary 180M Flash INT8 ONNX (ultra-low latency)",
        artifacts=(
            ModelArtifact(
                filename="encoder-model.int8.onnx",
                sha256="fdac848497bac4066b30d10f13246063e8fcc65407bcc27d1332ec8beff6f579",
                size_bytes=133_449_056,
            ),
            ModelArtifact(
                filename="decoder-model.int8.onnx",
                sha256="ee46ef52e0c998483814808e6fac5e7bb004e1356aadd478b237fb15798fc5bd",
                size_bytes=85_230_868,
            ),
            ModelArtifact(
                filename="vocab.txt",
                sha256="2dae6fc7815f9640645e0c765522b278ee0cef49b482d91f6913e334628d3e77",
                size_bytes=53_555,
            ),
            ModelArtifact(
                filename="config.json",
                sha256="9aaa81c1b2c812b338e9ad4fbe008ce5e8f0dea54adcf7730b5409af0e494734",
                size_bytes=193,
            ),
        ),
    ),
    "whisper:small": OnnxModelSpec(
        key="whisper:small",
        repo_id="onnx-community/whisper-small",
        revision="36050c46d777d46dc4b5f43f6d90574fc38f8732",
        onnx_asr_name="whisper-small",
        languages=("multilingual",),
        description="OpenAI Whisper Small INT8 ONNX (balanced accuracy & footprint)",
        artifacts=(
            ModelArtifact(
                filename="onnx/encoder_model_int8.onnx",
                sha256="2601c9eb2d345c5916d4576d36f663a7c96589740fb2273828c48c3fc2c7db75",
                size_bytes=92_326_127,
            ),
            ModelArtifact(
                filename="onnx/decoder_model_merged_int8.onnx",
                sha256="ec07c3cbb64172c39791e26ee870a65ac22b458c36722bfe2776b3dbf741e0c9",
                size_bytes=156_750_845,
            ),
            ModelArtifact(
                filename="tokenizer.json",
                sha256="27fc476bfe7f17299480be2273fc0608e4d5a99aba2ab5dec5374b4482d1a566",
                size_bytes=2_480_466,
            ),
            ModelArtifact(
                filename="config.json",
                sha256="457854d452f17661e197d74aee12b8e74fb75ba30ebfaa7426d0d61ea1e08a18",
                size_bytes=2_227,
            ),
        ),
    ),
    "whisper:turbo": OnnxModelSpec(
        key="whisper:turbo",
        repo_id="onnx-community/whisper-large-v3-turbo",
        revision="360ebcde2559d60bb474678be3c1de9ef347d01a",
        onnx_asr_name="whisper-large-v3-turbo",
        languages=("multilingual",),
        description="OpenAI Whisper Large v3 Turbo INT8 ONNX (highest accuracy)",
        artifacts=(
            ModelArtifact(
                filename="onnx/encoder_model_int8.onnx",
                sha256="e44c0d5cfcc6ad283011602a738fa28dfa1ad7f7540c9503205479072a9cc1ef",
                size_bytes=644_822_094,
            ),
            ModelArtifact(
                filename="onnx/decoder_model_merged_int8.onnx",
                sha256="61481bd3be3a445d5a4b9070e8f8b2c6cc4fbbbbdc9f0e7ed048a132b8b84e0d",
                size_bytes=439_936_716,
            ),
            ModelArtifact(
                filename="tokenizer.json",
                sha256="6d8cbd7cd0d8d5815e478dac67b85a26bbe77c1f5e0c6d76d1ce2abc0e5f21ca",
                size_bytes=2_480_617,
            ),
            ModelArtifact(
                filename="config.json",
                sha256="35cd83669f75bc2867f3b3a4461850392d5e308cd6ea951c3700539883c28df1",
                size_bytes=1_332,
            ),
        ),
    ),
}


def default_models_dir() -> Path:
    env_dir = os.environ.get("OPENFALL_ONNX_DIR", "").strip()
    if env_dir:
        return Path(env_dir).expanduser()
    return Path.home() / ".openfall" / "models" / "onnx"


def sanitize_model_dir_name(model_key: str) -> str:
    """Convert model key like 'parakeet:v3' into a cross-platform safe directory name."""
    # Windows forbids ':' in path segments; replace ':' with '__'.
    return model_key.replace(":", "__")


def validate_safe_relative_filename(filename: str) -> Path:
    if not filename or filename.startswith("/") or filename.startswith("\\"):
        raise ValueError(f"Unsafe artifact filename: {filename!r}")
    rel = Path(filename)
    if rel.is_absolute() or ".." in rel.parts:
        raise ValueError(f"Path traversal in artifact filename: {filename!r}")
    return rel


def build_pinned_hf_url(repo_id: str, revision: str, filename: str) -> str:
    """Build and validate a pinned Hugging Face commit-revision download URL."""
    if not _SAFE_REPO_RE.match(repo_id) or ".." in repo_id:
        raise ValueError(f"Invalid Hugging Face repo_id: {repo_id!r}")
    if not _COMMIT_RE.match(revision):
        raise ValueError(f"Model revision must be a 40-char immutable commit SHA, got {revision!r}")
    rel = validate_safe_relative_filename(filename)
    clean_file = rel.as_posix()
    url = f"https://huggingface.co/{repo_id}/resolve/{revision}/{clean_file}"
    return url


def validate_pinned_hf_url(url: str, repo_id: str, revision: str, filename: str) -> str:
    expected = build_pinned_hf_url(repo_id, revision, filename)
    if url != expected:
        raise ValueError(f"Pinned URL mismatch: expected {expected!r}, got {url!r}")
    return url


def _pcm16_to_float32(pcm16_bytes: bytes) -> Any:
    if len(pcm16_bytes) % 2 != 0:
        raise ValueError("pcm16_bytes length must be a multiple of 2 bytes")
    if np is not None:
        return np.frombuffer(pcm16_bytes, dtype="<i2").astype(np.float32) / 32768.0
    import array

    arr = array.array("h")
    arr.frombytes(pcm16_bytes)
    if sys.byteorder != "little":
        arr.byteswap()
    return [sample / 32768.0 for sample in arr]


class LocalOnnxStt:
    """Manage pinned ONNX STT models and execute local transcription via onnx-asr."""

    def __init__(
        self,
        models_dir: Path | str | None = None,
        *,
        catalog: dict[str, OnnxModelSpec] | None = None,
        http_client_factory: Callable[..., Any] | None = None,
        onnx_asr_loader: Callable[[OnnxModelSpec, Path], Any] | None = None,
        default_model: str = "parakeet:v3",
    ) -> None:
        self.models_dir = Path(models_dir).expanduser() if models_dir is not None else default_models_dir()
        self.catalog: dict[str, OnnxModelSpec] = dict(catalog or SUPPORTED_MODELS)
        self._http_client_factory = http_client_factory
        self._onnx_asr_loader = onnx_asr_loader
        self.default_model = default_model
        self._loaded_models: dict[str, Any] = {}

    def _get_spec(self, model_key: str) -> OnnxModelSpec:
        spec = self.catalog.get(model_key)
        if spec is None:
            valid = ", ".join(sorted(self.catalog.keys()))
            raise UnknownModelError(f"Unknown ONNX model '{model_key}'. Supported: {valid}")
        return spec

    def model_dir(self, model_key: str) -> Path:
        self._get_spec(model_key)
        # Support legacy POSIX exact directory if it already exists, else Windows-safe name.
        safe_dir = self.models_dir / sanitize_model_dir_name(model_key)
        if safe_dir.exists():
            return safe_dir
        if os.name != "nt":
            legacy_dir = self.models_dir / model_key
            if legacy_dir.exists():
                return legacy_dir
        return safe_dir

    def _manifest_path(self, model_dir: Path) -> Path:
        return model_dir / "manifest.json"

    def is_installed(self, model_key: str) -> bool:
        spec = self._get_spec(model_key)
        target_dir = self.model_dir(model_key)
        manifest_path = self._manifest_path(target_dir)
        if not target_dir.is_dir() or not manifest_path.is_file():
            return False
        try:
            manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            return False
        if manifest.get("model_key") != spec.key or manifest.get("revision") != spec.revision:
            return False
        for artifact in spec.artifacts:
            rel = validate_safe_relative_filename(artifact.filename)
            if not (target_dir / rel).is_file():
                return False
        return True

    def _model_info(self, spec: OnnxModelSpec) -> dict[str, Any]:
        target_dir = self.model_dir(spec.key)
        installed = self.is_installed(spec.key)
        size_bytes: int | None = spec.total_size_bytes if spec.artifacts else None
        sha256: str | None = spec.primary_sha256
        if installed:
            try:
                manifest = json.loads(self._manifest_path(target_dir).read_text(encoding="utf-8"))
                files = manifest.get("files") or []
                if files:
                    size_bytes = sum(int(f.get("size_bytes", 0)) for f in files)
                    sha256 = str(files[0].get("sha256") or sha256)
            except (OSError, json.JSONDecodeError, TypeError, ValueError):
                pass
        return {
            "key": spec.key,
            "model_key": spec.key,
            "repo_id": spec.repo_id,
            "revision": spec.revision,
            "onnx_asr_name": spec.onnx_asr_name,
            "installed": installed,
            "size_bytes": size_bytes,
            "sha256": sha256,
            "path": str(target_dir),
            "languages": list(spec.languages),
            "description": spec.description,
            "files": [a.to_dict() for a in spec.artifacts],
        }

    def list_models(self) -> list[dict[str, Any]]:
        return [self._model_info(spec) for spec in self.catalog.values()]

    def get_model_status(self, model_key: str) -> dict[str, Any]:
        spec = self._get_spec(model_key)
        return self._model_info(spec)

    def _make_async_client(self) -> Any:
        if self._http_client_factory is not None:
            return self._http_client_factory(follow_redirects=True)
        if httpx is None:
            raise LocalOnnxError("httpx is required to download ONNX models")
        return httpx.AsyncClient(follow_redirects=True, timeout=httpx.Timeout(connect=30.0, read=120.0, write=30.0, pool=30.0))

    async def download_model_async(self, model_key: str) -> dict[str, Any]:
        spec = self._get_spec(model_key)
        self.models_dir.mkdir(parents=True, exist_ok=True)
        staging_root = self.models_dir / ".staging"
        staging_root.mkdir(parents=True, exist_ok=True)
        staging_dir = staging_root / f"{sanitize_model_dir_name(spec.key)}.{uuid.uuid4().hex}"
        staging_dir.mkdir(parents=True, exist_ok=True)

        verified_files: list[dict[str, Any]] = []
        try:
            async with self._make_async_client() as client:
                for artifact in spec.artifacts:
                    url = build_pinned_hf_url(spec.repo_id, spec.revision, artifact.filename)
                    validate_pinned_hf_url(url, spec.repo_id, spec.revision, artifact.filename)
                    expected_sha = artifact.sha256.lower()
                    if not _SHA256_RE.match(expected_sha):
                        raise ChecksumVerificationError(f"Invalid expected SHA-256 for {artifact.filename}")

                    rel = validate_safe_relative_filename(artifact.filename)
                    dest_file = staging_dir / rel
                    dest_file.parent.mkdir(parents=True, exist_ok=True)
                    part_file = dest_file.with_name(dest_file.name + ".part")

                    hasher = hashlib.sha256()
                    actual_size = 0
                    async with client.stream("GET", url) as response:
                        response.raise_for_status()
                        with part_file.open("wb") as handle:
                            async for chunk in response.aiter_bytes(65536):
                                if not chunk:
                                    continue
                                hasher.update(chunk)
                                handle.write(chunk)
                                actual_size += len(chunk)

                    actual_sha = hasher.hexdigest().lower()
                    if actual_sha != expected_sha:
                        part_file.unlink(missing_ok=True)
                        raise ChecksumVerificationError(
                            f"SHA-256 verification failed for {spec.key}/{artifact.filename}: "
                            f"expected {expected_sha}, got {actual_sha}"
                        )
                    os.replace(part_file, dest_file)
                    verified_files.append(
                        {
                            "filename": artifact.filename,
                            "sha256": actual_sha,
                            "size_bytes": actual_size,
                            "url": url,
                        }
                    )

            manifest = {
                "model_key": spec.key,
                "repo_id": spec.repo_id,
                "revision": spec.revision,
                "onnx_asr_name": spec.onnx_asr_name,
                "installed_at": datetime.now(timezone.utc).isoformat(),
                "files": verified_files,
            }
            self._manifest_path(staging_dir).write_text(json.dumps(manifest, indent=2), encoding="utf-8")

            target_dir = self.models_dir / sanitize_model_dir_name(spec.key)
            backup_dir: Path | None = None
            if target_dir.exists():
                backup_dir = staging_root / f"backup.{sanitize_model_dir_name(spec.key)}.{uuid.uuid4().hex}"
                os.replace(target_dir, backup_dir)
            try:
                os.replace(staging_dir, target_dir)
            except Exception:
                if backup_dir is not None and backup_dir.exists() and not target_dir.exists():
                    os.replace(backup_dir, target_dir)
                raise
            if backup_dir is not None and backup_dir.exists():
                shutil.rmtree(backup_dir, ignore_errors=True)
        except Exception:
            shutil.rmtree(staging_dir, ignore_errors=True)
            raise

        self._loaded_models.pop(spec.key, None)
        return self._model_info(spec)

    def download_model(self, model_key: str) -> dict[str, Any]:
        """Download, SHA-256 verify, and atomically install an ONNX model."""
        try:
            asyncio.get_running_loop()
        except RuntimeError:
            return asyncio.run(self.download_model_async(model_key))

        with concurrent.futures.ThreadPoolExecutor(max_workers=1) as pool:
            return pool.submit(lambda: asyncio.run(self.download_model_async(model_key))).result()

    def remove_model(self, model_key: str) -> dict[str, Any]:
        spec = self._get_spec(model_key)
        self._loaded_models.pop(spec.key, None)
        for candidate in (
            self.models_dir / sanitize_model_dir_name(spec.key),
            self.models_dir / spec.key if os.name != "nt" else None,
        ):
            if candidate is not None and candidate.exists():
                shutil.rmtree(candidate)
        return self._model_info(spec)

    def _select_model_key(self, model_key: str | None) -> str:
        if model_key is not None:
            self._get_spec(model_key)
            return model_key
        if self.default_model in self.catalog and self.is_installed(self.default_model):
            return self.default_model
        for key in self.catalog:
            if self.is_installed(key):
                return key
        return self.default_model

    def _load_recognizer(self, model_key: str) -> Any:
        if model_key in self._loaded_models:
            return self._loaded_models[model_key]
        spec = self._get_spec(model_key)
        model_path = self.model_dir(model_key)
        if not self.is_installed(model_key):
            raise ModelNotInstalledError(
                f"ONNX model '{model_key}' is not installed at {model_path}. Download it first."
            )

        if self._onnx_asr_loader is not None:
            recognizer = self._onnx_asr_loader(spec, model_path)
        else:
            if onnx_asr is None:
                raise OnnxRuntimeUnavailableError(
                    "onnx-asr is not installed. Install optional dependencies with `pip install openfall-brain[onnx]`."
                )
            try:
                recognizer = onnx_asr.load_model(spec.onnx_asr_name, path=str(model_path))
            except TypeError:
                recognizer = onnx_asr.load_model(spec.onnx_asr_name)
        self._loaded_models[model_key] = recognizer
        return recognizer

    def transcribe_pcm(
        self,
        pcm16_bytes: bytes,
        sample_rate: int = 16000,
        model_key: str | None = None,
    ) -> str:
        if sample_rate <= 0:
            raise ValueError("sample_rate must be positive")
        if not pcm16_bytes:
            return ""
        audio = _pcm16_to_float32(pcm16_bytes)
        selected_key = self._select_model_key(model_key)
        recognizer = self._load_recognizer(selected_key)
        try:
            result = recognizer.recognize(audio, sample_rate=sample_rate)
        except TypeError:
            result = recognizer.recognize(audio)
        if isinstance(result, (list, tuple)):
            return " ".join(str(x).strip() for x in result if str(x).strip()).strip()
        return str(result).strip()


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="openfall onnx", description="Manage Openfall local ONNX STT models")
    parser.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON output")
    parser.add_argument("--models-dir", default=None, help="Override ONNX models root directory")
    sub = parser.add_subparsers(dest="subcommand", required=True)

    p_list = sub.add_parser("list", help="List supported ONNX models and install status")
    p_list.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON output")
    p_list.add_argument("--models-dir", default=None, help="Override ONNX models root directory")

    p_dl = sub.add_parser("download", help="Download and SHA-256 verify an ONNX model")
    p_dl.add_argument("model_key", help="Model key (e.g. parakeet:v3)")
    p_dl.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON output")
    p_dl.add_argument("--models-dir", default=None, help="Override ONNX models root directory")

    p_rm = sub.add_parser("remove", help="Remove an installed ONNX model")
    p_rm.add_argument("model_key", help="Model key (e.g. parakeet:v3)")
    p_rm.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON output")
    p_rm.add_argument("--models-dir", default=None, help="Override ONNX models root directory")

    p_st = sub.add_parser("status", help="Show install status for one or all ONNX models")
    p_st.add_argument("model_key", nargs="?", default=None, help="Optional model key")
    p_st.add_argument("--json", action="store_true", dest="as_json", help="Emit JSON output")
    p_st.add_argument("--models-dir", default=None, help="Override ONNX models root directory")
    return parser


def cli_main(argv: list[str] | None = None) -> int:
    parser = _build_parser()
    try:
        args = parser.parse_args(argv)
    except SystemExit as exc:
        return int(exc.code) if isinstance(exc.code, int) else 2

    as_json = bool(getattr(args, "as_json", False))
    stt = LocalOnnxStt(models_dir=getattr(args, "models_dir", None))

    try:
        if args.subcommand == "list":
            payload: Any = stt.list_models()
        elif args.subcommand == "download":
            payload = stt.download_model(args.model_key)
        elif args.subcommand == "remove":
            payload = stt.remove_model(args.model_key)
        elif args.subcommand == "status":
            payload = stt.get_model_status(args.model_key) if args.model_key else stt.list_models()
        else:  # pragma: no cover
            parser.print_help()
            return 2
    except UnknownModelError as exc:
        if as_json:
            print(json.dumps({"error": "unknown_model", "message": str(exc)}))
        else:
            print(f"Error: {exc}", file=sys.stderr)
        return 2
    except Exception as exc:
        if as_json:
            print(json.dumps({"error": "onnx_error", "message": str(exc)}))
        else:
            print(f"Error: {exc}", file=sys.stderr)
        return 1

    if as_json:
        print(json.dumps(payload))
    else:
        items = payload if isinstance(payload, list) else [payload]
        for item in items:
            state = "installed" if item.get("installed") else "not_installed"
            print(f"{item['key']}\t{state}\t{item['repo_id']}@{item['revision'][:8]}")
    return 0


__all__ = [
    "ChecksumVerificationError",
    "LocalOnnxError",
    "LocalOnnxStt",
    "ModelArtifact",
    "ModelNotInstalledError",
    "OnnxModelSpec",
    "OnnxRuntimeUnavailableError",
    "SUPPORTED_MODELS",
    "UnknownModelError",
    "build_pinned_hf_url",
    "cli_main",
    "default_models_dir",
    "sanitize_model_dir_name",
    "validate_pinned_hf_url",
]

"""Configuration management for Openfall Brain.

Loads non-secret preferences from ``~/.openfall/config.json`` and overrides from
``OPENFALL_*`` environment variables. API keys and session/MCP tokens are read
strictly from ``os.environ`` and are NEVER written to disk.
"""

from __future__ import annotations

import ipaddress
import json
import os
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any
from urllib.parse import urlparse

LOOPBACK_HOSTS: frozenset[str] = frozenset({"127.0.0.1", "::1", "localhost"})

SECRET_ENV_KEYS: tuple[str, ...] = (
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENFALL_SESSION_TOKEN",
    "OPENFALL_MCP_TOKEN",
)

PROVIDER_API_KEY_ENV: dict[str, str] = {
    "openai": "OPENAI_API_KEY",
    "anthropic": "ANTHROPIC_API_KEY",
    "gemini": "GEMINI_API_KEY",
    "openrouter": "OPENROUTER_API_KEY",
}


def is_loopback_host(host: str) -> bool:
    """Return True if *host* is a permitted loopback host."""
    cleaned = host.strip().strip("[]").lower()
    if cleaned in LOOPBACK_HOSTS:
        return True
    try:
        return ipaddress.ip_address(cleaned).is_loopback
    except ValueError:
        return False


def validate_loopback_host(host: str) -> str:
    """Validate that *host* is loopback-only, raising ValueError otherwise."""
    cleaned = host.strip()
    if not is_loopback_host(cleaned):
        raise ValueError(
            f"Non-loopback host {host!r} is forbidden; only 127.0.0.1, ::1, or localhost are allowed."
        )
    return cleaned


def validate_loopback_url(url: str) -> str:
    """Validate that *url* targets HTTP/HTTPS/WS/WSS on a loopback host."""
    parsed = urlparse(url)
    if parsed.scheme not in {"http", "https", "ws", "wss"}:
        raise ValueError(f"Unsupported URL scheme in {url!r}")
    if not parsed.hostname or not is_loopback_host(parsed.hostname):
        raise ValueError(
            f"Non-loopback URL {url!r} is forbidden; host must be 127.0.0.1, ::1, or localhost."
        )
    return url


def default_config_dir() -> Path:
    return Path.home() / ".openfall"


def default_config_path() -> Path:
    return default_config_dir() / "config.json"


def _parse_bool(raw: str | bool | None, default: bool = False) -> bool:
    if isinstance(raw, bool):
        return raw
    if raw is None:
        return default
    return raw.strip().lower() in {"1", "true", "yes", "on"}


@dataclass
class BrainConfig:
    ws_host: str = "127.0.0.1"
    ws_port: int = 8765
    provider: str = "demo"
    model: str = "scripted"
    decide_model: str = "local"
    mode: str = "background"
    perception_scope: str = "fullscreen_pixels"
    stt_backend: str = "streaming"
    tts_enabled: bool = False
    drive_opt_in: bool = False
    whisper_cpp_url: str = "http://127.0.0.1:8080/inference"
    ollama_base_url: str = "http://127.0.0.1:11434/v1"
    lmstudio_base_url: str = "http://127.0.0.1:1234/v1"
    openai_base_url: str = "https://api.openai.com/v1"
    anthropic_base_url: str = "https://api.anthropic.com/v1"
    gemini_base_url: str = "https://generativelanguage.googleapis.com/v1beta"
    openrouter_base_url: str = "https://openrouter.ai/api/v1"
    telemetry_path: str | None = None
    confirm_timeout_sec: int = 30
    max_plan_turns: int = 10
    _session_token_override: str | None = field(default=None, init=False, repr=False, compare=False)
    _extra_ignored: dict[str, Any] = field(default_factory=dict, repr=False, compare=False)

    def __post_init__(self) -> None:
        self.ws_host = validate_loopback_host(self.ws_host)
        if not (0 <= int(self.ws_port) <= 65535):
            raise ValueError(f"Invalid ws_port: {self.ws_port}")
        self.ws_port = int(self.ws_port)
        self.whisper_cpp_url = validate_loopback_url(self.whisper_cpp_url)
        self.ollama_base_url = validate_loopback_url(self.ollama_base_url)
        self.lmstudio_base_url = validate_loopback_url(self.lmstudio_base_url)
        self.max_plan_turns = max(1, int(self.max_plan_turns))

    @property
    def session_token(self) -> str | None:
        if self._session_token_override:
            return self._session_token_override
        token = os.environ.get("OPENFALL_SESSION_TOKEN")
        return token if token else None

    @property
    def mcp_token(self) -> str | None:
        token = os.environ.get("OPENFALL_MCP_TOKEN")
        return token if token else None

    def get_api_key(self, provider: str) -> str | None:
        env_name = PROVIDER_API_KEY_ENV.get(provider.lower())
        if not env_name:
            return None
        val = os.environ.get(env_name, "").strip()
        return val or None

    def to_public_dict(self) -> dict[str, Any]:
        """Serialize only non-secret configuration fields."""
        data = asdict(self)
        data.pop("_extra_ignored", None)
        data.pop("_session_token_override", None)
        for key in list(data.keys()):
            upper = key.upper()
            if "TOKEN" in upper or "SECRET" in upper or "API_KEY" in upper or "PASSWORD" in upper:
                data.pop(key, None)
        return data

    def save_non_secret(self, path: Path | None = None) -> Path:
        target = path or default_config_path()
        target.parent.mkdir(parents=True, exist_ok=True)
        payload = self.to_public_dict()
        target.write_text(json.dumps(payload, indent=2, sort_keys=True) + "\n", encoding="utf-8")
        return target


def load_config(config_path: Path | None = None) -> BrainConfig:
    """Load BrainConfig from disk (non-secret) and OPENFALL_* env vars."""
    path = config_path or default_config_path()
    raw: dict[str, Any] = {}
    if path.is_file():
        try:
            loaded = json.loads(path.read_text(encoding="utf-8"))
            if isinstance(loaded, dict):
                raw = loaded
        except (OSError, json.JSONDecodeError):
            raw = {}

    # Strip any accidental secret fields if someone hand-edited config.json
    allowed_fields = {
        "ws_host",
        "ws_port",
        "provider",
        "model",
        "decide_model",
        "mode",
        "perception_scope",
        "stt_backend",
        "tts_enabled",
        "drive_opt_in",
        "whisper_cpp_url",
        "ollama_base_url",
        "lmstudio_base_url",
        "openai_base_url",
        "anthropic_base_url",
        "gemini_base_url",
        "openrouter_base_url",
        "telemetry_path",
        "confirm_timeout_sec",
        "max_plan_turns",
    }
    kwargs: dict[str, Any] = {k: v for k, v in raw.items() if k in allowed_fields}

    env_map = {
        "OPENFALL_WS_HOST": ("ws_host", str),
        "OPENFALL_WS_PORT": ("ws_port", int),
        "OPENFALL_PROVIDER": ("provider", str),
        "OPENFALL_MODEL": ("model", str),
        "OPENFALL_DECIDE_MODEL": ("decide_model", str),
        "OPENFALL_MODE": ("mode", str),
        "OPENFALL_PERCEPTION_SCOPE": ("perception_scope", str),
        "OPENFALL_STT_BACKEND": ("stt_backend", str),
        "OPENFALL_TTS_ENABLED": ("tts_enabled", _parse_bool),
        "OPENFALL_DRIVE_OPT_IN": ("drive_opt_in", _parse_bool),
        "OPENFALL_WHISPER_CPP_URL": ("whisper_cpp_url", str),
        "OPENFALL_OLLAMA_BASE_URL": ("ollama_base_url", str),
        "OPENFALL_LMSTUDIO_BASE_URL": ("lmstudio_base_url", str),
        "OPENFALL_TELEMETRY_PATH": ("telemetry_path", str),
        "OPENFALL_CONFIRM_TIMEOUT_SEC": ("confirm_timeout_sec", int),
        "OPENFALL_MAX_PLAN_TURNS": ("max_plan_turns", int),
    }
    for env_key, (attr, caster) in env_map.items():
        val = os.environ.get(env_key)
        if val is not None and val != "":
            kwargs[attr] = caster(val)

    return BrainConfig(**kwargs)


_orig_brain_config_init = BrainConfig.__init__


def _brain_config_init(
    self: BrainConfig,
    *args: Any,
    session_token: str | None = None,
    **kwargs: Any,
) -> None:
    _orig_brain_config_init(self, *args, **kwargs)
    self._session_token_override = session_token if session_token else None


BrainConfig.__init__ = _brain_config_init  # type: ignore[method-assign]

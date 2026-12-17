"""Secret redaction utilities for logs, errors, live events, and routines."""

from __future__ import annotations

import os
import re
import threading
from typing import Any, Iterable

_REDACTED = "[REDACTED]"
_LOCK = threading.Lock()
_REGISTERED_SECRETS: set[str] = set()

_SECRET_ENV_NAMES: tuple[str, ...] = (
    "OPENAI_API_KEY",
    "ANTHROPIC_API_KEY",
    "GEMINI_API_KEY",
    "OPENROUTER_API_KEY",
    "OPENFALL_SESSION_TOKEN",
    "OPENFALL_MCP_TOKEN",
)

_TOKEN_PATTERNS: tuple[tuple[re.Pattern[str], str], ...] = (
    # Authorization: Bearer/Basic <token> or standalone Bearer/Basic <token>
    (
        re.compile(r"(?i)\b((?:Bearer|Basic)\s+)[A-Za-z0-9._\-+/=]{6,}"),
        r"\1" + _REDACTED,
    ),
    # Anthropic keys (sk-ant-...)
    (re.compile(r"\bsk-ant-[A-Za-z0-9_-]{8,}"), _REDACTED),
    # OpenRouter keys (sk-or-...)
    (re.compile(r"\bsk-or-[A-Za-z0-9_-]{8,}"), _REDACTED),
    # Google Gemini API keys (AIza...)
    (re.compile(r"\bAIza[0-9A-Za-z_-]{16,}"), _REDACTED),
    # OpenAI keys (sk-proj-..., sk-...)
    (re.compile(r"\bsk-(?:proj-|svcacct-)?[A-Za-z0-9_-]{12,}"), _REDACTED),
    # Env var assignments for Openfall tokens or API keys
    (
        re.compile(
            r"(?i)\b((?:OPENFALL_SESSION_TOKEN|OPENFALL_MCP_TOKEN|OPENAI_API_KEY|ANTHROPIC_API_KEY|GEMINI_API_KEY|OPENROUTER_API_KEY)\s*[=:]\s*)([^\s\"',;}]+|\"[^\"]*\"|'[^']*')"
        ),
        r"\1" + _REDACTED,
    ),
    # JSON fields & Python dict reprs named session_token / mcp_token / api_key / authorization / secret / password
    (
        re.compile(
            r"""(?i)(["'](?:session_token|mcp_token|api_key|authorization|secret|password)["']\s*:\s*)(?:"([^"]+)"|'([^']+)')"""
        ),
        r"\1'" + _REDACTED + "'",
    ),
)


def register_secret(value: str) -> None:
    """Register a runtime secret string so ``scrub_text`` always masks it."""
    if value and len(value) >= 4:
        with _LOCK:
            _REGISTERED_SECRETS.add(value)


def unregister_secret(value: str) -> None:
    with _LOCK:
        _REGISTERED_SECRETS.discard(value)


def clear_registered_secrets() -> None:
    with _LOCK:
        _REGISTERED_SECRETS.clear()


def _collect_literal_secrets(extra_secrets: Iterable[str] | None) -> list[str]:
    secrets: set[str] = set()
    with _LOCK:
        secrets.update(_REGISTERED_SECRETS)
    for env_name in _SECRET_ENV_NAMES:
        val = os.environ.get(env_name, "").strip()
        if len(val) >= 4:
            secrets.add(val)
    if extra_secrets:
        for item in extra_secrets:
            if item and len(item) >= 4:
                secrets.add(item)
    return sorted(secrets, key=len, reverse=True)


def scrub_text(text: str, extra_secrets: Iterable[str] | None = None) -> str:
    """Scrub API keys, bearer tokens, session/MCP tokens, and registered secrets."""
    if not text:
        return text
    out = text
    for literal in _collect_literal_secrets(extra_secrets):
        if literal in out:
            out = out.replace(literal, _REDACTED)
    for pattern, repl in _TOKEN_PATTERNS:
        out = pattern.sub(repl, out)
    return out


_SENSITIVE_KEY_EXACT: frozenset[str] = frozenset(
    {
        "session_token",
        "mcp_token",
        "api_key",
        "token",
        "password",
        "authorization",
        "secret",
        "passcode",
        "private_key",
    }
)
_SENSITIVE_KEY_SUBSTRINGS: tuple[str, ...] = (
    "token",
    "secret",
    "api_key",
    "password",
    "authorization",
)


def _is_sensitive_key(key: Any) -> bool:
    low = str(key).lower()
    if low in _SENSITIVE_KEY_EXACT:
        return True
    return any(sub in low for sub in _SENSITIVE_KEY_SUBSTRINGS)


def scrub_dict(value: Any, extra_secrets: Iterable[str] | None = None) -> Any:
    """Recursively scrub all string keys/values inside JSON-like structures."""
    if isinstance(value, str):
        return scrub_text(value, extra_secrets=extra_secrets)
    if isinstance(value, list):
        return [scrub_dict(item, extra_secrets=extra_secrets) for item in value]
    if isinstance(value, tuple):
        return tuple(scrub_dict(item, extra_secrets=extra_secrets) for item in value)
    if isinstance(value, dict):
        return {
            k: (_REDACTED if _is_sensitive_key(k) else scrub_dict(v, extra_secrets=extra_secrets))
            for k, v in value.items()
        }
    return value

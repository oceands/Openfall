"""~1 ms zero-AI deterministic instant command matcher."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Any

_MODE_ALIASES: dict[str, str] = {
    "dry_run": "dry_run",
    "dry-run": "dry_run",
    "dryrun": "dry_run",
    "dry run": "dry_run",
    "background": "background",
    "bg": "background",
    "drive": "drive",
    "guide": "guide",
}

_KEY_ALIASES: dict[str, str] = {
    "enter": "enter",
    "return": "enter",
    "esc": "esc",
    "escape": "esc",
    "tab": "tab",
    "space": "space",
    "spacebar": "space",
}

_STOP_RE = re.compile(r"^(stop|cancel|abort|halt|emergency\s+stop)$", re.IGNORECASE)
_MODE_RE = re.compile(r"^(?:mode|switch\s+mode(?:\s+to)?)\s+([a-z_\-\s]+)$", re.IGNORECASE)
_CLEAR_GUIDE_RE = re.compile(r"^clear\s+(?:guide|guides|overlay|annotations)$", re.IGNORECASE)
_RUN_ROUTINE_RE = re.compile(r"^run\s+([A-Za-z0-9_.\-]+)$", re.IGNORECASE)
_PRESS_KEY_RE = re.compile(r"^press\s+(enter|return|esc|escape|tab|space|spacebar)$", re.IGNORECASE)
_SCROLL_RE = re.compile(r"^scroll\s+(up|down)(?:\s+(\d+))?$", re.IGNORECASE)


@dataclass(frozen=True)
class InstantMatch:
    kind: str  # "stop" | "set_mode" | "clear_guide" | "run_routine" | "command"
    command: dict[str, Any] | None = None
    mode: str | None = None
    clear_guide: bool = False
    routine_name: str | None = None
    stop_reason: str | None = None
    emergency: bool = False


def match_instant(text: str, current_mode: str = "background") -> InstantMatch | None:
    """Match deterministic local commands with zero AI calls (~1 ms)."""
    del current_mode  # reserved for mode-aware extensions
    cleaned = text.strip().rstrip(".!?").strip()
    if not cleaned:
        return None

    m_stop = _STOP_RE.match(cleaned)
    if m_stop:
        word = m_stop.group(1).lower()
        is_emergency = "emergency" in word
        return InstantMatch(
            kind="stop",
            stop_reason="double_esc" if is_emergency else "user_cancel",
            emergency=is_emergency,
        )

    m_mode = _MODE_RE.match(cleaned)
    if m_mode:
        raw_mode = re.sub(r"\s+", " ", m_mode.group(1).strip().lower())
        canonical = _MODE_ALIASES.get(raw_mode)
        if canonical is not None:
            return InstantMatch(kind="set_mode", mode=canonical)

    if _CLEAR_GUIDE_RE.match(cleaned):
        return InstantMatch(kind="clear_guide", clear_guide=True)

    m_run = _RUN_ROUTINE_RE.match(cleaned)
    if m_run:
        return InstantMatch(kind="run_routine", routine_name=m_run.group(1))

    m_press = _PRESS_KEY_RE.match(cleaned)
    if m_press:
        canonical_key = _KEY_ALIASES[m_press.group(1).lower()]
        return InstantMatch(
            kind="command",
            command={"kind": "key", "key": canonical_key},
        )

    m_scroll = _SCROLL_RE.match(cleaned)
    if m_scroll:
        direction = m_scroll.group(1).lower()
        amount = int(m_scroll.group(2) or "3")
        delta_y = -amount if direction == "up" else amount
        return InstantMatch(
            kind="command",
            command={"kind": "scroll", "delta_y": delta_y},
        )

    return None

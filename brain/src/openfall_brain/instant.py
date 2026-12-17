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
_REPEAT_RE = re.compile(r"^(?:again|repeat|do\s+that\s+again|repeat\s+last)$", re.IGNORECASE)
_TYPE_RE = re.compile(r"^type\s+(.+)$", re.IGNORECASE)
_OPEN_EXPLICIT_APP_RE = re.compile(
    r"^(?:open\s+app|launch|start)\s+([A-Za-z0-9][A-Za-z0-9.+_\-]*(?:\s+[A-Za-z0-9.+_\-]+)?)$",
    re.IGNORECASE,
)
_OPEN_KNOWN_APP_RE = re.compile(
    r"^open\s+(notepad|calc|calculator|paint|cmd|powershell|terminal|iterm|explorer|finder|safari|chrome|firefox|edge|code|vscode|slack|discord|spotify|notes|mail|word|excel|calendar)$",
    re.IGNORECASE,
)
_CLICK_LABEL_RE = re.compile(r"^(?:click|press|tap|select)\s+(?:on\s+)?(.+)$", re.IGNORECASE)
_OPEN_STOPWORDS = frozenset({"my", "the", "a", "an", "this", "that", "our", "your", "some"})


@dataclass(frozen=True)
class InstantMatch:
    kind: str  # "stop" | "set_mode" | "clear_guide" | "run_routine" | "command" | "repeat"
    command: dict[str, Any] | None = None
    mode: str | None = None
    clear_guide: bool = False
    routine_name: str | None = None
    stop_reason: str | None = None
    emergency: bool = False
    target_tag: str | None = None
    target_bounds: dict[str, float] | None = None


def _match_a11y_click(label: str, a11y_elements: list[dict[str, Any]] | None) -> dict[str, Any] | None:
    if not a11y_elements:
        return None
    clean_label = label.strip().strip('"\'').strip().lower()
    if not clean_label or clean_label.startswith("#"):
        return None

    exact: list[dict[str, Any]] = []
    partial: list[dict[str, Any]] = []
    for elem in a11y_elements:
        if not isinstance(elem, dict) or elem.get("is_password"):
            continue
        if not elem.get("tag"):
            continue
        name = str(elem.get("name") or "").strip().lower()
        if not name:
            continue
        if name == clean_label:
            exact.append(elem)
        elif clean_label in name:
            partial.append(elem)

    if len(exact) == 1:
        return exact[0]
    if exact:
        enabled = [e for e in exact if e.get("enabled", True)]
        return enabled[0] if enabled else exact[0]
    if len(partial) == 1:
        return partial[0]
    return None


def match_instant(
    text: str,
    current_mode: str = "background",
    *,
    client_os: str = "windows",
    a11y_elements: list[dict[str, Any]] | None = None,
) -> InstantMatch | None:
    """Match deterministic local commands with zero AI calls (~1 ms)."""
    del current_mode  # reserved for mode-aware extensions
    cleaned = text.strip().rstrip(".!?").strip()
    if not cleaned:
        return None

    low = re.sub(r"\s+", " ", cleaned.lower())
    is_mac = client_os.lower().startswith(("darwin", "mac"))
    mod = "cmd" if is_mac else "ctrl"

    m_stop = _STOP_RE.match(cleaned)
    if m_stop:
        word = m_stop.group(1).lower()
        is_emergency = "emergency" in word
        return InstantMatch(
            kind="stop",
            stop_reason="double_esc" if is_emergency else "user_cancel",
            emergency=is_emergency,
        )

    if _REPEAT_RE.match(cleaned):
        return InstantMatch(kind="repeat")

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

    # Tabs, zoom, navigation, and standard shortcuts (~1 ms)
    shortcut_table: dict[str, list[str]] = {
        "new tab": [mod, "t"],
        "open new tab": [mod, "t"],
        "close tab": [mod, "w"],
        "next tab": ["ctrl", "tab"],
        "previous tab": ["ctrl", "shift", "tab"],
        "prev tab": ["ctrl", "shift", "tab"],
        "reopen tab": [mod, "shift", "t"],
        "reopen closed tab": [mod, "shift", "t"],
        "zoom in": [mod, "="],
        "zoom out": [mod, "-"],
        "reset zoom": [mod, "0"],
        "zoom reset": [mod, "0"],
        "go back": ["cmd", "["] if is_mac else ["alt", "left"],
        "back": ["cmd", "["] if is_mac else ["alt", "left"],
        "go forward": ["cmd", "]"] if is_mac else ["alt", "right"],
        "forward": ["cmd", "]"] if is_mac else ["alt", "right"],
        "refresh": [mod, "r"],
        "reload": [mod, "r"],
        "reload page": [mod, "r"],
        "copy": [mod, "c"],
        "paste": [mod, "v"],
        "undo": [mod, "z"],
        "select all": [mod, "a"],
        "find": [mod, "f"],
        "search page": [mod, "f"],
    }
    if low in shortcut_table:
        return InstantMatch(
            kind="command",
            command={"kind": "hotkey", "keys": shortcut_table[low]},
        )

    m_type = _TYPE_RE.match(cleaned)
    if m_type:
        typed = m_type.group(1).strip()
        if len(typed) >= 2 and typed[0] == typed[-1] and typed[0] in {'"', "'"}:
            typed = typed[1:-1]
        if typed:
            return InstantMatch(
                kind="command",
                command={"kind": "type", "text": typed},
            )

    m_open = _OPEN_EXPLICIT_APP_RE.match(cleaned) or _OPEN_KNOWN_APP_RE.match(cleaned)
    if m_open:
        app_candidate = m_open.group(1).strip()
        first_word = app_candidate.split()[0].lower()
        if first_word not in _OPEN_STOPWORDS and not app_candidate.endswith(("tab", "window")):
            return InstantMatch(
                kind="command",
                command={"kind": "open_app", "app_name": app_candidate},
            )

    m_click = _CLICK_LABEL_RE.match(cleaned)
    if m_click:
        elem = _match_a11y_click(m_click.group(1), a11y_elements)
        if elem is not None:
            tag = str(elem["tag"])
            raw_bounds = elem.get("bounds")
            bounds = (
                {
                    "x": float(raw_bounds["x"]),
                    "y": float(raw_bounds["y"]),
                    "w": float(raw_bounds["w"]),
                    "h": float(raw_bounds["h"]),
                }
                if isinstance(raw_bounds, dict)
                else None
            )
            return InstantMatch(
                kind="command",
                command={"kind": "click", "target_tag": tag},
                target_tag=tag,
                target_bounds=bounds,
            )

    return None

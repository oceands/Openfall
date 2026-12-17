"""Semantic routine proposal builder for completed Private-mode tasks."""

from __future__ import annotations

import re
from typing import Any

from openfall_brain.safety.redact import scrub_text

_COORDINATE_FREE_KINDS = frozenset({"key", "hotkey", "scroll", "open_app", "type", "set_value"})
_ELEMENT_BOUND_KINDS = frozenset({"click", "double_click", "right_click", "invoke", "focus", "set_value", "type"})


def _slug_part(raw: str, fallback: str, max_len: int = 28) -> str:
    tokens = [tok for tok in re.split(r"[^a-z0-9]+", raw.lower()) if tok]
    joined = "_".join(tokens[:4])[:max_len].strip("_")
    return joined or fallback


def build_semantic_step(
    command: dict[str, Any],
    *,
    a11y_elements: list[dict[str, Any]] | None = None,
    target_tag: str | None = None,
) -> dict[str, Any] | None:
    """Convert a dispatched command into a coordinate-free semantic routine step, if eligible."""
    kind = str(command.get("kind") or "").strip().lower()
    if not kind or kind in {"say", "done", "abort", "wait", "shell"}:
        return None

    matched_elem: dict[str, Any] | None = None
    resolved_tag = target_tag or command.get("target_tag")
    if resolved_tag and a11y_elements:
        for elem in a11y_elements:
            if elem.get("tag") == resolved_tag:
                if elem.get("is_password"):
                    return None
                matched_elem = elem
                break

    if command.get("x") is not None or command.get("y") is not None:
        if matched_elem is None:
            return None

    step: dict[str, Any] = {"kind": kind}
    if matched_elem is not None:
        target: dict[str, Any] = {
            "role": str(matched_elem.get("role") or ""),
            "name": scrub_text(str(matched_elem.get("name") or "")),
            "patterns": list(matched_elem.get("patterns") or []),
        }
        if not target["role"] and not target["name"]:
            return None
        step["target"] = target
    elif kind not in _COORDINATE_FREE_KINDS:
        return None

    if kind in {"type", "set_value"} and command.get("text") is not None:
        step["text"] = scrub_text(str(command["text"]))
    elif kind == "key" and command.get("key") is not None:
        step["key"] = str(command["key"])
    elif kind == "hotkey" and command.get("keys"):
        step["keys"] = [str(k) for k in command["keys"]]
    elif kind == "scroll":
        if command.get("delta_y") is not None:
            step["delta_y"] = int(command["delta_y"])
        if command.get("delta_x") is not None:
            step["delta_x"] = int(command["delta_x"])
    elif kind == "open_app" and command.get("app_name") is not None:
        step["app_name"] = scrub_text(str(command["app_name"]))
    elif kind not in _ELEMENT_BOUND_KINDS and kind not in _COORDINATE_FREE_KINDS:
        return None

    return step


def propose_semantic_routine(
    goal: str,
    app_name: str,
    executed_steps: list[dict[str, Any]],
) -> dict[str, Any] | None:
    """Propose a coordinate-free saved routine when a Private-mode task runs >= 2 semantic steps."""
    clean_goal = scrub_text(goal.strip())
    clean_app = scrub_text(app_name.strip())
    if not clean_goal or len(executed_steps) < 2:
        return None

    name = f"auto_{_slug_part(clean_app, 'app', 16)}_{_slug_part(clean_goal, 'task', 24)}"
    description = f"Suggested from Private-mode task ({clean_app or 'desktop'}): {clean_goal[:140]}"
    return {
        "name": name,
        "description": description,
        "app_key": clean_app.lower() if clean_app else None,
        "steps": executed_steps,
    }

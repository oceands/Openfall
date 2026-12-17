"""Line-by-line DSL parser converting streaming planner lines into typed actions/guides."""

from __future__ import annotations

import re
import shlex
import uuid
from dataclasses import dataclass
from typing import Any

_TAG_RE = re.compile(r"^#\d+$")
_FENCE_RE = re.compile(r"^```")


@dataclass(frozen=True)
class ParsedCommand:
    command: dict[str, Any]
    target_tag: str | None = None
    target_bounds: dict[str, float] | None = None
    narration: str | None = None


@dataclass(frozen=True)
class ParsedGuide:
    annotation: dict[str, Any]
    target_tag: str | None = None


ParsedItem = ParsedCommand | ParsedGuide


def _element_tag(elem: Any) -> str | None:
    if isinstance(elem, dict):
        return elem.get("tag")
    return getattr(elem, "tag", None)


def _element_bounds(elem: Any) -> dict[str, float] | None:
    bounds = elem.get("bounds") if isinstance(elem, dict) else getattr(elem, "bounds", None)
    if isinstance(bounds, dict) and {"x", "y", "w", "h"}.issubset(bounds):
        return {
            "x": float(bounds["x"]),
            "y": float(bounds["y"]),
            "w": float(bounds["w"]),
            "h": float(bounds["h"]),
        }
    return None


def resolve_target_bounds(
    target_tag: str | None,
    a11y_elements: list[Any] | None,
) -> dict[str, float] | None:
    """Resolve logical desktop bounds from the latest ``a11y_tree`` matching *target_tag*."""
    if not target_tag or not a11y_elements:
        return None
    for elem in a11y_elements:
        if _element_tag(elem) == target_tag:
            return _element_bounds(elem)
    return None


def _split_tokens(rest: str) -> list[str]:
    try:
        return shlex.split(rest, posix=True)
    except ValueError:
        return rest.split()


def _parse_float(tok: str) -> float | None:
    try:
        return float(tok)
    except ValueError:
        return None


def _parse_int(tok: str) -> int | None:
    try:
        return int(float(tok))
    except ValueError:
        return None


def _bounds_center(bounds: dict[str, float]) -> dict[str, float]:
    return {
        "x": round(bounds["x"] + bounds["w"] / 2.0, 2),
        "y": round(bounds["y"] + bounds["h"] / 2.0, 2),
    }


def parse_plan_line(
    line: str,
    a11y_elements: list[Any] | None = None,
) -> ParsedItem | None:
    """Parse a single DSL line into a ``ParsedCommand`` or ``ParsedGuide``.

    Returns ``None`` for blank lines, markdown fences, or unparseable comments.
    """
    raw = line.strip()
    if not raw or _FENCE_RE.match(raw):
        return None
    if raw.startswith("//") or (raw.startswith("#") and not _TAG_RE.match(raw.split()[0])):
        return None

    parts = raw.split(None, 1)
    verb = parts[0].upper()
    rest = parts[1].strip() if len(parts) > 1 else ""
    tokens = _split_tokens(rest) if rest else []

    if verb in {"CLICK", "DOUBLE_CLICK", "RIGHT_CLICK"}:
        kind = verb.lower()
        if not tokens:
            return None
        if _TAG_RE.match(tokens[0]):
            tag = tokens[0]
            bounds = resolve_target_bounds(tag, a11y_elements)
            return ParsedCommand(
                command={"kind": kind, "target_tag": tag},
                target_tag=tag,
                target_bounds=bounds,
            )
        if len(tokens) >= 2:
            x = _parse_float(tokens[0])
            y = _parse_float(tokens[1])
            if x is not None and y is not None:
                return ParsedCommand(command={"kind": kind, "x": x, "y": y})
        return None

    if verb == "INVOKE":
        if not tokens or not _TAG_RE.match(tokens[0]):
            return None
        tag = tokens[0]
        return ParsedCommand(
            command={"kind": "invoke", "target_tag": tag},
            target_tag=tag,
            target_bounds=resolve_target_bounds(tag, a11y_elements),
        )

    if verb in {"TYPE", "SET_VALUE"}:
        kind = verb.lower()
        if not tokens:
            return None
        if _TAG_RE.match(tokens[0]):
            tag = tokens[0]
            text = " ".join(tokens[1:]) if len(tokens) > 1 else ""
            return ParsedCommand(
                command={"kind": kind, "target_tag": tag, "text": text},
                target_tag=tag,
                target_bounds=resolve_target_bounds(tag, a11y_elements),
            )
        if verb == "TYPE":
            text = " ".join(tokens)
            return ParsedCommand(command={"kind": "type", "text": text})
        return None

    if verb == "KEY":
        if not tokens:
            return None
        return ParsedCommand(command={"kind": "key", "key": tokens[0].lower()})

    if verb == "HOTKEY":
        if not tokens:
            return None
        raw_combo = tokens[0]
        keys = [k.strip().lower() for k in raw_combo.split("+") if k.strip()]
        if not keys:
            keys = [t.lower() for t in tokens if t]
        if not keys:
            return None
        return ParsedCommand(command={"kind": "hotkey", "keys": keys})

    if verb == "SCROLL":
        if not tokens:
            return None
        tok0 = tokens[0].lower()
        if tok0 in {"up", "down"}:
            amount = _parse_int(tokens[1]) if len(tokens) > 1 else 3
            amount = abs(amount if amount is not None else 3)
            delta_y = -amount if tok0 == "up" else amount
            return ParsedCommand(command={"kind": "scroll", "delta_y": delta_y})
        val = _parse_int(tokens[0])
        if val is not None:
            return ParsedCommand(command={"kind": "scroll", "delta_y": val})
        return None

    if verb == "FOCUS":
        if not tokens:
            return None
        return ParsedCommand(command={"kind": "focus", "app_name": " ".join(tokens)})

    if verb == "SHELL":
        if not rest:
            return None
        cmd_str = tokens[0] if len(tokens) == 1 else rest
        if (cmd_str.startswith('"') and cmd_str.endswith('"')) or (
            cmd_str.startswith("'") and cmd_str.endswith("'")
        ):
            cmd_str = cmd_str[1:-1]
        return ParsedCommand(command={"kind": "shell", "command": cmd_str})

    if verb == "OPEN_APP":
        if not tokens:
            return None
        return ParsedCommand(command={"kind": "open_app", "app_name": " ".join(tokens)})

    if verb == "WAIT":
        ms = _parse_int(tokens[0]) if tokens else 500
        return ParsedCommand(command={"kind": "wait", "ms": max(0, ms if ms is not None else 500)})

    if verb == "SAY":
        text = " ".join(tokens) if tokens else ""
        return ParsedCommand(command={"kind": "say", "text": text}, narration=text)

    if verb == "DONE":
        text = " ".join(tokens) if tokens else "Done"
        return ParsedCommand(command={"kind": "done", "text": text}, narration=text)

    if verb == "ABORT":
        text = " ".join(tokens) if tokens else "Aborted"
        return ParsedCommand(command={"kind": "abort", "text": text}, narration=text)

    if verb == "GUIDE_ARROW":
        if not tokens:
            return None
        ann_id = f"guide_{uuid.uuid4().hex[:8]}"
        if _TAG_RE.match(tokens[0]):
            tag = tokens[0]
            label = " ".join(tokens[1:]) if len(tokens) > 1 else ""
            bounds = resolve_target_bounds(tag, a11y_elements)
            ann: dict[str, Any] = {
                "id": ann_id,
                "kind": "arrow",
                "target_tag": tag,
            }
            if label:
                ann["text"] = label
            if bounds is not None:
                to_pt = _bounds_center(bounds)
                ann["to"] = to_pt
                ann["from"] = {
                    "x": max(0.0, round(to_pt["x"] - 80.0, 2)),
                    "y": max(0.0, round(to_pt["y"] - 60.0, 2)),
                }
                ann["bounds"] = bounds
            return ParsedGuide(annotation=ann, target_tag=tag)
        if len(tokens) >= 4:
            x1 = _parse_float(tokens[0])
            y1 = _parse_float(tokens[1])
            x2 = _parse_float(tokens[2])
            y2 = _parse_float(tokens[3])
            if None not in (x1, y1, x2, y2):
                ann = {
                    "id": ann_id,
                    "kind": "arrow",
                    "from": {"x": x1, "y": y1},
                    "to": {"x": x2, "y": y2},
                }
                if len(tokens) > 4:
                    ann["text"] = " ".join(tokens[4:])
                return ParsedGuide(annotation=ann)
        return None

    if verb in {"GUIDE_CIRCLE", "GUIDE_HIGHLIGHT"}:
        kind = "circle" if verb == "GUIDE_CIRCLE" else "highlight"
        if not tokens:
            return None
        ann_id = f"guide_{uuid.uuid4().hex[:8]}"
        if _TAG_RE.match(tokens[0]):
            tag = tokens[0]
            label = " ".join(tokens[1:]) if len(tokens) > 1 else ""
            bounds = resolve_target_bounds(tag, a11y_elements)
            ann = {
                "id": ann_id,
                "kind": kind,
                "target_tag": tag,
            }
            if bounds is not None:
                ann["bounds"] = bounds
            if label:
                ann["text"] = label
            return ParsedGuide(annotation=ann, target_tag=tag)
        if len(tokens) >= 4:
            nums = [_parse_float(t) for t in tokens[:4]]
            if all(n is not None for n in nums):
                ann = {
                    "id": ann_id,
                    "kind": kind,
                    "bounds": {
                        "x": nums[0],
                        "y": nums[1],
                        "w": max(0.0, nums[2] or 0.0),
                        "h": max(0.0, nums[3] or 0.0),
                    },
                }
                if len(tokens) > 4:
                    ann["text"] = " ".join(tokens[4:])
                return ParsedGuide(annotation=ann)
        return None

    if verb == "GUIDE_CARD":
        if not tokens:
            return None
        ann_id = f"guide_{uuid.uuid4().hex[:8]}"
        tag: str | None = None
        if _TAG_RE.match(tokens[0]) and len(tokens) > 1:
            tag = tokens[0]
            text = " ".join(tokens[1:])
        else:
            text = " ".join(tokens)
        ann: dict[str, Any] = {
            "id": ann_id,
            "kind": "answer_card",
            "text": text,
        }
        if tag:
            ann["target_tag"] = tag
            bounds = resolve_target_bounds(tag, a11y_elements)
            if bounds is not None:
                ann["bounds"] = bounds
        return ParsedGuide(annotation=ann, target_tag=tag)

    return None

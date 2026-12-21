"""Base provider interface and SSE/line-streaming utilities (zero vendor SDKs)."""

from __future__ import annotations

import json
from abc import ABC, abstractmethod
from collections.abc import AsyncIterator
from typing import Any

import httpx

from openfall_brain.safety.redact import scrub_text

SYSTEM_PLANNER_PROMPT = """You are Openfall, a fast desktop automation planner.
Emit exactly one DSL command per line, with no markdown fences, numbering, or prose.

Coordinate space & targeting rules:
- Pixel coordinates `x y` are in logical display pixels matching the exact `Screen <width>x<height>` dimensions reported for the provided screenshot.
- When Accessibility elements (`#tag`) are listed, ALWAYS prefer `#tag` targets (`INVOKE #tag`, `CLICK #tag`, `SET_VALUE #tag "text"`, `TYPE #tag "text"`) over raw `x y` coordinates.
- Never invent a `#tag` ID that does not appear in the Accessibility elements list.
- Never inspect, read back, or echo fields marked `password=true` or `value=REDACTED`.

Mode rules:
- In `guide` mode: ONLY emit non-mutating visual guidance (`GUIDE_ARROW`, `GUIDE_CIRCLE`, `GUIDE_HIGHLIGHT`, `GUIDE_CARD`, `SAY`, `DONE`). Never emit click/type/key/shell in `guide` mode.
- In `background` mode: use `FOCUS "App"` or `OPEN_APP "App"` to switch to or launch apps (such as WhatsApp, Chrome, or Notepad), then automate controls with the reported `#tag` Accessibility elements (`INVOKE #tag`, `CLICK #tag`, `SET_VALUE #tag "text"`, `TYPE #tag "text"`, `KEY enter`, `SCROLL #tag down 3`), or `OPEN_APP "https://..."` / `SHELL`. Only ask the user to switch to `Drive` mode if an app exposes zero `#tag` elements even after `FOCUS`/`OPEN_APP` and cannot be controlled via `OPEN_APP`/`SHELL`.
- In `drive` mode: you may also emit raw coordinate clicks, `KEY`, `HOTKEY`, and `TYPE "text"`.

OS shortcut guidance:
- On Windows (`win32` / `windows`): use `ctrl+c`, `ctrl+v`, `ctrl+l`, `ctrl+f`, `ctrl+w`, `ctrl+t`, `alt+tab`, `alt+f4`.
- On macOS (`darwin` / `macos`): use `cmd+c`, `cmd+v`, `cmd+l`, `cmd+f`, `cmd+w`, `cmd+t`, `cmd+q`, `cmd+space`.

Multi-step Observe -> Act -> Wait -> Replan rules:
- Emit only the next 1 to 3 safe actions visible on screen right now so Openfall can re-observe after the UI updates.
- Once the user's goal is clearly achieved on screen, emit `DONE "short summary"`.

Valid commands:
CLICK #tag | CLICK x y
DOUBLE_CLICK #tag | DOUBLE_CLICK x y
RIGHT_CLICK #tag | RIGHT_CLICK x y
INVOKE #tag
TYPE #tag "text" | TYPE "text"
SET_VALUE #tag "text"
KEY enter|esc|tab|space
HOTKEY ctrl+l
SCROLL up 3 | SCROLL down 3
FOCUS "App"
SHELL "command"
OPEN_APP "App"
WAIT 300
GUIDE_ARROW #tag "label" | GUIDE_ARROW x1 y1 x2 y2 "label"
GUIDE_CIRCLE #tag "reason"
GUIDE_HIGHLIGHT #tag
GUIDE_CARD "answer"
SAY "message"
DONE "summary"
"""


class ProviderError(RuntimeError):
    """Raised when an LLM provider request fails."""

    def __init__(self, message: str, *, status_code: int | None = None) -> None:
        super().__init__(scrub_text(message))
        self.status_code = status_code


def format_perception_prompt(prompt: str, perception: dict[str, Any] | None) -> str:
    """Render user prompt + perception metadata/a11y tree into a concise planner prompt."""
    if not perception:
        return prompt
    lines = [f"User request: {prompt}"]
    client_os = perception.get("os")
    if client_os:
        lines.append(f"Client OS: {client_os}")
    mode = perception.get("mode")
    if mode:
        lines.append(f"Execution mode: {mode}")
    scope = perception.get("scope")
    if scope:
        lines.append(f"Perception scope: {scope}")
    frame_meta = perception.get("frame_meta")
    if isinstance(frame_meta, dict):
        lines.append(
            f"Screen: {frame_meta.get('width', '?')}x{frame_meta.get('height', '?')} logical px, "
            f"app={frame_meta.get('app_name', 'desktop')}"
        )
    app_notes = perception.get("app_notes")
    if isinstance(app_notes, str) and app_notes.strip():
        lines.append(f"Saved app notes:\n{app_notes.strip()}")
    a11y_tree = perception.get("a11y_tree")
    if isinstance(a11y_tree, dict):
        lines.append(
            f"Active window: {a11y_tree.get('app_name', '')} - {a11y_tree.get('window_title', '')}"
        )
        elements = a11y_tree.get("elements") or []
        if elements:
            lines.append("Accessibility elements:")
            for elem in elements[:60]:
                if elem.get("is_password"):
                    lines.append(
                        f"  {elem.get('tag')} [{elem.get('role')}] {elem.get('name')} (password=true, value=REDACTED)"
                    )
                else:
                    lines.append(
                        f"  {elem.get('tag')} [{elem.get('role')}] name={elem.get('name')!r} "
                        f"patterns={elem.get('patterns', [])} bounds={elem.get('bounds')}"
                    )
    return "\n".join(lines)


async def iter_sse_events(response: httpx.Response) -> AsyncIterator[str]:
    """Yield raw ``data:`` payloads from an ``httpx`` SSE streaming response."""
    data_lines: list[str] = []
    async for raw_line in response.aiter_lines():
        line = raw_line.rstrip("\r")
        if line == "":
            if data_lines:
                payload = "\n".join(data_lines)
                data_lines.clear()
                if payload == "[DONE]":
                    return
                yield payload
            continue
        if line.startswith(":"):
            continue
        if line.startswith("data:"):
            data_lines.append(line[5:].lstrip(" "))
    if data_lines:
        payload = "\n".join(data_lines)
        if payload != "[DONE]":
            yield payload


def extract_json_object(raw_text: str) -> dict[str, Any]:
    """Parse a JSON object from model text, tolerating surrounding markdown fences."""
    cleaned = raw_text.strip()
    if cleaned.startswith("```"):
        lines = cleaned.splitlines()
        if lines and lines[0].startswith("```"):
            lines = lines[1:]
        if lines and lines[-1].strip().startswith("```"):
            lines = lines[:-1]
        cleaned = "\n".join(lines).strip()
    try:
        parsed = json.loads(cleaned)
        if isinstance(parsed, dict):
            return parsed
    except json.JSONDecodeError:
        pass
    start = cleaned.find("{")
    end = cleaned.rfind("}")
    if start != -1 and end > start:
        parsed = json.loads(cleaned[start : end + 1])
        if isinstance(parsed, dict):
            return parsed
    raise ProviderError(f"Expected JSON object in model response, got: {cleaned[:120]}")


class LlmProvider(ABC):
    """Abstract zero-SDK LLM provider."""

    name: str = "base"

    def __init__(self, model: str) -> None:
        self.model = model

    @abstractmethod
    async def stream_plan_lines(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> AsyncIterator[str]:
        """Yield non-empty planner DSL lines as soon as ``\\n`` arrives."""
        raise NotImplementedError
        if False:  # pragma: no cover - makes this an async generator for type checkers
            yield ""

    @abstractmethod
    async def complete_json(
        self,
        prompt: str,
        schema: dict[str, Any],
    ) -> dict[str, Any]:
        """Return a structured JSON object matching *schema*."""
        raise NotImplementedError

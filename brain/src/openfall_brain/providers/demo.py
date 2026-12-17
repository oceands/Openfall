"""Offline deterministic ``demo:scripted`` provider for zero-network demos and benchmarks."""

from __future__ import annotations

import asyncio
from collections.abc import AsyncIterator
from typing import Any

from openfall_brain.providers.base import LlmProvider


class DemoScriptedProvider(LlmProvider):
    """Deterministic offline provider (``demo:scripted``)."""

    name = "demo"

    def __init__(self, model: str = "scripted", line_delay_sec: float = 0.0) -> None:
        super().__init__(model=model)
        self.line_delay_sec = line_delay_sec

    @staticmethod
    def _has_a11y_elements(perception: dict[str, Any] | None) -> bool:
        tree = (perception or {}).get("a11y_tree") or {}
        elements = tree.get("elements") or []
        return any(not elem.get("is_password") and elem.get("tag") for elem in elements)

    @staticmethod
    def _first_tag(perception: dict[str, Any] | None) -> str:
        tree = (perception or {}).get("a11y_tree") or {}
        elements = tree.get("elements") or []
        for elem in elements:
            if not elem.get("is_password") and elem.get("tag"):
                return str(elem["tag"])
        return "#1"

    def _plan_for(self, prompt: str, perception: dict[str, Any] | None) -> list[str]:
        low = prompt.lower().strip()
        mode = str((perception or {}).get("mode", "background")).lower()
        has_a11y = self._has_a11y_elements(perception)
        tag = self._first_tag(perception)

        if mode == "guide" or any(k in low for k in ("guide", "show me", "where is", "explain")):
            if has_a11y:
                return [
                    f'GUIDE_ARROW {tag} "Start here"',
                    f'GUIDE_CIRCLE {tag} "Target control"',
                    f"GUIDE_HIGHLIGHT {tag}",
                    'GUIDE_CARD "Follow the highlighted control to complete this step."',
                    'DONE "Guide annotations ready"',
                ]
            return [
                'GUIDE_ARROW 520 260 660 350 "Start here"',
                'GUIDE_CIRCLE 560 320 200 64 "Target control"',
                "GUIDE_HIGHLIGHT 560 320 200 64",
                'GUIDE_CARD "Follow the highlighted control to complete this step."',
                'DONE "Guide annotations ready"',
            ]

        target_ref = tag if has_a11y else "660 350"
        action_line = f"INVOKE {tag}" if has_a11y else "CLICK 660 350"

        if any(k in low for k in ("send email", "email", "mail")):
            return [
                'SAY "Preparing to send email"',
                f"INVOKE {tag}" if has_a11y else f"CLICK {target_ref}",
                'DONE "Email step queued"',
            ]

        if any(k in low for k in ("delete", "remove file", "trash")):
            return [
                'SAY "Preparing deletion step"',
                f"CLICK {target_ref}",
                'DONE "Delete action queued"',
            ]

        if "pay" in low or "purchase" in low or "checkout" in low:
            return [
                'SAY "Preparing payment confirmation"',
                f"CLICK {target_ref}",
                'DONE "Payment step queued"',
            ]

        if low.startswith("open "):
            target_app = low[5:].strip().strip('"\'')
            if target_app in {"notepad", "calc", "calculator", "paint", "cmd", "powershell", "explorer"}:
                return [
                    f'SAY "Opening {target_app}"',
                    f'OPEN_APP "{target_app}"',
                    f'DONE "Opened {target_app}"',
                ]

        if "type " in low:
            text_arg = prompt.split(" ", 1)[1] if " " in prompt else "hello"
            if has_a11y:
                return [
                    f'TYPE {tag} "{text_arg}"',
                    'DONE "Typed requested text"',
                ]
            return [
                f'SAY "Demo preview: typing {text_arg[:32]}"',
                f'TYPE "{text_arg}"',
                'DONE "Typed requested text"',
            ]

        if has_a11y:
            return [
                f'SAY "Executing scripted demo step for {prompt[:40]}"',
                action_line,
                'DONE "Completed offline demo plan"',
            ]
        return [
            f'SAY "Demo preview: {prompt[:40]}"',
            action_line,
            'DONE "Completed offline demo plan"',
        ]

    async def stream_plan_lines(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> AsyncIterator[str]:
        for line in self._plan_for(prompt, perception):
            if self.line_delay_sec > 0:
                await asyncio.sleep(self.line_delay_sec)
            yield line

    async def complete_json(
        self,
        prompt: str,
        schema: dict[str, Any],
    ) -> dict[str, Any]:
        del schema
        low = prompt.lower()
        if any(w in low for w in ("stop", "cancel", "abort")):
            return {
                "route": "instant",
                "confidence": 0.99,
                "rationale": "Deterministic stop command",
                "routine_name": None,
                "suggested_mode": None,
            }
        if any(w in low for w in ("guide", "explain", "show me", "where is")):
            return {
                "route": "guide",
                "confidence": 0.92,
                "rationale": "User asked for visual explanation/guidance",
                "routine_name": None,
                "suggested_mode": "guide",
            }
        return {
            "route": "plan",
            "confidence": 0.9,
            "rationale": "Standard desktop automation plan",
            "routine_name": None,
            "suggested_mode": None,
        }

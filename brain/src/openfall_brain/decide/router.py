"""Fast Decision Model routing (`openai`, `structured:<provider>`, and offline `local`)."""

from __future__ import annotations

import re
from dataclasses import dataclass
from typing import Any

import httpx

from openfall_brain.config import BrainConfig
from openfall_brain.instant import match_instant
from openfall_brain.providers.base import LlmProvider, ProviderError
from openfall_brain.providers.registry import create_provider

DECIDE_JSON_SCHEMA: dict[str, Any] = {
    "type": "object",
    "additionalProperties": False,
    "required": ["route", "confidence", "rationale"],
    "properties": {
        "route": {
            "type": "string",
            "enum": ["instant", "plan", "guide", "routine", "clarify"],
        },
        "confidence": {"type": "number", "minimum": 0.0, "maximum": 1.0},
        "rationale": {"type": "string"},
        "routine_name": {"type": ["string", "null"]},
        "suggested_mode": {
            "type": ["string", "null"],
            "enum": ["dry_run", "background", "drive", "guide", None],
        },
    },
}

CHECK_DONE_SCHEMA: dict[str, Any] = {
    "type": "object",
    "additionalProperties": False,
    "required": ["verdict", "confidence", "rationale"],
    "properties": {
        "verdict": {"type": "boolean"},
        "confidence": {"type": "number", "minimum": 0.0, "maximum": 1.0},
        "rationale": {"type": "string"},
    },
}

CHECK_STALE_SCHEMA: dict[str, Any] = {
    "type": "object",
    "additionalProperties": False,
    "required": ["verdict", "confidence", "rationale"],
    "properties": {
        "verdict": {"type": "boolean"},
        "confidence": {"type": "number", "minimum": 0.0, "maximum": 1.0},
        "rationale": {"type": "string"},
    },
}

CHECK_RISKY_PIXEL_SCHEMA: dict[str, Any] = {
    "type": "object",
    "additionalProperties": False,
    "required": ["verdict", "confidence", "rationale"],
    "properties": {
        "verdict": {"type": "boolean"},
        "confidence": {"type": "number", "minimum": 0.0, "maximum": 1.0},
        "rationale": {"type": "string"},
        "risk_category": {
            "type": ["string", "null"],
            "enum": [
                "messaging",
                "email",
                "delete",
                "payment",
                "credentials",
                "destructive",
                "live_tool",
                None,
            ],
        },
    },
}

_VALID_RISK_CATEGORIES = {
    "messaging",
    "email",
    "delete",
    "payment",
    "credentials",
    "destructive",
    "live_tool",
}

_GUIDE_HINT_RE = re.compile(
    r"\b(?:guide|show\s+me|where\s+is|point\s+to|highlight|explain|how\s+do\s+i)\b",
    re.IGNORECASE,
)

_RISKY_KEYWORDS: tuple[tuple[str, str], ...] = (
    ("delete", "delete"),
    ("remove", "destructive"),
    ("erase", "destructive"),
    ("format", "destructive"),
    ("shutdown", "destructive"),
    ("wipe", "destructive"),
    ("uninstall", "destructive"),
    ("pay", "payment"),
    ("purchase", "payment"),
    ("checkout", "payment"),
    ("buy now", "payment"),
    ("place order", "payment"),
    ("transfer", "payment"),
    ("send email", "email"),
    ("send message", "messaging"),
    ("publish", "destructive"),
    ("submit order", "payment"),
)


@dataclass(frozen=True)
class CheckResult:
    verdict: bool
    confidence: float
    rationale: str
    risk_category: str | None = None


@dataclass(frozen=True)
class DecideResult:
    route: str  # "instant" | "plan" | "guide" | "routine" | "clarify"
    confidence: float
    rationale: str
    routine_name: str | None = None
    suggested_mode: str | None = None


class DecideRouter:
    """Routes user utterances via instant rules, fast Decision LLM, or offline heuristics."""

    def __init__(
        self,
        *,
        decide_model: str = "local",
        config: BrainConfig | None = None,
        provider_override: LlmProvider | None = None,
        http_client: httpx.AsyncClient | None = None,
        openai_decide_model_name: str = "gpt-4o-mini",
    ) -> None:
        self.decide_model = (decide_model or "local").strip()
        self.config = config or BrainConfig()
        self._provider_override = provider_override
        self._http_client = http_client
        self.openai_decide_model_name = openai_decide_model_name

    def _local_heuristic(self, text: str, current_mode: str) -> DecideResult:
        cleaned = text.strip()
        if not cleaned:
            return DecideResult(
                route="clarify",
                confidence=0.2,
                rationale="Empty request",
            )
        instant = match_instant(cleaned, current_mode=current_mode)
        if instant is not None:
            if instant.kind == "run_routine":
                return DecideResult(
                    route="routine",
                    confidence=1.0,
                    rationale="Matched instant routine invocation",
                    routine_name=instant.routine_name,
                )
            return DecideResult(
                route="instant",
                confidence=1.0,
                rationale=f"Matched deterministic instant command ({instant.kind})",
                suggested_mode=instant.mode,
            )

        if current_mode == "guide" or _GUIDE_HINT_RE.search(cleaned):
            return DecideResult(
                route="guide",
                confidence=0.88,
                rationale="Request asks for visual guidance or active mode is guide",
                suggested_mode="guide" if _GUIDE_HINT_RE.search(cleaned) else None,
            )

        return DecideResult(
            route="plan",
            confidence=0.85,
            rationale="Defaulting to streaming desktop action planner",
        )

    def _resolve_provider(self) -> LlmProvider | None:
        if self._provider_override is not None:
            return self._provider_override
        spec = self.decide_model.lower()
        if spec == "local":
            return None
        if spec == "openai":
            return create_provider(
                "openai",
                self.openai_decide_model_name,
                config=self.config,
                client=self._http_client,
            )
        if spec.startswith("structured:"):
            target = spec.split(":", 1)[1].strip()
            model = None
            if "/" in target and target.split("/", 1)[0] in {
                "openai",
                "anthropic",
                "gemini",
                "openrouter",
                "ollama",
                "lmstudio",
                "demo",
            }:
                target, model = target.split("/", 1)
            return create_provider(
                target,
                model,
                config=self.config,
                client=self._http_client,
            )
        raise ProviderError(f"Unsupported decide_model specification: {self.decide_model!r}")

    async def decide(
        self,
        text: str,
        current_mode: str = "background",
        context: dict[str, Any] | None = None,
    ) -> DecideResult:
        """Classify *text* into an execution route."""
        instant = match_instant(text, current_mode=current_mode)
        if instant is not None:
            return self._local_heuristic(text, current_mode)

        spec = self.decide_model.lower()
        if spec == "local":
            return self._local_heuristic(text, current_mode)

        provider = self._resolve_provider()
        if provider is None:
            return self._local_heuristic(text, current_mode)

        prompt_parts = [
            f"Current mode: {current_mode}",
            f"User request: {text}",
        ]
        if context:
            app_name = context.get("app_name")
            if app_name:
                prompt_parts.append(f"Active app: {app_name}")
        prompt = "\n".join(prompt_parts)

        try:
            raw = await provider.complete_json(prompt, DECIDE_JSON_SCHEMA)
            route = str(raw.get("route", "plan"))
            if route not in {"instant", "plan", "guide", "routine", "clarify"}:
                route = "plan"
            confidence = float(raw.get("confidence", 0.8))
            confidence = max(0.0, min(1.0, confidence))
            rationale = str(raw.get("rationale", "Structured decision model"))
            routine_name = raw.get("routine_name")
            suggested_mode = raw.get("suggested_mode")
            return DecideResult(
                route=route,
                confidence=confidence,
                rationale=rationale,
                routine_name=str(routine_name) if routine_name else None,
                suggested_mode=str(suggested_mode) if suggested_mode else None,
            )
        except ProviderError:
            # Fail safe to local heuristic if remote decision call fails or key is absent
            return self._local_heuristic(text, current_mode)

    @staticmethod
    def _parse_check_result(raw: dict[str, Any], default_rationale: str) -> CheckResult:
        verdict = bool(raw.get("verdict", False))
        try:
            confidence = max(0.0, min(1.0, float(raw.get("confidence", 0.5))))
        except (TypeError, ValueError):
            confidence = 0.5
        rationale = str(raw.get("rationale") or default_rationale)
        risk_cat = raw.get("risk_category")
        if risk_cat and str(risk_cat) not in _VALID_RISK_CATEGORIES:
            risk_cat = "destructive"
        return CheckResult(
            verdict=verdict,
            confidence=confidence,
            rationale=rationale,
            risk_category=str(risk_cat) if risk_cat else None,
        )

    async def is_done(
        self,
        goal: str,
        history: list[str],
        perception: dict[str, Any] | None = None,
    ) -> CheckResult:
        """Evaluate whether a multi-turn goal is already complete."""
        for line in history:
            if "DONE " in line.upper() or "goal is complete" in line.lower():
                return CheckResult(
                    verdict=True,
                    confidence=0.95,
                    rationale="Turn history contains a terminal completion signal",
                )

        if self.decide_model.lower() == "local" and self._provider_override is None:
            return CheckResult(
                verdict=False,
                confidence=0.7,
                rationale="Local check relies on explicit planner DONE signal",
            )

        provider = self._resolve_provider()
        if provider is None:
            return CheckResult(verdict=False, confidence=0.5, rationale="No remote decide provider")

        app_name = ""
        window_title = ""
        if isinstance(perception, dict):
            a11y = perception.get("a11y_tree") or {}
            meta = perception.get("frame_meta") or {}
            app_name = str(a11y.get("app_name") or meta.get("app_name") or "")
            window_title = str(a11y.get("window_title") or "")

        prompt = (
            "Decide whether the user's goal is already completely satisfied.\n"
            f"Goal: {goal}\n"
            f"Active app/window: {app_name} {window_title}\n"
            f"Recent turns:\n" + ("\n".join(history[-5:]) or "(none)")
        )
        try:
            raw = await provider.complete_json(prompt, CHECK_DONE_SCHEMA)
            return self._parse_check_result(raw, "Structured is_done check")
        except ProviderError:
            return CheckResult(
                verdict=False,
                confidence=0.4,
                rationale="Remote is_done failed; continuing planner loop",
            )

    async def is_stale(
        self,
        previous_frame_hash: str | None,
        current_frame_hash: str | None,
        expected_change: str = "",
    ) -> CheckResult:
        """Detect whether the screen failed to update after an action."""
        prev_h = (previous_frame_hash or "").strip()
        curr_h = (current_frame_hash or "").strip()
        if prev_h and curr_h:
            if prev_h == curr_h:
                return CheckResult(
                    verdict=True,
                    confidence=0.98,
                    rationale=f"Frame hash unchanged ({curr_h[:12]})",
                )
            return CheckResult(
                verdict=False,
                confidence=0.98,
                rationale="Frame hash changed after action",
            )

        if self.decide_model.lower() == "local" and self._provider_override is None:
            return CheckResult(
                verdict=False,
                confidence=0.5,
                rationale="Missing frame hash; assuming not stale",
            )

        provider = self._resolve_provider()
        if provider is None:
            return CheckResult(verdict=False, confidence=0.5, rationale="No remote decide provider")

        prompt = (
            "Did the screen remain stale (unchanged) after the last action?\n"
            f"Expected change: {expected_change or '(unspecified)'}\n"
            f"Previous hash: {prev_h or 'none'}, Current hash: {curr_h or 'none'}"
        )
        try:
            raw = await provider.complete_json(prompt, CHECK_STALE_SCHEMA)
            return self._parse_check_result(raw, "Structured is_stale check")
        except ProviderError:
            return CheckResult(verdict=False, confidence=0.4, rationale="Remote is_stale failed")

    async def is_risky_pixel(
        self,
        command: dict[str, Any],
        perception: dict[str, Any] | None = None,
        user_intent: str = "",
    ) -> CheckResult:
        """Evaluate whether a pixel-coordinate click targets a sensitive or destructive UI control."""
        x = command.get("x")
        y = command.get("y")
        hit_label = ""
        if isinstance(perception, dict) and x is not None and y is not None:
            try:
                px = float(x)
                py = float(y)
                elements = (perception.get("a11y_tree") or {}).get("elements") or []
                for elem in elements:
                    bounds = elem.get("bounds")
                    if not isinstance(bounds, dict):
                        continue
                    bx = float(bounds.get("x", 0.0))
                    by = float(bounds.get("y", 0.0))
                    bw = float(bounds.get("w", 0.0))
                    bh = float(bounds.get("h", 0.0))
                    if bx <= px <= bx + bw and by <= py <= by + bh:
                        hit_label = f"{elem.get('role', '')} {elem.get('name', '')}".strip()
                        break
            except (TypeError, ValueError):
                pass

        hay = f"{hit_label} {user_intent}".lower()
        for kw, category in _RISKY_KEYWORDS:
            if kw in hay:
                return CheckResult(
                    verdict=True,
                    confidence=0.92,
                    rationale=f"Pixel target ({x}, {y}) matches sensitive keyword '{kw}' ({hit_label or user_intent})",
                    risk_category=category,
                )

        if self.decide_model.lower() == "local" and self._provider_override is None:
            return CheckResult(
                verdict=False,
                confidence=0.75,
                rationale="No risky pixel indicator detected locally",
            )

        provider = self._resolve_provider()
        if provider is None:
            return CheckResult(verdict=False, confidence=0.6, rationale="No remote decide provider")

        prompt = (
            "Is clicking this coordinate risky (payment, deletion, account/credential, email send, external submit)?\n"
            f"Command: {command}\n"
            f"Matched UI element at coordinate: {hit_label or '(unknown pixel target)'}\n"
            f"User intent: {user_intent or '(none)'}"
        )
        try:
            raw = await provider.complete_json(prompt, CHECK_RISKY_PIXEL_SCHEMA)
            return self._parse_check_result(raw, "Structured is_risky_pixel check")
        except ProviderError:
            return CheckResult(verdict=False, confidence=0.4, rationale="Remote is_risky_pixel failed")

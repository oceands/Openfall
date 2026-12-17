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

_GUIDE_HINT_RE = re.compile(
    r"\b(?:guide|show\s+me|where\s+is|point\s+to|highlight|explain|how\s+do\s+i)\b",
    re.IGNORECASE,
)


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

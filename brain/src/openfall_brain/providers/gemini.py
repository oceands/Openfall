"""Google Gemini REST/SSE provider adapter (zero vendor SDKs)."""

from __future__ import annotations

import json
from collections.abc import AsyncIterator
from typing import Any

import httpx

from openfall_brain.providers.base import (
    SYSTEM_PLANNER_PROMPT,
    LlmProvider,
    ProviderError,
    extract_json_object,
    format_perception_prompt,
    iter_sse_events,
)


class GeminiProvider(LlmProvider):
    """Thin ``httpx.AsyncClient`` adapter for Gemini ``streamGenerateContent?alt=sse``."""

    name = "gemini"

    def __init__(
        self,
        *,
        model: str = "gemini-2.5-flash",
        api_key: str | None = None,
        base_url: str = "https://generativelanguage.googleapis.com/v1beta",
        client: httpx.AsyncClient | None = None,
        timeout_sec: float = 30.0,
    ) -> None:
        super().__init__(model=model)
        self.api_key = api_key
        self.base_url = base_url.rstrip("/")
        self._external_client = client
        self.timeout_sec = timeout_sec

    def _headers(self) -> dict[str, str]:
        if not self.api_key:
            raise ProviderError("Missing API key for provider 'gemini'")
        return {
            "Content-Type": "application/json",
            "x-goog-api-key": self.api_key,
        }

    def _build_parts(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> list[dict[str, Any]]:
        parts: list[dict[str, Any]] = [
            {"text": format_perception_prompt(prompt, perception)}
        ]
        image_b64 = (perception or {}).get("image_b64")
        if image_b64:
            parts.append(
                {
                    "inlineData": {
                        "mimeType": "image/jpeg",
                        "data": image_b64,
                    }
                }
            )
        return parts

    @staticmethod
    def _extract_candidate_text(chunk: dict[str, Any]) -> str:
        candidates = chunk.get("candidates") or []
        if not candidates:
            return ""
        content = candidates[0].get("content") or {}
        parts = content.get("parts") or []
        return "".join(str(p.get("text", "")) for p in parts if "text" in p)

    async def stream_plan_lines(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> AsyncIterator[str]:
        headers = self._headers()
        body = {
            "systemInstruction": {"parts": [{"text": SYSTEM_PLANNER_PROMPT}]},
            "contents": [{"role": "user", "parts": self._build_parts(prompt, perception)}],
            "generationConfig": {"temperature": 0.1},
        }
        url = f"{self.base_url}/models/{self.model}:streamGenerateContent?alt=sse"

        async def _stream_with_client(client: httpx.AsyncClient) -> AsyncIterator[str]:
            buffer = ""
            async with client.stream("POST", url, headers=headers, json=body) as resp:
                if resp.status_code >= 400:
                    err_body = (await resp.aread()).decode("utf-8", errors="replace")
                    raise ProviderError(
                        f"gemini HTTP {resp.status_code}: {err_body[:300]}",
                        status_code=resp.status_code,
                    )
                async for raw_payload in iter_sse_events(resp):
                    try:
                        chunk = json.loads(raw_payload)
                    except json.JSONDecodeError:
                        continue
                    piece = self._extract_candidate_text(chunk)
                    if not piece:
                        continue
                    buffer += piece
                    while "\n" in buffer:
                        line, buffer = buffer.split("\n", 1)
                        stripped = line.strip()
                        if stripped:
                            yield stripped
            if buffer.strip():
                yield buffer.strip()

        if self._external_client is not None:
            async for line in _stream_with_client(self._external_client):
                yield line
        else:
            async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
                async for line in _stream_with_client(client):
                    yield line

    async def complete_json(
        self,
        prompt: str,
        schema: dict[str, Any],
    ) -> dict[str, Any]:
        headers = self._headers()
        body = {
            "systemInstruction": {
                "parts": [
                    {
                        "text": (
                            "Return ONLY a valid JSON object matching the schema. "
                            f"Schema: {json.dumps(schema)}"
                        )
                    }
                ]
            },
            "contents": [{"role": "user", "parts": [{"text": prompt}]}],
            "generationConfig": {
                "temperature": 0.0,
                "responseMimeType": "application/json",
            },
        }
        url = f"{self.base_url}/models/{self.model}:generateContent"

        async def _post(client: httpx.AsyncClient) -> dict[str, Any]:
            resp = await client.post(url, headers=headers, json=body)
            if resp.status_code >= 400:
                raise ProviderError(
                    f"gemini HTTP {resp.status_code}: {resp.text[:300]}",
                    status_code=resp.status_code,
                )
            data = resp.json()
            return extract_json_object(self._extract_candidate_text(data))

        if self._external_client is not None:
            return await _post(self._external_client)
        async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
            return await _post(client)

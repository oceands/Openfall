"""Anthropic Messages HTTP/SSE provider adapter (zero vendor SDKs)."""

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


class AnthropicProvider(LlmProvider):
    """Thin ``httpx.AsyncClient`` adapter for ``https://api.anthropic.com/v1/messages``."""

    name = "anthropic"

    def __init__(
        self,
        *,
        model: str = "claude-3-5-sonnet-latest",
        api_key: str | None = None,
        base_url: str = "https://api.anthropic.com/v1",
        anthropic_version: str = "2023-06-01",
        client: httpx.AsyncClient | None = None,
        timeout_sec: float = 30.0,
    ) -> None:
        super().__init__(model=model)
        self.api_key = api_key
        self.base_url = base_url.rstrip("/")
        self.anthropic_version = anthropic_version
        self._external_client = client
        self.timeout_sec = timeout_sec

    def _headers(self) -> dict[str, str]:
        if not self.api_key:
            raise ProviderError("Missing API key for provider 'anthropic'")
        return {
            "Content-Type": "application/json",
            "x-api-key": self.api_key,
            "anthropic-version": self.anthropic_version,
        }

    def _build_user_content(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> Any:
        text = format_perception_prompt(prompt, perception)
        image_b64 = (perception or {}).get("image_b64")
        if not image_b64:
            return text
        return [
            {
                "type": "image",
                "source": {
                    "type": "base64",
                    "media_type": "image/jpeg",
                    "data": image_b64,
                },
            },
            {"type": "text", "text": text},
        ]

    async def stream_plan_lines(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> AsyncIterator[str]:
        headers = self._headers()
        body = {
            "model": self.model,
            "max_tokens": 1024,
            "stream": True,
            "system": SYSTEM_PLANNER_PROMPT,
            "messages": [
                {"role": "user", "content": self._build_user_content(prompt, perception)}
            ],
        }
        url = f"{self.base_url}/messages"

        async def _stream_with_client(client: httpx.AsyncClient) -> AsyncIterator[str]:
            buffer = ""
            async with client.stream("POST", url, headers=headers, json=body) as resp:
                if resp.status_code >= 400:
                    err_body = (await resp.aread()).decode("utf-8", errors="replace")
                    raise ProviderError(
                        f"anthropic HTTP {resp.status_code}: {err_body[:300]}",
                        status_code=resp.status_code,
                    )
                async for raw_payload in iter_sse_events(resp):
                    try:
                        event = json.loads(raw_payload)
                    except json.JSONDecodeError:
                        continue
                    if event.get("type") == "content_block_delta":
                        delta = event.get("delta") or {}
                        piece = delta.get("text")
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

        try:
            if self._external_client is not None:
                async for line in _stream_with_client(self._external_client):
                    yield line
            else:
                async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
                    async for line in _stream_with_client(client):
                        yield line
        except httpx.HTTPError as exc:
            raise ProviderError(f"anthropic network error: {exc}") from exc

    async def complete_json(
        self,
        prompt: str,
        schema: dict[str, Any],
    ) -> dict[str, Any]:
        headers = self._headers()
        body = {
            "model": self.model,
            "max_tokens": 1024,
            "system": (
                "Return ONLY a valid JSON object matching the schema. "
                f"Schema: {json.dumps(schema)}"
            ),
            "messages": [{"role": "user", "content": prompt}],
        }
        url = f"{self.base_url}/messages"

        async def _post(client: httpx.AsyncClient) -> dict[str, Any]:
            resp = await client.post(url, headers=headers, json=body)
            if resp.status_code >= 400:
                raise ProviderError(
                    f"anthropic HTTP {resp.status_code}: {resp.text[:300]}",
                    status_code=resp.status_code,
                )
            data = resp.json()
            blocks = data.get("content") or []
            text_parts = [b.get("text", "") for b in blocks if b.get("type") == "text"]
            return extract_json_object("\n".join(text_parts))

        try:
            if self._external_client is not None:
                return await _post(self._external_client)
            async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
                return await _post(client)
        except httpx.HTTPError as exc:
            raise ProviderError(f"anthropic network error: {exc}") from exc

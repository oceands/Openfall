"""OpenAI-compatible HTTP/SSE adapter (shared by OpenAI, OpenRouter, Ollama, LM Studio)."""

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


class OpenAICompatibleProvider(LlmProvider):
    """Thin ``httpx.AsyncClient`` adapter for ``/v1/chat/completions``."""

    name = "openai"

    def __init__(
        self,
        *,
        model: str,
        api_key: str | None = None,
        base_url: str = "https://api.openai.com/v1",
        extra_headers: dict[str, str] | None = None,
        client: httpx.AsyncClient | None = None,
        timeout_sec: float = 30.0,
        require_api_key: bool = True,
    ) -> None:
        super().__init__(model=model)
        self.api_key = api_key
        self.base_url = base_url.rstrip("/")
        self.extra_headers = dict(extra_headers or {})
        self._external_client = client
        self.timeout_sec = timeout_sec
        self.require_api_key = require_api_key

    def _headers(self) -> dict[str, str]:
        if self.require_api_key and not self.api_key:
            raise ProviderError(f"Missing API key for provider '{self.name}'")
        headers = {"Content-Type": "application/json", **self.extra_headers}
        if self.api_key:
            headers["Authorization"] = f"Bearer {self.api_key}"
        return headers

    def _build_messages(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
        system_prompt: str = SYSTEM_PLANNER_PROMPT,
    ) -> list[dict[str, Any]]:
        user_text = format_perception_prompt(prompt, perception)
        image_b64 = (perception or {}).get("image_b64")
        if image_b64:
            content: Any = [
                {"type": "text", "text": user_text},
                {
                    "type": "image_url",
                    "image_url": {"url": f"data:image/jpeg;base64,{image_b64}"},
                },
            ]
        else:
            content = user_text
        return [
            {"role": "system", "content": system_prompt},
            {"role": "user", "content": content},
        ]

    async def stream_plan_lines(
        self,
        prompt: str,
        perception: dict[str, Any] | None = None,
    ) -> AsyncIterator[str]:
        headers = self._headers()
        body = {
            "model": self.model,
            "stream": True,
            "temperature": 0.1,
            "messages": self._build_messages(prompt, perception),
        }
        url = f"{self.base_url}/chat/completions"

        async def _stream_with_client(client: httpx.AsyncClient) -> AsyncIterator[str]:
            buffer = ""
            async with client.stream("POST", url, headers=headers, json=body) as resp:
                if resp.status_code >= 400:
                    err_body = (await resp.aread()).decode("utf-8", errors="replace")
                    raise ProviderError(
                        f"{self.name} HTTP {resp.status_code}: {err_body[:300]}",
                        status_code=resp.status_code,
                    )
                async for raw_payload in iter_sse_events(resp):
                    try:
                        chunk = json.loads(raw_payload)
                    except json.JSONDecodeError:
                        continue
                    choices = chunk.get("choices") or []
                    if not choices:
                        continue
                    delta = choices[0].get("delta") or {}
                    piece = delta.get("content")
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
        system = (
            "Return ONLY a valid JSON object matching the requested schema. "
            f"Schema: {json.dumps(schema)}"
        )
        body: dict[str, Any] = {
            "model": self.model,
            "temperature": 0.0,
            "response_format": {"type": "json_object"},
            "messages": [
                {"role": "system", "content": system},
                {"role": "user", "content": prompt},
            ],
        }
        url = f"{self.base_url}/chat/completions"

        async def _post(client: httpx.AsyncClient) -> dict[str, Any]:
            resp = await client.post(url, headers=headers, json=body)
            if resp.status_code >= 400:
                raise ProviderError(
                    f"{self.name} HTTP {resp.status_code}: {resp.text[:300]}",
                    status_code=resp.status_code,
                )
            data = resp.json()
            choices = data.get("choices") or []
            if not choices:
                raise ProviderError(f"{self.name} returned no choices")
            msg = choices[0].get("message") or {}
            content = msg.get("content") or ""
            return extract_json_object(content)

        if self._external_client is not None:
            return await _post(self._external_client)
        async with httpx.AsyncClient(timeout=self.timeout_sec) as client:
            return await _post(client)


class OpenAIProvider(OpenAICompatibleProvider):
    name = "openai"

    def __init__(
        self,
        *,
        model: str = "gpt-4o-mini",
        api_key: str | None = None,
        base_url: str = "https://api.openai.com/v1",
        client: httpx.AsyncClient | None = None,
    ) -> None:
        super().__init__(
            model=model,
            api_key=api_key,
            base_url=base_url,
            client=client,
            require_api_key=True,
        )

"""OpenRouter HTTP/SSE provider adapter (zero vendor SDKs)."""

from __future__ import annotations

import httpx

from openfall_brain.providers.openai import OpenAICompatibleProvider


class OpenRouterProvider(OpenAICompatibleProvider):
    name = "openrouter"

    def __init__(
        self,
        *,
        model: str = "openai/gpt-4o-mini",
        api_key: str | None = None,
        base_url: str = "https://openrouter.ai/api/v1",
        client: httpx.AsyncClient | None = None,
    ) -> None:
        super().__init__(
            model=model,
            api_key=api_key,
            base_url=base_url,
            extra_headers={
                "HTTP-Referer": "https://openfall.dev",
                "X-Title": "Openfall",
            },
            client=client,
            require_api_key=True,
        )

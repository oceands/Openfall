"""Ollama local HTTP/SSE provider adapter (loopback only, zero vendor SDKs)."""

from __future__ import annotations

import httpx

from openfall_brain.config import validate_loopback_url
from openfall_brain.providers.openai import OpenAICompatibleProvider


class OllamaProvider(OpenAICompatibleProvider):
    name = "ollama"

    def __init__(
        self,
        *,
        model: str = "llama3.2",
        base_url: str = "http://127.0.0.1:11434/v1",
        client: httpx.AsyncClient | None = None,
    ) -> None:
        validated = validate_loopback_url(base_url)
        super().__init__(
            model=model,
            api_key=None,
            base_url=validated,
            client=client,
            require_api_key=False,
        )

"""Provider registry factory."""

from __future__ import annotations

import httpx

from openfall_brain.config import BrainConfig
from openfall_brain.providers.anthropic import AnthropicProvider
from openfall_brain.providers.base import LlmProvider, ProviderError
from openfall_brain.providers.demo import DemoScriptedProvider
from openfall_brain.providers.gemini import GeminiProvider
from openfall_brain.providers.lmstudio import LMStudioProvider
from openfall_brain.providers.ollama import OllamaProvider
from openfall_brain.providers.openai import OpenAIProvider
from openfall_brain.providers.openrouter import OpenRouterProvider

SUPPORTED_PROVIDERS: tuple[str, ...] = (
    "demo",
    "openai",
    "anthropic",
    "gemini",
    "openrouter",
    "ollama",
    "lmstudio",
)


def create_provider(
    provider_name: str,
    model: str | None = None,
    *,
    config: BrainConfig | None = None,
    client: httpx.AsyncClient | None = None,
) -> LlmProvider:
    """Instantiate an ``LlmProvider`` using env-only API keys from *config*."""
    cfg = config or BrainConfig()
    name = provider_name.strip().lower()

    if name == "demo":
        return DemoScriptedProvider(model=model or "scripted")
    if name == "openai":
        return OpenAIProvider(
            model=model or "gpt-4o-mini",
            api_key=cfg.get_api_key("openai"),
            base_url=cfg.openai_base_url,
            client=client,
        )
    if name == "anthropic":
        return AnthropicProvider(
            model=model or "claude-3-5-sonnet-latest",
            api_key=cfg.get_api_key("anthropic"),
            base_url=cfg.anthropic_base_url,
            client=client,
        )
    if name == "gemini":
        return GeminiProvider(
            model=model or "gemini-2.5-flash",
            api_key=cfg.get_api_key("gemini"),
            base_url=cfg.gemini_base_url,
            client=client,
        )
    if name == "openrouter":
        return OpenRouterProvider(
            model=model or "openai/gpt-4o-mini",
            api_key=cfg.get_api_key("openrouter"),
            base_url=cfg.openrouter_base_url,
            client=client,
        )
    if name == "ollama":
        return OllamaProvider(
            model=model or "llama3.2",
            base_url=cfg.ollama_base_url,
            client=client,
        )
    if name == "lmstudio":
        return LMStudioProvider(
            model=model or "local-model",
            base_url=cfg.lmstudio_base_url,
            client=client,
        )

    raise ProviderError(f"Unknown provider: {provider_name!r}")


def list_available_providers(config: BrainConfig | None = None) -> list[str]:
    """Return providers ready to use (demo + local loopback + providers with API keys)."""
    cfg = config or BrainConfig()
    available = ["demo", "ollama", "lmstudio"]
    for name in ("openai", "anthropic", "gemini", "openrouter"):
        if cfg.get_api_key(name):
            available.append(name)
    return available

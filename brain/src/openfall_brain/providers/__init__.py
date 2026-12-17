"""Thin zero-SDK LLM provider adapters and offline scripted demo provider."""

from openfall_brain.providers.base import LlmProvider, ProviderError, iter_sse_events
from openfall_brain.providers.demo import DemoScriptedProvider
from openfall_brain.providers.registry import create_provider, list_available_providers

__all__ = [
    "DemoScriptedProvider",
    "LlmProvider",
    "ProviderError",
    "create_provider",
    "iter_sse_events",
    "list_available_providers",
]

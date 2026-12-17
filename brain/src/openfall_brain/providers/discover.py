"""Loopback model discovery for local Ollama and LM Studio servers."""

from __future__ import annotations

from urllib.parse import urlparse

import httpx

from openfall_brain.config import BrainConfig, load_config, validate_loopback_url


def _origin_from_url(url: str) -> str:
    validated = validate_loopback_url(url)
    parsed = urlparse(validated)
    return f"{parsed.scheme}://{parsed.netloc}"


async def discover_local_models(
    config: BrainConfig | None = None,
    *,
    client: httpx.AsyncClient | None = None,
) -> dict[str, list[str]]:
    """Query local Ollama and LM Studio instances on loopback for installed models."""
    cfg = config or load_config()
    ollama_models: list[str] = []
    lmstudio_models: list[str] = []

    owns_client = client is None
    http = client or httpx.AsyncClient(timeout=2.0)
    try:
        try:
            ollama_origin = _origin_from_url(cfg.ollama_base_url)
            resp = await http.get(f"{ollama_origin}/api/tags")
            if resp.status_code == 200:
                data = resp.json()
                for item in data.get("models") or []:
                    if isinstance(item, dict) and item.get("name"):
                        ollama_models.append(str(item["name"]))
            if not ollama_models:
                base = validate_loopback_url(cfg.ollama_base_url).rstrip("/")
                v1_resp = await http.get(f"{base}/models")
                if v1_resp.status_code == 200:
                    data = v1_resp.json()
                    for item in data.get("data") or []:
                        if isinstance(item, dict) and item.get("id"):
                            ollama_models.append(str(item["id"]))
        except Exception:
            pass

        try:
            lm_base = validate_loopback_url(cfg.lmstudio_base_url).rstrip("/")
            resp = await http.get(f"{lm_base}/models")
            if resp.status_code == 200:
                data = resp.json()
                for item in data.get("data") or []:
                    if isinstance(item, dict) and item.get("id"):
                        lmstudio_models.append(str(item["id"]))
        except Exception:
            pass
    finally:
        if owns_client:
            await http.aclose()

    return {
        "ollama": ollama_models,
        "lmstudio": lmstudio_models,
    }

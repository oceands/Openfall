"""Zero-SDK provider adapter tests using httpx.MockTransport and offline demo:scripted."""

from __future__ import annotations

import json
from pathlib import Path

import httpx
import pytest

from openfall_brain.providers.anthropic import AnthropicProvider
from openfall_brain.providers.demo import DemoScriptedProvider
from openfall_brain.providers.gemini import GeminiProvider
from openfall_brain.providers.lmstudio import LMStudioProvider
from openfall_brain.providers.ollama import OllamaProvider
from openfall_brain.providers.openai import OpenAIProvider
from openfall_brain.providers.openrouter import OpenRouterProvider


def _sse_response(events: list[dict | str]) -> httpx.Response:
    chunks: list[str] = []
    for item in events:
        if isinstance(item, str):
            chunks.append(f"data: {item}\n\n")
        else:
            chunks.append(f"data: {json.dumps(item)}\n\n")
    return httpx.Response(
        200,
        headers={"content-type": "text/event-stream"},
        content="".join(chunks).encode("utf-8"),
    )


def test_pyproject_has_zero_vendor_sdks() -> None:
    pyproject = Path(__file__).resolve().parents[1] / "pyproject.toml"
    text = pyproject.read_text(encoding="utf-8").lower()
    for forbidden in ('"openai', '"anthropic', '"google-genai', '"litellm', '"langchain'):
        assert forbidden not in text


@pytest.mark.asyncio
async def test_openai_compatible_providers_stream_and_json() -> None:
    def handler(request: httpx.Request) -> httpx.Response:
        body = json.loads(request.content.decode("utf-8"))
        if body.get("stream"):
            return _sse_response(
                [
                    {"choices": [{"delta": {"content": "CLICK #1\n"}}]},
                    {"choices": [{"delta": {"content": 'DONE "ok"'}}]},
                    "[DONE]",
                ]
            )
        return httpx.Response(
            200,
            json={"choices": [{"message": {"content": '{"route":"plan","confidence":0.9,"rationale":"ok"}'}}]},
        )

    transport = httpx.MockTransport(handler)
    async with httpx.AsyncClient(transport=transport) as client:
        for provider in (
            OpenAIProvider(api_key="sk-test-1234567890", client=client),
            OpenRouterProvider(api_key="sk-or-test-1234567890", client=client),
            OllamaProvider(client=client),
            LMStudioProvider(client=client),
        ):
            lines = [line async for line in provider.stream_plan_lines("Click #1")]
            assert lines == ["CLICK #1", 'DONE "ok"']
            res = await provider.complete_json("decide", {"type": "object"})
            assert res["route"] == "plan"


def test_ollama_and_lmstudio_reject_non_loopback() -> None:
    with pytest.raises(ValueError):
        OllamaProvider(base_url="http://10.0.0.5:11434/v1")
    with pytest.raises(ValueError):
        LMStudioProvider(base_url="https://example.com/v1")


@pytest.mark.asyncio
async def test_anthropic_provider_sse_and_json() -> None:
    def handler(request: httpx.Request) -> httpx.Response:
        assert request.headers.get("x-api-key") == "sk-ant-test-12345"
        body = json.loads(request.content.decode("utf-8"))
        if body.get("stream"):
            return _sse_response(
                [
                    {"type": "content_block_delta", "delta": {"text": "INVOKE #2\n"}},
                    {"type": "content_block_delta", "delta": {"text": 'DONE "sent"'}},
                ]
            )
        return httpx.Response(
            200,
            json={"content": [{"type": "text", "text": '{"route":"guide","confidence":0.95,"rationale":"ask"}'}]},
        )

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        provider = AnthropicProvider(api_key="sk-ant-test-12345", client=client)
        lines = [line async for line in provider.stream_plan_lines("Invoke #2")]
        assert lines == ["INVOKE #2", 'DONE "sent"']
        res = await provider.complete_json("decide", {"type": "object"})
        assert res["route"] == "guide"


@pytest.mark.asyncio
async def test_gemini_provider_sse_and_json() -> None:
    def handler(request: httpx.Request) -> httpx.Response:
        assert request.headers.get("x-goog-api-key") == "AIzaTestKey1234567890"
        if "alt=sse" in str(request.url):
            return _sse_response(
                [
                    {"candidates": [{"content": {"parts": [{"text": 'SAY "Hello"\n'}]}}]},
                    {"candidates": [{"content": {"parts": [{"text": "SCROLL down 2"}]}}]},
                ]
            )
        return httpx.Response(
            200,
            json={
                "candidates": [
                    {
                        "content": {
                            "parts": [
                                {"text": '{"route":"plan","confidence":0.88,"rationale":"action"}'}
                            ]
                        }
                    }
                ]
            },
        )

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        provider = GeminiProvider(api_key="AIzaTestKey1234567890", client=client)
        lines = [line async for line in provider.stream_plan_lines("Scroll down")]
        assert lines == ['SAY "Hello"', "SCROLL down 2"]
        res = await provider.complete_json("decide", {"type": "object"})
        assert res["route"] == "plan"


@pytest.mark.asyncio
async def test_demo_scripted_provider_offline() -> None:
    provider = DemoScriptedProvider()
    perception = {
        "mode": "guide",
        "a11y_tree": {"elements": [{"tag": "#4", "role": "button", "name": "Export", "is_password": False}]},
    }
    guide_lines = [line async for line in provider.stream_plan_lines("Show me how to export", perception)]
    assert any(line.startswith("GUIDE_ARROW #4") for line in guide_lines)
    assert any(line.startswith("GUIDE_CARD") for line in guide_lines)


def test_system_planner_prompt_and_app_notes_formatting() -> None:
    from openfall_brain.providers.base import SYSTEM_PLANNER_PROMPT, format_perception_prompt

    assert "logical display pixels" in SYSTEM_PLANNER_PROMPT
    assert "cmd+c" in SYSTEM_PLANNER_PROMPT
    assert "Observe -> Act -> Wait -> Replan" in SYSTEM_PLANNER_PROMPT

    rendered = format_perception_prompt(
        "Save draft",
        {
            "os": "windows",
            "mode": "background",
            "scope": "private_app",
            "frame_meta": {"width": 1920, "height": 1080, "app_name": "Notepad"},
            "app_notes": "Use Ctrl+S to save; avoid printing.",
        },
    )
    assert "Client OS: windows" in rendered
    assert "1920x1080 logical px" in rendered
    assert "Saved app notes:" in rendered
    assert "Use Ctrl+S to save" in rendered


@pytest.mark.asyncio
async def test_discover_local_models_ollama_and_lmstudio() -> None:
    from openfall_brain.config import BrainConfig
    from openfall_brain.providers.discover import discover_local_models

    def handler(request: httpx.Request) -> httpx.Response:
        if str(request.url).endswith("/api/tags"):
            return httpx.Response(200, json={"models": [{"name": "qwen2.5:7b"}, {"name": "llama3.2"}]})
        if str(request.url).startswith("http://127.0.0.1:1234/v1/models"):
            return httpx.Response(200, json={"data": [{"id": "deepseek-r1-local"}]})
        return httpx.Response(404)

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        discovered = await discover_local_models(BrainConfig(), client=client)
        assert discovered["ollama"] == ["qwen2.5:7b", "llama3.2"]
        assert discovered["lmstudio"] == ["deepseek-r1-local"]

    def failing_handler(request: httpx.Request) -> httpx.Response:
        raise httpx.ConnectError("connection refused", request=request)

    async with httpx.AsyncClient(transport=httpx.MockTransport(failing_handler)) as client:
        empty = await discover_local_models(BrainConfig(), client=client)
        assert empty == {"ollama": [], "lmstudio": []}

"""Instant matcher, DSL command parser, and Decision Model router tests."""

from __future__ import annotations

import httpx
import pytest

from openfall_brain.commands import ParsedCommand, ParsedGuide, parse_plan_line
from openfall_brain.config import BrainConfig
from openfall_brain.decide.router import DecideRouter
from openfall_brain.instant import match_instant


def test_instant_matcher_zero_ai_commands() -> None:
    assert match_instant("stop") is not None
    assert match_instant("stop").kind == "stop"
    assert match_instant("CANCEL").kind == "stop"
    assert match_instant("abort").kind == "stop"

    m_mode = match_instant("mode dry_run")
    assert m_mode is not None and m_mode.kind == "set_mode" and m_mode.mode == "dry_run"

    m_clear = match_instant("clear guide")
    assert m_clear is not None and m_clear.kind == "clear_guide"

    m_run = match_instant("run morning_triage")
    assert m_run is not None and m_run.kind == "run_routine" and m_run.routine_name == "morning_triage"

    m_press = match_instant("press enter")
    assert m_press is not None and m_press.command == {"kind": "key", "key": "enter"}

    m_up = match_instant("scroll up 4")
    assert m_up is not None and m_up.command == {"kind": "scroll", "delta_y": -4}

    m_down = match_instant("scroll down")
    assert m_down is not None and m_down.command == {"kind": "scroll", "delta_y": 3}

    assert match_instant("open my quarterly budget spreadsheet") is None


def test_dsl_commands_parser_and_scroll_sign_and_guides() -> None:
    elements = [
        {
            "tag": "#3",
            "role": "button",
            "name": "Submit",
            "value": None,
            "bounds": {"x": 100, "y": 200, "w": 80, "h": 40},
            "enabled": True,
            "focused": False,
            "is_password": False,
            "patterns": ["invoke"],
        }
    ]

    p_click = parse_plan_line("CLICK #3", elements)
    assert isinstance(p_click, ParsedCommand)
    assert p_click.command == {"kind": "click", "target_tag": "#3"}
    assert p_click.target_bounds == {"x": 100.0, "y": 200.0, "w": 80.0, "h": 40.0}

    p_up = parse_plan_line("SCROLL up 5")
    assert isinstance(p_up, ParsedCommand)
    assert p_up.command == {"kind": "scroll", "delta_y": -5}

    p_down = parse_plan_line("SCROLL down 2")
    assert isinstance(p_down, ParsedCommand)
    assert p_down.command == {"kind": "scroll", "delta_y": 2}

    p_hotkey = parse_plan_line("HOTKEY ctrl+shift+p")
    assert isinstance(p_hotkey, ParsedCommand)
    assert p_hotkey.command == {"kind": "hotkey", "keys": ["ctrl", "shift", "p"]}

    p_arrow_xy = parse_plan_line('GUIDE_ARROW 10 20 150 250 "Click here"')
    assert isinstance(p_arrow_xy, ParsedGuide)
    assert p_arrow_xy.annotation["from"] == {"x": 10.0, "y": 20.0}
    assert p_arrow_xy.annotation["to"] == {"x": 150.0, "y": 250.0}
    assert p_arrow_xy.annotation["text"] == "Click here"

    p_arrow_tag = parse_plan_line('GUIDE_ARROW #3 "Press Submit"', elements)
    assert isinstance(p_arrow_tag, ParsedGuide)
    assert p_arrow_tag.annotation["target_tag"] == "#3"
    assert p_arrow_tag.annotation["to"] == {"x": 140.0, "y": 220.0}

    assert parse_plan_line("```") is None
    assert parse_plan_line("   ") is None


@pytest.mark.asyncio
async def test_decide_router_local_openai_and_structured(monkeypatch) -> None:
    local_router = DecideRouter(decide_model="local")
    r_instant = await local_router.decide("stop")
    assert r_instant.route == "instant"
    r_guide = await local_router.decide("Show me where the export button is")
    assert r_guide.route == "guide"
    r_plan = await local_router.decide("Open Notepad and type notes")
    assert r_plan.route == "plan"

    monkeypatch.setenv("OPENAI_API_KEY", "sk-decide-test-1234567890")
    monkeypatch.setenv("ANTHROPIC_API_KEY", "sk-ant-decide-1234567890")

    def handler(request: httpx.Request) -> httpx.Response:
        if "anthropic" in str(request.url):
            return httpx.Response(
                200,
                json={"content": [{"type": "text", "text": '{"route":"guide","confidence":0.91,"rationale":"anthropic"}'}]},
            )
        return httpx.Response(
            200,
            json={"choices": [{"message": {"content": '{"route":"plan","confidence":0.94,"rationale":"openai"}'}}]},
        )

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        cfg = BrainConfig()
        oa_router = DecideRouter(decide_model="openai", config=cfg, http_client=client)
        res_oa = await oa_router.decide("Fill out the form")
        assert res_oa.route == "plan" and res_oa.confidence == 0.94

        ant_router = DecideRouter(decide_model="structured:anthropic", config=cfg, http_client=client)
        res_ant = await ant_router.decide("Help me find settings")
        assert res_ant.route == "guide" and res_ant.confidence == 0.91


@pytest.mark.asyncio
async def test_decide_router_mid_task_checks(monkeypatch) -> None:
    local_router = DecideRouter(decide_model="local")

    done_no = await local_router.is_done("Open notes", ["Turn 1 executed [CLICK #1]"])
    assert done_no.verdict is False

    done_yes = await local_router.is_done("Open notes", ['Turn 1 executed [DONE "opened"]'])
    assert done_yes.verdict is True

    stale_same = await local_router.is_stale("abc123", "abc123")
    assert stale_same.verdict is True

    stale_diff = await local_router.is_stale("abc123", "def456")
    assert stale_diff.verdict is False

    risky = await local_router.is_risky_pixel(
        {"kind": "click", "x": 150, "y": 215},
        {
            "a11y_tree": {
                "elements": [
                    {
                        "tag": "#9",
                        "role": "button",
                        "name": "Delete Account",
                        "bounds": {"x": 100, "y": 200, "w": 120, "h": 40},
                    }
                ]
            }
        },
        user_intent="remove account",
    )
    assert risky.verdict is True
    assert risky.risk_category in {"delete", "destructive"}

    safe = await local_router.is_risky_pixel(
        {"kind": "click", "x": 10, "y": 10},
        {"a11y_tree": {"elements": []}},
        user_intent="open settings",
    )
    assert safe.verdict is False

    # Structured remote path checks is_done
    monkeypatch.setenv("OPENAI_API_KEY", "sk-decide-check-1234567890")

    def handler(request: httpx.Request) -> httpx.Response:
        del request
        return httpx.Response(
            200,
            json={
                "choices": [
                    {
                        "message": {
                            "content": '{"verdict":true,"confidence":0.96,"rationale":"Goal finished"}'
                        }
                    }
                ]
            },
        )

    async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
        oa_router = DecideRouter(decide_model="openai", config=BrainConfig(), http_client=client)
        res = await oa_router.is_done("Close tab", ["Turn 1 executed [HOTKEY ctrl+w]"])
        assert res.verdict is True and res.confidence == 0.96


def test_expanded_instant_command_grammar_and_os_modifiers() -> None:
    assert match_instant("new tab", client_os="windows").command == {"kind": "hotkey", "keys": ["ctrl", "t"]}
    assert match_instant("new tab", client_os="darwin").command == {"kind": "hotkey", "keys": ["cmd", "t"]}
    assert match_instant("close tab", client_os="macos").command == {"kind": "hotkey", "keys": ["cmd", "w"]}
    assert match_instant("next tab").command == {"kind": "hotkey", "keys": ["ctrl", "tab"]}
    assert match_instant("previous tab").command == {"kind": "hotkey", "keys": ["ctrl", "shift", "tab"]}
    assert match_instant("zoom in", client_os="windows").command == {"kind": "hotkey", "keys": ["ctrl", "="]}
    assert match_instant("zoom out", client_os="darwin").command == {"kind": "hotkey", "keys": ["cmd", "-"]}
    assert match_instant("go back", client_os="windows").command == {"kind": "hotkey", "keys": ["alt", "left"]}
    assert match_instant("go back", client_os="darwin").command == {"kind": "hotkey", "keys": ["cmd", "["]}
    assert match_instant('type "Hello Openfall"').command == {"kind": "type", "text": "Hello Openfall"}
    assert match_instant("open Notepad").command == {"kind": "open_app", "app_name": "Notepad"}
    assert match_instant("open my quarterly budget spreadsheet") is None
    assert match_instant("again").kind == "repeat"

    elements = [
        {"tag": "#1", "role": "textbox", "name": "Password", "is_password": True, "bounds": {"x": 10, "y": 10, "w": 80, "h": 20}},
        {"tag": "#2", "role": "button", "name": "Save Draft", "is_password": False, "bounds": {"x": 20, "y": 50, "w": 100, "h": 30}},
    ]
    m_pw = match_instant("click Password", a11y_elements=elements)
    assert m_pw is None
    m_btn = match_instant("click Save Draft", a11y_elements=elements)
    assert m_btn is not None
    assert m_btn.command == {"kind": "click", "target_tag": "#2"}
    assert m_btn.target_tag == "#2"
    assert m_btn.target_bounds == {"x": 20.0, "y": 50.0, "w": 100.0, "h": 30.0}

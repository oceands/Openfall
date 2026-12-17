"""Tests for saved routines, per-app notes, secret scrubbing, and semantic replay."""

from __future__ import annotations

from dataclasses import dataclass
import json
from pathlib import Path
import sys
from typing import Any

import pytest

SRC_DIR = Path(__file__).resolve().parents[1] / "src"
if str(SRC_DIR) not in sys.path:
    sys.path.insert(0, str(SRC_DIR))

from openfall_brain.routines import (
    RoutineStore,
    SemanticTargetNotFoundError,
    cli_main,
    match_semantic_element,
    replay_routine,
)


@dataclass
class _StubPolicyDecision:
    allowed: bool
    requires_confirm: bool
    risk_category: str | None
    reason: str


class _StubSafetyPolicy:
    def evaluate_action(self, command: dict[str, Any], mode: Any, context: Any = None) -> _StubPolicyDecision:
        mode_val = mode.value if hasattr(mode, "value") else str(mode)
        kind = command.get("kind")
        if kind == "shell" and "rm -rf /" in str(command.get("command") or ""):
            raise RuntimeError("Blocked destructive shell command")
        if mode_val == "guide" and kind not in {"say", "done", "abort", "wait"}:
            return _StubPolicyDecision(False, False, None, "Guide mode refuses mutating actions")
        target_name = str(getattr(context, "target_name", "") or "").lower()
        if "send" in target_name or "delete" in target_name:
            cat = "delete" if "delete" in target_name else "email"
            return _StubPolicyDecision(True, True, cat, "Confirmation required")
        return _StubPolicyDecision(True, False, None, "ok")


def _get_policy() -> Any:
    try:
        from openfall_brain.safety.policy import SafetyPolicy

        return SafetyPolicy()
    except ImportError:
        return _StubSafetyPolicy()


def test_routine_store_crud_and_secret_scrubbing(tmp_path: Path) -> None:
    store = RoutineStore(root_dir=tmp_path)

    saved = store.save_routine(
        {
            "name": "daily-triage",
            "description": "Use Bearer supersecret-token-12345 and sk-ant-secretkey1234567890",
            "app_key": "mail.app",
            "steps": [
                {
                    "kind": "type",
                    "target": {"role": "textbox", "name": "API Key", "patterns": ["value"]},
                    "text": "AIzaSyFakeGoogleApiKey1234567890",
                },
                {
                    "kind": "invoke",
                    "target": {"role": "button", "name": "Send", "patterns": ["invoke"]},
                },
            ],
        }
    )

    assert saved["name"] == "daily-triage"
    assert "supersecret-token-12345" not in saved["description"]
    assert "sk-ant-secretkey1234567890" not in saved["description"]
    assert "AIzaSyFakeGoogleApiKey1234567890" not in saved["steps"][0]["text"]
    assert "[REDACTED]" in saved["description"]

    loaded = store.get_routine("daily-triage")
    assert loaded is not None
    assert loaded["step_count"] == 2

    listing = store.list_routines()
    assert len(listing) == 1
    assert listing[0]["name"] == "daily-triage"

    notes = store.set_app_notes("mail.app", "Never paste sk-proj-abcdef1234567890 into compose")
    assert "sk-proj-abcdef1234567890" not in notes["notes"]
    assert store.get_app_notes("mail.app")["notes"] == notes["notes"]

    assert store.delete_routine("daily-triage") is True
    assert store.get_routine("daily-triage") is None


def test_routine_store_rejects_path_traversal(tmp_path: Path) -> None:
    store = RoutineStore(root_dir=tmp_path)
    with pytest.raises(ValueError):
        store.save_routine({"name": "../escape", "steps": []})
    with pytest.raises(ValueError):
        store.set_app_notes("foo/bar", "hello")


def test_semantic_replay_ignores_pixels_and_enforces_safety(tmp_path: Path) -> None:
    store = RoutineStore(root_dir=tmp_path)
    store.save_routine(
        {
            "name": "compose-and-send",
            "app_key": "Mail",
            "steps": [
                {
                    "kind": "set_value",
                    "target": {"role": "textbox", "name": "Subject", "patterns": ["value"]},
                    "text": "Weekly status",
                    "x": 10,
                    "y": 10,
                },
                {
                    "kind": "invoke",
                    "target": {"role": "button", "name": "Send Email", "patterns": ["invoke"]},
                    "x": 20,
                    "y": 20,
                },
            ],
        }
    )

    # Live A11y tree has completely moved coordinates & different #tags!
    live_elements = [
        {
            "tag": "#7",
            "role": "button",
            "name": "Send Email",
            "value": None,
            "bounds": {"x": 1420, "y": 890, "w": 90, "h": 36},
            "enabled": True,
            "focused": False,
            "is_password": False,
            "patterns": ["invoke"],
        },
        {
            "tag": "#3",
            "role": "textbox",
            "name": "Subject",
            "value": "",
            "bounds": {"x": 640, "y": 210, "w": 400, "h": 30},
            "enabled": True,
            "focused": True,
            "is_password": False,
            "patterns": ["value"],
        },
    ]

    policy = _get_policy()
    results = replay_routine("compose-and-send", live_elements, "background", policy, store=store)
    assert len(results) == 2

    assert results[0]["target_tag"] == "#3"
    assert results[0]["target_bounds"] == {"x": 640, "y": 210, "w": 400, "h": 30}
    assert results[0]["command"]["target_tag"] == "#3"
    assert results[0]["allowed"] is True
    assert results[0]["requires_confirm"] is False

    assert results[1]["target_tag"] == "#7"
    assert results[1]["target_bounds"] == {"x": 1420, "y": 890, "w": 90, "h": 36}
    assert results[1]["allowed"] is True
    assert results[1]["requires_confirm"] is True

    # Guide mode must refuse mutating steps in replay
    guide_results = replay_routine("compose-and-send", live_elements, "guide", policy, store=store)
    assert all(step["allowed"] is False for step in guide_results)


def test_semantic_replay_missing_target_and_destructive_block(tmp_path: Path) -> None:
    store = RoutineStore(root_dir=tmp_path)
    store.save_routine(
        {
            "name": "bad-shell",
            "steps": [{"kind": "shell", "command": "rm -rf /"}],
        }
    )
    res = replay_routine("bad-shell", [], "background", _get_policy(), store=store)
    assert res[0]["allowed"] is False

    store.save_routine(
        {
            "name": "needs-button",
            "steps": [{"kind": "invoke", "target": {"role": "button", "name": "Missing", "patterns": ["invoke"]}}],
        }
    )
    with pytest.raises(SemanticTargetNotFoundError):
        replay_routine("needs-button", [], "background", _get_policy(), store=store)

    # Verify patterns mismatch rejects element
    no_match = match_semantic_element(
        {"role": "button", "name": "Save", "patterns": ["invoke"]},
        [{"tag": "#1", "role": "button", "name": "Save", "patterns": ["toggle"], "enabled": True}],
    )
    assert no_match is None


def test_routines_cli_json_crud(tmp_path: Path, capsys: pytest.CaptureFixture[str]) -> None:
    payload = json.dumps(
        {
            "name": "open-docs",
            "description": "Open docs",
            "app_key": "browser",
            "steps": [{"kind": "open_app", "app_name": "Browser"}],
        }
    )
    assert cli_main(["save", "--data", payload, "--json", "--root", str(tmp_path)]) == 0
    saved = json.loads(capsys.readouterr().out)
    assert saved["name"] == "open-docs"

    assert cli_main(["list", "--json", "--root", str(tmp_path)]) == 0
    listed = json.loads(capsys.readouterr().out)
    assert len(listed) == 1

    assert cli_main(["notes-set", "browser", "Prefer Ctrl+L", "--json", "--root", str(tmp_path)]) == 0
    notes = json.loads(capsys.readouterr().out)
    assert notes["notes"] == "Prefer Ctrl+L"

    assert cli_main(["notes-get", "browser", "--json", "--root", str(tmp_path)]) == 0
    got = json.loads(capsys.readouterr().out)
    assert got["notes"] == "Prefer Ctrl+L"

    assert cli_main(["delete", "open-docs", "--json", "--root", str(tmp_path)]) == 0
    deleted = json.loads(capsys.readouterr().out)
    assert deleted["ok"] is True
    assert deleted["deleted"] is True


def test_propose_semantic_routine_and_proposal_store_cli(
    tmp_path: Path, capsys: pytest.CaptureFixture[str]
) -> None:
    from openfall_brain.routines import build_semantic_step, propose_semantic_routine

    elements = [
        {"tag": "#1", "role": "textbox", "name": "Search", "patterns": ["value"], "is_password": False},
        {"tag": "#2", "role": "textbox", "name": "Password", "patterns": ["value"], "is_password": True},
        {"tag": "#3", "role": "button", "name": "Apply Filter", "patterns": ["invoke"], "is_password": False},
    ]

    # Raw pixel click without element and password fields are excluded cleanly
    assert build_semantic_step({"kind": "click", "x": 10, "y": 20}, a11y_elements=elements) is None
    assert build_semantic_step({"kind": "type", "target_tag": "#2", "text": "secret"}, a11y_elements=elements, target_tag="#2") is None

    s1 = build_semantic_step({"kind": "set_value", "target_tag": "#1", "text": "invoices"}, a11y_elements=elements, target_tag="#1")
    s2 = build_semantic_step({"kind": "invoke", "target_tag": "#3"}, a11y_elements=elements, target_tag="#3")
    assert s1 is not None and s2 is not None

    proposal = propose_semantic_routine("Filter recent invoices with sk-ant-secret99999", "Finder", [s1, s2])
    assert proposal is not None
    assert "sk-ant-secret99999" not in proposal["description"]

    store = RoutineStore(root_dir=tmp_path)
    saved = store.save_proposal(proposal)
    assert cli_main(["proposals", "--json", "--root", str(tmp_path)]) == 0
    listed = json.loads(capsys.readouterr().out)
    assert len(listed) == 1 and listed[0]["name"] == saved["name"]

    assert cli_main(["dismiss-proposal", "--name", saved["name"], "--json", "--root", str(tmp_path)]) == 0
    dismissed = json.loads(capsys.readouterr().out)
    assert dismissed["dismissed"] is True
    assert store.list_proposals() == []

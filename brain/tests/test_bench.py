"""Offline 6-clock telemetry benchmark and CLI tests."""

from __future__ import annotations

import json

from openfall_brain.cli import main
from openfall_brain.clock import CLOCK_FIELDS


def test_cli_bench_offline_writes_6_clock_jsonl(tmp_path) -> None:
    out_file = tmp_path / "bench_test.jsonl"
    rc = main(["bench", "--offline", "--iterations", "4", "--out", str(out_file)])
    assert rc == 0
    assert out_file.is_file()

    lines = [ln for ln in out_file.read_text(encoding="utf-8").splitlines() if ln.strip()]
    assert len(lines) == 4
    for line in lines:
        rec = json.loads(line)
        clocks = rec["clocks"]
        for field in CLOCK_FIELDS:
            assert field in clocks
            assert isinstance(clocks[field], (int, float))
            assert clocks[field] >= 0.0


def test_cli_doctor_ping_models_discover_and_replay(tmp_path, capsys) -> None:
    import asyncio
    import httpx
    from openfall_brain.cli import run_doctor
    from openfall_brain.config import BrainConfig
    from openfall_brain.routines import RoutineStore

    # 1. Trace replay summary
    trace_file = tmp_path / "trace.jsonl"
    assert main(["bench", "--offline", "--iterations", "3", "--out", str(trace_file)]) == 0
    capsys.readouterr()
    assert main(["replay", "--trace", str(trace_file)]) == 0
    trace_out = json.loads(capsys.readouterr().out)
    assert trace_out["kind"] == "trace"
    assert trace_out["turns"] == 3
    assert trace_out["p95_total_ms"] >= 0.0

    # 2. Routine replay CLI
    store = RoutineStore(root_dir=tmp_path)
    store.save_routine(
        {
            "name": "ping-step",
            "steps": [{"kind": "invoke", "target": {"role": "button", "name": "Run", "patterns": ["invoke"]}}],
        }
    )
    a11y_file = tmp_path / "a11y.json"
    a11y_file.write_text(
        json.dumps(
            [
                {
                    "tag": "#1",
                    "role": "button",
                    "name": "Run",
                    "patterns": ["invoke"],
                    "enabled": True,
                    "focused": False,
                    "is_password": False,
                    "bounds": {"x": 0, "y": 0, "w": 40, "h": 20},
                }
            ]
        ),
        encoding="utf-8",
    )
    assert main(["replay", "ping-step", "--a11y", str(a11y_file), "--root", str(tmp_path)]) == 0
    rep_out = json.loads(capsys.readouterr().out)
    assert rep_out["kind"] == "routine"
    assert rep_out["step_count"] == 1

    # 3. Doctor --ping with mocked HTTP transport
    def handler(request: httpx.Request) -> httpx.Response:
        if "/api/tags" in str(request.url):
            return httpx.Response(200, json={"models": [{"name": "llama3.2"}]})
        return httpx.Response(200, json={"data": []})

    async def _run():
        async with httpx.AsyncClient(transport=httpx.MockTransport(handler)) as client:
            return await run_doctor(ping=True, config=BrainConfig(), http_client=client, routine_store=store)

    report = asyncio.run(_run())
    assert report["ok"] is True
    assert report["protocol_schema"]["valid"] is True
    assert report["pings"]["ollama"]["status"] == "ok"
    assert report["pings"]["openai"]["status"] == "no_key"
    assert report["local_models"]["ollama"] == ["llama3.2"]

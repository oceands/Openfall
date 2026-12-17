"""Openfall Brain CLI (`serve`, `bench`, and lazy Phase 2 `mcp`, `onnx`, `routines`)."""

from __future__ import annotations

import argparse
import asyncio
import json
import sys
import tempfile
import uuid
from pathlib import Path
from typing import Any

from openfall_brain.clock import ClockRecorder, TurnClock
from openfall_brain.commands import parse_plan_line
from openfall_brain.config import BrainConfig, load_config, validate_loopback_host
from openfall_brain.decide.router import DecideRouter
from openfall_brain.providers.demo import DemoScriptedProvider
from openfall_brain.safety.policy import SafetyPolicy


async def run_offline_bench(
    *,
    iterations: int = 10,
    out_path: str | Path | None = None,
) -> dict[str, Any]:
    """Run the offline 6-clock pipeline benchmark (``demo:scripted`` + ``local`` decide)."""
    target_path = Path(out_path) if out_path else Path(tempfile.gettempdir()) / "openfall_bench.jsonl"
    if target_path.exists():
        target_path.unlink()

    recorder = ClockRecorder(target_path)
    provider = DemoScriptedProvider(model="scripted")
    router = DecideRouter(decide_model="local")
    policy = SafetyPolicy()

    synthetic_a11y = [
        {
            "tag": "#1",
            "role": "button",
            "name": "Submit",
            "value": None,
            "bounds": {"x": 100, "y": 200, "w": 80, "h": 32},
            "enabled": True,
            "focused": False,
            "is_password": False,
            "patterns": ["invoke"],
        }
    ]
    perception = {
        "mode": "background",
        "scope": "private_app",
        "frame_meta": {"width": 1280, "height": 720, "app_name": "BenchmarkApp"},
        "a11y_tree": {"app_name": "BenchmarkApp", "window_title": "Main", "elements": synthetic_a11y},
    }

    prompts = [
        "Click submit",
        "Show me where the button is",
        "Type hello world",
    ]
    records: list[dict[str, Any]] = []
    for idx in range(max(1, iterations)):
        task_id = f"bench_task_{idx}"
        turn_id = f"bench_turn_{idx}_{uuid.uuid4().hex[:6]}"
        prompt = prompts[idx % len(prompts)]
        clock = TurnClock(task_id=task_id, turn_id=turn_id)

        with clock.measure_stage("t_audio_capture_ms"):
            _ = b"\x00\x00" * 320
        with clock.measure_stage("t_stt_ms"):
            recognized = prompt
        with clock.measure_stage("t_perception_ms"):
            _ = len(synthetic_a11y)
        with clock.measure_stage("t_decide_ms"):
            decision = await router.decide(recognized, current_mode="background")

        p_dict = dict(perception)
        if decision.route == "guide":
            p_dict["mode"] = "guide"

        with clock.measure_stage("t_exec_ms"):
            async for line in provider.stream_plan_lines(recognized, p_dict):
                clock.mark_first_plan_line()
                parsed = parse_plan_line(line, a11y_elements=synthetic_a11y)
                if parsed is not None and hasattr(parsed, "command"):
                    policy.evaluate_action(parsed.command, p_dict["mode"])

        clocks = clock.finish()
        entry = recorder.record(
            task_id=task_id,
            turn_id=turn_id,
            clocks=clocks,
            extra={"provider": "demo:scripted", "decide_model": "local"},
        )
        records.append(entry)

    avg_total = sum(r["clocks"]["t_total_ms"] for r in records) / len(records)
    return {
        "iterations": len(records),
        "jsonl_path": str(target_path),
        "avg_total_ms": round(avg_total, 4),
        "records": records,
    }


def _lazy_phase2(module_name: str, argv: list[str]) -> int:
    try:
        mod = __import__(module_name, fromlist=["cli_main"])
    except ImportError as exc:
        print(
            json.dumps({"error": f"Phase 2 module {module_name} unavailable: {exc}"}),
            file=sys.stderr,
        )
        return 2
    cli_fn = getattr(mod, "cli_main", None)
    if cli_fn is None:
        print(
            json.dumps({"error": f"{module_name} does not expose cli_main"}),
            file=sys.stderr,
        )
        return 2
    return int(cli_fn(argv))


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(prog="openfall", description="Openfall AI Brain CLI")
    sub = parser.add_subparsers(dest="subcommand", required=True)

    p_serve = sub.add_parser("serve", help="Run loopback WebSocket server")
    p_serve.add_argument("--host", default=None, help="Loopback bind host (default 127.0.0.1)")
    p_serve.add_argument("--port", type=int, default=None, help="Bind port (default 8765)")

    p_bench = sub.add_parser("bench", help="Run 6-clock pipeline benchmark")
    p_bench.add_argument("--offline", action="store_true", help="Run offline with demo:scripted + local decide")
    p_bench.add_argument("--iterations", type=int, default=10, help="Number of turns to run")
    p_bench.add_argument("--out", default=None, help="Output JSONL path")

    sub.add_parser("mcp", help="Run Openfall MCP server (Phase 2)", add_help=False)
    sub.add_parser("onnx", help="Manage local ONNX STT models (Phase 2)", add_help=False)
    sub.add_parser("routines", help="Manage saved routines and app notes (Phase 2)", add_help=False)
    return parser


def main(argv: list[str] | None = None) -> int:
    raw_argv = list(sys.argv[1:] if argv is None else argv)
    if raw_argv:
        head = raw_argv[0]
        rest = raw_argv[1:]
        if head == "mcp":
            return _lazy_phase2("openfall_brain.mcp_server.server", rest)
        if head == "onnx":
            return _lazy_phase2("openfall_brain.audio.local_onnx", rest)
        if head == "routines":
            return _lazy_phase2("openfall_brain.routines.store", rest)

    parser = build_parser()
    args = parser.parse_args(raw_argv)

    if args.subcommand == "serve":
        cfg: BrainConfig = load_config()
        if args.host is not None:
            cfg.ws_host = validate_loopback_host(args.host)
        if args.port is not None:
            cfg.ws_port = int(args.port)
        from openfall_brain.server.ws_server import serve_forever

        try:
            asyncio.run(serve_forever(cfg))
        except KeyboardInterrupt:
            return 0
        return 0

    if args.subcommand == "bench":
        if not args.offline:
            print("Only --offline benchmark mode is supported without live credentials.", file=sys.stderr)
            return 2
        summary = asyncio.run(run_offline_bench(iterations=args.iterations, out_path=args.out))
        print(
            json.dumps(
                {
                    "iterations": summary["iterations"],
                    "jsonl_path": summary["jsonl_path"],
                    "avg_total_ms": summary["avg_total_ms"],
                },
                indent=2,
            )
        )
        return 0

    return 2


if __name__ == "__main__":
    raise SystemExit(main())

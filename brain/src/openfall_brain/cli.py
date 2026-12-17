"""Openfall Brain CLI (`serve`, `bench`, `doctor`, `replay`, `models`, and lazy Phase 2 `mcp`, `onnx`, `routines`)."""

from __future__ import annotations

import argparse
import asyncio
import importlib
import json
import math
import platform
import sys
import tempfile
import time
import uuid
from pathlib import Path
from typing import Any

import httpx

from openfall_brain.clock import ClockRecorder, TurnClock
from openfall_brain.commands import parse_plan_line
from openfall_brain.config import BrainConfig, load_config, validate_loopback_host, validate_loopback_url
from openfall_brain.decide.router import DecideRouter
from openfall_brain.protocol import find_protocol_schema_path
from openfall_brain.providers.demo import DemoScriptedProvider
from openfall_brain.providers.discover import discover_local_models
from openfall_brain.routines import RoutineStore, replay_routine
from openfall_brain.safety.policy import SafetyPolicy
from openfall_brain.safety.redact import scrub_text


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


async def _probe_endpoint(
    client: httpx.AsyncClient,
    name: str,
    url: str,
    *,
    headers: dict[str, str] | None = None,
) -> dict[str, Any]:
    t0 = time.perf_counter()
    try:
        resp = await client.get(url, headers=headers or {})
        ms = round((time.perf_counter() - t0) * 1000.0, 2)
        if 200 <= resp.status_code < 400:
            return {"status": "ok", "http_status": resp.status_code, "latency_ms": ms}
        return {"status": "http_error", "http_status": resp.status_code, "latency_ms": ms}
    except Exception as exc:
        ms = round((time.perf_counter() - t0) * 1000.0, 2)
        return {"status": "unreachable", "error": scrub_text(str(exc)), "latency_ms": ms}


async def run_doctor(
    *,
    ping: bool = False,
    config: BrainConfig | None = None,
    http_client: httpx.AsyncClient | None = None,
    routine_store: RoutineStore | None = None,
) -> dict[str, Any]:
    """Run local environment, schema, keyring-env, ONNX, routine, and optional provider ping checks."""
    cfg = config or load_config()
    store = routine_store or RoutineStore()

    deps: dict[str, bool] = {}
    for mod_name in ("httpx", "websockets", "jsonschema", "numpy", "PIL"):
        try:
            importlib.import_module(mod_name)
            deps[mod_name] = True
        except ImportError:
            deps[mod_name] = False

    schema_ok = False
    schema_path = find_protocol_schema_path()
    try:
        import jsonschema

        raw_schema = json.loads(schema_path.read_text(encoding="utf-8"))
        jsonschema.Draft202012Validator.check_schema(raw_schema)
        schema_ok = True
    except Exception:
        schema_ok = False

    configured_keys = [
        name
        for name in ("openai", "anthropic", "gemini", "openrouter")
        if cfg.get_api_key(name) is not None
    ]

    onnx_models: list[str] = []
    try:
        from openfall_brain.audio.local_onnx import SUPPORTED_MODELS

        onnx_models = sorted(SUPPORTED_MODELS.keys())
    except Exception:
        onnx_models = []

    owns_client = http_client is None
    client = http_client or httpx.AsyncClient(timeout=5.0)
    try:
        local_models = await discover_local_models(cfg, client=client)
        pings: dict[str, Any] = {}
        if ping:
            openai_key = cfg.get_api_key("openai")
            anthropic_key = cfg.get_api_key("anthropic")
            gemini_key = cfg.get_api_key("gemini")
            openrouter_key = cfg.get_api_key("openrouter")

            pings["openai"] = (
                await _probe_endpoint(
                    client,
                    "openai",
                    f"{cfg.openai_base_url.rstrip('/')}/models",
                    headers={"Authorization": f"Bearer {openai_key}"},
                )
                if openai_key
                else {"status": "no_key"}
            )
            pings["anthropic"] = (
                await _probe_endpoint(
                    client,
                    "anthropic",
                    f"{cfg.anthropic_base_url.rstrip('/')}/models",
                    headers={"x-api-key": anthropic_key, "anthropic-version": "2023-06-01"},
                )
                if anthropic_key
                else {"status": "no_key"}
            )
            pings["gemini"] = (
                await _probe_endpoint(
                    client,
                    "gemini",
                    f"{cfg.gemini_base_url.rstrip('/')}/models",
                    headers={"x-goog-api-key": gemini_key},
                )
                if gemini_key
                else {"status": "no_key"}
            )
            pings["openrouter"] = (
                await _probe_endpoint(
                    client,
                    "openrouter",
                    f"{cfg.openrouter_base_url.rstrip('/')}/models",
                    headers={"Authorization": f"Bearer {openrouter_key}"},
                )
                if openrouter_key
                else {"status": "no_key"}
            )
            pings["ollama"] = await _probe_endpoint(
                client,
                "ollama",
                f"{validate_loopback_url(cfg.ollama_base_url).rstrip('/')}/models",
            )
            pings["lmstudio"] = await _probe_endpoint(
                client,
                "lmstudio",
                f"{validate_loopback_url(cfg.lmstudio_base_url).rstrip('/')}/models",
            )
    finally:
        if owns_client:
            await client.aclose()

    report: dict[str, Any] = {
        "ok": all(deps.values()) and schema_ok,
        "python": platform.python_version(),
        "dependencies": deps,
        "protocol_schema": {"valid": schema_ok, "path": str(schema_path)},
        "configured_providers": configured_keys,
        "onnx_models": onnx_models,
        "routines_count": len(store.list_routines()),
        "proposals_count": len(store.list_proposals()),
        "local_models": local_models,
    }
    if ping:
        report["pings"] = pings
    return report


def run_replay_cli(
    *,
    routine_name: str | None = None,
    trace_path: str | Path | None = None,
    a11y_path: str | Path | None = None,
    mode: str = "dry_run",
    root_dir: str | Path | None = None,
) -> dict[str, Any]:
    """Replay either a semantic routine or summarize a recorded 6-clock telemetry JSONL trace."""
    if trace_path is not None:
        path = Path(trace_path)
        if not path.is_file():
            raise FileNotFoundError(f"Telemetry trace not found: {path}")
        totals: list[float] = []
        turns = 0
        for line in path.read_text(encoding="utf-8").splitlines():
            if not line.strip():
                continue
            rec = json.loads(line)
            clocks = rec.get("clocks", rec)
            if "t_total_ms" in clocks:
                totals.append(float(clocks["t_total_ms"]))
            turns += 1
        totals.sort()
        n = len(totals)
        p50 = totals[n // 2] if n else 0.0
        p95 = totals[min(n - 1, max(0, int(math.ceil(0.95 * n)) - 1))] if n else 0.0
        return {
            "kind": "trace",
            "trace_path": str(path),
            "turns": turns,
            "avg_total_ms": round(sum(totals) / n, 4) if n else 0.0,
            "p50_total_ms": round(p50, 4),
            "p95_total_ms": round(p95, 4),
            "max_total_ms": round(max(totals), 4) if n else 0.0,
        }

    if not routine_name:
        raise ValueError("Specify a routine name or --trace <path.jsonl>")

    elements: list[dict[str, Any]] = []
    if a11y_path is not None:
        raw_a11y = json.loads(Path(a11y_path).read_text(encoding="utf-8"))
        if isinstance(raw_a11y, dict):
            elements = list(raw_a11y.get("elements") or [])
        elif isinstance(raw_a11y, list):
            elements = list(raw_a11y)

    store = RoutineStore(root_dir=root_dir)
    steps = replay_routine(routine_name, elements, mode, SafetyPolicy(), store=store)
    return {
        "kind": "routine",
        "routine": routine_name,
        "mode": mode,
        "step_count": len(steps),
        "steps": steps,
    }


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

    p_doc = sub.add_parser("doctor", help="Diagnose Openfall environment, protocol, and provider health")
    p_doc.add_argument("--ping", action="store_true", help="Actively ping configured providers and local daemons")

    p_rep = sub.add_parser("replay", help="Replay a semantic routine or summarize a 6-clock JSONL trace")
    p_rep.add_argument("routine_name", nargs="?", default=None, help="Saved routine name")
    p_rep.add_argument("--trace", default=None, help="Path to 6-clock telemetry JSONL file")
    p_rep.add_argument("--a11y", default=None, help="Optional A11y elements JSON file")
    p_rep.add_argument("--mode", default="dry_run", choices=["dry_run", "background", "guide", "drive"])
    p_rep.add_argument("--root", default=None, help="Override ~/.openfall root directory")

    p_models = sub.add_parser("models", help="Inspect/discover AI models")
    models_sub = p_models.add_subparsers(dest="models_cmd", required=True)
    models_sub.add_parser("discover", help="Discover local Ollama and LM Studio models")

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

    if args.subcommand == "doctor":
        report = asyncio.run(run_doctor(ping=bool(args.ping)))
        print(json.dumps(report, indent=2))
        return 0 if report.get("ok") else 1

    if args.subcommand == "replay":
        try:
            out = run_replay_cli(
                routine_name=args.routine_name,
                trace_path=args.trace,
                a11y_path=args.a11y,
                mode=args.mode,
                root_dir=args.root,
            )
            print(json.dumps(out, indent=2))
            return 0
        except (ValueError, FileNotFoundError, LookupError) as exc:
            print(json.dumps({"error": scrub_text(str(exc))}), file=sys.stderr)
            return 1

    if args.subcommand == "models" and args.models_cmd == "discover":
        models = asyncio.run(discover_local_models())
        print(json.dumps(models))
        return 0

    return 2


if __name__ == "__main__":
    raise SystemExit(main())

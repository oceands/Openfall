"""6-clock turn latency tracker and JSONL telemetry recorder."""

from __future__ import annotations

import json
import time
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

from openfall_brain.protocol import now_ts_ns

CLOCK_FIELDS: tuple[str, ...] = (
    "t_audio_capture_ms",
    "t_stt_ms",
    "t_perception_ms",
    "t_decide_ms",
    "t_plan_first_line_ms",
    "t_exec_ms",
    "t_total_ms",
)


@dataclass
class TurnClock:
    """Measures the 6 Openfall turn clocks using ``time.perf_counter_ns()``."""

    task_id: str
    turn_id: str
    _start_ns: int = field(default_factory=time.perf_counter_ns)
    _stage_ms: dict[str, float] = field(default_factory=dict)

    def _elapsed_ms(self, start_ns: int, end_ns: int | None = None) -> float:
        now = time.perf_counter_ns() if end_ns is None else end_ns
        return max(0.0, (now - start_ns) / 1_000_000.0)

    def set_stage_ms(self, name: str, ms: float) -> None:
        if name not in CLOCK_FIELDS:
            raise ValueError(f"Unknown clock field: {name}")
        self._stage_ms[name] = round(max(0.0, float(ms)), 4)

    def measure_stage(self, name: str) -> "_StageTimer":
        return _StageTimer(self, name)

    def mark_first_plan_line(self) -> None:
        if "t_plan_first_line_ms" not in self._stage_ms:
            self._stage_ms["t_plan_first_line_ms"] = round(
                self._elapsed_ms(self._start_ns), 4
            )

    def finish(self) -> dict[str, float]:
        total = self._stage_ms.get("t_total_ms")
        if total is None:
            total = round(self._elapsed_ms(self._start_ns), 4)
        metrics: dict[str, float] = {
            "t_audio_capture_ms": round(self._stage_ms.get("t_audio_capture_ms", 0.0), 4),
            "t_stt_ms": round(self._stage_ms.get("t_stt_ms", 0.0), 4),
            "t_perception_ms": round(self._stage_ms.get("t_perception_ms", 0.0), 4),
            "t_decide_ms": round(self._stage_ms.get("t_decide_ms", 0.0), 4),
            "t_plan_first_line_ms": round(self._stage_ms.get("t_plan_first_line_ms", 0.0), 4),
            "t_exec_ms": round(self._stage_ms.get("t_exec_ms", 0.0), 4),
            "t_total_ms": total,
        }
        return metrics


class _StageTimer:
    def __init__(self, clock: TurnClock, name: str) -> None:
        self._clock = clock
        self._name = name
        self._t0 = 0

    def __enter__(self) -> "_StageTimer":
        self._t0 = time.perf_counter_ns()
        return self

    def __exit__(self, exc_type: Any, exc: Any, tb: Any) -> None:
        elapsed = max(0.0, (time.perf_counter_ns() - self._t0) / 1_000_000.0)
        self._clock.set_stage_ms(self._name, elapsed)


class ClockRecorder:
    """Appends 6-clock telemetry JSONL records to disk."""

    def __init__(self, path: str | Path) -> None:
        self.path = Path(path)

    def record(
        self,
        *,
        task_id: str,
        turn_id: str,
        clocks: dict[str, float],
        extra: dict[str, Any] | None = None,
    ) -> dict[str, Any]:
        entry: dict[str, Any] = {
            "task_id": task_id,
            "turn_id": turn_id,
            "ts_ns": now_ts_ns(),
            "clocks": clocks,
        }
        if extra:
            entry["meta"] = extra
        self.path.parent.mkdir(parents=True, exist_ok=True)
        with self.path.open("a", encoding="utf-8") as fh:
            fh.write(json.dumps(entry, separators=(",", ":")) + "\n")
        return entry

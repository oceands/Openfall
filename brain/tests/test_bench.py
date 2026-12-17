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

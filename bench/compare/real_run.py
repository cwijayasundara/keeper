#!/usr/bin/env python3
"""Real-model concurrent run: same Fireworks model, same prompt, N concurrent requests.

Drives each implementation with examples/loadtest.rs (--scenario e2e) using the real
Fireworks deepseek-v4p1-flash-1214 model and the same "reply ok, no tools" prompt.

Usage (repo root, benchmark venv python):
  bench/deepagents_ref/.venv/bin/python bench/compare/real_run.py --count 100 --concurrency 100 --workers 4
Writes docs/perf/2026-12-28-real-model-100.json (merged by impl/workers/count/concurrency).
"""
from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench/compare"))

from bench import LOADTEST_BIN, Server, parse_harness, ps_rss_kb  # noqa: E402, F401

OUT = REPO / "docs/perf/2026-12-28-real-model-100.json"


def run_one(impl: str, count: int, concurrency: int, workers: int, message: str, deadline: int = 900) -> dict[str, Any]:
    port = 8850 if impl == "rust" else 8851
    srv = Server(impl, REPO / f"data/bench-real-{impl}-c{concurrency}-w{workers}", port, workers=workers, provider="fireworks")
    srv.start()
    cmd = [
        str(LOADTEST_BIN), "--base", srv.base, "--scenario", "e2e",
        "--concurrency", str(concurrency), "--count", str(count),
        "--message", message, "--deadline-secs", str(deadline),
    ]
    t0 = time.perf_counter()
    out = ""
    err = None
    try:
        out = subprocess.check_output(cmd, text=True, timeout=deadline + 120, stderr=subprocess.STDOUT)
    except subprocess.CalledProcessError as e:
        out = e.output or ""
        err = f"loadtest exited {e.returncode}"
    wall = time.perf_counter() - t0
    srv.sampler.stop()
    rec = {
        "impl": impl, "provider": "fireworks", "count": count, "concurrency": concurrency, "workers": workers,
        "model": "accounts/fireworks/models/deepseek-v4p1-flash-1214",
        "message": message,
        "harness_wall_s": round(wall, 3),
        "cold_start_ms": round(srv.cold_start_ms, 1),
        "rss_idle_mb": round(srv.rss_idle_mb, 1),
        "rss_peak_mb": round(srv.peak_rss_mb(), 1),
        "cpu_s": round(srv.cpu_s(), 2),
        "error": err,
        **parse_harness(out),
    }
    print(out)
    srv.stop()
    return rec


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--count", type=int, default=100)
    ap.add_argument("--concurrency", type=int, default=100)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--impls", default="rust,python")
    ap.add_argument("--message", default="Load test ping {i}. Reply with exactly: ok {i}. Do not call any tools.")
    args = ap.parse_args()

    existing: dict[str, Any] = {}
    if OUT.exists():
        existing = json.loads(OUT.read_text())
    rows = existing.get("runs", [])
    for impl in [s.strip() for s in args.impls.split(",")]:
        rec = run_one(impl, args.count, args.concurrency, args.workers, args.message)
        rows = [r for r in rows if not (r["impl"] == rec["impl"] and r["count"] == rec["count"]
                                        and r["concurrency"] == rec["concurrency"] and r["workers"] == rec["workers"])]
        rows.append(rec)
    OUT.write_text(json.dumps({
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "note": "Real Fireworks model, same prompt on both implementations, e2e scenario (post -> terminal run), fresh data dir per run.",
        "runs": rows,
    }, indent=2) + "\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Real-model concurrent run: same Fireworks model, same prompt, N concurrent requests.

Drives each implementation with examples/loadtest.rs (--scenario e2e) using the real
Fireworks deepseek-v4p1-flash-1214 model and the same "reply ok, no tools" prompt.
With --repeats N each repeat uses a fresh server + data dir and the results keep the
median and min-max range (provider latency drifts between runs, so ranges matter).

Usage (repo root, benchmark venv python):
  bench/deepagents_ref/.venv/bin/python bench/compare/real_run.py --count 100 --concurrency 100 --workers 4 --repeats 3
  bench/deepagents_ref/.venv/bin/python bench/compare/real_run.py --count 100 --concurrency 100 --workers 16 --repeats 3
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

from bench import LOADTEST_BIN, Server, parse_harness, ps_rss_kb, wait_for_ports  # noqa: E402, F401

OUT = REPO / "docs/perf/2026-12-28-real-model-100.json"


def median(xs: list[float]) -> float:
    xs = sorted(xs)
    n = len(xs)
    if n == 0:
        return 0.0
    m = n // 2
    return float(xs[m]) if n % 2 else (float(xs[m - 1]) + float(xs[m])) / 2


def run_once(impl: str, count: int, concurrency: int, workers: int, message: str, rep: int, deadline: int = 900) -> dict[str, Any]:
    port = 8850 if impl == "rust" else 8851
    srv = Server(impl, REPO / f"data/bench-real-{impl}-c{concurrency}-w{workers}-r{rep}", port, workers=workers, provider="fireworks")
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
    parsed = parse_harness(out)
    e2e = parsed.get("e2e", {})
    # token totals from the server's run records (best effort; both APIs expose input/output tokens on /api/runs)
    tokens = {"input": 0, "output": 0, "runs": 0}
    try:
        import httpx as _hx
        with _hx.Client(base_url=srv.base, timeout=30) as _c:
            runs = _c.get(f"/api/runs?limit={count + 16}").json()
        for rr in runs if isinstance(runs, list) else []:
            if rr.get("status") in ("done", "failed", "aborted", "deferred", "interrupted"):
                tokens["input"] += int(rr.get("input_tokens") or 0)
                tokens["output"] += int(rr.get("output_tokens") or 0)
                tokens["runs"] += 1
    except Exception:
        pass
    rec = {
        "impl": impl, "provider": "fireworks", "count": count, "concurrency": concurrency, "workers": workers,
        "model": "accounts/fireworks/models/deepseek-v4p1-flash-1214",
        "repeat": rep,
        "message": message,
        "harness_wall_s": round(wall, 3),
        "cold_start_ms": round(srv.cold_start_ms, 1),
        "rss_idle_mb": round(srv.rss_idle_mb, 1),
        "rss_peak_mb": round(srv.peak_rss_mb(), 1),
        "cpu_s": round(srv.cpu_s(), 2),
        "error": err,
        "e2e": e2e,
        "tokens": {**tokens,
                   "avg_input_tokens": round(tokens["input"] / tokens["runs"], 1) if tokens["runs"] else 0,
                   "avg_output_tokens": round(tokens["output"] / tokens["runs"], 1) if tokens["runs"] else 0},
    }
    print(out)
    srv.stop()
    return rec


def summarize(impl: str, count: int, concurrency: int, workers: int, message: str, runs: list[dict[str, Any]]) -> dict[str, Any]:
    ok = [r for r in runs if r.get("e2e")]
    walls = [r["e2e"]["total_wall_s"] for r in ok]
    p50s = [r["e2e"]["p50_ms"] for r in ok]
    p95s = [r["e2e"]["p95_ms"] for r in ok]
    rsss = [r["rss_peak_mb"] for r in ok]
    cpus = [r["cpu_s"] for r in ok]

    def med(xs):
        return median(xs) if xs else 0.0

    def rng(xs):
        return [round(min(xs), 3), round(max(xs), 3)] if xs else [0, 0]

    wall_med = med(walls)
    return {
        "impl": impl, "provider": "fireworks", "count": count, "concurrency": concurrency, "workers": workers,
        "model": "accounts/fireworks/models/deepseek-v4p1-flash-1214",
        "message": message,
        "repeats": len(runs),
        "failed_repeats": sum(1 for r in runs if r.get("error") or not r.get("e2e")),
        "e2e": {
            "sessions": count,
            "completed": med([r["e2e"]["completed"] for r in ok]) if ok else 0,
            "errors": sum(r["e2e"]["errors"] for r in ok),
            "enqueue_phase_s": round(med([r["e2e"]["enqueue_phase_s"] for r in ok]), 3),
            "total_wall_s": round(wall_med, 2),
            "runs_per_s": round((count / wall_med) if wall_med else 0, 2),
            "total_model_calls": med([r["e2e"]["total_model_calls"] for r in ok]) if ok else 0,
            "avg_calls_per_run": round(med([r["e2e"]["avg_calls_per_run"] for r in ok]), 2) if ok else 0,
            "p50_ms": round(med(p50s)),
            "p95_ms": round(med(p95s)),
            "p99_ms": round(med([r["e2e"]["p99_ms"] for r in ok])) if ok else 0,
            "max_ms": round(med([r["e2e"]["max_ms"] for r in ok])) if ok else 0,
        },
        "rss_idle_mb": round(med([r["rss_idle_mb"] for r in runs]), 1),
        "rss_peak_mb": round(med(rsss), 1),
        "cpu_s": round(med(cpus), 2),
        "cold_start_ms": round(med([r["cold_start_ms"] for r in runs]), 1),
        "ranges": {
            "wall_s": rng(walls),
            "runs_per_s": rng([count / w for w in walls]) if walls else [0, 0],
            "p50_ms": rng(p50s),
            "p95_ms": rng(p95s),
            "rss_peak_mb": rng(rsss),
            "cpu_s": rng(cpus),
        },
        "raw_runs": runs,
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--count", type=int, default=100)
    ap.add_argument("--concurrency", type=int, default=100)
    ap.add_argument("--workers", type=int, default=4)
    ap.add_argument("--repeats", type=int, default=1)
    ap.add_argument("--impls", default="rust,python")
    ap.add_argument("--message", default="Load test ping {i}. Reply with exactly: ok {i}. Do not call any tools.")
    args = ap.parse_args()

    existing: dict[str, Any] = {}
    if OUT.exists():
        existing = json.loads(OUT.read_text())
    rows = existing.get("runs", [])
    for impl in [s.strip() for s in args.impls.split(",")]:
        raw = []
        for rep in range(args.repeats):
            if args.count >= 500 or rep > 0:
                wait_for_ports(threshold=2500, max_wait=90)  # client sockets sit in TIME_WAIT after 1,000-connection runs
            raw.append(run_once(impl, args.count, args.concurrency, args.workers, args.message, rep))
            print(f"PROGRESS {impl} repeat {rep + 1}/{args.repeats} done", flush=True)
        rec = summarize(impl, args.count, args.concurrency, args.workers, args.message, raw)
        rows = [r for r in rows if not (r["impl"] == rec["impl"] and r["count"] == rec["count"]
                                        and r["concurrency"] == rec["concurrency"] and r["workers"] == rec["workers"])]
        rows.append(rec)
        print("SUMMARY " + json.dumps({k: rec[k] for k in ("impl", "workers", "repeats", "e2e", "rss_peak_mb", "cpu_s", "ranges")}))
    OUT.write_text(json.dumps({
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "note": "Real Fireworks model, same prompt on both implementations, e2e scenario (post -> terminal run), fresh server + data dir per repeat; medians and min-max ranges across repeats.",
        "runs": rows,
    }, indent=2) + "\n")
    print(f"wrote {OUT}")
    return 0


if __name__ == "__main__":
    sys.exit(main())

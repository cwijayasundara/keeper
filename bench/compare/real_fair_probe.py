#!/usr/bin/env python3
"""Controlled real-model per-call probe: Rust vs Python (asyncio) vs Python (threads).

Interleaves single-message calls across the three servers (rotating order every round) so
provider drift cancels out, and records each run's wall time and token usage from the
servers' own run records. This answers the question the 100/1,000-concurrent runs leave
open: is a wall-time difference between arms a runtime difference or a difference in what
each harness asks the model to do (tokens incl. reasoning)?

Usage: bench/deepagents_ref/.venv/bin/python bench/compare/real_fair_probe.py --rounds 18
Writes docs/perf/2026-12-28-real-fair-probe.json.
"""
from __future__ import annotations

import argparse
import json
import statistics
import sys
import time
from pathlib import Path
from typing import Any

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench/compare"))

import httpx  # noqa: E402

from bench import Server  # noqa: E402

OUT = REPO / "docs/perf/2026-12-28-real-fair-probe.json"
TERMINAL = ("done", "failed", "aborted", "deferred", "interrupted")
PROMPT = "Load test ping {i}. Reply with exactly: ok {i}. Do not call any tools."


def run_one(client: httpx.Client, last_id: dict[str, str], arm: str, i: int) -> dict[str, Any]:
    sid = client.post("/api/sessions", json={"title": f"fair-{i}"}).json()["id"]
    text = PROMPT.format(i=i)
    t0 = time.perf_counter()
    r = client.post(f"/api/sessions/{sid}/messages", json={"text": text})
    r.raise_for_status()
    deadline = time.time() + 120
    while time.time() < deadline:
        runs = client.get("/api/runs?limit=1").json()
        if runs:
            rr = runs[0]
            if rr["session_id"] == sid and rr["id"] != last_id.get(arm) and rr["status"] in TERMINAL:
                last_id[arm] = rr["id"]
                return {
                    "round": i,
                    "arm": arm,
                    "wall_ms": round((time.perf_counter() - t0) * 1000, 1),
                    "status": rr["status"],
                    "input_tokens": rr.get("input_tokens", 0),
                    "output_tokens": rr.get("output_tokens", 0),
                    "model_calls": rr.get("model_calls", 0),
                }
        time.sleep(0.003)
    raise TimeoutError(f"{arm} round {i}: run did not finish")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--rounds", type=int, default=18)
    ap.add_argument("--arms", default="rust,python,python-mt")
    args = ap.parse_args()
    arms = [a.strip() for a in args.arms.split(",")]

    ports = {"rust": 8890, "python": 8891, "python-mt": 8892}
    servers: dict[str, Server] = {}
    clients: dict[str, httpx.Client] = {}
    for a in arms:
        srv = Server(a, REPO / f"data/bench-fair-{a}", ports[a], workers=4, provider="fireworks")
        srv.start()
        servers[a] = srv
        clients[a] = httpx.Client(base_url=srv.base, timeout=120)

    samples: list[dict[str, Any]] = []
    last_id: dict[str, str] = {}
    try:
        for i in range(args.rounds):
            order = arms[i % len(arms):] + arms[: i % len(arms)]  # rotate first arm each round
            for a in order:
                s = run_one(clients[a], last_id, a, i)
                samples.append(s)
                print(json.dumps(s), flush=True)
    finally:
        for srv in servers.values():
            srv.stop()

    out: dict[str, Any] = {
        "model": "accounts/fireworks/models/deepseek-v4p1-flash-1214",
        "prompt": PROMPT,
        "rounds": args.rounds,
        "note": "single-message sessions, rotating arm order each round (provider drift cancels); tokens read from each server's own run record",
        "samples": samples,
        "summary": {},
    }
    for a in arms:
        xs = [s for s in samples if s["arm"] == a and s["status"] == "done"]
        walls = [s["wall_ms"] for s in xs]
        outs = [s["output_tokens"] for s in xs]
        ins = [s["input_tokens"] for s in xs]
        out["summary"][a] = {
            "n": len(xs),
            "wall_p50_ms": round(statistics.median(walls), 1),
            "wall_mean_ms": round(statistics.mean(walls), 1),
            "wall_min_ms": round(min(walls), 1),
            "wall_max_ms": round(max(walls), 1),
            "input_tokens_median": statistics.median(ins),
            "output_tokens_median": statistics.median(outs),
            "output_tokens_mean": round(statistics.mean(outs), 1),
            "output_tokens_min": min(outs),
            "output_tokens_max": max(outs),
        }
    # paired per-round comparison vs rust
    if "rust" in arms:
        for a in arms:
            if a == "rust":
                continue
            diffs = []
            tok_diffs = []
            for r in range(args.rounds):
                rr = next((s for s in samples if s["arm"] == "rust" and s["round"] == r), None)
                aa = next((s for s in samples if s["arm"] == a and s["round"] == r), None)
                if rr and aa and rr["status"] == aa["status"] == "done":
                    diffs.append(aa["wall_ms"] - rr["wall_ms"])
                    tok_diffs.append(aa["output_tokens"] - rr["output_tokens"])
            if diffs:
                out["summary"][f"{a}_minus_rust"] = {
                    "n_pairs": len(diffs),
                    "wall_diff_median_ms": round(statistics.median(diffs), 1),
                    "wall_diff_mean_ms": round(statistics.mean(diffs), 1),
                    "output_token_diff_median": statistics.median(tok_diffs),
                    "output_token_diff_mean": round(statistics.mean(tok_diffs), 1),
                }

    OUT.write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps(out["summary"], indent=1))
    print("wrote", OUT)
    return 0


if __name__ == "__main__":
    sys.exit(main())

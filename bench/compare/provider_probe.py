#!/usr/bin/env python3
"""Equal-request provider probe: same messages/tools/sampling through both client stacks.

Runs, interleaved in rounds to cancel provider drift:
  * Rust: `examples/provider_probe` — rig's OpenAI-compatible client (the one Keeper uses)
  * Python: LangChain `ChatFireworks` with the same settings Keeper's rig request has
    (streaming, no explicit temperature), same system + user message, no tools

Writes docs/perf/2026-12-28-equal-request-probe.json.

Usage (repo root):
  bench/deepagents_ref/.venv/bin/python bench/compare/provider_probe.py --calls 10 --rounds 3
"""
from __future__ import annotations

import argparse
import json
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
OUT = REPO / "docs/perf/2026-12-28-equal-request-probe.json"
RUST_BIN = REPO / "target/release/examples/provider_probe"
MODEL = "accounts/fireworks/models/deepseek-v4p1-flash-1214"
SYSTEM = "You are a helpful assistant. Reply with the exact text requested and nothing else."
USER = "Reply with exactly: ok 7. Do not call any tools."


def env_with_key() -> dict[str, str]:
    env = os.environ.copy()
    if "FIREWORKS_API_KEY" not in env or not env["FIREWORKS_API_KEY"]:
        for line in (REPO / ".env").read_text().splitlines():
            k, _, v = line.strip().partition("=")
            if k == "FIREWORKS_API_KEY" and v:
                env["FIREWORKS_API_KEY"] = v.strip().strip('"').strip("'")
    return env


def run_rust(n: int, env: dict[str, str]) -> dict:
    out = subprocess.check_output([str(RUST_BIN), "--n", str(n)], text=True, env=env)
    return json.loads(out.strip().splitlines()[-1])


def run_python(n: int, env: dict[str, str]) -> dict:
    os.environ["FIREWORKS_API_KEY"] = env["FIREWORKS_API_KEY"]
    import asyncio

    sys.path.insert(0, str(REPO / "bench/deepagents_ref"))
    from langchain_core.messages import HumanMessage, SystemMessage
    from langchain_fireworks import ChatFireworks

    model = ChatFireworks(model=MODEL, fireworks_api_key=env["FIREWORKS_API_KEY"], streaming=True, max_retries=2, timeout=60)
    msgs = [SystemMessage(content=SYSTEM), HumanMessage(content=USER)]
    lat: list[float] = []
    in_tok = out_tok = calls = 0

    async def main():
        nonlocal in_tok, out_tok, calls
        for _ in range(n):
            t0 = time.perf_counter()
            try:
                r = await model.ainvoke(msgs)
                lat.append((time.perf_counter() - t0) * 1000)
                um = getattr(r, "usage_metadata", None) or {}
                in_tok += int(um.get("input_tokens", 0) or 0)
                out_tok += int(um.get("output_tokens", 0) or 0)
                calls += 1
            except Exception as e:  # noqa: BLE001
                print("call failed:", e, file=sys.stderr)

    asyncio.run(main())
    lat.sort()
    p = lambda q: lat[min(len(lat) - 1, int(round((len(lat) - 1) * q)))] if lat else 0.0
    return {
        "impl": "python-chatfireworks", "n": n, "calls": calls,
        "p50_ms": round(p(0.5), 1), "p95_ms": round(p(0.95), 1),
        "mean_ms": round(statistics.mean(lat), 1) if lat else 0.0,
        "min_ms": round(lat[0], 1) if lat else 0.0, "max_ms": round(lat[-1], 1) if lat else 0.0,
        "input_tokens": in_tok // max(calls, 1), "output_tokens": out_tok // max(calls, 1),
    }


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--calls", type=int, default=10, help="calls per impl per round")
    ap.add_argument("--rounds", type=int, default=3)
    args = ap.parse_args()
    env = env_with_key()
    if not RUST_BIN.exists():
        raise SystemExit("build examples/provider_probe first: cargo build --release --example provider_probe")
    rows = {"rust-rig": [], "python-chatfireworks": []}
    for r in range(args.rounds):
        # alternate order each round to cancel drift
        order = [("rust", run_rust), ("python", run_python)] if r % 2 == 0 else [("python", run_python), ("rust", run_rust)]
        for name, fn in order:
            rec = fn(args.calls, env)
            rec["round"] = r + 1
            key = rec["impl"]
            rows[key].append(rec)
            print(json.dumps(rec), flush=True)

    def agg(recs: list[dict]) -> dict:
        p50 = statistics.median([x["p50_ms"] for x in recs])
        return {
            "rounds": len(recs),
            "calls_per_round": recs[0]["n"],
            "p50_ms_median": round(p50, 1),
            "p50_ms_range": [min(x["p50_ms"] for x in recs), max(x["p50_ms"] for x in recs)],
            "p95_ms_median": round(statistics.median([x["p95_ms"] for x in recs]), 1),
            "input_tokens": recs[-1]["input_tokens"],
            "output_tokens_mean": round(statistics.mean([x["output_tokens"] for x in recs]), 1),
            "output_tokens_range": [min(x["output_tokens"] for x in recs), max(x["output_tokens"] for x in recs)],
        }

    out = {
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%S%z"),
        "note": "Identical messages, no tools, same model; Rust=rig OpenAI-compatible client, Python=ChatFireworks (streaming, no explicit temperature). Interleaved rounds to cancel provider drift.",
        "model": MODEL,
        "system": SYSTEM,
        "user": USER,
        "summary": {k: agg(v) for k, v in rows.items()},
        "rounds": rows,
    }
    OUT.write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps(out["summary"], indent=1))
    print("wrote", OUT)
    return 0


if __name__ == "__main__":
    sys.exit(main())

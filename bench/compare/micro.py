#!/usr/bin/env python3
"""Micro-measurements for the "where the time goes" section.

1. HTTP round-trip p50 of each running server (GET /healthz, 200 sequential calls).
2. Python in-process: Deep Agents graph invoke (mock model), and SQLite claim+finish.

Run (repo root): bench/deepagents_ref/.venv/bin/python bench/compare/micro.py
Writes docs/perf/2026-12-28-micro.json.
"""
from __future__ import annotations

import json
import os
import statistics
import subprocess
import sys
import time
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench/deepagents_ref"))
sys.path.insert(0, str(REPO / "bench/compare"))

import httpx  # noqa: E402

from bench import Server  # noqa: E402


def p50(xs: list[float], q: float) -> float:
    xs = sorted(xs)
    return xs[min(len(xs) - 1, int(round((len(xs) - 1) * q)))]


def main() -> int:
    out: dict = {}
    # ---- HTTP round trip
    for impl, port in (("rust", 8840), ("python", 8841)):
        srv = Server(impl, REPO / f"data/bench-{impl}-micro", port, workers=4)
        srv.start()
        c = httpx.Client(base_url=srv.base, timeout=10)
        for _ in range(20):
            c.get("/healthz")
        lats = []
        for _ in range(200):
            t0 = time.perf_counter()
            c.get("/healthz")
            lats.append((time.perf_counter() - t0) * 1000)
        sleep_lats = []
        for _ in range(100):
            t0 = time.perf_counter()
            time.sleep(0.002)
            sleep_lats.append((time.perf_counter() - t0) * 1000)
        out[f"http_healthz_{impl}"] = {"p50_ms": round(statistics.median(lats), 2), "p95_ms": round(p50(lats, 0.95), 2)}
        srv.stop()
    out["harness_poll_sleep_p50_ms"] = round(statistics.median(sleep_lats), 2)

    # ---- Python in-process components
    from deepagents_ref.agent import DeepAgentHarness
    from deepagents_ref.db import Store
    from deepagents_ref.models import MockChatModel

    model = MockChatModel()
    t0 = time.perf_counter()
    harness = DeepAgentHarness(model)
    out["python_deepagents_compile_ms"] = round((time.perf_counter() - t0) * 1000, 2)

    import asyncio

    async def bench_agent() -> list[float]:
        lat = []
        for i in range(60):
            t0 = time.perf_counter()
            await harness.run(f"micro-{i}", "hello")
            lat.append((time.perf_counter() - t0) * 1000)
        return lat

    lats = asyncio.run(bench_agent())
    out["python_deepagents_invoke_mock_ms"] = {"p50_ms": round(statistics.median(lats), 2), "p95_ms": round(p50(lats, 0.95), 2)}

    st = Store(REPO / "data/bench-python-micro/store.db")
    claim_finish = []
    for i in range(200):
        sid = st.create_session(f"s{i}")["id"]
        st.enqueue_event("human", "message", sid, 10, {"text": "hi"})
        t0 = time.perf_counter()
        b = st.claim_batch(int(time.time() * 1000))
        st.add_message(sid, b.run_id, "user", "hi", int(time.time() * 1000))
        st.append_step(b.run_id, "model", "Mock", "{}", "{}", "ok", 1, int(time.time() * 1000))
        st.add_message(sid, b.run_id, "assistant", "ok", int(time.time() * 1000))
        st.finish_run(b.run_id, "done", "messaged", None, 1, 1, 8, 1, int(time.time() * 1000), [e["id"] for e in b.events])
        claim_finish.append((time.perf_counter() - t0) * 1000)
    out["python_sqlite_claim_persist_finish_ms"] = {"p50_ms": round(statistics.median(claim_finish), 2), "p95_ms": round(p50(claim_finish, 0.95), 2)}

    # free-threaded 3.15: in-process Deep Agents invoke (same measurement, GIL off)
    try:
        code = (
            "import asyncio, json, statistics, time, sys\n"
            "from deepagents_ref.agent import DeepAgentHarness\n"
            "from deepagents_ref.models import MockChatModel\n"
            "h = DeepAgentHarness(MockChatModel())\n"
            "async def b():\n"
            "    lat=[]\n"
            "    for i in range(60):\n"
            "        t0=time.perf_counter(); await h.run(f'x{i}','hello'); lat.append((time.perf_counter()-t0)*1000)\n"
            "    return lat\n"
            "lat=asyncio.run(b())\n"
            "print(json.dumps({'p50_ms': round(statistics.median(lat),2), 'p95_ms': round(sorted(lat)[int(len(lat)*0.95)-1],2), 'gil_enabled': sys._is_gil_enabled()}))\n"
        )
        ft_raw = subprocess.check_output(
            [str(REPO / "bench/deepagents_ref/.venv-ft/bin/python"), "-c", code], text=True,
            cwd=str(REPO / "bench/deepagents_ref"),
            env={**os.environ, "PYTHONPATH": str(REPO / "bench/deepagents_ref/shims")},
        )
        out_ft = json.loads(ft_raw.strip().splitlines()[-1])
        out["python_ft_deepagents_invoke_mock_ms"] = out_ft
    except Exception as e:  # noqa: BLE001
        out["python_ft_deepagents_invoke_mock_ms"] = {"error": str(e)}

    # Rust in-process runner micro-benchmark (examples/runbench)
    runbench = REPO / "target/release/examples/runbench"
    if runbench.exists():
        out["rust_in_process_runner_mock"] = json.loads(subprocess.check_output([str(runbench), "--n", "500"], text=True))

    dest = REPO / "docs/perf/2026-12-28-micro.json"
    dest.write_text(json.dumps(out, indent=2) + "\n")
    print(json.dumps(out, indent=2))
    print("wrote", dest)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

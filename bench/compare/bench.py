#!/usr/bin/env python3
"""Head-to-head benchmark: Rust Keeper vs the Python 3.15 + Deep Agents reference.

Runs the same load-test harness contract against both servers on this machine:
  * harness scenarios (http-post, http-read, e2e, sse) with the mock model
  * sequential single-session message -> reply latency (mock + optional real model)
  * update-checker workload (identical local RSS/Atom/HTML fixtures)
  * cold start, peak/idle RSS, CPU seconds, artifact sizes

Usage (from the repo root, with bench/deepagents_ref/.venv/bin/python):
  bench/deepagents_ref/.venv/bin/python bench/compare/bench.py --suite all
  ... --suite load --workers 4
Writes docs/perf/2026-12-28-deepagents-comparison.json (merged across suites).
"""
from __future__ import annotations

import argparse
import asyncio
import json
import os
import re
import shutil
import signal
import statistics
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any, Optional

import httpx

REPO = Path(__file__).resolve().parents[2]
KEEPER_BIN = REPO / "target/release/keeper"
LOADTEST_BIN = REPO / "target/release/examples/loadtest"
PY_DIR = REPO / "bench/deepagents_ref"
PY_BIN = PY_DIR / ".venv/bin/python"
PY_FT_BIN = PY_DIR / ".venv-ft/bin/python"
PY_SHIMS = PY_DIR / "shims"
FIXTURE_PORT = 8899
FIXTURE_URL = f"http://127.0.0.1:{FIXTURE_PORT}"
OUT_JSON = REPO / "docs/perf/2026-12-28-deepagents-comparison.json"
OUT_MD = REPO / "docs/perf/2026-12-28-deepagents-comparison.md"

PORT_RUST = 8830
PORT_PY = 8831


# ---------------------------------------------------------------------------
# helpers
# ---------------------------------------------------------------------------
def ps_rss_kb(pid: int) -> int:
    try:
        out = subprocess.check_output(["ps", "-o", "rss=", "-p", str(pid)], text=True).strip()
        return int(out.split()[0]) if out else 0
    except Exception:
        return 0


def ps_time_s(pid: int) -> float:
    """Cumulative CPU time (user+sys) of a process from `ps -o time=`."""
    try:
        out = subprocess.check_output(["ps", "-o", "time=", "-p", str(pid)], text=True).strip()
    except Exception:
        return 0.0
    if not out:
        return 0.0
    days = 0
    if "-" in out:
        d, out = out.split("-", 1)
        days = int(d)
    parts = out.split(":")
    try:
        if len(parts) == 3:
            h, m, s = parts
        elif len(parts) == 2:
            h, m, s = "0", parts[0], parts[1]
        else:
            h, m, s = "0", "0", parts[0]
        return days * 86400 + int(h) * 3600 + int(m) * 60 + float(s)
    except Exception:
        return 0.0


class Sampler(threading.Thread):
    def __init__(self, pid: int, interval: float = 0.03):
        super().__init__(daemon=True)
        self.pid = pid
        self.interval = interval
        self.peak_kb = 0
        self.last_kb = 0
        self._stop = threading.Event()

    def run(self) -> None:
        while not self._stop.is_set():
            kb = ps_rss_kb(self.pid)
            if kb:
                self.last_kb = kb
                self.peak_kb = max(self.peak_kb, kb)
            time.sleep(self.interval)

    def stop(self) -> None:
        self._stop.set()
        self.join(timeout=1)


class Server:
    def __init__(self, impl: str, data_dir: Path, port: int, workers: int = 4, provider: str = "mock",
                 extra_rust: Optional[list[str]] = None):
        self.impl = impl
        self.data_dir = data_dir
        self.port = port
        self.workers = workers
        self.provider = provider
        self.extra_rust = extra_rust or []
        self.base = f"http://127.0.0.1:{port}"
        self.proc: Optional[subprocess.Popen] = None
        self.sampler: Optional[Sampler] = None
        self.cold_start_ms = 0.0
        self.rss_idle_mb = 0.0
        self.cpu_at_start = 0.0
        self.log_file = data_dir / "server.log"

    def _write_policy(self) -> None:
        (self.data_dir / "policy.toml").write_text(
            '[tools]\nask = ["send_reminder"]\ndeny = ["web_search", "web_fetch", "fetch_url"]\n\n'
            "[budgets]\nmax_model_calls_per_hour = 10000000\nmax_steps_per_run = 12\n\n"
            "[egress]\nallow_hosts = []\n"
        )

    def start(self, keep: bool = False) -> None:
        if not keep and self.data_dir.exists():
            shutil.rmtree(self.data_dir)
        self.data_dir.mkdir(parents=True, exist_ok=True)
        self._write_policy()
        env = os.environ.copy()
        env["RUST_LOG"] = "warn"
        if "FIREWORKS_API_KEY" not in env:
            env_file = REPO / ".env"
            if env_file.exists():
                for line in env_file.read_text().splitlines():
                    k, _, v = line.strip().partition("=")
                    if k == "FIREWORKS_API_KEY" and v:
                        env["FIREWORKS_API_KEY"] = v.strip().strip('"').strip("'")
        if self.impl == "rust":
            cmd = [
                str(KEEPER_BIN), "serve", "--data-dir", str(self.data_dir), "--addr", f"127.0.0.1:{self.port}",
                "--provider", self.provider, "--clock-scale", "0", "--seed", "false",
                "--news-seed-default-sources", "false", "--news-allow-private-hosts", "true",
                "--run-workers", str(self.workers), *self.extra_rust,
            ]
        elif self.impl == "python-mt":
            # Python 3.15 free-threaded build, multithreaded worker pool (OS threads)
            cmd = [
                str(PY_FT_BIN), "-m", "deepagents_ref", "serve", "--port", str(self.port),
                "--data-dir", str(self.data_dir), "--provider", self.provider, "--workers", str(self.workers),
                "--executor", "threads",
            ]
            env["PYTHON_GIL"] = "0"
            env["PYTHONPATH"] = str(PY_SHIMS) + (":" + env["PYTHONPATH"] if env.get("PYTHONPATH") else "")
        else:
            cmd = [
                str(PY_BIN), "-m", "deepagents_ref", "serve", "--port", str(self.port),
                "--data-dir", str(self.data_dir), "--provider", self.provider, "--workers", str(self.workers),
            ]
        if self.impl == "rust":
            kill_stale_listener(self.port)
        else:
            kill_stale_listener(self.port)
        log = open(self.log_file, "w")
        t0 = time.perf_counter()
        self.proc = subprocess.Popen(cmd, cwd=str(PY_DIR if self.impl != "rust" else REPO), env=env, stdout=log, stderr=log)
        deadline = time.time() + 90
        while time.time() < deadline:
            if self.proc.poll() is not None:
                raise RuntimeError(f"{self.impl} server exited early: {self.log_file.read_text()[-2000:]}")
            try:
                r = httpx.get(f"{self.base}/healthz", timeout=0.5)
                if r.status_code == 200:
                    break
            except Exception:
                pass
            time.sleep(0.01)
        else:
            raise RuntimeError(f"{self.impl} server did not become healthy")
        self.cold_start_ms = (time.perf_counter() - t0) * 1000
        self.sampler = Sampler(self.proc.pid)
        self.sampler.start()
        time.sleep(1.2)  # settle
        self.rss_idle_mb = ps_rss_kb(self.proc.pid) / 1024
        self.cpu_at_start = ps_time_s(self.proc.pid)

    def cpu_s(self) -> float:
        if not self.proc:
            return 0.0
        return max(0.0, ps_time_s(self.proc.pid) - self.cpu_at_start)

    def peak_rss_mb(self) -> float:
        return (self.sampler.peak_kb if self.sampler else 0) / 1024

    def rss_mb(self) -> float:
        return (self.sampler.last_kb if self.sampler else 0) / 1024

    def stop(self) -> None:
        if self.sampler:
            self.sampler.stop()
        if self.proc and self.proc.poll() is None:
            self.proc.send_signal(signal.SIGINT)
            try:
                self.proc.wait(timeout=5)
            except Exception:
                self.proc.kill()
                self.proc.wait(timeout=5)


def kill_stale_listener(port: int) -> None:
    try:
        out = subprocess.run(["lsof", "-ti", f"tcp:{port}", "-sTCP:LISTEN"], text=True, capture_output=True).stdout.split()
        for pid in out:
            try:
                os.kill(int(pid), signal.SIGKILL)
            except Exception:
                pass
    except Exception:
        pass
    time.sleep(0.2)


def time_wait_count() -> int:
    try:
        out = subprocess.check_output(["netstat", "-an", "-p", "tcp"], text=True, stderr=subprocess.DEVNULL)
        return sum(1 for line in out.splitlines() if "TIME_WAIT" in line)
    except Exception:
        return 0


def wait_for_ports(threshold: int = 2500, max_wait: float = 90.0) -> float:
    """Client connections from a 1000-concurrency run sit in TIME_WAIT; wait until the
    ephemeral range has room before the next scenario so measurements do not hit
    EADDRNOTAVAIL (the load generator and server share this machine)."""
    t0 = time.time()
    while time.time() - t0 < max_wait:
        tw = time_wait_count()
        if tw < threshold:
            return tw
        time.sleep(2.0)
    return time_wait_count()


def ensure_fixture_server() -> None:
    try:
        httpx.get(f"{FIXTURE_URL}/rss.xml", timeout=0.5)
        return
    except Exception:
        pass
    subprocess.Popen([sys.executable, str(REPO / "bench/fixtures/serve.py"), str(FIXTURE_PORT)],
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        try:
            if httpx.get(f"{FIXTURE_URL}/rss.xml", timeout=0.5).status_code == 200:
                return
        except Exception:
            time.sleep(0.05)
    raise RuntimeError("fixture server did not start")


def median(vals: list[float]) -> float:
    xs = sorted(vals)
    n = len(xs)
    if n == 0:
        return 0.0
    mid = n // 2
    return float(xs[mid]) if n % 2 else (float(xs[mid - 1]) + float(xs[mid])) / 2


def parse_harness(out: str) -> dict[str, Any]:
    """Extract metrics from loadtest output."""
    res: dict[str, Any] = {}
    m = re.search(r"^(http-post|http-read \(GET /api/sessions/:id\)|sse-driver http-post): n=(\d+) errors=(\d+)\s+mean=([\d.]+)ms\s+p50=([\d.]+)ms\s+p95=([\d.]+)ms\s+p99=([\d.]+)ms\s+max=([\d.]+)ms", out, re.M)
    if m:
        res["latency"] = {
            "n": int(m.group(2)), "errors": int(m.group(3)), "mean_ms": float(m.group(4)),
            "p50_ms": float(m.group(5)), "p95_ms": float(m.group(6)), "p99_ms": float(m.group(7)),
            "max_ms": float(m.group(8)),
        }
    m = re.search(r"wall=([\d.]+)s\s+throughput=(\d+) req/s", out)
    if m:
        res["wall_s"] = float(m.group(1))
        res["throughput_rps"] = float(m.group(2))
    m = re.search(r"throughput=(\d+) req/s", out)
    if m and "throughput_rps" not in res:
        res["throughput_rps"] = float(m.group(1))
    m = re.search(r"e2e: sessions=(\d+) completed=(\d+) errors=(\d+)\s+enqueue_phase=([\d.]+)s\s+total_wall=([\d.]+)s\s+runs/sec=(\d+)", out)
    if m:
        res["e2e"] = {
            "sessions": int(m.group(1)), "completed": int(m.group(2)), "errors": int(m.group(3)),
            "enqueue_phase_s": float(m.group(4)), "total_wall_s": float(m.group(5)), "runs_per_s": float(m.group(6)),
        }
    m = re.search(r"total_model_calls=(\d+)\s+avg_calls_per_run=([\d.]+)", out)
    if m and "e2e" in res:
        res["e2e"]["total_model_calls"] = int(m.group(1))
        res["e2e"]["avg_calls_per_run"] = float(m.group(2))
    m = re.search(r"p50=(\d+)ms p95=(\d+)ms p99=(\d+)ms max=(\d+)ms", out)
    if m and "e2e" in res:
        res["e2e"]["p50_ms"] = float(m.group(1))
        res["e2e"]["p95_ms"] = float(m.group(2))
        res["e2e"]["p99_ms"] = float(m.group(3))
        res["e2e"]["max_ms"] = float(m.group(4))
    m = re.search(r"sse clients connected=(\d+) events_received=(\d+)\s+post_wall=([\d.]+)s\s+req/s=(\d+)", out)
    if m:
        res["sse"] = {"clients": int(m.group(1)), "events_received": int(m.group(2)),
                      "post_wall_s": float(m.group(3)), "post_rps": float(m.group(4))}
    return res


def run_loadtest(base: str, scenario: str, concurrency: int, count: int, sse_clients: int = 200,
                 deadline: int = 600) -> str:
    cmd = [str(LOADTEST_BIN), "--base", base, "--scenario", scenario, "--concurrency", str(concurrency),
           "--count", str(count), "--sse-clients", str(sse_clients), "--deadline-secs", str(deadline)]
    for attempt in range(3):
        try:
            return subprocess.check_output(cmd, text=True, timeout=deadline + 120, stderr=subprocess.STDOUT)
        except subprocess.CalledProcessError:
            if attempt == 2:
                raise
            wait_for_ports(threshold=1000, max_wait=60)
            time.sleep(3)
    raise RuntimeError("unreachable")


# ---------------------------------------------------------------------------
# suites
# ---------------------------------------------------------------------------
def suite_load(results: dict[str, Any], impls: list[str], workers_list: list[int], count: int, repeats: int = 3) -> None:
    for impl in impls:
        for workers in workers_list:
            for scenario in ("http-post", "http-read", "e2e", "sse"):
                if impl not in ("rust", "python", "python-mt"):
                    continue
                runs: list[dict[str, Any]] = []
                for rep in range(repeats):
                    srv = Server(impl, REPO / f"data/bench-{impl}-{scenario}-w{workers}", PORT_RUST if impl == "rust" else PORT_PY, workers)
                    srv.start()
                    t0 = time.perf_counter()
                    out = run_loadtest(srv.base, scenario, count, count)
                    wall = time.perf_counter() - t0
                    srv.sampler.stop()
                    cpu = srv.cpu_s()
                    rec = {
                        "impl": impl, "scenario": scenario, "workers": workers, "concurrency": count, "count": count,
                        "provider": "mock", **parse_harness(out),
                        "harness_wall_s": round(wall, 3),
                        "cold_start_ms": round(srv.cold_start_ms, 1),
                        "rss_idle_mb": round(srv.rss_idle_mb, 1),
                        "rss_peak_mb": round(srv.peak_rss_mb(), 1),
                        "cpu_s": round(cpu, 2),
                    }
                    runs.append(rec)
                    print(json.dumps(rec), flush=True)
                    srv.stop()
                    if rep < repeats - 1:
                        wait_for_ports()
                # median across repeats for the headline fields, raw repeats kept
                med = {k: v for k, v in runs[0].items() if k not in ("latency", "e2e", "sse")}
                if "latency" in runs[0]:
                    med["latency"] = {k: median([r["latency"][k] for r in runs]) for k in runs[0]["latency"]}
                if "e2e" in runs[0]:
                    med["e2e"] = {k: median([r["e2e"][k] for r in runs]) for k in runs[0]["e2e"]}
                if "sse" in runs[0]:
                    med["sse"] = {k: median([r["sse"][k] for r in runs]) for k in runs[0]["sse"]}
                for k in ("wall_s", "throughput_rps", "harness_wall_s", "cold_start_ms", "rss_idle_mb", "rss_peak_mb", "cpu_s"):
                    if k in runs[0]:
                        med[k] = median([r[k] for r in runs])
                med["repeats"] = len(runs)
                med["repeats_raw"] = [
                    {k: (r.get(k) if not isinstance(r.get(k), dict) else None) for k in ("wall_s", "throughput_rps", "harness_wall_s", "rss_peak_mb", "cpu_s")}
                    | {"p50_ms": r.get("latency", r.get("e2e", {})).get("p50_ms")}
                    | {"throughput": (r["e2e"]["runs_per_s"] if "e2e" in r else r["sse"]["post_rps"] if "sse" in r else r.get("throughput_rps"))}
                    for r in runs
                ]
                results.setdefault("load", []).append(med)
                print("MEDIAN " + json.dumps({k: med[k] for k in ("impl", "scenario", "workers", "throughput_rps", "rss_peak_mb", "cpu_s") if k in med}), flush=True)


def suite_updater(results: dict[str, Any], impls: list[str], provider: str = "mock") -> None:
    ensure_fixture_server()
    sources = [
        ("Fixture RSS", f"{FIXTURE_URL}/rss.xml"),
        ("Fixture Atom", f"{FIXTURE_URL}/atom.xml"),
        ("Fixture Page", f"{FIXTURE_URL}/page.html"),
        ("Fixture Large", f"{FIXTURE_URL}/large.xml"),
    ]
    for impl in impls:
        port = PORT_RUST + 10 if impl == "rust" else PORT_PY + 10
        srv = Server(impl, REPO / f"data/bench-{impl}-updater-{provider}", port, workers=4, provider=provider)
        srv.start()
        c = httpx.Client(base_url=srv.base, timeout=120)

        # create sources
        ids = []
        for name, url in sources:
            # enabled=false keeps the 1 s background job from racing the explicit poll;
            # the explicit POST /api/sources/{id}/poll path works regardless of `enabled`.
            r = c.post("/api/sources", json={"name": name, "url": url, "enabled": False})
            r.raise_for_status()
            ids.append(r.json()["id"])

        # ---- poll round 1: all four sources concurrently
        cpu0 = srv.cpu_s()
        rss0 = srv.peak_rss_mb()
        t0 = time.perf_counter()

        async def poll_all() -> list[dict[str, Any]]:
            async with httpx.AsyncClient(base_url=srv.base, timeout=120) as ac:
                return await asyncio.gather(*[ac.post(f"/api/sources/{sid}/poll") for sid in ids])

        resps = asyncio.run(poll_all())
        poll_wall = time.perf_counter() - t0
        poll_cpu = srv.cpu_s() - cpu0
        outcomes = [r.json() for r in resps]
        items = c.get("/api/news/items?limit=500").json()
        items_list = items["items"] if isinstance(items, dict) else items

        # ---- poll round 2 (dedupe: nothing new should be added)
        t0 = time.perf_counter()
        resps2 = asyncio.run(poll_all())
        poll2_wall = time.perf_counter() - t0
        new2 = sum(r.json().get("new_items", 0) for r in resps2)

        # ---- digest
        cpu1 = srv.cpu_s()
        t0 = time.perf_counter()
        d = c.post("/api/news/digest/run")
        d.raise_for_status()
        digest_wall = time.perf_counter() - t0
        digest_cpu = srv.cpu_s() - cpu1
        dj = d.json()
        html_len = len(c.get(f"/api/digests/{dj.get('digest_date', '')}/html").content)

        rec = {
            "impl": impl, "provider": provider,
            "poll": {
                "sources": [name for name, _ in sources],
                "wall_s": round(poll_wall, 4),
                "cpu_s": round(poll_cpu, 3),
                "per_source": [{"source_id": o.get("source_id"), "status": o.get("status"), "new_items": o.get("new_items"), "error": o.get("error")} for o in outcomes],
                "new_items_total": sum(o.get("new_items", 0) for o in outcomes),
                "items_stored": len(items_list),
                "dedupe_round2_wall_s": round(poll2_wall, 4),
                "dedupe_round2_new_items": new2,
            },
            "digest": {
                "wall_s": round(digest_wall, 4),
                "cpu_s": round(digest_cpu, 3),
                "item_count": dj.get("item_count"),
                "generated_by": dj.get("generated_by"),
                "fallback_reason": dj.get("fallback_reason"),
                "headline": dj.get("headline"),
                "html_bytes": html_len,
            },
            "cold_start_ms": round(srv.cold_start_ms, 1),
            "rss_idle_mb": round(srv.rss_idle_mb, 1),
            "rss_peak_mb": round(srv.peak_rss_mb(), 1),
            "rss_after_poll_mb": round(srv.rss_mb(), 1),
        }
        results.setdefault("updater", []).append(rec)
        print(json.dumps(rec))
        srv.stop()


class SSEWatcher(threading.Thread):
    """Subscribe to /api/stream and push each run_finished (session_id, monotonic time)."""

    def __init__(self, base: str):
        super().__init__(daemon=True)
        self.base = base
        self.events: list[tuple[str, float]] = []
        self.lock = threading.Lock()
        self.cv = threading.Condition(self.lock)
        self.stop_flag = False
        self._client = httpx.Client(timeout=None)

    def run(self) -> None:
        try:
            with self._client.stream("GET", f"{self.base}/api/stream") as r:
                event_name = None
                for line in r.iter_lines():
                    if self.stop_flag:
                        return
                    if line.startswith("event:"):
                        event_name = line.split(":", 1)[1].strip()
                    elif line.startswith("data:"):
                        data = line.split(":", 1)[1].strip()
                        if event_name == "run_finished":
                            try:
                                obj = json.loads(data)
                                sid = obj.get("session_id", "")
                                with self.cv:
                                    self.events.append((sid, time.perf_counter()))
                                    self.cv.notify_all()
                            except Exception:
                                pass
                    elif line == "":
                        event_name = None
        except Exception:
            return

    def wait_finished(self, sid: str, after: float, timeout: float = 120.0) -> Optional[float]:
        deadline = time.time() + timeout
        with self.cv:
            while time.time() < deadline:
                for i, (s, t) in enumerate(self.events):
                    if s == sid and t >= after:
                        del self.events[i]
                        return t
                self.cv.wait(timeout=0.5)
        return None

    def stop(self) -> None:
        self.stop_flag = True
        try:
            self._client.close()
        except Exception:
            pass
        self.join(timeout=1)


def suite_seq(results: dict[str, Any], impls: list[str], provider: str = "mock", n: int = 100) -> None:
    """One session, sequential messages: post -> wait for the run_finished SSE event.
    No polling, no concurrent work — measures message-to-reply latency under no load."""
    for impl in impls:
        port = (PORT_RUST + 20) if impl == "rust" else (PORT_PY + 20)
        srv = Server(impl, REPO / f"data/bench-{impl}-seq-{provider}", port, workers=4, provider=provider)
        srv.start()
        watcher = SSEWatcher(srv.base)
        watcher.start()
        time.sleep(0.3)
        c = httpx.Client(base_url=srv.base, timeout=120)
        sid = c.post("/api/sessions", json={"title": "seq"}).json()["id"]
        lats: list[float] = []
        errors = 0
        for i in range(n):
            text = (f"Reply with exactly: ok {i}. Do not call any tools." if provider != "mock" else f"seq message {i}")
            t0 = time.perf_counter()
            r = c.post(f"/api/sessions/{sid}/messages", json={"text": text})
            if r.status_code >= 300:
                errors += 1
                continue
            done_at = watcher.wait_finished(sid, t0, timeout=120)
            if done_at is None:
                errors += 1
                continue
            lats.append((done_at - t0) * 1000)
        watcher.stop()
        srv.sampler.stop()
        lats.sort()
        rec = {
            "impl": impl, "provider": provider, "messages": n, "completed": len(lats), "errors": errors,
            "p50_ms": round(statistics.median(lats), 2) if lats else None,
            "p95_ms": round(lats[int(len(lats) * 0.95) - 1], 2) if lats else None,
            "mean_ms": round(statistics.mean(lats), 2) if lats else None,
            "min_ms": round(lats[0], 2) if lats else None,
            "max_ms": round(lats[-1], 2) if lats else None,
            "rss_idle_mb": round(srv.rss_idle_mb, 1),
            "rss_peak_mb": round(srv.peak_rss_mb(), 1),
            "cold_start_ms": round(srv.cold_start_ms, 1),
        }
        results.setdefault("sequential", []).append(rec)
        print(json.dumps(rec), flush=True)
        srv.stop()


def _dir_size_mb(path: Path) -> float:
    if not path.exists():
        return 0.0
    if path.is_file():
        return path.stat().st_size / (1024 * 1024)
    total = 0
    for root, dirs, files in os.walk(path):
        for f in files:
            try:
                total += os.path.getsize(os.path.join(root, f))
            except OSError:
                pass
    return total / (1024 * 1024)


def _loc(globs: list[str]) -> dict[str, int]:
    files = 0
    lines = 0
    for g in globs:
        for p in sorted(REPO.glob(g)):
            if p.is_file():
                files += 1
                try:
                    lines += sum(1 for _ in open(p, "rb"))
                except Exception:
                    pass
    return {"files": files, "lines": lines}


def suite_resources(results: dict[str, Any]) -> None:
    rust_loc = _loc(["crates/*/src/**/*.rs", "src/*.rs"])
    py_loc = _loc(["bench/deepagents_ref/deepagents_ref/*.py"])
    py_venv = _dir_size_mb(PY_DIR / ".venv")
    deps = 0
    try:
        out = subprocess.check_output(["uv", "pip", "list", "--python", str(PY_BIN)], text=True, stderr=subprocess.DEVNULL)
        deps = len([l for l in out.splitlines() if l.strip() and not l.startswith(("Package", "-", "Using"))])
    except Exception:
        deps = 0
    # cold start: 3 runs each, no data dir
    cold: dict[str, list[float]] = {"rust": [], "python": [], "python-mt": []}
    for impl in ("rust", "python", "python-mt"):
        for i in range(3):
            port = (PORT_RUST + 30 + i) if impl == "rust" else (PORT_PY + 30 + i)
            srv = Server(impl, REPO / f"data/bench-{impl}-cold-{i}", port, workers=4)
            srv.start()
            cold[impl].append(round(srv.cold_start_ms, 1))
            srv.stop()
    results["resources"] = {
        "machine": subprocess.check_output(["/usr/sbin/sysctl", "-n", "hw.model"], text=True).strip(),
        "cpu": subprocess.check_output(["/usr/sbin/sysctl", "-n", "machdep.cpu.brand_string"], text=True).strip(),
        "cores": int(subprocess.check_output(["/usr/sbin/sysctl", "-n", "hw.ncpu"], text=True).strip()),
        "mem_gb": round(int(subprocess.check_output(["/usr/sbin/sysctl", "-n", "hw.memsize"], text=True).strip()) / (1024**3), 1),
        "os": subprocess.check_output(["sw_vers", "-productVersion"], text=True).strip(),
        "rust": {
            "binary_mb": round(_dir_size_mb(KEEPER_BIN), 2),
            "loc": rust_loc,
            "cold_start_ms": cold["rust"],
            "runtime": (subprocess.run([str(KEEPER_BIN), "--version"], text=True, capture_output=True).stdout or "keeper 0.1.0").strip(),
            "rustc": subprocess.check_output(["rustc", "--version"], text=True).strip(),
        },
        "python_mt": {
            "cold_start_ms": cold["python-mt"],
            "venv_mb": round(_dir_size_mb(PY_DIR / ".venv-ft"), 1),
            "runtime": subprocess.check_output([str(PY_FT_BIN), "-V"], text=True).strip() + " (free-threaded)",
            "executor": "threads",
        },
        "python": {
            "venv_mb": round(py_venv, 1),
            "deps": deps,
            "loc": py_loc,
            "cold_start_ms": cold["python"],
            "runtime": subprocess.check_output([str(PY_BIN), "-V"], text=True).strip(),
            "deepagents": subprocess.check_output([str(PY_BIN), "-c", "import deepagents; print(deepagents.__version__)"], text=True).strip(),
        },
    }
    print(json.dumps(results["resources"], indent=1))


def suite_real(results: dict[str, Any], impls: list[str], repeats: int = 3) -> None:
    """Small real-model spot check: same provider/model/prompt on both sides.
    Runs the 8-call sequential loop `repeats` times (provider latency drifts between runs)."""
    n = int(os.environ.get("REAL_N", "8"))
    rows: dict[str, list[dict[str, Any]]] = {}
    for r in range(repeats):
        tmp: dict[str, Any] = {}
        suite_seq(tmp, impls, provider="fireworks", n=n)
        for rec in tmp.get("sequential", []):
            rows.setdefault(rec["impl"], []).append({
                "run": r + 1, "p50_ms": rec["p50_ms"], "p95_ms": rec["p95_ms"],
            })
        results.setdefault("sequential", []).extend(tmp.get("sequential", []))
    results["sequential_real_repeats"] = rows
    suite_updater(results, impls, provider="fireworks")


def merge_save(results: dict[str, Any]) -> None:
    OUT_JSON.parent.mkdir(parents=True, exist_ok=True)
    existing: dict[str, Any] = {}
    if OUT_JSON.exists():
        try:
            existing = json.loads(OUT_JSON.read_text())
        except Exception:
            existing = {}
    def key_of(suite: str, r: dict[str, Any]) -> tuple:
        if suite == "load":
            return (r.get("impl"), r.get("scenario"), r.get("workers"), r.get("provider"), r.get("concurrency"))
        if suite == "sequential":
            return (r.get("impl"), r.get("provider"), r.get("messages"))
        if suite == "updater":
            return (r.get("impl"), r.get("provider"))
        return (r.get("impl"),)

    for k, v in results.items():
        if k == "sequential_real_repeats":
            cur = existing.get(k, {})
            if isinstance(cur, dict) and isinstance(v, dict):
                cur = dict(cur); cur.update(v); existing[k] = cur
            else:
                existing[k] = v
            continue
        if isinstance(v, list):
            old = existing.get(k, [])
            new_keys = {key_of(k, r) for r in v}
            merged = [r for r in old if key_of(k, r) not in new_keys] + v
            existing[k] = merged
        else:
            existing[k] = v
    existing["generated_at"] = time.strftime("%Y-%m-%dT%H:%M:%S%z")
    existing["python"] = subprocess.check_output([str(PY_BIN), "-V"], text=True).strip()
    OUT_JSON.write_text(json.dumps(existing, indent=2) + "\n")
    print(f"wrote {OUT_JSON}")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--suite", default="all", choices=["load", "updater", "seq", "resources", "real", "all"])
    ap.add_argument("--impls", default="rust,python")
    ap.add_argument("--workers", default="4,8")
    ap.add_argument("--count", type=int, default=1000)
    ap.add_argument("--seq-n", type=int, default=100)
    ap.add_argument("--repeats", type=int, default=3)
    ap.add_argument("--provider", default="mock")
    args = ap.parse_args()
    impls = [s.strip() for s in args.impls.split(",")]
    workers_list = [int(s) for s in args.workers.split(",")]
    results: dict[str, Any] = {}
    if args.suite in ("load", "all"):
        suite_load(results, impls, workers_list, args.count, args.repeats)
    if args.suite in ("seq", "all"):
        suite_seq(results, impls, "mock", args.seq_n)
    if args.suite in ("updater", "all"):
        suite_updater(results, impls, args.provider)
    if args.suite in ("resources", "all"):
        suite_resources(results)
    if args.suite in ("real", "all"):
        suite_real(results, impls, args.repeats)
    merge_save(results)
    return 0


if __name__ == "__main__":
    sys.exit(main())

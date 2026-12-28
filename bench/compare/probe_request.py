#!/usr/bin/env python3
"""What does each harness actually send to the model? (audit for the real-model comparison)

Starts a tiny logging reverse proxy in front of Fireworks, points Keeper's rig client and
the Python LangChain client at it, runs 3 real messages through each server, and records:
  * the provider request shape (tools count, temperature, max_tokens, streaming, system prompt
    length, message count) as parsed from the JSON body sent upstream
  * per message: wall time, input/output tokens (incl. reasoning), model calls

Writes docs/perf/2026-12-28-real-model-request.json.
Usage: bench/deepagents_ref/.venv/bin/python bench/compare/probe_request.py
"""
from __future__ import annotations

import http.server
import json
import os
import socketserver
import sys
import threading
import time
import urllib.request
from pathlib import Path

REPO = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO / "bench/compare"))

import httpx  # noqa: E402

from bench import Server  # noqa: E402

OUT = REPO / "docs/perf/2026-12-28-real-model-request.json"
UPSTREAM = "https://api.fireworks.ai/inference/v1/chat/completions"
LOGGED: list[dict] = []
LOCK = threading.Lock()


class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *a):
        pass

    def do_POST(self):
        n = int(self.headers.get("content-length", 0))
        body = self.rfile.read(n)
        impl = "rust" if self.path.startswith("/rs") else "python" if self.path.startswith("/py") else "?"
        try:
            d = json.loads(body)
            msgs = d.get("messages", [])
            sys_texts = []
            for m in msgs:
                if m.get("role") == "system":
                    c = m.get("content")
                    if isinstance(c, list):
                        sys_texts += [p.get("text", "") for p in c if isinstance(p, dict)]
                    else:
                        sys_texts.append(str(c))
            rec = {
                "impl": impl,
                "n_messages": len(msgs),
                "n_tools": len(d.get("tools") or []),
                "stream": d.get("stream", False),
                "temperature": d.get("temperature", None),
                "max_tokens": d.get("max_tokens", None),
                "reasoning_effort": d.get("reasoning_effort", None),
                "prompt_cache_key": d.get("prompt_cache_key", None),
                "stream_options": d.get("stream_options", None),
                "n": d.get("n", None),
                "stop": d.get("stop", None),
                "sys_prompt_chars": len("\n".join(sys_texts)),
            }
            with LOCK:
                LOGGED.append(rec)
        except Exception as e:  # noqa: BLE001
            with LOCK:
                LOGGED.append({"impl": impl, "error": str(e)})

        req = urllib.request.Request(
            UPSTREAM, data=body, method="POST",
            headers={k: v for k, v in self.headers.items() if k.lower() in ("authorization", "content-type")},
        )
        try:
            with urllib.request.urlopen(req, timeout=120) as r:
                data = r.read()
                self.send_response(r.status)
                self.send_header("content-type", r.headers.get("content-type", "application/json"))
                self.send_header("content-length", str(len(data)))
                self.end_headers()
                self.wfile.write(data)
        except Exception as e:  # noqa: BLE001
            msg = json.dumps({"error": str(e)}).encode()
            self.send_response(502)
            self.send_header("content-type", "application/json")
            self.send_header("content-length", str(len(msg)))
            self.end_headers()
            self.wfile.write(msg)


class Srv(socketserver.ThreadingMixIn, http.server.HTTPServer):
    daemon_threads = True


def main() -> int:
    proxy = Srv(("127.0.0.1", 8871), Proxy)
    threading.Thread(target=proxy.serve_forever, daemon=True).start()
    results: dict = {"model": "accounts/fireworks/models/deepseek-v4p1-flash-1214", "runs": []}

    for impl, port in (("rust", 8866), ("python", 8867)):
        if impl == "rust":
            srv = Server("rust", REPO / "data/bench-probe-req-rust", port, workers=4, provider="fireworks",
                         extra_rust=["--base-url", "http://127.0.0.1:8871/rs/inference/v1"])
        else:
            os.environ["KEEPER_BASE_URL"] = "http://127.0.0.1:8871/py"
            srv = Server("python", REPO / "data/bench-probe-req-python", port, workers=4, provider="fireworks")
        srv.start()
        c = httpx.Client(base_url=srv.base, timeout=120)
        with LOCK:
            LOGGED.clear()
        rows = []
        for i in range(3):
            sid = c.post("/api/sessions", json={"title": f"probe-{i}"}).json()["id"]
            t0 = time.perf_counter()
            c.post(f"/api/sessions/{sid}/messages", json={"text": f"Load test ping {i}. Reply with exactly: ok {i}. Do not call any tools."})
            deadline = time.time() + 120
            last = None
            while time.time() < deadline:
                runs = c.get("/api/runs?limit=1").json()
                if runs and runs[0]["session_id"] == sid and runs[0]["id"] != last and runs[0]["status"] in ("done", "failed", "aborted"):
                    last = runs[0]["id"]
                    r = runs[0]
                    detail = c.get(f"/api/runs/{r['id']}").json()
                    dur = max([s.get("duration_ms", 0) or 0 for s in detail.get("steps", [])] or [0])
                    rows.append({
                        "wall_ms": round((time.perf_counter() - t0) * 1000),
                        "model_step_ms": dur,
                        "status": r["status"],
                        "input_tokens": r.get("input_tokens"),
                        "output_tokens": r.get("output_tokens"),
                        "model_calls": r.get("model_calls"),
                    })
                    break
                time.sleep(0.004)
        srv.stop()
        with LOCK:
            shape = [dict(x) for x in LOGGED]
        results["runs"].append({"impl": impl, "requests": shape, "messages": rows})

    OUT.write_text(json.dumps(results, indent=2) + "\n")
    print(json.dumps(results, indent=1)[:4000])
    print("wrote", OUT)
    proxy.shutdown()
    return 0


if __name__ == "__main__":
    sys.exit(main())

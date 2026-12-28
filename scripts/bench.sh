#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

N="${N:-200}"
CONCURRENCY="${CONCURRENCY:-16}"
PORT="${BENCH_PORT:-8898}"
TMP="$(mktemp -d)"
LOG="$TMP/server.log"

cargo build --release --quiet
./target/release/keeper serve \
  --data-dir "$TMP/data" \
  --addr "127.0.0.1:$PORT" \
  --provider mock \
  --clock-scale 0 \
  --ui-origin http://localhost:3000 >"$LOG" 2>&1 &
SERVER_PID=$!
cleanup() {
  kill "$SERVER_PID" 2>/dev/null || true
  wait "$SERVER_PID" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

for _ in $(seq 1 100); do
  if curl -sf "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1; then break; fi
  sleep 0.2
done
curl -sf "http://127.0.0.1:$PORT/api/health" >/dev/null

BASE="http://127.0.0.1:$PORT" N="$N" CONCURRENCY="$CONCURRENCY" python3 - <<'PY'
import concurrent.futures, json, os, time, urllib.request

BASE = os.environ["BASE"]
N = int(os.environ["N"])
C = int(os.environ["CONCURRENCY"])

def req(method, path, body=None):
    data = json.dumps(body).encode() if body is not None else None
    r = urllib.request.Request(BASE + path, data=data, method=method,
                               headers={"content-type": "application/json"})
    with urllib.request.urlopen(r, timeout=30) as resp:
        raw = resp.read().decode()
        return json.loads(raw) if raw else None

def one(i):
    t0 = time.perf_counter()
    s = req("POST", "/api/sessions", {"title": f"bench-{i}"})
    req("POST", f"/api/sessions/{s['id']}/messages", {"text": f"bench message {i}"})
    return s["id"], time.perf_counter() - t0

t_start = time.perf_counter()
with concurrent.futures.ThreadPoolExecutor(max_workers=C) as ex:
    results = list(ex.map(one, range(N)))
session_ids = {sid for sid, _ in results}
latencies = sorted(l for _, l in results)
post_elapsed = time.perf_counter() - t_start

# wait until every bench session got a run with a terminal status
deadline = time.time() + 120
terminal = {"done", "failed", "aborted", "deferred", "interrupted"}
while time.time() < deadline:
    runs = req("GET", "/api/runs?limit=1000")
    done = {r["session_id"] for r in runs if r["session_id"] in session_ids and r["status"] in terminal}
    if len(done) >= len(session_ids):
        break
    time.sleep(0.05)
total_elapsed = time.perf_counter() - t_start

def pct(p):
    idx = min(len(latencies) - 1, int(len(latencies) * p))
    return latencies[idx] * 1000

print(f"messages:            {N} (concurrency {C})")
print(f"request throughput:  {N / post_elapsed:,.0f} req/s (enqueue phase, {post_elapsed:.2f}s)")
print(f"end-to-end runs/sec: {len(session_ids) / total_elapsed:,.0f} ({len(session_ids)} runs in {total_elapsed:.2f}s)")
print(f"request latency:     p50 {pct(0.5):.1f} ms, p95 {pct(0.95):.1f} ms (enqueue POST pair)")
PY

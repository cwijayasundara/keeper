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
    return s["id"], time.perf_counter() - t0, time.perf_counter()

t_start = time.perf_counter()
with concurrent.futures.ThreadPoolExecutor(max_workers=C) as ex:
    results = list(ex.map(one, range(N)))
session_ids = {sid for sid, _, _ in results}
posted_at = {sid: t for sid, _, t in results}
latencies = sorted(l for _, l, _ in results)
post_elapsed = time.perf_counter() - t_start

# wait until every bench session got a run with a terminal status; record when each finished
deadline = time.time() + 120
terminal = {"done", "failed", "aborted", "deferred", "interrupted"}
done_at = {}
while time.time() < deadline:
    runs = req("GET", "/api/runs?limit=1000")
    now = time.perf_counter()
    for r in runs:
        sid = r["session_id"]
        if sid in session_ids and sid not in done_at and r["status"] in terminal:
            done_at[sid] = now
    if len(done_at) >= len(session_ids):
        break
    time.sleep(0.02)
total_elapsed = time.perf_counter() - t_start
reply_latencies = sorted((done_at[sid] - posted_at[sid]) for sid in done_at)

def pct(values, p):
    idx = min(len(values) - 1, int(len(values) * p))
    return values[idx] * 1000

print(f"messages:            {N} (concurrency {C})")
print(f"request throughput:  {N / post_elapsed:,.0f} req/s (enqueue phase, {post_elapsed:.2f}s)")
print(f"end-to-end runs/sec: {len(done_at) / total_elapsed:,.0f} ({len(done_at)} runs in {total_elapsed:.2f}s)")
print(f"enqueue latency:     p50 {pct(latencies, 0.5):.1f} ms, p95 {pct(latencies, 0.95):.1f} ms (POST session+message)")
print(f"reply latency:       p50 {pct(reply_latencies, 0.5):.1f} ms, p95 {pct(reply_latencies, 0.95):.1f} ms (message accepted → run done, incl. 20 ms poll)")
PY

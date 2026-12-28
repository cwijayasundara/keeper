#!/usr/bin/env bash
# Load test harness for Keeper: spins a fresh server per scenario and drives it with examples/loadtest.rs.
#   CONCURRENCY=1000 COUNT=1000 SSE_CLIENTS=200 SCENARIOS="post read e2e sse" scripts/loadtest.sh
# Set RUN_WORKERS to pass --run-workers to the server (default: server default).
set -euo pipefail
cd "$(dirname "$0")/.."

CONCURRENCY="${CONCURRENCY:-1000}"
COUNT="${COUNT:-1000}"
SSE_CLIENTS="${SSE_CLIENTS:-200}"
SCENARIOS="${SCENARIOS:-post read e2e sse}"
PORT="${LOADTEST_PORT:-8800}"
BASE="http://127.0.0.1:$PORT"
LOGLEVEL="${RUST_LOG:-warn}"

echo "building release binary + load generator..."
cargo build --release --quiet --bin keeper --example loadtest

run_server() {
  local dir="$1" loglevel="$2"
  rm -rf "$dir"
  mkdir -p "$dir"
  # High limits so the per-hour model budget does not cap the load test.
  cat > "$dir/policy.toml" <<'POLICY'
[tools]
ask = ["send_reminder"]
deny = []

[budgets]
max_model_calls_per_hour = 10000000
max_steps_per_run = 12

[egress]
allow_hosts = []
POLICY
  if [ -n "${RUN_WORKERS:-}" ]; then
    RUST_LOG="$loglevel" ./target/release/keeper serve \
      --data-dir "$dir" --addr "127.0.0.1:$PORT" --provider mock --clock-scale 0 --run-workers "$RUN_WORKERS" \
      > "$dir/server.log" 2>&1 &
  else
    RUST_LOG="$loglevel" ./target/release/keeper serve \
      --data-dir "$dir" --addr "127.0.0.1:$PORT" --provider mock --clock-scale 0 \
      > "$dir/server.log" 2>&1 &
  fi
  SERVER_PID=$!
  for _ in $(seq 1 100); do
    if curl -sf "$BASE/api/health" >/dev/null 2>&1; then return 0; fi
    sleep 0.1
  done
  echo "server did not start"; cat "$dir/server.log"; return 1
}

rss_kb() { ps -o rss= -p "$1" 2>/dev/null | tr -d ' ' || echo 0; }

run_one() {
  local name="$1"; shift
  local dir
  dir="$(mktemp -d)"
  run_server "$dir" "$LOGLEVEL"
  local rss0 rss1 warns
  rss0="$(rss_kb "$SERVER_PID")"
  echo "=== scenario: $name (concurrency=$CONCURRENCY count=$COUNT, log=$LOGLEVEL${RUN_WORKERS:+, workers=$RUN_WORKERS})"
  ./target/release/examples/loadtest --base "$BASE" "$@"
  sleep 0.3
  rss1="$(rss_kb "$SERVER_PID")"
  warns="$(grep -cE 'WARN|ERROR' "$dir/server.log" || true)"
  echo "  server rss: ${rss0}KB -> ${rss1}KB; warn/error lines: $warns"
  kill "$SERVER_PID" 2>/dev/null || true
  wait "$SERVER_PID" 2>/dev/null || true
  rm -rf "$dir"
}

for scenario in $SCENARIOS; do
  case "$scenario" in
    post) run_one "http-post" --scenario http-post --concurrency "$CONCURRENCY" --count "$COUNT" ;;
    read) run_one "http-read" --scenario http-read --concurrency "$CONCURRENCY" --count "$COUNT" ;;
    e2e)  run_one "e2e" --scenario e2e --concurrency "$CONCURRENCY" --count "$COUNT" ;;
    sse)  run_one "sse" --scenario sse --concurrency "$CONCURRENCY" --count "$((COUNT / 2))" --sse-clients "$SSE_CLIENTS" ;;
    *) echo "unknown scenario $scenario" >&2; exit 1 ;;
  esac
done

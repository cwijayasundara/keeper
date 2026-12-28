#!/usr/bin/env bash
# Load test harness for Keeper: spins a fresh server per scenario and drives it with examples/loadtest.rs.
#   CONCURRENCY=1000 COUNT=1000 SSE_CLIENTS=200 SCENARIOS="post read e2e sse" scripts/loadtest.sh
#   # real model (reads ./.env for FIREWORKS_API_KEY), web tools disabled:
#   PROVIDER=fireworks RUN_WORKERS=32 SCENARIOS=e2e COUNT=1000 CONCURRENCY=1000 scripts/loadtest.sh
# Env: PROVIDER(mock|auto|fireworks|openai) RUN_WORKERS DENY_TOOLS TOML-array MAX_STEPS MESSAGE DEADLINE_SECS
set -euo pipefail
cd "$(dirname "$0")/.."

CONCURRENCY="${CONCURRENCY:-1000}"
COUNT="${COUNT:-1000}"
SSE_CLIENTS="${SSE_CLIENTS:-200}"
SCENARIOS="${SCENARIOS:-post read e2e sse}"
PORT="${LOADTEST_PORT:-8800}"
BASE="http://127.0.0.1:$PORT"
LOGLEVEL="${RUST_LOG:-warn}"
PROVIDER="${PROVIDER:-mock}"
DENY_TOOLS="${DENY_TOOLS:-[\"web_search\", \"web_fetch\", \"fetch_url\"]}"
MAX_STEPS="${MAX_STEPS:-12}"
SEED="${SEED:-true}"
DEADLINE_SECS="${DEADLINE_SECS:-600}"
if [ -z "${MESSAGE:-}" ]; then
  if [ "$PROVIDER" = "mock" ]; then
    MESSAGE="load message {i}"
  else
    MESSAGE="Load test ping {i}. Reply with exactly: ok {i}. Do not call any tools."
  fi
fi

echo "building release binary + load generator..."
cargo build --release --quiet --bin keeper --example loadtest

run_server() {
  local dir="$1" loglevel="$2"
  rm -rf "$dir"
  mkdir -p "$dir"
  # High budget so the per-hour model limit does not cap the load test; web tools denied by
  # default (not advertised to the model and refused by the executor — no internet search).
  cat > "$dir/policy.toml" <<POLICY
[tools]
ask = ["send_reminder"]
deny = ${DENY_TOOLS}

[budgets]
max_model_calls_per_hour = ${MAX_MODEL_CALLS_PER_HOUR:-10000000}
max_steps_per_run = ${MAX_STEPS}

[egress]
allow_hosts = []
POLICY
  if [ -n "${RUN_WORKERS:-}" ]; then
    RUST_LOG="$loglevel" ./target/release/keeper serve \
      --data-dir "$dir" --addr "127.0.0.1:$PORT" --provider "$PROVIDER" --clock-scale 0 --seed "$SEED" --run-workers "$RUN_WORKERS" \
      > "$dir/server.log" 2>&1 &
  else
    RUST_LOG="$loglevel" ./target/release/keeper serve \
      --data-dir "$dir" --addr "127.0.0.1:$PORT" --provider "$PROVIDER" --clock-scale 0 --seed "$SEED" \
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
  echo "=== scenario: $name (concurrency=$CONCURRENCY count=$COUNT, provider=$PROVIDER, workers=${RUN_WORKERS:-default}, log=$LOGLEVEL)"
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
    post) run_one "http-post" --scenario http-post --concurrency "$CONCURRENCY" --count "$COUNT" --message "$MESSAGE" ;;
    read) run_one "http-read" --scenario http-read --concurrency "$CONCURRENCY" --count "$COUNT" --message "$MESSAGE" ;;
    e2e)  run_one "e2e" --scenario e2e --concurrency "$CONCURRENCY" --count "$COUNT" --message "$MESSAGE" --deadline-secs "$DEADLINE_SECS" ;;
    sse)  run_one "sse" --scenario sse --concurrency "$CONCURRENCY" --count "$((COUNT / 2))" --sse-clients "$SSE_CLIENTS" --message "$MESSAGE" ;;
    *) echo "unknown scenario $scenario" >&2; exit 1 ;;
  esac
done

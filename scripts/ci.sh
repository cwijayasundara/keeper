#!/usr/bin/env bash
# Full local/CI gate: fmt, clippy, tests, UI build, smoke, and the live eval gate.
set -euo pipefail
cd "$(dirname "$0")/.."

echo "==> cargo fmt --check"
cargo fmt --all -- --check

echo "==> cargo clippy (deny warnings)"
cargo clippy --workspace --all-targets -- -D warnings

echo "==> cargo test"
cargo test --workspace --all-targets

echo "==> cargo build"
cargo build --bin keeper

if [ -d ui/node_modules ]; then
  echo "==> UI production build"
  (cd ui && npm run build)
else
  echo "==> UI build skipped (ui/node_modules missing; run: cd ui && npm install)"
fi

echo "==> smoke test"
./scripts/smoke.sh

echo "==> eval gate against a fresh mock server"
PORT="${CI_EVAL_PORT:-8901}"
TMP="$(mktemp -d)"
./target/debug/keeper serve \
  --data-dir "$TMP/data" \
  --addr "127.0.0.1:$PORT" \
  --provider mock \
  --clock-scale 0 \
  --profile news \
  --news-seed-default-sources false \
  --ui-origin http://localhost:3000 >"$TMP/server.log" 2>&1 &
PID=$!
cleanup() {
  kill "$PID" 2>/dev/null || true
  wait "$PID" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT

for _ in $(seq 1 100); do
  if curl -sf "http://127.0.0.1:$PORT/api/health" >/dev/null 2>&1; then break; fi
  sleep 0.2
done
if ! curl -sf "http://127.0.0.1:$PORT/api/health" >/dev/null; then
  echo "eval server did not start; log:"; cat "$TMP/server.log"; exit 1
fi

./target/debug/keeper eval --base "http://127.0.0.1:$PORT" --out "$TMP/evals.json"
./target/debug/keeper eval-export --base "http://127.0.0.1:$PORT" --limit 50 --out "$TMP/cases.jsonl"
CASES=$(wc -l < "$TMP/cases.jsonl" | tr -d ' ')
if [ "$CASES" -lt 1 ]; then
  echo "eval-export produced no cases"; exit 1
fi
echo "eval-export wrote $CASES golden cases"
echo "ALL CHECKS PASSED"

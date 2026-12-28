#!/usr/bin/env bash
# Head-to-head: Rust Keeper vs the Python 3.15 + Deep Agents reference.
#   scripts/compare.sh                      # full run (mock + real model + footprint)
#   COUNT=500 WORKERS=4 REPEATS=1 scripts/compare.sh   # quick
#   FACTCHECK=1 scripts/compare.sh          # also re-run the Gemini 4 Neon fact check
# Requires: cargo, uv, python3, lsof/netstat (macOS), network access only for the
# Fireworks real-model cells and the fact check.
set -euo pipefail
cd "$(dirname "$0")/.."

COUNT="${COUNT:-1000}"
WORKERS="${WORKERS:-4,8}"
SEQ_N="${SEQ_N:-100}"
REPEATS="${REPEATS:-3}"
PY="bench/deepagents_ref/.venv/bin/python"

if [ ! -x "$PY" ]; then
  echo "creating bench/deepagents_ref/.venv (Python 3.15 + deepagents)..."
  (cd bench/deepagents_ref && uv venv --python 3.15 .venv && \
    uv pip install --python .venv/bin/python deepagents==0.7.58 fastapi uvicorn langchain-fireworks feedparser httpx)
fi

echo "building Rust binaries..."
cargo build --release --quiet --bin keeper --example loadtest --example runbench

echo "generating update-checker fixtures..."
python3 bench/fixtures/make.py

echo "head-to-head (count=$COUNT workers=$WORKERS repeats=$REPEATS)..."
"$PY" bench/compare/bench.py --suite all --count "$COUNT" --workers "$WORKERS" --seq-n "$SEQ_N" --repeats "$REPEATS"

echo "micro-measurements..."
"$PY" bench/compare/micro.py

echo "tables..."
python3 bench/compare/report.py

if [ -n "${FACTCHECK:-}" ]; then
  echo "fact check with Gemini 4 Neon..."
  python3 bench/factcheck/factcheck.py
fi

echo "white paper..."
python3 bench/whitepaper/build.py
python3 bench/whitepaper/verify.py
echo "done — open docs/whitepaper/index.html"

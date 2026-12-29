#!/usr/bin/env bash
# Head-to-head: Rust Keeper vs the Python 3.15 + Deep Agents reference.
#   scripts/compare.sh                      # full run (Rust, Python asyncio, Python threads/3.15t, real model)
#   COUNT=500 WORKERS=4 REPEATS=1 scripts/compare.sh   # quick
#   FACTCHECK=1 scripts/compare.sh          # also re-run the Gemini 4 Neon fact check
#   MT=0 scripts/compare.sh                 # skip the free-threaded / multithreaded Python arm
# Requires: cargo, uv, python3, lsof/netstat (macOS), network access only for the
# Fireworks real-model cells and the fact check.
set -euo pipefail
cd "$(dirname "$0")/.."

COUNT="${COUNT:-1000}"
WORKERS="${WORKERS:-4,8}"
SEQ_N="${SEQ_N:-100}"
REPEATS="${REPEATS:-3}"
MT="${MT:-1}"
PY="bench/deepagents_ref/.venv/bin/python"
PYFT="bench/deepagents_ref/.venv-ft/bin/python"

if [ ! -x "$PY" ]; then
  echo "creating bench/deepagents_ref/.venv (Python 3.15 + deepagents)..."
  (cd bench/deepagents_ref && uv venv --python 3.15 .venv && \
    uv pip install --python .venv/bin/python deepagents==0.7.58 fastapi uvicorn langchain-fireworks feedparser httpx)
fi

if [ "$MT" = "1" ] && [ ! -x "$PYFT" ]; then
  echo "creating bench/deepagents_ref/.venv-ft (free-threaded Python 3.15t, GIL off)..."
  (cd bench/deepagents_ref && uv venv --python 3.15t .venv-ft && \
    PYTHON_GIL=0 uv pip install --python .venv-ft/bin/python --no-deps -r \
      <(uv pip freeze --python .venv/bin/python | grep -v '^meteorjson==') && \
    PYTHON_GIL=0 uv pip install --python .venv-ft/bin/python --no-deps langsmith==0.18.3 langgraph-sdk==0.4.17)
fi

echo "building Rust binaries + probes..."
cargo build --release --quiet --bin keeper --example loadtest --example runbench --example provider_probe

echo "generating update-checker fixtures..."
python3 bench/fixtures/make.py

echo "head-to-head: Rust vs Python asyncio (count=$COUNT workers=$WORKERS repeats=$REPEATS)..."
"$PY" bench/compare/bench.py --suite all --count "$COUNT" --workers "$WORKERS" --seq-n "$SEQ_N" --repeats "$REPEATS" --impls rust,python

if [ "$MT" = "1" ]; then
  echo "head-to-head: multithreaded free-threaded Python (python-mt)..."
  "$PY" bench/compare/bench.py --suite load --impls python-mt --count "$COUNT" --workers "$WORKERS" --repeats "$REPEATS"
  "$PY" bench/compare/bench.py --suite seq --impls python-mt --seq-n "$SEQ_N"
  "$PY" bench/compare/bench.py --suite updater --impls python-mt
  "$PY" bench/compare/bench.py --suite updater --impls python-mt --provider fireworks
  "$PY" bench/compare/bench.py --suite resources
  "$PY" bench/compare/bench.py --suite real --impls rust,python-mt --repeats "$REPEATS"
  echo "real model, 100 concurrent sessions (4 and 16 workers, repeats=$REPEATS)..."
  "$PY" bench/compare/real_run.py --count 100 --concurrency 100 --workers 4 --repeats "$REPEATS" --impls rust,python-mt
  "$PY" bench/compare/real_run.py --count 100 --concurrency 100 --workers 16 --repeats "$REPEATS" --impls rust,python-mt
fi

echo "micro-measurements..."
"$PY" bench/compare/micro.py

echo "equal-request provider probe (rig vs ChatFireworks)..."
"$PY" bench/compare/provider_probe.py --calls 10 --rounds 3

echo "interleaved real per-call probe (why real-model wall differs: output tokens)..."
"$PY" bench/compare/real_fair_probe.py --rounds 18

echo "tuning deep-dive probes (prompt size, tool selector, agent-loop layers)..."
"$PY" bench/compare/prompt_size_probe.py
"$PY" bench/compare/tool_selector_probe.py
"$PY" bench/compare/tuning_probe.py

echo "tables..."
python3 bench/compare/report.py

if [ -n "${FACTCHECK:-}" ]; then
  echo "fact check with Gemini 4 Neon (external claims + full-paper check)..."
  python3 bench/factcheck/factcheck.py
  python3 bench/factcheck/template_factcheck.py
fi

echo "white paper..."
python3 bench/whitepaper/build.py
python3 bench/whitepaper/verify.py
echo "done — open docs/whitepaper/index.html"

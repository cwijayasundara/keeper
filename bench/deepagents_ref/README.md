# Python 3.15 + Deep Agents reference (comparison arm)

A compatible implementation of the same platform as Keeper, used to measure the Rust runtime
against LangChain's **Deep Agents** harness on identical workloads. It is a benchmark
reference, not a supported product.

- Python 3.15.2, `deepagents==0.7.58`, FastAPI/uvicorn, `sqlite3`, httpx, feedparser
- Same shared SQLite schema as `keeper-core` (sessions, messages, events, runs, steps, outbox)
  plus the update-checker tables (sources, news_items, digests), WAL + one process-wide write lock
- Same durable pipeline: event inbox → claim transaction (one active run per session, run row
  created in the claim) → N workers (notify wake-up + 100 ms tick) → steps/messages/outbox →
  SSE stream with `resync` on connect
- Two executors for the same platform code (`--executor`):
  - `asyncio` (single event loop): N asyncio tasks, blocking `sqlite3` under a lock
  - `threads` (default): N OS threads, each with its own event loop, compiled Deep Agents graph
    and model client; per-thread SQLite connections with one serialized writer; the HTTP API
    stays on uvicorn's loop. Runs on the free-threaded CPython 3.15 build (`python3.15t`, GIL off)
    for real parallelism; readiness waits for every worker graph to be compiled.
- The agent loop is a real `create_deep_agent(...)` graph (Deep Agents' default middleware,
  file/delegation tools and system prompt, LangGraph `InMemorySaver` keyed by session),
  compiled once and invoked per run. A LangChain callback counts model calls, tokens and
  per-call duration.
- Update checker: RSS/Atom via feedparser, HTML anchor extraction fallback, the same canonical
  URL rules as `crates/keeper-news/src/url.rs`, per-source caps, one-call digest with the same
  strict-JSON plan prompt and deterministic HTML/Markdown fallback.

## Run

```bash
cd bench/deepagents_ref
uv venv --python 3.15 .venv
uv pip install --python .venv/bin/python deepagents==0.7.58 fastapi uvicorn \
  langchain-fireworks feedparser httpx

# mock model (deterministic, no network); --executor threads (default) or asyncio
.venv/bin/python -m deepagents_ref serve --port 8810 --data-dir ./data-deepagents --provider mock --workers 4
.venv/bin/python -m deepagents_ref serve --port 8810 --executor asyncio --provider mock

# multithreaded arm on the free-threaded 3.15 interpreter (GIL off)
uv venv --python 3.15t .venv-ft
PYTHON_GIL=0 uv pip install --python .venv-ft/bin/python --no-deps -r <(uv pip freeze --python .venv/bin/python | grep -v '^meteorjson==')
PYTHON_GIL=0 uv pip install --python .venv-ft/bin/python --no-deps langsmith==0.18.3 langgraph-sdk==0.4.17
PYTHONPATH=shims PYTHON_GIL=0 .venv-ft/bin/python -m deepagents_ref serve --provider mock --executor threads
# real model (reads FIREWORKS_API_KEY from the environment or the repo .env)
.venv/bin/python -m deepagents_ref serve --port 8810 --data-dir ./data-deepagents --provider fireworks
```

Then either point the shared harness at it:

```bash
./target/release/examples/loadtest --base http://127.0.0.1:8810 --scenario e2e --concurrency 1000 --count 1000
```

or run the whole head-to-head from the repository root: `scripts/compare.sh`.

## HTTP contract

`POST /api/sessions` · `GET /api/sessions` · `GET /api/sessions/{id}` ·
`POST /api/sessions/{id}/messages` · `GET /api/runs?limit=` · `GET /api/runs/{id}` ·
`GET /api/outbox` · `GET /api/stream` (SSE) · `GET /healthz` ·
`GET/POST /api/sources` · `GET /api/sources/{id}` · `POST /api/sources/{id}/poll` ·
`GET /api/news/items` · `POST /api/news/digest/run` · `GET /api/digests/latest` ·
`GET /api/digests/{date}/html`.

## Not implemented (Rust-only in Keeper)

Approvals, auth roles/audit log, policy/budgets, memory files + dream, outbox webhooks,
sandbox, X/Bluesky/Hacker News pollers, eval gate. The comparison paper
(`docs/whitepaper/index.html`) states this scope explicitly.

## Results

Measured numbers and ranges: `docs/perf/2026-12-28-deepagents-comparison.{json,md}`.
Raw micro-measurements: `docs/perf/2026-12-28-micro.json`.
Real model, 100 concurrent sessions (4 and 16 workers, 3 repeats each):
`docs/perf/2026-12-28-real-model-100.json` (reproduce:
`bench/deepagents_ref/.venv/bin/python bench/compare/real_run.py --count 100 --concurrency 100 --workers 4 --repeats 3`,
same with `--workers 16`). Request-shape capture (tools, tokens, sampling, prompt size):
`docs/perf/2026-12-28-real-model-request.json` via `bench/compare/probe_request.py`.
Equal-request client probe (rig vs ChatFireworks, identical messages):
`docs/perf/2026-12-28-equal-request-probe.json` via `bench/compare/provider_probe.py` +
`examples/provider_probe.rs`.
Interleaved real per-call probe (Rust vs asyncio vs threads, same single-message prompt, rotating order,
token usage from each server's run record): `docs/perf/2026-12-28-real-fair-probe.json` via
`bench/compare/real_fair_probe.py`. Full-paper fact check with Gemini 4 Neon:
`bench/factcheck/template_factcheck.py` → `docs/whitepaper/factcheck-full.json`.

Tuning deep-dive probes (mock/real, no server needed):
`bench/compare/prompt_size_probe.py` (cold vs cached prompt latency, TTFT),
`bench/compare/tool_selector_probe.py` (`LLMToolSelectorMiddleware` cost/benefit),
`bench/compare/tuning_probe.py` (LangGraph vs Deep Agents layer split, history growth,
summarization thresholds). Results: `docs/perf/2026-12-28-{prompt-size,tool-selector,tuning}-probe.json`.

## Free-threaded 3.15 note

`langgraph-sdk` imports `meteorjson`, a Rust/pyo3 JSON package that refuses to build on
free-threaded CPython ("meteorjson does not support free-threaded Python"). The benchmark adds
`shims/meteorjson.py` (stdlib `json` behind the small orjson-compatible surface used) on
`PYTHONPATH` for the free-threaded venv only. It is a benchmark workaround, not a production
recommendation.

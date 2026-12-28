# Plan — White paper v2: measured Rust Keeper vs Python 3.15 Deep Agents

Date: 2026-12-28 · Design: `docs/superpowers/specs/2026-12-28-whitepaper-deepagents-comparison-design.md`

## Steps

1. **Python reference implementation** — `bench/deepagents_ref/`
   - [ ] `pyproject.toml` (requires-python >= 3.15, deepagents 0.7.56, fastapi, uvicorn,
     langchain-fireworks, feedparser, httpx) + uv venv (Python 3.15.2)
   - [ ] `deepagents_ref/db.py`: same shared schema + news tables, WAL, write lock,
     claim_batch (one active run per session, run row in the claim transaction)
   - [ ] `deepagents_ref/models.py`: LangChain mock chat model + Fireworks real model
   - [ ] `deepagents_ref/agent.py`: compiled `create_deep_agent` graph, InMemorySaver,
     per-run invoke, callback counting model calls/tokens/duration
   - [ ] `deepagents_ref/worker.py`: N async workers, notify wake-up + 100 ms tick,
     outbox dispatcher
   - [ ] `deepagents_ref/updater.py`: sources, poll (RSS/Atom + HTML anchors), canonical
     URL dedupe, items, one-call digest + HTML render + fallback
   - [ ] `deepagents_ref/api.py` + `__main__.py`: FastAPI routes mirroring the Rust contract,
     SSE stream, `/healthz`
   - [ ] Smoke: run server, create session, post message, run completes; poll fixture source;
     run digest; `examples/loadtest.rs --scenario e2e --count 50` passes
2. **Fixtures** — `bench/fixtures/site/`: RSS feed, Atom feed, HTML page, large (6.6 MB)
   feed; deterministic generator script `bench/fixtures/make.py`.
3. **Benchmark runner** — `bench/compare/` + `scripts/compare.sh`
   - [ ] Harness scenarios (http-post, http-read, e2e, sse) for Rust and Python, workers 4/8
   - [ ] Single-session sequential latency (mock; then 8 real Fireworks calls)
   - [ ] Update-checker workload: identical sources polled on both; items compared;
     digest mock + real; CPU/RSS sampled from `/proc`-equivalent (`ps`) per server
   - [ ] Resources: cold start, idle RSS, RSS after burst, artifact sizes, deps, LOC
   - [ ] Writes `docs/perf/2026-12-28-deepagents-comparison.json` + `.md`
4. **Fact check** — `bench/factcheck/factcheck.py` using Gemini 4 Neon (`gemini-4-neon`)
   over external claims → `docs/whitepaper/factcheck.json`
5. **White paper v2** — rewrite `docs/whitepaper/index.html` (light editorial theme,
   receipts, interactive Rust/Python charts, embedded measured data)
6. **Verify** — numbers in JSON checked against numbers in HTML; HTML parses; screenshot
   at desktop + print width; `cargo test` still green (no Rust changes expected);
   scripts rerun idempotently.
7. **Commit** in logical commits (spec/plan, python reference, bench harness + results,
   fact check, white paper).

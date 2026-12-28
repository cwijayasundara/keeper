# White paper v2 — Rust Keeper vs a compatible Python 3.15 Deep Agents implementation — Design

Date: 2026-12-28
Status: approved (user request: "do a full revision of the repo now ... compare this impl for a
compatible deepagents impl ... draft the white paper ... fact check using google neon")

## Intent

The existing white paper (`docs/whitepaper/index.html`) says, honestly, that **no Python /
LangChain implementation was benchmarked**; its comparison section is analysis only. The user
wants the measured answer: is the Rust persistent-agent framework + the update checker
(`crates/keeper-news`) more performant, lower-latency and lighter on hardware than a compatible
implementation of the same platform on Python 3.15 + LangChain `deepagents`?

So the revision has three parts:

1. **Build the comparable implementation.** A Python 3.15 + `deepagents` 0.7.56 service
   (`bench/deepagents_ref/`) implementing the same platform and the same HTTP contract:
   durable event inbox, one active run per session, background workers, sessions/messages,
   runs/steps, outbox, SSE stream, plus the update-checker app (sources, polling, items,
   canonical-URL dedupe, one-call daily digest).
2. **Measure both on the same machine with the same harness.** Reuse
   `examples/loadtest.rs` (already accepts `--base`) against both servers, add an
   update-checker workload (identical local RSS/Atom/HTML fixtures), a single-session
   low-latency loop, and resource footprint (cold start, idle/live RSS, CPU, artifact size).
3. **Rewrite the white paper** as a professional, self-contained report with *receipts*
   (proven/measured/tested/trusted), fact-checked with **Gemini 4 Neon**
   (`gemini-4-neon`), and commit the raw data + scripts so every number is reproducible.

## Goals

- Measured head-to-head numbers for: HTTP ingest, session read, end-to-end mock runs,
  SSE fan-out, single-session message→reply latency, sequential model-call latency,
  update-checker polling, digest cycle, cold start, idle/live RSS, CPU, artifact size.
- Real-model spot check with the same provider/model/prompt (Fireworks
  `deepseek-v4p1-flash-1214`) on both sides to show where the provider dominates.
- A fair Python implementation: real `deepagents` (`create_deep_agent` + LangGraph),
  FastAPI + uvicorn, same SQLite schema, same worker/scheduler/outbox semantics, same
  tuning opportunity (single process, WAL, one write lock). Not a strawman.
- Fact-check log (`docs/whitepaper/factcheck.json`): claim → verdict → evidence, produced
  by Gemini 4 Neon.
- New `docs/whitepaper/index.html`: editorial "research report" look, interactive
  Rust-vs-Python charts, receipt chips on every claim, print styles, no external assets.

## Non-goals

- Porting every Keeper feature to Python (approvals, webhooks, auth roles, memory files,
  dream, sandbox, X/Bluesky/HN pollers). The Python reference implements the core platform
  contract and the update checker path being compared; anything omitted is listed in the
  paper as a scope note.
- Claiming results generalize to other hardware, other Python stacks (LangGraph Platform /
  Agent Server), or multi-node deployments. Single machine, single node, honest limits.
- Fixing performance gaps found in either implementation.

## Approaches considered

1. **Analysis-only comparison (keep the current honesty note).** Cheap, but does not answer
   the user's question and the current paper already says so. Rejected.
2. **Benchmark a LangGraph/LangSmith managed server.** Not installed, not the requested
   "Python 3.15 deepagents impl of the same platform", and adds infra variables. Rejected.
3. **Build a compatible single-node Python 3.15 + deepagents implementation in-repo and
   benchmark it head-to-head (chosen).** Cost: ~1–2k lines of Python + bench scripts.
   Benefit: a real, reproducible head-to-head with the same harness contract.

## Design

### Python reference (`bench/deepagents_ref/`)

- `deepagents_ref/db.py` — SQLite (WAL, `synchronous=NORMAL`, `busy_timeout`, 16 MB page
  cache) with the same shared tables as Keeper (`sessions, messages, events, runs, steps,
  outbox`), plus the news tables (`sources, news_items, digests`). Process-wide write lock.
- `deepagents_ref/models.py` — LangChain `BaseChatModel` mock (deterministic, zero network)
  and the real Fireworks chat model (`ChatFireworks`, same model id/default as Keeper).
- `deepagents_ref/agent.py` — one compiled `create_deep_agent(...)` graph per process
  (default middleware, `InMemorySaver` checkpointer keyed by `thread_id = session_id`),
  invoked per run; LangChain callback counts model calls, tokens and per-call duration.
- `deepagents_ref/worker.py` — N asyncio worker tasks; `claim_batch` in one
  `BEGIN IMMEDIATE` transaction (indexed session selection, one active run per session,
  run row created inside the claim); persist messages/steps/outbox, finish run; 100 ms
  fallback tick + immediate `asyncio.Event` wake-up on enqueue.
- `deepagents_ref/updater.py` — update checker: source polling (RSS/Atom via `feedparser`,
  HTML anchor extraction fallback), canonical URL dedupe (same rules as Rust `url.rs`),
  daily digest (one model call, strict JSON plan, deterministic HTML fallback).
- `deepagents_ref/api.py` — FastAPI routes mirroring the Rust contract:
  `POST /api/sessions`, `GET /api/sessions/{id}`, `POST /api/sessions/{id}/messages`,
  `GET /api/runs`, `GET /api/runs/{id}`, `GET /api/stream` (SSE with `resync` on connect),
  `GET /healthz`, `POST /api/sources`, `POST /api/sources/{id}/poll`,
  `GET /api/news/items`, `POST /api/news/digest/run`, `GET /api/digests/latest`.
- `deepagents_ref/__main__.py` — `python -m deepagents_ref serve --port --data-dir --provider
  mock|fireworks --workers N`.

### Benchmark harness (`bench/compare/` + `scripts/compare.sh`)

1. `http-post`, `http-read`, `e2e`, `sse` via `examples/loadtest.rs` against both servers
   (mock model, 1000 concurrency / 1000 sessions, workers matched 4 and 8).
2. `latency`: one session, 100 sequential messages (post → wait terminal run) → p50/p95
   message→reply in-process latency, mock model; then 8 real Fireworks calls.
3. `updater`: local fixture HTTP server (`bench/fixtures/site/`) serving identical RSS/Atom/
   HTML feeds (including a 6.6 MB METR-shaped feed); create the same sources on both,
   poll all, compare wall time, items stored, CPU time, RSS delta. Then digest run:
   same items, one model call (mock → deterministic fallback; real → same model), wall + RSS.
4. `resources`: cold-start ms to first 200, idle RSS, RSS after 1000-session burst, peak
   CPU during burst, artifact sizes (release binary vs venv size), source LOC, dependency
   count, startup model init time.
5. All raw results → `docs/perf/2026-12-28-deepagents-comparison.json`; tables →
   `docs/perf/2026-12-28-deepagents-comparison.md`.

### Fairness rules

- Same machine, same data-dir semantics, fresh data dirs, same concurrency (1000),
  same harness binary, warm-up excluded, server + load generator on one machine (noted),
  mock provider on both for harness overhead; same real provider/model/prompt for the
  provider-dominated check.
- Python side matched on: worker count, SQLite pragmas, single process, 100 ms tick.
- Report what differs (e.g., Keeper's 12-connection pool vs Python's lock + single writer,
  deepagents' default middleware/system prompt, Rust writes steps vs Python writes steps).

### Fact check

`bench/factcheck/factcheck.py` sends each externally verifiable claim (references,
framework facts, model/Python facts) to Gemini 4 Neon (`gemini-4-neon`, low thinking) and
records verdict + reason + evidence URLs in `docs/whitepaper/factcheck.json`. Internal
measurement claims are cross-checked against the JSON results instead (deterministic
check in `bench/compare/render_data.py`), not sent to the model.

### White paper (`docs/whitepaper/index.html`)

Self-contained HTML/CSS/JS, light editorial theme (serif display + mono data, paper/ink
palette, amber accent), sticky TOC, print stylesheet, interactive side-by-side bar
toggles (Rust vs Python), receipt chips (`MEASURED` / `TESTED` / `TRUSTED` / `DERIVED`),
"what this does not establish" boxes, embedded results from the JSON so numbers cannot
drift. Sections:

00 Abstract & receipts · 01 Two implementations of one platform · 02 Architecture (Rust
framework → update checker; Python 3.15 + deepagents) · 03 Head-to-head measurements ·
04 Low latency & where the time goes · 05 Update checker workload · 06 Resources &
operating footprint · 07 Fairness, threats to validity, gaps · 08 Receipts & fact check ·
09 Verdict & when to choose which · Appendix (reproduce, repo map, references).

# Keeper load & performance report — 1000 concurrent requests

Date: 2026-12-28 · Machine: Apple Silicon MacBook, 16 cores, 64 GB RAM, macOS, `ulimit -n 1048575`
Binary: `keeper` release (`opt-level = 3`, `lto = "thin"`, `codegen-units = 1`) · Provider: `mock` · Clock scale: 0 (frozen)
Harness: `examples/loadtest.rs` driven by `scripts/loadtest.sh` (fresh data dir + high-budget `policy.toml` per scenario)

## Reproduce

```bash
# default: 1000 concurrency, 1000 requests, 200 SSE clients, all 4 scenarios
scripts/loadtest.sh
# single scenario / custom size
CONCURRENCY=1000 COUNT=1000 SCENARIOS="e2e" scripts/loadtest.sh
# worker scaling
RUN_WORKERS=1 SCENARIOS="e2e" scripts/loadtest.sh
```

The script writes a `policy.toml` with `max_model_calls_per_hour = 10_000_000` — the sample's default 60/hour budget would otherwise abort run 61+ of a 1000-message test (this was the first thing the baseline uncovered).

## Results: before vs after tuning

1000 concurrent HTTP requests (all 1000 in flight at once), 1000 distinct sessions.

| Scenario | Before (tuned-off baseline) | After tuning |
|---|---|---|
| **POST /api/sessions/:id/messages** ×1000 | wall **1.46 s** (686 req/s), p50 65 ms, p95 105 ms, **max 1448 ms** | wall **0.09 s** (**11,640 req/s**), p50 48 ms, p95 75 ms, **max 78 ms** |
| **GET /api/sessions/:id** ×1000 | 9,248 req/s, p50 75 ms, p95 100 ms | 10,606 req/s, p50 72 ms, p95 88 ms |
| **End-to-end runs** (1000 messages → 1000 mock runs done) | total **2.98 s** (335 runs/s), p50 **1876 ms**, p95 2922 ms | total **1.16 s** (**863 runs/s**), p50 **661 ms**, p95 1119 ms |
| **SSE fan-out** (200 EventSource clients + 500 posts) | post wall 0.13 s, p50 59 ms, 270k events received | post wall 0.19 s, p50 96 ms, 382k events received |
| Server RSS during run | 13 → 93–112 MB | 17 → 77–104 MB (see memory) |
| Server WARN/ERROR lines | 104–941 (`budget_exceeded`; harness config) | **0** |

Worker scaling (e2e, 1000 runs): `--run-workers 1` → 773 runs/s (p50 683 ms); default `4` → 993 runs/s (p50 572 ms); `8` → 975 runs/s. Four workers is the sweet spot — SQLite's single writer is then the floor.

Logging overhead: `RUST_LOG=info` POST throughput 12,444 req/s (p50 43.6 ms) = no measurable cost vs `warn` after moving to a non-blocking writer.

SSE trade-off: with 200 subscribers every event is serialized/queued per client; that path is now the slowest of the four and a candidate for further work (see Next steps).

## What was blocking / slow, and what changed

1. **SQLite busy-sleeps (the blocking call).** Concurrent writers (API + workers) hit SQLite's busy handler, which sleeps 1..100 ms on pooled threads; p50 65 ms with a 1.4 s tail and wild variance (0.13 s vs 1.46 s walls).
   → Added a process-wide FIFO `tokio::sync::Mutex` **write guard** (`db::write_guard()`): writers queue in tokio (µs wakeups) and hold SQLite's write lock only around their statements/transaction. Every write store function and every runner transaction takes it; readers never do. `busy_timeout` lowered to 2 s as a safety net.
2. **4-connection pool.** Readers and writers shared 4 connections.
   → `max_connections(12)` (WAL allows parallel readers; only 1 writer needs a connection at a time thanks to the write guard).
3. **`claim_batch` was O(pending events) per claim, with JSON parsing of every pending row** → O(N²) over a 1000-message burst.
   → Candidate selection is now SQL-side (indexed `GROUP BY session_id … ORDER BY MIN(priority), MIN(id) LIMIT 1`, NULL-session group handled separately); only the claimed rows are fetched and parsed.
4. **Claim + run creation were two steps** — with multiple workers two runs could start for one session.
   → The `runs` row is now inserted **inside the claim transaction**; `ClaimedBatch` carries `run_id`. `release_retry_or_fail` finishes the run (`failed/worker_error`) so a failed batch can never leave a session busy forever.
5. **Hourly budget check did `COUNT(*) FROM steps WHERE kind='model' AND created_at ≥ now-1h`** on every model call — with a frozen clock this grew with the whole steps table each round.
   → `model_usage(hour PRIMARY KEY, calls)` buckets updated in the same transaction as each model step (`runs::append_step`); `model_calls_last_hour` reads 1–2 rows. (Budget is now an hourly-bucket window; `steps` counting removed.)
6. **`GET /api/runs` sorted by `(started_at DESC, rowid DESC)`** — with equal simulated timestamps SQLite scanned/sorted the whole runs table.
   → `ORDER BY rowid DESC LIMIT ?` (insertion order = newest first, O(limit)); added indexes `runs(started_at)`, `sessions(last_active_at)`, `approvals(created_at)` for the other list paths.
7. **SQLite page-cache thrash as the DB fills.** Pure-runner benchmark (200 mock runs on the same DB, 200→800 sessions): 0.85 → 1.24 ms/run with the 2 MB default cache.
   → `PRAGMA cache_size = -16384` (16 MB per connection) + `PRAGMA mmap_size = 268435456`: same benchmark 0.63 → 0.89 ms/run and load-test rounds stay flat instead of drifting ~25% per round. Worst-case cache footprint 12 × 16 MB; observed steady-state RSS plateaus (~180–190 MB over 4 rounds, no per-request growth).
8. **Dispatcher pushed only 50 outbox rows per 100 ms tick** → up to 2 s delivery lag for 1000 replies.
   → Dispatcher drains back-to-back until the outbox is empty (like the worker).
9. **Single worker serialized every session's run** (fatal with real model calls: 1000 × ~1.5 s = 25 min).
   → `--run-workers` / `KEEPER_RUN_WORKERS` (default 4) worker tasks; claim transaction preserves one-active-run-per-session; enqueue endpoints call `AppState::notify_work()` (`notify_waiters` + `notify_one`); each worker wakes immediately on new work (`Notify`) and drains until idle.
10. **Blocking stdout logging.** Every HTTP request/run logs at `info`.
    → `tracing-appender::non_blocking` writer (drop-on-full channel, background thread).
11. **Per-run memory reads** were 4 separate queries → single `IN (...)` query, ordered in code (`memory_block`).

Two tuning-related bug fixes found by the 106-test suite while doing this: a double-acquire of the non-reentrant write guard in the final-reply path (deadlock, now scoped to the transaction) and the `claim_batch`/`release` run-lifecycle changes (tests updated for `run_id` in claims and recovery via the claimed run).

## Memory

- Cold RSS ~17 MB.
- After a 1000-connection burst: ~77–104 MB (transient connection buffers and SQLite caches; retained by the allocator).
- Four consecutive 1000-run e2e rounds on one server: RSS 17 → 114 → 150 → 180 → 219 MB with 8 MB caches, plateauing around ~190 MB with 16 MB caches, and e2e wall flat (~1.4–1.5 s per round) instead of degrading. No per-request leak observed; growth is bounded by SQLite's per-connection page cache ceiling (12 × 16 MB) plus allocator arenas.
- DB on disk grows ~2 MB per 1000 sessions/runs (events + messages + runs + steps + outbox).

## How to compare with a Python / LangChain implementation

Benchmark the same *harness contract*, not the model:

1. Implement the equivalent HTTP surface on the Python side — `POST /api/sessions`, `POST /api/sessions/{id}/messages` (enqueue into a durable queue + return `{event_id}`), `GET /api/sessions/{id}`, `GET /api/runs`, `GET /api/stream` — with the same semantics: durable inbox, one active run per session, background worker(s), outbox.
2. Use a **stub/mock model** on both sides (deterministic, zero network) to measure stack overhead: enqueue throughput/latency, run throughput with N sessions, API read throughput, SSE fan-out, RSS.
3. Then run the **same real model** (e.g. Fireworks `deepseek-v4p1-flash-1214`) on both and compare end-to-end message→reply latency and concurrent-session throughput with `--run-workers`/worker count matched; with real models the provider latency dominates and the harness difference shows up as queueing delay and how many runs proceed in parallel.
4. Match deployment details for fairness: same machine, same concurrency (1000 in flight), same keep-alive settings, uvicorn/gunicorn workers × threads vs Rust worker tasks, SQLite vs Postgres (if Python side uses Postgres, note the storage difference), same response bodies (include comparable fields), warm-up round excluded, and report p50/p95/p99 + wall + errors + RSS.
5. Feed the same `scripts/loadtest.sh` harness against the Python base URL: `BASE=http://127.0.0.1:8000` variant of the script, or run the individual scenarios from `examples/loadtest.rs` (`--base`).

Reference numbers to beat/compare (this machine, mock provider, 1000 concurrent): **11.6k msg/s enqueue, 10.6k session reads/s, ~860–990 runs/s end-to-end (p50 ~0.57–0.66 s), 0 errors**, in ~100 MB RSS.

## Next steps (not blocking)

- SSE: pre-serialize stream payloads once per event (`Arc<str>`) so 200+ subscribers don't each run `serde_json`/format; consider a coalescing broadcast for slow clients.
- Replace SQLite with Postgres for multi-writer scaling beyond ~12k writes/s (the store layer is already isolated behind `store::*`).
- Optional batched enqueue (group-commit) for >20k msg/s ingestion.
- The load generator shares the machine with the server and polls `/api/runs` every 25 ms for completion; numbers are conservative.

---

## Real-model test: 1000 concurrent requests, web search disabled

The harness supports the real Fireworks/DeepSeek model (`PROVIDER=fireworks`, key read from `./.env` automatically). Web tools are **off** in two layers: `DENY_TOOLS` (default `["web_search", "web_fetch", "fetch_url"]`) is written into the run's `policy.toml`, denied tools are **not advertised to the model at all** (removed from the tool list sent to the provider) and the executor refuses them if the model hallucinates a call. No internet request is made.

### 1. Pre-flight (tiny, cheap — a few cents)

```bash
# from the repo root; ./.env must contain FIREWORKS_API_KEY
PROVIDER=fireworks RUN_WORKERS=8 CONCURRENCY=8 COUNT=8 SCENARIOS=e2e scripts/loadtest.sh
```

Validated on this machine: 8 sessions, 8 real `deepseek-v4p1-flash-1214` calls, **1.00 model calls/run**, all `done / messaged`, p50 749 ms, p95 1418 ms, 0 errors. Run a run trace in the UI (or `curl /api/runs`) and check no `web_search`/`web_fetch` step appears.

### 2. The 1000-concurrent run

```bash
PROVIDER=fireworks \
RUN_WORKERS=32 \
CONCURRENCY=1000 COUNT=1000 \
SCENARIOS=e2e \
MAX_STEPS=3 \
SEED=false \
DEADLINE_SECS=900 \
scripts/loadtest.sh
```

Use `SEED=false` for real-model runs: otherwise the seeded `note_changed` scan on session `main` runs an *extra* real-model run that hits `MAX_STEPS=3` and logs one `run finished abnormally … max_steps` warning (harmless, not part of the 1000 test sessions).

Reference result (this machine, `RUN_WORKERS=32`, Fireworks `deepseek-v4p1-flash-1214`): 1000/1000 `done / messaged`, **1000 model calls (1.00/run)**, enqueue phase 0.17 s, total wall **24.7 s (41 runs/s)**, reply latency p50 11.9 s / p95 22.9 s — that is queueing: 1000 runs / 32 workers × ~0.79 s per model call; p50 = half the batch waiting on 32-wide concurrency. Raise `RUN_WORKERS` (64 → ~12 s, 128 → ~6 s if Fireworks permits, watch for 429s).

- **What "1000 concurrent requests" means here**: 1000 `POST /api/sessions/{id}/messages` fire at once (`enqueue_phase` in the output — ~0.1 s, no model work in the request). The runs then execute on `RUN_WORKERS` parallel workers (one run per session at a time). 1000 simultaneous *model* calls would need `RUN_WORKERS=1000`, which Fireworks rate limits will not allow.
- **Prompt**: the script defaults to `Load test ping {i}. Reply with exactly: ok {i}. Do not call any tools.` with `MAX_STEPS=3` so each run is one cheap completion (observed avg 1.00 call/run). Override with `MESSAGE="…"` / `MAX_STEPS=…`.
- **Timing**: each real call is ~0.7–1.5 s here. Approx wall time = `1000 × avg_run_seconds / RUN_WORKERS` → ~30–45 s at 32 workers, ~15–20 s at 64, ~2 min at 8. `DEADLINE_SECS` bounds the wait.
- **Cost**: ~1000 model calls (one per run; the system prompt + memory + tool schemas are the bulk of input tokens).
- **Rate limits**: this stack does not retry model calls. If Fireworks throttles, the status breakdown shows `failed / failed` runs and a `sample error: … provider_error: rig: … 429 …`. Lower `RUN_WORKERS` (e.g. 16 → 8) and/or raise it until you see the first 429s; `MAX_MODEL_CALLS_PER_HOUR` is already set to 10M by the script so the app's own budget is not a factor.
- **Read what it prints**: `enqueue_phase` = POST ingestion under 1000-way concurrency; `total_wall` / `runs/sec` = real-model completion throughput; `status breakdown` = done/deferred/aborted/failed; `total_model_calls` and `avg_calls_per_run` = cost shape; p50/p95/p99 of `message → run complete` includes model latency and queueing.
- **Web is off**: `DENY_TOOLS` defaults to `["web_search", "web_fetch", "fetch_url"]`; re-enable only with `DENY_TOOLS="[]"`.
- **No internet at all (optional)**: the only other outbound calls are the model provider itself; `fetch_url` is in the deny list and `egress.allow_hosts` is `[]`.

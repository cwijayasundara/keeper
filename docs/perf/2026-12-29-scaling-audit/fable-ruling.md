# Fable 5.2 rulings on the white paper claims

**Stage 1 audit of the white paper: claims against code and raw data.** Judge model: Fable 5.2 (`claude-fable-5-2`). Read-only; nothing was built, started or run. Paths are relative to ``; "perf/" means `docs/perf/2026-12-28-`.

| # | Claim (short quote) | Verdict | Evidence | Favours | Suggested correction |
|---|---|---|---|---|---|
| 1 | "Python asyncio" column in "1,000 real-model sessions" (37.79 s, 244 MB) and in the interleaved probe (490 ms, 14.1 tokens) | WRONG (label) | `bench/compare/bench.py:163-166` starts the `python` arm with no `--executor`; `bench/deepagents_ref/deepagents_ref/__main__.py:25` defaults to `threads` since commit 59aa565 (28 Dec 23:29). The 1,000-run data (06:04, 29 Dec) and the probe (`real_fair_probe.py:72`) came after. Data agrees: `python` at 16 workers has idle 190 MB and cold start 1,071–1,462 ms in the 1,000 run, against 158 MB and 660–675 ms in the earlier 100 run. | Neither | Relabel as "threads on GIL build" or rerun with `--executor asyncio`; pass the flag explicitly in the harness. The mock-load asyncio rows predate the flip and look genuine. |
| 2 | "Rust ran 3.58× as many agent jobs as Python asyncio" (title: Rust vs Python) | MISLEADING | Numbers are right (841 / 235). But `perf/tuning-probe.json` has a plain LangChain `create_agent` at 0.64 ms per run, Deep Agents default at 2.60 ms, and Rust `run_batch` at 0.69 ms (`micro.json`). The gap is Deep Agents default middleware against a hand-written loop, not the language. | Rust | Headline as "Keeper runner vs Deep Agents default harness"; add a lean Python arm before any language claim. |
| 3 | "Quote the four-worker result only" (Rust 8-worker cell "not interpreted") | MISLEADING by selection | Rust mock e2e 4→8 workers: 841 → 247 runs/s (repeats 691 / 154 / 247). CPU rose only 2.21 → 3.51 s while wall rose 1.19 → 4.04 s, so the process was mostly waiting. Threads at 8 workers were tight (438–462) and Rust ingest at 8 workers was fine (6,524–8,763), which argues against pure host noise. | Rust | Report it as an open negative-scaling result (0.56× of threads at 8 workers) and rerun a worker sweep on a quiet host. |
| 4 | "Without a model wait, Rust finishes 3.6× the work" as a scaling result | PARTLY | No arm scales with workers on mock: asyncio 235 → 227, threads 420 → 442, Rust 841 → 247. Rust costs 4.76 ms per run-slot under load against 0.69 ms in-process, so it is bound by the serialised SQLite writer (`crates/keeper-core/src/db.rs:14-19`) (the paper says so itself in ch. 6). Asyncio is CPU-bound in the graph (4.25 ms per run against 3.72 ms). | Rust | Say it is one operating point with three different bottlenecks, not a scaling curve. |
| 5 | "1,000 real sessions" shows what happens at scale | UNTESTED for scaling | Both designs run one batch per worker (`crates/keeper-core/src/runtime/mod.rs:140-176`, `worker.py:102-114`). So 1,000 sessions is a queue drained by 16 in-flight calls; wall × 16 ÷ 1,000 gives 0.57–0.64 s, which is provider latency. From 4 to 16 workers all arms scale about 3.1–3.5× (100-session rows). | Neither | State that the bottleneck is worker count × provider latency; test hundreds of in-flight calls. |
| 6 | "parity within noise, as the real-model runs show" (derived ratio 1.01–1.02) | MISLEADING | Measured: Rust 39.98 s (38.47–41.18) against threads 35.82 s (34.23–36.22); the ranges do not overlap and Rust is about 10% slower. At 100 sessions and 4 workers it is 20.74 s against 17.47 s (19%). The paper also says "threads finished slightly ahead", which contradicts "parity". | Rust | Say Rust was 6–19% slower with the real model as configured, and give the cause (row 7). |
| 7 | "Held equal: hosted model, user prompt"; "the likely reason is the request, not the runtime" | PARTLY | The token explanation holds: in `perf/real-fair-probe.json`, calls with 5 output tokens take 449 ms (Rust, n=3), 474 and 456 ms (Python arms, n=14 each). But the system prompts differ by design. Python's says "Reply with a short final answer" (`agent.py:19-22`); Keeper's says to end with an empty reply unless attention is needed (`crates/keeper-core/src/agent/context.rs:20-28`). | Python (real-model walls) | Run both with the same system prompt and tool set, or present the gap as a cost of Keeper's prompt. |
| 8 | "both client stacks see the same provider distribution" (identical request probe) | MISLEADING | `perf/equal-request-probe.json`: rig p50 935 ms (834–948), p95 3,493 ms, 117 mean output tokens; ChatFireworks p50 698 ms (626–911), p95 1,527 ms, 60 tokens. Round means are 1,213–1,323 ms against 675–1,037 ms, with no overlap. | Rust | Report rig as slower in this probe, cause unknown; rerun with identical bodies (`max_tokens`, cache key) and n ≥ 100. |
| 9 | "Both implementations are the same kind of system: a long-lived daemon with a durable inbox" | PARTLY | Python keeps conversation state in `InMemorySaver` (`agent.py:78`), lost on restart. It has no start-up recovery, so a run left `running` blocks its session for good (claim filter at `db.py:165-168`). Rust has `recover()` (`runtime/mod.rs:251-287`) and reloads history from SQLite. The paper discloses this only inside a fold. | Python (perf: no checkpoint writes) | Say in the main text that the Python arm is not persistent; add a durable-checkpointer arm. |
| 10 | Always-on and proactive behaviour is what the numbers describe | UNTESTED | Every benchmark server runs with `--clock-scale 0 --seed false` (`bench.py:149`); `clock.rs:30-38` shows scale 0 freezes the clock, so timers and cron can never fire. All load is human messages or API calls; polling is triggered by `POST /api/sources/:id/poll` with sources disabled (`bench.py`, `suite_updater`). No restart, timer or self-wake is measured on either arm. | Neither | Add a proactive test: real clock, many timers firing, kill and restart mid-burst. |
| 11 | "Same SQLite … 16 MB page cache, 256 MB mmap" | WRONG (detail) | Python sets no `mmap_size` (`db.py:80-84`); Rust does (`db.rs:63`). Rust also has a 12-connection pool; the asyncio arm uses one connection. | Rust (slightly) | Fix the text or add the pragma. |
| 12 | "prefix changes every run" (Rust prompt-cache tuning item) | PARTLY | True in production (`context.rs:30` writes the current time). In the benchmark the clock is frozen, so Keeper's 906-token prefix is identical for every call in a server's life. | Rust (small, real-model runs) | Run real-model tests with the real clock. |
| 13 | e2e throughput and "CPU seconds" compare the servers' own work | PARTLY | The load generator fetches `GET /api/runs?limit=count+16` every 25 ms (`examples/loadtest.rs:267-287`), about 1,000 rows per poll. On the single-loop arm that shares the thread doing agent work. In the real-model run Rust uses 8.89 s CPU for 1,000 runs against 2.21 s on mock, so that table's CPU is mostly polling. | Rust on mock e2e (bounded, roughly ≤15%) | Detect completion over SSE; drop or caveat real-run CPU. |
| 14 | Figure 1 and "runs/s = workers ÷ (runtime cost + model time)" | PARTLY | It is labelled derived. But it assumes linear worker scaling, which rows 3 and 4 contradict at the measured end; the "runtime cost" per slot (4.8 / 17.0 / 9.5 ms) is contention, not harness cost. | Neither | Measure the curve with an injected mock delay (`KEEPER_MOCK_DELAY_MS` exists at `model/mock.rs:148`). |
| 15 | "Deep Agents' default graph takes 2.60 ms … 4.1× a plain agent" | PARTLY | The same quantity is 3.72 ms in `micro.json`, 2.60 ms in `tuning-probe.json` and 3.98 ms in `tool-selector-probe.json`. The ratio ranges from 4.1× to 6.2×. | Neither | Give a range, or measure all in one run. |
| 16 | SSE: "2,383 vs 861 vs 249" driver POSTs/s | PARTLY | Not the same work: events received were 571,787 (Rust), 218,638 (asyncio) and 613,695 (threads). Python publishes fewer event kinds and batches outbox delivery (`worker.py:173-179`); Rust publishes per item and per delta (`dispatcher.rs:59-67`). | Mixed (Rust does more) | Report events delivered per second alongside. |
| 17 | "e2e message → terminal run 694 / 2,176 / 1,416 ms" called latency | PARTLY | In a 1,000-session burst this is queue wait, roughly half the total wall, at 25 ms poll granularity. | Neither | Call it time in queue. |
| 18 | "Poll four sources 98 / 288 / 263 ms"; "same outputs" | SUPPORTED (thin) | Matches `perf/deepagents-comparison.json`; a second run gave 101 / 247 / 269 ms. One shot per arm. All store 100 items, but digest HTML is 39,655 bytes (Rust) against 4,324 (Python). | Neither | Repeat at least 10 times; drop "same" for the digest. |
| 19 | "Idle memory 20 vs 127 / 159 MB (6.3×)"; cold start 30 / 554 / 2,347 ms; sizes | SUPPORTED | Matches JSON. Measured 1.2 s after start with no requests, no sources and no seeded memory. Under mock load the ratio is 1.27× (120 against 152 MB). Long-run growth is unmeasured; `InMemorySaver` never evicts. | Neither | Add a soak test for steady-state RSS. |
| 20 | Threads arm: mock numbers and the 2,347 ms cold start describe one build | PARTLY | The threads mock-load rows show cold start 494–558 ms; the resources rows show 2,289–2,484 ms. The load rows predate the readiness barrier the paper describes. | Unclear | Rerun the threads load rows on the current code. |
| 21 | "Continuously draining dispatcher … no 100 ms tick latency for outbox delivery" | WRONG (detail) | The dispatcher sleeps one tick before each drain (`runtime/mod.rs:192-194`); only run workers get the `Notify`. Python's sleeps 50 ms. | Rust | Reword; not on the measured path. |
| 22 | "atomic step transactions (assistant message + tool results + step)" | PARTLY | On the final-reply path the step is its own write (`agent/runner.rs:208-221`), then message plus outbox (`:243-251`), then finish (`:706-728`): three transactions. | Rust | Say atomic for tool steps only. |
| 23 | Rust "wakes itself: timers, cron, heartbeat" | PARTLY | Scheduler and timers exist and are tested (`runtime/scheduler.rs`, `tests/timers.rs`). The default news profile seeds only `instructions.md` (`crates/keeper-news/src/seed.rs:389`), and my grep found no heartbeat or timer seeding there. | Rust | Scope the claim per profile. |
| 24 | "Rust 0.69 ms whole batch vs 3.72 ms Python graph alone" | SUPPORTED | `examples/runbench.rs` times claim, run and persistence; the Python figure is the graph only. Single-threaded, uncontended, empty memory. | Neither | None; note it does not predict load (row 4). |
| 25 | "Every benchmark figure traces back to a results file" | PARTLY | Headline figures match the JSON (3.58, 2.00, 6.3, 1,000-run medians and ranges). Binding numbers to files does not validate arm labels (row 1), and the Gemini check covers external claims only. | Neither | Record the exact server command line in each result row. |

**Overall verdict.** The arithmetic is honest and the paper's caveats are better than most, but its conclusions outrun its experiments in three ways.

- **It is not a Rust-versus-Python result.** The mock gap is real, but the paper's own micro data attributes it to Deep Agents' default middleware.
- **It does not answer "which one scales".** The mock test is one operating point with three different bottlenecks. The only worker-scaling data shows Rust getting slower with more workers and is set aside. The real-model test measures worker count times provider latency, with both arms capped at 16 in-flight calls.
- **Persistent, always-on and proactive behaviour is never exercised.** The clock is frozen in every benchmark, and the Python arm keeps conversation state in memory.

One arm label is wrong on the evidence (row 1), and two readings of the real-model data lean towards Rust (rows 6 and 8). The footprint, cold-start and polling results stand.

**Experiments that would settle the open questions:**
1. Rerun the real-model 1,000-session run and the interleaved probe with `--executor asyncio` passed explicitly.
2. Add a lean Python arm (`create_agent`, no Deep Agents middleware) and a Deep Agents arm with a durable SQLite checkpointer.
3. Sweep workers 1 to 64 on a quiet host for all arms, with a fixed injected model delay of 0, 10, 50, 200 and 500 ms, to measure Figure 1 and explain the Rust 8-worker collapse.
4. Run hundreds to thousands of in-flight runs with the delay mock, recording memory per in-flight run and tail latency.
5. Use the same system prompt and tools on both sides with the real model, interleaved, n ≥ 100 per arm.
6. Test proactivity and persistence: real clock, many timers firing, `kill -9` mid-burst, restart, then count lost or stuck runs and recovery time.
7. Run a multi-hour soak with multi-turn sessions for RSS growth, detecting completion over SSE instead of polling `/api/runs`.

---

**Stage 2 ruling** (judge: Fable 5.2, `claude-fable-5-2`; read-only). I read `load.jsonl`, `summary.txt`, `behaviour.txt`, `idle-cpu.jsonl`, `poll.jsonl` and all of `bench/audit/`. Figures are medians (min–max) in runs/s.

## 1. Which one scales

**(a) One process each: Rust.**
- **No model wait, 4 workers:** Rust 933 (675–988), threads 505, asyncio 243.
- **600 ms stub, burst, workers 16 → 64 → 256 → 1,024:**

| Arm | 16 | 64 | 256 | 1,024 |
|---|---|---|---|---|
| Rust | 25.5 | 94.6 | 290 | 556 |
| asyncio | 24.5 | 86.8 | 142 | 155 |
| threads | 24.2 | 64 | 96 (2.4 GB) | not run |

- **Open loop, workers sized to rate:** Rust holds p50 near 620–670 ms to 400/s and 781 ms at 600/s. Asyncio is already at 1.4 s at 100/s and 17.7 s at 400/s.
- All arms are equal up to about 64 in-flight calls.

**(b) Equal machine, four asyncio processes: throughput tie, Rust far cheaper.**
- Stub at 1,024 workers: 527 (473–542) against Rust 556 (476–605). Open 400/s: both 379, p50 632 against 670 ms.
- Rust is ahead at 600/s (543, p50 781 ms, against 470, p50 2.3 s) and on mock (933 against 611).
- Cost in the 1,024-worker burst: 962 MB against 182 MB, 20 against 8.4 CPU-seconds.
- Challenge to the label: `asyncio*4` is four independent shards with four SQLite writers and no shared inbox. Rust was not given the same sharding, so this understates Rust.

**(c) Language versus framework: mostly framework.**
- Mock, 4 workers: Deep Agents asyncio 241, lean `create_agent` 642, Rust 806. Middleware accounts for about 2.7× of the headline gap; the remainder is about 1.26×, and lean Python used less CPU (1.46 against 1.90 s).
- At 1,024 in flight: lean single process 274, Rust 592, lean ×4 876 (at 856 MB).
- The single-process ceiling is a language/runtime property (one core), but it is removable with processes. The lean arm has no policy, budgets or memory files, so it is a lower bound.

**(d) Where Rust stops: about 550–930 runs/s, from write-lock contention, not CPU.**
- At 1,024 workers it uses about 1.5 cores and reaches a third of the ideal 1,700/s.
- `claim_batch` takes the process-wide write guard and `BEGIN IMMEDIATE` before knowing whether work exists (`store/events.rs:125-126`).
- Every idle worker does this each 100 ms tick, and `notify_work` calls `notify_waiters`, waking all idle workers per enqueue (`runtime/mod.rs:44-47,146-149`).
- Measured consequences: idle CPU 0.022 → 0.75 cores from 4 to 1,024 workers (asyncio 0.008 → 0.18). Over-provisioned at 50/s, Rust p50 is 843 ms and 28 CPU-seconds, against 620 ms and 4 s with 48 workers.
- Bimodal repeats are intrinsic, not host load: 8 workers 208 against 863/882 (load 23 / 19 / 21); 256 workers 174 against 290/317; 1,024 workers 263 against 592/644.
- My best explanation is a convoy on the write guard plus the 12-connection pool. That is inference; no server logs survived to confirm it.

Two stage 1 corrections: the 8-worker result is bimodal, not monotone negative scaling. Polling bias (row 13) is not confirmed: polling costs every arm about 12%.

## 2. Persistent / always-on / proactive

| Property | Rust Keeper | Python reference | Whose limitation |
|---|---|---|---|
| Persistent | Yes: 8 turns remembered, turn 9 sees history after restart, `kill -9` leaves 0 stuck (4 interrupted, all 20 answered). | No: state lost on restart; 4 runs stuck `running` and those sessions unusable, even in the durable variants. Threads arm forgets within a session (turns seen 1,1,1,2,1,2,3,2) because each thread has its own `InMemorySaver`. | Reference. Deep Agents accepts a durable LangGraph checkpointer; inbox crash recovery is outside the library either way. |
| Always-on | Yes, but idle CPU grows with workers (above). | Runs as a daemon; cheaper idle CPU, 6× the idle memory. | Neither. |
| Proactive | Shown once: a timer fired and produced a run (`timer.js`, mock, clock ×60). | None: `/api/timers` returns 404; only 1 s source polling. | Reference. As far as I know the Deep Agents library has no scheduler; cron is a LangGraph Platform feature, not measured here. |

The Rust 400 in `behaviour.txt` is a harness payload error (`in_minutes: 0`), not a Rust failure.

## 3. Verdict on the eight main claims

1. **"Rust ran 3.58× as many agent jobs as Python asyncio": reword.** "Keeper ran 3.8× as many no-model runs as a single-process Deep Agents service (933 against 243). About 2.7× of that is Deep Agents' default middleware; a lean LangChain agent reaches 642."
2. **"Threads … still 2.00× behind": reword.** "1.85× behind (505), and the threads reference loses conversation memory between turns."
3. **"Quote the four-worker result only": remove.** Replace with: "Keeper's throughput is bimodal under contention (one in three repeats 3–4× slower) and plateaus near 550–900 runs/s on its single SQLite writer."
4. **"Once a hosted model had to answer, the advantage disappeared": reword.** "Up to about 64 concurrent calls all arms are equal. Beyond that, one asyncio process saturates near 150 runs/s; Keeper reaches about 550; four Python processes match Keeper at 5× the memory."
5. **"With 1,000 real sessions, Rust loses its lead" and the asyncio column: remove.** The arm was mislabelled, the test had 16 calls in flight, and prompts differed.
6. **"Idle memory 6.3× less; cold start 30 ms": keep.** Reconfirmed (20 against 126 MB). Add: "Keeper's idle CPU is higher and grows with worker count."
7. **"Polls about three times faster": keep.** Reconfirmed over 8 repeats: 76–95 ms against 252–357 ms.
8. **"Same kind of system … same SQLite settings": reword.** "The Python reference is neither persistent nor proactive: state is in memory, crashed runs stay stuck, there are no timers. Keeper recovered all 20 sessions after `kill -9`."

## 4. What is still unproven, and harness weaknesses

- **Short, noisy runs:** 2–5 repeats, 12–15 s open-loop cells, host load 5–44. The real-model cell (2 repeats, 34–105) supports no ruling.
- **Stub is not a provider:** local HTTP, no TLS, 4 tokens, no tool calls, and it shares CPU with the servers.
- **Sharding asymmetry:** only Python was sharded, and the driver's 256-socket cap is per port, so the ×4 arm gets four times the client sockets.
- **Workload shape:** single-message sessions only. `asyncio-durable` therefore reloads an empty history; its cost on long sessions is unmeasured, and it still fails crash recovery.
- **Open-loop config mismatch:** threads ran at 256 workers, others at 1,024.
- **Completion detection:** an external reader scans the SQLite file every 20 ms. The effect looks equal across arms but is not zero.
- **Rust clock:** still frozen in every load cell.
- **Proactivity:** one timer, accelerated clock, mock model. Cron, heartbeat, timers under load and the Python source poller are untested.
- **Not attempted:** Rust sharded, a fix for the claim/tick design, Postgres, multi-node, soak or memory growth, tool-calling runs, the cause of the bimodality.

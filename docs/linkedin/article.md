# Does the Agent Runtime Actually Matter? Benchmarking Rust vs. Python 3.15 + LangChain Deep Agents

*The same always-on agent platform built twice — in Rust and in Python 3.15 on LangChain Deep Agents — then measured head-to-head on one machine. Full white paper, raw data and reproducible scripts: github.com/cwijayasundara/keeper*

Every team building agents eventually asks the same question: **does the runtime actually matter?** When every reply waits on a language model, the framework feels like plumbing.

So I built the same platform twice. **Keeper** is a persistent, proactive agent framework in Rust — a durable event inbox, worker pool, scheduler, policy and approvals, memory files, an outbox, an SSE stream, and a website update checker built on top. Alongside it I built a compatible Python reference on **CPython 3.15 + LangChain Deep Agents 0.7.58**: same HTTP contract, same SQLite schema, same update checker, same fixtures, same Fireworks model.

Then I measured both — 1,000 concurrent sessions, a mock model for runtime overhead, a real Fireworks model for provider-bound work, and an interleaved per-call probe to separate the two.

> **The short answer:** Rust is clearly faster, lower-latency and lighter for what the runtime itself does — 3.6× more completed runs per second, 4.5× lower single-session latency, 6.3× less idle memory and 18× faster cold start. Once a real model call dominates the request, the two are at parity — and the small Python lead you might see is output tokens, not runtime.

## What the numbers say

- **End-to-end runs (mock model, 1,000 concurrent, 4 workers):** Rust **841 runs/s**, Python asyncio **235**, Python threads **420** — 3.6× and 2.0× gaps.
- **Single-session reply (mock):** **1.4 ms** vs 6.2 ms (asyncio) / 6.6 ms (threads). Update-checker polling: **98 ms** vs 288 / 263 ms.
- **Footprint:** **20 MB idle · 30 ms cold start · 21.6 MB binary** vs 127–159 MB · 554–2,347 ms · 165–180 MB virtual environments.
- **Real Fireworks model, 1,000 concurrent, 16 workers:** **39.98 s / 37.79 s / 35.82 s** — all three arms completed 1,000/1,000 with zero errors and one model call per run.

[IMG:fig-numbers.png]
[CAPTION:Runtime overhead — mock model, no provider wait. Median of three fresh-server repeats; full ranges and p50/p95 in the white paper, §04.]

## Two designs, one platform

Both implementations are the same kind of system: a long-lived daemon with a durable events inbox, workers that wake on events or timers, one agent loop per run, an outbox for what reaches the user, and SQLite underneath.

**Keeper (Rust)** is a four-crate workspace. `keeper-core` is the framework: one agent type (the runner), N run workers, timers and heartbeats, allow/ask/deny policy, approvals, budgets, retry plus circuit breaker, versioned memory files, compaction, audit and metrics. `keeper-web` adds an SSRF-safe fetch and search pack. `keeper-news` is the update checker: sources, deterministic polling, canonical-URL dedupe, and a daily brief from one strict-JSON model call with a deterministic fallback. 9 advertised tools in the news profile (6 core + 3 web; the benchmark denies web, so 6), up to 17 in the assistant profile.

**Python (Deep Agents)** implements the same contract in FastAPI + `create_deep_agent`: the same shared tables and claim transaction, one active run per session, SSE, and the same update checker. Deep Agents brings its own default middleware and tools — filesystem, the `task` subagent, summarization, tool-call patching. Python was measured twice: a single-loop **asyncio** arm on stock CPython 3.15, and a **multithreaded** arm running OS-thread workers on the free-threaded CPython 3.15 build with the GIL off.

[IMG:fig-architecture.png]
[CAPTION:Two designs, side by side. Keeper spends its complexity on proactivity, governance and memory; the Python reference port focuses on the Deep Agents harness and omits Keeper's governance layer.]

The reference also isolates code execution behind an NVIDIA OpenShell sandbox in the assistant profile — kernel-level filesystem, syscall and network policy, credentials injected only at approved endpoints; the white paper covers that boundary. Approvals, auth roles, memory files, policy budgets and the X/Bluesky/Hacker News pollers stay Rust-only — this is a like-for-like runtime comparison, not a feature-parity score.

## How it was measured

- One Apple M4 Max: 16 cores, 64 GB RAM.
- One load generator for both sides: 1,000 concurrent requests, 1,000 sessions, three fresh-server repeats.
- A deterministic **mock model** (no network) for runtime overhead; real **Fireworks `deepseek-v4p1-flash-1214`** for provider-bound work.
- Median with min–max ranges; cold start, idle RSS, whole-process CPU and artifact size recorded.

## Runtime overhead: where Rust wins

With no provider wait, the harness is visible. Rust completes **841** end-to-end runs/s against **235** for Python asyncio (3.6×) and **420** for the free-threaded thread arm (2.0×). Under 1,000-session load (4 workers), p50 message → reply is **694 ms** against **2,176 / 1,416 ms**.

The Python per-run cost is dominated by the **Deep Agents middleware stack**: a Deep Agents graph invoke takes 2.6–4.0 ms on the mock model versus 0.64 ms for a plain LangGraph `create_agent` and 0.69 ms for the whole Rust `run_batch`. SQLite is not the bottleneck on either side — Python's claim + persist + finish is 0.11 ms.

HTTP ingest and session reads are closer (1.26× and 1.11× at four workers). The large ratios live in the agent path, not in REST plumbing.

### The multithreaded Python arm

Running the same Python code on CPython 3.15's free-threaded build with OS-thread workers closes part of the gap: **420 runs/s** end-to-end, 1.8× the asyncio arm — still 2.0× behind Rust. It pays for that elsewhere: ingest drops to 3,450 req/s, SSE streaming throughput to 249 req/s (vs 861 asyncio), and memory rises to 220 MB peak at four workers and 392 MB at 16 workers (16 compiled graphs, vs 53 MB for Rust).

## With the real model, the provider is the floor

Under real Fireworks, single-session replies took **615–680 ms in Rust** and **614–694 ms in Python** over three 8-call loops. At 100 concurrent sessions Python's medians were slightly lower (20.74 s Rust vs 17.47 s threads at 4 workers; 6.42 s vs 5.65 s at 16).

A controlled interleaved probe explains why — and it is not a runtime difference. I sent the same single-message prompt to all three servers in **18 rotating rounds**, reading token counts from each server's own run record.

[IMG:fig-real-model.png]
[CAPTION:Interleaved per-call probe, real Fireworks model, 18 rounds × 3 arms — wall ≈ 507 ms + 4.1 ms × output tokens (r = 0.59).]

- **Output tokens (including reasoning), mean:** Rust **45.8** (range 5–137) vs **14.1** asyncio / **11.0** threads (medians 46 vs 5 / 5). Paired same-round wall difference: −29.7 ms / −33.5 tokens (asyncio), −59.1 ms / −26.5 tokens (threads).
- Rust's request elicits about 30 extra serially-decoded tokens; its own runtime costs 0.7 ms per run against 4 ms in Python. The Python arms send ~3× more **input** tokens (2,867 vs 906), but cached prefill is nearly free.
- At 1,000 concurrent sessions with 16 workers, all three arms finish 1,000/1,000 with zero errors in **39.98 s (Rust), 37.79 s (asyncio), 35.82 s (threads)** — provider-bound, about 63 sequential runs per worker × per-call latency. Memory: 144 / 244 / 392 MB peak RSS.

The one-model-call daily digest tells the same story: 3.5 s Rust vs 4.2 s asyncio / 3.4 s threads. An identical-request probe through both client stacks (60 input tokens, no tools) gave p50 935 ms in Rust's `rig` client vs 698 ms in LangChain's ChatFireworks, with output reasoning tokens varying 83–140 vs 29–90 per round; the same request repeated raw varies 14–292 reasoning tokens and 0.56–1.75 s per call.

## Where the next wins are

A code-level deep dive into both hot paths found concrete, measured opportunities.

### Rust: SSE fan-out, prompt caching, per-step SQL

- **SSE fan-out is the hotspot.** With 200 subscribers the SSE scenario burns **6.43 s CPU vs 0.41 s** for the same 1,000 posts without subscribers. The stream handler serializes each event payload per subscriber, and every token delta is its own event. Fix: pre-serialize once and coalesce deltas every 40–60 ms.
- **Prompt-cache ordering.** `Current time` sits before the memory block in the system prompt, so the cached prefix changes every run. Providers auto-cache prefixes (97% cached tokens on a repeated 5.9k prompt; cold prefill ≈ 13 ms per 1,000 tokens). Move dynamic fields to the end.
- **Per-step SQL.** Four to six separate reads before each model call; fold budget and pending checks into one query and batch step + usage writes.

### Python: compaction, streaming, graph pooling

- **The compaction trigger is effectively off.** History grows linearly (2 → 24 messages over 12 turns) and Deep Agents' default summarization only fires at **0.85 × the context window** — 891,290 tokens on the Fireworks profile. Set a custom trigger around 12k tokens.
- **Token streaming to clients.** The reference publishes only run-level events; Rust streams token deltas. First delta arrives at **584 ms vs 897 ms total** — 35% earlier.
- **Threads arm:** 16 threads hold 16 compiled graphs. Share or pool compiled graphs, compile lazily, and batch event delivery per loop.

### Tool selection: a measured verdict

LangChain's **`LLMToolSelectorMiddleware`** asks a structured-output LLM call to choose the tools for the main model. I wired it into the Deep Agents reference with `max_tools=3` and measured a one-step real turn.

[IMG:fig-selector.png]
[CAPTION:LLMToolSelectorMiddleware, measured. One extra model call removes 97% of the main call's input tokens — and triples latency on a one-step turn.]

It removed **97% of the main call's input tokens** (2,861 → 79) and **37% of total input tokens** (2,861 → 1,803) — but added a second model round trip: **448 ms → 1,411 ms (3.15×)**. The selector call alone carried 1,724 input / 39–267 output tokens. At ~13 ms per 1,000 cold tokens, the extra call costs about **27× the prefill it saves**.

The verdict: **a net latency loss for small tool sets** (Keeper's 6–9 tools, Deep Agents' 8). It pays off only for huge or MCP tool catalogs, with a fast small selector model, or when it prevents a wrong-tool turn — each worth at least one round trip. For Keeper, deterministic policy and trigger scoping is the cheaper route.

## What this does and does not establish

It does **not** show that "Python agents are 3.6× slower": the HTTP layer was within 1.26× and with a real model the arms are provider-bound. It is not a comparison with managed LangSmith or LangGraph servers, not multi-node, and not a security review.

It is one machine, one dependency set, and a shared host. Every number, range and methodology note is in the repository, and you can re-run it with `scripts/compare.sh`.

> **When to choose which.** Pick Rust when the agent runs always-on on a small box and runtime overhead, memory and deterministic polling matter. Pick Python + Deep Agents when the LangChain ecosystem, subagents, skills, checkpointers and a managed runtime matter more than per-run overhead — and when your turns are provider-bound anyway, where the two are at parity.

*All code, data and the full white paper: github.com/cwijayasundara/keeper — online edition: https://cwijayasundara.github.io/keeper/whitepaper/index.html*

#Rust #Python #AIAgents #LangChain #Performance

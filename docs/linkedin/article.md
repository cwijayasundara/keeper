# Rust vs Python Deep Agents: measuring an always-on agent stack

*A persistent, proactive agent framework and its website update checker — built once in Rust and once in Python 3.15 on LangChain Deep Agents, then measured head-to-head on the same machine, with the same harness, the same SQLite schema, the same fixtures and the same Fireworks model.*

Everyone building agents eventually asks the same question: does the runtime matter? When every reply waits on a language model, the framework feels like plumbing. So I built the same platform twice — Keeper in Rust (a durable inbox, worker pool, scheduler, policy and approvals, memory files, outbox, SSE stream and a website update checker on top) and a compatible Python reference using LangChain Deep Agents — and measured both.

The full white paper, every raw data file and the scripts are in the repository: **github.com/cwijayasundara/keeper** (paper: `docs/whitepaper/index.html`).

## Two designs, one platform

Both implementations are the same kind of system: a long-lived daemon with a durable events inbox, workers that wake on events or timers, one agent loop per run, an outbox for what reaches the user, and SQLite underneath.

**Keeper (Rust)** — `keeper-core` is the framework: one agent type (the runner), N run workers, timers and heartbeats, allow/ask/deny policy, approvals, budgets, retry plus circuit breaker, versioned memory files, compaction, audit and metrics. `keeper-web` adds an SSRF-safe fetch and search pack. `keeper-news` is the update checker: sources, deterministic polling, canonical-URL dedupe, and a daily brief from one strict-JSON model call with a deterministic fallback. 6 core tools, 3 web tools, 8 app tools in the assistant profile.

**Python (Deep Agents)** — the same contract in FastAPI + `create_deep_agent`: the same shared tables and claim transaction, one active run per session, SSE, and the same update checker. Deep Agents brings its own default middleware and tools (filesystem, `task` subagent, summarization, tool-call patching). Python was measured twice: a single-loop asyncio arm on stock CPython 3.15, and a multithreaded arm running OS-thread workers on the free-threaded CPython 3.15 build with the GIL off.

The Python reference ports the platform contract and the update checker — approvals, auth roles, memory files, policy budgets, webhooks and the X/Bluesky/HN pollers stay Rust-only. It is a like-for-like runtime comparison, not a feature-parity score.

## How it was measured

- Same Apple M4 Max machine, 16 cores, 64 GB.
- Same load generator for both (`examples/loadtest.rs --base`): 1,000 concurrent requests, 1,000 sessions, three fresh-server repeats.
- A deterministic mock model for runtime overhead (no network) and real Fireworks `deepseek-v4p1-flash-1214` for provider-bound work.
- Median with min–max ranges; cold start, idle RSS, whole-process CPU and artifact size recorded.

## Runtime overhead: where Rust wins

With no provider wait, the harness is visible:

- **End-to-end runs, 1,000 concurrent sessions, 4 workers:** Rust completes **841 runs/s** vs **235** for Python asyncio (3.6×) and **420** for the free-threaded thread arm (2.0×). p50 message → reply: 694 ms vs 2,176 / 1,416 ms.
- **Single-session message → reply (mock model):** **1.4 ms** in Rust vs 6.2 ms (asyncio) / 6.6 ms (threads).
- **HTTP ingest / session reads:** closer than folklore — Rust 7,860 vs 6,257 req/s (1.26×) at 4 workers; reads 9,145 vs 8,226 (1.11×). The threads arm is slower at HTTP (3,450 req/s) — the free-threaded interpreter costs more on that path.
- **Update-checker polling (4 identical fixtures, 100 items):** **98 ms** vs 288 ms (asyncio) / 263 ms (threads), on 0.10 s vs 0.28 / 0.25 s CPU. Both store the same 100 items and report 0 new items on the second poll.
- **Footprint:** idle **20 MB** vs 127 / 159 MB; cold start to ready **30 ms** vs 554 ms (asyncio) / 2,347 ms (threads, which compiles four worker graphs before reporting healthy); artifact **21.6 MB** single binary vs 165 / 180 MB virtual environments (75 packages).

The Python per-run cost is dominated by the Deep Agents middleware stack: a Deep Agents graph invoke takes 2.6–4.0 ms on the mock model versus 0.64 ms for a plain LangGraph `create_agent` and 0.69 ms for the whole Rust `run_batch`. SQLite is not the bottleneck on either side (Python claim + persist + finish: 0.11 ms).

## The multithreaded Python arm: what it buys, what it costs

Running the same Python code on CPython 3.15's free-threaded build with OS-thread workers closes part of the gap: 420 runs/s end-to-end (1.8× the asyncio arm) — still 2.0× behind Rust. But it pays for that elsewhere: ingest drops to 3,450 req/s, SSE driver throughput to 249 req/s (vs 861 asyncio), and memory rises to 220 MB peak at 4 workers and 392 MB at 16 workers (16 compiled graphs, vs 53 MB for Rust).

## With the real model: the provider is the floor — and the Python "lead" is output tokens

Under the real Fireworks model, single-session replies took 615–680 ms in Rust and 614–694 ms in Python (three 8-call loops). The 100-concurrent runs showed Python medians slightly lower (4 workers: 20.74 s Rust vs 17.47 s threads; 16 workers: 6.42 s vs 5.65 s).

A controlled interleaved probe explains why — and it is not a runtime difference. Sending the same single-message prompt to all three servers in 18 rotating rounds, with token counts read from each server's own run record:

- **Output tokens (incl. reasoning), mean:** Rust **45.8** (range 5–137) vs 14.1 (asyncio) / 11.0 (threads).
- **Wall p50:** Rust 588 ms vs 490 / 524 ms; paired same-round difference: −29.7 ms / −33.5 tokens (asyncio), −59.1 ms / −26.5 tokens (threads).
- Across all 54 calls: **wall ≈ 507 ms + 4.1 ms × output tokens** (r = 0.59). Rust's request elicits ~30 extra serially-decoded tokens; its own runtime costs 0.7 ms per run vs 4 ms in Python. The Python arms send ~3× more input tokens (2,867 vs 906), but cached prefill is nearly free.

At 1,000 concurrent sessions with 16 workers, all three arms completed 1,000/1,000 with zero errors and exactly one model call per run: **39.98 s (Rust), 37.79 s (asyncio), 35.82 s (threads)** — 25–28 runs/s, provider-bound; wall is ~63 worker slots × per-call latency. What still separates them is memory: 144 / 244 / 392 MB peak RSS.

The one-model-call daily digest is the same story: 3.5 s Rust vs 4.2 s asyncio / 3.4 s threads — the call, not the runtime. And an identical-request probe through both client stacks (60 input tokens, no tools) gave p50 935 ms (rig) vs 698 ms (ChatFireworks), ranges overlapping, with output reasoning tokens varying 83–140 vs 29–90 per round; the same request repeated raw varies 14–292 reasoning tokens and 0.56–1.75 s per call.

## Where the next wins are (and a measured verdict on tool-selection middleware)

Deep dive into both hot paths:

- **Rust — SSE fan-out is the hotspot.** With 200 subscribers the SSE scenario burns 6.43 s CPU vs 0.41 s for the same 1,000 posts without subscribers; the stream handler serializes each event payload per subscriber and every token delta is its own event. Pre-serialize once and coalesce deltas (every 40–60 ms).
- **Rust — prompt-cache ordering.** `Current time` sits before the memory block in the system prompt, so the cached prefix changes every run. Provider prefixes are auto-cached (97% cached tokens on a repeated 5.9k prompt; cold prefill ≈ 13 ms per 1,000 tokens, cached nearly free).
- **Python — compaction trigger is effectively off.** Session history grows linearly (2 → 24 messages over 12 turns) and Deep Agents' default summarization fires only at 0.85 × the context window (891,290 tokens on the Fireworks profile). Set a custom trigger (~12k tokens).
- **Python — token streaming to clients.** The reference publishes only run-level events; Rust streams token deltas (first delta 584 ms vs 897 ms total, 35% earlier).

**LangChain's `LLMToolSelectorMiddleware`**, measured on the Deep Agents reference: it asks a structured-output LLM call to pick the tools for the main model (max_tools, always_include, on_parsing_failure), running on every model call. It removed 97% of the main call's input tokens (2,861 → 79) and 37% of total input tokens — but added a second model round trip: **448 ms → 1,411 ms (3.15×)** on a one-step real turn (selector: 1,724 in / up to 267 out). At ~13 ms per 1,000 cold tokens, the extra call costs ~27× the prefill it saves. It is a net latency loss for small tool sets (Keeper's 6–9 tools, Deep Agents' 8), and a win only for huge/MCP tool catalogs, a fast small selector model, or avoiding a wrong-tool turn (each worth a round trip).

## How NVIDIA OpenShell is used

OpenShell (`github.com/ai-openshell/openshell`, Apache-2.0, Rust, CNCF) is the safe, private runtime for autonomous agents: kernel-level filesystem/syscall/network policy per sandbox, formally verified policy changes, and credentials injected only at approved endpoints. In Keeper it is the code-execution boundary for the assistant profile:

- `sandbox_exec` tool → the `Sandbox` trait (`ensure`/`exec`/`destroy`, one sandbox per session `keeper-<session>`) → either an HTTP gateway adapter or `CliSandbox` + `scripts/openshell-shim.sh` → `openshell sandbox create/exec/delete`.
- The policy spec carries egress host names and credential host *names* only (never secret values), derived from `policy.toml` and `secrets.toml`; tool output is truncated and redacted. The durable brain — inbox, policy, approvals, budgets, audit, kill switch, idempotent tool effects — stays in Keeper; a sandbox crash never touches it.

It is a tool boundary, not part of the agent loop, and it is not used in the benchmarked news profile or the Python reference.

## What it does and does not establish

It does not show "Python agents are 3.6× slower": the HTTP layer was within 1.26× and with a real model the arms are provider-bound. It is not a comparison with managed LangSmith/LangGraph servers, not multi-node, and not a security review. It is one machine, one dependency set, and a shared host — every number, range and pass history is in the repository, and you can re-run it with `scripts/compare.sh`.

**When to choose which:** pick Rust when the agent runs always-on on a small box and runtime overhead, memory and deterministic polling matter; pick Python + Deep Agents when the LangChain ecosystem, subagents, skills, checkpointers and managed runtime matter more than per-run overhead — and when your turns are provider-bound anyway, where the two are at parity.

The paper's external claims were checked with Gemini 4 Neon (11 of 11 supported), and its own text was fact-checked the same way against the evidence pack (first pass flagged 5 high / 20 medium / 17 low; fixed down to 0 / 0 / 4, with the remaining four fixed).

*All code, data and the full white paper: github.com/cwijayasundara/keeper*

#Rust #Python #AIAgents #LangChain #DeepAgents #Benchmarks #Performance #AgentArchitecture #OpenSource

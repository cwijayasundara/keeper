# Tuning deep dive — Rust Keeper vs Python 3.15 + Deep Agents

Date: 2026-12-28 · Companion to `docs/whitepaper/index.html` (§09), `docs/perf/2026-12-28-deepagents-comparison.md`
and the probe files referenced below. All figures are measured on this machine unless marked *(derived)*.

## 0. Method

Code read end-to-end on both sides (Rust: `crates/keeper-core/src/agent/runner.rs`,
`agent/context.rs`, `bus.rs`, `api/handlers.rs`, `model/rig.rs`, `runtime/*`, `keeper-assistant/src/{sandbox,tools}.rs`,
`scripts/openshell-shim.sh`; Python: `bench/deepagents_ref/deepagents_ref/*.py` plus the installed
`deepagents 0.7.58`, `langchain 1.7.1`, `langgraph 1.3.6` sources), backed by five new probes:

| Probe | File | What it isolates |
|---|---|---|
| Prompt-size latency curve | `bench/compare/prompt_size_probe.py` → `docs/perf/2026-12-28-prompt-size-probe.json` | cold prefill vs cached-prefix latency, TTFT |
| LLM tool-selector prototype | `bench/compare/tool_selector_probe.py` → `docs/perf/2026-12-28-tool-selector-probe.json` | cost/benefit of `LLMToolSelectorMiddleware` on Deep Agents, mock + real |
| Agent-loop layer split | `bench/compare/tuning_probe.py` → `docs/perf/2026-12-28-tuning-probe.json` | plain LangGraph vs Deep Agents middleware; history growth; summarization thresholds |
| Equal-request client probe (earlier) | `bench/compare/provider_probe.py` → `docs/perf/2026-12-28-equal-request-probe.json` | rig vs ChatFireworks with identical messages |
| Request-shape capture (earlier) | `bench/compare/probe_request.py` → `docs/perf/2026-12-28-real-model-request.json` | tokens/tools/defaults each harness sends |

## 1. Where the time goes (measured layers)

Mock model, in-process (`docs/perf/2026-12-28-tuning-probe.json`, `-micro.json`, `-tool-selector-probe.json`):

| Layer | p50 per run | Note |
|---|---:|---|
| Rust `run_batch`: claim + context + mock model + persistence | **0.69–0.79 ms** | `examples/runbench.rs`, 500 runs |
| Python plain LangChain `create_agent` (no tools, mock) | **0.64 ms** | LangGraph + Python, no Deep Agents middleware |
| Python `create_agent` with 8 tools (mock) | 0.62 ms | tool count alone is not the cost here |
| Python **Deep Agents default graph** (mock) | **2.6–4.0 ms** | 4–6× the plain graph: middleware stack, tool schema handling, tool-call patching, filesystem/subagent/summarization hooks |
| Deep Agents + `LLMToolSelectorMiddleware` (mock) | 5.18 ms vs 3.98 ms baseline | **+1.2 ms** (+30%) for the extra selection call |
| Python SQLite claim+persist+finish | 0.11 ms | storage is not the bottleneck |

Real Fireworks `deepseek-v4p1-flash-1214`, single session message→reply:
`~448–576 ms` for one call (harness 1.4 ms Rust / 6.2 ms Python-asyncio); the model call is 97–99% of
the wall. Provider call-to-call variance is 0.56–1.75 s (reasoning tokens 14–292, equal-request probe).

**Consequences.** Tuning the *runtime* pays off (a) whenever the model is fast/local/mock or cached,
(b) through **concurrency** (how many provider calls can be in flight), (c) through **tokens/cost**,
(d) through **perceived latency** (time-to-first-token), and (e) by **avoiding extra model calls**
— every avoided round trip is ~0.5–0.9 s, which dwarfs any millisecond-level runtime optimization.

## 2. Rust Keeper — deep dive

### 2.1 Hot path today
Request → `events` inbox (dedupe/priority) → `claim_batch` tx (one active run/session; run row created in
the claim) → `run_batch`:
1. `sessions::history` (last 40 msgs) + `memory_block` (single `IN` query) + `maybe_compact` (24k chars → summarize).
2. Render batch events as user messages; build system prompt (`context::system_prompt`: instructions +
   **current time** + memory + app blocks + summary).
3. Per model step: kill-switch check, `has_pending_human_message`, `model_calls_last_hour`,
   optional `cost_last_24h`, step-cap check → `context::request(system.clone(), history.clone(), tools.clone())`
   → `provider.stream` (rig, streaming; deltas published as `message_delta`) → `runs::append_step` →
   tool calls / final reply persisted atomically; tokens/budget buckets updated; `outbox` add on reply;
   `dispatcher` marks delivered; `EventBus` publishes to SSE subscribers.
4. Tools: 9 advertised in the news profile (6 core + 3 web; benchmark denies the 3 web → 6), 17 in the
   assistant profile; policy filters denied/unavailable tools out of the advertised list.

### 2.2 Findings & tuning opportunities (Rust)

| # | Finding (evidence) | Proposed tuning | Expected effect | Effort / risk |
|---|---|---|---|---|
| R1 | **SSE fan-out serializes per subscriber.** `stream()` builds `Event::data(ev.payload.to_string())` for every subscriber (`api/handlers.rs` ~L1150); 200 subscribers × ~6 events/post → CPU in the SSE scenario is the hotspot: **6.43 s CPU vs 0.41 s** for the same 1,000 posts without subscribers; 571,787 frames delivered. Also each streamed delta is its own `message_delta` bus event (597k frames vs 223k for the asyncio arm). | Pre-serialize the SSE frame once per event at publish time (`Arc<str>` stored in `StreamEvent`), reuse across subscribers; coalesce `message_delta` (flush every 40–60 ms or ~48 chars); batch `outbox_*` events per dispatch | *(derived)* removes ~1.2 M payload serializations per 1,000 posts × 200 subs; targets the 6.4 s CPU cell directly; fewer frames per client | S / low (localized to `bus.rs` + `stream`) |
| R2 | **Prompt-cache-hostile ordering.** `context::system_prompt` puts `Current time (unix ms)` (changes every run) before the memory block/app blocks; tool schemas are sent alongside. Provider auto-caches stable prefixes (prompt-size probe: **97% cached** on repeat, warmed latency ≈ cold − 5–75 ms). | Move dynamic fields (time, volatile memory summary) to the end of the system message or into the user message; keep tools + static instructions first and identical across runs; keep memory block last | Larger cacheable prefix across runs → lower cold-prefill latency and cached-token cost (prefill measured ≈ **13 ms / 1,000 uncached tokens**, range 6–22 across runs). Small at Keeper's 906 tokens (~5–15 ms), valuable when tool catalogs grow | S / low |
| R3 | **Per-step read fan-out.** Each model step issues 4–6 separate SQL reads before the call (kill file, pending-human, calls/hour, cost/24h, step count) plus `append_step` and `model_usage` writes; the load report measured the single-writer ceiling at ~950 runs/s (4 workers). | Combine budget/pending checks into one query; fold `append_step` + `model_usage` + session touch into one tx; cache hour-bucket counters in memory (single writer already serializes) | *(derived)* fewer statements per run → headroom above ~841–950 mock runs/s; invisible on provider-bound real runs | M / medium (touchy tx paths; 193 tests cover) |
| R4 | **History/tool clones per step.** `context::request(system.clone(), history.clone(), tools.clone())` clones the full prompt/tool list for every model step. | Build request once; re-use history slice; serialize tool specs once per run | Small at ≤40 msgs/6 tools; matters with large tool catalogs or long histories | S / low |
| R5 | **Tool selection is already mostly static.** Policy `allow/ask/deny` + `is_available` + trigger contexts (dream = memory-only) filter tools; 6–9 tools ≈ 906 input tokens. | Add a **deterministic** per-run/keyword prefilter only if the catalog grows beyond ~15 tools; do **not** add an LLM tool-selection call for the current catalog (see §5: +~1 s per turn) | Preserves latency; keeps prompt small; zero extra calls | S / low |
| R6 | **Streaming exists already** (`message_delta`) and is a real perceived-latency win: first stream delta at **584 ms vs 897 ms total** on a reasoning reply (prompt-size probe). | Coalesce deltas (see R1); keep `message_delta` for all interactive runs | Saves bus/serialization CPU at fan-out while keeping TTFT | S / low |
| R7 | **Worker/DB scaling.** 4 workers ≈ 8 workers for mock e2e (SQLite writer floor); 12-conn WAL pool + 16 MB cache/conn (RSS 120–141 MB). | Optional: group-commit / batched enqueue; Postgres adapter behind `store::*` if >~12k writes/s needed | Throughput ceiling only | L / medium |
| R8 | **Per-run CPU in e2e ≈ 2.2 ms** (2.21 s / 1,000) vs Python 4.5 ms — already lean; keep `events` render/persist batched for multi-event batches (each user message is its own tx today). | Batch event→message inserts in one tx | Fewer tx on bursty inbox batches | S / low |

## 3. Python + Deep Agents — deep dive

### 3.1 Hot path today
FastAPI handler → `Store.enqueue_event` → workers (asyncio tasks on one loop, **or** OS threads on the
free-threaded 3.15 build, each with its own loop + compiled graph) claim batch tx → `DeepAgentHarness.run`
(`create_deep_agent` graph `.ainvoke`) → persist message + step + outbox + finish run → dispatcher/hub/SSE.
Update checker calls `updater.poll_source` from the API loop (jobs thread runs `poll_due` every 1 s).

### 3.2 Findings & tuning opportunities (Python / Deep Agents)

| # | Finding (evidence) | Proposed tuning | Expected effect | Effort / risk |
|---|---|---|---|---|
| P1 | **Most of the per-run cost is Deep Agents' default middleware stack**, not Python or LangGraph: 2.6–4.0 ms vs **0.64 ms** for a plain `create_agent` (no tools) on the same mock model — a 4–6× gap. The 8 advertised tools cost 2,861 input tokens vs 906 for Keeper's 6. | **Match middleware to the job**: if the agent doesn't need the virtual filesystem / subagent / todo surface, build a lean `create_agent` (or a `create_deep_agent` with a narrow custom middleware set); keep Deep Agents when those features are used. Use tool selection only for large catalogs (§5). | Cuts mock e2e cost per run from ~4 ms toward ~1 ms (the 4-thread arm's 420 runs/s → potentially ~600–800, near Rust's 841); real-model sees little wall change, tokens drop | M / medium (feature trade-off; prototype first) |
| P2 | **Session history grows without bound.** 12 turns on one session → messages sent to the model: 2, 4, 6, …, 24. Deep Agents' default `SummarizationMiddleware` triggers at **0.85 × context window** (`fraction 0.85`, keep 10%) — for the Fireworks profile (1,048,576 tokens) that is ~891k tokens; 170k tokens for the mock. Keeper compacts at 24k chars + 40-message window. | Add a custom summarization/compaction middleware to the reference: e.g. `SummarizationMiddleware(model, trigger=("tokens", 12000), keep=("messages", 20))` (or a small-LLM summarizer) so long-lived sessions stay bounded like Keeper's. | Bounds per-call prompt/latency/cost growth on long sessions; prevents context-window surprises | S / low (middleware config, one file) |
| P3 | **No token stream to clients.** The Python reference publishes only run-level SSE events (`run_started`, `run_finished`, outbox) — perceived latency = full run; Rust streams `message_delta` (first delta at 584 ms vs 897 ms total). | Publish token deltas over SSE (ChatFireworks already streams; the LangChain callback/`astream` gives deltas), coalesced every ~50 ms | Perceived first-response time drops by ~35% on the measured reply (897→584 ms) | M / medium |
| P4 | **Threads arm pays for graphs + cross-thread hub.** 16 threads → 329.9 MB peak RSS vs 53 MB Rust (`real-model-100.json`); cold start 2,347 ms (readiness waits for 4 compiled graphs); SSE driver throughput drops to 249 req/s (vs 861 asyncio) because the free-threaded interpreter + per-event `call_soon_threadsafe` fan-out cost. | Share one compiled graph across threads (verify checkpointer/graph thread-safety) or pool graphs; compile lazily; batch hub delivery per loop (already grouped per loop — coalesce events too); keep HTTP/SSE on the asyncio arm if both run | Cuts thread-arm memory and cold start; avoids HTTP/SSE regression of the FT build | M / medium |
| P5 | **Sync SQLite is cheap** (0.11 ms claim+persist+finish) but sits on the event loop in the asyncio arm → tiny HTTP jitter. | Optional: run blocking store calls in `asyncio.to_thread` / a threadpool, or keep as is | Small (sub-ms per request) — low priority | S / low |
| P6 | **Client defaults.** Python sends `max_tokens=384,000`, `prompt_cache_key`, streaming (matched to rig). `prompt_cache_key` + stable prefix → provider cache hit (observed 4,306 cached tokens; 97% warm in the prompt probe). | Keep the stable prefix (system + tools first, dynamic history after); drop the unnecessary 384k cap or set a realistic bound | Cleaner requests; cache hits already near-free prefill | S / low |
| P7 | **Update-checker poll = 263–288 ms** vs 98 ms Rust; free-threaded interpreter is not slower on parsing (feedparser 226 vs 239 ms) — the gap is Python's per-item ORM-free inserts (`executemany` in a tx would help) and HTML extraction. | Use `executemany` for `store_items`, pre-extract text with a faster tokenizer, keep the HTTP client warm (done) | Narrows poll wall (~5–10 ms items insert, parse dominates ~230 ms on the 6.9 MB feed — parser-bound) | S / low |

## 4. Why "agents making many LLM calls" gets slow — and what tuning helps most

Each agent turn is `render context → model call(s) → tool loop`. On this model a single call costs
~0.45–0.9 s (p50 ~0.6 s; p95 ≥1.5 s), while the runtime costs 0.7–4 ms. So:

1. **Fewer calls beats faster calls.** Every extra model round trip (tool selection, retries, a wrong
   tool that forces another turn, an unfiltered tool loop) costs 0.5–0.9 s. Tune *call count* first:
   pre-filter tools deterministically, batch independent tool calls in one assistant turn (Keeper's
   prompt already asks for parallel tool calls; Deep Agents' tool-calling supports it), stop early,
   cache selections per run, avoid selector calls for small tool sets.
2. **Provider prefix cache is the cheapest latency win.** Stable system+tools prefix → ~97% cached
   tokens; cold prefill ≈ 13 ms / 1,000 tokens (range 6–22). Put dynamic values (time, volatile memory,
   user message) *after* the static prefix.
3. **Parallelism is worker-bound.** Real-model wall ≈ `ceil(runs / workers) × latency`; raising workers
   (or processes) is the only lever once calls are in flight (Rust 4→16 workers: 20.7 s → 6.4 s for 100
   runs; Python threads same order).
4. **Perceived latency = TTFT.** Streaming reasoning/content deltas: first delta at 584 ms vs 897 ms
   total (~35% earlier). Rust already streams; the Python reference should.
5. **Token cost is real, latency is not (at small catalog sizes).** Python sends 2,861 input tokens vs
   Rust's 906 for the same turn; at ~13 ms/1k cold that is ~25 ms — inside provider noise — but it is
   ~3× billed input tokens.

## 4b. Is Python faster with the real model? (interleaved per-call probe, fair test)

The 100- and 1,000-concurrent real-model runs showed Python arms with slightly lower wall times
(5–16%). To find out whether that is the runtime or the request, `bench/compare/real_fair_probe.py`
sent the same single-message prompt to all three servers in **18 interleaved rounds** (rotating arm
order each round, fresh session per call) and read each run's token usage from the server's own
record (`docs/perf/2026-12-28-real-fair-probe.json`, n = 54 calls):

| Per-call probe (real Fireworks) | Rust | Python asyncio | Python threads |
|---|---:|---:|---:|
| Input tokens / call | 906 | 2,867 | 2,867 |
| Output tokens (incl. reasoning) mean (range) | **45.8** (5–137) | 14.1 (5–85) | 11.0 (5–38) |
| Wall p50 / mean | 588 / 652 ms | 490 / 564 ms | 524 / 593 ms |
| Paired vs Rust (same round, median) | — | wall −29.7 ms · tokens −33.5 | wall −59.1 ms · tokens −26.5 |

Across all 54 calls: **wall ≈ 507 ms + 4.1 ms × output tokens (r = 0.59)**. Rust's request elicits
~30–35 more output (reasoning) tokens, decoded serially, which explains the ~30–90 ms wall
difference; the runtime itself costs ≈0.7 ms (Rust) vs ≈4 ms (Python) per run. The Python arms send
~3× more *input* tokens, but cached/prefilled input is nearly free (prompt-size probe). Conclusion:
**neither runtime is faster on a provider-bound turn**; with matched workers, throughput is
`workers / (harness + provider latency)` → 1.01–1.02× parity (derived), as the concurrent runs show.
The same-token-count comparison would be a tie within provider variance.

## 5. Tool selection middleware — what it is, what it costs, when to use it

**`LLMToolSelectorMiddleware`** (`langchain.agents.middleware.tool_selection`) wraps the model call: before
the main model call it asks an LLM (optionally a small/fast model) with a structured-output schema built
from the available tool names to pick the most relevant tools (`max_tools`, `always_include`,
`on_parsing_failure` = error/none/all/list, `max_retries`), then filters `request.tools` for the main
call. It runs **for every model call** inside the agent loop (every step that reaches the model), not
once per run.

Measured on the Deep Agents reference (`docs/perf/2026-12-28-tool-selector-probe.json`):

| | Baseline | + `LLMToolSelectorMiddleware(max_tools=3)` |
|---|---:|---:|
| Mock in-process invoke p50 | 3.98 ms | **5.18 ms** (+1.2 ms, +30%) |
| Real Fireworks single-step wall (median of 3) | **448 ms** (416–576) | **1,411 ms** (1,244–1,866) — **3.15×** |
| Model calls per turn | 1 | **2** (selector + main) |
| Selector call tokens | — | 1,724 in / 39–267 out (structured output + tool list) |
| Main call input tokens | 2,861 | **79** (−97%) |
| Total input tokens (selector + main) | 2,861 | 1,803 (−37%) |

**Reading.** The selector removes 97% of the main call's tool schema (as intended), but it *adds a full
model round trip* whose output (structured JSON with the tool list) is itself ~40–270 tokens — costing
**+0.96 s** on a one-step turn. At the measured prefill slope (≈13 ms / 1,000 cold tokens; cached reuse
≈ free) the ~2,800 saved tokens are worth ~35 ms of cold prefill — the extra call costs **~27×** more
latency than it saves. The arithmetic break-even is on the order of **~70,000+ schema tokens saved per
turn** (or a wrong-tool turn avoided, which is worth ≥ one round trip), or a much faster selector model
(a small local model at ~50–100 ms).

**When it helps:** large/MCP tool catalogs (tens of tools, thousands–tens of thousands of schema
tokens), where tool choice accuracy matters more than one round trip, or with a cheap/fast selector
model. Use `always_include` for core tools (memory/read_file/todo) and `on_parsing_failure="all"` so a
malformed selection falls back to the full set.

**Design for both stacks (recommended):**
- **Keeper (Rust):** keep the existing deterministic filters (policy allow/ask/deny, `is_available`,
  per-trigger contexts, culture of `deny` in benchmarks). If the tool catalog grows past ~15–20 tools,
  add a cheap deterministic prefilter first (keyword/embedding match over tool names+descriptions;
  zero model calls), and only behind a config flag an LLM selector using a fast model with
  `always_include` for core tools. Also cache/scope per-trigger subsets (news digest = 0 tools; dream =
  memory-only), which today is already the pattern.
- **Deep Agents (Python):** keep the 8 default tools unselected by default; when connecting MCP/big
  catalogs, wire `LLMToolSelectorMiddleware(model=<fast model>, max_tools=5, always_include=[...],
  on_parsing_failure="all")` *only* on those agents; for the reference, prefer trimming/keeping the
  default tool set and lowering the summarization trigger.

## 6. How NVIDIA OpenShell is used

**What it is** (verified against the repo/README, `github.com/ai-openshell/openshell`, Apache-2.0, Rust, CNCF,
~22.8k stars, v0.1.x): "the safe, private runtime for fleets of autonomous AI agents" — an
agent-oriented sandbox runtime. It enforces per-sandbox policy at the kernel level (filesystem,
syscalls, every network connection), checks policy changes with formal verification before they apply,
injects credentials only on requests to approved endpoints (agents never see real secrets), and ships a
CLI / local gateway / Kubernetes (Helm) deployment.

**In Keeper (this repo, assistant profile):**

```
policy.toml [egress] allow_hosts + secrets.toml host names  ──► SandboxSpec {egress_allow_hosts, credential_hosts}
(secret values never leave Keeper)

agent tool sandbox_exec {command, timeout_secs}
        │  id = keeper-<session_id> (one sandbox per session), timeout clamped 1–120 s
        ▼
crate::sandbox::Sandbox trait: ensure(id, spec) → exec(id, cmd, timeout) → destroy(id)
        ├── HttpSandbox  (--sandbox-url / KEEPER_SANDBOX_URL, optional bearer token)
        │      PUT    {base}/v1/sandboxes/{id}        {name, policy}      → create/sync + policy
        │      POST   {base}/v1/sandboxes/{id}/exec   {command,timeout}  → {stdout,stderr,exit_code}
        │      DELETE {base}/v1/sandboxes/{id}        (2xx/404 ok)
        └── CliSandbox   (--sandbox-cli / KEEPER_SANDBOX_CLI, takes precedence when set)
               scripts/openshell-shim.sh ensure <id> <spec_json>
                 → writes keeper-sandbox-<id>.policy.json, runs `openshell sandbox create --name <id> --policy <file>`
               scripts/openshell-shim.sh exec <id> <timeout> <cmd>
                 → `openshell sandbox exec <id> -- bash -lc <cmd>` → JSON {stdout, stderr, exit_code}
               scripts/openshell-shim.sh destroy <id>
                 → `openshell sandbox delete <id>` (non-zero "already gone" tolerated)
```

- `sandbox_exec` is advertised to the model **only** when a sandbox driver is configured
  (`sandbox::is_configured()`), calls `ensure()` before every exec (idempotent, picks up policy
  changes), truncates stdout/stderr to 8 KB and passes both through `secrets.redact()`; failures become
  `SANDBOX FAILED: …` tool results. `POST /api/sandboxes/{session_id}/reset` (admin) destroys the
  session sandbox; the next exec recreates it.
- Keeper keeps the durable state, approvals, budgets, audit, kill switch and tool-effect idempotency;
  **OpenShell owns code execution and egress**: kernel-level fs/syscall/network policy and credential
  injection at approved endpoints. The `Sandbox` trait keeps Firecracker/Kata/gVisor a drop-in later
  (`docs/production-readiness.md` Phase 1 decision: OpenShell now, Firecracker only for cloud-scale
  untrusted multi-tenant microVMs).
- **How the sibling control-plane project uses it** (`../agent_control_system_v1.0`): OpenShell is the
  enforcement layer for two sandbox types — the *agent sandbox* (lead/researcher/coder agents, network
  restricted to the control plane `/agent/**` only) and the *code sandbox* (the coder's Python, no
  network route at all). Policies live in `sandbox/policy.yaml` and `sandbox/boundary/*.yaml`; startup
  runs `scripts/check_policies.sh` against the boundary before any run; one warm sandbox per type is
  kept and destroyed after use.
- **Status / tuning implications:** the seam ships in Keeper's assistant profile; the `news` profile
  and the Python Deep Agents reference do **not** use a sandbox (the benchmarks never touch it). For
  latency, keep `sandbox_exec` off the hot path (only when the model asks for code/browser work), warm
  or pool sandboxes per session to avoid create latency on first use, and keep the sandbox gateway's
  policy spec (`SandboxSpec`) tiny (`ensure` is idempotent and cheap when the sandbox exists).

## 7. Prioritized backlog

| Priority | Stack | Change | Expected effect | Effort |
|---|---|---|---|---|
| P0 | Rust | Pre-serialize SSE frames once (`Arc<str>`) + coalesce `message_delta` deltas (R1/R6) | Large SSE CPU cut at fan-out (6.4 s cell); keeps TTFT | S |
| P0 | Python | Custom summarization trigger (~12k tokens / keep 20) instead of 0.85×1M window (P2) | Bounds long-session latency/cost; parity with Keeper compaction | S |
| P0 | Python | Stream token deltas to SSE clients, coalesced (P3) | −35% perceived response latency (897→584 ms measured) | M |
| P1 | Python | Lean `create_agent` path for agents that don't need Deep Agents middleware; measure the 4–6× middleware gap directly (P1) | Potentially +50–90% mock e2e runs/s; real-model tokens down | M |
| P1 | Rust | Prompt-cache-friendly ordering: time/volatile memory at the end (R2) | Larger cached prefix; lower cold prefill (~13 ms/1k tokens) | S |
| P1 | Rust | Fold per-step budget/pending reads; batch step + model_usage + message writes (R3) | Higher mock e2e headroom above ~900 runs/s | M |
| P1 | Python | Threads arm: share/pool compiled graphs, batch hub delivery, lazy compile (P4) | Lower cold start (2,347 ms) and memory (330 MB @16 workers) | M |
| P2 | Python | `executemany` for poller inserts; parser micro-tuning (P7) | Small poll wall reduction (parser dominates) | S |
| P2 | Rust | Batched event→message inserts; group-commit enqueue (R8/R7) | Burst inbox throughput | S–M |
| P2 | Both | Tool selection: only for large catalogs (MCP) — deterministic prefilter first, LLM selector gated by schema size + fast model + `always_include` (§5) | Avoids +1 s/turn; enables large tool catalogs without prompt bloat | M |
| P2 | Both | Warm/pooled OpenShell sandboxes; keep sandbox off hot path (§6) | Avoids sandbox create latency on first tool use | M |

Re-run the probes after changes: `scripts/compare.sh` (mock + real model + footprint), then
`bench/compare/{prompt_size_probe,tool_selector_probe,tuning_probe}.py`, and re-check the whitepaper
numbers with `python3 bench/whitepaper/verify.py`.

# Keeper — an always-on, persistent, proactive agent in Rust (sample app)

**Date:** 2026-12-28
**Status:** Approved direction (option A + commitment watcher + Next.js test UI)

## Intent and why

A readable, runnable sample implementation in Rust of the architecture described in:

- Anthropic — *Building always-on agents* (five primitives: event inbox, timers, memory, permissions, outbox)
- LangChain — *Building Persistent Agents* (goal-oriented, always-on, learns over time, multiplayer/multi-surface; harness + runtime + governance)
- LangChain — *What we've learned building proactive agents* (memory as the enabler of autonomy, attention as the scarce resource, review-shaped UX)

The goal is to make every primitive **visible and inspectable**: a single Rust binary, a single SQLite file, markdown memory files, and a Next.js dashboard to drive events and watch runs, traces, memory, timers, approvals and outbox traffic.

It is a learning / reference implementation, not a multi-tenant production service.

## Goals

1. Goal-oriented agent ("nothing I've committed to slips") that wakes on **real-world events (webhook/note change), developer schedules, and its own self-scheduled timers**.
2. Durable primitives in SQLite: event inbox, timers (follow-ups + recurring schedules), outbox, sessions/messages, runs/steps trace, approvals, versioned memory.
3. A context-managing harness: system prompt, memory index, compaction summary, bounded tool set, max steps per run.
4. Deterministic, testable core: injectable clock (scaled/manual) and injectable model provider (scripted mock, heuristic demo mock, OpenAI-compatible HTTP).
5. Governance: policy (`allow` / `ask` / `deny`), deferred tool calls with resume-after-approval, hourly model-call budget, kill switch, egress allowlist for `fetch_url`, append-only step audit trail.
6. Memory that improves over time: file-based, versioned, plus a scheduled **dream** job that curates memory from recent activity.
7. Proactive UX: agent may end a run silently (empty reply = no outbox row); a delivered **feed** shows what it decided to say.
8. A **Next.js test UI** covering chat + approvals, feed, runs/trace, timers, memory, world (notes/reminders/events), and control (clock, kill switch, budgets, metrics).

## Non-goals (v1)

- Multi-user auth / per-user identities and permissions (single local user, recorded as identity `local`).
- Slack / email / real MCP or GitHub connectors.
- True cloud sandbox execution; streaming model tokens to clients (UI uses SSE invalidation events and refetches snapshots); Postgres; horizontal scaling (single worker process).
- Anthropic-native API adapter (OpenAI-compatible covers OpenAI/Ollama/OpenRouter; Anthropic can be added behind `Provider` later).
- Advanced "annoyingness" evals / reinforcement from outcomes. Metrics are descriptive counts only.

## Anti-goals (failure modes)

- Hiding the loop: anything magic that makes the run cycle, prompts, tool calls, or policy decisions unreadable.
- Writing product logic inside the model prompt that should be deterministic (budgets, kill switch, approvals, egress) — those must live in code, outside the prompt.
- Any test that needs a real API key or real wall-clock wait.

## Constraints and calls already made

- Rust 1.101, edition 2024. Next.js 16 / React 19 / Tailwind 4 / TypeScript; Node 26.
- One crate `keeper` (`lib` + `bin`), one Next.js app in `ui/`.
- No separate durable-execution engine (Restate/Temporal): durability is our own — atomic persistence at step boundaries plus recovery via a `resume` event.
- Crates: `tokio`, `axum`, `tower-http` (cors), `tokio-stream` (sync), `futures-util`, `sqlx` (sqlite), `serde`, `serde_json`, `croner`, `chrono`, `reqwest` (rustls; used by `fetch_url` and tests), `uuid`, `async-trait`, `thiserror`, `anyhow`, `toml`, `tracing`, `tracing-subscriber`, `clap`, and `rig = { version = "0.48.0-rc.3", default-features = false, features = ["reqwest", "rustls"] }`.
- **rig is the LLM/provider layer** (chosen). We use its OpenAI-compatible client and normalized completion contracts one call at a time: `OpenAIConfig::new(api_key).with_base_url(base_url).client().chat(model)` yields `rig::driver::Model<rig::providers::openai::wire::Chat>`; `model.call(rig::completion::CompletionRequest).await` returns `rig::completion::CompletionResponse`. Our harness maps its own `ChatMessage`/`ToolSpec` to rig `Message`/`ToolDefinition` and maps the response back (text, tool calls, usage). The runner loop, tools, policy, deferrals, and durability stay ours: rig's agent/runtime layer does not fit the deferral + atomic-persist invariants. `MockProvider` (scripted + heuristic demo) remains for key-less tests and demo. Complexity stays confined to `src/model/rig.rs`.
- **LLM target: Fireworks AI**, OpenAI-compatible endpoint `https://api.fireworks.ai/inference/v1`, model `accounts/fireworks/models/deepseek-v4p1-flash-1214` (rig 0.48 has no dedicated fireworks module; the OpenAI Chat wire was verified against a local fake `/v1/chat/completions`, including tool calls and usage). `--provider auto` (default) picks Fireworks when `FIREWORKS_API_KEY` is set, else OpenAI when `OPENAI_API_KEY` is set, else Mock. Explicit `--provider mock|fireworks|openai`; `KEEPER_MODEL` / `--model` and `KEEPER_BASE_URL` / `--base-url` override.
- **Live UI updates use SSE, not interval polling.** REST is for snapshots and commands; one `GET /api/stream` SSE connection per client carries `seq`-numbered invalidation events from an in-process broadcast bus; clients refetch the affected resource on connect (initial `resync`), on `resync`, and on matching events. No websockets.

## Approaches considered

| Option | What | Trade-off | Verdict |
|---|---|---|---|
| **A. Primitives on tokio + SQLite** | We implement inbox, timers, memory, policy, outbox, runner, API, UI. One binary, one DB file. | We own crash/edge semantics; no exactly-once. Maximum visibility and learning. | **Chosen** |
| B. Restate-backed runtime | Restate SDK for Rust owns inbox/timers/durable execution. | Extra process; most of the learning surface disappears into the engine. | Rejected for v1 |
| C. Framework batteries | rig agents / Swiftide graph + own runtime | Faster first call; pre-1.0 churn; runtime primitives still ours. | Rejected as a full harness; **rig adopted as the provider layer only** (user decision) |

Scenario options considered: inbox triage assistant (needs email/OAuth, injection surface), repo/PR sentinel (needs GitHub creds), **commitment & follow-up watcher** (fully local, deterministic fixtures, shows every primitive). Chosen: commitment watcher, named **Keeper**.

## Architecture

```
                     ┌──────────────┐
 POST /api/events ──▶│  events      │  inbox (SQLite): pending/claimed/done/failed
 PUT notes, UI msg ─▶│  (inbox)     │◀── scheduler: timers due → event (dedupe timer:<id>:<fire_at>)
                     └──────┬───────┘
                            │ claim_batch (1 active run per session, priority, attempts<=3)
                            ▼
   ┌────────────────────────────────────────────────────────────────────┐
   │ inbox worker → run_batch() → agent loop                            │
   │   build system prompt + memory index + history (+ compaction sum.) │
   │   loop: provider.complete → policy pre-scan → tools / defer →    │
   │         atomic persist {assistant msg, tool results, steps}        │
   │   end: outbox row (non-empty final text) or silent; events done    │
   └──────┬──────────────────────┬─────────────────────┬────────────────┘
          │ steps/runs (audit)   │ approvals (ask)     │ outbox
          ▼                      ▼                     ▼
     runs/steps            defer run + save      dispatcher → delivered
     (UI trace)            pending_tool; UI      (Feed)
                           approve → event → resume run
   memory_files/versions ◀── write_memory/delete_memory tools ◀── dream run (schedule, memory-only tools)
   workspace_notes ◀── UI/API edits (emit note_changed) ; sent_reminders ◀── send_reminder (ask) tool
```

### Run cycle (matches the articles)

- An always-on agent is a loop of brief runs separated by sleeps. Every run starts from an inbox event.
- **Triggers** — `human` message (`POST /api/sessions/:id/messages`), `webhook` (`POST /api/events`), `note_changed` (note edit), `timer` (follow-up or schedule), `dream` (dream schedule), `approval_decision` (user decided an approval), `resume` (crash/kill recovery).
- One worker. It claims the session with pending events that has no `running` run, lowest priority value first, then oldest. It claims **all** pending events for that session (batching) and increments `attempts`. Events above 3 attempts become `failed` with a notice.
- Events arriving for a session that is mid-run stay pending → processed in the next run (documented choice; no mid-run fold/interrupt in v1).
- Session resolution: events with `session_id` go there; `NULL` creates a new session. Background sources (heartbeat, dream, note changes, seeded timers) target the seeded session `main`; follow-ups carry their creating session's id.
- Priorities (lower = first): `human 10`, `resume 15`, `approval 20`, `timer 30`, `heartbeat 40`, `note/webhook 50`.

### Agent loop and atomicity invariant

Trigger rendering as user messages: human message → its text verbatim; `timer` event → `[timer] <prompt>`; `note_changed` → `[note_changed] <name> (use list_notes/read_note)`; `webhook`/other → `[<source>/<kind>] <payload JSON>`. `approval_decision` and `resume` events add no user message; they only drive the resume/continue path. History loaded for a run = last 40 messages of the session (preceded by `session.summary` in the system prompt when present).

`agent::run_batch(deps, batch) -> Run` derives `trigger` from the batch (`dream` event → dream; `approval_decision`/`resume` → resume path; else `event`).

1. Load session + memory block + recent history. If `session.pending_tool` is set, resolve the deferred batch prefix first (see Approvals). If the session has a `summary`, include it and load only the recent messages. If history exceeds 24,000 chars, summarize all but the last 12 messages into `session.summary` (compaction; one provider call with no tools, recorded as a step `kind='model', name='compaction'` and counted in `model_calls`; on failure log and skip compaction).
2. Trigger events are appended as **user** messages (human text as-is; other events rendered like `[timer 12:30] <prompt>`); for `resume` events no new user message is added.
3. Loop (bounded by `budgets.max_steps_per_run`, counted as model steps in this run):
   - Before each provider call: check kill switch and hourly model-call budget.
   - Call provider with `tools` ("all" for agent runs, `memory_only` for dream).
   - No tool calls → append assistant message. Non-empty text → outbox row (outcome `messaged`); empty text → outcome `quiet`, no outbox row. Run ends `done`.
   - Tool calls present → **policy pre-scan**: find first call whose policy decision is `Ask`. If one exists → defer (below). Otherwise execute every call (denied calls return a `denied by policy` tool result without executing), and persist **in one transaction**: assistant message, all tool result messages, all tool steps.
   - Provider/tool transport errors → run `failed`, events done, outbox notice (`Run failed: <error>`).
4. **Atomicity invariant:** the assistant message and either all tool results or the deferral state are committed together. A crash therefore never leaves tool calls without results. Crash between a provider call and its commit re-calls the provider (acceptable; documented). Side-effecting tools executed before a crash may run twice after resume (acceptable; documented).

### Approvals (deferred tool calls) — the `ask` path

- `policy.evaluate(tool)` → `Allow | Ask | Deny(reason)`; default rules seed `ask = ["send_reminder"]`, `deny = []`.
- Deferral transaction: persist assistant message; insert `approvals` row (`pending`); set `sessions.pending_tool = { calls, deferred_index, approval_id }`; mark run `done`/status `deferred`, outcome `deferred`; mark events done. Nothing in the batch is executed.
- UI: approval card → `POST /api/approvals/:id {"decision":"approved"|"denied"}` updates the approval and enqueues an inbox event `approval_decision` (priority 20, same session, payload `{approval_id, decision}`). Deciding an approval that is not `pending` fails (API 409) and enqueues nothing — the decide transaction only succeeds `WHERE status='pending'`.
- Resume run: if `pending_tool` exists, take calls `[0..=deferred_index]`: the gated call executes if approved (step outcome `ok`) or yields a `denied by user` tool result if denied; earlier allowed prefix calls execute then. Persist those results atomically and clear `pending_tool`. Then pre-scan the remaining suffix: another `Ask` defers again with a new approval; otherwise execute normally. Finally continue the main loop with the updated history.
- If an `approval_decision` or `resume` event arrives with no `pending_tool`, the run continues the normal loop from history (idempotent resume).

### Crash recovery and kill switch

- `Runtime::recover()` on startup: every run with status `running` becomes `interrupted`; its claimed events become `done`; a `resume` event (priority 15, source `system`, payload `{reason:"recovered"}`) is enqueued for its session. The next worker claim continues from persisted history (nothing in the consumed events is re-processed).
- Kill switch = presence of `<data_dir>/KILL` (UI toggle writes/removes it). Worker does not claim while present. During a run, checked before each provider call: abort = run `aborted` + events done + `resume` event enqueued (so removing KILL resumes the work).
- Budget exceeded (model steps in trailing 60 min > `max_model_calls_per_hour`, counted from `steps` kind `model`): terminal — run `aborted` error `budget_exceeded`, events done, outbox notice.
- Max steps exceeded: terminal — run `failed` error `max_steps`, events done, outbox notice.

### Timers and schedules

- `timers` holds `followup` (one-shot `fire_at`) and `schedule` (`cron`, recurring), each with `action` `agent|dream`, `prompt`, `session_id`, `seeded` flag.
- Scheduler task polls every tick: due active timers (`fire_at <= now`) → enqueue inbox event (kind `timer` for `agent`, `dream` for `dream`; priority 40 if seeded else 30; dedupe `timer:<id>:<fire_at>`) → `mark_fired`: follow-up → `done`, schedule → `fire_at = next_cron_after(cron, now)`. Both in one transaction.
- Agent tools: `schedule_followup {prompt, in_minutes}` and `schedule_recurring {prompt, cron}` (cron validated by croner).
- Seed timers: heartbeat `*/30 * * * *` (action `agent`, seeded, session `main`, prompt points at `HEARTBEAT.md`), dream `0 3 * * *` (action `dream`, seeded).
- Times are always the injected `Clock`, never wall clock directly.

### Clock

One concrete cloneable `Clock` (no trait): `now_ms() -> i64`, `now() -> DateTime<Utc>`, `scale() -> f64`, `set_scale(f64)`, `advance(Duration)`. Internally: `now = start + elapsed_since_rebase * scale + offset`. `set_scale` rebases (`offset += elapsed * old_scale; started_at = Instant::now()`) so changing speed never jumps the clock. `Clock::scaled(start, scale)` and `Clock::manual(start)` (= scale 0); with scale 0 only `advance` moves time. All pollers still tick on wall-clock intervals and simply re-evaluate `due(now)`. `advance` is additive offset (only meaningful in manual/paused mode; API exposes both `scale` and `advance_ms`).

### Memory and dreaming

- Memory is a set of markdown files in DB (`memory_files` + append-only `memory_versions`, version increments on each `put`/`delete`; `updated_by_run` records origin). DB is the source of truth; disk export is out of scope.
- Paths validated: relative, `.md` suffix, no `..`, no leading `/`, ≤ 200 chars.
- At run start the agent gets: `instructions.md`, `HEARTBEAT.md`, `notes.md`, `MEMORY.md` (index; `tasks/*.md` are read on demand via `read_memory`). This is progressive disclosure: index loaded up front, details on demand.
- Memory tools: `list_memory`, `read_memory`, `write_memory`, `delete_memory`.
- **Dream** = a run with trigger `dream` (from the seeded schedule or a manual event): same loop, `tools = memory_only_specs()` (`write_memory`, `delete_memory`), no outbox writes, system prompt replaced by a curation prompt. Activity digest since the previous dream run (its `started_at`; epoch 0 if none): up to 50 runs (trigger/outcome/error), 50 outbox bodies, 50 approvals (tool/status), and last 10 user messages — rendered as text in the prompt. The model updates memory via the memory tools — merge duplicates, drop stale entries, record recurring feedback. A dream run always ends with outcome `quiet` (no outbox row is ever created for dream runs). Recorded in `runs`/`steps` like any run.

### Tools (v1)

| Tool | Args | Policy | Notes |
|---|---|---|---|
| `list_notes` | — | allow | workspace note metadata |
| `read_note` | `name` | allow | note content |
| `list_memory` | — | allow | memory file metadata |
| `read_memory` | `path` | allow | content |
| `write_memory` | `path`, `content` | allow | versioned upsert |
| `delete_memory` | `path` | allow | versioned delete |
| `schedule_followup` | `prompt`, `in_minutes` (≥1) | allow | timer on this session |
| `schedule_recurring` | `prompt`, `cron` | allow | validated by croner |
| `send_reminder` | `commitment`, `note` | **ask** (seeded) | simulated external nudge → `sent_reminders` |
| `fetch_url` | `url` | allow + egress check | host must match `egress.allow_hosts` (entry `host` matches any port on that host; `host:port` matches exactly; default empty ⇒ denied); 10 s timeout; response truncated to 8 KB. Only `http`/`https` URLs. |

Tool arguments are JSON; the registry validates required fields and returns a tool-error result (not a crash) on bad args or unknown tool.

### Policy file

`<data_dir>/policy.toml`, seeded if missing, read at startup:

```toml
[tools]
ask = ["send_reminder"]
deny = []

[budgets]
max_model_calls_per_hour = 60
max_steps_per_run = 12

[egress]
allow_hosts = []        # "host" or "host:port"
```

Policies are enforced in the loop and tool executor, never by prompt instruction. UI shows policy read-only.

### Model providers

Harness-facing types stay ours (`model::ChatMessage`, `model::ToolSpec`, `model::ToolCall`, `model::CompletionRequest`, `model::CompletionResponse`, `Provider` trait, `MockProvider`). `ChatMessage` gains `tool_name: Option<String>` (`ChatMessage::tool(call_id, tool_name, content)`) because rig's tool-result message needs the tool name alongside the call id.

```rust
#[async_trait]
pub trait Provider: Send + Sync {
    async fn complete(&self, req: &CompletionRequest) -> Result<CompletionResponse, ProviderError>;
    fn name(&self) -> &str;
}
```

- `MockProvider::scripted(Vec<ScriptedItem>)` — returns responses in order, records every request (tests).
- `MockProvider::heuristic()` — demo stand-in when running with `--provider mock`: last user/trigger text containing `heartbeat` → empty reply (quiet); containing `remind` → one `send_reminder` tool call, then a final text depending on the tool result; a `dream` trigger → empty reply; otherwise a short acknowledgement text. Not a smart agent; documented as demo-only.
- `RigProvider` (`src/model/rig.rs`) — `RigProvider::openai_compatible(base_url, api_key, model, display_name) -> anyhow::Result<RigProvider>`, holding `rig::driver::Model<rig::providers::openai::wire::Chat>`. `complete()`:
  - Split our `messages` into `(history, last)`. Build `CompletionRequest::new(to_rig(last)).preamble(system).messages(history.map(to_rig)).tools(specs.map(ToolDefinition::new(ToolName::new(name)?, description, parameters)))`.
  - `to_rig`: user → `Message::user(content)`; assistant → `Message::Assistant(AssistantMessage::new([text?] + [AssistantContent::tool_call(id, ToolName, args)]))`; tool → `Message::tool_result(CallId::from_wire(call_id), ToolName::new(tool_name), content)`; consecutive tool-result messages may be grouped into one `Message::tool_results`.
  - Response: `text = AssistantContent::concat_text(&resp.choice)`, tool calls from `resp.choice` via `as_tool_call()` (`id.to_string()`, `function.name.to_string()`, `function.arguments_value()`), usage `resp.usage.input_tokens.unwrap_or(0) as u32` / `output_tokens`. `resp.error` present with no calls → `ProviderError::Other`. Rig/HTTP errors → `ProviderError::Other(format!("rig: {e}"))`. `name()` = display name (`"fireworks"` / `"openai"`).
- Provider resolution (`config::resolve_provider`): `auto` → Fireworks if `FIREWORKS_API_KEY` non-empty, else OpenAI if `OPENAI_API_KEY` non-empty, else Mock; explicit `mock|fireworks|openai` (fireworks/openai require a non-empty key, else error). Base URLs: Fireworks `https://api.fireworks.ai/inference/v1`, OpenAI `https://api.openai.com/v1` (both must include `/v1`; overridable by `--base-url`/`KEEPER_BASE_URL`). Model default: Fireworks `accounts/fireworks/models/deepseek-v4p1-flash-1214`, OpenAI `gpt-4o-mini`; overridable by `--model`/`KEEPER_MODEL`.
- No Anthropic adapter in v1 (can be a second `RigProvider`-style wrapper later).

### Data model (SQLite, WAL, foreign keys; all timestamps are i64 ms from the injected clock)

- `events(id PK, source, kind, session_id, priority, payload, dedupe_key UNIQUE, status, attempts, run_id, created_at, claimed_at)`
- `timers(id PK, kind, action, prompt, session_id, fire_at, cron, status, seeded, created_by_run, created_at, last_fired_at)`
- `sessions(id PK, title, created_at, last_active_at, summary, pending_tool)`
- `messages(id PK, session_id, run_id, role, content, created_at)` — `content` is a serialized `ChatMessage`
- `runs(id PK, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, error)`
- `steps(id PK, run_id, seq, kind, name, input, output, outcome, duration_ms, created_at)` — `kind` ∈ `model|tool`
- `approvals(id PK, session_id, run_id, tool, args, status, decided_at, created_at)`
- `outbox(id PK, run_id, session_id, body, status, created_at, delivered_at)`
- `memory_files(path PK, content, version, updated_at, updated_by_run)`
- `memory_versions(path, version, content, run_id, created_at, PK(path, version))`
- `workspace_notes(name PK, content, updated_at)`
- `sent_reminders(id PK, commitment, note, sent_at)`
- `meta(key PK, value)` — `seeded`, schema markers

Status enumerations: events `pending|claimed|done|failed`; timers `active|done|cancelled`; runs `running|done|deferred|aborted|failed|interrupted`, outcomes `messaged|quiet|deferred|failed`; approvals `pending|approved|denied`; outbox `pending|delivered`.

SQLite access: one `SqlitePool` (max 4 connections, WAL, `synchronous=NORMAL`, `busy_timeout=5000ms`, foreign keys on). Claim/decide/defer/persist transactions use a single write transaction each (sqlx `pool.begin()`); the single worker process is the only writer of run state. Indexes created in `migrate`: `events(status, session_id, priority)`, `messages(session_id, id)`, `runs(session_id, status)`, `steps(run_id, seq)`, `steps(kind, created_at)`, `outbox(status, id)`, `timers(status, fire_at)`, `approvals(session_id, status)`.

### Live stream (SSE) and performance

- `EventBus` (`src/bus.rs`, cloneable `Arc` inside): `tokio::sync::broadcast::Sender<StreamEvent>` (capacity 1024) plus `AtomicU64` sequence. `StreamEvent { seq: u64, kind: String, payload: Value }`; `publish(kind, payload) -> u64` never blocks and ignores having no receivers; lagging receivers get `Lagged`.
- Event kinds: `session_created`, `message`, `event_enqueued`, `run_started`, `step`, `run_finished`, `approval_created`, `approval_decided`, `outbox_pushed`, `outbox_delivered`, `timer_changed`, `memory_changed`, `note_changed`, `control_changed`, `resync`.
- `GET /api/stream` (SSE via `axum::response::sse::Sse` + `BroadcastStream`): on connect immediately sends `event: resync` (id 0), then each bus event as `id: <seq>`, `event: <kind>`, `data: <payload JSON>`; `KeepAlive` comment every 15 s; a lagged receiver gets a `resync` event and continues; client disconnect drops only its receiver and never affects runs. Headers: `Cache-Control: no-cache`, `X-Accel-Buffering: no`.
- Publication points: API handlers publish after successful writes; runner publishes after committed transactions (`run_started` once, `step`, `approval_created` on defer, `outbox_pushed`, `memory_changed` when memory tools ran, `run_finished`); scheduler publishes `timer_changed` + `event_enqueued`; dispatcher publishes `outbox_delivered`; worker/runner publish `event_enqueued` for resume events.
- Performance properties (relative to a Python/LangChain runtime): no per-client database polling — SSE fan-out costs O(subscribers) memory copies and zero DB work; one SQLite write transaction per committed loop step (WAL, `synchronous=NORMAL`, indexed hot paths); in-process single worker with event batching; rig provider call with no Python/Graph layers. `scripts/bench.sh` runs a release build against the mock provider, POSTs N messages, waits for completion, and reports requests/sec, runs/sec, and p50/p95 inbox→outbox latency; docs quote no hard numbers — the script reports them.

### Runtime tasks

`Runtime::start(config)`: connect → migrate → seed (if empty and `config.seed`) → recover → spawn worker, scheduler, dispatcher (each sleeps `config.tick_ms`, default 100 ms) → return `Runtime { state }`. `AppState { db, clock, provider: Arc<dyn Provider>, policy: Arc<Policy>, config: Arc<Config>, bus: EventBus }`. API router is separate: `api::router(state) -> axum::Router`; `main` binds and serves it alongside the runtime tasks.

### HTTP API (JSON, snake_case, CORS allowed origin = `config.ui_origin`)

- `GET /api/health` → `{ok, now}`
- `GET /api/sessions`; `POST /api/sessions {title?}`; `GET /api/sessions/:id` → `{session, messages, pending_approval, active_run}` (`pending_approval` = oldest pending approval for the session or null; `active_run` = the session's `running` run or null)
- `POST /api/sessions/:id/messages {text}` → `{event_id}` (human event, priority 10)
- `GET /api/approvals?status=pending`; `POST /api/approvals/:id {decision}` → `{ok}` (enqueues `approval_decision` event)
- `GET /api/outbox?limit=` → delivered feed items
- `GET /api/runs?limit=`; `GET /api/runs/:id` → `{run, steps}`
- `GET /api/timers`; `POST /api/timers {prompt, cron?, in_minutes?, action?, session_id?}`; `DELETE /api/timers/:id`
- `GET /api/memory`; `GET /api/memory/file?path=`; `PUT /api/memory/file {path, content}`; `GET /api/memory/versions?path=`; `GET /api/memory/versions/:version?path=`
- `GET /api/notes`; `GET /api/notes/:name`; `PUT /api/notes/:name {content}` (if changed → `note_changed` event, priority 50, session `main`, payload `{name}`)
- `GET /api/events?status=&limit=`; `POST /api/events {source, kind, session_id?, priority?, payload, dedupe_key?}` → `{event_id}` (generic webhook entry point)
- `GET /api/reminders` (sent reminders, newest first)
- `GET /api/control` → `{kill_switch, clock: {now, scale}, policy, budgets: {model_calls_last_hour}, provider}`
- `POST /api/control/kill {enabled}` → writes/removes `<data>/KILL`
- `POST /api/control/clock {scale?, advance_ms?}` → updates scaled/manual clock
- `GET /api/metrics` → counts: runs by status/outcome, messages delivered, approvals pending/decided, events pending/failed, timers active
- `GET /api/stream` → SSE stream (see Live stream). Mutating endpoints publish their event after success (e.g. `POST /api/sessions/:id/messages` → `event_enqueued`; notes PUT → `note_changed`; memory PUT → `memory_changed`; approvals → `approval_decided`; timers → `timer_changed`; kill/clock → `control_changed`; session create → `session_created`).

### The test UI (`ui/`, Next.js App Router)

Nav tabs across the top; every page is a client component. Shared: `lib/api.ts` (typed fetch helpers), `lib/types.ts` (DTOs mirroring the API), `lib/live.tsx` (`LiveProvider` opens one `EventSource` to `/api/stream`, tracks live/reconnecting status, exposes `useLive(kinds, handler)`), `lib/useResource.ts` (`useResource(fetcher, kinds, deps)` — fetch on mount/deps change plus a debounced ~50 ms refetch when a matching SSE event or `resync` arrives; **no polling intervals**), components `Time`, `Badge`, `Json`, `PageHeader`, `ClockChip`. Header shows connection status and simulated time.

- **Threads `/`** — session list; message history (user/assistant/tool); pending approval cards with tool name + args and Approve/Deny; composer; "New thread"; indicator of active run.
- **Feed `/feed`** — delivered outbox messages, newest first (what the agent chose to say).
- **Runs `/runs`** — table (trigger, status, outcome, model calls, steps, duration) → `/runs/[id]` trace timeline: each step with seq, kind badge, name, outcome, duration, collapsible input/output JSON.
- **Timers `/timers`** — table with kind/action/prompt/next fire/status/session; create form (prompt + cron or in_minutes + action); cancel.
- **Memory `/memory`** — file list; viewer; editor (save creates a version); version history list; select version to view its content.
- **World `/world`** — workspace notes list + editor (saving emits an event); sent reminders; raw inbox events table; generic "inject event" form (kind, session, priority, payload JSON).
- **Control `/control`** — simulated clock (now, scale input, apply, advanced by +1 min / +1 h), kill switch toggle, policy and budgets, provider name, metrics cards.

The UI is a test harness, not a product: no auth, no routing beyond tabs, plain Tailwind styling.

### Seeding (`seed.rs`, idempotent via a `meta` key `seeded`)

- Session `main` (title "Keeper").
- Memory: `instructions.md` (goal, silence rule, memory duty, follow-up duty), `HEARTBEAT.md` (checklist), `notes.md`, `MEMORY.md` (index).
- Notes: `call-with-sam.md` (promised to send pricing draft by Friday), `vendor-renewal.md` (renewal decision due), `weekly-review.md`.
- Timers: heartbeat schedule and dream schedule (above).
- One initial inbox event: `source=seed`, `kind=note_changed`, payload `{name:"*"}`, session `main`, priority 50, dedupe key `seed:initial`.
- `policy.toml` if missing.

### CLI

`keeper serve [--data-dir ./data] [--addr 127.0.0.1:8787] [--ui-origin http://localhost:3000] [--clock-scale 1.0] [--provider auto|mock|fireworks|openai] [--model <id>] [--base-url <url>]` plus env `FIREWORKS_API_KEY`, `OPENAI_API_KEY`, `KEEPER_MODEL`, `KEEPER_BASE_URL`. `--provider` defaults to `auto` (see Model providers: Fireworks → OpenAI → Mock). Remote providers without a key fail startup with a clear error. Logging via `tracing` to stderr (`RUST_LOG`).

## Verification plan

- `cargo test` — unit tests for clock, event bus, cron next-occurrence, policy, path validation, mock provider, rig adapter; integration tests in `tests/` driving the real runtime with a temp data dir, manual clock and scripted provider (mock) — the rig adapter is tested against a local fake `/v1/chat/completions` server:
  - `inbox.rs`: dedupe; priority ordering; batching per session; attempts → failed after 3; busy session left pending.
  - `loop_flow.rs`: human message → run → outbox; tool-call flow; denied tool returns error result and loop continues; quiet run leaves no outbox row; max-steps terminal failure + notice; provider error terminal failure + notice.
  - `approvals.rs`: ask → deferred run, pending approval, nothing executed; approve → resume run executes `send_reminder`, outbox final message; deny → denied tool result; deferral mid-batch then second ask defers again.
  - `timers.rs`: follow-up fires once after clock advance; schedule refires at next cron time; seeded heartbeat fires → quiet run for heuristic mock; cancel stops firing; dedupe prevents double fire.
  - `memory_dream.rs`: versioning on put/delete; path traversal rejected; dream run has only memory tools, updates memory, never writes outbox.
  - `governance.rs`: kill blocks claiming; kill mid-run aborts + resumes after unkill; budget exceeded terminal + notice; `fetch_url` allowlist allow/deny against a local axum test server; step audit rows for each model/tool call.
  - `recovery.rs`: pre-inserted `running` run + partial history → `recover()` → `resume` event → next run finishes and produces exactly one outbox row.
  - `api.rs`: router against spawned server: message → event; approvals; memory CRUD + versions; notes PUT emits event; events POST; timers; control clock/kill; metrics; CORS header on preflight; **SSE**: connect to `/api/stream`, first event is `resync`, then `POST /api/sessions/:id/messages` produces a matching streamed event within 2 s; disconnect + second client still works.
- `cargo clippy --all-targets -- -D warnings`, `cargo fmt --check`.
- `cd ui && npm run build` (type-check + production build).
- `scripts/smoke.sh`: boots the real binary against a temp data dir with mock provider and scaled clock, then with curl + python3 asserts: health; send "Please remind me about the pricing draft" → approval appears → approve → `/api/reminders` has an entry and outbox has a message; runs/steps visible; memory PUT/GET; notes PUT creates event; clock advance; kill on/off; exit 0.
- `scripts/bench.sh`: release build + mock provider; reports req/s, runs/s, p50/p95 latency (informational, not a gate).

## Review focus (inputs/conditions to pin in tests)

1. Tool arguments from the model that are malformed, missing fields, wrong types, or an unknown tool name → tool-error result returned to the model, run continues, no crash.
2. Memory path traversal (`../x.md`, absolute paths, non-`.md`) from model or API → rejected with error.
3. Provider returns tool calls in the same batch where one is `ask` and an earlier one is `allow` → nothing executes until approval; approval then executes prefix + gated call; no duplicate results.
4. Clock scale 0 / manual mode: scheduler and worker must not busy-spin or fire timers before `advance`; `now` is stable between advances.
5. Concurrent-ish edge: an event arrives for a session mid-run → stays pending and is processed in a later run, never two runs for one session; approval clicked twice → second decision is rejected/no-op and only one resume happens.
6. SSE slow/lagging client, zero subscribers, or a disconnecting client → never blocks or fails a write/run; lagging client receives `resync` and recovers by refetching.
7. rig adapter history: tool results carry the tool name and matching call id of the preceding assistant tool call, including multi-call batches → the fake-server test asserts the replayed request body pairs them correctly.
8. Fireworks selection: `--provider auto` with only `FIREWORKS_API_KEY` set builds a `fireworks` provider pointed at `https://api.fireworks.ai/inference/v1` with model `accounts/fireworks/models/deepseek-v4p1-flash-1214`; missing key for an explicitly requested remote provider is a startup error (not a silent mock fallback).

## What's left to the builder

Task ordering, test names and file decomposition are in the implementation plan (`docs/superpowers/plans/`). Everything else above is a decided design; deviations should be recorded with a one-line reason in the commit message.

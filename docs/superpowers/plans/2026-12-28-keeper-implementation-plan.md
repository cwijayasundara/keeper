# Keeper Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build Keeper — a single Rust binary plus Next.js test UI implementing a persistent, always-on, proactive agent (event inbox, timers, memory + dreaming, policy/deferred approvals, outbox, trace) over a local commitment-watching scenario.

**Architecture:** One crate `keeper` (lib + bin). SQLite holds inbox, timers, sessions/messages, runs/steps, approvals, outbox, memory files + versions, notes, reminders. A single inbox worker claims batches per session and drives an agent loop (`agent::runner::run_batch`); scheduler polls timers into the inbox; dispatcher delivers outbox rows. The LLM layer is `rig` 0.48 (OpenAI-compatible chat wire; target Fireworks `accounts/fireworks/models/deepseek-v4p1-flash-1214`). Axum exposes REST JSON plus one SSE stream (`/api/stream`) fed by an in-process broadcast bus; the Next.js dashboard in `ui/` keeps one EventSource and refetches on invalidation events (no polling).

**Tech Stack:** Rust 1.101 / edition 2024, tokio, axum 0.8, sqlx 0.9 (sqlite), croner 5, reqwest 0.13, rig 0.48.0-rc.3, tokio-stream/futures-util (SSE), chrono, serde, clap; Next.js 16 / React 19 / Tailwind 4 / TypeScript.

**Spec:** `docs/superpowers/specs/2026-12-28-keeper-persistent-agent-design.md` — read it before starting. Every task's requirements implicitly include the spec's design.

## Global Constraints

- Rust 1.101, edition 2024. Next.js 16, React 19, Tailwind 4, TypeScript, Node 26.
- Single crate `keeper` with `src/lib.rs` + `src/main.rs`; UI in `ui/`.
- **rig 0.48 is the LLM/provider layer** (`rig = { version = "0.48.0-rc.3", default-features = false, features = ["reqwest", "rustls"] }`) wrapped in `src/model/rig.rs`; our own runner loop, tools, policy, deferrals and durability remain. Touch rig only in `src/model/rig.rs`.
- **Fireworks AI is the real LLM target:** base URL `https://api.fireworks.ai/inference/v1`, model `accounts/fireworks/models/deepseek-v4p1-flash-1214`; `--provider auto` selects Fireworks when `FIREWORKS_API_KEY` is set, else OpenAI when `OPENAI_API_KEY` is set, else Mock. Explicit remote provider without a key = startup error.
- No wall-clock time in logic: always `Clock::now_ms()`. No real waiting in tests: manual clock (`Clock::manual(start)`), scripted provider or local axum/fake-HTTP servers only. No API keys in tests.
- Live updates are **SSE** (`GET /api/stream`, `EventBus` broadcast, `resync` on connect/lag); REST is snapshots + commands. No UI `setInterval` polling, no websockets, no auth.
- API and DB are `snake_case`; all timestamps are i64 unix milliseconds from `Clock`. IDs are UUID v4 strings except integer autoincrement rows noted in the spec.
- Deterministic governance is code-side, never prompt-only: policy, budgets, kill switch, egress list.
- Every commit is preceded by the task's tests passing. Commit messages are imperative one-liners.

## Review Focus

1. Malformed / missing / wrong-typed tool args or unknown tool name from the model → tool-error result to the model, run continues, no crash (Task 8 tools, Task 10 runner).
2. Memory path traversal (`../`, absolute, non-`.md`, >200 chars) from model or API → rejected with error (Task 5, Task 14).
3. Batch with `allow` call before an `ask` call → nothing executes until approval; approval executes prefix + gated call once, no duplicate results (Task 10).
4. Manual clock scale 0: no timer fires, no busy-spin, `now` stable until `advance` (Task 1, Task 6, Task 11).
5. Event arrives for a mid-run session → stays pending for a later run, never two runs for one session; approval decided twice → second fails, only one resume (Task 3, Task 9, Task 14).
6. SSE lagging/disconnecting client or zero subscribers → never blocks/fails writes or runs; lagging client gets `resync` (Task 1 bus, Task 14 stream).
7. rig adapter replays tool results with matching call id + tool name (including multi-call batches), and Fireworks/mock provider resolution follows the auto rules (Task 4, Task 15).

---

### Task 1: Project skeleton, config, clock, event bus

**Files:**
- Create: `Cargo.toml`, `.gitignore`, `src/lib.rs`, `src/main.rs`, `src/config.rs`, `src/clock.rs`, `src/bus.rs`
- Test: `tests/clock.rs`, `tests/bus.rs`

**Interfaces:**
- Produces: `keeper::config::{Config, ProviderKind}`, `keeper::clock::Clock`, `keeper::bus::{EventBus, StreamEvent}`.
- `Config { data_dir: PathBuf, addr: SocketAddr, ui_origin: String, clock_start: DateTime<Utc>, clock_scale: f64, tick_ms: u64, provider: ProviderKind, base_url: String, api_key: String, model: String, seed: bool }`
- `Config::for_data_dir(dir: impl Into<PathBuf>) -> Config` (defaults: addr `127.0.0.1:8787`, ui_origin `http://localhost:3000`, clock_start `Utc::now()`, scale `1.0`, tick_ms `100`, provider `Mock`, base_url `""` (filled by `resolve_provider`), api_key `""`, model `""` (filled by `resolve_provider`), seed `true`). Consts: `FIREWORKS_BASE_URL = "https://api.fireworks.ai/inference/v1"`, `OPENAI_BASE_URL = "https://api.openai.com/v1"`, `FIREWORKS_DEFAULT_MODEL = "accounts/fireworks/models/deepseek-v4p1-flash-1214"`, `OPENAI_DEFAULT_MODEL = "gpt-4o-mini"`.
- `enum ProviderKind { Mock, Fireworks, OpenAi }` (derives `Clone, Copy, Debug, PartialEq`; `kind.name()` → `"mock" | "fireworks" | "openai"`).
- `struct ResolvedProvider { kind: ProviderKind, base_url: String, api_key: String, model: String }`
- `config::resolve_provider(requested: Option<&str>, fireworks_key: &str, openai_key: &str, base_url_override: Option<&str>, model_override: Option<&str>) -> Result<ResolvedProvider, String>` — `None`/`Some("auto")`: Fireworks if `fireworks_key` non-empty, else OpenAi if `openai_key` non-empty, else Mock; `"mock"` → Mock; `"fireworks"` requires non-empty `fireworks_key` (else Err mentioning `FIREWORKS_API_KEY`); `"openai"` requires non-empty `openai_key`; unknown → Err. Base URL defaults per kind, `model` override applies if non-empty else per-kind default; for Mock both are empty strings.
- `Clock` (Clone, holds `Arc`): `Clock::scaled(start: DateTime<Utc>, scale: f64) -> Clock`, `Clock::manual(start: DateTime<Utc>) -> Clock`, `now_ms(&self) -> i64`, `now(&self) -> DateTime<Utc>`, `scale(&self) -> f64`, `set_scale(&self, scale: f64)`, `advance(&self, d: chrono::Duration)`.
- `EventBus` (Clone, holds `Arc`): `EventBus::new(capacity: usize) -> EventBus`; `publish(&self, kind: &str, payload: serde_json::Value) -> u64` (assigns `seq` from an `AtomicU64` starting at 1, never blocks, ignores no receivers); `subscribe(&self) -> tokio::sync::broadcast::Receiver<StreamEvent>`.
- `#[derive(Clone, Debug)] pub struct StreamEvent { pub seq: u64, pub kind: String, pub payload: serde_json::Value }` (derive Serialize too).

**Steps:**

- [ ] **Step 1: Write the failing tests** `tests/clock.rs` (the three clock tests below) and `tests/bus.rs`:

`tests/clock.rs`:

```rust
use chrono::{TimeZone, Utc};
use keeper::clock::Clock;
use std::time::Duration;

fn t0() -> chrono::DateTime<Utc> { Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap() }

#[test]
fn manual_clock_is_stable_until_advanced() {
    let c = Clock::manual(t0());
    assert_eq!(c.now_ms(), t0().timestamp_millis());
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(c.now_ms(), t0().timestamp_millis());
    c.advance(chrono::Duration::minutes(5));
    assert_eq!(c.now_ms(), t0().timestamp_millis() + 300_000);
}

#[test]
fn set_scale_does_not_jump_time() {
    let c = Clock::scaled(t0(), 60.0);
    std::thread::sleep(Duration::from_millis(20));
    let before = c.now_ms();
    c.set_scale(0.0);
    let after = c.now_ms();
    assert!((after - before).abs() < 100, "jumped by {}", after - before);
    std::thread::sleep(Duration::from_millis(30));
    assert_eq!(c.now_ms(), after, "scale 0 must freeze");
}

#[test]
fn scaled_clock_runs_fast() {
    let c = Clock::scaled(t0(), 100.0);
    std::thread::sleep(Duration::from_millis(50));
    assert!(c.now_ms() >= t0().timestamp_millis() + 2_000);
}
```

`tests/bus.rs`:

```rust
use keeper::bus::EventBus;
use serde_json::json;

#[tokio::test]
async fn bus_publishes_in_order_and_ignores_no_receivers() {
    let bus = EventBus::new(16);
    let _ = bus.publish("before", json!({})); // no subscribers: fine
    let mut rx = bus.subscribe();
    let seq = bus.publish("run_finished", json!({"run_id": "r1"}));
    assert_eq!(seq, 2);
    let ev = rx.recv().await.unwrap();
    assert_eq!((ev.seq, ev.kind.as_str()), (2, "run_finished"));
    assert_eq!(ev.payload["run_id"], "r1");
    let rx2 = bus.subscribe();
    drop(rx2);
    assert!(bus.publish("after", json!(null)) > 2); // dropped receiver: fine
}

#[tokio::test]
async fn bus_reports_lag_for_slow_receivers() {
    let bus = EventBus::new(2);
    let mut rx = bus.subscribe();
    for i in 0..5 {
        bus.publish("step", json!(i));
    }
    assert!(matches!(rx.recv().await, Err(tokio::sync::broadcast::error::RecvError::Lagged(_))));
}
```

- [ ] **Step 2: Run it to fail** — `cargo test --test clock --test bus` → fails to compile (`keeper` crate missing).

- [ ] **Step 3: Create skeleton**

`Cargo.toml`:
```toml
[package]
name = "keeper"
version = "0.1.0"
edition = "2024"

[lib]
name = "keeper"
path = "src/lib.rs"

[[bin]]
name = "keeper"
path = "src/main.rs"

[dependencies]
tokio = { version = "1", features = ["full"] }
axum = "0.8"
tower-http = { version = "0.7", features = ["cors"] }
tokio-stream = { version = "0.1", features = ["sync"] }
futures-util = "0.3"
sqlx = { version = "0.9", features = ["runtime-tokio", "sqlite"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
chrono = { version = "0.4", features = ["serde"] }
croner = "5"
reqwest = { version = "0.13", features = ["json"] }
rig = { version = "0.48.0-rc.3", default-features = false, features = ["reqwest", "rustls"] }
uuid = { version = "1", features = ["v4", "serde"] }
async-trait = "0.1"
thiserror = "2"
anyhow = "1"
toml = "1"
tracing = "0.1"
tracing-subscriber = { version = "0.3", features = ["env-filter"] }
clap = { version = "4", features = ["derive", "env"] }

[dev-dependencies]
tempfile = "3"
tower = { version = "0.5", features = ["util"] }

[profile.release]
opt-level = 3
lto = "thin"
codegen-units = 1
```

`.gitignore`: `/target`, `/data`, `/tmp`, `ui/node_modules`, `ui/.next`, `ui/out`, `*.db*`, `.DS_Store`.

`src/lib.rs`: `pub mod bus; pub mod clock; pub mod config;`. `src/main.rs`: `fn main() { println!("keeper"); }`.

`src/clock.rs` implements the formula `now = start + elapsed_since_rebase * scale + offset` with rebase inside `set_scale` (see spec "Clock"). `src/config.rs` implements `Config`, `ProviderKind`, consts, `ResolvedProvider`, `resolve_provider`, `for_data_dir`. `src/bus.rs` implements `EventBus`/`StreamEvent` (broadcast channel + `AtomicU64` seq).

- [ ] **Step 4: Run it to pass** — `cargo test --test clock --test bus` → 5 passed.
- [ ] **Step 5: Commit** — `git add Cargo.toml .gitignore src tests && git commit -m "add project skeleton, config, clock, and event bus"`

---

### Task 2: SQLite schema and connection

**Files:**
- Create: `src/db.rs` (add `pub mod db;` to lib.rs)
- Test: `tests/db.rs`

**Interfaces:**
- Produces: `keeper::db::{Db, connect, migrate}`; `pub type Db = sqlx::SqlitePool;`
- `connect(path: &Path) -> anyhow::Result<Db>` — creates parent dirs, opens `sqlite://<path>?mode=rwc`, `max_connections(4)`, WAL, `synchronous=NORMAL`, `busy_timeout=5000`, `foreign_keys=on`.
- `migrate(db: &Db) -> anyhow::Result<()>` — idempotent `CREATE TABLE IF NOT EXISTS` for every table in the spec's Data Model, exact columns:

```sql
CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL, kind TEXT NOT NULL, session_id TEXT, priority INTEGER NOT NULL, payload TEXT NOT NULL, dedupe_key TEXT UNIQUE, status TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0, run_id TEXT, created_at INTEGER NOT NULL, claimed_at INTEGER);
CREATE TABLE IF NOT EXISTS timers(id TEXT PRIMARY KEY, kind TEXT NOT NULL, action TEXT NOT NULL, prompt TEXT NOT NULL, session_id TEXT, fire_at INTEGER NOT NULL, cron TEXT, status TEXT NOT NULL DEFAULT 'active', seeded INTEGER NOT NULL DEFAULT 0, created_by_run TEXT, created_at INTEGER NOT NULL, last_fired_at INTEGER);
CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, title TEXT NOT NULL, created_at INTEGER NOT NULL, last_active_at INTEGER NOT NULL, summary TEXT, pending_tool TEXT);
CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, run_id TEXT, role TEXT NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, trigger TEXT NOT NULL, status TEXT NOT NULL, outcome TEXT, started_at INTEGER NOT NULL, ended_at INTEGER, model_calls INTEGER NOT NULL DEFAULT 0, steps_count INTEGER NOT NULL DEFAULT 0, error TEXT);
CREATE TABLE IF NOT EXISTS steps(id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, seq INTEGER NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, input TEXT, output TEXT, outcome TEXT, duration_ms INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS approvals(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, run_id TEXT NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', decided_at INTEGER, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS outbox(id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT, session_id TEXT NOT NULL, body TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', created_at INTEGER NOT NULL, delivered_at INTEGER);
CREATE TABLE IF NOT EXISTS memory_files(path TEXT PRIMARY KEY, content TEXT NOT NULL, version INTEGER NOT NULL, updated_at INTEGER NOT NULL, updated_by_run TEXT);
CREATE TABLE IF NOT EXISTS memory_versions(path TEXT NOT NULL, version INTEGER NOT NULL, content TEXT NOT NULL, run_id TEXT, created_at INTEGER NOT NULL, PRIMARY KEY(path, version));
CREATE TABLE IF NOT EXISTS workspace_notes(name TEXT PRIMARY KEY, content TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sent_reminders(id INTEGER PRIMARY KEY AUTOINCREMENT, commitment TEXT NOT NULL, note TEXT NOT NULL, sent_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS idx_events_status_session ON events(status, session_id, priority);
CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, id);
CREATE INDEX IF NOT EXISTS idx_runs_session_status ON runs(session_id, status);
CREATE INDEX IF NOT EXISTS idx_steps_run_seq ON steps(run_id, seq);
CREATE INDEX IF NOT EXISTS idx_steps_kind_created ON steps(kind, created_at);
CREATE INDEX IF NOT EXISTS idx_outbox_status ON outbox(status, id);
CREATE INDEX IF NOT EXISTS idx_timers_status_fire ON timers(status, fire_at);
CREATE INDEX IF NOT EXISTS idx_approvals_session_status ON approvals(session_id, status);
```

**Steps:**

- [ ] **Step 1: Write failing test** `tests/db.rs`: `migrate_creates_all_tables` (open temp file via `tempfile::tempdir()`, connect, migrate, query `SELECT name FROM sqlite_master WHERE type='table'` and assert all 13 table names from the DDL are present); `migrate_is_idempotent` (call twice, ok); `migrate_creates_indexes` (query `type='index'` names contains the 8 `idx_*` indexes).
- [ ] **Step 2: Run to fail** — `cargo test --test db` → compile error.
- [ ] **Step 3: Implement** `connect` + `migrate` as specified (strip the `?mode=rwc` need by using `SqliteConnectOptions::new().filename(path).create_if_missing(true)` then `SqlitePoolOptions::new().max_connections(4).connect_with(opts)`; set `.journal_mode(SqliteJournalMode::Wal)`, `.synchronous(SqliteSynchronous::Normal)`, `.busy_timeout(Duration::from_millis(5000))`, `.foreign_keys(true)`). Execute the DDL statements in one `sqlx::raw_sql(DDL).execute(db)` call or loop.
- [ ] **Step 4: Run to pass** — `cargo test --test db` → 3 passed.
- [ ] **Step 5: Commit** — `git add src/db.rs src/lib.rs tests/db.rs && git commit -m "add sqlite schema, indexes, and connection helper"`

---

### Task 3: Event inbox store

**Files:**
- Create: `src/store/mod.rs`, `src/store/events.rs`; add `pub mod store;` to lib.rs
- Test: `tests/inbox_store.rs`

**Interfaces:**
- Produces (in `keeper::store::events`):
  - constants `PRIORITY_HUMAN=10, PRIORITY_RESUME=15, PRIORITY_APPROVAL=20, PRIORITY_TIMER=30, PRIORITY_HEARTBEAT=40, PRIORITY_NOTE=50`
  - `pub struct NewEvent { pub source: String, pub kind: String, pub session_id: Option<String>, pub priority: i64, pub payload: serde_json::Value, pub dedupe_key: Option<String> }`
  - `pub struct Event { pub id: i64, pub source: String, pub kind: String, pub session_id: Option<String>, pub priority: i64, pub payload: Value, pub status: String, pub attempts: i64, pub run_id: Option<String>, pub created_at: i64, pub claimed_at: Option<i64> }` — map rows via a private `EventRow` struct with `payload: String`, parse `payload` to `Value` manually (do not rely on the sqlx JSON feature).
  - `pub struct ClaimedBatch { pub session_id: String, pub events: Vec<Event> }`
  - `pub async fn enqueue(db: &Db, ev: NewEvent, now: i64) -> anyhow::Result<Option<i64>>` — `INSERT ... ON CONFLICT(dedupe_key) DO NOTHING` (NULL dedupe keys always insert); returns new id or `None` when deduped.
  - `pub async fn claim_batch(db: &Db, now: i64) -> anyhow::Result<Option<ClaimedBatch>>`
  - `pub async fn mark_done(db: &Db, ids: &[i64]) -> anyhow::Result<()>`
  - `pub async fn release_retry_or_fail(db: &Db, ids: &[i64]) -> anyhow::Result<()>` — `attempts >= 3` → `failed`, else `pending` (and clears `run_id`, `claimed_at`).
  - `pub fn priority_for(kind: &str) -> i64` — `message`→10, `approval_decision`→20, `timer`→30, `webhook`/`note_changed`→50, else 50; `resume`→15.
- `claim_batch` rules: pick the session (treating NULL as its own group) with pending events where `attempts < 3` and no run with `status='running'` for that session; order candidates by `MIN(priority)`, then `MIN(id)`. In one transaction: if the winner is NULL, create a session (`uuid`, title from `payload.text` first 60 chars or `"New thread"`) and assign those events to it; then claim **all** pending events for that session with `attempts < 3` (status `claimed`, `attempts = attempts + 1`, `claimed_at = now`), ordered by `priority, id`. Return `ClaimedBatch`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/inbox_store.rs`
  - `dedupe_key_is_ignored_on_second_insert`: enqueue dedupe `k1` → `Some(id)`, again → `None`, row count 1; enqueue with `dedupe_key: None` twice → 2 rows.
  - `priority_orders_sessions`: two sessions s1/s2; enqueue s1 priority 50, s2 priority 10 → first claim returns s2; mark_done; second claim returns s1.
  - `claims_all_pending_events_for_session_in_order`: 3 pending on s1 (priorities 10, 30, 20) → one claim, `events.len() == 3`, order ids by priority asc, all `status == "claimed"`, `attempts == 1`.
  - `busy_session_is_skipped`: s1 has pending event and a run row `status='running'`, s2 has pending event → claim returns s2; mark_done; next claim is `None` while s1 still has the running run; set run `done` → claim returns s1.
  - `null_session_creates_session`: enqueue session_id None kind `message` payload `{"text":"Hello from the outside"}` → claim returns a non-empty `session_id`, a `sessions` row exists with that id and title starting `Hello`, event row's `session_id` equals it.
  - `release_marks_failed_after_three_attempts`: event enqueued; claim → `release_retry_or_fail` → pending; claim/release ×2 more → status `failed`; claim returns `None`.
- [ ] **Step 2: Run to fail** — `cargo test --test inbox_store`.
- [ ] **Step 3: Implement** `src/store/mod.rs` (`pub mod events;`) and `src/store/events.rs`. Use `sqlx::query_as::<_, Event>` / `query` with runtime SQL (no `query!` macros). For "pick candidate session", read pending event rows into memory, group in Rust, check running runs via `SELECT DISTINCT session_id FROM runs WHERE status='running'`, then do the claim in a transaction. JSON payload stored as TEXT via `serde_json::to_string`.
- [ ] **Step 4: Run to pass** — `cargo test --test inbox_store` → 6 passed.
- [ ] **Step 5: Commit** — `git add src/store src/lib.rs tests/inbox_store.rs && git commit -m "add event inbox store with dedupe, batching, and priority claims"`

---

### Task 4: Model types, Provider trait, mock providers, rig provider

**Files:**
- Create: `src/model/mod.rs`, `src/model/mock.rs`, `src/model/rig.rs`; add `pub mod model;` to lib.rs
- Test: `tests/model.rs`

**Interfaces:**
- Produces (`keeper::model`):
  - `pub enum Role { User, Assistant, Tool }` (`#[serde(rename_all="snake_case")]`, Clone, Copy, Debug, PartialEq)
  - `pub struct ToolCall { pub id: String, pub name: String, pub args: Value }` — `ToolCall::new(name: &str, args: Value) -> ToolCall` generates `id = format!("call_{}", n)` from a static `AtomicU64`.
  - `pub struct ToolSpec { pub name: String, pub description: String, pub parameters: Value }`
  - `pub struct ChatMessage { pub role: Role, pub content: String, #[serde(default)] pub tool_calls: Vec<ToolCall>, #[serde(default)] pub tool_call_id: Option<String>, #[serde(default)] pub tool_name: Option<String> }` with constructors `user(text: impl Into<String>)`, `assistant(text: impl Into<String>, tool_calls: Vec<ToolCall>)`, `tool(call_id: impl Into<String>, tool_name: impl Into<String>, content: impl Into<String>)` (sets `role: Tool`, both id and name).
  - `pub struct Usage { pub input_tokens: u32, pub output_tokens: u32 }` (Default)
  - `pub struct CompletionRequest { pub system: String, pub messages: Vec<ChatMessage>, pub tools: Vec<ToolSpec> }`
  - `pub struct CompletionResponse { pub text: String, pub tool_calls: Vec<ToolCall>, pub usage: Usage }` with `text(&str)`, `tool_calls(Vec<ToolCall>)`, `silent()` (empty text, no calls).
  - `#[derive(Debug, thiserror::Error)] pub enum ProviderError { #[error("{0}")] Other(String) }`
  - `#[async_trait] pub trait Provider: Send + Sync { async fn complete(&self, req: &CompletionRequest) -> Result<CompletionResponse, ProviderError>; fn name(&self) -> &str; }`
  - `keeper::model::mock::{MockProvider, ScriptedItem}` — `ScriptedItem` is `Response(CompletionResponse)` or `Error(String)` with `From<CompletionResponse>`; `MockProvider::scripted(items: Vec<ScriptedItem>)`, `MockProvider::heuristic()`, `requests(&self) -> Vec<CompletionRequest>` (request log is `Mutex<Vec<_>>`), `set_responses(&self, items: Vec<ScriptedItem>)` (replace script for multi-phase tests). `name()` = `"mock-scripted"` / `"mock-heuristic"`. Script exhaustion → `Err(ProviderError::Other("mock script exhausted"))`.
  - Heuristic rules (in order, using the **last message** in `req.messages`):
    1. last message is `Tool` → reply text: if content starts with `"error:"` or contains `"denied"` → `"Understood — I won't do that."`, else `"Done: <first 80 chars of tool content>"`.
    2. last message `User`/trigger text contains `"heartbeat"` (case-insensitive) → `CompletionResponse::silent()`.
    3. last `User` text contains `"remind"` (case-insensitive) and `req.tools` contains `send_reminder` → `CompletionResponse::tool_calls(vec![ToolCall::new("send_reminder", json!({"commitment":"pricing draft","note":"Follow up on the pricing draft"}))])`.
    4. otherwise → `CompletionResponse::text(format!("Noted: {}", truncate(text, 80)))`.
  - `keeper::model::rig::RigProvider` — `RigProvider::openai_compatible(base_url: &str, api_key: &str, model: &str, display_name: &str) -> RigProvider` (builds `rig::providers::openai::OpenAIConfig::new(api_key).with_base_url(base_url).client().chat(model)`; holds `rig::driver::Model<rig::providers::openai::wire::Chat>` + `name: String`). `name()` returns `display_name`. `complete()` maps as specified in the spec's "Model providers":
    - rig imports: `rig::completion::message::{AssistantContent, AssistantMessage, CallId, Message, ToolName}`, `rig::completion::{CompletionRequest as RigRequest, ToolDefinition}`, `rig::providers::openai::OpenAIConfig`.
    - Split `req.messages` into history + last (if empty, use `Message::user("")` as last). `RigRequest::new(to_rig(last)).preamble(&req.system).messages(history → to_rig).tools(req.tools → ToolDefinition::new(ToolName::new(name)?, description, parameters))`. `ToolName::new` failure → `ProviderError::Other`.
    - `to_rig`: user → `Message::user(content)`; assistant → `Message::Assistant(AssistantMessage::new(text part if non-empty + AssistantContent::tool_call(id, ToolName::new(name)?, args) per call))`; tool → `Message::tool_result(CallId::from_wire(call_id), ToolName::new(tool_name.unwrap_or_default())?, content)` (missing/empty `tool_name` or `tool_call_id` → `ProviderError::Other("tool message missing call id or name")`).
    - Call: `self.model.call(rig_req).await.map_err(|e| ProviderError::Other(format!("rig: {e}")))?`.
    - Response: `text = AssistantContent::concat_text(&resp.choice)`; calls from `resp.choice` via `as_tool_call()` → `ToolCall { id: tc.id.to_string(), name: tc.function.name.to_string(), args: tc.function.arguments_value() }`; usage `resp.usage.input_tokens.unwrap_or(0) as u32`, `resp.usage.output_tokens.unwrap_or(0) as u32`. If `resp.error.is_some()` and calls empty → `Err(ProviderError::Other(format!("rig turn failed: {}", resp.error.unwrap_or_default())))`. If `resp.choice` is empty and `resp.error.is_none()` → return `CompletionResponse::silent()`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/model.rs` (helper `axum` fake server on `127.0.0.1:0` capturing request bodies and headers into shared state, and replying canned JSON)
  - `scripted_returns_in_order_and_records_requests`: provider with `[text("a").into(), tool_calls(vec![tc]).into()]`; two completes; assert responses and `requests().len() == 2`, `requests()[0].system` matches; `ChatMessage::tool("c1", "list_notes", "res")` sets role Tool, id and name.
  - `script_exhaustion_and_error_items`: 1 item then complete twice → second is Err containing "exhausted"; provider with `[ScriptedItem::Error("boom".into())]` → Err containing "boom".
  - `heuristic_rules`: heartbeat user msg → text empty & no calls; remind user msg with `send_reminder` in tools → one call named `send_reminder`; remind with tools NOT containing `send_reminder` → plain text; tool result `"error: denied"` → text contains "won't".
  - `rig_maps_request_and_parses_tool_calls`: `RigProvider::openai_compatible("http://127.0.0.1:<port>/v1", "test-key", "test-model", "fireworks")`; request: system "you are keeper", messages `[user("check my notes"), assistant("", vec![ToolCall { id: "call_1", name: "list_notes", args: json!({"a":1}) }]), tool("call_1", "list_notes", "result text"), user("what did you find?")]`, tools `[list_notes]`. Fake server asserts: path `/v1/chat/completions`, header `authorization == "Bearer test-key"`, body `model == "test-model"`, a `messages` entry with `role: "system"`, an assistant entry whose `tool_calls[0]` has `id == "call_1"` and `function.name == "list_notes"`, a `role: "tool"` entry with `tool_call_id == "call_1"` and content "result text", `tools[0].function.name == "list_notes"`. Canned reply with `content: null` + tool_calls `[{"id":"call_abc","type":"function","function":{"name":"list_notes","arguments":"{\"a\":1}"}}]` and usage 11/7 → response text `""`, one call `(call_abc, list_notes, {"a":1})`, usage 11/7; `provider.name() == "fireworks"`.
  - `rig_text_reply_and_http_error`: canned `{"choices":[{"message":{"content":"hi"},"finish_reason":"stop"}]}` → text "hi", no calls; server returns 500 with body `"nope"` → `Err(ProviderError::Other(_))` whose message contains "rig:".
- [ ] **Step 2: Run to fail** — `cargo test --test model`.
- [ ] **Step 3: Implement** the three files as specified. No raw `reqwest` calls in `rig.rs`; all provider HTTP goes through rig.
- [ ] **Step 4: Run to pass** — `cargo test --test model` → 5 passed.
- [ ] **Step 5: Commit** — `git add src/model src/lib.rs tests/model.rs && git commit -m "add provider trait, scripted/heuristic mocks, and rig provider adapter"`

---

### Task 5: Memory, notes, reminders, meta stores

**Files:**
- Create: `src/store/memory.rs`, `src/store/notes.rs`, `src/store/reminders.rs`, `src/store/meta.rs`; extend `src/store/mod.rs`
- Test: `tests/store_memory.rs`

**Interfaces (all in `keeper::store`):**
- `memory`: `MemoryFile { path, content, version: i64, updated_at: i64, updated_by_run: Option<String> }`; `MemoryMeta { path, version: i64, updated_at: i64, bytes: i64 }`; `MemoryVersion { path, version: i64, content, run_id: Option<String>, created_at: i64 }`.
  - `valid_path(path: &str) -> bool` — non-empty, ≤200 chars, ends `.md`, no leading `/`, no `\`, no `..` path segment; allowed chars `[A-Za-z0-9._-]` per segment, at least one segment, optional `tasks/`-style subdirectories allowed.
  - `list(db) -> Result<Vec<MemoryMeta>>` (ordered by path); `get(db, path) -> Result<Option<MemoryFile>>`; `put(db, path, content, run_id: Option<&str>, now) -> Result<MemoryFile>` (invalid path → `anyhow::bail!("invalid memory path: {path}")`); `delete(db, path, run_id, now) -> Result<bool>` (false if absent; when deleting: remove from `memory_files`, append a `memory_versions` row with empty content at the next version); `versions(db, path) -> Result<Vec<MemoryVersion>>` (ascending version).
  - `put` runs in one transaction: read current version (`0` if absent) → `version+1`; upsert `memory_files`; insert `memory_versions`.
- `notes`: `NoteMeta { name, updated_at: i64 }`; `valid_name(name) -> bool` (`[A-Za-z0-9._-]+\.md`, no `/`, not starting with `.`); `list(db) -> Result<Vec<NoteMeta>>`; `get(db, name) -> Result<Option<String>>`; `put(db, name, content, now) -> Result<bool>` — `false` if identical content (unchanged), `true` if inserted/updated.
- `reminders`: `SentReminder { id: i64, commitment, note, sent_at: i64 }`; `record(db, commitment: &str, note: &str, now) -> Result<i64>`; `list(db, limit: u32) -> Result<Vec<SentReminder>>` (newest first).
- `meta`: `get(db, key) -> Result<Option<String>>`; `set(db, key, value) -> Result<()>` (upsert).

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/store_memory.rs`
  - `put_versions_each_write`: put `notes.md` v1 → version 1, `memory_versions` len 1; put again → version 2, len 2, contents differ.
  - `delete_records_empty_version`: put then delete → returns true, `get` is None, versions last version has content `""`; delete missing → false.
  - `valid_path_rules`: `notes.md`, `tasks/pricing.md`, `a/b/c.md` valid; `""`, `../x.md`, `/abs.md`, `a/../b.md`, `a.txt`, `notes`, `a\b.md`, `>200 chars .md` invalid.
  - `put_rejects_invalid_path`: `put("../x.md", ..)` is Err mentioning "invalid memory path".
  - `notes_put_reports_changed`: first put true; identical put false; different put true; `valid_name("../x.md")` false.
  - `reminders_and_meta`: record two reminders → `list(10)` newest first; meta set/get roundtrip, overwrite works.
- [ ] **Step 2: Run to fail** — `cargo test --test store_memory`.
- [ ] **Step 3: Implement** the four store modules as specified; map rows with sqlx `FromRow`.
- [ ] **Step 4: Run to pass** — `cargo test --test store_memory` → 6 passed.
- [ ] **Step 5: Commit** — `git add src/store tests/store_memory.rs && git commit -m "add versioned memory, notes, reminders, and meta stores"`

---

### Task 6: Timers store, cron helper, scheduler firing

**Files:**
- Create: `src/store/timers.rs`, `src/runtime/mod.rs` (module decls only for now: `pub mod scheduler;`), `src/runtime/scheduler.rs`; add `pub mod runtime;` to lib.rs
- Test: `tests/timers.rs`

**Interfaces:**
- `keeper::store::timers`: `Timer { id, kind, action, prompt, session_id: Option<String>, fire_at: i64, cron: Option<String>, status, seeded: bool, created_by_run: Option<String>, created_at: i64, last_fired_at: Option<i64> }` (FromRow; `seeded` as INTEGER→bool works with sqlx sqlite).
  - `NewTimer { kind: String, action: String, prompt: String, session_id: Option<String>, fire_at: i64, cron: Option<String>, seeded: bool, created_by_run: Option<String> }`
  - `create(db, t: NewTimer, now) -> Result<Timer>` (uuid id, status `active`).
  - `list(db) -> Result<Vec<Timer>>` (ordered created_at); `cancel(db, id) -> Result<bool>` (only active → cancelled); `due(db, now) -> Result<Vec<Timer>>` (`status='active' AND fire_at <= now` ordered fire_at); `mark_fired(db, t: &Timer, now) -> Result<()>` — followup → `status='done'`; schedule → `fire_at = next_cron_after(cron, now)`, `last_fired_at = now`.
  - `next_cron_after(expr: &str, after: DateTime<Utc>) -> anyhow::Result<DateTime<Utc>>` using `croner::Cron::new(expr).parse()?` and `find_next_occurrence(&after, false)` (strictly after); invalid expr → Err.
- `keeper::runtime::scheduler::fire_due(db: &Db, bus: &EventBus, now: i64) -> anyhow::Result<usize>` — for each due timer in a transaction: enqueue event `NewEvent { source: "timer", kind: if action=="dream" {"dream"} else {"timer"}, session_id: timer.session_id.or(Some("main")), priority: if seeded {40} else {30}, payload: {"timer_id": id, "prompt": prompt}, dedupe_key: Some(format!("timer:{id}:{fire_at}")) }`, then `mark_fired`. Publish `event_enqueued` (`{"event_id","kind"}`) when a new event was inserted, and `timer_changed` (`{"timer_id","status":"fired"}`) after each fired timer. Returns count fired. Dedupe collision still marks fired.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/timers.rs` (helper: `let bus = EventBus::new(64);` passed to every `fire_due`)
  - `cron_next_occurrence`: `next_cron_after("*/30 * * * *", 09:10)` == 09:30; from exactly 09:30 → 10:00 (strictly after); invalid `"not a cron"` is Err.
  - `followup_fires_once_after_due`: manual clock at 09:00; create followup fire_at 09:10; `fire_due` at 09:05 → 0; advance to 09:10 → 1, one event kind `timer` payload prompt, priority 30, timer status `done`; fire again → 0, event count still 1; a subscriber received `event_enqueued` and `timer_changed`.
  - `schedule_refires_and_reschedules`: create schedule `*/30 * * * *` seeded action `dream` fire_at 09:00 → fire at 09:00 → event kind `dream` priority 40, timer still active, `fire_at == 09:30`, `last_fired_at == 09:00`.
  - `dedupe_prevents_double_event`: pre-enqueue event with dedupe `timer:<id>:<fire_at>` → `fire_due` still marks timer fired, event count for key is 1.
  - `cancel_stops_firing`: cancel then `fire_due` → 0, status `cancelled`.
- [ ] **Step 2: Run to fail** — `cargo test --test timers`.
- [ ] **Step 3: Implement** `store/timers.rs`, `runtime/scheduler.rs`, `runtime/mod.rs` (`pub mod scheduler;`).
- [ ] **Step 4: Run to pass** — `cargo test --test timers` → 5 passed.
- [ ] **Step 5: Commit** — `git add src/store/timers.rs src/store/mod.rs src/runtime src/lib.rs tests/timers.rs && git commit -m "add timers store, cron next-occurrence, and scheduler firing"`

---

### Task 7: Policy and budget queries

**Files:**
- Create: `src/policy.rs`; add `pub mod policy;` to lib.rs
- Test: `tests/policy.rs`

**Interfaces (`keeper::policy`):**
- `#[derive(Clone, Debug, Serialize, Deserialize)] pub struct Policy { #[serde(default)] pub tools: ToolRules, #[serde(default)] pub budgets: Budgets, #[serde(default)] pub egress: Egress }`
- `ToolRules { ask: Vec<String>, deny: Vec<String> }` (defaults empty); `Budgets { max_model_calls_per_hour: i64 /*60*/, max_steps_per_run: u32 /*12*/ }`; `Egress { allow_hosts: Vec<String> }` (default empty). Implement `Default` for each.
- `pub enum Decision { Allow, Ask, Deny(String) }`
- `Policy::load(data_dir: &Path) -> anyhow::Result<Policy>` — read `<data_dir>/policy.toml`; if missing return `Policy::default()`.
- `pub fn to_toml(&self) -> String` and `Policy::DEFAULT_TOML: &str` (constant containing the seeded toml from the spec: ask `["send_reminder"]`, deny `[]`, budgets 60 / 12, `allow_hosts = []`) — `seed` writes this file.
- `pub fn evaluate(&self, tool: &str) -> Decision` — deny list first → `Deny("tool denied by policy")`; then ask list → `Ask`; else `Allow`.
- `pub fn host_allowed(&self, host: &str, port: u16) -> bool` — entry without `:` compares host; entry with `:` compares `format!("{host}:{port}")`; empty list → false.
- `pub async fn model_calls_last_hour(db: &Db, now_ms: i64) -> anyhow::Result<i64>` — `SELECT COUNT(*) FROM steps WHERE kind='model' AND created_at >= ?` with `now_ms - 3_600_000`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/policy.rs`: `default_policy_values` (budgets 60/12, ask contains send_reminder); `evaluate_deny_beats_ask_and_default_allow`; `load_missing_file_is_default`; `load_reads_toml_and_roundtrips` (write `to_toml()` to temp dir → load → equal fields); `host_allowed_rules` (`example.com` allows example.com:443 and :80, not api.example.com; `example.com:8443` only that port; empty denies); `model_calls_last_hour_counts_recent_model_steps` (insert run + 3 steps: 2 model within hour, 1 model older, 1 tool recent → count 2).
- [ ] **Step 2: Run to fail** — `cargo test --test policy`.
- [ ] **Step 3: Implement** `src/policy.rs`.
- [ ] **Step 4: Run to pass** — `cargo test --test policy` → 6 passed.
- [ ] **Step 5: Commit** — `git add src/policy.rs src/lib.rs tests/policy.rs && git commit -m "add policy evaluation, egress allowlist, and budget queries"`

---

### Task 8: Tool registry and executor

**Files:**
- Create: `src/tools.rs`; add `pub mod tools;` to lib.rs
- Test: `tests/tools.rs`

**Interfaces (`keeper::tools`):**
- `pub struct ToolContext<'a> { pub db: &'a Db, pub clock: &'a Clock, pub run_id: &'a str, pub session_id: &'a str, pub policy: &'a Policy }`
- `pub struct ToolResult { pub content: String, pub is_error: bool }` with `ToolResult::ok(impl Into<String>)`, `ToolResult::err(impl Into<String>)` (content prefixed `"error: "` for err).
- `pub fn all_specs() -> Vec<ToolSpec>` — the 10 tools from the spec table with JSON-schema parameters and descriptions telling the model: when to use `schedule_followup`, that empty final reply means silence, that `send_reminder` may require approval. `pub fn memory_only_specs() -> Vec<ToolSpec>` — `write_memory`, `delete_memory`. `pub fn spec_for(name: &str) -> Option<ToolSpec>`.
- `pub async fn execute(ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult` — unknown tool → err "unknown tool: name"; args parsed via per-tool `#[derive(Deserialize)]` structs; parse/validation failure → err `invalid arguments for <tool>: <msg>`. Never panics.
- Tool behavior (exact):
  - `list_notes {}` → JSON array of `{name, updated_at}`.
  - `read_note {name}` → content, or err "note not found: name".
  - `list_memory {}` → JSON array of `{path, version, updated_at, bytes}`.
  - `read_memory {path}` → content or err "memory file not found: path".
  - `write_memory {path, content}` → `memory::put(db, path, content, Some(run_id), now)` → ok `"wrote <path> v<version>"`.
  - `delete_memory {path}` → `memory::delete`; absent → err "memory file not found: path"; else ok `"deleted <path>"`.
  - `schedule_followup {prompt, in_minutes}` (in_minutes integer ≥ 1) → timer kind `followup`, action `agent`, session `ctx.session_id`, `fire_at = now + in_minutes*60_000` → ok `"follow-up scheduled for <fire_at>"`.
  - `schedule_recurring {prompt, cron}` → validate via `next_cron_after(&cron, clock.now())` (Err → tool err), timer kind `schedule`, action `agent`, session `ctx.session_id`, fire_at = next → ok `"schedule created, next fire <fire_at>"`.
  - `send_reminder {commitment, note}` → `reminders::record` → ok `"reminder sent for commitment: <commitment>"`.
  - `fetch_url {url}` → parse with `reqwest::Url`; non-http(s) → err; `ctx.policy.host_allowed(host, port_or_https_default)` false → err `"egress denied for host: <host>"`; GET with 10 s timeout; non-2xx → err with status; body truncated to 8000 chars → ok body.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/tools.rs` (helper builds temp db, manual clock, default policy, ctx with run_id "r1", session "s1")
  - `specs_cover_ten_tools_and_memory_only_subset`: `all_specs` names sorted == the 10 names; `memory_only_specs` names == `delete_memory`, `write_memory`; `spec_for("send_reminder")` Some with `ask` not needed here.
  - `unknown_tool_and_bad_args_are_errors`: unknown → is_error & content contains "unknown tool"; `write_memory` with `{"path": 5}` → is_error & "invalid arguments".
  - `memory_and_notes_tools_roundtrip`: write_memory `tasks/x.md` → ok & `read_memory` returns content & version 1; `list_memory` includes it; `delete_memory` ok then `read_memory` err; notes seeded via `notes::put` then `list_notes` and `read_note`.
  - `schedule_tools_create_timers`: `schedule_followup {prompt:"check", in_minutes:15}` at manual t0 → timer fire_at = t0 + 900_000, kind followup, session s1, created_by_run r1; `in_minutes: 0` → err; `schedule_recurring {prompt:"p", cron:"*/5 * * * *"}` at 09:02 → fire_at 09:05; bad cron → err.
  - `send_reminder_records_row`: ok result, `reminders::list` has one matching commitment/note.
  - `fetch_url_denied_when_not_allowlisted`: ctx default policy → err contains "egress denied".
  - `fetch_url_allows_allowlisted_local_server`: axum server on `127.0.0.1:0` returning 10_000-char body; policy `allow_hosts = ["127.0.0.1:<port>"]` → ok, `content.len() <= 8000`; same policy with host without port matches too (`"127.0.0.1"`).
- [ ] **Step 2: Run to fail** — `cargo test --test tools`.
- [ ] **Step 3: Implement** `src/tools.rs` (arg structs + async execute match).
- [ ] **Step 4: Run to pass** — `cargo test --test tools` → 7 passed.
- [ ] **Step 5: Commit** — `git add src/tools.rs src/lib.rs tests/tools.rs && git commit -m "add tool registry with memory, notes, scheduling, reminder, and egress-checked fetch tools"`

---

### Task 9: Sessions/messages, runs/steps, approvals, outbox stores + dispatcher

**Files:**
- Create: `src/store/sessions.rs`, `src/store/runs.rs`, `src/store/approvals.rs`, `src/store/outbox.rs`, `src/runtime/dispatcher.rs`; extend `src/store/mod.rs`, `src/runtime/mod.rs` (`pub mod dispatcher;`)
- Test: `tests/store_runs.rs`

**Interfaces:**
- `sessions`: `Session { id, title, created_at: i64, last_active_at: i64, summary: Option<String>, pending_tool: Option<String> }`; `PendingTool { calls: Vec<ToolCall>, deferred_index: usize, approval_id: String }` (Serialize/Deserialize/Clone/Debug); `PendingTool::load(session) -> Result<Option<PendingTool>>`; functions `create(db, title: &str, now) -> Result<Session>`, `get(db, id)`, `list(db) -> Result<Vec<Session>>` (last_active desc), `touch(db, id, now)`, `set_summary(db, id, Option<&str>)`, `set_pending_tool(db, id, Option<&PendingTool>)`, `append_message(db, session_id, run_id: Option<&str>, msg: &ChatMessage, now) -> Result<()>` (role serialized from `msg.role`), `history(db, session_id, limit: i64) -> Result<Vec<ChatMessage>>` (last `limit` messages, returned oldest-first; JSON in `content` column deserialized to `ChatMessage`).
- `runs`: `Run { id, session_id, trigger, status, outcome: Option<String>, started_at: i64, ended_at: Option<i64>, model_calls: i64, steps_count: i64, error: Option<String> }`; `Step { id: i64, run_id, seq: i64, kind, name, input: Option<String>, output: Option<String>, outcome: Option<String>, duration_ms: i64, created_at: i64 }`; `NewStep { kind, name, input: Option<String>, output: Option<String>, outcome: Option<String>, duration_ms: i64 }`;
  - `create(db, session_id, trigger, now) -> Result<Run>` (uuid, status `running`);
  - `get(db, id)`, `list(db, limit: i64) -> Result<Vec<Run>>` (newest first);
  - `append_step(db, run_id, NewStep, now) -> Result<Step>` — inside a transaction `seq = COALESCE(MAX(seq)+1, 0)` for the run;
  - `steps(db, run_id) -> Result<Vec<Step>>` (seq asc);
  - `finish(db, id, status: &str, outcome: Option<&str>, error: Option<&str>, now) -> Result<()>` — sets status/outcome/error/ended_at and recomputes `steps_count` and `model_calls` from `steps`;
  - `model_step_count(db, run_id) -> Result<i64>` (`kind='model'` steps for run);
  - `interrupted(db) -> Result<Vec<Run>>` (`status='running'`).
- `approvals`: `Approval { id, session_id, run_id, tool, args: Value, status, decided_at: Option<i64>, created_at: i64 }` (map rows via a private row struct with `args: String`, parse to `Value` manually, same as events);
  - `create(db, session_id, run_id, tool: &str, args: &Value, now) -> Result<Approval>`;
  - `get(db, id) -> Result<Option<Approval>>`;
  - `pending(db) -> Result<Vec<Approval>>`; `pending_for_session(db, session_id) -> Result<Option<Approval>>` (oldest);
  - `decide(db, id, decision: &str, now) -> Result<Approval>` — `decision` ∈ `approved|denied`; single `UPDATE ... WHERE id=? AND status='pending'`; 0 rows → `anyhow::bail!("approval {id} is not pending")`.
- `outbox`: `OutboxItem { id: i64, run_id: Option<String>, session_id, body, status, created_at, delivered_at: Option<i64> }`;
  - `push(db, run_id: Option<&str>, session_id: &str, body: &str, now) -> Result<i64>` (status `pending`);
  - `pending(db, limit: i64) -> Result<Vec<OutboxItem>>` (oldest first);
  - `mark_delivered(db, id, now) -> Result<()>`; `list(db, limit: i64) -> Result<Vec<OutboxItem>>` (newest first).
- `runtime::dispatcher::dispatch_pending(db: &Db, bus: &EventBus, now: i64) -> Result<usize>` — mark up to 50 pending outbox rows delivered; publish one `outbox_delivered` event per row (`{"id", "session_id"}`).

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/store_runs.rs`
  - `session_roundtrip_and_pending_tool`: create/get/list/touch; set/load `PendingTool` roundtrip (calls with args JSON preserved); clearing works.
  - `history_returns_last_n_oldest_first`: append 5 messages → `history(3)` has last 3 in chronological order; roles/tool_calls deserialize intact.
  - `runs_and_steps`: create run → status running; append 3 steps → seq 0,1,2; two `model` + one `tool`; finish `done` outcome `messaged` → `ended_at` set, `steps_count==3`, `model_calls==2`; `interrupted` returns only running runs.
  - `approval_decide_once`: create pending; `pending_for_session` returns it; `decide("approved")` → status approved, `decided_at` set; second `decide("denied")` is Err "not pending"; `decide("maybe")` is Err.
  - `outbox_push_dispatch_list`: push 2 → `pending` oldest first; `dispatch_pending(&db, &bus, now)` → 2; `pending` empty; `list(10)` newest first with delivered_at set; subscriber got 2 `outbox_delivered` events.
- [ ] **Step 2: Run to fail** — `cargo test --test store_runs`.
- [ ] **Step 3: Implement** the five modules.
- [ ] **Step 4: Run to pass** — `cargo test --test store_runs` → 5 passed.
- [ ] **Step 5: Commit** — `git add src/store src/runtime src/lib.rs tests/store_runs.rs && git commit -m "add sessions, runs/steps, approvals, outbox stores and dispatcher"`

---

### Task 10: Agent context builder and runner (loop, policy, deferral, failures)

**Files:**
- Create: `src/agent/mod.rs`, `src/agent/context.rs`, `src/agent/runner.rs`; add `pub mod agent;` to lib.rs
- Test: `tests/runner.rs`

**Interfaces:**
- `agent::context`:
  - consts `HISTORY_LIMIT: i64 = 40`, `COMPACT_CHARS: usize = 24_000`, `COMPACT_KEEP: usize = 12`.
  - `pub fn system_prompt(now_ms: i64, memory_block: &str, summary: Option<&str>) -> String` — role/goal ("nothing the user has committed to slips"), rules: use tools, end run with empty reply for silence, non-empty final reply is sent to the user, keep memory files updated, use `schedule_followup` for later checks; current time rendered from `now_ms`; then `# Memory` + memory_block; then `# Conversation summary` if summary.
  - `pub async fn memory_block(db: &Db) -> anyhow::Result<String>` — concatenates `instructions.md`, `HEARTBEAT.md`, `notes.md`, `MEMORY.md` (skipping missing) as `## <path>\n<content>\n`.
  - `pub fn render_event(ev: &Event) -> Option<String>` — `message` → payload `text`; `timer` → `[timer] <payload.prompt>`; `note_changed` → `[note_changed] <payload.name> (use list_notes/read_note)`; `dream` → None (no user message); `approval_decision`/`resume` → None; anything else → `[<source>/<kind>] <payload json>`.
  - `pub async fn maybe_compact(db, provider: &dyn Provider, run_id: &str, session: &mut Session, history: &mut Vec<ChatMessage>, now) -> anyhow::Result<()>` — if total chars ≤ `COMPACT_CHARS` do nothing; else summarize all but the last `COMPACT_KEEP` messages (one `provider.complete` with no tools, system prompt "Summarize the conversation, preserving commitments, decisions and open loops."), append to existing `session.summary`, persist via `sessions::set_summary`, drop older messages from `history`, record a step `kind="model", name="compaction", outcome=Some("ok")` on `run_id` with `duration_ms`. On provider error: record step `outcome=Some("error")` and continue without compacting.
  - `pub fn request(system: String, messages: Vec<ChatMessage>, tools: Vec<ToolSpec>) -> CompletionRequest`.
- `agent::runner`:
  - `pub struct LoopDeps<'a> { pub db: &'a Db, pub clock: &'a Clock, pub provider: &'a dyn Provider, pub policy: &'a Policy, pub kill_path: &'a Path, pub bus: &'a EventBus }`
  - Publication from the runner (after each committed transaction; payloads small JSON, shape free-form unless stated): `run_started` `{run_id, session_id, trigger}`; `message` `{session_id, run_id}` after appending messages; `step` `{run_id}` after inserting steps; `approval_created` `{approval_id, session_id, tool}` when deferring; `outbox_pushed` `{session_id, run_id}`; `memory_changed` when any `write_memory`/`delete_memory` tool executed; `event_enqueued` when a `resume` event is enqueued (kill path); `run_finished` `{run_id, session_id, status, outcome}` at the very end of `run_batch` (all terminal branches).
  - `pub async fn run_batch(deps: &LoopDeps<'_>, batch: ClaimedBatch) -> anyhow::Result<Run>` — consumes a claimed batch end-to-end (including marking events done and dispatching nothing; dispatcher is separate). Run-level failures are recorded on the run (+ outbox notice) and returned as `Ok(run)`; `Err` only for infrastructure failures.
  - Trigger derivation: any event kind `dream` → trigger `dream`; else single event kind `approval_decision` or `resume` (or batch containing one) → trigger `resume`; else `event`.
  - Steps in `run_batch`:
    1. Create run, touch session, load session, memory block, history. If `session.pending_tool` is `Some` → resolve deferred prefix (below) and clear `pending_tool` before continuing. If trigger is not `resume`/`dream` and `session.pending_tool` is None → append trigger user messages from `render_event` (skip None) to `messages` table + history; for `dream` nothing appended. Call `maybe_compact`.
    2. Loop: kill check (`kill_path.exists()` before provider call and before executing tools), budget check (`policy::model_calls_last_hour(db, now) >= policy.budgets.max_model_calls_per_hour`), max-steps check (`runs::model_step_count(db, run_id) >= max_steps_per_run as i64`).
    3. Provider call: measure duration, record step `kind="model", name=provider.name(), input=json!({"messages": n}), output=json!({"text": text, "tool_calls": calls, "usage": {..}}), outcome="ok"`; on `Err(e)` → terminal failure `provider_error: e`.
    4. If no tool calls → append assistant message; end: non-empty `text` → `outbox::push` and outcome `messaged`; empty → outcome `quiet`; trigger `dream` → always `quiet`, never `outbox::push`.
    5. Tool calls present → policy pre-scan (`policy.evaluate(&c.name)`); first index with `Ask` → **defer**: in one transaction insert approval (`pending`, tool, args), append assistant message, record a single step `kind="tool", name=<gated tool>, input=args, outcome="deferred"`, set `session.pending_tool = PendingTool { calls, deferred_index: idx, approval_id }`, finish run `status="deferred", outcome=Some("deferred")`, mark events done. After commit publish `message`, `step`, `approval_created`, `run_finished`; return run. Nothing executes.
    6. No `Ask` → execute all calls in order (`Deny(reason)` → tool result `error: <reason>`, step outcome `denied`, no tool invocation; `Allow` → `tools::execute`, step outcome `ok` or `error`). Tool result messages are built with `ChatMessage::tool(call.id.clone(), call.name.clone(), content)` (both id and name). Then one transaction: append assistant message, append tool result messages, insert tool steps, update `session.last_active`; publish `message` and `step` after commit. (Counts recomputed at finish.)
    7. Deferred prefix resolution (top of `run_batch` when `pending_tool` set): load approval; if approval still `pending` or missing → mark run failed `approval not decided` (defensive); take calls `[0..=deferred_index]`: for index == deferred_index use decision (approved → execute, step ok/error; denied → tool result `error: denied by user`, step `denied`), for earlier indices policy should be allow → execute normally (if any became `Ask`/`Deny` now, handle as deny error result). Persist prefix results atomically (assistant message was already persisted at defer time — do not duplicate; only append tool result messages + steps) and clear `pending_tool`. Then re-run step 5–6 behaviour on the remaining suffix `calls[deferred_index+1..]`: if another `Ask` appears at relative index j → create a new approval + persist tool results for the suffix prefix + new `pending_tool { calls: suffix, deferred_index: j, approval_id }` + finish run deferred; else execute & persist suffix results. Then continue the loop (provider sees all tool results).
    8. Terminal failures: `max_steps` → finish `status="failed", error=Some("max_steps")`, events done, outbox push `"Run failed: max_steps"`, outcome `failed`. Budget → `status="aborted", error=Some("budget_exceeded")`, events done, outbox push notice, outcome `failed`. Kill → finish `status="aborted", error=Some("kill_switch")`, events done, enqueue `resume` event (`source="system"`, payload `{"reason":"kill_switch"}`, session same, priority 15), outcome `failed`. Provider error → `status="failed", error=Some("provider_error: …")`, events done, outbox notice, outcome `failed`.
    9. Dream trigger: `tools = tools::memory_only_specs()`; system prompt from `agent::context::system_prompt` replaced by: memory curation prompt + all memory files + activity digest since previous dream run (previous = last run with `trigger='dream'` and `status IN ('done','quiet…)` i.e. latest `trigger='dream'` started_at, else 0): up to 50 runs, 50 outbox bodies, 50 approvals, 10 user messages rendered as text. Never calls `outbox::push`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/runner.rs` — helper `setup()` returns (tempdir Db, manual Clock at 2026-01-01 09:00, `LoopDeps` inputs: policy default, kill path in tempdir, `EventBus::new(1024)`), a `run(mock, events)` helper that enqueues events, calls `events::claim_batch`, then `run_batch` and returns run + db. Subscribe to the bus before runs where events are asserted.
  - `human_message_produces_outbox_message`: message "hello" + mock text "Hi there" → run done/messaged, outbox 1 row body "Hi there" (status pending), events status done, steps: 1 model.
  - `empty_final_reply_is_quiet`: mock `silent()` → run done/quiet, outbox count 0.
  - `tool_flow_and_denied_tool`: mock `[tool_calls([ToolCall::new("list_notes", json!({}))]), text("done")]` with a seeded note → first step tool outcome ok, tool message content contains note name, second model step, final outbox "done"; then policy `deny=["list_notes"]` variant → tool step outcome denied, tool result message content starts "error: tool denied by policy", run still completes with outbox "done".
  - `unknown_tool_from_model_continues`: call `nope` → tool step outcome error, tool result contains "unknown tool", next mock text → run done.
  - `max_steps_fails_with_notice`: mock 2× `tool_calls([list_notes])`, policy `max_steps_per_run=1` → run failed error `max_steps`, outbox notice contains "Run failed", events done.
  - `budget_exceeded_aborts_with_notice`: pre-insert 1 recent model step (any run) + policy `max_model_calls_per_hour=1` → run aborted `budget_exceeded`, outbox notice, provider not called (`requests().is_empty()`).
  - `provider_error_fails_with_notice`: mock `[ScriptedItem::Error("boom".into())]` → run failed error contains "provider_error", outbox notice contains "boom".
  - `kill_switch_mid_run_aborts_and_enqueues_resume`: kill path exists → run aborted `kill_switch`, a pending `resume` event exists (priority 15) for the session, events done; provider not called (`requests().is_empty()`). (The before-each-step kill check uses the same helper; this test pins the pre-call check.)
  - `ask_defers_batch_without_executing_prefix`: mock `[tool_calls([ToolCall::new("list_memory", json!({})), ToolCall::new("send_reminder", json!({"commitment":"c","note":"n"}))]), text("final after approval")]` → run status `deferred`, outcome `deferred`, approval pending for `send_reminder`, `sent_reminders` empty, `session.pending_tool` Some with `deferred_index==1`, steps contain exactly one `deferred` step, model called once, assistant message persisted, events done.
  - `approve_executes_prefix_and_gated_tool_once`: continue previous state; decide approval `approved`; enqueue `approval_decision` event with `{approval_id, decision}`; claim + run → resumed run done; `sent_reminders` has 1 row; outbox "final after approval"; messages contain tool results for both call ids in order; `pending_tool` None; model calls: second run only.
  - `deny_returns_denied_tool_result`: same but `denied` → `sent_reminders` empty, tool result contains "denied by user", outbox final message, one step outcome `denied`.
  - `second_ask_after_resume_defers_again`: batch with two `send_reminder` calls; approve first → resumed run defers at second (new pending approval, `deferred_index==0` for suffix, prefix results persisted), approve second → completes; reminders count 2.
  - `later_event_for_same_session_waits_for_next_run`: claim batch, then enqueue another message for the same session → the new event stays `pending` (and is not claimable while a run for that session is `running`); after the first run finishes, `claim_batch` returns it as the next batch.
  - `runner_publishes_lifecycle_events_and_names_tool_messages`: with a subscriber attached, run `[tool_calls([list_notes]), text("done")]` → received kinds include `run_started`, `step` (≥3: model, tool, model), `run_finished` with `status=="done"`, `outcome=="messaged"`; the stored tool message (via `sessions::history`) has `tool_call_id == call.id`, `tool_name == Some("list_notes")`; `memory_changed` is published after a `write_memory` tool call.
- [ ] **Step 2: Run to fail** — `cargo test --test runner`.
- [ ] **Step 3: Implement** `src/agent/mod.rs` (`pub mod context; pub mod runner;`), `src/agent/context.rs`, `src/agent/runner.rs`. Keep the loop readable; private helpers `defer(...)`, `terminal_failure(...)`, `abort_with_resume(...)`, `execute_calls(...)`.
- [ ] **Step 4: Run to pass** — `cargo test --test runner` → 11 passed.
- [ ] **Step 5: Commit** — `git add src/agent src/lib.rs tests/runner.rs && git commit -m "add agent context builder and runner with policy, deferred approvals, and failure handling"`

---

### Task 11: Runtime assembly, worker, recovery, kill switch integration

**Files:**
- Modify: `src/runtime/mod.rs`; create `src/runtime/worker.rs`; extend `src/runtime/mod.rs` module decls (`pub mod worker;`)
- Test: `tests/runtime.rs`

**Interfaces:**
- `keeper::runtime`:
  - `pub struct AppState { pub db: Db, pub clock: Clock, pub provider: Arc<dyn Provider>, pub policy: Arc<Policy>, pub config: Arc<Config>, pub bus: EventBus }`
  - `pub struct Runtime { pub state: Arc<AppState>, handles: Vec<tokio::task::JoinHandle<()>> }` (`runtime.state.bus` is the canonical EventBus accessor)
  - `Runtime::start(config: Config) -> anyhow::Result<Runtime>` — connect `<data_dir>/keeper.db`, migrate, `seed::seed` if `config.seed` (create `src/seed.rs` in this task as a minimal `pub async fn seed(_db:&Db, _clock:&Clock, _data_dir:&Path) -> anyhow::Result<bool> { Ok(false) }`; Task 13 replaces it), provider from config (`Mock` → `MockProvider::heuristic()` as `Arc<dyn Provider>`, `Fireworks`/`OpenAi` → `RigProvider::openai_compatible(&config.base_url, &config.api_key, &config.model, config.provider.name())`), policy load, `recover(&state)`, spawn worker/scheduler/dispatcher loops (each `tokio::spawn` loop sleeping `config.tick_ms` and calling the tick; errors logged with `tracing::warn!`).
  - `pub async fn recover(state: &AppState) -> anyhow::Result<usize>` — for each `runs::interrupted`: finish run `status="interrupted", outcome=Some("failed"), error=Some("recovered")`; mark that session's `claimed` events done (consumed by the interrupted run — match `status='claimed' AND session_id = run.session_id`, since `claim_batch` does not set `run_id`); enqueue `resume` event (`source="system"`, kind `resume`, session, priority 15, payload `{"reason":"recovered"}`, dedupe_key `resume:<run_id>`); return count.
  - `keeper::runtime::worker::worker_tick(state: &AppState) -> anyhow::Result<bool>` — if `kill_path(&state.config).exists()` return Ok(false); `claim_batch(db, now)`; `Some(batch)` → build `LoopDeps` (kill path = `kill_path(&state.config)`, bus = `&state.bus`), `run_batch`; on `Err(e)` → log + `events::release_retry_or_fail`; return Ok(true); `None` → Ok(false).
  - `pub fn kill_path(config: &Config) -> PathBuf` and `pub fn kill_switch_enabled(config: &Config) -> bool`.
  - The spawn loop for the scheduler calls `scheduler::fire_due(&state.db, &state.bus, now)`; the dispatcher loop calls `dispatcher::dispatch_pending(&state.db, &state.bus, now)`.
  - `Runtime::shutdown(self)` aborts handles.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/runtime.rs` — helper `start_test_runtime(provider, data_dir)` builds `Config::for_data_dir` with `tick_ms = 10`, manual-or-scaled clock? `Runtime::start` takes clock_start/clock_scale from config only; for manual control build `Runtime` with an injected clock: add `Config` field? Simpler: tests drive `worker_tick`/`scheduler::fire_due`/`dispatch_pending` directly against an `AppState` built from a manual clock, and one test runs `Runtime::start` with `clock_scale: 0.0` and `tick_ms: 10` to verify background tasks wire up. Provide test helper `fn test_state(provider: Arc<dyn Provider>, dir: &Path, clock: Clock) -> Arc<AppState>` and `fn manual_runtime(provider, dir) -> (Arc<AppState>, Clock)`.
  - `worker_tick_runs_batch_and_stops_when_idle`: enqueue human message → `worker_tick` true → outbox row pending → `dispatch_pending(&db, &state.bus, now)` marks delivered; second `worker_tick` false. Subscriber receives `run_started`/`run_finished`/`outbox_delivered`.
  - `worker_respects_kill_and_resumes_after_unkill`: create `dir/KILL`; enqueue message → `worker_tick` false, event still pending; remove KILL → `worker_tick` true, run done. (Worker reads kill via `kill_path`; `worker_tick` takes state built manually with config data_dir=dir.)
  - `recover_creates_resume_event_and_next_tick_finishes`: pre-create session main, run `status='running'` (via `runs::create`), an event claimed by it (`status='claimed'`, run_id set), and one persisted assistant+tool history? Simplest: claim a message event + run row exists with that id and `run_id` on event; call `recover(state)` → run status `interrupted`, event `done`, one pending `resume` event; then `worker_tick` with scripted mock `text("recovered reply")` → resumed run done + outbox "recovered reply", exactly one outbox row.
  - `runtime_start_spawns_tasks_that_dispatch`: `Runtime::start(Config{ clock_scale: 0.0, tick_ms: 10, ... })`, seed an event directly on `runtime.state.db`, poll up to 2 s for outbox `status='delivered'` (heuristic mock replies) → then shutdown; a subscriber on `runtime.state.bus` sees `outbox_delivered`.
  - `release_helper_requeues_pending`: claim an event (attempts 1), call `events::release_retry_or_fail(&[id], ..)` → status `pending`, attempts stays 1, claimable again. (In `worker_tick`, an `Err` from `run_batch` logs and calls `release_retry_or_fail`.)
- [ ] **Step 2: Run to fail** — `cargo test --test runtime`.
- [ ] **Step 3: Implement** `src/runtime/mod.rs`, `worker.rs`, dispatcher/scheduler already present; `src/seed.rs` minimal stub; add `pub mod seed;`.
- [ ] **Step 4: Run to pass** — `cargo test --test runtime` → 5 passed (adjust `Runtime::start` seeding expectations if needed after Task 13).
- [ ] **Step 5: Commit** — `git add src/runtime src/seed.rs src/lib.rs tests/runtime.rs && git commit -m "add runtime assembly, worker ticks, and crash recovery"`

---

### Task 12: Dream runs

**Files:**
- Create: `src/agent/dream.rs`; modify `src/agent/mod.rs`, `src/agent/runner.rs`
- Test: `tests/dream.rs`

**Interfaces:**
- `keeper::agent::dream::dream_prompt(db: &Db, now_ms: i64) -> anyhow::Result<String>` — returns curation instructions ("Review the agent's memory and recent activity. Merge duplicates, delete stale entries, record recurring feedback. Use write_memory/delete_memory only. Reply with an empty message when done.") + all memory files (`## path\ncontent`) + `# Activity since last dream` digest: previous dream run = latest run with `trigger='dream'` (`started_at`, else 0). Digest sections: runs (up to 50, `trigger status/outcome error`), outbox (up to 50 bodies, newest first), approvals (up to 50 `tool status`), last 10 user messages (up to 10, newest first). Empty sections marked `(none)`.
- Runner changes: when trigger == `dream`: `tools = tools::memory_only_specs()`, `system = dream_prompt(db, now)?`, skip trigger user message, never call `outbox::push`, finalize outcome `quiet`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/dream.rs`
  - `dream_uses_only_memory_tools_and_writes_no_outbox`: seed memory `notes.md` ("dup line\nunique line"), enqueue event kind `dream` payload `{"prompt":"consolidate"}` session main, scripted mock `[tool_calls([write_memory {"path":"notes.md","content":"merged"}]), silent()]` → after run: run trigger `dream`, status `done`, outcome `quiet`; `provider.requests()[0].tools` names == `["delete_memory","write_memory"]`; memory `notes.md` content "merged", version 2, `updated_by_run == run.id`; outbox count 0.
  - `dream_digest_includes_recent_activity`: insert an outbox row "earlier message", an approval row, a previous run with outcome `messaged`; provider scripted `[silent()]`; run dream → `requests()[0].system` contains "earlier message", the approval's tool name, and `"messaged"`.
  - `dream_rejects_non_memory_tool`: mock `[tool_calls([ToolCall::new("list_notes", json!({}))]), silent()]` → tool step outcome error "unknown tool: list_notes"; run completes quiet; notes untouched.
  - `second_dream_digest_starts_after_previous_dream`: run a dream at t0, advance 1h, insert outbox row at t0+30m and another after; second dream prompt contains the newer one and not the older outbox body. (Assert via requests index 1 on a fresh provider or `requests()[..]`.)
- [ ] **Step 2: Run to fail** — `cargo test --test dream`.
- [ ] **Step 3: Implement** `dream.rs` + runner branch.
- [ ] **Step 4: Run to pass** — `cargo test --test dream` → 4 passed.
- [ ] **Step 5: Commit** — `git add src/agent tests/dream.rs && git commit -m "add dreaming runs with memory-only tools and activity digest"`

---

### Task 13: Seeding

**Files:**
- Modify: `src/seed.rs` (replace stub)
- Test: `tests/seed.rs`

**Interfaces:**
- `pub async fn seed(db: &Db, clock: &Clock, data_dir: &Path) -> anyhow::Result<bool>` — returns `true` when it seeded. If `meta::get(db, "seeded") == Some("1")` → `false`. Otherwise in order:
  1. Write `<data_dir>/policy.toml` with `Policy::DEFAULT_TOML` if missing.
  2. Session `main` (`sessions::create` uses uuid — seed explicitly with id `"main"` via `INSERT`/store helper `sessions::create_with_id(db, id, title, now)`; add that helper in `sessions.rs`): title `"Keeper"`.
  3. Memory via `memory::put(db, .., None, now)`:
     - `instructions.md` — "You are Keeper, an always-on assistant whose goal is: nothing the user has committed to slips. You wake on events, timers and heartbeats. Only message the user when something genuinely needs their attention; otherwise end your run with an empty reply. Keep memory files (notes.md, tasks/*.md, MEMORY.md) up to date as you learn commitments. Use schedule_followup when you should check on something later." + "An external reminder (send_reminder) may need the user's approval."
     - `HEARTBEAT.md` — "1. Review workspace notes for new commitments.\n2. Update tasks/*.md progress.\n3. If a commitment is at risk and needs a human nudge, say so briefly; otherwise stay silent."
     - `notes.md` — "# Notes about the user\n\n(preferences and corrections the agent learns)\n"
     - `MEMORY.md` — "# Memory index\n\n- notes.md — what I've learned about the user\n- tasks/ — one file per open commitment (progress and next check)\n"
  4. Notes: `call-with-sam.md` ("I told Sam I'd send the pricing draft by Friday."), `vendor-renewal.md` ("Vendor contract renews in three weeks; decide whether to renew and tell Priya."), `weekly-review.md` ("Every Friday I review open loops and send the team a short summary.").
  5. Timers (`timers::create`): heartbeat `kind="schedule", action="agent", cron=Some("*/30 * * * *"), fire_at=next_cron_after("*/30 * * * *", now), session_id=Some("main"), seeded=true, prompt="Heartbeat: follow HEARTBEAT.md to review commitments. Stay silent unless something needs the user."`; dream `kind="schedule", action="dream", cron=Some("0 3 * * *"), fire_at=next_cron_after("0 3 * * *", now), seeded=true, prompt="Nightly memory consolidation"`.
  6. Initial event: `enqueue(NewEvent{ source:"seed", kind:"note_changed", session_id:Some("main"), priority:50, payload: json!({"name":"*"}), dedupe_key: Some("seed:initial") })`.
  7. `meta::set(db, "seeded", "1")`. Return `true`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/seed.rs`
  - `seed_populates_everything_once`: temp dir, db, manual clock → seed true; session `main` exists; memory has 4 files; notes 3; timers 2 (heartbeat 40-priority seeded, dream); 1 pending event kind `note_changed`; `policy.toml` written; second seed call → false and counts unchanged.
  - `seed_does_not_overwrite_policy_file`: pre-write a custom policy.toml → seed → file unchanged.
  - `seed_fires_heartbeat_and_dream_events`: after seed, `scheduler::fire_due` at next cron slot produces timer event (priority 40, session main) and dream event.
- [ ] **Step 2: Run to fail** — `cargo test --test seed`.
- [ ] **Step 3: Implement** `src/seed.rs` (+ `sessions::create_with_id`).
- [ ] **Step 4: Run to pass** — `cargo test --test seed` → 3 passed. Also `cargo test` full suite green.
- [ ] **Step 5: Commit** — `git add src/seed.rs src/store/sessions.rs tests/seed.rs && git commit -m "seed main session, memory, notes, schedules, policy, and initial event"`

---

### Task 14: HTTP API

**Files:**
- Create: `src/api/mod.rs`, `src/api/handlers.rs`; add `pub mod api;` to lib.rs
- Test: `tests/api.rs`

**Interfaces:**
- `pub fn router(state: Arc<AppState>) -> axum::Router` — routes below under `/api`, plus `CorsLayer`: `allow_origin(state.config.ui_origin.parse::<HeaderValue>()?)`, `allow_methods(Any)`, `allow_headers(Any)`.
- `pub struct ApiError(anyhow::Error)` with `IntoResponse` → 500 `{"error": "..."}`; helper returns specific statuses: 404 for `not_found`, 400 for validation (`invalid`, `bad_request`), 409 for `not pending` (map by message prefix; keep simple and documented in handlers).
- Endpoints and JSON shapes exactly per spec "HTTP API":
  - `GET /api/health` → `{ "ok": true, "now": <ms> }`
  - `GET /api/sessions` → `[{session fields…}]`; `POST /api/sessions {"title"?: string}` → session; `GET /api/sessions/:id` → `{session, messages: [ChatMessage…], pending_approval: Approval|null, active_run: Run|null}` (404 if missing; messages = full history ascending)
  - `POST /api/sessions/:id/messages {"text": string}` → `{event_id}` (empty text → 400; event source `human`, kind `message`, priority 10, payload `{text}`)
  - `GET /api/approvals?status=pending` → `[Approval…]` (no param = all, newest first)
  - `POST /api/approvals/:id {"decision":"approved"|"denied"}` → `{ok:true, approval}` (decide via store; on success enqueue `approval_decision` event: source `human`, kind `approval_decision`, session = approval.session_id, priority 20, payload `{approval_id, decision}`; not pending → 409, missing → 404)
  - `GET /api/outbox?limit=50` → delivered rows newest first (accept `status=delivered|pending|all`, default delivered)
  - `GET /api/runs?limit=50` → runs newest first; `GET /api/runs/:id` → `{run, steps}` (404)
  - `GET /api/timers` → timers; `POST /api/timers {prompt, cron?, in_minutes?, action?, session_id?}` → created timer (rules: `cron` → schedule with action default `agent`, fire_at `next_cron_after`; else `in_minutes` ≥1 → followup action `agent`; neither/both/invalid → 400); `DELETE /api/timers/:id` → `{cancelled: bool}`
  - `GET /api/memory` → metas; `GET /api/memory/file?path=` → MemoryFile (404/400); `PUT /api/memory/file {path, content}` → MemoryFile (invalid path 400); `GET /api/memory/versions?path=` → versions; `GET /api/memory/versions/:version?path=` → single version (404)
  - `GET /api/notes` → metas; `GET /api/notes/:name` → `{name, content}`; `PUT /api/notes/:name {content}` → `{changed: bool}` — when changed enqueue `note_changed` event (source `webhook`, priority 50, session `main` (create if absent), payload `{name}`); invalid name → 400
  - `GET /api/events?status=&limit=100` → events newest first; `POST /api/events {source?, kind, session_id?, priority?, payload, dedupe_key?}` → `{event_id, deduped: bool}` (defaults source `webhook`, priority `priority_for(kind)`; session default None; missing payload → 400)
  - `GET /api/reminders?limit=50` → reminders newest first
  - `GET /api/control` → `{kill_switch, clock: {now_ms, scale}, policy, provider, budgets: {model_calls_last_hour}}`
  - `POST /api/control/kill {enabled}` → `{kill_switch}` (create/remove `<data_dir>/KILL`)
  - `POST /api/control/clock {scale?, advance_ms?}` → `{now_ms, scale}` (apply `set_scale` / `advance(Duration::milliseconds)`)
  - `GET /api/metrics` → `{runs_total, runs_messaged, runs_quiet, runs_deferred, runs_failed, runs_aborted, messages_delivered, approvals_pending, approvals_decided, events_pending, events_failed, timers_active}` (SQL counts)
  - `GET /api/stream` → SSE: subscribe `state.bus`; stream starts with `StreamEvent { seq: 0, kind: "resync", payload: null }`, then maps each broadcast message to `axum::response::sse::Event::default().id(seq.to_string()).event(kind).data(payload_json)`; `RecvError::Lagged(_)` → a `resync` event then keep reading; `Closed` → end stream; `Sse::new(stream).keep_alive(KeepAlive::default())`; headers `Cache-Control: no-cache`, `X-Accel-Buffering: no`. Implementation: `let rx = state.bus.subscribe();` + `BroadcastStream::new(rx)` + `StreamExt` / `futures_util::stream::once` for the initial resync (`tokio_stream` sync feature + `futures-util`).
  - Mutating handlers publish on `state.bus` **after** the DB write succeeds: session create → `session_created {session_id}`; message post → `event_enqueued {event_id, kind: "message", session_id}`; approval decide → `approval_decided {approval_id, decision}`; memory PUT → `memory_changed {path}`; note PUT changed → `note_changed {name}`; timer create/cancel → `timer_changed {timer_id}`; events POST (inserted only) → `event_enqueued {event_id, kind}`; kill/clock → `control_changed {}`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/api.rs` — helper spawns `api::router(state)` on `127.0.0.1:0` with `tokio::spawn(axum::serve(listener, app))`, state built manually with manual clock + heuristic mock + `EventBus::new(1024)` + db with session main seeded lightly; `base()` url + reqwest client.
  - `health_and_control`: GET health ok/now; GET control → kill false, scale 0, provider `mock-heuristic`; POST control/clock `{"advance_ms": 60000}` → now increased; POST control/kill true → file exists and control.kill_switch true; false → gone.
  - `message_runs_through_worker_to_outbox_and_approvals`: POST session message "hello" → event row pending; `worker_tick` → outbox/messages reflect run (use `GET /api/sessions/:id` shows assistant msg via direct runs); then with "please remind me" message → tick → `GET /api/sessions/:id` `pending_approval.tool == "send_reminder"`; `GET /api/approvals?status=pending` len 1; POST approve → tick → `GET /api/reminders` len 1 and session pending_approval null; POST approve again → 409.
  - `sessions_and_runs_endpoints`: POST sessions creates; GET list; GET session detail 404 for missing; GET runs list & detail with steps after a run (404 missing).
  - `memory_endpoints_versioned`: PUT file → v1; PUT again → v2; GET file content; GET versions len 2; GET version 1 content old; PUT `../x.md` → 400; GET missing → 404.
  - `notes_put_emits_event_only_when_changed`: PUT note "new" → `{changed:true}`, pending note_changed event exists; PUT same content → `{changed:false}`, event count unchanged; GET notes lists it; invalid name `../x` → 400/404 (route normalization: use encoded `%2E%2E`; assert not 200).
  - `events_endpoint_and_dedupe`: POST events `{kind:"webhook", payload:{"a":1}, dedupe_key:"k"}` → `{event_id, deduped:false}`; again → `deduped:true` (event_id maybe null); GET events?status=pending contains it; missing payload → 400.
  - `timers_endpoints`: POST cron → created with fire_at > now; POST in_minutes → followup; POST both → 400; bad cron → 400; GET list; DELETE → cancelled true; DELETE again → false.
  - `metrics_reflect_counts`: after a messaged run assert runs_total ≥1, runs_messaged ≥1, messages_delivered ≥1 after `dispatch_pending(&db, &state.bus, now)`.
  - `cors_preflight`: OPTIONS `/api/sessions` with Origin `http://localhost:3000` + `Access-Control-Request-Method: GET` → header `access-control-allow-origin` equals ui_origin.
  - `sse_streams_resync_then_events`: open `GET /api/stream` with `reqwest::Client::new().get(url).send().await` and read `bytes_stream()` in a task/timeout; first SSE frame has `event: resync`; then `POST /api/sessions/main/messages {"text":"hello"}` → within 2 s a frame `event: event_enqueued` arrives with `data` containing `"kind":"message"`; `POST /api/control/kill {"enabled":true}` → a `control_changed` frame arrives. Drop the stream, open a second one → still gets `resync` (disconnect does not break the bus); writes still succeed with zero subscribers.
- [ ] **Step 2: Run to fail** — `cargo test --test api`.
- [ ] **Step 3: Implement** `src/api/mod.rs` + `src/api/handlers.rs`. Use `State<Arc<AppState>>` extractor, `Json<T>` bodies; serde structs in handlers with `#[derive(Deserialize)]`. SSE handler in `handlers.rs`, route in `mod.rs` (the CORS layer allows GET on the stream).
- [ ] **Step 4: Run to pass** — `cargo test --test api` → 9 passed.
- [ ] **Step 5: Commit** — `git add src/api src/lib.rs tests/api.rs && git commit -m "add REST api with sse stream for sessions, approvals, runs, memory, notes, events, timers, control, metrics"`

---

### Task 15: CLI binary (`keeper serve`)

**Files:**
- Modify: `src/main.rs`, `src/config.rs`
- Test: `tests/config.rs`

**Interfaces:**
- `src/config.rs` additions: `resolve_provider` (already implemented in Task 1) + `ResolvedProvider { kind, base_url, api_key, model }`.
- `src/main.rs`: clap derive — `#[derive(Parser)] struct Cli { #[command(subcommand)] cmd: Cmd }`; `#[derive(Subcommand)] enum Cmd { Serve(ServeArgs) }`; `ServeArgs { #[arg(long, default_value="./data")] data_dir: PathBuf, #[arg(long, default_value="127.0.0.1:8787")] addr: SocketAddr, #[arg(long, default_value="http://localhost:3000")] ui_origin: String, #[arg(long, default_value_t=1.0)] clock_scale: f64, #[arg(long)] provider: Option<String>, #[arg(long, env="KEEPER_MODEL")] model: Option<String>, #[arg(long, env="KEEPER_BASE_URL")] base_url: Option<String>, #[arg(long, env="FIREWORKS_API_KEY", default_value="")] fireworks_api_key: String, #[arg(long, env="OPENAI_API_KEY", default_value="")] openai_api_key: String, #[arg(long, default_value_t=true, action=clap::ArgAction::Set)] seed: bool }`.
  `main`: `tracing_subscriber` with env filter (`RUST_LOG` default `info`); `Config::for_data_dir` + `resolve_provider(args.provider.as_deref(), &args.fireworks_api_key, &args.openai_api_key, args.base_url.as_deref(), args.model.as_deref())` (exit with clear message on Err) → set `config.provider/base_url/api_key/model`; `Runtime::start(config)`; `TcpListener::bind(addr)`; log provider + model + API/UI URLs; `axum::serve(listener, api::router(runtime.state.clone()))` with graceful shutdown on ctrl_c; return errors via `anyhow`.

**Steps:**

- [ ] **Step 1: Write failing tests** `tests/config.rs`: `resolve_provider_rules` — auto with only fireworks key → `Fireworks`, base_url `https://api.fireworks.ai/inference/v1`, model `accounts/fireworks/models/deepseek-v4p1-flash-1214`; auto with only openai key → `OpenAi`, base_url `https://api.openai.com/v1`, model `gpt-4o-mini`; auto with both → `Fireworks`; auto with none → `Mock`; explicit `mock` → Mock; explicit `fireworks` with empty key → Err mentioning `FIREWORKS_API_KEY`; explicit `openai` with empty key → Err; explicit `fireworks` + custom model/base_url override → overrides applied; unknown provider → Err. And a binary smoke: in `#[test]` run `std::process::Command::new(env!("CARGO_BIN_EXE_keeper")).args(["serve","--help"])` → success, stdout contains `--clock-scale`, `--data-dir`, `--provider`.
- [ ] **Step 2: Run to fail** — `cargo test --test config`.
- [ ] **Step 3: Implement** `main.rs` CLI as specified.
- [ ] **Step 4: Verify** — `cargo test --test config` passes; manual: `cargo run -- serve --data-dir /tmp/keeper-dev --provider mock --clock-scale 60 &`, `curl -s localhost:8787/api/health`, `curl -s localhost:8787/api/control`, kill it; if `FIREWORKS_API_KEY` is present in the environment, also verify `cargo run -- serve --data-dir /tmp/keeper-fw --provider fireworks` logs provider `fireworks` and model `accounts/fireworks/models/deepseek-v4p1-flash-1214` (do not commit any key; do not print it). Remove temp dirs.
- [ ] **Step 5: Commit** — `git add src/main.rs src/config.rs tests/config.rs && git commit -m "add keeper serve CLI with fireworks/openai/mock provider resolution"`

---

### Task 16: Next.js UI scaffold, API client, SSE live layer, layout

**Files:**
- Create: `ui/` via `npx create-next-app@latest ui --yes --typescript --tailwind --eslint --app --no-src-dir --import-alias "@/*" --use-npm` (accept Next 16; remove boilerplate `public/*.svg` usage in `app/page.tsx` later in Task 17)
- Create: `ui/lib/types.ts`, `ui/lib/api.ts`, `ui/lib/live.tsx`, `ui/lib/useResource.ts`, `ui/components/Time.tsx`, `ui/components/Badge.tsx`, `ui/components/Json.tsx`, `ui/components/PageHeader.tsx`, `ui/components/ClockChip.tsx`
- Modify: `ui/app/layout.tsx` (nav), `ui/.env.local.example` (`NEXT_PUBLIC_API_BASE=http://localhost:8787`)

**Interfaces:**
- `ui/lib/types.ts` — TS interfaces mirroring API DTOs: `Session`, `ChatMessage {role:"user"|"assistant"|"tool", content:string, tool_calls?: {id,name,args}[] , tool_call_id?:string, tool_name?:string}`, `Approval`, `Run`, `Step`, `OutboxItem`, `Timer`, `MemoryMeta`, `MemoryFile`, `MemoryVersion`, `NoteMeta`, `EventRow`, `Reminder`, `ControlState`, `Metrics`, `PendingTool`, `SessionDetail`.
- `ui/lib/api.ts` — `const API_BASE = process.env.NEXT_PUBLIC_API_BASE ?? "http://localhost:8787"` (exported as `API_BASE`); `async function api<T>(path: string, init?: RequestInit): Promise<T>` (throws Error with server `error` text on non-2xx); exported helpers: `getSessions, createSession, getSession, postMessage, getApprovals, decideApproval, getOutbox, getRuns, getRun, getTimers, createTimer, cancelTimer, getMemory, getMemoryFile, putMemoryFile, getMemoryVersions, getMemoryVersion, getNotes, getNote, putNote, getEvents, postEvent, getReminders, getControl, setKill, setClock, getMetrics`.
- `ui/lib/live.tsx` — `"use client"`; `LiveProvider({children})`: opens **one** `EventSource(API_BASE + "/api/stream")`, tracks `status: "connecting"|"live"|"reconnecting"`, keeps a `Set<(ev: {seq:number, kind:string, payload:any}) => void>` of listeners, on `open` sets live, on `error` sets reconnecting (EventSource auto-reconnects), on any message parses JSON and calls listeners (unknown/`resync` events included); exposes `useLive(kinds: string[] | "*", handler: (ev) => void)` and `useLiveStatus()`. One shared EventSource for the whole app — never one per component.
- `ui/lib/useResource.ts` — `useResource<T>(fetcher: () => Promise<T>, kinds: string[] | "*", deps: unknown[] = []): { data: T | null; error: string | null; loading: boolean; refresh: () => void }` — fetches when `deps` change or `refresh` called; subscribes via `useLive(kinds, debouncedRefetch)` with ~50 ms debounce so bursts of events cause one refetch; ignores stale responses (request counter). No `setInterval` anywhere in the UI.
- `components/Time.tsx` — `({ms}: {ms: number | null | undefined})` renders `—` or UTC `YYYY-MM-DD HH:MM:SS` (simulated time, no timezone conversion).
- `components/Badge.tsx` — `({tone: "gray"|"green"|"amber"|"red"|"blue", children})` pill.
- `components/Json.tsx` — `({value}: {value: unknown})` `<pre class="...">` of pretty JSON with optional `<details>` collapse prop `collapsible`.
- `app/layout.tsx` — wraps children in `LiveProvider`; header "Keeper" + `ClockChip` (simulated time + live/reconnecting dot; uses `useResource(getControl, ["control_changed","run_finished", ...])`) + nav links: Threads `/`, Feed `/feed`, Runs `/runs`, Timers `/timers`, Memory `/memory`, World `/world`, Control `/control`.
- All pages that use hooks are `"use client"`.

**Steps:**

- [ ] **Step 1: Scaffold & verify** — run create-next-app, then `cd ui && npm run build` → succeeds on scaffold.
- [ ] **Step 2: Add the shared files** above with the typed API client matching exact endpoint paths from Task 14 and the SSE live layer matching Task 14's stream shape. `npm run build` → succeeds (with placeholder pages still).
- [ ] **Step 3: Commit** — `git add ui && git commit -m "scaffold next.js ui with typed api client, sse live layer, and shared components"` (ensure `ui/.gitignore` excludes node_modules/.next).

---

### Task 17: UI pages — Threads, Feed, Runs

**Files:**
- Create/modify: `ui/app/page.tsx`, `ui/app/feed/page.tsx`, `ui/app/runs/page.tsx`, `ui/app/runs/[id]/page.tsx`

**Behavior:**
- **Threads `/`**: two-column — left: session list (`useResource(getSessions, ["session_created","message","run_finished","approval_decided", ...])`, active highlight, last active time, "New thread" button → `createSession` then select); right: selected session detail (`useResource(() => getSession(selected), ["message","step","run_started","run_finished","approval_created","approval_decided","event_enqueued"] , [selected])`). Render messages: user bubbles right, assistant bubbles left, tool messages collapsed `Json`/text one-liners labeled `tool result`. If `pending_approval` non-null show an amber card: tool name, `Json` of args, buttons Approve (`decideApproval(id,"approved")`), Deny (`"denied"`), then `refresh()`. If `active_run` non-null show "Running…" badge. Composer: textarea + Send → `postMessage(id, text)` then clear (the SSE `message` event refreshes); disabled while empty. Auto-scroll to bottom on new messages (a `ref` + `useEffect`).
- **Feed `/feed`**: list of `useResource(() => getOutbox(100), ["outbox_pushed","outbox_delivered"])` newest first — card per message with session id short, body text, created time, delivered time; empty state text "Keeper hasn't sent anything yet."
- **Runs `/runs`**: table — started, trigger, status badge, outcome badge, model calls, steps, duration ms, link to detail; `useResource(getRuns, ["run_started","run_finished","step"])`.
- **Runs detail `/runs/[id]`**: params via `useParams()`; `useResource(() => getRun(id), ["step","run_finished"], [id])`; header with run fields + error; timeline list of steps ordered by seq: `#seq`, kind badge, name, outcome badge, duration, collapsible `Json` of input and output.

**Steps:**

- [ ] **Step 1: Implement** the four pages.
- [ ] **Step 2: Verify build** — `cd ui && npm run build` → succeeds, no type errors or lint failures.
- [ ] **Step 3: Manual check note** — leave dev-server manual verification for Task 19 smoke.
- [ ] **Step 4: Commit** — `git add ui/app && git commit -m "add threads, feed, and runs trace pages to the ui"`

---

### Task 18: UI pages — Timers, Memory, World, Control

**Files:**
- Create: `ui/app/timers/page.tsx`, `ui/app/memory/page.tsx`, `ui/app/world/page.tsx`, `ui/app/control/page.tsx`

**Behavior:**
- **Timers `/timers`**: table (kind, action, prompt, fire_at, cron, status, seeded, session, cancel button for active → `cancelTimer`), `useResource(getTimers, ["timer_changed"])`. Create form: prompt textarea, select cron|in_minutes, input (default `*/30 * * * *` / `60`), action select `agent|dream`, session input default `main`, Create button → `createTimer`, show error text on failure (list refreshes from the SSE event).
- **Memory `/memory`**: left list of files (`useResource(getMemory, ["memory_changed"])`, show path/version/updated); right: viewer for selected file (`useResource(() => getMemoryFile(selected), ["memory_changed"], [selected])`) with Edit toggle → textarea + Save (`putMemoryFile`) and "New file" button (path + content); below: versions list (`getMemoryVersions`) refreshed on `memory_changed`/selection, newest first, click version → shows content of that version (via `getMemoryVersion`).
- **World `/world`**: three sections — (a) Workspace notes: list, select → textarea editor + Save (`putNote`, show "changed" result), New note (name + content), refresh on `note_changed`; (b) Sent reminders table (`useResource(getReminders, ["run_finished","approval_decided"])`); (c) Inbox events table (`useResource(getEvents, ["event_enqueued","run_started","run_finished","approval_decided","timer_changed"])`, show id, source, kind, session, priority, status, attempts, created, payload `Json`) + Inject event form: kind input (default `webhook`), session (default `main`), priority (default 50), payload textarea default `{"name":"*"}`, dedupe key optional → `postEvent`, show result/error.
- **Control `/control`**: cards — Clock: now and scale from `useResource(getControl, ["control_changed","run_finished", ...])`, scale number input + Apply (`setClock {scale}`), buttons "+1 min", "+1 h" (`setClock {advance_ms}`); Kill switch: toggle button (`setKill(!on)`), red when enabled; Budgets: `model_calls_last_hour` / policy budgets, `max_steps_per_run`; Provider name; Policy `Json`; Metrics grid (`useResource(getMetrics, ["run_finished","outbox_delivered","approval_created","approval_decided","event_enqueued","timer_changed"])`) — all counters.

**Steps:**

- [ ] **Step 1: Implement** the four pages.
- [ ] **Step 2: Verify build** — `cd ui && npm run build` → succeeds.
- [ ] **Step 3: Commit** — `git add ui/app && git commit -m "add timers, memory, world, and control pages to the ui"`

---

### Task 19: Smoke script, bench script, README, full verification

**Files:**
- Create: `scripts/smoke.sh`, `scripts/bench.sh` (both executable), `README.md`

**Smoke script behavior:** bash, `set -euo pipefail`; temp dir via `mktemp -d`; `cargo build --quiet`; run `target/debug/keeper serve --data-dir "$TMP" --addr 127.0.0.1:8899 --provider mock --clock-scale 60 --ui-origin http://localhost:3000 > "$TMP/server.log" 2>&1 &` and trap kill; wait for `GET /api/health` (retry 50 × 0.2 s); then a python3 heredoc (stdlib `urllib.request`) asserting in order:
1. `GET /api/control`: `kill_switch == False`, provider `mock-heuristic`, seeded session exists (`GET /api/sessions` contains id `main`).
2. Seed initial event eventually produces a quiet/done run: poll `GET /api/runs` until ≥1 run.
3. `POST /api/sessions/main/messages {"text":"Please remind me about the pricing draft"}`; poll `GET /api/sessions/main` until `pending_approval` non-null → tool name `send_reminder`; POST approve → poll `GET /api/reminders` until len ≥1; poll `GET /api/sessions/main` until `pending_approval` is null and last assistant message text non-empty; poll `GET /api/outbox` non-empty.
4. `POST /api/sessions/main/messages {"text":"hello keeper"}` → poll assistant message contains "Noted:".
5. `GET /api/runs` ≥ 3; `GET /api/runs/{id}` steps non-empty; at least one step outcome `deferred`.
6. `PUT /api/memory/file {"path":"tasks/pricing.md","content":"# Pricing draft\n\nSend to Sam by Friday."}` → 200 version 1; GET versions len 1; GET file content matches; PUT `../x.md` → HTTP 400.
7. `PUT /api/notes/call-with-sam.md {"content":"updated"}` → `changed: true`; events list contains new `note_changed`.
8. `POST /api/control/clock {"advance_ms": 1800000}` → now advances; `POST /api/control/kill {"enabled": true}` → file exists, `GET /api/control.kill_switch true`; disable again.
9. Print `SMOKE PASS` and exit 0; on failure print step + response and exit 1.

**Bench script behavior:** bash, `set -euo pipefail`; `cargo build --release --quiet`; temp dir; start `target/release/keeper serve --data-dir "$TMP" --addr 127.0.0.1:8898 --provider mock --clock-scale 0 --ui-origin http://localhost:3000` in background with trap; wait for health; then python3 heredoc: expand N from `$N` (default 200): create a fresh session `bench`; POST N messages (concurrently with `threading`, e.g. 16 workers) measuring request latency; then poll `GET /api/runs?limit=1000` until the number of runs for that session reaches N (or 60 s timeout), measuring wall time; print `requests/sec`, `runs/sec`, `p50/p95 request latency ms`, and total processed runs. This is informational; it does not assert thresholds. Keep it out of the test gauntlet.

**README.md** content: one-paragraph what Keeper is and that it implements the three articles' primitives; architecture diagram (copy from spec); quickstart (terminal 1: `cargo run -- serve --provider mock --clock-scale 60`, terminal 2: `cd ui && npm install && npm run dev`, open http://localhost:3000); using a real model — **Fireworks (default when `FIREWORKS_API_KEY` is set): model `accounts/fireworks/models/deepseek-v4p1-flash-1214`, base URL `https://api.fireworks.ai/inference/v1`**, or OpenAI (`OPENAI_API_KEY`), or any OpenAI-compatible server (`--provider openai --base-url http://localhost:11434/v1 --model ...` for Ollama); provider resolution rules and `--provider auto|mock|fireworks|openai`, `--model`, `--base-url`; how the SSE stream works (endpoint, event kinds, resync); tour of UI tabs; how the cycle works; policy.toml; data layout/SQLite tables and indexes; testing commands (`cargo test`, clippy, fmt, `npm run build`, `scripts/smoke.sh`, `scripts/bench.sh`); known limits (single user, mid-run events deferred to next run, at-least-once side effects on crash resume, heuristic mock not smart, SSE bus is in-process only); links to `docs/superpowers/specs/...` and `docs/superpowers/plans/...` and the three source articles.

**Steps:**

- [ ] **Step 1:** Write `scripts/smoke.sh` (chmod +x). Run it → `SMOKE PASS`.
- [ ] **Step 2:** Write `scripts/bench.sh` and `README.md`. Run `N=50 scripts/bench.sh` once and record its printed numbers in the commit message (do not hard-code numbers in README; it may mention that the script exists and what it reports).
- [ ] **Step 3: Full verification gauntlet**
  - `cargo test` → all suites pass.
  - `cargo clippy --all-targets -- -D warnings` → clean.
  - `cargo fmt --check` → clean (run `cargo fmt` first if needed).
  - `cd ui && npm run build` → clean.
  - `scripts/smoke.sh` → `SMOKE PASS`.
  - `N=50 scripts/bench.sh` → runs to completion and prints throughput/latency.
  - Manual UI smoke (report result): start server (mock + `--clock-scale 60`) + `npm run dev`, load `/`, `/control`, `/runs` in browser or at least `curl -s localhost:3000 | head` to confirm page serves; confirm SSE stream shows live events (e.g. `curl -N localhost:8787/api/stream | head -5` while POSTing a message); note any issues.
- [ ] **Step 4: Commit** — `git add scripts README.md && git commit -m "add smoke/bench scripts, readme, and final verification"`

---

## Task dependencies

Tasks 1→2→3, 4→8/10; 5→8; 6→8; 7→8; 3,5,9→10→11→12; 11→13→14→15; 14→16→17→18→19. Tasks 4,5,6,7 are independent of each other after 3 and can be done in any order.


---

## Post-Phase-1 slices (planned & executed inline)

Plan for the four remaining hardening/feature slices, executed in order A → B → C → D with tests per slice and full `scripts/ci.sh` verification at the end.

### A. SSE `Last-Event-ID` replay (done)
- `EventBus`: monotonic `seq`, bounded replay ring (`history_cap`), `subscribe() -> broadcast::Receiver<StreamEvent>`, `replay_after(id) -> Replay { events, gap }`, `latest_seq()`.
- `/api/stream`: read `Last-Event-ID`; subscribe → snapshot → replay missed events → filter live duplicates (`seq <= skip_until`); emit `resync` on fresh connect, buffer lag, or replay gap.
- Tests: `tests/stream_replay.rs` (replay order, gap detection, fresh resync, live continuation).

### B. Signed webhooks + outbox webhook delivery with retries/DLQ (done)
- `src/webhook.rs`: HMAC-SHA256 `sign`/`verify` (`sha256=<hex>`, constant-time, optional 300 s timestamp tolerance).
- `POST /api/events`: HMAC verified over the raw bytes when `--webhook-secret`/`KEEPER_WEBHOOK_SECRET` is set; that route then accepts the signature as authentication (actor `webhook`) while other routes keep bearer tokens. Bad JSON after valid signature → 400.
- Schema v5: `outbox.attempts`, `outbox.last_error`, `outbox.next_attempt_at`; `outbox::pending_due`, `record_failure`, `requeue_failed`.
- Dispatcher: `DispatchConfig` from `--outbox-webhook-url`/`--outbox-webhook-token`/`--outbox-max-attempts`/`--outbox-retry-base-ms`; POST with bearer, exponential backoff, dead-letter after max attempts, `outbox_delivery_failed` SSE, `POST /api/outbox/{id}/retry` (audited) to requeue.
- Tests: `tests/webhook_delivery.rs` (signature accept/reject/stale, auth bypass scope, retry→success, dead-letter, requeue via API).

### C. CLI sandbox driver + OpenShell shim (done)
- `sandbox::CliSandbox` behind the existing `Sandbox` trait: `ensure <id> <spec_json>`, `exec <id> <timeout> <command>` (stdout JSON), `destroy <id>`; `--sandbox-cli`/`KEEPER_SANDBOX_CLI` takes precedence over gateway URL.
- `scripts/openshell-shim.sh` reference adapter (policy file from spec, env-overridable `openshell` command templates, JSON reply emission).
- Tests: `tests/sandbox_cli.rs` (fake driver argv + tool-layer ensure-before-exec).

### D. Evals, dataset export, CI gate (done)
- `src/evals.rs`: 7 live HTTP checks (health, metrics, stream, chat, approval resume, deterministic goal snapshot ignoring posted model value, feedback loop) + `export_dataset` JSONL golden cards.
- CLI: `keeper eval [--base --token --out]` (exit 1 on failure) and `keeper eval-export [--limit --out]`.
- `scripts/ci.sh`: fmt, clippy, tests, UI build (if deps present), smoke, eval gate + export assertion.
- Tests: `tests/evals.rs` (all checks pass against in-process runtime, exported cases include deferred + send_reminder runs).
- Docs: README + TESTING.md (S19–S22) updated; schema version now 5.

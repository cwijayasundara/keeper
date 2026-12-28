# Using Keeper as a framework (`keeper-core`)

Keeper is a workspace of focused crates. The reusable **framework** is `keeper-core`:
a durable, always-on, persistent agent runtime with an event inbox, run worker loop,
timers, provider layer (rig + retries/circuit breaker), policy/approvals, memory files,
outbox delivery with retry/DLQ, audit log, auth/roles, metrics, SSE + replay, signed
webhooks and a REST API. It contains **no** website/URL/news, notes/reminders/goals,
dream or sandbox logic — those are applications.

```
crates/
  keeper-core/        # framework: NO URLs, NO news, NO assistant. Deps: tokio, axum, sqlx(SQLite),
                      # rig, reqwest (outbox webhooks), hmac/sha2, ...
  keeper-web/         # optional capability pack: SSRF-safe fetch + search + fetch_url/web_search/web_fetch
  keeper-news/        # app: sources, poller, items, daily HTML brief (depends core + web)
  keeper-assistant/   # app: notes/goals/feedback/dream/sandbox (legacy assistant profile)
src/                  # umbrella crate `keeper`: compatibility facade + CLI binary assembling an app
```

Dependency direction is one-way: `keeper-core` ← `keeper-web` ← apps ← `keeper` binary.
A new project depends on `keeper-core` (and optionally `keeper-web`) and implements
`keeper_core::app::App`.

## Add it to a project

```toml
[dependencies]
keeper-core = { path = "../keeper/crates/keeper-core" }
# optional:
keeper-web = { path = "../keeper/crates/keeper-web" }
tokio = { version = "1", features = ["full"] }
axum = "0.8"
async-trait = "0.1"
serde_json = "1"
```

## Minimal custom app

```rust
use async_trait::async_trait;
use keeper_core::app::{App, AppRegistry, Job};
use keeper_core::clock::Clock;
use keeper_core::config::Config;
use keeper_core::db::Db;
use keeper_core::model::{ToolCall, ToolSpec};
use keeper_core::runtime::{AppState, Runtime};
use keeper_core::tools::{Tool, ToolContext, ToolResult, spec};
use axum::{Router, routing::get, Json, extract::State};
use serde_json::{json, Value};
use std::{path::Path, sync::Arc, time::Duration};

struct PingApp;

#[async_trait]
impl App for PingApp {
    fn name(&self) -> &'static str { "ping" }

    // 1. App-owned tables (idempotent).
    async fn migrate(&self, db: &Db) -> anyhow::Result<()> {
        sqlx::raw_sql("CREATE TABLE IF NOT EXISTS pings(id INTEGER PRIMARY KEY, at INTEGER NOT NULL);")
            .execute(db).await?;
        Ok(())
    }

    // 2. One-time seed (guard yourself with a meta key, e.g. `seeded:ping`).
    async fn seed(&self, db: &Db, clock: &Clock, _data_dir: &Path) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO pings(at) VALUES(?)").bind(clock.now_ms()).execute(db).await?;
        Ok(())
    }

    // 3. Background job: runtime runs this every `interval()` unless the KILL switch is set.
    fn jobs(&self, state: &Arc<AppState>) -> Vec<Box<dyn Job>> {
        vec![Box::new(PingJob { interval_ms: state.config.tick_ms })]
    }

    // 4. HTTP routes merged into the core router (auth roles apply automatically).
    fn routes(&self, router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
        router.route("/api/pings", get(|State(s): State<Arc<AppState>>| async move {
            let rows: Vec<i64> = sqlx::query_scalar("SELECT at FROM pings ORDER BY id")
                .fetch_all(&s.db).await.unwrap_or_default();
            Json(json!({ "pings": rows }))
        }))
    }

    // 5. Tools advertised to the model (core adds builtin memory + schedule tools itself).
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![Arc::new(EchoTool)]
    }

    // 6. Extra system-prompt blocks / special trigger overrides / hooks / eval checks / summary.
    async fn prompt_blocks(&self, _db: &Db, _now: i64) -> anyhow::Result<Vec<String>> {
        Ok(vec!["Use echo_tool when asked to echo.".into()])
    }
}

struct PingJob { interval_ms: u64 }

#[async_trait]
impl Job for PingJob {
    fn name(&self) -> &'static str { "ping" }
    fn interval(&self) -> Duration { Duration::from_millis(self.interval_ms.max(1)) }
    async fn run(&self, state: Arc<AppState>, now: i64) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO pings(at) VALUES(?)").bind(now).execute(&state.db).await?;
        Ok(())
    }
}

struct EchoTool;

#[async_trait]
impl Tool for EchoTool {
    fn spec(&self) -> ToolSpec {
        spec("echo_tool", "Echo the provided arguments.", json!({"type":"object","properties":{}}))
    }
    async fn execute(&self, _ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        ToolResult::ok(format!("echo: {}", call.args))
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut config = Config::for_data_dir("./data");
    // config.provider / api_key / model / auth_tokens / tick_ms / ... (no app fields in core Config)
    let apps = Arc::new(AppRegistry::new(vec![Arc::new(PingApp)]));
    let runtime = Runtime::start(config.clone(), apps).await?;
    let app = keeper_core::api::router(runtime.state.clone());
    let listener = tokio::net::TcpListener::bind(config.addr).await?;
    axum::serve(listener, app).await?;
    Ok(())
}
```

`Runtime::start(config, apps)` runs, in order: core migrations → each app's `migrate` →
core policy seed + each app's `seed` (when `config.seed`) → crash recovery → core
worker/scheduler/dispatcher loops → one loop per app `Job`. The core router already
merges every app's `routes`, applies bearer auth/roles, request ids, audit and SSE.

## Extension points (`keeper_core::app::App`)

| Method | Purpose |
|---|---|
| `name`, `migrate`, `seed` | identity, app-owned schema, one-time seeding |
| `jobs(&Arc<AppState>)` | background loops (pollers, schedulers); kill-switch aware |
| `routes(Router<Arc<AppState>>)` | app HTTP endpoints merged into the core router (layer your own `Extension` config) |
| `tools()` | `Tool` implementations (spec + availability + memory-mutation flag + execute); policy allow/ask/deny and approval deferral are generic |
| `prompt_blocks(db, now)` | extra system-prompt sections (e.g. goals) |
| `trigger_context(trigger, db, now)` | replace prompt / restrict to memory tools / disable streaming for a special run trigger (e.g. a nightly dream) |
| `required_role(method, path)` | route-specific role overrides |
| `eval_checks(&EvalClient)` | extra checks for `keeper eval` |
| `summary(db, now)` | extra top-level keys merged into `GET /api/evals/summary` |
| `on_approval_decided`, `on_memory_written` | hooks (e.g. record feedback signals) |

Core builtin tools: `list_memory`, `read_memory`, `write_memory`, `delete_memory`,
`schedule_followup`, `schedule_recurring`. Tools are filtered by policy deny rules and
`Tool::is_available()`; `Tool::mutates_memory()` drives memory-only runs and memory side
effects.

## Core surfaces

- **Database (`keeper_core::db`)**: core tables only (`events, timers, sessions,
  messages, runs, steps, approvals, outbox, memory_files, memory_versions, model_usage,
  tool_effects, audit_log, meta`); `SCHEMA_VERSION = 6`. Apps create their own tables in
  `migrate` (`CREATE TABLE IF NOT EXISTS`).
- **Runtime (`keeper_core::runtime`)**: `AppState { db, clock, provider, policy, config,
  bus, wake, metrics, rate, auth, apps }`; `Runtime::start(config, apps)`,
  `Runtime::shutdown`, `worker_tick`, `scheduler::fire_due`, `dispatcher::dispatch_pending`,
  `recover`.
- **Runner (`keeper_core::agent`)**: `LoopDeps { db, clock, provider, policy, kill_path,
  bus, apps }`; `run_batch` persists runs/steps, enforces budgets, approvals, preemption,
  compaction and streaming; all app behavior comes from `apps`.
- **API (core)**: `/api/health`, `/healthz`, `/readyz`, `/metrics`, `/api/stream` (SSE with
  `Last-Event-ID` replay), `/api/control*` (kill/clock), `/api/audit`, `/api/runs*`,
  `/api/outbox*` (list/retry/DLQ), `/api/events` (signed webhooks, dedupe, retry),
  `/api/sessions*`, `/api/approvals*`, `/api/timers*`, `/api/memory*`,
  `/api/evals/summary` (base + app `summary()` merge).
- **Config (`keeper_core::config::Config`)**: data_dir, addr, ui_origin, clock_start/scale,
  tick_ms, provider/base_url/api_key/model, seed, run_workers, auth_tokens, secrets_file,
  log_format, retry/breaker settings, webhook_secret, outbox webhook settings. App flags
  (e.g. `NewsConfig { allow_private_hosts, seed_default_sources }`) live in the app crate
  and are passed to handlers via `Extension<Arc<AppConfig>>`.
- **Evals (`keeper_core::evals`)**: `EvalClient`, `Check`, core checks (`health`, `metrics`,
  `sse_stream`), `run_evals_with(base, token, &AppRegistry)`, `export_dataset`.

## Optional web pack (`keeper-web`)

`keeper_web::{net, paging, search, tools}` is the only place with URL/DNS/SSRF logic:
`net` is the SSRF-safe fetcher (public addresses only, ports 80/443, DNS pinning, redirect
re-validation, 2 MB/text caps; explicit `FETCH_OPTIONS` opt-in for private hosts), `search`
is the keyless multi-source search, and `tools::web_tools()` provides `fetch_url`,
`web_search` and `web_fetch` as `Tool` implementations. Apps that don't need web access
never compile or link it (`keeper-core` has no `reqwest` URL fetching or HTML/feed parsers).

## Cleanliness guarantee

`tests/framework_extension.rs` starts a runtime with **only** a custom app and asserts:
its table/seed/job/route/tool/prompt block/eval check all work; core event → run → outbox
works; `/api/sources`, `/api/news/*`, `/api/goals`, `/api/notes`, `/api/reminders`,
`/api/digests` return 404; none of the news/assistant tables exist in `sqlite_master`; and
the advertised tool list contains only the six core builtins + the app's tool (no
`web_search`/`web_fetch`/`fetch_url`/`sandbox_exec`/`send_reminder`/`list_goals`/
`list_notes`).

## Bundled apps

- **keeper-news** (`NewsApp`, `NewsConfig`): schema (`sources/news_items/digests/digests_items`),
  `sources.toml` + default sources seeding and legacy upgrades, poller/digest `Job`,
  `/api/sources`, `/api/news/*`, `/api/digests*` routes, 4 eval checks. Uses `keeper-web`
  only for `net::fetch_with_options`. See `README.md` for the product guide.
- **keeper-assistant** (`AssistantApp`): schema (`goals/goal_snapshots/feedback/
  workspace_notes/sent_reminders`), legacy seed, `/api/notes`, `/api/reminders`,
  `/api/goals*`, `/api/outbox/{id}/feedback`, `/api/sandboxes/{id}/reset` (admin),
  assistant tools (notes/reminder/goals/sandbox + `keeper-web` tools), goals prompt block,
  dream trigger override, approval/memory feedback hooks, feedback+goals eval summary.
- Root `keeper` binary selects one via `--profile news|assistant` (default `news`).

## Scope / not yet included

Single-node SQLite, in-process scheduler/SSE bus and static bearer tokens are the current
framework defaults. Multi-instance/Postgres, OIDC/multi-tenant, OTLP export, signed
releases and parser fuzzing are tracked as the next hardening track.

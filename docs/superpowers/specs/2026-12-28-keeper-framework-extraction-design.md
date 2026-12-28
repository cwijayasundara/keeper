# Keeper Framework Extraction — Design

Date: 2026-12-28
Status: approved (user: "lets go for it")

## Intent

Turn the working Keeper runtime (always-on, persistent, proactive agent engine)
into a **reusable Rust framework** that other projects can depend on, with the
website watcher/news brief reduced to an **application built on the framework**.
URL fetching/SSRF checking moves out of the core into an optional capability
crate, and the news/assistant features become app crates.

Target deployment shape for this pass: **single-node, self-hosted** (SQLite,
bearer tokens). Multi-instance/Postgres, OIDC, OTel and packaging/signing are a
later hardening track (recorded as non-goals here).

## Problem today

One crate (`keeper`, ~13.5k LOC) contains:
- generic engine: events/runs/sessions/approvals/outbox/timers/memory, worker,
  scheduler, dispatcher, model/provider layer, policy/approvals, retries/budgets,
  auth/roles/audit, metrics, SSE bus, signed webhooks, control/kill switch, backups;
- URL checking/web access (`web::net` SSRF-safe fetch, `web::search`, paging,
  `web_search`/`web_fetch`/`fetch_url` tools);
- news app (`news/*`, `sources`/`news_items`/`digests` stores, news tables in core
  DDL, news routes, news seed, news eval checks, hardcoded runtime loop, config
  flags, profile enum);
- assistant app (goals, feedback, notes, reminders, dream, goals prompt block,
  assistant tools, legacy seed, sandbox);
- eval/smoke/test wiring.

`Runtime::start`, `config::Config`, `db.rs`, `api::{mod,handlers}.rs`, `seed.rs`,
`tools.rs` and `agent/runner.rs` all reference app concepts directly.

## Approaches considered

1. **Feature flags in one crate / keep monolith.** Fast but leaves core coupled to
   news/web/assistant; users of the framework still compile DB schema and runtime
   references for apps they don't use. Rejected.
2. **Workspace crates + extension traits + umbrella compatibility crate (chosen).**
   `keeper-core` has no knowledge of URLs/news/assistant; apps implement an `App`
   trait; `keeper-web` is an optional capability/tool pack; news and assistant are
   app crates; root `keeper` remains the batteries-included CLI + facade so the
   existing UI, tests, smoke and scripts keep working. Trades a one-time mechanical
   refactor for a real boundary.
3. **Separate framework repo and rewrite.** Higher overhead, loses the 172-test
   safety net during extraction. Rejected.

## Target workspace

```
Cargo.toml                     # [workspace] members = crates/*, root package `keeper`
crates/
  keeper-core/                 # framework: NO news, NO URLs, NO assistant, NO web/scraper deps
    src/
      app.rs                   # App, Job, TriggerContext, AppRegistry, hooks
      tools/mod.rs             # Tool trait, ToolContext, ToolResult, core builtin tools
                               #   (memory tools + schedule_followup/schedule_recurring)
      agent/{mod,context,runner}.rs   # generic loop; prompt built from memory + app blocks
      api/{mod,handlers}.rs    # core routes + router that merges App::routes
      auth.rs bus.rs clock.rs config.rs db.rs evals.rs metrics.rs model/* policy.rs
      rate_limit.rs runtime/{mod,worker,scheduler,dispatcher}.rs secrets.rs webhook.rs
      store/{mod,events,runs,sessions,approvals,outbox,timers,memory,audit,meta}.rs
  keeper-web/                  # optional capability pack (SSRF-safe URL fetching + web tools)
    src/{lib.rs,net.rs,paging.rs,search.rs,tools.rs}   # fetch_url, web_search, web_fetch
  keeper-news/                 # the news-watcher application
    src/{lib.rs,url.rs,parse.rs,poller.rs,settings.rs,render.rs,digest.rs,
         app.rs,handlers.rs,eval.rs,seed.rs,store/{mod,sources,news_items,digests}.rs}
  keeper-assistant/            # legacy commitments/goals assistant application
    src/{lib.rs,goals.rs,feedback.rs,notes.rs,reminders.rs,dream.rs,sandbox.rs,
         app.rs,handlers.rs,seed.rs,tools.rs,store/{mod,goals,feedback,notes,reminders}.rs}
src/lib.rs                     # root facade re-exporting the old module paths for compatibility
src/main.rs                    # binary: --profile news|assistant assembles core + app
```

Dependency direction: `keeper-core` ← `keeper-web` ← `keeper-news` / `keeper-assistant` ← root `keeper`.
A custom user app depends only on `keeper-core` (and optionally `keeper-web`) — never
on `keeper-news`/`keeper-assistant`.

## Core extension API (`keeper-core::app`)

```rust
#[async_trait]
pub trait App: Send + Sync {
    fn name(&self) -> &'static str;
    async fn migrate(&self, db: &Db) -> anyhow::Result<()>;          // app-owned tables
    async fn seed(&self, db: &Db, clock: &Clock, data_dir: &Path) -> anyhow::Result<()>;
    fn jobs(&self, state: &Arc<AppState>) -> Vec<Box<dyn Job>> { vec![] }
    fn routes(&self, router: Router<Arc<AppState>>) -> Router<Arc<AppState>> { router }
    fn tools(&self) -> Vec<Arc<dyn Tool>> { vec![] }
    async fn prompt_blocks(&self, db: &Db, now: i64) -> anyhow::Result<Vec<String>> { Ok(vec![]) }
    async fn trigger_context(&self, trigger: &str, db: &Db, now: i64) -> Option<TriggerContext> { None }
    fn required_role(&self, method: &Method, path: &str) -> Option<Role> { None }
    async fn eval_checks(&self, client: &EvalClient) -> Vec<Check> { vec![] }
    async fn summary(&self, db: &Db, now: i64) -> anyhow::Result<Value> { Ok(json!({})) }
    async fn on_approval_decided(&self, db: &Db, actor: &str, approval: &Approval, now: i64) {}
    async fn on_memory_written(&self, db: &Db, actor: &str, path: &str, old: &str, new: &str, now: i64) {}
}

#[async_trait]
pub trait Job: Send + Sync {
    fn name(&self) -> &'static str;
    fn interval(&self) -> Duration;
    async fn run(&self, state: Arc<AppState>, now: i64) -> anyhow::Result<()>;
}

pub struct TriggerContext { pub replace_system: Option<String>, pub memory_tools_only: bool, pub allow_stream: bool }
```

`AppRegistry { apps: Vec<Arc<dyn App>> }` (in `AppState.apps`) owns:
- `migrate()`, `seed()` (each app guarded by `meta` key `seeded:<name>`; app seed logic
  detects legacy data dirs itself),
- `jobs(state)` -> `Vec<Box<dyn Job>>` spawned by `Runtime::start` (loop: sleep
  `interval()`, skip when kill switch engaged, run with simulated `now`, log errors),
- `routes(router)`: apps merge their own routers (with their own `Extension` config)
  into the core router; `api::router(state)` builds core routes then folds
  `state.apps.routes(router)`,
- `tool_list()`: core builtins + app tools; `available_specs(policy, memory_only)`
  (filters denied + `Tool::is_available`), `find_tool`, `execute_tool`,
- prompt blocks (joined into `context::system_prompt(now, memory, summary, extra)`),
- `trigger_context` (assistant returns dream override: replaced system prompt,
  memory-only tools, no streaming),
- hooks for approval/memory feedback, summary merge for `/api/evals/summary`,
  eval checks, role overrides.

### Tools

```rust
#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    fn is_available(&self) -> bool { true }
    fn mutates_memory(&self) -> bool { false }
    async fn execute(&self, ctx: &ToolContext<'_>, args: Value) -> ToolResult;
}
```
Core builtins: `list_memory`, `read_memory`, `write_memory`, `delete_memory`,
`schedule_followup`, `schedule_recurring` (implemented in `keeper-core::tools`).
`keeper-web` tools: `fetch_url`, `web_search`, `web_fetch`.
Assistant tools: `list_notes`, `read_note`, `send_reminder` (tool_effects
idempotency + sent_reminders), `list_goals`, `record_goal_progress`, `revise_plan`,
`escalate`, `sandbox_exec`.
Runner keeps policy allow/ask/deny and deferred-approval flow (name-based, generic);
`memory_changed` comes from `Tool::mutates_memory()`; sandbox visibility from
`Tool::is_available()` (global sandbox config).

### Core schema / config / API

- Core `db::migrate` creates only core tables (`events, timers, sessions, messages,
  runs, steps, approvals, outbox, memory_files, memory_versions, model_usage,
  tool_effects, audit_log, meta`); `SCHEMA_VERSION = 6` retained for compatibility.
  App `migrate` creates their tables with `IF NOT EXISTS`: news
  (`sources, news_items, digests, digest_items` + indexes), assistant
  (`goals, goal_snapshots, feedback, workspace_notes, sent_reminders`).
- Core `Config` loses `profile`, `news_allow_private_hosts`,
  `news_seed_default_sources`, `sandbox_url/token/cli`; those live in app configs /
  the root binary (`NewsConfig { allow_private_hosts, seed_default_sources }`).
- Core routes stay generic (health, readyz, metrics, stream, control/kill/clock,
  audit, runs, outbox list/retry, events + signed webhook, sessions/messages,
  approvals, timers, memory, eval summary base). Assistant routes: notes, reminders,
  goals, outbox feedback, sandbox reset. News routes: sources, news items, settings,
  digests. Auth: core `required_role` baseline, app override hook (sandbox admin).
- Core `/api/evals/summary`: base `{runs, tools, approvals, cost, memory}` merged
  with app `summary()` extras (assistant adds `feedback` + `goals`).
- Core `/api/evals/summary` note: assistant hook adds feedback/goals keys exactly as
  before so existing responses/tests are unchanged.
- `agent::context` base prompt becomes app-neutral (no goals/web/notes wording);
  external-content untrusted-data warning stays generic; app blocks supply app
  specifics (`keeper-assistant` returns the goals block; `keeper-news` none).
- `evals`: core holds `EvalClient`, `Check`, core checks (health, metrics,
  sse_stream), `export_dataset`, and `run_evals_with(base, token, &AppRegistry)`;
  news app contributes its 4 checks; root facade `keeper::evals::run_evals` uses
  the bundled app registry (still 7 checks, same order).
- `Runtime::start(config, apps: Arc<AppRegistry>)`: core migrate → app migrate →
  core seed (policy.toml if missing) → app seeds (if `config.seed`) → spawn core
  worker/scheduler/dispatcher + app jobs. Core has no news/assistant branches.
- Sandbox init (from CLI flags) moves to root binary/assistant app before runtime
  start.

### App crates

**keeper-news**: `NewsApp::new(NewsConfig)` implements App:
- migrate news tables; seed fresh news profile (default 5 sources if
  `seed_default_sources`, `sources.toml` import, settings defaults, session
  "Keeper News", instructions) + legacy-upgrade (meta `seeded=1` with profile != news
  → import defaults once, set profile/`seeded:news`) + old-news-DB upgrade (profile
  news but no `seeded:news` → just mark seeded, don't re-add deleted sources);
- one `NewsJob` (interval = `config.tick_ms`) doing poll_due + digest due check with
  kill switch + `is_generating` guard;
- news handlers + routes with `Extension<Arc<NewsConfig>>`; audit helper from core API;
- eval checks (settings roundtrip, sources CRUD, digest HTML, items API) moved from
  root `evals.rs`;
- depends on `keeper-web` only for the SSRF-safe `net::fetch_with_options`.

**keeper-assistant**: `AssistantApp::new()` implements App:
- migrate assistant tables; legacy seed (notes, goals, timers, events, instructions)
  with legacy-idempotency above;
- routes: notes, reminders, goals, outbox feedback, sandbox reset (admin override);
- tools: notes, reminder, goals, sandbox, plus `keeper-web` tools (web_search,
  web_fetch, fetch_url) so the legacy agent keeps its capabilities;
- prompt block: `goals::goals_block`; trigger context for `"dream"` (dream prompt,
  memory-only tools, no streaming); hooks: approval-decision + memory-edit feedback
  records; summary: `{feedback, goals}`; sandbox module.

### Root facade / compatibility (`src/lib.rs`, `src/main.rs`)

The root `keeper` crate remains:
- binary `keeper` with existing CLI flags; `--profile news|assistant` (default news)
  selects app (`--news-*` into `NewsConfig`; sandbox flags into assistant sandbox
  init); everything else builds core `Config`; `Runtime::start(config, apps)`;
- library facade re-exporting the same module paths used by tests/UI scripts:
  core modules (`auth,bus,clock,config,metrics,model,policy,rate_limit,secrets,webhook`,
  `agent::{context,runner,dream}`, `api`, `runtime`, `tools`) + `store` aggregator
  (`events,runs,sessions,approvals,outbox,timers,memory,audit,meta` from core;
  `sources,news_items,digests` from news; `goals,feedback,notes,reminders` from
  assistant), `news` aggregator, `web`, `goals`, `sandbox`, `evals` facade
  (`run_evals` with bundled apps), `seed` helpers, `apps` module
  (`Profile`, `NewsConfig`, `NewsApp`, `AssistantApp`, `all() -> Arc<AppRegistry>`
  with both apps for tests/back-compat, `for_profile`), and a `db::migrate` facade
  that runs core + bundled app migrations (test convenience).
- `AppState` gains `pub apps: Arc<AppRegistry>`; `LoopDeps` gains `pub apps: Arc<AppRegistry>`.

### Testing strategy

- Existing 172 integration tests remain the regression net; update mechanical
  call sites (AppState/LoopDeps `apps: keeper::apps::all()`, Config literals drop
  news/profile/sandbox fields, `Runtime::start(cfg, apps)`, seed tests call app
  seeds) and keep assertions unchanged wherever possible.
- New `tests/framework_extension.rs`: a minimal custom `App` (own table, seed,
  job, route `/api/custom`, one `Tool`, prompt block) registered alone in a fresh
  `AppRegistry`/`Runtime`: asserts its table/route/job/tool work, and that no
  news/assistant tables exist (`sqlite_master`), `/api/sources` → 404, news/web
  tools are absent from `available_specs`, and core works for events → run →
  outbox. This proves the framework is reusable and un-contaminated.
- `scripts/ci.sh` (fmt, clippy, tests, UI build, smoke, eval gate, export)
  unchanged and must stay green; UI unchanged (still talks to the same API).

## Non-goals (later hardening track)

Postgres/multi-instance/HA, OIDC/multi-tenant, OTLP tracing, packaged releases,
fuzzing/security audit of parsers, DST-aware schedules, headless-browser extraction.

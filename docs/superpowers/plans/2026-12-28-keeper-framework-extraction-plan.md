# Keeper Framework Extraction Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Split the monolith into `keeper-core` (generic always-on agent framework, no news/URL/assistant concepts), `keeper-web` (optional SSRF-safe URL tools), `keeper-news` and `keeper-assistant` apps, and a root `keeper` umbrella/CLI — keeping the API, UI and all 172 tests working.

**Architecture:** Cargo workspace; `App`/`Job`/`Tool` traits + `AppRegistry` in core; apps own tables/migrations/routes/jobs/seed/tools/eval checks; root facade re-exports legacy module paths and provides `apps::all()`.

**Tech Stack:** Rust workspace (edition 2024), existing deps (tokio, axum, sqlx/SQLite, reqwest, rig, feed-rs/scraper stay in app/web crates), Next.js UI unchanged.

**Spec:** `docs/superpowers/specs/2026-12-28-keeper-framework-extraction-design.md`

## Global Constraints

- Dependency direction: `keeper-core` must not depend on `keeper-web`, `keeper-news`, `keeper-assistant`; it must have no `feed-rs`/`scraper` deps and no news/web/assistant SQL tables, routes, config fields, jobs, or tool registrations.
- All existing API routes/JSON shapes, CLI flags (`--profile news|assistant`, `--news-*`, sandbox flags, etc.), schema version 6, UI, smoke, eval (7 checks), and `scripts/ci.sh` behavior stay identical for the bundled app.
- Compatibility facade keeps test import paths (`keeper::db::migrate`, `keeper::store::*`, `keeper::news::*`, `keeper::tools::*`, `keeper::agent::dream`, `keeper::evals::run_evals`, ...) working.
- TDD for new behavior (framework extension test, hooks); mechanical move/compile fixes verified by full suite + clippy/fmt/ci.
- Commit per task; branch `framework-extraction`; ff-only merge to `main` at the end.

## Review Focus

1. **Core contamination** — a fresh DB created with only a custom app must not contain `sources`, `news_items`, `digests`, `goals`, `feedback`, `workspace_notes`, `sent_reminders`; core APIs/tools must not expose news/web/assistant routes or tools. Pinned in Task 7 (`framework_extension` test) and Task 1 (core Cargo.toml/DDL).
2. **Legacy data-dir upgrade** — existing news DB (profile=news, old binary) must NOT re-add deleted default sources; existing assistant DB opened as news must import defaults once; fresh dir unchanged. Pinned in Task 6 (updated tests/seed.rs) + existing behavior.
3. **Approval + memory feedback hooks** — assistant feedback records still created on approval decisions and memory edits (tests/feedback.rs), and `/api/evals/summary` still includes `feedback` + `goals` keys when assistant app is registered.
4. **Dream behavior** — dream runs still use the dream prompt (with feedback digest), only memory tools, no streaming, no outbox (tests/dream.rs, tests/goals.rs, tests/feedback.rs) via assistant trigger_context.
5. **Tool registry parity** — bundled facade `all_specs()` exposes the same 17 tools; memory-only subset is exactly write/delete_memory; denied tools hidden; sandbox_exec only when sandbox configured; runner approval/deferral unchanged.

---

### Task 0: Branch

- [ ] `git switch -c framework-extraction` from `main`; create ledger per executing-plans.

### Task 1: Workspace + `keeper-core` crate (framework, standalone-compilable)

**Files:** root `Cargo.toml` (add `[workspace]` with members), create `crates/keeper-core/Cargo.toml`, move generic modules via `git mv` into `crates/keeper-core/src/`: `auth.rs bus.rs clock.rs config.rs db.rs metrics.rs policy.rs rate_limit.rs secrets.rs webhook.rs`, `model/*`, `store/{mod,events,runs,sessions,approvals,outbox,timers,memory,audit,meta}.rs`, `runtime/{mod,worker,scheduler,dispatcher}.rs`, `agent/{mod,context,runner}.rs`, `api/{mod,handlers}.rs`, `evals.rs`, `tools.rs`→`tools/mod.rs`; create `app.rs`.

**Interfaces:** `App`, `Job`, `TriggerContext`, `AppRegistry`, `Tool`, `ToolContext`, `ToolResult`; `AppState.apps: Arc<AppRegistry>`; `LoopDeps.apps: Arc<AppRegistry>`; `Runtime::start(config: Config, apps: Arc<AppRegistry>) -> Result<Runtime>`.

Changes inside core:
- `config.rs`: remove `Profile`, `profile`, `news_allow_private_hosts`, `news_seed_default_sources`, `sandbox_url/token/cli` (20 core fields remain); update `for_data_dir`.
- `db.rs`: remove news + assistant tables/indexes from DDL (keep core 14 tables + indexes + `SCHEMA_VERSION = 6`); `seeded` semantics: core seed only policy.toml.
- `app.rs`: trait definitions per spec; `AppRegistry` methods (`new, apps, migrate, seed_jobs? jobs, routes, tools, available_specs, find_tool, execute_tool, prompt_blocks, trigger_context, required_role, eval_checks, summary, approval_decided, memory_written`); `AppRegistry::default()` empty.
- `tools/mod.rs`: `Tool` trait; `ToolContext { db, clock, run_id, session_id, policy }`; `ToolResult { content, is_error } + ok/err`; core builtin tools as structs: memory 4 + schedule_followup/schedule_recurring; `core_tools() -> Vec<Arc<dyn Tool>>`.
- `agent/runner.rs`: use `deps.apps` registry: trigger_context (assistant dream), prompt blocks, tool specs (available, memory-only, policy deny filter); `execute_tool`; `mutates_memory`; remove goals block, dream branch, sandbox filter, tools::all_specs calls. `api/memory_file_put` and `approval_decide` call `state.apps.memory_written(...)` / `state.apps.approval_decided(...)` hooks instead of feedback directly.
- `agent/context.rs`: neutral base system prompt (no Keeper-assistant/goals/web specifics; keep generic rules, untrusted-external-content warning, memory block, `extra_blocks` appended verbatim; signature `system_prompt(now_ms, memory_block, summary, extra_blocks: &str)`), neutral `render_event` (`note_changed` generic rendering stays harmless or generic event render).
- `runtime/mod.rs`: `Runtime::start(config, apps)` runs core migrate, `apps.migrate`, core policy seed, `if config.seed { apps.seed(db, clock, data_dir) }`, core worker/scheduler/dispatcher spawn, then for each job in `apps.jobs(&state)` spawn loop (sleep interval, kill switch skip, run(state, now), log errors). Remove news loop and sandbox init; `AppState` has `apps`.
- `api/mod.rs`: core routes only + `let router = ...; state.apps.routes(router)`; `auth_mw` uses `state.apps.required_role` before core `required_role`. Move assistant/news routes out (handlers remain in core file temporarily? No — extract now: keep core handlers; delete news/assistant handler functions from core handlers (they will be recreated in app crates in Tasks 3/4); evals_summary base + merge `apps.summary`. Expose `api` helper for apps: `pub struct ApiError` + public constructors, `pub async fn audit_event(state, actor, rid, action, target, detail)` (replacing private audit_log), keep `RequestId`, `count` helper maybe pub.
- `store/mod.rs`: core modules only. `store/feedback.rs` moves out in Task 4; remove from core now (code moved later; copy to temp? plan: `git mv` in Task 4; for Task 1 remove from core mod & delete file from core? Keep root copy until Task 4 by `cp`? Simpler: Task 1 `git mv` assistant stores files into crates/keeper-assistant/src/store/... even before assistant crate exists? Cleaner: in Task 1 move assistant-specific files (goals.rs, store/{goals,feedback,notes,reminders}.rs, dream.rs, sandbox.rs) and news files (news/*, store/{sources,news_items,digests}.rs) out of src/ into `crates/keeper-news/src/...` / `crates/keeper-assistant/src/...` directories directly (git mv), then Tasks 3/4 create Cargo manifests/lib and adapt imports. Root `src/` left with only facade/main + web? `keeper-web` files also git mv now or Task 2.
- `evals.rs`: keep `EvalClient` (make request helpers pub), `Check`, core checks (health, metrics, sse_stream), `export_dataset`, `run_evals_with(base, token, apps: &AppRegistry)`; remove news checks (moved in Task 3). Remove unused wait_for.
- `model/rig.rs`: check regex/reqwest deps needed in core (rig uses); `reqwest` still core for model? rig has reqwest feature internally; core uses reqwest in secrets? `secrets.rs` uses reqwest? Check: `headers_for_url` maybe reqwest::Url; outbox webhook dispatcher uses reqwest; model/rig uses reqwest? keep reqwest. `regex` maybe used by policy? check; `sha2` used webhook; `hmac` webhook. Remove `feed-rs`, `scraper` from core Cargo.
- Verification: `cargo check -p keeper-core` passes; `cargo tree -p keeper-core | grep -E "feed-rs|scraper"` empty; grep core src for `news|web::|sandbox|goals|notes|reminders|feedback|dream` (no code refs). Commit.

### Task 2: `keeper-web` crate

**Files:** `crates/keeper-web/Cargo.toml`, `git mv src/web/* crates/keeper-web/src/` (`net.rs paging.rs search.rs`), new `tools.rs`, `lib.rs`; core `api/handlers.rs` `fetch_url`? (fetch_url was a tool in tools.rs; web_search/web_fetch too).
- Deps: keeper-core, reqwest, tokio, serde, serde_json, async-trait, regex, tracing, url? (net uses reqwest::Url), futures-util maybe paging? match existing web deps.
- `tools.rs`: `FetchUrlTool`, `WebSearchTool`, `WebFetchTool` implementing `keeper_core::tools::Tool` (move logic from old tools.rs `fetch_url`, `web_search`, `web_fetch`; `fetch_url` uses `crate::secrets`? secrets lives core → `keeper_core::secrets`; `UNTRUSTED_MARK` constant define in keeper-web or core; move/keep constant in web tools).
- `lib.rs`: `pub mod net; pub mod paging; pub mod search; pub mod tools; pub fn web_tools() -> Vec<Arc<dyn Tool>>`.
- Verification: `cargo check -p keeper-web`; existing `tests/web.rs` semantics preserved (will run in Task 6). Commit.

### Task 3: `keeper-news` crate (App)

**Files:** `crates/keeper-news/Cargo.toml`, `src/{lib.rs,url.rs,parse.rs,poller.rs,settings.rs,render.rs,digest.rs,app.rs,handlers.rs,eval.rs,seed.rs,store/{mod,sources,news_items,digests}.rs}` (files moved in Task 1; adapt imports `crate::`→`keeper_core::`/`keeper_web::net`).
- `app.rs`: `#[derive(Clone, Debug)] pub struct NewsConfig { pub allow_private_hosts: bool, pub seed_default_sources: bool }` (Default false/true? Default: false, true); `pub struct NewsApp { config: NewsConfig }` with `NewsApp::new(config)`, `migrate` (news tables DDL), `seed` (fresh news profile + default sites + sources.toml; legacy-assisted upgrade: `meta.seeded == "1"` && profile != "news" → settings+defaults+import once; old-news upgrade: profile=="news" && no `seeded:news` → just mark `seeded:news`), `jobs` → one `NewsJob` (poll_due + due digest spawn with is_generating guard; kill switch handled by runtime job loop), `routes` (news routes sub-router with `Extension<Arc<NewsConfig>>` merged), `eval_checks` (4 checks moved from root evals: settings_roundtrip, sources_crud, digest_html, items_read_api using core EvalClient public methods).
- `handlers.rs`: moved news handler functions from core handlers; use `Extension<Arc<NewsConfig>>` for poll-now allow_private; use core `ApiError`, `audit_event`, auth `Actor`, `RequestId`; strip unused core handler imports.
- `seed.rs`: helpers exposed for tests: `seed_news(db, clock, data_dir, seed_default_sources: bool) -> Result<()>` (called by NewsApp::seed; idempotent; handles upgrade rules) and `migrate_news(db)`.
- `eval.rs`: 4 check fns + `pub async fn checks(c: &EvalClient) -> Vec<Check>` (uses public client methods; `EvalClient` needs `status`, `put_json`, `post_json`, `get_json`, `get_raw` pub).
- `poller.rs` uses `keeper_web::net::{fetch_with_options, FetchOptions}`; `url.rs` uses `reqwest::Url` or add `url` dep (use reqwest::Url? keeper-news may not otherwise need reqwest; add `url = "2"` maybe simpler; keep reqwest if already via core? each crate explicit deps: use `url = "2"`).
- Verification: `cargo check -p keeper-news`; `cargo tree -p keeper-news -i keeper-core` no reverse dep. Commit.

### Task 4: `keeper-assistant` crate (App)

**Files:** `crates/keeper-assistant/Cargo.toml`, `src/{lib.rs,goals.rs,feedback.rs,notes.rs,reminders.rs,dream.rs,sandbox.rs,app.rs,handlers.rs,seed.rs,tools.rs,store/{mod,goals,feedback,notes,reminders}.rs}` (moved in Task 1; adapt imports core).
- `tools.rs`: `ListNotesTool`, `ReadNoteTool`, `SendReminderTool` (idempotency via `keeper_core::store::tool_effects` raw SQL? tool_effects table core; keys; insert sent_reminders assistant store), goal tools (`ListGoalsTool`, `RecordGoalProgressTool`, `RevisePlanTool`, `EscalateTool` using core memory + outbox + goals/reminders stores), `SandboxExecTool` (`is_available` = sandbox::is_configured). Assistant `tools()` returns notes+reminder+goals+sandbox+`keeper_web::web_tools()` (depends keeper-web). Also pub `pub fn assistant_tools()`.
- `sandbox.rs`: module moved; init helper `pub fn init_from_cli(url: Option<&str>, token: Option<String>, cli: Option<PathBuf>)` called by root binary when assistant selected (or when flags given).
- `handlers.rs`: moved assistant handlers (notes list/get/put, reminders list, goals list/create/get/status/snapshot, outbox_feedback, sandbox_reset) from core handlers; `outbox_feedback` records `feedback`; uses core ApiError/audit helpers.
- `app.rs`: `AssistantApp` (Default/new): migrate (assistant DDL from old db.rs DDL), seed (legacy seed with idempotency: old `seeded=1` without `seeded:assistant` & profile None/assistant → mark seeded, no re-seed; fresh → legacy content, meta profile assistant, seeded=1, seeded:assistant=1), routes (assistant sub-router merged), tools, prompt_blocks (`goals_block`), trigger_context (`trigger == "dream"` → `TriggerContext { replace_system: Some(dream_prompt(db,now)), memory_tools_only: true, allow_stream: false }`), required_role (`/api/sandboxes/...` → Admin), summary (`{"feedback": {...}, "goals": {...}}` matching current evals_summary fields), on_approval_decided (record feedback "approval_decision"), on_memory_written (record feedback "memory_edit" when changed). eval_checks none.
- `seed.rs` exposed `seed_assistant(db, clock, data_dir)` for tests.
- Verification: `cargo check -p keeper-assistant`; grep assistant crate uses core/web only. Commit.

### Task 5: Root facade + binary

**Files:** root `Cargo.toml` (package deps: keeper-core/web/news/assistant; remove deps now unused by root lib/bin: audit via compiler), `src/lib.rs`, `src/main.rs`, and new facade helper modules if needed (`src/apps.rs`, `src/tools.rs`? facade fns can live lib.rs submodules inline). Delete remaining old moved files from `src/` except lib.rs/main.rs.
- `src/lib.rs` facade:
  - `pub use keeper_core::{auth,bus,clock,metrics,model,policy,rate_limit,secrets,webhook};`
  - `pub mod config { pub use keeper_core::config::*; }`
  - `pub mod db`: wrapper `connect/backup/write_guard/Db/SCHEMA_VERSION` from core + `pub async fn migrate(db) -> anyhow::Result<()>` = core migrate + keeper_news::migrate_news + keeper_assistant::migrate_assistant (test convenience; real framework users call core + app migrate).
  - `pub mod store { pub use keeper_core::store::{events,runs,sessions,approvals,outbox,timers,memory,audit,meta}; pub use keeper_news::store::{sources,news_items,digests}; pub use keeper_assistant::store::{goals,feedback,notes,reminders}; }`
  - `pub mod runtime { pub use keeper_core::runtime::*; }` (AppState/Runtime/kill_path/dispatcher/scheduler/worker).
  - `pub mod api { pub use keeper_core::api::*; }`
  - `pub mod agent { pub use keeper_core::agent::{context,runner}; pub mod dream { pub use keeper_assistant::dream::*; } }` (core::agent::mod must not have dream; facade adds module).
  - `pub mod tools`: re-export core `ToolContext`, `ToolResult`, `Tool`, `core_tools`? plus facade `pub fn bundled_registry() -> AppRegistry` (core builtins + assistant tools incl web); `all_specs()`, `memory_only_specs()`, `spec_for(name)`, `execute(&ToolContext, &ToolCall)` maintaining old behavior (unknown tool error), `parse_args`? tests only use these).
  - `pub mod news { pub use keeper_news::{url,parse,poller,settings,render,digest}; }`
  - `pub mod web { pub use keeper_web::*; }` (modules net/paging/search/tools). tests/web uses `keeper::web::net`, `keeper::web::paging`, `keeper::web::search` ✓.
  - `pub mod goals { pub use keeper_assistant::goals::*; }`, `pub mod sandbox { pub use keeper_assistant::sandbox::*; }`
  - `pub mod seed { pub use keeper_assistant::seed::seed_assistant; pub use keeper_news::seed::seed_news; }` (tests/seed rewritten to call these).
  - `pub mod evals { pub use keeper_core::evals::{Check, EvalClient, export_dataset, run_evals_with}; pub async fn run_evals(base, token) -> Vec<Check> { run_evals_with(base, token, &keeper::apps::all()).await } }` (careful facade path).
  - `pub mod apps`: `Profile` enum (News default/Assistant, parse/name), re-export `NewsConfig, NewsApp, AssistantApp, AppRegistry, App, Job, TriggerContext`; `pub fn all() -> Arc<AppRegistry>` (NewsApp default config + AssistantApp); `pub fn for_profile(profile, news_cfg) -> Arc<AppRegistry>`.
- `src/main.rs`: CLI flags unchanged; build core `Config` (drop profile/news/sandbox fields, parse `--profile` via `apps::Profile`); parse sandbox flags and if profile Assistant (or flags present) call `keeper_assistant::sandbox::init_from_cli(...)`; construct apps `apps::for_profile(profile, NewsConfig { allow_private_hosts, seed_default_sources })`; `Runtime::start(config, apps)`; `--profile` invalid error; eval CLI uses facade `evals::run_evals`. `keeper backup` unchanged core.
- Verification: `cargo check --lib --bin keeper`; `cargo run --bin keeper -- --help` sanity. Commit.

### Task 6: Update existing tests to new wiring, full suite green

**Files:** `tests/*.rs` mechanical updates:
- AppState literals: add `apps: keeper::apps::all(),` (or test-specific `Arc::new(AppRegistry::new(vec![Arc::new(NewsApp::new(...))]))` where config needed).
- LoopDeps literals: add `apps: keeper::apps::all(),`.
- Config literals: remove `profile`, `news_allow_private_hosts`, `news_seed_default_sources` (and `sandbox_*` if any); tests/config.rs replace profile test with root `keeper::apps::Profile` parse/default test + core config defaults (no news fields).
- Runtime::start: pass `keeper::apps::all()` / news app; tests/news_runtime.rs uses `Runtime::start(cfg, Arc::new(AppRegistry::new(vec![Arc::new(NewsApp::new(NewsConfig{allow_private_hosts:true, seed_default_sources:false}))])))`; tests/evals.rs similarly NewsApp default seed_default_sources false; latency/runtime tests use apps::all() (or empty registry where no apps needed? use all() for simplicity; note news app default has no jobs unless runtime? NewsApp::jobs returns job even when seed false → tests with clock_scale 0 real-now could run digest quiet run; existing tests tolerated news loop before; keep same behavior or Assistant-only for non-news tests to avoid digests? runtime tests previously ran news loop; keep all()).
- tests/seed.rs: rewrite to call `seed_news(&db,...)` / `seed_assistant(&db,...)` via app structs/NewsApp; preserve assertions incl. legacy upgrade tests & new old-news-DB non-reseed test: create news DB with default sources, delete a source, simulate old news dir (`seeded=1`, `profile=news`, remove `seeded:news`, delete the source), run seed_news → source NOT re-added ✓ (Review Focus 2).
- tests/goals.rs `context::system_prompt` still 4-arg works; goals prompt block test: prompt passed goals block manually → contains heading etc ✓.
- tests/tools.rs: facade `all_specs` same 17 names; `memory_only_specs` = write/delete memory ✓ (facade).
- tests/news_api.rs: state apps = NewsApp with allow_private false (apps::all() works: NewsApp default false; Assistant included harmless). poll_now test config `news_allow_private_hosts` removed from core Config — handler reads NewsConfig; default false ✓.
- tests/webhook_delivery.rs, stream_replay, feedback, sandbox, phase0, api, runtime etc: add apps field.
- Verification: `cargo test` full suite green; clippy/fmt clean. Commit.

### Task 7: Framework extension / non-contamination test

**Files:** new `tests/framework_extension.rs`.
Test builds a custom `EchoApp` implementing `keeper_core::App` with:
- own table `custom_pings(id, note, at)` via `App::migrate`; seed inserts default note via `App::seed`;
- `Job` incrementing a counter/channel observable (or inserting a ping row after interval);
- route `GET /api/custom/pings` (viewer) returning rows; `POST /api/custom/pings` (operator) inserting; role override optional;
- `Tool` `echo_tool` registered (spec + execute returns args), prompt block `"# Custom block"`;
- `eval_checks` returning one check `custom_ping`.
Test: fresh temp dir, core Config (seed true, tick_ms 10, clock 2021...), `Runtime::start(cfg, Arc::new(AppRegistry::new(vec![Arc::new(EchoApp)])))`, spawn core router; assert:
- boot + job produced row/ping; GET `/api/custom/pings` returns it; POST creates; route `/api/sources` → 404, `/api/news/items` → 404, `/api/goals` → 404; `sqlite_master` has no `sources/news_items/digests/goals/feedback/workspace_notes/sent_reminders`; available tools via `state.apps.available_specs(policy,false)` contain only core builtins + `echo_tool` (no web_search/web_fetch/fetch_url/sandbox_exec/send_reminder/list_goals); core flow: enqueue human message event? need session: call `sessions::create_with_id` + `events::enqueue` message → worker runs with scripted mock? Config provider Mock heuristic; message "hello" → outbox delivered eventually; prompt in mock request contains `# Custom block` (assert via MockProvider::heuristic requests? State provider is RetryingProvider; cannot inspect; use custom state? Simpler assert prompt block directly via `apps.prompt_blocks` + kind test; or configure mock and check outbox reply). Also `run_evals_with` includes health/metrics/sse_stream + `custom_ping` check. Keep test robust/fast.
- Verification: `cargo test --test framework_extension` passes; clippy/fmt. Commit.

### Task 8: Docs, full CI, self-review, merge

- Docs: `docs/framework.md` (how to use keeper-core: add dependency, implement App/Job/Tool, assemble Runtime, migrate/seed, routes, evals; crate map; what's NOT in core); README add "Using Keeper as a framework" section + crate layout; spec/plan reference; production-readiness note.
- `./scripts/ci.sh` → ALL CHECKS PASSED (172+ tests, UI build, smoke, eval 7/7, export).
- Full-branch self-review (no subagent tool): verify Review Focus items, fix Critical/Important with RED→GREEN tests, ledger rulings/deferred minors.
- Cleanup ledger/workspace; `git checkout main && git merge --ff-only framework-extraction && git branch -d framework-extraction`.

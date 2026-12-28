//! Application extension points: [`App`], [`Job`] and [`AppRegistry`].
use crate::auth::Role;
use crate::clock::Clock;
use crate::db::Db;
use crate::evals::{Check, EvalClient};
use crate::model::{ToolCall, ToolSpec};
use crate::policy::{Decision, Policy};
use crate::runtime::AppState;
use crate::store::approvals::Approval;
use crate::tools::{Tool, ToolContext, ToolResult};
use async_trait::async_trait;
use axum::Router;
use axum::http::Method;
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

/// Per-run override supplied by an app for special trigger kinds (e.g. a nightly "dream" run).
#[derive(Clone, Debug)]
pub struct TriggerContext {
    /// Replace the default system prompt entirely.
    pub replace_system: Option<String>,
    /// Advertise only memory-mutating tools (write/delete memory).
    pub memory_tools_only: bool,
    /// Whether model output may be streamed token-by-token to SSE clients.
    pub allow_stream: bool,
}

impl Default for TriggerContext {
    fn default() -> Self {
        TriggerContext {
            replace_system: None,
            memory_tools_only: false,
            allow_stream: true,
        }
    }
}

/// Background task owned by an app (pollers, digest schedulers, etc.). Runtime spawns one loop
/// per job: sleep `interval()`, skip while the kill switch is engaged, then `run(state, now)`.
#[async_trait]
pub trait Job: Send + Sync {
    fn name(&self) -> &'static str;
    fn interval(&self) -> Duration;
    async fn run(&self, state: Arc<AppState>, now: i64) -> anyhow::Result<()>;
}

/// An application built on top of `keeper-core`. Every method has a safe default so apps only
/// implement what they need.
#[async_trait]
pub trait App: Send + Sync {
    fn name(&self) -> &'static str;

    /// Create/upgrade app-owned tables (idempotent).
    async fn migrate(&self, _db: &Db) -> anyhow::Result<()> {
        Ok(())
    }

    /// Seed app defaults once. Apps should guard on their own `meta` key (e.g. `seeded:<name>`)
    /// so restarts never overwrite user data.
    async fn seed(&self, _db: &Db, _clock: &Clock, _data_dir: &Path) -> anyhow::Result<()> {
        Ok(())
    }

    /// Background jobs to spawn with the runtime.
    fn jobs(&self, _state: &Arc<AppState>) -> Vec<Box<dyn Job>> {
        Vec::new()
    }

    /// Merge app HTTP routes into the core router (use `Extension<Arc<AppConfig>>` layers for
    /// app-specific configuration).
    fn routes(&self, router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
        router
    }

    /// Tools contributed to the agent loop.
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        Vec::new()
    }

    /// Extra system-prompt blocks appended to the base prompt on normal runs.
    async fn prompt_blocks(&self, _db: &Db, _now: i64) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }

    /// Per-trigger override (special prompts/tool subsets). First app returning `Some` wins.
    async fn trigger_context(&self, _trigger: &str, _db: &Db, _now: i64) -> Option<TriggerContext> {
        None
    }

    /// Override the required role for specific routes (core rules apply otherwise).
    fn required_role(&self, _method: &Method, _path: &str) -> Option<Role> {
        None
    }

    /// Additional live eval checks for `keeper eval`.
    async fn eval_checks(&self, _client: &EvalClient) -> Vec<Check> {
        Vec::new()
    }

    /// Extra fields merged into `GET /api/evals/summary` (top-level object keys).
    async fn summary(&self, _db: &Db, _now: i64) -> anyhow::Result<Value> {
        Ok(json!({}))
    }

    /// Hook: an approval was decided by a human.
    async fn on_approval_decided(&self, _db: &Db, _actor: &str, _approval: &Approval, _now: i64) {}

    /// Hook: a human edited a memory file (old content differs from new).
    async fn on_memory_written(
        &self,
        _db: &Db,
        _actor: &str,
        _path: &str,
        _old: &str,
        _new: &str,
        _now: i64,
    ) {
    }
}

/// Registry of active apps, stored on `AppState` and used by the runtime, runner, API and evals.
#[derive(Clone, Default)]
pub struct AppRegistry {
    apps: Vec<Arc<dyn App>>,
}

impl AppRegistry {
    pub fn new(apps: Vec<Arc<dyn App>>) -> Self {
        AppRegistry { apps }
    }

    pub fn apps(&self) -> &[Arc<dyn App>] {
        &self.apps
    }

    pub async fn migrate(&self, db: &Db) -> anyhow::Result<()> {
        for app in &self.apps {
            app.migrate(db).await?;
        }
        Ok(())
    }

    pub async fn seed(&self, db: &Db, clock: &Clock, data_dir: &Path) -> anyhow::Result<()> {
        for app in &self.apps {
            app.seed(db, clock, data_dir).await?;
        }
        Ok(())
    }

    pub fn jobs(&self, state: &Arc<AppState>) -> Vec<Box<dyn Job>> {
        self.apps.iter().flat_map(|a| a.jobs(state)).collect()
    }

    pub fn routes(&self, mut router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
        for app in &self.apps {
            router = app.routes(router);
        }
        router
    }

    /// Core builtin tools followed by app-contributed tools.
    pub fn tools(&self) -> Vec<Arc<dyn Tool>> {
        let mut list = crate::tools::core_tools();
        for app in &self.apps {
            list.extend(app.tools());
        }
        list
    }

    pub fn find_tool(&self, name: &str) -> Option<Arc<dyn Tool>> {
        self.tools().into_iter().find(|t| t.spec().name == name)
    }

    /// Tools advertised to the model: memory-only filter (if requested), availability,
    /// policy deny filter (denied tools are hidden entirely).
    pub fn available_specs(&self, policy: &Policy, memory_only: bool) -> Vec<ToolSpec> {
        self.tools()
            .into_iter()
            .filter(|t| !memory_only || t.mutates_memory())
            .filter(|t| t.is_available())
            .map(|t| t.spec())
            .filter(|s| !matches!(policy.evaluate(&s.name), Decision::Deny(_)))
            .collect()
    }

    pub async fn execute_tool(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        match self.find_tool(&call.name) {
            Some(tool) => tool.execute(ctx, call.args.clone()).await,
            None => ToolResult::err(format!("unknown tool: {}", call.name)),
        }
    }

    pub async fn prompt_blocks(&self, db: &Db, now: i64) -> Vec<String> {
        let mut out = Vec::new();
        for app in &self.apps {
            match app.prompt_blocks(db, now).await {
                Ok(mut blocks) => out.append(&mut blocks),
                Err(e) => tracing::warn!(app = app.name(), error = %e, "prompt block failed"),
            }
        }
        out
    }

    pub async fn trigger_context(
        &self,
        trigger: &str,
        db: &Db,
        now: i64,
    ) -> Option<TriggerContext> {
        for app in &self.apps {
            if let Some(ctx) = app.trigger_context(trigger, db, now).await {
                return Some(ctx);
            }
        }
        None
    }

    pub fn required_role(&self, method: &Method, path: &str) -> Option<Role> {
        self.apps.iter().find_map(|a| a.required_role(method, path))
    }

    pub async fn eval_checks(&self, client: &EvalClient) -> Vec<Check> {
        let mut out = Vec::new();
        for app in &self.apps {
            out.extend(app.eval_checks(client).await);
        }
        out
    }

    pub async fn summary(&self, db: &Db, now: i64) -> Value {
        let mut merged = serde_json::Map::new();
        for app in &self.apps {
            if let Ok(Value::Object(m)) = app.summary(db, now).await {
                for (k, v) in m {
                    merged.insert(k, v);
                }
            }
        }
        Value::Object(merged)
    }

    pub async fn approval_decided(&self, db: &Db, actor: &str, approval: &Approval, now: i64) {
        for app in &self.apps {
            app.on_approval_decided(db, actor, approval, now).await;
        }
    }

    pub async fn memory_written(
        &self,
        db: &Db,
        actor: &str,
        path: &str,
        old: &str,
        new: &str,
        now: i64,
    ) {
        for app in &self.apps {
            app.on_memory_written(db, actor, path, old, new, now).await;
        }
    }
}

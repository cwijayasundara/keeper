//! Assistant app tools: workspace notes, external reminders (idempotent side effect), goal
//! tools, sandbox exec, plus the web tools from `keeper-web`.
use crate::goals;
use crate::store::goals as goal_store;
use crate::store::notes;
use async_trait::async_trait;
use keeper_core::model::{ToolCall, ToolSpec};
use keeper_core::store::{memory, outbox};
use keeper_core::tools::{Tool, ToolContext, ToolResult, empty_object, parse_args, spec};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
struct NameArgs {
    name: String,
}

#[derive(Deserialize)]
struct ReminderArgs {
    commitment: String,
    note: String,
}

#[derive(Deserialize)]
struct RecordProgressArgs {
    goal_id: String,
    note: Option<String>,
}

#[derive(Deserialize)]
struct RevisePlanArgs {
    goal_id: String,
    plan: String,
}

#[derive(Deserialize)]
struct EscalateArgs {
    goal_id: String,
    reason: String,
}

#[derive(Deserialize)]
struct SandboxExecArgs {
    command: String,
    timeout_secs: Option<u64>,
}

pub struct ListNotesTool;

#[async_trait]
impl Tool for ListNotesTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "list_notes",
            "List workspace note files that may contain commitments. Returns name and updated_at.",
            empty_object(),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, _call: &ToolCall) -> ToolResult {
        match notes::list(ctx.db).await {
            Ok(list) => ToolResult::ok(serde_json::to_string(&list).unwrap_or_default()),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

pub struct ReadNoteTool;

#[async_trait]
impl Tool for ReadNoteTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "read_note",
            "Read a workspace note by name.",
            json!({
                "type": "object",
                "properties": {"name": {"type": "string"}},
                "required": ["name"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: NameArgs = match parse_args("read_note", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        match notes::get(ctx.db, &args.name).await {
            Ok(Some(content)) => ToolResult::ok(content),
            Ok(None) => ToolResult::err(format!("note not found: {}", args.name)),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

pub struct SendReminderTool;

#[async_trait]
impl Tool for SendReminderTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "send_reminder",
            "Send an external nudge about a commitment. This action may require the user's approval before it runs.",
            json!({
                "type": "object",
                "properties": {"commitment": {"type": "string"}, "note": {"type": "string"}},
                "required": ["commitment", "note"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: ReminderArgs = match parse_args("send_reminder", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        // Exactly-once side effect: the effect key is (run_id, tool_call_id), so a replay
        // after a crash/resume returns the recorded result instead of sending twice.
        let key = format!("{}:{}", ctx.run_id, call.id);
        let now = ctx.clock.now_ms();
        let content = format!("reminder sent for commitment: {}", args.commitment);
        let _w = keeper_core::db::write_guard().await;
        let mut tx = match ctx.db.begin_with("BEGIN IMMEDIATE").await {
            Ok(tx) => tx,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        let inserted = match sqlx::query(
            "INSERT INTO tool_effects(key, tool, run_id, call_id, result, created_at) VALUES(?,?,?,?,?,?)
             ON CONFLICT(key) DO NOTHING",
        )
        .bind(&key)
        .bind("send_reminder")
        .bind(ctx.run_id)
        .bind(&call.id)
        .bind(&content)
        .bind(now)
        .execute(&mut *tx)
        .await
        {
            Ok(r) => r,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        if inserted.rows_affected() == 0 {
            let existing: Option<String> =
                sqlx::query_scalar("SELECT result FROM tool_effects WHERE key=?")
                    .bind(&key)
                    .fetch_optional(&mut *tx)
                    .await
                    .ok()
                    .flatten();
            return ToolResult::ok(existing.unwrap_or(content));
        }
        let record =
            sqlx::query("INSERT INTO sent_reminders(commitment, note, sent_at) VALUES(?,?,?)")
                .bind(&args.commitment)
                .bind(&args.note)
                .bind(now)
                .execute(&mut *tx)
                .await;
        if let Err(e) = record {
            return ToolResult::err(e.to_string());
        }
        if let Err(e) = tx.commit().await {
            return ToolResult::err(e.to_string());
        }
        ToolResult::ok(content)
    }
}

pub struct ListGoalsTool;

#[async_trait]
impl Tool for ListGoalsTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "list_goals",
            "List active goals with their deterministic metric value, target, latest snapshot and on-track status.",
            empty_object(),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, _call: &ToolCall) -> ToolResult {
        let now = ctx.clock.now_ms();
        let goals = match goal_store::list(ctx.db).await {
            Ok(g) => g,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        let mut out = Vec::new();
        for g in goals {
            let current = goals::compute_metric(ctx.db, &g.metric_key, now)
                .await
                .unwrap_or(f64::NAN);
            let latest = goal_store::latest_snapshot(ctx.db, &g.id)
                .await
                .ok()
                .flatten();
            out.push(json!({
                "id": g.id,
                "title": g.title,
                "status": g.status,
                "metric_key": g.metric_key,
                "current": current,
                "target": g.target,
                "comparison": g.comparison,
                "on_track": goals::is_on_track(current, &g.comparison, g.target),
                "latest_snapshot": latest.map(|s| json!({"value": s.value, "taken_at": s.taken_at})),
            }));
        }
        ToolResult::ok(serde_json::to_string(&out).unwrap_or_default())
    }
}

pub struct RecordGoalProgressTool;

#[async_trait]
impl Tool for RecordGoalProgressTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "record_goal_progress",
            "Recompute a goal's deterministic database metric and record a snapshot. The value is computed by the server from the database and cannot be supplied or inflated by you.",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": {"type": "string"},
                    "note": {"type": "string", "description": "short note about why you checked"}
                },
                "required": ["goal_id"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: RecordProgressArgs = match parse_args("record_goal_progress", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let Some(goal) = goal_store::get(ctx.db, &args.goal_id).await.ok().flatten() else {
            return ToolResult::err(format!("goal not found: {}", args.goal_id));
        };
        let now = ctx.clock.now_ms();
        let value = match goals::compute_metric(ctx.db, &goal.metric_key, now).await {
            Ok(v) => v,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        let evidence = json!({"metric": goal.metric_key, "source": "database"});
        if let Err(e) = goal_store::add_snapshot(
            ctx.db,
            &goal.id,
            value,
            evidence,
            Some(ctx.run_id),
            args.note.as_deref(),
            now,
        )
        .await
        {
            return ToolResult::err(e.to_string());
        }
        let track = if goals::is_on_track(value, &goal.comparison, goal.target) {
            "on track"
        } else {
            "OFF TRACK"
        };
        ToolResult::ok(format!(
            "goal '{}': {} = {:.3} (target {} {:.3}) — {}; snapshot recorded",
            goal.title, goal.metric_key, value, goal.comparison, goal.target, track
        ))
    }
}

pub struct RevisePlanTool;

#[async_trait]
impl Tool for RevisePlanTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "revise_plan",
            "Write or replace the plan for a goal in memory (plans/<goal>.md). Use when a goal is off track or the approach changes.",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": {"type": "string"},
                    "plan": {"type": "string", "description": "markdown plan: next steps, owners, dates"}
                },
                "required": ["goal_id", "plan"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: RevisePlanArgs = match parse_args("revise_plan", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let Some(goal) = goal_store::get(ctx.db, &args.goal_id).await.ok().flatten() else {
            return ToolResult::err(format!("goal not found: {}", args.goal_id));
        };
        let short: String = goal.id.chars().take(8).collect();
        let path = format!("plans/{short}.md");
        let content = format!(
            "# Plan — {}\n\n_metric: {} (target {} {:.3})_\n\n{}\n",
            goal.title, goal.metric_key, goal.comparison, goal.target, args.plan
        );
        match memory::put(
            ctx.db,
            &path,
            &content,
            Some(ctx.run_id),
            ctx.clock.now_ms(),
        )
        .await
        {
            Ok(f) => ToolResult::ok(format!("plan updated: {} (v{})", f.path, f.version)),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

pub struct EscalateTool;

#[async_trait]
impl Tool for EscalateTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "escalate",
            "Raise a goal at risk to the user immediately through the outbox (use sparingly, only when the user must decide or act).",
            json!({
                "type": "object",
                "properties": {
                    "goal_id": {"type": "string"},
                    "reason": {"type": "string"}
                },
                "required": ["goal_id", "reason"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: EscalateArgs = match parse_args("escalate", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let Some(goal) = goal_store::get(ctx.db, &args.goal_id).await.ok().flatten() else {
            return ToolResult::err(format!("goal not found: {}", args.goal_id));
        };
        let body = format!("⚠ Goal at risk — {}: {}", goal.title, args.reason);
        match outbox::push(
            ctx.db,
            Some(ctx.run_id),
            ctx.session_id,
            &body,
            ctx.clock.now_ms(),
        )
        .await
        {
            Ok(_) => ToolResult::ok("escalated to user via outbox"),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

pub struct SandboxExecTool;

#[async_trait]
impl Tool for SandboxExecTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "sandbox_exec",
            "Run a shell command in this session's sandbox (isolated external runtime; only offered when a sandbox gateway is configured). Returns exit_code, stdout and stderr (truncated).",
            json!({
                "type": "object",
                "properties": {
                    "command": {"type": "string"},
                    "timeout_secs": {"type": "integer", "minimum": 1, "maximum": 120}
                },
                "required": ["command"]
            }),
        )
    }
    fn is_available(&self) -> bool {
        crate::sandbox::is_configured()
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: SandboxExecArgs = match parse_args("sandbox_exec", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let Some(sb) = crate::sandbox::global() else {
            return ToolResult::err(
                "sandbox is not configured (set KEEPER_SANDBOX_URL / --sandbox-url)",
            );
        };
        let id = crate::sandbox::sandbox_id_for(ctx.session_id);
        let spec = crate::sandbox::spec_for(ctx.policy);
        if let Err(e) = sb.ensure(&id, &spec).await {
            return ToolResult::err(format!("SANDBOX FAILED: {e}"));
        }
        let timeout = args.timeout_secs.unwrap_or(30).clamp(1, 120);
        match sb.exec(&id, &args.command, timeout).await {
            Ok(res) => {
                let redact = |t: &str| -> String {
                    keeper_core::secrets::global()
                        .redact(t)
                        .chars()
                        .take(8000)
                        .collect::<String>()
                };
                ToolResult::ok(format!(
                    "exit_code: {}\nstdout:\n{}\nstderr:\n{}",
                    res.exit_code,
                    redact(&res.stdout),
                    redact(&res.stderr)
                ))
            }
            Err(e) => ToolResult::err(format!("SANDBOX FAILED: {e}")),
        }
    }
}

/// All assistant-app tools (notes, reminders, goals, sandbox) plus the web tools pack.
pub fn assistant_tools() -> Vec<Arc<dyn Tool>> {
    let mut tools: Vec<Arc<dyn Tool>> = vec![
        Arc::new(ListNotesTool),
        Arc::new(ReadNoteTool),
        Arc::new(SendReminderTool),
        Arc::new(ListGoalsTool),
        Arc::new(RecordGoalProgressTool),
        Arc::new(RevisePlanTool),
        Arc::new(EscalateTool),
        Arc::new(SandboxExecTool),
    ];
    tools.extend(keeper_web::web_tools());
    tools
}

#[allow(dead_code)]
fn _unused(_: Value) {}

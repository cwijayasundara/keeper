//! Tool abstraction + core builtin tools (memory files and self-scheduling).
//!
//! App-specific tools live in app crates and are registered through `App::tools()`.
use crate::clock::Clock;
use crate::db::Db;
use crate::model::{ToolCall, ToolSpec};
use crate::policy::Policy;
use crate::store::{memory, timers};
use async_trait::async_trait;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::sync::Arc;

pub struct ToolContext<'a> {
    pub db: &'a Db,
    pub clock: &'a Clock,
    pub run_id: &'a str,
    pub session_id: &'a str,
    pub policy: &'a Policy,
}

#[derive(Debug, Clone)]
pub struct ToolResult {
    pub content: String,
    pub is_error: bool,
}

impl ToolResult {
    pub fn ok(content: impl Into<String>) -> ToolResult {
        ToolResult {
            content: content.into(),
            is_error: false,
        }
    }

    pub fn err(content: impl Into<String>) -> ToolResult {
        let c = content.into();
        let content = if c.starts_with("error:") {
            c
        } else {
            format!("error: {c}")
        };
        ToolResult {
            content,
            is_error: true,
        }
    }
}

/// A single callable tool. Policy allow/ask/deny and approval deferral are handled generically
/// by the runner using `spec().name`; tools only implement execution.
#[async_trait]
pub trait Tool: Send + Sync {
    fn spec(&self) -> ToolSpec;
    /// When false the tool is not advertised to the model and cannot run.
    fn is_available(&self) -> bool {
        true
    }
    /// True for tools that create/modify/delete memory files (used for dream/memory-only runs
    /// and memory-change side effects).
    fn mutates_memory(&self) -> bool {
        false
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult;
}

pub fn empty_object() -> Value {
    json!({"type": "object", "properties": {}})
}

pub fn spec(name: &str, description: &str, parameters: Value) -> ToolSpec {
    ToolSpec {
        name: name.to_string(),
        description: description.to_string(),
        parameters,
    }
}

pub fn parse_args<T: DeserializeOwned>(tool: &str, args: &Value) -> Result<T, ToolResult> {
    serde_json::from_value(args.clone())
        .map_err(|e| ToolResult::err(format!("invalid arguments for {tool}: {e}")))
}

#[derive(Deserialize)]
struct PathArgs {
    path: String,
}

#[derive(Deserialize)]
struct WriteMemoryArgs {
    path: String,
    content: String,
}

#[derive(Deserialize)]
struct FollowupArgs {
    prompt: String,
    in_minutes: i64,
}

#[derive(Deserialize)]
struct RecurringArgs {
    prompt: String,
    cron: String,
}

struct ListMemoryTool;

#[async_trait]
impl Tool for ListMemoryTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "list_memory",
            "List your memory files (path, version, updated_at, bytes).",
            empty_object(),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, _call: &ToolCall) -> ToolResult {
        match memory::list(ctx.db).await {
            Ok(list) => ToolResult::ok(serde_json::to_string(&list).unwrap_or_default()),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

struct ReadMemoryTool;

#[async_trait]
impl Tool for ReadMemoryTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "read_memory",
            "Read a memory file by path, e.g. tasks/pricing.md.",
            json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: PathArgs = match parse_args("read_memory", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        match memory::get(ctx.db, &args.path).await {
            Ok(Some(f)) => ToolResult::ok(f.content),
            Ok(None) => ToolResult::err(format!("memory file not found: {}", args.path)),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

struct WriteMemoryTool;

#[async_trait]
impl Tool for WriteMemoryTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "write_memory",
            "Create or overwrite a memory file (markdown). Use for notes.md, MEMORY.md, and tasks/<commitment>.md progress.",
            json!({
                "type": "object",
                "properties": {"path": {"type": "string"}, "content": {"type": "string"}},
                "required": ["path", "content"]
            }),
        )
    }
    fn mutates_memory(&self) -> bool {
        true
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: WriteMemoryArgs = match parse_args("write_memory", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        match memory::put(
            ctx.db,
            &args.path,
            &args.content,
            Some(ctx.run_id),
            ctx.clock.now_ms(),
        )
        .await
        {
            Ok(f) => ToolResult::ok(format!("wrote {} v{}", f.path, f.version)),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

struct DeleteMemoryTool;

#[async_trait]
impl Tool for DeleteMemoryTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "delete_memory",
            "Delete a memory file that is stale or duplicated.",
            json!({
                "type": "object",
                "properties": {"path": {"type": "string"}},
                "required": ["path"]
            }),
        )
    }
    fn mutates_memory(&self) -> bool {
        true
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: PathArgs = match parse_args("delete_memory", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if !memory::valid_path(&args.path) {
            return ToolResult::err(format!("invalid memory path: {}", args.path));
        }
        match memory::delete(ctx.db, &args.path, Some(ctx.run_id), ctx.clock.now_ms()).await {
            Ok(true) => ToolResult::ok(format!("deleted {}", args.path)),
            Ok(false) => ToolResult::err(format!("memory file not found: {}", args.path)),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

struct ScheduleFollowupTool;

#[async_trait]
impl Tool for ScheduleFollowupTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "schedule_followup",
            "Schedule a one-time follow-up run for yourself on this conversation. The prompt is what you will be woken with.",
            json!({
                "type": "object",
                "properties": {"prompt": {"type": "string"}, "in_minutes": {"type": "integer", "minimum": 1}},
                "required": ["prompt", "in_minutes"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: FollowupArgs = match parse_args("schedule_followup", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        if args.in_minutes < 1 {
            return ToolResult::err(
                "invalid arguments for schedule_followup: in_minutes must be >= 1",
            );
        }
        let now = ctx.clock.now_ms();
        let fire_at = now + args.in_minutes * 60_000;
        let t = timers::NewTimer {
            kind: "followup".into(),
            action: "agent".into(),
            prompt: args.prompt,
            session_id: Some(ctx.session_id.to_string()),
            fire_at,
            cron: None,
            seeded: false,
            created_by_run: Some(ctx.run_id.to_string()),
        };
        match timers::create(ctx.db, t, now).await {
            Ok(_) => ToolResult::ok(format!("follow-up scheduled for {fire_at}")),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

struct ScheduleRecurringTool;

#[async_trait]
impl Tool for ScheduleRecurringTool {
    fn spec(&self) -> ToolSpec {
        spec(
            "schedule_recurring",
            "Create a recurring schedule (cron expression, UTC) that wakes you with a prompt.",
            json!({
                "type": "object",
                "properties": {"prompt": {"type": "string"}, "cron": {"type": "string"}},
                "required": ["prompt", "cron"]
            }),
        )
    }
    async fn execute(&self, ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        let args: RecurringArgs = match parse_args("schedule_recurring", &call.args) {
            Ok(a) => a,
            Err(e) => return e,
        };
        let now = ctx.clock.now();
        let next = match timers::next_cron_after(&args.cron, now) {
            Ok(n) => n,
            Err(e) => return ToolResult::err(e.to_string()),
        };
        let fire_at = next.timestamp_millis();
        let t = timers::NewTimer {
            kind: "schedule".into(),
            action: "agent".into(),
            prompt: args.prompt,
            session_id: Some(ctx.session_id.to_string()),
            fire_at,
            cron: Some(args.cron),
            seeded: false,
            created_by_run: Some(ctx.run_id.to_string()),
        };
        match timers::create(ctx.db, t, ctx.clock.now_ms()).await {
            Ok(_) => ToolResult::ok(format!("schedule created, next fire {fire_at}")),
            Err(e) => ToolResult::err(e.to_string()),
        }
    }
}

/// Builtin framework tools: memory files and self-scheduling.
pub fn core_tools() -> Vec<Arc<dyn Tool>> {
    vec![
        Arc::new(ListMemoryTool),
        Arc::new(ReadMemoryTool),
        Arc::new(WriteMemoryTool),
        Arc::new(DeleteMemoryTool),
        Arc::new(ScheduleFollowupTool),
        Arc::new(ScheduleRecurringTool),
    ]
}

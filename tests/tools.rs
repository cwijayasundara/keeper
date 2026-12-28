use axum::Router;
use axum::routing::get;
use chrono::{TimeZone, Utc};
use keeper::clock::Clock;
use keeper::db::{Db, connect, migrate};
use keeper::model::{ToolCall, ToolSpec};
use keeper::policy::Policy;
use keeper::store::{memory, notes, reminders, timers};
use keeper::tools::{ToolContext, all_specs, execute, memory_only_specs, spec_for};
use serde_json::{Value, json};

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn setup() -> (tempfile::TempDir, Db, Clock, Policy) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    let policy = Policy::default();
    (dir, db, clock, policy)
}

fn call(name: &str, args: Value) -> ToolCall {
    ToolCall {
        id: "c1".into(),
        name: name.into(),
        args,
    }
}

fn spec_names(specs: Vec<ToolSpec>) -> Vec<String> {
    let mut v: Vec<String> = specs.into_iter().map(|s| s.name).collect();
    v.sort();
    v
}

#[test]
fn specs_cover_ten_tools_and_memory_only_subset() {
    assert_eq!(
        spec_names(all_specs()),
        vec![
            "delete_memory",
            "escalate",
            "fetch_url",
            "list_goals",
            "list_memory",
            "list_notes",
            "read_memory",
            "read_note",
            "record_goal_progress",
            "revise_plan",
            "sandbox_exec",
            "schedule_followup",
            "schedule_recurring",
            "send_reminder",
            "web_fetch",
            "web_search",
            "write_memory"
        ]
    );
    assert_eq!(
        spec_names(memory_only_specs()),
        vec!["delete_memory", "write_memory"]
    );
    assert!(spec_for("send_reminder").is_some());
    assert!(spec_for("nonexistent").is_none());
}

#[tokio::test]
async fn unknown_tool_and_bad_args_are_errors() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(&ctx, &call("nope", json!({}))).await;
    assert!(r.is_error && r.content.contains("unknown tool"));
    let r = execute(
        &ctx,
        &call("write_memory", json!({"path": 5, "content": "x"})),
    )
    .await;
    assert!(
        r.is_error && r.content.contains("invalid arguments"),
        "{}",
        r.content
    );
}

#[tokio::test]
async fn memory_and_notes_tools_roundtrip() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &call(
            "write_memory",
            json!({"path": "tasks/x.md", "content": "hello"}),
        ),
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    assert!(r.content.contains("v1"));
    let r = execute(&ctx, &call("read_memory", json!({"path": "tasks/x.md"}))).await;
    assert_eq!(r.content, "hello");
    let r = execute(&ctx, &call("list_memory", json!({}))).await;
    assert!(r.content.contains("tasks/x.md"));
    let r = execute(&ctx, &call("delete_memory", json!({"path": "tasks/x.md"}))).await;
    assert!(!r.is_error);
    let r = execute(&ctx, &call("read_memory", json!({"path": "tasks/x.md"}))).await;
    assert!(r.is_error && r.content.contains("not found"));

    notes::put(&db, "call-with-sam.md", "pricing draft", 1)
        .await
        .unwrap();
    let r = execute(&ctx, &call("list_notes", json!({}))).await;
    assert!(r.content.contains("call-with-sam.md"));
    let r = execute(
        &ctx,
        &call("read_note", json!({"name": "call-with-sam.md"})),
    )
    .await;
    assert_eq!(r.content, "pricing draft");
    let r = execute(&ctx, &call("read_note", json!({"name": "missing.md"}))).await;
    assert!(r.is_error);
    let _ = memory::list(&db).await.unwrap();
}

#[tokio::test]
async fn schedule_tools_create_timers() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &call(
            "schedule_followup",
            json!({"prompt": "check", "in_minutes": 15}),
        ),
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    let t = timers::list(&db).await.unwrap().remove(0);
    assert_eq!(t.kind, "followup");
    assert_eq!(t.fire_at, t0().timestamp_millis() + 900_000);
    assert_eq!(t.session_id.as_deref(), Some("s1"));
    assert_eq!(t.created_by_run.as_deref(), Some("r1"));
    let r = execute(
        &ctx,
        &call("schedule_followup", json!({"prompt": "x", "in_minutes": 0})),
    )
    .await;
    assert!(r.is_error);

    let r = execute(
        &ctx,
        &call(
            "schedule_recurring",
            json!({"prompt": "p", "cron": "*/5 * * * *"}),
        ),
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    let sched = timers::list(&db)
        .await
        .unwrap()
        .into_iter()
        .find(|t| t.kind == "schedule")
        .unwrap();
    assert_eq!(sched.fire_at, t0().timestamp_millis() + 300_000);
    let r = execute(
        &ctx,
        &call(
            "schedule_recurring",
            json!({"prompt": "p", "cron": "bad cron"}),
        ),
    )
    .await;
    assert!(r.is_error);
}

#[tokio::test]
async fn send_reminder_records_row() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &call(
            "send_reminder",
            json!({"commitment": "pricing draft", "note": "nudge Sam"}),
        ),
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    let list = reminders::list(&db, 10).await.unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].commitment, "pricing draft");
    assert_eq!(list[0].note, "nudge Sam");
}

#[tokio::test]
async fn fetch_url_denied_when_not_allowlisted() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &call("fetch_url", json!({"url": "http://example.com/"})),
    )
    .await;
    assert!(
        r.is_error && r.content.contains("egress denied"),
        "{}",
        r.content
    );
}

#[tokio::test]
async fn fetch_url_allows_allowlisted_local_server() {
    let (_d, db, clock, mut policy) = setup().await;
    let app = Router::new().route("/big", get(|| async { "x".repeat(10_000) }));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let url = format!("http://{addr}/big");
    policy.egress.allow_hosts = vec![format!("127.0.0.1:{}", addr.port())];
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(&ctx, &call("fetch_url", json!({"url": url}))).await;
    assert!(!r.is_error, "{}", r.content);
    assert!(r.content.len() <= 8000, "len {}", r.content.len());

    policy.egress.allow_hosts = vec!["127.0.0.1".into()];
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(&ctx, &call("fetch_url", json!({"url": url}))).await;
    assert!(!r.is_error, "{}", r.content);
}

#[tokio::test]
async fn web_search_validates_source_and_query_without_network() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &call("web_search", json!({"query": "x", "source": "duckduckgo"})),
    )
    .await;
    assert!(
        r.is_error && r.content.contains("unknown source"),
        "{}",
        r.content
    );
    let r = execute(&ctx, &call("web_search", json!({"query": "   "}))).await;
    assert!(
        r.is_error && r.content.contains("empty query"),
        "{}",
        r.content
    );
    let r = execute(&ctx, &call("web_search", json!({}))).await;
    assert!(
        r.is_error && r.content.contains("invalid arguments"),
        "{}",
        r.content
    );
}

#[tokio::test]
async fn web_fetch_refuses_private_and_blocked_targets() {
    let (_d, db, clock, policy) = setup().await;
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "s1",
        policy: &policy,
    };
    let r = execute(
        &ctx,
        &call("web_fetch", json!({"url": "http://127.0.0.1/"})),
    )
    .await;
    assert!(
        r.is_error
            && r.content.contains("FETCH REFUSED")
            && r.content.contains("not a public address"),
        "{}",
        r.content
    );
    let r = execute(
        &ctx,
        &call("web_fetch", json!({"url": "https://pastebin.com/raw/x"})),
    )
    .await;
    assert!(
        r.is_error && r.content.contains("blocked destination"),
        "{}",
        r.content
    );
    let r = execute(
        &ctx,
        &call("web_fetch", json!({"url": "file:///etc/passwd"})),
    )
    .await;
    assert!(
        r.is_error && r.content.contains("only http and https"),
        "{}",
        r.content
    );
    let r = execute(&ctx, &call("web_fetch", json!({}))).await;
    assert!(
        r.is_error && r.content.contains("invalid arguments"),
        "{}",
        r.content
    );
}

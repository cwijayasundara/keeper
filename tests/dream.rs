use chrono::{Duration, TimeZone, Utc};
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{Db, connect, migrate};
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, Provider, ToolCall};
use keeper::policy::Policy;
use keeper::store::events::{self, NewEvent, PRIORITY_TIMER};
use keeper::store::{approvals, memory, notes, outbox, runs, sessions};
use serde_json::json;
use std::path::PathBuf;

struct H {
    _dir: tempfile::TempDir,
    db: Db,
    clock: Clock,
    policy: Policy,
    bus: EventBus,
    kill_path: PathBuf,
}

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 3, 0, 0).unwrap()
}

async fn harness() -> H {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    let kill_path = dir.path().join("KILL");
    H {
        _dir: dir,
        db,
        clock: Clock::manual(t0()),
        policy: Policy::default(),
        bus: EventBus::new(1024),
        kill_path,
    }
}

fn deps<'a>(h: &'a H, provider: &'a dyn Provider) -> LoopDeps<'a> {
    LoopDeps {
        db: &h.db,
        clock: &h.clock,
        provider,
        policy: &h.policy,
        kill_path: &h.kill_path,
        bus: &h.bus,
        apps: keeper::apps::all(),
    }
}

async fn enqueue_dream(db: &Db, now: i64) {
    events::enqueue(
        db,
        NewEvent {
            source: "timer".into(),
            kind: "dream".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_TIMER,
            payload: json!({"prompt": "consolidate"}),
            dedupe_key: None,
        },
        now,
    )
    .await
    .unwrap();
}

async fn run_next(h: &H, p: &dyn Provider) -> runs::Run {
    let batch = events::claim_batch(&h.db, h.clock.now_ms())
        .await
        .unwrap()
        .expect("batch");
    run_batch(&deps(h, p), batch).await.unwrap()
}

#[tokio::test]
async fn dream_uses_only_memory_tools_and_writes_no_outbox() {
    let h = harness().await;
    memory::put(&h.db, "notes.md", "dup line\nunique line", None, 1)
        .await
        .unwrap();
    enqueue_dream(&h.db, h.clock.now_ms()).await;
    let p = MockProvider::scripted(vec![
        CompletionResponse::tool_calls(vec![ToolCall {
            id: "w1".into(),
            name: "write_memory".into(),
            args: json!({"path": "notes.md", "content": "merged"}),
        }])
        .into(),
        CompletionResponse::silent().into(),
    ]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.trigger, "dream");
    assert_eq!(run.status, "done");
    assert_eq!(run.outcome.as_deref(), Some("quiet"));
    let mut names: Vec<String> = p.requests()[0]
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    names.sort();
    assert_eq!(names, vec!["delete_memory", "write_memory"]);
    let f = memory::get(&h.db, "notes.md").await.unwrap().unwrap();
    assert_eq!(f.content, "merged");
    assert_eq!(f.version, 2);
    assert_eq!(f.updated_by_run.as_deref(), Some(run.id.as_str()));
    assert!(outbox::list(&h.db, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn dream_digest_includes_recent_activity() {
    let h = harness().await;
    outbox::push(
        &h.db,
        None,
        "main",
        "earlier message",
        t0().timestamp_millis() - 1000,
    )
    .await
    .unwrap();
    approvals::create(
        &h.db,
        "other-session",
        "r0",
        "send_reminder",
        &json!({}),
        t0().timestamp_millis() - 500,
    )
    .await
    .unwrap();
    let old = runs::create(&h.db, "main", "event", t0().timestamp_millis() - 2000)
        .await
        .unwrap();
    runs::finish(
        &h.db,
        &old.id,
        "done",
        Some("messaged"),
        None,
        t0().timestamp_millis() - 1500,
    )
    .await
    .unwrap();
    enqueue_dream(&h.db, h.clock.now_ms()).await;
    let p = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::silent())]);
    let _ = run_next(&h, &p).await;
    let system = &p.requests()[0].system;
    assert!(system.contains("earlier message"), "{system}");
    assert!(system.contains("send_reminder"), "{system}");
    assert!(system.contains("messaged"), "{system}");
}

#[tokio::test]
async fn dream_rejects_non_memory_tool() {
    let h = harness().await;
    notes::put(&h.db, "call-with-sam.md", "pricing draft", 1)
        .await
        .unwrap();
    enqueue_dream(&h.db, h.clock.now_ms()).await;
    let p = MockProvider::scripted(vec![
        CompletionResponse::tool_calls(vec![ToolCall {
            id: "x".into(),
            name: "list_notes".into(),
            args: json!({}),
        }])
        .into(),
        CompletionResponse::silent().into(),
    ]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "done");
    assert_eq!(run.outcome.as_deref(), Some("quiet"));
    let steps = runs::steps(&h.db, &run.id).await.unwrap();
    let tool_step = steps.iter().find(|s| s.kind == "tool").unwrap();
    assert_eq!(tool_step.outcome.as_deref(), Some("error"));
    let hist = sessions::history(&h.db, "main", 20).await.unwrap();
    assert!(
        hist.iter().any(|m| m.role == keeper::model::Role::Tool
            && m.content.contains("unknown tool: list_notes"))
    );
    assert_eq!(
        notes::get(&h.db, "call-with-sam.md")
            .await
            .unwrap()
            .unwrap(),
        "pricing draft"
    );
}

#[tokio::test]
async fn second_dream_digest_starts_after_previous_dream() {
    let h = harness().await;
    outbox::push(
        &h.db,
        None,
        "main",
        "before dream",
        t0().timestamp_millis() - 3_600_000,
    )
    .await
    .unwrap();
    enqueue_dream(&h.db, h.clock.now_ms()).await;
    let p = MockProvider::scripted(vec![
        ScriptedItem::Response(CompletionResponse::silent()),
        ScriptedItem::Response(CompletionResponse::silent()),
    ]);
    let _ = run_next(&h, &p).await;
    h.clock.advance(Duration::hours(1));
    outbox::push(&h.db, None, "main", "after dream", h.clock.now_ms() + 5)
        .await
        .unwrap();
    enqueue_dream(&h.db, h.clock.now_ms()).await;
    let _ = run_next(&h, &p).await;
    let second = &p.requests()[1].system;
    assert!(second.contains("after dream"), "{second}");
    assert!(!second.contains("before dream"), "{second}");
}

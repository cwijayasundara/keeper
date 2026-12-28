use chrono::{TimeZone, Utc};
use keeper::agent::context;
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{Db, connect, migrate};
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, Provider, ToolCall};
use keeper::policy::Policy;
use keeper::store::events::{self, NewEvent, PRIORITY_APPROVAL, PRIORITY_HUMAN};
use keeper::store::runs::{self, NewStep};
use keeper::store::sessions::PendingTool;
use keeper::store::{approvals, memory, notes, outbox, reminders, sessions};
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
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn harness(seed_notes: bool) -> H {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    if seed_notes {
        notes::put(&db, "call-with-sam.md", "send pricing draft", 1)
            .await
            .unwrap();
    }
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

async fn enqueue_msg(db: &Db, text: &str) -> i64 {
    events::enqueue(
        db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_HUMAN,
            payload: json!({"text": text}),
            dedupe_key: None,
        },
        t0().timestamp_millis(),
    )
    .await
    .unwrap()
    .unwrap()
}

async fn run_next(h: &H, provider: &dyn Provider) -> runs::Run {
    let batch = events::claim_batch(&h.db, h.clock.now_ms())
        .await
        .unwrap()
        .expect("batch");
    run_batch(&deps(h, provider), batch).await.unwrap()
}

fn script(items: Vec<ScriptedItem>) -> MockProvider {
    MockProvider::scripted(items)
}

fn tcall(name: &str, args: serde_json::Value) -> ToolCall {
    ToolCall {
        id: format!("id_{name}"),
        name: name.into(),
        args,
    }
}

#[tokio::test]
async fn human_message_produces_outbox_message() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "hello").await;
    let p = script(vec![CompletionResponse::text("Hi there").into()]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "done");
    assert_eq!(run.outcome.as_deref(), Some("messaged"));
    let out = outbox::list(&h.db, 10).await.unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].body, "Hi there");
    assert_eq!(out[0].status, "pending");
    assert!(events::list(&h.db, Some("done"), 10).await.unwrap().len() == 1);
    let steps = runs::steps(&h.db, &run.id).await.unwrap();
    assert_eq!(steps.iter().filter(|s| s.kind == "model").count(), 1);
    assert!(!p.requests().is_empty());
}

#[tokio::test]
async fn empty_final_reply_is_quiet() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "heartbeat").await;
    let p = script(vec![CompletionResponse::silent().into()]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.outcome.as_deref(), Some("quiet"));
    assert!(outbox::list(&h.db, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn tool_flow_and_denied_tool() {
    let h = harness(true).await;
    enqueue_msg(&h.db, "check notes").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![tcall("list_notes", json!({}))]).into(),
        CompletionResponse::text("done").into(),
    ]);
    let run = run_next(&h, &p).await;
    let steps = runs::steps(&h.db, &run.id).await.unwrap();
    assert_eq!(steps[1].kind, "tool");
    assert_eq!(steps[1].outcome.as_deref(), Some("ok"));
    let hist = sessions::history(&h.db, "main", 20).await.unwrap();
    let tool_msg = hist
        .iter()
        .find(|m| m.role == keeper::model::Role::Tool)
        .unwrap();
    assert!(tool_msg.content.contains("call-with-sam.md"));
    assert_eq!(outbox::list(&h.db, 10).await.unwrap()[0].body, "done");

    let mut h2 = harness(true).await;
    h2.policy.tools.deny.push("list_notes".into());
    enqueue_msg(&h2.db, "check notes").await;
    let p2 = script(vec![
        CompletionResponse::tool_calls(vec![tcall("list_notes", json!({}))]).into(),
        CompletionResponse::text("done").into(),
    ]);
    let run2 = run_next(&h2, &p2).await;
    // Denied tools are hidden from the model's tool list entirely.
    assert!(
        p2.requests()[0]
            .tools
            .iter()
            .all(|t| t.name != "list_notes"),
        "denied tool should not be advertised"
    );
    let steps2 = runs::steps(&h2.db, &run2.id).await.unwrap();
    assert_eq!(steps2[1].outcome.as_deref(), Some("denied"));
    let hist2 = sessions::history(&h2.db, "main", 20).await.unwrap();
    let tool_msg2 = hist2
        .iter()
        .find(|m| m.role == keeper::model::Role::Tool)
        .unwrap();
    assert!(
        tool_msg2
            .content
            .starts_with("error: tool denied by policy")
    );
    assert_eq!(run2.outcome.as_deref(), Some("messaged"));
}

#[tokio::test]
async fn unknown_tool_from_model_continues() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "x").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![tcall("nope", json!({}))]).into(),
        CompletionResponse::text("recovered").into(),
    ]);
    let run = run_next(&h, &p).await;
    let steps = runs::steps(&h.db, &run.id).await.unwrap();
    assert_eq!(steps[1].outcome.as_deref(), Some("error"));
    let hist = sessions::history(&h.db, "main", 20).await.unwrap();
    assert!(
        hist.iter()
            .any(|m| m.role == keeper::model::Role::Tool && m.content.contains("unknown tool"))
    );
    assert_eq!(run.status, "done");
    assert_eq!(outbox::list(&h.db, 10).await.unwrap()[0].body, "recovered");
}

#[tokio::test]
async fn max_steps_fails_with_notice() {
    let mut h = harness(false).await;
    h.policy.budgets.max_steps_per_run = 1;
    enqueue_msg(&h.db, "loop").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![tcall("list_notes", json!({}))]).into(),
        CompletionResponse::tool_calls(vec![tcall("list_notes", json!({}))]).into(),
    ]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "failed");
    assert_eq!(run.error.as_deref(), Some("max_steps"));
    let out = outbox::list(&h.db, 10).await.unwrap();
    assert!(out[0].body.contains("Run failed"), "{}", out[0].body);
    assert!(
        events::list(&h.db, Some("pending"), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

#[tokio::test]
async fn budget_exceeded_aborts_with_notice() {
    let mut h = harness(false).await;
    h.policy.budgets.max_model_calls_per_hour = 1;
    let now = h.clock.now_ms();
    let r = runs::create(&h.db, "main", "event", now).await.unwrap();
    runs::append_step(
        &h.db,
        &r.id,
        NewStep {
            kind: "model".into(),
            name: "m".into(),
            input: None,
            output: None,
            outcome: Some("ok".into()),
            duration_ms: 0,
        },
        now,
    )
    .await
    .unwrap();
    runs::finish(&h.db, &r.id, "done", Some("quiet"), None, now)
        .await
        .unwrap();
    enqueue_msg(&h.db, "hi").await;
    let p = script(vec![CompletionResponse::text("never").into()]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "aborted");
    assert_eq!(run.error.as_deref(), Some("budget_exceeded"));
    assert!(
        outbox::list(&h.db, 10).await.unwrap()[0]
            .body
            .contains("Run failed")
    );
    assert!(p.requests().is_empty());
}

#[tokio::test]
async fn provider_error_fails_with_notice() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "hi").await;
    let p = script(vec![ScriptedItem::Error("boom".into())]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "failed");
    assert!(
        run.error.as_deref().unwrap().contains("provider_error"),
        "{:?}",
        run.error
    );
    assert!(
        outbox::list(&h.db, 10).await.unwrap()[0]
            .body
            .contains("boom")
    );
}

#[tokio::test]
async fn kill_switch_mid_run_aborts_and_enqueues_resume() {
    let h = harness(false).await;
    std::fs::write(&h.kill_path, "1").unwrap();
    enqueue_msg(&h.db, "hi").await;
    let p = script(vec![CompletionResponse::text("never").into()]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "aborted");
    assert_eq!(run.error.as_deref(), Some("kill_switch"));
    assert!(p.requests().is_empty());
    let pending = events::list(&h.db, Some("pending"), 10).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].kind, "resume");
    assert_eq!(pending[0].priority, 15);
}

#[tokio::test]
async fn ask_defers_batch_without_executing_prefix() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "do things").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![
            tcall("list_memory", json!({})),
            tcall("send_reminder", json!({"commitment":"c","note":"n"})),
        ])
        .into(),
        CompletionResponse::text("final after approval").into(),
    ]);
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "deferred");
    assert_eq!(run.outcome.as_deref(), Some("deferred"));
    let pend = approvals::pending(&h.db).await.unwrap();
    assert_eq!(pend.len(), 1);
    assert_eq!(pend[0].tool, "send_reminder");
    assert!(reminders::list(&h.db, 10).await.unwrap().is_empty());
    let session = sessions::get(&h.db, "main").await.unwrap().unwrap();
    let pt = PendingTool::load(&session).unwrap().unwrap();
    assert_eq!(pt.deferred_index, 1);
    let steps = runs::steps(&h.db, &run.id).await.unwrap();
    assert_eq!(
        steps
            .iter()
            .filter(|s| s.outcome.as_deref() == Some("deferred"))
            .count(),
        1
    );
    assert_eq!(steps.iter().filter(|s| s.kind == "model").count(), 1);
    assert_eq!(p.requests().len(), 1);
    assert!(
        events::list(&h.db, Some("pending"), 10)
            .await
            .unwrap()
            .is_empty()
    );
}

async fn enqueue_approval_event(db: &Db, approval_id: &str, decision: &str) {
    events::enqueue(
        db,
        NewEvent {
            source: "human".into(),
            kind: "approval_decision".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_APPROVAL,
            payload: json!({"approval_id": approval_id, "decision": decision}),
            dedupe_key: None,
        },
        t0().timestamp_millis(),
    )
    .await
    .unwrap();
}

async fn defer_setup(h: &H) -> (String, MockProvider) {
    enqueue_msg(&h.db, "do things").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![
            tcall("list_memory", json!({})),
            tcall("send_reminder", json!({"commitment":"c","note":"n"})),
        ])
        .into(),
        CompletionResponse::text("final after approval").into(),
    ]);
    let _ = run_next(h, &p).await;
    let ap = approvals::pending(&h.db).await.unwrap().remove(0);
    (ap.id, p)
}

#[tokio::test]
async fn new_event_waits_while_approval_pending() {
    let h = harness(false).await;
    let (ap_id, p) = defer_setup(&h).await;
    // A new human message arrives while the approval is still pending.
    enqueue_msg(&h.db, "hello again").await;
    assert!(
        events::claim_batch(&h.db, h.clock.now_ms())
            .await
            .unwrap()
            .is_none(),
        "a session awaiting approval must not claim non-decision events"
    );
    // Once the user decides, the resume batch carries the decision plus the waiting message.
    approvals::decide(&h.db, &ap_id, "approved", h.clock.now_ms())
        .await
        .unwrap();
    enqueue_approval_event(&h.db, &ap_id, "approved").await;
    let batch = events::claim_batch(&h.db, h.clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    assert!(batch.events.iter().any(|e| e.kind == "approval_decision"));
    assert!(batch.events.iter().any(|e| e.kind == "message"));
    let run = run_batch(&deps(&h, &p), batch).await.unwrap();
    assert_eq!(run.status, "done", "{run:?}");
    assert_eq!(reminders::list(&h.db, 10).await.unwrap().len(), 1);
    // The waiting human message was rendered into history after the tool results (not lost).
    let hist = sessions::history(&h.db, "main", 50).await.unwrap();
    let tool_pos = hist
        .iter()
        .position(|m| m.role == keeper::model::Role::Tool)
        .unwrap();
    let user_pos = hist
        .iter()
        .position(|m| m.content == "hello again")
        .unwrap();
    assert!(
        tool_pos < user_pos,
        "tool results must precede the new user message"
    );
    assert!(
        events::claim_batch(&h.db, h.clock.now_ms())
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn approve_executes_prefix_and_gated_tool_once() {
    let h = harness(false).await;
    let (ap_id, p) = defer_setup(&h).await;
    approvals::decide(&h.db, &ap_id, "approved", h.clock.now_ms())
        .await
        .unwrap();
    enqueue_approval_event(&h.db, &ap_id, "approved").await;
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "done", "{run:?}");
    assert_eq!(reminders::list(&h.db, 10).await.unwrap().len(), 1);
    assert_eq!(
        outbox::list(&h.db, 10).await.unwrap()[0].body,
        "final after approval"
    );
    let session = sessions::get(&h.db, "main").await.unwrap().unwrap();
    assert!(PendingTool::load(&session).unwrap().is_none());
    let hist = sessions::history(&h.db, "main", 50).await.unwrap();
    let tool_contents: Vec<String> = hist
        .iter()
        .filter(|m| m.role == keeper::model::Role::Tool)
        .map(|m| m.content.clone())
        .collect();
    assert!(
        tool_contents.iter().any(|c| c.contains("reminder sent")),
        "{tool_contents:?}"
    );
    assert_eq!(p.requests().len(), 2);
}

#[tokio::test]
async fn deny_returns_denied_tool_result() {
    let h = harness(false).await;
    let (ap_id, p) = defer_setup(&h).await;
    approvals::decide(&h.db, &ap_id, "denied", h.clock.now_ms())
        .await
        .unwrap();
    enqueue_approval_event(&h.db, &ap_id, "denied").await;
    let run = run_next(&h, &p).await;
    assert_eq!(run.status, "done");
    assert!(reminders::list(&h.db, 10).await.unwrap().is_empty());
    let hist = sessions::history(&h.db, "main", 50).await.unwrap();
    assert!(
        hist.iter()
            .any(|m| m.role == keeper::model::Role::Tool && m.content.contains("denied by user"))
    );
    assert_eq!(
        outbox::list(&h.db, 10).await.unwrap()[0].body,
        "final after approval"
    );
    let steps = runs::steps(&h.db, &run.id).await.unwrap();
    assert!(steps.iter().any(|s| s.outcome.as_deref() == Some("denied")));
}

#[tokio::test]
async fn second_ask_after_resume_defers_again() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "two nudges").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![
            ToolCall {
                id: "a".into(),
                name: "send_reminder".into(),
                args: json!({"commitment":"c1","note":"n1"}),
            },
            ToolCall {
                id: "b".into(),
                name: "send_reminder".into(),
                args: json!({"commitment":"c2","note":"n2"}),
            },
        ])
        .into(),
        CompletionResponse::text("all done").into(),
    ]);
    let run1 = run_next(&h, &p).await;
    assert_eq!(run1.status, "deferred");
    let ap1 = approvals::pending(&h.db).await.unwrap().remove(0);
    approvals::decide(&h.db, &ap1.id, "approved", h.clock.now_ms())
        .await
        .unwrap();
    enqueue_approval_event(&h.db, &ap1.id, "approved").await;
    let run2 = run_next(&h, &p).await;
    assert_eq!(run2.status, "deferred");
    assert_eq!(reminders::list(&h.db, 10).await.unwrap().len(), 1);
    let ap2 = approvals::pending(&h.db).await.unwrap().remove(0);
    assert_ne!(ap1.id, ap2.id);
    let session = sessions::get(&h.db, "main").await.unwrap().unwrap();
    let pt = PendingTool::load(&session).unwrap().unwrap();
    assert_eq!(pt.deferred_index, 0);
    assert_eq!(pt.calls.len(), 1);
    approvals::decide(&h.db, &ap2.id, "approved", h.clock.now_ms())
        .await
        .unwrap();
    enqueue_approval_event(&h.db, &ap2.id, "approved").await;
    let run3 = run_next(&h, &p).await;
    assert_eq!(run3.status, "done");
    assert_eq!(reminders::list(&h.db, 10).await.unwrap().len(), 2);
    assert_eq!(outbox::list(&h.db, 10).await.unwrap()[0].body, "all done");
}

#[tokio::test]
async fn later_human_message_preempts_and_is_answered_first() {
    let h = harness(false).await;
    enqueue_msg(&h.db, "first").await;
    let p = script(vec![
        CompletionResponse::text("answer to second").into(),
        CompletionResponse::text("resumed background work").into(),
    ]);
    let batch = events::claim_batch(&h.db, h.clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    // While a run is in flight for the session, a new message waits in the inbox (not claimed).
    let running = runs::create(&h.db, "main", "event", h.clock.now_ms())
        .await
        .unwrap();
    enqueue_msg(&h.db, "second").await;
    assert!(
        events::claim_batch(&h.db, h.clock.now_ms())
            .await
            .unwrap()
            .is_none()
    );
    runs::finish(
        &h.db,
        &running.id,
        "done",
        Some("quiet"),
        None,
        h.clock.now_ms(),
    )
    .await
    .unwrap();

    // The first run is preempted before its model call because a newer human message is pending.
    let run1 = run_batch(&deps(&h, &p), batch).await.unwrap();
    assert_eq!(run1.status, "aborted");
    assert_eq!(run1.error.as_deref(), Some("preempted"));
    assert!(
        p.requests().is_empty(),
        "preempted run should not call the model"
    );

    // The newer human message is claimed on its own and answered first.
    let next = events::claim_batch(&h.db, h.clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.events.len(), 1);
    let run2 = run_batch(&deps(&h, &p), next).await.unwrap();
    assert_eq!(run2.outcome.as_deref(), Some("messaged"));
    assert_eq!(
        outbox::list(&h.db, 10).await.unwrap()[0].body,
        "answer to second"
    );

    // The preempted run continues from persisted history via its resume event.
    let resume = events::claim_batch(&h.db, h.clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resume.events.len(), 1);
    assert_eq!(resume.events[0].kind, "resume");
    assert_eq!(resume.events[0].priority, 15);
    let run3 = run_batch(&deps(&h, &p), resume).await.unwrap();
    assert_eq!(run3.status, "done");
    assert_eq!(
        outbox::list(&h.db, 10).await.unwrap()[0].body,
        "resumed background work"
    );
}

#[tokio::test]
async fn runner_publishes_lifecycle_events_and_names_tool_messages() {
    let h = harness(true).await;
    let mut rx = h.bus.subscribe();
    enqueue_msg(&h.db, "check notes").await;
    let p = script(vec![
        CompletionResponse::tool_calls(vec![tcall("list_notes", json!({}))]).into(),
        CompletionResponse::text("done").into(),
    ]);
    let run = run_next(&h, &p).await;
    let mut kinds = vec![];
    let mut finished_payload = None;
    while let Ok(ev) = rx.try_recv() {
        if ev.kind == "run_finished" {
            finished_payload = Some(ev.payload.clone());
        }
        kinds.push(ev.kind);
    }
    assert!(kinds.contains(&"run_started".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"step".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"run_finished".to_string()), "{kinds:?}");
    let fp = finished_payload.unwrap();
    assert_eq!(fp["status"], "done");
    assert_eq!(fp["outcome"], "messaged");
    let hist = sessions::history(&h.db, "main", 50).await.unwrap();
    let tool_msg = hist
        .iter()
        .find(|m| m.role == keeper::model::Role::Tool)
        .unwrap();
    assert_eq!(tool_msg.tool_call_id.as_deref(), Some("id_list_notes"));
    assert_eq!(tool_msg.tool_name.as_deref(), Some("list_notes"));
    let _ = run;

    enqueue_msg(&h.db, "remember").await;
    let p2 = script(vec![
        CompletionResponse::tool_calls(vec![tcall(
            "write_memory",
            json!({"path":"notes.md","content":"likes brevity"}),
        )])
        .into(),
        CompletionResponse::text("saved").into(),
    ]);
    let _ = run_next(&h, &p2).await;
    let mut kinds2 = vec![];
    while let Ok(ev) = rx.try_recv() {
        kinds2.push(ev.kind);
    }
    assert!(kinds2.contains(&"memory_changed".to_string()), "{kinds2:?}");
    assert_eq!(
        memory::get(&h.db, "notes.md")
            .await
            .unwrap()
            .unwrap()
            .content,
        "likes brevity"
    );
    let _ = context::HISTORY_LIMIT;
}

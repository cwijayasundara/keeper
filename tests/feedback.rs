use chrono::{TimeZone, Utc};
use keeper::agent::dream;
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::api;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::CompletionResponse;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::dispatcher::dispatch_pending;
use keeper::runtime::{AppState, worker::worker_tick};
use keeper::store::goals::{self as goal_store, NewGoal};
use keeper::store::runs::NewStep;
use keeper::store::{approvals, audit, feedback, memory, outbox, runs, sessions};
use serde_json::{Value, json};
use std::sync::Arc;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn setup() -> (tempfile::TempDir, Arc<AppState>, String, reqwest::Client) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::for_data_dir(dir.path())
    };
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg),
        bus: EventBus::new(256),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: keeper::apps::all(),
    });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (dir, state, format!("http://{addr}"), reqwest::Client::new())
}

async fn j(resp: reqwest::Response) -> Value {
    let st = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("non-json ({st}): {text}"))
}

#[tokio::test]
async fn outbox_feedback_flow_records_signals_and_moves_the_metric() {
    let (_d, state, base, c) = setup().await;
    let now = t0().timestamp_millis();
    let m1 = outbox::push(&state.db, None, "main", "first message", now)
        .await
        .unwrap();
    let m2 = outbox::push(&state.db, None, "main", "second message", now)
        .await
        .unwrap();
    dispatch_pending(&state.db, &state.bus, now, &Default::default())
        .await
        .unwrap();
    // pushed after dispatch: still pending, so feedback must be refused
    let pending = outbox::push(&state.db, None, "main", "not delivered yet", now)
        .await
        .unwrap();

    let r = c
        .post(format!("{base}/api/outbox/{m1}/feedback"))
        .json(&json!({"signal":"acted"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let item = j(r).await;
    assert_eq!(item["feedback"], "acted");
    assert_eq!(item["feedback_by"], "local");
    let item2 = j(c
        .post(format!("{base}/api/outbox/{m2}/feedback"))
        .json(&json!({"signal":"dismissed"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(item2["feedback"], "dismissed");

    // invalid signal, undelivered message, unknown id
    assert_eq!(
        c.post(format!("{base}/api/outbox/{m1}/feedback"))
            .json(&json!({"signal":"meh"}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        400
    );
    assert_eq!(
        c.post(format!("{base}/api/outbox/{pending}/feedback"))
            .json(&json!({"signal":"acted"}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        400
    );
    assert_eq!(
        c.post(format!("{base}/api/outbox/999999/feedback"))
            .json(&json!({"signal":"acted"}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );

    // listing includes feedback fields
    let list = j(c
        .get(format!("{base}/api/outbox?status=all"))
        .send()
        .await
        .unwrap())
    .await;
    assert!(
        list.as_array()
            .unwrap()
            .iter()
            .any(|o| o["id"] == m1 && o["feedback"] == "acted")
    );

    // new deterministic goal metric: acted / (acted + dismissed)
    assert!(keeper::goals::metric_def("acted_on_ratio").is_some());
    let ratio = keeper::goals::compute_metric(&state.db, "acted_on_ratio", now)
        .await
        .unwrap();
    assert!((ratio - 0.5).abs() < 1e-9, "ratio {ratio}");

    // feedback + audit rows recorded
    let fb = feedback::list_since(&state.db, 0, 50).await.unwrap();
    assert_eq!(
        fb.iter().filter(|f| f.kind == "message_feedback").count(),
        2
    );
    let audit_entries = audit::list(&state.db, 50).await.unwrap();
    assert_eq!(
        audit_entries
            .iter()
            .filter(|a| a.action == "outbox.feedback")
            .count(),
        2
    );

    // re-rating replaces the signal and adds a new feedback row
    c.post(format!("{base}/api/outbox/{m1}/feedback"))
        .json(&json!({"signal":"dismissed"}))
        .send()
        .await
        .unwrap();
    let ratio = keeper::goals::compute_metric(&state.db, "acted_on_ratio", now)
        .await
        .unwrap();
    assert_eq!(ratio, 0.0);
    assert_eq!(
        feedback::list_since(&state.db, 0, 50)
            .await
            .unwrap()
            .iter()
            .filter(|f| f.kind == "message_feedback")
            .count(),
        3
    );
}

#[tokio::test]
async fn memory_edits_and_approval_decisions_are_feedback() {
    let (_d, state, base, c) = setup().await;
    memory::put(&state.db, "notes.md", "v1 content", None, 0)
        .await
        .unwrap();
    let r = c
        .put(format!("{base}/api/memory/file"))
        .json(&json!({"path":"notes.md","content":"v2 content"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let fb = feedback::list_since(&state.db, 0, 50).await.unwrap();
    let edit = fb
        .iter()
        .find(|f| f.kind == "memory_edit")
        .expect("memory_edit feedback");
    assert_eq!(edit.target.as_deref(), Some("notes.md"));
    let detail = edit.detail.as_deref().unwrap();
    assert!(
        detail.contains("v1 content") && detail.contains("v2 content"),
        "{detail}"
    );

    // saving identical content is not a correction
    c.put(format!("{base}/api/memory/file"))
        .json(&json!({"path":"notes.md","content":"v2 content"}))
        .send()
        .await
        .unwrap();
    assert_eq!(
        feedback::list_since(&state.db, 0, 50)
            .await
            .unwrap()
            .iter()
            .filter(|f| f.kind == "memory_edit")
            .count(),
        1
    );

    // approval decisions are feedback too
    let ap = approvals::create(&state.db, "main", "r1", "send_reminder", &json!({}), 1)
        .await
        .unwrap();
    let r = c
        .post(format!("{base}/api/approvals/{}", ap.id))
        .json(&json!({"decision":"denied"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let fb = feedback::list_since(&state.db, 0, 50).await.unwrap();
    let dec = fb
        .iter()
        .find(|f| f.kind == "approval_decision")
        .expect("approval feedback");
    assert_eq!(dec.target.as_deref(), Some("send_reminder"));
    assert!(dec.detail.as_deref().unwrap().contains("denied"));
}

#[tokio::test]
async fn dream_digest_includes_recent_feedback() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", 0)
        .await
        .unwrap();
    let now = t0().timestamp_millis();
    feedback::record(
        &db,
        Some("alice"),
        "memory_edit",
        Some("notes.md"),
        json!({"old":"likes long mails","new":"prefers short nudges"}),
        now - 10,
    )
    .await
    .unwrap();
    feedback::record(
        &db,
        Some("bob"),
        "message_feedback",
        Some("7"),
        json!({"signal":"acted"}),
        now - 9,
    )
    .await
    .unwrap();
    feedback::record(
        &db,
        Some("bob"),
        "message_feedback",
        Some("8"),
        json!({"signal":"dismissed"}),
        now - 8,
    )
    .await
    .unwrap();

    let prompt = dream::dream_prompt(&db, now).await.unwrap();
    assert!(prompt.contains("# Recent user feedback"), "{prompt}");
    assert!(prompt.contains("memory_edit"), "{prompt}");
    assert!(prompt.contains("notes.md"), "{prompt}");
    assert!(prompt.contains("prefers short nudges"), "{prompt}");
    assert!(prompt.contains("message_feedback"), "{prompt}");
    assert!(prompt.contains("dismissed"), "{prompt}");
    assert!(
        prompt.contains("fold the lessons into notes.md"),
        "{prompt}"
    );
}

#[tokio::test]
async fn evals_summary_reports_outcomes_tools_engagement_cost_and_goals() {
    let (_d, state, base, c) = setup().await;
    let now = t0().timestamp_millis();
    let clock = Clock::manual(t0());
    let policy = Policy::default();
    let bus = EventBus::new(64);
    let kill = state.config.data_dir.join("KILL");
    let mock = MockProvider::scripted(vec![
        ScriptedItem::Response(CompletionResponse::text("hi there")),
        ScriptedItem::Response(CompletionResponse::text("done")),
    ]);
    // a run with one good tool call and one unknown tool call (tool error)
    keeper::store::events::enqueue(
        &state.db,
        keeper::store::events::NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: 10,
            payload: json!({"text":"hello"}),
            dedupe_key: None,
        },
        now,
    )
    .await
    .unwrap();
    let batch = keeper::store::events::claim_batch(&state.db, now)
        .await
        .unwrap()
        .unwrap();
    let deps = LoopDeps {
        db: &state.db,
        clock: &clock,
        provider: &mock,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
        apps: keeper::apps::all(),
    };
    let _ = run_batch(&deps, batch).await.unwrap();
    let _ = mock;
    // record one successful tool step and one error step for a second run
    let r2 = runs::create(&state.db, "main", "event", now).await.unwrap();
    runs::append_step(
        &state.db,
        &r2.id,
        NewStep {
            kind: "tool".into(),
            name: "list_notes".into(),
            input: None,
            output: None,
            outcome: Some("ok".into()),
            duration_ms: 1,
        },
        now,
    )
    .await
    .unwrap();
    runs::append_step(
        &state.db,
        &r2.id,
        NewStep {
            kind: "tool".into(),
            name: "nope".into(),
            input: None,
            output: None,
            outcome: Some("error".into()),
            duration_ms: 1,
        },
        now,
    )
    .await
    .unwrap();
    runs::finish(&state.db, &r2.id, "done", Some("messaged"), None, now)
        .await
        .unwrap();

    dispatch_pending(&state.db, &state.bus, now, &Default::default())
        .await
        .unwrap();
    let delivered = outbox::list(&state.db, 10).await.unwrap();
    let first_id = delivered.last().unwrap().id;
    c.post(format!("{base}/api/outbox/{first_id}/feedback"))
        .json(&json!({"signal":"acted"}))
        .send()
        .await
        .unwrap();

    // goal: commitments_tracked (currently 0 → off track); add a task file → on track
    goal_store::create(
        &state.db,
        NewGoal {
            title: "Track commitments".into(),
            description: None,
            metric_key: "commitments_tracked".into(),
            target: 1.0,
            comparison: "gte".into(),
            horizon: None,
        },
        now,
    )
    .await
    .unwrap();

    let sum = j(c
        .get(format!("{base}/api/evals/summary"))
        .send()
        .await
        .unwrap())
    .await;
    assert!(sum["runs"]["total"].as_i64().unwrap() >= 2, "{sum}");
    assert!(sum["runs"]["messaged"].as_i64().unwrap() >= 1);
    assert_eq!(sum["tools"]["errors"], 1);
    assert!(sum["tools"]["error_rate"].as_f64().unwrap() > 0.0);
    assert_eq!(sum["feedback"]["acted"], 1);
    assert_eq!(sum["feedback"]["acted_on_ratio"], 1.0);
    assert!(sum["cost"].get("usd_total").is_some());
    assert_eq!(sum["goals"]["active"], 1);
    assert_eq!(sum["goals"]["off_track"], 1);

    memory::put(&state.db, "tasks/a.md", "# A", None, 0)
        .await
        .unwrap();
    let sum = j(c
        .get(format!("{base}/api/evals/summary"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(sum["goals"]["on_track"], 1);
    assert_eq!(sum["goals"]["off_track"], 0);
    let _ = worker_tick(&state).await;
}

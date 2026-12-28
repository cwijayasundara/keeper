use chrono::{TimeZone, Utc};
use keeper::agent::context;
use keeper::api;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{Db, connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, ToolCall};
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::store::goals::{self as goal_store, NewGoal};
use keeper::store::{approvals, memory, outbox, sessions};
use keeper::tools::{ToolContext, execute};
use serde_json::{Value, json};
use std::sync::Arc;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    (dir, db)
}

#[tokio::test]
async fn metrics_are_deterministic_and_goals_track_them() {
    let (_d, db) = db().await;
    let now = t0().timestamp_millis();
    let g = goal_store::create(
        &db,
        NewGoal {
            title: "Track every commitment".into(),
            description: None,
            metric_key: "commitments_tracked".into(),
            target: 2.0,
            comparison: "gte".into(),
            horizon: None,
        },
        now,
    )
    .await
    .unwrap();
    assert_eq!(
        keeper::goals::compute_metric(&db, "commitments_tracked", now)
            .await
            .unwrap(),
        0.0
    );
    assert!(!keeper::goals::is_on_track(0.0, "gte", 2.0));

    memory::put(&db, "tasks/a.md", "# A", None, now)
        .await
        .unwrap();
    memory::put(&db, "tasks/b.md", "# B", None, now)
        .await
        .unwrap();
    memory::put(&db, "notes.md", "# notes", None, now)
        .await
        .unwrap();
    let v = keeper::goals::compute_metric(&db, "commitments_tracked", now)
        .await
        .unwrap();
    assert_eq!(v, 2.0, "only tasks/*.md count");
    assert!(keeper::goals::is_on_track(v, "gte", 2.0));

    // quiet_ratio = quiet / (quiet + messaged) over finished runs
    for (i, outcome) in ["quiet", "quiet", "messaged"].iter().enumerate() {
        sqlx::query("INSERT INTO runs(id,session_id,trigger,status,outcome,started_at,ended_at) VALUES(?,'main','event','done',?,0,0)")
            .bind(format!("r{i}"))
            .bind(outcome)
            .execute(&db)
            .await
            .unwrap();
    }
    let ratio = keeper::goals::compute_metric(&db, "quiet_ratio", now)
        .await
        .unwrap();
    assert!((ratio - 2.0 / 3.0).abs() < 1e-9, "ratio {ratio}");

    // approval_acceptance_rate uses decided approvals
    let a = approvals::create(&db, "main", "r1", "send_reminder", &json!({}), now)
        .await
        .unwrap();
    let b = approvals::create(&db, "main", "r1", "send_reminder", &json!({}), now + 1)
        .await
        .unwrap();
    approvals::decide(&db, &a.id, "approved", now + 2)
        .await
        .unwrap();
    approvals::decide(&db, &b.id, "denied", now + 3)
        .await
        .unwrap();
    assert_eq!(
        keeper::goals::compute_metric(&db, "approval_acceptance_rate", now)
            .await
            .unwrap(),
        0.5
    );
    assert!(
        keeper::goals::compute_metric(&db, "nope", now)
            .await
            .is_err()
    );

    // goals block reflects the goal and current status
    let block = keeper::goals::goals_block(&db, now).await.unwrap();
    assert!(block.contains("Track every commitment"), "{block}");
    assert!(block.contains("commitments_tracked"), "{block}");
    assert!(block.contains("on track"), "{block}");
    assert_eq!(g.metric_key, "commitments_tracked");
}

#[tokio::test]
async fn goal_tools_record_what_the_database_says_and_plan_and_escalate() {
    let (_d, db) = db().await;
    let now = t0().timestamp_millis();
    let clock = Clock::manual(t0());
    let policy = Policy::default();
    let g = goal_store::create(
        &db,
        NewGoal {
            title: "Track every commitment".into(),
            description: None,
            metric_key: "commitments_tracked".into(),
            target: 2.0,
            comparison: "gte".into(),
            horizon: None,
        },
        now,
    )
    .await
    .unwrap();
    memory::put(&db, "tasks/a.md", "# A", None, now)
        .await
        .unwrap();
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "run1",
        session_id: "main",
        policy: &policy,
    };

    // The model cannot supply/inflate the value: any "value" argument is ignored; the server computes it.
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c1".into(),
            name: "record_goal_progress".into(),
            args: json!({"goal_id": g.id, "value": 9999, "note": "weekly review"}),
        },
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    assert!(r.content.contains("= 1.000"), "{}", r.content);
    assert!(r.content.contains("OFF TRACK"), "{}", r.content);
    let snap = goal_store::latest_snapshot(&db, &g.id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(snap.value, 1.0);
    assert_eq!(snap.run_id.as_deref(), Some("run1"));
    assert!(snap.evidence.unwrap().contains("database"));

    let r = execute(
        &ctx,
        &ToolCall {
            id: "c2".into(),
            name: "list_goals".into(),
            args: json!({}),
        },
    )
    .await;
    assert!(!r.is_error);
    let listed: Value = serde_json::from_str(&r.content).unwrap();
    assert_eq!(listed[0]["metric_key"], "commitments_tracked");
    assert_eq!(listed[0]["current"], 1.0);
    assert_eq!(listed[0]["on_track"], false);

    let r = execute(
        &ctx,
        &ToolCall {
            id: "c3".into(),
            name: "revise_plan".into(),
            args: json!({"goal_id": g.id, "plan": "- write tasks for the remaining commitment"}),
        },
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    let path = format!("plans/{}.md", &g.id[..8]);
    let f = memory::get(&db, &path)
        .await
        .unwrap()
        .expect("plan memory file");
    assert!(f.content.contains("Track every commitment"));
    assert!(
        f.content
            .contains("write tasks for the remaining commitment")
    );

    let r = execute(
        &ctx,
        &ToolCall {
            id: "c4".into(),
            name: "escalate".into(),
            args: json!({"goal_id": g.id, "reason": "two commitments have no owner"}),
        },
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    let msgs = outbox::list(&db, 5).await.unwrap();
    assert!(
        msgs.iter()
            .any(|m| m.body.contains("Goal at risk") && m.body.contains("no owner"))
    );

    // unknown goal ids are tool errors, not crashes
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c5".into(),
            name: "record_goal_progress".into(),
            args: json!({"goal_id": "nope"}),
        },
    )
    .await;
    assert!(r.is_error && r.content.contains("goal not found"));
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c6".into(),
            name: "revise_plan".into(),
            args: json!({"goal_id": "nope", "plan": "x"}),
        },
    )
    .await;
    assert!(r.is_error);
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c7".into(),
            name: "escalate".into(),
            args: json!({"goal_id": "nope", "reason": "x"}),
        },
    )
    .await;
    assert!(r.is_error);
}

#[tokio::test]
async fn goal_context_is_injected_and_dream_does_not_get_goal_tools() {
    let (_d, db) = db().await;
    let now = t0().timestamp_millis();
    let clock = Clock::manual(t0());
    goal_store::create(
        &db,
        NewGoal {
            title: "Speak only when it matters".into(),
            description: None,
            metric_key: "quiet_ratio".into(),
            target: 0.5,
            comparison: "gte".into(),
            horizon: None,
        },
        now,
    )
    .await
    .unwrap();
    let block = format!(
        "# Goals (deterministic metrics)\n{}\n",
        keeper::goals::goals_block(&db, now).await.unwrap()
    );
    let prompt = context::system_prompt(now, "mem", None, &block);
    assert!(
        prompt.contains("# Goals (deterministic metrics)"),
        "{prompt}"
    );
    assert!(prompt.contains("Speak only when it matters"), "{prompt}");
    assert!(prompt.contains("record_goal_progress"), "{prompt}");

    // a normal run advertises goal tools; a dream run only gets memory tools
    let policy = Policy::default();
    let bus = EventBus::new(64);
    let kill = std::env::temp_dir().join(format!("keeper-goals-kill-{}", uuid::Uuid::new_v4()));
    let mock = MockProvider::scripted(vec![
        ScriptedItem::Response(CompletionResponse::text("noted")),
        ScriptedItem::Response(CompletionResponse::silent()),
    ]);
    let deps = keeper::agent::runner::LoopDeps {
        db: &db,
        clock: &clock,
        provider: &mock,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
        apps: keeper::apps::all(),
    };
    keeper::store::events::enqueue(
        &db,
        keeper::store::events::NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: 10,
            payload: json!({"text":"status?"}),
            dedupe_key: None,
        },
        now,
    )
    .await
    .unwrap();
    let batch = keeper::store::events::claim_batch(&db, now)
        .await
        .unwrap()
        .unwrap();
    let _ = keeper::agent::runner::run_batch(&deps, batch)
        .await
        .unwrap();
    let names: Vec<String> = mock.requests()[0]
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert!(names.contains(&"list_goals".to_string()));
    assert!(names.contains(&"record_goal_progress".to_string()));

    keeper::store::events::enqueue(
        &db,
        keeper::store::events::NewEvent {
            source: "timer".into(),
            kind: "dream".into(),
            session_id: Some("main".into()),
            priority: 30,
            payload: json!({"prompt":"dream"}),
            dedupe_key: None,
        },
        now,
    )
    .await
    .unwrap();
    let batch = keeper::store::events::claim_batch(&db, now)
        .await
        .unwrap()
        .unwrap();
    let _ = keeper::agent::runner::run_batch(&deps, batch)
        .await
        .unwrap();
    let dream_tools: Vec<String> = mock.requests()[1]
        .tools
        .iter()
        .map(|t| t.name.clone())
        .collect();
    assert_eq!(dream_tools.len(), 2);
    assert!(dream_tools.contains(&"write_memory".to_string()));
}

#[tokio::test]
async fn goals_api_create_list_snapshot_status_and_audit() {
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
        bus: EventBus::new(128),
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
    let base = format!("http://{addr}");
    let c = reqwest::Client::new();

    let list: Value = c
        .get(format!("{base}/api/goals"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(list["goals"].as_array().unwrap().len(), 0);
    assert!(
        list["available_metrics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|m| m["key"] == "commitments_tracked")
    );

    // unknown metric rejected
    let bad = c
        .post(format!("{base}/api/goals"))
        .json(&json!({"title":"x","metric_key":"does_not_exist","target":1}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status().as_u16(), 400);

    let g: Value = c
        .post(format!("{base}/api/goals"))
        .json(&json!({"title":"Track every commitment","metric_key":"commitments_tracked","target":1,"description":"tasks"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let gid = g["id"].as_str().unwrap().to_string();
    assert_eq!(g["status"], "active");
    assert_eq!(g["current"], 0.0);
    assert_eq!(g["on_track"], false);

    memory::put(&state.db, "tasks/a.md", "# A", None, 0)
        .await
        .unwrap();
    let snap: Value = c
        .post(format!("{base}/api/goals/{gid}/snapshot"))
        .json(&json!({"note":"manual check"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(snap["value"], 1.0);
    assert_eq!(snap["on_track"], true);

    let detail: Value = c
        .get(format!("{base}/api/goals/{gid}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(detail["current"], 1.0);
    assert_eq!(detail["snapshots"].as_array().unwrap().len(), 1);

    let paused: Value = c
        .post(format!("{base}/api/goals/{gid}/status"))
        .json(&json!({"status":"paused"}))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(paused["status"], "paused");
    let bad = c
        .post(format!("{base}/api/goals/{gid}/status"))
        .json(&json!({"status":"weird"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status().as_u16(), 400);

    let audit: Value = c
        .get(format!("{base}/api/audit"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    assert!(actions.contains(&"goal.created"), "{actions:?}");
    assert!(actions.contains(&"goal.snapshot_recorded"), "{actions:?}");
    assert!(actions.contains(&"goal.status_changed"), "{actions:?}");
}

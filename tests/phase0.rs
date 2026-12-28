use chrono::{TimeZone, Utc};
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::api;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::{Config, ProviderKind};
use keeper::db::{backup, connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, ToolCall, Usage};
use keeper::policy::{Budgets, Policy, Pricing};
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN};
use keeper::store::{approvals, memory, reminders, runs, sessions};
use keeper::tools::{ToolContext, execute};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn setup(
    auth: Auth,
    policy: Policy,
) -> (tempfile::TempDir, Arc<AppState>, String, reqwest::Client) {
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
        policy: Arc::new(policy),
        config: Arc::new(cfg),
        bus: EventBus::new(1024),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(auth),
        apps: keeper::apps::all(),
    });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (dir, state, format!("http://{addr}"), reqwest::Client::new())
}

async fn body_json(resp: reqwest::Response) -> Value {
    let st = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("non-json ({st}): {text}"))
}

#[tokio::test]
async fn auth_roles_actors_audit_and_sse_token() {
    let auth =
        Auth::parse("tok-admin:alice:admin,tok-op:bob:operator,tok-view:carol:viewer").unwrap();
    let (_d, _state, base, c) = setup(auth, Policy::default()).await;

    // health is public and advertises auth
    let h = body_json(c.get(format!("{base}/api/health")).send().await.unwrap()).await;
    assert_eq!(h["auth_required"], true);

    // no token -> 401; viewer can read; viewer cannot mutate
    assert_eq!(
        c.get(format!("{base}/api/sessions"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    assert_eq!(
        c.get(format!("{base}/api/sessions"))
            .bearer_auth("tok-view")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    let r = c
        .post(format!("{base}/api/sessions/main/messages"))
        .bearer_auth("tok-view")
        .json(&json!({"text": "hi"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 403);
    assert_eq!(
        c.get(format!("{base}/api/sessions"))
            .bearer_auth("bogus")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );

    // operator posts a message -> event carries no secrets, audit records actor bob
    let r = c
        .post(format!("{base}/api/sessions/main/messages"))
        .bearer_auth("tok-op")
        .json(&json!({"text": "hello from bob"}))
        .send()
        .await
        .unwrap();
    let rid = r
        .headers()
        .get("x-request-id")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(r.status().as_u16(), 200);

    // operator cannot touch admin-only control; admin can
    let kill = c
        .post(format!("{base}/api/control/kill"))
        .bearer_auth("tok-op")
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(kill.status().as_u16(), 403);
    let kill = c
        .post(format!("{base}/api/control/kill"))
        .bearer_auth("tok-admin")
        .json(&json!({"enabled": true}))
        .send()
        .await
        .unwrap();
    assert_eq!(kill.status().as_u16(), 200);
    c.post(format!("{base}/api/control/kill"))
        .bearer_auth("tok-admin")
        .json(&json!({"enabled": false}))
        .send()
        .await
        .unwrap();

    // audit trail: admin only, contains actor + request id
    assert_eq!(
        c.get(format!("{base}/api/audit"))
            .bearer_auth("tok-op")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        403
    );
    let audit = body_json(
        c.get(format!("{base}/api/audit"))
            .bearer_auth("tok-admin")
            .send()
            .await
            .unwrap(),
    )
    .await;
    let arr = audit.as_array().unwrap();
    let msg_entry = arr
        .iter()
        .find(|e| e["action"] == "message.posted")
        .expect("message audit entry");
    assert_eq!(msg_entry["actor"], "bob");
    assert_eq!(msg_entry["request_id"], rid.as_str());
    assert!(
        arr.iter()
            .any(|e| e["action"] == "control.kill" && e["actor"] == "alice")
    );

    // approval decision records decided_by
    let ap = approvals::create(
        &_state.db,
        "main",
        "r1",
        "send_reminder",
        &json!({"commitment":"c"}),
        0,
    )
    .await
    .unwrap();
    let decided = c
        .post(format!("{base}/api/approvals/{}", ap.id))
        .bearer_auth("tok-op")
        .json(&json!({"decision": "denied"}))
        .send()
        .await
        .unwrap();
    assert_eq!(decided.status().as_u16(), 200);
    let decided = body_json(decided).await;
    assert_eq!(decided["approval"]["decided_by"], "bob");

    // SSE accepts ?token= (EventSource cannot send headers); no token -> 401
    assert_eq!(
        c.get(format!("{base}/api/stream"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        401
    );
    let mut stream = c
        .get(format!("{base}/api/stream?token=tok-view"))
        .send()
        .await
        .unwrap()
        .bytes_stream();
    let first = tokio::time::timeout(
        Duration::from_secs(3),
        futures_util::StreamExt::next(&mut stream),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    assert!(String::from_utf8_lossy(&first).contains("event: resync"));
}

#[tokio::test]
async fn rate_limit_is_per_actor() {
    let auth = Auth::parse("t1:op1:operator,t2:op2:operator").unwrap();
    let policy = Policy {
        budgets: Budgets {
            max_messages_per_min_per_actor: 2,
            ..Budgets::default()
        },
        ..Policy::default()
    };
    let (_d, _state, base, c) = setup(auth, policy).await;
    for i in 0..2 {
        let r = c
            .post(format!("{base}/api/sessions/main/messages"))
            .bearer_auth("t1")
            .json(&json!({"text": format!("msg {i}")}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
    }
    let r = c
        .post(format!("{base}/api/sessions/main/messages"))
        .bearer_auth("t1")
        .json(&json!({"text": "over limit"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 429);
    assert!(r.headers().get("retry-after").is_some());
    // a different actor still has capacity
    let r = c
        .post(format!("{base}/api/sessions/main/messages"))
        .bearer_auth("t2")
        .json(&json!({"text": "other actor"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
}

#[tokio::test]
async fn health_ready_metrics_and_dlq_retry() {
    let (_d, state, base, c) = setup(Auth::default(), Policy::default()).await;
    let h = body_json(c.get(format!("{base}/api/health")).send().await.unwrap()).await;
    assert_eq!(h["auth_required"], false);
    assert_eq!(
        c.get(format!("{base}/healthz"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    let ready = body_json(c.get(format!("{base}/readyz")).send().await.unwrap()).await;
    assert_eq!(ready["ok"], true);
    assert_eq!(ready["schema_version"], 6);

    // failed event in the dead-letter state can be requeued by admin (auth disabled here)
    let res = sqlx::query(
        "INSERT INTO events(source, kind, session_id, priority, payload, status, attempts, created_at)
         VALUES('webhook','webhook','main',50,'{}','failed',3,0)",
    )
    .execute(&state.db)
    .await
    .unwrap();
    let ev_id = res.last_insert_rowid();
    let r = c
        .post(format!("{base}/api/events/{ev_id}/retry"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    assert_eq!(body_json(r).await["requeued"], true);
    let r = c
        .post(format!("{base}/api/events/{ev_id}/retry"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
    let pending = events::list(&state.db, Some("pending"), 10).await.unwrap();
    assert!(pending.iter().any(|e| e.id == ev_id));

    // metrics exposition includes process counters and DB gauges
    let metrics = c
        .get(format!("{base}/metrics"))
        .send()
        .await
        .unwrap()
        .text()
        .await
        .unwrap();
    for needle in [
        "keeper_build_info",
        "keeper_http_requests_total",
        "keeper_events_pending",
        "keeper_events_failed",
        "keeper_cost_usd_total",
        "keeper_sse_clients",
    ] {
        assert!(metrics.contains(needle), "missing {needle} in metrics");
    }
    assert!(metrics.contains("keeper_events_pending 1"), "{metrics}");
}

#[tokio::test]
async fn send_reminder_effect_is_idempotent_per_run_and_call() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    let policy = Policy::default();
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "main",
        policy: &policy,
    };
    let call = ToolCall {
        id: "call_x".into(),
        name: "send_reminder".into(),
        args: json!({"commitment": "pricing draft", "note": "nudge"}),
    };
    let a = execute(&ctx, &call).await;
    let b = execute(&ctx, &call).await; // replay of the same tool call (crash/resume)
    assert!(!a.is_error && !b.is_error);
    assert_eq!(a.content, b.content);
    assert_eq!(reminders::list(&db, 10).await.unwrap().len(), 1);
    // a different call id is a distinct effect
    let mut call2 = call.clone();
    call2.id = "call_y".into();
    let _ = execute(&ctx, &call2).await;
    assert_eq!(reminders::list(&db, 10).await.unwrap().len(), 2);
}

#[tokio::test]
async fn runs_account_tokens_and_cost_and_daily_budget_blocks() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    let clock = Clock::manual(t0());
    let kill = dir.path().join("KILL");
    let bus = EventBus::new(64);
    let mut policy = Policy::default();
    policy.budgets.max_model_calls_per_hour = 1000;
    policy.pricing = Pricing {
        input_per_mtok: 1.0,
        output_per_mtok: 2.0,
    };
    let mock = MockProvider::scripted(vec![
        ScriptedItem::Response(CompletionResponse {
            text: "ok".into(),
            tool_calls: vec![],
            usage: Usage {
                input_tokens: 1000,
                output_tokens: 500,
            },
        }),
        ScriptedItem::Response(CompletionResponse::text("second")),
    ]);
    let deps = LoopDeps {
        db: &db,
        clock: &clock,
        provider: &mock,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
        apps: keeper::apps::all(),
    };
    events::enqueue(
        &db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_HUMAN,
            payload: json!({"text":"hi"}),
            dedupe_key: None,
        },
        clock.now_ms(),
    )
    .await
    .unwrap();
    let batch = events::claim_batch(&db, clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    let run = run_batch(&deps, batch).await.unwrap();
    let stored = runs::get(&db, &run.id).await.unwrap().unwrap();
    assert_eq!(stored.input_tokens, 1000);
    assert_eq!(stored.output_tokens, 500);
    assert!(
        (stored.cost_usd - 0.002).abs() < 1e-9,
        "cost {}",
        stored.cost_usd
    );

    // With a daily cap below the spent amount, the next run aborts before any model call.
    policy.budgets.max_cost_usd_per_day = 0.001;
    let mock2 = MockProvider::scripted(vec![CompletionResponse::text("never").into()]);
    let deps2 = LoopDeps {
        db: &db,
        clock: &clock,
        provider: &mock2,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
        apps: keeper::apps::all(),
    };
    events::enqueue(
        &db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_HUMAN,
            payload: json!({"text":"again"}),
            dedupe_key: None,
        },
        clock.now_ms(),
    )
    .await
    .unwrap();
    let batch = events::claim_batch(&db, clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    let run2 = run_batch(&deps2, batch).await.unwrap();
    assert_eq!(run2.status, "aborted");
    assert_eq!(run2.error.as_deref(), Some("budget_exceeded_daily"));
    assert!(mock2.requests().is_empty());
    let notices = keeper::store::outbox::list(&db, 5).await.unwrap();
    assert!(
        notices
            .iter()
            .any(|o| o.body.contains("budget_exceeded_daily"))
    );
}

#[tokio::test]
async fn backup_snapshot_and_schema_migration_for_existing_db() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("old.db");
    let db = connect(&db_path).await.unwrap();
    // Simulate a v1 database: old-style runs/approvals tables without the new columns.
    sqlx::raw_sql(
        "CREATE TABLE runs(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, trigger TEXT NOT NULL, status TEXT NOT NULL, outcome TEXT, started_at INTEGER NOT NULL, ended_at INTEGER, model_calls INTEGER NOT NULL DEFAULT 0, steps_count INTEGER NOT NULL DEFAULT 0, error TEXT);
         CREATE TABLE approvals(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, run_id TEXT NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', decided_at INTEGER, created_at INTEGER NOT NULL);
         INSERT INTO runs(id,session_id,trigger,status,started_at) VALUES('old','main','event','done',0);",
    )
    .execute(&db)
    .await
    .unwrap();
    migrate(&db).await.unwrap();
    let run_cols: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('runs')")
        .fetch_all(&db)
        .await
        .unwrap();
    assert!(
        run_cols.contains(&"cost_usd".to_string())
            && run_cols.contains(&"input_tokens".to_string())
    );
    let appr_cols: Vec<String> =
        sqlx::query_scalar("SELECT name FROM pragma_table_info('approvals')")
            .fetch_all(&db)
            .await
            .unwrap();
    assert!(appr_cols.contains(&"decided_by".to_string()));
    let version: String = sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(version, "6");

    sessions::create_with_id(&db, "main", "Keeper", 1)
        .await
        .unwrap();
    let dest = dir.path().join("backup.db");
    backup(&db, &dest).await.unwrap();
    let restored = connect(&dest).await.unwrap();
    assert!(sessions::get(&restored, "main").await.unwrap().is_some());
    // existing destination is refused instead of overwritten
    assert!(backup(&db, &dest).await.is_err());
    let _ = memory::list(&db).await.unwrap();
    let _ = ProviderKind::Mock;
}

use chrono::{TimeZone, Utc};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{Db, connect, migrate};
use keeper::model::Provider;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::policy::Policy;
use keeper::runtime::worker::worker_tick;
use keeper::runtime::{AppState, Runtime, recover};
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN};
use keeper::store::{outbox, runs, sessions};
use serde_json::json;
use std::sync::Arc;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn test_state(provider: Arc<dyn Provider>, dir: &std::path::Path) -> Arc<AppState> {
    let db = connect(&dir.join("keeper.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let cfg = Config {
        data_dir: dir.to_path_buf(),
        ..Config::for_data_dir(dir)
    };
    Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider,
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg),
        bus: EventBus::new(1024),
        wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        metrics: std::sync::Arc::new(keeper::metrics::Metrics::default()),
        rate: std::sync::Arc::new(keeper::rate_limit::RateLimiter::default()),
        auth: std::sync::Arc::new(keeper::auth::Auth::default()),
        apps: keeper::apps::all(),
    })
}

async fn msg(db: &Db, text: &str) {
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
    .unwrap();
}

#[tokio::test]
async fn worker_tick_runs_batch_and_stops_when_idle() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(MockProvider::heuristic());
    let state = test_state(provider, dir.path()).await;
    sessions::create_with_id(&state.db, "main", "Keeper", 0)
        .await
        .unwrap();
    let mut rx = state.bus.subscribe();
    msg(&state.db, "hello").await;
    assert!(worker_tick(&state).await.unwrap());
    let out = outbox::list(&state.db, 10).await.unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].status, "pending");
    let now = state.clock.now_ms();
    assert_eq!(
        keeper::runtime::dispatcher::dispatch_pending(
            &state.db,
            &state.bus,
            now,
            &Default::default()
        )
        .await
        .unwrap(),
        1
    );
    assert!(!worker_tick(&state).await.unwrap());
    let mut kinds = vec![];
    while let Ok(ev) = rx.try_recv() {
        kinds.push(ev.kind);
    }
    assert!(kinds.contains(&"run_started".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"run_finished".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"outbox_delivered".to_string()), "{kinds:?}");
}

#[tokio::test]
async fn worker_respects_kill_and_resumes_after_unkill() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(Arc::new(MockProvider::heuristic()), dir.path()).await;
    sessions::create_with_id(&state.db, "main", "Keeper", 0)
        .await
        .unwrap();
    std::fs::write(dir.path().join("KILL"), "1").unwrap();
    msg(&state.db, "hello").await;
    assert!(!worker_tick(&state).await.unwrap());
    assert_eq!(
        events::list(&state.db, Some("pending"), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    std::fs::remove_file(dir.path().join("KILL")).unwrap();
    assert!(worker_tick(&state).await.unwrap());
    assert_eq!(runs::list(&state.db, 10).await.unwrap()[0].status, "done");
}

#[tokio::test]
async fn recover_creates_resume_event_and_next_tick_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let provider = Arc::new(MockProvider::scripted(vec![ScriptedItem::Response(
        keeper::model::CompletionResponse::text("recovered reply"),
    )]));
    let state = test_state(provider, dir.path()).await;
    sessions::create_with_id(&state.db, "main", "Keeper", 0)
        .await
        .unwrap();
    msg(&state.db, "original").await;
    let batch = events::claim_batch(&state.db, t0().timestamp_millis())
        .await
        .unwrap()
        .unwrap();
    let run = runs::get(&state.db, &batch.run_id).await.unwrap().unwrap();
    assert_eq!(recover(&state).await.unwrap(), 1);
    let interrupted = runs::get(&state.db, &run.id).await.unwrap().unwrap();
    assert_eq!(interrupted.status, "interrupted");
    assert_eq!(
        events::list(&state.db, Some("pending"), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        events::list(&state.db, Some("done"), 10)
            .await
            .unwrap()
            .len(),
        1
    );
    let _ = batch;
    assert!(worker_tick(&state).await.unwrap());
    let out = outbox::list(&state.db, 10).await.unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].body, "recovered reply");
    let latest = runs::list(&state.db, 10).await.unwrap();
    assert_eq!(latest[0].trigger, "resume");
    assert_eq!(latest[0].status, "done");
}

#[tokio::test]
async fn runtime_start_spawns_tasks_that_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        clock_scale: 0.0,
        tick_ms: 10,
        seed: false,
        ..Config::for_data_dir(dir.path())
    };
    let rt = Runtime::start(cfg, keeper::apps::all()).await.unwrap();
    sessions::create_with_id(&rt.state.db, "main", "Keeper", 0)
        .await
        .unwrap();
    let mut rx = rt.state.bus.subscribe();
    msg(&rt.state.db, "hello").await;
    let mut delivered = false;
    for _ in 0..200 {
        let out = outbox::list(&rt.state.db, 10).await.unwrap();
        if out.iter().any(|o| o.status == "delivered") {
            delivered = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(delivered, "outbox was never delivered");
    let mut saw_delivered_ev = false;
    while let Ok(ev) = rx.try_recv() {
        if ev.kind == "outbox_delivered" {
            saw_delivered_ev = true;
        }
    }
    assert!(saw_delivered_ev);
    rt.shutdown().await;
}

#[tokio::test]
async fn release_helper_requeues_pending() {
    let dir = tempfile::tempdir().unwrap();
    let state = test_state(Arc::new(MockProvider::heuristic()), dir.path()).await;
    sessions::create_with_id(&state.db, "main", "Keeper", 0)
        .await
        .unwrap();
    msg(&state.db, "hi").await;
    let batch = events::claim_batch(&state.db, t0().timestamp_millis())
        .await
        .unwrap()
        .unwrap();
    let id = batch.events[0].id;
    events::release_retry_or_fail(&state.db, &[id], t0().timestamp_millis())
        .await
        .unwrap();
    let pending = events::list(&state.db, Some("pending"), 10).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].attempts, 1);
    assert!(
        events::claim_batch(&state.db, t0().timestamp_millis())
            .await
            .unwrap()
            .is_some()
    );
}

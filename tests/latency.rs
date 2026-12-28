use chrono::{TimeZone, Utc};
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{Db, connect, migrate};
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionRequest, CompletionResponse, Provider, ProviderError};
use keeper::policy::Policy;
use keeper::runtime::Runtime;
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN, PRIORITY_TIMER};
use keeper::store::sessions;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

/// Provider that takes 250 ms per call and answers with plain text.
struct SlowProvider {
    calls: AtomicUsize,
}

#[async_trait::async_trait]
impl Provider for SlowProvider {
    async fn complete(
        &self,
        _req: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        let n = self.calls.fetch_add(1, Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(250)).await;
        if n == 0 {
            // Keep the run going so it reaches a second step boundary, where preemption is checked.
            Ok(CompletionResponse::tool_calls(vec![
                keeper::model::ToolCall {
                    id: "c1".into(),
                    name: "list_notes".into(),
                    args: json!({}),
                },
            ]))
        } else {
            Ok(CompletionResponse::text("slow reply"))
        }
    }
    fn name(&self) -> &str {
        "slow-test"
    }
}

async fn harness() -> (tempfile::TempDir, Db, Clock, Policy, EventBus, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    let kill = dir.path().join("KILL");
    (
        dir,
        db,
        Clock::manual(t0()),
        Policy::default(),
        EventBus::new(64),
        kill,
    )
}

#[tokio::test]
async fn human_message_preempts_a_slow_background_run() {
    let (_d, db, clock, policy, bus, kill) = harness().await;
    let slow = Arc::new(SlowProvider {
        calls: AtomicUsize::new(0),
    });
    // A background timer event is claimed and starts a slow run.
    events::enqueue(
        &db,
        NewEvent {
            source: "timer".into(),
            kind: "timer".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_TIMER,
            payload: json!({"prompt": "heartbeat"}),
            dedupe_key: None,
        },
        clock.now_ms(),
    )
    .await
    .unwrap();
    let bg_batch = events::claim_batch(&db, clock.now_ms())
        .await
        .unwrap()
        .unwrap();

    let bg_db = db.clone();
    let bg_clock = clock.clone();
    let bg_policy = policy.clone();
    let bg_bus = bus.clone();
    let bg_kill = kill.clone();
    let bg_slow = slow.clone();
    let bg_handle = tokio::spawn(async move {
        let deps = LoopDeps {
            db: &bg_db,
            clock: &bg_clock,
            provider: bg_slow.as_ref(),
            policy: &bg_policy,
            kill_path: &bg_kill,
            bus: &bg_bus,
            apps: keeper::apps::all(),
        };
        let started = Instant::now();
        let run = run_batch(&deps, bg_batch).await.unwrap();
        (run, started.elapsed())
    });

    // 80 ms into the slow model call, the user sends a message.
    tokio::time::sleep(Duration::from_millis(80)).await;
    events::enqueue(
        &db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_HUMAN,
            payload: json!({"text": "hello now"}),
            dedupe_key: None,
        },
        clock.now_ms(),
    )
    .await
    .unwrap();

    let (bg_run, bg_elapsed) = bg_handle.await.unwrap();
    // The background run stopped at the next step boundary instead of finishing more calls.
    assert_eq!(bg_run.status, "aborted");
    assert_eq!(bg_run.error.as_deref(), Some("preempted"));
    assert_eq!(
        slow.calls.load(Ordering::SeqCst),
        1,
        "should not make another model call"
    );
    assert!(
        bg_elapsed < Duration::from_millis(800),
        "took {bg_elapsed:?}"
    );

    // The human message is claimed before the background resume event (priority 10 < 15).
    let next = events::claim_batch(&db, clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(next.events.len(), 1);
    assert_eq!(next.events[0].kind, "message");
    let fast = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::text(
        "hi!",
    ))]);
    let deps = LoopDeps {
        db: &db,
        clock: &clock,
        provider: &fast,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
        apps: keeper::apps::all(),
    };
    let human_run = run_batch(&deps, next).await.unwrap();
    assert_eq!(human_run.status, "done");
    assert_eq!(human_run.outcome.as_deref(), Some("messaged"));

    // The preempted background work resumes afterwards from persisted state.
    let resume = events::claim_batch(&db, clock.now_ms())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(resume.events[0].kind, "resume");
    assert_eq!(resume.events[0].priority, 15);
}

#[tokio::test]
async fn worker_wakes_immediately_on_new_message_even_with_huge_tick() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        tick_ms: 60_000, // would sleep a minute if the worker relied on polling
        clock_scale: 0.0,
        seed: false,
        ..Config::for_data_dir(dir.path())
    };
    let rt = Runtime::start(cfg, keeper::apps::all()).await.unwrap();
    sessions::create_with_id(&rt.state.db, "main", "Keeper", 0)
        .await
        .unwrap();
    let state = rt.state.clone();
    let app = keeper::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let client = reqwest::Client::new();
    let started = Instant::now();
    client
        .post(format!("http://{addr}/api/sessions/main/messages"))
        .json(&json!({"text": "wake up"}))
        .send()
        .await
        .unwrap();
    let mut ran = false;
    for _ in 0..80 {
        if !keeper::store::runs::list(&rt.state.db, 1)
            .await
            .unwrap()
            .is_empty()
        {
            ran = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let elapsed = started.elapsed();
    rt.shutdown().await;
    assert!(ran, "worker did not wake without ticking");
    assert!(elapsed < Duration::from_secs(3), "took {elapsed:?}");
}

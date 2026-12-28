use async_trait::async_trait;
use axum::extract::State as AxumState;
use axum::response::IntoResponse;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{TimeZone, Utc};
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::retry::{RetryConfig, RetryingProvider};
use keeper::model::rig::RigProvider;
use keeper::model::{CompletionRequest, CompletionResponse, Provider, ProviderError};
use keeper::policy::Policy;
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN};
use keeper::store::{outbox, sessions};
use serde_json::{Value, json};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn req(text: &str) -> CompletionRequest {
    CompletionRequest {
        system: "sys".into(),
        messages: vec![keeper::model::ChatMessage::user(text)],
        tools: vec![],
    }
}

#[tokio::test]
async fn mock_stream_emits_word_deltas_that_rebuild_the_reply() {
    let p = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::text(
        "hello streaming world\nsecond line",
    ))]);
    let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let d = deltas.clone();
    let resp = p
        .stream(&req("hi"), &move |chunk: &str| {
            d.lock().unwrap().push(chunk.to_string())
        })
        .await
        .unwrap();
    assert_eq!(resp.text, "hello streaming world\nsecond line");
    let joined: String = deltas.lock().unwrap().concat();
    assert_eq!(joined, resp.text);
    assert!(deltas.lock().unwrap().len() > 1, "expected multiple deltas");
    assert_eq!(p.requests().len(), 1, "streaming records the request once");
}

#[tokio::test]
async fn runner_publishes_message_delta_events_and_still_delivers_final_text() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", 0)
        .await
        .unwrap();
    let clock = Clock::manual(Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap());
    let policy = Policy::default();
    let bus = EventBus::new(256);
    let mut rx = bus.subscribe();
    let kill = dir.path().join("KILL");
    let mock = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::text(
        "Hello streaming world",
    ))]);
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
        0,
    )
    .await
    .unwrap();
    let batch = events::claim_batch(&db, 0).await.unwrap().unwrap();
    let deps = LoopDeps {
        db: &db,
        clock: &clock,
        provider: &mock,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
        apps: keeper::apps::all(),
    };
    let run = run_batch(&deps, batch).await.unwrap();
    assert_eq!(run.outcome.as_deref(), Some("messaged"));

    let mut deltas = String::new();
    let mut delta_events = 0;
    let mut delta_run_ok = false;
    while let Ok(ev) = rx.try_recv() {
        if ev.kind == "message_delta" {
            delta_events += 1;
            assert_eq!(ev.payload["session_id"], "main");
            if ev.payload["run_id"] == run.id.as_str() {
                delta_run_ok = true;
            }
            deltas.push_str(ev.payload["delta"].as_str().unwrap_or(""));
        }
    }
    assert!(
        delta_events > 1,
        "expected token deltas, got {delta_events}"
    );
    assert!(delta_run_ok);
    assert_eq!(deltas, "Hello streaming world");
    // final persisted/outbox message is still the complete text
    assert_eq!(
        outbox::list(&db, 5).await.unwrap()[0].body,
        "Hello streaming world"
    );
}

#[tokio::test]
async fn retrying_stream_retries_only_before_first_delta() {
    let m = Arc::new(Metrics::default());
    let cfg = RetryConfig {
        max_attempts: 3,
        base_delay: Duration::from_millis(1),
        timeout: Duration::from_secs(1),
        breaker_failures: 5,
        breaker_open: Duration::from_millis(50),
    };
    let inner = Arc::new(MockProvider::scripted(vec![
        ScriptedItem::RetryableError("429 rate limit".into()),
        CompletionResponse::text("ok stream").into(),
    ]));
    let p = RetryingProvider::new(inner.clone(), cfg.clone(), m.clone());
    let deltas = Arc::new(Mutex::new(String::new()));
    let d = deltas.clone();
    let resp = p
        .stream(&req("hi"), &move |c: &str| d.lock().unwrap().push_str(c))
        .await
        .unwrap();
    assert_eq!(resp.text, "ok stream");
    assert_eq!(*deltas.lock().unwrap(), "ok stream");
    assert_eq!(inner.requests().len(), 2);
    assert_eq!(m.get(&m.provider_retries), 1);

    // A provider that emits tokens and then fails is NOT retried (can't unsend tokens).
    struct HalfStream;
    static CALLS: AtomicUsize = AtomicUsize::new(0);
    #[async_trait]
    impl Provider for HalfStream {
        async fn complete(
            &self,
            _r: &CompletionRequest,
        ) -> Result<CompletionResponse, ProviderError> {
            unreachable!()
        }
        async fn stream(
            &self,
            _r: &CompletionRequest,
            on_delta: &(dyn Fn(&str) + Send + Sync),
        ) -> Result<CompletionResponse, ProviderError> {
            CALLS.fetch_add(1, Ordering::SeqCst);
            on_delta("partial ");
            Err(ProviderError::Retryable(
                "connection reset mid-stream".into(),
            ))
        }
        fn name(&self) -> &str {
            "half"
        }
    }
    let p2 = RetryingProvider::new(Arc::new(HalfStream), cfg, Arc::new(Metrics::default()));
    let d2 = Arc::new(Mutex::new(String::new()));
    let dd = d2.clone();
    let err = p2
        .stream(&req("hi"), &move |c: &str| dd.lock().unwrap().push_str(c))
        .await
        .unwrap_err();
    assert!(err.to_string().contains("mid-stream"), "{err}");
    assert_eq!(
        CALLS.load(Ordering::SeqCst),
        1,
        "must not retry after emitting a delta"
    );
    assert_eq!(*d2.lock().unwrap(), "partial ");
}

#[derive(Clone)]
struct SseState {
    seen: Arc<Mutex<Vec<Value>>>,
}

async fn fake_sse(
    AxumState(st): AxumState<SseState>,
    Json(body): Json<Value>,
) -> impl IntoResponse {
    st.seen.lock().unwrap().push(body);
    let body = concat!(
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"test-model\",\"choices\":[{\"index\":0,\"delta\":{\"role\":\"assistant\",\"content\":\"Hel\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"test-model\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"lo\"},\"finish_reason\":null}]}\n\n",
        "data: {\"id\":\"chatcmpl-1\",\"object\":\"chat.completion.chunk\",\"created\":1,\"model\":\"test-model\",\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}],\"usage\":{\"prompt_tokens\":5,\"completion_tokens\":2,\"total_tokens\":7}}\n\n",
        "data: [DONE]\n\n"
    );
    (
        [
            ("content-type", "text/event-stream"),
            ("cache-control", "no-cache"),
        ],
        body,
    )
}

#[tokio::test]
async fn rig_provider_streams_tokens_over_sse_wire() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/v1/chat/completions", post(fake_sse))
        .with_state(SseState { seen: seen.clone() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let p = RigProvider::openai_compatible(
        &format!("http://{addr}/v1"),
        "k",
        "test-model",
        "fireworks",
    );
    let deltas: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let d = deltas.clone();
    let resp = tokio::time::timeout(
        Duration::from_secs(5),
        p.stream(&req("hello"), &move |c: &str| {
            d.lock().unwrap().push(c.to_string())
        }),
    )
    .await
    .expect("stream timed out")
    .expect("stream failed");
    assert_eq!(resp.text, "Hello");
    assert_eq!(deltas.lock().unwrap().join(""), "Hello");
    assert_eq!(
        seen.lock().unwrap()[0]["stream"],
        true,
        "request must ask the wire to stream"
    );
}

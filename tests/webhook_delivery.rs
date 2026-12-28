use axum::extract::State as AxumState;
use axum::http::{HeaderMap, StatusCode};
use axum::routing::post;
use axum::{Json, Router};
use chrono::{TimeZone, Utc};
use keeper::api;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::MockProvider;
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::runtime::dispatcher::{DispatchConfig, dispatch_pending};
use keeper::store::{audit, outbox, sessions};
use keeper::webhook;
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn spawn_state(
    config: Config,
) -> (tempfile::TempDir, Arc<AppState>, String, reqwest::Client) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", t0().timestamp_millis())
        .await
        .unwrap();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..config
    };
    let auth = Auth::parse(&cfg.auth_tokens).unwrap();
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg),
        bus: EventBus::new(64),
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

#[tokio::test]
async fn signed_inbound_webhooks_verify_hmac_and_bypass_bearer_tokens() {
    let mut cfg = Config::for_data_dir("unused");
    cfg.webhook_secret = Some("s3cret".into());
    cfg.auth_tokens = "tok-admin:alice:admin".into();
    let (_d, state, base, c) = spawn_state(cfg).await;
    let body = json!({"kind": "webhook", "session_id": "main", "payload": {"ping": 1}}).to_string();
    let now_s = t0().timestamp_millis() / 1000;
    let good_sig = webhook::sign("s3cret", body.as_bytes());

    // valid signature + fresh timestamp: accepted without a bearer token, actor recorded as webhook
    let r = c
        .post(format!("{base}/api/events"))
        .header("content-type", "application/json")
        .header("x-keeper-signature", &good_sig)
        .header("x-keeper-timestamp", now_s.to_string())
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let out: Value = r.json().await.unwrap();
    assert_eq!(out["deduped"], false);
    let entries = audit::list(&state.db, 10).await.unwrap();
    assert!(
        entries
            .iter()
            .any(|e| e.action == "event.posted" && e.actor == "webhook"),
        "{entries:?}"
    );

    // missing / wrong signature / stale timestamp are rejected
    let missing = c
        .post(format!("{base}/api/events"))
        .header("content-type", "application/json")
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(missing.status().as_u16(), 401);
    let wrong = c
        .post(format!("{base}/api/events"))
        .header("content-type", "application/json")
        .header(
            "x-keeper-signature",
            webhook::sign("other", body.as_bytes()),
        )
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(wrong.status().as_u16(), 401);
    let stale = c
        .post(format!("{base}/api/events"))
        .header("content-type", "application/json")
        .header("x-keeper-signature", &good_sig)
        .header("x-keeper-timestamp", (now_s - 1000).to_string())
        .body(body.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(stale.status().as_u16(), 401);
    let stale_body: Value = stale.json().await.unwrap();
    assert!(
        stale_body["error"].as_str().unwrap().contains("stale"),
        "{stale_body}"
    );

    // other routes still require the bearer token when auth is enabled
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
            .bearer_auth("tok-admin")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    // bad JSON with a valid signature is a 400, not a 401/500
    let junk = "not json";
    let r = c
        .post(format!("{base}/api/events"))
        .header("content-type", "application/json")
        .header(
            "x-keeper-signature",
            webhook::sign("s3cret", junk.as_bytes()),
        )
        .body(junk)
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 400);
}

type Scripts = Arc<Mutex<Vec<(String, VecDeque<u16>)>>>;
type Received = Arc<Mutex<Vec<(Value, Option<String>)>>>;

#[derive(Clone)]
struct Receiver {
    scripts: Scripts,
    received: Received,
}

async fn receive(
    AxumState(st): AxumState<Receiver>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> StatusCode {
    let text = body["body"].as_str().unwrap_or_default().to_string();
    st.received.lock().unwrap().push((
        body,
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string()),
    ));
    let mut scripts = st.scripts.lock().unwrap();
    let code = scripts
        .iter_mut()
        .find(|(needle, _)| text.contains(needle.as_str()))
        .and_then(|(_, q)| q.pop_front())
        .unwrap_or(200);
    StatusCode::from_u16(code).unwrap()
}

#[tokio::test]
async fn outbox_webhook_delivery_retries_then_dead_letters_and_can_be_requeued() {
    let scripts = Arc::new(Mutex::new(vec![
        ("flaky".to_string(), VecDeque::from(vec![500u16, 200])),
        ("doomed".to_string(), VecDeque::from(vec![500u16, 500])),
    ]));
    let received: Received = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/hook", post(receive))
        .with_state(Receiver {
            scripts: scripts.clone(),
            received: received.clone(),
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let bus = EventBus::new(64);
    let now = t0().timestamp_millis();
    let cfg = DispatchConfig {
        webhook_url: Some(format!("http://{addr}/hook")),
        webhook_token: Some("wh-token".into()),
        max_attempts: 2,
        retry_base_ms: 0,
    };
    let flaky = outbox::push(&db, None, "main", "flaky message", now)
        .await
        .unwrap();
    let doomed = outbox::push(&db, None, "main", "doomed message", now)
        .await
        .unwrap();

    // First delivery round: flaky fails (attempt 1/2), doomed fails (attempt 1/2)
    assert_eq!(dispatch_pending(&db, &bus, now, &cfg).await.unwrap(), 0);
    let a = outbox::get(&db, flaky).await.unwrap().unwrap();
    assert_eq!((a.status.as_str(), a.attempts), ("pending", 1));
    assert!(a.last_error.unwrap().contains("500"));

    // Second round: flaky succeeds (200), doomed fails again -> dead-lettered
    assert_eq!(dispatch_pending(&db, &bus, now, &cfg).await.unwrap(), 1);
    let a = outbox::get(&db, flaky).await.unwrap().unwrap();
    assert_eq!((a.status.as_str(), a.attempts), ("delivered", 1));
    let b = outbox::get(&db, doomed).await.unwrap().unwrap();
    assert_eq!((b.status.as_str(), b.attempts), ("failed", 2));
    assert!(b.next_attempt_at.is_none());

    // A further dispatch sends nothing (delivered + dead both skipped)
    assert_eq!(dispatch_pending(&db, &bus, now, &cfg).await.unwrap(), 0);
    let got = received.lock().unwrap().clone();
    assert_eq!(got.len(), 4);
    assert_eq!(got[0].1.as_deref(), Some("Bearer wh-token"));
    assert_eq!(got[0].0["body"], "flaky message");
    assert_eq!(got[0].0["session_id"], "main");

    // Requeue the dead-lettered message through the operator API, then deliver it.
    let cfg_state = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::for_data_dir(dir.path())
    };
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg_state),
        bus: EventBus::new(64),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: keeper::apps::all(),
    });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr2 = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let c = reqwest::Client::new();
    let r = c
        .post(format!("http://{addr2}/api/outbox/{doomed}/retry"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let again = c
        .post(format!("http://{addr2}/api/outbox/{doomed}/retry"))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status().as_u16(), 400);
    // Receiver now defaults to 200; dispatch delivers the requeued message.
    assert_eq!(
        dispatch_pending(&state.db, &state.bus, now, &cfg)
            .await
            .unwrap(),
        1
    );
    let b = outbox::get(&state.db, doomed).await.unwrap().unwrap();
    assert_eq!(b.status, "delivered");
    assert_eq!(received.lock().unwrap().len(), 5);
    let _ = tokio::time::sleep(Duration::from_millis(10)).await;
}

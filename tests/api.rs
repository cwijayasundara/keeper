use chrono::{TimeZone, Utc};
use futures_util::StreamExt;
use keeper::api;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{connect, migrate};
use keeper::model::mock::MockProvider;
use keeper::policy::Policy;
use keeper::runtime::worker::worker_tick;
use keeper::runtime::{AppState, dispatcher};
use keeper::store::{memory, notes, runs, sessions};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;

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
        bus: EventBus::new(1024),
        wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        metrics: std::sync::Arc::new(keeper::metrics::Metrics::default()),
        rate: std::sync::Arc::new(keeper::rate_limit::RateLimiter::default()),
        auth: std::sync::Arc::new(keeper::auth::Auth::default()),
        apps: keeper::apps::all(),
    });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let base = format!("http://{addr}");
    let client = reqwest::Client::new();
    (dir, state, base, client)
}

async fn json_of(resp: reqwest::Response) -> Value {
    let status = resp.status();
    let text = resp.text().await.unwrap();
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("non-json ({status}): {text}"))
}

async fn get(base: &str, c: &reqwest::Client, path: &str) -> Value {
    json_of(c.get(format!("{base}{path}")).send().await.unwrap()).await
}

async fn post(base: &str, c: &reqwest::Client, path: &str, body: Value) -> Value {
    json_of(
        c.post(format!("{base}{path}"))
            .json(&body)
            .send()
            .await
            .unwrap(),
    )
    .await
}

async fn put(base: &str, c: &reqwest::Client, path: &str, body: Value) -> (u16, Value) {
    let resp = c
        .put(format!("{base}{path}"))
        .json(&body)
        .send()
        .await
        .unwrap();
    let status = resp.status().as_u16();
    (status, json_of(resp).await)
}

#[tokio::test]
async fn health_and_control() {
    let (_d, state, base, c) = setup().await;
    let h = get(&base, &c, "/api/health").await;
    assert_eq!(h["ok"], true);
    assert_eq!(h["now"], t0().timestamp_millis());
    let ctl = get(&base, &c, "/api/control").await;
    assert_eq!(ctl["kill_switch"], false);
    assert_eq!(ctl["clock"]["scale"], 0.0);
    assert_eq!(ctl["provider"], "mock-heuristic");
    let after = post(
        &base,
        &c,
        "/api/control/clock",
        json!({"advance_ms": 60000}),
    )
    .await;
    assert_eq!(after["now_ms"], t0().timestamp_millis() + 60_000);
    let on = post(&base, &c, "/api/control/kill", json!({"enabled": true})).await;
    assert_eq!(on["kill_switch"], true);
    assert!(state.config.data_dir.join("KILL").exists());
    assert_eq!(get(&base, &c, "/api/control").await["kill_switch"], true);
    post(&base, &c, "/api/control/kill", json!({"enabled": false})).await;
    assert!(!state.config.data_dir.join("KILL").exists());
}

#[tokio::test]
async fn message_runs_through_worker_to_outbox_and_approvals() {
    let (_d, state, base, c) = setup().await;
    let r = post(
        &base,
        &c,
        "/api/sessions/main/messages",
        json!({"text": "hello"}),
    )
    .await;
    assert!(r["event_id"].as_i64().is_some());
    let evs = get(&base, &c, "/api/events?status=pending").await;
    assert_eq!(evs.as_array().unwrap().len(), 1);
    worker_tick(&state).await.unwrap();
    let s = get(&base, &c, "/api/sessions/main").await;
    let msgs = s["messages"].as_array().unwrap();
    assert!(msgs.iter().any(|m| m["role"] == "assistant"));

    post(
        &base,
        &c,
        "/api/sessions/main/messages",
        json!({"text": "please remind me"}),
    )
    .await;
    worker_tick(&state).await.unwrap();
    let s = get(&base, &c, "/api/sessions/main").await;
    assert_eq!(s["pending_approval"]["tool"], "send_reminder");
    let pending = get(&base, &c, "/api/approvals?status=pending").await;
    assert_eq!(pending.as_array().unwrap().len(), 1);
    let ap_id = pending[0]["id"].as_str().unwrap().to_string();
    let decided = c
        .post(format!("{base}/api/approvals/{ap_id}"))
        .json(&json!({"decision": "approved"}))
        .send()
        .await
        .unwrap();
    assert_eq!(decided.status().as_u16(), 200);
    worker_tick(&state).await.unwrap();
    let reminders = get(&base, &c, "/api/reminders").await;
    assert_eq!(reminders.as_array().unwrap().len(), 1);
    let s = get(&base, &c, "/api/sessions/main").await;
    assert!(s["pending_approval"].is_null());
    let again = c
        .post(format!("{base}/api/approvals/{ap_id}"))
        .json(&json!({"decision": "approved"}))
        .send()
        .await
        .unwrap();
    assert_eq!(again.status().as_u16(), 409);
}

#[tokio::test]
async fn sessions_and_runs_endpoints() {
    let (_d, state, base, c) = setup().await;
    let created = post(&base, &c, "/api/sessions", json!({"title": "Second"})).await;
    let sid = created["id"].as_str().unwrap().to_string();
    let list = get(&base, &c, "/api/sessions").await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    let miss = c
        .get(format!("{base}/api/sessions/nope"))
        .send()
        .await
        .unwrap();
    assert_eq!(miss.status().as_u16(), 404);
    post(
        &base,
        &c,
        &format!("/api/sessions/{sid}/messages"),
        json!({"text": "hello"}),
    )
    .await;
    worker_tick(&state).await.unwrap();
    let runs_list = get(&base, &c, "/api/runs").await;
    let runs_arr = runs_list.as_array().unwrap();
    assert!(!runs_arr.is_empty());
    let rid = runs_arr[0]["id"].as_str().unwrap().to_string();
    let detail = get(&base, &c, &format!("/api/runs/{rid}")).await;
    assert!(!detail["steps"].as_array().unwrap().is_empty());
    let miss = c.get(format!("{base}/api/runs/nope")).send().await.unwrap();
    assert_eq!(miss.status().as_u16(), 404);
}

#[tokio::test]
async fn memory_endpoints_versioned() {
    let (_d, _state, base, c) = setup().await;
    let (st, v1) = put(
        &base,
        &c,
        "/api/memory/file",
        json!({"path": "notes.md", "content": "one"}),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(v1["version"], 1);
    let (_, v2) = put(
        &base,
        &c,
        "/api/memory/file",
        json!({"path": "notes.md", "content": "two"}),
    )
    .await;
    assert_eq!(v2["version"], 2);
    let f = get(&base, &c, "/api/memory/file?path=notes.md").await;
    assert_eq!(f["content"], "two");
    let vs = get(&base, &c, "/api/memory/versions?path=notes.md").await;
    assert_eq!(vs.as_array().unwrap().len(), 2);
    let old = get(&base, &c, "/api/memory/versions/1?path=notes.md").await;
    assert_eq!(old["content"], "one");
    let (st, _) = put(
        &base,
        &c,
        "/api/memory/file",
        json!({"path": "../x.md", "content": "x"}),
    )
    .await;
    assert_eq!(st, 400);
    let resp = c
        .get(format!("{base}/api/memory/file?path=missing.md"))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 404);
    let list = get(&base, &c, "/api/memory").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn notes_put_emits_event_only_when_changed() {
    let (_d, state, base, c) = setup().await;
    let (st, r) = put(
        &base,
        &c,
        "/api/notes/call-with-sam.md",
        json!({"content": "new"}),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(r["changed"], true);
    let evs = get(&base, &c, "/api/events?status=pending").await;
    assert_eq!(evs.as_array().unwrap().len(), 1);
    assert_eq!(evs[0]["kind"], "note_changed");
    let (_, r) = put(
        &base,
        &c,
        "/api/notes/call-with-sam.md",
        json!({"content": "new"}),
    )
    .await;
    assert_eq!(r["changed"], false);
    assert_eq!(
        get(&base, &c, "/api/events?status=pending")
            .await
            .as_array()
            .unwrap()
            .len(),
        1
    );
    let n = get(&base, &c, "/api/notes/call-with-sam.md").await;
    assert_eq!(n["content"], "new");
    let list = get(&base, &c, "/api/notes").await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let bad = c
        .put(format!("{base}/api/notes/%2E%2E%2Fx.md"))
        .json(&json!({"content": "x"}))
        .send()
        .await
        .unwrap();
    assert_ne!(bad.status().as_u16(), 200);
    let _ = notes::list(&state.db).await.unwrap();
    let _ = memory::list(&state.db).await.unwrap();
    let _ = state;
}

#[tokio::test]
async fn events_endpoint_and_dedupe() {
    let (_d, _state, base, c) = setup().await;
    let r1 = post(
        &base,
        &c,
        "/api/events",
        json!({"kind": "webhook", "payload": {"a": 1}, "dedupe_key": "k"}),
    )
    .await;
    assert_eq!(r1["deduped"], false);
    assert!(r1["event_id"].as_i64().is_some());
    let r2 = post(
        &base,
        &c,
        "/api/events",
        json!({"kind": "webhook", "payload": {"a": 1}, "dedupe_key": "k"}),
    )
    .await;
    assert_eq!(r2["deduped"], true);
    let evs = get(&base, &c, "/api/events?status=pending").await;
    assert!(
        evs.as_array()
            .unwrap()
            .iter()
            .any(|e| e["payload"]["a"] == 1)
    );
    let bad = c
        .post(format!("{base}/api/events"))
        .json(&json!({"kind": "webhook"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status().as_u16(), 400);
}

#[tokio::test]
async fn timers_endpoints() {
    let (_d, _state, base, c) = setup().await;
    let t = post(
        &base,
        &c,
        "/api/timers",
        json!({"prompt": "check", "cron": "*/30 * * * *"}),
    )
    .await;
    assert!(t["fire_at"].as_i64().unwrap() > t0().timestamp_millis());
    assert_eq!(t["kind"], "schedule");
    let f = post(
        &base,
        &c,
        "/api/timers",
        json!({"prompt": "later", "in_minutes": 60}),
    )
    .await;
    assert_eq!(f["kind"], "followup");
    let both = c
        .post(format!("{base}/api/timers"))
        .json(&json!({"prompt": "x", "cron": "*/30 * * * *", "in_minutes": 5}))
        .send()
        .await
        .unwrap();
    assert_eq!(both.status().as_u16(), 400);
    let bad = c
        .post(format!("{base}/api/timers"))
        .json(&json!({"prompt": "x", "cron": "not a cron"}))
        .send()
        .await
        .unwrap();
    assert_eq!(bad.status().as_u16(), 400);
    let list = get(&base, &c, "/api/timers").await;
    assert_eq!(list.as_array().unwrap().len(), 2);
    let id = t["id"].as_str().unwrap();
    let c1 = json_of(
        c.delete(format!("{base}/api/timers/{id}"))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(c1["cancelled"], true);
    let c2 = json_of(
        c.delete(format!("{base}/api/timers/{id}"))
            .send()
            .await
            .unwrap(),
    )
    .await;
    assert_eq!(c2["cancelled"], false);
    let _ = runs::list(&_state.db, 1).await.unwrap();
}

#[tokio::test]
async fn metrics_reflect_counts() {
    let (_d, state, base, c) = setup().await;
    post(
        &base,
        &c,
        "/api/sessions/main/messages",
        json!({"text": "hello"}),
    )
    .await;
    worker_tick(&state).await.unwrap();
    let now = state.clock.now_ms();
    dispatcher::dispatch_pending(&state.db, &state.bus, now, &Default::default())
        .await
        .unwrap();
    let m = get(&base, &c, "/api/metrics").await;
    assert!(m["runs_total"].as_i64().unwrap() >= 1);
    assert!(m["runs_messaged"].as_i64().unwrap() >= 1);
    assert!(m["messages_delivered"].as_i64().unwrap() >= 1);
}

#[tokio::test]
async fn cors_preflight() {
    let (_d, _state, base, c) = setup().await;
    let resp = c
        .request(reqwest::Method::OPTIONS, format!("{base}/api/sessions"))
        .header("Origin", "http://localhost:3000")
        .header("Access-Control-Request-Method", "GET")
        .send()
        .await
        .unwrap();
    let h = resp
        .headers()
        .get("access-control-allow-origin")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert_eq!(h, "http://localhost:3000");
}

#[tokio::test]
async fn sse_streams_resync_then_events() {
    let (_d, _state, base, c) = setup().await;
    let resp = c.get(format!("{base}/api/stream")).send().await.unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let mut stream = resp.bytes_stream();
    let mut buf = String::new();
    let s1 = &mut stream;
    let got_resync = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if buf.contains("event: resync") {
                return true;
            }
            match s1.next().await {
                Some(Ok(chunk)) => buf.push_str(&String::from_utf8_lossy(&chunk)),
                _ => return false,
            }
        }
    })
    .await
    .unwrap();
    assert!(got_resync, "no resync: {buf}");
    post(
        &base,
        &c,
        "/api/sessions/main/messages",
        json!({"text": "hello"}),
    )
    .await;
    let got_msg = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if buf.contains("event: event_enqueued") && buf.contains("\"kind\":\"message\"") {
                return true;
            }
            match stream.next().await {
                Some(Ok(chunk)) => buf.push_str(&String::from_utf8_lossy(&chunk)),
                _ => return false,
            }
        }
    })
    .await
    .unwrap();
    assert!(got_msg, "no event_enqueued: {buf}");
    drop(stream);
    post(&base, &c, "/api/control/kill", json!({"enabled": true})).await;
    let resp2 = c.get(format!("{base}/api/stream")).send().await.unwrap();
    let mut stream2 = resp2.bytes_stream();
    let mut buf2 = String::new();
    let got = tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if buf2.contains("event: resync") {
                return true;
            }
            match stream2.next().await {
                Some(Ok(chunk)) => buf2.push_str(&String::from_utf8_lossy(&chunk)),
                _ => return false,
            }
        }
    })
    .await
    .unwrap();
    assert!(got, "second client got no resync: {buf2}");
    let ctl = get(&base, &c, "/api/control").await;
    assert_eq!(ctl["kill_switch"], true);
}

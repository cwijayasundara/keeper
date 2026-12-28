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
use keeper::store::sessions;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

#[test]
fn bus_replay_returns_missed_events_and_flags_gaps() {
    let bus = EventBus::new(4);
    for i in 0..6 {
        bus.publish("step", json!({"i": i}));
    }
    assert_eq!(bus.latest_seq(), 6);
    let r = bus.replay_after(3);
    assert!(!r.gap);
    assert_eq!(
        r.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
        vec![4, 5, 6]
    );
    // asking for a seq whose successor was evicted (buffer holds only 3..6) is a gap
    let gap = bus.replay_after(1);
    assert!(gap.gap, "expected gap: {gap:?}");
    // up to date: no events, no gap
    let none = bus.replay_after(6);
    assert!(!none.gap && none.events.is_empty());
}

async fn spawn_state(cap: usize) -> (tempfile::TempDir, String, reqwest::Client) {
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
        bus: EventBus::new(cap),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: keeper::apps::all(),
    });
    let app = api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (dir, format!("http://{addr}"), reqwest::Client::new())
}

async fn read_until<S, B, E>(
    mut stream: S,
    buf: &mut String,
    needles: &[&str],
    timeout: Duration,
) -> S
where
    S: futures_util::Stream<Item = Result<B, E>> + Unpin,
    B: AsRef<[u8]> + std::fmt::Debug,
    E: std::fmt::Debug,
{
    use futures_util::StreamExt;
    tokio::time::timeout(timeout, async {
        loop {
            if needles.iter().all(|n| buf.contains(n)) {
                return;
            }
            match stream.next().await {
                Some(Ok(chunk)) => buf.push_str(&String::from_utf8_lossy(chunk.as_ref())),
                other => panic!("stream ended early: {other:?}; buf={buf}"),
            }
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timed out; have: {buf}"));
    stream
}

#[tokio::test]
async fn sse_replays_missed_events_from_last_event_id_then_goes_live() {
    let (_d, base, c) = spawn_state(64).await;
    // three events happen while nobody is listening (seq 1..3)
    for enabled in [true, false, true] {
        let r = c
            .post(format!("{base}/api/control/kill"))
            .json(&json!({"enabled": enabled}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
    }
    // reconnect with Last-Event-ID: 1 -> replay seq 2 and 3, then live event 4
    let resp = c
        .get(format!("{base}/api/stream"))
        .header("Last-Event-ID", "1")
        .send()
        .await
        .unwrap();
    let mut buf = String::new();
    let stream = read_until(
        resp.bytes_stream(),
        &mut buf,
        &["id: 2", "id: 3"],
        Duration::from_secs(3),
    )
    .await;
    assert!(
        !buf.contains("event: resync"),
        "no resync on replayable ids: {buf}"
    );
    c.post(format!("{base}/api/control/kill"))
        .json(&json!({"enabled": false}))
        .send()
        .await
        .unwrap();
    let _stream = read_until(stream, &mut buf, &["id: 4"], Duration::from_secs(3)).await;
    assert!(buf.contains("event: control_changed"), "{buf}");
}

#[tokio::test]
async fn sse_fresh_connect_gets_resync_and_stale_last_event_id_resyncs_on_gap() {
    let (_d, base, c) = spawn_state(2).await; // tiny history buffer to force eviction
    // four events: buffer (cap 2) ends up holding seq 3 and 4, so a client at seq 1 has a gap
    for enabled in [true, false, true, false] {
        c.post(format!("{base}/api/control/kill"))
            .json(&json!({"enabled": enabled}))
            .send()
            .await
            .unwrap();
    }
    // fresh connection (no Last-Event-ID): initial resync
    let resp = c.get(format!("{base}/api/stream")).send().await.unwrap();
    let mut buf = String::new();
    let _s = read_until(
        resp.bytes_stream(),
        &mut buf,
        &["event: resync"],
        Duration::from_secs(3),
    )
    .await;
    // stale Last-Event-ID whose successor was evicted: resync fallback
    let resp2 = c
        .get(format!("{base}/api/stream"))
        .header("Last-Event-ID", "1")
        .send()
        .await
        .unwrap();
    let mut buf2 = String::new();
    let _s2 = read_until(
        resp2.bytes_stream(),
        &mut buf2,
        &["event: resync"],
        Duration::from_secs(3),
    )
    .await;
}

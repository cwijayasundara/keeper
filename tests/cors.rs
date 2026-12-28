//! CORS allowlist: loopback aliases (localhost / 127.0.0.1 / [::1]) and explicit origins.
use chrono::Utc;
use keeper::api;
use keeper::apps;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::connect;
use keeper::metrics::Metrics;
use keeper::model::mock::MockProvider;
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use std::sync::Arc;

async fn spawn(ui_origin: &str) -> (tempfile::TempDir, String, reqwest::Client) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    keeper::db::migrate(&db).await.unwrap();
    let mut cfg = Config::for_data_dir(dir.path());
    cfg.ui_origin = ui_origin.to_string();
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(Utc::now()),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg),
        bus: EventBus::new(64),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: apps::all(),
    });
    let app = api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (dir, format!("http://{addr}"), reqwest::Client::new())
}

fn acao(resp: &reqwest::Response) -> Option<String> {
    resp.headers()
        .get("access-control-allow-origin")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string())
}

#[tokio::test]
async fn loopback_aliases_are_allowed_and_foreign_origins_are_not() {
    let (_d, base, c) = spawn("http://localhost:3000").await;
    for origin in [
        "http://localhost:3000",
        "http://127.0.0.1:3000",
        "http://[::1]:3000",
    ] {
        let r = c
            .get(format!("{base}/api/health"))
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 200);
        assert_eq!(acao(&r).as_deref(), Some(origin), "origin {origin}");
    }
    let r = c
        .get(format!("{base}/api/health"))
        .header("Origin", "http://evil.example")
        .send()
        .await
        .unwrap();
    assert_eq!(acao(&r), None, "foreign origin must not be allowed");
}

#[tokio::test]
async fn comma_separated_ui_origins_and_preflight_work() {
    let (_d, base, c) = spawn("http://localhost:3100,https://console.example.com").await;
    for origin in [
        "http://localhost:3100",
        "http://127.0.0.1:3100",
        "https://console.example.com",
    ] {
        let r = c
            .get(format!("{base}/api/health"))
            .header("Origin", origin)
            .send()
            .await
            .unwrap();
        assert_eq!(acao(&r).as_deref(), Some(origin), "origin {origin}");
    }
    let r = c
        .get(format!("{base}/api/health"))
        .header("Origin", "https://other.example.com")
        .send()
        .await
        .unwrap();
    assert_eq!(acao(&r), None);
    // Preflight for an operator POST from the 127.0.0.1 alias
    let r = c
        .request(reqwest::Method::OPTIONS, format!("{base}/api/sources"))
        .header("Origin", "http://127.0.0.1:3100")
        .header("Access-Control-Request-Method", "POST")
        .header(
            "Access-Control-Request-Headers",
            "content-type,authorization",
        )
        .send()
        .await
        .unwrap();
    assert!(r.status().is_success(), "preflight status {}", r.status());
    assert_eq!(acao(&r).as_deref(), Some("http://127.0.0.1:3100"));
    assert!(r.headers().get("access-control-allow-methods").is_some());
}

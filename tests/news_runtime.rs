use axum::Router;
use axum::http::header;
use axum::routing::get;
use chrono::{TimeZone, Utc};
use keeper::config::Config;
use keeper::db::{connect, migrate};
use keeper::runtime::Runtime;
use keeper::store::{digests, news_items, outbox, runs, sessions, sources};

const RSS: &str = r#"<?xml version="1.0"?><rss version="2.0"><channel><title>Loop Feed</title>
<item><title>Loop story one</title><link>https://loop.example/one</link><description>One</description></item>
<item><title>Loop story two</title><link>https://loop.example/two</link><description>Two</description></item>
</channel></rss>"#;

async fn spawn_feed() -> String {
    let app = Router::new().route(
        "/feed.xml",
        get(|| async { ([(header::CONTENT_TYPE, "application/rss+xml")], RSS) }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

fn at_0801() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 28, 8, 1, 0).unwrap()
}

#[tokio::test]
async fn runtime_polls_local_source_and_generates_catch_up_digest() {
    let base = spawn_feed().await;
    let dir = tempfile::tempdir().unwrap();
    {
        let db = connect(&dir.path().join("keeper.db")).await.unwrap();
        migrate(&db).await.unwrap();
        sessions::create_with_id(&db, "main", "Keeper News", 0)
            .await
            .unwrap();
        sources::create(
            &db,
            sources::NewSource {
                name: "Local Loop".into(),
                url: format!("{base}/feed.xml"),
                kind: Some("rss".into()),
                ..Default::default()
            },
            0,
        )
        .await
        .unwrap();
    }
    let cfg = Config {
        clock_start: at_0801(),
        clock_scale: 0.0,
        tick_ms: 10,
        seed: false,
        ..Config::for_data_dir(dir.path())
    };
    let apps = keeper::apps::for_profile(
        keeper::apps::Profile::News,
        keeper::apps::NewsConfig {
            allow_private_hosts: true,
            seed_default_sources: false,
            ..Default::default()
        },
    );
    let rt = Runtime::start(cfg, apps).await.unwrap();
    let state = &rt.state;

    let mut items = Vec::new();
    for _ in 0..300 {
        items = news_items::list(&state.db, &Default::default())
            .await
            .unwrap();
        if items.len() == 2 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(items.len(), 2, "poller should ingest the local feed");

    let mut digest = None;
    for _ in 0..300 {
        digest = digests::latest(&state.db).await.unwrap();
        if digest.is_some() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    let digest = digest.expect("catch-up digest should be generated after 08:00 GMT");
    assert_eq!(digest.digest_date, "2026-12-28");
    assert_eq!(digest.generated_by, "fallback");
    assert_eq!(digest.item_count, 2);
    assert!(digest.html.contains("<!doctype html>"));
    assert!(
        digest.html.contains("Loop story one"),
        "digest should include polled items"
    );
    let file = dir.path().join("digests/2026-12-28.html");
    // generation writes the digest row first, then items/file/outbox/run completion: wait for the rest
    let mut file_html = String::new();
    let mut out = Vec::new();
    for _ in 0..300 {
        file_html = std::fs::read_to_string(&file).unwrap_or_default();
        out = outbox::list(&state.db, 10).await.unwrap();
        if !file_html.is_empty() && !out.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(file_html, digest.html);
    assert_eq!(out.len(), 1);
    let run_list = runs::list(&state.db, 10).await.unwrap();
    assert!(
        run_list
            .iter()
            .any(|r| r.trigger == "digest" && r.status == "done"),
        "{run_list:?}"
    );
    rt.shutdown().await;
}

#[tokio::test]
async fn kill_switch_prevents_news_polling_and_digest() {
    let base = spawn_feed().await;
    let dir = tempfile::tempdir().unwrap();
    {
        let db = connect(&dir.path().join("keeper.db")).await.unwrap();
        migrate(&db).await.unwrap();
        sessions::create_with_id(&db, "main", "Keeper News", 0)
            .await
            .unwrap();
        sources::create(
            &db,
            sources::NewSource {
                name: "Local Loop".into(),
                url: format!("{base}/feed.xml"),
                kind: Some("rss".into()),
                ..Default::default()
            },
            0,
        )
        .await
        .unwrap();
    }
    std::fs::write(dir.path().join("KILL"), "paused").unwrap();
    let cfg = Config {
        clock_start: at_0801(),
        clock_scale: 0.0,
        tick_ms: 10,
        seed: false,
        ..Config::for_data_dir(dir.path())
    };
    let apps = keeper::apps::for_profile(
        keeper::apps::Profile::News,
        keeper::apps::NewsConfig {
            allow_private_hosts: true,
            seed_default_sources: false,
            ..Default::default()
        },
    );
    let rt = Runtime::start(cfg, apps).await.unwrap();
    let state = &rt.state;
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    assert!(
        news_items::list(&state.db, &Default::default())
            .await
            .unwrap()
            .is_empty()
    );
    assert!(digests::latest(&state.db).await.unwrap().is_none());
    rt.shutdown().await;
}

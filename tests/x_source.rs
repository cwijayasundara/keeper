//! X (Twitter) source: handle parsing, official API v2 polling with a local mock X API,
//! incremental cursor/cached user id, error handling, and separation from web items/digest.
use axum::Router;
use axum::extract::{Path, Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use chrono::{TimeZone, Utc};
use keeper::apps::NewsConfig;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{Db, connect, migrate};
use keeper::model::mock::MockProvider;
use keeper::news::poller::poll_source;
use keeper::news::x::{DEFAULT_X_API_BASE, parse_handle, profile_url};
use keeper::store::news_items::{self, ItemFilter, NewNewsItem};
use keeper::store::sources::{self, NewSource};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

async fn setup() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    (dir, db)
}

fn x_cfg(api_base: &str, token: Option<&str>) -> NewsConfig {
    NewsConfig {
        allow_private_hosts: true,
        seed_default_sources: false,
        x_bearer_token: token.map(|s| s.to_string()),
        x_api_base: api_base.to_string(),
        ..Default::default()
    }
}

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 28, 9, 0, 0).unwrap()
}

#[test]
fn parse_handle_accepts_handles_and_x_urls_and_rejects_junk() {
    assert_eq!(parse_handle("@OpenAI").as_deref(), Some("openai"));
    assert_eq!(parse_handle("hwchase17").as_deref(), Some("hwchase17"));
    assert_eq!(
        parse_handle("https://x.com/LangChain").as_deref(),
        Some("langchain")
    );
    assert_eq!(
        parse_handle("https://twitter.com/AnthropicAI/status/1900000000000000001").as_deref(),
        Some("anthropicai")
    );
    assert_eq!(
        parse_handle("x.com/addyosmani").as_deref(),
        Some("addyosmani")
    );
    assert_eq!(parse_handle("  @_user_1 ").as_deref(), Some("_user_1"));
    assert_eq!(parse_handle("https://evil.com/OpenAI"), None);
    assert_eq!(parse_handle("https://x.com/"), None);
    assert_eq!(parse_handle("@"), None);
    assert_eq!(parse_handle("@this_handle_is_too_long"), None);
    assert_eq!(parse_handle("bad handle"), None);
    assert_eq!(profile_url("OpenAI"), "https://x.com/openai");
    assert_eq!(DEFAULT_X_API_BASE, "https://api.x.com");
}

type RequestLog = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;

#[derive(Clone, Default)]
struct MockX {
    requests: RequestLog,
    auth: Arc<Mutex<Vec<String>>>,
}

async fn username(
    AxumState(st): AxumState<MockX>,
    Path(handle): Path<String>,
    headers: HeaderMap,
) -> (StatusCode, axum::Json<Value>) {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    st.auth.lock().unwrap().push(auth.clone());
    st.requests
        .lock()
        .unwrap()
        .push((format!("users/{handle}"), HashMap::new()));
    match handle.as_str() {
        "err401" => (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"title": "Unauthorized", "detail": "Unauthorized"})),
        ),
        "err429" => (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({"detail": "Too Many Requests"})),
        ),
        _ if auth != "Bearer test-token" => (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"title": "Unauthorized"})),
        ),
        _ => (
            StatusCode::OK,
            axum::Json(json!({"data": {"id": "42", "username": handle, "name": "OpenAI"}})),
        ),
    }
}

async fn tweets(
    AxumState(st): AxumState<MockX>,
    Path(user_id): Path<String>,
    Query(q): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> (StatusCode, axum::Json<Value>) {
    let auth = headers
        .get("authorization")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    st.auth.lock().unwrap().push(auth.clone());
    st.requests
        .lock()
        .unwrap()
        .push((format!("tweets/{user_id}"), q.clone()));
    if auth != "Bearer test-token" {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(json!({"title": "Unauthorized"})),
        );
    }
    if q.get("since_id").map(|s| s.as_str()) == Some("1900000000000000002") {
        return (
            StatusCode::OK,
            axum::Json(json!({"meta": {"result_count": 0, "newest_id": "1900000000000000002"}})),
        );
    }
    if !q.contains_key("exclude")
        || q.get("exclude").map(|s| s.as_str()) != Some("replies,retweets")
        || !q
            .get("tweet.fields")
            .map(|s| s.contains("created_at") && s.contains("text") && s.contains("entities"))
            .unwrap_or(false)
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"detail": "missing exclude/tweet.fields"})),
        );
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "data": [
                {
                    "id": "1900000000000000001",
                    "text": "Big release today https://t.co/abc123",
                    "created_at": "2026-12-28T07:00:00.000Z",
                    "author_id": "42",
                    "entities": {"urls": [{"url": "https://t.co/abc123", "expanded_url": "https://example.com/release"}]}
                },
                {
                    "id": "1900000000000000002",
                    "text": "Second post from the account with no link",
                    "created_at": "2026-12-28T08:00:00.000Z",
                    "author_id": "42"
                }
            ],
            "meta": {"result_count": 2, "newest_id": "1900000000000000002"}
        })),
    )
}

async fn spawn_mock_x() -> (MockX, String) {
    let st = MockX::default();
    let app = Router::new()
        .route("/2/users/by/username/{handle}", get(username))
        .route("/2/users/{id}/tweets", get(tweets))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (st, format!("http://{addr}"))
}

#[tokio::test]
async fn poll_x_source_is_incremental_and_expands_tco_links() {
    let (_m, base) = spawn_mock_x().await;
    let mock = _m.clone();
    let (_dir, db) = setup().await;
    let now = t0().timestamp_millis();
    let bus = EventBus::new(128);
    let cfg = x_cfg(&base, Some("test-token"));
    let src = sources::create(
        &db,
        NewSource {
            name: "@OpenAI".into(),
            url: "https://x.com/openai".into(),
            kind: Some("x".into()),
            max_items: Some(10),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();

    let out = poll_source(&db, &bus, &src, &cfg, now).await.unwrap();
    assert_eq!(out.status, "ok", "{out:?}");
    assert_eq!(out.new_items, 2);
    let items = news_items::list(
        &db,
        &ItemFilter {
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(items.len(), 2);
    assert!(
        items[0].url.ends_with("1900000000000000002"),
        "newest post must be listed first: {:?}",
        items.iter().map(|i| &i.url).collect::<Vec<_>>()
    );
    let first = items
        .iter()
        .find(|i| i.url.ends_with("1900000000000000001"))
        .unwrap();
    assert_eq!(first.url, "https://x.com/openai/status/1900000000000000001");
    assert!(first.title.contains("Big release today"), "{}", first.title);
    let summary = first.summary.as_deref().unwrap_or("");
    assert!(summary.contains("https://example.com/release"), "{summary}");
    assert!(!summary.contains("t.co"), "{summary}");
    assert_eq!(first.author.as_deref(), Some("@openai"));
    assert_eq!(
        first.published_at,
        Some(
            Utc.with_ymd_and_hms(2026, 12, 28, 7, 0, 0)
                .unwrap()
                .timestamp_millis()
        )
    );
    // user id + cursor cached in meta
    assert_eq!(
        keeper::store::meta::get(&db, "news:x:uid:openai")
            .await
            .unwrap()
            .as_deref(),
        Some("42")
    );
    let since_key = format!("news:x:since:{}", src.id);
    assert_eq!(
        keeper::store::meta::get(&db, &since_key)
            .await
            .unwrap()
            .as_deref(),
        Some("1900000000000000002")
    );

    // second poll sends since_id and returns no new items; user lookup was cached
    let again = poll_source(&db, &bus, &src, &cfg, now + 1000)
        .await
        .unwrap();
    assert_eq!(again.status, "ok");
    assert_eq!(again.new_items, 0);
    assert_eq!(
        news_items::list(
            &db,
            &ItemFilter {
                limit: 10,
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .len(),
        2
    );
    let reqs = mock.requests.lock().unwrap().clone();
    let lookups = reqs.iter().filter(|(p, _)| p == "users/openai").count();
    let timelines: Vec<&HashMap<String, String>> = reqs
        .iter()
        .filter(|(p, _)| p == "tweets/42")
        .map(|(_, q)| q)
        .collect();
    assert_eq!(lookups, 1, "user id must be cached: {reqs:?}");
    assert_eq!(timelines.len(), 2);
    assert!(!timelines[0].contains_key("since_id"));
    assert_eq!(
        timelines[1].get("since_id").map(|s| s.as_str()),
        Some("1900000000000000002")
    );
    assert_eq!(
        timelines[0].get("exclude").map(|s| s.as_str()),
        Some("replies,retweets")
    );
    assert!(
        mock.auth
            .lock()
            .unwrap()
            .iter()
            .all(|a| a == "Bearer test-token")
    );
}

#[tokio::test]
async fn poll_x_reports_missing_token_and_api_errors() {
    let (_m, base) = spawn_mock_x().await;
    let (_dir, db) = setup().await;
    let now = t0().timestamp_millis();
    let bus = EventBus::new(128);

    // missing token
    let src = sources::create(
        &db,
        NewSource {
            name: "@OpenAI".into(),
            url: "https://x.com/openai".into(),
            kind: Some("x".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let out = poll_source(&db, &bus, &src, &x_cfg(&base, None), now)
        .await
        .unwrap();
    assert_eq!(out.status, "error");
    let err = out.error.unwrap_or_default();
    assert!(err.contains("X_BEARER_TOKEN"), "{err}");
    assert!(err.contains("Bearer token"), "{err}");
    let row = sources::get(&db, &src.id).await.unwrap().unwrap();
    assert_eq!(row.last_status, "error");

    // 401 unauthorized
    let src401 = sources::create(
        &db,
        NewSource {
            name: "@err401".into(),
            url: "https://x.com/err401".into(),
            kind: Some("x".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let out = poll_source(&db, &bus, &src401, &x_cfg(&base, Some("test-token")), now)
        .await
        .unwrap();
    assert_eq!(out.status, "error");
    let err = out.error.unwrap_or_default();
    assert!(
        err.contains("unauthorized (401)") && err.contains("X_BEARER_TOKEN"),
        "{err}"
    );

    // 429 rate/credit limit
    let src429 = sources::create(
        &db,
        NewSource {
            name: "@err429".into(),
            url: "https://x.com/err429".into(),
            kind: Some("x".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let out = poll_source(&db, &bus, &src429, &x_cfg(&base, Some("test-token")), now)
        .await
        .unwrap();
    assert_eq!(out.status, "error");
    let err = out.error.unwrap_or_default();
    assert!(err.contains("rate/credit limit reached (429)"), "{err}");
}

#[tokio::test]
async fn x_items_are_separate_in_queries_and_digest() {
    let (_dir, db) = setup().await;
    let now = t0().timestamp_millis();
    let web = sources::create(
        &db,
        NewSource {
            name: "Web Source".into(),
            url: "https://web.example/".into(),
            kind: Some("html".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let xs = sources::create(
        &db,
        NewSource {
            name: "@OpenAI".into(),
            url: "https://x.com/openai".into(),
            kind: Some("x".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let mk = |sid: &str, url: &str, title: &str, author: Option<&str>, summary: &str| NewNewsItem {
        source_id: sid.into(),
        url: url.into(),
        title: title.into(),
        summary: Some(summary.into()),
        author: author.map(|a| a.to_string()),
        published_at: None,
    };
    news_items::insert_ignore(
        &db,
        &[
            mk(
                &web.id,
                "https://web.example/story-1",
                "Web story one",
                None,
                "web summary",
            ),
            mk(
                &web.id,
                "https://web.example/story-2",
                "Web story two",
                None,
                "web summary two",
            ),
            mk(
                &xs.id,
                "https://x.com/openai/status/1900000000000000001",
                "Tweet one about models",
                Some("@openai"),
                "Full tweet one text",
            ),
            mk(
                &xs.id,
                "https://x.com/openai/status/1900000000000000002",
                "Tweet two about agents",
                Some("@openai"),
                "Full tweet two text",
            ),
        ],
        now - 1000,
    )
    .await
    .unwrap();

    let only_x = news_items::list(
        &db,
        &ItemFilter {
            source_kind: Some("x".into()),
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(only_x.len(), 2);
    assert!(only_x.iter().all(|i| i.url.contains("x.com/openai/status")));
    let web_only_filter = ItemFilter {
        exclude_source_kind: Some("x".into()),
        limit: 10,
        ..Default::default()
    };
    let web_only = news_items::list(&db, &web_only_filter).await.unwrap();
    assert_eq!(web_only.len(), 2);
    assert!(
        web_only
            .iter()
            .all(|i| i.url.starts_with("https://web.example/"))
    );
    assert_eq!(
        news_items::unread_count_filtered(&db, &web_only_filter)
            .await
            .unwrap(),
        2
    );

    // mark-all-read scoped to web (exclude_kind=x) leaves X unread
    let updated = news_items::mark_all_read(&db, None, None, Some("x"), now + 10)
        .await
        .unwrap();
    assert_eq!(updated, 2);
    assert_eq!(
        news_items::unread_count(&db).await.unwrap(),
        2,
        "X items stay unread"
    );
    // then mark X read
    let updated_x = news_items::mark_all_read(&db, None, Some("x"), None, now + 20)
        .await
        .unwrap();
    assert_eq!(updated_x, 2);
    assert_eq!(news_items::unread_count(&db).await.unwrap(), 0);

    // digest: web items go through the normal sections, X items render in their own "From X" section
    let dir = tempfile::tempdir().unwrap();
    let db2 = connect(&dir.path().join("digest.db")).await.unwrap();
    migrate(&db2).await.unwrap();
    let web2 = sources::create(
        &db2,
        NewSource {
            name: "Web Source".into(),
            url: "https://web.example/".into(),
            kind: Some("html".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let xs2 = sources::create(
        &db2,
        NewSource {
            name: "@OpenAI".into(),
            url: "https://x.com/openai".into(),
            kind: Some("x".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    news_items::insert_ignore(
        &db2,
        &[
            mk(
                &web2.id,
                "https://web.example/story-1",
                "Web story one",
                None,
                "web summary",
            ),
            mk(
                &xs2.id,
                "https://x.com/openai/status/1900000000000000001",
                "Tweet one about models",
                Some("@openai"),
                "Full tweet one text",
            ),
        ],
        now - 1000,
    )
    .await
    .unwrap();
    let state = std::sync::Arc::new(keeper::runtime::AppState {
        db: db2,
        clock: Clock::manual(t0()),
        provider: std::sync::Arc::new(MockProvider::heuristic()),
        policy: std::sync::Arc::new(keeper::policy::Policy::default()),
        config: std::sync::Arc::new(keeper::config::Config {
            data_dir: dir.path().to_path_buf(),
            ..keeper::config::Config::for_data_dir(dir.path())
        }),
        bus: EventBus::new(64),
        wake: std::sync::Arc::new(tokio::sync::Notify::new()),
        metrics: std::sync::Arc::new(keeper::metrics::Metrics::default()),
        rate: std::sync::Arc::new(keeper::rate_limit::RateLimiter::default()),
        auth: std::sync::Arc::new(keeper::auth::Auth::default()),
        apps: keeper::apps::all(),
    });
    let digest = keeper::news::digest::generate_digest(&state, "2026-12-28", now)
        .await
        .unwrap();
    assert_eq!(digest.item_count, 2);
    let html = &digest.html;
    let from_x_at = html.find("<h2>Following</h2>").expect("Following section");
    let web_at = html.find("Web Source").expect("web section");
    assert!(web_at < from_x_at, "X section must come after web sections");
    let x_part = &html[from_x_at..];
    assert!(x_part.contains("Full tweet one text"), "{x_part}");
    assert!(x_part.contains("@openai"), "{x_part}");
    assert!(x_part.contains("https://x.com/openai/status/1900000000000000001"));
    assert!(digest.markdown.contains("## Following"));
    assert!(digest.markdown.contains("**@openai**"));
    // digest_items contains both items
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM digest_items WHERE digest_id=?")
        .bind(&digest.id)
        .fetch_one(&state.db)
        .await
        .unwrap();
    assert_eq!(count, 2);
}

//! Free following sources: Bluesky public API, Hacker News Algolia API, follow.toml sync,
//! source normalization, multi-kind filters and pause-X-without-token migration.
use axum::Router;
use axum::extract::{Query, State as AxumState};
use axum::http::{HeaderMap, StatusCode};
use axum::routing::get;
use chrono::{TimeZone, Utc};
use keeper::api;
use keeper::apps::{App, NewsApp, NewsConfig};
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{Db, connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::MockProvider;
use keeper::news::bluesky::{parse_handle as parse_bsky, profile_url as bsky_url};
use keeper::news::hn::{parse_query as parse_hn, query_url as hn_url};
use keeper::news::poller::poll_source;
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::store::news_items::{self, ItemFilter, NewNewsItem};
use keeper::store::sources::{self, NewSource};
use serde_json::{Value, json};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};

async fn setup() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    (dir, db)
}

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 28, 9, 0, 0).unwrap()
}

fn cfg(bluesky_base: &str, hn_base: &str) -> NewsConfig {
    NewsConfig {
        allow_private_hosts: true,
        seed_default_sources: false,
        bluesky_api_base: bluesky_base.into(),
        hn_api_base: hn_base.into(),
        ..Default::default()
    }
}

#[test]
fn parse_bluesky_handles_and_hn_queries() {
    assert_eq!(
        parse_bsky("@openai.xmirror.bot").as_deref(),
        Some("openai.xmirror.bot")
    );
    assert_eq!(
        parse_bsky("openai.xmirror.bot").as_deref(),
        Some("openai.xmirror.bot")
    );
    assert_eq!(
        parse_bsky("https://bsky.app/profile/anthropicai.xmirror.bot").as_deref(),
        Some("anthropicai.xmirror.bot")
    );
    assert_eq!(
        parse_bsky("bsky.app/profile/addyosmani.bsky.social").as_deref(),
        Some("addyosmani.bsky.social")
    );
    assert_eq!(
        parse_bsky("did:plc:abc123").as_deref(),
        Some("did:plc:abc123")
    );
    assert_eq!(parse_bsky("https://x.com/OpenAI"), None);
    assert_eq!(parse_bsky("@not a handle"), None);
    assert_eq!(parse_bsky("nodot"), None);
    assert_eq!(
        bsky_url("OpenAI.Xmirror.Bot"),
        "https://bsky.app/profile/openai.xmirror.bot"
    );

    assert_eq!(parse_hn("OpenAI").as_deref(), Some("OpenAI"));
    assert_eq!(parse_hn("hn:AI agents").as_deref(), Some("AI agents"));
    assert_eq!(
        parse_hn("https://hn.algolia.com/?query=LangChain&tags=story").as_deref(),
        Some("LangChain")
    );
    assert_eq!(
        parse_hn("https://hn.algolia.com/?q=Anthropic").as_deref(),
        Some("Anthropic")
    );
    assert_eq!(parse_hn("   "), None);
    assert_eq!(parse_hn("https://example.com/?query=x"), None);
    assert_eq!(
        hn_url("AI agents"),
        "https://hn.algolia.com/?query=AI+agents"
    );
}

type BskyReqLog = Arc<Mutex<Vec<(String, HashMap<String, String>)>>>;
type HnReqLog = Arc<Mutex<Vec<HashMap<String, String>>>>;

#[derive(Clone, Default)]
struct MockApis {
    bsky_reqs: BskyReqLog,
    hn_reqs: HnReqLog,
    hn_mode: Arc<Mutex<VecDeque<&'static str>>>,
}

async fn bsky_feed(
    AxumState(st): AxumState<MockApis>,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, axum::Json<Value>) {
    let actor = q.get("actor").cloned().unwrap_or_default();
    st.bsky_reqs
        .lock()
        .unwrap()
        .push((actor.clone(), q.clone()));
    if actor == "missing.example" {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "InvalidRequest", "message": "Profile not found"})),
        );
    }
    if q.get("filter").map(|s| s.as_str()) != Some("posts_no_replies") {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(json!({"error": "filter required"})),
        );
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "feed": [
                {
                    "post": {
                        "uri": "at://did:plc:openai/app.bsky.feed.post/3kabc",
                        "author": {"handle": "openai.xmirror.bot", "displayName": "OpenAI {bot}"},
                        "record": {"text": "Introducing our new agent runtime patterns.", "createdAt": "2026-12-28T08:05:00.000Z"},
                        "indexedAt": "2026-12-28T08:06:00.000Z"
                    }
                },
                {
                    "post": {
                        "uri": "at://did:plc:openai/app.bsky.feed.post/3kdef",
                        "author": {"handle": "openai.xmirror.bot", "displayName": "OpenAI {bot}"},
                        "record": {"text": "Read the release notes", "createdAt": "2026-12-28T07:00:00.000Z"},
                        "embed": {"external": {"uri": "https://example.com/release-notes"}},
                        "indexedAt": "2026-12-28T07:01:00.000Z"
                    }
                },
                {
                    "post": {
                        "uri": "at://did:plc:openai/app.bsky.feed.post/3kempty",
                        "author": {"handle": "openai.xmirror.bot"},
                        "record": {"text": "   ", "createdAt": "2026-12-28T06:00:00.000Z"}
                    }
                }
            ]
        })),
    )
}

async fn hn_search(
    AxumState(st): AxumState<MockApis>,
    Query(q): Query<HashMap<String, String>>,
) -> (StatusCode, axum::Json<Value>) {
    st.hn_reqs.lock().unwrap().push(q.clone());
    let mode = st.hn_mode.lock().unwrap().pop_front().unwrap_or("hits");
    if mode == "429" {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            axum::Json(json!({"message": "Too Many Requests"})),
        );
    }
    if mode == "empty" {
        return (StatusCode::OK, axum::Json(json!({"hits": []})));
    }
    (
        StatusCode::OK,
        axum::Json(json!({
            "hits": [
                {
                    "objectID": "41234567",
                    "title": "Show HN: A free agent runtime",
                    "url": "https://example.com/agent-runtime",
                    "author": "pg",
                    "points": 120,
                    "num_comments": 42,
                    "created_at_i": 1798460000,
                    "story_text": "<p>Some <b>HTML</b> text</p>"
                },
                {
                    "objectID": "41234568",
                    "title": "Ask HN: Best practices for always-on agents?",
                    "url": null,
                    "author": "alice",
                    "points": 15,
                    "num_comments": 7,
                    "created_at_i": 1798460100
                }
            ]
        })),
    )
}

async fn spawn_apis() -> (MockApis, String) {
    let st = MockApis::default();
    let app = Router::new()
        .route("/xrpc/app.bsky.feed.getAuthorFeed", get(bsky_feed))
        .route("/api/v1/search_by_date", get(hn_search))
        .with_state(st.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (st, format!("http://{addr}"))
}

#[tokio::test]
async fn poll_bluesky_maps_posts_and_dedupes() {
    let (apis, base) = spawn_apis().await;
    let (_dir, db) = setup().await;
    let now = t0().timestamp_millis();
    let bus = EventBus::new(128);
    let c = cfg(&base, &base);
    let src = sources::create(
        &db,
        NewSource {
            name: "OpenAI (Bluesky mirror)".into(),
            url: "https://bsky.app/profile/openai.xmirror.bot".into(),
            kind: Some("bluesky".into()),
            max_items: Some(10),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let out = poll_source(&db, &bus, &src, &c, now).await.unwrap();
    assert_eq!(out.status, "ok", "{out:?}");
    assert_eq!(out.new_items, 2, "empty-text post skipped");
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
    // newest first (sorted by published_at, inserted oldest-first -> id DESC newest first)
    assert_eq!(
        items[0].url,
        "https://bsky.app/profile/openai.xmirror.bot/post/3kabc"
    );
    assert!(
        items[0].title.contains("agent runtime patterns"),
        "{}",
        items[0].title
    );
    assert_eq!(items[0].author.as_deref(), Some("@openai.xmirror.bot"));
    assert_eq!(
        items[0].published_at,
        Some(
            Utc.with_ymd_and_hms(2026, 12, 28, 8, 5, 0)
                .unwrap()
                .timestamp_millis()
        )
    );
    let embed = items.iter().find(|i| i.url.ends_with("3kdef")).unwrap();
    assert!(
        embed
            .summary
            .as_deref()
            .unwrap_or("")
            .contains("https://example.com/release-notes")
    );

    // second poll: same feed, no duplicates
    let again = poll_source(&db, &bus, &src, &c, now + 1000).await.unwrap();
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
    let reqs = apis.bsky_reqs.lock().unwrap().clone();
    assert_eq!(reqs[0].0, "openai.xmirror.bot");
    assert_eq!(
        reqs[0].1.get("filter").map(|s| s.as_str()),
        Some("posts_no_replies")
    );
    assert_eq!(reqs[0].1.get("limit").map(|s| s.as_str()), Some("10"));

    // account not found -> recorded source error
    let missing = sources::create(
        &db,
        NewSource {
            name: "@missing".into(),
            url: "https://bsky.app/profile/missing.example".into(),
            kind: Some("bluesky".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let out = poll_source(&db, &bus, &missing, &c, now).await.unwrap();
    assert_eq!(out.status, "error");
    assert!(
        out.error
            .unwrap_or_default()
            .contains("Bluesky account not found")
    );
}

#[tokio::test]
async fn poll_hn_uses_incremental_cursor_and_maps_stories() {
    let (apis, base) = spawn_apis().await;
    let (_dir, db) = setup().await;
    let now = t0().timestamp_millis();
    let bus = EventBus::new(128);
    let c = cfg(&base, &base);
    let src = sources::create(
        &db,
        NewSource {
            name: "HN: OpenAI".into(),
            url: "https://hn.algolia.com/?query=OpenAI".into(),
            kind: Some("hn".into()),
            max_items: Some(20),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let out = poll_source(&db, &bus, &src, &c, now).await.unwrap();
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
    assert_eq!(
        items[0].url, "https://news.ycombinator.com/item?id=41234568",
        "missing url falls back to HN item"
    );
    assert!(items[0].title.contains("Ask HN"));
    let external = items
        .iter()
        .find(|i| i.url == "https://example.com/agent-runtime")
        .unwrap();
    assert_eq!(external.author.as_deref(), Some("pg"));
    let sum = external.summary.as_deref().unwrap_or("");
    assert!(
        sum.contains("120 points") && sum.contains("42 comments"),
        "{sum}"
    );
    assert!(sum.contains("Some HTML text"), "{sum}");
    assert_eq!(external.published_at, Some(1798460000 * 1000));
    // cursor stored = max created_at_i
    let cursor = keeper::store::meta::get(&db, &format!("news:hn:since:{}", src.id))
        .await
        .unwrap();
    assert_eq!(cursor.as_deref(), Some("1798460100"));

    // second poll sends numericFilters with the cursor and returns no new items
    *apis.hn_mode.lock().unwrap() = VecDeque::from(vec!["empty"]);
    let again = poll_source(&db, &bus, &src, &c, now + 1000).await.unwrap();
    assert_eq!(again.status, "ok");
    assert_eq!(again.new_items, 0);
    let reqs = apis.hn_reqs.lock().unwrap().clone();
    assert_eq!(reqs.len(), 2);
    assert_eq!(reqs[0].get("query").map(|s| s.as_str()), Some("OpenAI"));
    assert_eq!(reqs[0].get("tags").map(|s| s.as_str()), Some("story"));
    assert_eq!(reqs[0].get("hitsPerPage").map(|s| s.as_str()), Some("20"));
    assert_eq!(
        reqs[1].get("numericFilters").map(|s| s.as_str()),
        Some("created_at_i>1798460100")
    );

    // 429 error recorded
    *apis.hn_mode.lock().unwrap() = VecDeque::from(vec!["429"]);
    let ratelimited = poll_source(&db, &bus, &src, &c, now + 2000).await.unwrap();
    assert_eq!(ratelimited.status, "error");
    assert!(
        ratelimited
            .error
            .unwrap_or_default()
            .contains("rate limit reached (429)")
    );
}

async fn spawn_api_state(
    cfg: NewsConfig,
) -> (tempfile::TempDir, Arc<AppState>, String, reqwest::Client) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(Policy::default()),
        config: Arc::new(Config {
            data_dir: dir.path().to_path_buf(),
            ..Config::for_data_dir(dir.path())
        }),
        bus: EventBus::new(64),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: Arc::new(keeper::apps::AppRegistry::new(vec![Arc::new(
            NewsApp::new(cfg),
        )])),
    });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let _ = HeaderMap::new();
    (dir, state, format!("http://{addr}"), reqwest::Client::new())
}

async fn j(resp: reqwest::Response) -> Value {
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("non-json ({status}): {text}"))
}

#[tokio::test]
async fn api_normalizes_bluesky_and_hn_and_supports_social_kind_filters() {
    let (_d, state, base, c) = spawn_api_state(NewsConfig {
        seed_default_sources: false,
        ..Default::default()
    })
    .await;
    // bluesky via @handle
    let b = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"kind": "bluesky", "url": "@OpenAI.Xmirror.Bot"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(b["kind"], "bluesky");
    assert_eq!(b["url"], "https://bsky.app/profile/openai.xmirror.bot");
    assert_eq!(b["name"], "@openai.xmirror.bot");
    assert_eq!(b["category"], "Bluesky");
    let bid = b["id"].as_str().unwrap().to_string();

    // hn via raw query
    let h = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"kind": "hn", "url": "AI agents"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(h["kind"], "hn");
    assert_eq!(h["url"], "https://hn.algolia.com/?query=AI+agents");
    assert_eq!(h["name"], "HN: AI agents");
    let hid = h["id"].as_str().unwrap().to_string();

    // bluesky via profile URL + x + web
    let b2 = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"name": "Anthropic Mirror", "kind": "bluesky", "url": "https://bsky.app/profile/anthropicai.xmirror.bot"}))
        .send()
        .await
        .unwrap())
    .await;
    let b2id = b2["id"].as_str().unwrap().to_string();
    let x = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"kind": "x", "url": "@OpenAI"}))
        .send()
        .await
        .unwrap())
    .await;
    let xid = x["id"].as_str().unwrap().to_string();
    let web = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"name": "Web", "url": "https://web.example/"}))
        .send()
        .await
        .unwrap())
    .await;
    let wid = web["id"].as_str().unwrap().to_string();

    // invalid inputs rejected
    for bad in [
        json!({"kind": "bluesky", "url": "@bad handle"}),
        json!({"kind": "bluesky", "url": "https://x.com/OpenAI"}),
        json!({"kind": "hn", "url": "   "}),
    ] {
        let r = c
            .post(format!("{base}/api/sources"))
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 400, "expected 400 for {bad}");
    }
    // duplicate bluesky normalized url -> 409
    let dup = c
        .post(format!("{base}/api/sources"))
        .json(&json!({"kind": "bluesky", "url": "bsky.app/profile/openai.xmirror.bot"}))
        .send()
        .await
        .unwrap();
    assert_eq!(dup.status().as_u16(), 409);

    let now = t0().timestamp_millis();
    let mk = |sid: &str, url: &str, title: &str| NewNewsItem {
        source_id: sid.into(),
        url: url.into(),
        title: title.into(),
        summary: Some("summary".into()),
        author: None,
        published_at: None,
    };
    news_items::insert_ignore(
        &state.db,
        &[
            mk(
                &bid,
                "https://bsky.app/profile/openai.xmirror.bot/post/1",
                "Bsky OpenAI",
            ),
            mk(
                &b2id,
                "https://bsky.app/profile/anthropicai.xmirror.bot/post/2",
                "Bsky Anthropic",
            ),
            mk(&xid, "https://x.com/openai/status/3", "X post"),
            mk(&hid, "https://example.com/hn-story", "HN story"),
            mk(&wid, "https://web.example/story", "Web story"),
        ],
        now,
    )
    .await
    .unwrap();

    // social = bluesky + x via comma-separated kind
    let social = j(c
        .get(format!("{base}/api/news/items?kind=x,bluesky&limit=10"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(social["items"].as_array().unwrap().len(), 3);
    assert_eq!(social["unread_total"], 3);
    assert!(
        social["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| matches!(i["source_kind"].as_str(), Some("x") | Some("bluesky")))
    );
    // web archive = exclude social kinds (HN + web remain)
    let web_only = j(c
        .get(format!(
            "{base}/api/news/items?exclude_kind=x,bluesky&limit=10"
        ))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(web_only["items"].as_array().unwrap().len(), 2);
    assert_eq!(web_only["unread_total"], 2);

    // mark-all-read scoped to social only
    let ra = j(c
        .post(format!("{base}/api/news/read-all"))
        .json(&json!({"kind": "x,bluesky"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(ra["updated"], 3);
    let remain = j(c
        .get(format!("{base}/api/news/items?exclude_kind=x,bluesky"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(remain["unread_total"], 2, "web/HN unread untouched");
}

#[tokio::test]
async fn follow_toml_sync_creates_updates_and_skips_invalid_without_deleting() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let now = t0().timestamp_millis();
    let manual = sources::create(
        &db,
        NewSource {
            name: "Manual Web".into(),
            url: "https://manual.example/".into(),
            kind: Some("html".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();

    let follow = dir.path().join("follow.toml");
    std::fs::write(
        &follow,
        r#"
[[bluesky]]
handle = "@openai.xmirror.bot"
name = "OpenAI on Bluesky"
category = "AI"

[[bluesky]]
handle = "newperson.bsky.social"
# name/category defaulted

[[bluesky]]
handle = "@bad handle"
name = "Invalid"

[[x]]
handle = "@AnthropicAI"

[[hn]]
query = "LangChain agents"

[[rss]]
name = "Custom Blog"
url = "https://custom.example/feed.xml"
category = "Blogs"
fetch_interval_minutes = 120
max_items = 10
"#,
    )
    .unwrap();
    let n = keeper::news::follow::sync_follow_config(&db, &follow, now)
        .await
        .unwrap();
    assert_eq!(n, 5, "invalid bluesky entry skipped");
    let list = sources::list(&db).await.unwrap();
    assert_eq!(list.len(), 6, "manual source kept + 5 config entries");
    let bsky = sources::get_by_url(&db, "https://bsky.app/profile/openai.xmirror.bot")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(bsky.kind, "bluesky");
    assert_eq!(bsky.name, "OpenAI on Bluesky");
    assert_eq!(bsky.category.as_deref(), Some("AI"));
    let person = sources::get_by_url(&db, "https://bsky.app/profile/newperson.bsky.social")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(person.name, "@newperson.bsky.social");
    assert_eq!(person.category.as_deref(), Some("Bluesky"));
    let x = sources::get_by_url(&db, "https://x.com/anthropicai")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(x.kind, "x");
    let hn = sources::get_by_url(&db, "https://hn.algolia.com/?query=LangChain+agents")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hn.kind, "hn");
    assert_eq!(hn.name, "HN: LangChain agents");
    let rss = sources::get_by_url(&db, "https://custom.example/feed.xml")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(rss.kind, "rss");
    assert_eq!(rss.fetch_interval_minutes, 120);
    assert_eq!(rss.max_items, 10);

    // idempotent; updating name/category/enabled in config updates existing source while preserving interval
    std::fs::write(
        &follow,
        r#"
[[bluesky]]
handle = "openai.xmirror.bot"
name = "OpenAI Mirror v2"
category = "Labs"

[[rss]]
name = "Custom Blog v2"
url = "https://custom.example/feed.xml"
enabled = false
"#,
    )
    .unwrap();
    keeper::news::follow::sync_follow_config(&db, &follow, now + 1000)
        .await
        .unwrap();
    let list2 = sources::list(&db).await.unwrap();
    assert_eq!(
        list2.len(),
        6,
        "removing entries from follow.toml never deletes sources"
    );
    let bsky2 = sources::get(&db, &bsky.id).await.unwrap().unwrap();
    assert_eq!(bsky2.name, "OpenAI Mirror v2");
    assert_eq!(bsky2.category.as_deref(), Some("Labs"));
    let rss2 = sources::get(&db, &rss.id).await.unwrap().unwrap();
    assert_eq!(rss2.name, "Custom Blog v2");
    assert_eq!(rss2.enabled, 0);
    assert_eq!(
        rss2.fetch_interval_minutes, 120,
        "interval preserved on update"
    );
    assert!(sources::get(&db, &manual.id).await.unwrap().is_some());
}

#[tokio::test]
async fn news_seed_syncs_follow_file_and_pauses_seeded_x_without_token() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let now = t0().timestamp_millis();
    let clock = Clock::manual(t0());
    // existing seeded default X source (from the earlier paid-X default seed), with a stale
    // missing-token poll error from before it was paused
    let x = sources::create(
        &db,
        NewSource {
            name: "@OpenAI".into(),
            url: "https://x.com/openai".into(),
            kind: Some("x".into()),
            enabled: Some(true),
            seeded: true,
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    sources::mark_polled(
        &db,
        &x.id,
        "error",
        Some("X source needs an X API Bearer token"),
        0,
        None,
        None,
        now,
    )
    .await
    .unwrap();
    let follow = dir.path().join("follow.toml");
    std::fs::write(
        &follow,
        r#"
[[bluesky]]
handle = "extra.bsky.social"
name = "Extra Person"
"#,
    )
    .unwrap();
    let app = NewsApp::new(NewsConfig {
        seed_default_sources: false,
        follow_file: Some(follow.clone()),
        x_bearer_token: None,
        ..Default::default()
    });
    app.seed(&db, &clock, dir.path()).await.unwrap();
    // follow.toml synced on startup
    let extra = sources::get_by_url(&db, "https://bsky.app/profile/extra.bsky.social")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(extra.kind, "bluesky");
    // seeded default X paused without token and its stale error cleared (no scary banner)
    let x_after = sources::get(&db, &x.id).await.unwrap().unwrap();
    assert_eq!(x_after.enabled, 0);
    assert_eq!(x_after.last_error, None);
    assert_ne!(x_after.last_status, "error");
    // pausing a source directly also clears any stale error
    let e = sources::create(
        &db,
        NewSource {
            name: "Errored".into(),
            url: "https://errored.example/".into(),
            kind: Some("html".into()),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    sources::mark_polled(&db, &e.id, "error", Some("HTTP 500"), 0, None, None, now)
        .await
        .unwrap();
    sources::set_enabled(&db, &e.id, false, now).await.unwrap();
    let e_after = sources::get(&db, &e.id).await.unwrap().unwrap();
    assert_eq!(e_after.enabled, 0);
    assert_eq!(e_after.last_error, None);
    assert_eq!(e_after.last_status, "never");

    // with a valid token configured, a seeded X source stays enabled
    let xbase = spawn_x_auth().await;
    let x2 = sources::create(
        &db,
        NewSource {
            name: "@AnthropicAI".into(),
            url: "https://x.com/anthropicai".into(),
            kind: Some("x".into()),
            enabled: Some(true),
            seeded: true,
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let app2 = NewsApp::new(NewsConfig {
        seed_default_sources: false,
        follow_file: None,
        x_bearer_token: Some("good".into()),
        x_api_base: xbase,
        ..Default::default()
    });
    app2.seed(&db, &clock, dir.path()).await.unwrap();
    assert_eq!(sources::get(&db, &x2.id).await.unwrap().unwrap().enabled, 1);
}

async fn spawn_x_auth() -> String {
    async fn user(
        axum::extract::Path(handle): axum::extract::Path<String>,
        headers: HeaderMap,
    ) -> (StatusCode, axum::Json<Value>) {
        let auth = headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("");
        match auth {
            "Bearer good" => (
                StatusCode::OK,
                axum::Json(json!({"data": {"id": "999", "username": handle, "name": handle}})),
            ),
            "Bearer nocredit" => (
                StatusCode::FORBIDDEN,
                axum::Json(json!({"detail": "no credits remaining"})),
            ),
            _ => (
                StatusCode::UNAUTHORIZED,
                axum::Json(json!({"title": "Unauthorized"})),
            ),
        }
    }
    let app = Router::new().route("/2/users/by/username/{handle}", get(user));
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    format!("http://{addr}")
}

#[tokio::test]
async fn working_x_token_enables_x_defaults_and_removes_bluesky_mirrors_automatically() {
    let xbase = spawn_x_auth().await;
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    let now = t0().timestamp_millis();
    assert!(
        keeper::seed::seed_news(&db, &clock, dir.path(), true)
            .await
            .unwrap()
    );

    // contents on a default mirror + a user-added custom Bluesky source
    let mirror = sources::get_by_url(&db, "https://bsky.app/profile/openai.xmirror.bot")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(mirror.seeded, 1);
    news_items::insert_ignore(
        &db,
        &[NewNewsItem {
            source_id: mirror.id.clone(),
            url: "https://bsky.app/profile/openai.xmirror.bot/post/1".into(),
            title: "Mirror post".into(),
            summary: None,
            author: None,
            published_at: None,
        }],
        now,
    )
    .await
    .unwrap();
    let custom = sources::create(
        &db,
        NewSource {
            name: "Custom Person".into(),
            url: "https://bsky.app/profile/custom.bsky.social".into(),
            kind: Some("bluesky".into()),
            seeded: false,
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    news_items::insert_ignore(
        &db,
        &[NewNewsItem {
            source_id: custom.id.clone(),
            url: "https://bsky.app/profile/custom.bsky.social/post/9".into(),
            title: "Custom post".into(),
            summary: None,
            author: None,
            published_at: None,
        }],
        now,
    )
    .await
    .unwrap();

    // validated X token: X defaults enabled, seeded Bluesky mirrors removed (with their items)
    let app = NewsApp::new(NewsConfig {
        seed_default_sources: true,
        x_bearer_token: Some("good".into()),
        x_api_base: xbase.clone(),
        ..Default::default()
    });
    app.seed(&db, &clock, dir.path()).await.unwrap();
    assert_eq!(
        keeper::store::meta::get(&db, "news:x:uid:openai")
            .await
            .unwrap()
            .as_deref(),
        Some("999"),
        "token validation caches the user lookup"
    );
    for (handle, url) in [
        ("@hwchase17", "https://x.com/hwchase17"),
        ("@LangChain", "https://x.com/langchain"),
        ("@AnthropicAI", "https://x.com/anthropicai"),
        ("@addyosmani", "https://x.com/addyosmani"),
        ("@OpenAI", "https://x.com/openai"),
    ] {
        let s = sources::get_by_url(&db, url).await.unwrap().unwrap();
        assert_eq!(s.kind, "x");
        assert_eq!(s.name, handle);
        assert_eq!(s.enabled, 1);
        assert_eq!(s.seeded, 1);
    }
    for (_, handle) in [
        "openai.xmirror.bot",
        "anthropicai.xmirror.bot",
        "addyosmanibot.bsky.social",
        "langchain.bsky.social",
        "addyosmani.bsky.social",
    ]
    .iter()
    .map(|h| ("", *h))
    {
        let url = bsky_url(handle);
        assert!(
            sources::get_by_url(&db, &url).await.unwrap().is_none(),
            "seeded mirror {url} should be removed"
        );
    }
    assert!(
        news_items::list(
            &db,
            &ItemFilter {
                limit: 50,
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .iter()
        .all(|i| i.title != "Mirror post")
    );
    // user-added Bluesky source and its item are preserved
    assert!(sources::get(&db, &custom.id).await.unwrap().is_some());
    assert!(
        news_items::list(
            &db,
            &ItemFilter {
                limit: 50,
                ..Default::default()
            }
        )
        .await
        .unwrap()
        .iter()
        .any(|i| i.title == "Custom post")
    );
    let total_after_x = sources::list(&db).await.unwrap().len();
    assert_eq!(total_after_x, 16); // 15 defaults + 1 custom - 5 mirrors + 5 X

    // idempotent restart
    app.seed(&db, &clock, dir.path()).await.unwrap();
    assert_eq!(sources::list(&db).await.unwrap().len(), 16);

    // token removed -> X defaults paused, free Bluesky defaults restored
    let free = NewsApp::new(NewsConfig {
        seed_default_sources: true,
        x_bearer_token: None,
        x_api_base: xbase.clone(),
        ..Default::default()
    });
    free.seed(&db, &clock, dir.path()).await.unwrap();
    assert_eq!(
        sources::get_by_url(&db, "https://x.com/openai")
            .await
            .unwrap()
            .unwrap()
            .enabled,
        0
    );
    let restored = sources::get_by_url(&db, "https://bsky.app/profile/openai.xmirror.bot")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.enabled, 1);
    assert_eq!(sources::list(&db).await.unwrap().len(), 21); // 16 + 5 restored mirrors
    assert!(sources::get(&db, &custom.id).await.unwrap().is_some());
}

#[tokio::test]
async fn invalid_or_unfunded_x_token_keeps_free_mirrors_active() {
    let xbase = spawn_x_auth().await;
    for token in ["bad", "nocredit"] {
        let dir = tempfile::tempdir().unwrap();
        let db = connect(&dir.path().join("t.db")).await.unwrap();
        migrate(&db).await.unwrap();
        let clock = Clock::manual(t0());
        assert!(
            keeper::seed::seed_news(&db, &clock, dir.path(), true)
                .await
                .unwrap()
        );
        let app = NewsApp::new(NewsConfig {
            seed_default_sources: true,
            x_bearer_token: Some(token.into()),
            x_api_base: xbase.clone(),
            ..Default::default()
        });
        app.seed(&db, &clock, dir.path()).await.unwrap();
        let list = sources::list(&db).await.unwrap();
        // free mirrors stay active; no X account is created/enabled on a failed validation
        assert_eq!(
            list.iter()
                .filter(|s| s.kind == "bluesky" && s.enabled == 1)
                .count(),
            5,
            "token={token}"
        );
        assert_eq!(
            list.iter()
                .filter(|s| s.kind == "x" && s.enabled == 1)
                .count(),
            0,
            "token={token}"
        );
        assert!(
            sources::get_by_url(&db, "https://bsky.app/profile/openai.xmirror.bot")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            keeper::store::meta::get(&db, "news:x:uid:openai")
                .await
                .unwrap()
                .is_none()
        );
    }
}

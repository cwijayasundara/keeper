use chrono::{TimeZone, Utc};
use keeper::api;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{Db, connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::MockProvider;
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::store::news_items::{self, NewNewsItem};
use keeper::store::sources;
use serde_json::{Value, json};
use std::sync::Arc;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 28, 8, 0, 0).unwrap()
}

async fn spawn(cfg: Config) -> (tempfile::TempDir, Arc<AppState>, String, reqwest::Client) {
    let dir = tempfile::tempdir().unwrap();
    let db: Db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let auth = Auth::parse(&cfg.auth_tokens).unwrap();
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg),
        bus: EventBus::new(128),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(auth),
        apps: keeper::apps::all(),
    });
    let app = api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    (dir, state, format!("http://{addr}"), reqwest::Client::new())
}

fn base_cfg(dir: &std::path::Path) -> Config {
    Config {
        data_dir: dir.to_path_buf(),
        ..Config::for_data_dir(dir)
    }
}

async fn j(resp: reqwest::Response) -> Value {
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap();
    serde_json::from_str(&text).unwrap_or_else(|_| panic!("non-json ({status}): {text}"))
}

#[tokio::test]
async fn sources_crud_validation_roles_and_audit() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = base_cfg(dir.path());
    cfg.auth_tokens = "tok-admin:alice:admin,tok-op:bob:operator,tok-view:carol:viewer".into();
    let (_d, state, base, c) = spawn(cfg).await;

    assert_eq!(
        c.get(format!("{base}/api/sources"))
            .bearer_auth("tok-view")
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    let viewer_post = c
        .post(format!("{base}/api/sources"))
        .bearer_auth("tok-view")
        .json(&json!({"name": "X", "url": "https://x.example/"}))
        .send()
        .await
        .unwrap();
    assert_eq!(viewer_post.status().as_u16(), 403);

    let op = |method: &str, path: &str, body: Option<Value>| {
        let mut req = match method {
            "POST" => c.post(format!("{base}{path}")).bearer_auth("tok-op"),
            "PUT" => c.put(format!("{base}{path}")).bearer_auth("tok-op"),
            "DELETE" => c.delete(format!("{base}{path}")).bearer_auth("tok-op"),
            _ => c.get(format!("{base}{path}")).bearer_auth("tok-op"),
        };
        if let Some(b) = body {
            req = req.json(&b);
        }
        req
    };

    for bad in [
        json!({"name": "X", "url": "not a url"}),
        json!({"name": "X", "url": "https://x.example/", "kind": "xml"}),
        json!({"name": "X", "url": "https://x.example/", "fetch_interval_minutes": 1}),
        json!({"name": "X", "url": "https://x.example/", "max_items": 0}),
        json!({"name": "", "url": "https://x.example/"}),
    ] {
        let r = op("POST", "/api/sources", Some(bad.clone()))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 400, "expected 400 for {bad}");
    }

    let created = j(op(
        "POST",
        "/api/sources",
        Some(json!({
            "name": "Anthropic Engineering",
            "url": "https://www.anthropic.com/engineering",
            "category": "AI",
            "fetch_interval_minutes": 30
        })),
    )
    .send()
    .await
    .unwrap())
    .await;
    let id = created["id"].as_str().unwrap().to_string();
    assert_eq!(created["name"], "Anthropic Engineering");
    assert_eq!(created["last_status"], "never");
    assert_eq!(created["unread"], 0);
    assert_eq!(created["item_count"], 0);
    assert_eq!(created["fetch_interval_minutes"], 30);

    let dup = op(
        "POST",
        "/api/sources",
        Some(json!({
            "name": "Dup", "url": "https://www.anthropic.com/engineering"
        })),
    )
    .send()
    .await
    .unwrap();
    assert_eq!(dup.status().as_u16(), 409);

    let updated = j(op(
        "PUT",
        &format!("/api/sources/{id}"),
        Some(json!({
            "category": "Research", "enabled": false, "max_items": 10
        })),
    )
    .send()
    .await
    .unwrap())
    .await;
    assert_eq!(updated["name"], "Anthropic Engineering");
    assert_eq!(updated["url"], "https://www.anthropic.com/engineering");
    assert_eq!(updated["category"], "Research");
    assert_eq!(updated["enabled"], 0);
    assert_eq!(updated["max_items"], 10);

    // counts reflect stored items
    news_items::insert_ignore(
        &state.db,
        &[NewNewsItem {
            source_id: id.clone(),
            url: "https://www.anthropic.com/engineering/story".into(),
            title: "Story".into(),
            summary: None,
            author: None,
            published_at: None,
        }],
        t0().timestamp_millis(),
    )
    .await
    .unwrap();
    let listed = j(op("GET", "/api/sources", None).send().await.unwrap()).await;
    let arr = listed["sources"].as_array().unwrap();
    assert_eq!(arr.len(), 1);
    assert_eq!(arr[0]["unread"], 1);
    assert_eq!(arr[0]["item_count"], 1);
    assert_eq!(arr[0]["new_24h"], 1);

    let del = j(op("DELETE", &format!("/api/sources/{id}"), None)
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(del["deleted"], true);
    assert_eq!(
        op("GET", &format!("/api/sources/{id}"), None)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        op("DELETE", &format!("/api/sources/{id}"), None)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );

    // audit trail: operator cannot read, admin sees source CRUD actions
    assert_eq!(
        op("GET", "/api/audit", None)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        403
    );
    let audit = j(c
        .get(format!("{base}/api/audit"))
        .bearer_auth("tok-admin")
        .send()
        .await
        .unwrap())
    .await;
    let actions: Vec<&str> = audit
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|e| e["action"].as_str())
        .collect();
    for wanted in ["source.created", "source.updated", "source.deleted"] {
        assert!(actions.contains(&wanted), "missing {wanted} in {actions:?}");
    }
    let created_entry = audit
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["action"] == "source.created")
        .unwrap();
    assert_eq!(created_entry["actor"], "bob");
}

#[tokio::test]
async fn poll_now_refuses_private_destination() {
    let dir = tempfile::tempdir().unwrap();
    let (d, _state, base, c) = spawn(base_cfg(dir.path())).await;
    let created = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"name": "Local", "url": "http://127.0.0.1:9/feed.xml"}))
        .send()
        .await
        .unwrap())
    .await;
    let id = created["id"].as_str().unwrap().to_string();
    let out = j(c
        .post(format!("{base}/api/sources/{id}/poll"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(out["status"], "error");
    assert_eq!(out["new_items"], 0);
    let err = out["error"].as_str().unwrap_or("");
    assert!(
        err.contains("public address") || err.contains("ports"),
        "{err}"
    );
    let listed = j(c.get(format!("{base}/api/sources")).send().await.unwrap()).await;
    let s = &listed["sources"][0];
    assert_eq!(s["last_status"], "error");
    assert!(
        s["last_error"]
            .as_str()
            .unwrap_or("")
            .contains("public address")
            || s["last_error"].as_str().unwrap_or("").contains("ports")
    );
    drop(d);
}

#[tokio::test]
async fn items_list_filters_and_read_actions() {
    let dir = tempfile::tempdir().unwrap();
    let (_d, state, base, c) = spawn(base_cfg(dir.path())).await;
    let now = t0().timestamp_millis();
    let a = sources::create(
        &state.db,
        sources::NewSource {
            name: "A".into(),
            url: "https://a.example/".into(),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let b = sources::create(
        &state.db,
        sources::NewSource {
            name: "B".into(),
            url: "https://b.example/".into(),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    let mk = |sid: &str, url: &str, title: &str, summary: Option<&str>| NewNewsItem {
        source_id: sid.into(),
        url: url.into(),
        title: title.into(),
        summary: summary.map(|s| s.to_string()),
        author: None,
        published_at: None,
    };
    // insert oldest first so ids ascend with first_seen (mirrors real polling order)
    let _i3 = news_items::insert_ignore(
        &state.db,
        &[mk(&b.id, "https://b.example/1", "Rust in B", None)],
        now - 3000,
    )
    .await
    .unwrap();
    let _i2 = news_items::insert_ignore(
        &state.db,
        &[mk(&a.id, "https://a.example/2", "Other story", None)],
        now - 2000,
    )
    .await
    .unwrap();
    let i1 = news_items::insert_ignore(
        &state.db,
        &[mk(
            &a.id,
            "https://a.example/1",
            "Rust news today",
            Some("about rust"),
        )],
        now - 1000,
    )
    .await
    .unwrap()
    .remove(0);
    let mut rx = state.bus.subscribe();

    let all = j(c
        .get(format!("{base}/api/news/items?limit=10"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(all["items"].as_array().unwrap().len(), 3);
    assert_eq!(all["unread_total"], 3);
    assert_eq!(all["items"][0]["source_name"], "A");
    assert!(all["items"][0].get("read_at").is_some());

    let by_src = j(c
        .get(format!("{base}/api/news/items?source_id={}", a.id))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(by_src["items"].as_array().unwrap().len(), 2);
    let search = j(c
        .get(format!("{base}/api/news/items?q=rust"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(search["items"].as_array().unwrap().len(), 2);
    let both = j(c
        .get(format!("{base}/api/news/items?q=rust&source_id={}", a.id))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(both["items"].as_array().unwrap().len(), 1);
    let older = j(c
        .get(format!("{base}/api/news/items?before_id={}", i1.id))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(older["items"].as_array().unwrap().len(), 2);

    let read = j(c
        .post(format!("{base}/api/news/items/{}/read", i1.id))
        .json(&json!({"read": true}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(read["ok"], true);
    assert!(read["item"]["read_at"].is_number());
    let unread = j(c
        .get(format!("{base}/api/news/items?unread=1"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(unread["items"].as_array().unwrap().len(), 2);
    assert_eq!(unread["unread_total"], 2);
    let kinds: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|e| e.kind)
        .collect();
    assert!(kinds.contains(&"news_item_read".to_string()), "{kinds:?}");

    assert_eq!(
        c.post(format!("{base}/api/news/items/999999/read"))
            .json(&json!({"read": true}))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );

    let all_a = j(c
        .post(format!("{base}/api/news/read-all"))
        .json(&json!({"source_id": a.id}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(all_a["updated"], 1);
    let rest = j(c
        .post(format!("{base}/api/news/read-all"))
        .json(&json!({}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(rest["updated"], 1);
    let none = j(c
        .get(format!("{base}/api/news/items"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(none["unread_total"], 0);
}

#[tokio::test]
async fn settings_roundtrip_and_validation() {
    let dir = tempfile::tempdir().unwrap();
    let mut cfg = base_cfg(dir.path());
    cfg.auth_tokens = "tok-admin:alice:admin,tok-op:bob:operator,tok-view:carol:viewer".into();
    let (_d, state, base, c) = spawn(cfg).await;
    let mut rx = state.bus.subscribe();

    let def = j(c
        .get(format!("{base}/api/news/settings"))
        .bearer_auth("tok-view")
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(def["digest_time"], "08:00");
    assert_eq!(def["tz_offset_minutes"], 0);
    assert_eq!(def["top_n"], 8);
    assert_eq!(def["interests"], "");

    let valid = json!({"digest_time": "07:30", "tz_offset_minutes": 330, "top_n": 5, "interests": "AI research"});
    assert_eq!(
        c.put(format!("{base}/api/news/settings"))
            .bearer_auth("tok-view")
            .json(&valid)
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        403
    );
    let saved = j(c
        .put(format!("{base}/api/news/settings"))
        .bearer_auth("tok-op")
        .json(&valid)
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(saved, valid);
    let got = j(c
        .get(format!("{base}/api/news/settings"))
        .bearer_auth("tok-view")
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(got, valid);
    let kinds: Vec<String> = std::iter::from_fn(|| rx.try_recv().ok())
        .map(|e| e.kind)
        .collect();
    assert!(
        kinds.contains(&"news_settings_changed".to_string()),
        "{kinds:?}"
    );

    for bad in [
        json!({"digest_time": "25:00", "tz_offset_minutes": 0, "top_n": 8, "interests": ""}),
        json!({"digest_time": "08:00", "tz_offset_minutes": 999, "top_n": 8, "interests": ""}),
        json!({"digest_time": "08:00", "tz_offset_minutes": 0, "top_n": 0, "interests": ""}),
        json!({"digest_time": "08:00", "tz_offset_minutes": 0, "top_n": 8, "interests": "x".repeat(2001)}),
    ] {
        let r = c
            .put(format!("{base}/api/news/settings"))
            .bearer_auth("tok-op")
            .json(&bad)
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 400, "expected 400 for {bad}");
    }
    let audit = j(c
        .get(format!("{base}/api/audit"))
        .bearer_auth("tok-admin")
        .send()
        .await
        .unwrap())
    .await;
    assert!(
        audit
            .as_array()
            .unwrap()
            .iter()
            .any(|e| e["action"] == "news.settings_updated" && e["actor"] == "bob")
    );
}

#[tokio::test]
async fn digest_endpoints_render_html_and_run_now() {
    let dir = tempfile::tempdir().unwrap();
    let (_d, state, base, c) = spawn(base_cfg(dir.path())).await;
    let now = t0().timestamp_millis();
    let src = sources::create(
        &state.db,
        sources::NewSource {
            name: "Lab".into(),
            url: "https://lab.example/".into(),
            ..Default::default()
        },
        now,
    )
    .await
    .unwrap();
    news_items::insert_ignore(
        &state.db,
        &[NewNewsItem {
            source_id: src.id,
            url: "https://lab.example/post".into(),
            title: "Rust & <AI> \"brief\"".into(),
            summary: Some("A story summary".into()),
            author: None,
            published_at: None,
        }],
        now - 1000,
    )
    .await
    .unwrap();

    let run = j(c
        .post(format!("{base}/api/news/digest/run"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(run["digest_date"], "2026-12-28");
    assert_eq!(run["regenerated"], true);
    assert_eq!(run["generated_by"], "fallback");
    assert!(
        run.get("html").is_none(),
        "meta must not include html: {run}"
    );
    assert!(run.get("markdown").is_none());

    let latest = j(c
        .get(format!("{base}/api/digests/latest"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(latest["digest"]["digest_date"], "2026-12-28");
    assert_eq!(latest["digest"]["item_count"], 1);

    let detail = j(c
        .get(format!("{base}/api/digests/2026-12-28"))
        .send()
        .await
        .unwrap())
    .await;
    assert!(
        detail["markdown"]
            .as_str()
            .unwrap()
            .contains("https://lab.example/post")
    );
    assert_eq!(detail["digest_date"], "2026-12-28");

    let html_resp = c
        .get(format!("{base}/api/digests/2026-12-28/html"))
        .send()
        .await
        .unwrap();
    assert_eq!(html_resp.status().as_u16(), 200);
    let ctype = html_resp
        .headers()
        .get("content-type")
        .unwrap()
        .to_str()
        .unwrap()
        .to_string();
    assert!(ctype.starts_with("text/html"), "{ctype}");
    let html = html_resp.text().await.unwrap();
    assert!(
        html.starts_with("<!doctype html>"),
        "{}",
        &html[..40.min(html.len())]
    );
    assert!(html.contains("Keeper Daily"));
    assert!(
        html.contains("Rust &amp; &lt;AI&gt; &quot;brief&quot;"),
        "{html}"
    );
    assert!(!html.contains("<AI>"));

    assert_eq!(
        c.get(format!("{base}/api/digests/2020-01-01"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        c.get(format!("{base}/api/digests/2020-01-01/html"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        404
    );
    assert_eq!(
        c.get(format!("{base}/api/digests/not-a-date"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        400
    );
    let list = j(c
        .get(format!("{base}/api/digests?limit=5"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    assert!(list[0].get("html").is_none());
}

#[tokio::test]
async fn x_sources_normalize_validate_and_items_are_separated_by_kind() {
    let dir = tempfile::tempdir().unwrap();
    let (_d, state, base, c) = spawn(base_cfg(dir.path())).await;

    // create via @handle: URL normalized, name defaults to @handle
    let created = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"kind": "x", "url": "@OpenAI", "category": "X"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(created["kind"], "x");
    assert_eq!(created["url"], "https://x.com/openai");
    assert_eq!(created["name"], "@openai");
    let xid = created["id"].as_str().unwrap().to_string();

    // twitter.com URL and bare handle normalize to the same canonical URL -> duplicate 409
    let dup = c
        .post(format!("{base}/api/sources"))
        .json(&json!({"name": "OpenAI X", "kind": "x", "url": "https://twitter.com/OpenAI"}))
        .send()
        .await
        .unwrap();
    assert_eq!(dup.status().as_u16(), 409);

    // invalid X handle rejected
    for bad in [
        "@bad handle!",
        "https://x.com/this_handle_is_too_long",
        "https://example.com/OpenAI",
    ] {
        let r = c
            .post(format!("{base}/api/sources"))
            .json(&json!({"kind": "x", "url": bad}))
            .send()
            .await
            .unwrap();
        assert_eq!(r.status().as_u16(), 400, "expected 400 for {bad}");
    }

    // second X account added by profile URL
    let created2 = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"name": "@LangChain", "kind": "x", "url": "x.com/LangChain"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(created2["url"], "https://x.com/langchain");
    let xid2 = created2["id"].as_str().unwrap().to_string();

    // web source + items
    let web = j(c
        .post(format!("{base}/api/sources"))
        .json(&json!({"name": "Web Source", "url": "https://web.example/"}))
        .send()
        .await
        .unwrap())
    .await;
    let wid = web["id"].as_str().unwrap().to_string();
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
            mk(&wid, "https://web.example/story-1", "Web one"),
            mk(&xid, "https://x.com/openai/status/1", "X one"),
            mk(&xid2, "https://x.com/langchain/status/2", "X two"),
        ],
        now,
    )
    .await
    .unwrap();

    // kind=x returns only X items with source_kind and filtered unread total
    let x_list = j(c
        .get(format!("{base}/api/news/items?kind=x&limit=10"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(x_list["items"].as_array().unwrap().len(), 2);
    assert_eq!(x_list["unread_total"], 2);
    assert!(
        x_list["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|i| i["source_kind"] == "x")
    );
    // exclude_kind=x returns only web items and its own unread total
    let web_list = j(c
        .get(format!("{base}/api/news/items?exclude_kind=x&limit=10"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(web_list["items"].as_array().unwrap().len(), 1);
    assert_eq!(web_list["unread_total"], 1);
    assert_eq!(web_list["items"][0]["source_kind"], "auto");

    // mark-all-read scoped to web must not touch X unread items
    let ra = j(c
        .post(format!("{base}/api/news/read-all"))
        .json(&json!({"exclude_kind": "x"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(ra["updated"], 1);
    let x_still = j(c
        .get(format!("{base}/api/news/items?kind=x"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(x_still["unread_total"], 2);
    let rax = j(c
        .post(format!("{base}/api/news/read-all"))
        .json(&json!({"kind": "x"}))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(rax["updated"], 2);
    let web_after = j(c
        .get(format!("{base}/api/news/items?exclude_kind=x"))
        .send()
        .await
        .unwrap())
    .await;
    assert_eq!(web_after["unread_total"], 0);
}

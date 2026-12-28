use chrono::{TimeZone, Utc};
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{Db, connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, Usage};
use keeper::news::digest::{due_digest_date, generate_digest, local_date_time, run_due_digest};
use keeper::news::settings::NewsSettings;
use keeper::policy::{Policy, Pricing};
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::store::digests::{self, NewDigest};
use keeper::store::news_items::{self, NewNewsItem};
use keeper::store::{outbox, runs, sources};
use std::sync::Arc;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 28, 8, 0, 0).unwrap()
}

fn ms(y: i32, m: u32, d: u32, h: u32, mi: u32) -> i64 {
    Utc.with_ymd_and_hms(y, m, d, h, mi, 0)
        .unwrap()
        .timestamp_millis()
}

struct Ctx {
    _dir: tempfile::TempDir,
    state: Arc<AppState>,
}

async fn setup(mock: Arc<MockProvider>) -> Ctx {
    let dir = tempfile::tempdir().unwrap();
    let db: Db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let policy = Policy {
        pricing: Pricing {
            input_per_mtok: 10.0,
            output_per_mtok: 20.0,
        },
        ..Policy::default()
    };
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::for_data_dir(dir.path())
    };
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: mock.clone(),
        policy: Arc::new(policy),
        config: Arc::new(cfg),
        bus: EventBus::new(128),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: keeper::apps::all(),
    });
    Ctx { _dir: dir, state }
}

async fn add_source(state: &AppState, name: &str, url: &str) -> String {
    sources::create(
        &state.db,
        sources::NewSource {
            name: name.into(),
            url: url.into(),
            ..Default::default()
        },
        t0().timestamp_millis(),
    )
    .await
    .unwrap()
    .id
}

async fn add_item(
    state: &AppState,
    source_id: &str,
    url: &str,
    title: &str,
    summary: Option<&str>,
    seen: i64,
) -> news_items::NewsItem {
    news_items::insert_ignore(
        &state.db,
        &[NewNewsItem {
            source_id: source_id.into(),
            url: url.into(),
            title: title.into(),
            summary: summary.map(|s| s.to_string()),
            author: None,
            published_at: None,
        }],
        seen,
    )
    .await
    .unwrap()
    .into_iter()
    .next()
    .unwrap()
}

fn digest_row(date: &str) -> NewDigest {
    NewDigest {
        digest_date: date.into(),
        window_start: 1,
        window_end: 2,
        headline: "H".into(),
        markdown: "M".into(),
        html: "<!doctype html>".into(),
        generated_by: "fallback".into(),
        fallback_reason: None,
        content_hash: "h".into(),
        item_count: 0,
        model: None,
        run_id: None,
    }
}

#[tokio::test]
async fn local_date_time_and_due_respect_gmt() {
    let ctx = setup(Arc::new(MockProvider::heuristic())).await;
    let state = &ctx.state;
    let now_ms = ms(2026, 12, 28, 8, 0);
    let (d, mins) = local_date_time(ms(2026, 12, 28, 7, 59), 0);
    assert_eq!(d, "2026-12-28");
    assert_eq!(mins, 479);
    let settings = NewsSettings::default();
    assert_eq!(settings.digest_time, "08:00");
    assert_eq!(settings.tz_offset_minutes, 0);
    assert_eq!(settings.top_n, 8);

    assert_eq!(
        due_digest_date(&state.db, ms(2026, 12, 28, 7, 59), &settings)
            .await
            .unwrap(),
        None
    );
    assert_eq!(
        due_digest_date(&state.db, now_ms, &settings).await.unwrap(),
        Some("2026-12-28".into())
    );
    // +05:30 (Asia/Colombo) shifts the local due time: 02:30Z = 08:00 local
    let ist = NewsSettings {
        tz_offset_minutes: 330,
        ..Default::default()
    };
    assert_eq!(local_date_time(ms(2026, 12, 28, 2, 30), 330).1, 480);
    assert_eq!(
        due_digest_date(&state.db, ms(2026, 12, 28, 2, 30), &ist)
            .await
            .unwrap(),
        Some("2026-12-28".into())
    );
    assert_eq!(
        local_date_time(ms(2026, 12, 28, 20, 0), 330).0,
        "2026-12-29"
    );

    digests::upsert(&state.db, digest_row("2026-12-28"), now_ms)
        .await
        .unwrap();
    assert_eq!(
        due_digest_date(&state.db, ms(2026, 12, 28, 9, 0), &settings)
            .await
            .unwrap(),
        None
    );
}

#[tokio::test]
async fn digest_fallback_renders_escaped_html_grouped_by_source() {
    let ctx = setup(Arc::new(MockProvider::heuristic())).await;
    let state = &ctx.state;
    let now = t0().timestamp_millis();
    let explainer = add_source(state, "Explainer", "https://x.example/").await;
    let other = add_source(state, "Other Site", "https://y.example/").await;
    add_item(
        state,
        &explainer,
        "https://x.example/a?utm_source=rss",
        "<script>alert(1)</script>",
        Some("\"><img src=x onerror=alert(2)>"),
        now - 1000,
    )
    .await;
    add_item(
        state,
        &explainer,
        "https://x.example/b",
        "Rust & AI <news>",
        None,
        now - 2000,
    )
    .await;
    add_item(
        state,
        &other,
        "javascript:alert(3)",
        "Bad link",
        None,
        now - 3000,
    )
    .await;

    let digest = generate_digest(state, "2026-12-28", now).await.unwrap();
    assert_eq!(digest.generated_by, "fallback");
    assert!(digest.fallback_reason.is_some());
    let html = &digest.html;
    assert!(
        html.starts_with("<!doctype html>"),
        "{}",
        &html[..60.min(html.len())]
    );
    assert!(html.contains("<style>") && html.contains("target=\"_blank\""));
    assert!(html.contains("Keeper Daily"));
    assert!(
        html.contains("&lt;script&gt;alert(1)&lt;/script&gt;"),
        "{html}"
    );
    assert!(!html.contains("<script>alert(1)</script>"));
    assert!(!html.contains("<img"), "raw img tag leaked: {html}");
    assert!(html.contains("Explainer") && html.contains("Other Site"));
    // javascript: URLs are never rendered as links; the title is shown inert
    assert!(!html.contains("javascript:"), "unsafe href leaked");
    assert!(html.contains("Bad link"));
    assert!(digest.markdown.contains("https://x.example/a"));
    assert!(!digest.markdown.contains("utm_source"));
    assert!(!digest.markdown.contains("javascript:"));

    let links: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT item_id, rank FROM digest_items WHERE digest_id=? ORDER BY item_id")
            .bind(&digest.id)
            .fetch_all(&state.db)
            .await
            .unwrap();
    assert_eq!(links.len(), 3);
    assert!(links.iter().all(|(_, r)| r.is_none()));

    let file = ctx._dir.path().join("digests/2026-12-28.html");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), digest.html);

    let run_list = runs::list(&state.db, 5).await.unwrap();
    assert_eq!(run_list.len(), 1);
    assert_eq!(run_list[0].trigger, "digest");
    assert_eq!(run_list[0].status, "done");
    assert_eq!(run_list[0].outcome.as_deref(), Some("messaged"));
    assert_eq!(run_list[0].model_calls, 1);
    assert_eq!(run_list[0].steps_count, 1);
    let steps = runs::steps(&state.db, &run_list[0].id).await.unwrap();
    assert_eq!(steps.len(), 1);
    assert_eq!(steps[0].kind, "model");
    assert_eq!(steps[0].name, "digest");
    assert_eq!(steps[0].outcome.as_deref(), Some("fallback"));

    let outbox_rows = outbox::list(&state.db, 10).await.unwrap();
    assert_eq!(outbox_rows.len(), 1);
    assert!(outbox_rows[0].body.contains("https://x.example/a"));
    assert_eq!(digest.outbox_id, Some(outbox_rows[0].id));
}

#[tokio::test]
async fn digest_model_json_plan_ranks_and_validates_ids() {
    let mock = Arc::new(MockProvider::scripted(vec![]));
    let ctx = setup(mock.clone()).await;
    let state = &ctx.state;
    let now = t0().timestamp_millis();
    let src = add_source(state, "Lab", "https://lab.example/").await;
    let a = add_item(
        state,
        &src,
        "https://lab.example/one",
        "First story",
        Some("Sum one"),
        now - 1000,
    )
    .await;
    let _b = add_item(
        state,
        &src,
        "https://lab.example/two",
        "Second story",
        None,
        now - 2000,
    )
    .await;

    let plan = format!(
        r#"{{"headline":"Today in AI","intro":"A short intro.","sections":[{{"title":"Models","items":[{{"id":{},"blurb":"Big release."}},{{"id":999999,"blurb":"Ghost"}}]}},{{"title":"Empty","items":[]}}]}}"#,
        a.id
    );
    let resp = CompletionResponse {
        text: plan.clone(),
        tool_calls: vec![],
        usage: Usage {
            input_tokens: 100,
            output_tokens: 50,
        },
    };
    mock.set_responses(vec![ScriptedItem::from(resp.clone())]);
    let digest = generate_digest(state, "2026-12-28", now).await.unwrap();
    assert_eq!(digest.generated_by, "model", "{:?}", digest.fallback_reason);
    assert!(digest.fallback_reason.is_none());
    assert_eq!(digest.headline, "Today in AI");
    let html = &digest.html;
    assert!(html.contains("Today in AI"));
    assert!(html.contains("Big release."));
    assert!(html.contains("Models"));
    assert!(!html.contains("Ghost"), "invented id leaked: {html}");
    assert!(
        html.contains("Second story"),
        "unpicked item should appear under Also new"
    );

    let ranks: Vec<(i64, Option<i64>)> =
        sqlx::query_as("SELECT item_id, rank FROM digest_items WHERE digest_id=? ORDER BY item_id")
            .bind(&digest.id)
            .fetch_all(&state.db)
            .await
            .unwrap();
    assert_eq!(ranks.len(), 2);
    assert!(
        ranks.iter().any(|(id, r)| *id == a.id && *r == Some(1)),
        "{ranks:?}"
    );

    let run = runs::list(&state.db, 5)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(run.model_calls, 1);
    assert_eq!(run.input_tokens, 100);
    assert_eq!(run.output_tokens, 50);
    let expected_cost = (100.0 * 10.0 + 50.0 * 20.0) / 1_000_000.0;
    assert!(
        (run.cost_usd - expected_cost).abs() < 1e-9,
        "{}",
        run.cost_usd
    );
    assert_eq!(outbox::list(&state.db, 10).await.unwrap().len(), 1);

    // Re-running with identical output: same digest row, no duplicate outbox push
    mock.set_responses(vec![ScriptedItem::from(resp)]);
    let again = generate_digest(state, "2026-12-28", now + 1000)
        .await
        .unwrap();
    assert_eq!(again.id, digest.id);
    assert_eq!(outbox::list(&state.db, 10).await.unwrap().len(), 1);

    // New item changes the rendered brief: same row, outbox pushed again
    add_item(
        state,
        &src,
        "https://lab.example/three",
        "Third story",
        None,
        now - 500,
    )
    .await;
    let changed = generate_digest(state, "2026-12-28", now + 2000)
        .await
        .unwrap();
    assert_eq!(changed.id, digest.id);
    assert_eq!(outbox::list(&state.db, 10).await.unwrap().len(), 2);
}

#[tokio::test]
async fn digest_malformed_json_and_provider_error_fall_back() {
    let mock = Arc::new(MockProvider::scripted(vec![]));
    let ctx = setup(mock.clone()).await;
    let state = &ctx.state;
    let now = t0().timestamp_millis();
    let src = add_source(state, "Lab", "https://lab.example/").await;
    add_item(
        state,
        &src,
        "https://lab.example/one",
        "First story",
        Some("Sum"),
        now - 1000,
    )
    .await;

    mock.set_responses(vec![ScriptedItem::from(CompletionResponse::text(
        "{\"headline\": \"cut off",
    ))]);
    let d1 = generate_digest(state, "2026-12-28", now).await.unwrap();
    assert_eq!(d1.generated_by, "fallback");
    let reason = d1.fallback_reason.clone().unwrap_or_default();
    assert!(
        reason.to_lowercase().contains("json") || reason.to_lowercase().contains("plan"),
        "{reason}"
    );
    assert!(d1.html.starts_with("<!doctype html>"));

    mock.set_responses(vec![ScriptedItem::Error("boom provider".into())]);
    let d2 = generate_digest(state, "2026-12-29", now).await.unwrap();
    assert_eq!(d2.generated_by, "fallback");
    assert!(
        d2.fallback_reason
            .unwrap_or_default()
            .contains("boom provider")
    );
    assert!(d2.html.starts_with("<!doctype html>"));
    assert!(d2.html.contains("First story"));
}

#[tokio::test]
async fn quiet_day_digest_with_zero_items() {
    let mock = Arc::new(MockProvider::scripted(vec![]));
    let ctx = setup(mock.clone()).await;
    let state = &ctx.state;
    let now = t0().timestamp_millis();
    let digest = generate_digest(state, "2026-12-28", now).await.unwrap();
    assert_eq!(digest.item_count, 0);
    assert_eq!(digest.generated_by, "fallback");
    assert!(digest.html.contains("No new items in the last 24 hours."));
    let run = runs::list(&state.db, 5)
        .await
        .unwrap()
        .into_iter()
        .next()
        .unwrap();
    assert_eq!(run.outcome.as_deref(), Some("quiet"));
    assert_eq!(run.model_calls, 0);
    assert_eq!(outbox::list(&state.db, 10).await.unwrap().len(), 1);
    assert!(
        mock.requests().is_empty(),
        "model is not called on a quiet day"
    );
}

#[tokio::test]
async fn run_due_digest_catches_up_once_and_serializes() {
    let ctx = setup(Arc::new(MockProvider::heuristic())).await;
    let state = &ctx.state;
    let early = ms(2026, 12, 28, 7, 0);
    assert!(run_due_digest(state, early).await.unwrap().is_none());
    let at = ms(2026, 12, 28, 8, 5);
    // two concurrent due runs must produce exactly one digest
    let (a, b) = tokio::join!(run_due_digest(state, at), run_due_digest(state, at));
    let a = a.unwrap();
    let b = b.unwrap();
    assert!(
        a.is_some() ^ b.is_some(),
        "expected exactly one digest, got {:?} / {:?}",
        a.is_some(),
        b.is_some()
    );
    let made = a.or(b).unwrap();
    assert_eq!(made.digest_date, "2026-12-28");
    assert!(run_due_digest(state, at + 1000).await.unwrap().is_none());
    assert_eq!(digests::list(&state.db, 10).await.unwrap().len(), 1);
}

struct SlowProvider;

#[async_trait::async_trait]
impl keeper::model::Provider for SlowProvider {
    async fn complete(
        &self,
        _req: &keeper::model::CompletionRequest,
    ) -> Result<CompletionResponse, keeper::model::ProviderError> {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        Ok(CompletionResponse::text("not json"))
    }

    fn name(&self) -> &str {
        "slow-mock"
    }
}

#[tokio::test]
async fn digest_reports_work_in_progress_while_generating() {
    let dir = tempfile::tempdir().unwrap();
    let db: Db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let now = t0().timestamp_millis();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::for_data_dir(dir.path())
    };
    let state = Arc::new(AppState {
        db,
        clock: Clock::manual(t0()),
        provider: Arc::new(SlowProvider),
        policy: Arc::new(Policy::default()),
        config: Arc::new(cfg),
        bus: EventBus::new(128),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: keeper::apps::all(),
    });
    let src = add_source(&state, "Lab", "https://lab.example/").await;
    add_item(
        &state,
        &src,
        "https://lab.example/one",
        "First story",
        None,
        now - 1000,
    )
    .await;
    let st = state.clone();
    let handle = tokio::spawn(async move { generate_digest(&st, "2026-12-28", now).await });
    let mut seen = false;
    for _ in 0..100 {
        if keeper::news::digest::is_generating() {
            seen = true;
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    assert!(
        seen,
        "is_generating should be true while a digest is being generated"
    );
    let digest = handle.await.unwrap().unwrap();
    assert_eq!(digest.generated_by, "fallback");
}

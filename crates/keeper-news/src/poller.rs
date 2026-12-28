//! Deterministic source polling: fetch → parse/discover → canonicalize → dedupe → store.
use crate::app::NewsConfig;
use crate::parse::{RawItem, discover_feed_links, extract_html_items, parse_feed};
use crate::store::news_items::{self, NewNewsItem};
use crate::store::sources::{self, Source};
use crate::url::canonical;
use futures_util::stream::{self, StreamExt};
use keeper_core::bus::EventBus;
use keeper_core::db::Db;
use keeper_web::net::{FetchOptions, Page, fetch_with_options};
use serde::Serialize;
use serde_json::json;

#[derive(Clone, Debug, Serialize)]
pub struct PollOutcome {
    pub source_id: String,
    pub status: String,
    pub new_items: usize,
    pub error: Option<String>,
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        s.chars()
            .take(max)
            .collect::<String>()
            .trim_end()
            .to_string()
    }
}

/// News sources may be large (e.g. METR's feed.xml is ~6.6 MB of full-content RSS); allow up to
/// 12 MB for polling while the general web_fetch tool keeps its 2 MB cap.
const NEWS_FETCH_MAX_BYTES: usize = 12_000_000;

async fn fetch_page(url: &str, allow_private: bool) -> Result<Page, String> {
    let page = fetch_with_options(
        url,
        &[],
        FetchOptions {
            allow_private,
            max_bytes: NEWS_FETCH_MAX_BYTES,
        },
    )
    .await
    .map_err(|e| e.to_string())?;
    if page.status >= 400 {
        return Err(format!("HTTP {}", page.status));
    }
    Ok(page)
}

fn detect_feed_kind(body: &str) -> &'static str {
    if body.to_ascii_lowercase().contains("<feed") {
        "atom"
    } else {
        "rss"
    }
}

fn to_new_items(source_id: &str, base_url: &str, raw: Vec<RawItem>) -> Vec<NewNewsItem> {
    raw.into_iter()
        .filter_map(|r| {
            let url = canonical(&r.url, Some(base_url))?;
            let title = truncate(r.title.trim(), 300);
            if title.is_empty() {
                return None;
            }
            Some(NewNewsItem {
                source_id: source_id.to_string(),
                url,
                title,
                summary: r
                    .summary
                    .map(|s| truncate(s.trim(), 500))
                    .filter(|s| !s.is_empty()),
                author: r.author,
                published_at: r.published_at,
            })
        })
        .collect()
}

struct Collected {
    raw: Vec<RawItem>,
    base_url: String,
    feed_url: Option<String>,
    kind: Option<String>,
}

async fn collect(source: &Source, allow_private: bool) -> Result<Collected, String> {
    if let Some(feed_url) = &source.feed_url {
        let page = fetch_page(feed_url, allow_private).await?;
        let feed = parse_feed(page.body.as_bytes()).ok_or("feed could not be parsed")?;
        return Ok(Collected {
            raw: feed
                .items
                .into_iter()
                .take(source.max_items.max(1) as usize)
                .collect(),
            base_url: page.url.clone(),
            feed_url: None,
            kind: Some(detect_feed_kind(&page.body).to_string()),
        });
    }
    match source.kind.as_str() {
        "rss" | "atom" => {
            let page = fetch_page(&source.url, allow_private).await?;
            let feed = parse_feed(page.body.as_bytes()).ok_or("feed could not be parsed")?;
            Ok(Collected {
                raw: feed
                    .items
                    .into_iter()
                    .take(source.max_items.max(1) as usize)
                    .collect(),
                base_url: page.url,
                feed_url: None,
                kind: None,
            })
        }
        "html" => {
            let page = fetch_page(&source.url, allow_private).await?;
            let raw = extract_html_items(
                &page.body,
                &page.url,
                source.item_selector.as_deref(),
                source.include_pattern.as_deref(),
                source.max_items.max(1) as usize,
            );
            Ok(Collected {
                raw,
                base_url: page.url,
                feed_url: None,
                kind: None,
            })
        }
        _ => {
            let page = fetch_page(&source.url, allow_private).await?;
            if let Some(feed) = parse_feed(page.body.as_bytes()) {
                return Ok(Collected {
                    raw: feed
                        .items
                        .into_iter()
                        .take(source.max_items.max(1) as usize)
                        .collect(),
                    base_url: page.url.clone(),
                    feed_url: None,
                    kind: Some(detect_feed_kind(&page.body).to_string()),
                });
            }
            for link in discover_feed_links(&page.body, &page.url)
                .into_iter()
                .take(3)
            {
                let Ok(feed_page) = fetch_page(&link, allow_private).await else {
                    continue;
                };
                if let Some(feed) = parse_feed(feed_page.body.as_bytes()) {
                    return Ok(Collected {
                        raw: feed
                            .items
                            .into_iter()
                            .take(source.max_items.max(1) as usize)
                            .collect(),
                        base_url: feed_page.url.clone(),
                        feed_url: Some(link),
                        kind: Some(detect_feed_kind(&feed_page.body).to_string()),
                    });
                }
            }
            let raw = extract_html_items(
                &page.body,
                &page.url,
                source.item_selector.as_deref(),
                source.include_pattern.as_deref(),
                source.max_items.max(1) as usize,
            );
            Ok(Collected {
                raw,
                base_url: page.url,
                feed_url: None,
                kind: Some("html".to_string()),
            })
        }
    }
}

/// Poll one source, record the outcome on the source row, and publish SSE invalidation events.
pub async fn poll_source(
    db: &Db,
    bus: &EventBus,
    source: &Source,
    cfg: &NewsConfig,
    now: i64,
) -> anyhow::Result<PollOutcome> {
    if source.kind == "x" {
        return poll_x_source(db, bus, source, cfg, now).await;
    }
    if source.kind == "bluesky" {
        return poll_bluesky_source(db, bus, source, cfg, now).await;
    }
    if source.kind == "hn" {
        return poll_hn_source(db, bus, source, cfg, now).await;
    }
    match collect(source, cfg.allow_private_hosts).await {
        Ok(c) => {
            let items = to_new_items(&source.id, &c.base_url, c.raw);
            let inserted = news_items::insert_ignore(db, &items, now).await?;
            let n = inserted.len();
            if n > 0 {
                bus.publish(
                    "news_items_added",
                    json!({"source_id": source.id, "count": n}),
                );
            }
            sources::mark_polled(
                db,
                &source.id,
                "ok",
                None,
                n as i64,
                c.feed_url.as_deref(),
                c.kind.as_deref(),
                now,
            )
            .await?;
            bus.publish("source_changed", json!({"source_id": source.id}));
            bus.publish(
                "source_polled",
                json!({"source_id": source.id, "status": "ok", "new_items": n, "error": null}),
            );
            Ok(PollOutcome {
                source_id: source.id.clone(),
                status: "ok".into(),
                new_items: n,
                error: None,
            })
        }
        Err(err) => {
            sources::mark_polled(db, &source.id, "error", Some(&err), 0, None, None, now).await?;
            bus.publish("source_changed", json!({"source_id": source.id}));
            bus.publish(
                "source_polled",
                json!({"source_id": source.id, "status": "error", "new_items": 0, "error": err}),
            );
            Ok(PollOutcome {
                source_id: source.id.clone(),
                status: "error".into(),
                new_items: 0,
                error: Some(err),
            })
        }
    }
}

/// Poll an X account source via the official API (incremental `since_id` cursor, cached user id).
async fn poll_x_source(
    db: &Db,
    bus: &EventBus,
    source: &Source,
    cfg: &NewsConfig,
    now: i64,
) -> anyhow::Result<PollOutcome> {
    async fn fetch_and_store(
        db: &Db,
        source: &Source,
        cfg: &NewsConfig,
        now: i64,
    ) -> Result<usize, String> {
        let token = cfg
            .x_bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .ok_or_else(|| crate::x::X_TOKEN_HINT.to_string())?;
        let handle = crate::x::parse_handle(&source.url)
            .ok_or_else(|| format!("invalid X source URL/handle: {}", source.url))?;
        let uid_key = format!("news:x:uid:{handle}");
        let uid = match keeper_core::store::meta::get(db, &uid_key)
            .await
            .map_err(|e| e.to_string())?
        {
            Some(v) if !v.trim().is_empty() => v,
            _ => {
                let id = crate::x::resolve_user_id(token, &cfg.x_api_base, &handle).await?;
                keeper_core::store::meta::set(db, &uid_key, &id)
                    .await
                    .map_err(|e| e.to_string())?;
                id
            }
        };
        let since_key = format!("news:x:since:{}", source.id);
        let since = keeper_core::store::meta::get(db, &since_key)
            .await
            .map_err(|e| e.to_string())?;
        let fetched = crate::x::fetch_user_posts(
            token,
            &cfg.x_api_base,
            &handle,
            &uid,
            since.as_deref(),
            source.max_items,
        )
        .await?;
        let mut items = Vec::new();
        // X returns newest-first; insert oldest-first so the shared `first_seen_at, id DESC`
        // ordering lists the newest post first when a poll inserts several at once.
        let mut fetched_items = fetched.items;
        fetched_items.sort_by_key(|r| r.published_at);
        for raw in fetched_items {
            let Some(url) = canonical(&raw.url, None) else {
                continue;
            };
            let title = truncate(raw.title.trim(), 300);
            if title.is_empty() {
                continue;
            }
            items.push(NewNewsItem {
                source_id: source.id.clone(),
                url,
                title,
                summary: raw
                    .summary
                    .map(|s| truncate(s.trim(), 500))
                    .filter(|s| !s.is_empty()),
                author: raw.author,
                published_at: raw.published_at,
            });
        }
        let inserted = news_items::insert_ignore(db, &items, now)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(newest) = fetched.newest_id {
            let should_update = match since.as_deref().filter(|s| !s.is_empty()) {
                Some(prev) => crate::x::is_newer_id(&newest, prev),
                None => true,
            };
            if should_update {
                keeper_core::store::meta::set(db, &since_key, &newest)
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(inserted.len())
    }

    match fetch_and_store(db, source, cfg, now).await {
        Ok(n) => {
            if n > 0 {
                bus.publish(
                    "news_items_added",
                    json!({"source_id": source.id, "count": n}),
                );
            }
            sources::mark_polled(db, &source.id, "ok", None, n as i64, None, None, now).await?;
            bus.publish("source_changed", json!({"source_id": source.id}));
            bus.publish(
                "source_polled",
                json!({"source_id": source.id, "status": "ok", "new_items": n, "error": null}),
            );
            Ok(PollOutcome {
                source_id: source.id.clone(),
                status: "ok".into(),
                new_items: n,
                error: None,
            })
        }
        Err(err) => {
            sources::mark_polled(db, &source.id, "error", Some(&err), 0, None, None, now).await?;
            bus.publish("source_changed", json!({"source_id": source.id}));
            bus.publish(
                "source_polled",
                json!({"source_id": source.id, "status": "error", "new_items": 0, "error": err}),
            );
            Ok(PollOutcome {
                source_id: source.id.clone(),
                status: "error".into(),
                new_items: 0,
                error: Some(err),
            })
        }
    }
}

async fn finish_source_poll(
    db: &Db,
    bus: &EventBus,
    source: &Source,
    result: Result<usize, String>,
    now: i64,
) -> anyhow::Result<PollOutcome> {
    match result {
        Ok(n) => {
            if n > 0 {
                bus.publish(
                    "news_items_added",
                    json!({"source_id": source.id, "count": n}),
                );
            }
            sources::mark_polled(db, &source.id, "ok", None, n as i64, None, None, now).await?;
            bus.publish("source_changed", json!({"source_id": source.id}));
            bus.publish(
                "source_polled",
                json!({"source_id": source.id, "status": "ok", "new_items": n, "error": null}),
            );
            Ok(PollOutcome {
                source_id: source.id.clone(),
                status: "ok".into(),
                new_items: n,
                error: None,
            })
        }
        Err(err) => {
            sources::mark_polled(db, &source.id, "error", Some(&err), 0, None, None, now).await?;
            bus.publish("source_changed", json!({"source_id": source.id}));
            bus.publish(
                "source_polled",
                json!({"source_id": source.id, "status": "error", "new_items": 0, "error": err}),
            );
            Ok(PollOutcome {
                source_id: source.id.clone(),
                status: "error".into(),
                new_items: 0,
                error: Some(err),
            })
        }
    }
}

fn store_raw_items(source_id: &str, raw: Vec<RawItem>) -> Vec<NewNewsItem> {
    let mut sorted = raw;
    sorted.sort_by_key(|r| r.published_at);
    sorted
        .into_iter()
        .filter_map(|r| {
            let url = canonical(&r.url, None)?;
            let title = truncate(r.title.trim(), 300);
            if title.is_empty() {
                return None;
            }
            Some(NewNewsItem {
                source_id: source_id.to_string(),
                url,
                title,
                summary: r
                    .summary
                    .map(|s| truncate(s.trim(), 500))
                    .filter(|s| !s.is_empty()),
                author: r.author,
                published_at: r.published_at,
            })
        })
        .collect()
}

/// Poll a Bluesky account through the free public AppView API (no token required).
async fn poll_bluesky_source(
    db: &Db,
    bus: &EventBus,
    source: &Source,
    cfg: &NewsConfig,
    now: i64,
) -> anyhow::Result<PollOutcome> {
    let result: Result<usize, String> = async {
        let handle = crate::bluesky::parse_handle(&source.url)
            .ok_or_else(|| format!("invalid Bluesky handle: {}", source.url))?;
        let raw =
            crate::bluesky::fetch_posts(&handle, &cfg.bluesky_api_base, source.max_items).await?;
        let items = store_raw_items(&source.id, raw);
        let inserted = news_items::insert_ignore(db, &items, now)
            .await
            .map_err(|e| e.to_string())?;
        Ok(inserted.len())
    }
    .await;
    finish_source_poll(db, bus, source, result, now).await
}

/// Poll a Hacker News search query through the free Algolia API with an incremental cursor.
async fn poll_hn_source(
    db: &Db,
    bus: &EventBus,
    source: &Source,
    cfg: &NewsConfig,
    now: i64,
) -> anyhow::Result<PollOutcome> {
    let result: Result<usize, String> = async {
        let query = crate::hn::parse_query(&source.url)
            .ok_or_else(|| format!("invalid Hacker News query: {}", source.url))?;
        let cursor_key = format!("news:hn:since:{}", source.id);
        let since = keeper_core::store::meta::get(db, &cursor_key)
            .await
            .map_err(|e| e.to_string())?
            .and_then(|v| v.trim().parse::<i64>().ok());
        let fetched =
            crate::hn::fetch_stories(&query, &cfg.hn_api_base, since, now, source.max_items)
                .await?;
        let items = store_raw_items(&source.id, fetched.items);
        let inserted = news_items::insert_ignore(db, &items, now)
            .await
            .map_err(|e| e.to_string())?;
        if let Some(newest) = fetched.newest_created_i {
            let should_update = since.map(|cur| newest > cur).unwrap_or(true);
            if should_update {
                keeper_core::store::meta::set(db, &cursor_key, &newest.to_string())
                    .await
                    .map_err(|e| e.to_string())?;
            }
        }
        Ok(inserted.len())
    }
    .await;
    finish_source_poll(db, bus, source, result, now).await
}

/// Poll up to `limit` sources whose interval has elapsed, with bounded concurrency.
pub async fn poll_due(
    db: &Db,
    bus: &EventBus,
    now: i64,
    cfg: &NewsConfig,
    concurrency: usize,
    limit: usize,
) -> anyhow::Result<Vec<PollOutcome>> {
    let due = sources::due(db, now, limit as i64).await?;
    if due.is_empty() {
        return Ok(Vec::new());
    }
    let results: Vec<anyhow::Result<PollOutcome>> = stream::iter(due.into_iter().map(|src| {
        let db = db.clone();
        let bus = bus.clone();
        let cfg = cfg.clone();
        async move { poll_source(&db, &bus, &src, &cfg, now).await }
    }))
    .buffer_unordered(concurrency.max(1))
    .collect()
    .await;
    let mut out = Vec::new();
    for r in results {
        match r {
            Ok(o) => out.push(o),
            Err(e) => tracing::warn!(error = %e, "news poll failed"),
        }
    }
    Ok(out)
}

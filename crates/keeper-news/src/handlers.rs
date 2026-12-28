//! HTTP handlers for the news watcher app (sources, items, settings, digests).
use crate::app::NewsConfig;
use crate::store::{digests, news_items, sources};
use axum::Extension;
use axum::Json;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderValue, header};
use axum::response::{IntoResponse, Response};
use keeper_core::api::RequestId;
use keeper_core::api::handlers::{ApiError, audit_event};
use keeper_core::auth::Actor;
use keeper_core::runtime::AppState;
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

#[derive(Deserialize)]
pub struct SourceBody {
    name: Option<String>,
    url: Option<String>,
    kind: Option<String>,
    category: Option<String>,
    fetch_interval_minutes: Option<i64>,
    max_items: Option<i64>,
    item_selector: Option<String>,
    include_pattern: Option<String>,
    enabled: Option<bool>,
}

/// Normalize an `x` source: accept `@handle`, `handle`, `x.com/handle`, `twitter.com/handle`
/// or a profile/post URL; store the canonical `https://x.com/<handle>` and default the name.
fn normalize_x_source(s: &mut sources::NewSource) -> Result<(), ApiError> {
    match s.kind.as_deref() {
        Some("x") => {
            let handle = crate::x::parse_handle(&s.url).ok_or_else(|| {
                ApiError::bad(
                    "X source URL must be an X handle or profile URL (e.g. @OpenAI or https://x.com/OpenAI)",
                )
            })?;
            s.url = crate::x::profile_url(&handle);
            if s.name.trim().is_empty() {
                s.name = format!("@{handle}");
            }
        }
        Some("bluesky") => {
            let handle = crate::bluesky::parse_handle(&s.url).ok_or_else(|| {
                ApiError::bad(
                    "Bluesky source must be a handle or profile URL (e.g. @openai.xmirror.bot or https://bsky.app/profile/openai.xmirror.bot)",
                )
            })?;
            s.url = crate::bluesky::profile_url(&handle);
            if s.name.trim().is_empty() {
                s.name = format!("@{handle}");
            }
            if s.category
                .as_deref()
                .map(|c| c.trim().is_empty())
                .unwrap_or(true)
            {
                s.category = Some("Bluesky".into());
            }
        }
        Some("hn") => {
            let query = crate::hn::parse_query(&s.url).ok_or_else(|| {
                ApiError::bad(
                    "Hacker News source must be a search query (e.g. OpenAI) or hn.algolia.com/?query=OpenAI URL",
                )
            })?;
            s.url = crate::hn::query_url(&query);
            if s.name.trim().is_empty() {
                s.name = format!("HN: {query}");
            }
            if s.category
                .as_deref()
                .map(|c| c.trim().is_empty())
                .unwrap_or(true)
            {
                s.category = Some("Hacker News".into());
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_source(s: &sources::NewSource) -> Result<(), ApiError> {
    let name = s.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad("name must be 1..100 characters"));
    }
    let url = s.url.trim();
    if url.chars().count() > 500 || crate::url::canonical(url, None).is_none() {
        return Err(ApiError::bad("url must be an absolute http(s) URL"));
    }
    let kind = s.kind.as_deref().unwrap_or("auto");
    if !sources::KINDS.contains(&kind) {
        return Err(ApiError::bad(
            "kind must be auto|rss|atom|html|x|bluesky|hn",
        ));
    }
    if let Some(i) = s.fetch_interval_minutes
        && !(5..=1440).contains(&i)
    {
        return Err(ApiError::bad(
            "fetch_interval_minutes must be between 5 and 1440",
        ));
    }
    if let Some(m) = s.max_items
        && !(1..=100).contains(&m)
    {
        return Err(ApiError::bad("max_items must be between 1 and 100"));
    }
    if s.item_selector
        .as_ref()
        .map(|x| x.chars().count() > 200)
        .unwrap_or(false)
    {
        return Err(ApiError::bad(
            "item_selector must be at most 200 characters",
        ));
    }
    if s.include_pattern
        .as_ref()
        .map(|x| x.chars().count() > 200)
        .unwrap_or(false)
    {
        return Err(ApiError::bad(
            "include_pattern must be at most 200 characters",
        ));
    }
    Ok(())
}

fn new_source_from_body(body: &SourceBody) -> sources::NewSource {
    sources::NewSource {
        name: body.name.clone().unwrap_or_default(),
        url: body.url.clone().unwrap_or_default(),
        kind: body.kind.as_ref().map(|k| k.trim().to_ascii_lowercase()),
        category: body.category.clone(),
        fetch_interval_minutes: body.fetch_interval_minutes,
        max_items: body.max_items,
        item_selector: body.item_selector.clone(),
        include_pattern: body.include_pattern.clone(),
        enabled: body.enabled,
        seeded: false,
    }
}

fn merged_source(existing: &sources::Source, body: &SourceBody) -> sources::NewSource {
    sources::NewSource {
        name: body.name.clone().unwrap_or_else(|| existing.name.clone()),
        url: body.url.clone().unwrap_or_else(|| existing.url.clone()),
        kind: Some(
            body.kind
                .as_ref()
                .map(|k| k.trim().to_ascii_lowercase())
                .unwrap_or_else(|| existing.kind.clone()),
        ),
        category: body.category.clone().or_else(|| existing.category.clone()),
        fetch_interval_minutes: body
            .fetch_interval_minutes
            .or(Some(existing.fetch_interval_minutes)),
        max_items: body.max_items.or(Some(existing.max_items)),
        item_selector: body
            .item_selector
            .clone()
            .or_else(|| existing.item_selector.clone()),
        include_pattern: body
            .include_pattern
            .clone()
            .or_else(|| existing.include_pattern.clone()),
        enabled: Some(body.enabled.unwrap_or(existing.enabled != 0)),
        seeded: existing.seeded != 0,
    }
}

async fn source_view(state: &AppState, s: sources::Source) -> Result<Value, ApiError> {
    let unread = news_items::unread_for_source(&state.db, &s.id).await?;
    let item_count = news_items::count_for_source(&state.db, &s.id).await?;
    let since = state.clock.now_ms() - 86_400_000;
    let new_24h: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM news_items WHERE source_id=? AND first_seen_at >= ?",
    )
    .bind(&s.id)
    .bind(since)
    .fetch_one(&state.db)
    .await
    .map_err(anyhow::Error::new)?;
    let mut v = serde_json::to_value(&s).map_err(|e| ApiError::from(anyhow::Error::new(e)))?;
    if let Some(map) = v.as_object_mut() {
        map.insert("unread".into(), json!(unread));
        map.insert("item_count".into(), json!(item_count));
        map.insert("new_24h".into(), json!(new_24h));
    }
    Ok(v)
}

pub async fn sources_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let mut out = Vec::new();
    for s in sources::list(&state.db).await? {
        out.push(source_view(&state, s).await?);
    }
    Ok(Json(json!({"sources": out})))
}

pub async fn source_get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(s) = sources::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    Ok(Json(source_view(&state, s).await?))
}

pub async fn source_create(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<SourceBody>,
) -> Result<Json<Value>, ApiError> {
    let mut new = new_source_from_body(&body);
    normalize_x_source(&mut new)?;
    validate_source(&new)?;
    if sources::get_by_url(&state.db, new.url.trim())
        .await?
        .is_some()
    {
        return Err(ApiError::conflict("a source with this url already exists"));
    }
    let now = state.clock.now_ms();
    let created = sources::create(&state.db, new, now).await?;
    audit_event(
        &state,
        &actor,
        &rid,
        "source.created",
        &created.id,
        json!({"name": created.name, "url": created.url}),
    )
    .await;
    state
        .bus
        .publish("source_changed", json!({"source_id": created.id}));
    Ok(Json(source_view(&state, created).await?))
}

pub async fn source_update(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
    Json(body): Json<SourceBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(existing) = sources::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    let mut merged = merged_source(&existing, &body);
    normalize_x_source(&mut merged)?;
    validate_source(&merged)?;
    if merged.url.trim() != existing.url
        && let Some(other) = sources::get_by_url(&state.db, merged.url.trim()).await?
        && other.id != id
    {
        return Err(ApiError::conflict("a source with this url already exists"));
    }
    let now = state.clock.now_ms();
    let Some(updated) = sources::update(&state.db, &id, &merged, now).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    audit_event(
        &state,
        &actor,
        &rid,
        "source.updated",
        &id,
        json!({"name": updated.name, "enabled": updated.enabled}),
    )
    .await;
    state
        .bus
        .publish("source_changed", json!({"source_id": id}));
    Ok(Json(source_view(&state, updated).await?))
}

pub async fn source_delete(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !sources::delete(&state.db, &id).await? {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    }
    audit_event(&state, &actor, &rid, "source.deleted", &id, json!({})).await;
    state
        .bus
        .publish("source_changed", json!({"source_id": id, "deleted": true}));
    Ok(Json(json!({"deleted": true})))
}

pub async fn source_poll(
    State(state): State<Arc<AppState>>,
    Extension(cfg): Extension<Arc<NewsConfig>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(source) = sources::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    let now = state.clock.now_ms();
    let outcome = crate::poller::poll_source(&state.db, &state.bus, &source, &cfg, now).await?;
    Ok(Json(json!(outcome)))
}

pub async fn news_items_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let filter = news_items::ItemFilter {
        source_id: q.get("source_id").cloned().filter(|s| !s.is_empty()),
        source_kind: q
            .get("kind")
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty()),
        exclude_source_kind: q
            .get("exclude_kind")
            .map(|s| s.trim().to_ascii_lowercase())
            .filter(|s| !s.is_empty()),
        q: q.get("q").cloned().filter(|s| !s.trim().is_empty()),
        unread_only: matches!(
            q.get("unread").map(|s| s.as_str()),
            Some("1") | Some("true")
        ),
        since: q.get("since").and_then(|v| v.parse::<i64>().ok()),
        before_id: q.get("before_id").and_then(|v| v.parse::<i64>().ok()),
        limit,
    };
    let items = news_items::list(&state.db, &filter).await?;
    let meta: std::collections::HashMap<String, (String, String)> = sources::list(&state.db)
        .await?
        .into_iter()
        .map(|s| (s.id, (s.name, s.kind)))
        .collect();
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        let mut v = serde_json::to_value(&it).map_err(|e| ApiError::from(anyhow::Error::new(e)))?;
        if let Some(m) = v.as_object_mut() {
            let (name, kind) = meta.get(&it.source_id).cloned().unwrap_or_default();
            m.insert("source_name".into(), json!(name));
            m.insert("source_kind".into(), json!(kind));
        }
        out.push(v);
    }
    let unread_total = news_items::unread_count_filtered(&state.db, &filter).await?;
    Ok(Json(json!({"items": out, "unread_total": unread_total})))
}

#[derive(Deserialize)]
pub struct ItemReadBody {
    read: bool,
}

pub async fn news_item_read(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(body): Json<ItemReadBody>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let Some(item) = news_items::set_read(&state.db, id, body.read, now).await? else {
        return Err(ApiError::not_found(format!("item not found: {id}")));
    };
    state
        .bus
        .publish("news_item_read", json!({"id": id, "read": body.read}));
    Ok(Json(json!({"ok": true, "item": item})))
}

#[derive(Deserialize)]
pub struct ReadAllBody {
    source_id: Option<String>,
    kind: Option<String>,
    exclude_kind: Option<String>,
}

pub async fn news_read_all(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ReadAllBody>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let sid = body.source_id.filter(|s| !s.is_empty());
    let kind = body
        .kind
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty());
    let exclude_kind = body
        .exclude_kind
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty());
    let updated = news_items::mark_all_read(
        &state.db,
        sid.as_deref(),
        kind.as_deref(),
        exclude_kind.as_deref(),
        now,
    )
    .await?;
    state.bus.publish(
        "news_item_read",
        json!({"all": true, "source_id": sid, "kind": kind, "exclude_kind": exclude_kind, "updated": updated}),
    );
    Ok(Json(json!({"updated": updated})))
}

pub async fn news_settings_get(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let settings = crate::settings::load_settings(&state.db).await?;
    Ok(Json(json!(settings)))
}

pub async fn news_settings_put(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(settings): Json<crate::settings::NewsSettings>,
) -> Result<Json<Value>, ApiError> {
    if let Err(msg) = crate::settings::validate_settings(&settings) {
        return Err(ApiError::bad(msg));
    }
    crate::settings::save_settings(&state.db, &settings).await?;
    audit_event(
        &state,
        &actor,
        &rid,
        "news.settings_updated",
        "news.settings",
        json!(settings),
    )
    .await;
    state
        .bus
        .publish("news_settings_changed", json!({"settings": settings}));
    Ok(Json(json!(settings)))
}

fn digest_meta(d: &digests::Digest) -> Value {
    let mut v = serde_json::to_value(d).unwrap_or_else(|_| json!({}));
    if let Some(m) = v.as_object_mut() {
        m.remove("html");
        m.remove("markdown");
    }
    v
}

fn valid_date(s: &str) -> bool {
    s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

pub async fn digests_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(30)
        .clamp(1, 365);
    let list: Vec<Value> = digests::list(&state.db, limit)
        .await?
        .iter()
        .map(digest_meta)
        .collect();
    Ok(Json(json!(list)))
}

pub async fn digest_latest(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let latest = digests::latest(&state.db).await?;
    Ok(Json(json!({"digest": latest.as_ref().map(digest_meta)})))
}

pub async fn digest_get(
    State(state): State<Arc<AppState>>,
    Path(date): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !valid_date(&date) {
        return Err(ApiError::bad("date must be YYYY-MM-DD"));
    }
    let Some(d) = digests::get_by_date(&state.db, &date).await? else {
        return Err(ApiError::not_found(format!("digest not found: {date}")));
    };
    let mut v = digest_meta(&d);
    if let Some(m) = v.as_object_mut() {
        m.insert("markdown".into(), json!(d.markdown));
    }
    Ok(Json(v))
}

pub async fn digest_html(
    State(state): State<Arc<AppState>>,
    Path(date): Path<String>,
) -> Result<Response, ApiError> {
    if !valid_date(&date) {
        return Err(ApiError::bad("date must be YYYY-MM-DD"));
    }
    let Some(d) = digests::get_by_date(&state.db, &date).await? else {
        return Err(ApiError::not_found(format!("digest not found: {date}")));
    };
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        d.html,
    )
        .into_response())
}

pub async fn digest_run(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
) -> Result<Json<Value>, ApiError> {
    let settings = crate::settings::load_settings(&state.db).await?;
    let now = state.clock.now_ms();
    let (date, _) = crate::digest::local_date_time(now, settings.tz_offset_minutes);
    let d = crate::digest::generate_digest(&state, &date, now).await?;
    audit_event(
        &state,
        &actor,
        &rid,
        "digest.generated",
        &date,
        json!({"generated_by": d.generated_by, "item_count": d.item_count}),
    )
    .await;
    let mut v = digest_meta(&d);
    if let Some(m) = v.as_object_mut() {
        m.insert("regenerated".into(), json!(true));
    }
    Ok(Json(v))
}

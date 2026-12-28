//! `follow.toml` sync: declaratively add/update followed people and sources.
//!
//! File format:
//! ```toml
//! [[bluesky]]
//! handle = "some.bsky.social"
//! name = "Optional Name"
//! category = "AI"
//!
//! [[x]]
//! handle = "@OpenAI"
//!
//! [[hn]]
//! query = "LangChain"
//!
//! [[rss]]
//! name = "Some Blog"
//! url = "https://example.com/feed.xml"
//! category = "AI"
//! ```
use crate::store::sources::{self, NewSource};
use keeper_core::db::Db;
use serde::Deserialize;
use std::path::Path;

#[derive(Deserialize, Default)]
struct FollowFile {
    #[serde(default)]
    bluesky: Vec<PersonEntry>,
    #[serde(default)]
    x: Vec<PersonEntry>,
    #[serde(default)]
    hn: Vec<HnEntry>,
    #[serde(default)]
    rss: Vec<RssEntry>,
}

#[derive(Deserialize)]
struct PersonEntry {
    handle: Option<String>,
    url: Option<String>,
    name: Option<String>,
    category: Option<String>,
    enabled: Option<bool>,
}

#[derive(Deserialize)]
struct HnEntry {
    query: Option<String>,
    url: Option<String>,
    name: Option<String>,
    category: Option<String>,
    enabled: Option<bool>,
}

#[derive(Deserialize)]
struct RssEntry {
    name: Option<String>,
    url: String,
    kind: Option<String>,
    category: Option<String>,
    enabled: Option<bool>,
    fetch_interval_minutes: Option<i64>,
    max_items: Option<i64>,
    item_selector: Option<String>,
    include_pattern: Option<String>,
}

struct Normalized {
    name: String,
    url: String,
    kind: String,
    category: Option<String>,
    enabled: Option<bool>,
    interval: Option<i64>,
    max_items: Option<i64>,
    selector: Option<String>,
    pattern: Option<String>,
}

fn opt(s: &Option<String>) -> Option<String> {
    s.as_ref()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

fn normalize_entries(file: &FollowFile) -> Vec<Normalized> {
    let mut out = Vec::new();
    for e in &file.bluesky {
        let input = e
            .handle
            .clone()
            .or_else(|| e.url.clone())
            .unwrap_or_default();
        match crate::bluesky::parse_handle(&input) {
            Some(handle) => out.push(Normalized {
                name: opt(&e.name).unwrap_or_else(|| format!("@{handle}")),
                url: crate::bluesky::profile_url(&handle),
                kind: "bluesky".into(),
                category: opt(&e.category).or_else(|| Some("Bluesky".into())),
                enabled: e.enabled,
                interval: None,
                max_items: None,
                selector: None,
                pattern: None,
            }),
            None => tracing::warn!(handle = %input, "follow.toml: ignoring invalid bluesky handle"),
        }
    }
    for e in &file.x {
        let input = e
            .handle
            .clone()
            .or_else(|| e.url.clone())
            .unwrap_or_default();
        match crate::x::parse_handle(&input) {
            Some(handle) => out.push(Normalized {
                name: opt(&e.name).unwrap_or_else(|| format!("@{handle}")),
                url: crate::x::profile_url(&handle),
                kind: "x".into(),
                category: opt(&e.category).or_else(|| Some("X".into())),
                enabled: e.enabled,
                interval: None,
                max_items: None,
                selector: None,
                pattern: None,
            }),
            None => tracing::warn!(handle = %input, "follow.toml: ignoring invalid x handle"),
        }
    }
    for e in &file.hn {
        let input = e
            .query
            .clone()
            .or_else(|| e.url.clone())
            .unwrap_or_default();
        match crate::hn::parse_query(&input) {
            Some(query) => out.push(Normalized {
                name: opt(&e.name).unwrap_or_else(|| format!("HN: {query}")),
                url: crate::hn::query_url(&query),
                kind: "hn".into(),
                category: opt(&e.category).or_else(|| Some("Hacker News".into())),
                enabled: e.enabled,
                interval: None,
                max_items: None,
                selector: None,
                pattern: None,
            }),
            None => tracing::warn!(query = %input, "follow.toml: ignoring invalid hn query"),
        }
    }
    for e in &file.rss {
        let Some(url) = crate::url::canonical(&e.url, None) else {
            tracing::warn!(url = %e.url, "follow.toml: ignoring invalid rss url");
            continue;
        };
        let kind = e
            .kind
            .as_ref()
            .map(|k| k.trim().to_ascii_lowercase())
            .filter(|k| matches!(k.as_str(), "auto" | "rss" | "atom" | "html"))
            .unwrap_or_else(|| "rss".into());
        let name = opt(&e.name).unwrap_or_else(|| {
            reqwest::Url::parse(&url)
                .ok()
                .and_then(|u| u.host_str().map(|h| h.to_string()))
                .unwrap_or_else(|| url.clone())
        });
        out.push(Normalized {
            name,
            url,
            kind,
            category: opt(&e.category),
            enabled: e.enabled,
            interval: e.fetch_interval_minutes,
            max_items: e.max_items,
            selector: e.item_selector.clone(),
            pattern: e.include_pattern.clone(),
        });
    }
    out
}

/// Parse and sync a follow config file into sources. Creates missing sources and updates
/// name/category/enabled/kind of existing ones (preserving poll interval/max items/selector).
/// Never deletes sources. Returns the number of entries created or updated.
pub async fn sync_follow_config(db: &Db, path: &Path, now: i64) -> anyhow::Result<usize> {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "could not read follow config");
            return Ok(0);
        }
    };
    let parsed: FollowFile = match toml::from_str(&raw) {
        Ok(p) => p,
        Err(e) => {
            tracing::warn!(path = %path.display(), error = %e, "ignoring invalid follow config");
            return Ok(0);
        }
    };
    let entries = normalize_entries(&parsed);
    let mut changed = 0usize;
    for e in entries {
        let existing = sources::get_by_url(db, &e.url).await?;
        match existing {
            Some(cur) => {
                let upd = NewSource {
                    name: e.name.clone(),
                    url: e.url.clone(),
                    kind: Some(e.kind.clone()),
                    category: e.category.clone().or(cur.category.clone()),
                    fetch_interval_minutes: Some(cur.fetch_interval_minutes),
                    max_items: Some(cur.max_items),
                    item_selector: cur.item_selector.clone(),
                    include_pattern: cur.include_pattern.clone(),
                    enabled: Some(e.enabled.unwrap_or(cur.enabled != 0)),
                    seeded: cur.seeded != 0,
                };
                sources::update(db, &cur.id, &upd, now).await?;
                changed += 1;
            }
            None => {
                sources::create(
                    db,
                    NewSource {
                        name: e.name,
                        url: e.url,
                        kind: Some(e.kind),
                        category: e.category,
                        fetch_interval_minutes: e.interval,
                        max_items: e.max_items,
                        item_selector: e.selector,
                        include_pattern: e.pattern,
                        enabled: Some(e.enabled.unwrap_or(true)),
                        seeded: false,
                    },
                    now,
                )
                .await?;
                changed += 1;
            }
        }
    }
    if changed > 0 {
        tracing::info!(path = %path.display(), entries = changed, "follow config synced");
    }
    Ok(changed)
}

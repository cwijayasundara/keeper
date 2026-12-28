//! Free, keyless Bluesky public API client for the `bluesky` source kind.
use crate::parse::RawItem;
use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_BLUESKY_API_BASE: &str = "https://public.api.bsky.app";

/// Accept `@handle`, `handle`, `bsky.app/profile/<handle>` or a profile URL.
/// Returns the lowercase handle (or DID as given).
pub fn parse_handle(input: &str) -> Option<String> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let candidate = if let Some(rest) = raw.strip_prefix('@') {
        rest
    } else if raw.contains("://") {
        let url = reqwest::Url::parse(raw).ok()?;
        let host = url.host_str()?.to_ascii_lowercase();
        if !matches!(host.as_str(), "bsky.app" | "www.bsky.app") {
            return None;
        }
        let mut segs = url.path().trim_matches('/').split('/');
        if segs.next()? != "profile" {
            return None;
        }
        return validate_handle(segs.next().unwrap_or(""));
    } else {
        let lower = raw.to_ascii_lowercase();
        for prefix in ["bsky.app/profile/", "www.bsky.app/profile/"] {
            if let Some(rest) = lower.strip_prefix(prefix) {
                return validate_handle(rest.split('/').next().unwrap_or(""));
            }
        }
        raw
    };
    validate_handle(candidate)
}

fn validate_handle(s: &str) -> Option<String> {
    let h = s.trim().to_ascii_lowercase();
    if h.is_empty() || h.len() > 253 {
        return None;
    }
    if let Some(rest) = h.strip_prefix("did:") {
        if !rest.is_empty()
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == ':' || c == '-' || c == '.' || c == '_')
        {
            return Some(h);
        }
        return None;
    }
    let labels: Vec<&str> = h.split('.').collect();
    if labels.len() < 2 {
        return None;
    }
    for l in &labels {
        if l.is_empty() || l.len() > 63 {
            return None;
        }
        if !l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return None;
        }
        if l.starts_with('-') || l.ends_with('-') {
            return None;
        }
    }
    Some(h)
}

pub fn profile_url(handle: &str) -> String {
    format!("https://bsky.app/profile/{}", handle.to_ascii_lowercase())
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn take_chars(s: &str, max: usize) -> String {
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

fn http_error(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("message")
                .or_else(|| v.get("error"))
                .and_then(|d| d.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| body.chars().take(140).collect());
    match status {
        400 => format!("Bluesky account not found or invalid handle (400): {detail}"),
        429 => format!("Bluesky API rate limit reached (429) — retry later: {detail}"),
        _ => format!("Bluesky API HTTP {status}: {detail}"),
    }
}

/// Fetch recent posts for a Bluesky handle via the free public AppView (no auth).
pub async fn fetch_posts(
    handle: &str,
    api_base: &str,
    max_items: i64,
) -> Result<Vec<RawItem>, String> {
    let base = api_base.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("keeper-news/0.1")
        .build()
        .map_err(|e| format!("Bluesky API client error: {e}"))?;
    let limit = max_items.clamp(1, 100).to_string();
    let resp = client
        .get(format!("{base}/xrpc/app.bsky.feed.getAuthorFeed"))
        .query(&[
            ("actor", handle.to_string()),
            ("limit", limit),
            ("filter", "posts_no_replies".to_string()),
        ])
        .send()
        .await
        .map_err(|e| format!("Bluesky API request failed: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(http_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| "Bluesky API returned unreadable JSON".to_string())?;
    let mut items = Vec::new();
    if let Some(feed) = v.get("feed").and_then(|f| f.as_array()) {
        for entry in feed {
            let Some(post) = entry.get("post") else {
                continue;
            };
            let Some(uri) = post.get("uri").and_then(|u| u.as_str()) else {
                continue;
            };
            let Some(rkey) = uri.rsplit('/').next().filter(|s| !s.is_empty()) else {
                continue;
            };
            let Some(author_handle) = post
                .pointer("/author/handle")
                .and_then(|h| h.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let record = post.get("record").cloned().unwrap_or(Value::Null);
            let mut body = collapse(record.get("text").and_then(|t| t.as_str()).unwrap_or(""));
            let embed_uri = post
                .pointer("/embed/external/uri")
                .or_else(|| post.pointer("/embed/external/external/uri"))
                .and_then(|u| u.as_str());
            if let Some(u) = embed_uri
                && !body.contains(u)
            {
                body = format!("{body} {u}").trim().to_string();
            }
            if body.is_empty() {
                continue;
            }
            let published_at = record
                .get("createdAt")
                .and_then(|c| c.as_str())
                .and_then(|c| chrono::DateTime::parse_from_rfc3339(c).ok())
                .map(|d| d.timestamp_millis());
            items.push(RawItem {
                url: format!("https://bsky.app/profile/{author_handle}/post/{rkey}"),
                title: take_chars(&body, 140),
                summary: Some(take_chars(&body, 500)),
                author: Some(format!("@{author_handle}")),
                published_at,
            });
        }
    }
    Ok(items)
}

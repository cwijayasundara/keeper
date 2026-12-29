//! Official X (Twitter) API v2 client for the `x` source kind.
//!
//! Uses an app-only Bearer token with pay-per-use credits. Polling is incremental
//! (`since_id` cursor stored per source) so only new posts are returned and billed.
use crate::parse::RawItem;
use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_X_API_BASE: &str = "https://api.x.com";
pub const X_TOKEN_HINT: &str = "X source needs an X API Bearer token: add X_BEARER_TOKEN=... to ./.env (or pass --x-bearer-token) and restart. The X API is pay-per-use; see \"Optional paid X accounts\" in README.md.";

#[derive(Clone, Debug, PartialEq)]
pub struct FetchedPosts {
    pub items: Vec<RawItem>,
    pub newest_id: Option<String>,
}

/// Accept `@handle`, `handle`, `x.com/handle`, `twitter.com/handle`, or a profile/post URL.
/// Returns the lowercase handle (X usernames are case-insensitive).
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
        let allowed = matches!(
            host.as_str(),
            "x.com"
                | "www.x.com"
                | "mobile.x.com"
                | "twitter.com"
                | "www.twitter.com"
                | "mobile.twitter.com"
        );
        if !allowed {
            return None;
        }
        return validate_handle(url.path().trim_matches('/').split('/').next().unwrap_or(""));
    } else {
        let lower = raw.to_ascii_lowercase();
        for prefix in [
            "x.com/",
            "www.x.com/",
            "mobile.x.com/",
            "twitter.com/",
            "www.twitter.com/",
            "mobile.twitter.com/",
        ] {
            if let Some(rest) = lower.strip_prefix(prefix) {
                return validate_handle(rest.split('/').next().unwrap_or(""));
            }
        }
        raw
    };
    validate_handle(candidate)
}

fn validate_handle(s: &str) -> Option<String> {
    let h = s.trim();
    if h.is_empty() || h.len() > 15 {
        return None;
    }
    if !h.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        return None;
    }
    Some(h.to_ascii_lowercase())
}

/// Canonical profile URL for a handle.
pub fn profile_url(handle: &str) -> String {
    format!("https://x.com/{}", handle.to_ascii_lowercase())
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

/// Replace `t.co` short links in tweet text with `entities.urls[].expanded_url`.
pub fn expand_tco(text: &str, tweet: &Value) -> String {
    let mut out = text.to_string();
    if let Some(urls) = tweet.pointer("/entities/urls").and_then(|v| v.as_array()) {
        for u in urls {
            if let (Some(short), Some(expanded)) = (
                u.get("url").and_then(|v| v.as_str()),
                u.get("expanded_url").and_then(|v| v.as_str()),
            ) && !short.is_empty()
            {
                out = out.replace(short, expanded);
            }
        }
    }
    out
}

fn created_ms(created_at: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(created_at)
        .ok()
        .map(|d| d.timestamp_millis())
}

/// True when tweet id `a` is newer than `b` (snowflake ids are numeric/monotonic).
pub fn is_newer_id(a: &str, b: &str) -> bool {
    match (a.parse::<u128>(), b.parse::<u128>()) {
        (Ok(x), Ok(y)) => x > y,
        _ => a > b,
    }
}

fn http_error(status: u16, body: &str) -> String {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| {
            v.get("detail")
                .or_else(|| v.get("title"))
                .and_then(|d| d.as_str())
                .map(|s| s.to_string())
        })
        .unwrap_or_else(|| body.chars().take(160).collect());
    match status {
        401 => {
            "X API unauthorized (401) — check X_BEARER_TOKEN and your X developer app credentials"
                .to_string()
        }
        403 => {
            format!("X API forbidden (403) — check your X app access and credit balance ({detail})")
        }
        429 => {
            format!("X API rate/credit limit reached (429) — retry later or add credits ({detail})")
        }
        _ => format!("X API HTTP {status}: {detail}"),
    }
}

fn client() -> Result<reqwest::Client, String> {
    reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("keeper-news/0.1")
        .build()
        .map_err(|e| format!("X API client error: {e}"))
}

/// Look up the numeric user id for a handle (cached by the poller to avoid repeat billing).
pub async fn resolve_user_id(token: &str, api_base: &str, handle: &str) -> Result<String, String> {
    let base = api_base.trim_end_matches('/');
    let url = format!("{base}/2/users/by/username/{handle}");
    let resp = client()?
        .get(&url)
        .bearer_auth(token)
        .send()
        .await
        .map_err(|e| format!("X API request failed: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(http_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| "X API returned unreadable JSON for user lookup".to_string())?;
    v.pointer("/data/id")
        .and_then(|x| x.as_str())
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .ok_or_else(|| "X API user lookup returned no user id".to_string())
}

/// Fetch new posts for a user id since `since_id` (incremental; min 5, max 100 per page).
pub async fn fetch_user_posts(
    token: &str,
    api_base: &str,
    handle: &str,
    user_id: &str,
    since_id: Option<&str>,
    max_items: i64,
) -> Result<FetchedPosts, String> {
    let base = api_base.trim_end_matches('/');
    let max = max_items.clamp(5, 100);
    let mut req = client()?
        .get(format!("{base}/2/users/{user_id}/tweets"))
        .bearer_auth(token)
        .query(&[
            ("max_results", max.to_string()),
            ("exclude", "replies,retweets".to_string()),
            (
                "tweet.fields",
                "created_at,text,entities,author_id".to_string(),
            ),
        ]);
    if let Some(id) = since_id.filter(|s| !s.is_empty()) {
        req = req.query(&[("since_id", id.to_string())]);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("X API request failed: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(http_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| "X API returned unreadable JSON for the timeline".to_string())?;
    let mut items = Vec::new();
    let mut newest_id = v
        .pointer("/meta/newest_id")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
    if let Some(data) = v.get("data").and_then(|d| d.as_array()) {
        for tweet in data {
            let Some(id) = tweet
                .get("id")
                .and_then(|x| x.as_str())
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let text = tweet.get("text").and_then(|x| x.as_str()).unwrap_or("");
            let expanded = collapse(&expand_tco(text, tweet));
            if expanded.is_empty() {
                continue;
            }
            let created = tweet
                .get("created_at")
                .and_then(|x| x.as_str())
                .and_then(created_ms);
            items.push(RawItem {
                url: format!("https://x.com/{handle}/status/{id}"),
                title: take_chars(&expanded, 140),
                summary: Some(take_chars(&expanded, 500)),
                author: Some(format!("@{handle}")),
                published_at: created,
            });
            match &newest_id {
                Some(cur) if !is_newer_id(id, cur) => {}
                _ => newest_id = Some(id.to_string()),
            }
        }
    }
    Ok(FetchedPosts { items, newest_id })
}

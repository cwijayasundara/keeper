//! Free, keyless Hacker News search client (Algolia HN API) for the `hn` source kind.
use crate::parse::RawItem;
use serde_json::Value;
use std::time::Duration;

pub const DEFAULT_HN_API_BASE: &str = "https://hn.algolia.com";

/// Accept `OpenAI`, `hn:OpenAI`, or `https://hn.algolia.com/?query=OpenAI` / `?q=OpenAI`.
pub fn parse_query(input: &str) -> Option<String> {
    let raw = input.trim();
    if raw.is_empty() {
        return None;
    }
    let q = if let Some(rest) = raw.strip_prefix("hn:") {
        rest.trim().to_string()
    } else if raw.contains("://") {
        let url = reqwest::Url::parse(raw).ok()?;
        let host = url.host_str()?.to_ascii_lowercase();
        if !matches!(host.as_str(), "hn.algolia.com" | "news.ycombinator.com") {
            return None;
        }
        let mut found = None;
        for (k, v) in url.query_pairs() {
            if k == "query" || k == "q" {
                found = Some(v.to_string());
                break;
            }
        }
        found?
    } else if let Some(rest) = raw
        .to_ascii_lowercase()
        .strip_prefix("hn.algolia.com/?")
        .map(|_| raw)
    {
        let url = reqwest::Url::parse(&format!("https://{rest}")).ok()?;
        url.query_pairs()
            .find(|(k, _)| k == "query" || k == "q")
            .map(|(_, v)| v.to_string())?
    } else {
        raw.to_string()
    };
    let clean = q.split_whitespace().collect::<Vec<_>>().join(" ");
    if clean.is_empty() || clean.chars().count() > 200 {
        return None;
    }
    Some(clean)
}

/// Canonical stored URL for an HN query source.
pub fn query_url(query: &str) -> String {
    let mut url = reqwest::Url::parse("https://hn.algolia.com/").expect("static url");
    url.query_pairs_mut().append_pair("query", query);
    url.to_string()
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
        400 | 404 => format!("Hacker News search rejected the query ({status}): {detail}"),
        429 => format!("Hacker News search rate limit reached (429) — retry later: {detail}"),
        _ => format!("Hacker News search HTTP {status}: {detail}"),
    }
}

pub struct FetchedStories {
    pub items: Vec<RawItem>,
    pub newest_created_i: Option<i64>,
}

/// Fetch story hits newer than `since_unix` (defaults to the last 7 days on first poll).
pub async fn fetch_stories(
    query: &str,
    api_base: &str,
    since_unix: Option<i64>,
    now_ms: i64,
    max_items: i64,
) -> Result<FetchedStories, String> {
    let base = api_base.trim_end_matches('/');
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(20))
        .user_agent("keeper-news/0.1")
        .build()
        .map_err(|e| format!("Hacker News API client error: {e}"))?;
    let hits = max_items.clamp(1, 50).to_string();
    let cutoff = since_unix.unwrap_or_else(|| (now_ms / 1000) - 7 * 86_400);
    let resp = client
        .get(format!("{base}/api/v1/search_by_date"))
        .query(&[
            ("query", query.to_string()),
            ("tags", "story".to_string()),
            ("hitsPerPage", hits),
            ("numericFilters", format!("created_at_i>{cutoff}")),
        ])
        .send()
        .await
        .map_err(|e| format!("Hacker News API request failed: {e}"))?;
    let status = resp.status().as_u16();
    let text = resp.text().await.unwrap_or_default();
    if !(200..300).contains(&status) {
        return Err(http_error(status, &text));
    }
    let v: Value = serde_json::from_str(&text)
        .map_err(|_| "Hacker News API returned unreadable JSON".to_string())?;
    let mut items = Vec::new();
    let mut newest: Option<i64> = None;
    if let Some(hits) = v.get("hits").and_then(|h| h.as_array()) {
        for hit in hits {
            let object_id = hit
                .get("objectID")
                .and_then(|o| o.as_str())
                .unwrap_or("")
                .to_string();
            let title = collapse(hit.get("title").and_then(|t| t.as_str()).unwrap_or(""));
            if title.is_empty() {
                continue;
            }
            let created_i = hit.get("created_at_i").and_then(|c| c.as_i64());
            if let Some(c) = created_i {
                newest = Some(match newest {
                    Some(cur) => cur.max(c),
                    None => c,
                });
            }
            let hn_url = format!("https://news.ycombinator.com/item?id={object_id}");
            let url = hit
                .get("url")
                .and_then(|u| u.as_str())
                .filter(|u| !u.trim().is_empty())
                .unwrap_or(&hn_url)
                .to_string();
            let points = hit.get("points").and_then(|p| p.as_i64()).unwrap_or(0);
            let comments = hit
                .get("num_comments")
                .and_then(|c| c.as_i64())
                .unwrap_or(0);
            let mut summary = format!("{points} points · {comments} comments");
            if let Some(st) = hit.get("story_text").and_then(|s| s.as_str()) {
                let st = crate::parse::html_to_text(st);
                if !st.is_empty() {
                    summary.push_str(" — ");
                    summary.push_str(&take_chars(&st, 300));
                }
            }
            items.push(RawItem {
                url,
                title: take_chars(&title, 300),
                summary: Some(take_chars(&summary, 500)),
                author: hit
                    .get("author")
                    .and_then(|a| a.as_str())
                    .map(|a| a.to_string()),
                published_at: created_i.map(|c| c * 1000),
            });
        }
    }
    Ok(FetchedStories {
        items,
        newest_created_i: newest,
    })
}

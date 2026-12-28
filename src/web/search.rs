//! Search: site APIs and, for the open web, Bing's result page. Everything returned is untrusted.
use crate::web::net::{FetchError, Fetcher, NetFetcher, Page};
use regex::Regex;
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};
use tokio::sync::Mutex;

pub const MAX_HITS: usize = 8;
const MAX_SNIPPET: usize = 300;

pub const SOURCE_NAMES: [&str; 5] = ["web", "github", "arxiv", "wikipedia", "hn"];

/// arXiv indexes no common words, so requiring one finds nothing.
const COMMON: &[&str] = &[
    "a", "an", "and", "as", "at", "by", "for", "from", "in", "is", "of", "on", "or", "the", "to",
    "with",
];

#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub title: String,
    pub url: String,
    pub snippet: String,
}

fn strip_tags(text: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            c if !in_tag => out.push(c),
            _ => {}
        }
    }
    crate::web::paging::decode_entities(&out)
}

fn plain(text: &str, max: usize) -> String {
    let collapsed = strip_tags(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    collapsed.chars().take(max).collect()
}

fn quote_plus(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            other => out.push_str(&format!("%{other:02X}")),
        }
    }
    out
}

fn source_details(source: &str) -> Option<(&'static str, f64)> {
    match source {
        "web" => Some(("https://www.bing.com/search?q={q}", 1.0)),
        "github" => Some((
            "https://api.github.com/search/repositories?per_page=8&q={q}",
            0.5,
        )),
        "arxiv" => Some((
            "https://export.arxiv.org/api/query?max_results=8&search_query=all:{q}",
            1.5,
        )),
        "wikipedia" => Some((
            "https://en.wikipedia.org/w/api.php?action=query&list=search&format=json&srlimit=8&srsearch={q}",
            0.5,
        )),
        "hn" => Some((
            "https://hn.algolia.com/api/v1/search?tags=story&hitsPerPage=8&query={q}",
            0.5,
        )),
        _ => None,
    }
}

/// The source's request address for `query`, with the query encoded into it.
pub fn source_url(source: &str, query: &str) -> Option<String> {
    let (address, _) = source_details(source)?;
    if address.contains("all:{q}") {
        // arXiv reads bare words as alternatives; require every meaningful word.
        let words: Vec<&str> = query
            .split_whitespace()
            .filter(|w| !COMMON.contains(&w.to_lowercase().as_str()))
            .collect();
        let words = if words.is_empty() {
            query.split_whitespace().collect()
        } else {
            words
        };
        let joined = words
            .iter()
            .map(|w| format!("all:{}", quote_plus(w)))
            .collect::<Vec<_>>()
            .join("+AND+");
        return Some(address.replace("all:{q}", &joined));
    }
    Some(address.replace("{q}", &quote_plus(query)))
}

fn bing_target(href: &str) -> String {
    let href_un = crate::web::paging::decode_entities(href);
    let Ok(parsed) = reqwest::Url::parse(&href_un) else {
        return href_un;
    };
    if !parsed.path().starts_with("/ck/") {
        return href_un;
    }
    for (key, value) in parsed.query_pairs() {
        if key == "u"
            && value.starts_with("a1")
            && let Some(decoded) = base64_url_decode(&value[2..])
        {
            return decoded;
        }
    }
    href_un
}

fn base64_url_decode(input: &str) -> Option<String> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a') as u32 + 26),
            b'0'..=b'9' => Some((c - b'0') as u32 + 52),
            b'-' | b'+' => Some(62),
            b'_' | b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = input.bytes().filter(|b| *b != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0u32;
    for b in bytes {
        let v = val(b)?;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    String::from_utf8(out).ok()
}

fn parse_bing(body: &str) -> Result<Vec<Hit>, String> {
    let link_re = Regex::new(r#"(?s)<h2[^>]*>\s*<a[^>]+href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap();
    let p_re = Regex::new(r"(?s)<p[^>]*>(.*?)</p>").unwrap();
    let mut hits = Vec::new();
    for block in body.split("<li class=\"b_algo\"").skip(1) {
        let Some(caps) = link_re.captures(block) else {
            continue;
        };
        let href = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let title = caps.get(2).map(|m| m.as_str()).unwrap_or("");
        let snippet = p_re
            .captures(block)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str())
            .unwrap_or("");
        hits.push(Hit {
            title: plain(title, MAX_SNIPPET),
            url: bing_target(href),
            snippet: plain(snippet, MAX_SNIPPET),
        });
    }
    Ok(hits)
}

fn parse_github(body: &str) -> Result<Vec<Hit>, String> {
    let value: Value = serde_json::from_str(body).map_err(|_| "unreadable reply".to_string())?;
    let items = value
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or("unreadable reply")?;
    Ok(items
        .iter()
        .filter_map(|item| {
            Some(Hit {
                title: plain(item.get("full_name")?.as_str()?, MAX_SNIPPET),
                url: item.get("html_url")?.as_str()?.to_string(),
                snippet: plain(
                    item.get("description")
                        .and_then(|d| d.as_str())
                        .unwrap_or(""),
                    MAX_SNIPPET,
                ),
            })
        })
        .collect())
}

fn parse_arxiv(body: &str) -> Result<Vec<Hit>, String> {
    let entry_re =
        Regex::new(r"(?s)<entry>(.*?)</entry>").map_err(|_| "unreadable reply".to_string())?;
    let field = |block: &str, tag: &str| -> Option<String> {
        let re = Regex::new(&format!(r"(?s)<{tag}[^>]*>(.*?)</{tag}>")).ok()?;
        re.captures(block)
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().to_string())
    };
    if !body.contains("<feed") && !body.contains("<entry") {
        return Err("unreadable reply".into());
    }
    let mut hits = Vec::new();
    for caps in entry_re.captures_iter(body) {
        let block = caps.get(1).map(|m| m.as_str()).unwrap_or("");
        let Some(id) = field(block, "id") else {
            continue;
        };
        let title = field(block, "title").unwrap_or_default();
        let summary = field(block, "summary").unwrap_or_default();
        hits.push(Hit {
            title: plain(&title, MAX_SNIPPET),
            url: id.trim().to_string(),
            snippet: plain(&summary, MAX_SNIPPET),
        });
    }
    Ok(hits)
}

fn parse_wikipedia(body: &str) -> Result<Vec<Hit>, String> {
    let value: Value = serde_json::from_str(body).map_err(|_| "unreadable reply".to_string())?;
    let items = value
        .get("query")
        .and_then(|q| q.get("search"))
        .and_then(|s| s.as_array())
        .ok_or("unreadable reply")?;
    Ok(items
        .iter()
        .filter_map(|item| {
            let title = item.get("title")?.as_str()?.to_string();
            Some(Hit {
                title: plain(&title, MAX_SNIPPET),
                url: format!("https://en.wikipedia.org/wiki/{}", title.replace(' ', "_")),
                snippet: plain(
                    item.get("snippet").and_then(|s| s.as_str()).unwrap_or(""),
                    MAX_SNIPPET,
                ),
            })
        })
        .collect())
}

fn parse_hn(body: &str) -> Result<Vec<Hit>, String> {
    let value: Value = serde_json::from_str(body).map_err(|_| "unreadable reply".to_string())?;
    let items = value
        .get("hits")
        .and_then(|h| h.as_array())
        .ok_or("unreadable reply")?;
    Ok(items
        .iter()
        .filter_map(|item| {
            let object_id = item.get("objectID")?.as_str()?;
            let story = format!("https://news.ycombinator.com/item?id={object_id}");
            let url = item
                .get("url")
                .and_then(|u| u.as_str())
                .map(|s| s.to_string())
                .unwrap_or_else(|| story.clone());
            Some(Hit {
                title: plain(
                    item.get("title").and_then(|t| t.as_str()).unwrap_or(""),
                    MAX_SNIPPET,
                ),
                url,
                snippet: format!("discussion: {story}"),
            })
        })
        .collect())
}

/// Parse a source's reply body into hits. Unknown sources or malformed bodies are errors.
pub fn hits(source: &str, body: &str) -> Result<Vec<Hit>, String> {
    let parsed = match source {
        "web" => parse_bing(body)?,
        "github" => parse_github(body)?,
        "arxiv" => parse_arxiv(body)?,
        "wikipedia" => parse_wikipedia(body)?,
        "hn" => parse_hn(body)?,
        _ => return Err("unknown source".into()),
    };
    Ok(parsed
        .into_iter()
        .filter(|h| h.url.starts_with("http://") || h.url.starts_with("https://"))
        .take(MAX_HITS)
        .collect())
}

/// One searcher per process, so all runs together keep each source's pace.
pub struct Searcher {
    pause: Duration,
    fetcher: Arc<dyn Fetcher>,
    last: HashMap<&'static str, Arc<Mutex<Option<Instant>>>>,
}

impl Searcher {
    pub fn new(pause: Duration, fetcher: Arc<dyn Fetcher>) -> Searcher {
        let mut last = HashMap::new();
        for name in SOURCE_NAMES {
            last.insert(name, Arc::new(Mutex::new(None)));
        }
        Searcher {
            pause,
            fetcher,
            last,
        }
    }

    pub fn live() -> Searcher {
        Searcher::new(Duration::from_secs(2), Arc::new(NetFetcher))
    }

    /// Search one source. Failures are returned as text starting with `SEARCH FAILED:`.
    pub async fn search(&self, query: &str, source: &str) -> String {
        let Some((_, spacing)) = source_details(source) else {
            return format!(
                "SEARCH FAILED: unknown source: {source}; use one of {}",
                SOURCE_NAMES.join(", ")
            );
        };
        if query.split_whitespace().next().is_none() {
            return format!("SEARCH FAILED: {source}: empty query");
        }
        let Some(url) = source_url(source, query) else {
            return format!("SEARCH FAILED: {source}: empty query");
        };
        // Pace each source independently (serialised slot, then fetch outside the lock).
        if let Some(lock) = self.last.get(source) {
            let mut slot = lock.lock().await;
            let spacing = self.pause.mul_f64(spacing);
            if let Some(last) = *slot {
                let waited = last.elapsed();
                if waited < spacing {
                    tokio::time::sleep(spacing - waited).await;
                }
            }
            *slot = Some(Instant::now());
        }
        let page: Page = match self.fetcher.get(&url).await {
            Ok(p) => p,
            Err(FetchError::Timeout) => return format!("SEARCH FAILED: {source}: timed out"),
            Err(FetchError::Refused(e)) | Err(FetchError::Http(e)) => {
                let mut msg = e;
                if msg.chars().count() > 200 {
                    msg = msg.chars().take(200).collect();
                }
                return format!("SEARCH FAILED: {source}: {msg}");
            }
        };
        if page.status != 200 {
            return format!("SEARCH FAILED: {source}: HTTP {}", page.status);
        }
        let found = match hits(source, &page.body) {
            Ok(found) => found,
            Err(_) => return format!("SEARCH FAILED: {source}: unreadable reply"),
        };
        if found.is_empty() {
            return format!(
                "SEARCH FAILED: {source}: no results (blocked, changed page, or nothing found)"
            );
        }
        found
            .iter()
            .enumerate()
            .map(|(n, hit)| {
                format!(
                    "{}. {}\n   {}\n   {}",
                    n + 1,
                    hit.title,
                    hit.url,
                    hit.snippet
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// The process-wide live searcher used by the `web_search` tool.
pub fn global() -> &'static Searcher {
    static GLOBAL: OnceLock<Searcher> = OnceLock::new();
    GLOBAL.get_or_init(Searcher::live)
}

//! Feed (RSS/Atom) parsing and HTML listing extraction.
use reqwest::Url;
use scraper::{ElementRef, Html, Selector};

#[derive(Clone, Debug, PartialEq)]
pub struct RawItem {
    pub url: String,
    pub title: String,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Feed {
    pub title: Option<String>,
    pub items: Vec<RawItem>,
}

fn collapse(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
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

/// Strip HTML tags (including script/style bodies) and collapse whitespace.
pub fn html_to_text(fragment: &str) -> String {
    let script_re = regex::Regex::new(r"(?is)<(script|style)[^>]*>.*?</(script|style)>").unwrap();
    let cleaned = script_re.replace_all(fragment, " ");
    let doc = Html::parse_fragment(&cleaned);
    let text = doc.root_element().text().collect::<Vec<_>>().join(" ");
    collapse(&text)
}

/// Parse an RSS 2.0 / Atom / JSON feed. Returns `None` if the bytes are not a valid feed.
pub fn parse_feed(bytes: &[u8]) -> Option<Feed> {
    let parsed = feed_rs::parser::parse(bytes).ok()?;
    let feed_title = parsed
        .title
        .map(|t| collapse(&t.content))
        .filter(|t| !t.is_empty());
    let mut items = Vec::new();
    for entry in parsed.entries {
        let Some(title) = entry
            .title
            .map(|t| collapse(&t.content))
            .filter(|t| !t.is_empty())
        else {
            continue;
        };
        let link = entry
            .links
            .iter()
            .find(|l| l.rel.as_deref().unwrap_or("alternate") == "alternate")
            .or_else(|| entry.links.first())
            .map(|l| l.href.clone())
            .filter(|h| !h.trim().is_empty());
        let Some(url) = link else {
            continue;
        };
        let raw_summary = entry
            .summary
            .map(|t| t.content)
            .or_else(|| entry.content.and_then(|c| c.body))
            .map(|s| html_to_text(&s))
            .filter(|s| !s.is_empty());
        let summary = raw_summary.map(|s| truncate(&s, 400));
        let author = entry
            .authors
            .first()
            .map(|p| collapse(p.name.as_deref().unwrap_or("")))
            .filter(|n| !n.is_empty());
        let published_at = entry
            .published
            .or(entry.updated)
            .map(|d| d.timestamp().as_millisecond());
        items.push(RawItem {
            url,
            title: truncate(&title, 300),
            summary,
            author,
            published_at,
        });
    }
    Some(Feed {
        title: feed_title,
        items,
    })
}

fn resolve(base: &str, href: &str) -> Option<String> {
    Url::parse(base)
        .ok()?
        .join(href.trim())
        .ok()
        .map(|u| u.to_string())
}

/// Find `<link rel="alternate" type="application/rss+xml|application/atom+xml">` URLs.
pub fn discover_feed_links(html: &str, base_url: &str) -> Vec<String> {
    let doc = Html::parse_document(html);
    let Ok(sel) = Selector::parse(r#"link[rel~="alternate"]"#) else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for el in doc.select(&sel) {
        let ty = el.value().attr("type").unwrap_or("").to_ascii_lowercase();
        if !(ty.contains("rss") || ty.contains("atom")) {
            continue;
        }
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let Some(abs) = resolve(base_url, href) else {
            continue;
        };
        if !out.contains(&abs) {
            out.push(abs);
        }
    }
    // Fallback: many blogs expose a feed via a visible anchor like "/rss/" or "/feed.xml"
    // without a <link rel="alternate"> tag (e.g. blog.google section pages).
    // Any element carrying href (anchors plus custom CTA elements like <uni-cta href=...>).
    if let Ok(a_sel) = Selector::parse("[href]") {
        let base_host = Url::parse(base_url)
            .ok()
            .and_then(|u| u.host_str().map(|h| h.to_ascii_lowercase()));
        let base_path = Url::parse(base_url)
            .map(|u| u.path().to_ascii_lowercase())
            .unwrap_or_default();
        let mut extra: Vec<(usize, String)> = Vec::new();
        for a in doc.select(&a_sel) {
            let Some(href) = a.value().attr("href") else {
                continue;
            };
            let Some(abs) = resolve(base_url, href) else {
                continue;
            };
            let Ok(u) = Url::parse(&abs) else {
                continue;
            };
            let host = u.host_str().unwrap_or("").to_ascii_lowercase();
            if let Some(bh) = &base_host
                && &host != bh
                && !host.ends_with(&format!(".{bh}"))
            {
                continue;
            }
            let path = u.path().to_ascii_lowercase();
            let feed_like = [
                "/rss/",
                "/rss.xml",
                "/feed/",
                "/feed.xml",
                "/atom.xml",
                "/index.xml",
            ]
            .iter()
            .any(|p| path.ends_with(p))
                || matches!(path.as_str(), "/rss" | "/feed" | "/atom");
            if feed_like && !out.contains(&abs) && !extra.iter().any(|(_, u)| u == &abs) {
                // Prefer a feed in the same section as the page (e.g. /tech/ai/rss/) over a
                // site-wide /rss/ link in the header/footer.
                let score = path
                    .trim_matches('/')
                    .split('/')
                    .zip(base_path.trim_matches('/').split('/'))
                    .take_while(|(a, b)| !a.is_empty() && a == b)
                    .count();
                extra.push((score, abs));
            }
        }
        extra.sort_by_key(|x| std::cmp::Reverse(x.0));
        for (_, url) in extra {
            out.push(url);
        }
    }
    out
}

const NON_ARTICLE_SEGMENTS: &[&str] = &[
    "login",
    "signin",
    "signup",
    "register",
    "subscribe",
    "tag",
    "tags",
    "category",
    "categories",
    "author",
    "authors",
    "search",
    "about",
    "contact",
    "privacy",
    "terms",
    "share",
    "feed",
    "rss",
    "account",
    "newsletter",
    "advertise",
    "careers",
];

fn slug_title(url: &str) -> String {
    let path = Url::parse(url)
        .map(|u| u.path().to_string())
        .unwrap_or_default();
    let seg = path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim_end_matches(".html")
        .trim_end_matches(".htm");
    let words: Vec<String> = seg
        .split(['-', '_'])
        .filter(|w| !w.is_empty() && w.chars().any(|c| c.is_alphabetic()))
        .map(|w| {
            let mut cs = w.chars();
            match cs.next() {
                Some(f) => f.to_uppercase().collect::<String>() + cs.as_str(),
                None => String::new(),
            }
        })
        .collect();
    let joined = words.join(" ");
    if joined.is_empty() {
        seg.to_string()
    } else {
        joined
    }
}

/// Extract headline-like anchors from an HTML listing page.
pub fn extract_html_items(
    html: &str,
    base_url: &str,
    selector: Option<&str>,
    include_pattern: Option<&str>,
    max_items: usize,
) -> Vec<RawItem> {
    let doc = Html::parse_document(html);
    let Ok(a_sel) = Selector::parse("a[href]") else {
        return Vec::new();
    };
    let Ok(base) = Url::parse(base_url) else {
        return Vec::new();
    };
    let base_host = base.host_str().unwrap_or("").to_ascii_lowercase();
    let pattern = include_pattern
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty());

    let explicit_selector = selector.map(|s| !s.trim().is_empty()).unwrap_or(false);
    let anchors: Vec<ElementRef> = match selector.map(|s| Selector::parse(s.trim())) {
        Some(Ok(root_sel)) if explicit_selector => doc
            .select(&root_sel)
            .flat_map(|root| root.select(&a_sel).collect::<Vec<_>>())
            .collect(),
        _ => doc.select(&a_sel).collect(),
    };

    let mut candidates: Vec<(usize, usize, RawItem)> = Vec::new(); // (score, order, item)
    let mut seen: Vec<String> = Vec::new();
    for (order, a) in anchors.into_iter().enumerate() {
        if !explicit_selector
            && a.ancestors()
                .filter_map(ElementRef::wrap)
                .any(|el| matches!(el.value().name(), "nav" | "header" | "footer" | "aside"))
        {
            continue;
        }
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let href_l = href.trim().to_ascii_lowercase();
        if href_l.is_empty()
            || href_l.starts_with('#')
            || href_l.starts_with("javascript:")
            || href_l.starts_with("mailto:")
            || href_l.starts_with("tel:")
        {
            continue;
        }
        let Some(canon) = crate::news::url::canonical(href, Some(base_url)) else {
            continue;
        };
        let Ok(parsed) = Url::parse(&canon) else {
            continue;
        };
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        if base_host.is_empty() || !(host == base_host || host.ends_with(&format!(".{base_host}")))
        {
            continue;
        }
        let path = parsed.path().to_ascii_lowercase();
        if path == "/" || path.is_empty() {
            continue;
        }
        if path
            .trim_matches('/')
            .split('/')
            .any(|seg| NON_ARTICLE_SEGMENTS.contains(&seg))
        {
            continue;
        }
        if let Some(p) = &pattern
            && !canon.contains(p.as_str())
        {
            continue;
        }
        if seen.iter().any(|s| s == &canon) {
            continue;
        }
        let title = collapse(&a.text().collect::<Vec<_>>().join(" "));
        let chars = title.chars().count();
        let words = title.split_whitespace().count();
        if chars < 25 && words < 5 {
            continue;
        }
        seen.push(canon.clone());

        // score: headline-ish ancestors
        let mut score = 0usize;
        for anc in a.ancestors() {
            let Some(el) = ElementRef::wrap(anc) else {
                continue;
            };
            let tag = el.value().name();
            if matches!(tag, "article" | "h1" | "h2" | "h3") {
                score += 1;
            }
            let hint = format!(
                "{} {}",
                el.value().attr("class").unwrap_or(""),
                el.value().attr("id").unwrap_or("")
            )
            .to_ascii_lowercase();
            if ["title", "headline", "post", "story", "item"]
                .iter()
                .any(|w| hint.contains(w))
            {
                score += 1;
            }
        }
        // summary: nearest enclosing block's first paragraph
        let mut summary = None;
        if let Ok(p_sel) = Selector::parse("p") {
            for anc in a.ancestors() {
                let Some(el) = ElementRef::wrap(anc) else {
                    continue;
                };
                if !matches!(el.value().name(), "article" | "li" | "div" | "section") {
                    continue;
                }
                let t = el
                    .select(&p_sel)
                    .map(|p| collapse(&p.text().collect::<Vec<_>>().join(" ")))
                    .find(|t| !t.is_empty());
                if let Some(t) = t {
                    summary = Some(truncate(&t, 300));
                    break;
                }
            }
        }
        let title = if title.is_empty() {
            slug_title(&canon)
        } else {
            truncate(&title, 300)
        };
        candidates.push((
            score,
            order,
            RawItem {
                url: canon,
                title,
                summary,
                author: None,
                published_at: None,
            },
        ));
    }
    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    candidates
        .into_iter()
        .take(max_items.max(1))
        .map(|(_, _, item)| item)
        .collect()
}

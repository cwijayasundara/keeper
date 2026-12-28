use chrono::{TimeZone, Utc};
use keeper::news::parse::{discover_feed_links, extract_html_items, html_to_text, parse_feed};
use keeper::news::url::canonical;

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(format!(
        "{}/tests/fixtures/news/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn fixture_str(name: &str) -> String {
    String::from_utf8(fixture(name)).unwrap()
}

fn ms(y: i32, m: u32, d: u32, h: u32, mi: u32, s: u32) -> i64 {
    Utc.with_ymd_and_hms(y, m, d, h, mi, s)
        .unwrap()
        .timestamp_millis()
}

#[test]
fn canonical_strips_tracking_and_normalizes() {
    assert_eq!(
        canonical(
            "https://Example.COM:443/post/?utm_source=x&b=2&a=1#frag",
            None
        )
        .unwrap(),
        "https://example.com/post?a=1&b=2"
    );
    assert_eq!(
        canonical("https://example.com", None).unwrap(),
        "https://example.com/"
    );
    assert_eq!(
        canonical("https://example.com/", None).unwrap(),
        "https://example.com/"
    );
    assert_eq!(
        canonical(
            "/post/one?utm_source=rss&fbclid=abc",
            Some("https://example.com/")
        )
        .unwrap(),
        "https://example.com/post/one"
    );
    assert_eq!(
        canonical("http://example.com:80/a/b/?ref=hn&keep=1", None).unwrap(),
        "http://example.com/a/b?keep=1"
    );
    assert_eq!(canonical("javascript:alert(1)", None), None);
    assert_eq!(canonical("ftp://example.com/x", None), None);
    assert_eq!(canonical("https://user:pw@example.com/", None), None);
    assert_eq!(canonical("", None), None);
    assert_eq!(canonical("not a url", None), None);
}

#[test]
fn feed_and_atom_parse_entries() {
    let feed = parse_feed(&fixture("feed.xml")).unwrap();
    assert_eq!(feed.title.as_deref(), Some("Example Feed"));
    assert_eq!(
        feed.items.len(),
        2,
        "entry without link is dropped: {:?}",
        feed.items
    );
    assert_eq!(feed.items[0].title, "First story");
    assert_eq!(
        feed.items[0].url,
        "https://example.com/post/one?utm_source=rss"
    );
    assert_eq!(
        feed.items[0].summary.as_deref(),
        Some("Hello world and more.")
    );
    assert_eq!(feed.items[0].published_at, Some(ms(2026, 12, 28, 7, 0, 0)));
    assert_eq!(feed.items[1].url, "https://example.com/post/two");

    let atom = parse_feed(&fixture("atom.xml")).unwrap();
    assert_eq!(atom.items.len(), 2);
    assert_eq!(atom.items[0].title, "Atom one");
    assert_eq!(atom.items[0].author.as_deref(), Some("Ann"));
    assert_eq!(atom.items[0].published_at, Some(ms(2026, 12, 27, 10, 0, 0)));
    assert_eq!(atom.items[1].published_at, Some(ms(2026, 12, 28, 5, 30, 0)));

    assert!(parse_feed(b"not xml at all").is_none());
}

#[test]
fn discovery_finds_feed_links() {
    let links = discover_feed_links(
        &fixture_str("discover.html"),
        "https://news.example.com/page",
    );
    assert_eq!(
        links,
        vec![
            "https://news.example.com/feed.xml".to_string(),
            "https://news.example.com/atom.xml".to_string()
        ]
    );
    assert!(
        discover_feed_links("<html><body>no feeds</body></html>", "https://x.example/").is_empty()
    );
}

#[test]
fn extract_html_items_filters_noise_and_applies_options() {
    let html = fixture_str("page.html");
    let base = "https://news.example.com/";
    let items = extract_html_items(&html, base, None, None, 25);
    let urls: Vec<&str> = items.iter().map(|i| i.url.as_str()).collect();
    assert_eq!(
        urls,
        vec![
            "https://news.example.com/2026/12/rust-1-90-released",
            "https://news.example.com/2026/12/ai-daily-brief",
            "https://news.example.com/2026/12/plain-link-with-long-text"
        ],
        "items: {items:?}"
    );
    assert_eq!(items[0].title, "Rust 1.90 released with faster builds");
    assert!(
        items[0]
            .summary
            .as_deref()
            .unwrap_or("")
            .contains("Details about the Rust release"),
        "{:?}",
        items[0].summary
    );

    // selector narrows to the <article> anchor; pattern filters by URL substring
    let narrow = extract_html_items(&html, base, Some("article"), None, 25);
    assert_eq!(narrow.len(), 1);
    assert!(narrow[0].url.ends_with("/rust-1-90-released"));
    let pattern = extract_html_items(&html, base, None, Some("/2026/12/"), 25);
    assert_eq!(pattern.len(), 3);
    let capped = extract_html_items(&html, base, None, None, 2);
    assert_eq!(capped.len(), 2);
}

#[test]
fn malformed_feed_and_page_return_none_or_empty() {
    assert!(parse_feed(b"<html><body>not a feed</body></html>").is_none());
    let empty = extract_html_items(
        "<html><body><p>Nothing here</p></body></html>",
        "https://x.example/",
        None,
        None,
        10,
    );
    assert!(empty.is_empty());
    assert_eq!(
        html_to_text("<p>Hello   <b>world</b> &amp; friends</p>"),
        "Hello world & friends"
    );
    // script tags do not leak into extracted text
    assert!(!html_to_text("<p>ok</p><script>alert(1)</script>").contains("alert"));
}

#[test]
fn discovery_falls_back_to_feed_like_anchor_links() {
    let html = r#"<html><body>
      <a href="/about">About</a>
      <a href="/blog/rss/">RSS feed</a>
      <a href="/feed.xml">Subscribe</a>
      <a href="https://other.example/rss/">External</a>
    </body></html>"#;
    let links = discover_feed_links(html, "https://news.example.com/page");
    assert_eq!(
        links,
        vec![
            "https://news.example.com/blog/rss/".to_string(),
            "https://news.example.com/feed.xml".to_string()
        ],
        "{links:?}"
    );
}

#[test]
fn extract_html_items_skips_nav_header_footer_aside_anchors() {
    let html = r#"<html><body>
      <header><a href="/products/ads-commerce">Google Ads & Commerce blog</a></header>
      <nav><a href="/tag/rust">Rust tag archive listing many stories</a></nav>
      <main>
        <article><h2><a href="/2026/12/real-story">A real story headline that is long enough</a></h2></article>
      </main>
      <footer><a href="/privacy-policy">Privacy policy and terms of service</a></footer>
      <aside><a href="/promo/banner">A promotional aside link that is long enough</a></aside>
    </body></html>"#;
    let items = extract_html_items(html, "https://news.example.com/", None, None, 25);
    let urls: Vec<&str> = items.iter().map(|i| i.url.as_str()).collect();
    assert_eq!(
        urls,
        vec!["https://news.example.com/2026/12/real-story"],
        "{items:?}"
    );
}

#[test]
fn discovery_prefers_feed_in_the_same_path_section() {
    let html = r#"<html><body>
      <a href="/rss/">Site-wide RSS</a>
      <a href="/tech/ai/rss/">Section RSS</a>
    </body></html>"#;
    let links = discover_feed_links(html, "https://news.example.com/tech/ai/page");
    assert_eq!(
        links,
        vec![
            "https://news.example.com/tech/ai/rss/".to_string(),
            "https://news.example.com/rss/".to_string()
        ],
        "{links:?}"
    );
}

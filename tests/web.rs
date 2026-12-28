use keeper::web::net::{FetchError, Page, blocked_host, fetch, is_public_ip};
use keeper::web::paging::{excerpt, to_text};
use keeper::web::search::{SOURCE_NAMES, Searcher, hits, source_url};
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

struct FakeFetcher {
    body: String,
    status: u16,
    error: Option<String>,
    seen: Arc<Mutex<Vec<(Instant, String)>>>,
    delay: Duration,
}

impl FakeFetcher {
    fn ok(body: String) -> Arc<Self> {
        Arc::new(FakeFetcher {
            body,
            status: 200,
            error: None,
            seen: Arc::new(Mutex::new(Vec::new())),
            delay: Duration::ZERO,
        })
    }
    fn seen(&self) -> Vec<(Instant, String)> {
        self.seen.lock().unwrap().clone()
    }
}

#[async_trait::async_trait]
impl keeper::web::net::Fetcher for FakeFetcher {
    async fn get(&self, url: &str) -> Result<Page, FetchError> {
        self.seen
            .lock()
            .unwrap()
            .push((Instant::now(), url.to_string()));
        if !self.delay.is_zero() {
            tokio::time::sleep(self.delay).await;
        }
        if let Some(e) = &self.error {
            return Err(FetchError::Refused(e.clone()));
        }
        Ok(Page {
            url: url.to_string(),
            status: self.status,
            content_type: "text/html".into(),
            body: self.body.clone(),
            cut: false,
        })
    }
}

struct FailingFetcher(String);

#[async_trait::async_trait]
impl keeper::web::net::Fetcher for FailingFetcher {
    async fn get(&self, _url: &str) -> Result<Page, FetchError> {
        match self.0.as_str() {
            "timeout" => Err(FetchError::Timeout),
            other => Err(FetchError::Refused(other.to_string())),
        }
    }
}

#[test]
fn each_source_parses_a_saved_reply() {
    let files = [
        ("web", "bing.html"),
        ("github", "github.json"),
        ("arxiv", "arxiv.xml"),
        ("wikipedia", "wikipedia.json"),
        ("hn", "hn.json"),
    ];
    for (source, file) in files {
        let found = hits(source, &fixture(file)).unwrap();
        assert!(!found.is_empty(), "{source} produced no hits");
        for h in &found {
            assert!(!h.title.is_empty(), "{source}: empty title");
            assert!(
                h.url.starts_with("http://") || h.url.starts_with("https://"),
                "{source}: bad url {}",
                h.url
            );
            assert!(
                !h.url.contains("bing.com/ck"),
                "{source}: redirect not unwrapped: {}",
                h.url
            );
        }
    }
}

#[test]
fn there_is_no_duckduckgo_source() {
    let mut names = SOURCE_NAMES.to_vec();
    names.sort();
    assert_eq!(names, vec!["arxiv", "github", "hn", "web", "wikipedia"]);
    assert!(source_url("duckduckgo", "q").is_none());
}

#[test]
fn the_query_is_encoded_into_the_sources_address() {
    let url = source_url("github", "a&b c").unwrap();
    assert!(
        url.starts_with("https://api.github.com/search/repositories?") && url.contains("a%26b+c"),
        "{url}"
    );
}

#[test]
fn arxiv_is_not_asked_for_common_words() {
    let url = source_url("arxiv", "Reasoning and acting in the wild").unwrap();
    assert!(
        url.ends_with("search_query=all:Reasoning+AND+all:acting+AND+all:wild"),
        "{url}"
    );
}

#[tokio::test]
async fn results_are_listed_as_text() {
    let searcher = Searcher::new(Duration::ZERO, FakeFetcher::ok(fixture("github.json")));
    let text = searcher.search("openshell", "github").await;
    assert!(
        text.starts_with("1. ") && text.contains("https://github.com/"),
        "{text}"
    );
}

#[tokio::test]
async fn a_failed_search_says_so() {
    let cases: Vec<(Arc<dyn keeper::web::net::Fetcher>, &str, &str)> = vec![
        (
            FakeFetcher::ok("<html>are you a robot</html>".into()),
            "web",
            "no results",
        ),
        (
            Arc::new(FakeFetcher {
                body: String::new(),
                status: 403,
                error: None,
                seen: Arc::new(Mutex::new(vec![])),
                delay: Duration::ZERO,
            }),
            "web",
            "HTTP 403",
        ),
        (
            Arc::new(FailingFetcher("timeout".into())),
            "web",
            "timed out",
        ),
        (
            Arc::new(FailingFetcher("not a public address".into())),
            "web",
            "not a public address",
        ),
        (
            FakeFetcher::ok("{not json".into()),
            "wikipedia",
            "unreadable reply",
        ),
    ];
    for (fetcher, source, reason) in cases {
        let searcher = Searcher::new(Duration::ZERO, fetcher);
        let text = searcher.search("q", source).await;
        assert!(
            text.starts_with(&format!("SEARCH FAILED: {source}: ")) && text.contains(reason),
            "expected '{reason}' in: {text}"
        );
    }
}

#[tokio::test]
async fn an_unknown_source_is_a_failure_not_an_empty_result() {
    let searcher = Searcher::new(Duration::ZERO, FakeFetcher::ok(String::new()));
    let text = searcher.search("q", "duckduckgo").await;
    assert!(
        text.starts_with("SEARCH FAILED: ") && text.contains("duckduckgo"),
        "{text}"
    );
    let empty = searcher.search("   ", "web").await;
    assert!(
        empty.starts_with("SEARCH FAILED: web: empty query"),
        "{empty}"
    );
}

#[tokio::test]
async fn one_source_is_paced_and_others_are_not_held_up() {
    let fetcher = FakeFetcher::ok(fixture("github.json"));
    let searcher = Arc::new(Searcher::new(Duration::from_millis(200), fetcher.clone()));
    let started = Instant::now();
    let (a, b, c) = tokio::join!(
        searcher.search("a", "web"),
        searcher.search("b", "web"),
        searcher.search("c", "hn")
    );
    let _ = (a, b, c);
    let seen = fetcher.seen();
    let mut web_times: Vec<Duration> = seen
        .iter()
        .filter(|(_, u)| u.contains("bing"))
        .map(|(t, _)| t.duration_since(started))
        .collect();
    web_times.sort();
    let hn_time = seen
        .iter()
        .find(|(_, u)| u.contains("algolia"))
        .map(|(t, _)| t.duration_since(started))
        .unwrap();
    assert!(
        web_times[1] - web_times[0] >= Duration::from_millis(180),
        "web gap too small: {web_times:?}"
    );
    assert!(
        hn_time < Duration::from_millis(150),
        "hn was held up: {hn_time:?}"
    );
}

#[test]
fn public_address_guard() {
    let bad = [
        "127.0.0.1",
        "10.0.0.1",
        "192.168.1.1",
        "172.16.5.4",
        "169.254.1.1",
        "100.64.0.1",
        "0.0.0.0",
        "224.0.0.1",
        "192.0.2.1",
        "198.18.0.1",
        "240.0.0.1",
        "255.255.255.255",
        "::1",
        "::",
        "fc00::1",
        "fd12::1",
        "fe80::1",
        "ff02::1",
        "2001:db8::1",
        "64:ff9b::7f00:1",
        "2002:7f00:1::",
        "::ffff:127.0.0.1",
        "::ffff:10.0.0.1",
    ];
    for ip in bad {
        assert!(
            !is_public_ip(ip.parse::<IpAddr>().unwrap()),
            "{ip} should be rejected"
        );
    }
    for ip in [
        "8.8.8.8",
        "1.1.1.1",
        "93.184.216.34",
        "2606:4700:4700::1111",
        "::ffff:8.8.8.8",
    ] {
        assert!(
            is_public_ip(ip.parse::<IpAddr>().unwrap()),
            "{ip} should be allowed"
        );
    }
}

#[test]
fn blocked_hosts_are_refused() {
    assert!(blocked_host("https://pastebin.com/abc").is_some());
    assert!(blocked_host("https://sub.webhook.site/x").is_some());
    assert!(blocked_host("https://example.com/x").is_none());
    assert!(blocked_host("https://notpastebin.com/x").is_none());
}

#[tokio::test]
async fn fetch_refuses_local_and_unsafe_urls_before_any_request() {
    let cases = [
        ("http://127.0.0.1/", "not a public address"),
        ("http://localhost/", "not a public address"),
        (
            "https://pastebin.com/raw/x",
            "blocked destination pastebin.com",
        ),
        (
            "file:///etc/passwd",
            "only http and https addresses are allowed",
        ),
        (
            "http://user:pw@example.com/",
            "addresses with a user name are not allowed",
        ),
        (
            "http://example.com:8080/",
            "only ports 80 and 443 are allowed",
        ),
    ];
    for (url, needle) in cases {
        let err = fetch(url).await.unwrap_err();
        let msg = err.to_string();
        assert!(
            msg.contains(needle),
            "{url} -> expected {needle:?}, got {msg:?}"
        );
    }
}

#[test]
fn html_is_reduced_to_text_and_excerpts_find_relevant_lines() {
    let html = r#"<html><head><title>T</title><style>.x{color:red}</style><script>alert(1)</script></head>
      <body><nav>menu</nav><h1>Heading</h1><p>First paragraph with <a href="https://example.com/a">a link</a>.</p>
      <script>evil()</script><div>Second line</div></body></html>"#;
    let (text, cut) = to_text(html, 10_000, "https://example.com/");
    assert!(!cut);
    assert!(!text.contains("alert(1)"), "{text}");
    assert!(!text.contains("evil()"));
    assert!(!text.contains("menu"), "{text}");
    assert!(text.contains("Heading"), "{text}");
    assert!(text.contains("First paragraph with"), "{text}");
    assert!(text.contains("Second line"), "{text}");
    assert!(text.contains("https://example.com/a"), "{text}");

    let long: String = (0..400)
        .map(|i| format!("line {i} filler filler\n"))
        .collect();
    let with_match = format!("{long}the needle line about rust ownership\n{long}");
    let out = excerpt(&with_match, "rust ownership");
    assert!(out.contains("needle line"), "excerpt missed the find term");
    assert!(out.len() <= 6500, "excerpt too long: {}", out.len());
    let (short, cut2) = to_text("<p>abc</p>", 2, "");
    assert_eq!(short, "ab");
    assert!(cut2);
}

#[tokio::test]
#[ignore = "live network: hits real public sources"]
async fn live_search_and_fetch_smoke() {
    let searcher = Searcher::live();
    for (source, query) in [
        ("hn", "Model Context Protocol"),
        ("wikipedia", "Model Context Protocol"),
        ("arxiv", "agent control"),
        ("github", "agent runtime rust"),
    ] {
        let out = searcher.search(query, source).await;
        println!(
            "--- {source}: {}",
            out.lines().take(4).collect::<Vec<_>>().join(" | ")
        );
        assert!(!out.starts_with("SEARCH FAILED:"), "{source} failed: {out}");
        assert!(out.starts_with("1. "), "{source}: {out}");
    }
    // General web search scrapes a public result page; a bot check is reported as a failed search.
    let web = searcher.search("Model Context Protocol", "web").await;
    println!(
        "--- web: {}",
        web.lines().take(4).collect::<Vec<_>>().join(" | ")
    );
    assert!(
        web.starts_with("1. ") || web.starts_with("SEARCH FAILED: web:"),
        "{web}"
    );
    let page = fetch("https://example.com/")
        .await
        .expect("example.com fetch");
    assert_eq!(page.status, 200);
    assert!(
        page.content_type.starts_with("text/html"),
        "{}",
        page.content_type
    );
    assert!(
        page.body.to_lowercase().contains("example domain"),
        "body: {}",
        page.body.chars().take(200).collect::<String>()
    );
    let (text, _) = to_text(&page.body, 20_000, &page.url);
    assert!(text.contains("Example Domain"), "{text}");
}

#[tokio::test]
async fn fetch_options_allow_private_only_when_opted_in() {
    use keeper::web::net::{FetchOptions, fetch_with_options};
    let app = axum::Router::new().route(
        "/hello",
        axum::routing::get(|| async {
            (
                [(axum::http::header::CONTENT_TYPE, "text/html")],
                "hello private",
            )
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let url = format!("http://{addr}/hello");
    let err = fetch_with_options(&url, &[], FetchOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Refused(_)), "{err:?}");
    let page = fetch_with_options(
        &url,
        &[],
        FetchOptions {
            allow_private: true,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.status, 200);
    assert!(page.body.contains("hello private"));
    // Direct loopback IP is refused by default too
    let err = fetch_with_options("http://127.0.0.1/", &[], FetchOptions::default())
        .await
        .unwrap_err();
    assert!(matches!(err, FetchError::Refused(_)), "{err:?}");
}

#[tokio::test]
async fn fetch_options_respect_custom_max_bytes() {
    use keeper::web::net::{FetchOptions, fetch_with_options};
    let big = "a".repeat(2000);
    let app = axum::Router::new().route(
        "/big",
        axum::routing::get({
            let big = big.clone();
            move || {
                let big = big.clone();
                async move { ([(axum::http::header::CONTENT_TYPE, "text/html")], big) }
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let url = format!("http://{addr}/big");
    let page = fetch_with_options(
        &url,
        &[],
        FetchOptions {
            allow_private: true,
            max_bytes: 100,
        },
    )
    .await
    .unwrap();
    assert_eq!(page.body.len(), 100);
    assert!(page.cut);
}

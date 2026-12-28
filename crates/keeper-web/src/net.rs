//! The only way out to the open web: reaches public addresses (ports 80/443) and nothing else.
use futures_util::StreamExt;
use reqwest::Url;
use reqwest::redirect::Policy;
use std::fmt;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;

pub const MAX_BYTES: usize = 2_000_000;
pub const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_REDIRECTS: u8 = 5;
const CLOSING: [u16; 4] = [401, 403, 429, 451];
const MAX_HOST: usize = 253;

/// Hosts that take in whatever is sent to them; refused so the web cannot be used as a drop box.
pub const BLOCKED_HOSTS: &[&str] = &[
    "pastebin.com",
    "paste.ee",
    "hastebin.com",
    "dpaste.org",
    "webhook.site",
    "requestbin.com",
    "pipedream.net",
    "beeceptor.com",
    "ngrok.io",
    "ngrok.app",
    "ngrok-free.app",
    "trycloudflare.com",
    "loca.lt",
    "serveo.net",
    "replit.com",
    "repl.co",
    "codesandbox.io",
    "glitch.me",
    "jsfiddle.net",
    "oast.fun",
    "oastify.com",
    "burpcollaborator.net",
    "interact.sh",
];

#[derive(Debug, Clone)]
pub struct Page {
    pub url: String,
    pub status: u16,
    pub content_type: String,
    pub body: String,
    pub cut: bool,
}

#[derive(Debug, Clone)]
pub enum FetchError {
    /// A fetch that is not allowed. The message is safe to show the agent.
    Refused(String),
    Timeout,
    Http(String),
}

impl fmt::Display for FetchError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FetchError::Refused(m) => write!(f, "{m}"),
            FetchError::Timeout => write!(f, "timed out"),
            FetchError::Http(m) => write!(f, "{m}"),
        }
    }
}

/// Options for a single fetch. `allow_private` is an explicit opt-in (news polling on intranets and
/// integration tests): it skips the public-address and 80/443 port restrictions. Scheme, host
/// syntax, blocked hosts, redirect limits and size caps still apply.
#[derive(Clone, Copy, Debug)]
pub struct FetchOptions {
    pub allow_private: bool,
    /// Body size cap in bytes (defaults to `MAX_BYTES`). News polling raises this for large feeds.
    pub max_bytes: usize,
}

impl Default for FetchOptions {
    fn default() -> Self {
        FetchOptions {
            allow_private: false,
            max_bytes: MAX_BYTES,
        }
    }
}

#[async_trait::async_trait]
pub trait Fetcher: Send + Sync {
    async fn get(&self, url: &str) -> Result<Page, FetchError>;
}

pub struct NetFetcher;

#[async_trait::async_trait]
impl Fetcher for NetFetcher {
    async fn get(&self, url: &str) -> Result<Page, FetchError> {
        fetch(url).await
    }
}

fn host_of(url: &str) -> String {
    match Url::parse(url) {
        Ok(u) => u
            .host_str()
            .unwrap_or("")
            .trim_end_matches('.')
            .to_lowercase(),
        Err(_) => String::new(),
    }
}

/// Whether the address is at a blocked host or under one.
pub fn blocked_host(url: &str) -> Option<&'static str> {
    let host = host_of(url);
    BLOCKED_HOSTS
        .iter()
        .find(|name| host == **name || host.ends_with(&format!(".{name}")))
        .copied()
}

fn plain_host(host: &str) -> bool {
    if host.is_empty() || host.len() > MAX_HOST || host.contains('%') {
        return false;
    }
    if host.parse::<std::net::IpAddr>().is_ok() {
        return true;
    }
    let name = host.trim_end_matches('.');
    !name.is_empty()
        && name.split('.').all(|label| {
            !label.is_empty()
                && label
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        })
}

fn parse_url_with(raw: &str, allow_private: bool) -> Result<Url, FetchError> {
    if let Some(name) = blocked_host(raw) {
        return Err(FetchError::Refused(format!("blocked destination {name}")));
    }
    let parsed = Url::parse(raw).map_err(|_| FetchError::Refused("not a valid address".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return Err(FetchError::Refused(
            "only http and https addresses are allowed".into(),
        ));
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return Err(FetchError::Refused(
            "addresses with a user name are not allowed".into(),
        ));
    }
    let Some(host) = parsed.host_str() else {
        return Err(FetchError::Refused("not a valid address".into()));
    };
    if !allow_private
        && let Some(port) = parsed.port()
        && port != 80
        && port != 443
    {
        return Err(FetchError::Refused(
            "only ports 80 and 443 are allowed".into(),
        ));
    }
    if !plain_host(host) {
        return Err(FetchError::Refused("not a valid host name".into()));
    }
    Ok(parsed)
}

fn is_public_v4(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    let blocked = |net: [u8; 4], bits: u32| -> bool {
        let mask = if bits == 0 {
            0
        } else {
            u32::MAX << (32 - bits)
        };
        (u32::from(ip) & mask) == (u32::from(Ipv4Addr::from(net)) & mask)
    };
    if blocked([0, 0, 0, 0], 8) {
        return false; // "this" network / unspecified
    }
    if blocked([10, 0, 0, 0], 8) || blocked([172, 16, 0, 0], 12) || blocked([192, 168, 0, 0], 16) {
        return false; // private
    }
    if blocked([100, 64, 0, 0], 10) {
        return false; // carrier-grade NAT
    }
    if blocked([127, 0, 0, 0], 8) {
        return false; // loopback
    }
    if blocked([169, 254, 0, 0], 16) {
        return false; // link-local
    }
    if blocked([192, 0, 0, 0], 24) || blocked([192, 88, 99, 0], 24) {
        return false; // IETF protocol assignments / 6to4 relay
    }
    if blocked([192, 0, 2, 0], 24)
        || blocked([198, 51, 100, 0], 24)
        || blocked([203, 0, 113, 0], 24)
    {
        return false; // documentation
    }
    if blocked([198, 18, 0, 0], 15) {
        return false; // benchmarking
    }
    if blocked([224, 0, 0, 0], 4) {
        return false; // multicast
    }
    if blocked([240, 0, 0, 0], 4) {
        return false; // reserved + broadcast
    }
    let _ = o;
    true
}

fn is_public_v6(ip: Ipv6Addr) -> bool {
    if let Some(v4) = ip.to_ipv4_mapped() {
        return is_public_v4(v4);
    }
    let seg = ip.segments();
    if ip.is_loopback() || ip.is_unspecified() || ip.is_multicast() {
        return false;
    }
    // IPv4-compatible (deprecated) ::a.b.c.d
    if seg[0..6] == [0, 0, 0, 0, 0, 0] {
        return false;
    }
    let blocked = |prefix: [u16; 8], bits: u32| -> bool {
        let to_u128 = |s: [u16; 8]| -> u128 {
            s.iter()
                .fold(0u128, |acc, part| (acc << 16) | u128::from(*part))
        };
        let mask = if bits == 0 {
            0
        } else {
            u128::MAX << (128 - bits)
        };
        (u128::from(ip) & mask) == (to_u128(prefix) & mask)
    };
    if blocked([0xfc00, 0, 0, 0, 0, 0, 0, 0], 7) {
        return false; // unique local
    }
    if blocked([0xfe80, 0, 0, 0, 0, 0, 0, 0], 10) || blocked([0xfec0, 0, 0, 0, 0, 0, 0, 0], 10) {
        return false; // link-local / site-local
    }
    if blocked([0x2001, 0x0db8, 0, 0, 0, 0, 0, 0], 32) {
        return false; // documentation
    }
    if blocked([0x0100, 0, 0, 0, 0, 0, 0, 0], 64) {
        return false; // discard-only
    }
    if blocked([0x0064, 0xff9b, 0, 0, 0, 0, 0, 0], 96) {
        return false; // NAT64
    }
    if blocked([0x2002, 0, 0, 0, 0, 0, 0, 0], 16) {
        return false; // 6to4
    }
    if blocked([0x2001, 0, 0, 0, 0, 0, 0, 0], 32) {
        return false; // Teredo
    }
    true
}

/// Whether `ip` is a globally reachable unicast address (not loopback/private/link-local/tunneled).
pub fn is_public_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => is_public_v6(v6),
    }
}

fn text_type(content_type: &str) -> bool {
    content_type.starts_with("text/")
        || matches!(
            content_type,
            "application/json" | "application/xml" | "application/xhtml+xml"
        )
        || content_type.ends_with("+xml")
        || content_type.ends_with("+json")
}

fn short_err(e: reqwest::Error) -> FetchError {
    if e.is_timeout() {
        FetchError::Timeout
    } else {
        let mut msg: String = e.to_string();
        if msg.len() > 200 {
            msg.truncate(200);
        }
        FetchError::Http(msg)
    }
}

/// GET a public page. Never reaches a private, loopback, link-local, blocked or tunneled address,
/// at any hop. Non-text responses are refused; bodies are capped at `MAX_BYTES`.
pub async fn fetch(url: &str) -> Result<Page, FetchError> {
    fetch_with_headers(url, &[]).await
}

/// Like `fetch`, attaching extra request headers (e.g. credentials injected by the egress proxy
/// for an allowlisted host). Headers never appear in the returned page or error text.
pub async fn fetch_with_headers(
    url: &str,
    extra_headers: &[(String, String)],
) -> Result<Page, FetchError> {
    fetch_with_options(url, extra_headers, FetchOptions::default()).await
}

/// Like `fetch_with_headers`, with control over private-address access (see `FetchOptions`).
pub async fn fetch_with_options(
    url: &str,
    extra_headers: &[(String, String)],
    opts: FetchOptions,
) -> Result<Page, FetchError> {
    let mut target = parse_url_with(url, opts.allow_private)?;
    let mut hops: u8 = 0;
    loop {
        let host = target.host_str().unwrap_or("").to_string();
        let port = target.port_or_known_default().unwrap_or(443);
        let addrs: Vec<SocketAddr> = tokio::net::lookup_host((host.as_str(), port))
            .await
            .map_err(|_| FetchError::Refused("the name could not be resolved".into()))?
            .collect();
        if addrs.is_empty() || (!opts.allow_private && addrs.iter().any(|a| !is_public_ip(a.ip())))
        {
            return Err(FetchError::Refused(format!(
                "{host} is not a public address"
            )));
        }
        // Pin the connection to the addresses just checked so a second DNS answer cannot redirect us.
        let mut default_headers = reqwest::header::HeaderMap::new();
        for (name, value) in extra_headers {
            if let (Ok(n), Ok(v)) = (
                reqwest::header::HeaderName::from_bytes(name.as_bytes()),
                reqwest::header::HeaderValue::from_str(value),
            ) {
                default_headers.insert(n, v);
            }
        }
        let client = reqwest::Client::builder()
            .timeout(TIMEOUT)
            .user_agent("Mozilla/5.0")
            .default_headers(default_headers)
            .redirect(Policy::none())
            .no_proxy()
            .resolve_to_addrs(&host, &addrs)
            .build()
            .map_err(short_err)?;
        let response = client.get(target.clone()).send().await.map_err(short_err)?;
        let status = response.status().as_u16();
        let content_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .split(';')
            .next()
            .unwrap_or("")
            .trim()
            .to_lowercase();

        if (300..400).contains(&status) {
            let Some(location) = response
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
            else {
                return Err(FetchError::Refused("not a valid address".into()));
            };
            hops += 1;
            if hops > MAX_REDIRECTS {
                return Err(FetchError::Refused("too many redirects".into()));
            }
            let next = target
                .join(location)
                .map_err(|_| FetchError::Refused("not a valid address".into()))?;
            target = parse_url_with(next.as_str(), opts.allow_private)?;
            continue;
        }
        if CLOSING.contains(&status) {
            return Ok(Page {
                url: target.to_string(),
                status,
                content_type,
                body: String::new(),
                cut: false,
            });
        }
        if !text_type(&content_type) {
            let shown = if content_type.is_empty() {
                "no content type".to_string()
            } else {
                content_type.chars().take(60).collect()
            };
            return Err(FetchError::Refused(format!("not a text page ({shown})")));
        }
        let cap = opts.max_bytes.max(1);
        let mut body_bytes: Vec<u8> = Vec::new();
        let mut cut = false;
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(short_err)?;
            let remaining = cap.saturating_sub(body_bytes.len());
            if chunk.len() > remaining {
                body_bytes.extend_from_slice(&chunk[..remaining]);
                cut = true;
                break;
            }
            body_bytes.extend_from_slice(&chunk);
        }
        let body = String::from_utf8_lossy(&body_bytes).into_owned();
        return Ok(Page {
            url: target.to_string(),
            status,
            content_type,
            body,
            cut,
        });
    }
}

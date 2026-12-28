//! URL canonicalization for news items (dedupe key).
use reqwest::Url;

const TRACKING: &[&str] = &[
    "fbclid", "gclid", "mc_cid", "mc_eid", "igshid", "ref_src", "ref",
];

/// Resolve and normalize a URL for dedupe: http/https only, no userinfo, lowercase host,
/// default port dropped, fragment dropped, tracking params removed, remaining query sorted,
/// trailing slash stripped (except root).
pub fn canonical(raw: &str, base: Option<&str>) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let u = match base {
        Some(b) => Url::parse(b).ok()?.join(raw).ok()?,
        None => Url::parse(raw).ok()?,
    };
    if !matches!(u.scheme(), "http" | "https") {
        return None;
    }
    if !u.username().is_empty() || u.password().is_some() {
        return None;
    }
    let host = u.host_str()?.to_ascii_lowercase();
    let query = u
        .query()
        .map(|q| {
            let mut parts: Vec<&str> = q
                .split('&')
                .filter(|p| !p.is_empty())
                .filter(|p| {
                    let key = p.split('=').next().unwrap_or("").to_ascii_lowercase();
                    !(key.starts_with("utm_") || TRACKING.contains(&key.as_str()))
                })
                .collect();
            parts.sort_unstable();
            parts.join("&")
        })
        .unwrap_or_default();
    let raw_path = u.path();
    let path = if raw_path.len() > 1 {
        raw_path.trim_end_matches('/')
    } else {
        raw_path
    };
    let mut out = format!("{}://{}", u.scheme(), host);
    if let Some(port) = u.port() {
        out.push_str(&format!(":{port}"));
    }
    out.push_str(path);
    if !query.is_empty() {
        out.push('?');
        out.push_str(&query);
    }
    Some(out)
}

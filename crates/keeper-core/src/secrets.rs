//! Credential proxy foundation: secrets are attached to outbound requests for configured hosts
//! and are never handed to the model, tools, logs or sandboxes.
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Clone, Debug, Default)]
pub struct Secrets {
    by_host: HashMap<String, Vec<(String, String)>>,
}

impl Secrets {
    /// TOML:
    ///   [hosts."api.example.com"]
    ///   "Authorization" = "Bearer ${EXAMPLE_API_KEY}"
    pub fn from_toml(text: &str) -> anyhow::Result<Secrets> {
        let value: toml::Value = toml::from_str(text)?;
        let mut by_host = HashMap::new();
        if let Some(hosts_value) = value.get("hosts") {
            let hosts = hosts_value
                .as_table()
                .ok_or_else(|| anyhow::anyhow!("'hosts' must be a table of host → headers"))?;
            for (host, headers) in hosts {
                let table = headers.as_table().ok_or_else(|| {
                    anyhow::anyhow!("secrets host '{host}' must be a table of headers")
                })?;
                let mut list = Vec::new();
                for (name, raw) in table {
                    let raw = raw.as_str().ok_or_else(|| {
                        anyhow::anyhow!("secret header {host}/{name} must be a string")
                    })?;
                    let expanded = expand_env(raw)?;
                    list.push((name.clone(), expanded));
                }
                by_host.insert(host.to_ascii_lowercase(), list);
            }
        }
        Ok(Secrets { by_host })
    }

    pub fn load(path: &Path) -> anyhow::Result<Secrets> {
        let text = std::fs::read_to_string(path)?;
        Secrets::from_toml(&text).map_err(|e| anyhow::anyhow!("{}: {e}", path.display()))
    }

    /// Headers for the exact host of `url` (no wildcard/subdomain matching).
    pub fn headers_for_url(&self, url: &str) -> Vec<(String, String)> {
        let Ok(parsed) = reqwest::Url::parse(url) else {
            return Vec::new();
        };
        let host = parsed.host_str().unwrap_or("").to_ascii_lowercase();
        self.by_host.get(&host).cloned().unwrap_or_default()
    }

    /// Configured host names (no values) — used to tell a sandbox gateway which hosts it may
    /// inject credentials for.
    pub fn hosts(&self) -> Vec<String> {
        let mut hosts: Vec<String> = self.by_host.keys().cloned().collect();
        hosts.sort();
        hosts
    }

    /// Remove any secret value from text before it can be logged or shown to the model.
    pub fn redact(&self, text: &str) -> String {
        let mut out = text.to_string();
        for list in self.by_host.values() {
            for (_, value) in list {
                // Redact the whole header value and each token inside it (e.g. "Bearer sk-…"
                // must also hide "sk-…" if it is echoed without the scheme).
                let mut needles: Vec<&str> = vec![value.as_str()];
                needles.extend(value.split_whitespace().filter(|t| t.len() >= 6));
                for needle in needles {
                    if needle.len() >= 6 {
                        out = out.replace(needle, "[redacted]");
                    }
                }
            }
        }
        out
    }
}

fn expand_env(raw: &str) -> anyhow::Result<String> {
    let mut out = String::new();
    let mut rest = raw;
    while let Some(start) = rest.find("${") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let Some(end) = after.find('}') else {
            anyhow::bail!("unterminated ${{…}} in secret header value");
        };
        let var = &after[..end];
        let val = std::env::var(var)
            .map_err(|_| anyhow::anyhow!("secret references unset env var {var}"))?;
        out.push_str(&val);
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

static GLOBAL: OnceLock<Secrets> = OnceLock::new();

pub fn init(secrets: Secrets) {
    let _ = GLOBAL.set(secrets);
}

pub fn global() -> &'static Secrets {
    GLOBAL.get_or_init(Secrets::default)
}

pub fn headers_for_url(url: &str) -> Vec<(String, String)> {
    global().headers_for_url(url)
}

pub fn hosts() -> Vec<String> {
    global().hosts()
}

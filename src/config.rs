use chrono::{DateTime, Utc};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

pub const FIREWORKS_BASE_URL: &str = "https://api.fireworks.ai/inference/v1";
pub const OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const FIREWORKS_DEFAULT_MODEL: &str = "accounts/fireworks/models/deepseek-v4p1-flash-1214";
pub const OPENAI_DEFAULT_MODEL: &str = "gpt-4o-mini";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProviderKind {
    Mock,
    Fireworks,
    OpenAi,
}

impl ProviderKind {
    pub fn name(self) -> &'static str {
        match self {
            ProviderKind::Mock => "mock",
            ProviderKind::Fireworks => "fireworks",
            ProviderKind::OpenAi => "openai",
        }
    }
}

#[derive(Clone, Debug)]
pub struct ResolvedProvider {
    pub kind: ProviderKind,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
}

/// Resolve requested provider (`auto|mock|fireworks|openai`) into concrete settings.
pub fn resolve_provider(
    requested: Option<&str>,
    fireworks_key: &str,
    openai_key: &str,
    base_url_override: Option<&str>,
    model_override: Option<&str>,
) -> Result<ResolvedProvider, String> {
    let kind = match requested.unwrap_or("auto") {
        "auto" => {
            if !fireworks_key.is_empty() {
                ProviderKind::Fireworks
            } else if !openai_key.is_empty() {
                ProviderKind::OpenAi
            } else {
                ProviderKind::Mock
            }
        }
        "mock" => ProviderKind::Mock,
        "fireworks" => {
            if fireworks_key.is_empty() {
                return Err("provider fireworks requires FIREWORKS_API_KEY to be set".into());
            }
            ProviderKind::Fireworks
        }
        "openai" => {
            if openai_key.is_empty() {
                return Err("provider openai requires OPENAI_API_KEY to be set".into());
            }
            ProviderKind::OpenAi
        }
        other => {
            return Err(format!(
                "unknown provider '{other}': expected auto, mock, fireworks, or openai"
            ));
        }
    };

    let (default_base, default_model, api_key) = match kind {
        ProviderKind::Mock => ("", "", ""),
        ProviderKind::Fireworks => (FIREWORKS_BASE_URL, FIREWORKS_DEFAULT_MODEL, fireworks_key),
        ProviderKind::OpenAi => (OPENAI_BASE_URL, OPENAI_DEFAULT_MODEL, openai_key),
    };
    let base_url = base_url_override
        .filter(|s| !s.is_empty())
        .unwrap_or(default_base)
        .to_string();
    let model = model_override
        .filter(|s| !s.is_empty())
        .unwrap_or(default_model)
        .to_string();
    Ok(ResolvedProvider {
        kind,
        base_url,
        api_key: api_key.to_string(),
        model,
    })
}

/// Seeded product profile. `News` is the default website-monitoring news watcher;
/// `Assistant` keeps the legacy commitments/goals assistant seed and demo data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    News,
    Assistant,
}

impl Profile {
    pub fn parse(s: &str) -> Result<Profile, String> {
        match s.trim().to_ascii_lowercase().as_str() {
            "news" | "" => Ok(Profile::News),
            "assistant" | "gtm" | "legacy" => Ok(Profile::Assistant),
            other => Err(format!("invalid profile '{other}' (use news|assistant)")),
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Profile::News => "news",
            Profile::Assistant => "assistant",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub data_dir: PathBuf,
    pub addr: SocketAddr,
    pub ui_origin: String,
    pub clock_start: DateTime<Utc>,
    pub clock_scale: f64,
    pub tick_ms: u64,
    pub provider: ProviderKind,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub seed: bool,
    pub run_workers: usize,
    /// `token:actor:role,...`; empty disables auth (dev mode, every caller is local/admin).
    pub auth_tokens: String,
    /// Optional TOML file with host → headers injected on egress for configured hosts.
    pub secrets_file: Option<PathBuf>,
    /// text | json
    pub log_format: String,
    pub retry_max_attempts: u32,
    pub retry_base_ms: u64,
    pub provider_timeout_secs: u64,
    pub breaker_failures: u32,
    pub breaker_open_secs: u64,
    /// Base URL of a sandbox gateway (OpenShell or compatible). None disables sandbox tools.
    pub sandbox_url: Option<String>,
    pub sandbox_token: Option<String>,
    /// CLI sandbox driver (e.g. scripts/openshell-shim.sh) — takes precedence over sandbox_url.
    pub sandbox_cli: Option<PathBuf>,
    /// HMAC secret for signed inbound webhooks (`POST /api/events`).
    pub webhook_secret: Option<String>,
    /// Optional webhook URL that outbox messages are delivered to (with retries).
    pub outbox_webhook_url: Option<String>,
    pub outbox_webhook_token: Option<String>,
    pub outbox_max_attempts: u32,
    pub outbox_retry_base_ms: u64,
    /// Product profile seeded into a fresh data dir (default: news watcher).
    pub profile: Profile,
    /// Allow news polling to reach private/loopback addresses and non-80/443 ports (tests / intranet).
    pub news_allow_private_hosts: bool,
    /// Seed the initial default news sources (editable/deletable in Sources UI) on a fresh data dir.
    pub news_seed_default_sources: bool,
}

impl Config {
    pub fn for_data_dir(dir: impl Into<PathBuf>) -> Config {
        Config {
            data_dir: dir.into(),
            addr: "127.0.0.1:8787".parse().unwrap(),
            ui_origin: "http://localhost:3000".to_string(),
            clock_start: Utc::now(),
            clock_scale: 1.0,
            tick_ms: 100,
            provider: ProviderKind::Mock,
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            seed: true,
            run_workers: 4,
            auth_tokens: String::new(),
            secrets_file: None,
            log_format: "text".into(),
            retry_max_attempts: 3,
            retry_base_ms: 250,
            provider_timeout_secs: 60,
            breaker_failures: 5,
            breaker_open_secs: 30,
            sandbox_url: None,
            sandbox_token: None,
            sandbox_cli: None,
            webhook_secret: None,
            outbox_webhook_url: None,
            outbox_webhook_token: None,
            outbox_max_attempts: 5,
            outbox_retry_base_ms: 5000,
            profile: Profile::News,
            news_allow_private_hosts: false,
            news_seed_default_sources: true,
        }
    }
}

/// Parse a `.env` file into key/value pairs. Supports comments, blank lines, an optional
/// `export ` prefix, single or double quotes, and values containing `=`. Missing or unreadable
/// files yield an empty map. This never mutates the process environment.
pub fn read_dotenv(path: &Path) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let Ok(text) = std::fs::read_to_string(path) else {
        return map;
    };
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let line = line
            .strip_prefix("export ")
            .map(str::trim_start)
            .unwrap_or(line);
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if key.is_empty() {
            continue;
        }
        let value = value.trim();
        let value = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        map.insert(key.to_string(), value.to_string());
    }
    map
}

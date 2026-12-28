use chrono::{DateTime, Utc};
use std::net::SocketAddr;
use std::path::PathBuf;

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
        }
    }
}

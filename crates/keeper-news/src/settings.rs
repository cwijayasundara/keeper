//! News watcher settings persisted in `meta` under `news.settings`.
use keeper_core::db::Db;
use keeper_core::store::meta;
use serde::{Deserialize, Serialize};

pub const SETTINGS_KEY: &str = "news.settings";

fn default_digest_time() -> String {
    "08:00".to_string()
}
fn default_top_n() -> usize {
    8
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct NewsSettings {
    #[serde(default = "default_digest_time")]
    pub digest_time: String,
    #[serde(default)]
    pub tz_offset_minutes: i64,
    #[serde(default = "default_top_n")]
    pub top_n: usize,
    #[serde(default)]
    pub interests: String,
}

impl Default for NewsSettings {
    fn default() -> Self {
        NewsSettings {
            digest_time: default_digest_time(),
            tz_offset_minutes: 0,
            top_n: default_top_n(),
            interests: String::new(),
        }
    }
}

/// Parse `HH:MM` (strict two digits each) into minutes since local midnight.
pub fn parse_digest_time(s: &str) -> Option<u32> {
    let (h, m) = s.trim().split_once(':')?;
    if h.len() != 2 || m.len() != 2 {
        return None;
    }
    let h: u32 = h.parse().ok()?;
    let m: u32 = m.parse().ok()?;
    if h >= 24 || m >= 60 {
        return None;
    }
    Some(h * 60 + m)
}

pub fn validate_settings(s: &NewsSettings) -> Result<(), String> {
    if parse_digest_time(&s.digest_time).is_none() {
        return Err("digest_time must be HH:MM (00:00-23:59)".into());
    }
    if !(-720..=840).contains(&s.tz_offset_minutes) {
        return Err("tz_offset_minutes must be between -720 and 840".into());
    }
    if !(1..=30).contains(&s.top_n) {
        return Err("top_n must be between 1 and 30".into());
    }
    if s.interests.chars().count() > 2000 {
        return Err("interests must be at most 2000 characters".into());
    }
    Ok(())
}

pub async fn load_settings(db: &Db) -> anyhow::Result<NewsSettings> {
    match meta::get(db, SETTINGS_KEY).await? {
        Some(raw) => Ok(serde_json::from_str(&raw).unwrap_or_default()),
        None => Ok(NewsSettings::default()),
    }
}

pub async fn save_settings(db: &Db, s: &NewsSettings) -> anyhow::Result<()> {
    validate_settings(s).map_err(anyhow::Error::msg)?;
    meta::set(db, SETTINGS_KEY, &serde_json::to_string(s)?).await
}

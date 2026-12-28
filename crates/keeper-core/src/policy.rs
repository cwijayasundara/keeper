use crate::db::Db;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct ToolRules {
    #[serde(default)]
    pub ask: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Budgets {
    #[serde(default = "default_max_model_calls")]
    pub max_model_calls_per_hour: i64,
    #[serde(default = "default_max_steps")]
    pub max_steps_per_run: u32,
    /// 0 = disabled.
    #[serde(default)]
    pub max_cost_usd_per_day: f64,
    /// 0 = disabled.
    #[serde(default)]
    pub max_messages_per_min_per_actor: u32,
}

/// USD price per million tokens; used to cost runs and enforce daily spend caps.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Pricing {
    #[serde(default)]
    pub input_per_mtok: f64,
    #[serde(default)]
    pub output_per_mtok: f64,
}

pub fn call_cost(pricing: &Pricing, input_tokens: i64, output_tokens: i64) -> f64 {
    (input_tokens.max(0) as f64) * pricing.input_per_mtok / 1_000_000.0
        + (output_tokens.max(0) as f64) * pricing.output_per_mtok / 1_000_000.0
}

fn default_max_model_calls() -> i64 {
    60
}

fn default_max_steps() -> u32 {
    12
}

impl Default for Budgets {
    fn default() -> Self {
        Budgets {
            max_model_calls_per_hour: default_max_model_calls(),
            max_steps_per_run: default_max_steps(),
            max_cost_usd_per_day: 0.0,
            max_messages_per_min_per_actor: 0,
        }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Egress {
    #[serde(default)]
    pub allow_hosts: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Policy {
    #[serde(default)]
    pub tools: ToolRules,
    #[serde(default)]
    pub budgets: Budgets,
    #[serde(default)]
    pub egress: Egress,
    #[serde(default)]
    pub pricing: Pricing,
}

impl Default for Policy {
    fn default() -> Self {
        Policy {
            tools: ToolRules {
                ask: vec!["send_reminder".to_string()],
                deny: Vec::new(),
            },
            budgets: Budgets::default(),
            egress: Egress::default(),
            pricing: Pricing::default(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Decision {
    Allow,
    Ask,
    Deny(String),
}

impl Policy {
    pub const DEFAULT_TOML: &'static str = r#"[tools]
ask = ["send_reminder"]
deny = []

[budgets]
max_model_calls_per_hour = 60
max_steps_per_run = 12
max_cost_usd_per_day = 0.0
max_messages_per_min_per_actor = 0

[egress]
allow_hosts = []

[pricing]
input_per_mtok = 0.0
output_per_mtok = 0.0
"#;

    pub fn load(data_dir: &Path) -> anyhow::Result<Policy> {
        let path = data_dir.join("policy.toml");
        if !path.exists() {
            return Ok(Policy::default());
        }
        let text = std::fs::read_to_string(&path)?;
        let policy: Policy = toml::from_str(&text)?;
        Ok(policy)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string(self).unwrap_or_else(|_| Policy::DEFAULT_TOML.to_string())
    }

    pub fn evaluate(&self, tool: &str) -> Decision {
        if self.tools.deny.iter().any(|t| t == tool) {
            return Decision::Deny("tool denied by policy".to_string());
        }
        if self.tools.ask.iter().any(|t| t == tool) {
            return Decision::Ask;
        }
        Decision::Allow
    }

    pub fn host_allowed(&self, host: &str, port: u16) -> bool {
        self.egress.allow_hosts.iter().any(|entry| {
            if let Some((h, p)) = entry.rsplit_once(':') {
                h == host && p.parse::<u16>().ok() == Some(port)
            } else {
                entry == host
            }
        })
    }
}

/// Model calls in the trailing hour, from hourly usage buckets (O(1) rows, indexed).
/// Cost in USD of runs started in the trailing 24 hours (for the daily spend cap).
pub async fn cost_last_24h(db: &Db, now_ms: i64) -> anyhow::Result<f64> {
    let total: f64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(cost_usd), 0.0) FROM runs WHERE started_at >= ?")
            .bind(now_ms - 86_400_000)
            .fetch_one(db)
            .await?;
    Ok(total)
}

pub async fn model_calls_last_hour(db: &Db, now_ms: i64) -> anyhow::Result<i64> {
    let since_hour = (now_ms - 3_600_000).div_euclid(3_600_000);
    let count: i64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(calls), 0) FROM model_usage WHERE hour >= ?")
            .bind(since_hour)
            .fetch_one(db)
            .await?;
    Ok(count)
}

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

[egress]
allow_hosts = []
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
pub async fn model_calls_last_hour(db: &Db, now_ms: i64) -> anyhow::Result<i64> {
    let since_hour = (now_ms - 3_600_000).div_euclid(3_600_000);
    let count: i64 =
        sqlx::query_scalar("SELECT COALESCE(SUM(calls), 0) FROM model_usage WHERE hour >= ?")
            .bind(since_hour)
            .fetch_one(db)
            .await?;
    Ok(count)
}

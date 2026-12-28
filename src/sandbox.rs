//! Sandbox seam (Phase 1): agent-written code runs in an external sandbox behind this trait.
//! `HttpSandbox` speaks a minimal gateway contract (for example an OpenShell gateway adapter):
//!   POST {base}/v1/sandboxes/{sandbox_id}/exec   {"command": "...", "timeout_secs": N}
//!   -> {"stdout": "...", "stderr": "...", "exit_code": 0}
//! Swap in another driver (Firecracker/Kata/gVisor) by implementing `Sandbox`.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ExecResult {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum SandboxError {
    #[error("{0}")]
    Failed(String),
}

#[async_trait]
pub trait Sandbox: Send + Sync {
    async fn exec(
        &self,
        sandbox_id: &str,
        command: &str,
        timeout_secs: u64,
    ) -> Result<ExecResult, SandboxError>;
}

pub struct HttpSandbox {
    base: String,
    api_token: Option<String>,
    client: reqwest::Client,
}

impl HttpSandbox {
    pub fn new(base: &str, api_token: Option<String>) -> Self {
        HttpSandbox {
            base: base.trim_end_matches('/').to_string(),
            api_token,
            client: reqwest::Client::builder()
                .timeout(Duration::from_secs(130))
                .build()
                .unwrap_or_default(),
        }
    }
}

#[async_trait]
impl Sandbox for HttpSandbox {
    async fn exec(
        &self,
        sandbox_id: &str,
        command: &str,
        timeout_secs: u64,
    ) -> Result<ExecResult, SandboxError> {
        let url = format!("{}/v1/sandboxes/{}/exec", self.base, sandbox_id);
        let mut req = self.client.post(&url).json(&serde_json::json!({
            "command": command,
            "timeout_secs": timeout_secs
        }));
        if let Some(tok) = &self.api_token {
            req = req.bearer_auth(tok);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| SandboxError::Failed(format!("sandbox gateway unreachable: {e}")))?;
        if !resp.status().is_success() {
            return Err(SandboxError::Failed(format!(
                "sandbox gateway returned HTTP {}",
                resp.status().as_u16()
            )));
        }
        resp.json::<ExecResult>()
            .await
            .map_err(|e| SandboxError::Failed(format!("unreadable sandbox gateway reply: {e}")))
    }
}

static GLOBAL: OnceLock<Arc<dyn Sandbox>> = OnceLock::new();

pub fn init(sb: Arc<dyn Sandbox>) {
    let _ = GLOBAL.set(sb);
}

pub fn is_configured() -> bool {
    GLOBAL.get().is_some()
}

pub fn global() -> Option<&'static Arc<dyn Sandbox>> {
    GLOBAL.get()
}

/// Deterministic sandbox id for a session (one sandbox per conversation thread).
pub fn sandbox_id_for(session_id: &str) -> String {
    let safe: String = session_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-')
        .take(32)
        .collect();
    format!(
        "keeper-{}",
        if safe.is_empty() {
            "default".to_string()
        } else {
            safe
        }
    )
}

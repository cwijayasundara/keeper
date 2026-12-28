//! Sandbox seam (Phase 1): agent-written code runs in an external sandbox behind this trait.
//! `HttpSandbox` speaks a minimal gateway contract (for example an OpenShell gateway adapter):
//!   POST {base}/v1/sandboxes/{sandbox_id}/exec   {"command": "...", "timeout_secs": N}
//!   -> {"stdout": "...", "stderr": "...", "exit_code": 0}
//! Swap in another driver (Firecracker/Kata/gVisor) by implementing `Sandbox`.
use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::time::Duration;

/// Policy handed to the sandbox gateway on create: which hosts may be reached and which may
/// receive proxy-injected credentials (names only, never secret values).
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SandboxSpec {
    pub egress_allow_hosts: Vec<String>,
    pub credential_hosts: Vec<String>,
}

pub fn spec_for(policy: &keeper_core::policy::Policy) -> SandboxSpec {
    SandboxSpec {
        egress_allow_hosts: policy.egress.allow_hosts.clone(),
        credential_hosts: keeper_core::secrets::hosts(),
    }
}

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
    /// Idempotently create / update the sandbox (and its policy) before use.
    async fn ensure(&self, _sandbox_id: &str, _spec: &SandboxSpec) -> Result<(), SandboxError> {
        Ok(())
    }

    async fn exec(
        &self,
        sandbox_id: &str,
        command: &str,
        timeout_secs: u64,
    ) -> Result<ExecResult, SandboxError>;

    /// Tear the sandbox down. Treating "already gone" as success is expected.
    async fn destroy(&self, _sandbox_id: &str) -> Result<(), SandboxError> {
        Ok(())
    }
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
    /// Gateway contract: PUT {base}/v1/sandboxes/{id}
    ///   {"name": id, "policy": {"egress_allow_hosts": [...], "credential_hosts": [...]}}
    /// Idempotent: 2xx means created/updated.
    async fn ensure(&self, sandbox_id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        let url = format!("{}/v1/sandboxes/{}", self.base, sandbox_id);
        let mut req = self.client.put(&url).json(&serde_json::json!({
            "name": sandbox_id,
            "policy": {
                "egress_allow_hosts": spec.egress_allow_hosts,
                "credential_hosts": spec.credential_hosts,
            }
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
                "sandbox gateway returned HTTP {} on ensure",
                resp.status().as_u16()
            )));
        }
        Ok(())
    }

    /// Gateway contract: DELETE {base}/v1/sandboxes/{id}; 2xx or 404 (already gone) is success.
    async fn destroy(&self, sandbox_id: &str) -> Result<(), SandboxError> {
        let url = format!("{}/v1/sandboxes/{}", self.base, sandbox_id);
        let mut req = self.client.delete(&url);
        if let Some(tok) = &self.api_token {
            req = req.bearer_auth(tok);
        }
        let resp = req
            .send()
            .await
            .map_err(|e| SandboxError::Failed(format!("sandbox gateway unreachable: {e}")))?;
        let status = resp.status().as_u16();
        if resp.status().is_success() || status == 404 {
            Ok(())
        } else {
            Err(SandboxError::Failed(format!(
                "sandbox gateway returned HTTP {status} on destroy"
            )))
        }
    }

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

/// Initialize the process-wide sandbox from CLI flags (assistant app / legacy tools).
pub fn init_from_cli(url: Option<&str>, token: Option<String>, cli: Option<std::path::PathBuf>) {
    if let Some(program) = cli {
        init(Arc::new(CliSandbox::new(program)));
    } else if let Some(url) = url {
        init(Arc::new(HttpSandbox::new(url, token)));
    }
}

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

/// Sandbox driver that shells out to a CLI shim (e.g. `scripts/openshell-shim.sh` wrapping the
/// `openshell` CLI). Subcommands:
///   <cli> ensure  <sandbox_id> <spec_json>            exit 0 = ok
///   <cli> exec    <sandbox_id> <timeout_secs> <cmd>  stdout = JSON ExecResult, exit 0
///   <cli> destroy <sandbox_id>                        exit 0 = ok
pub struct CliSandbox {
    program: PathBuf,
}

impl CliSandbox {
    pub fn new(program: impl Into<PathBuf>) -> Self {
        CliSandbox {
            program: program.into(),
        }
    }

    async fn run(&self, args: &[String]) -> Result<std::process::Output, SandboxError> {
        tokio::process::Command::new(&self.program)
            .args(args)
            .output()
            .await
            .map_err(|e| {
                SandboxError::Failed(format!(
                    "sandbox driver '{}' failed to start: {e}",
                    self.program.display()
                ))
            })
    }
}

fn snippet(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).chars().take(300).collect()
}

#[async_trait]
impl Sandbox for CliSandbox {
    async fn ensure(&self, sandbox_id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        let spec_json = serde_json::to_string(spec)
            .map_err(|e| SandboxError::Failed(format!("serialize sandbox spec: {e}")))?;
        let out = self
            .run(&["ensure".into(), sandbox_id.into(), spec_json])
            .await?;
        if out.status.success() {
            Ok(())
        } else {
            Err(SandboxError::Failed(format!(
                "sandbox ensure failed: {}",
                snippet(&out.stderr)
            )))
        }
    }

    async fn exec(
        &self,
        sandbox_id: &str,
        command: &str,
        timeout_secs: u64,
    ) -> Result<ExecResult, SandboxError> {
        let args = vec![
            "exec".to_string(),
            sandbox_id.to_string(),
            timeout_secs.to_string(),
            command.to_string(),
        ];
        let run = tokio::time::timeout(
            Duration::from_secs(timeout_secs.saturating_add(5).min(300)),
            self.run(&args),
        )
        .await
        .map_err(|_| {
            SandboxError::Failed(format!("sandbox exec timed out after {timeout_secs}s"))
        })??;
        if !run.status.success() {
            return Err(SandboxError::Failed(format!(
                "sandbox exec driver failed: {}",
                snippet(&run.stderr)
            )));
        }
        serde_json::from_slice::<ExecResult>(&run.stdout)
            .map_err(|e| SandboxError::Failed(format!("unreadable sandbox exec reply: {e}")))
    }

    async fn destroy(&self, sandbox_id: &str) -> Result<(), SandboxError> {
        let out = self.run(&["destroy".into(), sandbox_id.into()]).await?;
        if out.status.success() {
            Ok(())
        } else {
            Err(SandboxError::Failed(format!(
                "sandbox destroy failed: {}",
                snippet(&out.stderr)
            )))
        }
    }
}

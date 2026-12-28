//! Live eval suite ("golden path" checks against a running Keeper API) and trace dataset export.
//!
//! `keeper eval` runs a handful of end-to-end checks over HTTP: health, SSE, metrics, chat,
//! deferred approval + resume, deterministic goal snapshots, and the feedback loop. `keeper
//! eval-export` turns recorded runs + steps into JSONL regression cases ("golden cards") that can
//! be diffed in CI or replayed offline.
use futures_util::StreamExt;
use serde::Serialize;
use serde_json::{Value, json};
use std::time::Duration;

#[derive(Clone, Debug, Serialize)]
pub struct Check {
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

#[derive(Clone)]
pub struct EvalClient {
    base: String,
    token: Option<String>,
    client: reqwest::Client,
}

impl EvalClient {
    pub fn new(base: &str, token: Option<String>) -> EvalClient {
        EvalClient {
            base: base.trim_end_matches('/').to_string(),
            token: token.filter(|t| !t.is_empty()),
            client: reqwest::Client::new(),
        }
    }

    async fn get_text(&self, path: &str) -> Result<String, String> {
        let mut req = self.client.get(format!("{}{}", self.base, path));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let resp = req.send().await.map_err(|e| format!("GET {path}: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| format!("GET {path}: {e}"))?;
        if !status.is_success() {
            return Err(format!(
                "GET {path} -> {}: {}",
                status.as_u16(),
                text.chars().take(200).collect::<String>()
            ));
        }
        Ok(text)
    }

    async fn get_json(&self, path: &str) -> Result<Value, String> {
        let text = self.get_text(path).await?;
        serde_json::from_str(&text).map_err(|e| format!("GET {path}: bad JSON: {e}"))
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<Value, String> {
        let mut req = self
            .client
            .post(format!("{}{}", self.base, path))
            .json(&body);
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        let resp = req.send().await.map_err(|e| format!("POST {path}: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.map_err(|e| format!("POST {path}: {e}"))?;
        if !status.is_success() {
            return Err(format!(
                "POST {path} -> {}: {}",
                status.as_u16(),
                text.chars().take(200).collect::<String>()
            ));
        }
        serde_json::from_str(&text).map_err(|e| format!("POST {path}: bad JSON: {e}"))
    }
}

async fn wait_for<T, F, Fut>(secs: u64, mut f: F) -> Result<T, String>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<Option<T>, String>>,
{
    let deadline = tokio::time::Instant::now() + Duration::from_secs(secs);
    let mut last_err = String::new();
    loop {
        match f().await {
            Ok(Some(v)) => return Ok(v),
            Ok(None) => {}
            Err(e) => last_err = e,
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(if last_err.is_empty() {
                format!("timed out after {secs}s")
            } else {
                format!("timed out after {secs}s: {last_err}")
            });
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

async fn check_health(c: &EvalClient) -> Result<String, String> {
    let v = c.get_json("/api/health").await?;
    if v["ok"] == true {
        Ok(format!("ok (auth_required={})", v["auth_required"]))
    } else {
        Err(format!("health not ok: {v}"))
    }
}

async fn check_metrics(c: &EvalClient) -> Result<String, String> {
    let text = c.get_text("/metrics").await?;
    for needle in [
        "keeper_build_info",
        "keeper_http_requests_total",
        "keeper_events_pending",
    ] {
        if !text.contains(needle) {
            return Err(format!("missing metric {needle}"));
        }
    }
    Ok("prometheus exposition present".into())
}

async fn check_sse(c: &EvalClient) -> Result<String, String> {
    let mut req = c
        .client
        .get(format!("{}/api/stream", c.base))
        .timeout(Duration::from_secs(2));
    if let Some(t) = &c.token {
        req = req.bearer_auth(t);
    }
    let resp = req
        .send()
        .await
        .map_err(|e| format!("stream connect: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("stream HTTP {}", resp.status().as_u16()));
    }
    let mut stream = resp.bytes_stream();
    let first = tokio::time::timeout(Duration::from_secs(2), stream.next())
        .await
        .map_err(|_| "no SSE frame within 2s".to_string())?
        .ok_or_else(|| "stream closed before first frame".to_string())?
        .map_err(|e| format!("stream read: {e}"))?;
    let text = String::from_utf8_lossy(&first);
    if text.contains("event: resync") {
        Ok("resync frame on connect".into())
    } else {
        Err(format!("unexpected first frame: {text:?}"))
    }
}

async fn check_chat(c: &EvalClient) -> Result<String, String> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let ping = format!("eval ping {stamp}");
    c.post_json("/api/sessions/main/messages", json!({"text": ping}))
        .await?;
    let msg = wait_for(6, || {
        let ping = ping.clone();
        async move {
            let d = c.get_json("/api/sessions/main").await?;
            Ok(d["messages"]
                .as_array()
                .and_then(|arr| {
                    arr.iter().rev().find(|m| {
                        m["role"] == "assistant"
                            && m["content"]
                                .as_str()
                                .map(|s| s.contains("Noted:") && s.contains(&ping))
                                .unwrap_or(false)
                    })
                })
                .cloned())
        }
    })
    .await?;
    let reply: String = msg["content"]
        .as_str()
        .unwrap_or("")
        .chars()
        .take(40)
        .collect();
    Ok(format!("assistant replied: {reply}"))
}

async fn check_approval_resume(c: &EvalClient) -> Result<String, String> {
    c.post_json(
        "/api/sessions/main/messages",
        json!({"text": "Please remind me about the pricing draft"}),
    )
    .await?;
    let appr = wait_for(6, || async {
        let list = c.get_json("/api/approvals?status=pending").await?;
        Ok(list.as_array().and_then(|a| {
            a.iter()
                .find(|x| x["session_id"] == "main" && x["tool"] == "send_reminder")
                .cloned()
        }))
    })
    .await?;
    let id = appr["id"]
        .as_str()
        .ok_or("approval missing id")?
        .to_string();
    let before = c
        .get_json("/api/reminders?limit=500")
        .await?
        .as_array()
        .map(|a| a.len())
        .unwrap_or(0);
    c.post_json(
        &format!("/api/approvals/{id}"),
        json!({"decision": "approved"}),
    )
    .await?;
    let after = wait_for(6, move || async move {
        let list = c.get_json("/api/reminders?limit=500").await?;
        let n = list.as_array().map(|a| a.len()).unwrap_or(0);
        Ok((n > before).then_some(n))
    })
    .await?;
    Ok(format!(
        "approval {id} approved and resumed; reminders {before} -> {after}"
    ))
}

async fn check_goal_snapshot(c: &EvalClient) -> Result<String, String> {
    let list = c.get_json("/api/goals").await?;
    let goals = list["goals"].as_array().ok_or("goals list missing")?;
    let g = goals
        .iter()
        .find(|g| g["status"] == "active")
        .ok_or("no active goal to snapshot")?;
    let id = g["id"].as_str().ok_or("goal missing id")?.to_string();
    let metric = g["metric_key"].as_str().unwrap_or("").to_string();
    // A model-invented value must be ignored: the snapshot is computed from the database.
    let out = c
        .post_json(
            &format!("/api/goals/{id}/snapshot"),
            json!({"value": 999999.0, "evidence": "model-invented", "note": "eval check"}),
        )
        .await?;
    let value = out["value"].as_f64().ok_or("snapshot missing value")?;
    if value == 999999.0 {
        return Err("model-supplied value was accepted".into());
    }
    let snap_val = out["snapshot"]["value"].as_f64();
    if snap_val != Some(value) {
        return Err(format!("snapshot value {snap_val:?} != computed {value}"));
    }
    let evidence = out["snapshot"]["evidence"].as_str().unwrap_or("");
    if !evidence.contains("database") {
        return Err(format!("evidence not DB-sourced: {evidence}"));
    }
    Ok(format!(
        "goal {metric} snapshot {value} computed from database (posted 999999 ignored)"
    ))
}

async fn check_feedback_loop(c: &EvalClient) -> Result<String, String> {
    let item = wait_for(6, || async {
        let list = c.get_json("/api/outbox?status=delivered&limit=50").await?;
        Ok(list
            .as_array()
            .and_then(|a| a.iter().find(|o| o["feedback"].is_null()).cloned()))
    })
    .await?;
    let id = item["id"].as_i64().ok_or("outbox item missing id")?;
    c.post_json(
        &format!("/api/outbox/{id}/feedback"),
        json!({"signal": "acted"}),
    )
    .await?;
    let summary = c.get_json("/api/evals/summary").await?;
    let acted = summary["feedback"]["acted"].as_i64().unwrap_or(0);
    let ratio = summary["feedback"]["acted_on_ratio"]
        .as_f64()
        .unwrap_or(0.0);
    if acted < 1 {
        return Err(format!("expected feedback.acted >= 1, got {acted}"));
    }
    if ratio <= 0.0 {
        return Err(format!("expected acted_on_ratio > 0, got {ratio}"));
    }
    let runs = summary["runs"]["total"].as_i64().unwrap_or(0);
    if runs < 1 {
        return Err("summary runs.total missing".into());
    }
    Ok(format!(
        "outbox #{id} acted; acted={acted} ratio={ratio:.2} runs={runs}"
    ))
}

/// Run all checks against a live server. Each check is independent; a failure is recorded and the
/// next check still runs.
pub async fn run_evals(base: &str, token: Option<String>) -> Vec<Check> {
    let c = EvalClient::new(base, token);
    let mut checks = Vec::new();
    async fn add<F, Fut>(checks: &mut Vec<Check>, name: &str, f: F)
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = Result<String, String>>,
    {
        match f().await {
            Ok(detail) => checks.push(Check {
                name: name.into(),
                passed: true,
                detail,
            }),
            Err(detail) => checks.push(Check {
                name: name.into(),
                passed: false,
                detail,
            }),
        }
    }
    add(&mut checks, "health", || check_health(&c)).await;
    add(&mut checks, "metrics", || check_metrics(&c)).await;
    add(&mut checks, "sse_stream", || check_sse(&c)).await;
    add(&mut checks, "chat_reply", || check_chat(&c)).await;
    add(&mut checks, "approval_resume", || check_approval_resume(&c)).await;
    add(&mut checks, "goal_snapshot_deterministic", || {
        check_goal_snapshot(&c)
    })
    .await;
    add(&mut checks, "feedback_loop", || check_feedback_loop(&c)).await;
    checks
}

/// Export recorded runs + steps as JSONL-ready regression cases.
pub async fn export_dataset(
    base: &str,
    token: Option<String>,
    limit: i64,
) -> anyhow::Result<Vec<Value>> {
    let c = EvalClient::new(base, token);
    let runs = c
        .get_json(&format!("/api/runs?limit={}", limit.max(1)))
        .await
        .map_err(anyhow::Error::msg)?;
    let mut cases = Vec::new();
    for run in runs.as_array().cloned().unwrap_or_default() {
        let rid = run["id"].as_str().unwrap_or_default().to_string();
        if rid.is_empty() {
            continue;
        }
        let detail = c
            .get_json(&format!("/api/runs/{rid}"))
            .await
            .map_err(anyhow::Error::msg)?;
        let steps = detail["steps"].as_array().cloned().unwrap_or_default();
        let tool_steps: Vec<Value> = steps
            .iter()
            .filter(|s| s["kind"] == "tool")
            .map(|s| {
                json!({
                    "name": s["name"],
                    "input": s["input"],
                    "outcome": s["outcome"],
                    "output": s["output"],
                })
            })
            .collect();
        let denied: Vec<&Value> = tool_steps
            .iter()
            .filter(|s| s["outcome"] == "denied")
            .map(|s| &s["name"])
            .collect();
        let tool_names: Vec<Value> = tool_steps.iter().map(|s| s["name"].clone()).collect();
        let deferred = tool_steps
            .iter()
            .filter(|s| s["outcome"] == "deferred")
            .count();
        let steps_slim: Vec<Value> = steps
            .iter()
            .map(|s| {
                json!({
                    "seq": s["seq"], "kind": s["kind"], "name": s["name"],
                    "input": s["input"], "output": s["output"], "outcome": s["outcome"],
                    "duration_ms": s["duration_ms"],
                })
            })
            .collect();
        cases.push(json!({
            "case_version": 1,
            "run_id": rid,
            "session_id": detail["run"]["session_id"],
            "trigger": detail["run"]["trigger"],
            "input": {"messages": [], "trigger": detail["run"]["trigger"]},
            "steps": steps_slim,
            "expected": {
                "status": detail["run"]["status"],
                "outcome": detail["run"]["outcome"],
                "no_error": detail["run"]["error"].is_null(),
                "tools_used": tool_names,
                "deferred_tools": deferred,
                "denied_tools": denied,
                "model_calls": detail["run"]["model_calls"],
            },
            "usage": {
                "input_tokens": detail["run"]["input_tokens"],
                "output_tokens": detail["run"]["output_tokens"],
                "cost_usd": detail["run"]["cost_usd"],
            },
        }));
    }
    Ok(cases)
}

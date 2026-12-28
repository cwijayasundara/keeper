//! Live eval suite ("golden path" checks against a running Keeper API) and trace dataset export.
//!
//! `keeper eval` runs end-to-end checks over HTTP for the news watcher: health, metrics, SSE,
//! settings round-trip, source CRUD, digest generation + HTML output, and the items API.
//! `keeper eval-export` turns recorded runs + steps into JSONL regression cases ("golden cards").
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

    async fn request(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<(u16, String, String), String> {
        let mut req = self
            .client
            .request(method, format!("{}{}", self.base, path));
        if let Some(t) = &self.token {
            req = req.bearer_auth(t);
        }
        if let Some(b) = &body {
            req = req.json(b);
        }
        let resp = req.send().await.map_err(|e| format!("{path}: {e}"))?;
        let status = resp.status().as_u16();
        let ctype = resp
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();
        let text = resp.text().await.map_err(|e| format!("{path}: {e}"))?;
        Ok((status, text, ctype))
    }

    async fn get_raw(&self, path: &str) -> Result<(String, String), String> {
        let (status, text, ctype) = self.request(reqwest::Method::GET, path, None).await?;
        if !(200..300).contains(&status) {
            return Err(format!(
                "GET {path} -> {status}: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
        Ok((text, ctype))
    }

    async fn get_text(&self, path: &str) -> Result<String, String> {
        Ok(self.get_raw(path).await?.0)
    }

    async fn get_json(&self, path: &str) -> Result<Value, String> {
        let text = self.get_text(path).await?;
        serde_json::from_str(&text).map_err(|e| format!("GET {path}: bad JSON: {e}"))
    }

    async fn send_json(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Value,
    ) -> Result<Value, String> {
        let (status, text, _) = self.request(method, path, Some(body)).await?;
        if !(200..300).contains(&status) {
            return Err(format!(
                "{path} -> {status}: {}",
                text.chars().take(200).collect::<String>()
            ));
        }
        serde_json::from_str(&text).map_err(|e| format!("{path}: bad JSON: {e}"))
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<Value, String> {
        self.send_json(reqwest::Method::POST, path, body).await
    }

    async fn put_json(&self, path: &str, body: Value) -> Result<Value, String> {
        self.send_json(reqwest::Method::PUT, path, body).await
    }

    async fn status(
        &self,
        method: reqwest::Method,
        path: &str,
        body: Option<Value>,
    ) -> Result<u16, String> {
        Ok(self.request(method, path, body).await?.0)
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

async fn check_settings(c: &EvalClient) -> Result<String, String> {
    let def = c.get_json("/api/news/settings").await?;
    if def["digest_time"] != "08:00" || def["tz_offset_minutes"] != 0 || def["top_n"] != 8 {
        return Err(format!(
            "unexpected default settings (expected 08:00 / 0 / 8): {def}"
        ));
    }
    let changed = json!({
        "digest_time": "07:30",
        "tz_offset_minutes": 0,
        "top_n": 5,
        "interests": "eval probe"
    });
    let saved = c.put_json("/api/news/settings", changed.clone()).await?;
    if saved != changed {
        return Err(format!("PUT settings reply mismatch: {saved}"));
    }
    let got = c.get_json("/api/news/settings").await?;
    if got != changed {
        return Err(format!("settings not persisted: {got}"));
    }
    let _ = c.put_json("/api/news/settings", def.clone()).await?;
    let restored = c.get_json("/api/news/settings").await?;
    if restored != def {
        return Err(format!("settings not restored: {restored}"));
    }
    Ok("GET defaults (08:00 GMT, top 8), PUT, persist and restore verified".into())
}

async fn check_sources(c: &EvalClient) -> Result<String, String> {
    let bad = c
        .status(
            reqwest::Method::POST,
            "/api/sources",
            Some(json!({"name": "Bad", "url": "not a url"})),
        )
        .await?;
    if bad != 400 {
        return Err(format!("invalid url accepted: HTTP {bad}"));
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let url = format!("https://example.com/eval-{stamp}/feed.xml");
    let created = c
        .post_json(
            "/api/sources",
            json!({"name": "Eval source", "url": url, "category": "Eval"}),
        )
        .await?;
    let id = created["id"]
        .as_str()
        .ok_or("source missing id")?
        .to_string();
    let listed = c.get_json("/api/sources").await?;
    let present = listed["sources"]
        .as_array()
        .map(|a| a.iter().any(|s| s["id"] == id.as_str()))
        .unwrap_or(false);
    if !present {
        return Err("created source not listed".into());
    }
    let updated = c
        .put_json(
            &format!("/api/sources/{id}"),
            json!({"category": "Eval Updated"}),
        )
        .await?;
    if updated["category"] != "Eval Updated" {
        return Err(format!("update failed: {updated}"));
    }
    let deleted = c
        .send_json(
            reqwest::Method::DELETE,
            &format!("/api/sources/{id}"),
            json!({}),
        )
        .await?;
    if deleted["deleted"] != true {
        return Err(format!("delete failed: {deleted}"));
    }
    let after = c
        .status(reqwest::Method::GET, &format!("/api/sources/{id}"), None)
        .await?;
    if after != 404 {
        return Err(format!("deleted source still reachable: HTTP {after}"));
    }
    Ok("invalid url rejected (400); create/list/update/delete verified".into())
}

async fn check_digest(c: &EvalClient) -> Result<String, String> {
    let run = c.post_json("/api/news/digest/run", json!({})).await?;
    let date = run["digest_date"]
        .as_str()
        .ok_or("digest run reply missing digest_date")?
        .to_string();
    if run["regenerated"] != true {
        return Err(format!("unexpected digest run reply: {run}"));
    }
    let generated = run["generated_by"].as_str().unwrap_or("");
    if generated != "model" && generated != "fallback" {
        return Err(format!("unexpected generated_by: {generated}"));
    }
    let latest = c.get_json("/api/digests/latest").await?;
    if latest["digest"]["digest_date"] != date.as_str() {
        return Err(format!("latest digest mismatch: {latest}"));
    }
    let (html, ctype) = c.get_raw(&format!("/api/digests/{date}/html")).await?;
    if !ctype.starts_with("text/html") {
        return Err(format!("digest html content-type: {ctype}"));
    }
    if !html.starts_with("<!doctype html>") || !html.contains("Keeper Daily") {
        return Err(format!(
            "unexpected digest html head: {}",
            html.chars().take(80).collect::<String>()
        ));
    }
    Ok(format!(
        "digest {date} generated_by={generated}, standalone HTML {} bytes ({ctype})",
        html.len()
    ))
}

async fn check_items(c: &EvalClient) -> Result<String, String> {
    let items = c.get_json("/api/news/items?limit=5").await?;
    if !items["items"].is_array() || items["unread_total"].as_i64().is_none() {
        return Err(format!("unexpected items shape: {items}"));
    }
    let count = items["items"].as_array().map(|a| a.len()).unwrap_or(0);
    let total = items["unread_total"].as_i64().unwrap_or(-1);
    Ok(format!("{count} recent item(s), unread_total={total}"))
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
    add(&mut checks, "settings_roundtrip", || check_settings(&c)).await;
    add(&mut checks, "sources_crud", || check_sources(&c)).await;
    add(&mut checks, "digest_html", || check_digest(&c)).await;
    add(&mut checks, "items_read_api", || check_items(&c)).await;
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

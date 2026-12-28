//! Live eval checks contributed by the news app (run after core checks by `keeper eval`).
use keeper_core::evals::{Check, EvalClient};
use serde_json::json;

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

/// News eval checks: settings round-trip, source CRUD, digest HTML output, items API shape.
pub async fn checks(c: &EvalClient) -> Vec<Check> {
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
    add(&mut checks, "settings_roundtrip", || check_settings(c)).await;
    add(&mut checks, "sources_crud", || check_sources(c)).await;
    add(&mut checks, "digest_html", || check_digest(c)).await;
    add(&mut checks, "items_read_api", || check_items(c)).await;
    checks
}

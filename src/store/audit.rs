use crate::db::Db;
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct AuditEntry {
    pub id: i64,
    pub at: i64,
    pub actor: String,
    pub action: String,
    pub target: String,
    pub detail: Option<String>,
    pub request_id: Option<String>,
}

pub async fn record(
    db: &Db,
    actor: &str,
    action: &str,
    target: &str,
    detail: Value,
    request_id: Option<&str>,
    now: i64,
) -> anyhow::Result<i64> {
    let _w = crate::db::write_guard().await;
    let res = sqlx::query(
        "INSERT INTO audit_log(at, actor, action, target, detail, request_id) VALUES(?,?,?,?,?,?)",
    )
    .bind(now)
    .bind(actor)
    .bind(action)
    .bind(target)
    .bind(detail.to_string())
    .bind(request_id)
    .execute(db)
    .await?;
    Ok(res.last_insert_rowid())
}

pub async fn list(db: &Db, limit: i64) -> anyhow::Result<Vec<AuditEntry>> {
    let rows = sqlx::query_as::<_, AuditEntry>(
        "SELECT id, at, actor, action, target, detail, request_id FROM audit_log ORDER BY id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

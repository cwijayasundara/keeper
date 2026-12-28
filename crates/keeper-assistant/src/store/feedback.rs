use keeper_core::db::Db;
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Feedback {
    pub id: i64,
    pub at: i64,
    pub actor: Option<String>,
    pub kind: String,
    pub target: Option<String>,
    pub detail: Option<String>,
}

/// Record a learning signal (edited memory, message feedback, approval decision, ...).
pub async fn record(
    db: &Db,
    actor: Option<&str>,
    kind: &str,
    target: Option<&str>,
    detail: Value,
    now: i64,
) -> anyhow::Result<i64> {
    let _w = keeper_core::db::write_guard().await;
    let res =
        sqlx::query("INSERT INTO feedback(at, actor, kind, target, detail) VALUES(?,?,?,?,?)")
            .bind(now)
            .bind(actor)
            .bind(kind)
            .bind(target)
            .bind(detail.to_string())
            .execute(db)
            .await?;
    Ok(res.last_insert_rowid())
}

pub async fn list_since(db: &Db, since: i64, limit: i64) -> anyhow::Result<Vec<Feedback>> {
    let rows = sqlx::query_as::<_, Feedback>(
        "SELECT id, at, actor, kind, target, detail FROM feedback WHERE at > ? ORDER BY id DESC LIMIT ?",
    )
    .bind(since)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

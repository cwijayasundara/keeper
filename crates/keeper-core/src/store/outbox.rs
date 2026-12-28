use crate::db::Db;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct OutboxItem {
    pub id: i64,
    pub run_id: Option<String>,
    pub session_id: String,
    pub body: String,
    pub status: String,
    pub created_at: i64,
    pub delivered_at: Option<i64>,
    pub feedback: Option<String>,
    pub feedback_at: Option<i64>,
    pub feedback_by: Option<String>,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub next_attempt_at: Option<i64>,
}

pub async fn push(
    db: &Db,
    run_id: Option<&str>,
    session_id: &str,
    body: &str,
    now: i64,
) -> anyhow::Result<i64> {
    let _w = crate::db::write_guard().await;
    let res = sqlx::query(
        "INSERT INTO outbox(run_id, session_id, body, status, created_at) VALUES(?,?,?,'pending',?)",
    )
    .bind(run_id)
    .bind(session_id)
    .bind(body)
    .bind(now)
    .execute(db)
    .await?;
    Ok(res.last_insert_rowid())
}

/// Pending messages whose retry backoff has elapsed.
pub async fn pending_due(db: &Db, now: i64, limit: i64) -> anyhow::Result<Vec<OutboxItem>> {
    let rows = sqlx::query_as::<_, OutboxItem>(
        "SELECT id, run_id, session_id, body, status, created_at, delivered_at, feedback, feedback_at, feedback_by, attempts, last_error, next_attempt_at FROM outbox WHERE status='pending' AND (next_attempt_at IS NULL OR next_attempt_at <= ?) ORDER BY id ASC LIMIT ?",
    )
    .bind(now)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn pending(db: &Db, limit: i64) -> anyhow::Result<Vec<OutboxItem>> {
    let rows = sqlx::query_as::<_, OutboxItem>(
        "SELECT id, run_id, session_id, body, status, created_at, delivered_at, feedback, feedback_at, feedback_by, attempts, last_error, next_attempt_at FROM outbox WHERE status='pending' AND (next_attempt_at IS NULL OR next_attempt_at <= ?) ORDER BY id ASC LIMIT ?",
    )
    .bind(i64::MAX)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn mark_delivered(db: &Db, id: i64, now: i64) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    sqlx::query(
        "UPDATE outbox SET status='delivered', delivered_at=? WHERE id=? AND status='pending'",
    )
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn list(db: &Db, limit: i64) -> anyhow::Result<Vec<OutboxItem>> {
    let rows = sqlx::query_as::<_, OutboxItem>(
        "SELECT id, run_id, session_id, body, status, created_at, delivered_at, feedback, feedback_at, feedback_by, attempts, last_error, next_attempt_at FROM outbox ORDER BY id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn list_by_status(db: &Db, status: &str, limit: i64) -> anyhow::Result<Vec<OutboxItem>> {
    let rows = sqlx::query_as::<_, OutboxItem>(
        "SELECT id, run_id, session_id, body, status, created_at, delivered_at, feedback, feedback_at, feedback_by, attempts, last_error, next_attempt_at FROM outbox WHERE status=? ORDER BY id DESC LIMIT ?",
    )
    .bind(status)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn get(db: &Db, id: i64) -> anyhow::Result<Option<OutboxItem>> {
    let row = sqlx::query_as::<_, OutboxItem>(
        "SELECT id, run_id, session_id, body, status, created_at, delivered_at, feedback, feedback_at, feedback_by, attempts, last_error, next_attempt_at FROM outbox WHERE id=?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(row)
}

/// Record the user's signal ("acted" | "dismissed") on a delivered message.
pub async fn set_feedback(
    db: &Db,
    id: i64,
    signal: &str,
    actor: &str,
    now: i64,
) -> anyhow::Result<bool> {
    let _w = crate::db::write_guard().await;
    let res = sqlx::query(
        "UPDATE outbox SET feedback=?, feedback_at=?, feedback_by=? WHERE id=? AND status='delivered'",
    )
    .bind(signal)
    .bind(now)
    .bind(actor)
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

/// Record a failed delivery attempt. Returns true when the message is now dead-lettered (`failed`).
pub async fn record_failure(
    db: &Db,
    id: i64,
    error: &str,
    next_attempt_at: Option<i64>,
    now: i64,
) -> anyhow::Result<bool> {
    let _w = crate::db::write_guard().await;
    let expired = next_attempt_at.is_none();
    sqlx::query(
        "UPDATE outbox SET attempts = attempts + 1, last_error = ?,
                status = CASE WHEN ? THEN 'failed' ELSE status END,
                next_attempt_at = ?
         WHERE id = ? AND status = 'pending'",
    )
    .bind(error.chars().take(500).collect::<String>())
    .bind(expired)
    .bind(next_attempt_at)
    .bind(id)
    .execute(db)
    .await?;
    let _ = now;
    Ok(expired)
}

/// Requeue a dead-lettered message for another delivery round.
pub async fn requeue_failed(db: &Db, id: i64) -> anyhow::Result<bool> {
    let _w = crate::db::write_guard().await;
    let res = sqlx::query(
        "UPDATE outbox SET status='pending', attempts=0, last_error=NULL, next_attempt_at=NULL
         WHERE id=? AND status='failed'",
    )
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

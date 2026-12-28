use crate::db::Db;
use crate::model::{ChatMessage, ToolCall};
use serde::{Deserialize, Serialize};
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Session {
    pub id: String,
    pub title: String,
    pub created_at: i64,
    pub last_active_at: i64,
    pub summary: Option<String>,
    pub pending_tool: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PendingTool {
    pub calls: Vec<ToolCall>,
    pub deferred_index: usize,
    pub approval_id: String,
}

impl PendingTool {
    pub fn load(session: &Session) -> anyhow::Result<Option<PendingTool>> {
        match &session.pending_tool {
            None => Ok(None),
            Some(json) => {
                Ok(Some(serde_json::from_str(json).map_err(|e| {
                    anyhow::anyhow!("invalid pending_tool: {e}")
                })?))
            }
        }
    }
}

pub async fn create(db: &Db, title: &str, now: i64) -> anyhow::Result<Session> {
    let id = uuid::Uuid::new_v4().to_string();
    create_with_id(db, &id, title, now).await
}

pub async fn create_with_id(db: &Db, id: &str, title: &str, now: i64) -> anyhow::Result<Session> {
    let _w = crate::db::write_guard().await;
    sqlx::query("INSERT INTO sessions(id, title, created_at, last_active_at) VALUES(?,?,?,?)")
        .bind(id)
        .bind(title)
        .bind(now)
        .bind(now)
        .execute(db)
        .await?;
    Ok(Session {
        id: id.to_string(),
        title: title.to_string(),
        created_at: now,
        last_active_at: now,
        summary: None,
        pending_tool: None,
    })
}

pub async fn get(db: &Db, id: &str) -> anyhow::Result<Option<Session>> {
    let s = sqlx::query_as::<_, Session>(
        "SELECT id, title, created_at, last_active_at, summary, pending_tool FROM sessions WHERE id=?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(s)
}

pub async fn list(db: &Db) -> anyhow::Result<Vec<Session>> {
    let rows = sqlx::query_as::<_, Session>(
        "SELECT id, title, created_at, last_active_at, summary, pending_tool FROM sessions ORDER BY last_active_at DESC, id ASC",
    )
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn touch(db: &Db, id: &str, now: i64) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    sqlx::query("UPDATE sessions SET last_active_at=? WHERE id=?")
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_summary(db: &Db, id: &str, summary: Option<&str>) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    sqlx::query("UPDATE sessions SET summary=? WHERE id=?")
        .bind(summary)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn set_pending_tool(
    db: &Db,
    id: &str,
    pending: Option<&PendingTool>,
) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    let json = match pending {
        Some(p) => Some(serde_json::to_string(p)?),
        None => None,
    };
    sqlx::query("UPDATE sessions SET pending_tool=? WHERE id=?")
        .bind(json)
        .bind(id)
        .execute(db)
        .await?;
    Ok(())
}

pub async fn append_message(
    db: &Db,
    session_id: &str,
    run_id: Option<&str>,
    msg: &ChatMessage,
    now: i64,
) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    let role = serde_json::to_value(msg.role)?;
    let role = role.as_str().unwrap_or("user").to_string();
    let content = serde_json::to_string(msg)?;
    sqlx::query(
        "INSERT INTO messages(session_id, run_id, role, content, created_at) VALUES(?,?,?,?,?)",
    )
    .bind(session_id)
    .bind(run_id)
    .bind(role)
    .bind(content)
    .bind(now)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn history(db: &Db, session_id: &str, limit: i64) -> anyhow::Result<Vec<ChatMessage>> {
    let rows: Vec<String> = sqlx::query_scalar(
        "SELECT content FROM messages WHERE session_id=? ORDER BY id DESC LIMIT ?",
    )
    .bind(session_id)
    .bind(limit)
    .fetch_all(db)
    .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows.into_iter().rev() {
        out.push(serde_json::from_str::<ChatMessage>(&r)?);
    }
    Ok(out)
}

pub async fn all_messages(db: &Db, session_id: &str) -> anyhow::Result<Vec<ChatMessage>> {
    let rows: Vec<String> =
        sqlx::query_scalar("SELECT content FROM messages WHERE session_id=? ORDER BY id ASC")
            .bind(session_id)
            .fetch_all(db)
            .await?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(serde_json::from_str::<ChatMessage>(&r)?);
    }
    Ok(out)
}

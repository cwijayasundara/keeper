use crate::db::Db;
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize)]
pub struct Approval {
    pub id: String,
    pub session_id: String,
    pub run_id: String,
    pub tool: String,
    pub args: Value,
    pub status: String,
    pub decided_at: Option<i64>,
    pub decided_by: Option<String>,
    pub created_at: i64,
}

#[derive(FromRow)]
struct ApprovalRow {
    id: String,
    session_id: String,
    run_id: String,
    tool: String,
    args: String,
    status: String,
    decided_at: Option<i64>,
    decided_by: Option<String>,
    created_at: i64,
}

impl ApprovalRow {
    fn into_approval(self) -> anyhow::Result<Approval> {
        let args: Value = serde_json::from_str(&self.args).unwrap_or(Value::Null);
        Ok(Approval {
            id: self.id,
            session_id: self.session_id,
            run_id: self.run_id,
            tool: self.tool,
            args,
            status: self.status,
            decided_at: self.decided_at,
            decided_by: self.decided_by,
            created_at: self.created_at,
        })
    }
}

const COLS: &str = "id, session_id, run_id, tool, args, status, decided_at, decided_by, created_at";

pub async fn create(
    db: &Db,
    session_id: &str,
    run_id: &str,
    tool: &str,
    args: &Value,
    now: i64,
) -> anyhow::Result<Approval> {
    let _w = crate::db::write_guard().await;
    let id = uuid::Uuid::new_v4().to_string();
    let args_json = serde_json::to_string(args)?;
    sqlx::query(
        "INSERT INTO approvals(id, session_id, run_id, tool, args, status, created_at) VALUES(?,?,?,?,?,'pending',?)",
    )
    .bind(&id)
    .bind(session_id)
    .bind(run_id)
    .bind(tool)
    .bind(&args_json)
    .bind(now)
    .execute(db)
    .await?;
    Ok(Approval {
        id,
        session_id: session_id.to_string(),
        run_id: run_id.to_string(),
        tool: tool.to_string(),
        args: args.clone(),
        status: "pending".into(),
        decided_at: None,
        decided_by: None,
        created_at: now,
    })
}

pub async fn get(db: &Db, id: &str) -> anyhow::Result<Option<Approval>> {
    let row = sqlx::query_as::<_, ApprovalRow>(
        "SELECT id, session_id, run_id, tool, args, status, decided_at, decided_by, created_at FROM approvals WHERE id=?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        Some(r) => Some(r.into_approval()?),
        None => None,
    })
}

pub async fn pending(db: &Db) -> anyhow::Result<Vec<Approval>> {
    let rows = sqlx::query_as::<_, ApprovalRow>(
        "SELECT id, session_id, run_id, tool, args, status, decided_at, decided_by, created_at FROM approvals WHERE status='pending' ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(db)
    .await?;
    rows.into_iter().map(ApprovalRow::into_approval).collect()
}

pub async fn list_all(db: &Db, limit: i64) -> anyhow::Result<Vec<Approval>> {
    let rows = sqlx::query_as::<_, ApprovalRow>(
        "SELECT id, session_id, run_id, tool, args, status, decided_at, decided_by, created_at FROM approvals ORDER BY created_at DESC, id DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(db)
    .await?;
    rows.into_iter().map(ApprovalRow::into_approval).collect()
}

pub async fn pending_for_session(db: &Db, session_id: &str) -> anyhow::Result<Option<Approval>> {
    let row = sqlx::query_as::<_, ApprovalRow>(
        "SELECT id, session_id, run_id, tool, args, status, decided_at, decided_by, created_at FROM approvals WHERE session_id=? AND status='pending' ORDER BY created_at ASC, id ASC LIMIT 1",
    )
    .bind(session_id)
    .fetch_optional(db)
    .await?;
    Ok(match row {
        Some(r) => Some(r.into_approval()?),
        None => None,
    })
}

pub async fn decide(db: &Db, id: &str, decision: &str, now: i64) -> anyhow::Result<Approval> {
    decide_by(db, id, decision, None, now).await
}

/// Decide an approval, recording who made the decision (actor identity for the audit trail).
pub async fn decide_by(
    db: &Db,
    id: &str,
    decision: &str,
    decided_by: Option<&str>,
    now: i64,
) -> anyhow::Result<Approval> {
    let _w = crate::db::write_guard().await;
    if decision != "approved" && decision != "denied" {
        anyhow::bail!("invalid decision: {decision}");
    }
    let res = sqlx::query(
        "UPDATE approvals SET status=?, decided_at=?, decided_by=? WHERE id=? AND status='pending'",
    )
    .bind(decision)
    .bind(now)
    .bind(decided_by)
    .bind(id)
    .execute(db)
    .await?;
    if res.rows_affected() == 0 {
        anyhow::bail!("approval {id} is not pending");
    }
    get(db, id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("approval {id} vanished after decision"))
}

#[allow(dead_code)]
fn _cols() -> &'static str {
    COLS
}

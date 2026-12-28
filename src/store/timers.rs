use crate::db::Db;
use anyhow::Context;
use chrono::{DateTime, Utc};
use croner::Cron;
use sqlx::FromRow;
use std::str::FromStr;

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct Timer {
    pub id: String,
    pub kind: String,
    pub action: String,
    pub prompt: String,
    pub session_id: Option<String>,
    pub fire_at: i64,
    pub cron: Option<String>,
    pub status: String,
    pub seeded: bool,
    pub created_by_run: Option<String>,
    pub created_at: i64,
    pub last_fired_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct NewTimer {
    pub kind: String,
    pub action: String,
    pub prompt: String,
    pub session_id: Option<String>,
    pub fire_at: i64,
    pub cron: Option<String>,
    pub seeded: bool,
    pub created_by_run: Option<String>,
}

pub async fn create(db: &Db, t: NewTimer, now: i64) -> anyhow::Result<Timer> {
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO timers(id, kind, action, prompt, session_id, fire_at, cron, status, seeded, created_by_run, created_at)
         VALUES(?,?,?,?,?,?,?,'active',?,?,?)",
    )
    .bind(&id)
    .bind(&t.kind)
    .bind(&t.action)
    .bind(&t.prompt)
    .bind(&t.session_id)
    .bind(t.fire_at)
    .bind(&t.cron)
    .bind(t.seeded)
    .bind(&t.created_by_run)
    .bind(now)
    .execute(db)
    .await?;
    Ok(Timer {
        id,
        kind: t.kind,
        action: t.action,
        prompt: t.prompt,
        session_id: t.session_id,
        fire_at: t.fire_at,
        cron: t.cron,
        status: "active".into(),
        seeded: t.seeded,
        created_by_run: t.created_by_run,
        created_at: now,
        last_fired_at: None,
    })
}

const TIMER_COLS: &str = "id, kind, action, prompt, session_id, fire_at, cron, status, seeded, created_by_run, created_at, last_fired_at";

pub async fn list(db: &Db) -> anyhow::Result<Vec<Timer>> {
    let rows = sqlx::query_as::<_, Timer>(concat!(
        "SELECT id, kind, action, prompt, session_id, fire_at, cron, status, seeded, created_by_run, created_at, last_fired_at FROM timers ORDER BY created_at ASC, id ASC"
    ))
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn cancel(db: &Db, id: &str) -> anyhow::Result<bool> {
    let res = sqlx::query("UPDATE timers SET status='cancelled' WHERE id=? AND status='active'")
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn due(db: &Db, now: i64) -> anyhow::Result<Vec<Timer>> {
    let rows = sqlx::query_as::<_, Timer>(
        "SELECT id, kind, action, prompt, session_id, fire_at, cron, status, seeded, created_by_run, created_at, last_fired_at
         FROM timers WHERE status='active' AND fire_at <= ? ORDER BY fire_at ASC, id ASC",
    )
    .bind(now)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn mark_fired(db: &Db, t: &Timer, now: i64) -> anyhow::Result<()> {
    match t.kind.as_str() {
        "followup" => {
            sqlx::query("UPDATE timers SET status='done', last_fired_at=? WHERE id=?")
                .bind(now)
                .bind(&t.id)
                .execute(db)
                .await?;
        }
        "schedule" => {
            let cron = t
                .cron
                .as_deref()
                .context("schedule timer is missing its cron expression")?;
            let next = next_cron_after(cron, DateTime::from_timestamp_millis(now).context("bad now")?)?;
            sqlx::query("UPDATE timers SET fire_at=?, last_fired_at=? WHERE id=?")
                .bind(next.timestamp_millis())
                .bind(now)
                .bind(&t.id)
                .execute(db)
                .await?;
        }
        other => anyhow::bail!("unknown timer kind: {other}"),
    }
    Ok(())
}

/// Next occurrence of `expr` strictly after `after`.
pub fn next_cron_after(expr: &str, after: DateTime<Utc>) -> anyhow::Result<DateTime<Utc>> {
    let cron = Cron::from_str(expr).with_context(|| format!("invalid cron expression: {expr}"))?;
    let next = cron
        .find_next_occurrence(&after, false)
        .with_context(|| format!("no next occurrence for cron: {expr}"))?;
    Ok(next)
}

#[allow(dead_code)]
fn _unused_cols() -> &'static str {
    TIMER_COLS
}

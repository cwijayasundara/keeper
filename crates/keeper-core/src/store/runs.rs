use crate::db::Db;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Run {
    pub id: String,
    pub session_id: String,
    pub trigger: String,
    pub status: String,
    pub outcome: Option<String>,
    pub started_at: i64,
    pub ended_at: Option<i64>,
    pub model_calls: i64,
    pub steps_count: i64,
    pub error: Option<String>,
    pub input_tokens: i64,
    pub output_tokens: i64,
    pub cost_usd: f64,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Step {
    pub id: i64,
    pub run_id: String,
    pub seq: i64,
    pub kind: String,
    pub name: String,
    pub input: Option<String>,
    pub output: Option<String>,
    pub outcome: Option<String>,
    pub duration_ms: i64,
    pub created_at: i64,
}

#[derive(Clone, Debug)]
pub struct NewStep {
    pub kind: String,
    pub name: String,
    pub input: Option<String>,
    pub output: Option<String>,
    pub outcome: Option<String>,
    pub duration_ms: i64,
}

pub async fn create(db: &Db, session_id: &str, trigger: &str, now: i64) -> anyhow::Result<Run> {
    let _w = crate::db::write_guard().await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO runs(id, session_id, trigger, status, started_at) VALUES(?,?,?,'running',?)",
    )
    .bind(&id)
    .bind(session_id)
    .bind(trigger)
    .bind(now)
    .execute(db)
    .await?;
    Ok(Run {
        id,
        session_id: session_id.to_string(),
        trigger: trigger.to_string(),
        status: "running".into(),
        outcome: None,
        started_at: now,
        ended_at: None,
        model_calls: 0,
        steps_count: 0,
        error: None,
        input_tokens: 0,
        output_tokens: 0,
        cost_usd: 0.0,
    })
}

pub async fn get(db: &Db, id: &str) -> anyhow::Result<Option<Run>> {
    let r = sqlx::query_as::<_, Run>(
        "SELECT id, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, error, input_tokens, output_tokens, cost_usd FROM runs WHERE id=?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(r)
}

pub async fn list(db: &Db, limit: i64) -> anyhow::Result<Vec<Run>> {
    let rows = sqlx::query_as::<_, Run>(
        // Newest first by insertion order: O(limit) with the rowid index even when many runs
        // share the same simulated timestamp (no full-table sort).
        "SELECT id, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, error, input_tokens, output_tokens, cost_usd FROM runs ORDER BY rowid DESC LIMIT ?",
    )
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn append_step(db: &Db, run_id: &str, step: NewStep, now: i64) -> anyhow::Result<Step> {
    let _w = crate::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let seq: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(seq) + 1, 0) FROM steps WHERE run_id=?")
        .bind(run_id)
        .fetch_one(&mut *tx)
        .await?;
    let res = sqlx::query(
        "INSERT INTO steps(run_id, seq, kind, name, input, output, outcome, duration_ms, created_at)
         VALUES(?,?,?,?,?,?,?,?,?)",
    )
    .bind(run_id)
    .bind(seq)
    .bind(&step.kind)
    .bind(&step.name)
    .bind(&step.input)
    .bind(&step.output)
    .bind(&step.outcome)
    .bind(step.duration_ms)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    if step.kind == "model" {
        // O(1) hourly usage bucket for the budget guard (no COUNT over the steps table).
        let hour = now.div_euclid(3_600_000);
        sqlx::query(
            "INSERT INTO model_usage(hour, calls) VALUES(?, 1)
             ON CONFLICT(hour) DO UPDATE SET calls = calls + 1",
        )
        .bind(hour)
        .execute(&mut *tx)
        .await?;
    }
    tx.commit().await?;
    Ok(Step {
        id: res.last_insert_rowid(),
        run_id: run_id.to_string(),
        seq,
        kind: step.kind,
        name: step.name,
        input: step.input,
        output: step.output,
        outcome: step.outcome,
        duration_ms: step.duration_ms,
        created_at: now,
    })
}

pub async fn steps(db: &Db, run_id: &str) -> anyhow::Result<Vec<Step>> {
    let rows = sqlx::query_as::<_, Step>(
        "SELECT id, run_id, seq, kind, name, input, output, outcome, duration_ms, created_at FROM steps WHERE run_id=? ORDER BY seq ASC",
    )
    .bind(run_id)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn finish(
    db: &Db,
    id: &str,
    status: &str,
    outcome: Option<&str>,
    error: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    let steps_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=?")
        .bind(id)
        .fetch_one(db)
        .await?;
    let model_calls: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=? AND kind='model'")
            .bind(id)
            .fetch_one(db)
            .await?;
    sqlx::query(
        "UPDATE runs SET status=?, outcome=?, error=?, ended_at=?, steps_count=?, model_calls=? WHERE id=?",
    )
    .bind(status)
    .bind(outcome)
    .bind(error)
    .bind(now)
    .bind(steps_count)
    .bind(model_calls)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

pub async fn model_step_count(db: &Db, run_id: &str) -> anyhow::Result<i64> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=? AND kind='model'")
        .bind(run_id)
        .fetch_one(db)
        .await?;
    Ok(n)
}

pub async fn interrupted(db: &Db) -> anyhow::Result<Vec<Run>> {
    let rows = sqlx::query_as::<_, Run>(
        "SELECT id, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, error, input_tokens, output_tokens, cost_usd FROM runs WHERE status='running'",
    )
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn running_for_session(db: &Db, session_id: &str) -> anyhow::Result<Option<Run>> {
    let r = sqlx::query_as::<_, Run>(
        "SELECT id, session_id, trigger, status, outcome, started_at, ended_at, model_calls, steps_count, error, input_tokens, output_tokens, cost_usd FROM runs WHERE session_id=? AND status='running' LIMIT 1",
    )
    .bind(session_id)
    .fetch_optional(db)
    .await?;
    Ok(r)
}

/// Finish a run with explicit token/cost usage (used by the digest job, which calls the provider
/// directly rather than through the agent loop).
#[allow(clippy::too_many_arguments)]
pub async fn finish_usage(
    db: &Db,
    id: &str,
    status: &str,
    outcome: Option<&str>,
    error: Option<&str>,
    input_tokens: i64,
    output_tokens: i64,
    cost_usd: f64,
    now: i64,
) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    let steps_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=?")
        .bind(id)
        .fetch_one(db)
        .await?;
    let model_calls: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM steps WHERE run_id=? AND kind='model'")
            .bind(id)
            .fetch_one(db)
            .await?;
    sqlx::query(
        "UPDATE runs SET status=?, outcome=?, error=?, ended_at=?, steps_count=?, model_calls=?, input_tokens=?, output_tokens=?, cost_usd=? WHERE id=?",
    )
    .bind(status)
    .bind(outcome)
    .bind(error)
    .bind(now)
    .bind(steps_count)
    .bind(model_calls)
    .bind(input_tokens)
    .bind(output_tokens)
    .bind(cost_usd)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

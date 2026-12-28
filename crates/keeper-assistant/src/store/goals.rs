use keeper_core::db::Db;
use serde::Serialize;
use serde_json::Value;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Goal {
    pub id: String,
    pub title: String,
    pub description: Option<String>,
    pub metric_key: String,
    pub target: f64,
    pub comparison: String,
    pub horizon: Option<String>,
    pub status: String,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct GoalSnapshot {
    pub id: i64,
    pub goal_id: String,
    pub value: f64,
    pub evidence: Option<String>,
    pub taken_at: i64,
    pub run_id: Option<String>,
    pub note: Option<String>,
}

pub struct NewGoal {
    pub title: String,
    pub description: Option<String>,
    pub metric_key: String,
    pub target: f64,
    pub comparison: String,
    pub horizon: Option<String>,
}

pub async fn create(db: &Db, g: NewGoal, now: i64) -> anyhow::Result<Goal> {
    let _w = keeper_core::db::write_guard().await;
    let id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO goals(id, title, description, metric_key, target, comparison, horizon, status, created_at, updated_at)
         VALUES(?,?,?,?,?,?,?,'active',?,?)",
    )
    .bind(&id)
    .bind(&g.title)
    .bind(&g.description)
    .bind(&g.metric_key)
    .bind(g.target)
    .bind(&g.comparison)
    .bind(&g.horizon)
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    Ok(Goal {
        id,
        title: g.title,
        description: g.description,
        metric_key: g.metric_key,
        target: g.target,
        comparison: g.comparison,
        horizon: g.horizon,
        status: "active".into(),
        created_at: now,
        updated_at: now,
    })
}

pub async fn list(db: &Db) -> anyhow::Result<Vec<Goal>> {
    let rows = sqlx::query_as::<_, Goal>(
        "SELECT id, title, description, metric_key, target, comparison, horizon, status, created_at, updated_at FROM goals ORDER BY created_at ASC, id ASC",
    )
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn get(db: &Db, id: &str) -> anyhow::Result<Option<Goal>> {
    let row = sqlx::query_as::<_, Goal>(
        "SELECT id, title, description, metric_key, target, comparison, horizon, status, created_at, updated_at FROM goals WHERE id=?",
    )
    .bind(id)
    .fetch_optional(db)
    .await?;
    Ok(row)
}

pub async fn update_status(db: &Db, id: &str, status: &str, now: i64) -> anyhow::Result<bool> {
    let _w = keeper_core::db::write_guard().await;
    let res = sqlx::query("UPDATE goals SET status=?, updated_at=? WHERE id=?")
        .bind(status)
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
    Ok(res.rows_affected() > 0)
}

pub async fn add_snapshot(
    db: &Db,
    goal_id: &str,
    value: f64,
    evidence: Value,
    run_id: Option<&str>,
    note: Option<&str>,
    now: i64,
) -> anyhow::Result<GoalSnapshot> {
    let _w = keeper_core::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let res = sqlx::query(
        "INSERT INTO goal_snapshots(goal_id, value, evidence, taken_at, run_id, note) VALUES(?,?,?,?,?,?)",
    )
    .bind(goal_id)
    .bind(value)
    .bind(evidence.to_string())
    .bind(now)
    .bind(run_id)
    .bind(note)
    .execute(&mut *tx)
    .await?;
    sqlx::query("UPDATE goals SET updated_at=? WHERE id=?")
        .bind(now)
        .bind(goal_id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(GoalSnapshot {
        id: res.last_insert_rowid(),
        goal_id: goal_id.to_string(),
        value,
        evidence: Some(evidence.to_string()),
        taken_at: now,
        run_id: run_id.map(|s| s.to_string()),
        note: note.map(|s| s.to_string()),
    })
}

pub async fn latest_snapshot(db: &Db, goal_id: &str) -> anyhow::Result<Option<GoalSnapshot>> {
    let row = sqlx::query_as::<_, GoalSnapshot>(
        "SELECT id, goal_id, value, evidence, taken_at, run_id, note FROM goal_snapshots WHERE goal_id=? ORDER BY id DESC LIMIT 1",
    )
    .bind(goal_id)
    .fetch_optional(db)
    .await?;
    Ok(row)
}

pub async fn snapshots(db: &Db, goal_id: &str, limit: i64) -> anyhow::Result<Vec<GoalSnapshot>> {
    let rows = sqlx::query_as::<_, GoalSnapshot>(
        "SELECT id, goal_id, value, evidence, taken_at, run_id, note FROM goal_snapshots WHERE goal_id=? ORDER BY id DESC LIMIT ?",
    )
    .bind(goal_id)
    .bind(limit)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

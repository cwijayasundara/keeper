use keeper_core::db::Db;

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct SentReminder {
    pub id: i64,
    pub commitment: String,
    pub note: String,
    pub sent_at: i64,
}

pub async fn record(db: &Db, commitment: &str, note: &str, now: i64) -> anyhow::Result<i64> {
    let _w = keeper_core::db::write_guard().await;
    let res = sqlx::query("INSERT INTO sent_reminders(commitment, note, sent_at) VALUES(?,?,?)")
        .bind(commitment)
        .bind(note)
        .bind(now)
        .execute(db)
        .await?;
    Ok(res.last_insert_rowid())
}

pub async fn list(db: &Db, limit: u32) -> anyhow::Result<Vec<SentReminder>> {
    let rows = sqlx::query_as::<_, SentReminder>(
        "SELECT id, commitment, note, sent_at FROM sent_reminders ORDER BY id DESC LIMIT ?",
    )
    .bind(limit as i64)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

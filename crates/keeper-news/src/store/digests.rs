//! Daily briefs (HTML + Markdown) keyed by local date.
use keeper_core::db::Db;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Digest {
    pub id: String,
    pub digest_date: String,
    pub window_start: i64,
    pub window_end: i64,
    pub headline: String,
    pub markdown: String,
    pub html: String,
    pub generated_by: String,
    pub fallback_reason: Option<String>,
    pub content_hash: String,
    pub item_count: i64,
    pub model: Option<String>,
    pub run_id: Option<String>,
    pub outbox_id: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug)]
pub struct NewDigest {
    pub digest_date: String,
    pub window_start: i64,
    pub window_end: i64,
    pub headline: String,
    pub markdown: String,
    pub html: String,
    pub generated_by: String,
    pub fallback_reason: Option<String>,
    pub content_hash: String,
    pub item_count: i64,
    pub model: Option<String>,
    pub run_id: Option<String>,
}

const COLS: &str = "id, digest_date, window_start, window_end, headline, markdown, html, generated_by, fallback_reason, content_hash, item_count, model, run_id, outbox_id, created_at, updated_at";

pub async fn get_by_date(db: &Db, date: &str) -> anyhow::Result<Option<Digest>> {
    let sql = format!("SELECT {COLS} FROM digests WHERE digest_date=?");
    let row = sqlx::query_as::<_, Digest>(sqlx::AssertSqlSafe(sql))
        .bind(date)
        .fetch_optional(db)
        .await?;
    Ok(row)
}

pub async fn latest(db: &Db) -> anyhow::Result<Option<Digest>> {
    let sql = format!("SELECT {COLS} FROM digests ORDER BY digest_date DESC LIMIT 1");
    let row = sqlx::query_as::<_, Digest>(sqlx::AssertSqlSafe(sql))
        .fetch_optional(db)
        .await?;
    Ok(row)
}

pub async fn list(db: &Db, limit: i64) -> anyhow::Result<Vec<Digest>> {
    let sql = format!("SELECT {COLS} FROM digests ORDER BY digest_date DESC LIMIT ?");
    let rows = sqlx::query_as::<_, Digest>(sqlx::AssertSqlSafe(sql))
        .bind(limit.clamp(1, 365))
        .fetch_all(db)
        .await?;
    Ok(rows)
}

pub async fn exists_date(db: &Db, date: &str) -> anyhow::Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM digests WHERE digest_date=?")
        .bind(date)
        .fetch_one(db)
        .await?;
    Ok(n > 0)
}

/// Insert or update the single digest row for `digest_date`. Updates preserve `id`,
/// `created_at` and `outbox_id`. Returns the stored row and whether it was inserted.
pub async fn upsert(db: &Db, d: NewDigest, now: i64) -> anyhow::Result<(Digest, bool)> {
    let _w = keeper_core::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let existing: Option<(String, Option<i64>)> =
        sqlx::query_as("SELECT id, outbox_id FROM digests WHERE digest_date=?")
            .bind(&d.digest_date)
            .fetch_optional(&mut *tx)
            .await?;
    let inserted = existing.is_none();
    let _id = match existing {
        Some((id, _)) => {
            sqlx::query(
                "UPDATE digests SET window_start=?, window_end=?, headline=?, markdown=?, html=?,
                    generated_by=?, fallback_reason=?, content_hash=?, item_count=?, model=?, run_id=?,
                    updated_at=? WHERE digest_date=?",
            )
            .bind(d.window_start)
            .bind(d.window_end)
            .bind(&d.headline)
            .bind(&d.markdown)
            .bind(&d.html)
            .bind(&d.generated_by)
            .bind(&d.fallback_reason)
            .bind(&d.content_hash)
            .bind(d.item_count)
            .bind(&d.model)
            .bind(&d.run_id)
            .bind(now)
            .bind(&d.digest_date)
            .execute(&mut *tx)
            .await?;
            id
        }
        None => {
            let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
            sqlx::query(
                "INSERT INTO digests(id, digest_date, window_start, window_end, headline, markdown, html,
                    generated_by, fallback_reason, content_hash, item_count, model, run_id, created_at, updated_at)
                 VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)",
            )
            .bind(&id)
            .bind(&d.digest_date)
            .bind(d.window_start)
            .bind(d.window_end)
            .bind(&d.headline)
            .bind(&d.markdown)
            .bind(&d.html)
            .bind(&d.generated_by)
            .bind(&d.fallback_reason)
            .bind(&d.content_hash)
            .bind(d.item_count)
            .bind(&d.model)
            .bind(&d.run_id)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            id
        }
    };
    tx.commit().await?;
    let row = get_by_date(db, &d.digest_date)
        .await?
        .ok_or_else(|| anyhow::anyhow!("digest row missing after upsert"))?;
    Ok((row, inserted))
}

pub async fn set_outbox(db: &Db, date: &str, outbox_id: i64) -> anyhow::Result<()> {
    let _w = keeper_core::db::write_guard().await;
    sqlx::query("UPDATE digests SET outbox_id=? WHERE digest_date=?")
        .bind(outbox_id)
        .bind(date)
        .execute(db)
        .await?;
    Ok(())
}

/// Replace the list of items included in a digest, with optional rank (1..top_n or NULL).
pub async fn set_items(
    db: &Db,
    digest_id: &str,
    items: &[(i64, Option<i64>)],
) -> anyhow::Result<()> {
    let _w = keeper_core::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query("DELETE FROM digest_items WHERE digest_id=?")
        .bind(digest_id)
        .execute(&mut *tx)
        .await?;
    for (item_id, rank) in items {
        sqlx::query("INSERT OR REPLACE INTO digest_items(digest_id, item_id, rank) VALUES(?,?,?)")
            .bind(digest_id)
            .bind(item_id)
            .bind(rank)
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;
    Ok(())
}

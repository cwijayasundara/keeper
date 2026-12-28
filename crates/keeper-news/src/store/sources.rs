//! Monitored website sources (news watcher).
use keeper_core::db::Db;
use serde::Serialize;
use sqlx::FromRow;

pub const KINDS: [&str; 7] = ["auto", "rss", "atom", "html", "x", "bluesky", "hn"];

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct Source {
    pub id: String,
    pub name: String,
    pub url: String,
    pub feed_url: Option<String>,
    pub kind: String,
    pub category: Option<String>,
    pub enabled: i64,
    pub fetch_interval_minutes: i64,
    pub max_items: i64,
    pub item_selector: Option<String>,
    pub include_pattern: Option<String>,
    pub last_polled_at: Option<i64>,
    pub last_status: String,
    pub last_error: Option<String>,
    pub last_new_count: i64,
    pub seeded: i64,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default)]
pub struct NewSource {
    pub name: String,
    pub url: String,
    pub kind: Option<String>,
    pub category: Option<String>,
    pub fetch_interval_minutes: Option<i64>,
    pub max_items: Option<i64>,
    pub item_selector: Option<String>,
    pub include_pattern: Option<String>,
    pub enabled: Option<bool>,
    pub seeded: bool,
}

const COLS: &str = "id, name, url, feed_url, kind, category, enabled, fetch_interval_minutes, max_items, item_selector, include_pattern, last_polled_at, last_status, last_error, last_new_count, seeded, created_at, updated_at";

fn clean_opt(v: &Option<String>) -> Option<String> {
    v.as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub async fn create(db: &Db, s: NewSource, now: i64) -> anyhow::Result<Source> {
    let _w = keeper_core::db::write_guard().await;
    let id = uuid::Uuid::new_v4().simple().to_string()[..12].to_string();
    let kind = s.kind.as_deref().unwrap_or("auto").to_string();
    sqlx::query(
        "INSERT INTO sources(id, name, url, kind, category, enabled, fetch_interval_minutes, max_items, item_selector, include_pattern, last_status, seeded, created_at, updated_at)
         VALUES(?,?,?,?,?,?,?,?,?,?,'never',?,?,?)",
    )
    .bind(&id)
    .bind(s.name.trim())
    .bind(s.url.trim())
    .bind(&kind)
    .bind(clean_opt(&s.category))
    .bind(if s.enabled.unwrap_or(true) { 1 } else { 0 })
    .bind(s.fetch_interval_minutes.unwrap_or(60).clamp(5, 1440))
    .bind(s.max_items.unwrap_or(25).clamp(1, 100))
    .bind(clean_opt(&s.item_selector))
    .bind(clean_opt(&s.include_pattern))
    .bind(if s.seeded { 1 } else { 0 })
    .bind(now)
    .bind(now)
    .execute(db)
    .await?;
    get(db, &id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("source row missing after insert"))
}

pub async fn get(db: &Db, id: &str) -> anyhow::Result<Option<Source>> {
    let sql = format!("SELECT {COLS} FROM sources WHERE id=?");
    let row = sqlx::query_as::<_, Source>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(row)
}

pub async fn get_by_url(db: &Db, url: &str) -> anyhow::Result<Option<Source>> {
    let sql = format!("SELECT {COLS} FROM sources WHERE url=?");
    let row = sqlx::query_as::<_, Source>(sqlx::AssertSqlSafe(sql))
        .bind(url)
        .fetch_optional(db)
        .await?;
    Ok(row)
}

pub async fn list(db: &Db) -> anyhow::Result<Vec<Source>> {
    let sql = format!("SELECT {COLS} FROM sources ORDER BY created_at ASC, rowid ASC");
    let rows = sqlx::query_as::<_, Source>(sqlx::AssertSqlSafe(sql))
        .fetch_all(db)
        .await?;
    Ok(rows)
}

pub async fn update(db: &Db, id: &str, s: &NewSource, now: i64) -> anyhow::Result<Option<Source>> {
    let _w = keeper_core::db::write_guard().await;
    let kind = s.kind.as_deref().unwrap_or("auto").to_string();
    let res = sqlx::query(
        "UPDATE sources SET name=?, url=?, kind=?, category=?, enabled=?, fetch_interval_minutes=?, max_items=?, item_selector=?, include_pattern=?, updated_at=? WHERE id=?",
    )
    .bind(s.name.trim())
    .bind(s.url.trim())
    .bind(&kind)
    .bind(clean_opt(&s.category))
    .bind(if s.enabled.unwrap_or(true) { 1 } else { 0 })
    .bind(s.fetch_interval_minutes.unwrap_or(60).clamp(5, 1440))
    .bind(s.max_items.unwrap_or(25).clamp(1, 100))
    .bind(clean_opt(&s.item_selector))
    .bind(clean_opt(&s.include_pattern))
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    get(db, id).await
}

/// Delete a source and (cascade) its items and any digest_items rows pointing at those items.
pub async fn delete(db: &Db, id: &str) -> anyhow::Result<bool> {
    let _w = keeper_core::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    sqlx::query(
        "DELETE FROM digest_items WHERE item_id IN (SELECT id FROM news_items WHERE source_id=?)",
    )
    .bind(id)
    .execute(&mut *tx)
    .await?;
    sqlx::query("DELETE FROM news_items WHERE source_id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    let res = sqlx::query("DELETE FROM sources WHERE id=?")
        .bind(id)
        .execute(&mut *tx)
        .await?;
    tx.commit().await?;
    Ok(res.rows_affected() > 0)
}

/// Enabled sources whose poll interval has elapsed (never-polled first).
pub async fn due(db: &Db, now: i64, limit: i64) -> anyhow::Result<Vec<Source>> {
    let sql = format!(
        "SELECT {COLS} FROM sources WHERE enabled=1 AND (last_polled_at IS NULL OR last_polled_at <= ? - fetch_interval_minutes * 60000) ORDER BY COALESCE(last_polled_at, 0) ASC, rowid ASC LIMIT ?"
    );
    let rows = sqlx::query_as::<_, Source>(sqlx::AssertSqlSafe(sql))
        .bind(now)
        .bind(limit.max(1))
        .fetch_all(db)
        .await?;
    Ok(rows)
}

#[allow(clippy::too_many_arguments)]
pub async fn mark_polled(
    db: &Db,
    id: &str,
    status: &str,
    error: Option<&str>,
    new_count: i64,
    feed_url: Option<&str>,
    kind: Option<&str>,
    now: i64,
) -> anyhow::Result<()> {
    let _w = keeper_core::db::write_guard().await;
    sqlx::query(
        "UPDATE sources SET last_polled_at=?, last_status=?, last_error=?, last_new_count=?,
            feed_url=COALESCE(?, feed_url), kind=COALESCE(?, kind), updated_at=? WHERE id=?",
    )
    .bind(now)
    .bind(status)
    .bind(error.map(|e| e.chars().take(500).collect::<String>()))
    .bind(new_count)
    .bind(feed_url)
    .bind(kind)
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(())
}

/// Enable or pause a source (used by config migrations). Pausing clears any stale poll error
/// so a paused source does not keep showing as failing.
pub async fn set_enabled(db: &Db, id: &str, enabled: bool, now: i64) -> anyhow::Result<()> {
    let _w = keeper_core::db::write_guard().await;
    if enabled {
        sqlx::query("UPDATE sources SET enabled=1, updated_at=? WHERE id=?")
            .bind(now)
            .bind(id)
            .execute(db)
            .await?;
    } else {
        sqlx::query(
            "UPDATE sources SET enabled=0, last_error=NULL,
                last_status=CASE WHEN last_status='error' THEN 'never' ELSE last_status END,
                updated_at=? WHERE id=?",
        )
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
    }
    Ok(())
}

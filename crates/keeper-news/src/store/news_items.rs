//! Extracted news items (deduped by canonical URL).
use keeper_core::db::Db;
use serde::Serialize;
use sqlx::FromRow;

#[derive(Clone, Debug, Serialize, FromRow)]
pub struct NewsItem {
    pub id: i64,
    pub source_id: String,
    pub url: String,
    pub title: String,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<i64>,
    pub first_seen_at: i64,
    pub read_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct NewNewsItem {
    pub source_id: String,
    pub url: String,
    pub title: String,
    pub summary: Option<String>,
    pub author: Option<String>,
    pub published_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ItemFilter {
    pub source_id: Option<String>,
    /// Only items from sources with this kind (e.g. "x").
    pub source_kind: Option<String>,
    /// Exclude items from sources with this kind (e.g. "x").
    pub exclude_source_kind: Option<String>,
    pub q: Option<String>,
    pub unread_only: bool,
    pub since: Option<i64>,
    pub before_id: Option<i64>,
    pub limit: i64,
}

impl Default for ItemFilter {
    fn default() -> Self {
        ItemFilter {
            source_id: None,
            source_kind: None,
            exclude_source_kind: None,
            q: None,
            unread_only: false,
            since: None,
            before_id: None,
            limit: 50,
        }
    }
}

const COLS: &str =
    "id, source_id, url, title, summary, author, published_at, first_seen_at, read_at";

pub async fn get(db: &Db, id: i64) -> anyhow::Result<Option<NewsItem>> {
    let sql = format!("SELECT {COLS} FROM news_items WHERE id=?");
    let row = sqlx::query_as::<_, NewsItem>(sqlx::AssertSqlSafe(sql))
        .bind(id)
        .fetch_optional(db)
        .await?;
    Ok(row)
}

/// Insert items, silently skipping URLs already present (global canonical-URL dedupe).
/// Returns only the rows that were newly inserted, in input order.
pub async fn insert_ignore(
    db: &Db,
    items: &[NewNewsItem],
    now: i64,
) -> anyhow::Result<Vec<NewsItem>> {
    if items.is_empty() {
        return Ok(Vec::new());
    }
    let _w = keeper_core::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let mut inserted = Vec::new();
    for it in items {
        let res = sqlx::query(
            "INSERT OR IGNORE INTO news_items(source_id, url, title, summary, author, published_at, first_seen_at)
             VALUES(?,?,?,?,?,?,?)",
        )
        .bind(&it.source_id)
        .bind(&it.url)
        .bind(&it.title)
        .bind(&it.summary)
        .bind(&it.author)
        .bind(it.published_at)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        if res.rows_affected() > 0 {
            inserted.push(res.last_insert_rowid());
        }
    }
    tx.commit().await?;
    let mut rows = Vec::with_capacity(inserted.len());
    for id in inserted {
        if let Some(row) = get(db, id).await? {
            rows.push(row);
        }
    }
    Ok(rows)
}

fn like_needle(raw: &str) -> String {
    format!(
        "%{}%",
        raw.trim()
            .replace('\\', "\\\\")
            .replace('%', "\\%")
            .replace('_', "\\_")
    )
}

fn kind_list(v: &Option<String>) -> Vec<String> {
    v.as_deref()
        .unwrap_or("")
        .split(',')
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect()
}

fn placeholders(n: usize) -> String {
    vec!["?"; n].join(",")
}

fn push_scope_filters(sql: &mut String, f: &ItemFilter) {
    if f.source_id.is_some() {
        sql.push_str(" AND source_id=?");
    }
    let inc = kind_list(&f.source_kind);
    if !inc.is_empty() {
        sql.push_str(&format!(
            " AND source_id IN (SELECT id FROM sources WHERE kind IN ({}))",
            placeholders(inc.len())
        ));
    }
    let exc = kind_list(&f.exclude_source_kind);
    if !exc.is_empty() {
        sql.push_str(&format!(
            " AND source_id NOT IN (SELECT id FROM sources WHERE kind IN ({}))",
            placeholders(exc.len())
        ));
    }
    if f.q.as_ref().map(|q| !q.trim().is_empty()).unwrap_or(false) {
        sql.push_str(" AND (title LIKE ? ESCAPE '\\' OR COALESCE(summary,'') LIKE ? ESCAPE '\\')");
    }
    if f.since.is_some() {
        sql.push_str(" AND first_seen_at >= ?");
    }
}

pub async fn list(db: &Db, f: &ItemFilter) -> anyhow::Result<Vec<NewsItem>> {
    let mut sql = format!("SELECT {COLS} FROM news_items WHERE 1=1");
    push_scope_filters(&mut sql, f);
    if f.unread_only {
        sql.push_str(" AND read_at IS NULL");
    }
    if f.before_id.is_some() {
        sql.push_str(" AND id < ?");
    }
    sql.push_str(" ORDER BY COALESCE(published_at, first_seen_at) DESC, id DESC LIMIT ?");
    let mut q = sqlx::query_as::<_, NewsItem>(sqlx::AssertSqlSafe(sql));
    if let Some(s) = &f.source_id {
        q = q.bind(s);
    }
    for k in kind_list(&f.source_kind) {
        q = q.bind(k);
    }
    for k in kind_list(&f.exclude_source_kind) {
        q = q.bind(k);
    }
    if let Some(raw) = f.q.as_ref().filter(|q| !q.trim().is_empty()) {
        let needle = like_needle(raw);
        q = q.bind(needle.clone()).bind(needle);
    }
    if let Some(s) = f.since {
        q = q.bind(s);
    }
    if let Some(b) = f.before_id {
        q = q.bind(b);
    }
    q = q.bind(f.limit.clamp(1, 500));
    let rows = q.fetch_all(db).await?;
    Ok(rows)
}

/// Count unread items matching the filter's scope (source/source_kind/exclude/q/since).
pub async fn unread_count_filtered(db: &Db, f: &ItemFilter) -> anyhow::Result<i64> {
    let mut sql = String::from("SELECT COUNT(*) FROM news_items WHERE read_at IS NULL");
    push_scope_filters(&mut sql, f);
    let mut q = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(sql));
    if let Some(s) = &f.source_id {
        q = q.bind(s);
    }
    for k in kind_list(&f.source_kind) {
        q = q.bind(k);
    }
    for k in kind_list(&f.exclude_source_kind) {
        q = q.bind(k);
    }
    if let Some(raw) = f.q.as_ref().filter(|q| !q.trim().is_empty()) {
        let needle = like_needle(raw);
        q = q.bind(needle.clone()).bind(needle);
    }
    if let Some(s) = f.since {
        q = q.bind(s);
    }
    Ok(q.fetch_one(db).await?)
}

/// Mark one item read (`read_at=now`) or unread (`read_at=NULL`).
pub async fn set_read(db: &Db, id: i64, read: bool, now: i64) -> anyhow::Result<Option<NewsItem>> {
    let _w = keeper_core::db::write_guard().await;
    let res = sqlx::query("UPDATE news_items SET read_at=? WHERE id=?")
        .bind(if read { Some(now) } else { None })
        .bind(id)
        .execute(db)
        .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    get(db, id).await
}

pub async fn mark_all_read(
    db: &Db,
    source_id: Option<&str>,
    source_kind: Option<&str>,
    exclude_source_kind: Option<&str>,
    now: i64,
) -> anyhow::Result<u64> {
    let _w = keeper_core::db::write_guard().await;
    let mut sql = String::from("UPDATE news_items SET read_at=? WHERE read_at IS NULL");
    if source_id.is_some() {
        sql.push_str(" AND source_id=?");
    }
    let inc: Vec<String> = source_kind
        .unwrap_or("")
        .split(',')
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    if !inc.is_empty() {
        sql.push_str(&format!(
            " AND source_id IN (SELECT id FROM sources WHERE kind IN ({}))",
            placeholders(inc.len())
        ));
    }
    let exc: Vec<String> = exclude_source_kind
        .unwrap_or("")
        .split(',')
        .map(|k| k.trim().to_ascii_lowercase())
        .filter(|k| !k.is_empty())
        .collect();
    if !exc.is_empty() {
        sql.push_str(&format!(
            " AND source_id NOT IN (SELECT id FROM sources WHERE kind IN ({}))",
            placeholders(exc.len())
        ));
    }
    let mut q = sqlx::query(sqlx::AssertSqlSafe(sql)).bind(now);
    if let Some(s) = source_id {
        q = q.bind(s);
    }
    for k in inc {
        q = q.bind(k);
    }
    for k in exc {
        q = q.bind(k);
    }
    let res = q.execute(db).await?;
    Ok(res.rows_affected())
}

pub async fn unread_count(db: &Db) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM news_items WHERE read_at IS NULL")
            .fetch_one(db)
            .await?,
    )
}

pub async fn unread_for_source(db: &Db, source_id: &str) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM news_items WHERE read_at IS NULL AND source_id=?")
            .bind(source_id)
            .fetch_one(db)
            .await?,
    )
}

pub async fn count_for_source(db: &Db, source_id: &str) -> anyhow::Result<i64> {
    Ok(
        sqlx::query_scalar("SELECT COUNT(*) FROM news_items WHERE source_id=?")
            .bind(source_id)
            .fetch_one(db)
            .await?,
    )
}

/// Items new in a digest window: first seen in the window, or published in the window.
pub async fn list_between(
    db: &Db,
    start_ms: i64,
    end_ms: i64,
    limit: i64,
) -> anyhow::Result<Vec<NewsItem>> {
    let sql = format!(
        "SELECT {COLS} FROM news_items WHERE (first_seen_at >= ? AND first_seen_at <= ?) OR (published_at IS NOT NULL AND published_at >= ? AND published_at <= ?) ORDER BY COALESCE(published_at, first_seen_at) DESC, id DESC LIMIT ?"
    );
    let rows = sqlx::query_as::<_, NewsItem>(sqlx::AssertSqlSafe(sql))
        .bind(start_ms)
        .bind(end_ms)
        .bind(start_ms)
        .bind(end_ms)
        .bind(limit.max(1))
        .fetch_all(db)
        .await?;
    Ok(rows)
}

pub const NEWS_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS sources(
  id TEXT PRIMARY KEY, name TEXT NOT NULL, url TEXT NOT NULL UNIQUE, feed_url TEXT,
  kind TEXT NOT NULL DEFAULT 'auto', category TEXT, enabled INTEGER NOT NULL DEFAULT 1,
  fetch_interval_minutes INTEGER NOT NULL DEFAULT 60, max_items INTEGER NOT NULL DEFAULT 25,
  item_selector TEXT, include_pattern TEXT, last_polled_at INTEGER,
  last_status TEXT NOT NULL DEFAULT 'never', last_error TEXT,
  last_new_count INTEGER NOT NULL DEFAULT 0, seeded INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS news_items(
  id INTEGER PRIMARY KEY AUTOINCREMENT, source_id TEXT NOT NULL, url TEXT NOT NULL UNIQUE,
  title TEXT NOT NULL, summary TEXT, author TEXT, published_at INTEGER,
  first_seen_at INTEGER NOT NULL, read_at INTEGER);
CREATE TABLE IF NOT EXISTS digests(
  id TEXT PRIMARY KEY, digest_date TEXT NOT NULL UNIQUE, window_start INTEGER NOT NULL,
  window_end INTEGER NOT NULL, headline TEXT NOT NULL, markdown TEXT NOT NULL, html TEXT NOT NULL,
  generated_by TEXT NOT NULL, fallback_reason TEXT, content_hash TEXT NOT NULL,
  item_count INTEGER NOT NULL DEFAULT 0, model TEXT, run_id TEXT, outbox_id INTEGER,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS digest_items(
  digest_id TEXT NOT NULL, item_id INTEGER NOT NULL, rank INTEGER,
  PRIMARY KEY(digest_id, item_id));
CREATE INDEX IF NOT EXISTS idx_news_items_source_seen ON news_items(source_id, first_seen_at DESC);
CREATE INDEX IF NOT EXISTS idx_news_items_seen ON news_items(first_seen_at DESC);
"#;

/// Create/upgrade the news app tables (idempotent).
pub async fn migrate_news(db: &keeper_core::db::Db) -> anyhow::Result<()> {
    sqlx::raw_sql(NEWS_DDL).execute(db).await?;
    Ok(())
}

use anyhow::Context;
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tokio::sync::{Mutex, MutexGuard};

pub type Db = SqlitePool;

/// One process-wide FIFO write lock: writers queue in tokio instead of sleeping in SQLite's busy
/// handler (which burns latency in 1..100 ms steps), and no pooled thread blocks on a SQLite lock.
/// WAL lets readers proceed concurrently on the rest of the pool.
static WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Acquire the serialized write slot. Hold it only around write statements / a transaction.
pub async fn write_guard() -> MutexGuard<'static, ()> {
    WRITE_LOCK.get_or_init(|| Mutex::new(())).lock().await
}

const DDL: &str = r#"
CREATE TABLE IF NOT EXISTS events(id INTEGER PRIMARY KEY AUTOINCREMENT, source TEXT NOT NULL, kind TEXT NOT NULL, session_id TEXT, priority INTEGER NOT NULL, payload TEXT NOT NULL, dedupe_key TEXT UNIQUE, status TEXT NOT NULL DEFAULT 'pending', attempts INTEGER NOT NULL DEFAULT 0, run_id TEXT, created_at INTEGER NOT NULL, claimed_at INTEGER);
CREATE TABLE IF NOT EXISTS timers(id TEXT PRIMARY KEY, kind TEXT NOT NULL, action TEXT NOT NULL, prompt TEXT NOT NULL, session_id TEXT, fire_at INTEGER NOT NULL, cron TEXT, status TEXT NOT NULL DEFAULT 'active', seeded INTEGER NOT NULL DEFAULT 0, created_by_run TEXT, created_at INTEGER NOT NULL, last_fired_at INTEGER);
CREATE TABLE IF NOT EXISTS sessions(id TEXT PRIMARY KEY, title TEXT NOT NULL, created_at INTEGER NOT NULL, last_active_at INTEGER NOT NULL, summary TEXT, pending_tool TEXT);
CREATE TABLE IF NOT EXISTS messages(id INTEGER PRIMARY KEY AUTOINCREMENT, session_id TEXT NOT NULL, run_id TEXT, role TEXT NOT NULL, content TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS runs(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, trigger TEXT NOT NULL, status TEXT NOT NULL, outcome TEXT, started_at INTEGER NOT NULL, ended_at INTEGER, model_calls INTEGER NOT NULL DEFAULT 0, steps_count INTEGER NOT NULL DEFAULT 0, error TEXT, input_tokens INTEGER NOT NULL DEFAULT 0, output_tokens INTEGER NOT NULL DEFAULT 0, cost_usd REAL NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS steps(id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT NOT NULL, seq INTEGER NOT NULL, kind TEXT NOT NULL, name TEXT NOT NULL, input TEXT, output TEXT, outcome TEXT, duration_ms INTEGER NOT NULL DEFAULT 0, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS approvals(id TEXT PRIMARY KEY, session_id TEXT NOT NULL, run_id TEXT NOT NULL, tool TEXT NOT NULL, args TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', decided_at INTEGER, created_at INTEGER NOT NULL, decided_by TEXT);
CREATE TABLE IF NOT EXISTS outbox(id INTEGER PRIMARY KEY AUTOINCREMENT, run_id TEXT, session_id TEXT NOT NULL, body TEXT NOT NULL, status TEXT NOT NULL DEFAULT 'pending', created_at INTEGER NOT NULL, delivered_at INTEGER, feedback TEXT, feedback_at INTEGER, feedback_by TEXT, attempts INTEGER NOT NULL DEFAULT 0, last_error TEXT, next_attempt_at INTEGER);
CREATE TABLE IF NOT EXISTS memory_files(path TEXT PRIMARY KEY, content TEXT NOT NULL, version INTEGER NOT NULL, updated_at INTEGER NOT NULL, updated_by_run TEXT);
CREATE TABLE IF NOT EXISTS memory_versions(path TEXT NOT NULL, version INTEGER NOT NULL, content TEXT NOT NULL, run_id TEXT, created_at INTEGER NOT NULL, PRIMARY KEY(path, version));
CREATE TABLE IF NOT EXISTS workspace_notes(name TEXT PRIMARY KEY, content TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sent_reminders(id INTEGER PRIMARY KEY AUTOINCREMENT, commitment TEXT NOT NULL, note TEXT NOT NULL, sent_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE TABLE IF NOT EXISTS model_usage(hour INTEGER PRIMARY KEY, calls INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS tool_effects(key TEXT PRIMARY KEY, tool TEXT NOT NULL, run_id TEXT, call_id TEXT, result TEXT NOT NULL, created_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS audit_log(id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, actor TEXT NOT NULL, action TEXT NOT NULL, target TEXT NOT NULL, detail TEXT, request_id TEXT);
CREATE TABLE IF NOT EXISTS goals(id TEXT PRIMARY KEY, title TEXT NOT NULL, description TEXT, metric_key TEXT NOT NULL, target REAL NOT NULL, comparison TEXT NOT NULL DEFAULT 'gte', horizon TEXT, status TEXT NOT NULL DEFAULT 'active', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS goal_snapshots(id INTEGER PRIMARY KEY AUTOINCREMENT, goal_id TEXT NOT NULL, value REAL NOT NULL, evidence TEXT, taken_at INTEGER NOT NULL, run_id TEXT, note TEXT);
CREATE TABLE IF NOT EXISTS feedback(id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, actor TEXT, kind TEXT NOT NULL, target TEXT, detail TEXT);
CREATE INDEX IF NOT EXISTS idx_goal_snapshots_goal ON goal_snapshots(goal_id, id DESC);
CREATE INDEX IF NOT EXISTS idx_events_status_session ON events(status, session_id, priority);
CREATE INDEX IF NOT EXISTS idx_messages_session ON messages(session_id, id);
CREATE INDEX IF NOT EXISTS idx_runs_session_status ON runs(session_id, status);
CREATE INDEX IF NOT EXISTS idx_steps_run_seq ON steps(run_id, seq);
CREATE INDEX IF NOT EXISTS idx_steps_kind_created ON steps(kind, created_at);
CREATE INDEX IF NOT EXISTS idx_outbox_status ON outbox(status, id);
CREATE INDEX IF NOT EXISTS idx_timers_status_fire ON timers(status, fire_at);
CREATE INDEX IF NOT EXISTS idx_approvals_session_status ON approvals(session_id, status);
CREATE INDEX IF NOT EXISTS idx_runs_started ON runs(started_at DESC);
CREATE INDEX IF NOT EXISTS idx_sessions_last_active ON sessions(last_active_at DESC);
CREATE INDEX IF NOT EXISTS idx_approvals_created ON approvals(created_at DESC);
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
CREATE INDEX IF NOT EXISTS idx_news_items_source_seen ON news_items(source_id, first_seen_at DESC);
CREATE INDEX IF NOT EXISTS idx_news_items_seen ON news_items(first_seen_at DESC);
CREATE TABLE IF NOT EXISTS digests(
  id TEXT PRIMARY KEY, digest_date TEXT NOT NULL UNIQUE, window_start INTEGER NOT NULL,
  window_end INTEGER NOT NULL, headline TEXT NOT NULL, markdown TEXT NOT NULL, html TEXT NOT NULL,
  generated_by TEXT NOT NULL, fallback_reason TEXT, content_hash TEXT NOT NULL,
  item_count INTEGER NOT NULL DEFAULT 0, model TEXT, run_id TEXT, outbox_id INTEGER,
  created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS digest_items(
  digest_id TEXT NOT NULL, item_id INTEGER NOT NULL, rank INTEGER,
  PRIMARY KEY(digest_id, item_id));
"#;

pub async fn connect(path: &Path) -> anyhow::Result<Db> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let opts = SqliteConnectOptions::new()
        .filename(path)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_millis(2000))
        .foreign_keys(true)
        // Working set of indexes/messages outgrows SQLite's 2 MB default quickly; a 16 MB page
        // cache + read-only mmap of the main DB keeps hot lookups off the syscall path.
        .pragma("cache_size", "-16384")
        .pragma("mmap_size", "268435456");
    SqlitePoolOptions::new()
        .max_connections(12)
        .connect_with(opts)
        .await
        .with_context(|| format!("connect sqlite at {}", path.display()))
}

pub const SCHEMA_VERSION: i64 = 6;

async fn ensure_column(db: &Db, table: &str, column: &str, decl: &str) -> anyhow::Result<()> {
    // table/column/decl are compile-time constants from migrate(); values are never user input.
    let sql = format!("SELECT COUNT(*) FROM pragma_table_info('{table}') WHERE name = '{column}'");
    let present: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(sql))
        .fetch_one(db)
        .await?;
    if present == 0 {
        let alter = format!("ALTER TABLE {table} ADD COLUMN {column} {decl}");
        sqlx::query(sqlx::AssertSqlSafe(alter)).execute(db).await?;
    }
    Ok(())
}

/// Idempotent schema migration: creates missing tables/indexes, adds columns introduced after
/// v1 (for existing data dirs), and records the schema version.
pub async fn migrate(db: &Db) -> anyhow::Result<()> {
    sqlx::raw_sql(DDL).execute(db).await?;
    ensure_column(db, "runs", "input_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
    ensure_column(db, "runs", "output_tokens", "INTEGER NOT NULL DEFAULT 0").await?;
    ensure_column(db, "runs", "cost_usd", "REAL NOT NULL DEFAULT 0").await?;
    ensure_column(db, "approvals", "decided_by", "TEXT").await?;
    ensure_column(db, "outbox", "feedback", "TEXT").await?;
    ensure_column(db, "outbox", "feedback_at", "INTEGER").await?;
    ensure_column(db, "outbox", "feedback_by", "TEXT").await?;
    ensure_column(db, "outbox", "attempts", "INTEGER NOT NULL DEFAULT 0").await?;
    ensure_column(db, "outbox", "last_error", "TEXT").await?;
    ensure_column(db, "outbox", "next_attempt_at", "INTEGER").await?;
    let _w = write_guard().await;
    sqlx::query(
        "INSERT INTO meta(key, value) VALUES('schema_version', ?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )
    .bind(SCHEMA_VERSION.to_string())
    .execute(db)
    .await?;
    Ok(())
}

/// Online consistent snapshot of the SQLite database (`VACUUM INTO`).
pub async fn backup(db: &Db, dest: &Path) -> anyhow::Result<()> {
    if dest.exists() {
        anyhow::bail!("backup destination already exists: {}", dest.display());
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).ok();
    }
    let _w = write_guard().await;
    let escaped = dest.display().to_string().replace('\'', "''");
    sqlx::query(sqlx::AssertSqlSafe(format!("VACUUM INTO '{escaped}'")))
        .execute(db)
        .await?;
    Ok(())
}

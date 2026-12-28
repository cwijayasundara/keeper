pub const ASSISTANT_DDL: &str = r#"
CREATE TABLE IF NOT EXISTS goals(id TEXT PRIMARY KEY, title TEXT NOT NULL, description TEXT, metric_key TEXT NOT NULL, target REAL NOT NULL, comparison TEXT NOT NULL DEFAULT 'gte', horizon TEXT, status TEXT NOT NULL DEFAULT 'active', created_at INTEGER NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS goal_snapshots(id INTEGER PRIMARY KEY AUTOINCREMENT, goal_id TEXT NOT NULL, value REAL NOT NULL, evidence TEXT, taken_at INTEGER NOT NULL, run_id TEXT, note TEXT);
CREATE TABLE IF NOT EXISTS feedback(id INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, actor TEXT, kind TEXT NOT NULL, target TEXT, detail TEXT);
CREATE TABLE IF NOT EXISTS workspace_notes(name TEXT PRIMARY KEY, content TEXT NOT NULL, updated_at INTEGER NOT NULL);
CREATE TABLE IF NOT EXISTS sent_reminders(id INTEGER PRIMARY KEY AUTOINCREMENT, commitment TEXT NOT NULL, note TEXT NOT NULL, sent_at INTEGER NOT NULL);
CREATE INDEX IF NOT EXISTS idx_goal_snapshots_goal ON goal_snapshots(goal_id, id DESC);
"#;

pub async fn migrate_assistant(db: &keeper_core::db::Db) -> anyhow::Result<()> {
    sqlx::raw_sql(ASSISTANT_DDL).execute(db).await?;
    Ok(())
}

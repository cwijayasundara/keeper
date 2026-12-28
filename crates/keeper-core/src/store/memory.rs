use crate::db::Db;

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct MemoryFile {
    pub path: String,
    pub content: String,
    pub version: i64,
    pub updated_at: i64,
    pub updated_by_run: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct MemoryMeta {
    pub path: String,
    pub version: i64,
    pub updated_at: i64,
    pub bytes: i64,
}

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct MemoryVersion {
    pub path: String,
    pub version: i64,
    pub content: String,
    pub run_id: Option<String>,
    pub created_at: i64,
}

pub fn valid_path(path: &str) -> bool {
    if path.is_empty() || path.len() > 200 || !path.ends_with(".md") {
        return false;
    }
    if path.starts_with('/') || path.contains('\\') {
        return false;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.is_empty() {
        return false;
    }
    parts.iter().all(|seg| {
        !seg.is_empty()
            && *seg != ".."
            && *seg != "."
            && seg
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
    })
}

pub async fn list(db: &Db) -> anyhow::Result<Vec<MemoryMeta>> {
    let rows = sqlx::query_as::<_, MemoryMeta>(
        "SELECT path, version, updated_at, LENGTH(content) AS bytes FROM memory_files ORDER BY path",
    )
    .fetch_all(db)
    .await?;
    Ok(rows)
}

pub async fn get(db: &Db, path: &str) -> anyhow::Result<Option<MemoryFile>> {
    let row = sqlx::query_as::<_, MemoryFile>(
        "SELECT path, content, version, updated_at, updated_by_run FROM memory_files WHERE path=?",
    )
    .bind(path)
    .fetch_optional(db)
    .await?;
    Ok(row)
}

pub async fn put(
    db: &Db,
    path: &str,
    content: &str,
    run_id: Option<&str>,
    now: i64,
) -> anyhow::Result<MemoryFile> {
    let _w = crate::db::write_guard().await;
    if !valid_path(path) {
        anyhow::bail!("invalid memory path: {path}");
    }
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let current: Option<i64> = sqlx::query_scalar("SELECT version FROM memory_files WHERE path=?")
        .bind(path)
        .fetch_optional(&mut *tx)
        .await?;
    let version = current.unwrap_or(0) + 1;
    sqlx::query(
        "INSERT INTO memory_files(path, content, version, updated_at, updated_by_run)
         VALUES(?,?,?,?,?)
         ON CONFLICT(path) DO UPDATE SET content=excluded.content, version=excluded.version,
           updated_at=excluded.updated_at, updated_by_run=excluded.updated_by_run",
    )
    .bind(path)
    .bind(content)
    .bind(version)
    .bind(now)
    .bind(run_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
        "INSERT INTO memory_versions(path, version, content, run_id, created_at) VALUES(?,?,?,?,?)",
    )
    .bind(path)
    .bind(version)
    .bind(content)
    .bind(run_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(MemoryFile {
        path: path.to_string(),
        content: content.to_string(),
        version,
        updated_at: now,
        updated_by_run: run_id.map(|s| s.to_string()),
    })
}

pub async fn delete(db: &Db, path: &str, run_id: Option<&str>, now: i64) -> anyhow::Result<bool> {
    let _w = crate::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
    let current: Option<i64> = sqlx::query_scalar("SELECT version FROM memory_files WHERE path=?")
        .bind(path)
        .fetch_optional(&mut *tx)
        .await?;
    let Some(version) = current else {
        return Ok(false);
    };
    let next = version + 1;
    sqlx::query("DELETE FROM memory_files WHERE path=?")
        .bind(path)
        .execute(&mut *tx)
        .await?;
    sqlx::query(
        "INSERT INTO memory_versions(path, version, content, run_id, created_at) VALUES(?,?,?,?,?)",
    )
    .bind(path)
    .bind(next)
    .bind("")
    .bind(run_id)
    .bind(now)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;
    Ok(true)
}

pub async fn versions(db: &Db, path: &str) -> anyhow::Result<Vec<MemoryVersion>> {
    let rows = sqlx::query_as::<_, MemoryVersion>(
        "SELECT path, version, content, run_id, created_at FROM memory_versions WHERE path=? ORDER BY version ASC",
    )
    .bind(path)
    .fetch_all(db)
    .await?;
    Ok(rows)
}

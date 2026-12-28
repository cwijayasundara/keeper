use keeper_core::db::Db;

#[derive(Clone, Debug, serde::Serialize, sqlx::FromRow)]
pub struct NoteMeta {
    pub name: String,
    pub updated_at: i64,
}

pub fn valid_name(name: &str) -> bool {
    if name.is_empty()
        || name.len() > 200
        || !name.ends_with(".md")
        || name.starts_with('.')
        || name.contains('/')
        || name.contains('\\')
    {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

pub async fn list(db: &Db) -> anyhow::Result<Vec<NoteMeta>> {
    let rows =
        sqlx::query_as::<_, NoteMeta>("SELECT name, updated_at FROM workspace_notes ORDER BY name")
            .fetch_all(db)
            .await?;
    Ok(rows)
}

pub async fn get(db: &Db, name: &str) -> anyhow::Result<Option<String>> {
    let row: Option<String> =
        sqlx::query_scalar("SELECT content FROM workspace_notes WHERE name=?")
            .bind(name)
            .fetch_optional(db)
            .await?;
    Ok(row)
}

/// Returns `true` when content was inserted or changed.
pub async fn put(db: &Db, name: &str, content: &str, now: i64) -> anyhow::Result<bool> {
    let _w = keeper_core::db::write_guard().await;
    if !valid_name(name) {
        anyhow::bail!("invalid note name: {name}");
    }
    let existing: Option<String> =
        sqlx::query_scalar("SELECT content FROM workspace_notes WHERE name=?")
            .bind(name)
            .fetch_optional(db)
            .await?;
    if existing.as_deref() == Some(content) {
        return Ok(false);
    }
    sqlx::query(
        "INSERT INTO workspace_notes(name, content, updated_at) VALUES(?,?,?)
         ON CONFLICT(name) DO UPDATE SET content=excluded.content, updated_at=excluded.updated_at",
    )
    .bind(name)
    .bind(content)
    .bind(now)
    .execute(db)
    .await?;
    Ok(true)
}

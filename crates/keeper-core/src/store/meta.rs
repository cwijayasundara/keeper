use crate::db::Db;

pub async fn get(db: &Db, key: &str) -> anyhow::Result<Option<String>> {
    let row: Option<String> = sqlx::query_scalar("SELECT value FROM meta WHERE key=?")
        .bind(key)
        .fetch_optional(db)
        .await?;
    Ok(row)
}

pub async fn set(db: &Db, key: &str, value: &str) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    sqlx::query(
        "INSERT INTO meta(key, value) VALUES(?,?) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
    )
    .bind(key)
    .bind(value)
    .execute(db)
    .await?;
    Ok(())
}

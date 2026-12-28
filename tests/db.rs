use keeper::db::{connect, migrate};

#[tokio::test]
async fn migrate_creates_all_tables_and_is_idempotent() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("test.db")).await.unwrap();
    migrate(&db).await.unwrap();
    migrate(&db).await.unwrap();
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table'")
            .fetch_all(&db)
            .await
            .unwrap();
    for t in [
        "events",
        "timers",
        "sessions",
        "messages",
        "runs",
        "steps",
        "approvals",
        "outbox",
        "memory_files",
        "memory_versions",
        "workspace_notes",
        "sent_reminders",
        "meta",
    ] {
        assert!(names.iter().any(|n| n == t), "missing table {t}: {names:?}");
    }
}

#[tokio::test]
async fn migrate_creates_indexes() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("test.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let names: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='index'")
            .fetch_all(&db)
            .await
            .unwrap();
    for i in [
        "idx_events_status_session",
        "idx_messages_session",
        "idx_runs_session_status",
        "idx_steps_run_seq",
        "idx_steps_kind_created",
        "idx_outbox_status",
        "idx_timers_status_fire",
        "idx_approvals_session_status",
    ] {
        assert!(names.iter().any(|n| n == i), "missing index {i}: {names:?}");
    }
}

use keeper::db::{Db, connect, migrate};
use keeper::store::events::{NewEvent, claim_batch, enqueue, mark_done, release_retry_or_fail};
use serde_json::json;
use std::path::PathBuf;

async fn db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    (dir, db)
}

async fn make_session(db: &Db, id: &str) {
    sqlx::query("INSERT INTO sessions(id,title,created_at,last_active_at) VALUES(?,?,?,?)")
        .bind(id)
        .bind("t")
        .bind(0i64)
        .bind(0i64)
        .execute(db)
        .await
        .unwrap();
}

fn ev(session: Option<&str>, kind: &str, priority: i64, text: &str) -> NewEvent {
    NewEvent {
        source: "test".into(),
        kind: kind.into(),
        session_id: session.map(|s| s.to_string()),
        priority,
        payload: json!({"text": text}),
        dedupe_key: None,
    }
}

#[tokio::test]
async fn dedupe_key_is_ignored_on_second_insert() {
    let (_d, db) = db().await;
    make_session(&db, "s1").await;
    let mut e = ev(Some("s1"), "message", 10, "a");
    e.dedupe_key = Some("k1".into());
    assert!(enqueue(&db, e.clone(), 1).await.unwrap().is_some());
    assert!(enqueue(&db, e, 2).await.unwrap().is_none());
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM events")
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 1);
    assert!(
        enqueue(&db, ev(Some("s1"), "message", 10, "b"), 3)
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        enqueue(&db, ev(Some("s1"), "message", 10, "c"), 4)
            .await
            .unwrap()
            .is_some()
    );
}

#[tokio::test]
async fn priority_orders_sessions() {
    let (_d, db) = db().await;
    make_session(&db, "s1").await;
    make_session(&db, "s2").await;
    enqueue(&db, ev(Some("s1"), "message", 50, "low"), 1)
        .await
        .unwrap();
    enqueue(&db, ev(Some("s2"), "message", 10, "high"), 2)
        .await
        .unwrap();
    let a = claim_batch(&db, 3).await.unwrap().unwrap();
    assert_eq!(a.session_id, "s2");
    mark_done(&db, &[a.events[0].id]).await.unwrap();
    let b = claim_batch(&db, 4).await.unwrap().unwrap();
    assert_eq!(b.session_id, "s1");
}

#[tokio::test]
async fn claims_all_pending_events_for_session_in_order() {
    let (_d, db) = db().await;
    make_session(&db, "s1").await;
    enqueue(&db, ev(Some("s1"), "message", 10, "a"), 1)
        .await
        .unwrap();
    enqueue(&db, ev(Some("s1"), "timer", 30, "b"), 2)
        .await
        .unwrap();
    enqueue(&db, ev(Some("s1"), "approval_decision", 20, "c"), 3)
        .await
        .unwrap();
    let a = claim_batch(&db, 4).await.unwrap().unwrap();
    assert_eq!(a.events.len(), 3);
    let prios: Vec<i64> = a.events.iter().map(|e| e.priority).collect();
    assert_eq!(prios, vec![10, 20, 30]);
    assert!(
        a.events
            .iter()
            .all(|e| e.status == "claimed" && e.attempts == 1)
    );
    assert!(claim_batch(&db, 5).await.unwrap().is_none());
}

#[tokio::test]
async fn busy_session_is_skipped() {
    let (_d, db) = db().await;
    make_session(&db, "s1").await;
    make_session(&db, "s2").await;
    enqueue(&db, ev(Some("s1"), "message", 10, "busy"), 1)
        .await
        .unwrap();
    enqueue(&db, ev(Some("s2"), "message", 50, "free"), 2)
        .await
        .unwrap();
    sqlx::query("INSERT INTO runs(id,session_id,trigger,status,started_at) VALUES('r1','s1','event','running',1)")
        .execute(&db).await.unwrap();
    let a = claim_batch(&db, 3).await.unwrap().unwrap();
    assert_eq!(a.session_id, "s2");
    mark_done(&db, &[a.events[0].id]).await.unwrap();
    assert!(claim_batch(&db, 4).await.unwrap().is_none());
    sqlx::query("UPDATE runs SET status='done' WHERE id='r1'")
        .execute(&db)
        .await
        .unwrap();
    let b = claim_batch(&db, 5).await.unwrap().unwrap();
    assert_eq!(b.session_id, "s1");
}

#[tokio::test]
async fn null_session_creates_session() {
    let (_d, db) = db().await;
    let mut e = ev(None, "message", 10, "Hello from the outside");
    e.payload = json!({"text": "Hello from the outside world"});
    enqueue(&db, e, 1).await.unwrap();
    let a = claim_batch(&db, 2).await.unwrap().unwrap();
    assert!(!a.session_id.is_empty());
    let title: String = sqlx::query_scalar("SELECT title FROM sessions WHERE id=?")
        .bind(&a.session_id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert!(title.starts_with("Hello"), "title was {title}");
    let sid: Option<String> = sqlx::query_scalar("SELECT session_id FROM events WHERE id=?")
        .bind(a.events[0].id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(sid.as_deref(), Some(a.session_id.as_str()));
}

#[tokio::test]
async fn release_marks_failed_after_three_attempts() {
    let (_d, db) = db().await;
    make_session(&db, "s1").await;
    enqueue(&db, ev(Some("s1"), "message", 10, "a"), 1)
        .await
        .unwrap();
    for attempt in 1..=3 {
        let a = claim_batch(&db, attempt as i64 * 10)
            .await
            .unwrap()
            .unwrap();
        release_retry_or_fail(&db, &[a.events[0].id], attempt as i64 * 10)
            .await
            .unwrap();
        let status: String = sqlx::query_scalar("SELECT status FROM events WHERE id=?")
            .bind(a.events[0].id)
            .fetch_one(&db)
            .await
            .unwrap();
        if attempt < 3 {
            assert_eq!(status, "pending");
        } else {
            assert_eq!(status, "failed");
        }
    }
    assert!(claim_batch(&db, 100).await.unwrap().is_none());
    let _ = PathBuf::new();
}

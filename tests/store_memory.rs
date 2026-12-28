use keeper::db::{Db, connect, migrate};
use keeper::store::{memory, meta, notes, reminders};

async fn db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    (dir, db)
}

#[tokio::test]
async fn put_versions_each_write() {
    let (_d, db) = db().await;
    let f1 = memory::put(&db, "notes.md", "a", Some("r1"), 1)
        .await
        .unwrap();
    assert_eq!(f1.version, 1);
    assert_eq!(memory::versions(&db, "notes.md").await.unwrap().len(), 1);
    let f2 = memory::put(&db, "tasks/x.md", "b", None, 2).await.unwrap();
    assert_eq!(f2.version, 1);
    let f3 = memory::put(&db, "notes.md", "b", None, 3).await.unwrap();
    assert_eq!(f3.version, 2);
    let vs = memory::versions(&db, "notes.md").await.unwrap();
    assert_eq!(vs.len(), 2);
    assert_eq!(vs[0].content, "a");
    assert_eq!(vs[1].content, "b");
    assert_eq!(
        memory::get(&db, "notes.md").await.unwrap().unwrap().content,
        "b"
    );
    assert_eq!(memory::list(&db).await.unwrap().len(), 2);
}

#[tokio::test]
async fn delete_records_empty_version() {
    let (_d, db) = db().await;
    memory::put(&db, "notes.md", "a", None, 1).await.unwrap();
    assert!(
        memory::delete(&db, "notes.md", Some("r2"), 2)
            .await
            .unwrap()
    );
    assert!(memory::get(&db, "notes.md").await.unwrap().is_none());
    let vs = memory::versions(&db, "notes.md").await.unwrap();
    assert_eq!(vs.last().unwrap().content, "");
    assert_eq!(vs.last().unwrap().version, 2);
    assert!(!memory::delete(&db, "notes.md", None, 3).await.unwrap());
}

#[test]
fn valid_path_rules() {
    for good in ["notes.md", "tasks/pricing.md", "a/b/c.md"] {
        assert!(memory::valid_path(good), "{good} should be valid");
    }
    let long = format!("{}.md", "a".repeat(220));
    for bad in [
        "",
        "../x.md",
        "/abs.md",
        "a/../b.md",
        "a.txt",
        "notes",
        "a\\b.md",
        long.as_str(),
    ] {
        assert!(!memory::valid_path(bad), "{bad} should be invalid");
    }
}

#[tokio::test]
async fn put_rejects_invalid_path() {
    let (_d, db) = db().await;
    let err = memory::put(&db, "../x.md", "a", None, 1).await.unwrap_err();
    assert!(err.to_string().contains("invalid memory path"), "{err}");
}

#[tokio::test]
async fn notes_put_reports_changed() {
    let (_d, db) = db().await;
    assert!(notes::put(&db, "n.md", "one", 1).await.unwrap());
    assert!(!notes::put(&db, "n.md", "one", 2).await.unwrap());
    assert!(notes::put(&db, "n.md", "two", 3).await.unwrap());
    assert!(notes::get(&db, "n.md").await.unwrap().unwrap() == "two");
    assert_eq!(notes::list(&db).await.unwrap().len(), 1);
    assert!(!notes::valid_name("../x.md"));
    assert!(notes::valid_name("call-with-sam.md"));
    assert!(notes::put(&db, "../x.md", "x", 4).await.is_err());
}

#[tokio::test]
async fn reminders_and_meta() {
    let (_d, db) = db().await;
    reminders::record(&db, "c1", "n1", 1).await.unwrap();
    reminders::record(&db, "c2", "n2", 2).await.unwrap();
    let list = reminders::list(&db, 10).await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].commitment, "c2");
    assert!(meta::get(&db, "k").await.unwrap().is_none());
    meta::set(&db, "k", "v1").await.unwrap();
    meta::set(&db, "k", "v2").await.unwrap();
    assert_eq!(meta::get(&db, "k").await.unwrap().as_deref(), Some("v2"));
}

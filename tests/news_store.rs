use keeper::db::{Db, connect, migrate};
use keeper::store::digests::{self, NewDigest};
use keeper::store::news_items::{self, ItemFilter, NewNewsItem};
use keeper::store::sources::{self, NewSource};

async fn setup() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    (dir, db)
}

fn src(name: &str, url: &str, enabled: Option<bool>) -> NewSource {
    NewSource {
        name: name.into(),
        url: url.into(),
        kind: None,
        category: Some("Tech".into()),
        fetch_interval_minutes: None,
        max_items: None,
        item_selector: None,
        include_pattern: None,
        enabled,
        seeded: false,
    }
}

fn item(source_id: &str, url: &str, title: &str, summary: Option<&str>) -> NewNewsItem {
    NewNewsItem {
        source_id: source_id.into(),
        url: url.into(),
        title: title.into(),
        summary: summary.map(|s| s.to_string()),
        author: None,
        published_at: None,
    }
}

fn digest(date: &str) -> NewDigest {
    NewDigest {
        digest_date: date.into(),
        window_start: 1,
        window_end: 2,
        headline: "H1".into(),
        markdown: "M1".into(),
        html: "<!doctype html><html>1</html>".into(),
        generated_by: "fallback".into(),
        fallback_reason: Some("test".into()),
        content_hash: "hash1".into(),
        item_count: 2,
        model: None,
        run_id: Some("r1".into()),
    }
}

#[tokio::test]
async fn sources_crud_due_and_cascade() {
    let (_d, db) = setup().await;
    let now = 1_000_000;
    let s1 = sources::create(
        &db,
        NewSource {
            fetch_interval_minutes: Some(30),
            max_items: Some(10),
            ..src("Alpha", "https://a.example/feed", Some(true))
        },
        now,
    )
    .await
    .unwrap();
    assert_eq!(s1.kind, "auto");
    assert_eq!(s1.enabled, 1);
    assert_eq!(s1.fetch_interval_minutes, 30);
    assert_eq!(s1.max_items, 10);
    assert_eq!(s1.last_status, "never");

    let s2 = sources::create(&db, src("Beta", "https://b.example/", Some(false)), now)
        .await
        .unwrap();
    assert_eq!(s2.enabled, 0);
    assert_eq!(s2.fetch_interval_minutes, 60);
    assert_eq!(s2.max_items, 25);

    assert!(
        sources::create(&db, src("Dup", "https://a.example/feed", None), now)
            .await
            .is_err()
    );
    assert_eq!(sources::list(&db).await.unwrap().len(), 2);
    assert_eq!(
        sources::get_by_url(&db, "https://a.example/feed")
            .await
            .unwrap()
            .unwrap()
            .id,
        s1.id
    );

    let upd = NewSource {
        name: "Alpha Two".into(),
        kind: Some("rss".into()),
        fetch_interval_minutes: Some(15),
        max_items: Some(5),
        category: Some("News".into()),
        ..src("Alpha", "https://a.example/feed", Some(true))
    };
    let s1u = sources::update(&db, &s1.id, &upd, now + 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(s1u.name, "Alpha Two");
    assert_eq!(s1u.kind, "rss");
    assert_eq!(s1u.fetch_interval_minutes, 15);
    assert_eq!(s1u.updated_at, now + 1);

    // only the enabled source is due; after polling it is not due until its interval passes
    let due = sources::due(&db, now, 10).await.unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].id, s1.id);
    sources::mark_polled(
        &db,
        &s1.id,
        "ok",
        None,
        3,
        Some("https://a.example/rss"),
        Some("rss"),
        now,
    )
    .await
    .unwrap();
    let got = sources::get(&db, &s1.id).await.unwrap().unwrap();
    assert_eq!(got.last_status, "ok");
    assert_eq!(got.last_new_count, 3);
    assert_eq!(got.feed_url.as_deref(), Some("https://a.example/rss"));
    assert_eq!(got.kind, "rss");
    assert_eq!(got.last_polled_at, Some(now));
    assert!(
        sources::due(&db, now + 60_000, 10)
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        sources::due(&db, now + 15 * 60_000, 10)
            .await
            .unwrap()
            .len(),
        1
    );

    // cascade: deleting a source removes its items and digest_items rows
    let inserted = news_items::insert_ignore(
        &db,
        &[item(&s1.id, "https://a.example/1", "One story", None)],
        now,
    )
    .await
    .unwrap();
    let d = digests::upsert(&db, digest("2026-12-28"), now)
        .await
        .unwrap()
        .0;
    digests::set_items(&db, &d.id, &[(inserted[0].id, Some(1))])
        .await
        .unwrap();
    assert!(sources::delete(&db, &s1.id).await.unwrap());
    assert!(sources::get(&db, &s1.id).await.unwrap().is_none());
    assert!(
        news_items::get(&db, inserted[0].id)
            .await
            .unwrap()
            .is_none()
    );
    let links: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM digest_items WHERE item_id=?")
        .bind(inserted[0].id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(links, 0);
    assert!(!sources::delete(&db, &s1.id).await.unwrap());
    assert_eq!(sources::list(&db).await.unwrap().len(), 1);
}

#[tokio::test]
async fn items_dedupe_filter_and_read() {
    let (_d, db) = setup().await;
    let now = 1_000;
    let s = sources::create(&db, src("A", "https://a.example/", None), now)
        .await
        .unwrap();
    let other = sources::create(&db, src("B", "https://b.example/", None), now)
        .await
        .unwrap();
    let inserted = news_items::insert_ignore(
        &db,
        &[
            item(
                &s.id,
                "https://a.example/1",
                "Rust news today",
                Some("about rust"),
            ),
            item(&s.id, "https://a.example/2", "Other story", None),
        ],
        now,
    )
    .await
    .unwrap();
    assert_eq!(inserted.len(), 2);
    let again = news_items::insert_ignore(
        &db,
        &[
            item(&s.id, "https://a.example/1", "dup", None),
            item(&s.id, "https://a.example/3", "Third", None),
        ],
        now + 10,
    )
    .await
    .unwrap();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].url, "https://a.example/3");

    let all = news_items::list(
        &db,
        &ItemFilter {
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(all.len(), 3);
    assert_eq!(all[0].url, "https://a.example/3", "newest first");
    let by_source = news_items::list(
        &db,
        &ItemFilter {
            source_id: Some(other.id.clone()),
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert!(by_source.is_empty());
    let search = news_items::list(
        &db,
        &ItemFilter {
            q: Some("rust".into()),
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(search.len(), 1);
    assert_eq!(search[0].url, "https://a.example/1");

    let first_old = inserted
        .iter()
        .find(|i| i.url.ends_with("/1"))
        .unwrap()
        .clone();
    let read = news_items::set_read(&db, first_old.id, true, now + 20)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(read.read_at, Some(now + 20));
    assert_eq!(news_items::unread_count(&db).await.unwrap(), 2);
    assert_eq!(news_items::unread_for_source(&db, &s.id).await.unwrap(), 2);
    assert_eq!(news_items::count_for_source(&db, &s.id).await.unwrap(), 3);

    let unread = news_items::list(
        &db,
        &ItemFilter {
            unread_only: true,
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(unread.len(), 2);
    let since = news_items::list(
        &db,
        &ItemFilter {
            since: Some(now + 5),
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(since.len(), 1);
    let page = news_items::list(
        &db,
        &ItemFilter {
            before_id: Some(all[0].id),
            limit: 10,
            ..Default::default()
        },
    )
    .await
    .unwrap();
    assert_eq!(page.len(), 2);

    let updated = news_items::mark_all_read(&db, Some(&s.id), None, None, now + 30)
        .await
        .unwrap();
    assert_eq!(updated, 2);
    assert_eq!(news_items::unread_count(&db).await.unwrap(), 0);
    let unread_after = news_items::set_read(&db, first_old.id, false, now + 40)
        .await
        .unwrap()
        .unwrap();
    assert!(unread_after.read_at.is_none());
    assert_eq!(news_items::unread_count(&db).await.unwrap(), 1);
    assert!(
        news_items::set_read(&db, 999_999, true, now)
            .await
            .unwrap()
            .is_none()
    );
}

#[tokio::test]
async fn digest_upsert_single_row_per_date_and_items() {
    let (_d, db) = setup().await;
    let (row, inserted) = digests::upsert(&db, digest("2026-12-28"), 100)
        .await
        .unwrap();
    assert!(inserted);
    assert!(digests::exists_date(&db, "2026-12-28").await.unwrap());
    assert!(!digests::exists_date(&db, "2026-12-27").await.unwrap());
    digests::set_outbox(&db, "2026-12-28", 77).await.unwrap();

    let d2 = NewDigest {
        headline: "H2".into(),
        html: "<!doctype html><html>2</html>".into(),
        content_hash: "hash2".into(),
        fallback_reason: None,
        generated_by: "model".into(),
        ..digest("2026-12-28")
    };
    let (row2, inserted2) = digests::upsert(&db, d2, 200).await.unwrap();
    assert!(!inserted2);
    assert_eq!(row2.id, row.id);
    assert_eq!(row2.created_at, row.created_at);
    assert_eq!(row2.updated_at, 200);
    assert_eq!(row2.headline, "H2");
    assert_eq!(row2.html, "<!doctype html><html>2</html>");
    assert_eq!(row2.generated_by, "model");
    assert_eq!(row2.outbox_id, Some(77));

    digests::set_items(&db, &row.id, &[(1, Some(1)), (2, None)])
        .await
        .unwrap();
    digests::set_items(&db, &row.id, &[(2, Some(1))])
        .await
        .unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM digest_items WHERE digest_id=?")
        .bind(&row.id)
        .fetch_one(&db)
        .await
        .unwrap();
    assert_eq!(n, 1);
    let rank: Option<i64> =
        sqlx::query_scalar("SELECT rank FROM digest_items WHERE digest_id=? AND item_id=2")
            .bind(&row.id)
            .fetch_one(&db)
            .await
            .unwrap();
    assert_eq!(rank, Some(1));

    digests::upsert(&db, digest("2026-12-27"), 50)
        .await
        .unwrap();
    let latest = digests::latest(&db).await.unwrap().unwrap();
    assert_eq!(latest.digest_date, "2026-12-28");
    let by_date = digests::get_by_date(&db, "2026-12-27")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(by_date.headline, "H1");
    let list = digests::list(&db, 10).await.unwrap();
    assert_eq!(list.len(), 2);
    assert_eq!(list[0].digest_date, "2026-12-28");
    assert!(digests::get_by_date(&db, "nope").await.unwrap().is_none());
}

use chrono::{TimeZone, Utc};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{connect, migrate};
use keeper::runtime::scheduler::fire_due;
use keeper::seed::{seed_assistant, seed_news};
use keeper::store::{events, memory, notes, sessions, timers};

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

#[tokio::test]
async fn seed_populates_everything_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    assert!(seed_assistant(&db, &clock, dir.path()).await.unwrap());
    assert!(sessions::get(&db, "main").await.unwrap().is_some());
    assert_eq!(memory::list(&db).await.unwrap().len(), 4);
    assert_eq!(notes::list(&db).await.unwrap().len(), 3);
    let ts = timers::list(&db).await.unwrap();
    assert_eq!(ts.len(), 3);
    assert!(ts.iter().any(|t| t.action == "agent"
        && t.seeded
        && t.cron.as_deref() == Some("*/30 * * * *")
        && t.session_id.as_deref() == Some("main")));
    assert!(
        ts.iter()
            .any(|t| t.action == "dream" && t.seeded && t.cron.as_deref() == Some("0 3 * * *"))
    );
    assert!(
        ts.iter()
            .any(|t| t.action == "agent" && t.seeded && t.cron.as_deref() == Some("0 8 * * 5"))
    );
    assert_eq!(keeper::store::goals::list(&db).await.unwrap().len(), 3);
    let evs = events::list(&db, Some("pending"), 10).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "note_changed");
    assert_eq!(evs[0].session_id.as_deref(), Some("main"));
    assert_eq!(evs[0].priority, 50);
    assert!(dir.path().join("policy.toml").exists());
    assert!(!seed_assistant(&db, &clock, dir.path()).await.unwrap());
    assert_eq!(memory::list(&db).await.unwrap().len(), 4);
    assert_eq!(notes::list(&db).await.unwrap().len(), 3);
    assert_eq!(events::list(&db, None, 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn seed_does_not_overwrite_policy_file() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let custom = "[tools]\nask = []\ndeny = []\n\n[budgets]\nmax_model_calls_per_hour = 5\nmax_steps_per_run = 3\n\n[egress]\nallow_hosts = []\n";
    std::fs::write(dir.path().join("policy.toml"), custom).unwrap();
    let clock = Clock::manual(t0());
    seed_assistant(&db, &clock, dir.path()).await.unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("policy.toml")).unwrap(),
        custom
    );
}

#[tokio::test]
async fn seed_fires_heartbeat_and_dream_events() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    seed_assistant(&db, &clock, dir.path()).await.unwrap();
    let bus = EventBus::new(64);
    let at_0930 = Utc
        .with_ymd_and_hms(2026, 1, 1, 9, 30, 0)
        .unwrap()
        .timestamp_millis();
    assert_eq!(fire_due(&db, &bus, at_0930).await.unwrap(), 1);
    let evs = events::list(&db, None, 10).await.unwrap();
    let heartbeat = evs
        .iter()
        .find(|e| e.kind == "timer")
        .expect("heartbeat event");
    assert_eq!(heartbeat.priority, 40);
    assert_eq!(heartbeat.session_id.as_deref(), Some("main"));
    let next_day = Utc
        .with_ymd_and_hms(2026, 1, 2, 3, 0, 0)
        .unwrap()
        .timestamp_millis();
    let fired = fire_due(&db, &bus, next_day).await.unwrap();
    assert!((1..=2).contains(&fired));
    let evs = events::list(&db, None, 10).await.unwrap();
    assert!(
        evs.iter().any(|e| e.kind == "dream" && e.priority == 40),
        "{evs:?}"
    );
}

#[tokio::test]
async fn news_seed_has_no_legacy_content_and_imports_sources() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    std::fs::write(
        dir.path().join("sources.toml"),
        r#"
[[source]]
name = "Custom Feed"
url = "https://custom.example/feed.xml"
kind = "rss"
category = "Custom"
fetch_interval_minutes = 15

[[source]]
name = "Duplicate Anthropic Engineering"
url = "https://www.anthropic.com/engineering"
"#,
    )
    .unwrap();
    assert!(seed_news(&db, &clock, dir.path(), true).await.unwrap());
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let session = sessions::get(&db, "main").await.unwrap().unwrap();
    assert_eq!(session.title, "Keeper News");
    assert!(notes::list(&db).await.unwrap().is_empty());
    assert!(keeper::store::goals::list(&db).await.unwrap().is_empty());
    assert!(timers::list(&db).await.unwrap().is_empty());
    assert!(events::list(&db, None, 10).await.unwrap().is_empty());

    let settings = keeper::news::settings::load_settings(&db).await.unwrap();
    assert_eq!(settings.digest_time, "08:00");
    assert_eq!(settings.tz_offset_minutes, 0);
    assert_eq!(settings.top_n, 8);

    let list = keeper::store::sources::list(&db).await.unwrap();
    // 6 default web sites (incl. METR) + 10 default free follows (5 Bluesky + 3 HN + 2 RSS) + 1 custom
    assert_eq!(
        list.len(),
        17,
        "{:?}",
        list.iter().map(|s| &s.url).collect::<Vec<_>>()
    );
    for url in [
        "https://www.anthropic.com/engineering",
        "https://www.anthropic.com/research",
        "https://claude.dev/",
        "https://openai.com/news/engineering/",
        "https://blog.google/innovation-and-ai/models-and-research/google-deepmind/",
        "https://metr.org/",
    ] {
        let s = keeper::store::sources::get_by_url(&db, url)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("missing seeded web source {url}"));
        assert_eq!(s.seeded, 1);
    }
    for url in [
        "https://bsky.app/profile/openai.xmirror.bot",
        "https://bsky.app/profile/anthropicai.xmirror.bot",
        "https://bsky.app/profile/addyosmanibot.bsky.social",
        "https://bsky.app/profile/langchain.bsky.social",
        "https://bsky.app/profile/addyosmani.bsky.social",
    ] {
        let s = keeper::store::sources::get_by_url(&db, url)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("missing seeded bluesky source {url}"));
        assert_eq!(s.kind, "bluesky");
        assert_eq!(s.seeded, 1);
    }
    for url in [
        "https://hn.algolia.com/?query=OpenAI",
        "https://hn.algolia.com/?query=Anthropic",
        "https://hn.algolia.com/?query=AI+agents",
    ] {
        let s = keeper::store::sources::get_by_url(&db, url)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("missing seeded HN source {url}"));
        assert_eq!(s.kind, "hn");
        assert_eq!(s.seeded, 1);
    }
    for url in [
        "https://blog.langchain.com/rss.xml",
        "https://addyosmani.com/feed.xml",
    ] {
        let s = keeper::store::sources::get_by_url(&db, url)
            .await
            .unwrap()
            .unwrap_or_else(|| panic!("missing seeded RSS source {url}"));
        assert_eq!(s.kind, "rss");
        assert_eq!(s.seeded, 1);
    }
    let custom = keeper::store::sources::get_by_url(&db, "https://custom.example/feed.xml")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(custom.name, "Custom Feed");
    assert_eq!(custom.kind, "rss");
    assert_eq!(custom.fetch_interval_minutes, 15);
    assert_eq!(
        keeper::store::meta::get(&db, "profile")
            .await
            .unwrap()
            .as_deref(),
        Some("news")
    );

    // With default-source seeding disabled, only sources.toml entries are imported
    let dir2 = tempfile::tempdir().unwrap();
    let db2 = connect(&dir2.path().join("t.db")).await.unwrap();
    migrate(&db2).await.unwrap();
    assert!(seed_news(&db2, &clock, dir2.path(), false).await.unwrap());
    assert!(keeper::store::sources::list(&db2).await.unwrap().is_empty());
}

#[tokio::test]
async fn legacy_data_dir_upgrades_to_news_sources_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    assert!(seed_assistant(&db, &clock, dir.path()).await.unwrap());
    assert!(keeper::store::sources::list(&db).await.unwrap().is_empty());
    assert_eq!(
        keeper::store::meta::get(&db, "profile")
            .await
            .unwrap()
            .as_deref(),
        Some("assistant")
    );

    // first start with the news profile imports the default sources without touching old data
    assert!(seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let list = keeper::store::sources::list(&db).await.unwrap();
    assert_eq!(
        list.len(),
        16,
        "{:?}",
        list.iter().map(|s| &s.url).collect::<Vec<_>>()
    );
    assert!(list.iter().all(|s| s.seeded == 1));
    assert_eq!(
        keeper::store::meta::get(&db, "profile")
            .await
            .unwrap()
            .as_deref(),
        Some("news")
    );
    assert_eq!(notes::list(&db).await.unwrap().len(), 3);
    assert_eq!(keeper::store::goals::list(&db).await.unwrap().len(), 3);
    let settings = keeper::news::settings::load_settings(&db).await.unwrap();
    assert_eq!(settings.digest_time, "08:00");
    assert_eq!(settings.tz_offset_minutes, 0);

    // second start is a no-op (no duplicates)
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 16);
}

#[tokio::test]
async fn existing_news_dir_does_not_reseed_deleted_sources() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    assert!(seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let list = keeper::store::sources::list(&db).await.unwrap();
    assert_eq!(list.len(), 16);
    // user deletes one web source in the UI
    let web = list
        .iter()
        .find(|s| !matches!(s.kind.as_str(), "x" | "bluesky" | "hn"))
        .unwrap()
        .clone();
    assert!(keeper::store::sources::delete(&db, &web.id).await.unwrap());
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 15);
    // simulate an older news binary (profile=news, seeded=1, but no seeded:news key)
    sqlx::query("DELETE FROM meta WHERE key IN ('seeded:news','seeded:news:free')")
        .execute(&db)
        .await
        .unwrap();
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let after = keeper::store::sources::list(&db).await.unwrap();
    assert_eq!(
        after.len(),
        15,
        "deleted web source must not come back, existing free follows kept"
    );
    assert!(after.iter().all(|s| s.id != web.id));
    assert_eq!(
        keeper::store::meta::get(&db, "seeded:news")
            .await
            .unwrap()
            .as_deref(),
        Some("1")
    );
}

#[tokio::test]
async fn existing_news_dir_gains_default_free_follows_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    assert!(seed_news(&db, &clock, dir.path(), true).await.unwrap());
    // simulate an old news install predating free follows: remove Bluesky/HN/free-RSS defaults + marker
    for src in keeper::store::sources::list(&db).await.unwrap() {
        if matches!(src.kind.as_str(), "bluesky" | "hn")
            || (src.kind == "rss"
                && matches!(
                    src.url.as_str(),
                    "https://blog.langchain.com/rss.xml" | "https://addyosmani.com/feed.xml"
                ))
        {
            keeper::store::sources::delete(&db, &src.id).await.unwrap();
        }
    }
    sqlx::query("DELETE FROM meta WHERE key='seeded:news:free'")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 6);
    // next start imports the free follows once
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let after = keeper::store::sources::list(&db).await.unwrap();
    assert_eq!(after.len(), 16);
    assert_eq!(after.iter().filter(|s| s.kind == "bluesky").count(), 5);
    assert_eq!(after.iter().filter(|s| s.kind == "hn").count(), 3);
    // a later restart never re-adds a deleted free source
    let b = after.iter().find(|s| s.kind == "bluesky").unwrap().clone();
    keeper::store::sources::delete(&db, &b.id).await.unwrap();
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 15);
}

#[tokio::test]
async fn existing_assistant_dir_does_not_reseed_deleted_notes() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    assert!(seed_assistant(&db, &clock, dir.path()).await.unwrap());
    assert_eq!(notes::list(&db).await.unwrap().len(), 3);
    // user deletes a note (raw store helper) and the DB comes from an older binary
    sqlx::query("DELETE FROM workspace_notes WHERE name='call-with-sam.md'")
        .execute(&db)
        .await
        .unwrap();
    sqlx::query("DELETE FROM meta WHERE key='seeded:assistant'")
        .execute(&db)
        .await
        .unwrap();
    assert!(!seed_assistant(&db, &clock, dir.path()).await.unwrap());
    assert_eq!(
        notes::list(&db).await.unwrap().len(),
        2,
        "deleted note must not come back"
    );
    assert_eq!(events::list(&db, None, 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn existing_news_dir_gains_metr_source_once() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    let clock = Clock::manual(t0());
    assert!(seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let metr = keeper::store::sources::get_by_url(&db, "https://metr.org/")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(metr.name, "METR");
    assert_eq!(metr.kind, "auto");
    // simulate a data dir from before METR was a default source
    keeper::store::sources::delete(&db, &metr.id).await.unwrap();
    sqlx::query("DELETE FROM meta WHERE key='seeded:news:metr'")
        .execute(&db)
        .await
        .unwrap();
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 15);
    // next start adds it once
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    let restored = keeper::store::sources::get_by_url(&db, "https://metr.org/")
        .await
        .unwrap()
        .unwrap();
    assert_eq!(restored.seeded, 1);
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 16);
    // deleting it later is not undone
    keeper::store::sources::delete(&db, &restored.id)
        .await
        .unwrap();
    assert!(!seed_news(&db, &clock, dir.path(), true).await.unwrap());
    assert_eq!(keeper::store::sources::list(&db).await.unwrap().len(), 15);
}

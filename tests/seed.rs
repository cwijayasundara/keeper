use chrono::{TimeZone, Utc};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{connect, migrate};
use keeper::runtime::scheduler::fire_due;
use keeper::seed::seed;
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
    assert!(seed(&db, &clock, dir.path()).await.unwrap());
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
    assert!(!seed(&db, &clock, dir.path()).await.unwrap());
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
    seed(&db, &clock, dir.path()).await.unwrap();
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
    seed(&db, &clock, dir.path()).await.unwrap();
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

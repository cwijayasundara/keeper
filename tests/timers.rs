use chrono::{TimeZone, Utc};
use keeper::bus::EventBus;
use keeper::db::{Db, connect, migrate};
use keeper::runtime::scheduler::fire_due;
use keeper::store::events;
use keeper::store::timers::{self, NewTimer};
use serde_json::json;

fn t0() -> chrono::DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap()
}

async fn db() -> (tempfile::TempDir, Db) {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sqlx::query("INSERT INTO sessions(id,title,created_at,last_active_at) VALUES('main','m',0,0)")
        .execute(&db)
        .await
        .unwrap();
    (dir, db)
}

fn ms(dt: chrono::DateTime<Utc>) -> i64 {
    dt.timestamp_millis()
}

fn timer(kind: &str, action: &str, fire_at: i64, cron: Option<&str>, seeded: bool) -> NewTimer {
    NewTimer {
        kind: kind.into(),
        action: action.into(),
        prompt: "do the thing".into(),
        session_id: Some("main".into()),
        fire_at,
        cron: cron.map(|s| s.to_string()),
        seeded,
        created_by_run: None,
    }
}

#[test]
fn cron_next_occurrence() {
    let at_0910 = Utc.with_ymd_and_hms(2026, 1, 1, 9, 10, 0).unwrap();
    assert_eq!(
        timers::next_cron_after("*/30 * * * *", at_0910).unwrap(),
        Utc.with_ymd_and_hms(2026, 1, 1, 9, 30, 0).unwrap()
    );
    let at_0930 = Utc.with_ymd_and_hms(2026, 1, 1, 9, 30, 0).unwrap();
    assert_eq!(
        timers::next_cron_after("*/30 * * * *", at_0930).unwrap(),
        Utc.with_ymd_and_hms(2026, 1, 1, 10, 0, 0).unwrap()
    );
    assert!(timers::next_cron_after("not a cron", at_0930).is_err());
}

#[tokio::test]
async fn followup_fires_once_after_due() {
    let (_d, db) = db().await;
    let bus = EventBus::new(64);
    let mut rx = bus.subscribe();
    timers::create(
        &db,
        timer("followup", "agent", ms(t0()) + 600_000, None, false),
        ms(t0()),
    )
    .await
    .unwrap();
    assert_eq!(fire_due(&db, &bus, ms(t0()) + 300_000).await.unwrap(), 0);
    assert_eq!(fire_due(&db, &bus, ms(t0()) + 600_000).await.unwrap(), 1);
    let evs = events::list(&db, None, 10).await.unwrap();
    assert_eq!(evs.len(), 1);
    assert_eq!(evs[0].kind, "timer");
    assert_eq!(evs[0].priority, 30);
    assert_eq!(evs[0].payload["prompt"], "do the thing");
    let t = timers::list(&db).await.unwrap().remove(0);
    assert_eq!(t.status, "done");
    assert_eq!(fire_due(&db, &bus, ms(t0()) + 700_000).await.unwrap(), 0);
    assert_eq!(events::list(&db, None, 10).await.unwrap().len(), 1);
    let mut kinds = vec![];
    while let Ok(ev) = rx.try_recv() {
        kinds.push(ev.kind);
    }
    assert!(kinds.contains(&"event_enqueued".to_string()), "{kinds:?}");
    assert!(kinds.contains(&"timer_changed".to_string()), "{kinds:?}");
}

#[tokio::test]
async fn schedule_refires_and_reschedules() {
    let (_d, db) = db().await;
    let bus = EventBus::new(64);
    timers::create(
        &db,
        timer("schedule", "dream", ms(t0()), Some("*/30 * * * *"), true),
        ms(t0()),
    )
    .await
    .unwrap();
    assert_eq!(fire_due(&db, &bus, ms(t0())).await.unwrap(), 1);
    let evs = events::list(&db, None, 10).await.unwrap();
    assert_eq!(evs[0].kind, "dream");
    assert_eq!(evs[0].priority, 40);
    let t = timers::list(&db).await.unwrap().remove(0);
    assert_eq!(t.status, "active");
    assert_eq!(
        t.fire_at,
        ms(Utc.with_ymd_and_hms(2026, 1, 1, 9, 30, 0).unwrap())
    );
    assert_eq!(t.last_fired_at, Some(ms(t0())));
}

#[tokio::test]
async fn dedupe_prevents_double_event() {
    let (_d, db) = db().await;
    let bus = EventBus::new(64);
    let fire = ms(t0()) + 60_000;
    let t = timers::create(&db, timer("followup", "agent", fire, None, false), ms(t0()))
        .await
        .unwrap();
    let dedupe = format!("timer:{}:{}", t.id, fire);
    events::enqueue(
        &db,
        events::NewEvent {
            source: "timer".into(),
            kind: "timer".into(),
            session_id: Some("main".into()),
            priority: 30,
            payload: json!({"prompt": "pre"}),
            dedupe_key: Some(dedupe),
        },
        fire,
    )
    .await
    .unwrap();
    assert_eq!(fire_due(&db, &bus, fire).await.unwrap(), 1);
    assert_eq!(events::list(&db, None, 10).await.unwrap().len(), 1);
    assert_eq!(timers::list(&db).await.unwrap()[0].status, "done");
}

#[tokio::test]
async fn cancel_stops_firing() {
    let (_d, db) = db().await;
    let bus = EventBus::new(64);
    let t = timers::create(
        &db,
        timer("followup", "agent", ms(t0()), None, false),
        ms(t0()),
    )
    .await
    .unwrap();
    assert!(timers::cancel(&db, &t.id).await.unwrap());
    assert_eq!(fire_due(&db, &bus, ms(t0()) + 1000).await.unwrap(), 0);
    assert_eq!(timers::list(&db).await.unwrap()[0].status, "cancelled");
}

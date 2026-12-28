use crate::bus::EventBus;
use crate::db::Db;
use crate::store::events::{PRIORITY_HEARTBEAT, PRIORITY_TIMER};
use crate::store::timers;
use serde_json::json;

/// Fire all due timers: enqueue an inbox event per timer and advance/cancel it.
pub async fn fire_due(db: &Db, bus: &EventBus, now: i64) -> anyhow::Result<usize> {
    let due = timers::due(db, now).await?;
    if due.is_empty() {
        return Ok(0);
    }
    let _w = crate::db::write_guard().await;
    let mut fired = 0;
    for t in due {
        // Action names map to event kinds: the default "agent" action wakes as a timer event;
        // any other action (e.g. an app's "dream") becomes a custom event kind.
        let kind = if t.action == "agent" || t.action.is_empty() {
            "timer"
        } else {
            t.action.as_str()
        };
        let priority = if t.seeded {
            PRIORITY_HEARTBEAT
        } else {
            PRIORITY_TIMER
        };
        let session_id = t.session_id.clone().or_else(|| Some("main".to_string()));
        let dedupe = Some(format!("timer:{}:{}", t.id, t.fire_at));
        let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;
        let inserted = sqlx::query(
            "INSERT INTO events(source, kind, session_id, priority, payload, dedupe_key, status, attempts, created_at)
             VALUES('timer',?,?,?,?,?,'pending',0,?)
             ON CONFLICT(dedupe_key) DO NOTHING",
        )
        .bind(kind)
        .bind(&session_id)
        .bind(priority)
        .bind(serde_json::to_string(&json!({"timer_id": t.id, "prompt": t.prompt}))?)
        .bind(&dedupe)
        .bind(now)
        .execute(&mut *tx)
        .await?;
        let new_event_id = if inserted.rows_affected() > 0 {
            Some(inserted.last_insert_rowid())
        } else {
            None
        };
        // mark_fired uses its own queries; run it on the same transactional connection.
        if t.kind == "followup" {
            sqlx::query("UPDATE timers SET status='done', last_fired_at=? WHERE id=?")
                .bind(now)
                .bind(&t.id)
                .execute(&mut *tx)
                .await?;
        } else {
            let cron = t.cron.clone().unwrap_or_default();
            let next = timers::next_cron_after(
                &cron,
                chrono::DateTime::from_timestamp_millis(now).unwrap_or_default(),
            )?;
            sqlx::query("UPDATE timers SET fire_at=?, last_fired_at=? WHERE id=?")
                .bind(next.timestamp_millis())
                .bind(now)
                .bind(&t.id)
                .execute(&mut *tx)
                .await?;
        }
        tx.commit().await?;
        if let Some(event_id) = new_event_id {
            bus.publish(
                "event_enqueued",
                json!({"event_id": event_id, "kind": kind}),
            );
        }
        bus.publish(
            "timer_changed",
            json!({"timer_id": t.id, "status": "fired"}),
        );
        fired += 1;
    }
    Ok(fired)
}

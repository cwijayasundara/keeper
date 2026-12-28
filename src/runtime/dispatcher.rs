use crate::bus::EventBus;
use crate::db::Db;
use crate::store::outbox;
use serde_json::json;

/// Deliver pending outbox messages (mark delivered) and announce each one.
pub async fn dispatch_pending(db: &Db, bus: &EventBus, now: i64) -> anyhow::Result<usize> {
    let pending = outbox::pending(db, 50).await?;
    let mut delivered = 0;
    for item in pending {
        outbox::mark_delivered(db, item.id, now).await?;
        bus.publish(
            "outbox_delivered",
            json!({"id": item.id, "session_id": item.session_id}),
        );
        delivered += 1;
    }
    Ok(delivered)
}

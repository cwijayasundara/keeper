use crate::clock::Clock;
use crate::db::Db;
use crate::policy::Policy;
use crate::store::events::{self, NewEvent, PRIORITY_NOTE};
use crate::store::timers::{self, NewTimer};
use crate::store::{memory, meta, notes, sessions};
use serde_json::json;
use std::path::Path;

const INSTRUCTIONS: &str = "You are Keeper, an always-on assistant whose goal is: nothing the user has committed to slips. You wake on events, timers and heartbeats. Only message the user when something genuinely needs their attention; otherwise end your run with an empty reply. Keep memory files (notes.md, tasks/*.md, MEMORY.md) up to date as you learn commitments. Use schedule_followup when you should check on something later. An external reminder (send_reminder) may need the user's approval.";

const HEARTBEAT: &str = "1. Review workspace notes for new commitments.\n2. Update tasks/*.md progress.\n3. If a commitment is at risk and needs a human nudge, say so briefly; otherwise stay silent.";

const NOTES_MD: &str = "# Notes about the user\n\n(preferences and corrections the agent learns)\n";

const MEMORY_MD: &str = "# Memory index\n\n- notes.md — what I've learned about the user\n- tasks/ — one file per open commitment (progress and next check)\n";

const SEED_NOTES: [(&str, &str); 3] = [
    (
        "call-with-sam.md",
        "I told Sam I'd send the pricing draft by Friday.",
    ),
    (
        "vendor-renewal.md",
        "Vendor contract renews in three weeks; decide whether to renew and tell Priya.",
    ),
    (
        "weekly-review.md",
        "Every Friday I review open loops and send the team a short summary.",
    ),
];

/// Seed the data directory with default session, memory, notes, schedules, policy and an
/// initial scan event. Idempotent via the `meta` key `seeded`.
pub async fn seed(db: &Db, clock: &Clock, data_dir: &Path) -> anyhow::Result<bool> {
    if meta::get(db, "seeded").await?.as_deref() == Some("1") {
        return Ok(false);
    }
    let now = clock.now_ms();

    let policy_path = data_dir.join("policy.toml");
    if !policy_path.exists() {
        std::fs::create_dir_all(data_dir).ok();
        std::fs::write(&policy_path, Policy::DEFAULT_TOML)?;
    }

    sessions::create_with_id(db, "main", "Keeper", now).await?;

    memory::put(db, "instructions.md", INSTRUCTIONS, None, now).await?;
    memory::put(db, "HEARTBEAT.md", HEARTBEAT, None, now).await?;
    memory::put(db, "notes.md", NOTES_MD, None, now).await?;
    memory::put(db, "MEMORY.md", MEMORY_MD, None, now).await?;

    for (name, content) in SEED_NOTES {
        notes::put(db, name, content, now).await?;
    }

    let heartbeat_cron = "*/30 * * * *";
    let heartbeat_fire = timers::next_cron_after(heartbeat_cron, clock.now())?.timestamp_millis();
    timers::create(
        db,
        NewTimer {
            kind: "schedule".into(),
            action: "agent".into(),
            prompt: "Heartbeat: follow HEARTBEAT.md to review commitments. Stay silent unless something needs the user.".into(),
            session_id: Some("main".into()),
            fire_at: heartbeat_fire,
            cron: Some(heartbeat_cron.into()),
            seeded: true,
            created_by_run: None,
        },
        now,
    )
    .await?;

    let dream_cron = "0 3 * * *";
    let dream_fire = timers::next_cron_after(dream_cron, clock.now())?.timestamp_millis();
    timers::create(
        db,
        NewTimer {
            kind: "schedule".into(),
            action: "dream".into(),
            prompt: "Nightly memory consolidation".into(),
            session_id: Some("main".into()),
            fire_at: dream_fire,
            cron: Some(dream_cron.into()),
            seeded: true,
            created_by_run: None,
        },
        now,
    )
    .await?;

    events::enqueue(
        db,
        NewEvent {
            source: "seed".into(),
            kind: "note_changed".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_NOTE,
            payload: json!({"name": "*"}),
            dedupe_key: Some("seed:initial".into()),
        },
        now,
    )
    .await?;

    meta::set(db, "seeded", "1").await?;
    Ok(true)
}

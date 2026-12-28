//! Legacy assistant-profile seeding (notes/goals/heartbeat/dream). Idempotent via meta keys.
use crate::store::notes;
use keeper_core::clock::Clock;
use keeper_core::db::Db;
use keeper_core::policy::Policy;
use keeper_core::store::events::{self, NewEvent, PRIORITY_NOTE};
use keeper_core::store::timers::{self, NewTimer};
use keeper_core::store::{memory, meta, sessions};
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

/// Seed the legacy assistant profile once. Returns `true` when this call seeded the data dir.
///
/// - fresh dir → session "Keeper", instructions/memory, notes, heartbeat/dream/weekly timers,
///   three goals and an initial `note_changed` event;
/// - existing assistant dir from an older binary (`meta.seeded = 1`, profile assistant or none) →
///   just mark `seeded:assistant` (never overwrite user data);
/// - news-profile data dir → untouched.
pub async fn seed_assistant(db: &Db, clock: &Clock, data_dir: &Path) -> anyhow::Result<bool> {
    if meta::get(db, "seeded:assistant").await?.as_deref() == Some("1") {
        return Ok(false);
    }
    let existing_profile = meta::get(db, "profile").await?;
    if existing_profile.as_deref() == Some("news") {
        return Ok(false);
    }
    let legacy_seeded = meta::get(db, "seeded").await?.as_deref() == Some("1");
    if legacy_seeded {
        meta::set(db, "profile", "assistant").await?;
        meta::set(db, "seeded:assistant", "1").await?;
        return Ok(false);
    }
    let policy_path = data_dir.join("policy.toml");
    if !policy_path.exists() {
        std::fs::create_dir_all(data_dir).ok();
        std::fs::write(&policy_path, Policy::DEFAULT_TOML)?;
    }
    let now = clock.now_ms();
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

    // Goal-oriented setup: two measurable goals (deterministic DB metrics) and a weekly review.
    let _ = crate::store::goals::create(
        db,
        crate::store::goals::NewGoal {
            title: "Nothing I've committed to slips".into(),
            description: Some("Every open commitment is tracked in tasks/*.md".into()),
            metric_key: "commitments_tracked".into(),
            target: SEED_NOTES.len() as f64,
            comparison: "gte".into(),
            horizon: Some("ongoing".into()),
        },
        now,
    )
    .await?;
    let _ = crate::store::goals::create(
        db,
        crate::store::goals::NewGoal {
            title: "Speak only when it matters".into(),
            description: Some("Prefer silent runs; the weekly review checks the ratio".into()),
            metric_key: "quiet_ratio".into(),
            target: 0.5,
            comparison: "gte".into(),
            horizon: Some("ongoing".into()),
        },
        now,
    )
    .await?;
    let _ = crate::store::goals::create(
        db,
        crate::store::goals::NewGoal {
            title: "Check-ins earn attention".into(),
            description: Some(
                "Messages the user marks as acted on should outnumber dismissed ones".into(),
            ),
            metric_key: "acted_on_ratio".into(),
            target: 0.5,
            comparison: "gte".into(),
            horizon: Some("ongoing".into()),
        },
        now,
    )
    .await?;
    let weekly_cron = "0 8 * * 5";
    let weekly_fire = timers::next_cron_after(weekly_cron, clock.now())?.timestamp_millis();
    timers::create(
        db,
        NewTimer {
            kind: "schedule".into(),
            action: "agent".into(),
            prompt: "Weekly goal review: for every active goal use list_goals and record_goal_progress to snapshot its deterministic metric, compare against the target, use revise_plan to update plans for anything off track, schedule follow-ups for at-risk commitments, and message the user only with a brief status if something needs their attention.".into(),
            session_id: Some("main".into()),
            fire_at: weekly_fire,
            cron: Some(weekly_cron.into()),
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

    meta::set(db, "profile", "assistant").await?;
    meta::set(db, "seeded", "1").await?;
    meta::set(db, "seeded:assistant", "1").await?;
    Ok(true)
}

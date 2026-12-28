use crate::db::Db;
use anyhow::Context;
use serde_json::Value;
use sqlx::FromRow;

pub const PRIORITY_HUMAN: i64 = 10;
pub const PRIORITY_RESUME: i64 = 15;
pub const PRIORITY_APPROVAL: i64 = 20;
pub const PRIORITY_TIMER: i64 = 30;
pub const PRIORITY_HEARTBEAT: i64 = 40;
pub const PRIORITY_NOTE: i64 = 50;

const MAX_ATTEMPTS: i64 = 3;

#[derive(Clone, Debug)]
pub struct NewEvent {
    pub source: String,
    pub kind: String,
    pub session_id: Option<String>,
    pub priority: i64,
    pub payload: Value,
    pub dedupe_key: Option<String>,
}

#[derive(Clone, Debug, serde::Serialize)]
pub struct Event {
    pub id: i64,
    pub source: String,
    pub kind: String,
    pub session_id: Option<String>,
    pub priority: i64,
    pub payload: Value,
    pub status: String,
    pub attempts: i64,
    pub run_id: Option<String>,
    pub created_at: i64,
    pub claimed_at: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct ClaimedBatch {
    pub session_id: String,
    /// The run row is created inside the claim transaction so a second worker can never start a
    /// second run for the same session.
    pub run_id: String,
    pub events: Vec<Event>,
}

#[derive(FromRow)]
struct EventRow {
    id: i64,
    source: String,
    kind: String,
    session_id: Option<String>,
    priority: i64,
    payload: String,
    status: String,
    attempts: i64,
    run_id: Option<String>,
    created_at: i64,
    claimed_at: Option<i64>,
}

impl EventRow {
    fn into_event(self) -> anyhow::Result<Event> {
        let payload: Value = serde_json::from_str(&self.payload)
            .with_context(|| format!("event {} has invalid payload json", self.id))?;
        Ok(Event {
            id: self.id,
            source: self.source,
            kind: self.kind,
            session_id: self.session_id,
            priority: self.priority,
            payload,
            status: self.status,
            attempts: self.attempts,
            run_id: self.run_id,
            created_at: self.created_at,
            claimed_at: self.claimed_at,
        })
    }
}

pub fn priority_for(kind: &str) -> i64 {
    match kind {
        "message" => PRIORITY_HUMAN,
        "resume" => PRIORITY_RESUME,
        "approval_decision" => PRIORITY_APPROVAL,
        "timer" => PRIORITY_TIMER,
        "heartbeat" => PRIORITY_HEARTBEAT,
        _ => PRIORITY_NOTE,
    }
}

/// Enqueue an event. Returns `None` when a dedupe_key collides with an existing row.
pub async fn enqueue(db: &Db, ev: NewEvent, now: i64) -> anyhow::Result<Option<i64>> {
    let _w = crate::db::write_guard().await;
    let payload = serde_json::to_string(&ev.payload)?;
    let res = sqlx::query(
        "INSERT INTO events(source, kind, session_id, priority, payload, dedupe_key, status, attempts, created_at)
         VALUES(?,?,?,?,?,?,'pending',0,?)
         ON CONFLICT(dedupe_key) DO NOTHING",
    )
    .bind(&ev.source)
    .bind(&ev.kind)
    .bind(&ev.session_id)
    .bind(ev.priority)
    .bind(payload)
    .bind(&ev.dedupe_key)
    .bind(now)
    .execute(db)
    .await?;
    if res.rows_affected() == 0 {
        return Ok(None);
    }
    Ok(Some(res.last_insert_rowid()))
}

/// Claim the highest-priority free session's pending events as one batch, creating its run row
/// atomically (so busy/awaiting-approval/one-active-run invariants hold across worker tasks).
///
/// Selection happens in SQL (indexed) rather than by loading every pending event: with thousands
/// of queued sessions each claim stays O(log n) instead of O(n).
pub async fn claim_batch(db: &Db, now: i64) -> anyhow::Result<Option<ClaimedBatch>> {
    let _w = crate::db::write_guard().await;
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;

    // Best session that has claimable pending events: not busy with a running run, and if it has
    // an undecided approval, only its approval_decision event is claimable.
    let candidate: Option<(String, i64, i64)> = sqlx::query_as(
        "SELECT e.session_id, MIN(e.priority), MIN(e.id)
         FROM events e
         WHERE e.status='pending' AND e.attempts < ? AND e.session_id IS NOT NULL
           AND NOT EXISTS (SELECT 1 FROM runs r WHERE r.session_id = e.session_id AND r.status='running')
           AND (e.kind = 'approval_decision'
                OR NOT EXISTS (SELECT 1 FROM approvals a WHERE a.session_id = e.session_id AND a.status='pending'))
         GROUP BY e.session_id
         ORDER BY MIN(e.priority) ASC, MIN(e.id) ASC
         LIMIT 1",
    )
    .bind(MAX_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await?;

    // Sessions not yet assigned (NULL) form their own candidate group.
    let null_candidate: Option<(Option<i64>, Option<i64>)> = sqlx::query_as(
        "SELECT MIN(priority), MIN(id) FROM events
         WHERE status='pending' AND attempts < ? AND session_id IS NULL",
    )
    .bind(MAX_ATTEMPTS)
    .fetch_optional(&mut *tx)
    .await?;
    let null_tuple = match null_candidate {
        Some((Some(p), Some(id))) => Some((p, id)),
        _ => None,
    };

    let chosen: Option<Option<String>> = match (&candidate, null_tuple) {
        (None, None) => None,
        (Some((sid, _, _)), None) => Some(Some(sid.clone())),
        (None, Some(_)) => Some(None),
        (Some((sid, p, id)), Some((np, nid))) => {
            if (np, nid) < (*p, *id) {
                Some(None)
            } else {
                Some(Some(sid.clone()))
            }
        }
    };
    let Some(key) = chosen else {
        return Ok(None);
    };

    let session_id = match key {
        Some(sid) => sid,
        None => {
            let first: Option<(i64, String)> = sqlx::query_as(
                "SELECT id, payload FROM events
                 WHERE status='pending' AND attempts < ? AND session_id IS NULL
                 ORDER BY priority ASC, id ASC LIMIT 1",
            )
            .bind(MAX_ATTEMPTS)
            .fetch_optional(&mut *tx)
            .await?;
            let Some((_, payload_text)) = first else {
                return Ok(None);
            };
            let payload: Value = serde_json::from_str(&payload_text).unwrap_or(Value::Null);
            let title_text = payload
                .get("text")
                .and_then(|v| v.as_str())
                .unwrap_or("New thread");
            let title: String = title_text.chars().take(60).collect();
            let title = if title.trim().is_empty() {
                "New thread".to_string()
            } else {
                title
            };
            let new_id = uuid::Uuid::new_v4().to_string();
            sqlx::query(
                "INSERT INTO sessions(id, title, created_at, last_active_at) VALUES(?,?,?,?)",
            )
            .bind(&new_id)
            .bind(&title)
            .bind(now)
            .bind(now)
            .execute(&mut *tx)
            .await?;
            sqlx::query(
                "UPDATE events SET session_id=? WHERE session_id IS NULL AND status='pending'",
            )
            .bind(&new_id)
            .execute(&mut *tx)
            .await?;
            new_id
        }
    };

    let only_decisions: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM approvals WHERE session_id=? AND status='pending')",
    )
    .bind(&session_id)
    .fetch_one(&mut *tx)
    .await?;

    let rows: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, kind, source FROM events
         WHERE status='pending' AND attempts < ? AND session_id = ?
         ORDER BY priority ASC, id ASC",
    )
    .bind(MAX_ATTEMPTS)
    .bind(&session_id)
    .fetch_all(&mut *tx)
    .await?;

    let allowed: Vec<(i64, String, String)> = rows
        .into_iter()
        .filter(|(_, kind, _)| only_decisions == 0 || kind == "approval_decision")
        .collect();

    // Interactive fast path: pending human messages run as their own batch first, never merged
    // with queued timers/resumes; approval decisions ride along to resolve a deferred tool call.
    let human: Vec<(i64, String, String)> = allowed
        .iter()
        .filter(|(_, kind, source)| {
            kind == "approval_decision" || (kind == "message" && source == "human")
        })
        .cloned()
        .collect();
    let has_human = human
        .iter()
        .any(|(_, kind, source)| kind == "message" && source == "human");
    let chosen_rows = if has_human { human } else { allowed };
    if chosen_rows.is_empty() {
        return Ok(None);
    }

    let kinds: Vec<&str> = chosen_rows.iter().map(|(_, k, _)| k.as_str()).collect();
    let trigger = if kinds
        .iter()
        .any(|k| *k == "approval_decision" || *k == "resume")
    {
        "resume"
    } else if kinds.len() == 1
        && !matches!(kinds[0], "message" | "timer" | "heartbeat" | "note_changed")
    {
        // Single custom event kind (e.g. an app trigger like "dream"): keep it as the run trigger.
        kinds[0]
    } else {
        "event"
    };

    let run_id = uuid::Uuid::new_v4().to_string();
    sqlx::query(
        "INSERT INTO runs(id, session_id, trigger, status, started_at) VALUES(?,?,?,'running',?)",
    )
    .bind(&run_id)
    .bind(&session_id)
    .bind(trigger)
    .bind(now)
    .execute(&mut *tx)
    .await?;

    for (id, _, _) in &chosen_rows {
        sqlx::query(
            "UPDATE events SET status='claimed', attempts = attempts + 1, claimed_at=?, run_id=? WHERE id=?",
        )
        .bind(now)
        .bind(&run_id)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }

    let mut events = Vec::with_capacity(chosen_rows.len());
    for (id, _, _) in &chosen_rows {
        let row: EventRow = sqlx::query_as(
            "SELECT id, source, kind, session_id, priority, payload, status, attempts, run_id, created_at, claimed_at FROM events WHERE id=?",
        )
        .bind(id)
        .fetch_one(&mut *tx)
        .await?;
        events.push(row.into_event()?);
    }

    tx.commit().await?;
    Ok(Some(ClaimedBatch {
        session_id,
        run_id,
        events,
    }))
}

pub async fn mark_done(db: &Db, ids: &[i64]) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    for id in ids {
        sqlx::query("UPDATE events SET status='done' WHERE id=?")
            .bind(id)
            .execute(db)
            .await?;
    }
    Ok(())
}

/// Mark all currently claimed events of a session done (used by crash recovery).
pub async fn mark_done_for_session(db: &Db, session_id: &str) -> anyhow::Result<u64> {
    let _w = crate::db::write_guard().await;
    let res =
        sqlx::query("UPDATE events SET status='done' WHERE status='claimed' AND session_id=?")
            .bind(session_id)
            .execute(db)
            .await?;
    Ok(res.rows_affected())
}

pub async fn release_retry_or_fail(db: &Db, ids: &[i64], now: i64) -> anyhow::Result<()> {
    let _w = crate::db::write_guard().await;
    for id in ids {
        // A run whose batch could not be processed is finished here so the session is not left
        // busy forever.
        sqlx::query(
            "UPDATE runs SET status='failed', outcome='failed', error='worker_error', ended_at=?
             WHERE status='running' AND id = (SELECT run_id FROM events WHERE id=?)",
        )
        .bind(now)
        .bind(id)
        .execute(db)
        .await?;
        sqlx::query(
            "UPDATE events SET status = CASE WHEN attempts >= ? THEN 'failed' ELSE 'pending' END,
                    claimed_at = NULL WHERE id=?",
        )
        .bind(MAX_ATTEMPTS)
        .bind(id)
        .execute(db)
        .await?;
    }
    Ok(())
}

pub async fn list(db: &Db, status: Option<&str>, limit: i64) -> anyhow::Result<Vec<Event>> {
    let rows: Vec<EventRow> = if let Some(status) = status {
        sqlx::query_as("SELECT id, source, kind, session_id, priority, payload, status, attempts, run_id, created_at, claimed_at FROM events WHERE status=? ORDER BY id DESC LIMIT ?")
        .bind(status)
        .bind(limit)
        .fetch_all(db)
        .await?
    } else {
        sqlx::query_as("SELECT id, source, kind, session_id, priority, payload, status, attempts, run_id, created_at, claimed_at FROM events ORDER BY id DESC LIMIT ?")
        .bind(limit)
        .fetch_all(db)
        .await?
    };
    rows.into_iter().map(EventRow::into_event).collect()
}

/// True when the session has a pending human message that is not part of the current run.
pub async fn has_pending_human_message(db: &Db, session_id: &str) -> anyhow::Result<bool> {
    let found: i64 = sqlx::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM events WHERE session_id=? AND status='pending' AND kind='message' AND source='human' AND attempts < ?)",
    )
    .bind(session_id)
    .bind(MAX_ATTEMPTS)
    .fetch_one(db)
    .await?;
    Ok(found != 0)
}

/// Requeue a failed (dead-lettered) event for another attempt. Returns false when the event is
/// missing or is not in the `failed` state.
pub async fn requeue_failed(db: &Db, id: i64, now: i64) -> anyhow::Result<bool> {
    let _w = crate::db::write_guard().await;
    let res = sqlx::query(
        "UPDATE events SET status='pending', attempts=0, claimed_at=NULL, run_id=NULL, created_at=?
         WHERE id=? AND status='failed'",
    )
    .bind(now)
    .bind(id)
    .execute(db)
    .await?;
    Ok(res.rows_affected() > 0)
}

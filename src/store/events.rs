use crate::db::Db;
use anyhow::Context;
use serde_json::Value;
use sqlx::FromRow;
use std::collections::HashMap;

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

/// Claim the highest-priority free session's pending events as one batch.
pub async fn claim_batch(db: &Db, now: i64) -> anyhow::Result<Option<ClaimedBatch>> {
    let mut tx = db.begin_with("BEGIN IMMEDIATE").await?;

    let rows: Vec<EventRow> = sqlx::query_as(
        "SELECT id, source, kind, session_id, priority, payload, status, attempts, run_id, created_at, claimed_at FROM events WHERE status='pending' AND attempts < ?",
    )
    .bind(MAX_ATTEMPTS)
    .fetch_all(&mut *tx)
    .await?;

    if rows.is_empty() {
        return Ok(None);
    }

    let busy: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT session_id FROM runs WHERE status='running'")
            .fetch_all(&mut *tx)
            .await?;

    // Sessions with an undecided approval only accept their approval_decision event; everything
    // else for that session waits until the resume run finishes.
    let awaiting: Vec<String> =
        sqlx::query_scalar("SELECT DISTINCT session_id FROM approvals WHERE status='pending'")
            .fetch_all(&mut *tx)
            .await?;

    let mut groups: HashMap<Option<String>, (i64, i64)> = HashMap::new();
    for r in &rows {
        if let Some(sid) = &r.session_id {
            if busy.contains(sid) {
                continue;
            }
            if awaiting.contains(sid) && r.kind != "approval_decision" {
                continue;
            }
        }
        let entry = groups
            .entry(r.session_id.clone())
            .or_insert((r.priority, r.id));
        if r.priority < entry.0 || (r.priority == entry.0 && r.id < entry.1) {
            *entry = (r.priority, r.id);
        }
    }

    let best = groups.into_iter().min_by_key(|(_, (p, id))| (*p, *id));
    let Some((key, _)) = best else {
        return Ok(None);
    };

    let session_id = match key {
        Some(sid) => sid,
        None => {
            let first = rows
                .iter()
                .filter(|r| r.session_id.is_none())
                .min_by_key(|r| (r.priority, r.id))
                .unwrap();
            let payload: Value = serde_json::from_str(&first.payload).unwrap_or(Value::Null);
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

    let only_decisions = awaiting.contains(&session_id);
    let candidates: Vec<(i64, String, String)> = sqlx::query_as(
        "SELECT id, kind, source FROM events
         WHERE status='pending' AND attempts < ? AND session_id = ?
         ORDER BY priority ASC, id ASC",
    )
    .bind(MAX_ATTEMPTS)
    .bind(&session_id)
    .fetch_all(&mut *tx)
    .await?;
    let allowed: Vec<(i64, String, String)> = candidates
        .into_iter()
        .filter(|(_, kind, _)| !only_decisions || kind == "approval_decision")
        .collect();
    // Interactive fast path: pending human messages run as their own batch first, never merged
    // with queued timers/resumes, so the user gets the model's full attention. Approval decisions
    // ride along (they only resolve the pending tool call before the message is handled).
    let human: Vec<i64> = allowed
        .iter()
        .filter(|(_, kind, source)| {
            kind == "approval_decision" || (kind == "message" && source == "human")
        })
        .map(|(id, _, _)| *id)
        .collect();
    let has_human = human.iter().any(|id| {
        allowed
            .iter()
            .any(|(i, kind, source)| i == id && kind == "message" && source == "human")
    });
    let ids: Vec<i64> = if has_human {
        human
    } else {
        allowed.iter().map(|(id, _, _)| *id).collect()
    };

    for id in &ids {
        sqlx::query(
            "UPDATE events SET status='claimed', attempts = attempts + 1, claimed_at=? WHERE id=?",
        )
        .bind(now)
        .bind(id)
        .execute(&mut *tx)
        .await?;
    }

    let mut events = Vec::with_capacity(ids.len());
    for id in &ids {
        let row: EventRow = sqlx::query_as("SELECT id, source, kind, session_id, priority, payload, status, attempts, run_id, created_at, claimed_at FROM events WHERE id=?")
            .bind(id)
            .fetch_one(&mut *tx)
            .await?;
        events.push(row.into_event()?);
    }

    tx.commit().await?;
    Ok(Some(ClaimedBatch { session_id, events }))
}

pub async fn mark_done(db: &Db, ids: &[i64]) -> anyhow::Result<()> {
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
    let res =
        sqlx::query("UPDATE events SET status='done' WHERE status='claimed' AND session_id=?")
            .bind(session_id)
            .execute(db)
            .await?;
    Ok(res.rows_affected())
}

pub async fn release_retry_or_fail(db: &Db, ids: &[i64]) -> anyhow::Result<()> {
    for id in ids {
        sqlx::query(
            "UPDATE events SET status = CASE WHEN attempts >= ? THEN 'failed' ELSE 'pending' END,
                    run_id = NULL, claimed_at = NULL WHERE id=?",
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

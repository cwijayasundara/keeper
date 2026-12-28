use crate::api::RequestId;
use crate::auth::Actor;
use crate::db::Db;
use crate::metrics::Metrics;
use crate::model::{ChatMessage, Role};
use crate::runtime::{AppState, kill_switch_enabled};
use crate::store::events::{self, NewEvent};
use crate::store::goals as goals_store;
use crate::store::runs;
use crate::store::{
    approvals, audit, digests, feedback, memory, news_items, notes, outbox, reminders, sessions,
    sources, timers,
};
use axum::Extension;
use axum::Json;
use axum::body::Bytes;
use axum::extract::{Path, Query, State};
use axum::http::{HeaderMap, HeaderName, HeaderValue, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use chrono::Duration;
use futures_util::stream;
use serde::Deserialize;
use serde_json::{Value, json};
use std::convert::Infallible;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio_stream::StreamExt;
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::wrappers::errors::BroadcastStreamRecvError;

pub struct ApiError {
    status: StatusCode,
    message: String,
    retry_after: Option<u64>,
}

impl ApiError {
    fn bad(msg: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::BAD_REQUEST,
            message: msg.into(),
            retry_after: None,
        }
    }
    fn not_found(msg: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::NOT_FOUND,
            message: msg.into(),
            retry_after: None,
        }
    }
    fn conflict(msg: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::CONFLICT,
            message: msg.into(),
            retry_after: None,
        }
    }
    fn unauthorized(msg: impl Into<String>) -> ApiError {
        ApiError {
            status: StatusCode::UNAUTHORIZED,
            message: msg.into(),
            retry_after: None,
        }
    }
    fn too_many(msg: impl Into<String>, retry_after_secs: u64) -> ApiError {
        ApiError {
            status: StatusCode::TOO_MANY_REQUESTS,
            message: msg.into(),
            retry_after: Some(retry_after_secs.max(1)),
        }
    }
}

impl From<anyhow::Error> for ApiError {
    fn from(e: anyhow::Error) -> Self {
        ApiError {
            status: StatusCode::INTERNAL_SERVER_ERROR,
            message: e.to_string(),
            retry_after: None,
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut resp = (self.status, Json(json!({"error": self.message}))).into_response();
        if let Some(secs) = self.retry_after {
            resp.headers_mut().insert(
                header::RETRY_AFTER,
                HeaderValue::from_str(&secs.to_string()).unwrap_or(HeaderValue::from_static("1")),
            );
        }
        resp
    }
}

async fn count(db: &Db, sql: &'static str) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar(sql).fetch_one(db).await?)
}

pub async fn health(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({"ok": true, "now": state.clock.now_ms(), "auth_required": state.auth.enabled()}))
}

pub async fn healthz() -> Json<Value> {
    Json(json!({"ok": true}))
}

pub async fn readyz(State(state): State<Arc<AppState>>) -> Response {
    let ready: anyhow::Result<i64> = async {
        sqlx::query_scalar::<_, i64>("SELECT 1")
            .fetch_one(&state.db)
            .await?;
        let version: Option<String> =
            sqlx::query_scalar("SELECT value FROM meta WHERE key='schema_version'")
                .fetch_optional(&state.db)
                .await?;
        Ok(version.and_then(|v| v.parse().ok()).unwrap_or(0))
    }
    .await;
    match ready {
        Ok(version) if version >= crate::db::SCHEMA_VERSION => (
            StatusCode::OK,
            Json(json!({"ok": true, "schema_version": version})),
        )
            .into_response(),
        Ok(version) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok": false, "error": format!("schema not migrated (v{version})")})),
        )
            .into_response(),
        Err(e) => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"ok": false, "error": format!("database unavailable: {e}")})),
        )
            .into_response(),
    }
}

async fn audit_log(
    state: &AppState,
    actor: &Actor,
    request_id: &RequestId,
    action: &str,
    target: &str,
    detail: Value,
) {
    if let Err(e) = audit::record(
        &state.db,
        &actor.name,
        action,
        target,
        detail,
        Some(&request_id.0),
        state.clock.now_ms(),
    )
    .await
    {
        tracing::warn!(error = %e, action, "failed to write audit log entry");
    }
}

pub async fn sessions_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let list = sessions::list(&state.db).await?;
    Ok(Json(json!(list)))
}

#[derive(Deserialize)]
pub struct CreateSessionBody {
    title: Option<String>,
}

pub async fn sessions_create(
    State(state): State<Arc<AppState>>,
    Json(body): Json<CreateSessionBody>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let title = body.title.unwrap_or_else(|| "New thread".to_string());
    let s = sessions::create(&state.db, &title, now).await?;
    state
        .bus
        .publish("session_created", json!({"session_id": s.id}));
    Ok(Json(json!(s)))
}

pub async fn session_get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(session) = sessions::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("session not found: {id}")));
    };
    let messages = sessions::all_messages(&state.db, &id).await?;
    let pending_approval = approvals::pending_for_session(&state.db, &id).await?;
    let active_run = runs::running_for_session(&state.db, &id).await?;
    Ok(Json(json!({
        "session": session,
        "messages": messages,
        "pending_approval": pending_approval,
        "active_run": active_run,
    })))
}

#[derive(Deserialize)]
pub struct MessageBody {
    text: String,
}

pub async fn post_message(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
    Json(body): Json<MessageBody>,
) -> Result<Json<Value>, ApiError> {
    if body.text.trim().is_empty() {
        return Err(ApiError::bad("text must not be empty"));
    }
    if sessions::get(&state.db, &id).await?.is_none() {
        return Err(ApiError::not_found(format!("session not found: {id}")));
    }
    if let Err(retry_after) = state.rate.check(
        &actor.name,
        state.policy.budgets.max_messages_per_min_per_actor,
    ) {
        return Err(ApiError::too_many(
            format!(
                "rate limit exceeded for actor '{}'; retry in {retry_after}s",
                actor.name
            ),
            retry_after,
        ));
    }
    let now = state.clock.now_ms();
    let event_id = events::enqueue(
        &state.db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some(id.clone()),
            priority: events::PRIORITY_HUMAN,
            payload: json!({"text": body.text}),
            dedupe_key: None,
        },
        now,
    )
    .await?;
    if let Some(ev_id) = event_id {
        state.bus.publish(
            "event_enqueued",
            json!({"event_id": ev_id, "kind": "message", "session_id": id}),
        );
    }
    tracing::info!(session = %id, event_id = ?event_id, actor = %actor.name, "message accepted into inbox");
    audit_log(
        &state,
        &actor,
        &rid,
        "message.posted",
        &id,
        json!({"event_id": event_id}),
    )
    .await;
    state.notify_work();
    Ok(Json(json!({"event_id": event_id})))
}

pub async fn approvals_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let list = match q.get("status").map(|s| s.as_str()) {
        Some("pending") => approvals::pending(&state.db).await?,
        _ => approvals::list_all(&state.db, 200).await?,
    };
    Ok(Json(json!(list)))
}

#[derive(Deserialize)]
pub struct DecisionBody {
    decision: String,
}

pub async fn approval_decide(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
    Json(body): Json<DecisionBody>,
) -> Result<Json<Value>, ApiError> {
    if approvals::get(&state.db, &id).await?.is_none() {
        return Err(ApiError::not_found(format!("approval not found: {id}")));
    }
    if body.decision != "approved" && body.decision != "denied" {
        return Err(ApiError::bad("decision must be 'approved' or 'denied'"));
    }
    let now = state.clock.now_ms();
    let approval =
        match approvals::decide_by(&state.db, &id, &body.decision, Some(&actor.name), now).await {
            Ok(a) => a,
            Err(e) => return Err(ApiError::conflict(e.to_string())),
        };
    audit_log(
        &state,
        &actor,
        &rid,
        "approval.decided",
        &id,
        json!({"decision": body.decision, "tool": approval.tool}),
    )
    .await;
    if let Err(e) = feedback::record(
        &state.db,
        Some(&actor.name),
        "approval_decision",
        Some(&approval.tool),
        json!({"approval_id": id, "decision": body.decision, "run_id": approval.run_id}),
        now,
    )
    .await
    {
        tracing::warn!(error = %e, "failed to record approval feedback");
    }
    let event_id = events::enqueue(
        &state.db,
        NewEvent {
            source: "human".into(),
            kind: "approval_decision".into(),
            session_id: Some(approval.session_id.clone()),
            priority: events::PRIORITY_APPROVAL,
            payload: json!({"approval_id": id, "decision": body.decision}),
            dedupe_key: None,
        },
        now,
    )
    .await?;
    tracing::info!(approval_id = %id, decision = %body.decision, "approval decided");
    state.bus.publish(
        "approval_decided",
        json!({"approval_id": id, "decision": body.decision}),
    );
    if let Some(ev_id) = event_id {
        state.bus.publish(
            "event_enqueued",
            json!({"event_id": ev_id, "kind": "approval_decision", "session_id": approval.session_id}),
        );
    }
    state.notify_work();
    Ok(Json(json!({"ok": true, "approval": approval})))
}

pub async fn outbox_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(50);
    let status = q.get("status").map(|s| s.as_str()).unwrap_or("delivered");
    let list = match status {
        "all" => outbox::list(&state.db, limit).await?,
        other => outbox::list_by_status(&state.db, other, limit).await?,
    };
    Ok(Json(json!(list)))
}

pub async fn runs_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(50);
    let list = runs::list(&state.db, limit).await?;
    Ok(Json(json!(list)))
}

pub async fn run_get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(run) = runs::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("run not found: {id}")));
    };
    let steps = runs::steps(&state.db, &id).await?;
    Ok(Json(json!({"run": run, "steps": steps})))
}

pub async fn timers_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(timers::list(&state.db).await?)))
}

#[derive(Deserialize)]
pub struct TimerBody {
    prompt: String,
    cron: Option<String>,
    in_minutes: Option<i64>,
    action: Option<String>,
    session_id: Option<String>,
}

pub async fn timer_create(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<TimerBody>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let action = body.action.unwrap_or_else(|| "agent".to_string());
    if action != "agent" && action != "dream" {
        return Err(ApiError::bad("action must be 'agent' or 'dream'"));
    }
    let session_id = Some(body.session_id.unwrap_or_else(|| "main".to_string()));
    let new_timer = match (body.cron, body.in_minutes) {
        (Some(cron), None) => {
            let next = timers::next_cron_after(&cron, state.clock.now())
                .map_err(|e| ApiError::bad(e.to_string()))?;
            timers::NewTimer {
                kind: "schedule".into(),
                action,
                prompt: body.prompt,
                session_id,
                fire_at: next.timestamp_millis(),
                cron: Some(cron),
                seeded: false,
                created_by_run: None,
            }
        }
        (None, Some(minutes)) if minutes >= 1 => timers::NewTimer {
            kind: "followup".into(),
            action,
            prompt: body.prompt,
            session_id,
            fire_at: now + minutes * 60_000,
            cron: None,
            seeded: false,
            created_by_run: None,
        },
        _ => {
            return Err(ApiError::bad(
                "provide exactly one of cron (recurring) or in_minutes >= 1",
            ));
        }
    };
    let t = timers::create(&state.db, new_timer, now).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "timer.created",
        &t.id,
        json!({"kind": t.kind, "action": t.action}),
    )
    .await;
    state.bus.publish(
        "timer_changed",
        json!({"timer_id": t.id, "status": "created"}),
    );
    Ok(Json(json!(t)))
}

pub async fn timer_cancel(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let cancelled = timers::cancel(&state.db, &id).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "timer.cancelled",
        &id,
        json!({"cancelled": cancelled}),
    )
    .await;
    if cancelled {
        state.bus.publish(
            "timer_changed",
            json!({"timer_id": id, "status": "cancelled"}),
        );
    }
    Ok(Json(json!({"cancelled": cancelled})))
}

pub async fn memory_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(memory::list(&state.db).await?)))
}

pub async fn memory_file_get(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let path = q
        .get("path")
        .ok_or_else(|| ApiError::bad("path is required"))?;
    if !memory::valid_path(path) {
        return Err(ApiError::bad(format!("invalid memory path: {path}")));
    }
    match memory::get(&state.db, path).await? {
        Some(f) => Ok(Json(json!(f))),
        None => Err(ApiError::not_found(format!(
            "memory file not found: {path}"
        ))),
    }
}

#[derive(Deserialize)]
pub struct MemoryPutBody {
    path: String,
    content: String,
}

pub async fn memory_file_put(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<MemoryPutBody>,
) -> Result<Json<Value>, ApiError> {
    if !memory::valid_path(&body.path) {
        return Err(ApiError::bad(format!("invalid memory path: {}", body.path)));
    }
    let now = state.clock.now_ms();
    let previous = memory::get(&state.db, &body.path).await?;
    let f = memory::put(&state.db, &body.path, &body.content, None, now).await?;
    if let Some(prev) = previous
        && prev.content != body.content
    {
        // User edits are corrections: feed them to dreaming so preferences are learned.
        let clip = |t: &str| t.chars().take(300).collect::<String>();
        if let Err(e) = feedback::record(
            &state.db,
            Some(&actor.name),
            "memory_edit",
            Some(&body.path),
            json!({"old": clip(&prev.content), "new": clip(&body.content)}),
            now,
        )
        .await
        {
            tracing::warn!(error = %e, "failed to record memory edit feedback");
        }
    }
    audit_log(
        &state,
        &actor,
        &rid,
        "memory.written",
        &f.path,
        json!({"version": f.version}),
    )
    .await;
    state.bus.publish("memory_changed", json!({"path": f.path}));
    Ok(Json(json!(f)))
}

pub async fn memory_versions(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let path = q
        .get("path")
        .ok_or_else(|| ApiError::bad("path is required"))?;
    if !memory::valid_path(path) {
        return Err(ApiError::bad(format!("invalid memory path: {path}")));
    }
    Ok(Json(json!(memory::versions(&state.db, path).await?)))
}

pub async fn memory_version_get(
    State(state): State<Arc<AppState>>,
    Path(version): Path<i64>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let path = q
        .get("path")
        .ok_or_else(|| ApiError::bad("path is required"))?;
    if !memory::valid_path(path) {
        return Err(ApiError::bad(format!("invalid memory path: {path}")));
    }
    let versions = memory::versions(&state.db, path).await?;
    match versions.into_iter().find(|v| v.version == version) {
        Some(v) => Ok(Json(json!(v))),
        None => Err(ApiError::not_found(format!(
            "version {version} not found for {path}"
        ))),
    }
}

pub async fn notes_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    Ok(Json(json!(notes::list(&state.db).await?)))
}

pub async fn note_get(
    State(state): State<Arc<AppState>>,
    Path(name): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !notes::valid_name(&name) {
        return Err(ApiError::bad(format!("invalid note name: {name}")));
    }
    match notes::get(&state.db, &name).await? {
        Some(content) => Ok(Json(json!({"name": name, "content": content}))),
        None => Err(ApiError::not_found(format!("note not found: {name}"))),
    }
}

#[derive(Deserialize)]
pub struct NotePutBody {
    content: String,
}

pub async fn note_put(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(name): Path<String>,
    Json(body): Json<NotePutBody>,
) -> Result<Json<Value>, ApiError> {
    if !notes::valid_name(&name) {
        return Err(ApiError::bad(format!("invalid note name: {name}")));
    }
    let now = state.clock.now_ms();
    let changed = notes::put(&state.db, &name, &body.content, now).await?;
    if changed {
        if sessions::get(&state.db, "main").await?.is_none() {
            sessions::create_with_id(&state.db, "main", "Keeper", now).await?;
        }
        let event_id = events::enqueue(
            &state.db,
            NewEvent {
                source: "webhook".into(),
                kind: "note_changed".into(),
                session_id: Some("main".into()),
                priority: events::PRIORITY_NOTE,
                payload: json!({"name": name}),
                dedupe_key: None,
            },
            now,
        )
        .await?;
        state.bus.publish("note_changed", json!({"name": name}));
        if let Some(id) = event_id {
            state.bus.publish(
                "event_enqueued",
                json!({"event_id": id, "kind": "note_changed", "session_id": "main"}),
            );
        }
        audit_log(&state, &actor, &rid, "note.updated", &name, json!({})).await;
        state.notify_work();
    }
    Ok(Json(json!({"changed": changed})))
}

pub async fn events_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(100);
    let status = q
        .get("status")
        .map(|s| s.as_str())
        .filter(|s| !s.is_empty());
    Ok(Json(json!(events::list(&state.db, status, limit).await?)))
}

#[derive(Deserialize)]
pub struct EventBody {
    source: Option<String>,
    kind: String,
    session_id: Option<String>,
    priority: Option<i64>,
    payload: Option<Value>,
    dedupe_key: Option<String>,
}

pub async fn events_post(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    headers: HeaderMap,
    raw_body: Bytes,
) -> Result<Json<Value>, ApiError> {
    if let Some(secret) = &state.config.webhook_secret {
        let sig = headers
            .get("x-keeper-signature")
            .and_then(|v| v.to_str().ok());
        let ts = headers
            .get("x-keeper-timestamp")
            .and_then(|v| v.to_str().ok());
        if let Err(why) =
            crate::webhook::verify(secret, &raw_body, sig, ts, state.clock.now_ms(), 300)
        {
            tracing::warn!(error = %why, "rejected webhook with invalid signature");
            return Err(ApiError::unauthorized(why));
        }
    }
    let body: EventBody = serde_json::from_slice(&raw_body)
        .map_err(|e| ApiError::bad(format!("invalid event JSON: {e}")))?;
    let payload = body
        .payload
        .ok_or_else(|| ApiError::bad("payload is required"))?;
    let kind = body.kind;
    let priority = body.priority.unwrap_or_else(|| events::priority_for(&kind));
    let event_id = events::enqueue(
        &state.db,
        NewEvent {
            source: body.source.unwrap_or_else(|| "webhook".into()),
            kind: kind.clone(),
            session_id: body.session_id,
            priority,
            payload,
            dedupe_key: body.dedupe_key,
        },
        state.clock.now_ms(),
    )
    .await?;
    if let Some(id) = event_id {
        state
            .bus
            .publish("event_enqueued", json!({"event_id": id, "kind": kind}));
    }
    tracing::info!(kind = %kind, event_id = ?event_id, deduped = event_id.is_none(), "event accepted via api");
    audit_log(
        &state,
        &actor,
        &rid,
        "event.posted",
        &kind,
        json!({"event_id": event_id, "deduped": event_id.is_none()}),
    )
    .await;
    state.notify_work();
    Ok(Json(
        json!({"event_id": event_id, "deduped": event_id.is_none()}),
    ))
}

pub async fn reminders_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<u32>().ok())
        .unwrap_or(50);
    Ok(Json(json!(reminders::list(&state.db, limit).await?)))
}

pub async fn control_get(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let calls = crate::policy::model_calls_last_hour(&state.db, state.clock.now_ms()).await?;
    Ok(Json(json!({
        "kill_switch": kill_switch_enabled(&state.config),
        "clock": {"now_ms": state.clock.now_ms(), "scale": state.clock.scale()},
        "policy": *state.policy.clone(),
        "provider": state.provider.name(),
        "budgets": {"model_calls_last_hour": calls},
    })))
}

#[derive(Deserialize)]
pub struct KillBody {
    enabled: bool,
}

pub async fn control_kill(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<KillBody>,
) -> Result<Json<Value>, ApiError> {
    let path = crate::runtime::kill_path(&state.config);
    if body.enabled {
        std::fs::write(&path, "1").map_err(|e| ApiError::from(anyhow::Error::new(e)))?;
    } else if path.exists() {
        std::fs::remove_file(&path).map_err(|e| ApiError::from(anyhow::Error::new(e)))?;
    }
    let enabled = kill_switch_enabled(&state.config);
    state
        .bus
        .publish("control_changed", json!({"kill_switch": enabled}));
    audit_log(
        &state,
        &actor,
        &rid,
        "control.kill",
        "kill_switch",
        json!({"enabled": enabled}),
    )
    .await;
    if !enabled {
        state.notify_work();
    }
    Ok(Json(json!({"kill_switch": enabled})))
}

#[derive(Deserialize)]
pub struct ClockBody {
    scale: Option<f64>,
    advance_ms: Option<i64>,
}

pub async fn control_clock(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<ClockBody>,
) -> Result<Json<Value>, ApiError> {
    if let Some(scale) = body.scale {
        state.clock.set_scale(scale);
    }
    if let Some(ms) = body.advance_ms {
        state.clock.advance(Duration::milliseconds(ms));
    }
    audit_log(
        &state,
        &actor,
        &rid,
        "control.clock",
        "clock",
        json!({"scale": body.scale, "advance_ms": body.advance_ms}),
    )
    .await;
    state.bus.publish("control_changed", json!({"clock": true}));
    Ok(Json(
        json!({"now_ms": state.clock.now_ms(), "scale": state.clock.scale()}),
    ))
}

pub async fn metrics(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let db = &state.db;
    Ok(Json(json!({
        "runs_total": count(db, "SELECT COUNT(*) FROM runs").await?,
        "runs_messaged": count(db, "SELECT COUNT(*) FROM runs WHERE outcome='messaged'").await?,
        "runs_quiet": count(db, "SELECT COUNT(*) FROM runs WHERE outcome='quiet'").await?,
        "runs_deferred": count(db, "SELECT COUNT(*) FROM runs WHERE outcome='deferred'").await?,
        "runs_failed": count(db, "SELECT COUNT(*) FROM runs WHERE outcome='failed'").await?,
        "runs_aborted": count(db, "SELECT COUNT(*) FROM runs WHERE status='aborted'").await?,
        "messages_delivered": count(db, "SELECT COUNT(*) FROM outbox WHERE status='delivered'").await?,
        "approvals_pending": count(db, "SELECT COUNT(*) FROM approvals WHERE status='pending'").await?,
        "approvals_decided": count(db, "SELECT COUNT(*) FROM approvals WHERE status != 'pending'").await?,
        "events_pending": count(db, "SELECT COUNT(*) FROM events WHERE status='pending'").await?,
        "events_failed": count(db, "SELECT COUNT(*) FROM events WHERE status='failed'").await?,
        "timers_active": count(db, "SELECT COUNT(*) FROM timers WHERE status='active'").await?,
    })))
}

fn goal_view(
    g: &goals_store::Goal,
    current: f64,
    latest: Option<goals_store::GoalSnapshot>,
) -> Value {
    json!({
        "id": g.id,
        "title": g.title,
        "description": g.description,
        "metric_key": g.metric_key,
        "target": g.target,
        "comparison": g.comparison,
        "horizon": g.horizon,
        "status": g.status,
        "created_at": g.created_at,
        "updated_at": g.updated_at,
        "current": current,
        "on_track": crate::goals::is_on_track(current, &g.comparison, g.target),
        "latest_snapshot": latest,
    })
}

pub async fn goals_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let goals = goals_store::list(&state.db).await?;
    let mut out = Vec::new();
    for g in goals {
        let current = crate::goals::compute_metric(&state.db, &g.metric_key, now).await?;
        let latest = goals_store::latest_snapshot(&state.db, &g.id).await?;
        out.push(goal_view(&g, current, latest));
    }
    let metrics: Vec<Value> = crate::goals::METRICS
        .iter()
        .map(|m| {
            json!({
                "key": m.key,
                "description": m.description,
                "unit": m.unit,
                "default_comparison": m.default_comparison
            })
        })
        .collect();
    Ok(Json(json!({"goals": out, "available_metrics": metrics})))
}

#[derive(Deserialize)]
pub struct GoalBody {
    title: String,
    description: Option<String>,
    metric_key: String,
    target: f64,
    comparison: Option<String>,
    horizon: Option<String>,
}

pub async fn goals_create(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<GoalBody>,
) -> Result<Json<Value>, ApiError> {
    if body.title.trim().is_empty() {
        return Err(ApiError::bad("title must not be empty"));
    }
    let Some(def) = crate::goals::metric_def(&body.metric_key) else {
        return Err(ApiError::bad(format!(
            "unknown metric '{}' (available: {})",
            body.metric_key,
            crate::goals::METRICS
                .iter()
                .map(|m| m.key)
                .collect::<Vec<_>>()
                .join(", ")
        )));
    };
    if !body.target.is_finite() {
        return Err(ApiError::bad("target must be a finite number"));
    }
    let comparison = body
        .comparison
        .unwrap_or_else(|| def.default_comparison.to_string());
    if comparison != "gte" && comparison != "lte" {
        return Err(ApiError::bad("comparison must be 'gte' or 'lte'"));
    }
    let now = state.clock.now_ms();
    let g = goals_store::create(
        &state.db,
        goals_store::NewGoal {
            title: body.title.trim().to_string(),
            description: body.description,
            metric_key: body.metric_key,
            target: body.target,
            comparison,
            horizon: body.horizon,
        },
        now,
    )
    .await?;
    let current = crate::goals::compute_metric(&state.db, &g.metric_key, now).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "goal.created",
        &g.id,
        json!({"title": g.title, "metric": g.metric_key, "target": g.target}),
    )
    .await;
    state.bus.publish("goal_changed", json!({"goal_id": g.id}));
    Ok(Json(goal_view(&g, current, None)))
}

pub async fn goal_get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(g) = goals_store::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("goal not found: {id}")));
    };
    let now = state.clock.now_ms();
    let current = crate::goals::compute_metric(&state.db, &g.metric_key, now).await?;
    let latest = goals_store::latest_snapshot(&state.db, &g.id).await?;
    let snapshots = goals_store::snapshots(&state.db, &g.id, 50).await?;
    Ok(Json(json!({
        "goal": g,
        "current": current,
        "on_track": crate::goals::is_on_track(current, &g.comparison, g.target),
        "latest_snapshot": latest,
        "snapshots": snapshots,
    })))
}

#[derive(Deserialize)]
pub struct GoalStatusBody {
    status: String,
}

pub async fn goal_status(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
    Json(body): Json<GoalStatusBody>,
) -> Result<Json<Value>, ApiError> {
    if !matches!(
        body.status.as_str(),
        "active" | "paused" | "achieved" | "abandoned"
    ) {
        return Err(ApiError::bad(
            "status must be active|paused|achieved|abandoned",
        ));
    }
    let now = state.clock.now_ms();
    if !goals_store::update_status(&state.db, &id, &body.status, now).await? {
        return Err(ApiError::not_found(format!("goal not found: {id}")));
    }
    let g = goals_store::get(&state.db, &id)
        .await?
        .ok_or_else(|| ApiError::not_found("goal"))?;
    let current = crate::goals::compute_metric(&state.db, &g.metric_key, now).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "goal.status_changed",
        &id,
        json!({"status": body.status}),
    )
    .await;
    state.bus.publish("goal_changed", json!({"goal_id": id}));
    Ok(Json(goal_view(&g, current, None)))
}

#[derive(Deserialize)]
pub struct GoalSnapshotBody {
    note: Option<String>,
}

pub async fn goal_snapshot(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
    Json(body): Json<GoalSnapshotBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(g) = goals_store::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("goal not found: {id}")));
    };
    let now = state.clock.now_ms();
    let value = crate::goals::compute_metric(&state.db, &g.metric_key, now).await?;
    let snap = goals_store::add_snapshot(
        &state.db,
        &g.id,
        value,
        json!({"metric": g.metric_key, "source": "database", "requested_by": actor.name}),
        None,
        body.note.as_deref(),
        now,
    )
    .await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "goal.snapshot_recorded",
        &id,
        json!({"value": value}),
    )
    .await;
    state.bus.publish("goal_changed", json!({"goal_id": id}));
    Ok(Json(json!({
        "value": value,
        "on_track": crate::goals::is_on_track(value, &g.comparison, g.target),
        "snapshot": snap,
    })))
}

/// Requeue a dead-lettered outbox message for another delivery round.
pub async fn outbox_retry(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    if !outbox::requeue_failed(&state.db, id).await? {
        return Err(ApiError::bad(format!(
            "message {id} not found or not in 'failed' state"
        )));
    }
    audit_log(
        &state,
        &actor,
        &rid,
        "outbox.retry",
        &id.to_string(),
        json!({}),
    )
    .await;
    state.bus.publish(
        "outbox_delivery_changed",
        json!({"id": id, "status": "pending"}),
    );
    Ok(Json(json!({"requeued": true, "id": id})))
}

#[derive(Deserialize)]
pub struct OutboxFeedbackBody {
    signal: String,
}

pub async fn outbox_feedback(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<i64>,
    Json(body): Json<OutboxFeedbackBody>,
) -> Result<Json<Value>, ApiError> {
    if body.signal != "acted" && body.signal != "dismissed" {
        return Err(ApiError::bad("signal must be 'acted' or 'dismissed'"));
    }
    let Some(item) = outbox::get(&state.db, id).await? else {
        return Err(ApiError::not_found(format!("message not found: {id}")));
    };
    if item.status != "delivered" {
        return Err(ApiError::bad(
            "only delivered messages can receive feedback",
        ));
    }
    let now = state.clock.now_ms();
    if !outbox::set_feedback(&state.db, id, &body.signal, &actor.name, now).await? {
        return Err(ApiError::bad("message could not be updated"));
    }
    if let Err(e) = feedback::record(
        &state.db,
        Some(&actor.name),
        "message_feedback",
        Some(&id.to_string()),
        json!({"signal": body.signal, "session_id": item.session_id}),
        now,
    )
    .await
    {
        tracing::warn!(error = %e, "failed to record message feedback");
    }
    audit_log(
        &state,
        &actor,
        &rid,
        "outbox.feedback",
        &id.to_string(),
        json!({"signal": body.signal}),
    )
    .await;
    state
        .bus
        .publish("outbox_feedback", json!({"id": id, "signal": body.signal}));
    let updated = outbox::get(&state.db, id)
        .await?
        .ok_or_else(|| ApiError::not_found("message"))?;
    Ok(Json(json!(updated)))
}

/// Online outcome/quality summary ("evals-lite"): run outcomes, tool error rate, approvals,
/// user engagement with proactive messages, cost and goal progress.
pub async fn evals_summary(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let db = &state.db;
    let runs_total = count(db, "SELECT COUNT(*) FROM runs").await?;
    let done = count(db, "SELECT COUNT(*) FROM runs WHERE status='done'").await?;
    let messaged = count(db, "SELECT COUNT(*) FROM runs WHERE outcome='messaged'").await?;
    let quiet = count(db, "SELECT COUNT(*) FROM runs WHERE outcome='quiet'").await?;
    let deferred = count(db, "SELECT COUNT(*) FROM runs WHERE outcome='deferred'").await?;
    let failed = count(db, "SELECT COUNT(*) FROM runs WHERE outcome='failed'").await?;
    let aborted = count(db, "SELECT COUNT(*) FROM runs WHERE status='aborted'").await?;
    let (model_calls, steps): (i64, i64) = sqlx::query_as(
        "SELECT COALESCE(SUM(model_calls),0), COALESCE(SUM(steps_count),0) FROM runs",
    )
    .fetch_one(db)
    .await
    .map_err(anyhow::Error::new)?;
    let tool_calls = count(db, "SELECT COUNT(*) FROM steps WHERE kind='tool'").await?;
    let tool_errors = count(
        db,
        "SELECT COUNT(*) FROM steps WHERE kind='tool' AND outcome='error'",
    )
    .await?;
    let tool_denied = count(
        db,
        "SELECT COUNT(*) FROM steps WHERE kind='tool' AND outcome='denied'",
    )
    .await?;
    let approvals_pending =
        count(db, "SELECT COUNT(*) FROM approvals WHERE status='pending'").await?;
    let approvals_approved =
        count(db, "SELECT COUNT(*) FROM approvals WHERE status='approved'").await?;
    let approvals_denied =
        count(db, "SELECT COUNT(*) FROM approvals WHERE status='denied'").await?;
    let delivered = count(db, "SELECT COUNT(*) FROM outbox WHERE status='delivered'").await?;
    let acted = count(db, "SELECT COUNT(*) FROM outbox WHERE feedback='acted'").await?;
    let dismissed = count(db, "SELECT COUNT(*) FROM outbox WHERE feedback='dismissed'").await?;
    let (tokens_in, tokens_out, cost_total): (i64, i64, f64) = sqlx::query_as(
        "SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(cost_usd),0.0) FROM runs",
    )
    .fetch_one(db)
    .await
    .map_err(anyhow::Error::new)?;
    let mem_files = count(db, "SELECT COUNT(*) FROM memory_files").await?;
    let mem_versions = count(db, "SELECT COUNT(*) FROM memory_versions").await?;
    let now = state.clock.now_ms();
    let mut goals_active = 0i64;
    let mut goals_on_track = 0i64;
    for g in goals_store::list(db).await? {
        if g.status != "active" {
            continue;
        }
        goals_active += 1;
        let v = crate::goals::compute_metric(db, &g.metric_key, now)
            .await
            .unwrap_or(0.0);
        if crate::goals::is_on_track(v, &g.comparison, g.target) {
            goals_on_track += 1;
        }
    }
    let ratio = |num: i64, den: i64| {
        if den > 0 {
            num as f64 / den as f64
        } else {
            0.0
        }
    };
    let usd_per_run = if runs_total > 0 {
        cost_total / runs_total as f64
    } else {
        0.0
    };
    Ok(Json(json!({
        "runs": {
            "total": runs_total, "done": done, "messaged": messaged, "quiet": quiet,
            "deferred": deferred, "failed": failed, "aborted": aborted,
            "avg_model_calls": ratio(model_calls, done), "avg_steps": ratio(steps, done),
        },
        "tools": {
            "calls": tool_calls, "errors": tool_errors, "denied": tool_denied,
            "error_rate": ratio(tool_errors, tool_calls),
        },
        "approvals": {
            "pending": approvals_pending, "approved": approvals_approved, "denied": approvals_denied,
            "approval_rate": ratio(approvals_approved, approvals_approved + approvals_denied),
        },
        "feedback": {
            "delivered": delivered, "acted": acted, "dismissed": dismissed,
            "unrated": delivered - acted - dismissed,
            "acted_on_ratio": ratio(acted, acted + dismissed),
        },
        "cost": {
            "input_tokens": tokens_in, "output_tokens": tokens_out,
            "usd_total": cost_total, "usd_per_run": usd_per_run,
        },
        "memory": {"files": mem_files, "versions": mem_versions},
        "goals": {"active": goals_active, "on_track": goals_on_track, "off_track": goals_active - goals_on_track},
    })))
}

/// Destroy a session's sandbox (next sandbox_exec recreates it from policy).
pub async fn sandbox_reset(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(session_id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(sb) = crate::sandbox::global() else {
        return Err(ApiError::bad(
            "sandbox is not configured (set KEEPER_SANDBOX_URL)",
        ));
    };
    let sandbox_id = crate::sandbox::sandbox_id_for(&session_id);
    if let Err(e) = sb.destroy(&sandbox_id).await {
        return Err(ApiError::bad(format!("sandbox destroy failed: {e}")));
    }
    audit_log(
        &state,
        &actor,
        &rid,
        "sandbox.reset",
        &session_id,
        json!({"sandbox_id": sandbox_id}),
    )
    .await;
    Ok(Json(json!({"ok": true, "sandbox_id": sandbox_id})))
}

pub async fn audit_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(100);
    Ok(Json(json!(audit::list(&state.db, limit).await?)))
}

pub async fn event_retry(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<i64>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let requeued = events::requeue_failed(&state.db, id, now).await?;
    if !requeued {
        return Err(ApiError::bad(format!(
            "event {id} not found or not in 'failed' state"
        )));
    }
    audit_log(
        &state,
        &actor,
        &rid,
        "event.retried",
        &id.to_string(),
        json!({}),
    )
    .await;
    state.bus.publish(
        "event_enqueued",
        json!({"event_id": id, "kind": "requeued"}),
    );
    state.notify_work();
    Ok(Json(json!({"requeued": true, "event_id": id})))
}

fn prom_line(out: &mut String, name: &str, help: &str, kind: &str, value: impl std::fmt::Display) {
    out.push_str(&format!(
        "# HELP {name} {help}\n# TYPE {name} {kind}\n{name} {value}\n"
    ));
}

/// Prometheus text exposition (process counters + database gauges).
pub async fn prometheus_metrics(State(state): State<Arc<AppState>>) -> Result<Response, ApiError> {
    let db = &state.db;
    let m = &state.metrics;
    let mut out = String::new();
    out.push_str("# HELP keeper_build_info Build information\n# TYPE keeper_build_info gauge\n");
    out.push_str(&format!(
        "keeper_build_info{{version=\"{}\"}} 1\n",
        env!("CARGO_PKG_VERSION")
    ));
    prom_line(
        &mut out,
        "keeper_http_requests_total",
        "HTTP requests handled",
        "counter",
        m.get(&m.http_total),
    );
    prom_line(
        &mut out,
        "keeper_http_4xx_total",
        "HTTP 4xx responses",
        "counter",
        m.get(&m.http_4xx),
    );
    prom_line(
        &mut out,
        "keeper_http_5xx_total",
        "HTTP 5xx responses",
        "counter",
        m.get(&m.http_5xx),
    );
    prom_line(
        &mut out,
        "keeper_runs_started_total",
        "Runs claimed",
        "counter",
        m.get(&m.runs_started),
    );
    prom_line(
        &mut out,
        "keeper_runs_finished_total",
        "Runs finished",
        "counter",
        m.get(&m.runs_finished),
    );
    prom_line(
        &mut out,
        "keeper_model_calls_total",
        "Model calls completed",
        "counter",
        m.get(&m.model_calls),
    );
    prom_line(
        &mut out,
        "keeper_provider_retries_total",
        "Provider call retries",
        "counter",
        m.get(&m.provider_retries),
    );
    prom_line(
        &mut out,
        "keeper_provider_errors_total",
        "Provider call failures",
        "counter",
        m.get(&m.provider_errors),
    );
    prom_line(
        &mut out,
        "keeper_sse_clients",
        "Connected SSE clients",
        "gauge",
        m.sse_count(),
    );
    let now = state.clock.now_ms();
    let events_pending = count(db, "SELECT COUNT(*) FROM events WHERE status='pending'").await?;
    let events_failed = count(db, "SELECT COUNT(*) FROM events WHERE status='failed'").await?;
    let runs_running = count(db, "SELECT COUNT(*) FROM runs WHERE status='running'").await?;
    let approvals_pending =
        count(db, "SELECT COUNT(*) FROM approvals WHERE status='pending'").await?;
    let outbox_pending = count(db, "SELECT COUNT(*) FROM outbox WHERE status='pending'").await?;
    let timers_active = count(db, "SELECT COUNT(*) FROM timers WHERE status='active'").await?;
    let (tokens_in, tokens_out, cost_total): (i64, i64, f64) = sqlx::query_as(
        "SELECT COALESCE(SUM(input_tokens),0), COALESCE(SUM(output_tokens),0), COALESCE(SUM(cost_usd),0.0) FROM runs",
    )
    .fetch_one(db)
    .await
    .map_err(anyhow::Error::new)?;
    let cost_24h = crate::policy::cost_last_24h(db, now).await?;
    prom_line(
        &mut out,
        "keeper_events_pending",
        "Pending inbox events",
        "gauge",
        events_pending,
    );
    prom_line(
        &mut out,
        "keeper_events_failed",
        "Dead-lettered inbox events",
        "gauge",
        events_failed,
    );
    prom_line(
        &mut out,
        "keeper_runs_running",
        "Runs currently executing",
        "gauge",
        runs_running,
    );
    prom_line(
        &mut out,
        "keeper_approvals_pending",
        "Approvals awaiting a decision",
        "gauge",
        approvals_pending,
    );
    prom_line(
        &mut out,
        "keeper_outbox_pending",
        "Outbox rows awaiting delivery",
        "gauge",
        outbox_pending,
    );
    prom_line(
        &mut out,
        "keeper_timers_active",
        "Active timers",
        "gauge",
        timers_active,
    );
    prom_line(
        &mut out,
        "keeper_tokens_input_total",
        "Input tokens used by runs",
        "counter",
        tokens_in,
    );
    prom_line(
        &mut out,
        "keeper_tokens_output_total",
        "Output tokens used by runs",
        "counter",
        tokens_out,
    );
    prom_line(
        &mut out,
        "keeper_cost_usd_total",
        "Estimated model cost of runs (USD)",
        "counter",
        format!("{cost_total:.6}"),
    );
    prom_line(
        &mut out,
        "keeper_cost_usd_24h",
        "Estimated model cost in the last 24h (USD)",
        "gauge",
        format!("{cost_24h:.6}"),
    );
    Ok(([(header::CONTENT_TYPE, "text/plain; version=0.0.4")], out).into_response())
}

struct SseStream {
    inner: Pin<Box<dyn futures_util::Stream<Item = Result<Event, Infallible>> + Send>>,
    metrics: Arc<Metrics>,
}

impl futures_util::Stream for SseStream {
    type Item = Result<Event, Infallible>;
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.inner.as_mut().poll_next(cx)
    }
}

impl Drop for SseStream {
    fn drop(&mut self) {
        self.metrics.sse_disconnect();
    }
}

#[allow(dead_code)]
fn _types2(_: Role, _: ChatMessage, _: events::Event, _: sessions::Session, _: Db) {}

pub async fn stream(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    use crate::bus::StreamEvent;
    let last_id = headers
        .get("last-event-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|s| s.trim().parse::<u64>().ok());
    // Subscribe first, then snapshot the replay buffer, so nothing published in between is lost.
    let rx = state.bus.subscribe();
    let skip_until = state.bus.latest_seq();
    let initial: Vec<Event> = match last_id {
        None => vec![Event::default().event("resync").id("0").data("null")],
        Some(id) => {
            let replay = state.bus.replay_after(id);
            if replay.gap {
                // The buffer no longer covers the gap: tell the client to refetch snapshots.
                vec![Event::default().event("resync").data("null")]
            } else {
                replay
                    .events
                    .iter()
                    .map(|ev: &StreamEvent| {
                        Event::default()
                            .event(ev.kind.clone())
                            .id(ev.seq.to_string())
                            .data(ev.payload.to_string())
                    })
                    .collect()
            }
        }
    };
    let initial_stream = stream::iter(initial.into_iter().map(Ok::<Event, Infallible>));
    let mapped = BroadcastStream::new(rx).filter_map(move |msg| match msg {
        Ok(ev) if ev.seq <= skip_until => None,
        Ok(ev) => Some(Ok(Event::default()
            .event(ev.kind)
            .id(ev.seq.to_string())
            .data(ev.payload.to_string()))),
        Err(BroadcastStreamRecvError::Lagged(_)) => {
            Some(Ok(Event::default().event("resync").data("null")))
        }
    });
    let stream = initial_stream.chain(mapped);
    state.metrics.sse_connect();
    let guarded = SseStream {
        inner: Box::pin(stream),
        metrics: state.metrics.clone(),
    };
    (
        [
            (header::CACHE_CONTROL, "no-cache"),
            (HeaderName::from_static("x-accel-buffering"), "no"),
        ],
        Sse::new(guarded).keep_alive(KeepAlive::default()),
    )
}

// ---------------------------------------------------------------------------
// News watcher: sources, items, settings, digests
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SourceBody {
    name: Option<String>,
    url: Option<String>,
    kind: Option<String>,
    category: Option<String>,
    fetch_interval_minutes: Option<i64>,
    max_items: Option<i64>,
    item_selector: Option<String>,
    include_pattern: Option<String>,
    enabled: Option<bool>,
}

fn validate_source(s: &sources::NewSource) -> Result<(), ApiError> {
    let name = s.name.trim();
    if name.is_empty() || name.chars().count() > 100 {
        return Err(ApiError::bad("name must be 1..100 characters"));
    }
    let url = s.url.trim();
    if url.chars().count() > 500 || crate::news::url::canonical(url, None).is_none() {
        return Err(ApiError::bad("url must be an absolute http(s) URL"));
    }
    let kind = s.kind.as_deref().unwrap_or("auto");
    if !sources::KINDS.contains(&kind) {
        return Err(ApiError::bad("kind must be auto|rss|atom|html"));
    }
    if let Some(i) = s.fetch_interval_minutes
        && !(5..=1440).contains(&i)
    {
        return Err(ApiError::bad(
            "fetch_interval_minutes must be between 5 and 1440",
        ));
    }
    if let Some(m) = s.max_items
        && !(1..=100).contains(&m)
    {
        return Err(ApiError::bad("max_items must be between 1 and 100"));
    }
    if s.item_selector
        .as_ref()
        .map(|x| x.chars().count() > 200)
        .unwrap_or(false)
    {
        return Err(ApiError::bad(
            "item_selector must be at most 200 characters",
        ));
    }
    if s.include_pattern
        .as_ref()
        .map(|x| x.chars().count() > 200)
        .unwrap_or(false)
    {
        return Err(ApiError::bad(
            "include_pattern must be at most 200 characters",
        ));
    }
    Ok(())
}

fn new_source_from_body(body: &SourceBody) -> sources::NewSource {
    sources::NewSource {
        name: body.name.clone().unwrap_or_default(),
        url: body.url.clone().unwrap_or_default(),
        kind: body.kind.as_ref().map(|k| k.trim().to_ascii_lowercase()),
        category: body.category.clone(),
        fetch_interval_minutes: body.fetch_interval_minutes,
        max_items: body.max_items,
        item_selector: body.item_selector.clone(),
        include_pattern: body.include_pattern.clone(),
        enabled: body.enabled,
        seeded: false,
    }
}

fn merged_source(existing: &sources::Source, body: &SourceBody) -> sources::NewSource {
    sources::NewSource {
        name: body.name.clone().unwrap_or_else(|| existing.name.clone()),
        url: body.url.clone().unwrap_or_else(|| existing.url.clone()),
        kind: Some(
            body.kind
                .as_ref()
                .map(|k| k.trim().to_ascii_lowercase())
                .unwrap_or_else(|| existing.kind.clone()),
        ),
        category: body.category.clone().or_else(|| existing.category.clone()),
        fetch_interval_minutes: body
            .fetch_interval_minutes
            .or(Some(existing.fetch_interval_minutes)),
        max_items: body.max_items.or(Some(existing.max_items)),
        item_selector: body
            .item_selector
            .clone()
            .or_else(|| existing.item_selector.clone()),
        include_pattern: body
            .include_pattern
            .clone()
            .or_else(|| existing.include_pattern.clone()),
        enabled: Some(body.enabled.unwrap_or(existing.enabled != 0)),
        seeded: existing.seeded != 0,
    }
}

async fn source_view(state: &AppState, s: sources::Source) -> Result<Value, ApiError> {
    let unread = news_items::unread_for_source(&state.db, &s.id).await?;
    let item_count = news_items::count_for_source(&state.db, &s.id).await?;
    let since = state.clock.now_ms() - 86_400_000;
    let new_24h: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM news_items WHERE source_id=? AND first_seen_at >= ?",
    )
    .bind(&s.id)
    .bind(since)
    .fetch_one(&state.db)
    .await
    .map_err(anyhow::Error::new)?;
    let mut v = serde_json::to_value(&s).map_err(|e| ApiError::from(anyhow::Error::new(e)))?;
    if let Some(map) = v.as_object_mut() {
        map.insert("unread".into(), json!(unread));
        map.insert("item_count".into(), json!(item_count));
        map.insert("new_24h".into(), json!(new_24h));
    }
    Ok(v)
}

pub async fn sources_list(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let mut out = Vec::new();
    for s in sources::list(&state.db).await? {
        out.push(source_view(&state, s).await?);
    }
    Ok(Json(json!({"sources": out})))
}

pub async fn source_get(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(s) = sources::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    Ok(Json(source_view(&state, s).await?))
}

pub async fn source_create(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(body): Json<SourceBody>,
) -> Result<Json<Value>, ApiError> {
    let new = new_source_from_body(&body);
    validate_source(&new)?;
    if sources::get_by_url(&state.db, new.url.trim())
        .await?
        .is_some()
    {
        return Err(ApiError::conflict("a source with this url already exists"));
    }
    let now = state.clock.now_ms();
    let created = sources::create(&state.db, new, now).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "source.created",
        &created.id,
        json!({"name": created.name, "url": created.url}),
    )
    .await;
    state
        .bus
        .publish("source_changed", json!({"source_id": created.id}));
    Ok(Json(source_view(&state, created).await?))
}

pub async fn source_update(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
    Json(body): Json<SourceBody>,
) -> Result<Json<Value>, ApiError> {
    let Some(existing) = sources::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    let merged = merged_source(&existing, &body);
    validate_source(&merged)?;
    if merged.url.trim() != existing.url
        && let Some(other) = sources::get_by_url(&state.db, merged.url.trim()).await?
        && other.id != id
    {
        return Err(ApiError::conflict("a source with this url already exists"));
    }
    let now = state.clock.now_ms();
    let Some(updated) = sources::update(&state.db, &id, &merged, now).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    audit_log(
        &state,
        &actor,
        &rid,
        "source.updated",
        &id,
        json!({"name": updated.name, "enabled": updated.enabled}),
    )
    .await;
    state
        .bus
        .publish("source_changed", json!({"source_id": id}));
    Ok(Json(source_view(&state, updated).await?))
}

pub async fn source_delete(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !sources::delete(&state.db, &id).await? {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    }
    audit_log(&state, &actor, &rid, "source.deleted", &id, json!({})).await;
    state
        .bus
        .publish("source_changed", json!({"source_id": id, "deleted": true}));
    Ok(Json(json!({"deleted": true})))
}

pub async fn source_poll(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let Some(source) = sources::get(&state.db, &id).await? else {
        return Err(ApiError::not_found(format!("source not found: {id}")));
    };
    let now = state.clock.now_ms();
    let outcome = crate::news::poller::poll_source(
        &state.db,
        &state.bus,
        &source,
        state.config.news_allow_private_hosts,
        now,
    )
    .await?;
    Ok(Json(json!(outcome)))
}

pub async fn news_items_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(50)
        .clamp(1, 200);
    let filter = news_items::ItemFilter {
        source_id: q.get("source_id").cloned().filter(|s| !s.is_empty()),
        q: q.get("q").cloned().filter(|s| !s.trim().is_empty()),
        unread_only: matches!(
            q.get("unread").map(|s| s.as_str()),
            Some("1") | Some("true")
        ),
        since: q.get("since").and_then(|v| v.parse::<i64>().ok()),
        before_id: q.get("before_id").and_then(|v| v.parse::<i64>().ok()),
        limit,
    };
    let items = news_items::list(&state.db, &filter).await?;
    let names: std::collections::HashMap<String, String> = sources::list(&state.db)
        .await?
        .into_iter()
        .map(|s| (s.id, s.name))
        .collect();
    let mut out = Vec::with_capacity(items.len());
    for it in items {
        let mut v = serde_json::to_value(&it).map_err(|e| ApiError::from(anyhow::Error::new(e)))?;
        if let Some(m) = v.as_object_mut() {
            m.insert(
                "source_name".into(),
                json!(names.get(&it.source_id).cloned().unwrap_or_default()),
            );
        }
        out.push(v);
    }
    let unread_total = news_items::unread_count(&state.db).await?;
    Ok(Json(json!({"items": out, "unread_total": unread_total})))
}

#[derive(Deserialize)]
pub struct ItemReadBody {
    read: bool,
}

pub async fn news_item_read(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Json(body): Json<ItemReadBody>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let Some(item) = news_items::set_read(&state.db, id, body.read, now).await? else {
        return Err(ApiError::not_found(format!("item not found: {id}")));
    };
    state
        .bus
        .publish("news_item_read", json!({"id": id, "read": body.read}));
    Ok(Json(json!({"ok": true, "item": item})))
}

#[derive(Deserialize)]
pub struct ReadAllBody {
    source_id: Option<String>,
}

pub async fn news_read_all(
    State(state): State<Arc<AppState>>,
    Json(body): Json<ReadAllBody>,
) -> Result<Json<Value>, ApiError> {
    let now = state.clock.now_ms();
    let sid = body.source_id.filter(|s| !s.is_empty());
    let updated = news_items::mark_all_read(&state.db, sid.as_deref(), now).await?;
    state.bus.publish(
        "news_item_read",
        json!({"all": true, "source_id": sid, "updated": updated}),
    );
    Ok(Json(json!({"updated": updated})))
}

pub async fn news_settings_get(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, ApiError> {
    let settings = crate::news::settings::load_settings(&state.db).await?;
    Ok(Json(json!(settings)))
}

pub async fn news_settings_put(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
    Json(settings): Json<crate::news::settings::NewsSettings>,
) -> Result<Json<Value>, ApiError> {
    if let Err(msg) = crate::news::settings::validate_settings(&settings) {
        return Err(ApiError::bad(msg));
    }
    crate::news::settings::save_settings(&state.db, &settings).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "news.settings_updated",
        "news.settings",
        json!(settings),
    )
    .await;
    state
        .bus
        .publish("news_settings_changed", json!({"settings": settings}));
    Ok(Json(json!(settings)))
}

fn digest_meta(d: &digests::Digest) -> Value {
    let mut v = serde_json::to_value(d).unwrap_or_else(|_| json!({}));
    if let Some(m) = v.as_object_mut() {
        m.remove("html");
        m.remove("markdown");
    }
    v
}

fn valid_date(s: &str) -> bool {
    s.len() == 10 && chrono::NaiveDate::parse_from_str(s, "%Y-%m-%d").is_ok()
}

pub async fn digests_list(
    State(state): State<Arc<AppState>>,
    Query(q): Query<std::collections::HashMap<String, String>>,
) -> Result<Json<Value>, ApiError> {
    let limit = q
        .get("limit")
        .and_then(|v| v.parse::<i64>().ok())
        .unwrap_or(30)
        .clamp(1, 365);
    let list: Vec<Value> = digests::list(&state.db, limit)
        .await?
        .iter()
        .map(digest_meta)
        .collect();
    Ok(Json(json!(list)))
}

pub async fn digest_latest(State(state): State<Arc<AppState>>) -> Result<Json<Value>, ApiError> {
    let latest = digests::latest(&state.db).await?;
    Ok(Json(json!({"digest": latest.as_ref().map(digest_meta)})))
}

pub async fn digest_get(
    State(state): State<Arc<AppState>>,
    Path(date): Path<String>,
) -> Result<Json<Value>, ApiError> {
    if !valid_date(&date) {
        return Err(ApiError::bad("date must be YYYY-MM-DD"));
    }
    let Some(d) = digests::get_by_date(&state.db, &date).await? else {
        return Err(ApiError::not_found(format!("digest not found: {date}")));
    };
    let mut v = digest_meta(&d);
    if let Some(m) = v.as_object_mut() {
        m.insert("markdown".into(), json!(d.markdown));
    }
    Ok(Json(v))
}

pub async fn digest_html(
    State(state): State<Arc<AppState>>,
    Path(date): Path<String>,
) -> Result<Response, ApiError> {
    if !valid_date(&date) {
        return Err(ApiError::bad("date must be YYYY-MM-DD"));
    }
    let Some(d) = digests::get_by_date(&state.db, &date).await? else {
        return Err(ApiError::not_found(format!("digest not found: {date}")));
    };
    Ok((
        [
            (
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/html; charset=utf-8"),
            ),
            (header::CACHE_CONTROL, HeaderValue::from_static("no-cache")),
        ],
        d.html,
    )
        .into_response())
}

pub async fn digest_run(
    State(state): State<Arc<AppState>>,
    Extension(actor): Extension<Actor>,
    Extension(rid): Extension<RequestId>,
) -> Result<Json<Value>, ApiError> {
    let settings = crate::news::settings::load_settings(&state.db).await?;
    let now = state.clock.now_ms();
    let (date, _) = crate::news::digest::local_date_time(now, settings.tz_offset_minutes);
    let d = crate::news::digest::generate_digest(&state, &date, now).await?;
    audit_log(
        &state,
        &actor,
        &rid,
        "digest.generated",
        &date,
        json!({"generated_by": d.generated_by, "item_count": d.item_count}),
    )
    .await;
    let mut v = digest_meta(&d);
    if let Some(m) = v.as_object_mut() {
        m.insert("regenerated".into(), json!(true));
    }
    Ok(Json(v))
}

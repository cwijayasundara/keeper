//! HTTP handlers for the legacy assistant app (notes, reminders, goals, outbox feedback,
//! sandbox reset).
use crate::store::goals as goals_store;
use crate::store::{feedback, notes, reminders};
use axum::Extension;
use axum::Json;
use axum::extract::{Path, Query, State};
use keeper_core::api::RequestId;
use keeper_core::api::handlers::{ApiError, audit_event};
use keeper_core::auth::Actor;
use keeper_core::runtime::AppState;
use keeper_core::store::events::NewEvent;
use keeper_core::store::{events, outbox, sessions};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::Arc;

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
        audit_event(&state, &actor, &rid, "note.updated", &name, json!({})).await;
        state.notify_work();
    }
    Ok(Json(json!({"changed": changed})))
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
    audit_event(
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
    audit_event(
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
    audit_event(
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
    audit_event(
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
    audit_event(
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

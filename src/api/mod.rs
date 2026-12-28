pub mod handlers;

use crate::runtime::AppState;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::HeaderValue;
use axum::middleware::{self, Next};
use axum::response::Response;
use axum::routing::{delete, get, post};
use std::sync::Arc;
use std::time::Instant;
use tower_http::cors::{Any, CorsLayer};

/// Log every HTTP request (except health checks) with method, path, status and duration.
async fn log_requests(State(_state): State<Arc<AppState>>, req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = req
        .uri()
        .query()
        .map(|q| format!("?{q}"))
        .unwrap_or_default();
    let started = Instant::now();
    let response = next.run(req).await;
    let status = response.status().as_u16();
    let latency_ms = started.elapsed().as_millis();
    if method == axum::http::Method::OPTIONS || path == "/api/health" {
        tracing::debug!(%method, %path, status, latency_ms, "request");
    } else if path == "/api/stream" {
        tracing::info!(%method, %path, status, "sse client connected");
    } else {
        tracing::info!(%method, %path, query = %query, status, latency_ms, "http request");
    }
    response
}

pub fn router(state: Arc<AppState>) -> Router {
    let origin: HeaderValue = state
        .config
        .ui_origin
        .parse()
        .unwrap_or_else(|_| HeaderValue::from_static("http://localhost:3000"));
    let cors = CorsLayer::new()
        .allow_origin(origin)
        .allow_methods(Any)
        .allow_headers(Any);
    Router::new()
        .route("/api/health", get(handlers::health))
        .route(
            "/api/sessions",
            get(handlers::sessions_list).post(handlers::sessions_create),
        )
        .route("/api/sessions/{id}", get(handlers::session_get))
        .route("/api/sessions/{id}/messages", post(handlers::post_message))
        .route("/api/approvals", get(handlers::approvals_list))
        .route("/api/approvals/{id}", post(handlers::approval_decide))
        .route("/api/outbox", get(handlers::outbox_list))
        .route("/api/runs", get(handlers::runs_list))
        .route("/api/runs/{id}", get(handlers::run_get))
        .route(
            "/api/timers",
            get(handlers::timers_list).post(handlers::timer_create),
        )
        .route("/api/timers/{id}", delete(handlers::timer_cancel))
        .route("/api/memory", get(handlers::memory_list))
        .route(
            "/api/memory/file",
            get(handlers::memory_file_get).put(handlers::memory_file_put),
        )
        .route("/api/memory/versions", get(handlers::memory_versions))
        .route(
            "/api/memory/versions/{version}",
            get(handlers::memory_version_get),
        )
        .route("/api/notes", get(handlers::notes_list))
        .route(
            "/api/notes/{name}",
            get(handlers::note_get).put(handlers::note_put),
        )
        .route(
            "/api/events",
            get(handlers::events_list).post(handlers::events_post),
        )
        .route("/api/reminders", get(handlers::reminders_list))
        .route("/api/control", get(handlers::control_get))
        .route("/api/control/kill", post(handlers::control_kill))
        .route("/api/control/clock", post(handlers::control_clock))
        .route("/api/metrics", get(handlers::metrics))
        .route("/api/stream", get(handlers::stream))
        .layer(middleware::from_fn_with_state(state.clone(), log_requests))
        .layer(cors)
        .with_state(state)
}

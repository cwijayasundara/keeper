pub mod handlers;

use crate::auth::{Actor, bearer, required_role};
use crate::runtime::AppState;
use axum::Router;
use axum::extract::{Request, State};
use axum::http::{HeaderName, HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{delete, get, post};
use serde_json::json;
use std::sync::Arc;
use std::time::Instant;
use tower_http::cors::{AllowOrigin, Any, CorsLayer};

/// Per-request correlation id, echoed in the `x-request-id` response header and audit entries.
#[derive(Clone, Debug)]
pub struct RequestId(pub String);

fn redacted_query(q: Option<&str>) -> String {
    match q {
        None => String::new(),
        Some(q) => {
            let pairs: Vec<String> = q
                .split('&')
                .map(|kv| {
                    if kv.starts_with("token=") {
                        "token=[redacted]".to_string()
                    } else {
                        kv.to_string()
                    }
                })
                .collect();
            format!("?{}", pairs.join("&"))
        }
    }
}

fn query_param(q: Option<&str>, key: &str) -> Option<String> {
    let q = q?;
    for kv in q.split('&') {
        if let Some((k, v)) = kv.split_once('=')
            && k == key
        {
            return Some(percent_decode(v));
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16)
        {
            out.push(b);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Log every HTTP request (except health checks) with method, path, status and duration; assign a
/// request id; count status classes.
async fn log_requests(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let query = redacted_query(req.uri().query());
    let rid = req
        .headers()
        .get("x-request-id")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.chars().take(64).collect::<String>())
        .unwrap_or_else(|| uuid::Uuid::new_v4().simple().to_string()[..12].to_string());
    req.extensions_mut().insert(RequestId(rid.clone()));
    let started = Instant::now();
    let mut response = next.run(req).await;
    let status = response.status().as_u16();
    state.metrics.http(status);
    if let Ok(hv) = HeaderValue::from_str(&rid) {
        response
            .headers_mut()
            .insert(HeaderName::from_static("x-request-id"), hv);
    }
    let latency_ms = started.elapsed().as_millis();
    if method == axum::http::Method::OPTIONS
        || matches!(path.as_str(), "/api/health" | "/healthz" | "/readyz")
    {
        tracing::debug!(%method, %path, status, latency_ms, request_id = %rid, "request");
    } else if path == "/api/stream" {
        tracing::info!(%method, %path, status, request_id = %rid, "sse client connected");
    } else {
        tracing::info!(%method, %path, query = %query, status, latency_ms, request_id = %rid, "http request");
    }
    response
}

/// Bearer-token authentication + role check. Empty token config = dev mode (actor `local`, admin).
/// The SSE endpoint also accepts `?token=` because EventSource cannot set headers.
async fn auth_mw(State(state): State<Arc<AppState>>, mut req: Request, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_string();
    let Some(needed) = state
        .apps
        .required_role(&method, &path)
        .or_else(|| required_role(&method, &path))
    else {
        req.extensions_mut().insert(Actor::local_admin());
        return next.run(req).await;
    };
    // Signed inbound webhooks authenticate with their HMAC signature (verified in the handler).
    if method.as_str() == "POST" && path == "/api/events" && state.config.webhook_secret.is_some() {
        req.extensions_mut().insert(Actor {
            name: "webhook".into(),
            role: crate::auth::Role::Operator,
        });
        return next.run(req).await;
    }
    if !state.auth.enabled() {
        req.extensions_mut().insert(Actor::local_admin());
        return next.run(req).await;
    }
    let header_token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| bearer(Some(h)))
        .map(|s| s.to_string());
    let token = header_token.or_else(|| query_param(req.uri().query(), "token"));
    let Some(actor) = token.as_deref().and_then(|t| state.auth.authenticate(t)) else {
        return (
            StatusCode::UNAUTHORIZED,
            [(header::WWW_AUTHENTICATE, "Bearer")],
            axum::Json(json!({"error": "authentication required"})),
        )
            .into_response();
    };
    if actor.role < needed {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(
                json!({"error": format!("forbidden: requires '{}' role or higher", needed.name())}),
            ),
        )
            .into_response();
    }
    req.extensions_mut().insert(actor);
    next.run(req).await
}

/// Parse the configured UI origin list (comma-separated) and expand loopback aliases
/// (`localhost`, `127.0.0.1`, `[::1]` on the same scheme and port) so the console works whether
/// it is opened at `http://localhost:3000` or `http://127.0.0.1:3000`.
pub fn allowed_origins(ui_origin: &str) -> Vec<HeaderValue> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |o: String| {
        if !out.contains(&o) {
            out.push(o);
        }
    };
    for raw in ui_origin.split(',') {
        let raw = raw.trim().trim_end_matches('/');
        if raw.is_empty() {
            continue;
        }
        let Ok(url) = reqwest::Url::parse(raw) else {
            continue;
        };
        if !matches!(url.scheme(), "http" | "https") {
            continue;
        }
        let Some(host) = url.host_str() else {
            continue;
        };
        let port = url.port();
        let build = |h: &str| {
            let mut s = format!("{}://{}", url.scheme(), h);
            if let Some(p) = port {
                s.push_str(&format!(":{p}"));
            }
            s
        };
        match host.to_ascii_lowercase().as_str() {
            "localhost" | "127.0.0.1" | "::1" | "[::1]" => {
                push(build("localhost"));
                push(build("127.0.0.1"));
                push(build("[::1]"));
            }
            other => push(build(other)),
        }
    }
    out.into_iter()
        .filter_map(|o| HeaderValue::from_str(&o).ok())
        .collect()
}

pub fn router(state: Arc<AppState>) -> Router {
    let origins = allowed_origins(&state.config.ui_origin);
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods(Any)
        .allow_headers(Any);
    let router = Router::new()
        .route("/api/health", get(handlers::health))
        .route("/healthz", get(handlers::healthz))
        .route("/readyz", get(handlers::readyz))
        .route("/metrics", get(handlers::prometheus_metrics))
        .route(
            "/api/sessions",
            get(handlers::sessions_list).post(handlers::sessions_create),
        )
        .route("/api/sessions/{id}", get(handlers::session_get))
        .route("/api/sessions/{id}/messages", post(handlers::post_message))
        .route("/api/approvals", get(handlers::approvals_list))
        .route("/api/approvals/{id}", post(handlers::approval_decide))
        .route("/api/outbox", get(handlers::outbox_list))
        .route("/api/outbox/{id}/retry", post(handlers::outbox_retry))
        .route("/api/evals/summary", get(handlers::evals_summary))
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
        .route(
            "/api/events",
            get(handlers::events_list).post(handlers::events_post),
        )
        .route("/api/events/{id}/retry", post(handlers::event_retry))
        .route("/api/control", get(handlers::control_get))
        .route("/api/control/kill", post(handlers::control_kill))
        .route("/api/control/clock", post(handlers::control_clock))
        .route("/api/metrics", get(handlers::metrics))
        .route("/api/audit", get(handlers::audit_list))
        .route("/api/stream", get(handlers::stream));
    let router = state.apps.routes(router);
    router
        .layer(middleware::from_fn_with_state(state.clone(), auth_mw))
        .layer(middleware::from_fn_with_state(state.clone(), log_requests))
        .layer(cors)
        .with_state(state)
}

//! Sandbox seam tests (sequential in one test fn because the sandbox is a process-wide OnceLock).
use async_trait::async_trait;
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::HeaderMap;
use axum::routing::post;
use axum::{Json, Router};
use chrono::{TimeZone, Utc};
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{connect, migrate};
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, ToolCall};
use keeper::policy::Policy;
use keeper::sandbox::{
    ExecResult, HttpSandbox, Sandbox, SandboxError, is_configured, sandbox_id_for,
};
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN};
use keeper::store::sessions;
use keeper::tools::{ToolContext, execute};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct FakeSandbox {
    calls: Mutex<Vec<(String, String, u64)>>,
}

#[async_trait]
impl Sandbox for FakeSandbox {
    async fn exec(
        &self,
        sandbox_id: &str,
        command: &str,
        timeout_secs: u64,
    ) -> Result<ExecResult, SandboxError> {
        self.calls.lock().unwrap().push((
            sandbox_id.to_string(),
            command.to_string(),
            timeout_secs,
        ));
        if command.contains("boom") {
            return Err(SandboxError::Failed("kaboom".into()));
        }
        Ok(ExecResult {
            stdout: "hello from sandbox\n".into(),
            stderr: "warn: x\n".into(),
            exit_code: 0,
        })
    }
}

type Seen = Arc<Mutex<Vec<(String, String, Option<String>)>>>;

#[derive(Clone)]
struct GatewayState {
    seen: Seen,
}
async fn gateway_exec(
    AxumState(st): AxumState<GatewayState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    st.seen.lock().unwrap().push((
        id,
        body["command"].as_str().unwrap_or("").to_string(),
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string()),
    ));
    Json(json!({"stdout": "gw-out", "stderr": "", "exit_code": 0}))
}

#[tokio::test]
async fn sandbox_seam_tool_advertisement_and_http_gateway_adapter() {
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", 0)
        .await
        .unwrap();
    let clock = Clock::manual(Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap());
    let policy = Policy::default();
    let ctx = ToolContext {
        db: &db,
        clock: &clock,
        run_id: "r1",
        session_id: "main",
        policy: &policy,
    };

    // 1. Unconfigured: tool errors and is not advertised to the model.
    assert!(!is_configured());
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c0".into(),
            name: "sandbox_exec".into(),
            args: json!({"command":"ls"}),
        },
    )
    .await;
    assert!(
        r.is_error && r.content.contains("not configured"),
        "{}",
        r.content
    );

    let bus = EventBus::new(64);
    let kill = dir.path().join("KILL");
    let offer_tools = |provider: &MockProvider| -> Vec<String> {
        provider.requests()[0]
            .tools
            .iter()
            .map(|t| t.name.clone())
            .collect()
    };
    let mock = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::text("a"))]);
    events::enqueue(
        &db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_HUMAN,
            payload: json!({"text":"hi"}),
            dedupe_key: None,
        },
        0,
    )
    .await
    .unwrap();
    let batch = events::claim_batch(&db, 0).await.unwrap().unwrap();
    let deps = LoopDeps {
        db: &db,
        clock: &clock,
        provider: &mock,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
    };
    let _ = run_batch(&deps, batch).await.unwrap();
    assert!(!offer_tools(&mock).contains(&"sandbox_exec".to_string()));

    // 2. Configured: advertised to the model, tool executes via the sandbox, timeout clamped.
    let fake = Arc::new(FakeSandbox {
        calls: Mutex::new(Vec::new()),
    });
    keeper::sandbox::init(fake.clone());
    assert!(is_configured());
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c1".into(),
            name: "sandbox_exec".into(),
            args: json!({"command":"echo hello", "timeout_secs": 10}),
        },
    )
    .await;
    assert!(!r.is_error, "{}", r.content);
    assert!(
        r.content.contains("exit_code: 0")
            && r.content.contains("hello from sandbox")
            && r.content.contains("warn: x"),
        "{}",
        r.content
    );
    let calls = fake.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, sandbox_id_for("main"));
    assert_eq!(calls[0].1, "echo hello");
    assert_eq!(calls[0].2, 10);
    // errors are tool errors with SANDBOX FAILED prefix
    let r = execute(
        &ctx,
        &ToolCall {
            id: "c2".into(),
            name: "sandbox_exec".into(),
            args: json!({"command":"boom"}),
        },
    )
    .await;
    assert!(
        r.is_error && r.content.contains("SANDBOX FAILED"),
        "{}",
        r.content
    );

    let mock2 = MockProvider::scripted(vec![ScriptedItem::Response(CompletionResponse::text("b"))]);
    events::enqueue(
        &db,
        NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: PRIORITY_HUMAN,
            payload: json!({"text":"hi again"}),
            dedupe_key: None,
        },
        0,
    )
    .await
    .unwrap();
    let batch = events::claim_batch(&db, 0).await.unwrap().unwrap();
    let deps2 = LoopDeps {
        db: &db,
        clock: &clock,
        provider: &mock2,
        policy: &policy,
        kill_path: &kill,
        bus: &bus,
    };
    let _ = run_batch(&deps2, batch).await.unwrap();
    assert!(offer_tools(&mock2).contains(&"sandbox_exec".to_string()));

    // 3. HttpSandbox speaks the gateway contract (tested directly against a local fake gateway).
    let seen = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/v1/sandboxes/{id}/exec", post(gateway_exec))
        .with_state(GatewayState { seen: seen.clone() });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = HttpSandbox::new(&format!("http://{addr}"), Some("gw-token".into()));
    let out = tokio::time::timeout(
        Duration::from_secs(5),
        http.exec("keeper-main", "uname -a", 15),
    )
    .await
    .unwrap()
    .unwrap();
    assert_eq!(out.stdout, "gw-out");
    assert_eq!(out.exit_code, 0);
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "keeper-main");
    assert_eq!(seen[0].1, "uname -a");
    assert_eq!(seen[0].2.as_deref(), Some("Bearer gw-token"));
}

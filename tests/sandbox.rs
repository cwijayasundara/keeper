//! Sandbox seam tests (sequential in one test fn because the sandbox and secrets are process-wide).
use async_trait::async_trait;
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::HeaderMap;
use axum::routing::{post, put};
use axum::{Json, Router};
use chrono::{TimeZone, Utc};
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::api;
use keeper::auth::Auth;
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::config::Config;
use keeper::db::{connect, migrate};
use keeper::metrics::Metrics;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::{CompletionResponse, ToolCall};
use keeper::policy::Policy;
use keeper::rate_limit::RateLimiter;
use keeper::runtime::AppState;
use keeper::sandbox::{
    ExecResult, HttpSandbox, Sandbox, SandboxError, SandboxSpec, is_configured, sandbox_id_for,
    spec_for,
};
use keeper::secrets::Secrets;
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN};
use keeper::store::sessions;
use keeper::tools::{ToolContext, execute};
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct FakeSandbox {
    calls: Mutex<Vec<(String, String, u64)>>,
    ensures: Mutex<Vec<(String, SandboxSpec)>>,
    destroys: Mutex<Vec<String>>,
}

#[async_trait]
impl Sandbox for FakeSandbox {
    async fn ensure(&self, sandbox_id: &str, spec: &SandboxSpec) -> Result<(), SandboxError> {
        self.ensures
            .lock()
            .unwrap()
            .push((sandbox_id.to_string(), spec.clone()));
        Ok(())
    }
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
    async fn destroy(&self, sandbox_id: &str) -> Result<(), SandboxError> {
        self.destroys.lock().unwrap().push(sandbox_id.to_string());
        Ok(())
    }
}

type GatewaySeen = Arc<Mutex<Vec<(String, String, Value, Option<String>)>>>;

#[derive(Clone)]
struct GatewayState {
    seen: GatewaySeen,
    destroyed: Arc<Mutex<Vec<String>>>,
}

async fn gw_put(
    AxumState(st): AxumState<GatewayState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    st.seen.lock().unwrap().push((
        "PUT".into(),
        format!("/v1/sandboxes/{id}"),
        body,
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string()),
    ));
    Json(json!({"id": id, "status": "ready"}))
}

async fn gw_exec(
    AxumState(st): AxumState<GatewayState>,
    AxumPath(id): AxumPath<String>,
    headers: HeaderMap,
    Json(body): Json<Value>,
) -> Json<Value> {
    st.seen.lock().unwrap().push((
        "POST".into(),
        format!("/v1/sandboxes/{id}/exec"),
        body,
        headers
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string()),
    ));
    Json(json!({"stdout": "gw-out", "stderr": "", "exit_code": 0}))
}

async fn gw_delete(
    AxumState(st): AxumState<GatewayState>,
    AxumPath(id): AxumPath<String>,
) -> axum::http::StatusCode {
    let mut d = st.destroyed.lock().unwrap();
    if d.iter().any(|x| x == &id) {
        return axum::http::StatusCode::NOT_FOUND; // already gone -> adapter treats 404 as Ok
    }
    d.push(id);
    axum::http::StatusCode::NO_CONTENT
}

#[tokio::test]
async fn sandbox_seam_lifecycle_policy_sync_gateway_and_reset_api() {
    keeper::secrets::init(
        Secrets::from_toml(
            "[hosts.\"api.example.com\"]\n\"Authorization\" = \"Bearer super-secret-123\"",
        )
        .unwrap(),
    );
    let dir = tempfile::tempdir().unwrap();
    let db = connect(&dir.path().join("t.db")).await.unwrap();
    migrate(&db).await.unwrap();
    sessions::create_with_id(&db, "main", "Keeper", 0)
        .await
        .unwrap();
    let clock = Clock::manual(Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap());
    let mut policy = Policy::default();
    policy.egress.allow_hosts = vec!["example.com".into(), "fetch-host.io:8443".into()];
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
        apps: keeper::apps::all(),
    };
    let _ = run_batch(&deps, batch).await.unwrap();
    assert!(!offer_tools(&mock).contains(&"sandbox_exec".to_string()));

    // 2. Configured: advertised, ensured with the policy-derived spec (egress + credential hosts,
    //    never secret values), executed, and errors surface as tool errors.
    let fake = Arc::new(FakeSandbox {
        calls: Mutex::new(Vec::new()),
        ensures: Mutex::new(Vec::new()),
        destroys: Mutex::new(Vec::new()),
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
        r.content.contains("exit_code: 0") && r.content.contains("hello from sandbox"),
        "{}",
        r.content
    );
    let ensures = fake.ensures.lock().unwrap().clone();
    assert_eq!(ensures.len(), 1);
    assert_eq!(ensures[0].0, sandbox_id_for("main"));
    assert_eq!(
        ensures[0].1.egress_allow_hosts,
        vec!["example.com".to_string(), "fetch-host.io:8443".to_string()]
    );
    assert_eq!(
        ensures[0].1.credential_hosts,
        vec!["api.example.com".to_string()]
    );
    assert!(
        !format!("{:?}", ensures[0].1).contains("super-secret-123"),
        "secret value leaked into sandbox spec"
    );
    let calls = fake.calls.lock().unwrap().clone();
    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "keeper-main");
    assert_eq!(calls[0].1, "echo hello");
    assert_eq!(calls[0].2, 10);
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
        apps: keeper::apps::all(),
    };
    let _ = run_batch(&deps2, batch).await.unwrap();
    assert!(offer_tools(&mock2).contains(&"sandbox_exec".to_string()));

    // 3. Admin reset endpoint destroys the session sandbox through the configured driver.
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        ..Config::for_data_dir(dir.path())
    };
    let state = Arc::new(AppState {
        db,
        clock: clock.clone(),
        provider: Arc::new(MockProvider::heuristic()),
        policy: Arc::new(policy.clone()),
        config: Arc::new(cfg),
        bus: EventBus::new(64),
        wake: Arc::new(tokio::sync::Notify::new()),
        metrics: Arc::new(Metrics::default()),
        rate: Arc::new(RateLimiter::default()),
        auth: Arc::new(Auth::default()),
        apps: keeper::apps::all(),
    });
    let app = api::router(state);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let r = reqwest::Client::new()
        .post(format!("http://{addr}/api/sandboxes/main/reset"))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let body: Value = r.json().await.unwrap();
    assert_eq!(body["sandbox_id"], "keeper-main");
    assert_eq!(
        fake.destroys.lock().unwrap().clone(),
        vec!["keeper-main".to_string()]
    );
    // spec_for is what the tool passes to ensure()
    assert_eq!(spec_for(&policy).egress_allow_hosts.len(), 2);

    // 4. HttpSandbox speaks the gateway lifecycle contract: PUT ensure (with policy + auth),
    //    POST exec, DELETE destroy (second DELETE 404 is treated as already gone).
    let seen: GatewaySeen = Arc::new(Mutex::new(Vec::new()));
    let destroyed = Arc::new(Mutex::new(Vec::new()));
    let app = Router::new()
        .route("/v1/sandboxes/{id}", put(gw_put).delete(gw_delete))
        .route("/v1/sandboxes/{id}/exec", post(gw_exec))
        .with_state(GatewayState {
            seen: seen.clone(),
            destroyed: destroyed.clone(),
        });
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    let http = HttpSandbox::new(&format!("http://{addr}"), Some("gw-token".into()));
    let spec = SandboxSpec {
        egress_allow_hosts: vec!["example.com".into()],
        credential_hosts: vec!["api.example.com".into()],
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        http.ensure("keeper-main", &spec).await.unwrap();
        let out = http.exec("keeper-main", "uname -a", 15).await.unwrap();
        assert_eq!(out.stdout, "gw-out");
        http.destroy("keeper-main").await.unwrap();
        http.destroy("keeper-main").await.unwrap(); // 404 after first delete -> Ok
    })
    .await
    .unwrap();
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].0, "PUT");
    assert_eq!(seen[0].1, "/v1/sandboxes/keeper-main");
    assert_eq!(seen[0].2["policy"]["egress_allow_hosts"][0], "example.com");
    assert_eq!(
        seen[0].2["policy"]["credential_hosts"][0],
        "api.example.com"
    );
    assert_eq!(seen[0].3.as_deref(), Some("Bearer gw-token"));
    assert_eq!(seen[1].0, "POST");
    assert_eq!(seen[1].1, "/v1/sandboxes/keeper-main/exec");
    assert_eq!(seen[1].2["command"], "uname -a");
    assert_eq!(
        destroyed.lock().unwrap().clone(),
        vec!["keeper-main".to_string()]
    );
}

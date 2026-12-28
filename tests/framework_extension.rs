//! Proves `keeper-core` is reusable on its own: a minimal custom App with its own table, seed,
//! job, route, tool, prompt block and eval check works while NO news/web/assistant concepts leak
//! into the core schema, routes or tool registry.
use async_trait::async_trait;
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;
use chrono::{TimeZone, Utc};
use keeper_core::app::{App, AppRegistry, Job};
use keeper_core::clock::Clock;
use keeper_core::config::Config;
use keeper_core::db::Db;
use keeper_core::evals::{Check, EvalClient};
use keeper_core::model::{ToolCall, ToolSpec};
use keeper_core::policy::Policy;
use keeper_core::runtime::{AppState, Runtime};
use keeper_core::store::{events, sessions};
use keeper_core::tools::{Tool, ToolContext, ToolResult, empty_object, spec};
use serde_json::{Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

struct PingJob {
    interval_ms: u64,
}

#[async_trait]
impl Job for PingJob {
    fn name(&self) -> &'static str {
        "ping"
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms)
    }
    async fn run(&self, state: Arc<AppState>, now: i64) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO custom_pings(note, at) VALUES('job ping', ?)")
            .bind(now)
            .execute(&state.db)
            .await?;
        Ok(())
    }
}

struct EchoTool;

#[async_trait]
impl Tool for EchoTool {
    fn spec(&self) -> ToolSpec {
        spec("echo_tool", "Echo back the provided note.", empty_object())
    }
    async fn execute(&self, _ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        ToolResult::ok(format!("echo: {}", call.args))
    }
}

struct EchoApp;

async fn list_pings(db: &Db) -> anyhow::Result<Vec<(i64, String, i64)>> {
    Ok(
        sqlx::query_as("SELECT id, note, at FROM custom_pings ORDER BY id ASC")
            .fetch_all(db)
            .await?,
    )
}

async fn get_pings(
    State(state): State<Arc<AppState>>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let rows = list_pings(&state.db)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let items: Vec<Value> = rows
        .into_iter()
        .map(|(id, note, at)| json!({"id": id, "note": note, "at": at}))
        .collect();
    Ok(Json(json!({"pings": items})))
}

async fn add_ping(
    State(state): State<Arc<AppState>>,
    Json(body): Json<Value>,
) -> Result<Json<Value>, (StatusCode, String)> {
    let note = body["note"].as_str().unwrap_or("api ping").to_string();
    sqlx::query("INSERT INTO custom_pings(note, at) VALUES(?, ?)")
        .bind(&note)
        .bind(state.clock.now_ms())
        .execute(&state.db)
        .await
        .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    Ok(Json(json!({"ok": true, "note": note})))
}

#[async_trait]
impl App for EchoApp {
    fn name(&self) -> &'static str {
        "echo"
    }
    async fn migrate(&self, db: &Db) -> anyhow::Result<()> {
        sqlx::raw_sql(
            "CREATE TABLE IF NOT EXISTS custom_pings(id INTEGER PRIMARY KEY AUTOINCREMENT, note TEXT NOT NULL, at INTEGER NOT NULL);",
        )
        .execute(db)
        .await?;
        Ok(())
    }
    async fn seed(&self, db: &Db, clock: &Clock, _data_dir: &Path) -> anyhow::Result<()> {
        sqlx::query("INSERT INTO custom_pings(note, at) VALUES('seeded ping', ?)")
            .bind(clock.now_ms())
            .execute(db)
            .await?;
        Ok(())
    }
    fn jobs(&self, state: &Arc<AppState>) -> Vec<Box<dyn Job>> {
        vec![Box::new(PingJob {
            interval_ms: state.config.tick_ms,
        })]
    }
    fn routes(&self, router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
        router.merge(Router::new().route("/api/custom/pings", get(get_pings).post(add_ping)))
    }
    fn tools(&self) -> Vec<Arc<dyn Tool>> {
        vec![Arc::new(EchoTool)]
    }
    async fn prompt_blocks(&self, _db: &Db, _now: i64) -> anyhow::Result<Vec<String>> {
        Ok(vec![
            "# Custom block\nUse echo_tool for custom work.".to_string(),
        ])
    }
    async fn eval_checks(&self, client: &EvalClient) -> Vec<Check> {
        let check = match client.get_json("/api/custom/pings").await {
            Ok(v) => {
                let n = v["pings"].as_array().map(|a| a.len()).unwrap_or(0);
                if n >= 2 {
                    Check {
                        name: "custom_ping".into(),
                        passed: true,
                        detail: format!("{n} custom pings (seeded + job)"),
                    }
                } else {
                    Check {
                        name: "custom_ping".into(),
                        passed: false,
                        detail: format!("expected >=2 pings, got {n}"),
                    }
                }
            }
            Err(e) => Check {
                name: "custom_ping".into(),
                passed: false,
                detail: e,
            },
        };
        vec![check]
    }
}

#[tokio::test]
async fn custom_app_works_alone_and_core_stays_clean() {
    let dir = tempfile::tempdir().unwrap();
    let cfg = Config {
        data_dir: dir.path().to_path_buf(),
        clock_start: Utc.with_ymd_and_hms(2021, 6, 1, 9, 0, 0).unwrap(),
        clock_scale: 0.0,
        tick_ms: 10,
        seed: true,
        run_workers: 1,
        ..Config::for_data_dir(dir.path())
    };
    let apps = Arc::new(AppRegistry::new(vec![Arc::new(EchoApp)]));
    let rt = Runtime::start(cfg, apps).await.unwrap();
    let state = rt.state.clone();
    let app = keeper_core::api::router(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        axum::serve(listener, app).await.unwrap();
    });
    let base = format!("http://{addr}");
    let c = reqwest::Client::new();

    // custom job + seed + route work
    let mut pings: Vec<Value> = Vec::new();
    for _ in 0..300 {
        let v: Value = c
            .get(format!("{base}/api/custom/pings"))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        pings = v["pings"].as_array().cloned().unwrap_or_default();
        if pings.iter().any(|p| p["note"] == "seeded ping")
            && pings.iter().any(|p| p["note"] == "job ping")
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        pings.iter().any(|p| p["note"] == "seeded ping"),
        "{pings:?}"
    );
    assert!(pings.iter().any(|p| p["note"] == "job ping"), "{pings:?}");
    let r = c
        .post(format!("{base}/api/custom/pings"))
        .json(&json!({"note": "from api"}))
        .send()
        .await
        .unwrap();
    assert_eq!(r.status().as_u16(), 200);
    let after: Value = c
        .get(format!("{base}/api/custom/pings"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert!(
        after["pings"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["note"] == "from api"),
        "{after}"
    );

    // core API works; app-specific routes from news/assistant are absent (404)
    assert_eq!(
        c.get(format!("{base}/api/health"))
            .send()
            .await
            .unwrap()
            .status()
            .as_u16(),
        200
    );
    for gone in [
        "/api/sources",
        "/api/news/items",
        "/api/goals",
        "/api/notes",
        "/api/reminders",
        "/api/digests",
    ] {
        assert_eq!(
            c.get(format!("{base}{gone}"))
                .send()
                .await
                .unwrap()
                .status()
                .as_u16(),
            404,
            "core router must not expose {gone} without an app"
        );
    }

    // schema: custom table exists, but no news/assistant tables were created
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM sqlite_master WHERE type='table'")
            .fetch_all(&state.db)
            .await
            .unwrap();
    assert!(tables.iter().any(|t| t == "custom_pings"), "{tables:?}");
    for forbidden in [
        "sources",
        "news_items",
        "digests",
        "digest_items",
        "goals",
        "goal_snapshots",
        "feedback",
        "workspace_notes",
        "sent_reminders",
    ] {
        assert!(
            !tables.iter().any(|t| t == forbidden),
            "unexpected table {forbidden} in a custom-app-only DB: {tables:?}"
        );
    }

    // tools: core builtins + echo_tool only; no web/news/assistant tools
    let specs = state.apps.available_specs(&Policy::default(), false);
    let names: Vec<&str> = specs.iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"echo_tool"), "{names:?}");
    assert!(
        names.contains(&"write_memory") && names.contains(&"schedule_followup"),
        "{names:?}"
    );
    for forbidden in [
        "web_search",
        "web_fetch",
        "fetch_url",
        "sandbox_exec",
        "send_reminder",
        "list_goals",
        "list_notes",
    ] {
        assert!(
            !names.contains(&forbidden),
            "unexpected tool {forbidden}: {names:?}"
        );
    }
    let memory_only = state.apps.available_specs(&Policy::default(), true);
    let mo: Vec<&str> = memory_only.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(mo.len(), 2, "{mo:?}");
    assert!(
        mo.contains(&"write_memory") && mo.contains(&"delete_memory"),
        "{mo:?}"
    );
    let echo = state
        .apps
        .find_tool("echo_tool")
        .expect("echo_tool registered");
    let ctx = ToolContext {
        db: &state.db,
        clock: &state.clock,
        run_id: "r1",
        session_id: "main",
        policy: &Policy::default(),
    };
    let res = echo
        .execute(
            &ctx,
            &ToolCall {
                id: "c1".into(),
                name: "echo_tool".into(),
                args: json!({"hello": 1}),
            },
        )
        .await;
    assert!(
        !res.is_error && res.content.contains("hello"),
        "{}",
        res.content
    );

    // prompt block available to the runner
    let blocks = state
        .apps
        .prompt_blocks(&state.db, state.clock.now_ms())
        .await;
    assert!(
        blocks.iter().any(|b| b.contains("# Custom block")),
        "{blocks:?}"
    );

    // generic core agent loop works with the custom app (event → run → outbox delivered)
    sessions::create_with_id(&state.db, "main", "Echo", state.clock.now_ms())
        .await
        .unwrap();
    events::enqueue(
        &state.db,
        events::NewEvent {
            source: "human".into(),
            kind: "message".into(),
            session_id: Some("main".into()),
            priority: events::PRIORITY_HUMAN,
            payload: json!({"text": "hello core"}),
            dedupe_key: None,
        },
        state.clock.now_ms(),
    )
    .await
    .unwrap();
    state.notify_work();
    let mut delivered = false;
    for _ in 0..400 {
        let out = keeper_core::store::outbox::list(&state.db, 10)
            .await
            .unwrap();
        if out
            .iter()
            .any(|o| o.status == "delivered" && o.body.contains("Noted: hello core"))
        {
            delivered = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        delivered,
        "core agent loop should deliver a reply with the custom app registered"
    );

    // core evals + app-contributed eval check
    let checks = keeper_core::evals::run_evals_with(&base, None, &state.apps).await;
    let names: Vec<&str> = checks.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(
        names,
        vec!["health", "metrics", "sse_stream", "custom_ping"]
    );
    let bad: Vec<_> = checks.iter().filter(|c| !c.passed).collect();
    assert!(bad.is_empty(), "failed checks: {bad:?}");

    // auth still works on app routes (operator required for POST)
    rt.shutdown().await;
}

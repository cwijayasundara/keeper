//! In-process runner micro-benchmark (no HTTP): enqueue → claim → run_batch → finish.
//!
//! Usage: cargo run --release --example runbench -- --n 500
//! Prints p50/p95 ms per run, for comparison with the Python reference's in-process
//! Deep Agents graph invoke (bench/compare/micro.py).
use keeper::agent::runner::{LoopDeps, run_batch};
use keeper::bus::EventBus;
use keeper::clock::Clock;
use keeper::db::{connect, migrate};
use keeper::model::Provider;
use keeper::model::mock::MockProvider;
use keeper::policy::Policy;
use keeper::store::events::{self, NewEvent, PRIORITY_HUMAN};
use keeper::store::sessions;
use serde_json::json;
use std::path::PathBuf;
use std::time::Instant;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut n: usize = 500;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--n" {
            n = it.next().and_then(|v| v.parse().ok()).unwrap_or(500);
        }
    }
    let dir = tempfile::tempdir()?;
    let db = connect(&dir.path().join("runbench.db")).await?;
    migrate(&db).await?;
    let clock = Clock::manual(chrono::Utc::now());
    let mut policy = Policy::default();
    policy.budgets.max_model_calls_per_hour = 10_000_000;
    policy.budgets.max_steps_per_run = 12;
    policy.tools.deny = vec!["web_search".into(), "web_fetch".into(), "fetch_url".into()];
    let bus = EventBus::new(1024);
    let kill_path: PathBuf = dir.path().join("KILL");
    let provider = MockProvider::heuristic();
    let apps = keeper::apps::all();

    let mut lats = Vec::with_capacity(n);
    for i in 0..n {
        let sid = format!("s{i}");
        sessions::create_with_id(&db, &sid, "bench", clock.now_ms()).await?;
        events::enqueue(
            &db,
            NewEvent {
                source: "human".into(),
                kind: "message".into(),
                session_id: Some(sid.clone()),
                priority: PRIORITY_HUMAN,
                payload: json!({"text": format!("bench message {i}")}),
                dedupe_key: None,
            },
            clock.now_ms(),
        )
        .await?;
        let t0 = Instant::now();
        let batch = events::claim_batch(&db, clock.now_ms()).await?.expect("batch");
        let deps = LoopDeps {
            db: &db,
            clock: &clock,
            provider: &provider as &dyn Provider,
            policy: &policy,
            kill_path: &kill_path,
            bus: &bus,
            apps: apps.clone(),
        };
        let run = run_batch(&deps, batch).await?;
        lats.push(t0.elapsed().as_secs_f64() * 1000.0);
        if run.status != "done" {
            anyhow::bail!("run not done: {}", run.status);
        }
    }
    lats.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| lats[((lats.len() as f64 - 1.0) * q).round() as usize];
    println!(
        "{{\"impl\":\"rust\",\"kind\":\"in_process_runner_mock\",\"n\":{},\"p50_ms\":{:.3},\"p95_ms\":{:.3},\"mean_ms\":{:.3}}}",
        n,
        p(0.50),
        p(0.95),
        lats.iter().sum::<f64>() / lats.len() as f64
    );
    Ok(())
}

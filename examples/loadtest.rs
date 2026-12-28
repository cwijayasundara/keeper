//! Load generator for Keeper.
//!
//! Usage:
//!   cargo run --release --example loadtest -- --base http://127.0.0.1:8800 --scenario e2e --concurrency 1000 --count 1000
//!
//! Scenarios: http-post, http-read, http-mixed, e2e, sse
use futures_util::StreamExt;
use serde_json::{Value, json};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

struct Args {
    base: String,
    scenario: String,
    concurrency: usize,
    count: usize,
    sse_clients: usize,
    message: String,
    deadline_secs: u64,
}

fn parse_args() -> Args {
    let mut a = Args {
        base: "http://127.0.0.1:8800".into(),
        scenario: "e2e".into(),
        concurrency: 1000,
        count: 1000,
        sse_clients: 200,
        message: "load message {i}".into(),
        deadline_secs: 300,
    };
    let mut it = std::env::args().skip(1);
    while let Some(flag) = it.next() {
        let val = it.next().unwrap_or_default();
        match flag.as_str() {
            "--base" => a.base = val,
            "--scenario" => a.scenario = val,
            "--concurrency" => a.concurrency = val.parse().unwrap_or(a.concurrency),
            "--count" => a.count = val.parse().unwrap_or(a.count),
            "--sse-clients" => a.sse_clients = val.parse().unwrap_or(a.sse_clients),
            "--message" => a.message = val,
            "--deadline-secs" => a.deadline_secs = val.parse().unwrap_or(a.deadline_secs),
            _ => {}
        }
    }
    a
}

fn pct(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() as f64 - 1.0) * p).round() as usize;
    sorted[idx]
}

fn report(label: &str, latencies_ms: &mut [f64], errors: u64) {
    latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = latencies_ms.len();
    let sum: f64 = latencies_ms.iter().sum();
    let mean = if n > 0 { sum / n as f64 } else { 0.0 };
    println!(
        "{label}: n={n} errors={errors}  mean={mean:.1}ms  p50={:.1}ms  p95={:.1}ms  p99={:.1}ms  max={:.1}ms",
        pct(latencies_ms, 0.50),
        pct(latencies_ms, 0.95),
        pct(latencies_ms, 0.99),
        latencies_ms.last().copied().unwrap_or(0.0),
    );
}

fn msg_text(template: &str, i: usize) -> String {
    template.replace("{i}", &i.to_string())
}

fn client() -> reqwest::Client {
    reqwest::Client::builder()
        .pool_max_idle_per_host(64)
        .timeout(Duration::from_secs(60))
        .build()
        .unwrap()
}

async fn create_sessions(c: &reqwest::Client, base: &str, count: usize) -> Vec<String> {
    let mut ids = Vec::with_capacity(count);
    let sem = Arc::new(Semaphore::new(64));
    let mut set = tokio::task::JoinSet::new();
    for i in 0..count {
        let c = c.clone();
        let base = base.to_string();
        let sem = sem.clone();
        set.spawn(async move {
            let _permit = sem.acquire().await.unwrap();
            let resp: Value = c
                .post(format!("{base}/api/sessions"))
                .json(&json!({"title": format!("lt-{i}")}))
                .send()
                .await
                .unwrap()
                .json()
                .await
                .unwrap();
            resp["id"].as_str().unwrap().to_string()
        });
    }
    while let Some(r) = set.join_next().await {
        ids.push(r.unwrap());
    }
    ids
}

async fn post(c: &reqwest::Client, base: &str, session: &str, text: &str) -> Result<(), String> {
    let resp = c
        .post(format!("{base}/api/sessions/{session}/messages"))
        .json(&json!({"text": text}))
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if resp.status().is_success() {
        Ok(())
    } else {
        Err(format!("HTTP {}", resp.status()))
    }
}

async fn run_posts(
    c: &reqwest::Client,
    base: &str,
    ids: &[String],
    concurrency: usize,
    repeat: usize,
    template: &str,
) -> (Vec<f64>, u64, Duration) {
    let sem = Arc::new(Semaphore::new(concurrency));
    let errors = Arc::new(AtomicU64::new(0));
    let started = Instant::now();
    let mut set = tokio::task::JoinSet::new();
    for (i, sid) in ids.iter().enumerate() {
        for r in 0..repeat {
            let c = c.clone();
            let base = base.to_string();
            let sid = sid.clone();
            let sem = sem.clone();
            let errors = errors.clone();
            let text = msg_text(template, i * repeat + r);
            set.spawn(async move {
                let _permit = sem.acquire().await.unwrap();
                let t = Instant::now();
                let res = post(&c, &base, &sid, &text).await;
                if res.is_err() {
                    errors.fetch_add(1, Ordering::Relaxed);
                }
                t.elapsed().as_secs_f64() * 1000.0
            });
        }
    }
    let mut lat = Vec::new();
    while let Some(r) = set.join_next().await {
        lat.push(r.unwrap());
    }
    (lat, errors.load(Ordering::Relaxed), started.elapsed())
}

async fn scenario_http_post(args: &Args) {
    let c = client();
    let ids = create_sessions(&c, &args.base, args.count).await;
    let (mut lat, errors, elapsed) =
        run_posts(&c, &args.base, &ids, args.concurrency, 1, &args.message).await;
    let n = lat.len();
    report("http-post", &mut lat, errors);
    println!(
        "  wall={:.2}s  throughput={:.0} req/s",
        elapsed.as_secs_f64(),
        n as f64 / elapsed.as_secs_f64()
    );
}

async fn scenario_http_read(args: &Args) {
    let c = client();
    let ids = create_sessions(&c, &args.base, args.count).await;
    // one message per session so the session has content to read
    run_posts(&c, &args.base, &ids, args.concurrency, 1, &args.message).await;
    let sem = Arc::new(Semaphore::new(args.concurrency));
    let errors = Arc::new(AtomicU64::new(0));
    let mut set = tokio::task::JoinSet::new();
    let started = Instant::now();
    for (i, sid) in ids.iter().enumerate() {
        let c = c.clone();
        let base = args.base.clone();
        let sid = sid.clone();
        let sem = sem.clone();
        let errors = errors.clone();
        set.spawn(async move {
            let _permit = sem.acquire().await.unwrap();
            let t = Instant::now();
            let ok = c
                .get(format!("{base}/api/sessions/{sid}"))
                .send()
                .await
                .map(|r| r.status().is_success())
                .unwrap_or(false);
            if !ok {
                errors.fetch_add(1, Ordering::Relaxed);
            }
            let _ = i;
            t.elapsed().as_secs_f64() * 1000.0
        });
    }
    let mut lat = Vec::new();
    while let Some(r) = set.join_next().await {
        lat.push(r.unwrap());
    }
    let elapsed = started.elapsed();
    report(
        "http-read (GET /api/sessions/:id)",
        &mut lat,
        errors.load(Ordering::Relaxed),
    );
    println!(
        "  throughput={:.0} req/s",
        args.count as f64 / elapsed.as_secs_f64()
    );
}

async fn scenario_e2e(args: &Args) {
    let c = client();
    let ids = create_sessions(&c, &args.base, args.count).await;
    let started = Instant::now();
    // Fire the posts concurrently (concurrency cap = concurrency).
    let sem = Arc::new(Semaphore::new(args.concurrency));
    let errors = Arc::new(AtomicU64::new(0));
    let mut set = tokio::task::JoinSet::new();
    let posted_at = Arc::new(tokio::sync::Mutex::new(std::collections::HashMap::<
        String,
        Instant,
    >::new()));
    let template = args.message.clone();
    for (i, sid) in ids.iter().enumerate() {
        let c = c.clone();
        let base = args.base.clone();
        let sid = sid.clone();
        let sem = sem.clone();
        let errors = errors.clone();
        let posted_at = posted_at.clone();
        let text = msg_text(&template, i);
        set.spawn(async move {
            let _permit = sem.acquire().await.unwrap();
            let t = Instant::now();
            if post(&c, &base, &sid, &text).await.is_err() {
                errors.fetch_add(1, Ordering::Relaxed);
            }
            posted_at.lock().await.insert(sid, t);
        });
    }
    let mut enqueue_lat = Vec::new();
    while let Some(r) = set.join_next().await {
        let _ = r;
        enqueue_lat.push(0.0);
    }
    let post_done = started.elapsed();
    let idset: std::collections::HashSet<String> = ids.iter().cloned().collect();
    // Poll runs until every session has a terminal run.
    let mut done_at: std::collections::HashMap<String, Instant> = std::collections::HashMap::new();
    let terminal = ["done", "failed", "aborted", "deferred", "interrupted"];
    let deadline = Instant::now() + Duration::from_secs(args.deadline_secs);
    while Instant::now() < deadline {
        let runs: Vec<Value> = c
            .get(format!("{}/api/runs?limit={}", args.base, args.count + 16))
            .send()
            .await
            .unwrap()
            .json()
            .await
            .unwrap();
        let now = Instant::now();
        for r in &runs {
            let sid = r["session_id"].as_str().unwrap_or("");
            let st = r["status"].as_str().unwrap_or("");
            if idset.contains(sid) && terminal.contains(&st) && !done_at.contains_key(sid) {
                done_at.insert(sid.to_string(), now);
            }
        }
        if done_at.len() >= idset.len() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let total = started.elapsed();
    let posted = posted_at.lock().await;
    let mut e2e: Vec<f64> = done_at
        .iter()
        .filter_map(|(sid, done)| {
            posted
                .get(sid)
                .map(|p| done.duration_since(*p).as_secs_f64() * 1000.0)
        })
        .collect();
    e2e.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let errs = errors.load(Ordering::Relaxed);
    println!(
        "e2e: sessions={} completed={} errors={errs}  enqueue_phase={:.2}s  total_wall={:.2}s  runs/sec={:.0}",
        ids.len(),
        done_at.len(),
        post_done.as_secs_f64(),
        total.as_secs_f64(),
        done_at.len() as f64 / total.as_secs_f64()
    );
    // Final pass over the newest runs for this round: status breakdown, model calls, sample error.
    let final_runs: Vec<Value> = match c
        .get(format!("{}/api/runs?limit={}", args.base, args.count + 16))
        .send()
        .await
    {
        Ok(resp) => resp.json().await.unwrap_or_default(),
        Err(_) => Vec::new(),
    };
    let mut by_status: std::collections::BTreeMap<String, usize> =
        std::collections::BTreeMap::new();
    let mut model_calls: i64 = 0;
    let mut sample_error: Option<String> = None;
    for r in &final_runs {
        let sid = r["session_id"].as_str().unwrap_or("");
        if !idset.contains(sid) {
            continue;
        }
        let st = format!(
            "{} / {}",
            r["status"].as_str().unwrap_or("?"),
            r["outcome"].as_str().unwrap_or("-")
        );
        *by_status.entry(st).or_default() += 1;
        model_calls += r["model_calls"].as_i64().unwrap_or(0);
        if sample_error.is_none() && r["error"].is_string() {
            sample_error = Some(format!("{}: {}", sid, r["error"].as_str().unwrap_or("")));
        }
    }
    println!(
        "  status breakdown: {:?}  total_model_calls={model_calls}  avg_calls_per_run={:.2}",
        by_status,
        model_calls as f64 / done_at.len().max(1) as f64
    );
    if let Some(e) = sample_error {
        println!("  sample error: {e}");
    }
    println!(
        "  message -> run-complete latency (25ms poll granularity): p50={:.0}ms p95={:.0}ms p99={:.0}ms max={:.0}ms",
        pct(&e2e, 0.50),
        pct(&e2e, 0.95),
        pct(&e2e, 0.99),
        e2e.last().copied().unwrap_or(0.0)
    );
}

async fn scenario_sse(args: &Args) {
    let c = client();
    let ids = create_sessions(&c, &args.base, args.count).await;
    let events = Arc::new(AtomicU64::new(0));
    let connected = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::new();
    for _ in 0..args.sse_clients {
        let c = c.clone();
        let base = args.base.clone();
        let events = events.clone();
        let connected = connected.clone();
        handles.push(tokio::spawn(async move {
            let Ok(resp) = c.get(format!("{base}/api/stream")).send().await else {
                return;
            };
            if !resp.status().is_success() {
                return;
            }
            connected.fetch_add(1, Ordering::Relaxed);
            let mut stream = resp.bytes_stream();
            while let Some(Ok(chunk)) = stream.next().await {
                let text = String::from_utf8_lossy(&chunk);
                let n = text.matches("event:").count() as u64;
                events.fetch_add(n, Ordering::Relaxed);
            }
        }));
    }
    // let the SSE connections establish
    tokio::time::sleep(Duration::from_millis(800)).await;
    let (mut lat, errors, elapsed) =
        run_posts(&c, &args.base, &ids, args.concurrency, 1, &args.message).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    report("sse-driver http-post", &mut lat, errors);
    println!(
        "  sse clients connected={} events_received={}  post_wall={:.2}s  req/s={:.0}",
        connected.load(Ordering::Relaxed),
        events.load(Ordering::Relaxed),
        elapsed.as_secs_f64(),
        args.count as f64 / elapsed.as_secs_f64()
    );
    for h in handles {
        h.abort();
    }
}

#[tokio::main]
async fn main() {
    let args = parse_args();
    println!(
        "loadtest scenario={} base={} concurrency={} count={} sse_clients={}",
        args.scenario, args.base, args.concurrency, args.count, args.sse_clients
    );
    match args.scenario.as_str() {
        "http-post" => scenario_http_post(&args).await,
        "http-read" => scenario_http_read(&args).await,
        "e2e" => scenario_e2e(&args).await,
        "sse" => scenario_sse(&args).await,
        other => eprintln!("unknown scenario {other}"),
    }
}

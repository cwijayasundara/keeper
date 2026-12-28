//! Equal-request provider probe: the same chat completion through Keeper's rig client.
//!
//! Pairs with `bench/compare/provider_probe.py` (the same messages through LangChain's
//! ChatFireworks client) so provider latency can be compared with *identical* request
//! content — no harness prompt/tool differences.
//!
//! Usage: FIREWORKS_API_KEY=... cargo run --release --example provider_probe -- --n 10
use keeper::model::{ChatMessage, CompletionRequest, Provider};
use keeper::model::rig::RigProvider;
use std::time::Instant;

const SYSTEM: &str = "You are a helpful assistant. Reply with the exact text requested and nothing else.";
const USER: &str = "Reply with exactly: ok 7. Do not call any tools.";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut n: usize = 10;
    let mut it = std::env::args().skip(1);
    while let Some(a) = it.next() {
        if a == "--n" {
            n = it.next().and_then(|v| v.parse().ok()).unwrap_or(10);
        }
    }
    let key = std::env::var("FIREWORKS_API_KEY")
        .map_err(|_| anyhow::anyhow!("FIREWORKS_API_KEY is required"))?;
    let base = std::env::var("KEEPER_BASE_URL")
        .unwrap_or_else(|_| "https://api.fireworks.ai/inference/v1".to_string());
    let model = std::env::var("KEEPER_MODEL")
        .unwrap_or_else(|_| "accounts/fireworks/models/deepseek-v4p1-flash-1214".to_string());
    let provider = RigProvider::openai_compatible(&base, &key, &model, "fireworks");

    let req = CompletionRequest {
        system: SYSTEM.to_string(),
        messages: vec![ChatMessage::user(USER)],
        tools: Vec::new(),
    };
    let mut lats = Vec::with_capacity(n);
    let mut input_tokens = 0i64;
    let mut output_tokens = 0i64;
    let mut calls = 0i64;
    for i in 0..n {
        let t0 = Instant::now();
        match provider.complete(&req).await {
            Ok(resp) => {
                lats.push(t0.elapsed().as_secs_f64() * 1000.0);
                input_tokens += resp.usage.input_tokens as i64;
                output_tokens += resp.usage.output_tokens as i64;
                calls += 1;
            }
            Err(e) => eprintln!("call {i} failed: {e}"),
        }
    }
    lats.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| if lats.is_empty() { 0.0 } else { lats[((lats.len() as f64 - 1.0) * q).round() as usize] };
    let mean = if lats.is_empty() { 0.0 } else { lats.iter().sum::<f64>() / lats.len() as f64 };
    println!(
        "{{\"impl\":\"rust-rig\",\"n\":{},\"calls\":{},\"p50_ms\":{:.1},\"p95_ms\":{:.1},\"mean_ms\":{:.1},\"min_ms\":{:.1},\"max_ms\":{:.1},\"input_tokens\":{},\"output_tokens\":{}}}",
        n,
        calls,
        p(0.50),
        p(0.95),
        mean,
        lats.first().copied().unwrap_or(0.0),
        lats.last().copied().unwrap_or(0.0),
        input_tokens / calls.max(1),
        output_tokens / calls.max(1),
    );
    Ok(())
}

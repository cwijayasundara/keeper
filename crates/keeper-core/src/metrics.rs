//! In-process counters exported on /metrics (Prometheus text format).
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};

#[derive(Default)]
pub struct Metrics {
    pub http_total: AtomicU64,
    pub http_4xx: AtomicU64,
    pub http_5xx: AtomicU64,
    pub runs_started: AtomicU64,
    pub runs_finished: AtomicU64,
    pub model_calls: AtomicU64,
    pub provider_retries: AtomicU64,
    pub provider_errors: AtomicU64,
    pub sse_clients: AtomicI64,
}

impl Metrics {
    pub fn http(&self, status: u16) {
        self.http_total.fetch_add(1, Ordering::Relaxed);
        if (400..500).contains(&status) {
            self.http_4xx.fetch_add(1, Ordering::Relaxed);
        } else if status >= 500 {
            self.http_5xx.fetch_add(1, Ordering::Relaxed);
        }
    }
    pub fn run_started(&self) {
        self.runs_started.fetch_add(1, Ordering::Relaxed);
    }
    pub fn run_finished(&self) {
        self.runs_finished.fetch_add(1, Ordering::Relaxed);
    }
    pub fn model_call(&self) {
        self.model_calls.fetch_add(1, Ordering::Relaxed);
    }
    pub fn provider_retry(&self) {
        self.provider_retries.fetch_add(1, Ordering::Relaxed);
    }
    pub fn provider_error(&self) {
        self.provider_errors.fetch_add(1, Ordering::Relaxed);
    }
    pub fn sse_connect(&self) {
        self.sse_clients.fetch_add(1, Ordering::Relaxed);
    }
    pub fn sse_disconnect(&self) {
        self.sse_clients.fetch_sub(1, Ordering::Relaxed);
    }
    pub fn get(&self, c: &AtomicU64) -> u64 {
        c.load(Ordering::Relaxed)
    }
    pub fn sse_count(&self) -> i64 {
        self.sse_clients.load(Ordering::Relaxed)
    }
}

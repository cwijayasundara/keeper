//! Sliding-window per-actor rate limiter for message ingestion.
use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Default)]
pub struct RateLimiter {
    windows: Mutex<HashMap<String, VecDeque<Instant>>>,
}

impl RateLimiter {
    /// `limit_per_min == 0` disables limiting. Returns Err(retry_after_secs) when exceeded.
    pub fn check(&self, actor: &str, limit_per_min: u32) -> Result<(), u64> {
        if limit_per_min == 0 {
            return Ok(());
        }
        let window = Duration::from_secs(60);
        let now = Instant::now();
        let mut map = self.windows.lock().unwrap();
        let q = map.entry(actor.to_string()).or_default();
        while let Some(t) = q.front() {
            if now.duration_since(*t) > window {
                q.pop_front();
            } else {
                break;
            }
        }
        if q.len() >= limit_per_min as usize {
            let oldest = *q.front().unwrap();
            let wait = window.saturating_sub(now.duration_since(oldest));
            return Err(wait.as_secs().max(1));
        }
        q.push_back(now);
        Ok(())
    }
}

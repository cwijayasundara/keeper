use chrono::{DateTime, Duration, Utc};
use std::sync::{Arc, Mutex};
use std::time::Instant;

struct State {
    start_ms: i64,
    rebased_at: Instant,
    scale: f64,
    offset_ms: i64,
}

/// Cloneable simulated clock: `now = start + elapsed_since_rebase * scale + offset`.
#[derive(Clone)]
pub struct Clock {
    inner: Arc<Mutex<State>>,
}

impl Clock {
    pub fn scaled(start: DateTime<Utc>, scale: f64) -> Clock {
        Clock {
            inner: Arc::new(Mutex::new(State {
                start_ms: start.timestamp_millis(),
                rebased_at: Instant::now(),
                scale,
                offset_ms: 0,
            })),
        }
    }

    /// A frozen clock (scale 0) that only moves on `advance`.
    pub fn manual(start: DateTime<Utc>) -> Clock {
        Clock::scaled(start, 0.0)
    }

    pub fn now_ms(&self) -> i64 {
        let s = self.inner.lock().unwrap();
        let elapsed_ms = s.rebased_at.elapsed().as_secs_f64() * 1000.0;
        s.start_ms + (elapsed_ms * s.scale).round() as i64 + s.offset_ms
    }

    pub fn now(&self) -> DateTime<Utc> {
        DateTime::from_timestamp_millis(self.now_ms()).unwrap_or_else(Utc::now)
    }

    pub fn scale(&self) -> f64 {
        self.inner.lock().unwrap().scale
    }

    /// Change speed without jumping the current time.
    pub fn set_scale(&self, scale: f64) {
        let mut s = self.inner.lock().unwrap();
        let elapsed_ms = s.rebased_at.elapsed().as_secs_f64() * 1000.0;
        s.offset_ms += (elapsed_ms * s.scale).round() as i64;
        s.rebased_at = Instant::now();
        s.scale = scale;
    }

    pub fn advance(&self, d: Duration) {
        self.inner.lock().unwrap().offset_ms += d.num_milliseconds();
    }
}

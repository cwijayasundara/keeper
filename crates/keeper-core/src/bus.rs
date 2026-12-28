use serde::Serialize;
use serde_json::Value;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tokio::sync::broadcast;

#[derive(Clone, Debug, Serialize)]
pub struct StreamEvent {
    pub seq: u64,
    pub kind: String,
    pub payload: Value,
}

struct Inner {
    tx: broadcast::Sender<StreamEvent>,
    seq: AtomicU64,
    history: Mutex<VecDeque<StreamEvent>>,
    history_cap: usize,
}

/// In-process SSE event bus with a bounded replay buffer (for `Last-Event-ID` reconnect).
/// Publishing never blocks and tolerates zero receivers.
#[derive(Clone)]
pub struct EventBus {
    inner: Arc<Inner>,
}

/// Result of asking the bus what a reconnecting client missed.
#[derive(Clone, Debug)]
pub struct Replay {
    /// Buffered events with seq strictly greater than the requested id.
    pub events: Vec<StreamEvent>,
    /// True when the requested id is older than the buffer, so missed events were evicted and
    /// the client must resync from a snapshot instead.
    pub gap: bool,
}

impl EventBus {
    pub fn new(capacity: usize) -> EventBus {
        let (tx, _rx) = broadcast::channel(capacity.max(1));
        EventBus {
            inner: Arc::new(Inner {
                tx,
                seq: AtomicU64::new(1),
                history: Mutex::new(VecDeque::new()),
                history_cap: capacity.max(1),
            }),
        }
    }

    pub fn publish(&self, kind: &str, payload: Value) -> u64 {
        let seq = self.inner.seq.fetch_add(1, Ordering::Relaxed);
        let event = StreamEvent {
            seq,
            kind: kind.to_string(),
            payload,
        };
        {
            let mut hist = self.inner.history.lock().unwrap();
            if hist.len() >= self.inner.history_cap {
                hist.pop_front();
            }
            hist.push_back(event.clone());
        }
        let _ = self.inner.tx.send(event);
        seq
    }

    /// Highest sequence number published so far (0 when nothing was published).
    pub fn latest_seq(&self) -> u64 {
        self.inner.seq.load(Ordering::Relaxed).saturating_sub(1)
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StreamEvent> {
        self.inner.tx.subscribe()
    }

    /// Events missed after `last_id`; `gap` is set when the buffer no longer holds the next seq.
    pub fn replay_after(&self, last_id: u64) -> Replay {
        let hist = self.inner.history.lock().unwrap();
        let first_available = hist.front().map(|e| e.seq);
        let gap = match first_available {
            Some(first) => last_id + 1 < first,
            None => false,
        };
        let events = hist.iter().filter(|e| e.seq > last_id).cloned().collect();
        Replay { events, gap }
    }
}

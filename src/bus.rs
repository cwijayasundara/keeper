use serde::Serialize;
use serde_json::Value;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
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
}

/// In-process SSE event bus. Publishing never blocks and tolerates zero receivers.
#[derive(Clone)]
pub struct EventBus {
    inner: Arc<Inner>,
}

impl EventBus {
    pub fn new(capacity: usize) -> EventBus {
        let (tx, _rx) = broadcast::channel(capacity);
        EventBus {
            inner: Arc::new(Inner {
                tx,
                seq: AtomicU64::new(1),
            }),
        }
    }

    pub fn publish(&self, kind: &str, payload: Value) -> u64 {
        let seq = self.inner.seq.fetch_add(1, Ordering::Relaxed);
        let _ = self.inner.tx.send(StreamEvent {
            seq,
            kind: kind.to_string(),
            payload,
        });
        seq
    }

    pub fn subscribe(&self) -> broadcast::Receiver<StreamEvent> {
        self.inner.tx.subscribe()
    }
}

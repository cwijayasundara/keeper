use crate::bus::EventBus;
use crate::config::Config;
use crate::db::Db;
use crate::store::outbox;
use serde_json::json;
use std::time::Duration;

/// How outbox messages are delivered. Default: mark delivered in-DB (the console Feed).
#[derive(Clone, Debug)]
pub struct DispatchConfig {
    pub webhook_url: Option<String>,
    pub webhook_token: Option<String>,
    pub max_attempts: u32,
    pub retry_base_ms: u64,
}

impl Default for DispatchConfig {
    fn default() -> Self {
        DispatchConfig {
            webhook_url: None,
            webhook_token: None,
            max_attempts: 5,
            retry_base_ms: 5000,
        }
    }
}

impl DispatchConfig {
    pub fn from_config(c: &Config) -> Self {
        DispatchConfig {
            webhook_url: c.outbox_webhook_url.clone(),
            webhook_token: c.outbox_webhook_token.clone(),
            max_attempts: c.outbox_max_attempts.max(1),
            retry_base_ms: c.outbox_retry_base_ms,
        }
    }
}

/// Deliver due outbox messages. With no webhook configured they are marked delivered in-DB
/// (shown in the console Feed). With a webhook URL each message is POSTed; failures retry with
/// exponential backoff and are dead-lettered (`failed`) after `max_attempts`.
pub async fn dispatch_pending(
    db: &Db,
    bus: &EventBus,
    now: i64,
    cfg: &DispatchConfig,
) -> anyhow::Result<usize> {
    let pending = outbox::pending_due(db, now, 50).await?;
    let mut delivered = 0;
    let client = if cfg.webhook_url.is_some() {
        Some(
            reqwest::Client::builder()
                .timeout(Duration::from_secs(5))
                .build()?,
        )
    } else {
        None
    };
    for item in pending {
        match (&cfg.webhook_url, &client) {
            (None, _) => {
                outbox::mark_delivered(db, item.id, now).await?;
                bus.publish(
                    "outbox_delivered",
                    json!({"id": item.id, "session_id": item.session_id}),
                );
                delivered += 1;
            }
            (Some(url), Some(client)) => {
                let mut req = client.post(url).json(&json!({
                    "id": item.id,
                    "run_id": item.run_id,
                    "session_id": item.session_id,
                    "body": item.body,
                    "created_at": item.created_at,
                }));
                if let Some(tok) = &cfg.webhook_token {
                    req = req.bearer_auth(tok);
                }
                let outcome = match req.send().await {
                    Ok(r) if r.status().is_success() => Ok(()),
                    Ok(r) => Err(format!("webhook HTTP {}", r.status().as_u16())),
                    Err(e) => Err(format!("webhook transport: {e}")),
                };
                match outcome {
                    Ok(()) => {
                        outbox::mark_delivered(db, item.id, now).await?;
                        bus.publish(
                            "outbox_delivered",
                            json!({"id": item.id, "session_id": item.session_id}),
                        );
                        delivered += 1;
                    }
                    Err(err) => {
                        let attempt = item.attempts + 1;
                        let dead = attempt as u32 >= cfg.max_attempts;
                        let next = if dead {
                            None
                        } else {
                            let shift = item.attempts.min(6) as u32;
                            Some(now + (cfg.retry_base_ms.saturating_mul(1u64 << shift)) as i64)
                        };
                        outbox::record_failure(db, item.id, &err, next, now).await?;
                        tracing::warn!(id = item.id, attempt, dead, error = %err, "outbox webhook delivery failed");
                        bus.publish(
                            "outbox_delivery_failed",
                            json!({"id": item.id, "error": err, "attempt": attempt, "dead": dead}),
                        );
                    }
                }
            }
            _ => {}
        }
    }
    Ok(delivered)
}

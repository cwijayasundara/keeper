//! Provider decorator: per-call timeout, bounded retries with exponential backoff + jitter, and
//! a circuit breaker so a failing provider cannot burn every run or thread.
use crate::metrics::Metrics;
use crate::model::{CompletionRequest, CompletionResponse, Provider, ProviderError};
use async_trait::async_trait;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Debug)]
pub struct RetryConfig {
    pub max_attempts: u32,
    pub base_delay: Duration,
    pub timeout: Duration,
    pub breaker_failures: u32,
    pub breaker_open: Duration,
}

impl Default for RetryConfig {
    fn default() -> Self {
        RetryConfig {
            max_attempts: 3,
            base_delay: Duration::from_millis(250),
            timeout: Duration::from_secs(60),
            breaker_failures: 5,
            breaker_open: Duration::from_secs(30),
        }
    }
}

#[derive(Default)]
struct Breaker {
    consecutive_failures: u32,
    open_until: Option<Instant>,
}

pub struct RetryingProvider {
    inner: Arc<dyn Provider>,
    cfg: RetryConfig,
    breaker: Mutex<Breaker>,
    metrics: Arc<Metrics>,
}

impl RetryingProvider {
    pub fn new(inner: Arc<dyn Provider>, cfg: RetryConfig, metrics: Arc<Metrics>) -> Self {
        RetryingProvider {
            inner,
            cfg,
            breaker: Mutex::new(Breaker::default()),
            metrics,
        }
    }

    fn record_success(&self) {
        let mut b = self.breaker.lock().unwrap();
        b.consecutive_failures = 0;
        b.open_until = None;
    }

    fn record_failure(&self) {
        let mut b = self.breaker.lock().unwrap();
        b.consecutive_failures += 1;
        if b.consecutive_failures >= self.cfg.breaker_failures.max(1) {
            b.open_until = Some(Instant::now() + self.cfg.breaker_open);
        }
    }
}

fn jitter_ms(cap_ms: u64) -> u64 {
    if cap_ms == 0 {
        return 0;
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    nanos % (cap_ms + 1)
}

#[async_trait]
impl Provider for RetryingProvider {
    async fn complete(&self, req: &CompletionRequest) -> Result<CompletionResponse, ProviderError> {
        {
            let b = self.breaker.lock().unwrap();
            if let Some(until) = b.open_until
                && Instant::now() < until
            {
                self.metrics.provider_error();
                return Err(ProviderError::Other(
                    "provider circuit is open after repeated failures; retry shortly".into(),
                ));
            }
            // else: closed, or half-open after the open window — probe with one call
        }
        let max_attempts = self.cfg.max_attempts.max(1);
        for attempt in 1..=max_attempts {
            let call = tokio::time::timeout(self.cfg.timeout, self.inner.complete(req)).await;
            let outcome: Result<CompletionResponse, ProviderError> = match call {
                Ok(r) => r,
                Err(_) => Err(ProviderError::Retryable(format!(
                    "provider timeout after {}s",
                    self.cfg.timeout.as_secs()
                ))),
            };
            match outcome {
                Ok(resp) => {
                    self.metrics.model_call();
                    self.record_success();
                    return Ok(resp);
                }
                Err(e) => {
                    let retryable = matches!(e, ProviderError::Retryable(_));
                    if retryable && attempt < max_attempts {
                        self.metrics.provider_retry();
                        let backoff = self
                            .cfg
                            .base_delay
                            .saturating_mul(1u32 << (attempt - 1).min(6));
                        let jitter = Duration::from_millis(jitter_ms(
                            self.cfg.base_delay.as_millis() as u64 / 2,
                        ));
                        tracing::warn!(attempt, max_attempts, error = %e, "provider call failed; retrying");
                        tokio::time::sleep(backoff + jitter).await;
                        continue;
                    }
                    self.metrics.provider_error();
                    self.record_failure();
                    return Err(e);
                }
            }
        }
        self.metrics.provider_error();
        Err(ProviderError::Retryable(
            "provider attempts exhausted".into(),
        ))
    }

    /// Streaming variant: retries only while no delta has been emitted yet (tokens already sent
    /// to the user cannot be unsent, so a mid-stream failure is surfaced instead of retried).
    async fn stream(
        &self,
        req: &CompletionRequest,
        on_delta: &(dyn Fn(&str) + Send + Sync),
    ) -> Result<CompletionResponse, ProviderError> {
        {
            let b = self.breaker.lock().unwrap();
            if let Some(until) = b.open_until
                && Instant::now() < until
            {
                self.metrics.provider_error();
                return Err(ProviderError::Other(
                    "provider circuit is open after repeated failures; retry shortly".into(),
                ));
            }
        }
        let max_attempts = self.cfg.max_attempts.max(1);
        for attempt in 1..=max_attempts {
            let emitted = std::sync::atomic::AtomicBool::new(false);
            let cb = |delta: &str| {
                if !delta.is_empty() {
                    emitted.store(true, std::sync::atomic::Ordering::Relaxed);
                }
                on_delta(delta);
            };
            let call = tokio::time::timeout(self.cfg.timeout, self.inner.stream(req, &cb)).await;
            let outcome: Result<CompletionResponse, ProviderError> = match call {
                Ok(r) => r,
                Err(_) => Err(ProviderError::Retryable(format!(
                    "provider timeout after {}s",
                    self.cfg.timeout.as_secs()
                ))),
            };
            match outcome {
                Ok(resp) => {
                    self.metrics.model_call();
                    self.record_success();
                    return Ok(resp);
                }
                Err(e) => {
                    let emitted_any = emitted.load(std::sync::atomic::Ordering::Relaxed);
                    let retryable = matches!(e, ProviderError::Retryable(_));
                    if retryable && !emitted_any && attempt < max_attempts {
                        self.metrics.provider_retry();
                        let backoff = self
                            .cfg
                            .base_delay
                            .saturating_mul(1u32 << (attempt - 1).min(6));
                        let jitter = Duration::from_millis(jitter_ms(
                            self.cfg.base_delay.as_millis() as u64 / 2,
                        ));
                        tracing::warn!(attempt, max_attempts, error = %e, "provider stream failed before any delta; retrying");
                        tokio::time::sleep(backoff + jitter).await;
                        continue;
                    }
                    self.metrics.provider_error();
                    self.record_failure();
                    return Err(e);
                }
            }
        }
        self.metrics.provider_error();
        Err(ProviderError::Retryable(
            "provider attempts exhausted".into(),
        ))
    }

    fn name(&self) -> &str {
        self.inner.name()
    }
}

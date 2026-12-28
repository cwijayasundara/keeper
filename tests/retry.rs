use async_trait::async_trait;
use keeper::metrics::Metrics;
use keeper::model::mock::{MockProvider, ScriptedItem};
use keeper::model::retry::{RetryConfig, RetryingProvider};
use keeper::model::{CompletionRequest, CompletionResponse, Provider, ProviderError};
use std::sync::Arc;
use std::time::Duration;

fn req() -> CompletionRequest {
    CompletionRequest {
        system: "s".into(),
        messages: vec![],
        tools: vec![],
    }
}
fn script(
    items: Vec<ScriptedItem>,
    metrics: &Arc<Metrics>,
    cfg: RetryConfig,
) -> (Arc<MockProvider>, RetryingProvider) {
    let inner = Arc::new(MockProvider::scripted(items));
    let p = RetryingProvider::new(inner.clone(), cfg, metrics.clone());
    (inner, p)
}
fn fast_cfg() -> RetryConfig {
    RetryConfig {
        max_attempts: 3,
        base_delay: Duration::from_millis(1),
        timeout: Duration::from_secs(1),
        breaker_failures: 5,
        breaker_open: Duration::from_millis(50),
    }
}

#[tokio::test]
async fn retries_transient_errors_then_succeeds() {
    let m = Arc::new(Metrics::default());
    let (inner, p) = script(
        vec![
            ScriptedItem::RetryableError("429 rate limit".into()),
            CompletionResponse::text("ok").into(),
        ],
        &m,
        fast_cfg(),
    );
    let resp = p.complete(&req()).await.unwrap();
    assert_eq!(resp.text, "ok");
    assert_eq!(inner.requests().len(), 2);
    assert_eq!(m.get(&m.provider_retries), 1);
    assert_eq!(m.get(&m.model_calls), 1);
    assert_eq!(m.get(&m.provider_errors), 0);
}

#[tokio::test]
async fn gives_up_after_max_attempts() {
    let m = Arc::new(Metrics::default());
    let (inner, p) = script(
        vec![
            ScriptedItem::RetryableError("a".into()),
            ScriptedItem::RetryableError("b".into()),
            ScriptedItem::RetryableError("c".into()),
        ],
        &m,
        fast_cfg(),
    );
    let err = p.complete(&req()).await.unwrap_err();
    assert!(err.is_retryable(), "{err:?}");
    assert_eq!(inner.requests().len(), 3);
    assert_eq!(m.get(&m.provider_retries), 2);
    assert_eq!(m.get(&m.provider_errors), 1);
}

#[tokio::test]
async fn does_not_retry_non_retryable_errors() {
    let m = Arc::new(Metrics::default());
    let (inner, p) = script(
        vec![ScriptedItem::Error("400 bad request".into())],
        &m,
        fast_cfg(),
    );
    let err = p.complete(&req()).await.unwrap_err();
    assert!(!err.is_retryable());
    assert_eq!(inner.requests().len(), 1);
}

#[tokio::test]
async fn circuit_breaker_opens_and_recovers() {
    let m = Arc::new(Metrics::default());
    let cfg = RetryConfig {
        breaker_failures: 2,
        ..fast_cfg()
    };
    let (inner, p) = script(
        vec![
            ScriptedItem::Error("fatal 1".into()),
            ScriptedItem::Error("fatal 2".into()),
            CompletionResponse::text("recovered").into(),
        ],
        &m,
        cfg.clone(),
    );
    // two provider-level failures open the breaker
    assert!(p.complete(&req()).await.is_err());
    assert!(p.complete(&req()).await.is_err());
    let err = p.complete(&req()).await.unwrap_err();
    assert!(err.to_string().contains("circuit is open"), "{err}");
    assert_eq!(
        inner.requests().len(),
        2,
        "open breaker must not call the provider"
    );
    // after the open window it half-opens and succeeds, closing the breaker
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert_eq!(p.complete(&req()).await.unwrap().text, "recovered");
    assert_eq!(inner.requests().len(), 3);
}

struct SlowProvider;
#[async_trait]
impl Provider for SlowProvider {
    async fn complete(
        &self,
        _req: &CompletionRequest,
    ) -> Result<CompletionResponse, ProviderError> {
        tokio::time::sleep(Duration::from_millis(80)).await;
        Ok(CompletionResponse::text("late"))
    }
    fn name(&self) -> &str {
        "slow"
    }
}

#[tokio::test]
async fn timeouts_are_retryable() {
    let m = Arc::new(Metrics::default());
    let cfg = RetryConfig {
        max_attempts: 2,
        timeout: Duration::from_millis(15),
        base_delay: Duration::from_millis(1),
        ..RetryConfig::default()
    };
    let p = RetryingProvider::new(Arc::new(SlowProvider), cfg, m.clone());
    let err = p.complete(&req()).await.unwrap_err();
    assert!(err.to_string().contains("timeout"), "{err}");
    assert_eq!(m.get(&m.provider_retries), 1);
}

use crate::agent::runner::{LoopDeps, run_batch};
use crate::runtime::{AppState, kill_path};
use crate::store::events;
use serde_json::json;

/// Claim and run one batch if the worker is not killed. Returns `true` when work was attempted.
pub async fn worker_tick(state: &AppState) -> anyhow::Result<bool> {
    let kill = kill_path(&state.config);
    if kill.exists() {
        return Ok(false);
    }
    let now = state.clock.now_ms();
    let Some(batch) = events::claim_batch(&state.db, now).await? else {
        return Ok(false);
    };
    let ids: Vec<i64> = batch.events.iter().map(|e| e.id).collect();
    let deps = LoopDeps {
        db: &state.db,
        clock: &state.clock,
        provider: state.provider.as_ref(),
        policy: &state.policy,
        kill_path: &kill,
        bus: &state.bus,
    };
    if let Err(e) = run_batch(&deps, batch).await {
        tracing::warn!("run_batch failed: {e}");
        events::release_retry_or_fail(&state.db, &ids).await?;
        state
            .bus
            .publish("event_enqueued", json!({"kind": "retry"}));
    }
    Ok(true)
}

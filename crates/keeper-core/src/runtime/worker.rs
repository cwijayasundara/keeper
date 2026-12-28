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
    let run_id = batch.run_id.clone();
    state.metrics.run_started();
    tracing::info!(
        session = %batch.session_id,
        events = batch.events.len(),
        event_ids = ?ids,
        kinds = ?batch.events.iter().map(|e| e.kind.as_str()).collect::<Vec<_>>(),
        "claimed inbox batch"
    );
    let deps = LoopDeps {
        db: &state.db,
        clock: &state.clock,
        provider: state.provider.as_ref(),
        policy: &state.policy,
        kill_path: &kill,
        bus: &state.bus,
        apps: state.apps.clone(),
    };
    let started = std::time::Instant::now();
    match run_batch(&deps, batch).await {
        Ok(run) => {
            state.metrics.run_finished();
            crate::agent::runner::log_run_finished(&run, started.elapsed().as_millis())
        }
        Err(e) => {
            tracing::warn!(run_id = %run_id, "run_batch failed for events {ids:?}: {e}");
            events::release_retry_or_fail(&state.db, &ids, state.clock.now_ms()).await?;
            state
                .bus
                .publish("event_enqueued", json!({"kind": "retry"}));
        }
    }
    Ok(true)
}

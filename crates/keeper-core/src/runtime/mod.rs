pub mod dispatcher;
pub mod scheduler;
pub mod worker;

use crate::app::AppRegistry;
use crate::auth::Auth;
use crate::bus::EventBus;
use crate::clock::Clock;
use crate::config::{Config, ProviderKind};
use crate::db::{self, Db};
use crate::metrics::Metrics;
use crate::model::Provider;
use crate::model::mock::MockProvider;
use crate::model::retry::{RetryConfig, RetryingProvider};
use crate::model::rig::RigProvider;
use crate::policy::Policy;
use crate::rate_limit::RateLimiter;
use crate::store::events::{self, NewEvent, PRIORITY_RESUME};
use crate::store::runs;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;

pub struct AppState {
    pub db: Db,
    pub clock: Clock,
    pub provider: Arc<dyn Provider>,
    pub policy: Arc<Policy>,
    pub config: Arc<Config>,
    pub bus: EventBus,
    /// Wakes the worker immediately when new work is enqueued (no waiting for the poll tick).
    pub wake: Arc<tokio::sync::Notify>,
    pub metrics: Arc<Metrics>,
    pub rate: Arc<RateLimiter>,
    pub auth: Arc<Auth>,
    /// Active applications (routes, jobs, tools, prompt blocks, hooks, eval checks).
    pub apps: Arc<AppRegistry>,
}

impl AppState {
    /// Wake every idle worker (and leave a permit for one that is just finishing its drain).
    pub fn notify_work(&self) {
        self.wake.notify_waiters();
        self.wake.notify_one();
    }
}

pub struct Runtime {
    pub state: Arc<AppState>,
    handles: Vec<JoinHandle<()>>,
}

pub fn kill_path(config: &Config) -> PathBuf {
    config.data_dir.join("KILL")
}

pub fn kill_switch_enabled(config: &Config) -> bool {
    kill_path(config).exists()
}

impl Runtime {
    /// Start a runtime with the given apps: core migrations + app migrations, seeding (when
    /// `config.seed`), crash recovery, core worker/scheduler/dispatcher loops and one loop per
    /// app job.
    pub async fn start(config: Config, apps: Arc<AppRegistry>) -> anyhow::Result<Runtime> {
        std::fs::create_dir_all(&config.data_dir).ok();
        let clock = Clock::scaled(config.clock_start, config.clock_scale);
        let db = db::connect(&config.data_dir.join("keeper.db")).await?;
        db::migrate(&db).await?;
        apps.migrate(&db).await?;
        let policy = Arc::new(Policy::load(&config.data_dir)?);
        let metrics = Arc::new(Metrics::default());
        let inner: Arc<dyn Provider> = match config.provider {
            ProviderKind::Mock => Arc::new(MockProvider::heuristic()),
            ProviderKind::Fireworks | ProviderKind::OpenAi => {
                Arc::new(RigProvider::openai_compatible(
                    &config.base_url,
                    &config.api_key,
                    &config.model,
                    config.provider.name(),
                ))
            }
        };
        let retry_cfg = RetryConfig {
            max_attempts: config.retry_max_attempts,
            base_delay: Duration::from_millis(config.retry_base_ms),
            timeout: Duration::from_secs(config.provider_timeout_secs.max(1)),
            breaker_failures: config.breaker_failures,
            breaker_open: Duration::from_secs(config.breaker_open_secs),
        };
        let provider: Arc<dyn Provider> =
            Arc::new(RetryingProvider::new(inner, retry_cfg, metrics.clone()));
        let auth = Arc::new(Auth::parse(&config.auth_tokens)?);
        if !auth.enabled() {
            tracing::warn!(
                "authentication DISABLED (no --auth-tokens/KEEPER_AUTH_TOKENS): every caller is treated as actor 'local' with admin role"
            );
        }
        let state = Arc::new(AppState {
            db,
            clock,
            provider,
            policy,
            config: Arc::new(config.clone()),
            bus: EventBus::new(1024),
            wake: Arc::new(tokio::sync::Notify::new()),
            metrics,
            rate: Arc::new(RateLimiter::default()),
            auth,
            apps: apps.clone(),
        });

        if config.seed {
            crate::seed::ensure_policy(&config.data_dir)?;
            apps.seed(&state.db, &state.clock, &config.data_dir).await?;
        }
        if kill_switch_enabled(&config) {
            tracing::warn!(
                path = %kill_path(&config).display(),
                "KILL SWITCH IS ENGAGED: the worker will not process inbox events until it is released (Settings page or delete the KILL file). Queued messages will wait."
            );
        }
        let recovered = recover(&state).await?;
        if recovered > 0 {
            tracing::warn!(
                runs = recovered,
                "recovered interrupted runs; resume events enqueued"
            );
        }

        let tick = Duration::from_millis(config.tick_ms.max(1));
        let mut handles = Vec::new();

        // Several run workers: a session still runs one batch at a time (guaranteed by the claim
        // transaction), but different sessions — e.g. concurrent model calls — run in parallel.
        let workers = config.run_workers.max(1);
        tracing::info!(workers, "run workers started");
        for _ in 0..workers {
            let state = state.clone();
            handles.push(tokio::spawn(async move {
                let mut paused_logged = false;
                loop {
                    // Wake immediately on new work, or fall back to the poll tick.
                    tokio::select! {
                        _ = state.wake.notified() => {}
                        _ = tokio::time::sleep(tick) => {}
                    }
                    if kill_path(&state.config).exists() {
                        if !paused_logged {
                            tracing::warn!(
                                path = %kill_path(&state.config).display(),
                                "worker paused: kill switch engaged; inbox events are queued but not processed"
                            );
                            paused_logged = true;
                        }
                        continue;
                    }
                    if paused_logged {
                        tracing::info!("kill switch released: worker resuming queued inbox events");
                        paused_logged = false;
                    }
                    // Drain available work back-to-back; only sleep once the inbox is idle.
                    loop {
                        match worker::worker_tick(&state).await {
                            Ok(true) => continue,
                            Ok(false) => break,
                            Err(e) => {
                                tracing::warn!("worker tick failed: {e}");
                                break;
                            }
                        }
                    }
                }
            }));
        }
        {
            let state = state.clone();
            handles.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(tick).await;
                    let now = state.clock.now_ms();
                    if let Err(e) = scheduler::fire_due(&state.db, &state.bus, now).await {
                        tracing::warn!("scheduler tick failed: {e}");
                    }
                }
            }));
        }
        {
            let state = state.clone();
            handles.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(tick).await;
                    // Drain the outbox back-to-back instead of only 50 rows per tick.
                    loop {
                        let now = state.clock.now_ms();
                        let dcfg = dispatcher::DispatchConfig::from_config(&state.config);
                        match dispatcher::dispatch_pending(&state.db, &state.bus, now, &dcfg).await
                        {
                            Ok(n) if n > 0 => {
                                tracing::info!(delivered = n, "outbox delivered");
                                continue;
                            }
                            Ok(_) => break,
                            Err(e) => {
                                tracing::warn!("dispatcher tick failed: {e}");
                                break;
                            }
                        }
                    }
                }
            }));
        }

        // App-owned background jobs (pollers, schedulers, ...).
        for job in apps.jobs(&state) {
            let state = state.clone();
            let interval = job.interval().max(Duration::from_millis(1));
            tracing::info!(
                job = job.name(),
                interval_ms = interval.as_millis() as u64,
                "app job started"
            );
            handles.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(interval).await;
                    if kill_path(&state.config).exists() {
                        continue;
                    }
                    let now = state.clock.now_ms();
                    if let Err(e) = job.run(state.clone(), now).await {
                        tracing::warn!(job = job.name(), "app job failed: {e}");
                    }
                }
            }));
        }

        Ok(Runtime { state, handles })
    }

    pub async fn shutdown(self) {
        for h in self.handles {
            h.abort();
        }
    }
}

/// Recover runs left `running` by a crash/kill: mark them interrupted, consume their
/// claimed events, and enqueue a `resume` event so the work continues from persisted history.
pub async fn recover(state: &AppState) -> anyhow::Result<usize> {
    let now = state.clock.now_ms();
    let running = runs::interrupted(&state.db).await?;
    let mut recovered = 0;
    for run in running {
        runs::finish(
            &state.db,
            &run.id,
            "interrupted",
            Some("failed"),
            Some("recovered"),
            now,
        )
        .await?;
        events::mark_done_for_session(&state.db, &run.session_id).await?;
        let ev_id = events::enqueue(
            &state.db,
            NewEvent {
                source: "system".into(),
                kind: "resume".into(),
                session_id: Some(run.session_id.clone()),
                priority: PRIORITY_RESUME,
                payload: json!({"reason": "recovered"}),
                dedupe_key: Some(format!("resume:{}", run.id)),
            },
            now,
        )
        .await?;
        if let Some(id) = ev_id {
            state
                .bus
                .publish("event_enqueued", json!({"event_id": id, "kind": "resume"}));
        }
        recovered += 1;
    }
    Ok(recovered)
}

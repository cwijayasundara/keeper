pub mod dispatcher;
pub mod scheduler;
pub mod worker;

use crate::auth::Auth;
use crate::bus::EventBus;
use crate::clock::Clock;
use crate::config::{Config, Profile, ProviderKind};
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
    pub async fn start(config: Config) -> anyhow::Result<Runtime> {
        std::fs::create_dir_all(&config.data_dir).ok();
        let clock = Clock::scaled(config.clock_start, config.clock_scale);
        let db = db::connect(&config.data_dir.join("keeper.db")).await?;
        db::migrate(&db).await?;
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
        let secrets_path = config
            .secrets_file
            .clone()
            .unwrap_or_else(|| config.data_dir.join("secrets.toml"));
        if secrets_path.exists() {
            let secrets = crate::secrets::Secrets::load(&secrets_path)?;
            tracing::info!(path = %secrets_path.display(), "credential proxy secrets loaded (values never logged)");
            crate::secrets::init(secrets);
        }
        if let Some(cli) = &config.sandbox_cli {
            crate::sandbox::init(Arc::new(crate::sandbox::CliSandbox::new(cli.clone())));
            tracing::info!(driver = %cli.display(), "CLI sandbox driver configured (sandbox_exec advertised)");
        } else if let Some(url) = &config.sandbox_url {
            crate::sandbox::init(Arc::new(crate::sandbox::HttpSandbox::new(
                url,
                config.sandbox_token.clone(),
            )));
            tracing::info!(gateway = %url, "sandbox gateway configured (sandbox_exec advertised)");
        }
        let config = Arc::new(config);
        let state = Arc::new(AppState {
            db,
            clock,
            provider,
            policy,
            config: config.clone(),
            bus: EventBus::new(1024),
            wake: Arc::new(tokio::sync::Notify::new()),
            metrics,
            rate: Arc::new(RateLimiter::default()),
            auth,
        });

        if config.seed {
            crate::seed::seed_profile(
                config.profile,
                config.news_seed_default_sources,
                &state.db,
                &state.clock,
                &config.data_dir,
            )
            .await?;
        }
        if kill_switch_enabled(&config) {
            tracing::warn!(
                path = %kill_path(&config).display(),
                "KILL SWITCH IS ENGAGED: the worker will not process inbox events until it is released (Control page or delete the KILL file). Queued messages will wait."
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

        if config.profile == Profile::News {
            let state = state.clone();
            handles.push(tokio::spawn(async move {
                loop {
                    tokio::time::sleep(tick).await;
                    if kill_path(&state.config).exists() {
                        continue;
                    }
                    let now = state.clock.now_ms();
                    match crate::news::poller::poll_due(
                        &state.db,
                        &state.bus,
                        now,
                        state.config.news_allow_private_hosts,
                        4,
                        8,
                    )
                    .await
                    {
                        Ok(outcomes) => {
                            for o in outcomes {
                                if o.status == "ok" && o.new_items > 0 {
                                    tracing::info!(source = %o.source_id, new_items = o.new_items, "news source polled");
                                } else if o.status != "ok" {
                                    tracing::warn!(source = %o.source_id, error = ?o.error, "news poll failed");
                                }
                            }
                        }
                        Err(e) => tracing::warn!("news poll tick failed: {e}"),
                    }
                    match crate::news::settings::load_settings(&state.db).await {
                        Ok(settings) => match crate::news::digest::due_digest_date(
                            &state.db, now, &settings,
                        )
                        .await
                        {
                            Ok(Some(_)) => {
                                if crate::news::digest::is_generating() {
                                    continue;
                                }
                                let st = state.clone();
                                tokio::spawn(async move {
                                    match crate::news::digest::run_due_digest(&st, now).await {
                                        Ok(Some(d)) => tracing::info!(
                                            date = %d.digest_date,
                                            generated_by = %d.generated_by,
                                            items = d.item_count,
                                            "daily digest published"
                                        ),
                                        Ok(None) => {}
                                        Err(e) => tracing::warn!("digest generation failed: {e}"),
                                    }
                                });
                            }
                            Ok(None) => {}
                            Err(e) => tracing::warn!("digest due check failed: {e}"),
                        },
                        Err(e) => tracing::warn!("news settings load failed: {e}"),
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

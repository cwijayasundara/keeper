//! News watcher application wiring: config, migrations, seeding, polling/digest job, routes and
//! eval checks.
use crate::digest::{due_digest_date, is_generating, run_due_digest};
use crate::handlers;
use crate::poller::poll_due;
use crate::seed::seed_news;
use crate::settings::load_settings;
use axum::Extension;
use axum::Router;
use axum::routing::{get, post};
use keeper_core::app::{App, Job};
use keeper_core::clock::Clock;
use keeper_core::db::Db;
use keeper_core::evals::{Check, EvalClient};
use keeper_core::runtime::AppState;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

pub use crate::schema::migrate_news;

/// News app configuration (kept out of the core `Config`).
#[derive(Clone)]
pub struct NewsConfig {
    /// Allow polling to reach private/loopback addresses and non-80/443 ports (intranet/tests).
    pub allow_private_hosts: bool,
    /// Seed the default sources (web + X accounts) on a fresh data dir.
    pub seed_default_sources: bool,
    /// X (Twitter) API v2 app-only Bearer token for `kind = "x"` sources.
    pub x_bearer_token: Option<String>,
    /// Base URL of the X API (override for mock servers in tests; default https://api.x.com).
    pub x_api_base: String,
    /// Base URL of the Bluesky public API (override for mock servers in tests).
    pub bluesky_api_base: String,
    /// Base URL of the Hacker News Algolia API (override for mock servers in tests).
    pub hn_api_base: String,
    /// Optional `follow.toml` path synced into sources on startup.
    pub follow_file: Option<std::path::PathBuf>,
}

impl std::fmt::Debug for NewsConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NewsConfig")
            .field("allow_private_hosts", &self.allow_private_hosts)
            .field("seed_default_sources", &self.seed_default_sources)
            .field(
                "x_bearer_token",
                &self.x_bearer_token.as_ref().map(|_| "<redacted>"),
            )
            .field("x_api_base", &self.x_api_base)
            .field("bluesky_api_base", &self.bluesky_api_base)
            .field("hn_api_base", &self.hn_api_base)
            .field("follow_file", &self.follow_file)
            .finish()
    }
}

impl Default for NewsConfig {
    fn default() -> Self {
        NewsConfig {
            allow_private_hosts: false,
            seed_default_sources: true,
            x_bearer_token: None,
            x_api_base: crate::x::DEFAULT_X_API_BASE.to_string(),
            bluesky_api_base: crate::bluesky::DEFAULT_BLUESKY_API_BASE.to_string(),
            hn_api_base: crate::hn::DEFAULT_HN_API_BASE.to_string(),
            follow_file: None,
        }
    }
}

#[derive(Clone)]
pub struct NewsApp {
    config: Arc<NewsConfig>,
}

impl NewsApp {
    pub fn new(config: NewsConfig) -> Self {
        NewsApp {
            config: Arc::new(config),
        }
    }
    pub fn config(&self) -> &NewsConfig {
        &self.config
    }
}

impl NewsApp {
    /// Validate the configured X Bearer token with a single user lookup (`@openai`, cached in
    /// `meta` and not re-billed within a UTC day). Missing/invalid/credit-less tokens → false.
    async fn validate_x_token(&self, db: &Db) -> bool {
        let Some(token) = self
            .config
            .x_bearer_token
            .as_deref()
            .map(str::trim)
            .filter(|t| !t.is_empty())
        else {
            return false;
        };
        match tokio::time::timeout(
            std::time::Duration::from_secs(12),
            crate::x::resolve_user_id(token, &self.config.x_api_base, "openai"),
        )
        .await
        {
            Ok(Ok(uid)) => {
                if let Err(e) = keeper_core::store::meta::set(db, "news:x:uid:openai", &uid).await {
                    tracing::warn!(error = %e, "could not cache X user id");
                }
                tracing::info!(
                    "X API token validated — using X accounts instead of Bluesky mirrors"
                );
                true
            }
            Ok(Err(e)) => {
                tracing::warn!(error = %e, "X token validation failed — keeping free mirrors active");
                false
            }
            Err(_) => {
                tracing::warn!("X token validation timed out — keeping free mirrors active");
                false
            }
        }
    }

    async fn reconcile_following(&self, db: &Db, now: i64, x_ready: bool) -> anyhow::Result<()> {
        if x_ready {
            let enabled = crate::seed::ensure_x_defaults(db, now).await?;
            let removed = crate::seed::cleanup_bluesky_defaults(db).await?;
            if enabled > 0 || removed > 0 {
                tracing::info!(
                    x_accounts_changed = enabled,
                    bluesky_mirrors_removed = removed,
                    "X active: default X accounts enabled and seeded Bluesky mirrors removed"
                );
            }
            return Ok(());
        }
        // Free mode: pause seeded default X sources (clearing stale errors) and keep the mirrors.
        let mut paused = 0;
        let list = crate::store::sources::list(db).await?;
        for s in &list {
            if s.kind == "x"
                && s.seeded == 1
                && (s.enabled == 1 || s.last_error.is_some() || s.last_status == "error")
            {
                crate::store::sources::set_enabled(db, &s.id, false, now).await?;
                paused += 1;
            }
        }
        if paused > 0 {
            tracing::info!(
                paused,
                "paused seeded default X sources (no working X token configured)"
            );
        }
        if self.config.seed_default_sources {
            // If X mode previously removed the seeded Bluesky mirrors, restore them now.
            let has_seeded_bluesky = list.iter().any(|s| s.kind == "bluesky" && s.seeded == 1);
            if !has_seeded_bluesky {
                let restored = crate::seed::restore_bluesky_defaults(db, now).await?;
                if restored > 0 {
                    tracing::info!(restored, "restored free Bluesky mirror defaults");
                }
            }
        }
        Ok(())
    }
}

impl Default for NewsApp {
    fn default() -> Self {
        NewsApp::new(NewsConfig::default())
    }
}

struct NewsJob {
    config: Arc<NewsConfig>,
    interval_ms: u64,
}

#[async_trait::async_trait]
impl Job for NewsJob {
    fn name(&self) -> &'static str {
        "news"
    }
    fn interval(&self) -> Duration {
        Duration::from_millis(self.interval_ms.max(1))
    }
    async fn run(&self, state: Arc<AppState>, now: i64) -> anyhow::Result<()> {
        match poll_due(&state.db, &state.bus, now, &self.config, 4, 8).await {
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
        match load_settings(&state.db).await {
            Ok(settings) => match due_digest_date(&state.db, now, &settings).await {
                Ok(Some(_)) => {
                    if !is_generating() {
                        let st = state.clone();
                        tokio::spawn(async move {
                            match run_due_digest(&st, now).await {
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
                }
                Ok(None) => {}
                Err(e) => tracing::warn!("digest due check failed: {e}"),
            },
            Err(e) => tracing::warn!("news settings load failed: {e}"),
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl App for NewsApp {
    fn name(&self) -> &'static str {
        "news"
    }

    async fn migrate(&self, db: &Db) -> anyhow::Result<()> {
        migrate_news(db).await
    }

    async fn seed(&self, db: &Db, clock: &Clock, data_dir: &Path) -> anyhow::Result<()> {
        seed_news(db, clock, data_dir, self.config.seed_default_sources).await?;
        let now = clock.now_ms();
        // Automatic source preference: when a working X token is configured (validated against
        // the X API), enable the default X accounts and remove the seeded Bluesky mirror
        // defaults; otherwise pause seeded X accounts and keep/restore the free mirrors.
        let x_ready = self.validate_x_token(db).await;
        self.reconcile_following(db, now, x_ready).await?;
        if let Some(path) = &self.config.follow_file {
            crate::follow::sync_follow_config(db, path, now).await?;
        }
        Ok(())
    }

    fn jobs(&self, state: &Arc<AppState>) -> Vec<Box<dyn Job>> {
        vec![Box::new(NewsJob {
            config: self.config.clone(),
            interval_ms: state.config.tick_ms,
        })]
    }

    fn routes(&self, router: Router<Arc<AppState>>) -> Router<Arc<AppState>> {
        let news = Router::new()
            .route(
                "/api/sources",
                get(handlers::sources_list).post(handlers::source_create),
            )
            .route(
                "/api/sources/{id}",
                get(handlers::source_get)
                    .put(handlers::source_update)
                    .delete(handlers::source_delete),
            )
            .route("/api/sources/{id}/poll", post(handlers::source_poll))
            .route("/api/news/items", get(handlers::news_items_list))
            .route("/api/news/items/{id}/read", post(handlers::news_item_read))
            .route("/api/news/read-all", post(handlers::news_read_all))
            .route(
                "/api/news/settings",
                get(handlers::news_settings_get).put(handlers::news_settings_put),
            )
            .route("/api/news/digest/run", post(handlers::digest_run))
            .route("/api/digests", get(handlers::digests_list))
            .route("/api/digests/latest", get(handlers::digest_latest))
            .route("/api/digests/{date}", get(handlers::digest_get))
            .route("/api/digests/{date}/html", get(handlers::digest_html))
            .layer(Extension(self.config.clone()));
        router.merge(news)
    }

    async fn eval_checks(&self, client: &EvalClient) -> Vec<Check> {
        crate::eval::checks(client).await
    }
}

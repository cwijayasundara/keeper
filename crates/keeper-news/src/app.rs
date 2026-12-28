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
#[derive(Clone, Debug)]
pub struct NewsConfig {
    /// Allow polling to reach private/loopback addresses and non-80/443 ports (intranet/tests).
    pub allow_private_hosts: bool,
    /// Seed the default sources (Anthropic/OpenAI/Claude Dev/Google DeepMind) on a fresh data dir.
    pub seed_default_sources: bool,
}

impl Default for NewsConfig {
    fn default() -> Self {
        NewsConfig {
            allow_private_hosts: false,
            seed_default_sources: true,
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
        match poll_due(
            &state.db,
            &state.bus,
            now,
            self.config.allow_private_hosts,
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

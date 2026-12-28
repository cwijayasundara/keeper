//! Keeper umbrella crate (batteries-included CLI/facade + compatibility re-exports).
//!
//! The reusable framework lives in `keeper-core` (no URLs, no news, no assistant concepts);
//! `keeper-web` is the optional SSRF-safe web tool pack; `keeper-news` and `keeper-assistant`
//! are applications built on core. New projects should depend on `keeper-core` directly (and
//! optionally `keeper-web`) and implement `keeper_core::app::App`. This crate keeps the original
//! module paths working for the bundled binary, UI scripts and integration tests.

pub use keeper_core::{auth, bus, clock, metrics, model, policy, rate_limit, secrets, webhook};

pub mod config {
    pub use keeper_core::config::*;
}

pub mod db {
    pub use keeper_core::db::{Db, SCHEMA_VERSION, backup, connect, write_guard};
    /// Convenience migration for the bundled apps: core tables + news + assistant tables.
    /// Framework users should call `keeper_core::db::migrate` then each app's `migrate`.
    pub async fn migrate(db: &Db) -> anyhow::Result<()> {
        keeper_core::db::migrate(db).await?;
        keeper_news::migrate_news(db).await?;
        keeper_assistant::migrate_assistant(db).await?;
        Ok(())
    }
}

pub mod store {
    pub use keeper_assistant::store::{feedback, goals, notes, reminders};
    pub use keeper_core::store::{
        approvals, audit, events, memory, meta, outbox, runs, sessions, timers,
    };
    pub use keeper_news::store::{digests, news_items, sources};
}

pub mod runtime {
    pub use keeper_core::runtime::*;
}

pub mod api {
    pub use keeper_core::api::*;
}

pub mod agent {
    pub use keeper_core::agent::{context, runner};
    pub mod dream {
        pub use keeper_assistant::dream::*;
    }
}

pub mod news {
    pub use keeper_news::{bluesky, digest, follow, hn, parse, poller, render, settings, url, x};
}

pub mod web {
    pub use keeper_web::{net, paging, search, tools};
}

pub mod goals {
    pub use keeper_assistant::goals::*;
}

pub mod sandbox {
    pub use keeper_assistant::sandbox::*;
}

pub mod seed {
    pub use keeper_assistant::seed::seed_assistant;
    pub use keeper_news::seed::seed_news;
}

/// Tool facade over the bundled apps: core builtins + assistant tools + web tools.
pub mod tools {
    use keeper_core::app::AppRegistry;
    use keeper_core::model::{ToolCall, ToolSpec};
    use std::sync::Arc;

    pub use keeper_core::tools::{Tool, ToolContext, ToolResult, core_tools, parse_args};

    fn bundled() -> AppRegistry {
        AppRegistry::new(vec![Arc::new(keeper_assistant::AssistantApp::new())])
    }

    /// All tools advertised by the bundled apps (memory/schedule + notes/reminder/goals/sandbox + web).
    pub fn all_tools() -> Vec<Arc<dyn Tool>> {
        bundled().tools()
    }

    pub fn all_specs() -> Vec<ToolSpec> {
        all_tools().into_iter().map(|t| t.spec()).collect()
    }

    pub fn memory_only_specs() -> Vec<ToolSpec> {
        all_specs()
            .into_iter()
            .filter(|s| matches!(s.name.as_str(), "write_memory" | "delete_memory"))
            .collect()
    }

    pub fn spec_for(name: &str) -> Option<ToolSpec> {
        all_specs().into_iter().find(|s| s.name == name)
    }

    pub async fn execute(ctx: &ToolContext<'_>, call: &ToolCall) -> ToolResult {
        bundled().execute_tool(ctx, call).await
    }
}

pub mod evals {
    pub use keeper_core::evals::{Check, EvalClient, export_dataset, run_evals_with};

    /// Run core checks + bundled app checks (news flow: 7 checks total).
    pub async fn run_evals(base: &str, token: Option<String>) -> Vec<Check> {
        run_evals_with(base, token, &crate::apps::all()).await
    }
}

/// Bundled apps + profile selection + app registry helpers.
pub mod apps {
    use std::sync::Arc;

    pub use keeper_assistant::AssistantApp;
    pub use keeper_core::app::{App, AppRegistry, Job, TriggerContext};
    pub use keeper_news::{NewsApp, NewsConfig};

    /// Product profile selected by `--profile` / `KEEPER_PROFILE`.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Profile {
        News,
        Assistant,
    }

    impl Profile {
        pub fn parse(s: &str) -> Result<Profile, String> {
            match s.trim().to_ascii_lowercase().as_str() {
                "news" | "" => Ok(Profile::News),
                "assistant" | "gtm" | "legacy" => Ok(Profile::Assistant),
                other => Err(format!("invalid profile '{other}' (use news|assistant)")),
            }
        }
        pub fn name(self) -> &'static str {
            match self {
                Profile::News => "news",
                Profile::Assistant => "assistant",
            }
        }
    }

    /// Both bundled apps registered (compatibility facade / tests that exercise everything).
    pub fn all() -> Arc<AppRegistry> {
        Arc::new(AppRegistry::new(vec![
            Arc::new(NewsApp::default()),
            Arc::new(AssistantApp::new()),
        ]))
    }

    /// Registry for a CLI profile.
    pub fn for_profile(profile: Profile, news: NewsConfig) -> Arc<AppRegistry> {
        match profile {
            Profile::News => Arc::new(AppRegistry::new(vec![Arc::new(NewsApp::new(news))])),
            Profile::Assistant => Arc::new(AppRegistry::new(vec![Arc::new(AssistantApp::new())])),
        }
    }
}

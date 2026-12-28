use anyhow::Context;
use clap::{Parser, Subcommand};
use keeper::api;
use keeper::apps::{self, NewsConfig, Profile};
use keeper::config::{Config, read_dotenv, resolve_provider};
use keeper::runtime::Runtime;
use std::net::SocketAddr;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "keeper",
    about = "An always-on, persistent, proactive agent sample"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
#[allow(clippy::large_enum_variant)]
enum Cmd {
    /// Run the agent runtime and HTTP API (with SSE stream)
    Serve(ServeArgs),
    /// Write a consistent online snapshot of the SQLite database (VACUUM INTO)
    Backup {
        #[arg(long, default_value = "./data")]
        data_dir: std::path::PathBuf,
        #[arg(long)]
        out: std::path::PathBuf,
    },
    /// Run live end-to-end eval checks against a running Keeper server (exit 1 on failure)
    Eval {
        #[arg(long, default_value = "http://127.0.0.1:8787")]
        base: String,
        #[arg(long, env = "KEEPER_API_TOKEN")]
        token: Option<String>,
        /// Write the check results as JSON to this file
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
    /// Export recorded runs + steps as JSONL regression cases (golden cards)
    EvalExport {
        #[arg(long, default_value = "http://127.0.0.1:8787")]
        base: String,
        #[arg(long, env = "KEEPER_API_TOKEN")]
        token: Option<String>,
        #[arg(long, default_value_t = 200)]
        limit: i64,
        #[arg(long)]
        out: Option<std::path::PathBuf>,
    },
}

#[derive(clap::Args)]
struct ServeArgs {
    #[arg(long, default_value = "./data")]
    data_dir: PathBuf,
    #[arg(long, default_value = "127.0.0.1:8787")]
    addr: SocketAddr,
    #[arg(long, default_value = "http://localhost:3000")]
    ui_origin: String,
    #[arg(long, default_value_t = 1.0)]
    clock_scale: f64,
    /// auto | mock | fireworks | openai
    #[arg(long)]
    provider: Option<String>,
    #[arg(long, env = "KEEPER_MODEL")]
    model: Option<String>,
    #[arg(long, env = "KEEPER_BASE_URL")]
    base_url: Option<String>,
    #[arg(long, env = "FIREWORKS_API_KEY", default_value = "")]
    fireworks_api_key: String,
    #[arg(long, env = "OPENAI_API_KEY", default_value = "")]
    openai_api_key: String,
    #[arg(long, default_value_t = true, action = clap::ArgAction::Set)]
    seed: bool,
    /// Concurrent run workers (one run at a time per session; different sessions run in parallel)
    #[arg(long, env = "KEEPER_RUN_WORKERS", default_value_t = 4)]
    run_workers: usize,
    /// Bearer tokens as `token:actor:role,...` (roles: viewer|operator|admin). Empty = auth disabled (dev only).
    #[arg(long, env = "KEEPER_AUTH_TOKENS", default_value = "")]
    auth_tokens: String,
    /// TOML file with per-host headers injected by the egress credential proxy.
    #[arg(long, env = "KEEPER_SECRETS_FILE")]
    secrets_file: Option<std::path::PathBuf>,
    /// Log format: text | json
    #[arg(long, env = "KEEPER_LOG_FORMAT", default_value = "text")]
    log_format: String,
    #[arg(long, default_value_t = 3)]
    provider_retries: u32,
    #[arg(long, default_value_t = 250)]
    retry_base_ms: u64,
    #[arg(long, default_value_t = 60)]
    provider_timeout_secs: u64,
    #[arg(long, default_value_t = 5)]
    breaker_failures: u32,
    #[arg(long, default_value_t = 30)]
    breaker_open_secs: u64,
    /// Base URL of a sandbox gateway (e.g. OpenShell). When set, sandbox_exec is offered to the model.
    #[arg(long, env = "KEEPER_SANDBOX_URL")]
    sandbox_url: Option<String>,
    #[arg(long, env = "KEEPER_SANDBOX_TOKEN")]
    sandbox_token: Option<String>,
    /// CLI sandbox driver (e.g. scripts/openshell-shim.sh wrapping the openshell CLI)
    #[arg(long, env = "KEEPER_SANDBOX_CLI")]
    sandbox_cli: Option<std::path::PathBuf>,
    /// HMAC secret for signed inbound webhooks (X-Keeper-Signature: sha256=...)
    #[arg(long, env = "KEEPER_WEBHOOK_SECRET")]
    webhook_secret: Option<String>,
    /// Webhook URL that outbox messages are POSTed to (retries + dead-letter)
    #[arg(long, env = "KEEPER_OUTBOX_WEBHOOK_URL")]
    outbox_webhook_url: Option<String>,
    #[arg(long, env = "KEEPER_OUTBOX_WEBHOOK_TOKEN")]
    outbox_webhook_token: Option<String>,
    #[arg(long, default_value_t = 5)]
    outbox_max_attempts: u32,
    #[arg(long, default_value_t = 5000)]
    outbox_retry_base_ms: u64,
    /// Product profile: news (default website-monitoring news watcher) or assistant (legacy demo)
    #[arg(long, env = "KEEPER_PROFILE", default_value = "news")]
    profile: String,
    /// Allow news polling to reach private/loopback addresses and non-80/443 ports (tests/intranet)
    #[arg(long, env = "KEEPER_NEWS_ALLOW_PRIVATE_HOSTS", default_value_t = false, action = clap::ArgAction::Set)]
    news_allow_private_hosts: bool,
    /// Seed the initial default news sources on a fresh data dir (default true; disable to start empty)
    #[arg(long, env = "KEEPER_NEWS_SEED_DEFAULT_SOURCES", default_value_t = true, action = clap::ArgAction::Set)]
    news_seed_default_sources: bool,
    /// X (Twitter) API v2 app-only Bearer token for kind=x sources (also read from X_BEARER_TOKEN in .env)
    #[arg(long, env = "KEEPER_X_BEARER_TOKEN")]
    x_bearer_token: Option<String>,
    /// X API base URL (default https://api.x.com; override for mock servers/tests)
    #[arg(long, env = "KEEPER_X_API_BASE")]
    x_api_base: Option<String>,
    /// Bluesky public API base URL (default https://public.api.bsky.app)
    #[arg(long, env = "KEEPER_BLUESKY_API_BASE")]
    bluesky_api_base: Option<String>,
    /// Hacker News Algolia API base URL (default https://hn.algolia.com)
    #[arg(long, env = "KEEPER_HN_API_BASE")]
    hn_api_base: Option<String>,
    /// Path to follow.toml (default: <data-dir>/follow.toml, else ./follow.toml when seeding is on)
    #[arg(long, env = "KEEPER_FOLLOW_CONFIG")]
    follow_config: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let want_json = matches!(&cli.cmd, Cmd::Serve(a) if a.log_format.eq_ignore_ascii_case("json"));
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    // Non-blocking writer: request/run logging never blocks a tokio worker on stdout.
    let (log_writer, _log_guard) = tracing_appender::non_blocking(std::io::stdout());
    if want_json {
        tracing_subscriber::fmt()
            .json()
            .with_env_filter(filter)
            .with_target(false)
            .with_writer(log_writer)
            .init();
    } else {
        tracing_subscriber::fmt()
            .with_env_filter(filter)
            .with_target(false)
            .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
            .with_writer(log_writer)
            .init();
    }
    match cli.cmd {
        Cmd::Serve(args) => serve(args).await,
        Cmd::Backup { data_dir, out } => {
            let db = keeper::db::connect(&data_dir.join("keeper.db")).await?;
            keeper::db::migrate(&db).await?;
            keeper::db::backup(&db, &out).await?;
            println!("backup written to {}", out.display());
            Ok(())
        }
        Cmd::Eval { base, token, out } => {
            let checks = keeper::evals::run_evals(&base, token).await;
            let passed = checks.iter().filter(|c| c.passed).count();
            for c in &checks {
                println!(
                    "{} {:<30} {}",
                    if c.passed { "PASS" } else { "FAIL" },
                    c.name,
                    c.detail
                );
            }
            println!("\n{passed}/{} checks passed", checks.len());
            if let Some(path) = out {
                std::fs::write(path, serde_json::to_string_pretty(&checks)?)?;
            }
            if passed != checks.len() {
                anyhow::bail!("{} eval check(s) failed", checks.len() - passed);
            }
            Ok(())
        }
        Cmd::EvalExport {
            base,
            token,
            limit,
            out,
        } => {
            let cases = keeper::evals::export_dataset(&base, token, limit).await?;
            let mut text = String::new();
            for c in &cases {
                text.push_str(&serde_json::to_string(c)?);
                text.push('\n');
            }
            match out {
                Some(path) => {
                    std::fs::write(&path, &text)?;
                    println!("exported {} cases to {}", cases.len(), path.display());
                }
                None => print!("{text}"),
            }
            Ok(())
        }
    }
}

async fn serve(args: ServeArgs) -> anyhow::Result<()> {
    // Precedence: explicit CLI flag > process env (clap `env`) > `.env` in the working directory.
    let dotenv = read_dotenv(std::path::Path::new(".env"));
    let pick = |value: Option<String>, key: &str| -> Option<String> {
        value
            .filter(|s| !s.is_empty())
            .or_else(|| dotenv.get(key).cloned().filter(|s| !s.is_empty()))
    };
    let fireworks_key = pick(Some(args.fireworks_api_key), "FIREWORKS_API_KEY").unwrap_or_default();
    let openai_key = pick(Some(args.openai_api_key), "OPENAI_API_KEY").unwrap_or_default();
    let model = pick(args.model, "KEEPER_MODEL");
    let base_url = pick(args.base_url, "KEEPER_BASE_URL");

    let resolved = resolve_provider(
        args.provider.as_deref(),
        &fireworks_key,
        &openai_key,
        base_url.as_deref(),
        model.as_deref(),
    )
    .map_err(anyhow::Error::msg)?;

    let mut config = Config::for_data_dir(&args.data_dir);
    config.addr = args.addr;
    config.ui_origin = args.ui_origin;
    config.clock_scale = args.clock_scale;
    config.provider = resolved.kind;
    config.base_url = resolved.base_url;
    config.api_key = resolved.api_key;
    config.model = resolved.model;
    config.seed = args.seed;
    config.run_workers = args.run_workers.max(1);
    config.auth_tokens = args.auth_tokens;
    config.secrets_file = args.secrets_file;
    config.log_format = args.log_format;
    config.retry_max_attempts = args.provider_retries;
    config.retry_base_ms = args.retry_base_ms;
    config.provider_timeout_secs = args.provider_timeout_secs;
    config.breaker_failures = args.breaker_failures;
    config.breaker_open_secs = args.breaker_open_secs;
    config.webhook_secret = args.webhook_secret;
    config.outbox_webhook_url = args.outbox_webhook_url;
    config.outbox_webhook_token = args.outbox_webhook_token;
    config.outbox_max_attempts = args.outbox_max_attempts;
    config.outbox_retry_base_ms = args.outbox_retry_base_ms;
    let profile = Profile::parse(&args.profile).map_err(anyhow::Error::msg)?;
    // Optional sandbox capability (used by the legacy assistant tools when configured).
    keeper::sandbox::init_from_cli(
        args.sandbox_url.as_deref(),
        args.sandbox_token.clone(),
        args.sandbox_cli.clone(),
    );
    let x_bearer_token = pick(args.x_bearer_token, "X_BEARER_TOKEN")
        .or_else(|| pick(None, "KEEPER_X_BEARER_TOKEN"))
        .or_else(|| {
            std::env::var("X_BEARER_TOKEN")
                .ok()
                .filter(|s| !s.is_empty())
        });
    let x_api_base = pick(args.x_api_base, "KEEPER_X_API_BASE")
        .unwrap_or_else(|| keeper::news::x::DEFAULT_X_API_BASE.to_string());
    let bluesky_api_base = pick(args.bluesky_api_base, "KEEPER_BLUESKY_API_BASE")
        .unwrap_or_else(|| keeper::news::bluesky::DEFAULT_BLUESKY_API_BASE.to_string());
    let hn_api_base = pick(args.hn_api_base, "KEEPER_HN_API_BASE")
        .unwrap_or_else(|| keeper::news::hn::DEFAULT_HN_API_BASE.to_string());
    // follow.toml: explicit flag/env > <data-dir>/follow.toml > ./follow.toml (only when default
    // seeding is enabled, so smoke/CI runs with --news-seed-default-sources false stay offline).
    let follow_arg = args
        .follow_config
        .as_ref()
        .map(|p| p.to_string_lossy().to_string());
    let follow_file = if let Some(p) = pick(follow_arg, "KEEPER_FOLLOW_CONFIG") {
        Some(PathBuf::from(p))
    } else if args.news_seed_default_sources {
        let in_data = args.data_dir.join("follow.toml");
        if in_data.exists() {
            Some(in_data)
        } else {
            let cwd = PathBuf::from("follow.toml");
            if cwd.exists() { Some(cwd) } else { None }
        }
    } else {
        None
    };
    let apps = apps::for_profile(
        profile,
        NewsConfig {
            allow_private_hosts: args.news_allow_private_hosts,
            seed_default_sources: args.news_seed_default_sources,
            x_bearer_token,
            x_api_base,
            bluesky_api_base,
            hn_api_base,
            follow_file,
        },
    );

    tracing::info!(
        provider = config.provider.name(),
        model = %config.model,
        base_url = %config.base_url,
        data_dir = %config.data_dir.display(),
        clock_scale = config.clock_scale,
        profile = profile.name(),
        "starting keeper"
    );

    let runtime = Runtime::start(config.clone(), apps).await?;
    let listener = tokio::net::TcpListener::bind(config.addr)
        .await
        .with_context(|| format!("bind {}", config.addr))?;
    let addr = listener.local_addr()?;
    tracing::info!("api listening on http://{addr} (sse at /api/stream)");
    tracing::info!("ui origin allowed: {}", config.ui_origin);

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let mut serve_handle = {
        let app = api::router(runtime.state.clone());
        let mut rx = shutdown_rx.clone();
        tokio::spawn(async move {
            axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.wait_for(|v| *v).await;
                })
                .await
        })
    };
    tracing::info!("press Ctrl+C to stop");

    tokio::select! {
        _ = shutdown_signal() => {
            tracing::info!("shutdown signal received; stopping");
            let _ = shutdown_tx.send(true);
            // Give in-flight requests a moment; long-lived SSE streams are dropped when we exit.
            let _ = tokio::time::timeout(std::time::Duration::from_millis(600), &mut serve_handle).await;
            if !serve_handle.is_finished() {
                serve_handle.abort();
            }
        }
        res = &mut serve_handle => {
            match res {
                Ok(Ok(())) => {}
                Ok(Err(e)) => tracing::error!("server error: {e}"),
                Err(e) => tracing::error!("server task failed: {e}"),
            }
        }
    }
    runtime.shutdown().await;
    Ok(())
}

/// Resolves on Ctrl+C (SIGINT) or SIGTERM.
async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        match tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
            Ok(mut sig) => {
                sig.recv().await;
            }
            Err(_) => std::future::pending::<()>().await,
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();
    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }
}

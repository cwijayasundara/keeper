use anyhow::Context;
use clap::{Parser, Subcommand};
use keeper::api;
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
enum Cmd {
    /// Run the agent runtime and HTTP API (with SSE stream)
    Serve(ServeArgs),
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
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .with_ansi(std::io::IsTerminal::is_terminal(&std::io::stdout()))
        .init();

    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Serve(args) => serve(args).await,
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

    tracing::info!(
        provider = config.provider.name(),
        model = %config.model,
        base_url = %config.base_url,
        data_dir = %config.data_dir.display(),
        clock_scale = config.clock_scale,
        "starting keeper"
    );

    let runtime = Runtime::start(config.clone()).await?;
    let listener = tokio::net::TcpListener::bind(config.addr)
        .await
        .with_context(|| format!("bind {}", config.addr))?;
    let addr = listener.local_addr()?;
    tracing::info!("api listening on http://{addr} (sse at /api/stream)");
    tracing::info!("ui origin allowed: {}", config.ui_origin);

    axum::serve(listener, api::router(runtime.state.clone()))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await?;
    runtime.shutdown().await;
    Ok(())
}

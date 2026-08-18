mod action;
mod api;
mod command;
mod config;
mod db;
mod env_file;
mod mcp;
mod parser;
mod pm2;
mod probe;
mod runs_event;
mod service;
mod session;
mod shell;
mod skills;
mod templates;
mod term_grid;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tower_http::trace::TraceLayer;

const GENERATE_AUTH_TOKEN: &str = "__AIONE_GENERATE_AUTH_TOKEN__";

#[derive(Debug, Parser)]
#[command(
    name = "aione-cli",
    version,
    about = "Local-first CLI/session manager service"
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Debug, Subcommand)]
enum Commands {
    /// Start the local API and Web UI server.
    Serve {
        /// Host/IP address to bind.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// TCP port to bind.
        #[arg(short, long, default_value_t = 37891)]
        port: u16,
        /// Override the YAML command configuration path.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Override the SQLite database path.
        #[arg(long)]
        database: Option<PathBuf>,
        /// Enable authentication with this token. Can also be set with AIONE_AUTH_TOKEN.
        #[arg(
            long,
            env = "AIONE_AUTH_TOKEN",
            num_args = 0..=1,
            default_missing_value = GENERATE_AUTH_TOKEN
        )]
        auth_token: Option<String>,
    },
    /// Install and enable the local service for the current operating system.
    Install {
        /// Host/IP address to bind when the service starts.
        #[arg(long, default_value = "127.0.0.1")]
        host: String,
        /// TCP port to bind when the service starts.
        #[arg(short, long, default_value_t = 37891)]
        port: u16,
        /// Override the YAML command configuration path.
        #[arg(long)]
        config: Option<PathBuf>,
        /// Override the SQLite database path.
        #[arg(long)]
        database: Option<PathBuf>,
        /// Enable authentication with this token. Can also be set with AIONE_AUTH_TOKEN.
        #[arg(
            long,
            env = "AIONE_AUTH_TOKEN",
            num_args = 0..=1,
            default_missing_value = GENERATE_AUTH_TOKEN
        )]
        auth_token: Option<String>,
    },
    /// Uninstall the local service.
    Uninstall,
    /// Start the installed local service.
    Start,
    /// Stop the installed local service.
    Stop,
    /// Restart the installed local service.
    Restart,
    /// Show the installed local service status.
    Status,
    /// Manage the environment inherited by the local service.
    Env {
        #[command(subcommand)]
        command: EnvCommands,
    },
    /// Print resolved local paths used by the service.
    Paths,
}

#[derive(Debug, Subcommand)]
enum EnvCommands {
    /// Sync current PATH and PM2_HOME into the service environment file.
    Sync,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();

    let cli = Cli::parse();
    match cli.command {
        Commands::Serve {
            host,
            port,
            config,
            database,
            auth_token,
        } => {
            serve(host, port, config, database, auth_token).await?;
        }
        Commands::Install {
            host,
            port,
            config,
            database,
            auth_token,
        } => {
            let auth_token = resolve_auth_token(auth_token);
            if let Some(token) = &auth_token {
                println!("auth token: {token}");
                println!(
                    "web ui after service start: http://{host}:{port}/?token={}",
                    url_encode(token)
                );
                println!("api auth: Authorization: Bearer {token}");
            }
            service::install(service::ServiceInstallOptions {
                host,
                port,
                config,
                database,
                auth_token,
            })?;
        }
        Commands::Uninstall => {
            service::uninstall()?;
        }
        Commands::Start => {
            service::start()?;
        }
        Commands::Stop => {
            service::stop()?;
        }
        Commands::Restart => {
            service::restart()?;
        }
        Commands::Status => {
            service::status()?;
        }
        Commands::Env { command } => match command {
            EnvCommands::Sync => {
                let env_path = service::sync_environment()?;
                println!("synced service environment {}", env_path.display());
            }
        },
        Commands::Paths => {
            let paths = config::Paths::resolve(None, None)?;
            println!("config: {}", paths.config.display());
            println!("database: {}", paths.database.display());
            println!("home: {}", paths.home.display());
            println!("service_env: {}", service::service_env_path()?.display());
        }
    }
    Ok(())
}

async fn serve(
    host: String,
    port: u16,
    config: Option<PathBuf>,
    database: Option<PathBuf>,
    auth_token: Option<String>,
) -> anyhow::Result<()> {
    config::ensure_home_layout(config.as_deref()).context("initializing ~/.aione-cli")?;
    if let Some(env_path) = service::load_synced_environment()? {
        println!("loaded service environment {}", env_path.display());
    }
    let auth_token = resolve_auth_token(auth_token);
    let printed_auth_token = auth_token.clone();
    let state = api::AppState::new(config, database, auth_token).await?;
    // Startup orphan reconciler: a hard service restart (panic / OOM /
    // SIGKILL) can leave `runs` rows in `state='running'` because
    // `finish_run` never had a chance to record a terminal status. Mark
    // them `abandoned` here so the next `/api/action-runs` snapshot
    // surfaces a stable, non-`running` state to the frontend instead of
    // a "ghost" running badge.
    {
        let grace_secs = {
            state
                .inner
                .config
                .read()
                .await
                .settings
                .runs_reconcile_grace_secs
        };
        match state.inner.db.reconcile_running_runs(grace_secs) {
            Ok(ids) if !ids.is_empty() => {
                tracing::info!(
                    count = ids.len(),
                    grace_secs,
                    "reconciled orphan action runs to abandoned"
                );
            }
            Ok(_) => {
                tracing::debug!("startup orphan reconciler found no stale running rows");
            }
            Err(err) => {
                tracing::warn!(error = %err, "startup orphan reconciler failed");
            }
        }
    }
    let shutdown_state = state.clone();
    let cleanup_state = state.clone();
    tokio::spawn(async move {
        loop {
            let (probe_retention, runs_retention) = {
                let cfg = cleanup_state.inner.config.read().await;
                (
                    cfg.settings.probe_retention_days,
                    cfg.settings.runs_retention_days,
                )
            };
            if let Err(err) = cleanup_state
                .inner
                .probe
                .cleanup_once(probe_retention)
                .await
            {
                tracing::warn!("probe events cleanup failed: {err}");
            }
            if let Err(err) = cleanup_state
                .inner
                .db
                .delete_runs_older_than(runs_retention)
            {
                tracing::warn!("runs cleanup failed: {err}");
            } else {
                tracing::debug!(
                    retention_days = runs_retention,
                    "runs retention sweep completed"
                );
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
    let app = api::router(state).layer(TraceLayer::new_for_http());
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let local_addr = listener.local_addr()?;
    println!("aione-cli listening on http://{local_addr}");
    if let Some(token) = printed_auth_token {
        println!("auth token: {token}");
        println!("web ui: http://{local_addr}/?token={}", url_encode(&token));
        println!("api auth: Authorization: Bearer {token}");
    }
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(shutdown_state))
        .await?;
    Ok(())
}

async fn shutdown_signal(state: api::AppState) {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut signal) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            let _ = signal.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {}
        _ = terminate => {}
    }

    state.shutdown().await;
}

fn resolve_auth_token(auth_token: Option<String>) -> Option<String> {
    auth_token.map(|token| {
        if token == GENERATE_AUTH_TOKEN {
            uuid::Uuid::new_v4().simple().to_string()
        } else {
            token
        }
    })
}

fn url_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

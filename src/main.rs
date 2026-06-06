mod api;
mod action;
mod command;
mod config;
mod db;
mod parser;
mod pm2;
mod service;
mod session;
mod templates;

use std::net::SocketAddr;
use std::path::PathBuf;

use anyhow::Context;
use clap::{Parser, Subcommand};
use tower_http::trace::TraceLayer;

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
    },
    /// Install a user-level systemd service for local service mode.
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
    },
    /// Uninstall the user-level systemd service.
    Uninstall,
    /// Start the installed user-level service.
    Start,
    /// Stop the installed user-level service.
    Stop,
    /// Restart the installed user-level service.
    Restart,
    /// Show the installed user-level service status.
    Status,
    /// Print resolved local paths used by the service.
    Paths,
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
        } => {
            serve(host, port, config, database).await?;
        }
        Commands::Install {
            host,
            port,
            config,
            database,
        } => {
            service::install(service::ServiceInstallOptions {
                host,
                port,
                config,
                database,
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
        Commands::Paths => {
            let paths = config::Paths::resolve(None, None)?;
            println!("config: {}", paths.config.display());
            println!("database: {}", paths.database.display());
            println!("home: {}", paths.home.display());
        }
    }
    Ok(())
}

async fn serve(
    host: String,
    port: u16,
    config: Option<PathBuf>,
    database: Option<PathBuf>,
) -> anyhow::Result<()> {
    config::ensure_home_layout(config.as_deref()).context("initializing ~/.aione-cli")?;
    let state = api::AppState::new(config, database).await?;
    let app = api::router(state).layer(TraceLayer::new_for_http());
    let addr: SocketAddr = format!("{host}:{port}").parse()?;
    let listener = tokio::net::TcpListener::bind(addr).await?;
    println!("aione-cli listening on http://{addr}");
    axum::serve(listener, app).await?;
    Ok(())
}

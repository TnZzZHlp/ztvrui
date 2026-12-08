use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use tokio::{net::TcpListener, sync::oneshot};

mod cli;
mod error;
mod handlers;
mod logger;
mod middleware;
mod models;
mod platform;
mod routes;
mod services;
mod shutdown;
mod state;
mod utils;

use crate::error::{AppError, Result};
use crate::platform::resolve_config_path;
use crate::routes::app_routes;
use crate::services::ConfigService;
use crate::state::AppState;

#[derive(Parser)]
#[command(name = "ztvrui", bin_name = "ztvrui")]
#[command(about = "ZeroTier UI Backend Server")]
struct Args {
    #[arg(short, long, global = true, value_name = "PATH")]
    config: Option<PathBuf>,

    #[arg(short, long, default_value = "info")]
    log_level: String,

    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    #[command(about = "Reset the administrator password in the config file")]
    ResetPassword {
        #[arg(short, long)]
        password: Option<String>,

        #[arg(short, long)]
        username: Option<String>,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    match run(Args::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(args: Args) -> Result<()> {
    let config_path = resolve_config_path(args.config)?;
    match args.command {
        Some(Command::ResetPassword { password, username }) => {
            cli::reset_password(&config_path, username.as_deref(), password)
        }
        None => {
            logger::init_logger(&args.log_level);
            serve(config_path).await
        }
    }
}

async fn serve(config_path: PathBuf) -> Result<()> {
    let config_service = ConfigService::new(config_path)?;
    let app_state = AppState::new(config_service.clone());

    // Build the application router
    let app = app_routes(app_state.clone());

    // Get listen address from config
    let listen_addr = config_service.get_config().listen.clone();
    tracing::info!("Starting server on {}", listen_addr);

    // Start the server
    let listener = TcpListener::bind(&listen_addr).await?;
    let (stop_poller, poller_shutdown) = oneshot::channel();
    let poller = app_state.last_seen.spawn_poller(poller_shutdown);
    let server_result = axum::serve(
        listener,
        app.into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .with_graceful_shutdown(shutdown::wait_for_signal())
    .await;

    let _ = stop_poller.send(());
    if let Err(error) = poller.await {
        tracing::warn!("Last seen poller failed: {}", error);
    }
    app_state.last_seen.persist(true).await;

    server_result.map_err(AppError::from)
}

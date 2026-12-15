//! `purgatory-lobby`: pre-gameplay frontend sessions (ADR-0089).
//!
//! The Lobby does not simulate, does not take character leases, and does not
//! open a gameplay connection. Channel population stays on the channel servers.

mod api;
mod config;

use crate::api::{DirectorySource, LobbyState};
use crate::config::LobbyConfig;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--help" | "-h") => {
            println!(
                "purgatory-lobby\n\
                 Serves the Lobby API. Environment: PURGATORY_LOBBY_BIND,\n\
                 PURGATORY_LOBBY_SESSION_CAP, PURGATORY_DIRECTOR_URL, PURGATORY_SHUTDOWN_FILE."
            );
            Ok(())
        }
        Some(other) => Err(format!("unknown argument {other}; see --help")),
        None => run(),
    };
    if let Err(err) = result {
        eprintln!("purgatory-lobby: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();
    let config = LobbyConfig::from_env()?;
    let state = match &config.director_url {
        Some(url) => LobbyState::with_director(config.session_cap, url)?,
        None => LobbyState::new(config.session_cap, DirectorySource::Unavailable),
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let result = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(config.bind)
            .await
            .map_err(|err| format!("bind {}: {err}", config.bind))?;
        tracing::info!(
            target: "purgatory_lobby",
            bind = %config.bind,
            session_cap = config.session_cap,
            director = config.director_url.is_some(),
            "lobby listening"
        );
        axum::serve(listener, api::router(state))
            .with_graceful_shutdown(purgatory_world_link::ctrl_c_or_shutdown_file())
            .await
            .map_err(|err| err.to_string())?;
        tracing::info!(target: "purgatory_lobby", "lobby stopped");
        Ok(())
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    result
}

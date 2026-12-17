//! `purgatory-auth`: account registration, login and signed session tokens
//! (MMO overhaul Phase 2, ADR-0079).
//!
//! ```text
//! purgatory-auth --generate-key <path> [--key-id <kid>]   write a signing key, print its public entry
//! purgatory-auth --public-key                             print the configured key's public entry
//! purgatory-auth --unlock <login>                         operator unlock of a locked-out account
//! purgatory-auth                                          serve (see config.rs for the environment)
//! ```
//!
//! Channel servers verify tokens with `PURGATORY_AUTH_PUBLIC_KEYS`, the
//! public entries printed here; they never hold the signing key.

mod api;
mod config;
mod limits;
mod password;
mod serve;

use std::path::Path;
use std::sync::Arc;

use purgatory_auth_token::{SigningKey, unix_now};
use purgatory_common::DevLogin;
use purgatory_persistence::PostgresSettings;
use purgatory_persistence::accounts::{AccountStore, PostgresAccounts};

use crate::config::AuthConfig;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--generate-key") => generate_key(&args[1..]),
        Some("--public-key") => print_public_key(),
        Some("--unlock") => unlock(&args[1..]),
        Some("--help" | "-h") => {
            println!(
                "purgatory-auth [--generate-key <path> [--key-id <kid>] | --public-key | --unlock <login>]\n\
                 Serves the account API. Environment: PURGATORY_AUTH_BIND, PURGATORY_AUTH_TLS_CERT_FILE,\n\
                 PURGATORY_AUTH_TLS_KEY_FILE, PURGATORY_AUTH_SIGNING_KEY_FILE, PURGATORY_AUTH_KEY_ID,\n\
                 PURGATORY_AUTH_CHANNELS, PURGATORY_DATABASE_URL, PURGATORY_DEPLOYMENT_ID."
            );
            Ok(())
        }
        Some(other) => Err(format!("unknown argument {other}; see --help")),
        None => run(),
    };
    if let Err(err) = result {
        eprintln!("purgatory-auth: {err}");
        std::process::exit(1);
    }
}

fn generate_key(args: &[String]) -> Result<(), String> {
    let path = args.first().ok_or("--generate-key needs a file path")?;
    let key_id = match args.get(1..) {
        Some([flag, kid]) if flag == "--key-id" => kid.clone(),
        Some([]) | None => config::DEFAULT_KEY_ID.to_string(),
        _ => return Err("usage: --generate-key <path> [--key-id <kid>]".into()),
    };
    let path = Path::new(path);
    if path.exists() {
        return Err(format!(
            "{} exists; refusing to overwrite a signing key",
            path.display()
        ));
    }
    let pem = SigningKey::generate_pkcs8_pem().map_err(|err| err.to_string())?;
    let key = SigningKey::from_pkcs8_pem(&key_id, &pem).map_err(|err| err.to_string())?;
    write_private(path, pem.as_bytes())?;
    println!("wrote signing key {} (key id {key_id})", path.display());
    println!("PURGATORY_AUTH_PUBLIC_KEYS={}", key.public_entry());
    Ok(())
}

#[cfg(unix)]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map_err(|err| format!("create {}: {err}", path.display()))?;
    file.write_all(bytes)
        .map_err(|err| format!("write {}: {err}", path.display()))
}

#[cfg(not(unix))]
fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|err| format!("create {}: {err}", path.display()))?;
    file.write_all(bytes)
        .map_err(|err| format!("write {}: {err}", path.display()))
}

fn load_signing_key(config: &AuthConfig) -> Result<SigningKey, String> {
    let pem = std::fs::read_to_string(&config.signing_key_file)
        .map_err(|err| format!("read {}: {err}", config.signing_key_file.display()))?;
    SigningKey::from_pkcs8_pem(&config.key_id, &pem).map_err(|err| err.to_string())
}

fn print_public_key() -> Result<(), String> {
    let config = AuthConfig::from_env()?;
    let key = load_signing_key(&config)?;
    println!("PURGATORY_AUTH_PUBLIC_KEYS={}", key.public_entry());
    Ok(())
}

fn database_settings() -> Result<PostgresSettings, String> {
    PostgresSettings::from_env()
        .map_err(|err| err.to_string())?
        .ok_or_else(|| "PURGATORY_DATABASE_URL is required".to_string())
}

/// Clear an account's failed-login count and lock (ADR-0079 amendment: the
/// remedy when someone keeps a player's name locked from many networks).
/// The per-network locks of a running service are in its memory and expire
/// on their own; they never lock other networks.
fn unlock(args: &[String]) -> Result<(), String> {
    let [name] = args else {
        return Err("usage: --unlock <login>".into());
    };
    let login = DevLogin::parse(name).map_err(|_| format!("{name:?} is not a login name"))?;
    let mut store = PostgresAccounts::open(&database_settings()?).map_err(|err| err.to_string())?;
    if store.unlock_login(&login).map_err(|err| err.to_string())? {
        println!("unlocked account {}", login.as_str());
        Ok(())
    } else {
        Err(format!("no account named {}", login.as_str()))
    }
}

fn run() -> Result<(), String> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();
    let config = AuthConfig::from_env()?;
    let signer = load_signing_key(&config)?;
    let settings = database_settings()?;
    let store = PostgresAccounts::open(&settings).map_err(|err| err.to_string())?;
    let tls = match &config.tls {
        Some((cert, key)) => Some(tokio_rustls::TlsAcceptor::from(config::load_tls(
            cert, key,
        )?)),
        None => None,
    };
    // Tokens name this world; its channel servers verify the same id.
    let channels = match &config.director_url {
        Some(url) => api::ChannelSource::with_director(
            config.channels.clone(),
            purgatory_world_link::DirectorClient::new(url, None)?
                .with_timeout(std::time::Duration::from_millis(800)),
        ),
        None => api::ChannelSource::fixed(config.channels.clone()),
    };
    let state = api::AuthState::new(
        Box::new(store),
        signer,
        &settings.deployment_id,
        channels,
        Arc::new(unix_now),
    )?;
    // The synchronous database client owns a runtime of its own and must not
    // be dropped on an async thread: keep one handle until the server runtime
    // is gone.
    let keep_store_alive = state.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let result = runtime.block_on(async move {
        println!("PURGATORY auth pid={}", std::process::id());
        let _ = std::io::Write::flush(&mut std::io::stdout());
        let listener = tokio::net::TcpListener::bind(config.bind)
            .await
            .map_err(|err| format!("bind {}: {err}", config.bind))?;
        tracing::info!(
            target: "purgatory_auth",
            bind = %config.bind,
            tls = config.tls.is_some(),
            key_id = %config.key_id,
            channels = config.channels.len(),
            director = config.director_url.is_some(),
            audience = %settings.deployment_id,
            "account service listening"
        );
        let sweeper = state.spawn_sweeper();
        if config.tls.is_none() {
            tracing::warn!(target: "purgatory_auth", "plain HTTP on loopback; use TLS for any other address");
        }
        serve::serve(
            listener,
            api::router(state),
            tls,
            purgatory_world_link::ctrl_c_or_shutdown_file(),
        )
        .await;
        sweeper.abort();
        tracing::info!(target: "purgatory_auth", "account service stopped");
        Ok(())
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    drop(keep_store_alive);
    result
}

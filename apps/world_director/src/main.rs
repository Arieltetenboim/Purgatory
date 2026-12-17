//! `purgatory-world-director`: channel registry, channel list, lease moves and
//! channel tickets (MMO overhaul Phase 3, ADR-0081..0083).
//!
//! ```text
//! purgatory-world-director --generate-key <path> [--key-id <kid>]   write a ticket signing key
//! purgatory-world-director --public-key                             print the configured key's public entry
//! purgatory-world-director                                          serve (see config.rs)
//! ```
//!
//! Channel servers verify tickets with `PURGATORY_DIRECTOR_PUBLIC_KEYS`, the
//! public entries printed here; they never hold the signing key.

mod api;
mod config;
mod registry;

use std::path::Path;
use std::sync::Arc;

use purgatory_auth_token::{SigningKey, VerifyingKeys, unix_now};
use purgatory_persistence::{PersistenceService, PostgresSettings};

use crate::config::DirectorConfig;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--generate-key") => generate_key(&args[1..]),
        Some("--public-key") => print_public_key(),
        Some("--help" | "-h") => {
            println!(
                "purgatory-world-director [--generate-key <path> [--key-id <kid>] | --public-key]\n\
                 Serves the Director API. Environment: PURGATORY_DIRECTOR_BIND,\n\
                 PURGATORY_DIRECTOR_SIGNING_KEY_FILE, PURGATORY_DIRECTOR_KEY_ID,\n\
                 PURGATORY_DIRECTOR_SERVICE_TOKEN, PURGATORY_DATABASE_URL, PURGATORY_DEPLOYMENT_ID,\n\
                 PURGATORY_LOBBY_PUBLIC_KEYS (optional; POST /v1/admission needs it)."
            );
            Ok(())
        }
        Some(other) => Err(format!("unknown argument {other}; see --help")),
        None => run(),
    };
    if let Err(err) = result {
        eprintln!("purgatory-world-director: {err}");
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
    println!(
        "wrote ticket signing key {} (key id {key_id})",
        path.display()
    );
    println!("PURGATORY_DIRECTOR_PUBLIC_KEYS={}", key.public_entry());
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

fn load_signing_key(file: &Path, key_id: &str) -> Result<SigningKey, String> {
    let pem =
        std::fs::read_to_string(file).map_err(|err| format!("read {}: {err}", file.display()))?;
    SigningKey::from_pkcs8_pem(key_id, &pem).map_err(|err| err.to_string())
}

fn print_public_key() -> Result<(), String> {
    let (file, key_id) = DirectorConfig::key_from_env()?;
    let key = load_signing_key(&file, &key_id)?;
    println!("PURGATORY_DIRECTOR_PUBLIC_KEYS={}", key.public_entry());
    Ok(())
}

fn run() -> Result<(), String> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .try_init();
    let config = DirectorConfig::from_env()?;
    let signer = load_signing_key(&config.signing_key_file, &config.key_id)?;
    let settings = PostgresSettings::from_env()
        .map_err(|err| err.to_string())?
        .ok_or("PURGATORY_DATABASE_URL is required")?;
    // Runtime connection; the Director never migrates.
    let store = PersistenceService::open_postgresql(&settings).map_err(|err| err.to_string())?;
    // Tickets name this world; its channel servers verify the same id.
    let mut state = api::DirectorState::new(
        Box::new(store),
        signer,
        &settings.deployment_id,
        &config.service_token,
        Arc::new(unix_now),
    );
    if let Some(list) = std::env::var("PURGATORY_LOBBY_PUBLIC_KEYS")
        .ok()
        .filter(|list| !list.trim().is_empty())
    {
        let keys = VerifyingKeys::parse_list(list.trim(), &settings.deployment_id)
            .map_err(|err| format!("PURGATORY_LOBBY_PUBLIC_KEYS: {err}"))?;
        state = state.with_lobby_keys(keys);
    }
    // The synchronous database client owns a runtime of its own and must not
    // be dropped on an async thread: keep one handle until the server runtime
    // is gone.
    let keep_store_alive = state.clone();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|err| err.to_string())?;
    let result = runtime.block_on(async move {
        let listener = tokio::net::TcpListener::bind(config.bind)
            .await
            .map_err(|err| format!("bind {}: {err}", config.bind))?;
        println!("PURGATORY director pid={}", std::process::id());
        let _ = std::io::Write::flush(&mut std::io::stdout());
        tracing::info!(
            target: "purgatory_director",
            bind = %config.bind,
            key_id = %config.key_id,
            audience = %settings.deployment_id,
            "world director listening"
        );
        axum::serve(listener, api::router(state))
            .with_graceful_shutdown(purgatory_world_link::ctrl_c_or_shutdown_file())
            .await
            .map_err(|err| err.to_string())?;
        tracing::info!(target: "purgatory_director", "world director stopped");
        Ok(())
    });
    runtime.shutdown_timeout(std::time::Duration::from_secs(5));
    drop(keep_store_alive);
    result
}

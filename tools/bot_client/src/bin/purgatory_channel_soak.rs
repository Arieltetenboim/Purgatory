//! `purgatory-channel-soak`: channel-change soak against running channel
//! servers (MMO overhaul Phase 3). See `purgatory_bot_client::channel_soak`.

use std::time::{Duration, Instant};

use clap::Parser;
use purgatory_bot_client::channel_soak::{self, SoakConfig};

#[derive(Parser, Debug)]
#[command(name = "purgatory-channel-soak")]
#[command(about = "Bots that keep changing channel; prints a JSON summary")]
struct Args {
    /// `id=ip:port,...`, at least two.
    #[arg(long)]
    channels: String,
    #[arg(long, default_value = "12")]
    bots: u32,
    /// Run time, e.g. `600s` or `10m`.
    #[arg(long, default_value = "60s", value_parser = parse_duration)]
    duration: Duration,
    /// Time on a channel before the next change (the server cooldown is 5 s).
    #[arg(long, default_value = "6s", value_parser = parse_duration)]
    hold_min: Duration,
    #[arg(long, default_value = "12s", value_parser = parse_duration)]
    hold_max: Duration,
    /// Development logins are `<prefix>.NNNN`; they must be in `dev_users`.
    #[arg(long, default_value = "soak")]
    login_prefix: String,
    #[arg(long, default_value = "7")]
    seed: u64,
    /// Do not equip and unequip the soak item.
    #[arg(long, default_value_t = false)]
    no_items: bool,
    /// Write the summary here as well as to stdout.
    #[arg(long)]
    out: Option<std::path::PathBuf>,
    /// Password session token. Relogin uses this instead of a development login.
    #[arg(long)]
    session_token_file: Option<std::path::PathBuf>,
    /// Lobby that resumes the password session before each channel hello.
    #[arg(long)]
    lobby_url: Option<String>,
    /// Send one basic strike after each login. The cooldown scenario needs
    /// this. Other scenarios leave it off so a shared spawn stays at 12.5.
    #[arg(long, default_value_t = false)]
    probe_strike: bool,
}

fn parse_duration(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (number, unit) = text.split_at(
        text.find(|c: char| !c.is_ascii_digit())
            .unwrap_or(text.len()),
    );
    let value: u64 = number
        .parse()
        .map_err(|_| format!("bad duration {text:?}"))?;
    match unit {
        "" | "s" => Ok(Duration::from_secs(value)),
        "ms" => Ok(Duration::from_millis(value)),
        "m" => Ok(Duration::from_secs(value * 60)),
        _ => Err(format!("bad duration unit in {text:?}")),
    }
}

fn main() {
    let args = Args::parse();
    let channels = match channel_soak::parse_channels(&args.channels) {
        Ok(channels) => channels,
        Err(err) => {
            eprintln!("purgatory-channel-soak: {err}");
            std::process::exit(2);
        }
    };
    if args.hold_max < args.hold_min {
        eprintln!("purgatory-channel-soak: --hold-max is below --hold-min");
        std::process::exit(2);
    }
    let session_token = match args.session_token_file {
        Some(path) => match std::fs::read(&path) {
            Ok(bytes) => {
                let token = bytes
                    .into_iter()
                    .filter(|byte| !byte.is_ascii_whitespace())
                    .collect::<Vec<_>>();
                if token.is_empty() {
                    eprintln!("purgatory-channel-soak: session token file is empty");
                    std::process::exit(2);
                }
                Some(token)
            }
            Err(err) => {
                eprintln!(
                    "purgatory-channel-soak: session token file {}: {err}",
                    path.display()
                );
                std::process::exit(2);
            }
        },
        None => None,
    };
    let config = SoakConfig {
        channels,
        bots: args.bots,
        duration: args.duration,
        hold_min: args.hold_min,
        hold_max: args.hold_max,
        login_prefix: args.login_prefix,
        seed: args.seed,
        toggle_items: !args.no_items,
        session_token,
        lobby_url: args
            .lobby_url
            .or_else(|| std::env::var("PURGATORY_SOAK_LOBBY_URL").ok()),
        auth_url: std::env::var("PURGATORY_SOAK_AUTH_URL").ok(),
        password: std::env::var("PURGATORY_SOAK_PASSWORD").ok(),
        probe_strike: args.probe_strike,
    };
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("tokio runtime");
    let summary = runtime.block_on(async move {
        let shared = match purgatory_bot_client::SharedEndpoint::new() {
            Ok(shared) => shared,
            Err(err) => {
                eprintln!("purgatory-channel-soak: {err}");
                std::process::exit(1);
            }
        };
        let started = Instant::now();
        let stats = channel_soak::run(config, shared.endpoint().clone()).await;
        // Let the last closes reach the servers.
        tokio::time::sleep(Duration::from_millis(500)).await;
        shared.close();
        stats.summary_json(started.elapsed())
    });
    let text = serde_json::to_string_pretty(&summary).unwrap_or_default();
    println!("{text}");
    if let Some(path) = args.out
        && let Err(err) = std::fs::write(&path, &text)
    {
        eprintln!("purgatory-channel-soak: write {}: {err}", path.display());
        std::process::exit(1);
    }
}

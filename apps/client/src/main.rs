#![cfg_attr(not(feature = "dev-diagnostics"), allow(dead_code))]

mod app;
mod asset_runtime;
mod assets;
mod camera_follow;
mod channel_occupancy;
mod channel_ui;
mod character_assets;
mod character_presentation;
mod choice_bubble;
mod death_respawn_ui;
#[cfg(feature = "dev-diagnostics")]
mod debug;
mod dialogue_animation;
mod dialogue_bubble_layout;
mod dialogue_runtime;
mod display;
mod frontend_runtime;
mod frontend_scene;
mod frontend_ui;
mod headwear_proof;
mod input;
mod interp;
#[cfg(feature = "dev-diagnostics")]
mod jitter_forensics;
mod lifecycle;
mod lobby_browse;
mod local_presentation;
mod map_fade;
mod map_presentation;
mod network;
mod npc_presentation;
mod platform;
mod platform_clipboard;
mod player_ui;
mod practice_sword;
mod prediction;
mod renderer;
mod replica;
mod single_instance;
mod skeleton_debug;
mod speech_bubble;
mod ui_controls;
#[cfg(feature = "dev-diagnostics")]
mod ui_debug;
mod ui_dialog;
mod ui_panel;
mod ui_runtime;
mod ui_textbox;
mod ui_v2;

use tracing_subscriber::EnvFilter;

fn main() {
    if !single_instance::acquire_game_client() {
        return;
    }
    init_tracing();
    let _ = (
        purgatory_common::version(),
        purgatory_protocol::version(),
        purgatory_content::version(),
        purgatory_simulation::version(),
    );
    let slot = std::env::var("PURGATORY_CLIENT_SLOT")
        .ok()
        .filter(|value| !value.is_empty());
    println!(
        "PURGATORY client bootstrap OK {} protocol_version={} {} pid={}{}",
        purgatory_common::identity(),
        purgatory_protocol::PROTOCOL_VERSION,
        if cfg!(feature = "dev-diagnostics") {
            "dev-diagnostics"
        } else {
            "shipping"
        },
        std::process::id(),
        slot.map(|value| format!(" slot={value}"))
            .unwrap_or_default()
    );
    if let Err(err) = app::run() {
        eprintln!("PURGATORY client error: {err}");
        std::process::exit(1);
    }
}

fn init_tracing() {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new("info,quinn=warn,quinn_proto=warn,rustls=warn"));
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false)
        .try_init();
}

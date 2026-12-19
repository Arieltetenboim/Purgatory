//! Provisional Developer Hub GUI. All lifecycle logic lives in `purgatory-dev-runtime`.

#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

mod ai_modular_reference;
mod app;
mod assets;
mod authoring_template;
mod bootstrap_signal;
mod headwear_side_master;
mod log_select;
mod navigation;
mod sound;
mod theme;
mod ui;
mod weapon_side_master;

fn main() -> eframe::Result {
    app::run()
}

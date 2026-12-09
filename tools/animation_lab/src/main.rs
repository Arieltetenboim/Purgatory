//! Animation Lab window.

mod icons;
mod ui;

use eframe::egui;
use purgatory_animation_lab::editor_version;

fn main() -> eframe::Result {
    let title = format!("PURGATORY Animation Lab {}", editor_version());
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1400.0, 860.0])
            .with_min_inner_size([1100.0, 700.0])
            .with_resizable(true)
            .with_title(title),
        ..Default::default()
    };
    eframe::run_native(
        "PURGATORY Animation Lab",
        options,
        Box::new(|cc| Ok(Box::new(ui::AnimationLabApp::new(&cc.egui_ctx)))),
    )
}

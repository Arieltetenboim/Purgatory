use std::path::PathBuf;

use eframe::egui;
use purgatory_dev_runtime::{HubCommand, HubSnapshot};

use crate::theme;
use crate::ui::layout::{self, card, fill_button, kv_row, table_row};
use crate::ui::log_console;

/// Returns (open_log_dir, optional clear command).
pub fn show(ui: &mut egui::Ui, snap: &HubSnapshot) -> (bool, Option<HubCommand>) {
    let mut open = false;
    let mut clear = None;
    layout::page_header(
        ui,
        "Logs",
        "In-memory activity is bounded. File logs under logs/dev-tools/ may grow on disk.",
    );

    card(ui, "Activity", |ui| {
        kv_row(ui, "Directory", &snap.log_dir);
        table_row(ui, 8.0, &[0.28, 0.72], |row| {
            row.cell(|ui| {
                if fill_button(ui, true, crate::ui::layout::btn_dark("OPEN LOGS")).clicked() {
                    open = true;
                }
            });
            row.cell(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "Showing last {} activity lines",
                            snap.log_lines.len()
                        ))
                        .color(theme::muted()),
                    )
                    .wrap(),
                );
            });
        });
        ui.add_space(4.0);
        if log_console::show(ui, "hub_activity_log", &snap.log_lines, "INFO", "(empty)") {
            clear = Some(HubCommand::ClearActivityLog);
        }
    });

    ui.add_space(theme::CARD_GAP);

    let quality_gate_path = PathBuf::from(&snap.log_dir).join("quality-gate.log");
    let quality_gate_lines = read_recent_lines(&quality_gate_path, 600);
    card(ui, "Quality Gate", |ui| {
        ui.colored_label(
            theme::muted(),
            "Quality gate script output — structured pipeline markers are hidden here and shown on Dashboard",
        );
        ui.add_space(4.0);
        if log_console::show(
            ui,
            "quality_gate_log",
            &quality_gate_lines,
            "GATE",
            "No Quality Gate output yet.",
        ) {
            let _ = std::fs::write(&quality_gate_path, "");
        }
    });

    (open, clear)
}

fn read_recent_lines(path: &std::path::Path, max: usize) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    let visible: Vec<&str> = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("HUB_GATE|"))
        .collect();
    let start = visible.len().saturating_sub(max);
    visible[start..]
        .iter()
        .map(|line| (*line).to_owned())
        .collect()
}

pub fn open_log_dir(dir: &str) {
    let _ = std::fs::create_dir_all(dir);
    #[cfg(windows)]
    {
        let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(dir).spawn();
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    }
}

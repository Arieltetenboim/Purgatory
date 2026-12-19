use eframe::egui::{self, Color32, Sense, Vec2};
use purgatory_dev_runtime::{JobPhase, ServerState};

use crate::theme;
use crate::ui::layout::{chip, chip_colored, table_row};

#[must_use]
pub fn job_label(job: JobPhase) -> String {
    match job {
        JobPhase::Idle => "None".to_string(),
        JobPhase::Running { op, id } => format!("{} #{id}", op.as_str()),
        JobPhase::Cancelling { op, id } => format!("cancelling {} #{id}", op.as_str()),
    }
}

/// Footer status bar: identity chips + pid/job context + shortcuts.
pub fn bar(ui: &mut egui::Ui, snap: &purgatory_dev_runtime::HubSnapshot) {
    table_row(ui, 8.0, &[1.0, 0.36], |row| {
        row.cell(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (version, branch, commit) = split_identity(&snap.identity);
                chip_colored(
                    ui,
                    &format!("Phase {}", snap.phase),
                    Color32::from_rgb(92, 64, 24),
                    theme::brass(),
                    theme::cream(),
                );
                chip(ui, &version);
                chip_colored(
                    ui,
                    &branch,
                    Color32::from_rgb(28, 52, 72),
                    theme::info(),
                    theme::cream(),
                );
                if !commit.is_empty() {
                    chip(ui, &commit);
                }
                let profile_fill = if snap.build_profile.eq_ignore_ascii_case("release") {
                    Color32::from_rgb(22, 72, 36)
                } else {
                    Color32::from_rgb(92, 64, 16)
                };
                chip_colored(
                    ui,
                    &snap.build_profile,
                    profile_fill,
                    theme::brass(),
                    theme::cream(),
                );
                if let Some(pid) = snap.pid {
                    ui.colored_label(theme::cream_muted(), format!("pid {pid}"));
                } else {
                    ui.colored_label(theme::cream_muted(), "pid —");
                }
                if snap.job != JobPhase::Idle {
                    ui.separator();
                    ui.colored_label(
                        theme::cream_muted(),
                        format!("job {}", job_label(snap.job).to_ascii_lowercase()),
                    );
                }
                if snap.validation != purgatory_dev_runtime::ValidationState::Idle {
                    ui.separator();
                    ui.colored_label(
                        theme::cream_muted(),
                        format!("rv {}", snap.validation.as_str()),
                    );
                }
                if snap.load != purgatory_dev_runtime::LoadState::Idle {
                    ui.separator();
                    ui.colored_label(theme::cream_muted(), format!("load {}", snap.load.as_str()));
                }
                if snap.client_count > 0 || snap.pending_clients > 0 {
                    ui.separator();
                    ui.colored_label(
                        theme::cream_muted(),
                        format!("clients {}/+{}", snap.client_count, snap.pending_clients),
                    );
                }
                if let Some(fail) = &snap.last_failure {
                    ui.separator();
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(fail)
                                .color(theme::destructive())
                                .font(theme::subtitle_font()),
                        )
                        .wrap(),
                    );
                }
            });
        });
        row.cell(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new("F5 start/restart    F6 client")
                            .font(theme::subtitle_font())
                            .color(theme::cream_muted()),
                    )
                    .truncate(),
                );
            });
        });
    });
}

/// Sidebar bottom strip from real server/client process state (not a fake account block).
pub fn connection_strip(ui: &mut egui::Ui, snap: &purgatory_dev_runtime::HubSnapshot) {
    let (label, color) = connection_label(snap.server_state);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, color);
        ui.label(
            egui::RichText::new(label)
                .strong()
                .color(color)
                .font(theme::section_font()),
        );
    });
    // Hub tracks client processes only — no authoritative per-client wire "connected"
    // signal in HubSnapshot. Show RUNNING when a client process is open; never invent CONNECTED.
    if snap.client_count > 0 {
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            ui.add_space(2.0);
            ui.label(
                egui::RichText::new("CLIENT")
                    .font(theme::subtitle_font())
                    .color(theme::cream_muted()),
            );
            let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(6.0), Sense::hover());
            ui.painter()
                .circle_filled(dot_rect.center(), 2.5, theme::cream_muted());
            let running = if snap.client_count == 1 {
                "RUNNING".to_string()
            } else {
                format!("RUNNING ×{}", snap.client_count)
            };
            ui.label(
                egui::RichText::new(running)
                    .font(theme::subtitle_font())
                    .color(theme::cream_muted()),
            );
        });
    }
}

#[must_use]
pub fn connection_label(state: ServerState) -> (&'static str, egui::Color32) {
    use ServerState::*;
    match state {
        Ready => ("CONNECTED", theme::success()),
        Degraded => ("DEGRADED", theme::state_color(Degraded)),
        Failed => ("FAILED", theme::destructive()),
        Stopped => ("STOPPED", theme::destructive()),
        Building => ("BUILDING", theme::state_color(Building)),
        Starting => ("STARTING", theme::state_color(Starting)),
        Verifying => ("VERIFYING", theme::state_color(Verifying)),
        Stopping => ("STOPPING", theme::state_color(Stopping)),
    }
}

fn split_identity(identity: &str) -> (String, String, String) {
    let version = identity
        .split(" - ")
        .next()
        .unwrap_or(identity)
        .trim()
        .to_owned();
    let branch_commit = identity.rsplit(" - ").next().unwrap_or("").trim();
    let (branch, commit) = match branch_commit.split_once(" @ ") {
        Some((branch, commit)) => (branch.trim().to_owned(), commit.trim().to_owned()),
        None => (branch_commit.to_owned(), String::new()),
    };
    (version, branch, commit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_identity_reads_version_branch_and_commit() {
        let (version, branch, commit) =
            split_identity("v13.1.9 - Phase 13 - ui/dev-hub-splash-theme @ 561e1be9*");
        assert_eq!(version, "v13.1.9");
        assert_eq!(branch, "ui/dev-hub-splash-theme");
        assert_eq!(commit, "561e1be9*");
    }
}

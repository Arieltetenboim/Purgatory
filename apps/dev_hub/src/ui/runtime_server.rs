use eframe::egui;
use purgatory_dev_runtime::{HubCommand, HubSnapshot, ProcessOrigin, ServerState, WorldTopology};

use crate::theme;
use crate::ui::layout::{
    self, btn_destructive, btn_ghost, btn_primary, fill_button, hub_card, metric_flow,
    status_badge, table_row,
};
use crate::ui::server_commands::ServerCommandsState;
use crate::ui::{log_console, status};

pub fn show(
    ui: &mut egui::Ui,
    snap: &HubSnapshot,
    server_commands: &mut ServerCommandsState,
) -> Option<HubCommand> {
    let mut cmd = None;
    layout::page_header(
        ui,
        "Runtime / Server",
        "Dedicated server control. Closing the Hub must not stop a Ready server.",
    );

    if let Some(command) = server_configuration(ui, snap) {
        cmd = Some(command);
    }
    if snap.world_topology == WorldTopology::Multi {
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = world_services(ui, snap) {
            cmd = Some(command);
        }
    }

    let _ = hub_card(ui, "▣", "Server", |ui| {
        table_row(ui, 8.0, &[1.0, 0.42], |row| {
            row.cell(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    status_badge(
                        ui,
                        &snap.server_state.as_str().to_ascii_uppercase(),
                        theme::state_color(snap.server_state),
                    );
                    if snap.server_state == ServerState::Stopped {
                        ui.label(
                            egui::RichText::new("not running")
                                .font(theme::subtitle_font())
                                .color(theme::muted()),
                        );
                    } else if snap.server_state == ServerState::Failed {
                        ui.label(
                            egui::RichText::new("failed")
                                .font(theme::subtitle_font())
                                .color(theme::destructive()),
                        );
                    }
                });
            });
            row.cell(|ui| server_actions(ui, snap, &mut cmd));
        });

        ui.add_space(4.0);

        let pid = snap
            .pid
            .map(|p| p.to_string())
            .unwrap_or_else(|| "—".into());
        let origin = snap
            .process_origin
            .map(ProcessOrigin::as_str)
            .unwrap_or("—");
        let alive = if snap.process_alive { "yes" } else { "no" };
        let job = status::job_label(snap.job);
        let build = if snap.build_line.is_empty() {
            "—"
        } else {
            snap.build_line.as_str()
        };

        metric_flow(
            ui,
            &[
                ("Endpoint", snap.endpoint.as_str(), true),
                ("PID", pid.as_str(), true),
                ("Origin", origin, false),
                ("Job", job.as_str(), false),
                ("Health", snap.health.as_ui(), false),
                ("Probe", snap.connection.as_ui(), false),
                ("Listener", snap.listener.as_ui(), false),
                ("Alive", alive, false),
                ("Profile", snap.build_profile.as_str(), false),
                ("Build", build, true),
            ],
        );

        if let Some(fail) = &snap.last_failure {
            ui.add_space(2.0);
            ui.colored_label(
                theme::state_color(ServerState::Failed),
                egui::RichText::new(fail).font(theme::subtitle_font()),
            );
        } else if matches!(
            snap.server_state,
            ServerState::Verifying | ServerState::Starting
        ) && !snap.connection_reason.is_empty()
        {
            ui.add_space(2.0);
            ui.colored_label(
                theme::muted(),
                egui::RichText::new(format!("Probe: {}", snap.connection_reason))
                    .font(theme::subtitle_font()),
            );
        }
        if snap.phase78_gate_active {
            ui.add_space(2.0);
            ui.colored_label(
                theme::muted(),
                egui::RichText::new(
                    "Phase 7.8 gate active — Hub will not adopt/probe ladder servers",
                )
                .font(theme::subtitle_font()),
            );
        }
        if !snap.cargo_found {
            ui.add_space(2.0);
            ui.colored_label(
                theme::state_color(ServerState::Degraded),
                egui::RichText::new("cargo not on PATH").font(theme::subtitle_font()),
            );
        }
    });

    ui.add_space(theme::CARD_GAP);
    server_commands.show(ui, snap);

    let _ = hub_card(ui, "≡", "Server Log", |ui| {
        if log_console::show(
            ui,
            "server_log_console",
            &snap.server_log_lines,
            "SERVER",
            "(empty — start the server or wait for output)",
        ) {
            cmd = Some(HubCommand::ClearServerLog);
        }
    });

    cmd
}

fn server_actions(ui: &mut egui::Ui, snap: &HubSnapshot, cmd: &mut Option<HubCommand>) {
    match snap.server_state {
        ServerState::Stopped | ServerState::Failed => {
            let response = fill_button(ui, snap.can_start, btn_primary("Start"));
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(
                    "Build and start the dedicated server, then verify readiness before marking it Ready.",
                )
                .clicked()
            {
                *cmd = Some(HubCommand::Start);
            }
        }
        ServerState::Ready | ServerState::Degraded => {
            table_row(ui, 6.0, &[1.0, 1.0], |row| {
                row.cell(|ui| {
                    let response = fill_button(ui, snap.can_restart, btn_ghost("Restart"));
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(
                            "Stop the current server and start it again through the normal readiness checks.",
                        )
                        .clicked()
                    {
                        *cmd = Some(HubCommand::Restart);
                    }
                });
                row.cell(|ui| {
                    let response = fill_button(ui, snap.can_stop, btn_destructive("Stop"));
                    if response
                        .on_hover_cursor(egui::CursorIcon::PointingHand)
                        .on_hover_text(
                            "Stop the dedicated server. Detached clients are not stopped.",
                        )
                        .clicked()
                    {
                        *cmd = Some(HubCommand::Stop);
                    }
                });
            });
        }
        _ => {
            let response = fill_button(ui, snap.can_stop, btn_ghost("Stop"));
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text("Cancel the current server lifecycle operation and stop the server.")
                .clicked()
            {
                *cmd = Some(HubCommand::Stop);
            }
        }
    }
}

fn server_configuration(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let _ = hub_card(ui, "⚙", "Server Configuration", |ui| {
        ui.add_enabled_ui(!snap.world_config_locked, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                for topology in [WorldTopology::Single, WorldTopology::Multi] {
                    if ui
                        .selectable_label(snap.world_topology == topology, topology.as_str())
                        .clicked()
                        && snap.world_topology != topology
                    {
                        cmd = Some(HubCommand::SetWorldLaunch {
                            topology,
                            channels: snap.world_channels,
                            capacity: snap.world_capacity,
                        });
                    }
                }
            });
            if snap.world_topology == WorldTopology::Multi {
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label("Channels");
                    let mut channels = snap.world_channels;
                    if ui
                        .add(egui::DragValue::new(&mut channels).range(2..=9))
                        .changed()
                    {
                        cmd = Some(HubCommand::SetWorldLaunch {
                            topology: WorldTopology::Multi,
                            channels,
                            capacity: snap.world_capacity,
                        });
                    }
                    ui.label("Player capacity");
                    let mut capacity = snap.world_capacity;
                    if ui
                        .add(egui::DragValue::new(&mut capacity).range(1..=512))
                        .changed()
                    {
                        cmd = Some(HubCommand::SetWorldLaunch {
                            topology: WorldTopology::Multi,
                            channels: snap.world_channels,
                            capacity,
                        });
                    }
                });
                ui.colored_label(
                    theme::muted(),
                    "Starts the World Director and one server process per channel. Single Server stays the default.",
                );
            }
        });
    });
    cmd
}

fn world_services(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let _ = hub_card(ui, "☰", "World Services", |ui| {
        egui::Grid::new("world_services")
            .num_columns(5)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                for title in ["Service", "State", "Endpoint", "Population", ""] {
                    ui.label(egui::RichText::new(title).strong());
                }
                ui.end_row();
                for svc in &snap.world_services {
                    ui.label(&svc.label);
                    ui.label(svc.state.as_str());
                    ui.label(&svc.endpoint);
                    ui.label(match svc.population {
                        Some((players, capacity)) => format!("{players} / {capacity}"),
                        None => "—".to_string(),
                    });
                    ui.horizontal(|ui| {
                        if svc.can_restart && ui.small_button("Restart").clicked() {
                            cmd = Some(HubCommand::RestartWorldService { key: svc.key });
                        }
                        if !svc.detail.is_empty() && ui.small_button("Clear").clicked() {
                            cmd = Some(HubCommand::ClearWorldServiceDiagnostic { key: svc.key });
                        }
                    });
                    ui.end_row();
                    if !svc.detail.is_empty() {
                        ui.label(
                            egui::RichText::new(&svc.detail)
                                .small()
                                .color(theme::muted()),
                        );
                        ui.label("");
                        ui.label("");
                        ui.label("");
                        ui.label("");
                        ui.end_row();
                    }
                }
            });
        ui.colored_label(
            theme::muted(),
            "Ready requires Director registration and a health probe. A running process alone is not Ready.",
        );
    });
    cmd
}

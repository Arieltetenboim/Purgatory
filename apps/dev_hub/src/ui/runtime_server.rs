use eframe::egui;
use purgatory_dev_runtime::{
    HubCommand, HubSnapshot, ProcessOrigin, ServerState, WorldServiceKey, WorldTopology,
};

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

    if snap.world_topology == WorldTopology::Multi {
        if let Some(command) = world_overview(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = server_configuration(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = infrastructure_services(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = lobby_service(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = channel_management(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = multi_diagnostics(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        server_commands.show_for_world(ui, snap);
    } else {
        if let Some(command) = server_configuration(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        ui.colored_label(
            theme::muted(),
            "Single Server keeps the channel-hosted frontend. The Lobby uses the same frontend contract and is supervised with Multi-Channel World.",
        );
        ui.add_space(theme::CARD_GAP);
        if let Some(command) = single_server_card(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(theme::CARD_GAP);
        server_commands.show(ui, snap);
    }

    ui.add_space(theme::CARD_GAP);
    let _ = hub_card(ui, "≡", "Server Log", |ui| {
        if let Some(command) = server_log_toolbar(ui, snap) {
            cmd = Some(command);
        }
        ui.add_space(5.0);
        if log_console::show(
            ui,
            "server_log_console",
            &snap.server_log_lines,
            "SERVER",
            if snap.world_topology == WorldTopology::Multi {
                "(empty — start the Multi-Channel World or wait for service output)"
            } else {
                "(empty — start the server or wait for output)"
            },
        ) {
            cmd = Some(HubCommand::ClearServerLog);
        }
    });

    cmd
}

fn server_log_toolbar(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(egui::RichText::new("Source").color(theme::muted()));
        for (source, label) in &snap.server_log_sources {
            let selected = snap.server_log_selected == *source;
            if ui.selectable_label(selected, label.as_str()).clicked() && !selected {
                cmd = Some(HubCommand::SetServerLogSource { source: *source });
            }
        }
        if ui.add(btn_ghost("Open Log")).clicked() {
            cmd = Some(HubCommand::OpenServerLog);
        }
    });
    cmd
}

fn world_overview(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let channels: Vec<_> = snap
        .world_services
        .iter()
        .filter(|svc| matches!(svc.key, WorldServiceKey::Channel(_)))
        .collect();
    let ready = channels
        .iter()
        .filter(|svc| svc.state == ServerState::Ready)
        .count();
    let configured = snap.world_channels as usize;
    let online: Option<u32> = {
        let mut total = 0u32;
        let mut any = false;
        for svc in &channels {
            if let Some((players, _)) = svc.population {
                total = total.saturating_add(players);
                any = true;
            }
        }
        any.then_some(total)
    };
    let capacity_total = snap.world_capacity.saturating_mul(snap.world_channels);

    let _ = hub_card(ui, "▣", "World Overview", |ui| {
        table_row(ui, 10.0, &[1.15, 0.85], |row| {
            row.cell(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    status_badge(
                        ui,
                        &snap.server_state.as_str().to_ascii_uppercase(),
                        theme::state_color(snap.server_state),
                    );
                    ui.label(
                        egui::RichText::new("Multi-Channel World")
                            .font(theme::subtitle_font())
                            .color(theme::muted()),
                    );
                });
                ui.add_space(6.0);
                metric_flow(
                    ui,
                    &[
                        ("Channels ready", &format!("{ready} / {configured}"), false),
                        (
                            "Online players",
                            &online.map(|n| n.to_string()).unwrap_or_else(|| "—".into()),
                            false,
                        ),
                        ("Configured capacity", &capacity_total.to_string(), false),
                        ("Profile", snap.build_profile.as_str(), false),
                    ],
                );
                if let Some(fail) = &snap.last_failure {
                    ui.add_space(4.0);
                    ui.colored_label(
                        theme::state_color(ServerState::Failed),
                        egui::RichText::new(fail).font(theme::subtitle_font()),
                    );
                }
            });
            row.cell(|ui| world_actions(ui, snap, &mut cmd));
        });
    });
    cmd
}

fn world_actions(ui: &mut egui::Ui, snap: &HubSnapshot, cmd: &mut Option<HubCommand>) {
    match snap.server_state {
        ServerState::Stopped | ServerState::Failed => {
            let response = fill_button(ui, snap.can_start, btn_primary("Start World"));
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(
                    "Build once, then start the Director and configured channel servers.",
                )
                .clicked()
            {
                *cmd = Some(HubCommand::Start);
            }
        }
        ServerState::Ready | ServerState::Degraded => {
            // Bound each action to its own column so Stop World cannot clip.
            table_row(ui, 6.0, &[1.0, 1.0], |row| {
                row.cell(|ui| {
                    if fill_button(ui, snap.can_restart, btn_ghost("Restart World"))
                        .on_hover_text("Stop the world gracefully, then start it again.")
                        .clicked()
                    {
                        *cmd = Some(HubCommand::Restart);
                    }
                });
                row.cell(|ui| {
                    if fill_button(ui, snap.can_stop, btn_destructive("Stop World"))
                        .on_hover_text(
                            "Graceful world shutdown. Ready channels are not force-killed.",
                        )
                        .clicked()
                    {
                        *cmd = Some(HubCommand::Stop);
                    }
                });
            });
        }
        _ => {
            if fill_button(ui, snap.can_stop, btn_ghost("Stop World"))
                .on_hover_text("Cancel the current world lifecycle operation.")
                .clicked()
            {
                *cmd = Some(HubCommand::Stop);
            }
        }
    }
}

fn single_server_card(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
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
        let locked = snap.world_config_locked;
        if locked {
            ui.collapsing(
                egui::RichText::new("Configuration (locked while running)")
                    .font(theme::subtitle_font())
                    .color(theme::muted()),
                |ui| configuration_body(ui, snap, &mut cmd, false),
            );
        } else {
            configuration_body(ui, snap, &mut cmd, true);
        }
    });
    cmd
}

fn configuration_body(
    ui: &mut egui::Ui,
    snap: &HubSnapshot,
    cmd: &mut Option<HubCommand>,
    editable: bool,
) {
    ui.add_enabled_ui(editable, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            for topology in [WorldTopology::Single, WorldTopology::Multi] {
                if ui
                    .selectable_label(snap.world_topology == topology, topology.as_str())
                    .clicked()
                    && snap.world_topology != topology
                {
                    *cmd = Some(HubCommand::SetWorldLaunch {
                        topology,
                        channels: snap.world_channels,
                        capacity: snap.world_capacity,
                    });
                }
            }
            ui.separator();
            ui.label(
                egui::RichText::new(format!("Profile {}", snap.build_profile))
                    .font(theme::subtitle_font())
                    .color(theme::muted()),
            );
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
                    *cmd = Some(HubCommand::SetWorldLaunch {
                        topology: WorldTopology::Multi,
                        channels,
                        capacity: snap.world_capacity,
                    });
                }
                ui.label("Capacity / channel");
                let mut capacity = snap.world_capacity;
                if ui
                    .add(egui::DragValue::new(&mut capacity).range(1..=512))
                    .changed()
                {
                    *cmd = Some(HubCommand::SetWorldLaunch {
                        topology: WorldTopology::Multi,
                        channels: snap.world_channels,
                        capacity,
                    });
                }
            });
        }
    });
    if !editable {
        ui.colored_label(
            theme::body(),
            egui::RichText::new(format!(
                "{} · {} channels · capacity {} · {}",
                snap.world_topology.as_str(),
                snap.world_channels,
                snap.world_capacity,
                snap.build_profile
            ))
            .font(theme::subtitle_font()),
        );
    }
}

fn infrastructure_services(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let infra: Vec<_> = snap
        .world_services
        .iter()
        .filter(|svc| matches!(svc.key, WorldServiceKey::Director | WorldServiceKey::Auth))
        .collect();
    if infra.is_empty() {
        return None;
    }
    let _ = hub_card(ui, "◈", "Infrastructure", |ui| {
        service_table(ui, "infra_services", &infra, &mut cmd, false);
    });
    cmd
}

fn lobby_service(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let lobby = snap
        .world_services
        .iter()
        .find(|svc| svc.key == WorldServiceKey::Lobby)?;
    let mut cmd = None;
    let sessions = lobby
        .session_count
        .map(|count| count.to_string())
        .unwrap_or_else(|| "—".into());
    let _ = hub_card(ui, "⌂", "Lobby", |ui| {
        ui.colored_label(
            theme::muted(),
            "Pre-gameplay sessions. This count is not channel population.",
        );
        ui.add_space(4.0);
        metric_flow(
            ui,
            &[
                ("Status", lobby.state.as_str(), false),
                ("Endpoint", lobby.endpoint.as_str(), true),
                ("Sessions", sessions.as_str(), false),
                ("Health", lobby.state.as_str(), false),
            ],
        );
        ui.add_space(6.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            if lobby.can_restart && ui.small_button("Restart").clicked() {
                cmd = Some(HubCommand::RestartWorldService { key: lobby.key });
            }
            if lobby.can_stop && ui.small_button("Stop").clicked() {
                cmd = Some(HubCommand::StopWorldService { key: lobby.key });
            }
        });
        if !lobby.detail.is_empty() {
            ui.colored_label(theme::muted(), egui::RichText::new(&lobby.detail).small());
        }
        ui.colored_label(
            theme::muted(),
            egui::RichText::new("Log: lobby.log").small(),
        );
    });
    cmd
}

fn channel_management(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let channels: Vec<_> = snap
        .world_services
        .iter()
        .filter(|svc| matches!(svc.key, WorldServiceKey::Channel(_)))
        .collect();
    let _ = hub_card(ui, "☰", "Channel Management", |ui| {
        service_table(ui, "channel_services", &channels, &mut cmd, true);
        ui.add_space(4.0);
        ui.colored_label(
            theme::muted(),
            "Ready means registration and health probe. Full capacity is still Ready for the Hub; the player Channel window treats it as Full.",
        );
    });
    cmd
}

fn service_table(
    ui: &mut egui::Ui,
    id: &str,
    services: &[&purgatory_dev_runtime::WorldServiceView],
    cmd: &mut Option<HubCommand>,
    show_population: bool,
) {
    let weights: &[f32] = if show_population {
        &[1.2, 0.75, 0.95, 0.7, 0.85, 0.9]
    } else {
        &[1.2, 0.75, 0.95, 0.55, 0.9]
    };
    egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(if show_population { 280.0 } else { 140.0 })
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            table_row(ui, 8.0, weights, |row| {
                row.cell(|ui| header_cell(ui, "Service"));
                row.cell(|ui| header_cell(ui, "Status"));
                row.cell(|ui| header_cell(ui, "Endpoint"));
                if show_population {
                    row.cell(|ui| header_cell(ui, "Population"));
                    row.cell(|ui| header_cell(ui, "Utilization"));
                } else {
                    row.cell(|ui| header_cell(ui, "PID"));
                }
                row.cell(|ui| header_cell(ui, "Actions"));
            });
            ui.add_space(4.0);
            for svc in services {
                table_row(ui, 8.0, weights, |row| {
                    row.cell(|ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&svc.label)
                                    .strong()
                                    .extra_letter_spacing(0.2),
                            )
                            .truncate(),
                        );
                    });
                    row.cell(|ui| {
                        status_badge(ui, svc.state.as_str(), theme::state_color(svc.state));
                    });
                    row.cell(|ui| {
                        ui.add(
                            egui::Label::new(egui::RichText::new(&svc.endpoint).monospace())
                                .truncate(),
                        );
                    });
                    if show_population {
                        match svc.population {
                            Some((players, capacity)) => {
                                row.cell(|ui| {
                                    ui.add(
                                        egui::Label::new(format!("{players} / {capacity}"))
                                            .truncate(),
                                    );
                                });
                                row.cell(|ui| utilization_bar(ui, players, capacity));
                            }
                            None => {
                                row.cell(|ui| {
                                    ui.label("—");
                                });
                                row.cell(|ui| {
                                    ui.label(egui::RichText::new("unknown").color(theme::muted()));
                                });
                            }
                        }
                    } else {
                        row.cell(|ui| {
                            ui.label(
                                svc.pid
                                    .map(|pid| pid.to_string())
                                    .unwrap_or_else(|| "—".into()),
                            );
                        });
                    }
                    row.cell(|ui| {
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            if svc.can_restart && ui.small_button("Restart").clicked() {
                                *cmd = Some(HubCommand::RestartWorldService { key: svc.key });
                            }
                            if !svc.detail.is_empty() && ui.small_button("Clear").clicked() {
                                *cmd =
                                    Some(HubCommand::ClearWorldServiceDiagnostic { key: svc.key });
                            }
                            if let Some(pid) = svc.pid {
                                ui.label(
                                    egui::RichText::new(format!("pid {pid}"))
                                        .small()
                                        .color(theme::muted()),
                                );
                            }
                        });
                    });
                });
                if !svc.detail.is_empty() {
                    ui.colored_label(theme::muted(), egui::RichText::new(&svc.detail).small());
                    ui.add_space(2.0);
                }
            }
        });
}

fn header_cell(ui: &mut egui::Ui, title: &str) {
    ui.add(egui::Label::new(egui::RichText::new(title).strong().color(theme::muted())).truncate());
}

fn utilization_bar(ui: &mut egui::Ui, players: u32, capacity: u32) {
    let fraction = if capacity == 0 {
        0.0
    } else {
        (players as f32 / capacity as f32).clamp(0.0, 1.0)
    };
    let color = if fraction >= 1.0 {
        theme::destructive()
    } else if fraction >= 0.5 {
        theme::warning()
    } else {
        theme::success()
    };
    let desired = egui::vec2(ui.available_width().max(24.0), 10.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    ui.painter()
        .rect_filled(rect, 2.0, theme::panel().gamma_multiply(0.85));
    let mut fill = rect;
    fill.set_width(rect.width() * fraction);
    ui.painter().rect_filled(fill, 2.0, color);
}

fn multi_diagnostics(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let _ = hub_card(ui, "…", "Diagnostics", |ui| {
        ui.colored_label(
            theme::muted(),
            "World status comes from Director registration and per-channel health. Single-server Alive/Listener probes do not apply to Multi-Channel mode.",
        );
        ui.add_space(4.0);
        let job = status::job_label(snap.job);
        let build = if snap.build_line.is_empty() {
            "—"
        } else {
            snap.build_line.as_str()
        };
        metric_flow(
            ui,
            &[
                ("Job", job.as_str(), false),
                ("Profile", snap.build_profile.as_str(), false),
                ("Build", build, true),
                (
                    "Cargo",
                    if snap.cargo_found { "found" } else { "missing" },
                    false,
                ),
            ],
        );
        if !snap.cargo_found {
            ui.colored_label(
                theme::state_color(ServerState::Degraded),
                egui::RichText::new("cargo not on PATH").font(theme::subtitle_font()),
            );
        }
        let _ = &mut cmd;
    });
    cmd
}

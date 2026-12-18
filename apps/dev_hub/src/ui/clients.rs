use eframe::egui;
use purgatory_dev_runtime::{HubCommand, HubSnapshot, ServerState, WorldTopology};

use crate::theme;
use crate::ui::layout::{
    self, btn_destructive, btn_ghost, btn_primary, hub_card, metric_flow, status_badge, table_row,
};
use crate::ui::log_console;

pub fn show(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    layout::page_header(
        ui,
        "Runtime / Clients",
        "Local multiplayer testing. A running process is not proof of an admitted character.",
    );

    if let Some(command) = clients_overview(ui, snap) {
        cmd = Some(command);
    }
    ui.add_space(theme::CARD_GAP);
    if let Some(command) = launch_controls(ui, snap) {
        cmd = Some(command);
    }
    ui.add_space(theme::CARD_GAP);
    if let Some(command) = active_clients(ui, snap) {
        cmd = Some(command);
    }
    ui.add_space(theme::CARD_GAP);

    let _ = hub_card(ui, "≡", "Client Log", |ui| {
        ui.colored_label(
            theme::muted(),
            "Combined client.log. Lines are not attributed per client unless the process stamps them.",
        );
        ui.add_space(4.0);
        if log_console::show(
            ui,
            "client_log_console",
            &snap.client_log_lines,
            "CLIENT",
            "(empty — launch a client or wait for output)",
        ) {
            cmd = Some(HubCommand::ClearClientLog);
        }
    });
    cmd
}

fn clients_overview(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let queue_label = if snap.pending_clients > 0 {
        if snap.server_state == ServerState::Ready {
            format!("{} spawning", snap.pending_clients)
        } else {
            format!(
                "{} waiting ({})",
                snap.pending_clients,
                snap.server_state.as_str()
            )
        }
    } else {
        "0".into()
    };
    let world = match snap.world_topology {
        WorldTopology::Multi => format!("Multi · {}", snap.server_state.as_str()),
        WorldTopology::Single => format!("Single · {}", snap.server_state.as_str()),
    };
    let _ = hub_card(ui, "C", "Clients Overview", |ui| {
        metric_flow(
            ui,
            &[
                ("Local processes", &snap.client_count.to_string(), false),
                ("Queued launches", &queue_label, false),
                ("World", &world, false),
            ],
        );
        ui.add_space(4.0);
        if snap.multiplayer_test_mode {
            ui.colored_label(
                theme::warning(),
                "Multiplayer Test Mode — four local clients, each with its own account. Server exclusivity is unchanged.",
            );
        } else {
            ui.colored_label(
                theme::muted(),
                "Ordinary launch: one game client on this machine.",
            );
        }
        ui.colored_label(
            theme::muted(),
            "Channel and character columns appear only when the Hub has reliable membership data. Process existence alone does not mean gameplay admission.",
        );
    });
    None
}

fn launch_controls(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let _ = hub_card(ui, "▶", "Launch Controls", |ui| {
        // Compact fixed-width actions — do not let fill_button stretch full row.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if compact_action(ui, snap.can_request_clients, btn_primary("+1"), 56.0)
                .on_hover_text("Queue one native game client (F6).")
                .clicked()
            {
                cmd = Some(HubCommand::RequestClients { count: 1 });
            }
            if compact_action(ui, snap.can_request_clients, btn_ghost("+2"), 56.0)
                .on_hover_text("Queue two staggered clients.")
                .clicked()
            {
                cmd = Some(HubCommand::RequestClients { count: 2 });
            }
            if compact_action(ui, snap.can_request_clients, btn_ghost("+3"), 56.0)
                .on_hover_text("Queue three staggered clients.")
                .clicked()
            {
                cmd = Some(HubCommand::RequestClients { count: 3 });
            }
            ui.separator();
            if compact_action(ui, snap.can_request_clients, btn_ghost("Lobby"), 72.0)
                .on_hover_text(
                    "Launch the Lobby character screen. It shows roster equipment and stops before Enter World. Ordinary +1 remains the playable channel login.",
                )
                .clicked()
            {
                cmd = Some(HubCommand::RequestLobbyFrontend);
            }
            let test_label = if snap.multiplayer_test_mode {
                "Test Mode On"
            } else {
                "Test Mode"
            };
            if compact_action(ui, true, btn_ghost(test_label), 120.0)
                .on_hover_text(
                    "Development-only. Allows four Hub client slots. Shipping builds ignore this. Each client still needs a distinct account.",
                )
                .clicked()
            {
                cmd = Some(HubCommand::SetMultiplayerTest {
                    enabled: !snap.multiplayer_test_mode,
                });
            }
            if compact_action(ui, snap.can_stop_clients, btn_destructive("Stop All"), 96.0)
                .on_hover_text("Stop all tracked clients and clear the launch queue.")
                .clicked()
            {
                cmd = Some(HubCommand::StopClients);
            }
        });
        ui.add_space(4.0);
        ui.colored_label(
            theme::muted(),
            "Initial channel selection before login depends on authoritative admission (S2). This page does not invent a target channel.",
        );
    });
    cmd
}

fn compact_action(
    ui: &mut egui::Ui,
    enabled: bool,
    button: egui::Button<'_>,
    width: f32,
) -> egui::Response {
    let height = theme::BTN_MIN_H.max(30.0);
    ui.add_enabled(enabled, button.min_size(egui::vec2(width, height)))
}

fn active_clients(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let _ = hub_card(ui, "☰", "Active Clients", |ui| {
        if snap.clients.is_empty() {
            ui.colored_label(theme::muted(), "No tracked local client processes.");
            return;
        }
        let weights = &[1.0, 0.55, 0.7, 0.7, 0.7];
        egui::ScrollArea::vertical()
            .id_salt("active_clients")
            .max_height(260.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                table_row(ui, 8.0, weights, |row| {
                    row.cell(|ui| header(ui, "Client"));
                    row.cell(|ui| header(ui, "PID"));
                    row.cell(|ui| header(ui, "State"));
                    row.cell(|ui| header(ui, "Origin"));
                    row.cell(|ui| header(ui, "Actions"));
                });
                ui.add_space(4.0);
                for client in &snap.clients {
                    table_row(ui, 8.0, weights, |row| {
                        row.cell(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("Client {}", client.index))
                                        .strong(),
                                )
                                .truncate(),
                            );
                        });
                        row.cell(|ui| {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(client.pid.to_string()).monospace(),
                                )
                                .truncate(),
                            );
                        });
                        row.cell(|ui| {
                            let color = if client.state == "Running" {
                                theme::success()
                            } else if client.state == "Failed" {
                                theme::warning()
                            } else {
                                theme::muted()
                            };
                            status_badge(ui, &client.state, color);
                        });
                        row.cell(|ui| {
                            ui.add(egui::Label::new(client.origin.as_str()).truncate());
                        });
                        row.cell(|ui| {
                            if ui
                                .small_button("Stop")
                                .on_hover_text("Stop only this tracked client.")
                                .clicked()
                            {
                                cmd = Some(HubCommand::StopClient { pid: client.pid });
                            }
                        });
                    });
                    table_row(ui, 8.0, &[1.0], |row| {
                        row.cell(|ui| {
                            ellipsized_path(ui, &client.exe_path);
                        });
                    });
                    ui.add_space(4.0);
                }
            });
    });
    cmd
}

fn header(ui: &mut egui::Ui, title: &str) {
    ui.add(egui::Label::new(egui::RichText::new(title).strong().color(theme::muted())).truncate());
}

fn ellipsized_path(ui: &mut egui::Ui, path: &str) {
    let response = ui
        .add(
            egui::Label::new(
                egui::RichText::new(path)
                    .small()
                    .color(theme::muted())
                    .monospace(),
            )
            .truncate()
            .sense(egui::Sense::click()),
        )
        .on_hover_text(path);
    if response.clicked() {
        ui.ctx().copy_text(path.to_string());
    }
    if response.secondary_clicked() {
        ui.ctx().copy_text(path.to_string());
    }
}

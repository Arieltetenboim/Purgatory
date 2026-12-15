use eframe::egui;
use purgatory_dev_runtime::{HubCommand, HubSnapshot, ServerState, WorldTopology};

use crate::theme;
use crate::ui::layout::{
    self, btn_destructive, btn_ghost, btn_primary, fill_button, hub_card, metric_flow, status_badge,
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
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if fill_button(ui, snap.can_request_clients, btn_primary("+1"))
                .on_hover_text("Queue one native game client (F6).")
                .clicked()
            {
                cmd = Some(HubCommand::RequestClients { count: 1 });
            }
            if fill_button(ui, snap.can_request_clients, btn_ghost("+2"))
                .on_hover_text("Queue two staggered clients.")
                .clicked()
            {
                cmd = Some(HubCommand::RequestClients { count: 2 });
            }
            if fill_button(ui, snap.can_request_clients, btn_ghost("+3"))
                .on_hover_text("Queue three staggered clients.")
                .clicked()
            {
                cmd = Some(HubCommand::RequestClients { count: 3 });
            }
            ui.separator();
            if fill_button(ui, snap.can_stop_clients, btn_destructive("Stop All"))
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

fn active_clients(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    let _ = hub_card(ui, "☰", "Active Clients", |ui| {
        if snap.clients.is_empty() {
            ui.colored_label(theme::muted(), "No tracked local client processes.");
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("active_clients")
            .max_height(260.0)
            .show(ui, |ui| {
                egui::Grid::new("active_clients_grid")
                    .num_columns(5)
                    .spacing([10.0, 8.0])
                    .show(ui, |ui| {
                        for title in ["Client", "PID", "Process", "Origin", "Actions"] {
                            ui.label(egui::RichText::new(title).strong().color(theme::muted()));
                        }
                        ui.end_row();
                        for client in &snap.clients {
                            ui.label(
                                egui::RichText::new(format!("Client {}", client.index)).strong(),
                            );
                            ui.label(egui::RichText::new(client.pid.to_string()).monospace());
                            status_badge(ui, "Running", theme::success());
                            ui.label(client.origin.as_str());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .small_button("Stop")
                                        .on_hover_text("Stop only this tracked client.")
                                        .clicked()
                                    {
                                        cmd = Some(HubCommand::StopClient { pid: client.pid });
                                    }
                                },
                            );
                            ui.end_row();
                            ui.label(
                                egui::RichText::new(&client.exe_path)
                                    .small()
                                    .color(theme::muted()),
                            );
                            ui.label("");
                            ui.label("");
                            ui.label("");
                            ui.label("");
                            ui.end_row();
                        }
                    });
            });
    });
    cmd
}

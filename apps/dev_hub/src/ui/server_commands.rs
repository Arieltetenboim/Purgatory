use std::io::{BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use purgatory_common::{
    DevAdminAuth, DevAdminRequest, DevAdminResponse, DevAdminSnapshot, DevAdminToken,
};
use purgatory_dev_runtime::{HubSnapshot, ServerState};

use crate::theme;
use crate::ui::layout::{btn_destructive, btn_ghost, btn_primary, hub_card};

const HISTORY_CAP: usize = 64;
const AUTO_REFRESH_CONNECTED: Duration = Duration::from_secs(2);
const AUTO_REFRESH_UNAVAILABLE: Duration = Duration::from_secs(10);
const IO_TIMEOUT: Duration = Duration::from_secs(2);

struct AdminReply {
    /// Monotonic Hub binding that was current when the request was sent.
    epoch: u64,
    is_snapshot: bool,
    result: Result<DevAdminResponse, String>,
}

pub struct ServerCommandsState {
    snapshot: Option<DevAdminSnapshot>,
    selected_player: Option<u64>,
    selected_npc: Option<u64>,
    selected_monster: Option<u64>,
    selected_item: Option<u64>,
    item_quantity: u32,
    narrative_fact_id: String,
    narrative_fact_value: bool,
    channel: u32,
    selected_map: Option<String>,
    selected_portal: Option<String>,
    history: Vec<String>,
    sender: Sender<AdminReply>,
    receiver: Receiver<AdminReply>,
    in_flight: usize,
    last_refresh: Option<Instant>,
    last_transport_error: Option<String>,
    /// Per-channel DEV_ADMIN token of the channel this card is talking to.
    token: Option<DevAdminToken>,
    /// Channel whose admin plane this card uses. Not the move-command destination.
    /// Kept when that channel has no plane.
    admin_channel: u32,
    admin_port: u16,
    /// Process generation of the plane currently bound. Zero means unbound.
    bound_generation: u64,
    /// Channel the current snapshot belongs to. Zero means none.
    bound_channel: u32,
    channel_available: bool,
    /// Increases whenever the selected channel, process, token, or availability
    /// changes. It is not the process generation and it does not restart when
    /// the world is recreated.
    binding_epoch: u64,
}

impl Default for ServerCommandsState {
    fn default() -> Self {
        let (sender, receiver) = mpsc::channel();
        Self {
            snapshot: None,
            selected_player: None,
            selected_npc: None,
            selected_monster: None,
            selected_item: None,
            item_quantity: 1,
            narrative_fact_id: "welcome.workshop.package_delivered".into(),
            narrative_fact_value: true,
            channel: 1,
            selected_map: None,
            selected_portal: None,
            history: Vec::new(),
            sender,
            receiver,
            in_flight: 0,
            last_refresh: None,
            last_transport_error: None,
            token: None,
            admin_channel: 1,
            admin_port: 0,
            bound_generation: 0,
            bound_channel: 0,
            channel_available: false,
            binding_epoch: 0,
        }
    }
}

impl ServerCommandsState {
    pub fn show_for_world(&mut self, ui: &mut egui::Ui, snap: &HubSnapshot) {
        self.show_inner(ui, snap, true);
    }

    fn show_inner(&mut self, ui: &mut egui::Ui, snap: &HubSnapshot, multi_world: bool) {
        self.bind_admin_plane(snap);
        self.poll();
        self.maybe_refresh(snap);

        let _ = hub_card(ui, "CMD", "Server Commands", |ui| {
            ui.horizontal(|ui| {
                let (label, color) = match self.status_label(snap.server_state, snap.process_alive) {
                    "DEV ADMIN CONNECTED" => ("DEV ADMIN CONNECTED", theme::success()),
                    "DEV ADMIN IDLE" => ("DEV ADMIN IDLE", theme::muted()),
                    _ => ("DEV ADMIN UNAVAILABLE", theme::warning()),
                };
                ui.colored_label(color, RichText::new(label).strong());
                if multi_world && label != "DEV ADMIN CONNECTED" {
                    ui.label(
                        RichText::new("World status is above; this card is only the optional DEV admin plane.")
                            .font(theme::subtitle_font())
                            .color(theme::muted()),
                    );
                }
                if ui
                    .add(btn_ghost("Refresh"))
                    .on_hover_text("Refresh active player connections and DEV command catalog.")
                    .clicked()
                {
                    self.send(DevAdminRequest::Snapshot);
                }
            });
            if snap.world_channels > 1 {
                ui.horizontal(|ui| {
                    ui.label("Admin channel");
                    let mut channel = self.admin_channel;
                    let max_channel = snap.world_channels.max(1);
                    ui.add(egui::DragValue::new(&mut channel).range(1..=max_channel));
                    if channel != self.admin_channel {
                        self.admin_channel = channel;
                        self.bind_admin_plane(snap);
                    }
                });
            }
            if !self.channel_available && !matches!(snap.server_state, ServerState::Stopped) {
                ui.colored_label(
                    theme::warning(),
                    format!(
                        "Channel {} DEV admin is unavailable. Commands stay disabled until that channel is started again.",
                        self.admin_channel
                    ),
                );
                return;
            }

            if let Some(error) = &self.last_transport_error {
                ui.colored_label(theme::destructive(), error);
                ui.colored_label(
                    theme::muted(),
                    "Automatic retries are throttled. Rebuild/restart the server if this binary predates DEV admin support.",
                );
            }
            ui.add_space(8.0);

            let ready = matches!(
                snap.server_state,
                ServerState::Ready | ServerState::Degraded
            );
            let Some(snapshot) = self.snapshot.clone() else {
                ui.colored_label(
                    theme::muted(),
                    "Start the world, then Refresh. Commands go to that channel's DEV admin port.",
                );
                return;
            };

            if snapshot.players.is_empty() {
                ui.colored_label(theme::muted(), "No active player connections.");
                return;
            }

            if self.selected_player.is_none_or(|selected| {
                !snapshot.players.iter().any(|p| p.connection_id == selected)
            }) {
                self.selected_player = snapshot.players.first().map(|p| p.connection_id);
            }
            if self
                .selected_npc
                .is_none_or(|selected| !snapshot.npcs.iter().any(|n| n.content_id == selected))
            {
                self.selected_npc = snapshot.npcs.first().map(|n| n.content_id);
            }
            if self.selected_monster.is_none_or(|selected| {
                !snapshot
                    .monsters
                    .iter()
                    .any(|monster| monster.content_id == selected)
            }) {
                self.selected_monster = snapshot.monsters.first().map(|monster| monster.content_id);
            }
            if self.selected_item.is_none_or(|selected| {
                !snapshot
                    .items
                    .iter()
                    .any(|item| item.content_id == selected)
            }) {
                self.selected_item = snapshot.items.first().map(|item| item.content_id);
            }
            if self.selected_map.as_ref().is_none_or(|selected| {
                !snapshot.maps.iter().any(|map| &map.authored_id == selected)
            }) {
                self.selected_map = snapshot.maps.first().map(|map| map.authored_id.clone());
                self.selected_portal = None;
            }
            if let Some(selected_map) = self.selected_map.as_deref()
                && self
                    .selected_portal
                    .as_ref()
                    .is_some_and(|selected_portal| {
                        snapshot
                            .maps
                            .iter()
                            .find(|map| map.authored_id == selected_map)
                            .is_none_or(|map| !map.portals.contains(selected_portal))
                    })
            {
                self.selected_portal = None;
            }

            if !snapshot.facts.is_empty()
                && !snapshot
                    .facts
                    .iter()
                    .any(|fact| fact == &self.narrative_fact_id)
            {
                self.narrative_fact_id = snapshot.facts[0].clone();
            }

            ui.horizontal(|ui| {
                ui.label(RichText::new("Target Player").color(theme::muted()));
                egui::ComboBox::from_id_salt("server_commands_player")
                    .selected_text(
                        self.selected_player
                            .map(|id| format!("Connection {id}"))
                            .unwrap_or_else(|| "Select player".into()),
                    )
                    .show_ui(ui, |ui| {
                        for player in &snapshot.players {
                            ui.selectable_value(
                                &mut self.selected_player,
                                Some(player.connection_id),
                                format!("Connection {}", player.connection_id),
                            );
                        }
                    });
                ui.colored_label(theme::muted(), "All commands remain server-authoritative.");
            });

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label(RichText::new("Spawn NPC").strong());
                egui::ComboBox::from_id_salt("server_commands_npc")
                    .width(300.0)
                    .selected_text(selected_content_label(
                        &snapshot.npcs,
                        self.selected_npc,
                        "Select NPC",
                    ))
                    .show_ui(ui, |ui| {
                        for npc in &snapshot.npcs {
                            ui.selectable_value(
                                &mut self.selected_npc,
                                Some(npc.content_id),
                                format!("{}  ({})", npc.authored_id, npc.content_id),
                            );
                        }
                    });
                let enabled = ready && self.selected_player.is_some() && self.selected_npc.is_some();
                let response = ui.add_enabled(enabled, btn_primary("Spawn near player"));
                if response
                    .on_hover_text(
                        "Spawn the selected authored NPC near the selected player's authoritative position.",
                    )
                    .clicked()
                    && let (Some(connection_id), Some(npc_content_id)) =
                        (self.selected_player, self.selected_npc)
                {
                    self.send(DevAdminRequest::SpawnNpc {
                        connection_id,
                        npc_content_id,
                    });
                }
            });

            ui.add_space(7.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Spawn Monster").strong());
                egui::ComboBox::from_id_salt("server_commands_monster")
                    .width(300.0)
                    .selected_text(selected_content_label(
                        &snapshot.monsters,
                        self.selected_monster,
                        if snapshot.monsters.is_empty() { "No authored monsters" } else { "Select monster" },
                    ))
                    .show_ui(ui, |ui| {
                        for monster in &snapshot.monsters {
                            ui.selectable_value(
                                &mut self.selected_monster,
                                Some(monster.content_id),
                                format!("{}  ({})", monster.authored_id, monster.content_id),
                            );
                        }
                    });
                let enabled = ready && self.selected_player.is_some() && self.selected_monster.is_some();
                if ui
                    .add_enabled(enabled, btn_primary("Spawn near player"))
                    .on_hover_text("Spawn the selected authored Monster near the selected player's authoritative position.")
                    .clicked()
                    && let (Some(connection_id), Some(monster_content_id)) =
                        (self.selected_player, self.selected_monster)
                {
                    self.send(DevAdminRequest::SpawnMonster {
                        connection_id,
                        monster_content_id,
                    });
                }
            });

            ui.add_space(7.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Spawn Item").strong());
                egui::ComboBox::from_id_salt("server_commands_item")
                    .width(300.0)
                    .selected_text(selected_content_label(
                        &snapshot.items,
                        self.selected_item,
                        if snapshot.items.is_empty() {
                            "No authored items"
                        } else {
                            "Select item"
                        },
                    ))
                    .show_ui(ui, |ui| {
                        for item in &snapshot.items {
                            ui.selectable_value(
                                &mut self.selected_item,
                                Some(item.content_id),
                                format!("{}  ({})", item.authored_id, item.content_id),
                            );
                        }
                    });
                ui.label("Qty");
                ui.add(egui::DragValue::new(&mut self.item_quantity).range(1..=999));
                let enabled =
                    ready && self.selected_player.is_some() && self.selected_item.is_some();
                let response = ui.add_enabled(enabled, btn_primary("Spawn near player"));
                if response
                    .on_hover_text(
                        "Spawn an authoritative world-drop near the selected player's server position. Quantity must not exceed the authored stack limit.",
                    )
                    .clicked()
                    && let (Some(connection_id), Some(item_content_id)) =
                        (self.selected_player, self.selected_item)
                {
                    self.send(DevAdminRequest::SpawnItem {
                        connection_id,
                        item_content_id,
                        quantity: self.item_quantity,
                    });
                }
            });
            if snapshot.items.is_empty() {
                ui.colored_label(
                    theme::muted(),
                    "No item catalogue received. Rebuild/restart the server to refresh authored items.",
                );
            }

            ui.add_space(8.0);
            ui.separator();
            ui.add_space(8.0);
            ui.label(RichText::new("Narrative").strong());
            ui.colored_label(
                theme::muted(),
                "Per-player authoritative narrative state. Mutations close an active dialogue before changing its conditions.",
            );
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.label("Fact");
                egui::ComboBox::from_id_salt("server_commands_fact")
                    .width(300.0)
                    .selected_text(if snapshot.facts.is_empty() {
                        "No authored facts".to_string()
                    } else {
                        self.narrative_fact_id.clone()
                    })
                    .show_ui(ui, |ui| {
                        for fact in &snapshot.facts {
                            ui.selectable_value(&mut self.narrative_fact_id, fact.clone(), fact);
                        }
                    });
                ui.checkbox(&mut self.narrative_fact_value, "Value");
                let fact_ready =
                    ready && self.selected_player.is_some() && !snapshot.facts.is_empty();
                if ui
                    .add_enabled(fact_ready, btn_primary("Set Fact"))
                    .on_hover_text("Set the selected authored boolean fact for this player.")
                    .clicked()
                    && let Some(connection_id) = self.selected_player
                {
                    self.send(DevAdminRequest::SetNarrativeFact {
                        connection_id,
                        fact_id: self.narrative_fact_id.clone(),
                        value: self.narrative_fact_value,
                    });
                }
                if ui
                    .add_enabled(fact_ready, btn_ghost("Clear Fact"))
                    .on_hover_text(
                        "Remove the selected fact entry for this player; reads fall back to false.",
                    )
                    .clicked()
                    && let Some(connection_id) = self.selected_player
                {
                    self.send(DevAdminRequest::ClearNarrativeFact {
                        connection_id,
                        fact_id: self.narrative_fact_id.clone(),
                    });
                }
            });
            if snapshot.facts.is_empty() {
                ui.colored_label(
                    theme::muted(),
                    "No fact catalogue received. Rebuild/restart the server to use authored fact selection.",
                );
            }
            ui.add_space(5.0);
            ui.horizontal(|ui| {
                ui.label("NPC Met");
                let npc_ready = ready && self.selected_player.is_some() && self.selected_npc.is_some();
                if ui
                    .add_enabled(npc_ready, btn_ghost("Mark selected NPC met"))
                    .on_hover_text("Mark the selected authored NPC as met for this player.")
                    .clicked()
                    && let (Some(connection_id), Some(npc_content_id)) =
                        (self.selected_player, self.selected_npc)
                    && let Some(npc) = snapshot
                        .npcs
                        .iter()
                        .find(|entry| entry.content_id == npc_content_id)
                {
                    self.send(DevAdminRequest::MarkNpcMet {
                        connection_id,
                        npc_authored_id: npc.authored_id.clone(),
                    });
                }
                if ui
                    .add_enabled(
                        ready && self.selected_player.is_some(),
                        btn_destructive("Reset Narrative"),
                    )
                    .on_hover_text(
                        "Reset only the selected player's transient narrative state, restore Welcome defaults, and close any active dialogue.",
                    )
                    .clicked()
                    && let Some(connection_id) = self.selected_player
                {
                    self.send(DevAdminRequest::ResetNarrative { connection_id });
                }
            });

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Player").strong());
                if ui
                    .add_enabled(ready, btn_ghost("Reset to Spawn"))
                    .on_hover_text(
                        "Reset the selected player through the existing authoritative DEV reset path.",
                    )
                    .clicked()
                    && let Some(connection_id) = self.selected_player
                {
                    self.send(DevAdminRequest::ResetPlayer { connection_id });
                }

                ui.label("Map");
                let previous_map = self.selected_map.clone();
                egui::ComboBox::from_id_salt("server_commands_map")
                    .width(220.0)
                    .selected_text(
                        self.selected_map
                            .as_deref()
                            .unwrap_or("No authored maps"),
                    )
                    .show_ui(ui, |ui| {
                        for map in &snapshot.maps {
                            ui.selectable_value(
                                &mut self.selected_map,
                                Some(map.authored_id.clone()),
                                &map.authored_id,
                            );
                        }
                    });
                if self.selected_map != previous_map {
                    self.selected_portal = None;
                }

                let selected_map_entry = self
                    .selected_map
                    .as_deref()
                    .and_then(|selected| {
                        snapshot.maps.iter().find(|map| map.authored_id == selected)
                    });
                egui::ComboBox::from_id_salt("server_commands_map_arrival")
                    .width(220.0)
                    .selected_text(
                        self.selected_portal
                            .as_deref()
                            .map(|portal| format!("Portal · {portal}"))
                            .unwrap_or_else(|| "Default Spawn".into()),
                    )
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut self.selected_portal, None, "Default Spawn");
                        if let Some(map) = selected_map_entry {
                            for portal in &map.portals {
                                ui.selectable_value(
                                    &mut self.selected_portal,
                                    Some(portal.clone()),
                                    format!("Portal · {portal}"),
                                );
                            }
                        }
                    });
                if ui
                    .add_enabled(
                        ready && self.selected_player.is_some() && self.selected_map.is_some(),
                        btn_primary("Transition"),
                    )
                    .on_hover_text(
                        "Server-authoritative map transition. Preserves channel/instance and uses normal map/replication/input transition barriers.",
                    )
                    .clicked()
                    && let (Some(connection_id), Some(map_authored)) =
                        (self.selected_player, self.selected_map.clone())
                {
                    self.send(DevAdminRequest::TransitionPlayer {
                        connection_id,
                        map_authored,
                        portal_id: self.selected_portal.clone(),
                    });
                }

                ui.label("Channel");
                ui.add(egui::DragValue::new(&mut self.channel).range(1..=999));
                if ui
                    .add_enabled(ready, btn_ghost("Apply Channel"))
                    .on_hover_text(
                        "Move the selected player to this DEV channel through server authority.",
                    )
                    .clicked()
                    && let Some(connection_id) = self.selected_player
                {
                    self.send(DevAdminRequest::SetChannel {
                        connection_id,
                        channel: self.channel,
                    });
                }
            });
        });

        ui.add_space(theme::CARD_GAP);
        let _ = hub_card(ui, "LOG", "Server Commands Log", |ui| {
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(!self.history.is_empty(), btn_ghost("Copy"))
                    .on_hover_text("Copy the entire Server Commands log.")
                    .clicked()
                {
                    ui.ctx().copy_text(self.history.join("\n"));
                }
            });
            if self.history.is_empty() {
                ui.colored_label(theme::muted(), "No Server Commands issued yet.");
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt("server_commands_history")
                .max_height(150.0)
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    for line in &self.history {
                        let color = if line.starts_with("V ") {
                            theme::success()
                        } else if line.starts_with("X ") {
                            theme::destructive()
                        } else {
                            theme::body()
                        };
                        ui.colored_label(color, RichText::new(line).font(theme::mono_small()));
                    }
                });
        });
    }

    fn status_label(&self, server_state: ServerState, process_alive: bool) -> &'static str {
        let connected = self.snapshot.is_some()
            && self.last_transport_error.is_none()
            && self.channel_available;
        if connected {
            "DEV ADMIN CONNECTED"
        } else if matches!(server_state, ServerState::Stopped) && !process_alive {
            "DEV ADMIN IDLE"
        } else {
            "DEV ADMIN UNAVAILABLE"
        }
    }

    fn commands_enabled(&self) -> bool {
        self.channel_available
            && self.token.is_some()
            && self.admin_port != 0
            && self.bound_generation != 0
            && self.binding_epoch != 0
    }

    fn invalidate_admin_view(&mut self) {
        self.snapshot = None;
        self.last_transport_error = None;
        self.last_refresh = None;
    }

    fn note_binding_change(&mut self) {
        self.binding_epoch = self.binding_epoch.saturating_add(1);
        self.invalidate_admin_view();
    }

    fn bind_admin_plane(&mut self, snap: &HubSnapshot) {
        self.apply_admin_planes(&snap.dev_admin_planes);
    }

    /// Bind only the selected channel. A missing plane leaves the selection in
    /// place and drops the snapshot. It does not adopt another channel.
    fn apply_admin_planes(&mut self, planes: &[purgatory_dev_runtime::DevAdminPlane]) {
        let Some(plane) = planes
            .iter()
            .find(|plane| plane.channel == self.admin_channel)
        else {
            let was_bound = self.channel_available
                || self.bound_generation != 0
                || self.bound_channel != 0
                || self.snapshot.is_some();
            self.channel_available = false;
            self.token = None;
            self.admin_port = 0;
            if was_bound {
                self.note_binding_change();
            }
            self.bound_generation = 0;
            self.bound_channel = 0;
            return;
        };
        let changed = self.bound_channel != plane.channel
            || self.bound_generation != plane.generation
            || self.admin_port != plane.port
            || !self.channel_available
            || self
                .token
                .as_ref()
                .is_none_or(|token| !token.matches(plane.token.as_str()));
        if changed {
            self.note_binding_change();
        }
        self.channel_available = true;
        self.admin_port = plane.port;
        self.bound_channel = plane.channel;
        self.bound_generation = plane.generation;
        self.token = Some(plane.token.clone());
    }

    fn maybe_refresh(&mut self, _snap: &HubSnapshot) {
        if !self.commands_enabled() {
            return;
        }
        if self.in_flight > 0 {
            return;
        }
        let interval = if self.last_transport_error.is_some() {
            AUTO_REFRESH_UNAVAILABLE
        } else {
            AUTO_REFRESH_CONNECTED
        };
        let due = self
            .last_refresh
            .is_none_or(|last| last.elapsed() >= interval);
        if due {
            self.send(DevAdminRequest::Snapshot);
        }
    }

    fn send(&mut self, request: DevAdminRequest) {
        if !self.commands_enabled() {
            return;
        }
        let is_snapshot = matches!(request, DevAdminRequest::Snapshot);
        let epoch = self.binding_epoch;
        self.in_flight = self.in_flight.saturating_add(1);
        if is_snapshot {
            self.last_refresh = Some(Instant::now());
        }
        let sender = self.sender.clone();
        let token = self.token.clone();
        let port = self.admin_port;
        if std::thread::Builder::new()
            .name("purgatory-dev-admin-client".into())
            .spawn(move || {
                let _ = sender.send(AdminReply {
                    epoch,
                    is_snapshot,
                    result: send_request(&request, token.as_ref(), port),
                });
            })
            .is_err()
        {
            self.in_flight = self.in_flight.saturating_sub(1);
            self.last_transport_error = Some("failed to start DEV admin request worker".into());
        }
    }

    fn poll(&mut self) {
        while let Ok(reply) = self.receiver.try_recv() {
            self.deliver_reply(reply);
        }
    }

    fn deliver_reply(&mut self, reply: AdminReply) {
        self.in_flight = self.in_flight.saturating_sub(1);
        if reply.epoch != self.binding_epoch || self.binding_epoch == 0 || !self.channel_available {
            return;
        }
        match reply.result {
            Ok(DevAdminResponse::Snapshot { snapshot }) => {
                self.snapshot = Some(snapshot);
                self.last_transport_error = None;
            }
            Ok(DevAdminResponse::Command { ok, message }) => {
                self.last_transport_error = None;
                self.push_history(format!("{} {message}", if ok { 'V' } else { 'X' }));
                self.last_refresh = None;
            }
            Err(error) => {
                self.snapshot = None;
                self.last_transport_error = Some(error.clone());
                if !reply.is_snapshot {
                    self.push_history(format!("X {error}"));
                }
            }
        }
    }

    fn push_history(&mut self, line: String) {
        if self.history.len() >= HISTORY_CAP {
            self.history.remove(0);
        }
        self.history.push(line);
    }
}

fn selected_content_label(
    entries: &[purgatory_common::DevAdminContentEntry],
    selected: Option<u64>,
    fallback: &str,
) -> String {
    selected
        .and_then(|id| entries.iter().find(|entry| entry.content_id == id))
        .map(|entry| format!("{}  ({})", entry.authored_id, entry.content_id))
        .unwrap_or_else(|| fallback.into())
}

fn send_request(
    request: &DevAdminRequest,
    token: Option<&DevAdminToken>,
    port: u16,
) -> Result<DevAdminResponse, String> {
    let Some(token) = token else {
        return Err(
            "DEV admin token unknown: start the world from this Hub to use Server Commands".into(),
        );
    };
    if port == 0 {
        return Err(
            "DEV admin port unknown: start the world from this Hub to use Server Commands".into(),
        );
    }
    let addr = ("127.0.0.1", port)
        .to_socket_addrs()
        .map_err(|err| format!("DEV admin address: {err}"))?
        .next()
        .ok_or_else(|| "DEV admin address unavailable".to_owned())?;
    let mut stream = TcpStream::connect_timeout(&addr, IO_TIMEOUT)
        .map_err(|err| format!("DEV admin connect 127.0.0.1:{port}: {err}"))?;
    stream
        .set_read_timeout(Some(IO_TIMEOUT))
        .map_err(|err| format!("DEV admin read timeout: {err}"))?;
    stream
        .set_write_timeout(Some(IO_TIMEOUT))
        .map_err(|err| format!("DEV admin write timeout: {err}"))?;

    // The first line authenticates the connection (ADR-0085).
    let mut body = serde_json::to_vec(&DevAdminAuth {
        token: token.as_str().to_owned(),
    })
    .map_err(|err| format!("encode auth: {err}"))?;
    body.push(b'\n');
    body.extend(serde_json::to_vec(request).map_err(|err| format!("encode command: {err}"))?);
    body.push(b'\n');
    stream
        .write_all(&body)
        .map_err(|err| format!("send command: {err}"))?;

    let mut line = String::new();
    BufReader::new(stream)
        .read_line(&mut line)
        .map_err(|err| format!("read command result: {err}"))?;
    if line.is_empty() {
        return Err("DEV admin closed without a response".into());
    }
    serde_json::from_str(line.trim_end()).map_err(|err| format!("decode command result: {err}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_common::DevAdminPlayer;
    use purgatory_dev_runtime::DevAdminPlane;

    fn token(channel: u32) -> DevAdminToken {
        DevAdminToken::from_configured(&format!("{channel:032}")).unwrap()
    }

    fn plane(channel: u32, generation: u64) -> DevAdminPlane {
        DevAdminPlane {
            channel,
            port: 5000 + channel as u16,
            token: token(channel),
            generation,
        }
    }

    fn plane_with_token(channel: u32, generation: u64, label: &str) -> DevAdminPlane {
        let mut secret = label.to_string();
        while secret.len() < 32 {
            secret.push('x');
        }
        DevAdminPlane {
            channel,
            port: 5000 + channel as u16,
            token: DevAdminToken::from_configured(&secret).unwrap(),
            generation,
        }
    }

    fn players(connection_id: u64) -> DevAdminSnapshot {
        DevAdminSnapshot {
            players: vec![DevAdminPlayer { connection_id }],
            ..DevAdminSnapshot::default()
        }
    }

    fn reply(epoch: u64, connection_id: u64) -> AdminReply {
        AdminReply {
            epoch,
            is_snapshot: true,
            result: Ok(DevAdminResponse::Snapshot {
                snapshot: players(connection_id),
            }),
        }
    }

    #[test]
    fn a_missing_admin_channel_is_not_replaced() {
        let mut state = ServerCommandsState {
            admin_channel: 2,
            ..ServerCommandsState::default()
        };
        state.apply_admin_planes(&[plane(1, 1), plane(2, 3)]);
        state.deliver_reply(reply(state.binding_epoch, 20));
        assert!(state.commands_enabled());
        assert_eq!(
            state.status_label(ServerState::Ready, false),
            "DEV ADMIN CONNECTED"
        );

        state.apply_admin_planes(&[plane(1, 1)]);
        assert_eq!(state.admin_channel, 2);
        assert!(!state.channel_available);
        assert!(state.token.is_none());
        assert_eq!(state.admin_port, 0);
        assert!(state.snapshot.is_none());
        assert!(!state.commands_enabled());
        assert_eq!(
            state.status_label(ServerState::Degraded, false),
            "DEV ADMIN UNAVAILABLE"
        );
        state.deliver_reply(reply(1, 11));
        assert!(state.snapshot.is_none());
        assert_eq!(state.admin_channel, 2);
    }

    #[test]
    fn stale_admin_replies_are_discarded_after_selection_or_generation_changes() {
        let mut state = ServerCommandsState::default();
        state.apply_admin_planes(&[plane(1, 1), plane(2, 1)]);
        let first = state.binding_epoch;
        state.deliver_reply(reply(first, 1));
        assert_eq!(state.snapshot.as_ref().unwrap().players[0].connection_id, 1);

        state.admin_channel = 2;
        state.apply_admin_planes(&[plane(1, 1), plane(2, 1)]);
        assert!(state.binding_epoch > first);
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(first, 99));
        assert!(state.snapshot.is_none());
        assert!(state.history.is_empty());

        let second = state.binding_epoch;
        state.deliver_reply(reply(second, 2));
        assert_eq!(state.snapshot.as_ref().unwrap().players[0].connection_id, 2);

        state.apply_admin_planes(&[plane(1, 1), plane(2, 4)]);
        assert!(state.binding_epoch > second);
        assert!(
            state.snapshot.is_none(),
            "a new process generation clears the snapshot"
        );
        state.deliver_reply(reply(second, 21));
        assert!(state.snapshot.is_none());
        state.deliver_reply(AdminReply {
            epoch: second,
            is_snapshot: false,
            result: Err("stale failure".into()),
        });
        assert!(state.last_transport_error.is_none());
        assert!(state.history.is_empty());
        state.deliver_reply(reply(state.binding_epoch, 24));
        assert_eq!(
            state.snapshot.as_ref().unwrap().players[0].connection_id,
            24
        );
        assert!(state.commands_enabled());
    }

    #[test]
    fn a_recreated_world_does_not_accept_the_previous_binding() {
        let mut state = ServerCommandsState::default();
        state.apply_admin_planes(&[plane_with_token(1, 1, "world-one-token")]);
        let first = state.binding_epoch;
        state.deliver_reply(reply(first, 1));
        assert_eq!(state.snapshot.as_ref().unwrap().players[0].connection_id, 1);

        state.apply_admin_planes(&[]);
        assert!(state.snapshot.is_none());
        assert!(!state.commands_enabled());
        let gap = state.binding_epoch;
        assert!(gap > first);

        // The new world reuses process generation 1 and mints a new token.
        state.apply_admin_planes(&[plane_with_token(1, 1, "world-two-token")]);
        assert!(state.binding_epoch > gap);
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(first, 9));
        state.deliver_reply(reply(gap, 8));
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(state.binding_epoch, 3));
        assert_eq!(state.snapshot.as_ref().unwrap().players[0].connection_id, 3);
    }

    #[test]
    fn returning_to_a_channel_rejects_replies_from_the_previous_visit() {
        let mut state = ServerCommandsState::default();
        state.apply_admin_planes(&[plane(1, 1), plane(2, 1)]);
        let epoch_a = state.binding_epoch;
        state.deliver_reply(reply(epoch_a, 1));
        assert_eq!(state.snapshot.as_ref().unwrap().players[0].connection_id, 1);

        state.admin_channel = 2;
        state.apply_admin_planes(&[plane(1, 1), plane(2, 1)]);
        let epoch_b = state.binding_epoch;
        assert!(epoch_b > epoch_a);
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(epoch_a, 11));
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(epoch_b, 2));
        assert_eq!(state.snapshot.as_ref().unwrap().players[0].connection_id, 2);

        state.admin_channel = 1;
        state.apply_admin_planes(&[plane(1, 1), plane(2, 1)]);
        let epoch_a_again = state.binding_epoch;
        assert!(epoch_a_again > epoch_b);
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(epoch_a, 11));
        state.deliver_reply(reply(epoch_b, 12));
        assert!(state.snapshot.is_none());
        state.deliver_reply(reply(epoch_a_again, 13));
        assert_eq!(
            state.snapshot.as_ref().unwrap().players[0].connection_id,
            13
        );
        assert_eq!(state.admin_channel, 1);
    }
}

//! Dashboard: operational control surface for the active workspace.

use std::path::PathBuf;

use eframe::egui::{self, RichText, Vec2};

use crate::navigation::HubPage;
use crate::theme;
use crate::ui::dashboard_model::{self, AttentionVm, DashVm, ProjectVm, StatusModuleVm};
use crate::ui::layout::{
    self, PageOutcome, btn_destructive, btn_ghost, btn_primary, fill_button, metric_flow,
    status_badge, table_row,
};
use crate::ui::{gate_pipeline, log_console, tool_launch};

fn gate_profiles() -> &'static [(String, String)] {
    static PROFILES: std::sync::LazyLock<Vec<(String, String)>> = std::sync::LazyLock::new(|| {
        let catalog: serde_json::Value =
            serde_json::from_str(include_str!("../../../../scripts/quality-gates.json"))
                .expect("quality gate catalog");
        catalog["profiles"]
            .as_array()
            .expect("gate profiles")
            .iter()
            .map(|profile| {
                (
                    profile["name"].as_str().expect("profile name").to_owned(),
                    profile["description"]
                        .as_str()
                        .expect("profile description")
                        .to_owned(),
                )
            })
            .collect()
    });
    &PROFILES
}

pub fn show(ui: &mut egui::Ui, snap: &purgatory_dev_runtime::HubSnapshot) -> PageOutcome {
    let mut outcome = PageOutcome::none();
    let mut model = dashboard_model::from_snapshot(snap);
    let gate_log = PathBuf::from(&snap.log_dir).join("quality-gate.log");
    if let Some(step) = gate_pipeline::failed_step(&gate_log) {
        model.attention.issues.push((
            format!("Quality Gate failed at {step}"),
            theme::destructive(),
        ));
    }

    layout::page_header(
        ui,
        "Dashboard",
        "Control your development environment and monitor runtime status.",
    );

    let gap = theme::CARD_GAP;
    table_row(ui, gap, &[1.0, 1.0, 1.0], |row| {
        row.cell(|ui| server_panel(ui, snap, &model.server, &mut outcome));
        row.cell(|ui| clients_panel(ui, snap, &mut outcome));
        row.cell(|ui| quick_actions(ui, snap, &model, &mut outcome));
    });
    ui.add_space(gap);

    activity_panel(ui, snap, &mut outcome);
    ui.add_space(gap);

    table_row(ui, gap, &[1.38, 1.0], |row| {
        row.cell(|ui| project_panel(ui, &model.project));
        row.cell(|ui| attention_panel(ui, &model.attention));
    });
    ui.add_space(gap);

    gate_pipeline::show(ui, &gate_log);
    outcome
}

fn dashboard_card(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    min_height: f32,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::InnerResponse<()> {
    egui::Frame::new()
        .fill(theme::card_fill_elevated())
        .stroke(theme::card_stroke())
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(min_height);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if !icon.is_empty() {
                    ui.label(
                        RichText::new(icon)
                            .font(theme::state_font())
                            .color(theme::muted()),
                    );
                }
                ui.label(
                    RichText::new(title)
                        .font(theme::state_font())
                        .color(theme::body())
                        .strong(),
                );
            });
            ui.add_space(9.0);
            add_contents(ui);
        })
}

fn action_response(response: egui::Response, tooltip: &str) -> egui::Response {
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .on_hover_text(tooltip)
}

fn open_server_button(ui: &mut egui::Ui, outcome: &mut PageOutcome) {
    let response = fill_button(ui, true, btn_ghost("Open Server"));
    if action_response(
        response,
        "Open server lifecycle controls, diagnostics, health state, and the dedicated server log.",
    )
    .clicked()
    {
        outcome.navigate = Some(HubPage::RuntimeServer);
    }
}

fn fill_edit(ui: &mut egui::Ui, text: &mut String, password: bool, hint: &str) {
    let width = ui.available_width().max(0.0);
    let mut edit = egui::TextEdit::singleline(text).desired_width(width);
    if password {
        edit = edit.password(true);
    }
    if !hint.is_empty() {
        edit = edit.hint_text(hint);
    }
    ui.add(edit);
}

fn server_panel(
    ui: &mut egui::Ui,
    snap: &purgatory_dev_runtime::HubSnapshot,
    vm: &StatusModuleVm,
    outcome: &mut PageOutcome,
) {
    dashboard_card(ui, vm.icon, vm.title, 148.0, |ui| {
        status_badge(ui, &vm.badge, vm.badge_color);
        ui.add_space(5.0);
        ui.add(
            egui::Label::new(
                RichText::new(&vm.headline)
                    .font(theme::state_font())
                    .color(theme::body())
                    .strong(),
            )
            .wrap(),
        );
        if let Some(detail) = &vm.detail {
            ui.add(
                egui::Label::new(
                    RichText::new(detail)
                        .font(theme::subtitle_font())
                        .color(theme::muted()),
                )
                .wrap(),
            );
        }
        if !vm.metrics.is_empty() {
            ui.add_space(5.0);
            let pairs: Vec<(&str, &str, bool)> = vm
                .metrics
                .iter()
                .map(|m| (m.key, m.value.as_str(), m.mono))
                .collect();
            metric_flow(ui, &pairs);
        }
        ui.add_space(10.0);
        match snap.server_state {
            purgatory_dev_runtime::ServerState::Stopped
            | purgatory_dev_runtime::ServerState::Failed => {
                table_row(ui, 8.0, &[1.0, 1.0], |row| {
                    row.cell(|ui| {
                        let response = fill_button(ui, snap.can_start, btn_primary("Start Server"));
                        if action_response(
                            response,
                            "Build and start the dedicated server, then verify readiness before marking it Ready.",
                        )
                        .clicked()
                        {
                            outcome.command = Some(purgatory_dev_runtime::HubCommand::Start);
                        }
                    });
                    row.cell(|ui| open_server_button(ui, outcome));
                });
            }
            purgatory_dev_runtime::ServerState::Ready
            | purgatory_dev_runtime::ServerState::Degraded => {
                table_row(ui, 8.0, &[1.15, 0.7, 1.0], |row| {
                    row.cell(|ui| {
                        let response =
                            fill_button(ui, snap.can_restart, btn_primary("Restart Server"));
                        if action_response(
                            response,
                            "Stop the current dedicated server and start it again through the normal readiness checks.",
                        )
                        .clicked()
                        {
                            outcome.command = Some(purgatory_dev_runtime::HubCommand::Restart);
                        }
                    });
                    row.cell(|ui| {
                        let response = fill_button(ui, snap.can_stop, btn_destructive("Stop"));
                        if action_response(
                            response,
                            "Stop the dedicated server. Detached clients are not stopped.",
                        )
                        .clicked()
                        {
                            outcome.command = Some(purgatory_dev_runtime::HubCommand::Stop);
                        }
                    });
                    row.cell(|ui| open_server_button(ui, outcome));
                });
            }
            _ => {
                table_row(ui, 8.0, &[1.0], |row| {
                    row.cell(|ui| open_server_button(ui, outcome));
                });
            }
        }
        database_panel(ui, snap, outcome);
    });
}

fn database_panel(
    ui: &mut egui::Ui,
    snap: &purgatory_dev_runtime::HubSnapshot,
    outcome: &mut PageOutcome,
) {
    ui.add_space(8.0);
    ui.separator();
    ui.label(format!(
        "Database {} — {}",
        snap.database_name, snap.database_status
    ));
    if !snap.database_detail.is_empty() {
        ui.label(snap.database_detail.as_str());
    }
    let user_id = egui::Id::new("purgatory-dev-user");
    let confirm_id = egui::Id::new("purgatory-dev-reset-confirm");
    let admin_id = egui::Id::new("purgatory-dev-admin-password");
    let mut user = ui
        .ctx()
        .data_mut(|data| data.get_temp::<String>(user_id))
        .unwrap_or_default();
    let mut confirm = ui
        .ctx()
        .data_mut(|data| data.get_temp::<String>(confirm_id))
        .unwrap_or_default();
    let mut admin_password = ui
        .ctx()
        .data_mut(|data| data.get_temp::<String>(admin_id))
        .unwrap_or_default();
    table_row(ui, 8.0, &[0.46, 0.54], |row| {
        row.cell(|ui| {
            ui.add(egui::Label::new("Development user").truncate());
        });
        row.cell(|ui| fill_edit(ui, &mut user, false, ""));
    });
    table_row(ui, 8.0, &[0.46, 0.54], |row| {
        row.cell(|ui| {
            ui.add(egui::Label::new("Administrator password").truncate());
        });
        row.cell(|ui| fill_edit(ui, &mut admin_password, true, "Create / Reset only"));
    });
    let busy = snap.database_busy;
    table_row(ui, 8.0, &[1.0, 1.0, 1.0], |row| {
        row.cell(|ui| {
            if fill_button(ui, !busy, btn_ghost("Check")).clicked() {
                outcome.command = Some(purgatory_dev_runtime::HubCommand::DatabaseStatus);
            }
        });
        row.cell(|ui| {
            if fill_button(ui, !busy, btn_primary("Create"))
                .on_hover_text(
                    "Create Purgatory_dev if it is missing, then add the username above. Uses the administrator password in this panel, not the local database file.",
                )
                .clicked()
            {
                outcome.command = Some(purgatory_dev_runtime::HubCommand::DatabaseCreate {
                    user: user.clone(),
                    admin_password: admin_password.clone(),
                });
            }
        });
        row.cell(|ui| {
            if fill_button(ui, !busy && !user.trim().is_empty(), btn_ghost("Add User")).clicked() {
                outcome.command =
                    Some(purgatory_dev_runtime::HubCommand::DatabaseAddUser { user: user.clone() });
            }
        });
    });
    table_row(ui, 8.0, &[0.46, 0.34, 0.20], |row| {
        row.cell(|ui| {
            ui.add(egui::Label::new("Type Purgatory_dev to reset").wrap());
        });
        row.cell(|ui| fill_edit(ui, &mut confirm, false, ""));
        row.cell(|ui| {
            let armed = confirm == snap.database_name && !snap.database_busy;
            if fill_button(ui, armed, btn_destructive("Reset"))
                .on_hover_text(
                    "Deletes every local user, character, item, lease, and reservation in Purgatory_dev.",
                )
                .clicked()
            {
                outcome.command = Some(purgatory_dev_runtime::HubCommand::DatabaseReset {
                    confirm: confirm.clone(),
                    admin_password: admin_password.clone(),
                });
                confirm.clear();
            }
        });
    });
    ui.ctx().data_mut(|data| {
        data.insert_temp(user_id, user);
        data.insert_temp(confirm_id, confirm);
        data.insert_temp(admin_id, admin_password);
    });
}

fn clients_panel(
    ui: &mut egui::Ui,
    snap: &purgatory_dev_runtime::HubSnapshot,
    outcome: &mut PageOutcome,
) {
    dashboard_card(ui, "C", "Clients", 148.0, |ui| {
        project_row(ui, "Running", &snap.client_count.to_string(), true);
        project_row(ui, "Queued", &snap.pending_clients.to_string(), true);
        if snap.world_topology == purgatory_dev_runtime::WorldTopology::Multi {
            let ready = snap
                .world_services
                .iter()
                .filter(|svc| {
                    matches!(svc.key, purgatory_dev_runtime::WorldServiceKey::Channel(_))
                        && svc.state == purgatory_dev_runtime::ServerState::Ready
                })
                .count();
            project_row(
                ui,
                "Channels",
                &format!("{ready} / {}", snap.world_channels),
                true,
            );
        }
        ui.add_space(12.0);
        table_row(ui, 8.0, &[1.0, 1.0], |row| {
            row.cell(|ui| {
                let response =
                    fill_button(ui, snap.can_request_clients, btn_primary("+1 Client"));
                if action_response(
                    response,
                    "Queue one game client. It launches once the server is Ready; the client is rebuilt first when possible.",
                )
                .clicked()
                {
                    outcome.command =
                        Some(purgatory_dev_runtime::HubCommand::RequestClients { count: 1 });
                }
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Open Clients"));
                if action_response(
                    response,
                    "Open Active Clients, launch controls, and the client log.",
                )
                .clicked()
                {
                    outcome.navigate = Some(HubPage::RuntimeClients);
                }
            });
        });
        ui.add_space(4.0);
        if fill_button(ui, true, btn_ghost("Open Server"))
            .on_hover_text("Open Server Configuration and Channel Management.")
            .clicked()
        {
            outcome.navigate = Some(HubPage::RuntimeServer);
        }
    });
}

fn project_panel(ui: &mut egui::Ui, vm: &ProjectVm) {
    let (branch, commit, _dirty) = split_git_stamp(&vm.git_stamp);
    let resp = dashboard_card(ui, "P", "Project / Workspace", 150.0, |ui| {
        ui.separator();
        ui.add_space(5.0);
        project_line(ui, "Workspace", vm.workspace_short.as_str(), true);
        project_line(ui, "Branch", branch, true);
        project_line(ui, "Commit", commit, true);
    });
    resp.response
        .on_hover_text(format!("{}\n{}", vm.identity_full, vm.workspace_full));
}

fn project_line(ui: &mut egui::Ui, label: &str, value: &str, mono: bool) {
    table_row(ui, 12.0, &[0.34, 0.66], |row| {
        row.cell(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(label)
                        .font(theme::subtitle_font())
                        .color(theme::muted()),
                )
                .truncate(),
            );
        });
        row.cell(|ui| {
            let mut value_text = RichText::new(value).color(theme::body()).strong();
            if mono {
                value_text = value_text.font(theme::mono_small());
            }
            ui.add(egui::Label::new(value_text).wrap().selectable(true));
        });
    });
}

fn project_row(ui: &mut egui::Ui, label: &str, value: &str, mono: bool) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.label(
            RichText::new(label)
                .font(theme::subtitle_font())
                .color(theme::muted()),
        );
        let mut value_text = RichText::new(value).color(theme::body()).strong();
        if mono {
            value_text = value_text.font(theme::mono_small());
        }
        ui.add(egui::Label::new(value_text).selectable(true));
    });
}

fn split_git_stamp(stamp: &str) -> (&str, &str, bool) {
    let (branch, commit) = stamp.split_once(" @ ").unwrap_or(("-", stamp));
    let dirty = commit.ends_with('*');
    let commit = commit.strip_suffix('*').unwrap_or(commit);
    (branch, commit, dirty)
}

fn attention_panel(ui: &mut egui::Ui, vm: &AttentionVm) {
    dashboard_card(ui, "!", "Attention", 148.0, |ui| {
        if vm.is_healthy() {
            table_row(ui, 12.0, &[0.18, 0.82], |row| {
                row.cell(|ui| {
                    let diameter = ui.available_width().clamp(0.0, 32.0);
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::splat(diameter), egui::Sense::hover());
                    ui.painter().circle_filled(
                        rect.center(),
                        diameter * 0.44,
                        theme::success().gamma_multiply(0.20),
                    );
                    ui.painter().circle_stroke(
                        rect.center(),
                        diameter * 0.44,
                        egui::Stroke::new(1.5, theme::success()),
                    );
                    ui.painter().text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "OK",
                        theme::subtitle_font(),
                        theme::success(),
                    );
                });
                row.cell(|ui| {
                    ui.add(
                        egui::Label::new(
                            RichText::new("No issues requiring attention.")
                                .font(theme::section_font())
                                .color(theme::body())
                                .strong(),
                        )
                        .wrap(),
                    );
                    ui.add(
                        egui::Label::new(
                            RichText::new("Current local checks are operational.")
                                .font(theme::subtitle_font())
                                .color(theme::muted()),
                        )
                        .wrap(),
                    );
                });
            });
        } else {
            for (text, color) in &vm.issues {
                table_row(ui, 8.0, &[0.08, 0.92], |row| {
                    row.cell(|ui| {
                        ui.colored_label(*color, "!");
                    });
                    row.cell(|ui| {
                        ui.add(egui::Label::new(RichText::new(text).color(*color)).wrap());
                    });
                });
                ui.add_space(3.0);
            }
        }
    });
}

fn quick_actions(
    ui: &mut egui::Ui,
    snap: &purgatory_dev_runtime::HubSnapshot,
    model: &DashVm,
    outcome: &mut PageOutcome,
) {
    dashboard_card(ui, "Q", "Quick Actions", 196.0, |ui| {
        ui.colored_label(
            theme::muted(),
            RichText::new("Hover an action for details.").font(theme::subtitle_font()),
        );
        ui.add_space(6.0);

        table_row(ui, 8.0, &[1.0, 1.0, 1.0], |row| {
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Animation Lab"));
                if action_response(
                    response,
                    "Launch the standalone animation authoring tool. It runs independently of the game server and clients.",
                )
                .clicked()
                {
                    outcome.command = Some(purgatory_dev_runtime::HubCommand::LaunchAnimationLab);
                }
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("NPC Lab"));
                if action_response(
                    response,
                    "Launch the local NPC authoring web tool in the background. Output is written to logs/dev-tools/npc-lab.log.",
                )
                .clicked()
                {
                    let _ = tool_launch::launch_npc_lab();
                }
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Mob Lab"));
                if action_response(
                    response,
                    "Launch Mob Lab in its own PowerShell window. Closing that window stops the Mob Lab server.",
                )
                .clicked()
                {
                    let _ = tool_launch::launch_mob_lab();
                }
            });
        });
        ui.add_space(6.0);
        table_row(ui, 8.0, &[1.0, 1.0, 1.0], |row| {
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Character Lab"));
                if action_response(
                    response,
                    "Open the local Character Part Authoring Tool in the default browser.",
                )
                .clicked()
                {
                    let _ = tool_launch::launch_character_lab();
                }
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Map Lab"));
                if action_response(
                    response,
                    "Launch the standalone visual map authoring and calibration tool.",
                )
                .clicked()
                {
                    let _ = tool_launch::launch_map_lab();
                }
            });
            row.cell(|_| {});
        });
        ui.add_space(6.0);
        table_row(ui, 8.0, &[1.0, 1.0, 1.0], |row| {
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Item Lab"));
                if action_response(
                    response,
                    "Launch Item Lab in its own PowerShell window. Closing that window stops the Item Lab server.",
                )
                .clicked()
                {
                    let notice = match tool_launch::launch_item_lab() {
                        Ok(()) => "Item Lab launch requested".to_owned(),
                        Err(err) => format!("Item Lab launch failed: {err}"),
                    };
                    ui.ctx().data_mut(|data| {
                        data.insert_temp(egui::Id::new("item_lab_notice"), notice);
                    });
                }
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Asset Slicer"));
                if action_response(
                    response,
                    "Open the local image island slicer in the default browser.",
                )
                .clicked()
                {
                    let _ = tool_launch::launch_asset_slicer();
                }
            });
            row.cell(|_| {});
        });

        if let Some(notice) = ui
            .ctx()
            .data(|data| data.get_temp::<String>(egui::Id::new("item_lab_notice")))
        {
            ui.add_space(6.0);
            ui.add(egui::Label::new(RichText::new(notice).color(theme::muted())).wrap());
        }

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        table_row(ui, 8.0, &[1.0, 1.0, 1.0], |row| {
            row.cell(|ui| {
                let response = rebuild_button(ui);
                if action_response(
                    response,
                    "Rebuild available Hub binaries. Running or locked executables are skipped rather than forcibly stopped.",
                )
                .clicked()
                {
                    outcome.command = Some(purgatory_dev_runtime::HubCommand::Rebuild);
                }
            });
            row.cell(|ui| {
                ui.menu_button("Quality Gate", |ui| {
                    for (name, description) in gate_profiles() {
                        if ui.button(name).on_hover_text(description).clicked() {
                            let _ = tool_launch::launch_quality_gate(name);
                            ui.close();
                        }
                    }
                });
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_ghost("Hub Logs"));
                if action_response(
                    response,
                    "Open the Logs page, including Hub activity and isolated Quality Gate output.",
                )
                .clicked()
                {
                    outcome.navigate = Some(HubPage::Logs);
                }
            });
        });

        ui.add_space(6.0);
        ui.separator();
        ui.add_space(6.0);

        table_row(ui, 8.0, &[1.0, 1.0, 1.0], |row| {
            row.cell(|ui| {
                let response = fill_button(ui, snap.can_stop_clients, btn_ghost("Stop Clients"));
                if action_response(
                    response,
                    "Stop all workspace game clients and clear queued client launches.",
                )
                .clicked()
                {
                    outcome.command = Some(purgatory_dev_runtime::HubCommand::StopClients);
                }
            });
            row.cell(|ui| {
                let response = fill_button(ui, true, btn_destructive("Kill All (F9)"));
                if action_response(
                    response,
                    "Emergency cleanup for game runtime processes: stop server, clients, load/validation jobs, active builds, and workspace Cargo processes. Authoring tools remain independent.",
                )
                .clicked()
                {
                    outcome.command = Some(purgatory_dev_runtime::HubCommand::KillAll);
                }
            });
            row.cell(|_| {});
        });
        if let Some(warn) = model.cargo_warning {
            ui.add_space(7.0);
            ui.colored_label(
                theme::state_color(purgatory_dev_runtime::ServerState::Degraded),
                warn,
            );
        }
    });
}

fn rebuild_button(ui: &mut egui::Ui) -> egui::Response {
    let size = Vec2::new(ui.available_width().max(0.0), theme::BTN_MIN_H.max(30.0));
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if response.hovered() {
        egui::Color32::from_rgb(34, 40, 48)
    } else {
        egui::Color32::from_rgb(28, 34, 42)
    };
    ui.painter().rect_filled(rect, 6.0, fill);
    ui.painter()
        .rect_stroke(rect, 6.0, theme::card_stroke(), egui::StrokeKind::Inside);

    let galley =
        ui.painter()
            .layout_no_wrap("Rebuild".to_owned(), theme::section_font(), theme::body());
    let group_w = 15.0 + galley.size().x;
    let icon_center = egui::pos2(rect.center().x - group_w * 0.5 + 3.0, rect.center().y);
    let stroke = egui::Stroke::new(1.5, theme::body());
    ui.painter().line_segment(
        [
            egui::pos2(icon_center.x - 3.0, icon_center.y + 4.0),
            egui::pos2(icon_center.x + 3.0, icon_center.y - 4.0),
        ],
        stroke,
    );
    ui.painter().rect_stroke(
        egui::Rect::from_center_size(
            egui::pos2(icon_center.x + 4.0, icon_center.y - 5.0),
            Vec2::new(7.0, 4.0),
        ),
        1.0,
        stroke,
        egui::StrokeKind::Inside,
    );
    ui.painter().galley(
        egui::pos2(
            icon_center.x + 12.0,
            rect.center().y - galley.size().y * 0.5,
        ),
        galley,
        theme::body(),
    );
    response
}

fn activity_panel(
    ui: &mut egui::Ui,
    snap: &purgatory_dev_runtime::HubSnapshot,
    outcome: &mut PageOutcome,
) {
    egui::Frame::new()
        .fill(theme::card_fill_elevated())
        .stroke(theme::card_stroke())
        .corner_radius(theme::CARD_RADIUS)
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            table_row(ui, 8.0, &[1.0, 0.34], |row| {
                row.cell(|ui| {
                    table_row(ui, 8.0, &[0.22, 0.78], |title| {
                        title.cell(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("LOG")
                                        .font(theme::subtitle_font())
                                        .color(theme::muted()),
                                )
                                .truncate(),
                            );
                        });
                        title.cell(|ui| {
                            ui.add(
                                egui::Label::new(
                                    RichText::new("Recent Activity")
                                        .font(theme::state_font())
                                        .color(theme::body())
                                        .strong(),
                                )
                                .truncate(),
                            );
                        });
                    });
                });
                row.cell(|ui| {
                    let response = fill_button(ui, true, btn_ghost("Open Logs"));
                    if action_response(
                        response,
                        "Open the full Logs page, including isolated Quality Gate output.",
                    )
                    .clicked()
                    {
                        outcome.navigate = Some(HubPage::Logs);
                    }
                });
            });
            ui.add_space(7.0);
            if log_console::show(
                ui,
                "dashboard_activity",
                &snap.log_lines,
                "INFO",
                "No activity yet.",
            ) {
                outcome.command = Some(purgatory_dev_runtime::HubCommand::ClearActivityLog);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_git_stamp_reports_branch_commit_and_dirty() {
        assert_eq!(
            split_git_stamp("hub-0.4 @ 218615b*"),
            ("hub-0.4", "218615b", true)
        );
        assert_eq!(
            split_git_stamp("master @ abc1234"),
            ("master", "abc1234", false)
        );
    }
}

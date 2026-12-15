use eframe::egui;
use purgatory_dev_runtime::{HubCommand, HubSnapshot};

use crate::theme;
use crate::ui::layout::{
    self, btn_destructive, btn_ghost, btn_primary, fill_button, hub_card, table_row,
};

pub fn show(ui: &mut egui::Ui, snap: &HubSnapshot) -> Option<HubCommand> {
    let mut cmd = None;
    layout::page_header(
        ui,
        "System / Database",
        "Pinned local development database controls. Passwords are never written to Hub logs.",
    );

    let _ = hub_card(ui, "⛁", "Connection", |ui| {
        ui.label(format!(
            "{} — {}",
            snap.database_name, snap.database_status
        ));
        if !snap.database_detail.is_empty() {
            ui.add_space(4.0);
            ui.colored_label(theme::muted(), snap.database_detail.as_str());
        }
        ui.add_space(8.0);
        let busy = snap.database_busy;
        if fill_button(ui, !busy, btn_ghost("Check connection")).clicked() {
            cmd = Some(HubCommand::DatabaseStatus);
        }
    });

    ui.add_space(theme::CARD_GAP);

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
    let busy = snap.database_busy;

    let _ = hub_card(ui, "U", "Development users", |ui| {
        table_row(ui, 8.0, &[0.42, 0.58], |row| {
            row.cell(|ui| {
                ui.add(egui::Label::new("Development user").truncate());
            });
            row.cell(|ui| fill_edit(ui, &mut user, false, ""));
        });
        table_row(ui, 8.0, &[0.42, 0.58], |row| {
            row.cell(|ui| {
                ui.add(egui::Label::new("Administrator password").truncate());
            });
            row.cell(|ui| fill_edit(ui, &mut admin_password, true, "Create / Reset only"));
        });
        ui.add_space(6.0);
        table_row(ui, 8.0, &[1.0, 1.0], |row| {
            row.cell(|ui| {
                if fill_button(ui, !busy, btn_primary("Create"))
                    .on_hover_text(
                        "Create Purgatory_dev if it is missing, then add the username above. Uses the administrator password in this panel, not the local database file.",
                    )
                    .clicked()
                {
                    cmd = Some(HubCommand::DatabaseCreate {
                        user: user.clone(),
                        admin_password: admin_password.clone(),
                    });
                }
            });
            row.cell(|ui| {
                if fill_button(ui, !busy && !user.trim().is_empty(), btn_ghost("Add User"))
                    .clicked()
                {
                    cmd = Some(HubCommand::DatabaseAddUser {
                        user: user.clone(),
                    });
                }
            });
        });
    });

    ui.add_space(theme::CARD_GAP);

    let _ = hub_card(ui, "!", "Destructive reset", |ui| {
        ui.colored_label(
            theme::warning(),
            "Deletes every local user, character, item, lease, and reservation in Purgatory_dev.",
        );
        ui.add_space(6.0);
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
                    cmd = Some(HubCommand::DatabaseReset {
                        confirm: confirm.clone(),
                        admin_password: admin_password.clone(),
                    });
                    confirm.clear();
                }
            });
        });
    });

    ui.ctx().data_mut(|data| {
        data.insert_temp(user_id, user);
        data.insert_temp(confirm_id, confirm);
        data.insert_temp(admin_id, admin_password);
    });

    cmd
}

fn fill_edit(ui: &mut egui::Ui, text: &mut String, password: bool, hint: &str) {
    let width = ui.available_width().max(0.0);
    let mut edit = egui::TextEdit::singleline(text)
        .desired_width(width)
        .hint_text(hint);
    if password {
        edit = edit.password(true);
    }
    ui.add(edit);
}

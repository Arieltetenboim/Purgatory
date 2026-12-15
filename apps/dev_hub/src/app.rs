//! Developer Hub application shell. Orchestration stays in `purgatory-dev-runtime`.

use std::time::{Duration, Instant};

use eframe::egui::{self, TextureHandle};
use purgatory_dev_runtime::{HubCommand, LiveHubSession, LoadSpec, ServerState, ValidationSpec};

use crate::assets;
use crate::bootstrap_signal::BootstrapSignal;
use crate::navigation::{HubPage, PageKind};
use crate::sound;
use crate::theme;
use crate::ui;
use crate::ui::layout::{chip, nav_item};
use crate::ui::run_view::RunViewState;
use crate::ui::server_commands::ServerCommandsState;

pub fn run() -> eframe::Result {
    const W: f32 = 1280.0;
    const H: f32 = 800.0;
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([W, H])
            .with_min_inner_size([W, H])
            .with_max_inner_size([W, H])
            .with_resizable(false)
            .with_title("PURGATORY Developer Hub"),
        ..Default::default()
    };
    eframe::run_native(
        "PURGATORY Developer Hub",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            Ok(Box::new(DevHubApp::new(&cc.egui_ctx)))
        }),
    )
}

struct DevHubApp {
    session: Result<LiveHubSession, String>,
    page: HubPage,
    validation_spec: ValidationSpec,
    load_spec: LoadSpec,
    validation_run: RunViewState,
    load_run: RunViewState,
    server_commands: ServerCommandsState,
    settings: ui::settings::SettingsState,
    authoring_export_status: Option<String>,
    logo: Option<TextureHandle>,
    last_server_state: Option<ServerState>,
    bootstrap: BootstrapSignal,
    /// True after the first GUI frame has been presented.
    gui_presented: bool,
}

impl DevHubApp {
    fn new(ctx: &egui::Context) -> Self {
        let session = LiveHubSession::open();
        if let Ok(session) = &session {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(format!(
                "PURGATORY Developer Hub — {}",
                session.identity().display()
            )));
        }
        Self {
            session,
            page: HubPage::Dashboard,
            validation_spec: ValidationSpec::smoke(),
            load_spec: LoadSpec::default(),
            validation_run: RunViewState::default(),
            load_run: RunViewState::default(),
            server_commands: ServerCommandsState::default(),
            settings: ui::settings::SettingsState,
            authoring_export_status: None,
            logo: assets::load_logo(ctx),
            last_server_state: None,
            bootstrap: BootstrapSignal::from_env(),
            gui_presented: false,
        }
    }

    fn signal_bootstrap_after_presentation(&mut self) {
        if self.gui_presented {
            return;
        }
        self.gui_presented = true;
        if !self.bootstrap.active() {
            return;
        }
        match &self.session {
            Ok(_) => self.bootstrap.signal_ready(),
            Err(err) => self.bootstrap.signal_fail(err),
        }
    }
}

impl eframe::App for DevHubApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint_after(Duration::from_millis(250));
        if let Ok(session) = &mut self.session {
            session.tick(Instant::now());
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        match &mut self.session {
            Err(err) => {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.heading("PURGATORY Developer Hub");
                    ui.colored_label(theme::destructive(), err.as_str());
                });
            }
            Ok(session) => {
                let snap = session.snapshot(Instant::now());
                if self
                    .last_server_state
                    .is_some_and(|previous| previous != ServerState::Ready)
                    && snap.server_state == ServerState::Ready
                {
                    sound::server_ready();
                }
                self.last_server_state = Some(snap.server_state);

                let mut cmd = None;
                let mut open_logs = false;

                ui.input(|i| {
                    if i.key_pressed(egui::Key::F5) {
                        cmd = Some(if snap.can_start {
                            HubCommand::Start
                        } else {
                            HubCommand::Restart
                        });
                    } else if i.key_pressed(egui::Key::F6) {
                        cmd = Some(HubCommand::RequestClients { count: 1 });
                    } else if i.key_pressed(egui::Key::F9) {
                        cmd = Some(HubCommand::KillAll);
                    }
                });

                egui::Panel::top("hub_header")
                    .exact_size(44.0)
                    .frame(
                        egui::Frame::new()
                            .fill(theme::panel())
                            .inner_margin(egui::Margin::symmetric(12, 6)),
                    )
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.label(
                                egui::RichText::new("Developer Hub")
                                    .font(theme::section_font())
                                    .strong()
                                    .color(theme::body()),
                            );
                            ui.add_space(10.0);
                            chip(ui, &format!("Phase {}", snap.phase));
                            ui.add_space(4.0);
                            chip(ui, &snap.build_profile);
                        });
                    });

                egui::Panel::bottom("hub_status")
                    .exact_size(28.0)
                    .frame(
                        egui::Frame::new()
                            .fill(theme::panel())
                            .inner_margin(egui::Margin::symmetric(12, 4)),
                    )
                    .show(ui, |ui| {
                        ui::status::bar(ui, &snap);
                    });

                egui::Panel::left("hub_nav")
                    .resizable(true)
                    .default_size(theme::SIDEBAR_WIDTH)
                    .min_size(theme::SIDEBAR_MIN)
                    .frame(
                        egui::Frame::new()
                            .fill(theme::panel())
                            .inner_margin(egui::Margin::symmetric(10, 10)),
                    )
                    .show(ui, |ui| {
                        ui.vertical(|ui| {
                            ui.vertical_centered(|ui| {
                                assets::paint_logo(
                                    ui,
                                    self.logo.as_ref(),
                                    ui.available_width().min(176.0),
                                    72.0,
                                    "PURGATORY",
                                );
                                ui.label(
                                    egui::RichText::new("Developer Hub")
                                        .font(theme::subtitle_font())
                                        .color(theme::muted()),
                                );
                            });
                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);

                            egui::ScrollArea::vertical()
                                .id_salt("hub_nav_scroll")
                                .max_height(ui.available_height() - 56.0)
                                .show(ui, |ui| {
                                    let mut last_group: Option<&str> = None;
                                    for page in HubPage::ALL {
                                        if page.group() != last_group {
                                            if let Some(group) = page.group() {
                                                if last_group.is_some() {
                                                    ui.add_space(12.0);
                                                }
                                                ui.label(
                                                    egui::RichText::new(group)
                                                        .font(theme::subtitle_font())
                                                        .color(theme::muted())
                                                        .strong(),
                                                );
                                                ui.add_space(4.0);
                                            }
                                            last_group = page.group();
                                        }
                                        let selected = self.page == page;
                                        let label = if page.kind() == PageKind::Placeholder {
                                            format!("{} ·", page.label())
                                        } else {
                                            page.label().to_string()
                                        };
                                        if nav_item(ui, selected, page.icon(), &label).clicked() {
                                            self.page = page;
                                        }
                                        ui.add_space(2.0);
                                    }
                                });

                            ui.add_space(8.0);
                            ui.separator();
                            ui.add_space(6.0);
                            ui::status::connection_strip(ui, &snap);
                        });
                    });

                egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme::bg()).inner_margin(
                        egui::Margin::symmetric(theme::PAGE_MARGIN as i8, theme::PAGE_MARGIN as i8),
                    ))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("hub_central_scroll")
                            .auto_shrink([false, false])
                            .show_viewport(ui, |ui, viewport| {
                                ui::layout::fit_viewport(ui, viewport.width(), |ui| {
                                    match self.page {
                                        HubPage::Dashboard => {
                                            let outcome = ui::dashboard::show(ui, &snap);
                                            if let Some(c) = outcome.command {
                                                cmd = Some(c);
                                            }
                                            if let Some(page) = outcome.navigate {
                                                self.page = page;
                                            }
                                        }
                                        HubPage::RuntimeServer => {
                                            if let Some(c) = ui::runtime_server::show(
                                                ui,
                                                &snap,
                                                &mut self.server_commands,
                                            ) {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::RuntimeClients => {
                                            if let Some(c) = ui::clients::show(ui, &snap) {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Logs => {
                                            let (open, clear_cmd) = ui::logs::show(ui, &snap);
                                            open_logs = open;
                                            if let Some(c) = clear_cmd {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Validation => {
                                            let outcome = ui::validation::show(
                                                ui,
                                                &snap,
                                                &mut self.validation_spec,
                                                &mut self.validation_run,
                                            );
                                            if let Some(c) = outcome.command {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Performance => {
                                            let outcome = ui::performance::show(
                                                ui,
                                                &snap,
                                                &mut self.load_spec,
                                                &mut self.load_run,
                                            );
                                            if let Some(c) = outcome.command {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Phase7Stats => {
                                            let outcome = ui::phase7_stats::show(ui, &snap);
                                            if let Some(c) = outcome.command {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Diagnostics => {
                                            ui::diagnostics::show(ui, &snap);
                                        }
                                        HubPage::Database => {
                                            if let Some(c) = ui::database::show(ui, &snap) {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Settings => {
                                            if let Some(c) =
                                                ui::settings::show(ui, &snap, &mut self.settings)
                                            {
                                                cmd = Some(c);
                                            }
                                        }
                                        HubPage::Content => {
                                            if let Some(c) = ui::content::show(
                                                ui,
                                                &mut self.authoring_export_status,
                                            ) {
                                                cmd = Some(c);
                                            }
                                        }
                                        other => ui::placeholders::show(ui, other),
                                    }
                                });
                            });
                    });

                if let Some(cmd) = cmd {
                    session.command(cmd, Instant::now());
                }
                if open_logs {
                    ui::logs::open_log_dir(&snap.log_dir);
                }
            }
        }
        // After first successful GUI presentation — not merely LiveHubSession::open.
        self.signal_bootstrap_after_presentation();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_page_is_dashboard() {
        assert_eq!(HubPage::Dashboard.label(), "Dashboard");
        assert_eq!(HubPage::RuntimeServer.kind(), PageKind::Live);
        assert_eq!(HubPage::RuntimeClients.kind(), PageKind::Live);
        assert_eq!(HubPage::Validation.kind(), PageKind::Live);
        assert_eq!(HubPage::Performance.kind(), PageKind::Live);
        assert_eq!(HubPage::Phase7Stats.kind(), PageKind::Live);
        assert_eq!(HubPage::Diagnostics.kind(), PageKind::Live);
        assert_eq!(HubPage::Settings.kind(), PageKind::Live);
    }
}

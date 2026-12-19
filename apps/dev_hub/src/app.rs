//! Developer Hub application shell. Orchestration stays in `purgatory-dev-runtime`.

use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Pos2, Rect, Vec2};
use purgatory_dev_runtime::{
    HubCommand, JobPhase, LiveHubSession, LoadSpec, ServerState, ValidationSpec,
};

use crate::assets::{self, HubArt};
use crate::bootstrap_signal::BootstrapSignal;
use crate::navigation::{HubPage, PageKind};
use crate::sound;
use crate::theme;
use crate::ui;
use crate::ui::layout::nav_item;
use crate::ui::run_view::RunViewState;
use crate::ui::server_commands::ServerCommandsState;

pub fn run() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1440.0, 900.0])
            .with_min_inner_size([1280.0, 720.0])
            .with_resizable(true)
            .with_window_level(egui::WindowLevel::Normal)
            .with_title("PURGATORY Developer Hub"),
        ..Default::default()
    };
    eframe::run_native(
        "PURGATORY Developer Hub",
        options,
        Box::new(|cc| {
            theme::apply(&cc.egui_ctx);
            let art = HubArt::load(&cc.egui_ctx);
            HubArt::install(&cc.egui_ctx, art);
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
    last_server_state: Option<ServerState>,
    bootstrap: BootstrapSignal,
    gui_presented: bool,
    started: Instant,
}

impl DevHubApp {
    fn new(ctx: &egui::Context) -> Self {
        let session = LiveHubSession::open();
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::Normal,
        ));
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
            last_server_state: None,
            bootstrap: BootstrapSignal::from_env(),
            gui_presented: false,
            started: Instant::now(),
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

                let banner_h = banner_height(ui.available_width(), ui.available_height());
                egui::Panel::top("hub_banner")
                    .exact_size(banner_h)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        paint_banner_chrome(ui, &snap, self.started.elapsed().as_secs_f32());
                    });

                egui::Panel::bottom("hub_status")
                    .exact_size(theme::FOOTER_H)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| {
                        paint_wood_bar(ui);
                        theme::wood_scope(ui);
                        ui::status::bar(ui, &snap);
                    });

                egui::Panel::left("hub_nav")
                    .resizable(true)
                    .default_size(theme::SIDEBAR_WIDTH)
                    .min_size(theme::SIDEBAR_MIN)
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::same(pane_margin() as i8)))
                    .show(ui, |ui| {
                        paint_pane_frame(ui);
                        theme::wood_scope(ui);
                        ui.vertical(|ui| {
                            ui.label(
                                egui::RichText::new("Developer Hub")
                                    .font(theme::subtitle_font())
                                    .color(theme::cream_muted()),
                            );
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
                                                        .color(theme::cream_muted())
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
                    .frame(egui::Frame::NONE.inner_margin(egui::Margin::same(pane_margin() as i8)))
                    .show(ui, |ui| {
                        let rect = ui.max_rect().expand(pane_margin());
                        assets::paint_tiled(
                            ui.painter(),
                            HubArt::get(ui.ctx())
                                .as_ref()
                                .and_then(|art| art.background.as_ref()),
                            rect,
                            theme::bg(),
                        );
                        paint_pane_frame(ui);
                        theme::wood_scope(ui);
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
        self.signal_bootstrap_after_presentation();
    }
}

fn banner_height(width: f32, height: f32) -> f32 {
    let natural = width * (400.0 / 2560.0);
    natural
        .clamp(theme::BANNER_MIN_H, theme::BANNER_MAX_H)
        .min((height * 0.22).max(theme::BANNER_MIN_H))
}

fn pane_margin() -> f32 {
    theme::PANEL_DISPLAY_MARGIN.max(theme::PAGE_MARGIN)
}

fn paint_pane_frame(ui: &egui::Ui) {
    let outer = ui.max_rect().expand(pane_margin());
    assets::paint_panel(ui, outer, false, false);
}

fn paint_wood_bar(ui: &mut egui::Ui) {
    let rect = ui.max_rect();
    assets::paint_tiled(
        ui.painter(),
        HubArt::get(ui.ctx())
            .as_ref()
            .and_then(|art| art.wood.as_ref()),
        rect,
        theme::panel(),
    );
}

fn paint_banner_chrome(ui: &mut egui::Ui, snap: &purgatory_dev_runtime::HubSnapshot, elapsed: f32) {
    let rect = ui.max_rect();
    let art = HubArt::get(ui.ctx());
    assets::paint_banner(
        ui.painter(),
        art.as_ref().and_then(|art| art.banner.as_ref()),
        rect,
    );

    let plaque_h = (rect.height() - 16.0).clamp(72.0, 112.0);
    let plaque_w = plaque_h * (800.0 / 240.0);
    let plaque = Rect::from_min_size(
        Pos2::new(rect.left() + 14.0, rect.top() + 8.0),
        Vec2::new(plaque_w.min(rect.width() * 0.42), plaque_h),
    );
    if let Some(texture) = art.as_ref().and_then(|art| art.plaque.as_ref()) {
        ui.painter().image(
            texture.id(),
            plaque,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    } else {
        ui.painter().rect_filled(plaque, 4.0, theme::panel());
    }
    if let Some(logo) = art.as_ref().and_then(|art| art.logo.as_ref()) {
        assets::paint_fitted(ui.painter(), logo, plaque.shrink2(Vec2::new(28.0, 16.0)));
    } else {
        ui.painter().text(
            plaque.center(),
            egui::Align2::CENTER_CENTER,
            "PURGATORY",
            theme::title_font(),
            theme::cream(),
        );
    }

    let busy = !matches!(snap.job, JobPhase::Idle)
        || matches!(
            snap.server_state,
            ServerState::Building
                | ServerState::Starting
                | ServerState::Verifying
                | ServerState::Stopping
        );
    let error = matches!(snap.server_state, ServerState::Failed);
    assets::paint_activity_sigil(
        ui.painter(),
        Pos2::new(rect.right() - 36.0, rect.center().y),
        44.0,
        elapsed,
        busy,
        error,
    );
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

    #[test]
    fn banner_height_preserves_a_readable_header() {
        let h = banner_height(1280.0, 720.0);
        assert!(h >= theme::BANNER_MIN_H);
        assert!(h <= theme::BANNER_MAX_H);
        let wide = banner_height(1920.0, 1080.0);
        assert!(wide >= h);
    }
}

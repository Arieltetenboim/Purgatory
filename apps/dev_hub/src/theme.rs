//! Shared visual tokens for the Developer Hub (eframe).

use eframe::egui::{self, Color32, CornerRadius, FontId, Stroke, Visuals};

// --- layout tokens (design system) ---
pub const PAGE_MARGIN: f32 = 14.0;
pub const SECTION_GAP: f32 = 10.0;
pub const CARD_PAD: f32 = 12.0;
pub const CARD_GAP: f32 = 12.0;
pub const CARD_RADIUS: f32 = 4.0;
pub const SIDEBAR_WIDTH: f32 = 248.0;
pub const SIDEBAR_MIN: f32 = 200.0;
pub const SIDEBAR_ITEM_H: f32 = 30.0;
pub const CHART_HEIGHT: f32 = 140.0;
pub const LOG_VIEW_HEIGHT: f32 = 220.0;
pub const BTN_MIN_H: f32 = 32.0;
pub const BANNER_MAX_H: f32 = 168.0;
pub const BANNER_MIN_H: f32 = 112.0;
pub const FOOTER_H: f32 = 40.0;

/// Approved V3 panel-frame source corner margin, in texture pixels.
pub const PANEL_SRC_MARGIN: f32 = 38.0;
/// Display scale that keeps the V3 rail readable on parchment cards.
pub const PANEL_DISPLAY_SCALE: f32 = 0.72;
pub const PANEL_DISPLAY_MARGIN: f32 = PANEL_SRC_MARGIN * PANEL_DISPLAY_SCALE;

pub const BUTTON_SRC_H: f32 = 96.0;
pub const BUTTON_SRC_CAP: f32 = 43.0;

pub fn apply(ctx: &egui::Context) {
    let mut visuals = Visuals::dark();
    visuals.window_fill = bg();
    visuals.panel_fill = panel();
    visuals.extreme_bg_color = log_bg();
    visuals.override_text_color = Some(cream());

    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, cream());
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(92, 68, 42);
    visuals.widgets.inactive.bg_stroke = card_stroke();
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, cream());

    visuals.widgets.hovered.bg_fill = Color32::from_rgb(118, 86, 48);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, brass());
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2, cream());
    visuals.widgets.hovered.expansion = 1.0;

    visuals.widgets.active.bg_fill = Color32::from_rgb(138, 96, 42);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, brass());
    visuals.widgets.active.fg_stroke = Stroke::new(1.3, cream());

    visuals.selection.bg_fill = brass().gamma_multiply(0.45);
    visuals.selection.stroke = Stroke::new(1.0, cream());
    visuals.window_corner_radius = CornerRadius::same(CARD_RADIUS as u8);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(4);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(4);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(4);
    visuals.widgets.active.corner_radius = CornerRadius::same(4);
    visuals.hyperlink_color = brass();
    ctx.set_visuals(visuals);
}

/// Outer walnut backdrop.
pub fn bg() -> Color32 {
    Color32::from_rgb(44, 29, 21)
}

/// Sidebar / header / footer wood.
pub fn panel() -> Color32 {
    Color32::from_rgb(56, 39, 30)
}

/// Parchment card surface.
pub fn card_fill_elevated() -> Color32 {
    Color32::from_rgb(245, 214, 145)
}

pub fn parchment() -> Color32 {
    card_fill_elevated()
}

pub fn log_bg() -> Color32 {
    Color32::from_rgb(18, 14, 12)
}

pub fn card_stroke() -> Stroke {
    Stroke::new(1.0, Color32::from_rgb(126, 98, 56))
}

pub fn brass() -> Color32 {
    Color32::from_rgb(196, 154, 78)
}

pub fn accent() -> Color32 {
    brass()
}

pub fn destructive() -> Color32 {
    Color32::from_rgb(156, 28, 24)
}

pub fn destructive_fill() -> Color32 {
    Color32::from_rgb(112, 36, 34)
}

pub fn success() -> Color32 {
    Color32::from_rgb(22, 104, 42)
}

pub fn warning() -> Color32 {
    Color32::from_rgb(156, 92, 12)
}

pub fn info() -> Color32 {
    Color32::from_rgb(72, 108, 132)
}

/// Secondary parchment text. Dark enough to stay readable on the gold fill.
pub fn muted() -> Color32 {
    Color32::from_rgb(62, 40, 22)
}

/// Primary parchment text.
pub fn body() -> Color32 {
    ink()
}

pub fn ink() -> Color32 {
    Color32::from_rgb(44, 28, 16)
}

pub fn cream() -> Color32 {
    Color32::from_rgb(238, 222, 192)
}

pub fn cream_muted() -> Color32 {
    Color32::from_rgb(228, 212, 182)
}

pub fn nav_active_fill() -> Color32 {
    Color32::from_rgb(118, 78, 28)
}

pub fn selection_fill() -> Color32 {
    Color32::from_rgba_unmultiplied(176, 136, 72, 70)
}

pub fn title_font() -> FontId {
    FontId::proportional(22.0)
}

pub fn subtitle_font() -> FontId {
    FontId::proportional(13.0)
}

pub fn section_font() -> FontId {
    FontId::proportional(13.0)
}

pub fn state_font() -> FontId {
    FontId::proportional(15.0)
}

pub fn metric_font() -> FontId {
    FontId::proportional(14.0)
}

pub fn mono_small() -> FontId {
    FontId::monospace(12.0)
}

pub fn state_color(state: purgatory_dev_runtime::ServerState) -> Color32 {
    use purgatory_dev_runtime::ServerState::*;
    match state {
        Ready => success(),
        Failed => destructive(),
        Stopped => destructive(),
        Degraded => Color32::from_rgb(196, 132, 40),
        _ => warning(),
    }
}

pub fn outcome_color(state: purgatory_dev_runtime::ValidationState) -> Color32 {
    use purgatory_dev_runtime::ValidationState::*;
    match state {
        Passed => success(),
        Failed | OrchestrationFailed => destructive(),
        Cancelled => Color32::from_rgb(150, 112, 56),
        Idle => muted(),
        _ => warning(),
    }
}

pub fn log_color(line: &str) -> Color32 {
    if line.contains("server |") {
        Color32::from_rgb(126, 196, 132)
    } else if line.contains("client |") {
        Color32::from_rgb(126, 184, 204)
    } else if line.contains("load |") {
        Color32::from_rgb(186, 156, 214)
    } else if line.contains("cargo |") {
        Color32::from_rgb(214, 196, 110)
    } else if line.to_ascii_lowercase().contains("fail")
        || line.to_ascii_lowercase().contains("error")
    {
        Color32::from_rgb(232, 112, 104)
    } else {
        cream()
    }
}

pub fn parchment_scope(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(ink());
    visuals.window_fill = input_fill();
    visuals.panel_fill = parchment();
    visuals.extreme_bg_color = input_fill();
    visuals.widgets.noninteractive.fg_stroke.color = ink();
    visuals.selection.stroke = Stroke::new(1.0, ink());
    style_inputs(visuals, input_fill(), ink());
}

pub fn wood_scope(ui: &mut egui::Ui) {
    let visuals = ui.visuals_mut();
    visuals.override_text_color = Some(cream());
    visuals.window_fill = Color32::from_rgb(42, 30, 22);
    visuals.panel_fill = panel();
    visuals.extreme_bg_color = Color32::from_rgb(42, 30, 22);
    visuals.widgets.noninteractive.fg_stroke.color = cream();
    visuals.selection.stroke = Stroke::new(1.0, cream());
    style_inputs(visuals, Color32::from_rgb(42, 30, 22), cream());
}

pub fn input_fill() -> Color32 {
    Color32::from_rgb(255, 236, 196)
}

fn style_inputs(visuals: &mut Visuals, fill: Color32, text: Color32) {
    visuals.widgets.inactive.bg_fill = fill;
    visuals.widgets.inactive.weak_bg_fill = fill;
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, text);
    visuals.widgets.hovered.bg_fill = fill;
    visuals.widgets.hovered.weak_bg_fill = fill;
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2, text);
    visuals.widgets.active.bg_fill = fill;
    visuals.widgets.active.weak_bg_fill = fill;
    visuals.widgets.active.fg_stroke = Stroke::new(1.2, text);
    visuals.widgets.open.bg_fill = fill;
    visuals.widgets.open.weak_bg_fill = fill;
    visuals.widgets.open.fg_stroke = Stroke::new(1.2, text);
    visuals.selection.stroke = Stroke::new(1.0, text);
}

pub fn log_scope(ui: &mut egui::Ui) {
    ui.visuals_mut().override_text_color = Some(cream());
    ui.visuals_mut().extreme_bg_color = log_bg();
    ui.visuals_mut().widgets.noninteractive.fg_stroke.color = cream();
}

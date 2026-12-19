//! Shared visual tokens for the Developer Hub (eframe).

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Stroke, Visuals,
};

use crate::assets;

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

/// Named [`FontFamily`] for Display titles / section headers.
pub const FAMILY_DISPLAY: &str = "PurgatoryDisplay-Regular";
/// Named [`FontFamily`] for UI Bold emphasis.
pub const FAMILY_UI_BOLD: &str = "PurgatoryUI-Bold";
/// Named [`FontFamily`] for UI Italic emphasis.
pub const FAMILY_UI_ITALIC: &str = "PurgatoryUI-Italic";
/// Named [`FontFamily`] for UI Bold Italic emphasis.
pub const FAMILY_UI_BOLD_ITALIC: &str = "PurgatoryUI-BoldItalic";

const FONT_KEY_DISPLAY: &str = "PurgatoryDisplay-Regular";
const FONT_KEY_UI_REGULAR: &str = "PurgatoryUI-Regular";
const FONT_KEY_UI_BOLD: &str = "PurgatoryUI-Bold";
const FONT_KEY_UI_ITALIC: &str = "PurgatoryUI-Italic";
const FONT_KEY_UI_BOLD_ITALIC: &str = "PurgatoryUI-BoldItalic";

pub fn apply(ctx: &egui::Context) {
    apply_fonts(ctx);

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

/// Install the Hub font pack: UI Regular on [`FontFamily::Proportional`], Display +
/// Bold/Italic/BoldItalic as named families, each followed by egui default fallbacks.
/// [`FontFamily::Monospace`] stays on Hack (and its defaults) for logs/console.
fn apply_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();

    fonts.font_data.insert(
        FONT_KEY_DISPLAY.to_owned(),
        Arc::new(FontData::from_static(assets::FONT_DISPLAY_REGULAR)),
    );
    fonts.font_data.insert(
        FONT_KEY_UI_REGULAR.to_owned(),
        Arc::new(FontData::from_static(assets::FONT_UI_REGULAR)),
    );
    fonts.font_data.insert(
        FONT_KEY_UI_BOLD.to_owned(),
        Arc::new(FontData::from_static(assets::FONT_UI_BOLD)),
    );
    fonts.font_data.insert(
        FONT_KEY_UI_ITALIC.to_owned(),
        Arc::new(FontData::from_static(assets::FONT_UI_ITALIC)),
    );
    fonts.font_data.insert(
        FONT_KEY_UI_BOLD_ITALIC.to_owned(),
        Arc::new(FontData::from_static(assets::FONT_UI_BOLD_ITALIC)),
    );

    let proportional_defaults = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    fonts.families.insert(
        FontFamily::Proportional,
        primary_then_fallbacks(FONT_KEY_UI_REGULAR, &proportional_defaults),
    );

    // Keep Monospace on egui defaults (Hack first). Do not promote PurgatoryUI here.

    let proportional_chain = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();

    fonts.families.insert(
        display_family(),
        primary_then_fallbacks(FONT_KEY_DISPLAY, &proportional_chain),
    );
    fonts.families.insert(
        ui_bold_family(),
        primary_then_fallbacks(FONT_KEY_UI_BOLD, &proportional_chain),
    );
    fonts.families.insert(
        ui_italic_family(),
        primary_then_fallbacks(FONT_KEY_UI_ITALIC, &proportional_chain),
    );
    fonts.families.insert(
        ui_bold_italic_family(),
        primary_then_fallbacks(FONT_KEY_UI_BOLD_ITALIC, &proportional_chain),
    );

    ctx.set_fonts(fonts);
}

fn primary_then_fallbacks(primary: &str, fallbacks: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(fallbacks.len() + 1);
    out.push(primary.to_owned());
    for name in fallbacks {
        if name.as_str() != primary {
            out.push(name.clone());
        }
    }
    out
}

#[must_use]
pub fn display_family() -> FontFamily {
    FontFamily::Name(FAMILY_DISPLAY.into())
}

#[must_use]
pub fn ui_bold_family() -> FontFamily {
    FontFamily::Name(FAMILY_UI_BOLD.into())
}

#[must_use]
pub fn ui_italic_family() -> FontFamily {
    FontFamily::Name(FAMILY_UI_ITALIC.into())
}

#[must_use]
pub fn ui_bold_italic_family() -> FontFamily {
    FontFamily::Name(FAMILY_UI_BOLD_ITALIC.into())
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
    FontId::new(22.0, display_family())
}

pub fn subtitle_font() -> FontId {
    FontId::proportional(13.0)
}

pub fn section_font() -> FontId {
    FontId::new(13.0, display_family())
}

/// Compact UI Regular for Hub chrome buttons (keeps Display off button faces).
pub fn button_font() -> FontId {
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

/// UI Bold at an explicit size (for emphasis labels that need the real Bold face).
#[must_use]
#[allow(dead_code)] // Hub emphasis API for RichText::font(...) call sites.
pub fn ui_bold_font(size: f32) -> FontId {
    FontId::new(size, ui_bold_family())
}

/// UI Italic at an explicit size.
#[must_use]
#[allow(dead_code)] // Hub emphasis API for RichText::font(...) call sites.
pub fn ui_italic_font(size: f32) -> FontId {
    FontId::new(size, ui_italic_family())
}

/// UI Bold Italic at an explicit size.
#[must_use]
#[allow(dead_code)] // Hub emphasis API for RichText::font(...) call sites.
pub fn ui_bold_italic_font(size: f32) -> FontId {
    FontId::new(size, ui_bold_italic_family())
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primary_then_fallbacks_puts_primary_first_without_dup() {
        let chain = primary_then_fallbacks(
            "PurgatoryUI-Regular",
            &[
                "Ubuntu-Light".to_owned(),
                "PurgatoryUI-Regular".to_owned(),
                "NotoEmoji-Regular".to_owned(),
            ],
        );
        assert_eq!(
            chain,
            vec![
                "PurgatoryUI-Regular".to_owned(),
                "Ubuntu-Light".to_owned(),
                "NotoEmoji-Regular".to_owned(),
            ]
        );
    }

    #[test]
    fn font_id_helpers_map_to_expected_families() {
        assert_eq!(title_font().family, display_family());
        assert_eq!(section_font().family, display_family());
        assert_eq!(button_font().family, FontFamily::Proportional);
        assert_eq!(subtitle_font().family, FontFamily::Proportional);
        assert_eq!(state_font().family, FontFamily::Proportional);
        assert_eq!(metric_font().family, FontFamily::Proportional);
        assert_eq!(mono_small().family, FontFamily::Monospace);
        assert_eq!(ui_bold_font(14.0).family, ui_bold_family());
        assert_eq!(ui_italic_font(14.0).family, ui_italic_family());
        assert_eq!(ui_bold_italic_font(14.0).family, ui_bold_italic_family());
    }
}

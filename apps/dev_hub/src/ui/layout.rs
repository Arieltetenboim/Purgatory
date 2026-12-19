//! Reusable Hub layout primitives (cards, page chrome, metrics, charts).

use eframe::egui::{self, Align, Color32, Layout, RichText, Sense, Stroke, Vec2};

use crate::assets::{self, ButtonKind, ButtonVisual, HubArt};
use crate::log_select::LogSelection;
use crate::navigation::NavIcon;
use crate::theme;

pub struct PageOutcome {
    pub command: Option<purgatory_dev_runtime::HubCommand>,
    pub navigate: Option<crate::navigation::HubPage>,
}

impl PageOutcome {
    pub fn none() -> Self {
        Self {
            command: None,
            navigate: None,
        }
    }

    pub fn command(cmd: purgatory_dev_runtime::HubCommand) -> Self {
        Self {
            command: Some(cmd),
            navigate: None,
        }
    }

    pub fn merge(&mut self, other: PageOutcome) {
        if other.command.is_some() {
            self.command = other.command;
        }
        if other.navigate.is_some() {
            self.navigate = other.navigate;
        }
    }
}

pub fn page_header(ui: &mut egui::Ui, title: &str, blurb: &str) {
    theme::wood_scope(ui);
    ui.add(
        egui::Label::new(
            RichText::new(title)
                .font(theme::title_font())
                .strong()
                .color(theme::cream()),
        )
        .wrap(),
    );
    if !blurb.is_empty() {
        ui.add_space(2.0);
        ui.add(
            egui::Label::new(
                RichText::new(blurb)
                    .font(theme::subtitle_font())
                    .color(theme::cream_muted()),
            )
            .wrap(),
        );
    }
    ui.add_space(theme::SECTION_GAP);
}

/// One row of a width-locked table.
///
/// Column widths are fractions of the current available width. A cell may host
/// another table. Content is clipped to its cell, and a wide child cannot make
/// the row wider than the width it was given.
pub struct TableRow<'a> {
    ui: &'a mut egui::Ui,
    gap: f32,
    widths: Vec<f32>,
    index: usize,
    origin: egui::Pos2,
    max_height: f32,
}

impl TableRow<'_> {
    pub fn cell(&mut self, add: impl FnOnce(&mut egui::Ui)) {
        if self.index >= self.widths.len() {
            return;
        }
        let width = self.widths[self.index];
        let x = self.origin.x
            + self.widths[..self.index].iter().sum::<f32>()
            + self.gap * self.index as f32;
        let cell_rect = egui::Rect::from_min_max(
            egui::pos2(x, self.origin.y),
            egui::pos2(
                x + width,
                self.ui.max_rect().bottom().max(self.origin.y + 1.0),
            ),
        );
        let mut child = self.ui.new_child(
            egui::UiBuilder::new()
                .max_rect(cell_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        child.set_width(width);
        child.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        let parent_clip = self.ui.clip_rect();
        child.set_clip_rect(egui::Rect::from_min_max(
            egui::pos2(x.max(parent_clip.left()), parent_clip.top()),
            egui::pos2((x + width).min(parent_clip.right()), parent_clip.bottom()),
        ));
        add(&mut child);
        self.max_height = self.max_height.max(child.min_rect().height());
        self.index += 1;
    }
}

/// Lay out one table row. `weights` are relative column widths and sum with `gap`
/// to the available width, never more.
pub fn table_row(
    ui: &mut egui::Ui,
    gap: f32,
    weights: &[f32],
    add: impl FnOnce(&mut TableRow<'_>),
) {
    let available = ui.available_width().max(0.0);
    let plan = plan_columns(available, gap, weights);
    let origin = ui.cursor().min;
    let mut row = TableRow {
        ui,
        gap: plan.gap,
        widths: plan.widths,
        index: 0,
        origin,
        max_height: 0.0,
    };
    add(&mut row);
    let height = row.max_height;
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(
        origin,
        egui::vec2(available, height),
    ));
}

/// Keep page content inside the scroll viewport width.
///
/// Later siblings keep that same width even if one child asks for more.
pub fn fit_viewport(ui: &mut egui::Ui, width: f32, add: impl FnOnce(&mut egui::Ui)) {
    let width = if width.is_finite() {
        width.max(0.0)
    } else {
        0.0
    };
    let top = ui.cursor().min;
    let max_rect = egui::Rect::from_min_max(
        top,
        egui::pos2(top.x + width, ui.max_rect().bottom().max(top.y)),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(max_rect)
            .layout(Layout::top_down(Align::Min)),
    );
    child.set_width(width);
    child.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
    let parent_clip = ui.clip_rect();
    child.set_clip_rect(egui::Rect::from_min_max(
        egui::pos2(top.x.max(parent_clip.left()), parent_clip.top()),
        egui::pos2(
            (top.x + width).min(parent_clip.right()),
            parent_clip.bottom(),
        ),
    ));
    add(&mut child);
    let height = child.min_rect().height();
    ui.advance_cursor_after_rect(egui::Rect::from_min_size(top, egui::vec2(width, height)));
}

/// Button that fills its table cell. The label is centered and ellipsizes
/// instead of growing the cell.
pub fn fill_button(ui: &mut egui::Ui, enabled: bool, button: HubButton) -> egui::Response {
    let width = ui.available_width().max(0.0);
    let height = theme::BTN_MIN_H.max(32.0);
    ui.allocate_ui_with_layout(
        Vec2::new(width, height),
        Layout::top_down(Align::Center),
        |ui| {
            let width = ui.available_width().max(0.0);
            ui.add(button.enabled(enabled).min_size(Vec2::new(width, height)))
        },
    )
    .inner
}

#[derive(Clone, Debug, PartialEq)]
pub struct ColumnPlan {
    pub gap: f32,
    pub widths: Vec<f32>,
}

pub fn plan_columns(available: f32, gap: f32, weights: &[f32]) -> ColumnPlan {
    let n = weights.len();
    if n == 0 {
        return ColumnPlan {
            gap: 0.0,
            widths: Vec::new(),
        };
    }
    let available = finite_nonneg(available);
    let mut gap = finite_nonneg(gap);
    if n == 1 {
        gap = 0.0;
    }
    let gaps = n - 1;
    let mut gap_total = gap * gaps as f32;
    if gaps > 0 && gap_total > available {
        gap = available / gaps as f32;
        gap_total = available;
    }
    let budget = (available - gap_total).max(0.0);
    let raw: Vec<f32> = weights.iter().copied().map(finite_nonneg).collect();
    let weight_sum = raw.iter().sum::<f32>();
    let mut widths = Vec::with_capacity(n);
    let mut used = 0.0;
    for (i, weight) in raw.iter().enumerate() {
        if i + 1 == n {
            widths.push((budget - used).max(0.0));
        } else {
            let share = if weight_sum <= f32::EPSILON {
                budget / n as f32
            } else {
                budget * weight / weight_sum
            };
            let width = share.floor().clamp(0.0, (budget - used).max(0.0));
            used += width;
            widths.push(width);
        }
    }
    ColumnPlan { gap, widths }
}

fn finite_nonneg(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

#[cfg(test)]
fn column_span(plan: &ColumnPlan) -> f32 {
    let gaps = plan.widths.len().saturating_sub(1) as f32 * plan.gap;
    plan.widths.iter().sum::<f32>() + gaps
}

pub fn chip(ui: &mut egui::Ui, text: &str) {
    chip_colored(
        ui,
        text,
        Color32::from_rgb(42, 30, 22),
        theme::brass(),
        theme::cream(),
    );
}

pub fn chip_colored(
    ui: &mut egui::Ui,
    text: &str,
    fill: Color32,
    stroke: Color32,
    text_color: Color32,
) {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0, stroke))
        .corner_radius(4.0)
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                RichText::new(text)
                    .font(theme::subtitle_font())
                    .color(text_color),
            );
        });
}

pub fn status_badge(ui: &mut egui::Ui, label: &str, color: Color32) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
        ui.painter().circle_filled(rect.center(), 3.5, color);
        ui.label(
            RichText::new(label)
                .color(color)
                .strong()
                .font(theme::section_font()),
        );
    });
}

pub fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32) {
    status_badge(ui, label, color);
}

pub fn kv_row(ui: &mut egui::Ui, key: &str, value: impl AsRef<str>) {
    metric_row(ui, key, value.as_ref(), true);
}

pub fn metric_row(ui: &mut egui::Ui, key: &str, value: &str, mono: bool) {
    table_row(ui, 6.0, &[0.42, 0.58], |row| {
        row.cell(|ui| {
            ui.add(
                egui::Label::new(
                    RichText::new(key)
                        .font(theme::subtitle_font())
                        .color(theme::muted()),
                )
                .truncate(),
            );
        });
        row.cell(|ui| {
            let mut text = RichText::new(value).color(theme::body()).strong();
            if mono {
                text = text.font(theme::mono_small());
            } else {
                text = text.font(theme::subtitle_font());
            }
            ui.add(
                egui::Label::new(text.color(theme::ink()))
                    .wrap()
                    .selectable(true),
            );
        });
    });
}

pub fn metric_flow(ui: &mut egui::Ui, pairs: &[(&str, &str, bool)]) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::new(16.0, 2.0);
        for (key, value, mono) in pairs {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                ui.label(
                    RichText::new(*key)
                        .font(theme::subtitle_font())
                        .color(theme::muted()),
                );
                let mut text = RichText::new(*value).color(theme::body()).strong();
                if *mono {
                    text = text.font(theme::mono_small());
                } else {
                    text = text.font(theme::subtitle_font());
                }
                ui.label(text);
            });
        }
    });
}

pub fn hub_card(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::InnerResponse<()> {
    framed_card(ui, icon, title, false, add_contents)
}

pub fn framed_card(
    ui: &mut egui::Ui,
    icon: &str,
    title: &str,
    foliage: bool,
    add_contents: impl FnOnce(&mut egui::Ui),
) -> egui::InnerResponse<()> {
    let pad = theme::CARD_PAD + theme::PANEL_DISPLAY_MARGIN * 0.45;
    let bg_id = ui.id().with(("hub_card_bg", title, icon));
    if let Some(rect) = ui.data(|data| data.get_temp::<egui::Rect>(bg_id)) {
        assets::paint_panel(ui, rect, true, foliage);
    } else {
        let preview =
            egui::Rect::from_min_size(ui.cursor().min, Vec2::new(ui.available_width(), 48.0));
        ui.painter().rect_filled(preview, 2.0, theme::parchment());
    }
    let inner = egui::Frame::new()
        .inner_margin(egui::Margin::same(pad as i8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            theme::parchment_scope(ui);
            module_title(ui, icon, title);
            add_contents(ui);
        });
    ui.data_mut(|data| data.insert_temp(bg_id, inner.response.rect));
    ui.ctx().request_repaint();
    inner
}

pub fn metric_tile(ui: &mut egui::Ui, label: &str, value: &str) {
    ui.vertical(|ui| {
        ui.colored_label(theme::muted(), label);
        ui.label(RichText::new(value).font(theme::metric_font()).strong());
    });
}

pub fn card(ui: &mut egui::Ui, title: &str, add_contents: impl FnOnce(&mut egui::Ui)) {
    let _ = hub_card(ui, "", title, add_contents);
}

pub fn module_title(ui: &mut egui::Ui, icon: &str, title: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if !icon.is_empty() {
            ui.label(RichText::new(icon).color(theme::muted()));
        }
        ui.label(
            RichText::new(title)
                .font(theme::section_font())
                .color(theme::ink())
                .strong(),
        );
    });
    ui.add_space(2.0);
}

#[derive(Clone)]
pub struct HubButton {
    label: String,
    kind: ButtonKind,
    min_size: Vec2,
    enabled: bool,
}

impl HubButton {
    pub fn min_size(mut self, size: Vec2) -> Self {
        self.min_size = size;
        self
    }

    /// Paint the authored disabled state without egui's extra 50% fade.
    /// Disabled button PNGs are already translucent; a second fade hides the label.
    pub fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }
}

impl egui::Widget for HubButton {
    fn ui(self, ui: &mut egui::Ui) -> egui::Response {
        let height = self.min_size.y.max(theme::BTN_MIN_H);
        let width = if self.min_size.x > 0.0 {
            self.min_size.x
        } else {
            ui.available_width().max(72.0)
        };
        let enabled = self.enabled && ui.is_enabled();
        let sense = if enabled {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(Vec2::new(width, height), sense);
        let visual = if !enabled {
            ButtonVisual::Disabled
        } else if response.is_pointer_button_down_on() {
            ButtonVisual::Pressed
        } else if response.hovered() {
            ButtonVisual::Hover
        } else {
            ButtonVisual::Normal
        };
        let art = HubArt::get(ui.ctx());
        if let Some(texture) = art.as_ref().and_then(|art| art.button(self.kind, visual)) {
            assets::paint_button_slice(ui.painter(), texture, rect);
        } else {
            let fill = match self.kind {
                ButtonKind::Primary => theme::brass(),
                ButtonKind::Secondary => theme::parchment(),
                ButtonKind::Danger => theme::destructive_fill(),
                ButtonKind::Dark => theme::panel(),
            };
            ui.painter().rect_filled(rect, 4.0, fill);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                rect.expand(1.0),
                3.0,
                Stroke::new(1.5, theme::brass()),
                egui::StrokeKind::Outside,
            );
        }
        let mut text_pos = rect.center();
        if visual == ButtonVisual::Pressed {
            text_pos.y += 1.0;
        }
        ui.painter().text(
            text_pos,
            egui::Align2::CENTER_CENTER,
            &self.label,
            theme::section_font(),
            assets::button_text_color(self.kind, visual),
        );
        if !enabled {
            response.on_hover_cursor(egui::CursorIcon::NotAllowed)
        } else {
            response.on_hover_cursor(egui::CursorIcon::PointingHand)
        }
    }
}

pub fn btn_primary(label: &str) -> HubButton {
    HubButton {
        label: label.to_owned(),
        kind: ButtonKind::Primary,
        min_size: Vec2::new(0.0, theme::BTN_MIN_H),
        enabled: true,
    }
}

pub fn btn_ghost(label: &str) -> HubButton {
    HubButton {
        label: label.to_owned(),
        kind: ButtonKind::Secondary,
        min_size: Vec2::new(0.0, theme::BTN_MIN_H),
        enabled: true,
    }
}

pub fn btn_dark(label: &str) -> HubButton {
    HubButton {
        label: label.to_owned(),
        kind: ButtonKind::Dark,
        min_size: Vec2::new(0.0, theme::BTN_MIN_H),
        enabled: true,
    }
}

pub fn btn_destructive(label: &str) -> HubButton {
    HubButton {
        label: label.to_owned(),
        kind: ButtonKind::Danger,
        min_size: Vec2::new(0.0, theme::BTN_MIN_H),
        enabled: true,
    }
}

pub fn nav_item(ui: &mut egui::Ui, selected: bool, icon: NavIcon, label: &str) -> egui::Response {
    let w = ui.available_width();
    let h = theme::SIDEBAR_ITEM_H;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect_filled(rect, 4.0, theme::nav_active_fill());
        let bar = egui::Rect::from_min_size(
            egui::pos2(rect.left(), rect.top() + 4.0),
            Vec2::new(3.0, h - 8.0),
        );
        painter.rect_filled(bar, 1.5, theme::brass());
    } else if resp.hovered() {
        painter.rect_filled(rect, 4.0, Color32::from_rgb(74, 52, 36));
    }

    let color = if selected {
        theme::cream()
    } else {
        theme::cream_muted()
    };
    let icon_rect = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 18.0, rect.center().y),
        Vec2::splat(18.0),
    );
    if HubArt::get(ui.ctx())
        .and_then(|art| art.atlas.clone())
        .is_some()
    {
        assets::paint_atlas_icon(painter, icon_rect, assets::nav_icon_index(icon));
    } else {
        paint_nav_icon(painter, icon_rect, icon, color);
    }

    painter.text(
        egui::pos2(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        theme::section_font(),
        color,
    );
    resp
}

fn paint_nav_icon(painter: &egui::Painter, rect: egui::Rect, icon: NavIcon, color: Color32) {
    let stroke = Stroke::new(1.2, color);
    let c = rect.center();
    let l = rect.left();
    let r = rect.right();
    let t = rect.top();
    let b = rect.bottom();

    match icon {
        NavIcon::Dashboard => {
            for row in 0..2 {
                for col in 0..2 {
                    painter.rect_stroke(
                        egui::Rect::from_min_size(
                            egui::pos2(l + 1.0 + col as f32 * 7.0, t + 1.0 + row as f32 * 7.0),
                            Vec2::splat(5.0),
                        ),
                        0.5,
                        stroke,
                        egui::StrokeKind::Inside,
                    );
                }
            }
        }
        NavIcon::Server => {
            for y in [t + 1.0, c.y - 1.5, b - 4.0] {
                painter.rect_stroke(
                    egui::Rect::from_min_max(egui::pos2(l + 1.0, y), egui::pos2(r - 1.0, y + 3.0)),
                    0.5,
                    stroke,
                    egui::StrokeKind::Inside,
                );
            }
        }
        NavIcon::Clients => {
            painter.rect_stroke(
                egui::Rect::from_min_max(
                    egui::pos2(l + 1.0, t + 1.0),
                    egui::pos2(c.x + 1.0, b - 3.0),
                ),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.rect_stroke(
                egui::Rect::from_min_max(
                    egui::pos2(c.x - 1.0, t + 4.0),
                    egui::pos2(r - 1.0, b - 1.0),
                ),
                1.0,
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        NavIcon::Validation => {
            painter.rect_stroke(rect.shrink(1.0), 1.0, stroke, egui::StrokeKind::Inside);
            painter.line_segment(
                [egui::pos2(l + 3.0, c.y), egui::pos2(c.x - 0.5, b - 3.0)],
                stroke,
            );
            painter.line_segment(
                [egui::pos2(c.x - 0.5, b - 3.0), egui::pos2(r - 2.0, t + 3.0)],
                stroke,
            );
        }
        NavIcon::Performance => {
            for (x, height) in [(l + 2.0, 4.0), (c.x, 8.0), (r - 2.0, 11.0)] {
                painter.line_segment(
                    [egui::pos2(x, b - 1.0), egui::pos2(x, b - 1.0 - height)],
                    Stroke::new(2.0, color),
                );
            }
        }
        NavIcon::PhaseStats => {
            painter.rect_stroke(rect.shrink(1.0), 1.0, stroke, egui::StrokeKind::Inside);
            painter.line_segment([egui::pos2(c.x, t + 1.0), egui::pos2(c.x, b - 1.0)], stroke);
            painter.line_segment([egui::pos2(l + 1.0, c.y), egui::pos2(r - 1.0, c.y)], stroke);
        }
        NavIcon::World => {
            painter.circle_stroke(c, 6.0, stroke);
            painter.line_segment([egui::pos2(c.x, t + 1.0), egui::pos2(c.x, b - 1.0)], stroke);
            painter.line_segment([egui::pos2(l + 1.0, c.y), egui::pos2(r - 1.0, c.y)], stroke);
        }
        NavIcon::Content => {
            painter.line_segment([egui::pos2(c.x, t + 1.0), egui::pos2(r - 1.0, c.y)], stroke);
            painter.line_segment([egui::pos2(r - 1.0, c.y), egui::pos2(c.x, b - 1.0)], stroke);
            painter.line_segment([egui::pos2(c.x, b - 1.0), egui::pos2(l + 1.0, c.y)], stroke);
            painter.line_segment([egui::pos2(l + 1.0, c.y), egui::pos2(c.x, t + 1.0)], stroke);
        }
        NavIcon::Diagnostics => {
            painter.circle_stroke(c, 6.0, stroke);
            painter.line_segment(
                [egui::pos2(c.x, t + 3.0), egui::pos2(c.x, c.y + 1.0)],
                stroke,
            );
            painter.circle_filled(egui::pos2(c.x, b - 3.0), 1.0, color);
        }
        NavIcon::Database => {
            painter.rect_stroke(
                egui::Rect::from_min_max(
                    egui::pos2(l + 2.0, t + 2.0),
                    egui::pos2(r - 2.0, b - 2.0),
                ),
                2.0,
                stroke,
                egui::StrokeKind::Inside,
            );
            painter.line_segment(
                [
                    egui::pos2(l + 2.0, c.y - 2.0),
                    egui::pos2(r - 2.0, c.y - 2.0),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(l + 2.0, c.y + 2.0),
                    egui::pos2(r - 2.0, c.y + 2.0),
                ],
                stroke,
            );
        }
        NavIcon::Logs => {
            for y in [t + 3.0, c.y, b - 3.0] {
                painter.line_segment([egui::pos2(l + 1.0, y), egui::pos2(r - 1.0, y)], stroke);
            }
        }
        NavIcon::Settings => {
            painter.circle_stroke(c, 4.0, stroke);
            painter.circle_filled(c, 1.3, color);
            for (dx, dy) in [(0.0, -6.0), (6.0, 0.0), (0.0, 6.0), (-6.0, 0.0)] {
                painter.line_segment(
                    [
                        egui::pos2(c.x + dx * 0.65, c.y + dy * 0.65),
                        egui::pos2(c.x + dx, c.y + dy),
                    ],
                    stroke,
                );
            }
        }
    }
}

pub fn format_secs(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "—".into();
    }
    let total = secs.round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

pub fn format_ms(v: f64) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    format!("{v:.2} ms")
}

pub fn format_mb(v: f64) -> String {
    if !v.is_finite() {
        return "—".into();
    }
    format!("{v:.1} MiB")
}

pub fn copy_requested(ui: &egui::Ui) -> bool {
    ui.input(|input| {
        input
            .events
            .iter()
            .any(|event| matches!(event, egui::Event::Copy))
            || (input.key_pressed(egui::Key::C)
                && (input.modifiers.command || input.modifiers.ctrl))
    })
}

pub fn selectable_log_rows(ui: &mut egui::Ui, id_salt: &str, lines: &[String]) {
    theme::log_scope(ui);
    let sel_id = egui::Id::new(format!("{id_salt}_row_selection"));
    let mut selection = ui
        .ctx()
        .data_mut(|data| data.get_temp::<LogSelection>(sel_id).unwrap_or_default());
    selection.sync_lines(lines);

    if !selection.selected.is_empty() && copy_requested(ui) {
        ui.ctx().copy_text(selection.selected_text(lines));
    }

    ui.horizontal(|ui| {
        let enabled = !selection.selected.is_empty();
        if ui
            .add(btn_dark("Copy Selected").enabled(enabled))
            .on_hover_text("Copy the selected log rows. Ctrl+C does the same.")
            .clicked()
        {
            ui.ctx().copy_text(selection.selected_text(lines));
        }
        ui.colored_label(
            theme::cream_muted(),
            "Click, Ctrl+Click, or Shift+Click to select rows.",
        );
    });
    ui.add_space(4.0);

    for (index, line) in lines.iter().enumerate() {
        let selected = selection.selected.contains(&index);
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width().max(0.0), 18.0),
            Sense::click(),
        );
        if selected {
            ui.painter().rect_filled(rect, 0.0, theme::selection_fill());
            ui.painter().rect_stroke(
                rect,
                0.0,
                Stroke::new(1.0, theme::brass()),
                egui::StrokeKind::Inside,
            );
        }
        ui.painter().text(
            egui::pos2(rect.left() + 4.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            line,
            theme::mono_small(),
            theme::log_color(line),
        );
        if response.clicked() {
            let (ctrl, shift) = ui.input(|input| {
                (
                    input.modifiers.command || input.modifiers.ctrl,
                    input.modifiers.shift,
                )
            });
            selection.click(index, ctrl, shift, lines.len());
        }
    }

    ui.ctx()
        .data_mut(|data| data.insert_temp(sel_id, selection));
}

pub fn log_scroll_view(
    ui: &mut egui::Ui,
    id_salt: &str,
    lines: &[String],
    empty: &str,
    max_height: f32,
) {
    let height = max_height.max(96.0);
    egui::Frame::new()
        .fill(theme::log_bg())
        .stroke(theme::card_stroke())
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            theme::log_scope(ui);
            egui::ScrollArea::both()
                .id_salt(id_salt)
                .max_height(height)
                .min_scrolled_height((height * 0.75).min(height))
                .auto_shrink([false, false])
                .stick_to_bottom(true)
                .show(ui, |ui| {
                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                    if lines.is_empty() {
                        ui.colored_label(theme::cream_muted(), empty);
                        return;
                    }
                    selectable_log_rows(ui, id_salt, lines);
                });
        });
}

pub fn log_panel(
    ui: &mut egui::Ui,
    id_salt: &str,
    lines: &[String],
    empty: &str,
    max_height: f32,
    hint: &str,
) -> bool {
    let mut clear = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 8.0;
        if !hint.is_empty() {
            ui.colored_label(
                theme::muted(),
                RichText::new(hint).font(theme::subtitle_font()),
            );
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(btn_dark("Clear")).clicked() {
                clear = true;
            }
        });
    });
    ui.add_space(2.0);
    log_scroll_view(ui, id_salt, lines, empty, max_height);
    clear
}

pub fn bounded_log_panel(ui: &mut egui::Ui, id_salt: &str, lines: &[String], empty: &str) -> bool {
    log_panel(
        ui,
        id_salt,
        lines,
        empty,
        theme::LOG_VIEW_HEIGHT,
        "scroll ↕↔ for long lines",
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ChartSeries {
    Connected,
    TickMean,
}

impl ChartSeries {
    pub fn label(self) -> &'static str {
        match self {
            Self::Connected => "connected bots",
            Self::TickMean => "tick work mean (ms)",
        }
    }
}

pub fn metrics_chart(
    ui: &mut egui::Ui,
    id_salt: &str,
    series: &purgatory_dev_runtime::MetricsSeries,
    selected: &mut ChartSeries,
) {
    ui.horizontal(|ui| {
        ui.label("Series");
        egui::ComboBox::from_id_salt(format!("{id_salt}_series"))
            .selected_text(selected.label())
            .show_ui(ui, |ui| {
                ui.selectable_value(
                    selected,
                    ChartSeries::Connected,
                    ChartSeries::Connected.label(),
                );
                ui.selectable_value(
                    selected,
                    ChartSeries::TickMean,
                    ChartSeries::TickMean.label(),
                );
            });
    });
    if !series.available || series.samples.is_empty() {
        ui.colored_label(
            theme::muted(),
            "No metrics.csv samples yet (harness writes ~1 Hz).",
        );
        return;
    }
    let samples = &series.samples;
    let values: Vec<(f64, f64)> = samples
        .iter()
        .filter_map(|s| {
            let v = match *selected {
                ChartSeries::Connected => Some(s.connected_bots),
                ChartSeries::TickMean => s.tick_work_mean_ms,
            }?;
            v.is_finite().then_some((s.elapsed_secs, v))
        })
        .collect();
    if values.is_empty() {
        ui.colored_label(
            theme::muted(),
            "Selected series has no numeric samples yet.",
        );
        return;
    }
    let min_v = values.iter().map(|(_, v)| *v).fold(f64::INFINITY, f64::min);
    let max_v = values
        .iter()
        .map(|(_, v)| *v)
        .fold(f64::NEG_INFINITY, f64::max);
    let pad_v =
        ((max_v - min_v).abs() * 0.08).max(if matches!(*selected, ChartSeries::Connected) {
            0.5
        } else {
            0.05
        });
    let axis_min = (min_v - pad_v).max(0.0);
    let axis_max = max_v + pad_v;
    let t0 = values.first().map(|(t, _)| *t).unwrap_or(0.0);
    let t1 = values.last().map(|(t, _)| *t).unwrap_or(t0);
    let cur = values.last().map(|(_, v)| *v).unwrap_or(0.0);
    ui.horizontal(|ui| {
        ui.label(format!("now {}", format_series_value(*selected, cur)));
        ui.separator();
        ui.colored_label(
            theme::muted(),
            format!(
                "min {}   max {}   x: {} → {}",
                format_series_value(*selected, min_v),
                format_series_value(*selected, max_v),
                format_secs(t0),
                format_secs(t1)
            ),
        );
    });

    let height = theme::CHART_HEIGHT.min(ui.available_height().max(80.0));
    let (rect, _resp) =
        ui.allocate_exact_size(Vec2::new(ui.available_width(), height), Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, theme::log_bg());
    painter.rect_stroke(rect, 4.0, theme::card_stroke(), egui::StrokeKind::Inside);
    let left_axis = 52.0;
    let bottom_axis = 22.0;
    let top_pad = 8.0;
    let right_pad = 10.0;
    let plot = egui::Rect::from_min_max(
        egui::pos2(rect.left() + left_axis, rect.top() + top_pad),
        egui::pos2(rect.right() - right_pad, rect.bottom() - bottom_axis),
    );
    if plot.width() < 8.0 || plot.height() < 8.0 {
        return;
    }
    let span_v = (axis_max - axis_min).abs().max(1e-6);
    let span_t = (t1 - t0).abs().max(1e-6);
    let grid = Color32::from_rgb(45, 50, 58);
    let axis = theme::cream_muted();
    let font = theme::mono_small();
    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let y = plot.bottom() - frac * plot.height();
        painter.line_segment(
            [egui::pos2(plot.left(), y), egui::pos2(plot.right(), y)],
            Stroke::new(1.0, grid),
        );
        let v = axis_min + f64::from(frac) * span_v;
        painter.text(
            egui::pos2(plot.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format_axis_value(*selected, v),
            font.clone(),
            axis,
        );
    }
    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let x = plot.left() + frac * plot.width();
        painter.line_segment(
            [egui::pos2(x, plot.top()), egui::pos2(x, plot.bottom())],
            Stroke::new(1.0, grid),
        );
        let t = t0 + f64::from(frac) * span_t;
        painter.text(
            egui::pos2(x, plot.bottom() + 4.0),
            egui::Align2::CENTER_TOP,
            format_secs(t),
            font.clone(),
            axis,
        );
    }
    painter.line_segment(
        [
            egui::pos2(plot.left(), plot.top()),
            egui::pos2(plot.left(), plot.bottom()),
        ],
        Stroke::new(1.0, axis),
    );
    painter.line_segment(
        [
            egui::pos2(plot.left(), plot.bottom()),
            egui::pos2(plot.right(), plot.bottom()),
        ],
        Stroke::new(1.0, axis),
    );
    let mut points = Vec::with_capacity(values.len());
    for (t, v) in &values {
        let tx = ((*t - t0) / span_t) as f32;
        let vy = ((*v - axis_min) / span_v) as f32;
        points.push(egui::pos2(
            plot.left() + tx * plot.width(),
            plot.bottom() - vy * plot.height(),
        ));
    }
    if points.len() >= 2 {
        painter.add(egui::Shape::line(points, Stroke::new(1.8, theme::accent())));
    } else if let Some(p) = points.first() {
        painter.circle_filled(*p, 3.0, theme::accent());
    }
}

fn format_axis_value(series: ChartSeries, v: f64) -> String {
    match series {
        ChartSeries::Connected => format!("{v:.0}"),
        ChartSeries::TickMean => format!("{v:.2}"),
    }
}

fn format_series_value(series: ChartSeries, v: f64) -> String {
    match series {
        ChartSeries::Connected => format!("{v:.0}"),
        ChartSeries::TickMean => format_ms(v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_secs_mmss() {
        assert_eq!(format_secs(65.2), "01:05");
        assert_eq!(format_secs(0.0), "00:00");
    }

    #[test]
    fn column_plan_fills_available_width_without_overflow() {
        let cases = [
            (1000.0, 12.0, &[1.0, 1.0, 1.0][..]),
            (640.0, 8.0, &[1.38, 1.0][..]),
            (320.0, 8.0, &[1.0, 1.0, 1.0][..]),
            (90.0, 40.0, &[1.0, 1.0, 1.0][..]),
            (200.0, 0.0, &[1.0][..]),
            (0.0, 8.0, &[1.0, 2.0][..]),
        ];
        for (available, gap, weights) in cases {
            let plan = plan_columns(available, gap, weights);
            let span = column_span(&plan);
            assert!(
                span <= available + 0.05,
                "span {span} exceeds {available} for {weights:?}"
            );
            assert!(
                (span - available).abs() < 0.05,
                "span {span} does not fill {available}"
            );
            assert_eq!(plan.widths.len(), weights.len());
        }
    }

    #[test]
    fn nested_columns_stay_inside_the_outer_cell() {
        let outer = plan_columns(1016.0, 12.0, &[1.0, 1.0, 1.0]);
        for cell in outer.widths {
            let inner = plan_columns(cell, 8.0, &[1.0, 1.0, 1.0]);
            assert!(column_span(&inner) <= cell + 0.05);
        }
    }
}

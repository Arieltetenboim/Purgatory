use eframe::egui::{self, Vec2};

use crate::log_select::LogSelection;
use crate::theme;
use crate::ui::layout::{btn_dark, btn_ghost, copy_requested, fill_button, table_row};

/// Shared selectable, color-tagged, vertically resizable Hub log console.
/// Returns true when Clear is clicked.
pub fn show(
    ui: &mut egui::Ui,
    id_salt: &str,
    lines: &[String],
    default_kind: &'static str,
    empty: &str,
) -> bool {
    let mut clear = false;
    let auto_scroll_id = egui::Id::new(format!("{id_salt}_auto_scroll"));
    let mut auto_scroll = ui
        .ctx()
        .data_mut(|data| data.get_temp::<bool>(auto_scroll_id).unwrap_or(true));
    let display_lines = decorate_lines(lines, default_kind);

    table_row(ui, 8.0, &[1.0, 0.7, 0.7, 0.7], |row| {
        row.cell(|ui| {
            if ui.checkbox(&mut auto_scroll, "Auto-scroll").changed() {
                ui.ctx()
                    .data_mut(|data| data.insert_temp(auto_scroll_id, auto_scroll));
            }
        });
        row.cell(|ui| {
            if fill_button(ui, !lines.is_empty(), btn_ghost("Copy"))
                .on_hover_text("Copy the entire visible log to the clipboard.")
                .clicked()
            {
                ui.ctx().copy_text(display_lines.join("\n"));
            }
        });
        row.cell(|ui| {
            let sel_id = egui::Id::new(format!("{id_salt}_row_selection"));
            let selection = ui
                .ctx()
                .data(|data| data.get_temp::<LogSelection>(sel_id).unwrap_or_default());
            if fill_button(
                ui,
                !selection.selected.is_empty(),
                btn_dark("Copy Selected"),
            )
            .on_hover_text("Copy only the selected log rows.")
            .clicked()
            {
                ui.ctx().copy_text(selection.selected_text(&display_lines));
            }
        });
        row.cell(|ui| {
            if fill_button(ui, true, btn_ghost("Clear")).clicked() {
                clear = true;
            }
        });
    });
    ui.add_space(5.0);

    let full_width = ui.available_width();
    egui::Resize::default()
        .id_salt(format!("{id_salt}_resize"))
        .default_size(Vec2::new(full_width, 260.0))
        .min_width(full_width)
        .max_width(full_width)
        .min_height(150.0)
        .max_height(480.0)
        .show(ui, |ui| {
            ui.set_min_width(full_width);
            ui.set_max_width(full_width);
            egui::Frame::new()
                .fill(theme::log_bg())
                .stroke(theme::card_stroke())
                .corner_radius(4.0)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    theme::log_scope(ui);
                    if display_lines.is_empty() {
                        ui.colored_label(theme::cream_muted(), empty);
                        return;
                    }

                    egui::ScrollArea::vertical()
                        .id_salt(format!("{id_salt}_scroll"))
                        .auto_shrink([false, false])
                        .stick_to_bottom(auto_scroll)
                        .show(ui, |ui| {
                            paint_selectable_rows(ui, id_salt, &display_lines);
                        });
                });
        });

    clear
}

fn paint_selectable_rows(ui: &mut egui::Ui, id_salt: &str, lines: &[String]) {
    let sel_id = egui::Id::new(format!("{id_salt}_row_selection"));
    let mut selection = ui
        .ctx()
        .data_mut(|data| data.get_temp::<LogSelection>(sel_id).unwrap_or_default());
    selection.sync_lines(lines);

    if !selection.selected.is_empty() && copy_requested(ui) {
        ui.ctx().copy_text(selection.selected_text(lines));
    }

    for (index, line) in lines.iter().enumerate() {
        let selected = selection.selected.contains(&index);
        let (rect, response) = ui.allocate_exact_size(
            Vec2::new(ui.available_width().max(0.0), 18.0),
            egui::Sense::click(),
        );
        if selected {
            ui.painter().rect_filled(rect, 0.0, theme::selection_fill());
            ui.painter().rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, theme::brass()),
                egui::StrokeKind::Inside,
            );
        }
        paint_colored_line(ui, rect, line);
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

fn paint_colored_line(ui: &egui::Ui, rect: egui::Rect, line: &str) {
    let font = theme::mono_small();
    let mut x = rect.left() + 4.0;
    let y = rect.center().y;
    let (stamp, rest) = split_timestamp(line);
    let rest = rest.trim_start();
    if !stamp.is_empty() {
        let galley =
            ui.painter()
                .layout_no_wrap(stamp.to_owned(), font.clone(), theme::cream_muted());
        ui.painter().galley(
            egui::pos2(x, y - galley.size().y * 0.5),
            galley.clone(),
            theme::cream_muted(),
        );
        x += galley.size().x + 8.0;
    }
    if let Some(end) = rest.find(']')
        && rest.starts_with('[')
    {
        let tag = &rest[..=end];
        let galley = ui
            .painter()
            .layout_no_wrap(tag.to_owned(), font.clone(), tag_color(tag));
        ui.painter().galley(
            egui::pos2(x, y - galley.size().y * 0.5),
            galley.clone(),
            tag_color(tag),
        );
        x += galley.size().x;
        let message = &rest[end + 1..];
        ui.painter().text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            message,
            font,
            theme::cream(),
        );
    } else {
        ui.painter().text(
            egui::pos2(x, y),
            egui::Align2::LEFT_CENTER,
            rest,
            font,
            theme::cream(),
        );
    }
}

fn decorate_lines(lines: &[String], default_kind: &'static str) -> Vec<String> {
    lines
        .iter()
        .map(|line| {
            let clean = strip_ansi(line);
            let (stamp, message) = split_timestamp(&clean);
            let kind = classify(message, default_kind);
            if stamp.is_empty() {
                format!("[{kind}] {message}")
            } else {
                format!("{stamp}  [{kind}] {message}")
            }
        })
        .collect()
}

fn split_timestamp(line: &str) -> (&str, &str) {
    if line.len() >= 8 {
        let bytes = line.as_bytes();
        if bytes.get(2) == Some(&b':') && bytes.get(5) == Some(&b':') {
            return (&line[..8], line[8..].trim_start());
        }
    }
    ("", line)
}

fn classify(message: &str, default_kind: &'static str) -> &'static str {
    let lower = message.trim_start().to_ascii_lowercase();

    if default_kind == "GATE" {
        if lower.starts_with("error:")
            || lower.starts_with("error[")
            || lower.contains("test result: failed")
            || lower.contains("could not compile")
            || lower.contains("quality gate failed")
        {
            return "ERROR";
        }
        if lower.starts_with("warning:") {
            return "WARN";
        }
        return "GATE";
    }

    if lower.contains("fail") || lower.contains("error") || lower.contains("panic") {
        "ERROR"
    } else if lower.contains("warn") || lower.contains("degraded") || lower.contains("not running")
    {
        "WARN"
    } else if lower.contains("build")
        || lower.contains("rebuild")
        || lower.contains("cargo")
        || lower.contains("compil")
    {
        "BUILD"
    } else if lower.contains("client") {
        "CLIENT"
    } else if lower.contains("server") || lower.contains("probe") || lower.contains("listener") {
        "SERVER"
    } else if lower.contains("load") {
        "LOAD"
    } else {
        default_kind
    }
}

fn strip_ansi(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1b && bytes.get(i + 1) == Some(&b'[') {
            i += 2;
            while i < bytes.len() {
                let b = bytes[i];
                i += 1;
                if (0x40..=0x7e).contains(&b) {
                    break;
                }
            }
            continue;
        }
        let ch = input[i..].chars().next().expect("valid utf-8 boundary");
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn tag_color(tag: &str) -> egui::Color32 {
    match tag {
        "[ERROR]" => Color32Ext::error(),
        "[WARN]" => theme::warning(),
        "[BUILD]" => theme::brass(),
        "[SERVER]" => Color32Ext::server(),
        "[CLIENT]" => Color32Ext::client(),
        "[LOAD]" => theme::warning(),
        "[GATE]" => theme::brass(),
        _ => theme::cream_muted(),
    }
}

struct Color32Ext;
impl Color32Ext {
    fn error() -> egui::Color32 {
        egui::Color32::from_rgb(232, 112, 104)
    }
    fn server() -> egui::Color32 {
        egui::Color32::from_rgb(126, 196, 132)
    }
    fn client() -> egui::Color32 {
        egui::Color32::from_rgb(126, 184, 204)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_classifier_keeps_useful_tags() {
        assert_eq!(classify("server ready", "INFO"), "SERVER");
        assert_eq!(classify("cargo build", "INFO"), "BUILD");
        assert_eq!(classify("warning: slow", "INFO"), "WARN");
    }

    #[test]
    fn gate_source_diff_words_are_not_false_errors() {
        assert_eq!(classify("if lower.contains(\"error\") {", "GATE"), "GATE");
        assert_eq!(classify("error: could not compile `x`", "GATE"), "ERROR");
        assert_eq!(classify("warning: unused import", "GATE"), "WARN");
    }

    #[test]
    fn ansi_is_removed_before_display() {
        assert_eq!(strip_ansi("\u{1b}[31merror\u{1b}[0m"), "error");
    }
}

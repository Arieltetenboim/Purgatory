//! TextBox V1: shared single-line editor modes, policies, skins, and drawing.
#![allow(dead_code)]
#![allow(clippy::too_many_arguments)]
#![allow(clippy::collapsible_if)]
#![allow(clippy::derivable_impls)]
#![allow(clippy::manual_is_multiple_of)]

use std::time::Instant;

use winit::keyboard::{Key, NamedKey};

use crate::platform_clipboard::UiClipboard;
use crate::renderer::text::{
    TextBlock, TextCaretBoundaries, TextContent, TextStyle, measure_caret_boundaries,
};
use crate::renderer::{TextAlignment, UiRect, UiTexturedQuad};
use crate::ui_controls::{UiTextInput, UiTextMetrics, UiTextNav};
use crate::ui_panel::{ScreenRect, compose_nine_slice_with_borders};
use crate::ui_v2::{UiV2Image, UiV2NineSlice};

pub(crate) const UI_TEXTBOX_DEFAULT_LIMIT: usize = 32;
const UNDO_CAP: usize = 64;
const DOUBLE_CLICK_MS: u128 = 400;
const CARET_BLINK_MS: u128 = 530;
const PASSWORD_MASK: char = '\u{2022}';
const TEXT_SLATE: [f32; 4] = [0.208, 0.286, 0.325, 1.0];
const PLACEHOLDER: [f32; 4] = [0.208, 0.286, 0.325, 0.45];
const SELECTION: [f32; 4] = [0.55, 0.72, 0.88, 0.55];
const CARET_COLOR: [f32; 4] = [0.208, 0.286, 0.325, 1.0];
const READONLY_TEXT: [f32; 4] = [0.208, 0.286, 0.325, 0.70];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiTextMode {
    Text,
    Password,
    Integer {
        allow_negative: bool,
    },
    Decimal {
        allow_negative: bool,
        max_fraction_digits: Option<u8>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiTextBoxStyle {
    Ui,
    Gameplay,
    Setting,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiTextBoxVisual {
    Normal,
    Hover,
    Focused,
    Invalid,
    Disabled,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiTextKeyOutcome {
    Ignored,
    Handled,
    Commit,
    Cancel,
    FocusNext,
    FocusPrev,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UiTextEditPolicy {
    pub mode: UiTextMode,
    pub max_chars: usize,
    pub accept: fn(char) -> bool,
    pub enabled: bool,
    pub read_only: bool,
    pub invalid: bool,
}

impl Default for UiTextEditPolicy {
    fn default() -> Self {
        Self {
            mode: UiTextMode::Text,
            max_chars: UI_TEXTBOX_DEFAULT_LIMIT,
            accept: accept_any_printable,
            enabled: true,
            read_only: false,
            invalid: false,
        }
    }
}

pub(crate) fn accept_any_printable(ch: char) -> bool {
    !ch.is_control()
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UiTextBoxSkin {
    pub normal: UiV2NineSlice,
    pub hover: UiV2NineSlice,
    pub focused: UiV2NineSlice,
    pub invalid: UiV2NineSlice,
    pub disabled: UiV2NineSlice,
}

impl UiTextBoxSkin {
    pub(crate) fn asset(self, visual: UiTextBoxVisual) -> UiV2NineSlice {
        match visual {
            UiTextBoxVisual::Normal => self.normal,
            UiTextBoxVisual::Hover => self.hover,
            UiTextBoxVisual::Focused => self.focused,
            UiTextBoxVisual::Invalid => self.invalid,
            UiTextBoxVisual::Disabled => self.disabled,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UiTextBoxIcons {
    pub eye: UiV2Image,
    pub eye_off: UiV2Image,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct UiTextBoxProfile {
    pub style: UiTextBoxStyle,
    pub height: f32,
    pub font: f32,
    pub pad_x: f32,
    pub slice_ltrb: [f32; 4],
}

impl UiTextBoxProfile {
    pub(crate) fn for_style(style: UiTextBoxStyle) -> Self {
        match style {
            UiTextBoxStyle::Ui => Self {
                style,
                height: 46.0,
                font: 18.0,
                pad_x: 12.0,
                slice_ltrb: [9.0; 4],
            },
            UiTextBoxStyle::Gameplay => Self {
                style,
                height: 28.0,
                font: 14.0,
                pad_x: 7.0,
                slice_ltrb: [5.0; 4],
            },
            UiTextBoxStyle::Setting => Self {
                style,
                height: 24.0,
                font: 13.0,
                pad_x: 5.0,
                slice_ltrb: [4.0; 4],
            },
        }
    }
    pub(crate) fn manifest_prefix(self) -> &'static str {
        match self.style {
            UiTextBoxStyle::Ui => "textbox_ui",
            UiTextBoxStyle::Gameplay => "textbox_gameplay",
            UiTextBoxStyle::Setting => "textbox_setting",
        }
    }
}

pub(crate) fn textbox_visual(
    enabled: bool,
    invalid: bool,
    focused: bool,
    hovered: bool,
) -> UiTextBoxVisual {
    if !enabled {
        UiTextBoxVisual::Disabled
    } else if invalid {
        UiTextBoxVisual::Invalid
    } else if focused {
        UiTextBoxVisual::Focused
    } else if hovered {
        UiTextBoxVisual::Hover
    } else {
        UiTextBoxVisual::Normal
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct UiTextBoxState {
    pub input: UiTextInput,
    undo: Vec<String>,
    redo: Vec<String>,
    pre_edit: Option<String>,
    last_click: Option<(Instant, usize)>,
    focused_at: Option<Instant>,
    password_revealed: bool,
}

impl UiTextBoxState {
    pub(crate) fn is_focused(&self) -> bool {
        self.input.is_focused()
    }
    pub(crate) fn is_dragging(&self) -> bool {
        self.input.is_dragging()
    }
    pub(crate) fn caret(&self) -> usize {
        self.input.caret()
    }
    pub(crate) fn scroll(&self) -> f32 {
        self.input.scroll()
    }
    pub(crate) fn selection(&self) -> Option<(usize, usize)> {
        self.input.selection()
    }
    pub(crate) fn password_revealed(&self) -> bool {
        self.password_revealed
    }
    pub(crate) fn set_password_revealed(&mut self, revealed: bool) {
        self.password_revealed = revealed;
    }
    pub(crate) fn toggle_password_reveal(&mut self) {
        self.password_revealed = !self.password_revealed;
    }
    pub(crate) fn caret_visible(&self, now: Instant) -> bool {
        let Some(started) = self.focused_at else {
            return false;
        };
        self.input.is_focused()
            && (now.duration_since(started).as_millis() / CARET_BLINK_MS) % 2 == 0
    }
    pub(crate) fn blur(&mut self) {
        self.input.blur();
        self.focused_at = None;
        self.password_revealed = false;
        self.pre_edit = None;
    }
    pub(crate) fn end_drag(&mut self) {
        self.input.end_drag();
    }
    pub(crate) fn clear_sensitive(&mut self) {
        self.undo.clear();
        self.redo.clear();
        self.pre_edit = None;
        self.password_revealed = false;
        self.last_click = None;
        self.focused_at = None;
    }
    pub(crate) fn display_value(&self, value: &str, policy: UiTextEditPolicy) -> String {
        if matches!(policy.mode, UiTextMode::Password) && !self.password_revealed {
            PASSWORD_MASK.to_string().repeat(value.chars().count())
        } else {
            value.to_owned()
        }
    }

    pub(crate) fn apply_press(
        &mut self,
        inside: bool,
        local_x: f32,
        value: &str,
        metrics: UiTextMetrics,
        policy: UiTextEditPolicy,
        now: Instant,
    ) -> bool {
        if !policy.enabled {
            self.blur();
            return false;
        }
        if !inside {
            self.blur();
            return false;
        }
        let display = self.display_value(value, policy);
        let was = self.input.is_focused();
        if !self.input.apply_press(true, local_x, &display, metrics) {
            return false;
        }
        if !was {
            self.pre_edit = Some(value.to_owned());
            self.focused_at = Some(now);
            if matches!(policy.mode, UiTextMode::Password) {
                self.password_revealed = false;
            }
        }
        if let Some((prev_at, prev_caret)) = self.last_click
            && now.duration_since(prev_at).as_millis() <= DOUBLE_CLICK_MS
            && prev_caret.abs_diff(self.input.caret()) <= 1
        {
            let c = self.input.caret().min(value.chars().count());
            self.input
                .set_selection(word_left(value, c), word_right(value, c));
            self.last_click = None;
            self.input.end_drag();
            self.follow_display(value, metrics, policy);
            return true;
        }
        self.last_click = Some((now, self.input.caret()));
        true
    }

    pub(crate) fn apply_drag(
        &mut self,
        local_x: f32,
        value: &str,
        metrics: UiTextMetrics,
        policy: UiTextEditPolicy,
    ) -> bool {
        if !policy.enabled {
            return false;
        }
        let display = self.display_value(value, policy);
        self.input.apply_drag(local_x, &display, metrics)
    }

    pub(crate) fn apply_key(
        &mut self,
        value: &mut String,
        key: &Key,
        text: Option<&str>,
        repeat: bool,
        nav: UiTextNav,
        metrics: UiTextMetrics,
        policy: UiTextEditPolicy,
        clipboard: Option<&mut dyn UiClipboard>,
    ) -> UiTextKeyOutcome {
        if !self.input.is_focused() || !policy.enabled {
            return UiTextKeyOutcome::Ignored;
        }
        self.input.clamp_to(value);
        match key {
            Key::Named(NamedKey::Escape) if !repeat => {
                if let Some(prev) = self.pre_edit.take() {
                    *value = prev;
                }
                self.blur();
                return UiTextKeyOutcome::Cancel;
            }
            Key::Named(NamedKey::Enter) => return UiTextKeyOutcome::Commit,
            Key::Named(NamedKey::Tab) if !repeat => {
                return if nav.shift {
                    UiTextKeyOutcome::FocusPrev
                } else {
                    UiTextKeyOutcome::FocusNext
                };
            }
            _ => {}
        }
        if policy.read_only {
            return self.apply_read_only_key(value, key, nav, policy, clipboard);
        }
        if nav.word {
            if let Key::Character(label) = key {
                match label.to_ascii_lowercase().as_str() {
                    "a" => {
                        self.input.select_all(value);
                        self.follow_display(value, metrics, policy);
                        return UiTextKeyOutcome::Handled;
                    }
                    "c" => {
                        self.copy_selection(value, policy, clipboard);
                        return UiTextKeyOutcome::Handled;
                    }
                    "x" => {
                        if matches!(policy.mode, UiTextMode::Password) {
                            return UiTextKeyOutcome::Handled;
                        }
                        let before = value.clone();
                        if self.copy_selection(value, policy, clipboard)
                            && self.input.delete_sel(value)
                        {
                            self.push_undo(before, policy);
                            self.redo.clear();
                        }
                        self.follow_display(value, metrics, policy);
                        return UiTextKeyOutcome::Handled;
                    }
                    "v" => {
                        if let Some(clip) = clipboard {
                            if let Some(pasted) = clip.get_text() {
                                let before = value.clone();
                                if insert_filtered(value, &mut self.input, &pasted, policy) {
                                    self.push_undo(before, policy);
                                    self.redo.clear();
                                }
                            }
                        }
                        self.follow_display(value, metrics, policy);
                        return UiTextKeyOutcome::Handled;
                    }
                    "z" => {
                        self.undo(value, policy);
                        self.follow_display(value, metrics, policy);
                        return UiTextKeyOutcome::Handled;
                    }
                    "y" => {
                        self.redo(value, policy);
                        self.follow_display(value, metrics, policy);
                        return UiTextKeyOutcome::Handled;
                    }
                    _ => {}
                }
            }
        }
        let before = value.clone();
        let mut changed = false;
        match key {
            Key::Named(NamedKey::Backspace) => changed = self.input.delete_backward(value),
            Key::Named(NamedKey::Delete) => changed = self.input.delete_forward(value),
            Key::Named(NamedKey::ArrowLeft) => self.input.move_by(value, -1, nav),
            Key::Named(NamedKey::ArrowRight) => self.input.move_by(value, 1, nav),
            Key::Named(NamedKey::Home) => self.input.set_caret_at(0, nav.shift),
            Key::Named(NamedKey::End) => self.input.set_caret_at(value.chars().count(), nav.shift),
            Key::Named(NamedKey::Control | NamedKey::Shift | NamedKey::Alt | NamedKey::Super) => {}
            _ => {
                if !nav.word {
                    if let Some(text) = text {
                        changed = insert_filtered(value, &mut self.input, text, policy);
                    }
                }
            }
        }
        if changed && *value != before {
            self.push_undo(before, policy);
            self.redo.clear();
        }
        self.input.clamp_to(value);
        self.follow_display(value, metrics, policy);
        UiTextKeyOutcome::Handled
    }

    fn apply_read_only_key(
        &mut self,
        value: &str,
        key: &Key,
        nav: UiTextNav,
        policy: UiTextEditPolicy,
        clipboard: Option<&mut dyn UiClipboard>,
    ) -> UiTextKeyOutcome {
        if nav.word {
            if let Key::Character(label) = key {
                match label.to_ascii_lowercase().as_str() {
                    "a" => {
                        self.input.select_all(value);
                        return UiTextKeyOutcome::Handled;
                    }
                    "c" => {
                        self.copy_selection(value, policy, clipboard);
                        return UiTextKeyOutcome::Handled;
                    }
                    _ => {}
                }
            }
        }
        match key {
            Key::Named(NamedKey::ArrowLeft) => self.input.move_by(value, -1, nav),
            Key::Named(NamedKey::ArrowRight) => self.input.move_by(value, 1, nav),
            Key::Named(NamedKey::Home) => self.input.set_caret_at(0, nav.shift),
            Key::Named(NamedKey::End) => self.input.set_caret_at(value.chars().count(), nav.shift),
            _ => {}
        }
        UiTextKeyOutcome::Handled
    }

    fn copy_selection(
        &self,
        value: &str,
        policy: UiTextEditPolicy,
        clipboard: Option<&mut dyn UiClipboard>,
    ) -> bool {
        if matches!(policy.mode, UiTextMode::Password) {
            return false;
        }
        let Some(clipboard) = clipboard else {
            return false;
        };
        let Some((start, end)) = self.input.selection() else {
            return false;
        };
        let slice: String = value.chars().skip(start).take(end - start).collect();
        clipboard.set_text(&slice)
    }

    fn push_undo(&mut self, snapshot: String, policy: UiTextEditPolicy) {
        if matches!(policy.mode, UiTextMode::Password) {
            return;
        }
        if self.undo.last() == Some(&snapshot) {
            return;
        }
        self.undo.push(snapshot);
        if self.undo.len() > UNDO_CAP {
            self.undo.remove(0);
        }
    }

    fn undo(&mut self, value: &mut String, policy: UiTextEditPolicy) {
        if matches!(policy.mode, UiTextMode::Password) {
            return;
        }
        let Some(prev) = self.undo.pop() else {
            return;
        };
        self.redo.push(std::mem::replace(value, prev));
        self.input.clamp_to(value);
    }

    fn redo(&mut self, value: &mut String, policy: UiTextEditPolicy) {
        if matches!(policy.mode, UiTextMode::Password) {
            return;
        }
        let Some(next) = self.redo.pop() else {
            return;
        };
        self.undo.push(std::mem::replace(value, next));
        self.input.clamp_to(value);
    }

    fn follow_display(&mut self, value: &str, metrics: UiTextMetrics, policy: UiTextEditPolicy) {
        let display = self.display_value(value, policy);
        self.input.follow(&display, metrics);
    }
}

fn insert_filtered(
    value: &mut String,
    input: &mut UiTextInput,
    text: &str,
    policy: UiTextEditPolicy,
) -> bool {
    let filtered = filter_incoming(value, input.caret(), input.selection(), text, policy);
    if filtered.is_empty() {
        return false;
    }
    let _ = input.delete_sel(value);
    insert_text(value, input.caret_mut(), &filtered, policy.max_chars);
    input.sync_anchor();
    true
}

fn filter_incoming(
    value: &str,
    caret: usize,
    selection: Option<(usize, usize)>,
    text: &str,
    policy: UiTextEditPolicy,
) -> String {
    let raw: String = text
        .chars()
        .filter(|ch| !ch.is_control() && *ch != '\n' && *ch != '\r')
        .collect();
    if raw.is_empty() {
        return String::new();
    }
    let (start, end) = selection.unwrap_or((caret, caret));
    let mut draft: String = value.chars().take(start).collect();
    let tail: String = value.chars().skip(end).collect();
    match policy.mode {
        UiTextMode::Text => raw.chars().filter(|ch| (policy.accept)(*ch)).collect(),
        UiTextMode::Password => raw,
        UiTextMode::Integer { allow_negative } => {
            let mut accepted = String::new();
            for ch in raw.chars() {
                draft.push(ch);
                let candidate = format!("{draft}{tail}");
                if integer_draft_ok(&candidate, allow_negative) {
                    accepted.push(ch);
                } else {
                    draft.pop();
                }
            }
            accepted
        }
        UiTextMode::Decimal {
            allow_negative,
            max_fraction_digits,
        } => {
            let mut accepted = String::new();
            for ch in raw.chars() {
                draft.push(ch);
                let candidate = format!("{draft}{tail}");
                if decimal_draft_ok(&candidate, allow_negative, max_fraction_digits) {
                    accepted.push(ch);
                } else {
                    draft.pop();
                }
            }
            accepted
        }
    }
}

pub(crate) fn integer_draft_ok(draft: &str, allow_negative: bool) -> bool {
    if draft.is_empty() || (draft == "-" && allow_negative) {
        return true;
    }
    let body = if let Some(s) = draft.strip_prefix('-') {
        if !allow_negative {
            return false;
        }
        if s.is_empty() {
            return true;
        }
        s
    } else {
        draft
    };
    body.chars().all(|ch| ch.is_ascii_digit()) && body.parse::<i64>().is_ok()
}

pub(crate) fn decimal_draft_ok(
    draft: &str,
    allow_negative: bool,
    max_fraction_digits: Option<u8>,
) -> bool {
    if draft.is_empty() || (draft == "-" && allow_negative) {
        return true;
    }
    let mut body = draft;
    if let Some(s) = body.strip_prefix('-') {
        if !allow_negative {
            return false;
        }
        body = s;
        if body.is_empty() {
            return true;
        }
    }
    if body.chars().filter(|ch| *ch == '.').count() > 1 || body.contains(['e', 'E']) {
        return false;
    }
    let (whole, frac) = match body.split_once('.') {
        Some((w, f)) => (w, Some(f)),
        None => (body, None),
    };
    if !whole.is_empty() && !whole.chars().all(|ch| ch.is_ascii_digit()) {
        return false;
    }
    if let Some(frac) = frac {
        if !frac.chars().all(|ch| ch.is_ascii_digit()) {
            return false;
        }
        if let Some(max) = max_fraction_digits {
            if frac.len() > max as usize {
                return false;
            }
        }
    }
    if body == "." || body.ends_with('.') || whole.is_empty() {
        return true;
    }
    body.parse::<f64>().ok().is_some_and(|n| n.is_finite())
}

pub(crate) fn integer_value_ok(value: &str, allow_negative: bool) -> bool {
    !value.is_empty()
        && value != "-"
        && integer_draft_ok(value, allow_negative)
        && value.parse::<i64>().is_ok()
}

pub(crate) fn decimal_value_ok(
    value: &str,
    allow_negative: bool,
    max_fraction_digits: Option<u8>,
) -> bool {
    if value.is_empty() || value == "-" || value == "." || value == "-." {
        return false;
    }
    decimal_draft_ok(value, allow_negative, max_fraction_digits)
        && value.parse::<f64>().ok().is_some_and(|n| n.is_finite())
}

fn insert_text(value: &mut String, caret: &mut usize, text: &str, limit: usize) {
    let room = limit.saturating_sub(value.chars().count());
    let accepted: String = text.chars().take(room).collect();
    if accepted.is_empty() {
        return;
    }
    let byte = byte_at_char(value, *caret);
    value.insert_str(byte, &accepted);
    *caret += accepted.chars().count();
}

fn byte_at_char(value: &str, char_index: usize) -> usize {
    value
        .char_indices()
        .nth(char_index)
        .map(|(i, _)| i)
        .unwrap_or(value.len())
}

fn word_right(value: &str, index: usize) -> usize {
    let chars: Vec<char> = value.chars().collect();
    let mut i = index.min(chars.len());
    if i >= chars.len() {
        return chars.len();
    }
    if chars[i].is_alphanumeric() {
        while i < chars.len() && chars[i].is_alphanumeric() {
            i += 1;
        }
    } else if !chars[i].is_whitespace() {
        while i < chars.len() && !chars[i].is_alphanumeric() && !chars[i].is_whitespace() {
            i += 1;
        }
    }
    while i < chars.len() && chars[i].is_whitespace() {
        i += 1;
    }
    i
}

fn word_left(value: &str, index: usize) -> usize {
    let chars: Vec<char> = value.chars().collect();
    let mut i = index.min(chars.len());
    if i == 0 {
        return 0;
    }
    i -= 1;
    while i > 0 && chars[i].is_whitespace() {
        i -= 1;
    }
    if chars[i].is_whitespace() {
        return 0;
    }
    let word = chars[i].is_alphanumeric();
    while i > 0 {
        let p = chars[i - 1];
        if p.is_whitespace() || p.is_alphanumeric() != word {
            break;
        }
        i -= 1;
    }
    i
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct UiTextBoxDraw<'a> {
    pub bounds: ScreenRect,
    pub skin: &'a UiTextBoxSkin,
    pub profile: UiTextBoxProfile,
    pub value: &'a str,
    pub placeholder: &'a str,
    pub state: &'a UiTextBoxState,
    pub policy: UiTextEditPolicy,
    pub hovered: bool,
    pub scale: f32,
    pub now: Instant,
    pub show_reveal: bool,
    pub icons: Option<&'a UiTextBoxIcons>,
}

pub(crate) struct UiTextBoxDrawOut {
    pub quads: Vec<UiTexturedQuad>,
    pub rects: Vec<UiRect>,
    pub texts: Vec<TextBlock>,
    pub reveal_hit: Option<ScreenRect>,
}

pub(crate) fn draw_textbox(args: UiTextBoxDraw<'_>) -> Result<UiTextBoxDrawOut, String> {
    let visual = textbox_visual(
        args.policy.enabled,
        args.policy.invalid,
        args.state.is_focused(),
        args.hovered,
    );
    let asset = args.skin.asset(visual);
    let border_units = args.profile.slice_ltrb;
    let borders_px = [
        border_units[0] * args.scale,
        border_units[1] * args.scale,
        border_units[2] * args.scale,
        border_units[3] * args.scale,
    ];
    let mut quads = compose_nine_slice_with_borders(
        args.bounds.min,
        [
            args.bounds.width() / args.scale,
            args.bounds.height() / args.scale,
        ],
        args.scale,
        asset.texture,
        asset.size_px,
        asset.slice_ltrb,
        border_units,
    )?;
    let mut reveal_hit = None;
    let mut icon_reserve = 0.0;
    if args.show_reveal && matches!(args.policy.mode, UiTextMode::Password) {
        if let Some(icons) = args.icons {
            let size =
                (18.0 * args.scale).min(args.bounds.height() - borders_px[1] - borders_px[3]);
            let pad = 4.0 * args.scale;
            let x1 = args.bounds.max[0] - borders_px[2] - pad;
            let x0 = x1 - size;
            let y0 = args.bounds.min[1] + (args.bounds.height() - size) * 0.5;
            let hit = ScreenRect {
                min: [x0, y0],
                max: [x1, y0 + size],
            };
            let icon = if args.state.password_revealed() {
                icons.eye_off
            } else {
                icons.eye
            };
            quads.push(UiTexturedQuad {
                corners: [
                    hit.min,
                    [hit.max[0], hit.min[1]],
                    hit.max,
                    [hit.min[0], hit.max[1]],
                ],
                uvs: [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
                texture: icon.texture,
                tint: [1.0; 4],
            });
            reveal_hit = Some(hit);
            icon_reserve = size + pad * 2.0;
        }
    }
    let interior = ScreenRect {
        min: [
            args.bounds.min[0] + borders_px[0],
            args.bounds.min[1] + borders_px[1],
        ],
        max: [
            args.bounds.max[0] - borders_px[2],
            args.bounds.max[1] - borders_px[3],
        ],
    };
    let pad = args.profile.pad_x * args.scale;
    let origin_x = interior.min[0] + pad;
    let clip_right = (interior.max[0] - pad - icon_reserve).max(origin_x + 1.0);
    let view_width = (clip_right - origin_x).max(1.0);
    let font_px = args.profile.font * args.scale;
    let text_y = interior.min[1] + ((interior.height() - font_px) * 0.5).max(0.0);
    let line_height = args.profile.font * 1.2 * args.scale;
    let color = if !args.policy.enabled {
        PLACEHOLDER
    } else if args.policy.read_only {
        READONLY_TEXT
    } else {
        TEXT_SLATE
    };
    let display = args.state.display_value(args.value, args.policy);
    let metrics = UiTextMetrics {
        style: TextStyle::at_size(args.profile.font, color, TextAlignment::Left),
        scale: args.scale,
        view_width,
    };
    let stops = measure_field_stops(&display, metrics);
    let scroll = args.state.scroll();
    let mut rects = Vec::new();
    if args.state.is_focused() {
        if let Some((start, end)) = args.state.selection() {
            if let (Some(x0), Some(x1)) = (stops.x.get(start), stops.x.get(end)) {
                if let Some((left, right)) = clipped_span(
                    origin_x + x0 - scroll,
                    origin_x + x1 - scroll,
                    origin_x,
                    clip_right,
                ) {
                    rects.push(UiRect {
                        min: [left, text_y],
                        max: [right, (text_y + line_height).min(interior.max[1])],
                        color: SELECTION,
                    });
                }
            }
        }
        if args.state.caret_visible(args.now) && args.policy.enabled && !args.policy.read_only {
            let caret = args.state.caret().min(stops.x.len().saturating_sub(1));
            let caret_x = origin_x + stops.x.get(caret).copied().unwrap_or(0.0) - scroll;
            if let Some((left, right)) = clipped_span(caret_x, caret_x + 1.0, origin_x, clip_right)
            {
                rects.push(UiRect {
                    min: [left, text_y],
                    max: [right, (text_y + line_height).min(interior.max[1])],
                    color: CARET_COLOR,
                });
            }
            if args.policy.invalid {
                rects.push(UiRect {
                    min: [
                        interior.min[0] + 2.0 * args.scale,
                        interior.max[1] - 2.0 * args.scale,
                    ],
                    max: [interior.max[0] - 2.0 * args.scale, interior.max[1]],
                    color: [0.75, 0.35, 0.28, 0.9],
                });
            }
        }
    }
    let mut texts = Vec::new();
    let empty = display.is_empty();
    let (shown, shown_color) = if empty && !args.state.is_focused() {
        (args.placeholder, PLACEHOLDER)
    } else {
        (display.as_str(), color)
    };
    if !shown.is_empty() {
        texts.push(TextBlock {
            content: TextContent(shown.to_owned()),
            style: TextStyle::at_size(args.profile.font, shown_color, TextAlignment::Left),
            anchor: [origin_x - scroll, text_y],
            max_width: None,
            clip: Some([origin_x, interior.min[1], clip_right, interior.max[1]]),
        });
    }
    Ok(UiTextBoxDrawOut {
        quads,
        rects,
        texts,
        reveal_hit,
    })
}

fn measure_field_stops(value: &str, metrics: UiTextMetrics) -> TextCaretBoundaries {
    let block = TextBlock {
        content: TextContent(value.to_owned()),
        style: metrics.style,
        anchor: [0.0, 0.0],
        max_width: None,
        clip: None,
    };
    measure_caret_boundaries(&block, metrics.scale).unwrap_or(TextCaretBoundaries { x: vec![0.0] })
}

fn clipped_span(start: f32, end: f32, left: f32, right: f32) -> Option<(f32, f32)> {
    let min = start.min(end).max(left);
    let max = start.max(end).min(right);
    (max - min >= 0.4).then_some((min, max))
}

pub(crate) fn textbox_metrics(
    profile: UiTextBoxProfile,
    bounds: ScreenRect,
    scale: f32,
) -> UiTextMetrics {
    let b = profile.slice_ltrb;
    let view = bounds.width() - (b[0] + b[2] + profile.pad_x * 2.0) * scale;
    UiTextMetrics {
        style: TextStyle::at_size(profile.font, TEXT_SLATE, TextAlignment::Left),
        scale,
        view_width: view.max(1.0),
    }
}

pub(crate) fn textbox_local_x(
    cursor_x: f32,
    bounds: ScreenRect,
    profile: UiTextBoxProfile,
    scale: f32,
    scroll: f32,
) -> f32 {
    cursor_x - (bounds.min[0] + (profile.slice_ltrb[0] + profile.pad_x) * scale) + scroll
}

pub(crate) fn load_textbox_skin(
    loader: &mut crate::assets::ClientAssetLoader<'_>,
    catalog: &crate::ui_v2::UiV2Catalog,
    style: UiTextBoxStyle,
) -> Result<UiTextBoxSkin, String> {
    let prefix = UiTextBoxProfile::for_style(style).manifest_prefix();
    Ok(UiTextBoxSkin {
        normal: crate::ui_v2::load_ui_v2_nine_slice(
            loader,
            catalog,
            &format!("{prefix}_normal_9slice"),
        )?,
        hover: crate::ui_v2::load_ui_v2_nine_slice(
            loader,
            catalog,
            &format!("{prefix}_hover_9slice"),
        )?,
        focused: crate::ui_v2::load_ui_v2_nine_slice(
            loader,
            catalog,
            &format!("{prefix}_focused_9slice"),
        )?,
        invalid: crate::ui_v2::load_ui_v2_nine_slice(
            loader,
            catalog,
            &format!("{prefix}_invalid_9slice"),
        )?,
        disabled: crate::ui_v2::load_ui_v2_nine_slice(
            loader,
            catalog,
            &format!("{prefix}_disabled_9slice"),
        )?,
    })
}

pub(crate) fn load_textbox_icons(
    loader: &mut crate::assets::ClientAssetLoader<'_>,
    catalog: &crate::ui_v2::UiV2Catalog,
) -> Result<UiTextBoxIcons, String> {
    Ok(UiTextBoxIcons {
        eye: crate::ui_v2::load_ui_v2_image(loader, catalog, "textbox_icon_eye")?,
        eye_off: crate::ui_v2::load_ui_v2_image(loader, catalog, "textbox_icon_eye_off")?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform_clipboard::MemoryClipboard;

    fn metrics() -> UiTextMetrics {
        UiTextMetrics {
            style: TextStyle::at_size(16.0, [0.0; 4], TextAlignment::Left),
            scale: 1.0,
            view_width: 4000.0,
        }
    }
    fn press(state: &mut UiTextBoxState, value: &str, policy: UiTextEditPolicy) {
        assert!(state.apply_press(true, 0.0, value, metrics(), policy, Instant::now()));
    }

    #[test]
    fn escape_password_and_modes() {
        let policy = UiTextEditPolicy {
            mode: UiTextMode::Password,
            max_chars: 32,
            ..UiTextEditPolicy::default()
        };
        let mut state = UiTextBoxState::default();
        let mut value = "secret".to_owned();
        press(&mut state, &value, policy);
        let _ = state.apply_key(
            &mut value,
            &Key::Named(NamedKey::End),
            None,
            false,
            UiTextNav::default(),
            metrics(),
            policy,
            None,
        );
        assert_eq!(
            state.apply_key(
                &mut value,
                &Key::Character("x".into()),
                Some("x"),
                false,
                UiTextNav::default(),
                metrics(),
                policy,
                None
            ),
            UiTextKeyOutcome::Handled
        );
        assert_eq!(value, "secretx");
        assert_eq!(
            state.apply_key(
                &mut value,
                &Key::Named(NamedKey::Escape),
                None,
                false,
                UiTextNav::default(),
                metrics(),
                policy,
                None
            ),
            UiTextKeyOutcome::Cancel
        );
        assert_eq!(value, "secret");
        press(&mut state, &value, policy);
        state.input.select_all(&value);
        let mut clip = MemoryClipboard::default();
        assert_eq!(
            state.apply_key(
                &mut value,
                &Key::Character("c".into()),
                Some("c"),
                false,
                UiTextNav {
                    shift: false,
                    word: true
                },
                metrics(),
                policy,
                Some(&mut clip)
            ),
            UiTextKeyOutcome::Handled
        );
        assert!(clip.text.is_none());
        assert!(integer_draft_ok("-", true));
        assert!(!decimal_draft_ok("1e3", true, None));
        assert!(decimal_value_ok("1.5", true, Some(2)));
        assert_eq!(
            textbox_visual(false, true, true, true),
            UiTextBoxVisual::Disabled
        );
    }
}

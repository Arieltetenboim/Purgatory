//! A7.0 dope-sheet geometry. Time is horizontal; authored channels are rows.
//!
//! Visible time range (`view_t0`..`view_t1`) is independent of clip duration and
//! of viewport camera zoom. Changing the view never mutates animation data.

use std::collections::HashSet;

use purgatory_skeleton::BoneIndex;

use crate::document::{AnimDocument, ChannelKind, KeyRef, bone_label, clamp_key_time};

pub const LABEL_WIDTH: f32 = 148.0;
pub const RULER_H: f32 = 20.0;
pub const MARKER_ROW_H: f32 = 22.0;
pub const ROW_H: f32 = 22.0;
pub const KEY_HIT_PX: f32 = 8.0;
/// Minimum visible span so zoom cannot collapse the strip.
pub const MIN_VIEW_SPAN: f32 = 0.05;

/// Which channel rows the dope sheet lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum TrackFilter {
    /// Every bone with at least one authored channel, plus the selected empty row.
    #[default]
    Animated,
    /// Authorable channels for all bones (including empty), respecting collapse.
    All,
    /// Channels for the selected bone only.
    SelectedBone,
}

impl TrackFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Animated => "Animated",
            Self::All => "All",
            Self::SelectedBone => "Selected",
        }
    }
}

/// Horizontal time mapping for the sheet (excluding the label column).
#[derive(Clone, Copy, Debug)]
pub struct TimelineStrip {
    pub duration: f32,
    /// Inclusive visible window start (seconds).
    pub view_t0: f32,
    /// Inclusive visible window end (seconds).
    pub view_t1: f32,
    pub x0: f32,
    pub x1: f32,
}

impl TimelineStrip {
    #[must_use]
    pub fn from_sheet(
        sheet_left: f32,
        sheet_width: f32,
        duration: f32,
        view_t0: f32,
        view_t1: f32,
    ) -> Self {
        let duration = duration.max(0.01);
        let (view_t0, view_t1) = clamp_view(view_t0, view_t1, duration);
        let x0 = sheet_left + LABEL_WIDTH;
        let x1 = sheet_left + sheet_width.max(LABEL_WIDTH + 8.0);
        Self {
            duration,
            view_t0,
            view_t1,
            x0,
            x1,
        }
    }

    #[must_use]
    pub fn view_span(self) -> f32 {
        (self.view_t1 - self.view_t0).max(MIN_VIEW_SPAN)
    }

    #[must_use]
    pub fn x_of(self, t: f32) -> f32 {
        let w = (self.x1 - self.x0).max(1.0);
        let u = ((t - self.view_t0) / self.view_span()).clamp(0.0, 1.0);
        self.x0 + u * w
    }

    #[must_use]
    pub fn t_of(self, x: f32) -> f32 {
        let w = (self.x1 - self.x0).max(1.0);
        let u = ((x - self.x0) / w).clamp(0.0, 1.0);
        clamp_key_time(self.view_t0 + u * self.view_span(), self.duration)
    }

    #[must_use]
    pub fn contains_x(self, x: f32) -> bool {
        x >= self.x0 && x <= self.x1
    }

    /// True when `t` lies inside the visible window (with a tiny pad).
    #[must_use]
    pub fn time_visible(self, t: f32) -> bool {
        t + 1e-6 >= self.view_t0 && t - 1e-6 <= self.view_t1
    }
}

/// Editor-only visible time window. Independent of clip duration mutations.
#[derive(Clone, Copy, Debug)]
pub struct TimelineView {
    pub t0: f32,
    pub t1: f32,
}

impl Default for TimelineView {
    fn default() -> Self {
        Self { t0: 0.0, t1: 1.0 }
    }
}

impl TimelineView {
    #[must_use]
    pub fn clamped(self, duration: f32) -> Self {
        let (t0, t1) = clamp_view(self.t0, self.t1, duration.max(0.01));
        Self { t0, t1 }
    }

    /// Zoom about `anchor` (pointer time or playhead). Factor > 1 zooms in.
    pub fn zoom_at(&mut self, anchor: f32, factor: f32, duration: f32) {
        let duration = duration.max(0.01);
        let factor = factor.clamp(0.05, 20.0);
        let span = (self.t1 - self.t0).max(MIN_VIEW_SPAN);
        let new_span = (span / factor).clamp(MIN_VIEW_SPAN, duration.max(MIN_VIEW_SPAN));
        let anchor = anchor.clamp(0.0, duration);
        let u = if span > 1e-6 {
            ((anchor - self.t0) / span).clamp(0.0, 1.0)
        } else {
            0.5
        };
        self.t0 = anchor - u * new_span;
        self.t1 = self.t0 + new_span;
        *self = self.clamped(duration);
    }

    pub fn pan_by(&mut self, dt: f32, duration: f32) {
        let span = (self.t1 - self.t0).max(MIN_VIEW_SPAN);
        self.t0 += dt;
        self.t1 = self.t0 + span;
        *self = self.clamped(duration);
    }

    pub fn frame_range(&mut self, t_min: f32, t_max: f32, duration: f32) {
        let duration = duration.max(0.01);
        let mut a = t_min.min(t_max).clamp(0.0, duration);
        let mut b = t_min.max(t_max).clamp(0.0, duration);
        if (b - a) < MIN_VIEW_SPAN {
            let mid = 0.5 * (a + b);
            a = (mid - MIN_VIEW_SPAN * 0.5).max(0.0);
            b = (a + MIN_VIEW_SPAN).min(duration);
            if b - a < MIN_VIEW_SPAN {
                a = (b - MIN_VIEW_SPAN).max(0.0);
            }
        } else {
            let pad = ((b - a) * 0.08).max(0.02);
            a = (a - pad).max(0.0);
            b = (b + pad).min(duration);
        }
        self.t0 = a;
        self.t1 = b.max(a + MIN_VIEW_SPAN.min(duration));
        *self = self.clamped(duration);
    }

    pub fn frame_all(&mut self, duration: f32) {
        let duration = duration.max(0.01);
        self.t0 = 0.0;
        self.t1 = duration;
    }
}

#[must_use]
fn clamp_view(t0: f32, t1: f32, duration: f32) -> (f32, f32) {
    let duration = duration.max(0.01);
    let mut a = t0.min(t1);
    let mut b = t0.max(t1);
    if !a.is_finite() || !b.is_finite() {
        return (0.0, duration);
    }
    let mut span = (b - a).max(MIN_VIEW_SPAN.min(duration));
    if span > duration {
        span = duration;
    }
    if a < 0.0 {
        a = 0.0;
        b = span;
    }
    if b > duration {
        b = duration;
        a = (b - span).max(0.0);
    }
    if b - a < MIN_VIEW_SPAN && duration >= MIN_VIEW_SPAN {
        b = (a + MIN_VIEW_SPAN).min(duration);
        a = (b - MIN_VIEW_SPAN).max(0.0);
    }
    (a, b)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChannelRow {
    pub bone: BoneIndex,
    pub kind: ChannelKind,
    /// True when this channel currently holds authored keys.
    pub has_keys: bool,
}

/// Authored / filtered channel rows. Collapsed bones are omitted entirely
/// (their header is drawn separately by the UI).
#[must_use]
pub fn channel_rows(
    doc: &AnimDocument,
    selected_bone: Option<BoneIndex>,
    selected_channel: ChannelKind,
    filter: TrackFilter,
    collapsed: &HashSet<BoneIndex>,
) -> Vec<ChannelRow> {
    let mut rows = Vec::new();
    match filter {
        TrackFilter::Animated => {
            for track in &doc.tracks {
                if collapsed.contains(&track.bone) {
                    continue;
                }
                for kind in ChannelKind::ALL {
                    if !track.channel(kind).is_empty() {
                        push_unique(
                            &mut rows,
                            ChannelRow {
                                bone: track.bone,
                                kind,
                                has_keys: true,
                            },
                        );
                    }
                }
            }
            if let Some(bone) = selected_bone
                && !collapsed.contains(&bone)
                && doc.channel_visible(bone, selected_channel)
            {
                let has_keys = doc
                    .track(bone)
                    .is_some_and(|tr| !tr.channel(selected_channel).is_empty());
                push_unique(
                    &mut rows,
                    ChannelRow {
                        bone,
                        kind: selected_channel,
                        has_keys,
                    },
                );
            }
        }
        TrackFilter::All => {
            for i in 0..purgatory_skeleton::BONE_COUNT {
                let bone = BoneIndex::from_u8(i);
                if collapsed.contains(&bone) {
                    continue;
                }
                for kind in ChannelKind::ALL {
                    if !crate::document::channel_authorable(bone, kind)
                        && !doc
                            .track(bone)
                            .is_some_and(|tr| !tr.channel(kind).is_empty())
                    {
                        continue;
                    }
                    let has_keys = doc
                        .track(bone)
                        .is_some_and(|tr| !tr.channel(kind).is_empty());
                    push_unique(
                        &mut rows,
                        ChannelRow {
                            bone,
                            kind,
                            has_keys,
                        },
                    );
                }
            }
        }
        TrackFilter::SelectedBone => {
            let Some(bone) = selected_bone else {
                return rows;
            };
            if collapsed.contains(&bone) {
                return rows;
            }
            for kind in ChannelKind::ALL {
                if !doc.channel_visible(bone, kind) && kind != selected_channel {
                    continue;
                }
                if !crate::document::channel_authorable(bone, kind)
                    && !doc
                        .track(bone)
                        .is_some_and(|tr| !tr.channel(kind).is_empty())
                    && kind != selected_channel
                {
                    continue;
                }
                let has_keys = doc
                    .track(bone)
                    .is_some_and(|tr| !tr.channel(kind).is_empty());
                push_unique(
                    &mut rows,
                    ChannelRow {
                        bone,
                        kind,
                        has_keys,
                    },
                );
            }
        }
    }
    rows.sort_by_key(|row| (row.bone.as_u8(), channel_ord(row.kind)));
    rows
}

/// Bones that appear in the current filter (for collapse headers).
#[must_use]
pub fn visible_bones(
    doc: &AnimDocument,
    selected_bone: Option<BoneIndex>,
    selected_channel: ChannelKind,
    filter: TrackFilter,
) -> Vec<BoneIndex> {
    let empty = HashSet::new();
    let rows = channel_rows(doc, selected_bone, selected_channel, filter, &empty);
    let mut bones = Vec::new();
    for row in rows {
        if !bones.contains(&row.bone) {
            bones.push(row.bone);
        }
    }
    // Include collapsed bones that still match the filter intent.
    if let TrackFilter::SelectedBone = filter {
        if let Some(bone) = selected_bone
            && !bones.contains(&bone)
        {
            bones.push(bone);
        }
    } else {
        for track in &doc.tracks {
            if !bones.contains(&track.bone) && !track.is_empty() {
                bones.push(track.bone);
            }
        }
        if filter == TrackFilter::All {
            for i in 0..purgatory_skeleton::BONE_COUNT {
                let bone = BoneIndex::from_u8(i);
                if !bones.contains(&bone) {
                    let any = ChannelKind::ALL
                        .iter()
                        .any(|&k| crate::document::channel_authorable(bone, k));
                    if any {
                        bones.push(bone);
                    }
                }
            }
            bones.sort_by_key(|b| b.as_u8());
        }
    }
    bones
}

fn push_unique(rows: &mut Vec<ChannelRow>, row: ChannelRow) {
    if let Some(existing) = rows
        .iter_mut()
        .find(|r| r.bone == row.bone && r.kind == row.kind)
    {
        existing.has_keys |= row.has_keys;
        return;
    }
    rows.push(row);
}

#[must_use]
fn channel_ord(kind: ChannelKind) -> u8 {
    match kind {
        ChannelKind::Rotation => 0,
        ChannelKind::TranslationX => 1,
        ChannelKind::TranslationY => 2,
        ChannelKind::DepthAngle => 3,
    }
}

/// Hit a key in the time strip. `body_top` is the Y of the first channel row.
#[must_use]
pub fn hit_channel_key(
    strip: TimelineStrip,
    rows: &[ChannelRow],
    body_top: f32,
    pointer: [f32; 2],
    doc: &AnimDocument,
) -> Option<(BoneIndex, ChannelKind, usize)> {
    if !strip.contains_x(pointer[0]) {
        return None;
    }
    for (row_i, row) in rows.iter().enumerate() {
        let y = body_top + row_i as f32 * ROW_H + ROW_H * 0.5;
        if (pointer[1] - y).abs() > ROW_H * 0.5 {
            continue;
        }
        let Some(track) = doc.track(row.bone) else {
            continue;
        };
        for (ki, key) in track.channel(row.kind).iter().enumerate() {
            if !strip.time_visible(key.time) {
                continue;
            }
            let x = strip.x_of(key.time);
            if (pointer[0] - x).abs() <= KEY_HIT_PX && (pointer[1] - y).abs() <= KEY_HIT_PX {
                return Some((row.bone, row.kind, ki));
            }
        }
    }
    None
}

/// Keys whose diamonds lie inside an axis-aligned box (dope-sheet space).
#[must_use]
pub fn keys_in_rect(
    strip: TimelineStrip,
    rows: &[ChannelRow],
    body_top: f32,
    a: [f32; 2],
    b: [f32; 2],
    doc: &AnimDocument,
) -> Vec<(BoneIndex, ChannelKind, usize)> {
    let min_x = a[0].min(b[0]);
    let max_x = a[0].max(b[0]);
    let min_y = a[1].min(b[1]);
    let max_y = a[1].max(b[1]);
    let mut out = Vec::new();
    for (row_i, row) in rows.iter().enumerate() {
        let y = body_top + row_i as f32 * ROW_H + ROW_H * 0.5;
        if y < min_y || y > max_y {
            continue;
        }
        let Some(track) = doc.track(row.bone) else {
            continue;
        };
        for (ki, key) in track.channel(row.kind).iter().enumerate() {
            if !strip.time_visible(key.time) {
                continue;
            }
            let x = strip.x_of(key.time);
            if x >= min_x && x <= max_x {
                out.push((row.bone, row.kind, ki));
            }
        }
    }
    out
}

/// Inclusive row/time range from two keys, for Shift-select.
#[must_use]
pub fn keys_in_range(
    rows: &[ChannelRow],
    doc: &AnimDocument,
    from: KeyRef,
    to: KeyRef,
) -> Vec<KeyRef> {
    let i0 = rows
        .iter()
        .position(|r| r.bone == from.bone && r.kind == from.kind);
    let i1 = rows
        .iter()
        .position(|r| r.bone == to.bone && r.kind == to.kind);
    let (Some(a), Some(b)) = (i0, i1) else {
        return vec![from, to];
    };
    let (lo, hi) = if a <= b { (a, b) } else { (b, a) };
    let t0 = from.time().min(to.time());
    let t1 = from.time().max(to.time());
    let mut out = Vec::new();
    for row in &rows[lo..=hi] {
        let Some(track) = doc.track(row.bone) else {
            continue;
        };
        for key in track.channel(row.kind) {
            if key.time + 1e-6 >= t0 && key.time - 1e-6 <= t1 {
                out.push(KeyRef::from_key(row.bone, row.kind, key.time));
            }
        }
    }
    out
}

/// All keys currently shown on `rows`.
#[must_use]
pub fn visible_key_refs(rows: &[ChannelRow], doc: &AnimDocument) -> Vec<KeyRef> {
    let mut out = Vec::new();
    for row in rows {
        let Some(track) = doc.track(row.bone) else {
            continue;
        };
        for key in track.channel(row.kind) {
            out.push(KeyRef::from_key(row.bone, row.kind, key.time));
        }
    }
    out
}

/// Time extent of keys (and optional selection). Returns `None` when empty.
#[must_use]
pub fn key_time_extent(doc: &AnimDocument, refs: Option<&[KeyRef]>) -> Option<(f32, f32)> {
    let mut min_t = f32::INFINITY;
    let mut max_t = f32::NEG_INFINITY;
    if let Some(refs) = refs {
        for r in refs {
            let t = r.time();
            min_t = min_t.min(t);
            max_t = max_t.max(t);
        }
    } else {
        for track in &doc.tracks {
            for kind in ChannelKind::ALL {
                for key in track.channel(kind) {
                    min_t = min_t.min(key.time);
                    max_t = max_t.max(key.time);
                }
            }
        }
    }
    if min_t.is_finite() && max_t.is_finite() {
        Some((min_t, max_t))
    } else {
        None
    }
}

/// Sorted unique key times across visible rows (for prev/next navigation).
#[must_use]
pub fn visible_key_times(rows: &[ChannelRow], doc: &AnimDocument) -> Vec<f32> {
    let mut times = Vec::new();
    for row in rows {
        let Some(track) = doc.track(row.bone) else {
            continue;
        };
        for key in track.channel(row.kind) {
            times.push(key.time);
        }
    }
    times.sort_by(|a, b| a.total_cmp(b));
    times.dedup_by(|a, b| crate::document::times_equal(*a, *b));
    times
}

#[must_use]
pub fn next_key_time(times: &[f32], playhead: f32) -> Option<f32> {
    times
        .iter()
        .copied()
        .find(|t| *t > playhead + 1e-4)
        .or_else(|| times.first().copied())
}

#[must_use]
pub fn prev_key_time(times: &[f32], playhead: f32) -> Option<f32> {
    times
        .iter()
        .rev()
        .copied()
        .find(|t| *t < playhead - 1e-4)
        .or_else(|| times.last().copied())
}

/// Hit a marker diamond on the reserved marker row.
#[must_use]
pub fn hit_marker(
    strip: TimelineStrip,
    marker_mid_y: f32,
    pointer: [f32; 2],
    doc: &AnimDocument,
) -> Option<usize> {
    if !strip.contains_x(pointer[0]) {
        return None;
    }
    if (pointer[1] - marker_mid_y).abs() > MARKER_ROW_H * 0.5 {
        return None;
    }
    for (i, marker) in doc.markers.iter().enumerate() {
        if !strip.time_visible(marker.time) {
            continue;
        }
        let x = strip.x_of(marker.time);
        if (pointer[0] - x).abs() <= KEY_HIT_PX {
            return Some(i);
        }
    }
    None
}

/// Row label text: `bone.channel` with authored-key marker (ASCII-only glyphs).
#[must_use]
pub fn channel_row_label(row: ChannelRow) -> String {
    let mark = if row.has_keys { "*" } else { "-" };
    format!("{mark} {}.{}", bone_label(row.bone), row.kind.token())
}

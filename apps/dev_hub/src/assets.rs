//! Hub artwork loading, caching, and 9-slice painting.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::{Color32, ColorImage, Context, Pos2, Rect, TextureHandle, TextureOptions, Vec2};

use crate::navigation::NavIcon;
use crate::theme;

const ART_ID: &str = "purgatory-hub-art";

/// PURGATORY Display (titles / section headers). Hub-only Stage 2 pack v2.
pub const FONT_DISPLAY_REGULAR: &[u8] =
    include_bytes!("../assets/fonts/PurgatoryDisplay-Regular.ttf");

/// PURGATORY UI Regular — primary proportional body face (tabular numerals).
pub const FONT_UI_REGULAR: &[u8] = include_bytes!("../assets/fonts/PurgatoryUI-Regular.ttf");

/// PURGATORY UI Bold.
pub const FONT_UI_BOLD: &[u8] = include_bytes!("../assets/fonts/PurgatoryUI-Bold.ttf");

/// PURGATORY UI Italic.
pub const FONT_UI_ITALIC: &[u8] = include_bytes!("../assets/fonts/PurgatoryUI-Italic.ttf");

/// PURGATORY UI Bold Italic.
pub const FONT_UI_BOLD_ITALIC: &[u8] = include_bytes!("../assets/fonts/PurgatoryUI-BoldItalic.ttf");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Danger,
    Dark,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonVisual {
    Normal,
    Hover,
    Pressed,
    Disabled,
}

#[derive(Clone)]
pub struct HubArt {
    pub banner: Option<TextureHandle>,
    pub plaque: Option<TextureHandle>,
    pub logo: Option<TextureHandle>,
    pub background: Option<TextureHandle>,
    pub wood: Option<TextureHandle>,
    pub parchment: Option<TextureHandle>,
    pub panel_frame: Option<TextureHandle>,
    pub foliage: Option<TextureHandle>,
    pub atlas: Option<TextureHandle>,
    pub sigil: Option<TextureHandle>,
    buttons: [[Option<TextureHandle>; 4]; 4],
    missing: Vec<String>,
}

impl HubArt {
    pub fn load(ctx: &Context) -> Self {
        let mut missing = Vec::new();
        let pack = pack_dir();
        let splash = splash_dir();
        let mut art = Self {
            banner: load_png(
                ctx,
                &pack.join("hub_banner.png"),
                "hub_banner",
                &mut missing,
            ),
            plaque: load_png(
                ctx,
                &pack.join("hub_logo_plaque.png"),
                "hub_logo_plaque",
                &mut missing,
            ),
            logo: load_png(ctx, &hub_logo_path(), "purgatory_brand_logo", &mut missing),
            background: load_png(
                ctx,
                &pack.join("hub_background_tile.png"),
                "hub_background_tile",
                &mut missing,
            ),
            wood: load_png(
                ctx,
                &pack.join("hub_wood_tile.png"),
                "hub_wood_tile",
                &mut missing,
            ),
            parchment: load_png(
                ctx,
                &pack.join("hub_parchment_tile.png"),
                "hub_parchment_tile",
                &mut missing,
            ),
            panel_frame: load_png(
                ctx,
                &pack.join("hub_panel_frame.png"),
                "hub_panel_frame",
                &mut missing,
            ),
            foliage: load_png(
                ctx,
                &pack.join("hub_corner_foliage.png"),
                "hub_corner_foliage",
                &mut missing,
            ),
            atlas: load_png(
                ctx,
                &pack.join("hub_icons_atlas.png"),
                "hub_icons_atlas",
                &mut missing,
            ),
            sigil: load_png(
                ctx,
                &splash.join("activity_sigil_base.png"),
                "activity_sigil_base",
                &mut missing,
            ),
            buttons: Default::default(),
            missing,
        };
        for (kind_i, kind) in ["primary", "secondary", "danger", "dark"]
            .iter()
            .enumerate()
        {
            for (state_i, state) in ["normal", "hover", "pressed", "disabled"]
                .iter()
                .enumerate()
            {
                let file = pack
                    .join("states")
                    .join(format!("hub_button_{kind}_{state}.png"));
                let fallback = pack.join(format!("hub_button_{kind}.png"));
                let path = if file.is_file() { file } else { fallback };
                art.buttons[kind_i][state_i] = load_png(
                    ctx,
                    &path,
                    &format!("hub_button_{kind}_{state}"),
                    &mut art.missing,
                );
            }
        }
        if !art.missing.is_empty() {
            eprintln!(
                "PURGATORY warning: Hub artwork missing or invalid: {}",
                art.missing.join(", ")
            );
        }
        art
    }

    pub fn install(ctx: &Context, art: Self) {
        ctx.data_mut(|data| data.insert_temp(egui::Id::new(ART_ID), Arc::new(art)));
    }

    pub fn get(ctx: &Context) -> Option<Arc<Self>> {
        ctx.data(|data| data.get_temp::<Arc<Self>>(egui::Id::new(ART_ID)))
    }

    pub fn button(&self, kind: ButtonKind, visual: ButtonVisual) -> Option<&TextureHandle> {
        self.buttons[kind_index(kind)][visual_index(visual)].as_ref()
    }
}

pub fn pack_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/dev/server_lab/assets")
}

pub fn splash_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../tools/dev/splash/assets")
}

/// Kept for the previous logo-path contract; Hub now prefers the splash wordmark.
#[must_use]
pub fn hub_logo_path() -> PathBuf {
    splash_dir().join("purgatory_brand_logo.png")
}

fn load_png(
    ctx: &Context,
    path: &Path,
    name: &str,
    missing: &mut Vec<String>,
) -> Option<TextureHandle> {
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(err) => {
            missing.push(format!("{} ({err})", path.display()));
            return None;
        }
    };
    let mut image = match image::load_from_memory(&bytes) {
        Ok(img) => img.to_rgba8(),
        Err(err) => {
            missing.push(format!("{} decode failed: {err}", path.display()));
            return None;
        }
    };
    let max_side = ctx.input(|input| input.max_texture_side).max(1) as u32;
    let (fit_w, fit_h) = fit_within_max_side(image.width(), image.height(), max_side);
    if fit_w != image.width() || fit_h != image.height() {
        image =
            image::imageops::resize(&image, fit_w, fit_h, image::imageops::FilterType::Triangle);
    }
    let size = [image.width() as usize, image.height() as usize];
    let color = ColorImage::from_rgba_unmultiplied(size, image.as_raw());
    Some(ctx.load_texture(name, color, TextureOptions::LINEAR))
}

/// Keep GPU uploads within egui's max texture side. UVs stay normalized.
pub fn fit_within_max_side(width: u32, height: u32, max_side: u32) -> (u32, u32) {
    if width == 0 || height == 0 || max_side == 0 {
        return (width.max(1), height.max(1));
    }
    let longest = width.max(height);
    if longest <= max_side {
        return (width, height);
    }
    let scale = max_side as f32 / longest as f32;
    let fitted_w = ((width as f32) * scale).round().max(1.0) as u32;
    let fitted_h = ((height as f32) * scale).round().max(1.0) as u32;
    (fitted_w.min(max_side), fitted_h.min(max_side))
}

pub fn paint_tiled(
    painter: &egui::Painter,
    texture: Option<&TextureHandle>,
    rect: Rect,
    fallback: Color32,
) {
    painter.rect_filled(rect, 0.0, fallback);
    let Some(texture) = texture else {
        return;
    };
    let tile = 256.0;
    let mut y = rect.top();
    while y < rect.bottom() {
        let mut x = rect.left();
        let h = (rect.bottom() - y).min(tile);
        while x < rect.right() {
            let w = (rect.right() - x).min(tile);
            let dest = Rect::from_min_size(Pos2::new(x, y), Vec2::new(w, h));
            let uv = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(w / tile, h / tile));
            painter.image(texture.id(), dest, uv, Color32::WHITE);
            x += tile;
        }
        y += tile;
    }
}

pub fn paint_banner(painter: &egui::Painter, texture: Option<&TextureHandle>, rect: Rect) {
    painter.rect_filled(rect, 0.0, theme::bg());
    let Some(texture) = texture else {
        return;
    };
    let tex = texture.size_vec2();
    if tex.x <= 1.0 || tex.y <= 1.0 || rect.width() <= 1.0 || rect.height() <= 1.0 {
        return;
    }
    let scale = rect.width() / tex.x;
    let drawn_h = tex.y * scale;
    if drawn_h <= rect.height() {
        let dest = Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - drawn_h),
            Vec2::new(rect.width(), drawn_h),
        );
        painter.image(
            texture.id(),
            dest,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return;
    }
    let visible = (rect.height() / drawn_h).clamp(0.0, 1.0);
    let v0 = 1.0 - visible;
    painter.image(
        texture.id(),
        rect,
        Rect::from_min_max(Pos2::new(0.0, v0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub fn paint_fitted(painter: &egui::Painter, texture: &TextureHandle, rect: Rect) {
    let size = texture.size_vec2();
    if size.x <= 1.0 || size.y <= 1.0 {
        return;
    }
    let scale = (rect.width() / size.x).min(rect.height() / size.y);
    let draw = Vec2::new(size.x * scale, size.y * scale);
    let dest = Rect::from_center_size(rect.center(), draw);
    painter.image(
        texture.id(),
        dest,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// 9-slice using source-texture margins. Destination corners keep V3 display thickness.
pub fn paint_nine_slice(
    painter: &egui::Painter,
    texture: &TextureHandle,
    dest: Rect,
    src_margin: f32,
    dest_margin: f32,
) {
    let tex = texture.size_vec2();
    if tex.x <= 1.0 || tex.y <= 1.0 || dest.width() <= 1.0 || dest.height() <= 1.0 {
        return;
    }
    let slices = nine_slice_rects(dest, tex, src_margin, dest_margin);
    for (dest_rect, uv) in slices {
        if dest_rect.width() > 0.0 && dest_rect.height() > 0.0 {
            painter.image(texture.id(), dest_rect, uv, Color32::WHITE);
        }
    }
}

pub fn nine_slice_rects(
    dest: Rect,
    tex: Vec2,
    src_margin: f32,
    dest_margin: f32,
) -> [(Rect, Rect); 9] {
    let src_m = src_margin.min(tex.x * 0.5).min(tex.y * 0.5).max(0.0);
    let dst_m = dest_margin
        .min(dest.width() * 0.5)
        .min(dest.height() * 0.5)
        .max(0.0);
    let sx = [0.0, src_m / tex.x, (tex.x - src_m) / tex.x, 1.0];
    let sy = [0.0, src_m / tex.y, (tex.y - src_m) / tex.y, 1.0];
    let dx = [
        dest.left(),
        dest.left() + dst_m,
        dest.right() - dst_m,
        dest.right(),
    ];
    let dy = [
        dest.top(),
        dest.top() + dst_m,
        dest.bottom() - dst_m,
        dest.bottom(),
    ];
    let mut out = [(Rect::NOTHING, Rect::NOTHING); 9];
    let mut i = 0;
    for row in 0..3 {
        for col in 0..3 {
            out[i] = (
                Rect::from_min_max(
                    Pos2::new(dx[col], dy[row]),
                    Pos2::new(dx[col + 1], dy[row + 1]),
                ),
                Rect::from_min_max(
                    Pos2::new(sx[col], sy[row]),
                    Pos2::new(sx[col + 1], sy[row + 1]),
                ),
            );
            i += 1;
        }
    }
    out
}

pub fn paint_button_slice(painter: &egui::Painter, texture: &TextureHandle, dest: Rect) {
    let tex = texture.size_vec2();
    if tex.x <= 1.0 || dest.width() <= 1.0 {
        return;
    }
    let scale = dest.height() / theme::BUTTON_SRC_H;
    let dest_cap = (theme::BUTTON_SRC_CAP * scale)
        .min(dest.width() * 0.5)
        .max(1.0);
    let src_u = theme::BUTTON_SRC_CAP / tex.x;
    let left = Rect::from_min_max(
        dest.left_top(),
        Pos2::new(dest.left() + dest_cap, dest.bottom()),
    );
    let mid = Rect::from_min_max(
        Pos2::new(dest.left() + dest_cap, dest.top()),
        Pos2::new(dest.right() - dest_cap, dest.bottom()),
    );
    let right = Rect::from_min_max(
        Pos2::new(dest.right() - dest_cap, dest.top()),
        dest.right_bottom(),
    );
    painter.image(
        texture.id(),
        left,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(src_u, 1.0)),
        Color32::WHITE,
    );
    if mid.width() > 0.0 {
        painter.image(
            texture.id(),
            mid,
            Rect::from_min_max(Pos2::new(src_u, 0.0), Pos2::new(1.0 - src_u, 1.0)),
            Color32::WHITE,
        );
    }
    painter.image(
        texture.id(),
        right,
        Rect::from_min_max(Pos2::new(1.0 - src_u, 0.0), Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

pub fn paint_panel(ui: &egui::Ui, rect: Rect, parchment: bool, foliage: bool) {
    let painter = ui.painter();
    let art = HubArt::get(ui.ctx());
    if parchment {
        paint_tiled(
            painter,
            art.as_ref().and_then(|art| art.parchment.as_ref()),
            rect.shrink(theme::PANEL_DISPLAY_MARGIN * 0.35),
            theme::parchment(),
        );
    } else {
        paint_tiled(
            painter,
            art.as_ref().and_then(|art| art.wood.as_ref()),
            rect,
            theme::panel(),
        );
    }
    if let Some(frame) = art.as_ref().and_then(|art| art.panel_frame.as_ref()) {
        paint_nine_slice(
            painter,
            frame,
            rect,
            theme::PANEL_SRC_MARGIN,
            theme::PANEL_DISPLAY_MARGIN,
        );
    } else {
        painter.rect_stroke(rect, 2.0, theme::card_stroke(), egui::StrokeKind::Inside);
    }
    if foliage && let Some(leaf) = art.as_ref().and_then(|art| art.foliage.as_ref()) {
        let size = 68.0;
        let dest = Rect::from_min_size(rect.left_top(), Vec2::splat(size));
        painter.image(
            leaf.id(),
            dest,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
}

pub fn atlas_uv(index: u8) -> Rect {
    let col = (index % 8) as f32;
    let row = (index / 8) as f32;
    Rect::from_min_max(
        Pos2::new(col / 8.0, row / 8.0),
        Pos2::new((col + 1.0) / 8.0, (row + 1.0) / 8.0),
    )
}

pub fn nav_icon_index(icon: NavIcon) -> u8 {
    match icon {
        NavIcon::Dashboard => 0,
        NavIcon::World => 1,
        NavIcon::Clients => 2,
        NavIcon::Server => 3,
        NavIcon::Content => 5,
        NavIcon::Logs => 6,
        NavIcon::Settings => 7,
        NavIcon::Validation => 21,
        NavIcon::Performance => 23,
        NavIcon::PhaseStats => 21,
        NavIcon::Diagnostics => 20,
        NavIcon::Database => 12,
    }
}

pub fn paint_atlas_icon(painter: &egui::Painter, rect: Rect, index: u8) {
    let Some(art) = painter
        .ctx()
        .data(|data| data.get_temp::<Arc<HubArt>>(egui::Id::new(ART_ID)))
    else {
        return;
    };
    let Some(atlas) = art.atlas.as_ref() else {
        return;
    };
    painter.image(atlas.id(), rect, atlas_uv(index), Color32::WHITE);
}

pub fn paint_activity_sigil(
    painter: &egui::Painter,
    center: Pos2,
    diameter: f32,
    elapsed_secs: f32,
    active: bool,
    error: bool,
) {
    let Some(art) = painter
        .ctx()
        .data(|data| data.get_temp::<Arc<HubArt>>(egui::Id::new(ART_ID)))
    else {
        return;
    };
    let rect = Rect::from_center_size(center, Vec2::splat(diameter));
    if let Some(sigil) = art.sigil.as_ref() {
        painter.image(
            sigil.id(),
            rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }
    if error {
        painter.text(
            center,
            egui::Align2::CENTER_CENTER,
            "!",
            theme::state_font(),
            theme::destructive(),
        );
        return;
    }
    if !active {
        return;
    }
    let radius = diameter * 0.51;
    let start = -std::f32::consts::FRAC_PI_2 + elapsed_secs * (std::f32::consts::TAU / 1.8);
    let span = 78.0_f32.to_radians();
    let steps = 18;
    let mut points = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = start + span * (i as f32 / steps as f32);
        points.push(Pos2::new(
            center.x + radius * t.cos(),
            center.y + radius * t.sin(),
        ));
    }
    painter.add(egui::Shape::line(
        points,
        egui::Stroke::new(diameter * 0.085, theme::brass()),
    ));
}

fn kind_index(kind: ButtonKind) -> usize {
    match kind {
        ButtonKind::Primary => 0,
        ButtonKind::Secondary => 1,
        ButtonKind::Danger => 2,
        ButtonKind::Dark => 3,
    }
}

fn visual_index(visual: ButtonVisual) -> usize {
    match visual {
        ButtonVisual::Normal => 0,
        ButtonVisual::Hover => 1,
        ButtonVisual::Pressed => 2,
        ButtonVisual::Disabled => 3,
    }
}

pub fn button_text_color(kind: ButtonKind, visual: ButtonVisual) -> Color32 {
    match (kind, visual) {
        (_, ButtonVisual::Disabled) => match kind {
            ButtonKind::Primary => Color32::from_rgb(192, 180, 162),
            ButtonKind::Secondary => Color32::from_rgb(52, 36, 24),
            ButtonKind::Danger => Color32::from_rgb(200, 184, 176),
            ButtonKind::Dark => Color32::from_rgb(178, 166, 150),
        },
        (ButtonKind::Primary, _) => Color32::from_rgb(255, 246, 224),
        (ButtonKind::Secondary, _) => Color32::from_rgb(44, 28, 16),
        (ButtonKind::Danger, _) => Color32::from_rgb(255, 238, 230),
        (ButtonKind::Dark, _) => Color32::from_rgb(238, 222, 192),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hub_logo_path_points_at_splash_wordmark() {
        let path = hub_logo_path();
        assert!(
            path.ends_with("purgatory_brand_logo.png"),
            "{}",
            path.display()
        );
        assert!(path.is_file(), "expected logo file at {}", path.display());
    }

    #[test]
    fn hub_font_pack_v2_bytes_are_present() {
        for (name, bytes) in [
            ("PurgatoryDisplay-Regular", FONT_DISPLAY_REGULAR),
            ("PurgatoryUI-Regular", FONT_UI_REGULAR),
            ("PurgatoryUI-Bold", FONT_UI_BOLD),
            ("PurgatoryUI-Italic", FONT_UI_ITALIC),
            ("PurgatoryUI-BoldItalic", FONT_UI_BOLD_ITALIC),
        ] {
            assert!(
                bytes.len() > 1_000,
                "{name}: expected embedded TTF bytes, got {}",
                bytes.len()
            );
            assert_eq!(
                &bytes[0..4],
                b"\x00\x01\x00\x00",
                "{name}: not a TrueType sfnt"
            );
        }
    }

    #[test]
    fn required_hub_artwork_is_present() {
        let pack = pack_dir();
        for name in [
            "hub_banner.png",
            "hub_logo_plaque.png",
            "hub_background_tile.png",
            "hub_wood_tile.png",
            "hub_parchment_tile.png",
            "hub_panel_frame.png",
            "hub_corner_foliage.png",
            "hub_button_primary.png",
            "hub_button_secondary.png",
            "hub_button_danger.png",
            "hub_button_dark.png",
            "hub_icons_atlas.png",
        ] {
            let path = pack.join(name);
            assert!(path.is_file(), "missing {}", path.display());
        }
        assert!(splash_dir().join("activity_sigil_base.png").is_file());
    }

    #[test]
    fn nine_slice_margins_are_source_texture_coordinates() {
        let dest = Rect::from_min_size(Pos2::ZERO, Vec2::new(200.0, 120.0));
        let tex = Vec2::splat(256.0);
        let slices = nine_slice_rects(
            dest,
            tex,
            theme::PANEL_SRC_MARGIN,
            theme::PANEL_DISPLAY_MARGIN,
        );
        let uv_corner = slices[0].1;
        assert!((uv_corner.width() - theme::PANEL_SRC_MARGIN / 256.0).abs() < 0.0001);
        let dest_corner = slices[0].0;
        assert!((dest_corner.width() - theme::PANEL_DISPLAY_MARGIN).abs() < 0.01);
        const {
            assert!(theme::PANEL_DISPLAY_MARGIN < theme::PANEL_SRC_MARGIN);
        }
        let rail = 18.0 * theme::PANEL_DISPLAY_SCALE;
        assert!((12.0..=16.0).contains(&rail));
    }

    #[test]
    fn atlas_cells_are_64px_on_512_sheet() {
        let uv = atlas_uv(9);
        assert!((uv.min.x - 0.125).abs() < f32::EPSILON);
        assert!((uv.min.y - 0.125).abs() < f32::EPSILON);
        assert!((uv.width() - 0.125).abs() < f32::EPSILON);
    }

    #[test]
    fn oversized_banner_fits_egui_texture_limit() {
        assert_eq!(fit_within_max_side(2560, 400, 2048), (2048, 320));
        assert_eq!(fit_within_max_side(512, 512, 2048), (512, 512));
    }
}

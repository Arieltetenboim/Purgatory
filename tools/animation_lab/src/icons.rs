//! Timeline toolbar icons from `assets/icons/*.svg` (owner-approved pack).

use eframe::egui::{
    self, Button, ColorImage, Image, Response, TextureHandle, TextureOptions, Ui, Vec2,
};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg::{Options, Resolvers, Tree};

const ICON_PX: u32 = 48;
const BUTTON_PX: f32 = 22.0;

/// Rasterized SVG textures for the Animation Lab timeline toolbar.
pub struct TimelineIcons {
    pub play: TextureHandle,
    pub pause: TextureHandle,
    pub prev_key: TextureHandle,
    pub next_key: TextureHandle,
    pub loop_toggle: TextureHandle,
    pub auto_key_on: TextureHandle,
    pub auto_key_off: TextureHandle,
    pub set_key: TextureHandle,
    pub set_bone_keys: TextureHandle,
    pub discard_pose: TextureHandle,
    pub add_key: TextureHandle,
    pub delete_keys: TextureHandle,
    pub duplicate_keys: TextureHandle,
    pub copy_keys: TextureHandle,
    pub paste_keys: TextureHandle,
    pub copy_pose: TextureHandle,
    pub copy_bone_pose: TextureHandle,
    pub paste_pose: TextureHandle,
    pub paste_reversed: TextureHandle,
    pub pose_to_start: TextureHandle,
    pub select_at_playhead: TextureHandle,
    pub select_all_visible: TextureHandle,
    pub delete_at_playhead: TextureHandle,
    pub frame_all: TextureHandle,
    pub frame_selected: TextureHandle,
}

impl TimelineIcons {
    pub fn load(ctx: &egui::Context) -> Self {
        Self {
            play: load(ctx, "play", include_str!("../assets/icons/play.svg")),
            pause: load(ctx, "pause", include_str!("../assets/icons/pause.svg")),
            prev_key: load(
                ctx,
                "prev_key",
                include_str!("../assets/icons/prev_key.svg"),
            ),
            next_key: load(
                ctx,
                "next_key",
                include_str!("../assets/icons/next_key.svg"),
            ),
            loop_toggle: load(ctx, "loop", include_str!("../assets/icons/loop.svg")),
            auto_key_on: load(
                ctx,
                "auto_key_on",
                include_str!("../assets/icons/auto_key_on.svg"),
            ),
            auto_key_off: load(
                ctx,
                "auto_key_off",
                include_str!("../assets/icons/auto_key_off.svg"),
            ),
            set_key: load(ctx, "set_key", include_str!("../assets/icons/set_key.svg")),
            set_bone_keys: load(
                ctx,
                "set_bone_keys",
                include_str!("../assets/icons/set_bone_keys.svg"),
            ),
            discard_pose: load(
                ctx,
                "discard_pose",
                include_str!("../assets/icons/discard_pose.svg"),
            ),
            add_key: load(ctx, "add_key", include_str!("../assets/icons/add_key.svg")),
            delete_keys: load(
                ctx,
                "delete_keys",
                include_str!("../assets/icons/delete_keys.svg"),
            ),
            duplicate_keys: load(
                ctx,
                "duplicate_keys",
                include_str!("../assets/icons/duplicate_keys.svg"),
            ),
            copy_keys: load(
                ctx,
                "copy_keys",
                include_str!("../assets/icons/copy_keys.svg"),
            ),
            paste_keys: load(
                ctx,
                "paste_keys",
                include_str!("../assets/icons/paste_keys.svg"),
            ),
            copy_pose: load(
                ctx,
                "copy_pose",
                include_str!("../assets/icons/copy_pose.svg"),
            ),
            copy_bone_pose: load(
                ctx,
                "copy_bone_pose",
                include_str!("../assets/icons/copy_bone_pose.svg"),
            ),
            paste_pose: load(
                ctx,
                "paste_pose",
                include_str!("../assets/icons/paste_pose.svg"),
            ),
            paste_reversed: load(
                ctx,
                "paste_reversed",
                include_str!("../assets/icons/paste_reversed.svg"),
            ),
            pose_to_start: load(
                ctx,
                "pose_to_start",
                include_str!("../assets/icons/pose_to_start.svg"),
            ),
            select_at_playhead: load(
                ctx,
                "select_at_playhead",
                include_str!("../assets/icons/select_at_playhead.svg"),
            ),
            select_all_visible: load(
                ctx,
                "select_all_visible",
                include_str!("../assets/icons/select_all_visible.svg"),
            ),
            delete_at_playhead: load(
                ctx,
                "delete_at_playhead",
                include_str!("../assets/icons/delete_at_playhead.svg"),
            ),
            frame_all: load(
                ctx,
                "frame_all",
                include_str!("../assets/icons/frame_all.svg"),
            ),
            frame_selected: load(
                ctx,
                "frame_selected",
                include_str!("../assets/icons/frame_selected.svg"),
            ),
        }
    }
}

fn load(ctx: &egui::Context, name: &str, svg: &str) -> TextureHandle {
    let color = rasterize_svg(svg).unwrap_or_else(|err| {
        panic!("Animation Lab icon `{name}` failed to rasterize: {err}");
    });
    ctx.load_texture(
        format!("anim_lab_icon_{name}"),
        color,
        TextureOptions::LINEAR,
    )
}

fn rasterize_svg(svg: &str) -> Result<ColorImage, String> {
    let tree = Tree::from_str(svg, &Options::default(), &Resolvers::default())
        .map_err(|e| e.to_string())?;
    let size = tree.size();
    let scale = ICON_PX as f32 / size.width().max(size.height()).max(1.0);
    let mut pixmap =
        Pixmap::new(ICON_PX, ICON_PX).ok_or_else(|| "pixmap alloc failed".to_string())?;
    let transform = Transform::from_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(ColorImage::from_rgba_unmultiplied(
        [ICON_PX as usize, ICON_PX as usize],
        pixmap.data(),
    ))
}

fn icon_image(tex: &TextureHandle) -> Image<'static> {
    Image::new((tex.id(), Vec2::splat(BUTTON_PX)))
}

/// Icon toolbar button; tooltip carries the action label (icons are white; UI tints via egui).
pub fn icon_button(ui: &mut Ui, tex: &TextureHandle, tooltip: &str) -> Response {
    ui.add(Button::image(icon_image(tex)).frame(true))
        .on_hover_text(tooltip)
}

/// Toggle-style icon button (selected state for Auto Key / Loop).
pub fn icon_toggle(ui: &mut Ui, tex: &TextureHandle, selected: bool, tooltip: &str) -> Response {
    ui.add(
        Button::image(icon_image(tex))
            .frame(true)
            .selected(selected)
            .frame_when_inactive(selected),
    )
    .on_hover_text(tooltip)
}

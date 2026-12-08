//! Animation Lab Master V1 body preview.
//!
//! Uses the shared `purgatory-character-presentation` deform path. egui texture
//! upload and painting stay Lab-local; no client dependency.

use std::collections::HashMap;

use eframe::egui::{
    Color32, ColorImage, Mesh, Painter, Pos2, TextureHandle, TextureId, TextureOptions,
};
use purgatory_character_presentation::Facing;
use purgatory_character_presentation::master_v1::{self, DeformResult};
use purgatory_character_presentation::scale::CHARACTER_VISUAL_SCALE_115;
use purgatory_skeleton::{LocalPose, WorldPose};

use crate::preview::PreviewCamera;

/// Cached egui textures for Master V1 layers.
pub struct MasterV1Textures {
    by_id: HashMap<&'static str, TextureHandle>,
}

impl MasterV1Textures {
    pub fn ensure(ctx: &eframe::egui::Context, slot: &mut Option<Self>) {
        if slot.is_some() {
            return;
        }
        let mut by_id = HashMap::new();
        for asset in master_v1::embedded_textures() {
            let image = image::load_from_memory(asset.png)
                .expect("master_v1 png")
                .to_rgba8();
            let size = [image.width() as usize, image.height() as usize];
            let color = ColorImage::from_rgba_unmultiplied(size, image.as_raw());
            let handle = ctx.load_texture(
                format!("master_v1.{}", asset.id),
                color,
                TextureOptions::NEAREST,
            );
            by_id.insert(asset.id, handle);
        }
        *slot = Some(Self { by_id });
    }

    fn texture_id(&self, layer_id: &str) -> Option<TextureId> {
        self.by_id.get(layer_id).map(TextureHandle::id)
    }
}

#[must_use]
pub fn preview_facing(facing_left: bool) -> Facing {
    if facing_left {
        Facing::Left
    } else {
        Facing::Right
    }
}

/// Deform Master V1 for the current engine-space preview pose.
#[must_use]
pub fn deform_for_preview(world: &WorldPose, facing_left: bool) -> Option<DeformResult> {
    master_v1::deform(
        world,
        CHARACTER_VISUAL_SCALE_115,
        preview_facing(facing_left),
    )
}

/// Art-rig joint positions in the same presentation space as Master V1 mesh paint.
#[must_use]
pub fn art_rig_joints(engine_local: &LocalPose, facing_left: bool) -> Option<Vec<[f32; 2]>> {
    master_v1::art_presentation_joints(
        engine_local,
        CHARACTER_VISUAL_SCALE_115,
        preview_facing(facing_left),
    )
}

/// Paint skinned Master V1 layers. Positions are already facing-mirrored by deform.
pub fn paint_master_v1(
    painter: &Painter,
    cam: &PreviewCamera,
    drawn: &DeformResult,
    textures: &MasterV1Textures,
) {
    for layer in &drawn.layers {
        let Some(tex_id) = textures.texture_id(layer.id) else {
            continue;
        };
        let mut mesh = Mesh::with_texture(tex_id);
        mesh.vertices.reserve(layer.vertices.len());
        for vertex in &layer.vertices {
            let canvas = cam.to_canvas(vertex.position);
            mesh.vertices.push(eframe::egui::epaint::Vertex {
                pos: Pos2::new(canvas[0], canvas[1]),
                uv: Pos2::new(vertex.uv[0], vertex.uv[1]),
                color: Color32::WHITE,
            });
        }
        mesh.indices
            .extend(layer.indices.iter().map(|index| u32::from(*index)));
        painter.add(eframe::egui::Shape::mesh(mesh));
    }
}

//! Client adapter for Development Master V1.
//!
//! Retarget + LBS live in `purgatory-character-presentation`. This module owns
//! AssetRuntime registration and wgpu `MeshSplice` conversion only.

use purgatory_character_presentation::Facing as SharedFacing;
use purgatory_character_presentation::master_v1::{self as shared, ASSET_PREFIX, DeformResult};
use purgatory_skeleton::WorldPose;

use crate::asset_runtime::AssetRuntime;
use crate::renderer::{MeshSplice, MeshVertex, SpriteTextureId};

use super::full_body::FullBodyDraw;
use super::state::Facing;

pub(super) const ASSET_COUNT: usize = shared::ASSET_COUNT;

pub(crate) fn register_assets(assets: &mut AssetRuntime) -> Result<(), String> {
    for asset in shared::embedded_textures() {
        assets.register_png(&format!("{ASSET_PREFIX}{}", asset.id), asset.png)?;
    }
    Ok(())
}

pub(crate) fn draw(
    assets: &AssetRuntime,
    engine_world: &WorldPose,
    preview_scale: f32,
    facing: Facing,
) -> Option<FullBodyDraw> {
    let drawn = shared::deform(engine_world, preview_scale, to_shared_facing(facing))?;
    let meshes = to_mesh_splices(assets, &drawn)?;
    Some(FullBodyDraw {
        quads: Vec::new(),
        meshes,
        deform_us: drawn.deform_us,
        prepare_us: drawn.prepare_us,
        vertices: drawn.vertices,
        indices: drawn.indices,
        rigid_regions: 7,
        smooth_regions: 4,
        draw_runs_upper_bound: drawn.layers.len() as u32,
    })
}

pub(super) fn texture(assets: &AssetRuntime, id: &str) -> Option<SpriteTextureId> {
    assets.texture_for_key(&format!("{ASSET_PREFIX}{id}"))
}

pub(super) fn limb_asset_id(limb: super::weighted_mesh::LimbTarget) -> &'static str {
    match limb {
        super::weighted_mesh::LimbTarget::NearArm => "arm_near",
        super::weighted_mesh::LimbTarget::FarArm => "arm_far",
        super::weighted_mesh::LimbTarget::NearLeg => "leg_near",
        super::weighted_mesh::LimbTarget::FarLeg => "leg_far",
    }
}

fn to_shared_facing(facing: Facing) -> SharedFacing {
    match facing {
        Facing::Right => SharedFacing::Right,
        Facing::Left => SharedFacing::Left,
    }
}

fn to_mesh_splices(assets: &AssetRuntime, drawn: &DeformResult) -> Option<Vec<MeshSplice>> {
    let mut meshes = Vec::with_capacity(drawn.layers.len());
    for layer in &drawn.layers {
        let texture = texture(assets, layer.id)?;
        meshes.push(MeshSplice {
            before_quad: 0,
            texture,
            vertices: layer
                .vertices
                .iter()
                .map(|vertex| MeshVertex {
                    position: vertex.position,
                    color: [1.0, 1.0, 1.0, 1.0],
                    uv: vertex.uv,
                })
                .collect(),
            indices: layer.indices.clone(),
        });
    }
    Some(meshes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::character_presentation::{
        CHARACTER_COLLISION_FOOT_OVERLAP, SOLE_GROUND_ALIGN_TOLERANCE, skeleton_root,
    };
    use crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115;
    use purgatory_simulation::PLAYER_HALF_EXTENTS;
    use purgatory_skeleton::{LocalPose, ROOT, WorldPose, evaluate, humanoid_v0};

    fn assets() -> AssetRuntime {
        let mut assets = AssetRuntime::new();
        register_assets(&mut assets).unwrap();
        assets
    }

    #[test]
    fn grounded_sole_aligns_with_collision_aabb_bottom() {
        let body_center = [0.0_f32, 1.0];
        let aabb_bottom = body_center[1] - PLAYER_HALF_EXTENTS[1];
        let root = skeleton_root(body_center);
        assert!(
            (root[1] - (aabb_bottom + CHARACTER_COLLISION_FOOT_OVERLAP)).abs() < 1.0e-5,
            "skeleton_root must apply the presentation foot overlap"
        );

        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(ROOT).unwrap().translation = root;
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();

        let assets = assets();
        let drawn = draw(&assets, &world, CHARACTER_VISUAL_SCALE_115, Facing::Right).unwrap();
        let sole_y = drawn
            .meshes
            .iter()
            .flat_map(|mesh| mesh.vertices.iter())
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let delta = sole_y - aabb_bottom;
        assert!(
            delta.abs() <= SOLE_GROUND_ALIGN_TOLERANCE,
            "Master V1 sole vs AABB bottom: sole={sole_y} aabb_bottom={aabb_bottom} delta={delta} tol={SOLE_GROUND_ALIGN_TOLERANCE}"
        );
    }

    #[test]
    fn register_assets_matches_shared_count() {
        let assets = assets();
        assert_eq!(assets.resource_count(), ASSET_COUNT);
    }

    #[test]
    fn left_and_right_facings_are_not_the_same_pose() {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(ROOT).unwrap().translation = skeleton_root([0.0, 1.0]);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        let assets = assets();
        let right = draw(&assets, &world, 1.0, Facing::Right).unwrap();
        let left = draw(&assets, &world, 1.0, Facing::Left).unwrap();
        let right_x = right.meshes[0].vertices[0].position[0];
        let left_x = left.meshes[0].vertices[0].position[0];
        assert_ne!(right_x, left_x);
    }
}

//! DEV-only Development Character Master V1 candidate.
//!
//! Vertices are authored in art-space bind-world. Skinning uses art-space
//! inverse binds plus local pose deltas retargeted from the live Humanoid V0
//! pose. This does not replace the frozen engine bind or Full-Body V1 art.
//!
//! Anatomical continuity: `base_torso` is densified at load and weighted across
//! `PELVIS`↔`TORSO` so the waist stays attached under torso twist. See
//! `docs/CHARACTER_SKELETON_ARCHITECTURE.md`.

use std::sync::OnceLock;
use std::time::Instant;

use purgatory_skeleton::{
    BONE_COUNT, BoneIndex, BoneTransform, LocalPose, PELVIS, ROOT, TORSO, WorldPose, evaluate,
    humanoid_v0,
};

use crate::asset_runtime::AssetRuntime;
use crate::renderer::{MeshSplice, MeshVertex, SpriteTextureId};
use crate::skeleton_debug::{sanitize_preview_scale, scale_about_root};

use super::full_body::FullBodyDraw;
use super::state::Facing;
use super::weighted_mesh::{Influence, MAX_INFLUENCES, WeightedMesh, WeightedVertex};

const PREFIX: &str = "character.master_v1.";
const MESH_JSON: &str =
    include_str!("../../../../Graphic/character/authoring/character_master_v1/mesh.json");

/// Draw order matches the offline package (`manifest.json`).
const DRAW_ORDER: &[&str] = &[
    "hand_far",
    "arm_far",
    "foot_far",
    "leg_far",
    "foot_near",
    "leg_near",
    "base_pelvis",
    "base_torso",
    "base_head",
    "hand_near",
    "arm_near",
];

/// Vertical densify rows for `base_torso` so waist vertices can blend PELVIS↔TORSO.
/// Source package ships a rigid 4-vert torso quad; continuity is a runtime contract.
const TORSO_WAIST_ROWS: usize = 8;

/// Art-space local bind translations (wu). All rotations are zero; far forearm
/// does **not** carry the engine's +0.50 rad bind twist. Source:
/// `checks/bind_comparison.json` → `proposed_art_local_translation_wu`.
const ART_BIND_LOCALS: [BoneTransform; BONE_COUNT as usize] = [
    tr(0.0, 0.0),
    tr(0.025, 0.348_333_33),
    tr(-0.001_666_666_7, 0.19),
    tr(-0.025, 0.103_333_34),
    tr(-0.09, 0.033_333_335),
    tr(-0.05, -0.115),
    tr(-0.031_666_668, -0.116_666_67),
    tr(0.056_666_67, 0.038_333_334),
    tr(0.031_666_666, -0.115),
    tr(0.038_333_334, -0.121_666_67),
    tr(-0.038_333_334, -0.018_333_334),
    tr(-0.045, -0.131_666_67),
    tr(-0.036_666_67, -0.135),
    tr(0.046_666_667, -0.018_333_334),
    tr(0.005, -0.131_666_67),
    tr(-0.001_666_666_7, -0.133_333_34),
];

const fn tr(x: f32, y: f32) -> BoneTransform {
    BoneTransform::from_translation_rotation([x, y], 0.0)
}

#[derive(Clone, Copy)]
struct EmbeddedAsset {
    id: &'static str,
    png: &'static [u8],
}

macro_rules! asset {
    ($id:literal) => {
        EmbeddedAsset {
            id: $id,
            png: include_bytes!(concat!(
                "../../../../Graphic/character/authoring/character_master_v1/textures/",
                $id,
                ".png"
            )),
        }
    };
}

pub(super) const ASSET_COUNT: usize = 11;

const ASSETS: &[EmbeddedAsset] = &[
    asset!("hand_far"),
    asset!("arm_far"),
    asset!("foot_far"),
    asset!("leg_far"),
    asset!("foot_near"),
    asset!("leg_near"),
    asset!("base_pelvis"),
    asset!("base_torso"),
    asset!("base_head"),
    asset!("hand_near"),
    asset!("arm_near"),
];

struct LayerMesh {
    id: &'static str,
    mesh: WeightedMesh,
}

struct Catalog {
    layers: Vec<LayerMesh>,
}

pub(crate) fn register_assets(assets: &mut AssetRuntime) -> Result<(), String> {
    for asset in ASSETS {
        assets.register_png(&format!("{PREFIX}{}", asset.id), asset.png)?;
    }
    Ok(())
}

pub(crate) fn draw(
    assets: &AssetRuntime,
    engine_world: &WorldPose,
    preview_scale: f32,
    facing: Facing,
) -> Option<FullBodyDraw> {
    let started = Instant::now();
    let catalog = catalog().ok()?;
    let scale = sanitize_preview_scale(preview_scale);
    let engine_local = locals_from_world(engine_world)?;
    let art_world = retarget_art_world(&engine_local)?;
    let inverses = art_bind_inverses();
    let root = art_world.get(ROOT)?.translation;

    let mut meshes = Vec::with_capacity(catalog.layers.len());
    let mut deform_us = 0u32;
    let mut vertices = 0u32;
    let mut indices = 0u32;
    for layer in &catalog.layers {
        let texture = texture(assets, layer.id)?;
        let deform_started = Instant::now();
        let skinned = skin_layer(&layer.mesh, &art_world, inverses, root, scale, facing)?;
        deform_us = deform_us.saturating_add(elapsed_us(deform_started));
        vertices = vertices.saturating_add(skinned.len() as u32);
        indices = indices.saturating_add(layer.mesh.indices().len() as u32);
        meshes.push(MeshSplice {
            before_quad: 0,
            texture,
            vertices: skinned,
            indices: layer.mesh.indices().to_vec(),
        });
    }

    let prepare_us = elapsed_us(started).saturating_sub(deform_us);
    Some(FullBodyDraw {
        quads: Vec::new(),
        meshes,
        deform_us,
        prepare_us,
        vertices,
        indices,
        rigid_regions: 7,
        smooth_regions: 4,
        draw_runs_upper_bound: DRAW_ORDER.len() as u32,
    })
}

fn catalog() -> Result<&'static Catalog, String> {
    static CACHE: OnceLock<Result<Catalog, String>> = OnceLock::new();
    match CACHE.get_or_init(load_catalog) {
        Ok(catalog) => Ok(catalog),
        Err(err) => Err(err.clone()),
    }
}

fn load_catalog() -> Result<Catalog, String> {
    let root: serde_json::Value =
        serde_json::from_str(MESH_JSON).map_err(|err| format!("master_v1 mesh.json: {err}"))?;
    let components = root
        .get("components")
        .and_then(|value| value.as_object())
        .ok_or_else(|| "master_v1 mesh.json missing components".to_string())?;
    let bind = art_bind_world();
    let y_pelvis = bind
        .get(PELVIS)
        .ok_or_else(|| "art bind missing PELVIS".to_string())?
        .translation[1];
    let y_torso = bind
        .get(TORSO)
        .ok_or_else(|| "art bind missing TORSO".to_string())?
        .translation[1];
    let mut layers = Vec::with_capacity(DRAW_ORDER.len());
    for &id in DRAW_ORDER {
        let component = components
            .get(id)
            .ok_or_else(|| format!("master_v1 missing component {id}"))?;
        let mut mesh =
            parse_component(component).map_err(|err| format!("master_v1 component {id}: {err}"))?;
        if id == "base_torso" {
            mesh = densify_torso_waist_blend(&mesh, y_pelvis, y_torso)
                .map_err(|err| format!("master_v1 torso waist blend: {err}"))?;
        }
        layers.push(LayerMesh { id, mesh });
    }
    Ok(Catalog { layers })
}

/// Replace a rigid torso quad with a vertically densified strip whose lower
/// vertices follow PELVIS and upper vertices follow TORSO. No per-frame offsets.
fn densify_torso_waist_blend(
    source: &WeightedMesh,
    y_pelvis: f32,
    y_torso: f32,
) -> Result<WeightedMesh, String> {
    if source.vertices().len() != 4 {
        return Err(format!(
            "expected rigid torso quad, got {} verts",
            source.vertices().len()
        ));
    }
    let mut x_min = f32::INFINITY;
    let mut x_max = f32::NEG_INFINITY;
    let mut y_min = f32::INFINITY;
    let mut y_max = f32::NEG_INFINITY;
    for vertex in source.vertices() {
        x_min = x_min.min(vertex.position[0]);
        x_max = x_max.max(vertex.position[0]);
        y_min = y_min.min(vertex.position[1]);
        y_max = y_max.max(vertex.position[1]);
    }
    if !(x_max > x_min && y_max > y_min) {
        return Err("degenerate torso bounds".to_string());
    }
    let rows = TORSO_WAIST_ROWS.max(2);
    let mut vertices = Vec::with_capacity(rows * 2);
    for row in 0..rows {
        let v = row as f32 / (rows - 1) as f32;
        let y = y_max + (y_min - y_max) * v;
        let (w_torso, w_pelvis) = torso_pelvis_weights(y, y_pelvis, y_torso);
        for &(x, u) in &[(x_min, 0.0_f32), (x_max, 1.0_f32)] {
            vertices.push(dual_influence_vertex(
                [x, y],
                [u, v],
                TORSO,
                w_torso,
                PELVIS,
                w_pelvis,
            ));
        }
    }
    let mut indices = Vec::with_capacity((rows - 1) * 6);
    for row in 0..(rows - 1) {
        let i0 = (row * 2) as u16;
        let i1 = i0 + 1;
        let i2 = i0 + 2;
        let i3 = i0 + 3;
        // Match parse_component winding (CCW in +Y-up after offline flip).
        indices.extend_from_slice(&[i0, i2, i1, i1, i2, i3]);
    }
    WeightedMesh::try_new(vertices, indices, usize::from(BONE_COUNT))
        .map_err(|err| format!("{err:?}"))
}

fn torso_pelvis_weights(y: f32, y_pelvis: f32, y_torso: f32) -> (f32, f32) {
    if y_torso <= y_pelvis {
        return (1.0, 0.0);
    }
    // Keep the painted waist / lower shirt on PELVIS. Blend only in the upper
    // third of the pelvis→torso span so the chest can twist without opening a
    // silhouette notch above the hips.
    let span = y_torso - y_pelvis;
    let blend_lo = y_pelvis + span * 0.62;
    let blend_hi = y_torso;
    if y <= blend_lo {
        return (0.0, 1.0);
    }
    if y >= blend_hi {
        return (1.0, 0.0);
    }
    let t = ((y - blend_lo) / (blend_hi - blend_lo)).clamp(0.0, 1.0);
    let t = t * t * (3.0 - 2.0 * t);
    (t, 1.0 - t)
}

fn dual_influence_vertex(
    position: [f32; 2],
    uv: [f32; 2],
    bone_a: BoneIndex,
    weight_a: f32,
    bone_b: BoneIndex,
    weight_b: f32,
) -> WeightedVertex {
    let mut stored = [Influence {
        bone: BoneIndex::from_u8(0),
        weight: 0.0,
    }; MAX_INFLUENCES];
    if weight_b <= f32::EPSILON {
        stored[0] = Influence {
            bone: bone_a,
            weight: 1.0,
        };
        return WeightedVertex::new(position, uv, stored, 1);
    }
    if weight_a <= f32::EPSILON {
        stored[0] = Influence {
            bone: bone_b,
            weight: 1.0,
        };
        return WeightedVertex::new(position, uv, stored, 1);
    }
    stored[0] = Influence {
        bone: bone_a,
        weight: weight_a,
    };
    stored[1] = Influence {
        bone: bone_b,
        weight: weight_b,
    };
    WeightedVertex::new(position, uv, stored, 2)
}

fn parse_component(component: &serde_json::Value) -> Result<WeightedMesh, String> {
    let positions = component
        .get("vertices_wu")
        .and_then(|value| value.as_array())
        .ok_or_else(|| "missing vertices_wu".to_string())?;
    let uvs = component
        .get("uv")
        .and_then(|value| value.as_array())
        .ok_or_else(|| "missing uv".to_string())?;
    let triangles = component
        .get("triangles")
        .and_then(|value| value.as_array())
        .ok_or_else(|| "missing triangles".to_string())?;
    let influences = component
        .get("influences")
        .and_then(|value| value.as_array())
        .ok_or_else(|| "missing influences".to_string())?;
    if positions.len() != uvs.len() || positions.len() != influences.len() {
        return Err("vertex attribute length mismatch".to_string());
    }
    let mut vertices = Vec::with_capacity(positions.len());
    for index in 0..positions.len() {
        let position = parse_vec2(&positions[index])?;
        let uv = parse_vec2(&uvs[index])?;
        let influence_list = influences[index]
            .as_array()
            .ok_or_else(|| format!("influence[{index}] not array"))?;
        let mut stored = [Influence {
            bone: BoneIndex::from_u8(0),
            weight: 0.0,
        }; MAX_INFLUENCES];
        let count = influence_list.len().min(MAX_INFLUENCES);
        for (slot, influence) in influence_list.iter().take(count).enumerate() {
            let bone = influence
                .get("bone")
                .and_then(|value| value.as_u64())
                .ok_or_else(|| format!("influence[{index}].bone"))?;
            if bone >= u64::from(BONE_COUNT) {
                return Err(format!("bone id {bone} out of range"));
            }
            let weight = influence
                .get("weight")
                .and_then(|value| value.as_f64())
                .ok_or_else(|| format!("influence[{index}].weight"))?
                as f32;
            stored[slot] = Influence {
                bone: BoneIndex::from_u8(bone as u8),
                weight,
            };
        }
        vertices.push(WeightedVertex::new(position, uv, stored, count as u8));
    }
    let mut indices = Vec::with_capacity(triangles.len() * 3);
    for triangle in triangles {
        let tri = triangle
            .as_array()
            .ok_or_else(|| "triangle not array".to_string())?;
        if tri.len() != 3 {
            return Err("triangle must have 3 indices".to_string());
        }
        // Offline triangles are CCW in pixel-down axes; reverse for +Y-up world.
        for &slot in &[0usize, 2, 1] {
            let index = tri[slot]
                .as_u64()
                .ok_or_else(|| "triangle index".to_string())?;
            if index > u64::from(u16::MAX) {
                return Err("triangle index exceeds u16".to_string());
            }
            indices.push(index as u16);
        }
    }
    WeightedMesh::try_new(vertices, indices, usize::from(BONE_COUNT))
        .map_err(|err| format!("{err:?}"))
}

fn parse_vec2(value: &serde_json::Value) -> Result<[f32; 2], String> {
    let array = value
        .as_array()
        .ok_or_else(|| "expected [x, y]".to_string())?;
    if array.len() != 2 {
        return Err("expected [x, y]".to_string());
    }
    let x = array[0]
        .as_f64()
        .ok_or_else(|| "non-finite x".to_string())? as f32;
    let y = array[1]
        .as_f64()
        .ok_or_else(|| "non-finite y".to_string())? as f32;
    if !x.is_finite() || !y.is_finite() {
        return Err("non-finite vec2".to_string());
    }
    Ok([x, y])
}

fn locals_from_world(world: &WorldPose) -> Option<LocalPose> {
    let def = humanoid_v0();
    if world.bone_count() != def.bone_count() {
        return None;
    }
    let mut local = LocalPose::with_identity(def.bone_count());
    for index in 0..def.bone_count() {
        let bone = BoneIndex::from_u8(index as u8);
        let world_xf = world.get(bone)?;
        let local_xf = match def.parent(bone) {
            None => world_xf,
            Some(parent) => world.get(parent)?.inverse().compose(world_xf),
        };
        *local.get_mut(bone)? = local_xf;
    }
    Some(local)
}

/// Apply engine local pose deltas onto the art-space bind, then evaluate.
fn retarget_art_world(engine_local: &LocalPose) -> Option<WorldPose> {
    let def = humanoid_v0();
    if engine_local.bone_count() != def.bone_count() {
        return None;
    }
    let mut art_local = LocalPose::with_identity(def.bone_count());
    for (index, art_bind) in ART_BIND_LOCALS.iter().enumerate().take(def.bone_count()) {
        let bone = BoneIndex::from_u8(index as u8);
        let engine_bind = def.bind_local(bone)?;
        let pose_local = engine_local.get(bone)?;
        let delta = engine_bind.inverse().compose(pose_local);
        *art_local.get_mut(bone)? = art_bind.compose(delta);
    }
    let mut art_world = WorldPose::new(def);
    evaluate(def, &art_local, &mut art_world).ok()?;
    Some(art_world)
}

fn art_bind_world() -> WorldPose {
    let def = humanoid_v0();
    let mut local = LocalPose::with_identity(def.bone_count());
    for (index, bind) in ART_BIND_LOCALS.iter().enumerate() {
        *local
            .get_mut(BoneIndex::from_u8(index as u8))
            .expect("art bind bone") = *bind;
    }
    let mut world = WorldPose::new(def);
    evaluate(def, &local, &mut world).expect("art bind evaluates");
    world
}

fn art_bind_inverses() -> &'static [BoneTransform] {
    static CACHE: OnceLock<Vec<BoneTransform>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let world = art_bind_world();
        (0..usize::from(BONE_COUNT))
            .map(|index| {
                world
                    .get(BoneIndex::from_u8(index as u8))
                    .unwrap_or(BoneTransform::IDENTITY)
                    .inverse()
            })
            .collect()
    })
}

fn skin_layer(
    mesh: &WeightedMesh,
    art_world: &WorldPose,
    inverses: &[BoneTransform],
    root: [f32; 2],
    scale: f32,
    facing: Facing,
) -> Option<Vec<MeshVertex>> {
    let mut skin_xf = [BoneTransform::IDENTITY; BONE_COUNT as usize];
    for index in 0..usize::from(BONE_COUNT) {
        let current = art_world.get(BoneIndex::from_u8(index as u8))?;
        skin_xf[index] = current.compose(inverses[index]);
    }
    let mut out = Vec::with_capacity(mesh.vertices().len());
    for vertex in mesh.vertices() {
        let mut position = [0.0, 0.0];
        for influence in vertex.influence_slice() {
            let transformed = skin_xf[influence.bone.as_usize()].transform_point(vertex.position);
            position[0] += influence.weight * transformed[0];
            position[1] += influence.weight * transformed[1];
        }
        let mut position = scale_about_root(position, root, scale);
        if facing == Facing::Left {
            position[0] = root[0] * 2.0 - position[0];
        }
        out.push(MeshVertex {
            position,
            color: [1.0, 1.0, 1.0, 1.0],
            uv: vertex.uv,
        });
    }
    Some(out)
}

pub(super) fn texture(assets: &AssetRuntime, id: &str) -> Option<SpriteTextureId> {
    assets.texture_for_key(&format!("{PREFIX}{id}"))
}

pub(super) fn limb_asset_id(limb: super::weighted_mesh::LimbTarget) -> &'static str {
    match limb {
        super::weighted_mesh::LimbTarget::NearArm => "arm_near",
        super::weighted_mesh::LimbTarget::FarArm => "arm_far",
        super::weighted_mesh::LimbTarget::NearLeg => "leg_near",
        super::weighted_mesh::LimbTarget::FarLeg => "leg_far",
    }
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{
        HAND_FRONT, HEAD, LOWER_ARM_FRONT, LOWER_LEG_FRONT, LocalPose, UPPER_ARM_FRONT,
        UPPER_LEG_FRONT, evaluate, humanoid_v0,
    };

    /// Source package verts (1596) replace rigid torso 4 with densified strip.
    const EXPECTED_VERTS: u32 = (1596 - 4 + TORSO_WAIST_ROWS * 2) as u32;

    fn assets() -> AssetRuntime {
        let mut assets = AssetRuntime::new();
        register_assets(&mut assets).unwrap();
        assets
    }

    fn engine_bind_world() -> WorldPose {
        let def = humanoid_v0();
        let local = LocalPose::from_bind(def);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    fn layer_index(id: &str) -> usize {
        DRAW_ORDER.iter().position(|layer| *layer == id).unwrap()
    }

    fn skinned_aabb(vertices: &[MeshVertex]) -> ([f32; 2], [f32; 2]) {
        let mut min = [f32::INFINITY, f32::INFINITY];
        let mut max = [f32::NEG_INFINITY, f32::NEG_INFINITY];
        for vertex in vertices {
            min[0] = min[0].min(vertex.position[0]);
            min[1] = min[1].min(vertex.position[1]);
            max[0] = max[0].max(vertex.position[0]);
            max[1] = max[1].max(vertex.position[1]);
        }
        (min, max)
    }

    /// Horizontal gap between torso bottom-edge midpoint and pelvis top-edge midpoint.
    fn waist_seam_gap(draw: &FullBodyDraw) -> f32 {
        let torso = &draw.meshes[layer_index("base_torso")].vertices;
        let pelvis = &draw.meshes[layer_index("base_pelvis")].vertices;
        let torso_bottom_y = torso
            .iter()
            .map(|v| v.position[1])
            .fold(f32::INFINITY, f32::min);
        let pelvis_top_y = pelvis
            .iter()
            .map(|v| v.position[1])
            .fold(f32::NEG_INFINITY, f32::max);
        let torso_bottom: Vec<[f32; 2]> = torso
            .iter()
            .filter(|v| (v.position[1] - torso_bottom_y).abs() < 1.0e-4)
            .map(|v| v.position)
            .collect();
        let pelvis_top: Vec<[f32; 2]> = pelvis
            .iter()
            .filter(|v| (v.position[1] - pelvis_top_y).abs() < 1.0e-4)
            .map(|v| v.position)
            .collect();
        assert!(!torso_bottom.is_empty() && !pelvis_top.is_empty());
        let torso_mid = [
            torso_bottom.iter().map(|p| p[0]).sum::<f32>() / torso_bottom.len() as f32,
            torso_bottom_y,
        ];
        let pelvis_mid = [
            pelvis_top.iter().map(|p| p[0]).sum::<f32>() / pelvis_top.len() as f32,
            pelvis_top_y,
        ];
        ((torso_mid[0] - pelvis_mid[0]).powi(2) + (torso_mid[1] - pelvis_mid[1]).powi(2)).sqrt()
    }

    #[test]
    fn master_assets_and_mesh_load() {
        let assets = assets();
        assert_eq!(assets.resource_count(), ASSETS.len());
        let catalog = catalog().expect("catalog");
        assert_eq!(catalog.layers.len(), DRAW_ORDER.len());
        let total_verts: usize = catalog
            .layers
            .iter()
            .map(|layer| layer.mesh.vertices().len())
            .sum();
        let total_idx: usize = catalog
            .layers
            .iter()
            .map(|layer| layer.mesh.indices().len())
            .sum();
        assert_eq!(total_verts, EXPECTED_VERTS as usize);
        // Source 1848 tris − 2 torso tris + (rows-1)*2 densified tris.
        assert_eq!(total_idx, (1848 - 2 + (TORSO_WAIST_ROWS - 1) * 2) * 3);
        let torso = &catalog.layers[layer_index("base_torso")].mesh;
        assert_eq!(torso.vertices().len(), TORSO_WAIST_ROWS * 2);
        assert!(
            torso.vertices().iter().any(|v| v
                .influence_slice()
                .iter()
                .any(|i| i.bone == PELVIS && i.weight > 0.1)),
            "torso waist must carry PELVIS influence"
        );
        for layer in &catalog.layers {
            assert!(
                layer
                    .mesh
                    .vertices()
                    .iter()
                    .all(|vertex| vertex.position[0].is_finite()
                        && vertex.position[1].is_finite()
                        && vertex.uv[0].is_finite()
                        && vertex.uv[1].is_finite())
            );
        }
    }

    #[test]
    fn neutral_art_bind_reconstructs_source_vertices() {
        let catalog = catalog().expect("catalog");
        let def = humanoid_v0();
        let engine_local = LocalPose::from_bind(def);
        let art_world = retarget_art_world(&engine_local).unwrap();
        let inverses = art_bind_inverses();
        let root = art_world.get(ROOT).unwrap().translation;
        let mut max_err = 0.0_f32;
        for layer in &catalog.layers {
            let skinned =
                skin_layer(&layer.mesh, &art_world, inverses, root, 1.0, Facing::Right).unwrap();
            for (sample, source) in skinned.iter().zip(layer.mesh.vertices()) {
                let err = (sample.position[0] - source.position[0]).abs()
                    + (sample.position[1] - source.position[1]).abs();
                max_err = max_err.max(err);
            }
        }
        assert!(
            max_err < 1.0e-4,
            "neutral retarget drifted from art bind-world vertices: {max_err}"
        );
    }

    #[test]
    fn elbow_bend_moves_near_forearm_vertices() {
        let assets = assets();
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(LOWER_ARM_FRONT).unwrap().rotation = 90.0_f32.to_radians();
        let mut bent = WorldPose::new(def);
        evaluate(def, &local, &mut bent).unwrap();
        let bind = engine_bind_world();
        let bind_draw = draw(&assets, &bind, 1.0, Facing::Right).unwrap();
        let bent_draw = draw(&assets, &bent, 1.0, Facing::Right).unwrap();
        let arm_near = layer_index("arm_near");
        let bind_mesh = &bind_draw.meshes[arm_near];
        let bent_mesh = &bent_draw.meshes[arm_near];
        let moved = bind_mesh
            .vertices
            .iter()
            .zip(&bent_mesh.vertices)
            .any(|(a, b)| {
                (a.position[0] - b.position[0]).abs() + (a.position[1] - b.position[1]).abs() > 0.01
            });
        assert!(moved, "90° elbow should displace near-arm mesh");
        assert_eq!(bind_draw.meshes.len(), DRAW_ORDER.len());
        assert_eq!(bent_draw.vertices, EXPECTED_VERTS);
    }

    #[test]
    fn facing_mirrors_about_root() {
        let assets = assets();
        let world = engine_bind_world();
        let right = draw(&assets, &world, 1.15, Facing::Right).unwrap();
        let left = draw(&assets, &world, 1.15, Facing::Left).unwrap();
        let root_x = world.get(ROOT).unwrap().translation[0];
        for (r, l) in right.meshes.iter().zip(&left.meshes) {
            assert_eq!(r.vertices.len(), l.vertices.len());
            for (rv, lv) in r.vertices.iter().zip(&l.vertices) {
                assert!((rv.position[0] + lv.position[0] - 2.0 * root_x).abs() < 1.0e-4);
                assert!((rv.position[1] - lv.position[1]).abs() < 1.0e-4);
            }
        }
    }

    #[test]
    fn torso_rotation_keeps_waist_on_pelvis() {
        let assets = assets();
        let def = humanoid_v0();
        let bind = engine_bind_world();
        let bind_gap = waist_seam_gap(&draw(&assets, &bind, 1.0, Facing::Right).unwrap());

        let mut local = LocalPose::from_bind(def);
        local.get_mut(TORSO).unwrap().rotation = 35.0_f32.to_radians();
        let mut twisted = WorldPose::new(def);
        evaluate(def, &local, &mut twisted).unwrap();
        let twisted_draw = draw(&assets, &twisted, 1.0, Facing::Right).unwrap();
        let twisted_gap = waist_seam_gap(&twisted_draw);

        // Rigid single-bone torso previously swung the waist ~0.15+ wu sideways.
        assert!(
            twisted_gap < bind_gap + 0.03,
            "waist seam gap grew under torso twist: bind={bind_gap} twisted={twisted_gap}"
        );

        let torso = &twisted_draw.meshes[layer_index("base_torso")].vertices;
        let pelvis = &twisted_draw.meshes[layer_index("base_pelvis")].vertices;
        let (t_min, t_max) = skinned_aabb(torso);
        let (p_min, p_max) = skinned_aabb(pelvis);
        let x_overlap = (t_max[0].min(p_max[0]) - t_min[0].max(p_min[0])).max(0.0);
        let y_overlap = (t_max[1].min(p_max[1]) - t_min[1].max(p_min[1])).max(0.0);
        assert!(
            x_overlap > 0.02 && y_overlap > 0.0,
            "torso/pelvis AABBs must keep waist overlap under twist (x={x_overlap}, y={y_overlap})"
        );

        // Chest (densify row 0) must still move with TORSO — not locked to PELVIS.
        let bind_torso = &draw(&assets, &bind, 1.0, Facing::Right).unwrap().meshes
            [layer_index("base_torso")]
        .vertices;
        let bind_top = [
            (bind_torso[0].position[0] + bind_torso[1].position[0]) * 0.5,
            (bind_torso[0].position[1] + bind_torso[1].position[1]) * 0.5,
        ];
        let twisted_top = [
            (torso[0].position[0] + torso[1].position[0]) * 0.5,
            (torso[0].position[1] + torso[1].position[1]) * 0.5,
        ];
        let top_travel = ((twisted_top[0] - bind_top[0]).powi(2)
            + (twisted_top[1] - bind_top[1]).powi(2))
        .sqrt();
        assert!(
            top_travel > 0.04,
            "upper torso should rotate with TORSO (travel={top_travel})"
        );
    }

    #[test]
    fn anatomical_interfaces_use_expected_owners() {
        let catalog = catalog().expect("catalog");
        let bone_primary = |id: &str| -> Vec<u8> {
            let mut bones = Vec::new();
            for vertex in catalog.layers[layer_index(id)].mesh.vertices() {
                let top = vertex
                    .influence_slice()
                    .iter()
                    .max_by(|a, b| a.weight.partial_cmp(&b.weight).unwrap())
                    .unwrap();
                if !bones.contains(&top.bone.as_u8()) {
                    bones.push(top.bone.as_u8());
                }
            }
            bones.sort_unstable();
            bones
        };

        // Flexible regions already carry adjacent-bone blends in the package.
        assert!(bone_primary("arm_near").contains(&UPPER_ARM_FRONT.as_u8()));
        assert!(bone_primary("arm_near").contains(&LOWER_ARM_FRONT.as_u8()));
        assert!(bone_primary("leg_near").contains(&UPPER_LEG_FRONT.as_u8()));
        assert!(bone_primary("leg_near").contains(&LOWER_LEG_FRONT.as_u8()));

        // Rigid tips stay single-bone; continuity is pivot/hierarchy ownership.
        assert_eq!(bone_primary("hand_near"), vec![HAND_FRONT.as_u8()]);
        assert_eq!(bone_primary("base_head"), vec![HEAD.as_u8()]);
        assert_eq!(bone_primary("base_pelvis"), vec![PELVIS.as_u8()]);

        // Demonstrated defect owner: torso must bridge PELVIS and TORSO.
        let torso_bones = bone_primary("base_torso");
        assert!(torso_bones.contains(&PELVIS.as_u8()));
        assert!(torso_bones.contains(&TORSO.as_u8()));
    }

    #[test]
    fn grounded_sole_aligns_with_collision_aabb_bottom() {
        use crate::character_presentation::{
            CHARACTER_COLLISION_FOOT_OVERLAP, SOLE_GROUND_ALIGN_TOLERANCE, skeleton_root,
        };
        use crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115;
        use purgatory_simulation::PLAYER_HALF_EXTENTS;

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
}

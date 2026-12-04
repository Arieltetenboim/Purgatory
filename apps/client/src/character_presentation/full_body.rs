//! Owner-art Full-Body V1 presentation.
//!
//! The extracted PNGs are immutable authored pixels. This module owns only
//! fitting: rigid pivots and a calibrated two-bone SmoothChain that removes an
//! illustrated reference bend before applying the evaluated rig pose.

use std::time::Instant;

use purgatory_skeleton::{
    BoneIndex, FOOT_BACK, FOOT_FRONT, HAND_BACK, HAND_FRONT, HEAD, LOWER_ARM_BACK, LOWER_ARM_FRONT,
    LOWER_LEG_BACK, LOWER_LEG_FRONT, PELVIS, ROOT, TORSO, UPPER_ARM_BACK, UPPER_ARM_FRONT,
    UPPER_LEG_BACK, UPPER_LEG_FRONT, WorldPose,
};

use crate::asset_runtime::AssetRuntime;
use crate::renderer::{DrawQuad, MeshSplice, MeshVertex, SpriteTextureId};
use crate::skeleton_debug::{sanitize_preview_scale, scale_about_root};

use super::state::Facing;

const COLS: usize = 5;
const ROWS: usize = 33;
const PPU: f32 = 600.0;

const PREFIX: &str = "character.full_body_v1.";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum FullBodyAppearance {
    #[default]
    Legacy,
    Base,
    Cloth,
    Armored,
}

impl FullBodyAppearance {
    pub(crate) const ALL: [Self; 4] = [Self::Legacy, Self::Base, Self::Cloth, Self::Armored];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "Legacy / arm prototype",
            Self::Base => "Full-body anatomical",
            Self::Cloth => "Full-body cloth",
            Self::Armored => "Full-body leather armor",
        }
    }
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
                "../../../../Graphic/character/authoring/full_body_v1/extracted/",
                $id,
                ".png"
            )),
        }
    };
}

const ASSETS: &[EmbeddedAsset] = &[
    asset!("base_head"),
    asset!("base_torso"),
    asset!("base_pelvis"),
    asset!("arm_near"),
    asset!("arm_far"),
    asset!("hand_near"),
    asset!("hand_far"),
    asset!("leg_near"),
    asset!("leg_far"),
    asset!("foot_near"),
    asset!("foot_far"),
    asset!("hair"),
    asset!("cloth_vest"),
    asset!("leather_chest"),
    asset!("belt_tunic"),
    asset!("sleeve_near"),
    asset!("sleeve_far"),
    asset!("trousers"),
    asset!("trouser_leg_near"),
    asset!("trouser_leg_far"),
    asset!("boot_near"),
    asset!("boot_far"),
    asset!("pauldron"),
    asset!("bracer"),
];

pub(crate) fn register_assets(assets: &mut AssetRuntime) -> Result<(), String> {
    for asset in ASSETS {
        assets.register_png(&format!("{PREFIX}{}", asset.id), asset.png)?;
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct ChainSpec {
    id: &'static str,
    dimensions: [f32; 2],
    landmarks: [[f32; 2]; 3],
    upper: BoneIndex,
    lower: BoneIndex,
    end: BoneIndex,
}

impl ChainSpec {
    fn near_arm(id: &'static str, dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            id,
            dimensions,
            landmarks,
            upper: UPPER_ARM_FRONT,
            lower: LOWER_ARM_FRONT,
            end: HAND_FRONT,
        }
    }

    fn far_arm(id: &'static str, dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            id,
            dimensions,
            landmarks,
            upper: UPPER_ARM_BACK,
            lower: LOWER_ARM_BACK,
            end: HAND_BACK,
        }
    }

    fn near_leg(id: &'static str, dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            id,
            dimensions,
            landmarks,
            upper: UPPER_LEG_FRONT,
            lower: LOWER_LEG_FRONT,
            end: FOOT_FRONT,
        }
    }

    fn far_leg(id: &'static str, dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            id,
            dimensions,
            landmarks,
            upper: UPPER_LEG_BACK,
            lower: LOWER_LEG_BACK,
            end: FOOT_BACK,
        }
    }
}

pub(crate) struct FullBodyDraw {
    pub quads: Vec<DrawQuad>,
    pub meshes: Vec<MeshSplice>,
    pub deform_us: u32,
    pub prepare_us: u32,
    pub vertices: u32,
    pub indices: u32,
    pub rigid_regions: u32,
    pub smooth_regions: u32,
    pub draw_runs_upper_bound: u32,
}

pub(crate) fn draw(
    assets: &AssetRuntime,
    world: &WorldPose,
    preview_scale: f32,
    facing: Facing,
    appearance: FullBodyAppearance,
) -> Option<FullBodyDraw> {
    if appearance == FullBodyAppearance::Legacy {
        return None;
    }
    let started = Instant::now();
    let scale = sanitize_preview_scale(preview_scale);
    let mut quads = Vec::with_capacity(14);
    let mut meshes = Vec::with_capacity(4);
    let mut rigid_regions = 0u32;
    let mut deform_us = 0u32;

    let (arm_near, arm_far, leg_near, leg_far) = match appearance {
        FullBodyAppearance::Base => (
            ChainSpec::near_arm(
                "arm_near",
                [96.0, 172.0],
                [[48.0, 11.0], [38.0, 84.0], [47.0, 163.0]],
            ),
            ChainSpec::far_arm(
                "arm_far",
                [99.0, 169.0],
                [[49.0, 9.0], [52.0, 83.0], [51.0, 160.0]],
            ),
            ChainSpec::near_leg(
                "leg_near",
                [94.0, 200.0],
                [[48.0, 7.0], [48.0, 91.0], [48.0, 191.0]],
            ),
            ChainSpec::far_leg(
                "leg_far",
                [92.0, 200.0],
                [[46.0, 7.0], [46.0, 91.0], [46.0, 191.0]],
            ),
        ),
        FullBodyAppearance::Cloth | FullBodyAppearance::Armored => (
            ChainSpec::near_arm(
                "sleeve_near",
                [87.0, 136.0],
                [[44.0, 9.0], [35.0, 67.0], [44.0, 127.0]],
            ),
            ChainSpec::far_arm(
                "sleeve_far",
                [79.0, 133.0],
                [[40.0, 8.0], [44.0, 65.0], [40.0, 124.0]],
            ),
            ChainSpec::near_leg(
                "trouser_leg_near",
                [92.0, 141.0],
                [[46.0, 7.0], [46.0, 65.0], [46.0, 132.0]],
            ),
            ChainSpec::far_leg(
                "trouser_leg_far",
                [81.0, 139.0],
                [[41.0, 7.0], [41.0, 65.0], [41.0, 130.0]],
            ),
        ),
        FullBodyAppearance::Legacy => unreachable!(),
    };

    // Canonical three-quarter painter order: far limbs, core, near limbs.
    let chain_started = Instant::now();
    push_chain(&mut meshes, &quads, assets, world, scale, facing, arm_far)?;
    deform_us = deform_us.saturating_add(elapsed_us(chain_started));
    push_rigid(
        &mut quads,
        assets,
        world,
        scale,
        facing,
        "hand_far",
        HAND_BACK,
        [48.0, 34.0],
        [480.0, 480.0],
    )?;
    rigid_regions += 1;
    let chain_started = Instant::now();
    push_chain(&mut meshes, &quads, assets, world, scale, facing, leg_far)?;
    deform_us = deform_us.saturating_add(elapsed_us(chain_started));
    push_foot(&mut quads, assets, world, scale, facing, appearance, false)?;
    rigid_regions += 1;

    // Core fit: stretch torso across Humanoid v0 torso→head and torso→pelvis spans
    // so neck/waist landmarks meet head and pelvis instead of floating mid-air.
    push_rigid(
        &mut quads,
        assets,
        world,
        scale,
        facing,
        "base_torso",
        TORSO,
        [75.0, 88.0],
        [460.0, 360.0],
    )?;
    push_rigid(
        &mut quads,
        assets,
        world,
        scale,
        facing,
        "base_pelvis",
        PELVIS,
        [80.0, 55.0],
        [460.0, 400.0],
    )?;
    rigid_regions += 2;
    if appearance != FullBodyAppearance::Base {
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "cloth_vest",
            TORSO,
            [56.0, 74.0],
            [460.0, 360.0],
        )?;
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "trousers",
            PELVIS,
            [69.0, 48.0],
            [460.0, 400.0],
        )?;
        rigid_regions += 2;
    }
    if appearance == FullBodyAppearance::Armored {
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "leather_chest",
            TORSO,
            [64.0, 68.0],
            [460.0, 360.0],
        )?;
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "belt_tunic",
            PELVIS,
            [70.0, 48.0],
            [460.0, 400.0],
        )?;
        rigid_regions += 2;
    }

    let chain_started = Instant::now();
    push_chain(&mut meshes, &quads, assets, world, scale, facing, leg_near)?;
    deform_us = deform_us.saturating_add(elapsed_us(chain_started));
    push_foot(&mut quads, assets, world, scale, facing, appearance, true)?;
    rigid_regions += 1;
    if appearance != FullBodyAppearance::Base {
        // Hair sits behind the head disk; it is secondary and does not gate body fit.
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "hair",
            HEAD,
            [126.0, 132.0],
            [480.0, 480.0],
        )?;
        rigid_regions += 1;
    }
    push_rigid(
        &mut quads,
        assets,
        world,
        scale,
        facing,
        "base_head",
        HEAD,
        [94.0, 138.0],
        [480.0, 480.0],
    )?;
    rigid_regions += 1;
    let chain_started = Instant::now();
    push_chain(&mut meshes, &quads, assets, world, scale, facing, arm_near)?;
    deform_us = deform_us.saturating_add(elapsed_us(chain_started));
    if appearance == FullBodyAppearance::Armored {
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "bracer",
            LOWER_ARM_FRONT,
            [33.0, 48.0],
            [480.0, 480.0],
        )?;
        rigid_regions += 1;
    }
    push_rigid(
        &mut quads,
        assets,
        world,
        scale,
        facing,
        "hand_near",
        HAND_FRONT,
        [48.0, 34.0],
        [480.0, 480.0],
    )?;
    rigid_regions += 1;
    if appearance == FullBodyAppearance::Armored {
        push_rigid(
            &mut quads,
            assets,
            world,
            scale,
            facing,
            "pauldron",
            UPPER_ARM_FRONT,
            [57.0, 62.0],
            [480.0, 480.0],
        )?;
        rigid_regions += 1;
    }

    let prepare_us = elapsed_us(started).saturating_sub(deform_us);
    let vertices = meshes.iter().map(|mesh| mesh.vertices.len() as u32).sum();
    let indices = meshes.iter().map(|mesh| mesh.indices.len() as u32).sum();
    let draw_runs_upper_bound = quads.len() as u32 + meshes.len() as u32;
    Some(FullBodyDraw {
        quads,
        meshes,
        deform_us,
        prepare_us,
        vertices,
        indices,
        rigid_regions,
        smooth_regions: 4,
        draw_runs_upper_bound,
    })
}

fn push_foot(
    quads: &mut Vec<DrawQuad>,
    assets: &AssetRuntime,
    world: &WorldPose,
    scale: f32,
    facing: Facing,
    appearance: FullBodyAppearance,
    near: bool,
) -> Option<()> {
    let (id, bone, pivot) = match (appearance, near) {
        (FullBodyAppearance::Base, true) => ("foot_near", FOOT_FRONT, [55.0, 36.0]),
        (FullBodyAppearance::Base, false) => ("foot_far", FOOT_BACK, [55.0, 36.0]),
        (_, true) => ("boot_near", FOOT_FRONT, [44.0, 34.0]),
        (_, false) => ("boot_far", FOOT_BACK, [43.0, 32.0]),
    };
    push_rigid(
        quads,
        assets,
        world,
        scale,
        facing,
        id,
        bone,
        pivot,
        [480.0, 480.0],
    )
}

#[allow(clippy::too_many_arguments)]
fn push_rigid(
    quads: &mut Vec<DrawQuad>,
    assets: &AssetRuntime,
    world: &WorldPose,
    scale: f32,
    facing: Facing,
    id: &str,
    bone: BoneIndex,
    pivot_px: [f32; 2],
    ppu: [f32; 2],
) -> Option<()> {
    let texture = texture(assets, id)?;
    let image = assets.resource(texture)?;
    let xf = world.get(bone)?;
    let root = world.get(ROOT)?.translation;
    let width = image.image.width() as f32;
    let height = image.image.height() as f32;
    let sx = scale / ppu[0];
    let sy = scale / ppu[1];
    let corners = [
        [-pivot_px[0] * sx, (pivot_px[1] - height) * sy],
        [(width - pivot_px[0]) * sx, (pivot_px[1] - height) * sy],
        [(width - pivot_px[0]) * sx, pivot_px[1] * sy],
        [-pivot_px[0] * sx, pivot_px[1] * sy],
    ];
    let mut quad = DrawQuad::textured_sprite(
        texture,
        scale_about_root(xf.translation, root, scale),
        corners,
        [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        xf.rotation,
    );
    if facing == Facing::Left {
        quad = quad.mirror_x_about(root);
    }
    quads.push(quad);
    Some(())
}

fn push_chain(
    meshes: &mut Vec<MeshSplice>,
    quads: &[DrawQuad],
    assets: &AssetRuntime,
    world: &WorldPose,
    scale: f32,
    facing: Facing,
    spec: ChainSpec,
) -> Option<()> {
    meshes.push(chain_mesh(assets, world, scale, facing, spec, quads.len())?);
    Some(())
}

fn chain_mesh(
    assets: &AssetRuntime,
    world: &WorldPose,
    scale: f32,
    facing: Facing,
    spec: ChainSpec,
    before_quad: usize,
) -> Option<MeshSplice> {
    let texture = texture(assets, spec.id)?;
    let shoulder = world.get(spec.upper)?.translation;
    let elbow = world.get(spec.lower)?.translation;
    let end = world.get(spec.end)?.translation;
    let root = world.get(ROOT)?.translation;
    let shoulder = scale_about_root(shoulder, root, scale);
    let elbow = scale_about_root(elbow, root, scale);
    let end = scale_about_root(end, root, scale);

    // Authored landmarks are an illustrated reference bend. Unwrap that bend into
    // arc-length samples, then place them on the live bone polyline so the pose
    // bend is applied once.
    let [source_shoulder, source_elbow, source_end] = spec.landmarks;
    let authored = [
        [source_shoulder[0], 0.0],
        source_shoulder,
        source_elbow,
        source_end,
        [source_end[0], spec.dimensions[1]],
    ];
    let authored_s = polyline_lengths(&authored);
    let authored_total = *authored_s.last()?;
    let upper_len = distance(shoulder, elbow).max(1.0e-4);
    let lower_len = distance(elbow, end).max(1.0e-4);
    let authored_upper = (authored_s[2] - authored_s[1]).max(1.0e-4);
    let authored_lower = (authored_s[3] - authored_s[2]).max(1.0e-4);
    let tip = (authored_s[1] - authored_s[0]) * (upper_len / authored_upper);
    // Keep most of the cuff on the hand/foot rigid so hollow openings overlap.
    let cuff = (authored_s[4] - authored_s[3]) * (lower_len / authored_lower) * 0.35;
    let upper_dir = normalize(sub(elbow, shoulder));
    let lower_dir = normalize(sub(end, elbow));
    let posed = [
        sub(shoulder, mul(upper_dir, tip)),
        shoulder,
        elbow,
        end,
        add(end, mul(lower_dir, cuff)),
    ];
    let posed_s = polyline_lengths(&posed);
    let posed_total = *posed_s.last()?;

    let mut vertices = Vec::with_capacity(COLS * ROWS);
    for row in 0..ROWS {
        let v = row as f32 / (ROWS - 1) as f32;
        let source_y = v * spec.dimensions[1];
        let sample = sample_polyline_at_y(&authored, &authored_s, source_y);
        let along = if authored_total > 1.0e-4 {
            sample.s / authored_total * posed_total
        } else {
            0.0
        };
        let posed_sample = sample_polyline_at_s(&posed, &posed_s, along);
        let normal = [-posed_sample.tangent[1], posed_sample.tangent[0]];
        for col in 0..COLS {
            let u = col as f32 / (COLS - 1) as f32;
            let source_x_vertex = u * spec.dimensions[0];
            let lateral = (source_x_vertex - sample.center[0]) / PPU * scale;
            let mut position = add(posed_sample.center, mul(normal, lateral));
            if facing == Facing::Left {
                position[0] = root[0] * 2.0 - position[0];
            }
            vertices.push(MeshVertex {
                position,
                color: [1.0; 4],
                uv: [u, v],
            });
        }
    }
    Some(MeshSplice {
        before_quad,
        texture,
        vertices,
        indices: grid_indices(),
    })
}

#[derive(Clone, Copy)]
struct PolySample {
    center: [f32; 2],
    tangent: [f32; 2],
    s: f32,
}

fn polyline_lengths(points: &[[f32; 2]]) -> Vec<f32> {
    let mut lengths = Vec::with_capacity(points.len());
    lengths.push(0.0);
    for index in 1..points.len() {
        lengths.push(lengths[index - 1] + distance(points[index - 1], points[index]));
    }
    lengths
}

fn sample_polyline_at_s(points: &[[f32; 2]], lengths: &[f32], s: f32) -> PolySample {
    let s = s.clamp(0.0, *lengths.last().unwrap_or(&0.0));
    for index in 1..points.len() {
        if s <= lengths[index] || index + 1 == points.len() {
            let span = (lengths[index] - lengths[index - 1]).max(1.0e-4);
            let t = ((s - lengths[index - 1]) / span).clamp(0.0, 1.0);
            let tangent = normalize(sub(points[index], points[index - 1]));
            return PolySample {
                center: lerp(points[index - 1], points[index], t),
                tangent,
                s,
            };
        }
    }
    PolySample {
        center: *points.last().unwrap_or(&[0.0, 0.0]),
        tangent: [0.0, -1.0],
        s,
    }
}

fn sample_polyline_at_y(points: &[[f32; 2]], lengths: &[f32], y: f32) -> PolySample {
    for index in 1..points.len() {
        let y0 = points[index - 1][1];
        let y1 = points[index][1];
        if (y0 <= y && y <= y1) || (y1 <= y && y <= y0) || index + 1 == points.len() {
            let t = ((y - y0) / (y1 - y0)).clamp(0.0, 1.0);
            let tangent = normalize(sub(points[index], points[index - 1]));
            let center = lerp(points[index - 1], points[index], t);
            let s = lengths[index - 1] + t * (lengths[index] - lengths[index - 1]);
            return PolySample { center, tangent, s };
        }
    }
    sample_polyline_at_s(points, lengths, *lengths.last().unwrap_or(&0.0))
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let delta = sub(a, b);
    delta[0].hypot(delta[1])
}

fn grid_indices() -> Vec<u16> {
    let mut indices = Vec::with_capacity((COLS - 1) * (ROWS - 1) * 6);
    for row in 0..ROWS - 1 {
        for col in 0..COLS - 1 {
            let a = (row * COLS + col) as u16;
            let b = a + 1;
            let c = a + COLS as u16;
            let d = c + 1;
            indices.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    indices
}

fn texture(assets: &AssetRuntime, id: &str) -> Option<SpriteTextureId> {
    assets.texture_for_key(&format!("{PREFIX}{id}"))
}

fn normalize(value: [f32; 2]) -> [f32; 2] {
    let length = value[0].hypot(value[1]).max(1.0e-6);
    [value[0] / length, value[1] / length]
}

fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn mul(value: [f32; 2], scalar: f32) -> [f32; 2] {
    [value[0] * scalar, value[1] * scalar]
}

fn lerp(a: [f32; 2], b: [f32; 2], t: f32) -> [f32; 2] {
    [lerp_scalar(a[0], b[0], t), lerp_scalar(a[1], b[1], t)]
}

fn lerp_scalar(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{LocalPose, evaluate, humanoid_v0};

    fn world() -> WorldPose {
        let def = humanoid_v0();
        let local = LocalPose::from_bind(def);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    fn assets() -> AssetRuntime {
        let mut assets = AssetRuntime::new();
        register_assets(&mut assets).unwrap();
        assets
    }

    #[test]
    fn extracted_assets_decode_and_have_clean_transparent_corners() {
        let assets = assets();
        assert_eq!(assets.resource_count(), ASSETS.len());
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../Graphic/character/authoring/full_body_v1/manifest.json"
        ))
        .unwrap();
        let manifest_ids: std::collections::HashSet<&str> = manifest["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|asset| asset["id"].as_str().unwrap())
            .collect();
        assert_eq!(manifest_ids.len(), ASSETS.len());
        for embedded in ASSETS {
            assert!(manifest_ids.contains(embedded.id), "{}", embedded.id);
            let texture = texture(&assets, embedded.id).unwrap();
            let image = &assets.resource(texture).unwrap().image;
            assert!(image.width() > 0 && image.height() > 0);
            assert_eq!(image.get_pixel(0, 0).0[3], 0, "{}", embedded.id);
        }
    }

    #[test]
    fn full_body_has_four_independent_finite_chains_and_connections() {
        let assets = assets();
        let world = world();
        for appearance in [
            FullBodyAppearance::Base,
            FullBodyAppearance::Cloth,
            FullBodyAppearance::Armored,
        ] {
            let draw = draw(&assets, &world, 1.15, Facing::Right, appearance).unwrap();
            assert_eq!(draw.smooth_regions, 4);
            assert_eq!(draw.meshes.len(), 4);
            assert_eq!(draw.vertices, (COLS * ROWS * 4) as u32);
            assert_eq!(draw.indices, ((COLS - 1) * (ROWS - 1) * 6 * 4) as u32);
            assert!(
                draw.meshes
                    .iter()
                    .all(|mesh| mesh.vertices.iter().all(|vertex| {
                        vertex.position[0].is_finite()
                            && vertex.position[1].is_finite()
                            && (0.0..=1.0).contains(&vertex.uv[0])
                            && (0.0..=1.0).contains(&vertex.uv[1])
                    }))
            );
            assert!(draw.meshes.windows(2).all(|pair| {
                pair[0].texture != pair[1].texture && pair[0].before_quad <= pair[1].before_quad
            }));
        }
    }

    #[test]
    fn facing_mirrors_complete_geometry_about_root() {
        let assets = assets();
        let world = world();
        let right = draw(
            &assets,
            &world,
            1.15,
            Facing::Right,
            FullBodyAppearance::Base,
        )
        .unwrap();
        let left = draw(
            &assets,
            &world,
            1.15,
            Facing::Left,
            FullBodyAppearance::Base,
        )
        .unwrap();
        let root_x = world.get(ROOT).unwrap().translation[0];
        for (right_mesh, left_mesh) in right.meshes.iter().zip(&left.meshes) {
            for (right, left) in right_mesh.vertices.iter().zip(&left_mesh.vertices) {
                assert!((right.position[0] + left.position[0] - root_x * 2.0).abs() < 1.0e-5);
                assert!((right.position[1] - left.position[1]).abs() < 1.0e-5);
            }
        }
    }

    #[test]
    fn appearances_select_real_art_and_preserve_far_to_near_order() {
        let assets = assets();
        let world = world();
        let base = draw(
            &assets,
            &world,
            1.0,
            Facing::Right,
            FullBodyAppearance::Base,
        )
        .unwrap();
        let armored = draw(
            &assets,
            &world,
            1.0,
            Facing::Right,
            FullBodyAppearance::Armored,
        )
        .unwrap();
        assert_eq!(base.quads.len(), 7);
        assert_eq!(armored.quads.len(), 14);
        let expected = [
            "sleeve_far",
            "trouser_leg_far",
            "trouser_leg_near",
            "sleeve_near",
        ];
        for (mesh, id) in armored.meshes.iter().zip(expected) {
            assert_eq!(mesh.texture, texture(&assets, id).unwrap());
        }
        for id in ["leather_chest", "belt_tunic", "bracer", "pauldron"] {
            let texture = texture(&assets, id).unwrap();
            assert!(
                armored
                    .quads
                    .iter()
                    .any(|quad| quad.sprite_texture_id() == Some(texture)),
                "{id}"
            );
        }
    }

    #[test]
    fn base_core_regions_overlap_at_neck_and_waist() {
        let assets = assets();
        let world = world();
        let draw = draw(
            &assets,
            &world,
            1.15,
            Facing::Right,
            FullBodyAppearance::Base,
        )
        .unwrap();
        let torso = aabb_of_named(&assets, &draw.quads, "base_torso");
        let pelvis = aabb_of_named(&assets, &draw.quads, "base_pelvis");
        let head = aabb_of_named(&assets, &draw.quads, "base_head");
        assert!(
            torso.max_y > pelvis.min_y + 0.05,
            "torso/pelvis gap: torso_max_y={} pelvis_min_y={}",
            torso.max_y,
            pelvis.min_y
        );
        assert!(
            head.min_y < torso.max_y - 0.02,
            "head/torso neck gap: head_min_y={} torso_max_y={}",
            head.min_y,
            torso.max_y
        );
    }

    #[derive(Clone, Copy)]
    struct Aabb {
        min_y: f32,
        max_y: f32,
    }

    fn aabb_of_named(assets: &AssetRuntime, quads: &[DrawQuad], id: &str) -> Aabb {
        let want = texture(assets, id).unwrap();
        let quad = quads
            .iter()
            .find(|quad| quad.sprite_texture_id() == Some(want))
            .unwrap_or_else(|| panic!("{id} quad missing"));
        let half = quad.size[1] * 0.5;
        Aabb {
            min_y: quad.center[1] - half,
            max_y: quad.center[1] + half,
        }
    }

    #[test]
    fn chain_preserves_cap_extent_beyond_joint_landmarks() {
        let assets = assets();
        let world = world();
        let draw = draw(
            &assets,
            &world,
            1.0,
            Facing::Right,
            FullBodyAppearance::Base,
        )
        .unwrap();
        // Near arm is the last SmoothChain. Cap rows must not collapse onto one point.
        let near = &draw.meshes[3];
        let top = near.vertices[COLS / 2].position;
        let shoulder = near.vertices[(ROWS / 5) * COLS + COLS / 2].position;
        let wrist = near.vertices[((ROWS * 4) / 5) * COLS + COLS / 2].position;
        let tip = near.vertices[(ROWS - 1) * COLS + COLS / 2].position;
        assert!(
            distance(top, shoulder) > 0.01,
            "shoulder cap collapsed onto the joint"
        );
        assert!(
            distance(wrist, tip) > 0.01,
            "wrist cuff collapsed onto the joint"
        );
    }

    #[test]
    fn one_leg_pose_changes_only_its_independent_region() {
        let assets = assets();
        let def = humanoid_v0();
        let local = LocalPose::from_bind(def);
        let mut bind = WorldPose::new(def);
        evaluate(def, &local, &mut bind).unwrap();
        let mut bent_local = local.clone();
        bent_local.get_mut(LOWER_LEG_FRONT).unwrap().rotation = 0.6;
        let mut bent = WorldPose::new(def);
        evaluate(def, &bent_local, &mut bent).unwrap();
        let bind_draw = draw(&assets, &bind, 1.0, Facing::Right, FullBodyAppearance::Base).unwrap();
        let bent_draw = draw(&assets, &bent, 1.0, Facing::Right, FullBodyAppearance::Base).unwrap();
        assert_eq!(bind_draw.meshes[1].vertices, bent_draw.meshes[1].vertices);
        assert_ne!(bind_draw.meshes[2].vertices, bent_draw.meshes[2].vertices);
        assert_eq!(bind_draw.meshes[3].vertices, bent_draw.meshes[3].vertices);
    }

    #[test]
    fn complete_armored_character_reports_cpu_geometry_baseline() {
        let assets = assets();
        let world = world();
        let mut total_us = Vec::new();
        let mut deform_us = Vec::new();
        let mut prepare_us = Vec::new();
        let mut last = None;
        for _ in 0..101 {
            let started = Instant::now();
            let draw = draw(
                &assets,
                &world,
                1.15,
                Facing::Right,
                FullBodyAppearance::Armored,
            )
            .unwrap();
            total_us.push(
                u32::try_from(started.elapsed().as_micros())
                    .unwrap_or(u32::MAX)
                    .max(1),
            );
            deform_us.push(draw.deform_us);
            prepare_us.push(draw.prepare_us);
            last = Some(draw);
        }
        total_us.sort_unstable();
        deform_us.sort_unstable();
        prepare_us.sort_unstable();
        let draw = last.unwrap();
        println!(
            "FULL_BODY_BASELINE build={} renderer=not_submitted gpu_timestamps=unavailable vm=cpu_test_not_native_gpu appearance=armored rigid={} smooth_chain={} weighted={} verts={} tris={} indices={} textures={} runs_upper={} total_median_us={} total_p95_us={} deform_median_us={} prepare_median_us={}",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            draw.rigid_regions,
            draw.smooth_regions,
            0,
            draw.vertices,
            draw.indices / 3,
            draw.indices,
            draw.rigid_regions + draw.smooth_regions,
            draw.draw_runs_upper_bound,
            total_us[50],
            total_us[95],
            deform_us[50],
            prepare_us[50],
        );
        assert_eq!(draw.vertices, 660);
        assert_eq!(draw.indices, 3072);
        assert_eq!(draw.smooth_regions, 4);
        assert_eq!(draw.rigid_regions, 14);
    }
}

//! Owner-art Full-Body V1 presentation.
//!
//! The extracted PNGs are immutable authored pixels. This module owns only
//! fitting: rigid pivots and a calibrated two-bone SmoothChain that removes an
//! illustrated reference bend before applying the evaluated rig pose.

use std::time::Instant;

use purgatory_skeleton::{
    BoneIndex, FOOT_BACK, FOOT_FRONT, HAND_BACK, HAND_FRONT, LOWER_ARM_BACK, LOWER_ARM_FRONT,
    LOWER_LEG_BACK, LOWER_LEG_FRONT, ROOT, UPPER_ARM_BACK, UPPER_ARM_FRONT, UPPER_LEG_BACK,
    UPPER_LEG_FRONT, WorldPose,
};

use crate::asset_runtime::AssetRuntime;
use crate::renderer::{DrawQuad, MeshSplice, SpriteTextureId};
use crate::skeleton_debug::{sanitize_preview_scale, scale_about_root};

use super::attachment_calib::{AttachmentCalibSnapshot, RigidAttachId};
use super::master_v1;
use super::smooth_chain::{self, SmoothChainSpec};
use super::state::Facing;

/// Manifest / chain / rigid extremities share one art PPU so limbs and cuffs
/// stay in proportion. Core stretch was previously faked with lower Y PPUs;
/// neck/waist continuity is owned by BIND spacing + pivots instead.
const PPU: f32 = 600.0;
const CHAIN_TRANSITION_FRAC: f32 = 0.35;
/// Keep the full authored wrist/ankle cuff so the chain overlaps the rigid tip.
const CHAIN_CUFF_KEEP: f32 = 1.0;

/// Authoritative attachment calibration (art pixels at `PPU`).
///
/// Source of truth mirrors `manifest.json` → `runtime_fit`. Values are the
/// measured opaque midline / painted-cup centers of the extracted PNGs — not
/// fist centers or fabricated fixed widths. Chain landmarks follow the same
/// opaque shaft midlines so tip art and tip bones coincide.
pub(crate) mod connect {
    /// Anatomical wrist boundary on the narrow left stump (not fist interior).
    /// Calibrated against wrist and sleeve overlap in the client renderer.
    pub const HAND_NEAR: [f32; 2] = [22.0, 43.0];
    pub const HAND_FAR: [f32; 2] = [31.0, 46.0];
    /// Local bind rotation (CCW): geometric −90° (texture +X → distal forearm)
    /// plus owner CCW refinement (+22.5° near / +12.5° far). Angles preserved.
    pub const HAND_NEAR_LOCAL_ROT: f32 = -67.5_f32.to_radians();
    pub const HAND_FAR_LOCAL_ROT: f32 = -77.5_f32.to_radians();
    /// Ankle opening centers (painted hollow cup mid). Shaft covers the cup via
    /// painter order (rigid tip, then chain), not by burying the pivot.
    pub const FOOT_NEAR: [f32; 2] = [40.0, 25.0];
    pub const FOOT_FAR: [f32; 2] = [39.0, 25.0];
    /// Boot openings (legitimate gear lips — not skin cups).
    pub const BOOT_NEAR: [f32; 2] = [33.0, 14.0];
    pub const BOOT_FAR: [f32; 2] = [32.0, 14.0];
    /// Bracer art: elbow-end pivot on `LOWER_ARM_FRONT` (spans elbow→wrist).
    pub const BRACER: [f32; 2] = [34.0, 6.0];
    pub const PAULDRON: [f32; 2] = [57.0, 51.0];
    /// Raise both halves together so the hair covers the scalp at the crown.
    pub const HAIR: [f32; 2] = [126.0, 146.0];
    pub const HEAD: [f32; 2] = [94.0, 138.0];
    pub const TORSO: [f32; 2] = [75.0, 88.0];
    pub const PELVIS: [f32; 2] = [80.0, 59.0];

    /// Opaque connection widths (px) at the wrist stump — for diagnostics.
    pub const HAND_NEAR_WIDTH_PX: f32 = 28.0;
    pub const HAND_FAR_WIDTH_PX: f32 = 26.0;
    /// Forearm→wrist intended overlap in source pixels (shaft into hand root).
    pub const HAND_OVERLAP_PX: f32 = 7.0;
    pub const FOOT_NEAR_WIDTH_PX: f32 = 26.0;
    pub const FOOT_FAR_WIDTH_PX: f32 = 22.0;
    pub const BOOT_NEAR_WIDTH_PX: f32 = 26.0;
    pub const BOOT_FAR_WIDTH_PX: f32 = 25.0;
    /// Intended tip overlap along the chain tangent (world units at scale=1).
    pub const TIP_OVERLAP_WU: f32 = 0.02;
}

const PREFIX: &str = "character.full_body_v1.";

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum FullBodyAppearance {
    /// Retired from the active selector. Kept for arm-prototype / harness paths.
    Legacy,
    /// Retired Full-Body V1 anatomical set. Code retained for shared SmoothChain tests.
    Base,
    /// Retired Full-Body V1 cloth set.
    Cloth,
    /// Retired Full-Body V1 armored set.
    Armored,
    /// Development Character Master V1 — default active presentation.
    #[default]
    MasterV1,
}

impl FullBodyAppearance {
    /// Historical variants (including retired Full-Body V1). Prefer [`Self::SELECTABLE`].
    pub(crate) const ALL: [Self; 5] = [
        Self::MasterV1,
        Self::Legacy,
        Self::Base,
        Self::Cloth,
        Self::Armored,
    ];

    /// Active developer presentation selector. Master V1 only.
    pub(crate) const SELECTABLE: [Self; 1] = [Self::MasterV1];

    pub(crate) const fn calibration_key(self) -> &'static str {
        match self {
            Self::Legacy => "legacy",
            Self::Base => "base",
            Self::Cloth => "cloth",
            Self::Armored => "armored",
            Self::MasterV1 => "master_v1",
        }
    }

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Legacy => "Legacy / arm prototype (retired)",
            Self::Base => "Full-body anatomical (retired)",
            Self::Cloth => "Full-body cloth (retired)",
            Self::Armored => "Full-body leather armor (retired)",
            Self::MasterV1 => "Development Master V1",
        }
    }

    #[must_use]
    pub(crate) const fn is_selectable(self) -> bool {
        matches!(self, Self::MasterV1)
    }
}

/// Drawn from back to front. Rigid cuffs are painted before the matching
/// deforming limb so the shaft covers the artwork's painted opening. Legs
/// tuck behind the waist. During hair preview, the head covers the rear cut.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum FullBodyLayer {
    Rigid(RigidAttachId),
    FarArm,
    FarLeg,
    NearLeg,
    NearArm,
}

impl FullBodyLayer {
    pub(crate) const DEFAULT_ORDER: &[Self] = {
        use FullBodyLayer::{FarArm, FarLeg, NearArm, NearLeg, Rigid};
        use RigidAttachId::*;
        &[
            Rigid(HandFar),
            FarArm,
            Rigid(FootFar),
            Rigid(BootFar),
            FarLeg,
            Rigid(FootNear),
            Rigid(BootNear),
            NearLeg,
            Rigid(Torso),
            Rigid(Pelvis),
            Rigid(ClothVest),
            Rigid(Trousers),
            Rigid(LeatherChest),
            Rigid(BeltTunic),
            Rigid(HairBack),
            Rigid(Head),
            Rigid(HairFront),
            Rigid(HandNear),
            NearArm,
            Rigid(Bracer),
            Rigid(Pauldron),
        ]
    };

    pub(super) fn for_limb(limb: super::weighted_mesh::LimbTarget) -> Self {
        use super::weighted_mesh::LimbTarget;
        match limb {
            LimbTarget::FarArm => Self::FarArm,
            LimbTarget::FarLeg => Self::FarLeg,
            LimbTarget::NearLeg => Self::NearLeg,
            LimbTarget::NearArm => Self::NearArm,
        }
    }

    pub(crate) fn available_in(self, appearance: FullBodyAppearance) -> bool {
        use FullBodyAppearance::{Armored, Base, Cloth, Legacy, MasterV1};
        use RigidAttachId::*;
        if appearance == MasterV1 || appearance == Legacy {
            return false;
        }
        match self {
            Self::Rigid(FootNear | FootFar) => appearance == Base,
            Self::Rigid(BootNear | BootFar | HairBack | HairFront | ClothVest | Trousers) => {
                matches!(appearance, Cloth | Armored)
            }
            Self::Rigid(LeatherChest | BeltTunic | Bracer | Pauldron) => appearance == Armored,
            _ => true,
        }
    }

    pub(crate) fn visible_by_default(self) -> bool {
        !matches!(
            self,
            Self::Rigid(RigidAttachId::HairBack | RigidAttachId::HairFront)
        )
    }

    pub(crate) fn asset_id(self, appearance: FullBodyAppearance) -> &'static str {
        let base = matches!(
            appearance,
            FullBodyAppearance::Base | FullBodyAppearance::MasterV1
        );
        match (self, base) {
            (Self::Rigid(id), _) => id.as_str(),
            (Self::FarArm, true) => "arm_far",
            (Self::FarArm, false) => "sleeve_far",
            (Self::FarLeg, true) => "leg_far",
            (Self::FarLeg, false) => "trouser_leg_far",
            (Self::NearLeg, true) => "leg_near",
            (Self::NearLeg, false) => "trouser_leg_near",
            (Self::NearArm, true) => "arm_near",
            (Self::NearArm, false) => "sleeve_near",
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
    asset!("hair_back"),
    asset!("hair_front"),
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
    master_v1::register_assets(assets)
}

#[derive(Clone, Copy)]
struct ChainSpec {
    dimensions: [f32; 2],
    landmarks: [[f32; 2]; 3],
    upper: BoneIndex,
    lower: BoneIndex,
    end: BoneIndex,
}

impl ChainSpec {
    fn near_arm(dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            dimensions,
            landmarks,
            upper: UPPER_ARM_FRONT,
            lower: LOWER_ARM_FRONT,
            end: HAND_FRONT,
        }
    }

    fn far_arm(dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            dimensions,
            landmarks,
            upper: UPPER_ARM_BACK,
            lower: LOWER_ARM_BACK,
            end: HAND_BACK,
        }
    }

    fn near_leg(dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
            dimensions,
            landmarks,
            upper: UPPER_LEG_FRONT,
            lower: LOWER_LEG_FRONT,
            end: FOOT_FRONT,
        }
    }

    fn far_leg(dimensions: [f32; 2], landmarks: [[f32; 2]; 3]) -> Self {
        Self {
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
    draw_with_calib(assets, world, preview_scale, facing, appearance, None)
}

pub(crate) fn draw_with_calib(
    assets: &AssetRuntime,
    world: &WorldPose,
    preview_scale: f32,
    facing: Facing,
    appearance: FullBodyAppearance,
    calib: Option<&AttachmentCalibSnapshot>,
) -> Option<FullBodyDraw> {
    if appearance == FullBodyAppearance::Legacy {
        return None;
    }
    if appearance == FullBodyAppearance::MasterV1 {
        return master_v1::draw(assets, world, preview_scale, facing);
    }
    let started = Instant::now();
    let scale = sanitize_preview_scale(preview_scale);
    let mut quads = Vec::with_capacity(14);
    let mut meshes = Vec::with_capacity(4);
    let mut rigid_regions = 0u32;
    let mut deform_us = 0u32;
    // SmoothChain landmarks = measured opaque shaft midlines (see runtime_fit).
    let (arm_near, arm_far, leg_near, leg_far) = match appearance {
        FullBodyAppearance::Base => (
            ChainSpec::near_arm([96.0, 172.0], [[59.0, 11.0], [37.0, 84.0], [67.0, 163.0]]),
            ChainSpec::far_arm([99.0, 169.0], [[52.0, 9.0], [35.0, 83.0], [72.0, 160.0]]),
            ChainSpec::near_leg([94.0, 200.0], [[47.0, 7.0], [41.0, 91.0], [31.0, 191.0]]),
            ChainSpec::far_leg([92.0, 200.0], [[48.0, 7.0], [46.0, 91.0], [37.0, 191.0]]),
        ),
        FullBodyAppearance::Cloth | FullBodyAppearance::Armored => (
            ChainSpec::near_arm([87.0, 136.0], [[55.0, 9.0], [33.0, 67.0], [49.0, 127.0]]),
            ChainSpec::far_arm([79.0, 133.0], [[40.0, 8.0], [29.0, 65.0], [52.0, 124.0]]),
            ChainSpec::near_leg([92.0, 141.0], [[52.0, 7.0], [43.0, 65.0], [35.0, 132.0]]),
            ChainSpec::far_leg([81.0, 139.0], [[43.0, 7.0], [39.0, 65.0], [35.0, 130.0]]),
        ),
        FullBodyAppearance::Legacy | FullBodyAppearance::MasterV1 => unreachable!(),
    };

    let layer_order = calib
        .and_then(|calib| calib.layer_order(appearance))
        .unwrap_or(FullBodyLayer::DEFAULT_ORDER);
    for &layer in layer_order {
        if !layer.available_in(appearance)
            || !calib.map_or_else(
                || layer.visible_by_default(),
                |calib| calib.layer_visible(appearance, layer),
            )
        {
            continue;
        }
        let chain = match layer {
            FullBodyLayer::Rigid(id) => {
                let (pivot, rot) = calib.map_or_else(
                    || (id.authored_pivot_px(), id.authored_local_rotation_deg()),
                    |calib| {
                        let resolved = calib.resolve(id);
                        (resolved.pivot_px, resolved.local_rotation_deg)
                    },
                );
                push_rigid(
                    &mut quads,
                    assets,
                    world,
                    scale,
                    facing,
                    id.as_str(),
                    id.bone(),
                    pivot,
                    [PPU, PPU],
                    rot.to_radians(),
                )?;
                rigid_regions += 1;
                continue;
            }
            FullBodyLayer::FarArm => arm_far,
            FullBodyLayer::FarLeg => leg_far,
            FullBodyLayer::NearLeg => leg_near,
            FullBodyLayer::NearArm => arm_near,
        };
        let chain_started = Instant::now();
        let texture = texture(assets, layer.asset_id(appearance))?;
        meshes.push(chain_mesh(
            texture,
            world,
            scale,
            facing,
            chain,
            quads.len(),
        )?);
        deform_us = deform_us.saturating_add(elapsed_us(chain_started));
    }

    let prepare_us = elapsed_us(started).saturating_sub(deform_us);
    let vertices = meshes.iter().map(|mesh| mesh.vertices.len() as u32).sum();
    let indices = meshes.iter().map(|mesh| mesh.indices.len() as u32).sum();
    let draw_runs_upper_bound = quads.len() as u32 + meshes.len() as u32;
    let smooth_regions = meshes.len() as u32;
    Some(FullBodyDraw {
        quads,
        meshes,
        deform_us,
        prepare_us,
        vertices,
        indices,
        rigid_regions,
        smooth_regions,
        draw_runs_upper_bound,
    })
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
    local_rotation: f32,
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
        xf.rotation + local_rotation,
    );
    if facing == Facing::Left {
        quad = quad.mirror_x_about(root);
    }
    quads.push(quad);
    Some(())
}

fn chain_mesh(
    texture: SpriteTextureId,
    world: &WorldPose,
    scale: f32,
    facing: Facing,
    spec: ChainSpec,
    before_quad: usize,
) -> Option<MeshSplice> {
    let shoulder = world.get(spec.upper)?.translation;
    let elbow = world.get(spec.lower)?.translation;
    let end = world.get(spec.end)?.translation;
    let root = world.get(ROOT)?.translation;
    let shoulder = scale_about_root(shoulder, root, scale);
    let elbow = scale_about_root(elbow, root, scale);
    let end = scale_about_root(end, root, scale);
    let vertices = smooth_chain::skin_chain(
        SmoothChainSpec {
            dimensions: spec.dimensions,
            landmarks: spec.landmarks,
            ppu: PPU,
            transition_frac: CHAIN_TRANSITION_FRAC,
            cuff_keep: CHAIN_CUFF_KEEP,
        },
        shoulder,
        elbow,
        end,
        root,
        scale,
        facing == Facing::Left,
    );
    Some(MeshSplice {
        before_quad,
        texture,
        vertices,
        indices: smooth_chain::grid_indices(),
    })
}

pub(super) fn texture(assets: &AssetRuntime, id: &str) -> Option<SpriteTextureId> {
    assets.texture_for_key(&format!("{PREFIX}{id}"))
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let delta = [a[0] - b[0], a[1] - b[1]];
    delta[0].hypot(delta[1])
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::super::smooth_chain::{COLS, ROWS};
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
        // Full-body V1 assets plus the DEV Master V1 candidate textures.
        assert_eq!(
            assets.resource_count(),
            ASSETS.len() + super::master_v1::ASSET_COUNT
        );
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
        assert_eq!(armored.quads.len(), 13);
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
    fn calibration_reorders_rigid_and_deforming_layers_for_each_appearance() {
        use super::super::attachment_calib::AttachmentCalibSession;

        let assets = assets();
        let world = world();
        let mut session = AttachmentCalibSession::default();
        session.enabled = true;
        for appearance in [
            FullBodyAppearance::Base,
            FullBodyAppearance::Cloth,
            FullBodyAppearance::Armored,
        ] {
            let default_order = session.layer_order(appearance);
            for hair in [RigidAttachId::HairBack, RigidAttachId::HairFront] {
                let layer = FullBodyLayer::Rigid(hair);
                if layer.available_in(appearance) {
                    session.set_layer_visible(appearance, layer, true);
                }
            }
            let front = default_order.len() - 1;
            let rear_chain = default_order
                .iter()
                .position(|part| *part == FullBodyLayer::FarArm)
                .unwrap();
            session.move_layer(appearance, rear_chain, front);
            session.move_layer(appearance, 0, front);

            let drawn = draw_with_calib(
                &assets,
                &world,
                1.0,
                Facing::Left,
                appearance,
                Some(&session.snapshot()),
            )
            .unwrap();
            let wanted = session.layer_order(appearance);
            let drawn_textures: Vec<_> = (0..=drawn.quads.len())
                .flat_map(|index| {
                    drawn
                        .meshes
                        .iter()
                        .filter(move |mesh| mesh.before_quad == index)
                        .map(|mesh| mesh.texture)
                        .chain(
                            drawn
                                .quads
                                .get(index)
                                .and_then(|quad| quad.sprite_texture_id()),
                        )
                })
                .collect();
            let expected: Vec<_> = wanted
                .iter()
                .map(|layer| texture(&assets, layer.asset_id(appearance)).unwrap())
                .collect();
            assert_eq!(drawn_textures, expected);
            assert_eq!(
                drawn.meshes.last().unwrap().before_quad + 1,
                drawn.quads.len()
            );

            let export: serde_json::Value = serde_json::from_str(&session.export_json()).unwrap();
            assert_eq!(
                export["draw_order_back_to_front"][appearance.calibration_key()][front - 1],
                FullBodyLayer::FarArm.asset_id(appearance)
            );

            session.enabled = false;
            assert!(session.snapshot().layer_order(appearance).is_none());
            session.enabled = true;
            session.reset_layer_order(appearance);
            assert_eq!(session.layer_order(appearance), default_order);
        }
    }

    #[test]
    fn live_visibility_controls_emitted_layers_per_appearance() {
        use super::super::attachment_calib::AttachmentCalibSession;
        use FullBodyAppearance::{Armored, Cloth};

        let assets = assets();
        let world = world();
        let hair = FullBodyLayer::Rigid(RigidAttachId::HairBack);
        let head = FullBodyLayer::Rigid(RigidAttachId::Head);
        let arm = FullBodyLayer::NearArm;
        let mut session = AttachmentCalibSession::default();
        let render = |mode, session: &AttachmentCalibSession| {
            draw_with_calib(
                &assets,
                &world,
                1.0,
                Facing::Right,
                mode,
                Some(&session.snapshot()),
            )
            .unwrap()
        };
        let has_quad = |draw: &FullBodyDraw, layer: FullBodyLayer| {
            let id = texture(&assets, layer.asset_id(Cloth));
            draw.quads.iter().any(|quad| quad.sprite_texture_id() == id)
        };

        session.enabled = true;
        session.set_layer_visible(Cloth, hair, true);
        session.set_layer_visible(Cloth, head, false);
        session.set_layer_visible(Cloth, arm, false);
        let cloth = render(Cloth, &session);
        assert!(has_quad(&cloth, hair));
        assert!(!has_quad(&cloth, head));
        assert_eq!(cloth.smooth_regions, 3);
        assert_eq!(cloth.draw_runs_upper_bound, cloth.rigid_regions + 3);
        assert!(
            !cloth
                .meshes
                .iter()
                .any(|mesh| { Some(mesh.texture) == texture(&assets, arm.asset_id(Cloth)) })
        );

        let armored = render(Armored, &session);
        assert!(!has_quad(&armored, hair));
        assert!(has_quad(&armored, head));
        assert_eq!(armored.smooth_regions, 4);

        let export: serde_json::Value = serde_json::from_str(&session.export_json()).unwrap();
        assert_eq!(export["layer_visibility"]["cloth"]["hair_back"], true);
        assert_eq!(export["layer_visibility"]["cloth"]["sleeve_near"], false);

        session.enabled = false;
        let defaults = render(Cloth, &session);
        assert!(!has_quad(&defaults, hair));
        assert!(has_quad(&defaults, head));
        assert_eq!(defaults.smooth_regions, 4);

        session.enabled = true;
        session.reset_layer_visibility(Cloth);
        let reset = render(Cloth, &session);
        assert!(!has_quad(&reset, hair));
        assert!(has_quad(&reset, head));
        assert_eq!(reset.smooth_regions, 4);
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
            torso.min_y < pelvis.max_y - 0.01,
            "torso/pelvis waist gap: torso_min_y={} pelvis_max_y={}",
            torso.min_y,
            pelvis.max_y
        );
        assert!(
            head.min_y < torso.max_y - 0.01,
            "head/torso neck gap: head_min_y={} torso_max_y={}",
            head.min_y,
            torso.max_y
        );
    }

    #[test]
    fn wrist_and_ankle_cuffs_reach_rigid_tips() {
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
        // Near arm is meshes[3]; near leg is meshes[2] (far arm, far leg, near leg, near arm).
        let near_arm = &draw.meshes[3];
        let near_leg = &draw.meshes[2];
        let arm_tip = near_arm.vertices[(ROWS - 1) * COLS + COLS / 2].position;
        let leg_tip = near_leg.vertices[(ROWS - 1) * COLS + COLS / 2].position;
        let hand = world.get(HAND_FRONT).unwrap().translation;
        let foot = world.get(FOOT_FRONT).unwrap().translation;
        // Cuff extends past the tip bone by authored end-cap × segment ratio
        // (~0.015–0.04 wu); keep well under a missing-cuff failure (~0.1 wu).
        assert!(
            distance(arm_tip, hand) < 0.05,
            "wrist cuff must reach the hand pivot: tip={arm_tip:?} hand={hand:?}"
        );
        assert!(
            distance(leg_tip, foot) < 0.05,
            "ankle cuff must reach the foot pivot: tip={leg_tip:?} foot={foot:?}"
        );
    }

    #[test]
    fn rigid_tips_draw_before_covering_chains() {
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
        // Quads: hand_far(0), foot_far(1), torso, pelvis, foot_near, head, hand_near.
        let hand_far = texture(&assets, "hand_far").unwrap();
        let foot_far = texture(&assets, "foot_far").unwrap();
        let hand_near = texture(&assets, "hand_near").unwrap();
        let foot_near = texture(&assets, "foot_near").unwrap();
        let idx = |want| {
            draw.quads
                .iter()
                .position(|q| q.sprite_texture_id() == Some(want))
                .unwrap()
        };
        assert!(draw.meshes[0].before_quad > idx(hand_far));
        assert!(draw.meshes[1].before_quad > idx(foot_far));
        assert!(draw.meshes[2].before_quad > idx(foot_near));
        assert!(draw.meshes[3].before_quad > idx(hand_near));
    }

    #[test]
    fn hand_local_rotation_aligns_wrist_axis_to_forearm() {
        let world = world();
        let elbow = world.get(LOWER_ARM_FRONT).unwrap().translation;
        let hand = world.get(HAND_FRONT).unwrap().translation;
        let hand_xf = world.get(HAND_FRONT).unwrap();
        let distal = [hand[0] - elbow[0], hand[1] - elbow[1]];
        let distal_angle = distal[1].atan2(distal[0]);
        // Texture +X (wrist → knuckles) should follow the distal forearm.
        let wrap = |a: f32| {
            (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
        };
        let needed = wrap(distal_angle - hand_xf.rotation);
        let err = wrap(connect::HAND_NEAR_LOCAL_ROT - needed).abs();
        println!(
            "HAND_NEAR bind: distal_deg={} bone_deg={} needed_local_deg={} used_deg={} err_deg={}",
            distal_angle.to_degrees(),
            hand_xf.rotation.to_degrees(),
            needed.to_degrees(),
            connect::HAND_NEAR_LOCAL_ROT.to_degrees(),
            err.to_degrees()
        );
        // Owner CCW refinement sits on top of the geometric −90° attach.
        assert!(
            err.to_degrees() < 30.0,
            "near hand local rot should stay near the forearm axis (err_deg={})",
            err.to_degrees()
        );
        assert!(
            (err.to_degrees() - 22.5).abs() < 1.0,
            "near hand should keep the +22.5° CCW owner bias (err_deg={})",
            err.to_degrees()
        );

        let elbow_b = world.get(LOWER_ARM_BACK).unwrap().translation;
        let hand_b = world.get(HAND_BACK).unwrap().translation;
        let hand_xf_b = world.get(HAND_BACK).unwrap();
        let distal_b = [hand_b[0] - elbow_b[0], hand_b[1] - elbow_b[1]];
        let needed_b = wrap(distal_b[1].atan2(distal_b[0]) - hand_xf_b.rotation);
        let err_b = wrap(connect::HAND_FAR_LOCAL_ROT - needed_b).abs();
        println!(
            "HAND_FAR bind: distal_deg={} bone_deg={} needed_local_deg={} used_deg={} err_deg={}",
            distal_b[1].atan2(distal_b[0]).to_degrees(),
            hand_xf_b.rotation.to_degrees(),
            needed_b.to_degrees(),
            connect::HAND_FAR_LOCAL_ROT.to_degrees(),
            err_b.to_degrees()
        );
        assert!(
            err_b.to_degrees() < 30.0,
            "far hand local rot should stay near the forearm axis (err_deg={})",
            err_b.to_degrees()
        );
        assert!(
            (err_b.to_degrees() - 12.5).abs() < 1.0,
            "far hand should keep the +12.5° CCW owner bias (err_deg={})",
            err_b.to_degrees()
        );
    }

    #[test]
    fn runtime_fit_manifest_matches_connect_pivots() {
        let manifest: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../Graphic/character/authoring/full_body_v1/manifest.json"
        ))
        .unwrap();
        let attachments = manifest["runtime_fit"]["attachments"].as_array().unwrap();
        let pivot = |id: &str| -> [f32; 2] {
            let entry = attachments
                .iter()
                .find(|a| a["id"] == id)
                .unwrap_or_else(|| panic!("missing {id}"));
            let p = entry["pivot_px"].as_array().unwrap();
            [p[0].as_f64().unwrap() as f32, p[1].as_f64().unwrap() as f32]
        };
        assert_eq!(pivot("hand_near"), connect::HAND_NEAR);
        assert_eq!(pivot("hand_far"), connect::HAND_FAR);
        assert!((connect::HAND_NEAR_LOCAL_ROT.to_degrees() + 67.5).abs() < 1.0e-3);
        assert!((connect::HAND_FAR_LOCAL_ROT.to_degrees() + 77.5).abs() < 1.0e-3);
        assert_eq!(pivot("foot_near"), connect::FOOT_NEAR);
        assert_eq!(pivot("foot_far"), connect::FOOT_FAR);
        assert_eq!(pivot("boot_near"), connect::BOOT_NEAR);
        assert_eq!(pivot("boot_far"), connect::BOOT_FAR);
        assert_eq!(pivot("hair"), connect::HAIR);
        assert_eq!(pivot("base_head"), connect::HEAD);
    }

    #[test]
    fn shared_smooth_chain_kernel_skins_all_four_limbs() {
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
        assert_eq!(draw.smooth_regions, 4);
        assert_eq!(draw.meshes.len(), 4);
        for mesh in &draw.meshes {
            assert_eq!(mesh.vertices.len(), COLS * ROWS);
            assert_eq!(mesh.indices.len(), (COLS - 1) * (ROWS - 1) * 6);
        }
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
    fn bracer_pivot_sits_near_elbow_not_shoulder() {
        let assets = assets();
        let world = world();
        let draw = draw(
            &assets,
            &world,
            1.0,
            Facing::Right,
            FullBodyAppearance::Armored,
        )
        .unwrap();
        let want = texture(&assets, "bracer").unwrap();
        let quad = draw
            .quads
            .iter()
            .find(|quad| quad.sprite_texture_id() == Some(want))
            .expect("bracer");
        let elbow = world.get(LOWER_ARM_FRONT).unwrap().translation;
        let shoulder = world.get(UPPER_ARM_FRONT).unwrap().translation;
        let d_elbow = (quad.center[0] - elbow[0]).hypot(quad.center[1] - elbow[1]);
        let d_shoulder = (quad.center[0] - shoulder[0]).hypot(quad.center[1] - shoulder[1]);
        assert!(
            d_elbow < d_shoulder,
            "bracer center should track the forearm/elbow span, not the shoulder (elbow_d={d_elbow} shoulder_d={d_shoulder})"
        );
        assert!(d_elbow < 0.12, "bracer too far from elbow bone: {d_elbow}");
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
        assert_eq!(draw.rigid_regions, 13);
    }
}

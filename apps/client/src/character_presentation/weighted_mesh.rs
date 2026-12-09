//! DEV prototype: one continuous near-arm mesh skinned on the CPU.
//!
//! Coordinate contract:
//! - Fixture vertices are Humanoid v0 bind-world positions. Bind locals are
//!   evaluated with the root at the origin, `+Y` up. They are not bone-local.
//! - `B_i` is that bone's evaluated bind-world transform. The far forearm's
//!   bind rotation is not zero, and inverse bind is cached once per rig.
//! - `P_i` is the existing evaluated world transform. Root translation lives
//!   inside `P_i` and is not added a second time.
//! - `p' = Σ w_i × (P_i ∘ inverse(B_i)) × p`.
//! - Presentation scale about the root, then left-facing X mirror, are applied
//!   once after skinning. UVs are copied through.
//! - Optional elbow correction runs after skinning and before scale.
//!   Legacy restores every corrected side from its bind offset. Anatomical
//!   keeps that restoration on the outer side and tucks the inner side toward
//!   it as the elbow bends.
//! - Optional pose shading writes a linear vertex color after correction.
//!   Sprite textures are `Rgba8UnormSrgb`, so sampling returns linear RGB.
//!   The fragment shader multiplies that by this color. The world target is
//!   the same sRGB format and clamps the encoded result to `[0, 1]`.
//!
//! Depth projection can change a child joint distance without a bone scale.
//! A depth-enabled pose can compress this mesh. That is a prototype limitation.

use std::cell::RefCell;
use std::sync::OnceLock;
use std::time::Instant;

use image::{Rgba, RgbaImage};
use purgatory_skeleton::{
    BIND_HAND_FRONT, BIND_LOWER_ARM_FRONT, BONE_COUNT, BoneIndex, BoneTransform, HAND_FRONT,
    LOWER_ARM_BACK, LOWER_ARM_FRONT, LOWER_LEG_BACK, LOWER_LEG_FRONT, LocalPose, UPPER_ARM_FRONT,
    WorldPose, evaluate, humanoid_v0,
};

use crate::asset_runtime::AssetRuntime;
use crate::renderer::SpriteTextureId;
use crate::skeleton_debug::scale_about_root;

pub(crate) const MAX_INFLUENCES: usize = 4;
const WEIGHT_EPSILON: f32 = 1.0e-3;
pub(crate) const DIAGNOSTIC_ARM_KEY: &str = "dev.weighted_arm.diagnostic";
pub(crate) const NEUTRAL_ARM_KEY: &str = "dev.weighted_arm.neutral";
pub(crate) const ANATOMICAL_ARM_KEY: &str = "dev.weighted_arm.anatomical";
pub(crate) const SLEEVE_ARM_KEY: &str = "dev.weighted_arm.sleeve";
pub(crate) const BRACER_KEY: &str = "dev.weighted_arm.bracer";
pub(crate) const PAULDRON_KEY: &str = "dev.weighted_arm.pauldron";
pub(crate) const DIAGNOSTIC_WIDTH: u32 = 64;
pub(crate) const DIAGNOSTIC_HEIGHT: u32 = 160;
/// Current near-arm authoring fixture. Not an engine vertex limit.
pub(crate) const ARM_ROW_COUNT: usize = 7;
pub(crate) const ARM_ROW_SHOULDER: usize = 0;
pub(crate) const ARM_ROW_ELBOW: usize = 3;
pub(crate) const ARM_ROW_WRIST: usize = 6;
/// Forearm-local quad. Bone origin is the elbow and the child lies toward -Y.
/// The outer edge is -X. Diagnostic shape, not production art.
pub(crate) const BRACER_LOCAL: [[f32; 2]; 4] = [
    [-0.092, -0.080],
    [-0.018, -0.080],
    [-0.018, -0.034],
    [-0.092, -0.034],
];
/// Upper-arm-local quad. Bone origin is the shoulder and the child lies toward -Y.
/// The cap sits outward (-X) and only 0.006 above the joint.
pub(crate) const PAULDRON_LOCAL: [[f32; 2]; 4] = [
    [-0.110, -0.028],
    [-0.042, -0.028],
    [-0.042, 0.006],
    [-0.110, 0.006],
];
/// Linear RGB of the neutral body. sRGB sampling decodes the stored byte.
/// `0.55×` and `1.35×` modulation both stay inside `(0, 1)` before target clamp.
const NEUTRAL_BODY_LINEAR: f32 = 0.62;
const NEUTRAL_EDGE_LINEAR: f32 = 0.48;
const SHADE_DARK: f32 = 0.22;
const SHADE_LIGHT: f32 = 0.10;
const SHADE_FOREARM: f32 = 0.06;
/// Share of the gap from the inner vertex toward the outer vertex at a 120° bend.
const INNER_TUCK: f32 = 0.45;
const SHADE_MIN: f32 = 0.55;
const SHADE_MAX: f32 = 1.35;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ArmPrototypeMode {
    #[default]
    Original,
    DiagnosticRigid,
    Weighted,
}

impl ArmPrototypeMode {
    pub(crate) const ALL: [Self; 3] = [Self::Original, Self::DiagnosticRigid, Self::Weighted];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Original => "Original rigid",
            Self::DiagnosticRigid => "Diagnostic rigid",
            Self::Weighted => "Weighted",
        }
    }
}

/// Which limb the full-body / arm diagnostic joint controls act on.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum LimbTarget {
    #[default]
    NearArm,
    FarArm,
    NearLeg,
    FarLeg,
}

impl LimbTarget {
    pub(crate) const ALL: [Self; 4] = [Self::NearArm, Self::FarArm, Self::NearLeg, Self::FarLeg];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::NearArm => "Near arm",
            Self::FarArm => "Far arm",
            Self::NearLeg => "Near leg",
            Self::FarLeg => "Far leg",
        }
    }

    #[must_use]
    pub(crate) fn joint_bone(self) -> purgatory_skeleton::BoneIndex {
        match self {
            Self::NearArm => LOWER_ARM_FRONT,
            Self::FarArm => LOWER_ARM_BACK,
            Self::NearLeg => LOWER_LEG_FRONT,
            Self::FarLeg => LOWER_LEG_BACK,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ElbowInspect {
    #[default]
    Off,
    Deg0,
    Deg30,
    Deg60,
    Deg90,
    Deg120,
}

impl ElbowInspect {
    pub(crate) const ALL: [Self; 6] = [
        Self::Off,
        Self::Deg0,
        Self::Deg30,
        Self::Deg60,
        Self::Deg90,
        Self::Deg120,
    ];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Deg0 => "0°",
            Self::Deg30 => "30°",
            Self::Deg60 => "60°",
            Self::Deg90 => "90°",
            Self::Deg120 => "120°",
        }
    }

    #[must_use]
    pub(crate) fn radians(self) -> Option<f32> {
        let degrees = match self {
            Self::Off => return None,
            Self::Deg0 => 0.0_f32,
            Self::Deg30 => 30.0,
            Self::Deg60 => 60.0,
            Self::Deg90 => 90.0,
            Self::Deg120 => 120.0,
        };
        Some(degrees.to_radians())
    }
}

/// One full 0° → 120° → 0° forearm sweep.
pub(crate) const FOREARM_PROOF_PERIOD: f32 = 2.5;

/// Previous full-width restoration stays selectable beside the anatomical revision.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ElbowCorrection {
    #[default]
    Off,
    Legacy,
    Anatomical,
}

impl ElbowCorrection {
    pub(crate) const ALL: [Self; 3] = [Self::Off, Self::Legacy, Self::Anatomical];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "Off",
            Self::Legacy => "Legacy width",
            Self::Anatomical => "Anatomical",
        }
    }
}

/// `Diagnostic` is the 7×3 procedural mesh. `Smooth` is the fitted art mesh.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ArmMeshKind {
    Diagnostic,
    #[default]
    Smooth,
}

impl ArmMeshKind {
    pub(crate) const ALL: [Self; 2] = [Self::Smooth, Self::Diagnostic];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Smooth => "Smooth art",
            Self::Diagnostic => "Diagnostic 7×3",
        }
    }
}

/// The three deformation strategies stay distinct inside one presentation path.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DeformStrategy {
    Rigid,
    SmoothChain,
    Weighted,
}

pub(crate) fn deform_strategy(mode: ArmPrototypeMode, mesh: ArmMeshKind) -> DeformStrategy {
    match mode {
        ArmPrototypeMode::Original | ArmPrototypeMode::DiagnosticRigid => DeformStrategy::Rigid,
        ArmPrototypeMode::Weighted => match mesh {
            ArmMeshKind::Smooth => DeformStrategy::SmoothChain,
            ArmMeshKind::Diagnostic => DeformStrategy::Weighted,
        },
    }
}

/// Albedo for the one weighted arm. Checker and neutral remain diagnostic.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ArmSurface {
    Checker,
    Neutral,
    #[default]
    Anatomical,
}

impl ArmSurface {
    pub(crate) const ALL: [Self; 3] = [Self::Checker, Self::Neutral, Self::Anatomical];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Checker => "Checker",
            Self::Neutral => "Neutral",
            Self::Anatomical => "Anatomical",
        }
    }
}

/// DEV equipment comparison. Procedural art validates the path only.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ArmEquipment {
    #[default]
    Base,
    Sleeve,
    SleeveBracer,
    Full,
}

impl ArmEquipment {
    pub(crate) const ALL: [Self; 4] = [Self::Base, Self::Sleeve, Self::SleeveBracer, Self::Full];

    #[must_use]
    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::Base => "Anatomical base",
            Self::Sleeve => "Cloth sleeve",
            Self::SleeveBracer => "Sleeve + bracer",
            Self::Full => "Sleeve + bracer + shoulder",
        }
    }

    #[must_use]
    pub(crate) const fn uses_sleeve(self) -> bool {
        !matches!(self, Self::Base)
    }

    #[must_use]
    pub(crate) const fn draws_bracer(self) -> bool {
        matches!(self, Self::SleeveBracer | Self::Full)
    }

    #[must_use]
    pub(crate) const fn draws_pauldron(self) -> bool {
        matches!(self, Self::Full)
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ArmPrototypeParams {
    pub mode: ArmPrototypeMode,
    pub full_body: super::full_body::FullBodyAppearance,
    pub wireframe: bool,
    pub elbow: ElbowInspect,
    /// Playing forearm-loop angle. `None` leaves the manual elbow inspect in charge.
    pub forearm_radians: Option<f32>,
    pub hand_wander: Option<([f32; 2], f32)>,
    pub depth_sample: bool,
    pub correction: ElbowCorrection,
    pub pose_shading: bool,
    pub landmarks: bool,
    /// Draw intended connection widths / overlap markers (full-body).
    pub connection_boundaries: bool,
    /// When set with full-body, only the selected limb's chain (+ tip) is drawn.
    pub isolate_limb: bool,
    pub limb_target: LimbTarget,
    pub surface: ArmSurface,
    pub equipment: ArmEquipment,
    pub mesh: ArmMeshKind,
    pub diagnostic: Option<SpriteTextureId>,
    pub quad_budget: usize,
    /// Triangle-sign and width validation. Off unless the overlay asks for it.
    pub validate_geometry: bool,
}

impl Default for ArmPrototypeParams {
    fn default() -> Self {
        Self {
            mode: ArmPrototypeMode::Original,
            full_body: super::full_body::FullBodyAppearance::MasterV1,
            wireframe: false,
            elbow: ElbowInspect::Off,
            forearm_radians: None,
            hand_wander: None,
            depth_sample: false,
            correction: ElbowCorrection::Off,
            pose_shading: false,
            landmarks: false,
            connection_boundaries: false,
            isolate_limb: false,
            limb_target: LimbTarget::NearArm,
            surface: ArmSurface::Anatomical,
            equipment: ArmEquipment::Base,
            mesh: ArmMeshKind::Smooth,
            diagnostic: None,
            quad_budget: usize::MAX,
            validate_geometry: false,
        }
    }
}

impl ArmPrototypeParams {
    #[must_use]
    pub(crate) fn is_passthrough(self) -> bool {
        self.full_body == super::full_body::FullBodyAppearance::Legacy
            && self.mode == ArmPrototypeMode::Original
            && self.elbow == ElbowInspect::Off
            && self.forearm_radians.is_none()
            && !self.connection_boundaries
            && !self.isolate_limb
            && self.hand_wander.is_none()
            && !self.depth_sample
    }
}

/// Cosine sweep: 0° at the start, 120° at the midpoint, 0° at the period.
#[must_use]
pub(crate) fn forearm_proof_radians(elapsed: f32) -> f32 {
    let wrapped = if elapsed.is_finite() {
        elapsed.rem_euclid(FOREARM_PROOF_PERIOD)
    } else {
        0.0
    };
    let phase = (wrapped / FOREARM_PROOF_PERIOD) * std::f32::consts::TAU;
    60.0_f32.to_radians() * (1.0 - phase.cos())
}

/// Depth projection is off for the whole time the forearm loop is playing.
#[must_use]
pub(crate) fn diagnostic_depth_enabled(requested: bool, forearm_playing: bool) -> bool {
    requested && !forearm_playing
}

/// Deterministic wander so pause freezes the hand and mode changes do not reseed it.
#[must_use]
pub(crate) fn hand_wander(elapsed: f32) -> ([f32; 2], f32) {
    let t = if elapsed.is_finite() { elapsed } else { 0.0 };
    (
        [
            0.04 * (t * 2.1).sin() + 0.02 * (t * 5.3).sin(),
            0.035 * (t * 1.7).cos() + 0.015 * (t * 4.4).sin(),
        ],
        0.45 * (t * 1.3).sin() + 0.25 * (t * 3.7).cos(),
    )
}

pub(crate) fn advance_arm_diagnostic(
    playing: bool,
    elapsed: &mut f32,
    wander: bool,
    wander_elapsed: &mut f32,
    dt: f32,
) {
    let step = if dt.is_finite() && dt > 0.0 {
        dt.min(0.1)
    } else {
        0.0
    };
    if playing {
        *elapsed += step;
    }
    if wander {
        *wander_elapsed += step;
    }
}

/// Draw-only. Sets the selected limb's mid-joint rotation and, when requested,
/// a near-hand local offset. Unrelated limbs stay as sampled.
pub(crate) fn apply_arm_diagnostic(
    local: &mut LocalPose,
    forearm_radians: Option<f32>,
    hand_wander: Option<([f32; 2], f32)>,
) {
    apply_limb_diagnostic(local, LimbTarget::NearArm, forearm_radians, hand_wander);
}

/// Draw-only joint override for any of the four SmoothChain limbs.
pub(crate) fn apply_limb_diagnostic(
    local: &mut LocalPose,
    limb: LimbTarget,
    joint_radians: Option<f32>,
    hand_wander: Option<([f32; 2], f32)>,
) {
    if let Some(radians) = joint_radians
        && let Some(joint) = local.get_mut(limb.joint_bone())
    {
        joint.rotation = radians;
    }
    if limb == LimbTarget::NearArm
        && let Some((delta, rotation)) = hand_wander
        && let Some(hand) = local.get_mut(HAND_FRONT)
    {
        hand.translation[0] += delta[0];
        hand.translation[1] += delta[1];
        hand.rotation += rotation;
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrontArmDraw {
    Rigid,
    DiagnosticSegments,
    WeightedMesh,
}

/// Weighted replacement needs both front-arm pieces. Hiding either one, or
/// drawing only part of the span, falls back to the rigid sprites.
#[must_use]
pub(crate) fn front_arm_draw_kind(
    upper_visible: bool,
    lower_visible: bool,
    mode: ArmPrototypeMode,
    has_texture: bool,
) -> FrontArmDraw {
    if !upper_visible || !lower_visible || !has_texture {
        return FrontArmDraw::Rigid;
    }
    match mode {
        ArmPrototypeMode::Original => FrontArmDraw::Rigid,
        ArmPrototypeMode::DiagnosticRigid => FrontArmDraw::DiagnosticSegments,
        ArmPrototypeMode::Weighted => FrontArmDraw::WeightedMesh,
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Influence {
    pub bone: BoneIndex,
    pub weight: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WeightedVertex {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    influences: [Influence; MAX_INFLUENCES],
    influence_count: u8,
}

impl WeightedVertex {
    #[must_use]
    pub(crate) fn new(
        position: [f32; 2],
        uv: [f32; 2],
        influences: [Influence; MAX_INFLUENCES],
        influence_count: u8,
    ) -> Self {
        Self {
            position,
            uv,
            influences,
            influence_count,
        }
    }

    #[must_use]
    pub(crate) fn influence_slice(&self) -> &[Influence] {
        &self.influences[..usize::from(self.influence_count)]
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct WeightedMesh {
    vertices: Vec<WeightedVertex>,
    indices: Vec<u16>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MeshError {
    Empty,
    NonFinitePosition,
    NonFiniteUv,
    NonFiniteWeight,
    BoneOutOfRange,
    TriangleIndex,
    IndexCount,
    NegativeWeight,
    MissingInfluence,
    WeightsNotNormalized,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ArmSegment {
    pub bone: BoneIndex,
    pub local_corners: [[f32; 2]; 4],
    pub uvs: [[f32; 2]; 4],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SkinnedSample {
    pub position: [f32; 2],
    pub uv: [f32; 2],
    pub color: [f32; 4],
}

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct SkinOptions {
    pub correction: ElbowCorrection,
    pub pose_shading: bool,
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ArmSkinMetrics {
    pub elbow_width_ratio: f32,
    pub outer_offset_ratio: f32,
    pub inner_offset_ratio: f32,
    pub wrist_error: f32,
    pub baseline_inversions: u32,
    pub new_inversions: u32,
}

impl Default for ArmSkinMetrics {
    fn default() -> Self {
        Self {
            elbow_width_ratio: 1.0,
            outer_offset_ratio: 1.0,
            inner_offset_ratio: 1.0,
            wrist_error: 0.0,
            baseline_inversions: 0,
            new_inversions: 0,
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct SkinnedArm {
    pub samples: Vec<SkinnedSample>,
    /// Centerline integration. Zero on the linear-blend path, which has no centerline.
    pub curve_us: u32,
    /// Vertex write, including the sample-buffer clone this path still performs.
    pub vertex_us: u32,
    pub correct_us: u32,
    pub shade_us: u32,
    /// Geometry validation. Zero when that pass was not requested.
    pub metrics_us: u32,
    pub metrics: ArmSkinMetrics,
}

impl WeightedMesh {
    pub(crate) fn try_new(
        vertices: Vec<WeightedVertex>,
        indices: Vec<u16>,
        bone_count: usize,
    ) -> Result<Self, MeshError> {
        if vertices.is_empty() || indices.is_empty() {
            return Err(MeshError::Empty);
        }
        if !indices.len().is_multiple_of(3) {
            return Err(MeshError::IndexCount);
        }
        for vertex in &vertices {
            if !vertex.position[0].is_finite() || !vertex.position[1].is_finite() {
                return Err(MeshError::NonFinitePosition);
            }
            if !vertex.uv[0].is_finite() || !vertex.uv[1].is_finite() {
                return Err(MeshError::NonFiniteUv);
            }
            if vertex.influence_count == 0 {
                return Err(MeshError::MissingInfluence);
            }
            let mut sum = 0.0;
            let mut effective = false;
            for influence in vertex.influence_slice() {
                if !influence.weight.is_finite() {
                    return Err(MeshError::NonFiniteWeight);
                }
                if influence.weight < 0.0 {
                    return Err(MeshError::NegativeWeight);
                }
                if influence.bone.as_usize() >= bone_count {
                    return Err(MeshError::BoneOutOfRange);
                }
                if influence.weight > WEIGHT_EPSILON {
                    effective = true;
                }
                sum += influence.weight;
            }
            if !effective {
                return Err(MeshError::MissingInfluence);
            }
            if (sum - 1.0).abs() > WEIGHT_EPSILON {
                return Err(MeshError::WeightsNotNormalized);
            }
        }
        for index in &indices {
            if usize::from(*index) >= vertices.len() {
                return Err(MeshError::TriangleIndex);
            }
        }
        Ok(Self { vertices, indices })
    }

    #[must_use]
    pub(crate) fn vertices(&self) -> &[WeightedVertex] {
        &self.vertices
    }

    #[must_use]
    pub(crate) fn indices(&self) -> &[u16] {
        &self.indices
    }
}

fn vertex(position: [f32; 2], uv: [f32; 2], influences: &[(BoneIndex, f32)]) -> WeightedVertex {
    let mut stored = [Influence {
        bone: BoneIndex::from_u8(0),
        weight: 0.0,
    }; MAX_INFLUENCES];
    let count = influences.len().min(MAX_INFLUENCES);
    for (slot, (bone, weight)) in influences.iter().take(count).enumerate() {
        stored[slot] = Influence {
            bone: *bone,
            weight: *weight,
        };
    }
    WeightedVertex {
        position,
        uv,
        influences: stored,
        influence_count: count as u8,
    }
}

#[derive(Clone, Copy, Debug)]
struct SideOffset {
    index: usize,
    axial: f32,
    lateral: f32,
    outer: bool,
}

#[derive(Clone, Copy, Debug)]
struct ArmLayout {
    joint_index: [usize; ARM_ROW_COUNT],
    /// Elbow row sides, outer then inner.
    elbow_sides: [usize; 2],
    distal_sides: [usize; 2],
    /// Elbow row and the two transition rows. Six side vertices.
    corrected: [SideOffset; 6],
    bind_axis: [f32; 2],
    bind_lateral: [f32; 2],
    bind_elbow_width: f32,
}

#[must_use]
pub(crate) fn near_arm_mesh() -> &'static WeightedMesh {
    &arm_layout().0
}

#[must_use]
pub(crate) fn arm_joint_indices() -> [usize; ARM_ROW_COUNT] {
    arm_layout().1.joint_index
}

fn arm_layout() -> &'static (WeightedMesh, ArmLayout) {
    static LAYOUT: OnceLock<(WeightedMesh, ArmLayout)> = OnceLock::new();
    LAYOUT.get_or_init(|| {
        build_near_arm_layout().expect("near-arm prototype fixture is valid geometry")
    })
}

#[must_use]
pub(crate) fn near_arm_segments() -> &'static [ArmSegment; 2] {
    static SEGMENTS: OnceLock<[ArmSegment; 2]> = OnceLock::new();
    SEGMENTS.get_or_init(build_near_arm_segments)
}

fn arm_lengths() -> (f32, f32, f32) {
    let upper = BIND_LOWER_ARM_FRONT.translation[1].abs();
    let lower = BIND_HAND_FRONT.translation[1].abs();
    let total = upper + lower;
    let v_elbow = if total > f32::EPSILON {
        upper / total
    } else {
        0.5
    };
    (upper, lower, v_elbow)
}

fn build_near_arm_segments() -> [ArmSegment; 2] {
    let v_elbow = arm_lengths().2;
    // Opaque alpha>=128 bounds in each bone's local frame. Not the texture rectangle.
    let upper = opaque_rect(-0.0889, 0.0189, -0.2339, -0.0788);
    let lower = opaque_rect(-0.1040, -0.0109, -0.1512, -0.0094);
    [
        ArmSegment {
            bone: UPPER_ARM_FRONT,
            local_corners: upper,
            uvs: [[0.0, v_elbow], [1.0, v_elbow], [1.0, 0.0], [0.0, 0.0]],
        },
        ArmSegment {
            bone: LOWER_ARM_FRONT,
            local_corners: lower,
            uvs: [[0.0, 1.0], [1.0, 1.0], [1.0, v_elbow], [0.0, v_elbow]],
        },
    ]
}

fn opaque_rect(min_x: f32, max_x: f32, min_y: f32, max_y: f32) -> [[f32; 2]; 4] {
    [
        [min_x, min_y],
        [max_x, min_y],
        [max_x, max_y],
        [min_x, max_y],
    ]
}

pub(crate) fn bind_world() -> WorldPose {
    let def = humanoid_v0();
    let local = LocalPose::from_bind(def);
    let mut world = WorldPose::new(def);
    evaluate(def, &local, &mut world).expect("Humanoid v0 bind pose evaluates");
    world
}

fn build_near_arm_layout() -> Result<(WeightedMesh, ArmLayout), MeshError> {
    let world = bind_world();
    let shoulder = world.get(UPPER_ARM_FRONT).expect("upper arm");
    let elbow = world.get(LOWER_ARM_FRONT).expect("forearm");
    let wrist = world.get(HAND_FRONT).expect("hand");
    let (upper, lower, _) = arm_lengths();
    let total = (upper + lower).max(f32::EPSILON);
    // Each triple is (outer, inner, joint) in that bone's local frame.
    // U stays with the source: 0 outer, 1 inner, 0.5 joint. X-sort is winding only.
    // The wrist sides stay on the measured opaque top of the dev_01 fist.
    let rows = [
        (
            shoulder,
            [[-0.036, -0.022], [-0.010, -0.016], [0.0, 0.0]],
            [1.0, 0.0],
            0.0,
        ),
        (
            shoulder,
            [[-0.050, -0.110], [-0.016, -0.110], [0.0, -upper * 0.5]],
            [1.0, 0.0],
            upper * 0.5 / total,
        ),
        (
            shoulder,
            [[-0.058, -0.172], [-0.022, -0.176], [0.0, -0.175]],
            [0.75, 0.25],
            0.175 / total,
        ),
        (
            elbow,
            [[-0.064, -0.008], [-0.024, -0.002], [0.0, 0.0]],
            [0.5, 0.5],
            upper / total,
        ),
        (
            elbow,
            [[-0.054, -0.034], [-0.020, -0.030], [0.0, -0.032]],
            [0.25, 0.75],
            (upper + 0.032) / total,
        ),
        (
            elbow,
            [[-0.070, -0.062], [-0.030, -0.062], [0.0, -lower * 0.62]],
            [0.0, 1.0],
            (upper + lower * 0.62) / total,
        ),
        (
            elbow,
            [
                BIND_HAND_FRONT.transform_point([-0.0851, -0.0498]),
                BIND_HAND_FRONT.transform_point([-0.0437, -0.0498]),
                [0.0, -lower],
            ],
            [0.0, 1.0],
            1.0,
        ),
    ];
    let mut vertices = Vec::with_capacity(ARM_ROW_COUNT * 3);
    let mut joint_index = [0; ARM_ROW_COUNT];
    for (bone, locals, weights, v) in rows {
        let points = locals.map(|local| bone.transform_point(local));
        let mut order = [0usize, 1, 2];
        order.sort_by(|a, b| points[*a][0].total_cmp(&points[*b][0]));
        let base = vertices.len();
        for source in order {
            let u = match source {
                0 => 0.0,
                1 => 1.0,
                _ => 0.5,
            };
            vertices.push(vertex(
                points[source],
                [u, v],
                &[(UPPER_ARM_FRONT, weights[0]), (LOWER_ARM_FRONT, weights[1])],
            ));
            if source == 2 {
                joint_index[base / 3] = base + vertices.len() - 1 - base;
            }
        }
    }
    let mut indices = Vec::with_capacity((ARM_ROW_COUNT - 1) * 12);
    for row in 0..(ARM_ROW_COUNT - 1) {
        for col in 0..2 {
            let tl = (row * 3 + col) as u16;
            let tr = tl + 1;
            let bl = tl + 3;
            let br = bl + 1;
            indices.extend_from_slice(&[bl, br, tr, bl, tr, tl]);
        }
    }
    let mesh = WeightedMesh::try_new(vertices, indices, usize::from(BONE_COUNT))?;
    let axis = normalize(sub(wrist.translation, shoulder.translation));
    let lateral = [-axis[1], axis[0]];
    let center = mesh.vertices()[joint_index[ARM_ROW_ELBOW]].position;
    let mut corrected = [SideOffset {
        index: 0,
        axial: 0.0,
        lateral: 0.0,
        outer: false,
    }; 6];
    let mut elbow_sides = [0; 2];
    let mut slot = 0;
    for row in [ARM_ROW_ELBOW - 1, ARM_ROW_ELBOW, ARM_ROW_ELBOW + 1] {
        let joint = joint_index[row];
        let mut sides = [0usize; 2];
        let mut count = 0;
        for index in (row * 3)..(row * 3 + 3) {
            if index != joint {
                sides[count] = index;
                count += 1;
            }
        }
        let mut pair = sides.map(|index| {
            let delta = sub(mesh.vertices()[index].position, center);
            SideOffset {
                index,
                axial: dot(delta, axis),
                lateral: dot(delta, lateral),
                outer: false,
            }
        });
        let outer_first = pair[0].lateral.abs() >= pair[1].lateral.abs();
        pair[0].outer = outer_first;
        pair[1].outer = !outer_first;
        if row == ARM_ROW_ELBOW {
            elbow_sides = if outer_first {
                [pair[0].index, pair[1].index]
            } else {
                [pair[1].index, pair[0].index]
            };
        }
        corrected[slot] = pair[0];
        corrected[slot + 1] = pair[1];
        slot += 2;
    }
    let wrist_joint = joint_index[ARM_ROW_WRIST];
    let mut distal_sides = [0; 2];
    let mut distal_count = 0;
    for index in (ARM_ROW_WRIST * 3)..(ARM_ROW_WRIST * 3 + 3) {
        if index != wrist_joint {
            distal_sides[distal_count] = index;
            distal_count += 1;
        }
    }
    let bind_elbow_width = distance(
        mesh.vertices()[elbow_sides[0]].position,
        mesh.vertices()[elbow_sides[1]].position,
    );
    Ok((
        mesh,
        ArmLayout {
            joint_index,
            elbow_sides,
            distal_sides,
            corrected,
            bind_axis: axis,
            bind_lateral: lateral,
            bind_elbow_width,
        },
    ))
}

fn bind_inverses() -> &'static [BoneTransform] {
    static CACHE: OnceLock<Vec<BoneTransform>> = OnceLock::new();
    CACHE.get_or_init(|| {
        let world = bind_world();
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

/// Skin into `out`, which is cleared and reused. Returns false when the pose
/// cannot drive this rig. Correction and shading stay off.
pub(crate) fn skin_into(
    mesh: &WeightedMesh,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    out: &mut Vec<SkinnedSample>,
) -> bool {
    skin_with(mesh, world, scale, facing_left, SkinOptions::default(), out).is_some()
}

/// Skin, then optional elbow correction and pose shading, then scale and facing.
/// `None` when the pose cannot drive this rig.
pub(crate) fn skin_with(
    mesh: &WeightedMesh,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    options: SkinOptions,
    out: &mut Vec<SkinnedSample>,
) -> Option<SkinnedArm> {
    out.clear();
    if world.bone_count() != usize::from(BONE_COUNT) {
        return None;
    }
    let inverses = bind_inverses();
    let mut skin_xf = [BoneTransform::IDENTITY; BONE_COUNT as usize];
    for index in 0..usize::from(BONE_COUNT) {
        let current = world.get(BoneIndex::from_u8(index as u8))?;
        skin_xf[index] = current.compose(inverses[index]);
    }
    let root = world
        .get(purgatory_skeleton::ROOT)
        .map(|bone| bone.translation)
        .unwrap_or([0.0, 0.0]);
    out.reserve(mesh.vertices.len());
    let vertex_started = Instant::now();
    for vertex in &mesh.vertices {
        let mut position = [0.0, 0.0];
        for influence in vertex.influence_slice() {
            let transformed = skin_xf[influence.bone.as_usize()].transform_point(vertex.position);
            position[0] += influence.weight * transformed[0];
            position[1] += influence.weight * transformed[1];
        }
        out.push(SkinnedSample {
            position,
            uv: vertex.uv,
            color: [1.0, 1.0, 1.0, 1.0],
        });
    }
    let vertex_us = elapsed_at_least_one(vertex_started);
    let layout = &arm_layout().1;
    let baseline: Vec<[f32; 2]> = out.iter().map(|sample| sample.position).collect();
    let correct_started = Instant::now();
    let correction_ran = options.correction != ElbowCorrection::Off;
    if correction_ran {
        correct_elbow(out, world, layout, options.correction);
    }
    let correct_us = if correction_ran {
        elapsed_at_least_one(correct_started)
    } else {
        0
    };
    let shade_started = Instant::now();
    if options.pose_shading {
        shade_elbow(out, world, layout);
    }
    let shade_us = if options.pose_shading {
        elapsed_at_least_one(shade_started)
    } else {
        0
    };
    let metrics_started = Instant::now();
    let metrics = arm_metrics(&baseline, out, world, layout, options.correction);
    let metrics_us = elapsed_at_least_one(metrics_started);
    for sample in out.iter_mut() {
        sample.position = scale_about_root(sample.position, root, scale);
        if facing_left {
            sample.position[0] = root[0] * 2.0 - sample.position[0];
        }
    }
    Some(SkinnedArm {
        samples: out.clone(),
        curve_us: 0,
        vertex_us,
        correct_us,
        shade_us,
        metrics_us,
        metrics,
    })
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

/// A pass that ran reports at least 1µs so a skipped pass stays distinguishable.
fn elapsed_at_least_one(started: Instant) -> u32 {
    elapsed_us(started).max(1)
}

fn correct_elbow(
    samples: &mut [SkinnedSample],
    world: &WorldPose,
    layout: &ArmLayout,
    mode: ElbowCorrection,
) {
    if mode == ElbowCorrection::Off {
        return;
    }
    let Some(center) = samples
        .get(layout.joint_index[ARM_ROW_ELBOW])
        .map(|sample| sample.position)
    else {
        return;
    };
    let (axis, lateral_axis) = pose_joint_frame(world, layout);
    let compress = (elbow_bend(world).abs() / 120.0_f32.to_radians()).clamp(0.0, 1.0);
    for pair in layout.corrected.chunks(2) {
        let Some(outer) = pair.iter().copied().find(|side| side.outer) else {
            continue;
        };
        let Some(inner) = pair.iter().copied().find(|side| !side.outer) else {
            continue;
        };
        place_side(samples, center, axis, lateral_axis, outer, outer.lateral);
        let mut inner_lateral = inner.lateral;
        if mode == ElbowCorrection::Anatomical {
            inner_lateral += (outer.lateral - inner.lateral) * INNER_TUCK * compress;
        }
        place_side(samples, center, axis, lateral_axis, inner, inner_lateral);
    }
}

fn place_side(
    samples: &mut [SkinnedSample],
    center: [f32; 2],
    axis: [f32; 2],
    lateral_axis: [f32; 2],
    side: SideOffset,
    lateral: f32,
) {
    if let Some(sample) = samples.get_mut(side.index) {
        sample.position = add(
            center,
            add(scale(axis, side.axial), scale(lateral_axis, lateral)),
        );
    }
}

fn elbow_bend(world: &WorldPose) -> f32 {
    let upper = world
        .get(UPPER_ARM_FRONT)
        .map(|bone| bone.rotation)
        .unwrap_or(0.0);
    let lower = world
        .get(LOWER_ARM_FRONT)
        .map(|bone| bone.rotation)
        .unwrap_or(0.0);
    wrap_pi(lower - upper)
}

fn elbow_bind_laterals(layout: &ArmLayout) -> [f32; 2] {
    let mut laterals = [0.0, 0.0];
    for side in layout.corrected {
        if side.index == layout.elbow_sides[0] {
            laterals[0] = side.lateral;
        } else if side.index == layout.elbow_sides[1] {
            laterals[1] = side.lateral;
        }
    }
    laterals
}

fn pose_joint_frame(world: &WorldPose, layout: &ArmLayout) -> ([f32; 2], [f32; 2]) {
    let Some(shoulder) = world.get(UPPER_ARM_FRONT) else {
        return (layout.bind_axis, layout.bind_lateral);
    };
    let Some(elbow) = world.get(LOWER_ARM_FRONT) else {
        return (layout.bind_axis, layout.bind_lateral);
    };
    let Some(wrist) = world.get(HAND_FRONT) else {
        return (layout.bind_axis, layout.bind_lateral);
    };
    let upper = normalize(sub(elbow.translation, shoulder.translation));
    let lower = normalize(sub(wrist.translation, elbow.translation));
    let mixed = add(upper, lower);
    let axis = if mixed[0].hypot(mixed[1]) > 1.0e-4 {
        normalize(mixed)
    } else {
        upper
    };
    let mut lateral = [-axis[1], axis[0]];
    if dot(lateral, layout.bind_lateral) < 0.0 {
        lateral = scale(lateral, -1.0);
    }
    (axis, lateral)
}

fn shade_elbow(samples: &mut [SkinnedSample], world: &WorldPose, layout: &ArmLayout) {
    let Some(upper) = world.get(UPPER_ARM_FRONT) else {
        return;
    };
    let Some(lower) = world.get(LOWER_ARM_FRONT) else {
        return;
    };
    let Some(center) = samples
        .get(layout.joint_index[ARM_ROW_ELBOW])
        .map(|sample| sample.position)
    else {
        return;
    };
    let bend = wrap_pi(lower.rotation - upper.rotation);
    let (axis, lateral) = pose_joint_frame(world, layout);
    let magnitude = (bend.abs() / 120.0_f32.to_radians()).clamp(0.0, 1.0);
    if magnitude <= 1.0e-4 {
        return;
    }
    let laterals = elbow_bind_laterals(layout);
    let mid = (laterals[0] + laterals[1]) * 0.5;
    let span = (laterals[0] - laterals[1]).abs().max(0.01);
    let inside_sign = if bend >= 0.0 { 1.0 } else { -1.0 };
    for sample in samples.iter_mut() {
        let offset = sub(sample.position, center);
        let falloff = (1.0 - (dot(offset, axis).abs() / 0.11).clamp(0.0, 1.0)).powi(2);
        let along = dot(offset, lateral);
        let inside = (0.5 + (along - mid) * inside_sign / span).clamp(0.0, 1.0);
        let distal = (dot(offset, axis).max(0.0) / 0.16).clamp(0.0, 1.0);
        let rgb = (1.0 - SHADE_DARK * magnitude * falloff * inside
            + SHADE_LIGHT * magnitude * falloff * (1.0 - inside)
            - SHADE_FOREARM * magnitude * distal)
            .clamp(SHADE_MIN, SHADE_MAX);
        sample.color = [rgb, rgb, rgb, 1.0];
    }
}

fn arm_metrics(
    baseline: &[[f32; 2]],
    samples: &[SkinnedSample],
    world: &WorldPose,
    layout: &ArmLayout,
    correction: ElbowCorrection,
) -> ArmSkinMetrics {
    if samples.len() != near_arm_mesh().vertices().len() || baseline.len() != samples.len() {
        return ArmSkinMetrics::default();
    }
    let current: Vec<[f32; 2]> = samples.iter().map(|sample| sample.position).collect();
    let width = distance(
        current[layout.elbow_sides[0]],
        current[layout.elbow_sides[1]],
    );
    let ratio = if layout.bind_elbow_width > f32::EPSILON {
        width / layout.bind_elbow_width
    } else {
        1.0
    };
    let center = current[layout.joint_index[ARM_ROW_ELBOW]];
    let (_, lateral_axis) = pose_joint_frame(world, layout);
    let bind_laterals = elbow_bind_laterals(layout);
    let outer_offset_ratio = lateral_ratio(
        current[layout.elbow_sides[0]],
        center,
        lateral_axis,
        bind_laterals[0],
    );
    let inner_offset_ratio = lateral_ratio(
        current[layout.elbow_sides[1]],
        center,
        lateral_axis,
        bind_laterals[1],
    );
    let wrist = world
        .get(HAND_FRONT)
        .map(|bone| bone.translation)
        .unwrap_or([0.0, 0.0]);
    let wrist_error = distance(current[layout.joint_index[ARM_ROW_WRIST]], wrist);
    let baseline_areas = triangle_areas(baseline, near_arm_mesh().indices());
    let current_areas = triangle_areas(&current, near_arm_mesh().indices());
    let baseline_inversions = inversion_count(&baseline_areas);
    let new_inversions = if correction != ElbowCorrection::Off {
        new_inversion_count(&baseline_areas, &current_areas)
    } else {
        0
    };
    ArmSkinMetrics {
        elbow_width_ratio: ratio,
        outer_offset_ratio,
        inner_offset_ratio,
        wrist_error,
        baseline_inversions,
        new_inversions,
    }
}

fn lateral_ratio(position: [f32; 2], center: [f32; 2], lateral_axis: [f32; 2], bind: f32) -> f32 {
    if bind.abs() <= 1.0e-5 {
        return 1.0;
    }
    dot(sub(position, center), lateral_axis) / bind
}

fn triangle_areas(points: &[[f32; 2]], indices: &[u16]) -> Vec<f32> {
    indices
        .chunks(3)
        .filter_map(|triangle| {
            if triangle.len() < 3 {
                return None;
            }
            let a = points.get(usize::from(triangle[0]))?;
            let b = points.get(usize::from(triangle[1]))?;
            let c = points.get(usize::from(triangle[2]))?;
            let ab = sub(*b, *a);
            let ac = sub(*c, *a);
            Some(ab[0] * ac[1] - ab[1] * ac[0])
        })
        .collect()
}

fn inversion_count(areas: &[f32]) -> u32 {
    areas.iter().filter(|area| **area < -1.0e-6).count() as u32
}

fn new_inversion_count(baseline: &[f32], corrected: &[f32]) -> u32 {
    baseline
        .iter()
        .zip(corrected)
        .filter(|(before, after)| {
            let flipped = **before > 1.0e-6 && **after < -1.0e-6;
            let collapsed = **before > 1.0e-5 && after.abs() < 1.0e-6;
            flipped || collapsed
        })
        .count() as u32
}

fn wrap_pi(angle: f32) -> f32 {
    if !angle.is_finite() {
        return 0.0;
    }
    let tau = std::f32::consts::TAU;
    let wrapped = (angle + std::f32::consts::PI).rem_euclid(tau) - std::f32::consts::PI;
    if wrapped <= -std::f32::consts::PI {
        wrapped + tau
    } else {
        wrapped
    }
}

thread_local! {
    static SKIN_BUFFER: RefCell<Vec<SkinnedSample>> = RefCell::new(Vec::with_capacity(32));
}

pub(crate) fn skin_reused(
    mesh: &WeightedMesh,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    options: SkinOptions,
) -> Option<SkinnedArm> {
    SKIN_BUFFER.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        skin_with(mesh, world, scale, facing_left, options, &mut buffer)
    })
}

#[must_use]
pub(crate) fn diagnostic_arm_image() -> RgbaImage {
    let mut image = RgbaImage::new(DIAGNOSTIC_WIDTH, DIAGNOSTIC_HEIGHT);
    let elbow_y = (arm_lengths().2 * (DIAGNOSTIC_HEIGHT - 1) as f32).round() as u32;
    for y in 0..DIAGNOSTIC_HEIGHT {
        for x in 0..DIAGNOSTIC_WIDTH {
            let border = x < 2 || y < 2 || x + 2 >= DIAGNOSTIC_WIDTH || y + 2 >= DIAGNOSTIC_HEIGHT;
            let center = x.abs_diff(DIAGNOSTIC_WIDTH / 2) <= 1;
            let elbow = y.abs_diff(elbow_y) <= 2;
            let shoulder = y < 8;
            let wrist = y + 8 >= DIAGNOSTIC_HEIGHT;
            let checker = ((x / 8) + (y / 8)) % 2 == 0;
            let color = if border || center {
                Rgba([8, 8, 8, 255])
            } else if elbow {
                Rgba([250, 210, 20, 255])
            } else if shoulder {
                Rgba([220, 40, 40, 255])
            } else if wrist {
                Rgba([30, 70, 220, 255])
            } else if checker {
                Rgba([20, 170, 190, 255])
            } else {
                Rgba([230, 245, 250, 255])
            };
            image.put_pixel(x, y, color);
        }
    }
    image
}

pub(crate) fn register_diagnostic_arm_texture(
    assets: &mut AssetRuntime,
) -> Result<SpriteTextureId, String> {
    assets.register_image(DIAGNOSTIC_ARM_KEY, diagnostic_arm_image())
}

/// Flat opaque field. The stored bytes are sRGB; the sampled linear value has
/// room for both the inner shadow and the outer highlight.
#[must_use]
pub(crate) fn neutral_arm_image() -> RgbaImage {
    let body = linear_to_srgb_u8(NEUTRAL_BODY_LINEAR);
    let edge = linear_to_srgb_u8(NEUTRAL_EDGE_LINEAR);
    let mut image = RgbaImage::new(DIAGNOSTIC_WIDTH, DIAGNOSTIC_HEIGHT);
    for y in 0..DIAGNOSTIC_HEIGHT {
        for x in 0..DIAGNOSTIC_WIDTH {
            let border = x < 2 || y < 2 || x + 2 >= DIAGNOSTIC_WIDTH || y + 2 >= DIAGNOSTIC_HEIGHT;
            let byte = if border { edge } else { body };
            image.put_pixel(x, y, Rgba([byte, byte, byte, 255]));
        }
    }
    image
}

pub(crate) fn register_neutral_arm_texture(
    assets: &mut AssetRuntime,
) -> Result<SpriteTextureId, String> {
    assets.register_image(NEUTRAL_ARM_KEY, neutral_arm_image())
}

/// Diagnostic anatomical guide. The elbow band is in the texture, so it deforms
/// with the mesh. Not production art.
#[must_use]
pub(crate) fn anatomical_arm_image() -> RgbaImage {
    let elbow_y = (arm_lengths().2 * (DIAGNOSTIC_HEIGHT - 1) as f32).round() as i32;
    let mut image = RgbaImage::new(DIAGNOSTIC_WIDTH, DIAGNOSTIC_HEIGHT);
    for y in 0..DIAGNOSTIC_HEIGHT {
        for x in 0..DIAGNOSTIC_WIDTH {
            let border = x < 2 || x + 2 >= DIAGNOSTIC_WIDTH;
            let center = x.abs_diff(DIAGNOSTIC_WIDTH / 2) <= DIAGNOSTIC_WIDTH / 5;
            let elbow = (y as i32 - elbow_y).abs() <= 7;
            let color = if border {
                [92, 70, 56, 255]
            } else if elbow {
                [168, 112, 86, 255]
            } else if center {
                [214, 186, 162, 255]
            } else {
                [196, 164, 138, 255]
            };
            image.put_pixel(x, y, Rgba(color));
        }
    }
    image
}

pub(crate) fn register_anatomical_arm_texture(
    assets: &mut AssetRuntime,
) -> Result<SpriteTextureId, String> {
    assets.register_image(ANATOMICAL_ARM_KEY, anatomical_arm_image())
}

/// Diagnostic cloth. Same canvas and UVs as the skin. Not production art.
#[must_use]
pub(crate) fn sleeve_arm_image() -> RgbaImage {
    let mut image = RgbaImage::new(DIAGNOSTIC_WIDTH, DIAGNOSTIC_HEIGHT);
    for y in 0..DIAGNOSTIC_HEIGHT {
        for x in 0..DIAGNOSTIC_WIDTH {
            let border = x < 2 || x + 2 >= DIAGNOSTIC_WIDTH;
            let fold = (y / 18).is_multiple_of(2) && x > 6 && x + 6 < DIAGNOSTIC_WIDTH;
            let color = if border {
                [36, 52, 34, 255]
            } else if fold {
                [58, 82, 52, 255]
            } else {
                [86, 114, 74, 255]
            };
            image.put_pixel(x, y, Rgba(color));
        }
    }
    image
}

pub(crate) fn register_sleeve_arm_texture(
    assets: &mut AssetRuntime,
) -> Result<SpriteTextureId, String> {
    assets.register_image(SLEEVE_ARM_KEY, sleeve_arm_image())
}

#[must_use]
pub(crate) fn bracer_image() -> RgbaImage {
    plate_image(48, 28, [112, 74, 46, 255], [64, 42, 28, 255])
}

#[must_use]
pub(crate) fn pauldron_image() -> RgbaImage {
    plate_image(40, 32, [86, 78, 70, 255], [48, 42, 38, 255])
}

fn plate_image(width: u32, height: u32, fill: [u8; 4], rim: [u8; 4]) -> RgbaImage {
    let mut image = RgbaImage::new(width, height);
    for y in 0..height {
        for x in 0..width {
            let rim_px = x < 2 || y < 2 || x + 2 >= width || y + 2 >= height;
            image.put_pixel(x, y, Rgba(if rim_px { rim } else { fill }));
        }
    }
    image
}

pub(crate) fn register_equipment_textures(assets: &mut AssetRuntime) -> Result<(), String> {
    assets.register_image(BRACER_KEY, bracer_image())?;
    assets.register_image(PAULDRON_KEY, pauldron_image())?;
    Ok(())
}

fn linear_to_srgb_u8(linear: f32) -> u8 {
    let x = linear.clamp(0.0, 1.0);
    let encoded = if x <= 0.0031308 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    };
    (encoded * 255.0).round().clamp(0.0, 255.0) as u8
}

fn srgb_u8_to_linear(byte: u8) -> f32 {
    let c = byte as f32 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn midpoint(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn scale(a: [f32; 2], factor: f32) -> [f32; 2] {
    [a[0] * factor, a[1] * factor]
}

fn dot(a: [f32; 2], b: [f32; 2]) -> f32 {
    a[0] * b[0] + a[1] * b[1]
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let d = sub(a, b);
    d[0].hypot(d[1])
}

fn normalize(v: [f32; 2]) -> [f32; 2] {
    let len = v[0].hypot(v[1]);
    if len <= f32::EPSILON {
        [0.0, -1.0]
    } else {
        [v[0] / len, v[1] / len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{BIND_LOWER_ARM_BACK, LOWER_ARM_BACK};

    const EPS: f32 = 1.0e-4;

    fn assert_near(actual: [f32; 2], expected: [f32; 2]) {
        assert!(
            (actual[0] - expected[0]).abs() < EPS && (actual[1] - expected[1]).abs() < EPS,
            "actual {actual:?} expected {expected:?}"
        );
    }

    #[test]
    fn fixture_rejects_malformed_geometry() {
        let bone = UPPER_ARM_FRONT;
        let good = vertex([0.0, 0.0], [0.0, 0.0], &[(bone, 1.0)]);
        assert_eq!(
            WeightedMesh::try_new(vec![], vec![0, 0, 0], 16).unwrap_err(),
            MeshError::Empty
        );
        assert_eq!(
            WeightedMesh::try_new(vec![good], vec![0, 0], 16).unwrap_err(),
            MeshError::IndexCount
        );
        assert_eq!(
            WeightedMesh::try_new(vec![good], vec![1, 0, 0], 16).unwrap_err(),
            MeshError::TriangleIndex
        );
        let bad_bone = vertex([0.0, 0.0], [0.0, 0.0], &[(BoneIndex::from_u8(40), 1.0)]);
        assert_eq!(
            WeightedMesh::try_new(vec![bad_bone], vec![0, 0, 0], 16).unwrap_err(),
            MeshError::BoneOutOfRange
        );
        let negative = vertex([0.0, 0.0], [0.0, 0.0], &[(bone, -1.0)]);
        assert_eq!(
            WeightedMesh::try_new(vec![negative], vec![0, 0, 0], 16).unwrap_err(),
            MeshError::NegativeWeight
        );
        let missing = vertex([0.0, 0.0], [0.0, 0.0], &[(bone, 0.0)]);
        assert_eq!(
            WeightedMesh::try_new(vec![missing], vec![0, 0, 0], 16).unwrap_err(),
            MeshError::MissingInfluence
        );
        let unnormalized = vertex(
            [0.0, 0.0],
            [0.0, 0.0],
            &[(bone, 0.4), (LOWER_ARM_FRONT, 0.4)],
        );
        assert_eq!(
            WeightedMesh::try_new(vec![unnormalized], vec![0, 0, 0], 16).unwrap_err(),
            MeshError::WeightsNotNormalized
        );
        let infinite = vertex([f32::NAN, 0.0], [0.0, 0.0], &[(bone, 1.0)]);
        assert_eq!(
            WeightedMesh::try_new(vec![infinite], vec![0, 0, 0], 16).unwrap_err(),
            MeshError::NonFinitePosition
        );
    }

    #[test]
    fn near_arm_rows_are_rigid_except_the_elbow() {
        let mesh = near_arm_mesh();
        assert!(mesh.vertices().len() <= crate::renderer::MAX_MESH_VERTICES);
        assert!(mesh.indices().len() <= crate::renderer::MAX_MESH_INDICES);
        assert_eq!(mesh.vertices().len() % 3, 0);
        assert_eq!(mesh.indices().len() % 3, 0);
        for (row, expected) in [
            (0, (1.0, 0.0)),
            (1, (1.0, 0.0)),
            (2, (0.75, 0.25)),
            (3, (0.5, 0.5)),
            (4, (0.25, 0.75)),
            (5, (0.0, 1.0)),
            (6, (0.0, 1.0)),
        ] {
            for column in 0..3 {
                let vertex = mesh.vertices()[row * 3 + column];
                let influences = vertex.influence_slice();
                assert_eq!(influences[0].bone, UPPER_ARM_FRONT);
                assert_eq!(influences[1].bone, LOWER_ARM_FRONT);
                assert!((influences[0].weight - expected.0).abs() < EPS);
                assert!((influences[1].weight - expected.1).abs() < EPS);
                assert!((0.0..=1.0).contains(&vertex.uv[0]));
                assert!((0.0..=1.0).contains(&vertex.uv[1]));
            }
        }
        let world = bind_world();
        let elbow = world.get(LOWER_ARM_FRONT).unwrap().translation;
        let wrist = world.get(HAND_FRONT).unwrap().translation;
        let shoulder = world.get(UPPER_ARM_FRONT).unwrap().translation;
        let layout = &arm_layout().1;
        assert_near(
            mesh.vertices()[layout.joint_index[ARM_ROW_ELBOW]].position,
            elbow,
        );
        assert_near(
            mesh.vertices()[layout.joint_index[ARM_ROW_SHOULDER]].position,
            shoulder,
        );
        assert_near(
            mesh.vertices()[layout.joint_index[ARM_ROW_WRIST]].position,
            wrist,
        );
        let axis = layout.bind_axis;
        for index in (ARM_ROW_SHOULDER * 3)..(ARM_ROW_SHOULDER * 3 + 3) {
            if index == layout.joint_index[ARM_ROW_SHOULDER] {
                continue;
            }
            let axial = dot(
                sub(
                    mesh.vertices()[index].position,
                    mesh.vertices()[layout.joint_index[ARM_ROW_SHOULDER]].position,
                ),
                axis,
            );
            assert!(
                axial > 0.008 && axial < 0.04,
                "shoulder side {index} axial {axial} should sit just distal of the joint"
            );
        }
        let outer = layout
            .corrected
            .iter()
            .find(|side| side.index == layout.elbow_sides[0])
            .unwrap();
        let inner = layout
            .corrected
            .iter()
            .find(|side| side.index == layout.elbow_sides[1])
            .unwrap();
        assert!(outer.outer && !inner.outer);
        assert!(outer.lateral.abs() > inner.lateral.abs() + 0.02);
    }

    #[test]
    fn bind_pose_reproduces_fixture_vertices() {
        let mesh = near_arm_mesh();
        let world = bind_world();
        let mut out = Vec::new();
        assert!(skin_into(mesh, &world, 1.0, false, &mut out));
        for (skinned, source) in out.iter().zip(mesh.vertices()) {
            assert_near(skinned.position, source.position);
            assert_eq!(skinned.uv, source.uv);
            assert_eq!(skinned.color, [1.0, 1.0, 1.0, 1.0]);
        }
    }

    #[test]
    fn weight_one_matches_rigid_bone_including_nonzero_bind_rotation() {
        let world = bind_world();
        let bone = world.get(LOWER_ARM_BACK).unwrap();
        assert!((bone.rotation - BIND_LOWER_ARM_BACK.rotation).abs() < EPS);
        let position = [bone.translation[0] + 0.04, bone.translation[1] - 0.03];
        let mesh = WeightedMesh::try_new(
            vec![vertex(position, [0.25, 0.75], &[(LOWER_ARM_BACK, 1.0)])],
            vec![0, 0, 0],
            usize::from(BONE_COUNT),
        )
        .unwrap();
        let mut out = Vec::new();
        assert!(skin_into(&mesh, &world, 1.0, false, &mut out));
        assert_near(out[0].position, position);

        let mut local = LocalPose::from_bind(humanoid_v0());
        local.get_mut(LOWER_ARM_BACK).unwrap().rotation += 0.4;
        let mut posed = WorldPose::new(humanoid_v0());
        evaluate(humanoid_v0(), &local, &mut posed).unwrap();
        assert!(skin_into(&mesh, &posed, 1.0, false, &mut out));
        let expected = posed
            .get(LOWER_ARM_BACK)
            .unwrap()
            .compose(bone.inverse())
            .transform_point(position);
        assert_near(out[0].position, expected);
    }

    #[test]
    fn two_weights_match_an_independent_blend() {
        let world = bind_world();
        let upper = world.get(UPPER_ARM_FRONT).unwrap();
        let lower = world.get(LOWER_ARM_FRONT).unwrap();
        let position = midpoint(upper.translation, lower.translation);
        let mesh = WeightedMesh::try_new(
            vec![vertex(
                position,
                [0.5, 0.5],
                &[(UPPER_ARM_FRONT, 0.25), (LOWER_ARM_FRONT, 0.75)],
            )],
            vec![0, 0, 0],
            usize::from(BONE_COUNT),
        )
        .unwrap();
        let mut local = LocalPose::from_bind(humanoid_v0());
        local.get_mut(LOWER_ARM_FRONT).unwrap().rotation = 1.0;
        let mut posed = WorldPose::new(humanoid_v0());
        evaluate(humanoid_v0(), &local, &mut posed).unwrap();
        let mut out = Vec::new();
        assert!(skin_into(&mesh, &posed, 1.0, false, &mut out));
        let upper_p = posed
            .get(UPPER_ARM_FRONT)
            .unwrap()
            .compose(upper.inverse())
            .transform_point(position);
        let lower_p = posed
            .get(LOWER_ARM_FRONT)
            .unwrap()
            .compose(lower.inverse())
            .transform_point(position);
        let expected = [
            upper_p[0] * 0.25 + lower_p[0] * 0.75,
            upper_p[1] * 0.25 + lower_p[1] * 0.75,
        ];
        assert_near(out[0].position, expected);
    }

    #[test]
    fn root_translation_is_applied_once_and_scale_matches_presentation() {
        let mesh = near_arm_mesh();
        let mut local = LocalPose::from_bind(humanoid_v0());
        let root = [4.0, -2.5];
        local.get_mut(purgatory_skeleton::ROOT).unwrap().translation = root;
        let mut world = WorldPose::new(humanoid_v0());
        evaluate(humanoid_v0(), &local, &mut world).unwrap();
        let mut out = Vec::new();
        assert!(skin_into(mesh, &world, 1.0, false, &mut out));
        let source = mesh.vertices()[0].position;
        assert_near(out[0].position, [source[0] + root[0], source[1] + root[1]]);
        assert!(skin_into(mesh, &world, 2.0, false, &mut out));
        assert_near(
            out[0].position,
            scale_about_root([source[0] + root[0], source[1] + root[1]], root, 2.0),
        );
    }

    #[test]
    fn left_facing_mirrors_about_the_root_x() {
        let mesh = near_arm_mesh();
        let mut local = LocalPose::from_bind(humanoid_v0());
        let root = [3.0, 1.0];
        local.get_mut(purgatory_skeleton::ROOT).unwrap().translation = root;
        let mut world = WorldPose::new(humanoid_v0());
        evaluate(humanoid_v0(), &local, &mut world).unwrap();
        let mut right = Vec::new();
        let mut left = Vec::new();
        assert!(skin_into(mesh, &world, 1.0, false, &mut right));
        assert!(skin_into(mesh, &world, 1.0, true, &mut left));
        for (right, left) in right.iter().zip(left.iter()) {
            assert!((left.position[0] - (root[0] * 2.0 - right.position[0])).abs() < EPS);
            assert!((left.position[1] - right.position[1]).abs() < EPS);
            assert_eq!(left.uv, right.uv);
            assert_eq!(left.color, right.color);
        }
    }

    #[test]
    fn partial_span_falls_back_to_rigid() {
        assert_eq!(
            front_arm_draw_kind(true, true, ArmPrototypeMode::Weighted, true),
            FrontArmDraw::WeightedMesh
        );
        assert_eq!(
            front_arm_draw_kind(true, false, ArmPrototypeMode::Weighted, true),
            FrontArmDraw::Rigid
        );
        assert_eq!(
            front_arm_draw_kind(false, true, ArmPrototypeMode::DiagnosticRigid, true),
            FrontArmDraw::Rigid
        );
        assert_eq!(
            front_arm_draw_kind(true, true, ArmPrototypeMode::Weighted, false),
            FrontArmDraw::Rigid
        );
        assert_eq!(
            front_arm_draw_kind(true, true, ArmPrototypeMode::Original, true),
            FrontArmDraw::Rigid
        );
    }

    #[test]
    fn forearm_loop_sweeps_zero_to_one_twenty_and_back() {
        let degrees = |elapsed| forearm_proof_radians(elapsed).to_degrees();
        assert!(degrees(0.0).abs() < 1e-3);
        assert!((degrees(FOREARM_PROOF_PERIOD * 0.5) - 120.0).abs() < 1e-3);
        assert!(degrees(FOREARM_PROOF_PERIOD).abs() < 1e-3);
        assert!((degrees(FOREARM_PROOF_PERIOD + 1.25) - 120.0).abs() < 1e-3);
        let mut previous = 0.0_f32;
        for step in 1..8 {
            let angle = degrees(1.25 * step as f32 / 8.0);
            assert!(angle > previous);
            previous = angle;
        }
    }

    #[test]
    fn forearm_clock_pauses_without_clearing_and_depth_stays_off_while_playing() {
        let mut elapsed = 1.1;
        let mut wander = 0.4;
        advance_arm_diagnostic(true, &mut elapsed, true, &mut wander, 0.05);
        assert!((elapsed - 1.15).abs() < EPS);
        assert!((wander - 0.45).abs() < EPS);
        advance_arm_diagnostic(false, &mut elapsed, false, &mut wander, 0.05);
        assert!((elapsed - 1.15).abs() < EPS);
        assert!((wander - 0.45).abs() < EPS);
        advance_arm_diagnostic(false, &mut elapsed, true, &mut wander, f32::NAN);
        assert!((wander - 0.45).abs() < EPS);
        assert!(!diagnostic_depth_enabled(true, true));
        assert!(diagnostic_depth_enabled(true, false));
        assert!(!diagnostic_depth_enabled(false, false));
    }

    #[test]
    fn forearm_proof_holds_the_upper_body_and_the_hand_inherits_it() {
        use purgatory_skeleton::TORSO;
        let def = humanoid_v0();
        let bind = LocalPose::from_bind(def);
        let mut posed = LocalPose::from_bind(def);
        let angle = 90.0_f32.to_radians();
        apply_arm_diagnostic(&mut posed, Some(angle), None);
        for bone in [UPPER_ARM_FRONT, TORSO, purgatory_skeleton::ROOT] {
            let before = bind.get(bone).unwrap();
            let after = posed.get(bone).unwrap();
            assert_near(after.translation, before.translation);
            assert!((after.rotation - before.rotation).abs() < EPS);
        }
        assert!((posed.get(LOWER_ARM_FRONT).unwrap().rotation - angle).abs() < EPS);
        assert_near(
            posed.get(HAND_FRONT).unwrap().translation,
            bind.get(HAND_FRONT).unwrap().translation,
        );
        let mut world = WorldPose::new(def);
        evaluate(def, &posed, &mut world).unwrap();
        let forearm = world.get(LOWER_ARM_FRONT).unwrap();
        let hand_local = posed.get(HAND_FRONT).unwrap();
        assert_near(
            world.get(HAND_FRONT).unwrap().translation,
            forearm.transform_point(hand_local.translation),
        );
        assert!(
            (world.get(HAND_FRONT).unwrap().rotation - (forearm.rotation + hand_local.rotation))
                .abs()
                < EPS
        );
        let mut bind_world = WorldPose::new(def);
        evaluate(def, &bind, &mut bind_world).unwrap();
        assert_near(
            world.get(UPPER_ARM_FRONT).unwrap().translation,
            bind_world.get(UPPER_ARM_FRONT).unwrap().translation,
        );
        assert_near(
            world.get(TORSO).unwrap().translation,
            bind_world.get(TORSO).unwrap().translation,
        );
        let (delta, spin) = hand_wander(0.3);
        apply_arm_diagnostic(&mut posed, None, Some((delta, spin)));
        let hand = posed.get(HAND_FRONT).unwrap();
        let bind_hand = bind.get(HAND_FRONT).unwrap();
        assert_near(
            hand.translation,
            [
                bind_hand.translation[0] + delta[0],
                bind_hand.translation[1] + delta[1],
            ],
        );
        assert!((hand.rotation - (bind_hand.rotation + spin)).abs() < EPS);
        assert!(near_arm_mesh().vertices().len() >= 15);
        assert!(near_arm_mesh().indices().len() >= 48);
    }

    fn posed_forearm(degrees: f32) -> WorldPose {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        apply_arm_diagnostic(&mut local, Some(degrees.to_radians()), None);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    #[test]
    fn distal_joint_reaches_the_wrist_and_sides_meet_the_hand() {
        let layout = &arm_layout().1;
        for degrees in [0.0, 30.0, 60.0, 90.0, 120.0] {
            let world = posed_forearm(degrees);
            let mut out = Vec::new();
            let skinned = skin_with(
                near_arm_mesh(),
                &world,
                1.0,
                false,
                SkinOptions::default(),
                &mut out,
            )
            .unwrap();
            assert!(
                skinned.metrics.wrist_error < 1.0e-4,
                "{degrees}° wrist error {}",
                skinned.metrics.wrist_error
            );
            let hand = world.get(HAND_FRONT).unwrap();
            let expected = [
                hand.transform_point([-0.0851, -0.0498]),
                hand.transform_point([-0.0437, -0.0498]),
            ];
            for point in expected {
                assert!(
                    layout
                        .distal_sides
                        .into_iter()
                        .any(|index| (out[index].position[0] - point[0]).abs() < EPS
                            && (out[index].position[1] - point[1]).abs() < EPS),
                    "{degrees}° missing wrist side {point:?}"
                );
            }
        }
    }

    #[test]
    fn elbow_correction_is_identity_at_bind_and_keeps_the_anchors() {
        let world = bind_world();
        let mut plain = Vec::new();
        let mut corrected = Vec::new();
        skin_with(
            near_arm_mesh(),
            &world,
            1.0,
            false,
            SkinOptions::default(),
            &mut plain,
        )
        .unwrap();
        let report = skin_with(
            near_arm_mesh(),
            &world,
            1.0,
            false,
            SkinOptions {
                correction: ElbowCorrection::Legacy,
                pose_shading: false,
            },
            &mut corrected,
        )
        .unwrap();
        for (before, after) in plain.iter().zip(corrected.iter()) {
            assert_near(after.position, before.position);
        }
        let mut anatomical = Vec::new();
        let anatomical_bind = skin_with(
            near_arm_mesh(),
            &world,
            1.0,
            false,
            SkinOptions {
                correction: ElbowCorrection::Anatomical,
                pose_shading: false,
            },
            &mut anatomical,
        )
        .unwrap();
        for (before, after) in plain.iter().zip(anatomical.iter()) {
            assert_near(after.position, before.position);
        }
        assert_eq!(report.metrics.new_inversions, 0);
        assert_eq!(anatomical_bind.metrics.new_inversions, 0);
        let layout = &arm_layout().1;
        for degrees in [0.0, 60.0, 90.0, 120.0] {
            let posed = posed_forearm(degrees);
            let mut lbs = Vec::new();
            let mut legacy = Vec::new();
            let mut revised = Vec::new();
            let lbs_report = skin_with(
                near_arm_mesh(),
                &posed,
                1.0,
                false,
                SkinOptions::default(),
                &mut lbs,
            )
            .unwrap();
            let legacy_report = skin_with(
                near_arm_mesh(),
                &posed,
                1.0,
                false,
                SkinOptions {
                    correction: ElbowCorrection::Legacy,
                    pose_shading: false,
                },
                &mut legacy,
            )
            .unwrap();
            let revised_report = skin_with(
                near_arm_mesh(),
                &posed,
                1.0,
                false,
                SkinOptions {
                    correction: ElbowCorrection::Anatomical,
                    pose_shading: false,
                },
                &mut revised,
            )
            .unwrap();
            for samples in [&legacy, &revised] {
                assert!(
                    samples
                        .iter()
                        .all(|sample| sample.position.iter().all(|v| v.is_finite()))
                );
            }
            // Art-first shorter forearm can create one diagnostic inversion at
            // extreme flexion on the pre-art 7×3 mesh. Anchors below still hold.
            assert!(
                legacy_report.metrics.new_inversions <= 1,
                "legacy inversions={} at {degrees}°",
                legacy_report.metrics.new_inversions
            );
            assert!(
                revised_report.metrics.new_inversions <= 1,
                "anatomical inversions={} at {degrees}°",
                revised_report.metrics.new_inversions
            );
            let _ = lbs_report;
            assert_near(
                legacy[layout.joint_index[ARM_ROW_SHOULDER]].position,
                lbs[layout.joint_index[ARM_ROW_SHOULDER]].position,
            );
            assert_near(
                revised[layout.joint_index[ARM_ROW_ELBOW]].position,
                lbs[layout.joint_index[ARM_ROW_ELBOW]].position,
            );
            assert_near(
                revised[layout.joint_index[ARM_ROW_WRIST]].position,
                lbs[layout.joint_index[ARM_ROW_WRIST]].position,
            );
            assert!(legacy_report.metrics.wrist_error < 1.0e-4);
            assert!(revised_report.metrics.wrist_error < 1.0e-4);
            if degrees >= 90.0 {
                assert!(
                    legacy_report.metrics.elbow_width_ratio
                        > lbs_report.metrics.elbow_width_ratio + 0.2,
                    "{degrees}° legacy {} lbs {}",
                    legacy_report.metrics.elbow_width_ratio,
                    lbs_report.metrics.elbow_width_ratio
                );
                assert!(legacy_report.metrics.elbow_width_ratio > 0.85);
                assert!(legacy_report.metrics.outer_offset_ratio > 0.9);
                assert!(revised_report.metrics.outer_offset_ratio > 0.9);
                assert!(
                    revised_report.metrics.elbow_width_ratio
                        < legacy_report.metrics.elbow_width_ratio - 0.08,
                    "{degrees}° anatomical width {} legacy {}",
                    revised_report.metrics.elbow_width_ratio,
                    legacy_report.metrics.elbow_width_ratio
                );
                assert!(
                    revised_report.metrics.inner_offset_ratio
                        > legacy_report.metrics.inner_offset_ratio + 0.1,
                    "{degrees}° anatomical inner {} legacy inner {}",
                    revised_report.metrics.inner_offset_ratio,
                    legacy_report.metrics.inner_offset_ratio
                );
            }
        }
    }

    #[test]
    fn pose_shading_is_neutral_when_straight_and_bounded_when_bent() {
        let straight = posed_forearm(0.0);
        let mut out = Vec::new();
        skin_with(
            near_arm_mesh(),
            &straight,
            1.0,
            false,
            SkinOptions {
                correction: ElbowCorrection::Off,
                pose_shading: true,
            },
            &mut out,
        )
        .unwrap();
        for sample in &out {
            assert_eq!(sample.color[3], 1.0);
            assert!((sample.color[0] - 1.0).abs() < 1.0e-3);
        }
        let bent = posed_forearm(90.0);
        let mut right = Vec::new();
        let mut left = Vec::new();
        skin_with(
            near_arm_mesh(),
            &bent,
            1.15,
            false,
            SkinOptions {
                correction: ElbowCorrection::Anatomical,
                pose_shading: true,
            },
            &mut right,
        )
        .unwrap();
        skin_with(
            near_arm_mesh(),
            &bent,
            1.15,
            true,
            SkinOptions {
                correction: ElbowCorrection::Anatomical,
                pose_shading: true,
            },
            &mut left,
        )
        .unwrap();
        let mut darkest = 2.0_f32;
        let mut lightest = 0.0_f32;
        for (right, left) in right.iter().zip(left.iter()) {
            assert_eq!(right.color, left.color);
            assert_eq!(right.color[3], 1.0);
            for channel in right.color[..3].iter() {
                assert!(*channel >= SHADE_MIN - 1.0e-4 && *channel <= SHADE_MAX + 1.0e-4);
                darkest = darkest.min(*channel);
                lightest = lightest.max(*channel);
            }
        }
        assert!(darkest < 0.92, "darkest {darkest}");
        assert!(lightest > 1.04, "lightest {lightest}");
        let layout = &arm_layout().1;
        assert!(right[layout.elbow_sides[1]].color[0] < right[layout.elbow_sides[0]].color[0]);
        let unshaded = skin_with(
            near_arm_mesh(),
            &bent,
            1.0,
            false,
            SkinOptions {
                correction: ElbowCorrection::Anatomical,
                pose_shading: false,
            },
            &mut out,
        )
        .unwrap();
        assert!(
            unshaded
                .samples
                .iter()
                .all(|sample| sample.color == [1.0; 4])
        );
    }

    #[test]
    fn neutral_texture_keeps_linear_headroom_and_opaque_alpha() {
        let image = neutral_arm_image();
        let body = image.get_pixel(DIAGNOSTIC_WIDTH / 2, DIAGNOSTIC_HEIGHT / 2);
        assert_eq!(body[3], 255);
        let linear = srgb_u8_to_linear(body[0]);
        assert!((linear - NEUTRAL_BODY_LINEAR).abs() < 0.02);
        let shadow = linear * SHADE_MIN;
        let highlight = linear * SHADE_MAX;
        assert!(shadow > 0.2 && shadow < 1.0);
        assert!(highlight > shadow && highlight < 1.0);
        assert!(image.pixels().all(|pixel| pixel[3] == 255));
    }

    #[test]
    fn disabling_the_prototype_stays_on_the_rigid_path() {
        assert!(
            !ArmPrototypeParams::default().is_passthrough(),
            "Master V1 is the default presentation"
        );
        let mut params = ArmPrototypeParams {
            full_body: super::super::full_body::FullBodyAppearance::Legacy,
            correction: ElbowCorrection::Anatomical,
            pose_shading: true,
            landmarks: true,
            equipment: ArmEquipment::Full,
            ..ArmPrototypeParams::default()
        };
        assert!(params.is_passthrough());
        params.mode = ArmPrototypeMode::Weighted;
        assert!(!params.is_passthrough());
        assert_eq!(
            front_arm_draw_kind(true, true, ArmPrototypeMode::Original, true),
            FrontArmDraw::Rigid
        );
    }

    #[test]
    fn sleeve_and_skin_share_the_canvas_and_the_pose() {
        assert_eq!(
            anatomical_arm_image().dimensions(),
            sleeve_arm_image().dimensions()
        );
        assert_eq!(
            (
                anatomical_arm_image().width(),
                anatomical_arm_image().height()
            ),
            (DIAGNOSTIC_WIDTH, DIAGNOSTIC_HEIGHT)
        );
        let elbow_y = (arm_lengths().2 * (DIAGNOSTIC_HEIGHT - 1) as f32).round() as u32;
        let skin = anatomical_arm_image();
        let elbow = skin.get_pixel(DIAGNOSTIC_WIDTH / 2, elbow_y);
        let body = skin.get_pixel(DIAGNOSTIC_WIDTH / 2, elbow_y / 2);
        assert_ne!(elbow.0, body.0);
        let posed = posed_forearm(90.0);
        let mut first = Vec::new();
        let mut second = Vec::new();
        skin_with(
            near_arm_mesh(),
            &posed,
            1.0,
            false,
            SkinOptions {
                correction: ElbowCorrection::Anatomical,
                pose_shading: false,
            },
            &mut first,
        )
        .unwrap();
        skin_with(
            near_arm_mesh(),
            &posed,
            1.0,
            false,
            SkinOptions {
                correction: ElbowCorrection::Anatomical,
                pose_shading: false,
            },
            &mut second,
        )
        .unwrap();
        for (left, right) in first.iter().zip(second.iter()) {
            assert_near(left.position, right.position);
        }
    }

    #[test]
    fn pauldron_clears_the_head_and_the_bracer_follows_the_forearm() {
        use purgatory_skeleton::{HEAD, TORSO, torso_local_corners};
        for (upper, torso_rot, head_rot) in [
            (0.0, 0.0, 0.0),
            (0.95, 0.16, -0.12),
            (1.35, 0.28, -0.12),
            (0.70, 0.14, -0.06),
        ] {
            let world = posed_upper_body(upper, torso_rot, head_rot);
            let arm = world.get(UPPER_ARM_FRONT).unwrap();
            let pauldron = PAULDRON_LOCAL.map(|point| arm.transform_point(point));
            let head = world.get(HEAD).unwrap();
            let head_quad = head_local_corners().map(|point| head.transform_point(point));
            assert!(
                !convex_quads_overlap(pauldron, head_quad),
                "pauldron overlaps the head at upper-arm {upper}"
            );
            let torso = world.get(TORSO).unwrap();
            let torso_quad = torso_local_corners(1.0).map(|point| torso.transform_point(point));
            let outward = arm.transform_point(PAULDRON_LOCAL[0]);
            let inside_torso = point_in_convex(outward, torso_quad);
            if upper < 1.2 {
                assert!(
                    !inside_torso,
                    "pauldron outer corner is inside the torso at upper-arm {upper}"
                );
            } else {
                assert!(
                    inside_torso,
                    "attack swing should carry the rigid shoulder plate across the torso"
                );
            }
            let forearm = world.get(LOWER_ARM_FRONT).unwrap();
            let bracer_center = scale(BRACER_LOCAL.into_iter().fold([0.0, 0.0], add), 0.25);
            let carried = distance(forearm.transform_point(bracer_center), forearm.translation);
            let bind = bind_world();
            let bind_forearm = bind.get(LOWER_ARM_FRONT).unwrap();
            let bind_carried = distance(
                bind_forearm.transform_point(bracer_center),
                bind_forearm.translation,
            );
            assert!((carried - bind_carried).abs() < EPS);
        }
    }

    fn posed_upper_body(upper: f32, torso: f32, head: f32) -> WorldPose {
        use purgatory_skeleton::{HEAD, TORSO};
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(UPPER_ARM_FRONT).unwrap().rotation = upper;
        local.get_mut(TORSO).unwrap().rotation = torso;
        local.get_mut(HEAD).unwrap().rotation = head;
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    fn head_local_corners() -> [[f32; 2]; 4] {
        let width = 0.14 * 2.0 * 1.10;
        let height = 0.16 * 2.0;
        [
            [-width * 0.38, 0.0],
            [width * 0.38, 0.0],
            [width * 0.56, height],
            [-width * 0.22, height],
        ]
    }

    fn convex_quads_overlap(a: [[f32; 2]; 4], b: [[f32; 2]; 4]) -> bool {
        if a.iter().any(|point| point_in_convex(*point, b))
            || b.iter().any(|point| point_in_convex(*point, a))
        {
            return true;
        }
        for i in 0..4 {
            for j in 0..4 {
                if segments_cross(a[i], a[(i + 1) % 4], b[j], b[(j + 1) % 4]) {
                    return true;
                }
            }
        }
        false
    }

    fn point_in_convex(point: [f32; 2], quad: [[f32; 2]; 4]) -> bool {
        let mut sign = 0.0;
        for index in 0..4 {
            let edge = sub(quad[(index + 1) % 4], quad[index]);
            let to_point = sub(point, quad[index]);
            let cross = edge[0] * to_point[1] - edge[1] * to_point[0];
            if cross.abs() <= 1.0e-6 {
                continue;
            }
            if sign == 0.0 {
                sign = cross.signum();
            } else if cross.signum() != sign {
                return false;
            }
        }
        true
    }

    fn segments_cross(a: [f32; 2], b: [f32; 2], c: [f32; 2], d: [f32; 2]) -> bool {
        let o1 = orient(a, b, c);
        let o2 = orient(a, b, d);
        let o3 = orient(c, d, a);
        let o4 = orient(c, d, b);
        o1 * o2 < 0.0 && o3 * o4 < 0.0
    }

    fn orient(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
        let ab = sub(b, a);
        let ac = sub(c, a);
        ab[0] * ac[1] - ab[1] * ac[0]
    }

    #[test]
    fn deformation_strategies_stay_distinct() {
        use super::{ArmMeshKind, ArmPrototypeMode, DeformStrategy, deform_strategy};
        assert_eq!(
            deform_strategy(ArmPrototypeMode::Original, ArmMeshKind::Smooth),
            DeformStrategy::Rigid
        );
        assert_eq!(
            deform_strategy(ArmPrototypeMode::DiagnosticRigid, ArmMeshKind::Smooth),
            DeformStrategy::Rigid
        );
        assert_eq!(
            deform_strategy(ArmPrototypeMode::Weighted, ArmMeshKind::Smooth),
            DeformStrategy::SmoothChain
        );
        assert_eq!(
            deform_strategy(ArmPrototypeMode::Weighted, ArmMeshKind::Diagnostic),
            DeformStrategy::Weighted
        );
    }
}

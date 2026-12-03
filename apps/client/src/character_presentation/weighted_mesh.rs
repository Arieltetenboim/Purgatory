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
//!
//! Depth projection can change a child joint distance without a bone scale.
//! A depth-enabled pose can compress this mesh. That is a prototype limitation.

use std::cell::RefCell;
use std::sync::OnceLock;

use image::{Rgba, RgbaImage};
use purgatory_skeleton::{
    BIND_HAND_FRONT, BIND_LOWER_ARM_FRONT, BONE_COUNT, BoneIndex, BoneTransform, HAND_FRONT,
    LOWER_ARM_FRONT, LocalPose, UPPER_ARM_FRONT, WorldPose, evaluate, humanoid_v0,
};

use crate::asset_runtime::AssetRuntime;
use crate::renderer::SpriteTextureId;
use crate::skeleton_debug::scale_about_root;

pub(crate) const MAX_INFLUENCES: usize = 4;
const WEIGHT_EPSILON: f32 = 1.0e-3;
const ARM_HALF_WIDTH: f32 = 0.05;
pub(crate) const DIAGNOSTIC_ARM_KEY: &str = "dev.weighted_arm.diagnostic";
const DIAGNOSTIC_WIDTH: u32 = 64;
const DIAGNOSTIC_HEIGHT: u32 = 160;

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

#[derive(Clone, Copy, Debug)]
pub(crate) struct ArmPrototypeParams {
    pub mode: ArmPrototypeMode,
    pub wireframe: bool,
    pub elbow: ElbowInspect,
    /// Playing forearm-loop angle. `None` leaves the manual elbow inspect in charge.
    pub forearm_radians: Option<f32>,
    pub hand_wander: Option<([f32; 2], f32)>,
    pub depth_sample: bool,
    pub diagnostic: Option<SpriteTextureId>,
    pub quad_budget: usize,
}

impl Default for ArmPrototypeParams {
    fn default() -> Self {
        Self {
            mode: ArmPrototypeMode::Original,
            wireframe: false,
            elbow: ElbowInspect::Off,
            forearm_radians: None,
            hand_wander: None,
            depth_sample: false,
            diagnostic: None,
            quad_budget: usize::MAX,
        }
    }
}

impl ArmPrototypeParams {
    #[must_use]
    pub(crate) fn is_passthrough(self) -> bool {
        self.mode == ArmPrototypeMode::Original
            && self.elbow == ElbowInspect::Off
            && self.forearm_radians.is_none()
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

/// Draw-only. Sets the near forearm rotation and, when requested, a hand-local offset.
/// Other bones, including the upper arm and torso, are left as they were.
pub(crate) fn apply_arm_diagnostic(
    local: &mut LocalPose,
    forearm_radians: Option<f32>,
    hand_wander: Option<([f32; 2], f32)>,
) {
    if let Some(radians) = forearm_radians
        && let Some(forearm) = local.get_mut(LOWER_ARM_FRONT)
    {
        forearm.rotation = radians;
    }
    if let Some((delta, rotation)) = hand_wander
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

#[must_use]
pub(crate) fn near_arm_mesh() -> &'static WeightedMesh {
    static MESH: OnceLock<WeightedMesh> = OnceLock::new();
    MESH.get_or_init(|| {
        build_near_arm_mesh().expect("near-arm prototype fixture is valid geometry")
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
    let (upper, lower, v_elbow) = arm_lengths();
    let w = ARM_HALF_WIDTH;
    [
        ArmSegment {
            bone: UPPER_ARM_FRONT,
            local_corners: [[-w, -upper], [w, -upper], [w, 0.0], [-w, 0.0]],
            uvs: [[0.0, v_elbow], [1.0, v_elbow], [1.0, 0.0], [0.0, 0.0]],
        },
        ArmSegment {
            bone: LOWER_ARM_FRONT,
            local_corners: [[-w, -lower], [w, -lower], [w, 0.0], [-w, 0.0]],
            uvs: [[0.0, 1.0], [1.0, 1.0], [1.0, v_elbow], [0.0, v_elbow]],
        },
    ]
}

fn bind_world() -> WorldPose {
    let def = humanoid_v0();
    let local = LocalPose::from_bind(def);
    let mut world = WorldPose::new(def);
    evaluate(def, &local, &mut world).expect("Humanoid v0 bind pose evaluates");
    world
}

fn build_near_arm_mesh() -> Result<WeightedMesh, MeshError> {
    let world = bind_world();
    let shoulder = world.get(UPPER_ARM_FRONT).expect("upper arm").translation;
    let elbow = world.get(LOWER_ARM_FRONT).expect("forearm").translation;
    let wrist = world.get(HAND_FRONT).expect("hand").translation;
    let rows = [
        shoulder,
        midpoint(shoulder, elbow),
        elbow,
        midpoint(elbow, wrist),
        wrist,
    ];
    let weights: [[f32; 2]; 5] = [[1.0, 0.0], [1.0, 0.0], [0.5, 0.5], [0.0, 1.0], [0.0, 1.0]];
    let axis = normalize(sub(wrist, shoulder));
    let lateral = [-axis[1], axis[0]];
    let span = distance(shoulder, wrist).max(f32::EPSILON);
    let mut vertices = Vec::with_capacity(15);
    for (row, center) in rows.into_iter().enumerate() {
        let v = distance(shoulder, center) / span;
        for (offset, u) in [(-1.0_f32, 0.0_f32), (0.0, 0.5), (1.0, 1.0)] {
            let position = add(center, scale(lateral, offset * ARM_HALF_WIDTH));
            let (upper_w, lower_w) = (weights[row][0], weights[row][1]);
            vertices.push(vertex(
                position,
                [u, v],
                &[(UPPER_ARM_FRONT, upper_w), (LOWER_ARM_FRONT, lower_w)],
            ));
        }
    }
    let mut indices = Vec::with_capacity(48);
    for row in 0..4 {
        for col in 0..2 {
            let tl = (row * 3 + col) as u16;
            let tr = tl + 1;
            let bl = tl + 3;
            let br = bl + 1;
            indices.extend_from_slice(&[bl, br, tr, bl, tr, tl]);
        }
    }
    WeightedMesh::try_new(vertices, indices, usize::from(BONE_COUNT))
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
/// cannot drive this rig.
pub(crate) fn skin_into(
    mesh: &WeightedMesh,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    out: &mut Vec<SkinnedSample>,
) -> bool {
    out.clear();
    if world.bone_count() != usize::from(BONE_COUNT) {
        return false;
    }
    let inverses = bind_inverses();
    let mut skin_xf = [BoneTransform::IDENTITY; BONE_COUNT as usize];
    for index in 0..usize::from(BONE_COUNT) {
        let Some(current) = world.get(BoneIndex::from_u8(index as u8)) else {
            return false;
        };
        skin_xf[index] = current.compose(inverses[index]);
    }
    let root = world
        .get(purgatory_skeleton::ROOT)
        .map(|bone| bone.translation)
        .unwrap_or([0.0, 0.0]);
    out.reserve(mesh.vertices.len());
    for vertex in &mesh.vertices {
        let mut position = [0.0, 0.0];
        for influence in vertex.influence_slice() {
            let transformed = skin_xf[influence.bone.as_usize()].transform_point(vertex.position);
            position[0] += influence.weight * transformed[0];
            position[1] += influence.weight * transformed[1];
        }
        position = scale_about_root(position, root, scale);
        if facing_left {
            position[0] = root[0] * 2.0 - position[0];
        }
        out.push(SkinnedSample {
            position,
            uv: vertex.uv,
        });
    }
    true
}

thread_local! {
    static SKIN_BUFFER: RefCell<Vec<SkinnedSample>> = RefCell::new(Vec::with_capacity(16));
}

pub(crate) fn skin_reused(
    mesh: &WeightedMesh,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
) -> Option<Vec<SkinnedSample>> {
    SKIN_BUFFER.with(|buffer| {
        let mut buffer = buffer.borrow_mut();
        if skin_into(mesh, world, scale, facing_left, &mut buffer) {
            Some(buffer.clone())
        } else {
            None
        }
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
        assert_eq!(mesh.vertices().len(), 15);
        assert_eq!(mesh.indices().len(), 48);
        for (row, expected) in [
            (0, (1.0, 0.0)),
            (1, (1.0, 0.0)),
            (2, (0.5, 0.5)),
            (3, (0.0, 1.0)),
            (4, (0.0, 1.0)),
        ] {
            let vertex = mesh.vertices()[row * 3 + 1];
            let influences = vertex.influence_slice();
            assert_eq!(influences[0].bone, UPPER_ARM_FRONT);
            assert_eq!(influences[1].bone, LOWER_ARM_FRONT);
            assert!((influences[0].weight - expected.0).abs() < EPS);
            assert!((influences[1].weight - expected.1).abs() < EPS);
        }
        let world = bind_world();
        let elbow = world.get(LOWER_ARM_FRONT).unwrap().translation;
        assert_near(mesh.vertices()[2 * 3 + 1].position, elbow);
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
        assert_eq!(near_arm_mesh().vertices().len(), 15);
        assert_eq!(near_arm_mesh().indices().len(), 48);
    }
}

//! Art-first near arm. Source pixels stay in the PNG's own frame.
//!
//! The offline 60°/90° previews are a constant-width curve, not linear blend
//! skinning. Each cross-section keeps its bind offset from a vertical spine at
//! the source elbow X. Heading along that spine eases with `smoothstep` across
//! a 360-source-pixel window centered on the elbow Y. Candidate weights do not
//! drive this path.
//!
//! Fitting maps that spine onto a two-bone chain without resampling the
//! silhouette into the 7×3 diagnostic mesh. Lateral scale stays equal to the
//! upper-arm scale so the shoulder cap stays round; thinning it would oval
//! the accepted cap. The forearm is shortened onto the chibi bone, and the
//! image past the wrist covers the gap down to the hand sprite. After the
//! curve, the wrist spine is translated onto the forearm's carried wrist so
//! the hand meets the mesh. The whole shape is then carried by the upper-arm
//! world transform. The far arm reuses this painting on its own bones because
//! no far-arm source art exists. The bracer and pauldron stay rigid plates.

use std::collections::BTreeSet;
use std::sync::OnceLock;
use std::time::Instant;

use image::RgbaImage;
use purgatory_skeleton::{
    BIND_HAND_BACK, BIND_HAND_FRONT, BIND_LOWER_ARM_FRONT, BoneIndex, BoneTransform,
    LOWER_ARM_BACK, LOWER_ARM_FRONT, UPPER_ARM_BACK, UPPER_ARM_FRONT, WorldPose,
};

use super::weighted_mesh::{ArmSkinMetrics, SkinnedArm, SkinnedSample};
use crate::asset_runtime::AssetRuntime;
use crate::renderer::SpriteTextureId;
use crate::skeleton_debug::scale_about_root;

pub(crate) const SMOOTH_SKIN_KEY: &str = "dev.weighted_arm.smooth_skin";
pub(crate) const SMOOTH_SLEEVE_KEY: &str = "dev.weighted_arm.smooth_sleeve";

const COLS: usize = 17;
const ROWS: usize = 97;
/// Runtime grid. The authored 17×97 art stays the reference. 5×33 kept the
/// silhouette edges, the spine, and the landmark rows. At scale 1.15 its
/// worst pose was about 0.15 screen pixels from the dense mesh, with no new
/// inversions. Three-column grids missed the wrist tolerance and are not used.
const PRESENTATION_COLS: usize = 5;
const PRESENTATION_ROWS: usize = 33;
const TRANSITION_PX: f32 = 360.0;
/// Source Y of the shoulder joint inside the rounded cap, not the cap tip.
const SHOULDER_SOURCE_Y: f32 = 48.0;
/// Distance from the wrist bone to a point about 30% down the hand sprite.
/// The cropped wrist then overlaps the fist instead of stopping on its top edge.
/// The wrist landmark stays on the bone.
const HAND_COVER_BELOW_WRIST: f32 = (32.699_32 + 97.0 * 0.30) / 677.0;
const SUBSTEPS: usize = 4;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SmoothSurface {
    Skin,
    Sleeve,
}

struct CandidateFile {
    elbow: [f32; 2],
    vertices: Vec<[f32; 2]>,
    uv: Vec<[f32; 2]>,
    triangles: Vec<[u16; 3]>,
}

struct FittedArm {
    /// Rest pose in upper-arm local space. Shoulder origin, elbow toward -Y.
    local_rest: Vec<[f32; 2]>,
    uvs: Vec<[f32; 2]>,
    indices: Vec<u16>,
    row_s: Vec<f32>,
    source: Vec<[f32; 2]>,
    elbow_x: f32,
    elbow_y: f32,
    wrist_s: f32,
    scale_upper: f32,
    scale_lower: f32,
    scale_lateral: f32,
    shoulder_vertex: usize,
    elbow_vertex: usize,
    wrist_vertex: usize,
    elbow_row: usize,
    cols: usize,
    rows: usize,
    /// Source-pixel step used by the centerline integral. Matches the authored
    /// grid so a coarser row set follows the same curve.
    integration_ds: f32,
    /// Bind-pose triangle areas. Reused so validation does not rebuild them.
    bind_signs: Vec<f32>,
    /// Unique triangle edges, ordered `(min, max)`.
    edges: Vec<(u16, u16)>,
    image: RgbaImage,
}

fn load_candidate(json: &str) -> CandidateFile {
    let value: serde_json::Value =
        serde_json::from_str(json).expect("smooth arm candidate JSON parses");
    let elbow = read_pair(value.get("source_elbow_estimate").expect("elbow"));
    let vertices = read_pairs(value.get("vertices").expect("vertices"));
    let uv = read_pairs(value.get("uv").expect("uv"));
    let triangles = value
        .get("triangles")
        .and_then(|entry| entry.as_array())
        .expect("triangles")
        .iter()
        .map(|triangle| {
            let corners = triangle.as_array().expect("triangle");
            [
                corners[0].as_u64().expect("index") as u16,
                corners[1].as_u64().expect("index") as u16,
                corners[2].as_u64().expect("index") as u16,
            ]
        })
        .collect();
    assert_eq!(vertices.len(), COLS * ROWS);
    CandidateFile {
        elbow,
        vertices,
        uv,
        triangles,
    }
}

fn read_pair(value: &serde_json::Value) -> [f32; 2] {
    let pair = value.as_array().expect("pair");
    [
        pair[0].as_f64().expect("x") as f32,
        pair[1].as_f64().expect("y") as f32,
    ]
}

fn read_pairs(value: &serde_json::Value) -> Vec<[f32; 2]> {
    value
        .as_array()
        .expect("pairs")
        .iter()
        .map(read_pair)
        .collect()
}

fn decode_png(bytes: &[u8]) -> RgbaImage {
    image::load_from_memory(bytes)
        .expect("smooth arm PNG decodes")
        .to_rgba8()
}

fn bind_lengths() -> (f32, f32) {
    (
        BIND_LOWER_ARM_FRONT.translation[1].abs(),
        BIND_HAND_FRONT.translation[1].abs(),
    )
}

fn fit_arm(candidate: &CandidateFile, image: RgbaImage) -> FittedArm {
    let (upper_len, lower_len) = bind_lengths();
    let elbow_x = candidate.elbow[0];
    let elbow_y = candidate.elbow[1];
    let bottom_y = candidate.vertices[(ROWS - 1) * COLS][1];
    let shoulder_span = (elbow_y - SHOULDER_SOURCE_Y).max(1.0);
    let forearm_span = (bottom_y - elbow_y).max(1.0);
    let scale_upper = upper_len / shoulder_span;
    let scale_lower = (lower_len + HAND_COVER_BELOW_WRIST) / forearm_span;
    let scale_lateral = scale_upper;
    let wrist_s = lower_len / scale_lower;
    let row_s: Vec<f32> = (0..ROWS)
        .map(|row| candidate.vertices[row * COLS][1] - elbow_y)
        .collect();
    let integration_ds = if row_s.len() >= 2 {
        (row_s[1] - row_s[0]).abs() / SUBSTEPS as f32
    } else {
        1.0
    }
    .max(1.0e-4);
    let elbow_row = row_s
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| a.abs().total_cmp(&b.abs()))
        .map(|(index, _)| index)
        .unwrap_or(0);
    let shoulder_vertex = nearest(&candidate.vertices, [elbow_x, SHOULDER_SOURCE_Y]);
    let elbow_vertex = nearest(&candidate.vertices, candidate.elbow);
    let wrist_vertex = nearest(&candidate.vertices, [elbow_x, elbow_y + wrist_s]);
    let local_rest = candidate
        .vertices
        .iter()
        .map(|point| {
            rest_local(
                point[0],
                point[1] - elbow_y,
                elbow_x,
                scale_upper,
                scale_lower,
                scale_lateral,
                upper_len,
            )
        })
        .collect();
    let mut indices = Vec::with_capacity(candidate.triangles.len() * 3);
    for triangle in &candidate.triangles {
        indices.extend_from_slice(triangle);
    }
    let fitted = FittedArm {
        local_rest,
        uvs: candidate.uv.clone(),
        indices,
        row_s,
        source: candidate.vertices.clone(),
        elbow_x,
        elbow_y,
        wrist_s,
        scale_upper,
        scale_lower,
        scale_lateral,
        shoulder_vertex,
        elbow_vertex,
        wrist_vertex,
        elbow_row,
        cols: COLS,
        rows: ROWS,
        integration_ds,
        bind_signs: Vec::new(),
        edges: Vec::new(),
        image,
    };
    finish_topology(fitted)
}

fn nearest(points: &[[f32; 2]], target: [f32; 2]) -> usize {
    points
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| {
            let da = (a[0] - target[0]).hypot(a[1] - target[1]);
            let db = (b[0] - target[0]).hypot(b[1] - target[1]);
            da.total_cmp(&db)
        })
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn rest_local(
    x: f32,
    s: f32,
    elbow_x: f32,
    scale_upper: f32,
    scale_lower: f32,
    scale_lateral: f32,
    upper_len: f32,
) -> [f32; 2] {
    let along = s * axial_scale(s, scale_upper, scale_lower);
    [(x - elbow_x) * scale_lateral, -upper_len - along]
}

fn axial_scale(s: f32, scale_upper: f32, scale_lower: f32) -> f32 {
    if s <= 0.0 { scale_upper } else { scale_lower }
}

fn arms() -> &'static (FittedArm, FittedArm) {
    static ARMS: OnceLock<(FittedArm, FittedArm)> = OnceLock::new();
    ARMS.get_or_init(|| {
        let skin = load_candidate(include_str!(
            "../../../../Graphic/character/authoring/arm_v2/smooth/skin.mesh_candidate.json"
        ));
        let sleeve = load_candidate(include_str!(
            "../../../../Graphic/character/authoring/arm_v2/smooth/sleeve.mesh_candidate.json"
        ));
        (
            fit_arm(
                &skin,
                decode_png(include_bytes!(
                    "../../../../Graphic/character/authoring/arm_v2/smooth/skin.original_alpha.png"
                )),
            ),
            fit_arm(
                &sleeve,
                decode_png(include_bytes!(
                    "../../../../Graphic/character/authoring/arm_v2/smooth/sleeve.original_alpha.png"
                )),
            ),
        )
    })
}

fn arm(surface: SmoothSurface) -> &'static FittedArm {
    match surface {
        SmoothSurface::Skin => &arms().0,
        SmoothSurface::Sleeve => &arms().1,
    }
}

fn active_arms() -> &'static (FittedArm, FittedArm) {
    static ACTIVE: OnceLock<(FittedArm, FittedArm)> = OnceLock::new();
    ACTIVE.get_or_init(|| {
        let (skin, sleeve) = arms();
        (
            resample_arm(skin, PRESENTATION_COLS, PRESENTATION_ROWS).arm,
            resample_arm(sleeve, PRESENTATION_COLS, PRESENTATION_ROWS).arm,
        )
    })
}

fn active_arm(surface: SmoothSurface) -> &'static FittedArm {
    match surface {
        SmoothSurface::Skin => &active_arms().0,
        SmoothSurface::Sleeve => &active_arms().1,
    }
}

pub(crate) fn smooth_arm_image(surface: SmoothSurface) -> RgbaImage {
    arm(surface).image.clone()
}

pub(crate) fn register_smooth_skin_texture(
    assets: &mut AssetRuntime,
) -> Result<SpriteTextureId, String> {
    assets.register_image(SMOOTH_SKIN_KEY, smooth_arm_image(SmoothSurface::Skin))
}

pub(crate) fn register_smooth_sleeve_texture(
    assets: &mut AssetRuntime,
) -> Result<SpriteTextureId, String> {
    assets.register_image(SMOOTH_SLEEVE_KEY, smooth_arm_image(SmoothSurface::Sleeve))
}

pub(crate) fn smooth_indices(surface: SmoothSurface) -> &'static [u16] {
    &active_arm(surface).indices
}

pub(crate) fn smooth_landmark_indices(surface: SmoothSurface) -> [usize; 3] {
    let fitted = active_arm(surface);
    [
        fitted.shoulder_vertex,
        fitted.elbow_vertex,
        fitted.wrist_vertex,
    ]
}

/// Offline curve in source pixels. Y increases downward. No skeleton fit.
pub(crate) fn source_curve_positions(surface: SmoothSurface, degrees: f32) -> Vec<[f32; 2]> {
    let fitted = arm(surface);
    let theta = degrees.to_radians();
    let centers = integrate_source(&fitted.row_s, theta, fitted.integration_ds);
    fitted
        .source
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let row = index / fitted.cols;
            let beta = heading(fitted.row_s[row], theta);
            let lateral = point[0] - fitted.elbow_x;
            let side = source_lateral(beta);
            [
                fitted.elbow_x + centers[row][0] + side[0] * lateral,
                fitted.elbow_y + centers[row][1] + side[1] * lateral,
            ]
        })
        .collect()
}

fn integrate_source(row_s: &[f32], theta: f32, integration_ds: f32) -> Vec<[f32; 2]> {
    // Offsets from (elbow_x, elbow_y). Rest Y equals the source s.
    let mut centers = Vec::with_capacity(row_s.len());
    centers.push([0.0, row_s[0]]);
    for row in 1..row_s.len() {
        centers.push(step_source(
            centers[row - 1],
            row_s[row - 1],
            row_s[row],
            theta,
            integration_ds,
        ));
    }
    centers
}

fn step_source(start: [f32; 2], s0: f32, s1: f32, theta: f32, integration_ds: f32) -> [f32; 2] {
    let mut cursor = start;
    let mut s = s0;
    let steps = substep_count(s0, s1, integration_ds);
    let ds = (s1 - s0) / steps as f32;
    for _ in 0..steps {
        let mid = s + ds * 0.5;
        let beta = heading(mid, theta);
        cursor[0] += beta.sin() * ds;
        cursor[1] += beta.cos() * ds;
        s += ds;
    }
    cursor
}

fn source_lateral(beta: f32) -> [f32; 2] {
    [beta.cos(), -beta.sin()]
}

fn heading(s: f32, theta: f32) -> f32 {
    theta * smoothstep((s + TRANSITION_PX * 0.5) / TRANSITION_PX)
}

fn substep_count(s0: f32, s1: f32, integration_ds: f32) -> usize {
    let ds = integration_ds.max(1.0e-4);
    ((s1 - s0).abs() / ds).ceil().max(1.0) as usize
}

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// One two-bone chain plus the rigid attachment it carries.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ChainDrive {
    pub upper: BoneIndex,
    pub lower: BoneIndex,
    pub attachment: [f32; 2],
}

impl ChainDrive {
    pub(crate) const fn near_arm() -> Self {
        Self {
            upper: UPPER_ARM_FRONT,
            lower: LOWER_ARM_FRONT,
            attachment: BIND_HAND_FRONT.translation,
        }
    }

    /// Same lengths as the near arm, with the far-arm bind rotation.
    /// The painting is the near-arm source, reused until far-arm art exists.
    pub(crate) const fn far_arm() -> Self {
        Self {
            upper: UPPER_ARM_BACK,
            lower: LOWER_ARM_BACK,
            attachment: BIND_HAND_BACK.translation,
        }
    }
}

/// Skin the fitted art on the near arm. `None` when this pose cannot drive the rig.
pub(crate) fn skin_smooth(
    surface: SmoothSurface,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    pose_shading: bool,
    validate: bool,
    out: &mut Vec<SkinnedSample>,
) -> Option<SkinnedArm> {
    skin_fitted(
        active_arm(surface),
        world,
        scale,
        facing_left,
        pose_shading,
        validate,
        ChainDrive::near_arm(),
        out,
    )
}

/// Far arm. Reuses the near-arm painting on the far-arm chain.
pub(crate) fn skin_far(
    surface: SmoothSurface,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    pose_shading: bool,
    validate: bool,
    out: &mut Vec<SkinnedSample>,
) -> Option<SkinnedArm> {
    skin_fitted(
        active_arm(surface),
        world,
        scale,
        facing_left,
        pose_shading,
        validate,
        ChainDrive::far_arm(),
        out,
    )
}

#[allow(clippy::too_many_arguments)]
fn skin_fitted(
    fitted: &FittedArm,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    pose_shading: bool,
    validate: bool,
    chain: ChainDrive,
    out: &mut Vec<SkinnedSample>,
) -> Option<SkinnedArm> {
    let upper = world.get(chain.upper)?;
    let forearm = world.get(chain.lower)?;
    let carried_wrist = forearm.transform_point(chain.attachment);
    let elbow_local = upper.inverse().transform_point(forearm.translation);
    let wrist_local = upper.inverse().transform_point(carried_wrist);
    let upper_len = length(elbow_local).max(1.0e-4);
    let lower_len = distance(forearm.translation, carried_wrist).max(1.0e-4);
    let (bind_upper, bind_lower) = bind_lengths();
    let scale_upper = fitted.scale_upper * (upper_len / bind_upper);
    let scale_lower = fitted.scale_lower * (lower_len / bind_lower);
    let axis = normalize(elbow_local);
    let lateral_axis = [-axis[1], axis[0]];
    let theta = wrap_pi(forearm.rotation - upper.rotation);
    let lengths_match =
        (upper_len - bind_upper).abs() < 1.0e-3 && (lower_len - bind_lower).abs() < 1.0e-3;
    if theta.abs() <= 1.0e-5 && lengths_match {
        let vertex_started = Instant::now();
        out.clear();
        out.reserve(fitted.local_rest.len());
        for (index, position) in fitted.local_rest.iter().enumerate() {
            out.push(SkinnedSample {
                position: upper.transform_point(*position),
                uv: fitted.uvs[index],
                color: [1.0, 1.0, 1.0, 1.0],
            });
        }
        let vertex_us = elapsed_at_least_one(vertex_started);
        let shade_us = if pose_shading {
            let shade_started = Instant::now();
            shade_smooth(
                out,
                &fitted.source,
                fitted.cols,
                fitted.elbow_x,
                &fitted.row_s,
                theta,
            );
            elapsed_at_least_one(shade_started)
        } else {
            0
        };
        let metrics_started = Instant::now();
        let metrics = if validate {
            smooth_metrics(fitted, world, &fitted.local_rest, theta, chain)
        } else {
            ArmSkinMetrics::default()
        };
        let metrics_us = if validate {
            elapsed_at_least_one(metrics_started)
        } else {
            0
        };
        let root = world
            .get(purgatory_skeleton::ROOT)
            .map(|bone| bone.translation)
            .unwrap_or([0.0, 0.0]);
        for sample in out.iter_mut() {
            sample.position = scale_about_root(sample.position, root, scale);
            if facing_left {
                sample.position[0] = root[0] * 2.0 - sample.position[0];
            }
        }
        return Some(SkinnedArm {
            samples: std::mem::take(out),
            curve_us: 0,
            vertex_us,
            correct_us: 0,
            shade_us,
            metrics_us,
            metrics,
        });
    }
    let curve_started = Instant::now();
    let curve = Curve {
        theta,
        elbow_local,
        axis,
        scale_upper,
        scale_lower,
        integration_ds: fitted.integration_ds,
    };
    let centers = integrate_local(&fitted.row_s, &curve);
    let wrist_center = spine_at(&fitted.row_s, &centers, fitted.wrist_s, &curve);
    let delta = sub(wrist_local, wrist_center);
    let curve_us = elapsed_at_least_one(curve_started);
    let vertex_started = Instant::now();
    out.clear();
    out.reserve(fitted.source.len());
    let mut posed_local = Vec::new();
    if validate {
        posed_local.reserve(fitted.source.len());
    }
    for (index, point) in fitted.source.iter().enumerate() {
        let row = index / fitted.cols;
        let s = fitted.row_s[row];
        let beta = heading(s, theta);
        let lateral = (point[0] - fitted.elbow_x) * fitted.scale_lateral;
        let side = rotate(lateral_axis, beta);
        let mut position = add(centers[row], scale_vec(side, lateral));
        position = add(
            position,
            scale_vec(delta, smoothstep((s + TRANSITION_PX * 0.5) / TRANSITION_PX)),
        );
        if validate {
            posed_local.push(position);
        }
        out.push(SkinnedSample {
            position: upper.transform_point(position),
            uv: fitted.uvs[index],
            color: [1.0, 1.0, 1.0, 1.0],
        });
    }
    let vertex_us = elapsed_at_least_one(vertex_started);
    let shade_us = if pose_shading {
        let shade_started = Instant::now();
        shade_smooth(
            out,
            &fitted.source,
            fitted.cols,
            fitted.elbow_x,
            &fitted.row_s,
            theta,
        );
        elapsed_at_least_one(shade_started)
    } else {
        0
    };
    let metrics_started = Instant::now();
    let metrics = if validate {
        smooth_metrics(fitted, world, &posed_local, theta, chain)
    } else {
        ArmSkinMetrics::default()
    };
    let metrics_us = if validate {
        elapsed_at_least_one(metrics_started)
    } else {
        0
    };
    let root = world
        .get(purgatory_skeleton::ROOT)
        .map(|bone| bone.translation)
        .unwrap_or([0.0, 0.0]);
    for sample in out.iter_mut() {
        sample.position = scale_about_root(sample.position, root, scale);
        if facing_left {
            sample.position[0] = root[0] * 2.0 - sample.position[0];
        }
    }
    Some(SkinnedArm {
        samples: std::mem::take(out),
        curve_us,
        vertex_us,
        correct_us: 0,
        shade_us,
        metrics_us,
        metrics,
    })
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

fn elapsed_at_least_one(started: Instant) -> u32 {
    elapsed_us(started).max(1)
}

struct Curve {
    theta: f32,
    elbow_local: [f32; 2],
    axis: [f32; 2],
    scale_upper: f32,
    scale_lower: f32,
    integration_ds: f32,
}

fn integrate_local(row_s: &[f32], curve: &Curve) -> Vec<[f32; 2]> {
    let mut centers = Vec::with_capacity(row_s.len());
    centers.push(rest_spine(row_s[0], curve));
    for row in 1..row_s.len() {
        let previous = *centers.last().expect("spine starts at the first row");
        centers.push(step_local(previous, row_s[row - 1], row_s[row], curve));
    }
    centers
}

fn spine_at(row_s: &[f32], centers: &[[f32; 2]], target_s: f32, curve: &Curve) -> [f32; 2] {
    if target_s <= row_s[0] {
        return rest_spine(target_s, curve);
    }
    for row in 1..row_s.len() {
        if target_s <= row_s[row] {
            return step_local(centers[row - 1], row_s[row - 1], target_s, curve);
        }
    }
    step_local(
        *centers.last().expect("rows"),
        *row_s.last().expect("rows"),
        target_s,
        curve,
    )
}

fn rest_spine(s: f32, curve: &Curve) -> [f32; 2] {
    add(
        curve.elbow_local,
        scale_vec(
            curve.axis,
            s * axial_scale(s, curve.scale_upper, curve.scale_lower),
        ),
    )
}

fn step_local(start: [f32; 2], s0: f32, s1: f32, curve: &Curve) -> [f32; 2] {
    let mut cursor = start;
    let mut s = s0;
    let steps = substep_count(s0, s1, curve.integration_ds);
    let ds = (s1 - s0) / steps as f32;
    for _ in 0..steps {
        let mid = s + ds * 0.5;
        let beta = heading(mid, curve.theta);
        let heading_dir = rotate(curve.axis, beta);
        let scale = axial_scale(mid, curve.scale_upper, curve.scale_lower);
        cursor = add(cursor, scale_vec(heading_dir, scale * ds));
        s += ds;
    }
    cursor
}

fn shade_smooth(
    samples: &mut [SkinnedSample],
    source: &[[f32; 2]],
    cols: usize,
    elbow_x: f32,
    row_s: &[f32],
    theta: f32,
) {
    let magnitude = (theta.abs() / 120.0_f32.to_radians()).clamp(0.0, 1.0);
    if magnitude <= 1.0e-4 {
        return;
    }
    let cols = cols.max(1);
    let inside_sign = if theta >= 0.0 { 1.0 } else { -1.0 };
    for (index, sample) in samples.iter_mut().enumerate() {
        let s = row_s[index / cols];
        let lateral = source[index][0] - elbow_x;
        let falloff = (1.0 - (s.abs() / (TRANSITION_PX * 0.5)).clamp(0.0, 1.0)).powi(2);
        let inside = if lateral * inside_sign > 0.0 {
            1.0
        } else {
            0.0
        };
        let rgb = (1.0 - 0.22 * magnitude * falloff * inside
            + 0.08 * magnitude * falloff * (1.0 - inside))
            .clamp(0.55, 1.35);
        sample.color = [rgb, rgb, rgb, 1.0];
    }
}

fn smooth_metrics(
    fitted: &FittedArm,
    world: &WorldPose,
    posed_local: &[[f32; 2]],
    theta: f32,
    chain: ChainDrive,
) -> ArmSkinMetrics {
    let Some(upper) = world.get(chain.upper) else {
        return ArmSkinMetrics::default();
    };
    let Some(forearm) = world.get(chain.lower) else {
        return ArmSkinMetrics::default();
    };
    let carried = forearm.transform_point(chain.attachment);
    let wrist_world = upper.transform_point(posed_local[fitted.wrist_vertex]);
    let wrist_error = distance(wrist_world, carried);
    let row = fitted.elbow_row;
    let bind_width = row_width(&fitted.local_rest, row, fitted.cols);
    let posed_width = row_width(posed_local, row, fitted.cols);
    let ratio = if bind_width > 1.0e-5 {
        posed_width / bind_width
    } else {
        1.0
    };
    let posed_world: Vec<[f32; 2]> = posed_local
        .iter()
        .map(|point| upper.transform_point(*point))
        .collect();
    let _ = theta;
    let current = triangle_signs(&posed_world, &fitted.indices);
    let new_inversions = fitted
        .bind_signs
        .iter()
        .zip(current)
        .filter(|(before, after)| **before > 1.0e-8 && *after < -1.0e-8)
        .count() as u32;
    ArmSkinMetrics {
        elbow_width_ratio: ratio,
        outer_offset_ratio: ratio,
        inner_offset_ratio: ratio,
        wrist_error,
        baseline_inversions: 0,
        new_inversions,
    }
}

fn row_width(points: &[[f32; 2]], row: usize, cols: usize) -> f32 {
    let start = row * cols;
    let end = start + cols;
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;
    for point in &points[start..end] {
        min_x = min_x.min(point[0]);
        max_x = max_x.max(point[0]);
        min_y = min_y.min(point[1]);
        max_y = max_y.max(point[1]);
    }
    (max_x - min_x).hypot(max_y - min_y)
}

fn triangle_signs(points: &[[f32; 2]], indices: &[u16]) -> Vec<f32> {
    indices
        .chunks(3)
        .map(|triangle| {
            let a = points[usize::from(triangle[0])];
            let b = points[usize::from(triangle[1])];
            let c = points[usize::from(triangle[2])];
            let ab = sub(b, a);
            let ac = sub(c, a);
            ab[0] * ac[1] - ab[1] * ac[0]
        })
        .collect()
}

fn upper_bind() -> BoneTransform {
    let world = super::weighted_mesh::bind_world();
    world
        .get(UPPER_ARM_FRONT)
        .unwrap_or(BoneTransform::IDENTITY)
}

pub(crate) struct SmoothAuthoringView {
    pub positions: Vec<[f32; 2]>,
    pub uvs: Vec<[f32; 2]>,
    pub indices: Vec<u16>,
    pub shoulder: usize,
    pub elbow: usize,
    pub wrist: usize,
    pub columns: usize,
    pub rows: usize,
}

pub(crate) fn smooth_authoring_view() -> SmoothAuthoringView {
    let fitted = arm(SmoothSurface::Skin);
    let bind = upper_bind();
    SmoothAuthoringView {
        positions: fitted
            .local_rest
            .iter()
            .map(|point| bind.transform_point(*point))
            .collect(),
        uvs: fitted.uvs.clone(),
        indices: fitted.indices.clone(),
        shoulder: fitted.shoulder_vertex,
        elbow: fitted.elbow_vertex,
        wrist: fitted.wrist_vertex,
        columns: COLS,
        rows: ROWS,
    }
}

pub(crate) fn smooth_manifest_json() -> String {
    let skin = arm(SmoothSurface::Skin);
    let sleeve = arm(SmoothSurface::Sleeve);
    let view = smooth_authoring_view();
    let bind = upper_bind();
    let shoulder = bind.transform_point(skin.local_rest[skin.shoulder_vertex]);
    let elbow = bind.transform_point(skin.local_rest[skin.elbow_vertex]);
    let wrist = bind.transform_point(skin.local_rest[skin.wrist_vertex]);
    let vertices: Vec<serde_json::Value> = view
        .positions
        .iter()
        .zip(&view.uvs)
        .enumerate()
        .map(|(index, (position, uv))| {
            serde_json::json!({
                "index": index,
                "position": position,
                "uv": uv,
            })
        })
        .collect();
    let triangles: Vec<[u16; 3]> = view
        .indices
        .chunks(3)
        .map(|triangle| [triangle[0], triangle[1], triangle[2]])
        .collect();
    let value = serde_json::json!({
        "kind": "purgatory_arm_v2_authoring",
        "status": "smooth_art_candidate",
        "not_production_art": true,
        "reference_image": "Graphic/character/reference/approved_clothed_chibi_beside_mannequin.png",
        "deformation": "constant-width curved centerline. Heading uses smoothstep across 360 source pixels centered on the elbow. The result is carried by upper_arm_front. The wrist spine is then pinned to the forearm-carried wrist. Candidate linear-blend weights are not used.",
        "comparison": "ArmMeshKind::Diagnostic keeps the 7×3 procedural mesh and its elbow correction.",
        "coordinate_space": {
            "bind_world": "Humanoid v0 bind, root at the origin, +Y up, +X toward screen right, right-facing",
            "source": "PNG pixels, +X right, +Y down. The spine is the source elbow X.",
            "texture": {
                "skin": { "file": "smooth/skin.original_alpha.png", "width": skin.image.width(), "height": skin.image.height() },
                "sleeve": { "file": "smooth/sleeve.original_alpha.png", "width": sleeve.image.width(), "height": sleeve.image.height() },
                "u": "0 at the left of the source crop, 1 at the right",
                "v": "0 at the top of the source crop, 1 at the bottom",
                "row_zero": "top of the PNG"
            },
            "attachment": "bone local, +Y up, the child bone lies toward -Y, pivot at the bone origin",
            "template_png": "+Y is up. Magenta marks an attachment pivot."
        },
        "mesh": {
            "rows": ROWS,
            "columns": COLS,
            "note": "Silhouette grid fitted to the near-arm bones. Not an engine vertex limit and not the 7×3 diagnostic mesh.",
            "vertices": vertices,
            "triangles": triangles
        },
        "landmarks": {
            "shoulder": { "vertex": skin.shoulder_vertex, "position": shoulder, "source_y": SHOULDER_SOURCE_Y, "color": "red" },
            "elbow": { "vertex": skin.elbow_vertex, "position": elbow, "source": [skin.elbow_x, skin.elbow_y], "color": "yellow" },
            "wrist": { "vertex": skin.wrist_vertex, "position": wrist, "source_s": skin.wrist_s, "color": "blue" }
        },
        "fit": {
            "lateral_scale": "upper-arm pixels per world unit, so the shoulder cap is not oval",
            "forearm": "source span below the elbow is mapped through the short chibi forearm plus the hand-cover gap",
            "hand_cover_below_wrist": HAND_COVER_BELOW_WRIST
        },
        "textures": {
            "skin": "dev.weighted_arm.smooth_skin",
            "sleeve": "dev.weighted_arm.smooth_sleeve",
            "diagnostic_anatomical": "dev.weighted_arm.anatomical",
            "diagnostic_sleeve": "dev.weighted_arm.sleeve"
        },
        "attachments": {
            "bracer": {
                "bone": "lower_arm_front",
                "behavior": "rigid",
                "local_corners": super::weighted_mesh::BRACER_LOCAL,
                "pivot": [0.0, 0.0]
            },
            "pauldron": {
                "bone": "upper_arm_front",
                "behavior": "rigid",
                "local_corners": super::weighted_mesh::PAULDRON_LOCAL,
                "pivot": [0.0, 0.0],
                "note": "Stays on the outer shoulder. +Y extent is 0.006 so a forward upper-arm swing does not enter the head. A large attack swing still carries this rigid plate across the torso; that is a parent-bone limit, not a second shoulder bone."
            }
        }
    });
    serde_json::to_string_pretty(&value).expect("smooth authoring manifest serializes")
}

struct ResampledArm {
    arm: FittedArm,
    source_rows: Vec<usize>,
    source_cols: Vec<usize>,
}

fn resample_arm(dense: &FittedArm, target_cols: usize, target_rows: usize) -> ResampledArm {
    let center_col = dense.elbow_vertex % dense.cols;
    let source_cols = select_largest_gap(
        dense.cols,
        target_cols.max(2),
        &[
            0,
            dense.shoulder_vertex % dense.cols,
            center_col,
            dense.wrist_vertex % dense.cols,
            dense.cols.saturating_sub(1),
        ],
    );
    let shoulder_row = dense.shoulder_vertex / dense.cols;
    let wrist_row = dense.wrist_vertex / dense.cols;
    let transition_start = nearest_row(&dense.row_s, -TRANSITION_PX * 0.5);
    let transition_end = nearest_row(&dense.row_s, TRANSITION_PX * 0.5);
    let source_rows = select_rows_by_shape(
        dense,
        target_rows.max(2),
        &[
            0,
            shoulder_row,
            transition_start,
            dense.elbow_row,
            transition_end,
            wrist_row,
            dense.rows.saturating_sub(1),
        ],
    );
    let (upper_len, _) = bind_lengths();
    let mut source = Vec::with_capacity(source_rows.len() * source_cols.len());
    let mut uvs = Vec::with_capacity(source_rows.len() * source_cols.len());
    let mut local_rest = Vec::with_capacity(source_rows.len() * source_cols.len());
    let mut row_s = Vec::with_capacity(source_rows.len());
    for row in &source_rows {
        row_s.push(dense.row_s[*row]);
        for col in &source_cols {
            let index = row * dense.cols + col;
            let point = dense.source[index];
            source.push(point);
            uvs.push(dense.uvs[index]);
            local_rest.push(rest_local(
                point[0],
                dense.row_s[*row],
                dense.elbow_x,
                dense.scale_upper,
                dense.scale_lower,
                dense.scale_lateral,
                upper_len,
            ));
        }
    }
    let cols = source_cols.len();
    let rows = source_rows.len();
    let mut indices = Vec::with_capacity((rows - 1) * (cols - 1) * 6);
    for row in 0..rows - 1 {
        for col in 0..cols - 1 {
            let i00 = (row * cols + col) as u16;
            let i01 = i00 + 1;
            let i10 = ((row + 1) * cols + col) as u16;
            let i11 = i10 + 1;
            indices.extend_from_slice(&[i00, i01, i11, i00, i11, i10]);
        }
    }
    let elbow_row = source_rows
        .iter()
        .position(|row| *row == dense.elbow_row)
        .unwrap_or(0);
    let shoulder_vertex = nearest(&source, [dense.elbow_x, SHOULDER_SOURCE_Y]);
    let elbow_vertex = nearest(&source, [dense.elbow_x, dense.elbow_y]);
    let wrist_vertex = nearest(&source, [dense.elbow_x, dense.elbow_y + dense.wrist_s]);
    let arm = FittedArm {
        local_rest,
        uvs,
        indices,
        row_s,
        source,
        elbow_x: dense.elbow_x,
        elbow_y: dense.elbow_y,
        wrist_s: dense.wrist_s,
        scale_upper: dense.scale_upper,
        scale_lower: dense.scale_lower,
        scale_lateral: dense.scale_lateral,
        shoulder_vertex,
        elbow_vertex,
        wrist_vertex,
        elbow_row,
        cols,
        rows,
        integration_ds: dense.integration_ds,
        bind_signs: Vec::new(),
        edges: Vec::new(),
        image: dense.image.clone(),
    };
    let arm = finish_topology(arm);
    ResampledArm {
        arm,
        source_rows,
        source_cols,
    }
}

fn finish_topology(mut arm: FittedArm) -> FittedArm {
    arm.edges = unique_edges(&arm.indices);
    let bind = upper_bind();
    let bind_world: Vec<[f32; 2]> = arm
        .local_rest
        .iter()
        .map(|point| bind.transform_point(*point))
        .collect();
    arm.bind_signs = triangle_signs(&bind_world, &arm.indices);
    arm
}

fn unique_edges(indices: &[u16]) -> Vec<(u16, u16)> {
    let mut edges = BTreeSet::new();
    for triangle in indices.chunks(3) {
        if triangle.len() < 3 {
            continue;
        }
        for pair in [(0, 1), (1, 2), (2, 0)] {
            let mut edge = (triangle[pair.0], triangle[pair.1]);
            if edge.0 > edge.1 {
                std::mem::swap(&mut edge.0, &mut edge.1);
            }
            edges.insert(edge);
        }
    }
    edges.into_iter().collect()
}

pub(crate) fn smooth_edges(surface: SmoothSurface) -> &'static [(u16, u16)] {
    &active_arm(surface).edges
}

fn nearest_row(row_s: &[f32], target: f32) -> usize {
    row_s
        .iter()
        .enumerate()
        .min_by(|(_, a), (_, b)| (*a - target).abs().total_cmp(&(*b - target).abs()))
        .map(|(index, _)| index)
        .unwrap_or(0)
}

fn select_largest_gap(count: usize, target: usize, required: &[usize]) -> Vec<usize> {
    let mut chosen = BTreeSet::new();
    if count == 0 {
        return Vec::new();
    }
    chosen.insert(0);
    chosen.insert(count - 1);
    for index in required {
        if *index < count {
            chosen.insert(*index);
        }
    }
    while chosen.len() < target {
        let sorted: Vec<usize> = chosen.iter().copied().collect();
        let mut best_gap = 1usize;
        let mut insert_at = None;
        for pair in sorted.windows(2) {
            let gap = pair[1] - pair[0];
            if gap > best_gap {
                best_gap = gap;
                insert_at = Some(pair[0] + gap / 2);
            }
        }
        let Some(index) = insert_at else {
            break;
        };
        if !chosen.insert(index) {
            break;
        }
    }
    chosen.into_iter().collect()
}

fn select_rows_by_shape(dense: &FittedArm, target: usize, required: &[usize]) -> Vec<usize> {
    let mut chosen = BTreeSet::new();
    if dense.rows == 0 {
        return Vec::new();
    }
    chosen.insert(0);
    chosen.insert(dense.rows - 1);
    for index in required {
        if *index < dense.rows {
            chosen.insert(*index);
        }
    }
    let width = dense
        .source
        .last()
        .map(|point| point[0])
        .unwrap_or(245.0)
        .max(1.0);
    while chosen.len() < target {
        let sorted: Vec<usize> = chosen.iter().copied().collect();
        let mut best_row = None;
        let mut best_score = 0.0_f32;
        for pair in sorted.windows(2) {
            let (start, end) = (pair[0], pair[1]);
            if end <= start + 1 {
                continue;
            }
            let y0 = dense.source[start * dense.cols][1];
            let y1 = dense.source[end * dense.cols][1];
            for row in (start + 1)..end {
                let y = dense.source[row * dense.cols][1];
                let t = if (y1 - y0).abs() > 1.0e-4 {
                    (y - y0) / (y1 - y0)
                } else {
                    (row - start) as f32 / (end - start) as f32
                };
                let mut score = 0.0_f32;
                for col in [0, dense.cols - 1] {
                    let a = dense.source[start * dense.cols + col][0];
                    let b = dense.source[end * dense.cols + col][0];
                    let got = dense.source[row * dense.cols + col][0];
                    score = score.max((got - (a + (b - a) * t)).abs());
                }
                let mut uv_score = 0.0_f32;
                for col in 0..dense.cols {
                    let a = dense.uvs[start * dense.cols + col];
                    let b = dense.uvs[end * dense.cols + col];
                    let got = dense.uvs[row * dense.cols + col];
                    let expected = [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t];
                    uv_score = uv_score.max((got[0] - expected[0]).hypot(got[1] - expected[1]));
                }
                score += uv_score * width;
                if score > best_score {
                    best_score = score;
                    best_row = Some(row);
                }
            }
        }
        let Some(row) = best_row else {
            break;
        };
        if !chosen.insert(row) {
            break;
        }
    }
    chosen.into_iter().collect()
}

fn rotate(v: [f32; 2], beta: f32) -> [f32; 2] {
    let (sin, cos) = beta.sin_cos();
    [cos * v[0] - sin * v[1], sin * v[0] + cos * v[1]]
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

fn length(v: [f32; 2]) -> f32 {
    v[0].hypot(v[1])
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn sub(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn add(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [a[0] + b[0], a[1] + b[1]]
}

fn scale_vec(v: [f32; 2], factor: f32) -> [f32; 2] {
    [v[0] * factor, v[1] * factor]
}

fn normalize(v: [f32; 2]) -> [f32; 2] {
    let len = length(v);
    if len <= 1.0e-6 {
        [0.0, -1.0]
    } else {
        [v[0] / len, v[1] / len]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{HAND_BACK, HAND_FRONT, LocalPose, evaluate, humanoid_v0};

    fn posed(degrees: f32) -> WorldPose {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(LOWER_ARM_FRONT).unwrap().rotation = degrees.to_radians();
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    #[test]
    fn source_curve_matches_the_offline_previews() {
        for surface in [SmoothSurface::Skin, SmoothSurface::Sleeve] {
            for degrees in [60.0, 90.0] {
                let posed = source_curve_positions(surface, degrees);
                let target = preview(surface, degrees);
                let mut sum = 0.0;
                let mut count = 0.0;
                let mut max = 0.0_f32;
                for (got, expected) in posed.iter().zip(target) {
                    let err = (got[0] - expected[0]).hypot(got[1] - expected[1]);
                    if err > max {
                        max = err;
                    }
                    sum += err;
                    count += 1.0;
                }
                let mean = sum / count;
                assert!(
                    mean < 1.5 && max < 6.0,
                    "{surface:?} {degrees}° mean {mean} max {max}"
                );
            }
        }
    }

    fn preview(surface: SmoothSurface, degrees: f32) -> Vec<[f32; 2]> {
        let json = match surface {
            SmoothSurface::Skin => include_str!(
                "../../../../Graphic/character/authoring/arm_v2/smooth/skin.mesh_candidate.json"
            ),
            SmoothSurface::Sleeve => include_str!(
                "../../../../Graphic/character/authoring/arm_v2/smooth/sleeve.mesh_candidate.json"
            ),
        };
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        let key = if degrees == 60.0 {
            "preview_positions_60"
        } else {
            "preview_positions_90"
        };
        read_pairs(&value[key])
    }

    #[test]
    fn bind_landmarks_sit_on_the_near_arm_bones() {
        let world = super::super::weighted_mesh::bind_world();
        let mut out = Vec::new();
        let skinned = skin_smooth(
            SmoothSurface::Skin,
            &world,
            1.0,
            false,
            false,
            true,
            &mut out,
        )
        .unwrap();
        let landmarks = smooth_landmark_indices(SmoothSurface::Skin);
        let shoulder = world.get(UPPER_ARM_FRONT).unwrap().translation;
        let elbow = world.get(LOWER_ARM_FRONT).unwrap().translation;
        let wrist = world.get(HAND_FRONT).unwrap().translation;
        for (index, expected) in [
            (landmarks[0], shoulder),
            (landmarks[1], elbow),
            (landmarks[2], wrist),
        ] {
            let got = skinned.samples[index].position;
            let err = (got[0] - expected[0]).hypot(got[1] - expected[1]);
            assert!(
                err < 0.012,
                "landmark {index} err {err} got {got:?} expected {expected:?}"
            );
        }
        // Nearest grid vertex to the wrist bone, not a dedicated joint vertex.
        assert!(
            skinned.metrics.wrist_error < 6.0e-3,
            "wrist {}",
            skinned.metrics.wrist_error
        );
        assert_eq!(skinned.metrics.new_inversions, 0);
    }

    #[test]
    fn far_arm_reuses_the_painting_on_its_own_chain() {
        let world = super::super::weighted_mesh::bind_world();
        let mut near_out = Vec::new();
        let mut far_out = Vec::new();
        let near = skin_smooth(
            SmoothSurface::Skin,
            &world,
            1.0,
            false,
            false,
            true,
            &mut near_out,
        )
        .unwrap();
        let far = skin_far(
            SmoothSurface::Skin,
            &world,
            1.0,
            false,
            false,
            true,
            &mut far_out,
        )
        .unwrap();
        let landmarks = smooth_landmark_indices(SmoothSurface::Skin);
        let wrist = far.samples[landmarks[2]].position;
        let carried = world.get(HAND_BACK).unwrap().translation;
        let err = (wrist[0] - carried[0]).hypot(wrist[1] - carried[1]);
        assert!(err < 6.0e-3, "far wrist {err}");
        assert_eq!(far.metrics.new_inversions, 0);
        let near_elbow = near.samples[landmarks[1]].position;
        let far_elbow = far.samples[landmarks[1]].position;
        let separated = (near_elbow[0] - far_elbow[0]).hypot(near_elbow[1] - far_elbow[1]);
        assert!(separated > 0.05, "far elbow collapsed onto the near elbow");
        let started = std::time::Instant::now();
        for _ in 0..10 {
            let mut near_buf = Vec::new();
            let mut far_buf = Vec::new();
            skin_smooth(
                SmoothSurface::Skin,
                &world,
                1.15,
                false,
                false,
                false,
                &mut near_buf,
            )
            .unwrap();
            skin_far(
                SmoothSurface::Skin,
                &world,
                1.15,
                false,
                false,
                false,
                &mut far_buf,
            )
            .unwrap();
        }
        let skin_us = started.elapsed().as_micros();
        println!(
            "SKIN synthetic=true requested_characters=10 skinned_characters=10 regions_each=2 cpu_us={skin_us} frame_budget_fully_rendered=6 budget_vertices=2048 gpu=not_submitted vm=software_raster_not_native note=CPU skinning is not a rendered frame and not native GPU performance"
        );
        assert!(
            far.samples
                .iter()
                .all(|sample| sample.position[0].is_finite() && sample.uv[0].is_finite())
        );
    }

    #[test]
    fn bends_keep_the_wrist_on_the_hand_and_do_not_invert() {
        for degrees in [0.0, 60.0, 90.0, 120.0] {
            let world = posed(degrees);
            let mut out = Vec::new();
            let skinned = skin_smooth(
                SmoothSurface::Skin,
                &world,
                1.0,
                false,
                false,
                true,
                &mut out,
            )
            .unwrap();
            assert!(
                skinned.metrics.wrist_error < 6.0e-3,
                "{degrees}° wrist {}",
                skinned.metrics.wrist_error
            );
            assert_eq!(skinned.metrics.new_inversions, 0, "{degrees}° inversions");
            assert!(
                (skinned.metrics.elbow_width_ratio - 1.0).abs() < 0.04,
                "{degrees}° width {}",
                skinned.metrics.elbow_width_ratio
            );
            let sleeve = skin_smooth(
                SmoothSurface::Sleeve,
                &world,
                1.0,
                false,
                false,
                true,
                &mut out,
            )
            .unwrap();
            assert!(
                sleeve.metrics.wrist_error < 6.0e-3,
                "{degrees}° sleeve wrist {}",
                sleeve.metrics.wrist_error
            );
            assert_eq!(sleeve.metrics.new_inversions, 0);
        }
    }

    #[test]
    fn density_candidates_keep_landmarks_and_report_error() {
        let dense = super::arm(SmoothSurface::Skin);
        let grids = [(17, 97), (9, 49), (5, 49), (5, 33), (3, 33), (3, 17)];
        eprintln!(
            "DENSITY authored={}x{} integration_ds={:.4} viewport_h=13 screen=720 build={}",
            dense.cols,
            dense.rows,
            dense.integration_ds,
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        for (cols, rows) in grids {
            let resampled = super::resample_arm(dense, cols, rows);
            assert!(
                resampled.source_rows.contains(&0)
                    && resampled.source_rows.contains(&(dense.rows - 1))
                    && resampled.source_rows.contains(&dense.elbow_row)
                    && resampled
                        .source_rows
                        .contains(&(dense.shoulder_vertex / dense.cols))
                    && resampled
                        .source_rows
                        .contains(&(dense.wrist_vertex / dense.cols)),
                "{}x{} dropped a landmark row",
                cols,
                rows
            );
            assert!(
                resampled.source_cols.contains(&0)
                    && resampled.source_cols.contains(&(dense.cols - 1))
                    && resampled
                        .source_cols
                        .contains(&(dense.elbow_vertex % dense.cols))
            );
            let mut worst_px = 0.0_f32;
            let mut worst_silhouette_px = 0.0_f32;
            let mut worst_pose = 0.0_f32;
            let mut worst_uv = 0.0_f32;
            let mut skin_us = Vec::new();
            for degrees in [0.0, 30.0, 60.0, 90.0, 120.0] {
                let world = posed(degrees);
                let mut dense_out = Vec::new();
                let mut coarse_out = Vec::new();
                let started = std::time::Instant::now();
                let coarse = super::skin_fitted(
                    &resampled.arm,
                    &world,
                    1.15,
                    false,
                    false,
                    true,
                    ChainDrive::near_arm(),
                    &mut coarse_out,
                )
                .unwrap();
                skin_us.push(u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX));
                let dense_skin = super::skin_fitted(
                    dense,
                    &world,
                    1.15,
                    false,
                    false,
                    true,
                    ChainDrive::near_arm(),
                    &mut dense_out,
                )
                .unwrap();
                assert!(
                    coarse
                        .samples
                        .iter()
                        .all(|sample| sample.position[0].is_finite()
                            && sample.position[1].is_finite()
                            && sample.uv[0].is_finite()
                            && sample.uv[1].is_finite()),
                    "{degrees}° non-finite"
                );
                if cols >= 5 {
                    assert!(
                        coarse.metrics.wrist_error < 6.0e-3,
                        "{}x{} {degrees}° wrist {}",
                        resampled.arm.cols,
                        resampled.arm.rows,
                        coarse.metrics.wrist_error
                    );
                    assert_eq!(
                        coarse.metrics.new_inversions, 0,
                        "{}x{} {degrees}° inversions",
                        resampled.arm.cols, resampled.arm.rows
                    );
                    assert!(
                        (coarse.metrics.elbow_width_ratio - 1.0).abs() < 0.08,
                        "{}x{} {degrees}° width {}",
                        resampled.arm.cols,
                        resampled.arm.rows,
                        coarse.metrics.elbow_width_ratio
                    );
                } else {
                    eprintln!(
                        "DENSITY rejected={cols}x{rows} pose={degrees} wrist={} inversions={}",
                        coarse.metrics.wrist_error, coarse.metrics.new_inversions
                    );
                }
                let (max_err, silhouette) =
                    grid_error(dense, &dense_skin.samples, &resampled, &coarse.samples);
                let px = max_err / 13.0 * 720.0;
                let silhouette_px = silhouette / 13.0 * 720.0;
                if px > worst_px {
                    worst_px = px;
                    worst_pose = degrees;
                    worst_silhouette_px = silhouette_px;
                }
                let uv = uv_error(dense, &resampled);
                worst_uv = worst_uv.max(uv);
            }
            skin_us.sort_unstable();
            let median = skin_us[skin_us.len() / 2];
            let tris = resampled.arm.indices.len() / 3;
            eprintln!(
                "DENSITY requested={cols}x{rows} actual={}x{} verts={} tris={} indices={} worst_pose={worst_pose}° max_screen_px={worst_px:.3} silhouette_px={worst_silhouette_px:.3} max_uv={worst_uv:.5} skin_median_us={median}",
                resampled.arm.cols,
                resampled.arm.rows,
                resampled.arm.source.len(),
                tris,
                resampled.arm.indices.len(),
            );
            if cols >= 5 {
                assert!(
                    worst_px < 0.5,
                    "{cols}x{rows} moves the art by {worst_px:.3} screen px"
                );
                assert!(worst_uv < 0.01, "{cols}x{rows} uv error {worst_uv}");
            }
        }
        let selected = super::active_arm(SmoothSurface::Skin);
        assert_eq!(selected.cols, super::PRESENTATION_COLS);
        assert_eq!(selected.rows, super::PRESENTATION_ROWS);
    }

    #[test]
    #[ignore = "exports PNG pairs for visual comparison through the character-visual gate"]
    fn export_character_density_comparison() {
        let dense = super::arm(SmoothSurface::Skin);
        let selected =
            super::resample_arm(dense, super::PRESENTATION_COLS, super::PRESENTATION_ROWS);
        // Diagnostic PNGs go to PURGATORY_ARTIFACT_DIR when set, else the OS
        // temp dir, so the gate passes on any machine.
        let dir = std::env::var_os("PURGATORY_ARTIFACT_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("character-density");
        std::fs::create_dir_all(&dir).unwrap();
        for (name, degrees, preview, px_per_wu) in [
            ("gameplay_bind", 0.0_f32, 1.15_f32, 720.0 / 13.0),
            ("gameplay_elbow90", 90.0, 1.15, 720.0 / 13.0),
            ("gameplay_elbow120", 120.0, 1.15, 720.0 / 13.0),
            ("diag4x_elbow90", 90.0, 4.0, 720.0 / 13.0),
            ("inspect_elbow90", 90.0, 1.0, 900.0),
        ] {
            let world = posed(degrees);
            let mut dense_out = Vec::new();
            let mut coarse_out = Vec::new();
            let dense_skin = super::skin_fitted(
                dense,
                &world,
                preview,
                false,
                false,
                false,
                ChainDrive::near_arm(),
                &mut dense_out,
            )
            .unwrap();
            let coarse = super::skin_fitted(
                &selected.arm,
                &world,
                preview,
                false,
                false,
                false,
                ChainDrive::near_arm(),
                &mut coarse_out,
            )
            .unwrap();
            paint_mesh(
                &dense_skin.samples,
                &dense.indices,
                &dense.image,
                px_per_wu,
                &dir.join(format!("{name}_dense.png")),
            );
            paint_mesh(
                &coarse.samples,
                &selected.arm.indices,
                &dense.image,
                px_per_wu,
                &dir.join(format!("{name}_selected.png")),
            );
        }
    }

    fn paint_mesh(
        samples: &[SkinnedSample],
        indices: &[u16],
        texture: &image::RgbaImage,
        px_per_wu: f32,
        path: &std::path::Path,
    ) {
        let mut min_x = f32::MAX;
        let mut min_y = f32::MAX;
        let mut max_x = f32::MIN;
        let mut max_y = f32::MIN;
        for sample in samples {
            min_x = min_x.min(sample.position[0]);
            min_y = min_y.min(sample.position[1]);
            max_x = max_x.max(sample.position[0]);
            max_y = max_y.max(sample.position[1]);
        }
        let width = ((max_x - min_x) * px_per_wu).ceil().max(1.0) as u32 + 2;
        let height = ((max_y - min_y) * px_per_wu).ceil().max(1.0) as u32 + 2;
        let mut image = image::RgbaImage::from_pixel(width, height, image::Rgba([0, 0, 0, 0]));
        let to_px = |position: [f32; 2]| -> [f32; 2] {
            [
                (position[0] - min_x) * px_per_wu + 1.0,
                (max_y - position[1]) * px_per_wu + 1.0,
            ]
        };
        let tw = (texture.width().saturating_sub(1)) as f32;
        let th = (texture.height().saturating_sub(1)) as f32;
        for triangle in indices.chunks(3) {
            if triangle.len() < 3 {
                continue;
            }
            let ids = [
                usize::from(triangle[0]),
                usize::from(triangle[1]),
                usize::from(triangle[2]),
            ];
            let points = [
                to_px(samples[ids[0]].position),
                to_px(samples[ids[1]].position),
                to_px(samples[ids[2]].position),
            ];
            let min_px = points[0][0]
                .min(points[1][0])
                .min(points[2][0])
                .floor()
                .max(0.0) as i32;
            let max_px = points[0][0]
                .max(points[1][0])
                .max(points[2][0])
                .ceil()
                .min(width as f32 - 1.0) as i32;
            let min_py = points[0][1]
                .min(points[1][1])
                .min(points[2][1])
                .floor()
                .max(0.0) as i32;
            let max_py = points[0][1]
                .max(points[1][1])
                .max(points[2][1])
                .ceil()
                .min(height as f32 - 1.0) as i32;
            for y in min_py..=max_py {
                for x in min_px..=max_px {
                    let p = [x as f32 + 0.5, y as f32 + 0.5];
                    let w0 = edge(points[1], points[2], p);
                    let w1 = edge(points[2], points[0], p);
                    let w2 = edge(points[0], points[1], p);
                    let inside = (w0 >= 0.0 && w1 >= 0.0 && w2 >= 0.0)
                        || (w0 <= 0.0 && w1 <= 0.0 && w2 <= 0.0);
                    if !inside {
                        continue;
                    }
                    let sum = w0 + w1 + w2;
                    if sum.abs() < 1.0e-8 {
                        continue;
                    }
                    let (w0, w1, w2) = (w0 / sum, w1 / sum, w2 / sum);
                    let u = samples[ids[0]].uv[0] * w0
                        + samples[ids[1]].uv[0] * w1
                        + samples[ids[2]].uv[0] * w2;
                    let v = samples[ids[0]].uv[1] * w0
                        + samples[ids[1]].uv[1] * w1
                        + samples[ids[2]].uv[1] * w2;
                    let tx = (u.clamp(0.0, 1.0) * tw).round() as u32;
                    let ty = (v.clamp(0.0, 1.0) * th).round() as u32;
                    let pixel = *texture
                        .get_pixel(tx.min(texture.width() - 1), ty.min(texture.height() - 1));
                    if pixel[3] == 0 {
                        continue;
                    }
                    image.put_pixel(x as u32, y as u32, pixel);
                }
            }
        }
        image.save(path).expect("density comparison image");
    }

    fn edge(a: [f32; 2], b: [f32; 2], c: [f32; 2]) -> f32 {
        (c[0] - a[0]) * (b[1] - a[1]) - (c[1] - a[1]) * (b[0] - a[0])
    }

    fn grid_error(
        dense: &super::FittedArm,
        dense_samples: &[SkinnedSample],
        resampled: &super::ResampledArm,
        coarse_samples: &[SkinnedSample],
    ) -> (f32, f32) {
        let mut max_err = 0.0_f32;
        let mut silhouette = 0.0_f32;
        for row in 0..dense.rows {
            let row_span = resampled
                .source_rows
                .windows(2)
                .find(|span| span[0] <= row && row <= span[1]);
            let Some(span) = row_span else {
                continue;
            };
            let row_t = if span[1] == span[0] {
                0.0
            } else {
                (row - span[0]) as f32 / (span[1] - span[0]) as f32
            };
            let row_i = resampled
                .source_rows
                .iter()
                .position(|value| *value == span[0])
                .unwrap();
            let row_j = row_i + 1;
            for col in 0..dense.cols {
                let col_span = resampled
                    .source_cols
                    .windows(2)
                    .find(|span| span[0] <= col && col <= span[1]);
                let Some(col_span) = col_span else {
                    continue;
                };
                let col_t = if col_span[1] == col_span[0] {
                    0.0
                } else {
                    (col - col_span[0]) as f32 / (col_span[1] - col_span[0]) as f32
                };
                let col_i = resampled
                    .source_cols
                    .iter()
                    .position(|value| *value == col_span[0])
                    .unwrap();
                let col_j = col_i + 1;
                let sample =
                    |rr: usize, cc: usize| coarse_samples[rr * resampled.arm.cols + cc].position;
                let a = sample(row_i, col_i);
                let b = sample(row_i, col_j);
                let c = sample(row_j, col_i);
                let d = sample(row_j, col_j);
                let top = [a[0] + (b[0] - a[0]) * col_t, a[1] + (b[1] - a[1]) * col_t];
                let bottom = [c[0] + (d[0] - c[0]) * col_t, c[1] + (d[1] - c[1]) * col_t];
                let expected = [
                    top[0] + (bottom[0] - top[0]) * row_t,
                    top[1] + (bottom[1] - top[1]) * row_t,
                ];
                let got = dense_samples[row * dense.cols + col].position;
                let err = (got[0] - expected[0]).hypot(got[1] - expected[1]);
                max_err = max_err.max(err);
                if col == 0 || col + 1 == dense.cols {
                    silhouette = silhouette.max(err);
                }
            }
        }
        (max_err, silhouette)
    }

    fn uv_error(dense: &super::FittedArm, resampled: &super::ResampledArm) -> f32 {
        let mut max_err = 0.0_f32;
        for row in 0..dense.rows {
            let Some(span) = resampled
                .source_rows
                .windows(2)
                .find(|span| span[0] <= row && row <= span[1])
            else {
                continue;
            };
            let row_t = if span[1] == span[0] {
                0.0
            } else {
                (row - span[0]) as f32 / (span[1] - span[0]) as f32
            };
            let row_i = resampled
                .source_rows
                .iter()
                .position(|value| *value == span[0])
                .unwrap();
            for col in 0..dense.cols {
                let Some(col_span) = resampled
                    .source_cols
                    .windows(2)
                    .find(|span| span[0] <= col && col <= span[1])
                else {
                    continue;
                };
                let col_t = if col_span[1] == col_span[0] {
                    0.0
                } else {
                    (col - col_span[0]) as f32 / (col_span[1] - col_span[0]) as f32
                };
                let col_i = resampled
                    .source_cols
                    .iter()
                    .position(|value| *value == col_span[0])
                    .unwrap();
                let uv = |rr: usize, cc: usize| resampled.arm.uvs[rr * resampled.arm.cols + cc];
                let a = uv(row_i, col_i);
                let b = uv(row_i, col_i + 1);
                let c = uv(row_i + 1, col_i);
                let d = uv(row_i + 1, col_i + 1);
                let top = [a[0] + (b[0] - a[0]) * col_t, a[1] + (b[1] - a[1]) * col_t];
                let bottom = [c[0] + (d[0] - c[0]) * col_t, c[1] + (d[1] - c[1]) * col_t];
                let expected = [
                    top[0] + (bottom[0] - top[0]) * row_t,
                    top[1] + (bottom[1] - top[1]) * row_t,
                ];
                let got = dense.uvs[row * dense.cols + col];
                max_err = max_err.max((got[0] - expected[0]).hypot(got[1] - expected[1]));
            }
        }
        max_err
    }
}

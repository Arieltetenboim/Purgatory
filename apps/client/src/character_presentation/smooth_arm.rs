//! Art-first near arm. Source pixels stay in the PNG's own frame.
//!
//! The offline 60°/90° previews are a constant-width curve, not linear blend
//! skinning. Each cross-section keeps its bind offset from a vertical spine at
//! the source elbow X. Heading along that spine eases with `smoothstep` across
//! a 360-source-pixel window centered on the elbow Y. Candidate weights do not
//! drive this path.
//!
//! Fitting maps that spine onto the near-arm bones without resampling the
//! silhouette into the 7×3 diagnostic mesh. Lateral scale follows the upper-arm
//! scale so the shoulder cap stays round. The forearm is shortened onto the
//! chibi bone, and the image past the wrist covers the gap down to the hand
//! sprite. After the curve, the wrist spine is translated onto the forearm's
//! carried wrist so the hand meets the mesh. The whole shape is then carried
//! by the upper-arm world transform.

use std::sync::OnceLock;
use std::time::Instant;

use image::RgbaImage;
use purgatory_skeleton::{
    BIND_HAND_FRONT, BIND_LOWER_ARM_FRONT, BoneTransform, LOWER_ARM_FRONT, UPPER_ARM_FRONT,
    WorldPose,
};

use super::weighted_mesh::{ArmSkinMetrics, SkinnedArm, SkinnedSample};
use crate::asset_runtime::AssetRuntime;
use crate::renderer::SpriteTextureId;
use crate::skeleton_debug::scale_about_root;

pub(crate) const SMOOTH_SKIN_KEY: &str = "dev.weighted_arm.smooth_skin";
pub(crate) const SMOOTH_SLEEVE_KEY: &str = "dev.weighted_arm.smooth_sleeve";

const COLS: usize = 17;
const ROWS: usize = 97;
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
    FittedArm {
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
        image,
    }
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
    &arm(surface).indices
}

pub(crate) fn smooth_landmark_indices(surface: SmoothSurface) -> [usize; 3] {
    let fitted = arm(surface);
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
    let centers = integrate_source(&fitted.row_s, theta);
    fitted
        .source
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let row = index / COLS;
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

fn integrate_source(row_s: &[f32], theta: f32) -> Vec<[f32; 2]> {
    // Offsets from (elbow_x, elbow_y). Rest Y equals the source s.
    let mut centers = Vec::with_capacity(row_s.len());
    centers.push([0.0, row_s[0]]);
    for row in 1..row_s.len() {
        centers.push(step_source(
            centers[row - 1],
            row_s[row - 1],
            row_s[row],
            theta,
        ));
    }
    centers
}

fn step_source(start: [f32; 2], s0: f32, s1: f32, theta: f32) -> [f32; 2] {
    let mut cursor = start;
    let mut s = s0;
    let ds = (s1 - s0) / SUBSTEPS as f32;
    for _ in 0..SUBSTEPS {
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

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Skin the fitted art. `None` when this pose cannot drive the rig.
pub(crate) fn skin_smooth(
    surface: SmoothSurface,
    world: &WorldPose,
    scale: f32,
    facing_left: bool,
    pose_shading: bool,
    out: &mut Vec<SkinnedSample>,
) -> Option<SkinnedArm> {
    let upper = world.get(UPPER_ARM_FRONT)?;
    let forearm = world.get(LOWER_ARM_FRONT)?;
    let fitted = arm(surface);
    let carried_wrist = forearm.transform_point(BIND_HAND_FRONT.translation);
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
            shade_smooth(out, &fitted.source, fitted.elbow_x, &fitted.row_s, theta);
            elapsed_at_least_one(shade_started)
        } else {
            0
        };
        let metrics_started = Instant::now();
        let metrics = smooth_metrics(fitted, world, &fitted.local_rest, theta);
        let metrics_us = elapsed_at_least_one(metrics_started);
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
            samples: out.clone(),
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
    };
    let centers = integrate_local(&fitted.row_s, &curve);
    let wrist_center = spine_at(&fitted.row_s, &centers, fitted.wrist_s, &curve);
    let delta = sub(wrist_local, wrist_center);
    let curve_us = elapsed_at_least_one(curve_started);
    let vertex_started = Instant::now();
    out.clear();
    out.reserve(fitted.source.len());
    let mut posed_local = Vec::with_capacity(fitted.source.len());
    for (index, point) in fitted.source.iter().enumerate() {
        let row = index / COLS;
        let s = fitted.row_s[row];
        let beta = heading(s, theta);
        let lateral = (point[0] - fitted.elbow_x) * fitted.scale_lateral;
        let side = rotate(lateral_axis, beta);
        let mut position = add(centers[row], scale_vec(side, lateral));
        position = add(
            position,
            scale_vec(delta, smoothstep((s + TRANSITION_PX * 0.5) / TRANSITION_PX)),
        );
        posed_local.push(position);
        out.push(SkinnedSample {
            position: upper.transform_point(position),
            uv: fitted.uvs[index],
            color: [1.0, 1.0, 1.0, 1.0],
        });
    }
    let vertex_us = elapsed_at_least_one(vertex_started);
    let shade_us = if pose_shading {
        let shade_started = Instant::now();
        shade_smooth(out, &fitted.source, fitted.elbow_x, &fitted.row_s, theta);
        elapsed_at_least_one(shade_started)
    } else {
        0
    };
    let metrics_started = Instant::now();
    let metrics = smooth_metrics(fitted, world, &posed_local, theta);
    let metrics_us = elapsed_at_least_one(metrics_started);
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
        samples: out.clone(),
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
    let steps = SUBSTEPS.max(1) as f32;
    let ds = (s1 - s0) / steps;
    for _ in 0..SUBSTEPS {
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
    elbow_x: f32,
    row_s: &[f32],
    theta: f32,
) {
    let magnitude = (theta.abs() / 120.0_f32.to_radians()).clamp(0.0, 1.0);
    if magnitude <= 1.0e-4 {
        return;
    }
    let inside_sign = if theta >= 0.0 { 1.0 } else { -1.0 };
    for (index, sample) in samples.iter_mut().enumerate() {
        let s = row_s[index / COLS];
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
) -> ArmSkinMetrics {
    let Some(upper) = world.get(UPPER_ARM_FRONT) else {
        return ArmSkinMetrics::default();
    };
    let Some(forearm) = world.get(LOWER_ARM_FRONT) else {
        return ArmSkinMetrics::default();
    };
    let carried = forearm.transform_point(BIND_HAND_FRONT.translation);
    let wrist_world = upper.transform_point(posed_local[fitted.wrist_vertex]);
    let wrist_error = distance(wrist_world, carried);
    let row = fitted.elbow_row;
    let bind_width = row_width(&fitted.local_rest, row);
    let posed_width = row_width(posed_local, row);
    let ratio = if bind_width > 1.0e-5 {
        posed_width / bind_width
    } else {
        1.0
    };
    let bind_world: Vec<[f32; 2]> = fitted
        .local_rest
        .iter()
        .map(|point| upper_bind().transform_point(*point))
        .collect();
    let posed_world: Vec<[f32; 2]> = posed_local
        .iter()
        .map(|point| upper.transform_point(*point))
        .collect();
    let _ = theta;
    let baseline = triangle_signs(&bind_world, &fitted.indices);
    let current = triangle_signs(&posed_world, &fitted.indices);
    let new_inversions = baseline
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

fn row_width(points: &[[f32; 2]], row: usize) -> f32 {
    let start = row * COLS;
    let end = start + COLS;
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
    use purgatory_skeleton::{HAND_FRONT, LocalPose, evaluate, humanoid_v0};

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
        let skinned =
            skin_smooth(SmoothSurface::Skin, &world, 1.0, false, false, &mut out).unwrap();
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
    fn bends_keep_the_wrist_on_the_hand_and_do_not_invert() {
        for degrees in [0.0, 60.0, 90.0, 120.0] {
            let world = posed(degrees);
            let mut out = Vec::new();
            let skinned =
                skin_smooth(SmoothSurface::Skin, &world, 1.0, false, false, &mut out).unwrap();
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
            let sleeve =
                skin_smooth(SmoothSurface::Sleeve, &world, 1.0, false, false, &mut out).unwrap();
            assert!(sleeve.metrics.wrist_error < 6.0e-3);
            assert_eq!(sleeve.metrics.new_inversions, 0);
        }
    }
}

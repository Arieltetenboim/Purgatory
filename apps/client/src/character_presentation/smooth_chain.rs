//! Shared SmoothChain deformation for art-first limbs.
//!
//! Authored landmarks carry an illustrated reference bend. That bend is
//! unwrapped into arc-length samples, then a smoothstep heading blends across
//! the mid joint so the live pose bend is applied once. Topology is 5×33 unless
//! a measured change justifies otherwise.

use crate::renderer::MeshVertex;

pub const COLS: usize = 5;
pub const ROWS: usize = 33;

#[derive(Clone, Copy, Debug)]
pub struct SmoothChainSpec {
    pub dimensions: [f32; 2],
    pub landmarks: [[f32; 2]; 3],
    pub ppu: f32,
    /// Source-pixel window for the mid-joint smoothstep, relative to authored height.
    pub transition_frac: f32,
    /// Fraction of the authored end-cap kept on the deformable chain (rest overlaps the rigid hand/foot).
    pub cuff_keep: f32,
}

#[derive(Clone, Copy)]
struct PolySample {
    center: [f32; 2],
    tangent: [f32; 2],
    s: f32,
}

/// Skin one calibrated limb onto a live two-bone chain.
pub fn skin_chain(
    spec: SmoothChainSpec,
    shoulder: [f32; 2],
    mid: [f32; 2],
    end: [f32; 2],
    root: [f32; 2],
    scale: f32,
    facing_left: bool,
) -> Vec<MeshVertex> {
    let [source_shoulder, source_mid, source_end] = spec.landmarks;
    let authored = [
        [source_shoulder[0], 0.0],
        source_shoulder,
        source_mid,
        source_end,
        [source_end[0], spec.dimensions[1]],
    ];
    let authored_s = polyline_lengths(&authored);
    let authored_total = *authored_s.last().unwrap_or(&0.0);
    let upper_len = distance(shoulder, mid).max(1.0e-4);
    let lower_len = distance(mid, end).max(1.0e-4);
    let authored_upper = (authored_s[2] - authored_s[1]).max(1.0e-4);
    let authored_lower = (authored_s[3] - authored_s[2]).max(1.0e-4);
    // Keep the full authored shoulder/hip cap so limbs nest into torso/pelvis balls.
    let tip = (authored_s[1] - authored_s[0]) * (upper_len / authored_upper);
    // Keep enough cuff on the chain to overlap the rigid hand/foot.
    let cuff = (authored_s[4] - authored_s[3])
        * (lower_len / authored_lower)
        * spec.cuff_keep.clamp(0.0, 1.0);
    let upper_dir = normalize(sub(mid, shoulder));
    let lower_dir = normalize(sub(end, mid));
    let posed = [
        sub(shoulder, mul(upper_dir, tip)),
        shoulder,
        mid,
        end,
        add(end, mul(lower_dir, cuff)),
    ];
    let posed_s = polyline_lengths(&posed);
    let posed_total = *posed_s.last().unwrap_or(&0.0);
    let mid_authored_s = authored_s[2];
    let transition = (spec.transition_frac * spec.dimensions[1]).max(1.0);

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
        let posed_sample = sample_smooth_posed(
            &posed,
            &posed_s,
            along,
            mid_authored_s,
            transition,
            &authored_s,
        );
        let normal = [-posed_sample.tangent[1], posed_sample.tangent[0]];
        for col in 0..COLS {
            let u = col as f32 / (COLS - 1) as f32;
            let source_x_vertex = u * spec.dimensions[0];
            let lateral = (source_x_vertex - sample.center[0]) / spec.ppu * scale;
            let mut position = add(posed_sample.center, mul(normal, lateral));
            if facing_left {
                position[0] = root[0] * 2.0 - position[0];
            }
            vertices.push(MeshVertex {
                position,
                color: [1.0; 4],
                uv: [u, v],
            });
        }
    }
    vertices
}

pub fn grid_indices() -> Vec<u16> {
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

fn sample_smooth_posed(
    points: &[[f32; 2]],
    lengths: &[f32],
    s: f32,
    mid_authored_s: f32,
    transition: f32,
    authored_s: &[f32],
) -> PolySample {
    let hard = sample_polyline_at_s(points, lengths, s);
    // Blend tangents across the mid joint with the same smoothstep family as the
    // approved arm prototype, scaled into authored arc length.
    let authored_total = *authored_s.last().unwrap_or(&0.0);
    let posed_total = *lengths.last().unwrap_or(&0.0);
    if authored_total <= 1.0e-4 || posed_total <= 1.0e-4 {
        return hard;
    }
    let mid_posed = mid_authored_s / authored_total * posed_total;
    let half = (transition / authored_total * posed_total) * 0.5;
    let t = smoothstep((s - (mid_posed - half)) / (half * 2.0).max(1.0e-4));
    let upper = sample_polyline_at_s(points, lengths, (mid_posed - half).max(0.0));
    let lower = sample_polyline_at_s(points, lengths, (mid_posed + half).min(posed_total));
    let tangent = normalize(lerp(upper.tangent, lower.tangent, t));
    PolySample {
        center: hard.center,
        tangent,
        s: hard.s,
    }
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

fn smoothstep(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn distance(a: [f32; 2], b: [f32; 2]) -> f32 {
    let delta = sub(a, b);
    delta[0].hypot(delta[1])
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
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chain_emits_finite_5x33_grid() {
        let spec = SmoothChainSpec {
            dimensions: [96.0, 172.0],
            landmarks: [[48.0, 11.0], [38.0, 84.0], [47.0, 163.0]],
            ppu: 600.0,
            transition_frac: 0.35,
            cuff_keep: 0.85,
        };
        let verts = skin_chain(
            spec,
            [0.0, 0.5],
            [0.02, 0.35],
            [0.0, 0.2],
            [0.0, 0.0],
            1.15,
            false,
        );
        assert_eq!(verts.len(), COLS * ROWS);
        assert!(
            verts
                .iter()
                .all(|v| v.position[0].is_finite() && v.position[1].is_finite())
        );
        assert_eq!(grid_indices().len(), (COLS - 1) * (ROWS - 1) * 6);
    }
}

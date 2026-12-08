//! Viewport tools, camera navigation, and gizmo hit/math helpers (editor-only).

use purgatory_character_presentation::Facing;
use purgatory_character_presentation::master_v1::{
    engine_local_translation_for_art_world_joint, unpresent_point,
};
use purgatory_character_presentation::scale::CHARACTER_VISUAL_SCALE_115;
use purgatory_skeleton::{BoneIndex, BoneTransform, LocalPose, WorldPose, humanoid_v0};

use crate::preview::{PreviewCamera, fit_preview_camera, mirror_x};
use crate::snap::{JointSnapSettings, snap_joint_rotation};

/// Screen-space rotation ring radius (pixels).
pub const ROTATE_RING_RADIUS_PX: f32 = 56.0;
/// Half-width of the rotatable ring annulus (pixels).
pub const ROTATE_RING_HIT_HALF_PX: f32 = 14.0;
/// Translation axis handle length (pixels).
pub const TRANSLATE_AXIS_LEN_PX: f32 = 48.0;
/// Free-move handle hit radius (pixels).
pub const TRANSLATE_FREE_HIT_PX: f32 = 8.0;
/// Axis handle hit half-width (pixels).
pub const TRANSLATE_AXIS_HIT_PX: f32 = 7.0;

pub const FINE_SCALE: f32 = 0.1;
pub const DEFAULT_CTRL_SNAP_DEG: f32 = 5.0;
/// Minimum rotation change before a transform transaction mutates the document.
pub const ROTATE_MOVE_EPS_RAD: f32 = 0.5_f32.to_radians();
/// Minimum translation change (engine-local units) before mutating.
pub const TRANSLATE_MOVE_EPS: f32 = 1.0e-4;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ViewportTool {
    #[default]
    Select,
    Rotate,
    Translate,
}

impl ViewportTool {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Select => "Select",
            Self::Rotate => "Rotate",
            Self::Translate => "Translate",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GizmoHandle {
    RotateRing,
    TranslateX,
    TranslateY,
    TranslateFree,
}

/// User zoom/pan layered on top of the fitted working volume. Editor state only.
#[derive(Clone, Copy, Debug)]
pub struct ViewportNav {
    pub zoom: f32,
    pub pan: [f32; 2],
}

impl Default for ViewportNav {
    fn default() -> Self {
        Self {
            zoom: 1.0,
            pan: [0.0, 0.0],
        }
    }
}

impl ViewportNav {
    pub const ZOOM_MIN: f32 = 0.25;
    pub const ZOOM_MAX: f32 = 8.0;

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn frame_character(&mut self) {
        self.reset();
    }

    #[must_use]
    pub fn compose(&self, left: f32, top: f32, width: f32, height: f32) -> PreviewCamera {
        let fit = fit_preview_camera(left, top, width, height);
        let zoom = self.zoom.clamp(Self::ZOOM_MIN, Self::ZOOM_MAX);
        PreviewCamera {
            origin: [fit.origin[0] + self.pan[0], fit.origin[1] + self.pan[1]],
            scale: fit.scale * zoom,
        }
    }

    /// Cursor-centered zoom. `cursor_canvas` is in the same space as [`PreviewCamera::to_canvas`].
    pub fn zoom_at_cursor(
        &mut self,
        left: f32,
        top: f32,
        width: f32,
        height: f32,
        cursor_canvas: [f32; 2],
        factor: f32,
    ) {
        let before = self.compose(left, top, width, height);
        let world_before = before.to_world(cursor_canvas);
        let old_zoom = self.zoom.clamp(Self::ZOOM_MIN, Self::ZOOM_MAX);
        let new_zoom = (old_zoom * factor).clamp(Self::ZOOM_MIN, Self::ZOOM_MAX);
        if (new_zoom - old_zoom).abs() < 1.0e-6 {
            return;
        }
        self.zoom = new_zoom;
        let fit = fit_preview_camera(left, top, width, height);
        let new_scale = fit.scale * self.zoom;
        let desired_origin = [
            cursor_canvas[0] - world_before[0] * new_scale,
            cursor_canvas[1] + world_before[1] * new_scale,
        ];
        self.pan = [
            desired_origin[0] - fit.origin[0],
            desired_origin[1] - fit.origin[1],
        ];
    }

    pub fn pan_by_pixels(&mut self, delta_canvas: [f32; 2]) {
        self.pan[0] += delta_canvas[0];
        self.pan[1] += delta_canvas[1];
    }
}

/// Wrap angle delta into (−π, π] so crossing ±180° does not jump.
#[must_use]
pub fn normalize_angle_delta(delta: f32) -> f32 {
    if !delta.is_finite() {
        return 0.0;
    }
    let mut d = delta;
    while d > std::f32::consts::PI {
        d -= std::f32::consts::TAU;
    }
    while d <= -std::f32::consts::PI {
        d += std::f32::consts::TAU;
    }
    d
}

/// Incremental precision: scale only the latest pointer step (no retroactive rescale).
#[must_use]
pub fn precision_step(raw_step: f32, fine: bool) -> f32 {
    if fine {
        raw_step * FINE_SCALE
    } else {
        raw_step
    }
}

#[must_use]
pub fn precision_step2(raw_step: [f32; 2], fine: bool) -> [f32; 2] {
    [
        precision_step(raw_step[0], fine),
        precision_step(raw_step[1], fine),
    ]
}

/// Apply Ctrl snap (default 5°) or the sticky joint-snap toggle — never both stacked.
#[must_use]
pub fn apply_rotation_snap(radians: f32, ctrl: bool, joint_snap: JointSnapSettings) -> f32 {
    if ctrl {
        return snap_joint_rotation(
            radians,
            JointSnapSettings {
                enabled: true,
                step_deg: DEFAULT_CTRL_SNAP_DEG,
            },
        );
    }
    snap_joint_rotation(radians, joint_snap)
}

/// Resolve which gizmo handle should own a drag.
///
/// egui reports `drag_started` only after the pointer has moved past a threshold.
/// Hit-testing at that later position often misses a thin ring/axis that was under
/// the **press** origin. Prefer `press_canvas` when available.
#[must_use]
pub fn resolve_gizmo_press(
    tool: ViewportTool,
    joint_canvas: [f32; 2],
    press_canvas: [f32; 2],
    drag_canvas: [f32; 2],
    translation_ok: bool,
) -> Option<GizmoHandle> {
    hit_gizmo(tool, joint_canvas, press_canvas, translation_ok).or_else(|| {
        // Fallback only if press was somehow unavailable; drag position alone is unreliable.
        let _ = drag_canvas;
        None
    })
}

/// Hit-test gizmos in canvas pixels around `joint_canvas`.
#[must_use]
pub fn hit_gizmo(
    tool: ViewportTool,
    joint_canvas: [f32; 2],
    pointer_canvas: [f32; 2],
    translation_ok: bool,
) -> Option<GizmoHandle> {
    let dx = pointer_canvas[0] - joint_canvas[0];
    let dy = pointer_canvas[1] - joint_canvas[1];
    match tool {
        ViewportTool::Select => None,
        ViewportTool::Rotate => {
            let dist = (dx * dx + dy * dy).sqrt();
            let r = ROTATE_RING_RADIUS_PX;
            if (dist - r).abs() <= ROTATE_RING_HIT_HALF_PX {
                Some(GizmoHandle::RotateRing)
            } else {
                None
            }
        }
        ViewportTool::Translate => {
            if !translation_ok {
                return None;
            }
            if dx * dx + dy * dy <= TRANSLATE_FREE_HIT_PX * TRANSLATE_FREE_HIT_PX {
                return Some(GizmoHandle::TranslateFree);
            }
            // X handle: horizontal axis to the right (canvas +X).
            if dy.abs() <= TRANSLATE_AXIS_HIT_PX
                && (-TRANSLATE_AXIS_HIT_PX..=TRANSLATE_AXIS_LEN_PX + TRANSLATE_AXIS_HIT_PX)
                    .contains(&dx)
            {
                return Some(GizmoHandle::TranslateX);
            }
            // Y handle: canvas −Y is world +Y.
            if dx.abs() <= TRANSLATE_AXIS_HIT_PX
                && (-(TRANSLATE_AXIS_LEN_PX + TRANSLATE_AXIS_HIT_PX)..=TRANSLATE_AXIS_HIT_PX)
                    .contains(&dy)
            {
                return Some(GizmoHandle::TranslateY);
            }
            None
        }
    }
}

/// Engine-local translation from an engine-world joint target (parent inverse).
#[must_use]
pub fn engine_local_translation_from_engine_world(
    world: &WorldPose,
    bone: BoneIndex,
    engine_world_target: [f32; 2],
) -> Option<[f32; 2]> {
    let def = humanoid_v0();
    let parent_xf = match def.parent(bone) {
        Some(parent) => world.get(parent)?,
        None => BoneTransform::IDENTITY,
    };
    Some(parent_xf.inverse().transform_point(engine_world_target))
}

/// Full Art Rig pipeline: presentation point → unpresent → art world → retarget inverse → engine local.
#[must_use]
pub fn engine_local_translation_from_presentation(
    engine_local: &LocalPose,
    bone: BoneIndex,
    presentation_xy: [f32; 2],
    facing_left: bool,
) -> Option<[f32; 2]> {
    let art_world = purgatory_character_presentation::master_v1::retarget_art_world(engine_local)?;
    let root = art_world.get(purgatory_skeleton::ROOT)?.translation;
    let facing = if facing_left {
        Facing::Left
    } else {
        Facing::Right
    };
    let art_world_target =
        unpresent_point(presentation_xy, root, CHARACTER_VISUAL_SCALE_115, facing);
    engine_local_translation_for_art_world_joint(engine_local, bone, art_world_target)
}

/// Convert canvas pointer to engine-world coordinates (Facing Left un-mirrors about `root_x`).
#[must_use]
pub fn canvas_to_engine_world(
    cam: &PreviewCamera,
    canvas: [f32; 2],
    facing_left: bool,
    root_x: f32,
) -> [f32; 2] {
    let w = cam.to_world(canvas);
    if facing_left { mirror_x(w, root_x) } else { w }
}

/// Constrain a presentation/world delta to the active translate handle.
#[must_use]
pub fn constrain_translation_delta(handle: GizmoHandle, delta: [f32; 2]) -> [f32; 2] {
    match handle {
        GizmoHandle::TranslateX => [delta[0], 0.0],
        GizmoHandle::TranslateY => [0.0, delta[1]],
        GizmoHandle::TranslateFree => delta,
        GizmoHandle::RotateRing => [0.0, 0.0],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{LocalPose, PELVIS, TORSO, evaluate, humanoid_v0};

    #[test]
    fn normalize_angle_delta_crosses_pi_without_jump() {
        let a = std::f32::consts::PI - 0.01;
        let b = -std::f32::consts::PI + 0.01;
        let d = normalize_angle_delta(b - a);
        assert!(d > 0.0 && d < 0.05, "expected small positive wrap, got {d}");
    }

    #[test]
    fn precision_step_does_not_rescale_prior_when_applied_incrementally() {
        let mut accum = 0.0;
        accum += precision_step(1.0, false);
        accum += precision_step(1.0, true);
        assert!((accum - 1.1).abs() < 1e-6);
    }

    #[test]
    fn engine_world_parent_inverse_with_rotated_parent() {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(PELVIS).unwrap().rotation = std::f32::consts::FRAC_PI_2;
        local.get_mut(TORSO).unwrap().translation = [0.05, 0.12];
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        let target = world.get(TORSO).unwrap().translation;
        let recovered = engine_local_translation_from_engine_world(&world, TORSO, target).unwrap();
        assert!((recovered[0] - 0.05).abs() < 1e-5);
        assert!((recovered[1] - 0.12).abs() < 1e-5);
    }

    #[test]
    fn art_presentation_translation_round_trip_both_facings() {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(PELVIS).unwrap().rotation = 0.35;
        local.get_mut(TORSO).unwrap().translation = [0.04, 0.18];
        for facing_left in [false, true] {
            let joints = crate::master_v1_preview::art_rig_joints(&local, facing_left).unwrap();
            let present = joints[TORSO.as_usize()];
            let recovered =
                engine_local_translation_from_presentation(&local, TORSO, present, facing_left)
                    .unwrap();
            assert!(
                (recovered[0] - 0.04).abs() < 1e-4,
                "facing_left={facing_left} tx {}",
                recovered[0]
            );
            assert!(
                (recovered[1] - 0.18).abs() < 1e-4,
                "facing_left={facing_left} ty {}",
                recovered[1]
            );
        }
    }

    #[test]
    fn viewport_nav_zoom_keeps_cursor_world_stable() {
        let mut nav = ViewportNav::default();
        let cam0 = nav.compose(0.0, 0.0, 800.0, 600.0);
        let cursor = [400.0, 300.0];
        let world0 = cam0.to_world(cursor);
        nav.zoom_at_cursor(0.0, 0.0, 800.0, 600.0, cursor, 2.0);
        let cam1 = nav.compose(0.0, 0.0, 800.0, 600.0);
        let world1 = cam1.to_world(cursor);
        assert!((world0[0] - world1[0]).abs() < 1e-3);
        assert!((world0[1] - world1[1]).abs() < 1e-3);
    }

    #[test]
    fn gizmo_hit_uses_press_origin_not_post_threshold_drag_pos() {
        // Regression: drag_started position has already left the thin ring.
        let joint = [200.0, 200.0];
        let press = [200.0 + ROTATE_RING_RADIUS_PX, 200.0];
        let after_threshold = [200.0 + ROTATE_RING_RADIUS_PX - 18.0, 200.0];
        assert_eq!(
            hit_gizmo(ViewportTool::Rotate, joint, press, false),
            Some(GizmoHandle::RotateRing)
        );
        assert_eq!(
            hit_gizmo(ViewportTool::Rotate, joint, after_threshold, false),
            None,
            "post-threshold pointer is inside the ring and must not be required for hit"
        );
        assert_eq!(
            resolve_gizmo_press(ViewportTool::Rotate, joint, press, after_threshold, false),
            Some(GizmoHandle::RotateRing)
        );
    }

    #[test]
    fn translate_axis_hit_at_press_survives_inward_drag_threshold() {
        let joint = [100.0, 100.0];
        let press = [100.0 + TRANSLATE_AXIS_LEN_PX * 0.7, 100.0];
        let after = [100.0 + 2.0, 100.0]; // near free handle after threshold travel
        assert_eq!(
            hit_gizmo(ViewportTool::Translate, joint, press, true),
            Some(GizmoHandle::TranslateX)
        );
        // After moving toward the joint, drag position alone may resolve Free instead of X.
        assert_eq!(
            resolve_gizmo_press(ViewportTool::Translate, joint, press, after, true),
            Some(GizmoHandle::TranslateX)
        );
    }
}

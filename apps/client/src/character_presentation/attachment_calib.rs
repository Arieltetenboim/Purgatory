//! Temporary DEV-only attachment and layer calibration for Full-Body V1.
//!
//! Offsets are attachment-local **source pixels** (+X texture right, +Y toward
//! texture top). Effective pivot:
//! `x = authored_x - offset_x`, `y = authored_y + offset_y`.
//! Rotation is degrees CCW added to the authored local bind rotation.
//! Does not write authored assets; export JSON for owner review.

use std::collections::BTreeMap;

use purgatory_skeleton::{
    BoneIndex, FOOT_BACK, FOOT_FRONT, HAND_BACK, HAND_FRONT, HEAD, LOWER_ARM_FRONT, PELVIS, ROOT,
    TORSO, UPPER_ARM_FRONT, WorldPose,
};

use crate::renderer::DrawQuad;
use crate::skeleton_debug::{sanitize_preview_scale, scale_about_root};

use super::full_body::{FullBodyAppearance, FullBodyLayer, connect};
use super::state::Facing;

pub const CALIB_PPU: f32 = 600.0;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Hash)]
pub(crate) enum RigidAttachId {
    #[default]
    HandNear,
    HandFar,
    FootNear,
    FootFar,
    BootNear,
    BootFar,
    Head,
    HairBack,
    HairFront,
    Torso,
    Pelvis,
    ClothVest,
    Trousers,
    LeatherChest,
    BeltTunic,
    Bracer,
    Pauldron,
}

impl RigidAttachId {
    pub(crate) const ALL: [Self; 17] = [
        Self::HandNear,
        Self::HandFar,
        Self::FootNear,
        Self::FootFar,
        Self::BootNear,
        Self::BootFar,
        Self::Head,
        Self::HairBack,
        Self::HairFront,
        Self::Torso,
        Self::Pelvis,
        Self::ClothVest,
        Self::Trousers,
        Self::LeatherChest,
        Self::BeltTunic,
        Self::Bracer,
        Self::Pauldron,
    ];

    pub(crate) const fn as_str(self) -> &'static str {
        match self {
            Self::HandNear => "hand_near",
            Self::HandFar => "hand_far",
            Self::FootNear => "foot_near",
            Self::FootFar => "foot_far",
            Self::BootNear => "boot_near",
            Self::BootFar => "boot_far",
            Self::Head => "base_head",
            Self::HairBack => "hair_back",
            Self::HairFront => "hair_front",
            Self::Torso => "base_torso",
            Self::Pelvis => "base_pelvis",
            Self::ClothVest => "cloth_vest",
            Self::Trousers => "trousers",
            Self::LeatherChest => "leather_chest",
            Self::BeltTunic => "belt_tunic",
            Self::Bracer => "bracer",
            Self::Pauldron => "pauldron",
        }
    }

    pub(crate) fn visible_in(self, appearance: FullBodyAppearance) -> bool {
        FullBodyLayer::Rigid(self).available_in(appearance)
    }

    pub(crate) const fn bone_name(self) -> &'static str {
        match self {
            Self::HandNear => "HAND_FRONT",
            Self::HandFar => "HAND_BACK",
            Self::FootNear | Self::BootNear => "FOOT_FRONT",
            Self::FootFar | Self::BootFar => "FOOT_BACK",
            Self::Head | Self::HairBack | Self::HairFront => "HEAD",
            Self::Torso | Self::ClothVest | Self::LeatherChest => "TORSO",
            Self::Pelvis | Self::Trousers | Self::BeltTunic => "PELVIS",
            Self::Bracer => "LOWER_ARM_FRONT",
            Self::Pauldron => "UPPER_ARM_FRONT",
        }
    }

    pub(crate) fn bone(self) -> BoneIndex {
        match self {
            Self::HandNear => HAND_FRONT,
            Self::HandFar => HAND_BACK,
            Self::FootNear | Self::BootNear => FOOT_FRONT,
            Self::FootFar | Self::BootFar => FOOT_BACK,
            Self::Head | Self::HairBack | Self::HairFront => HEAD,
            Self::Torso | Self::ClothVest | Self::LeatherChest => TORSO,
            Self::Pelvis | Self::Trousers | Self::BeltTunic => PELVIS,
            Self::Bracer => LOWER_ARM_FRONT,
            Self::Pauldron => UPPER_ARM_FRONT,
        }
    }

    /// Default pivot in source pixels for the full-body fit.
    pub(crate) fn authored_pivot_px(self) -> [f32; 2] {
        match self {
            Self::HandNear => connect::HAND_NEAR,
            Self::HandFar => connect::HAND_FAR,
            Self::FootNear => connect::FOOT_NEAR,
            Self::FootFar => connect::FOOT_FAR,
            Self::BootNear => connect::BOOT_NEAR,
            Self::BootFar => connect::BOOT_FAR,
            Self::Head => connect::HEAD,
            Self::HairBack | Self::HairFront => connect::HAIR,
            Self::Torso => connect::TORSO,
            Self::Pelvis => connect::PELVIS,
            Self::ClothVest => [52.0, 66.0],
            Self::Trousers => [71.0, 70.0],
            Self::LeatherChest => [61.0, 62.0],
            Self::BeltTunic => [70.0, 61.0],
            Self::Bracer => connect::BRACER,
            Self::Pauldron => connect::PAULDRON,
        }
    }

    /// Authored local bind rotation in degrees (nonzero for hands).
    pub(crate) fn authored_local_rotation_deg(self) -> f32 {
        match self {
            Self::HandNear => connect::HAND_NEAR_LOCAL_ROT.to_degrees(),
            Self::HandFar => connect::HAND_FAR_LOCAL_ROT.to_degrees(),
            _ => 0.0,
        }
    }

    /// Original anatomical landmark in source pixels (wrist/ankle lip or authored pivot).
    pub(crate) fn anatomical_landmark_px(self) -> [f32; 2] {
        match self {
            Self::HandNear => [8.0, 43.0],
            Self::HandFar => [8.0, 45.0],
            Self::FootNear => [40.0, 6.0],
            Self::FootFar => [39.0, 6.0],
            Self::BootNear => [35.0, 2.0],
            Self::BootFar => [32.0, 2.0],
            other => other.authored_pivot_px(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct AttachOverride {
    /// Attachment-local source-pixel offset (+X right, +Y toward texture top).
    pub offset_x_px: f32,
    pub offset_y_px: f32,
    /// Degrees CCW added to authored local rotation.
    pub rot_deg_delta: f32,
}

impl AttachOverride {
    pub(crate) fn is_identity(self) -> bool {
        self.offset_x_px == 0.0 && self.offset_y_px == 0.0 && self.rot_deg_delta == 0.0
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct AttachmentCalibSession {
    pub enabled: bool,
    pub selected: RigidAttachId,
    pub overrides: BTreeMap<RigidAttachId, AttachOverride>,
    pub selected_layer: Option<FullBodyLayer>,
    layer_orders: BTreeMap<FullBodyAppearance, Vec<FullBodyLayer>>,
    layer_visibility: BTreeMap<(FullBodyAppearance, FullBodyLayer), bool>,
    pub last_export: String,
}

impl AttachmentCalibSession {
    pub(crate) fn override_for(&self, id: RigidAttachId) -> AttachOverride {
        self.overrides.get(&id).copied().unwrap_or_default()
    }

    pub(crate) fn set_override(&mut self, id: RigidAttachId, value: AttachOverride) {
        if value.is_identity() {
            self.overrides.remove(&id);
        } else {
            self.overrides.insert(id, value);
        }
    }

    pub(crate) fn reset_selected(&mut self) {
        self.overrides.remove(&self.selected);
    }

    pub(crate) fn reset_all(&mut self) {
        self.overrides.clear();
    }

    pub(crate) fn layer_order(&self, appearance: FullBodyAppearance) -> Vec<FullBodyLayer> {
        self.layer_orders
            .get(&appearance)
            .cloned()
            .unwrap_or_else(|| {
                FullBodyLayer::DEFAULT_ORDER
                    .iter()
                    .copied()
                    .filter(|layer| layer.available_in(appearance))
                    .collect()
            })
    }

    pub(crate) fn move_layer(&mut self, appearance: FullBodyAppearance, from: usize, to: usize) {
        let mut order = self.layer_order(appearance);
        if from < order.len() && to < order.len() && from != to {
            let part = order.remove(from);
            order.insert(to, part);
            if order.iter().copied().eq(FullBodyLayer::DEFAULT_ORDER
                .iter()
                .copied()
                .filter(|layer| layer.available_in(appearance)))
            {
                self.reset_layer_order(appearance);
            } else {
                self.layer_orders.insert(appearance, order);
            }
        }
    }

    pub(crate) fn reset_layer_order(&mut self, appearance: FullBodyAppearance) {
        self.layer_orders.remove(&appearance);
    }

    pub(crate) fn layer_visible(
        &self,
        appearance: FullBodyAppearance,
        layer: FullBodyLayer,
    ) -> bool {
        self.layer_visibility
            .get(&(appearance, layer))
            .copied()
            .unwrap_or_else(|| layer.visible_by_default())
    }

    pub(crate) fn set_layer_visible(
        &mut self,
        appearance: FullBodyAppearance,
        layer: FullBodyLayer,
        visible: bool,
    ) {
        let key = (appearance, layer);
        if visible == layer.visible_by_default() {
            self.layer_visibility.remove(&key);
        } else {
            self.layer_visibility.insert(key, visible);
        }
    }

    pub(crate) fn reset_layer_visibility(&mut self, appearance: FullBodyAppearance) {
        self.layer_visibility
            .retain(|(mode, _), _| *mode != appearance);
    }

    pub(crate) fn snapshot(&self) -> AttachmentCalibSnapshot {
        AttachmentCalibSnapshot {
            enabled: self.enabled,
            selected: self.selected,
            overrides: self.overrides.clone(),
            layer_orders: self.layer_orders.clone(),
            layer_visibility: self.layer_visibility.clone(),
        }
    }

    pub(crate) fn export_json(&self) -> String {
        export_json(self)
    }
}

/// Cheap copy passed into the draw path each frame.
#[derive(Clone, Debug, Default)]
pub(crate) struct AttachmentCalibSnapshot {
    pub enabled: bool,
    pub selected: RigidAttachId,
    pub overrides: BTreeMap<RigidAttachId, AttachOverride>,
    layer_orders: BTreeMap<FullBodyAppearance, Vec<FullBodyLayer>>,
    layer_visibility: BTreeMap<(FullBodyAppearance, FullBodyLayer), bool>,
}

impl AttachmentCalibSnapshot {
    pub(crate) fn layer_order(&self, appearance: FullBodyAppearance) -> Option<&[FullBodyLayer]> {
        if self.enabled {
            self.layer_orders.get(&appearance).map(Vec::as_slice)
        } else {
            None
        }
    }

    pub(crate) fn layer_visible(
        &self,
        appearance: FullBodyAppearance,
        layer: FullBodyLayer,
    ) -> bool {
        if self.enabled
            && let Some(&visible) = self.layer_visibility.get(&(appearance, layer))
        {
            return visible;
        }
        layer.visible_by_default()
    }

    pub(crate) fn resolve(&self, id: RigidAttachId) -> ResolvedAttach {
        let authored_pivot = id.authored_pivot_px();
        let authored_rot = id.authored_local_rotation_deg();
        let o = if self.enabled {
            self.overrides.get(&id).copied().unwrap_or_default()
        } else {
            AttachOverride::default()
        };
        ResolvedAttach {
            id,
            authored_pivot_px: authored_pivot,
            offset_px: [o.offset_x_px, o.offset_y_px],
            pivot_px: effective_pivot(authored_pivot, o.offset_x_px, o.offset_y_px),
            authored_local_rotation_deg: authored_rot,
            local_rotation_delta_deg: o.rot_deg_delta,
            local_rotation_deg: authored_rot + o.rot_deg_delta,
            landmark_px: id.anatomical_landmark_px(),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ResolvedAttach {
    pub id: RigidAttachId,
    pub authored_pivot_px: [f32; 2],
    pub offset_px: [f32; 2],
    pub pivot_px: [f32; 2],
    pub authored_local_rotation_deg: f32,
    pub local_rotation_delta_deg: f32,
    pub local_rotation_deg: f32,
    pub landmark_px: [f32; 2],
}

/// Amendment Y convention: positive offset_y moves artwork toward texture top.
#[must_use]
pub(crate) fn effective_pivot(authored: [f32; 2], offset_x: f32, offset_y: f32) -> [f32; 2] {
    [authored[0] - offset_x, authored[1] + offset_y]
}

#[must_use]
#[allow(clippy::too_many_arguments)]
pub(crate) fn art_pixel_to_world(
    bone_translation: [f32; 2],
    bone_rotation: f32,
    local_rotation: f32,
    pivot_px: [f32; 2],
    pixel: [f32; 2],
    root: [f32; 2],
    preview_scale: f32,
    facing: Facing,
) -> [f32; 2] {
    let scale = sanitize_preview_scale(preview_scale);
    let local = [
        (pixel[0] - pivot_px[0]) / CALIB_PPU * scale,
        (pivot_px[1] - pixel[1]) / CALIB_PPU * scale,
    ];
    let rot = bone_rotation + local_rotation;
    let (s, c) = rot.sin_cos();
    let rotated = [local[0] * c - local[1] * s, local[0] * s + local[1] * c];
    let bone = scale_about_root(bone_translation, root, scale);
    let mut world = [bone[0] + rotated[0], bone[1] + rotated[1]];
    if facing == Facing::Left {
        world[0] = root[0] * 2.0 - world[0];
    }
    world
}

pub(crate) fn calib_markers(
    world: &WorldPose,
    preview_scale: f32,
    facing: Facing,
    resolved: ResolvedAttach,
) -> Vec<DrawQuad> {
    let scale = sanitize_preview_scale(preview_scale);
    let Some(xf) = world.get(resolved.id.bone()) else {
        return Vec::new();
    };
    let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
    let mirror = |p: [f32; 2]| -> [f32; 2] {
        if facing == Facing::Left {
            [root[0] * 2.0 - p[0], p[1]]
        } else {
            p
        }
    };
    let bone = mirror(scale_about_root(xf.translation, root, scale));
    // Effective pivot pixel maps onto the bone origin by push_rigid contract.
    let eff_pivot_world = bone;
    let landmark = art_pixel_to_world(
        xf.translation,
        xf.rotation,
        resolved.local_rotation_deg.to_radians(),
        resolved.pivot_px,
        resolved.landmark_px,
        root,
        preview_scale,
        facing,
    );
    vec![
        // 1) Owning bone joint
        DrawQuad::rect(bone, [0.022 * scale, 0.022 * scale], [0.2, 0.85, 1.0, 0.95]),
        // 2) Effective pivot (coincides with bone under push_rigid)
        DrawQuad::rect(
            eff_pivot_world,
            [0.012 * scale, 0.012 * scale],
            [0.35, 1.0, 0.45, 0.95],
        ),
        // 3) Transformed original anatomical landmark
        DrawQuad::rect(
            landmark,
            [0.016 * scale, 0.016 * scale],
            [1.0, 0.85, 0.2, 0.95],
        ),
    ]
}

fn export_json(session: &AttachmentCalibSession) -> String {
    let mut lines = Vec::new();
    lines.push("{".to_string());
    lines.push("  \"kind\": \"purgatory_full_body_attachment_calib_v1\",".to_string());
    lines.push(format!("  \"ppu\": {CALIB_PPU},"));
    lines.push("  \"offset_space\": \"attachment_local_source_pixels\",".to_string());
    lines.push(
        "  \"pivot_formula\": \"pivot_x=authored_x-offset_x; pivot_y=authored_y+offset_y\","
            .to_string(),
    );
    lines.push("  \"attachments\": [".to_string());
    let mut modified: Vec<_> = session
        .overrides
        .iter()
        .filter(|(_, o)| !o.is_identity())
        .collect();
    modified.sort_by_key(|(id, _)| *id);
    for (i, (id, _)) in modified.iter().enumerate() {
        let r = session.snapshot().resolve(**id);
        let comma = if i + 1 == modified.len() { "" } else { "," };
        lines.push("    {".to_string());
        lines.push(format!("      \"id\": \"{}\",", id.as_str()));
        lines.push(format!("      \"bone\": \"{}\",", id.bone_name()));
        lines.push(format!(
            "      \"authored_pivot_px\": [{}, {}],",
            fmt_num(r.authored_pivot_px[0]),
            fmt_num(r.authored_pivot_px[1])
        ));
        lines.push(format!(
            "      \"offset_px\": [{}, {}],",
            fmt_num(r.offset_px[0]),
            fmt_num(r.offset_px[1])
        ));
        lines.push(format!(
            "      \"pivot_px\": [{}, {}],",
            fmt_num(r.pivot_px[0]),
            fmt_num(r.pivot_px[1])
        ));
        lines.push(format!(
            "      \"authored_local_rotation_deg\": {},",
            fmt_num(r.authored_local_rotation_deg)
        ));
        lines.push(format!(
            "      \"local_rotation_delta_deg\": {},",
            fmt_num(r.local_rotation_delta_deg)
        ));
        lines.push(format!(
            "      \"local_rotation_deg\": {}",
            fmt_num(r.local_rotation_deg)
        ));
        lines.push(format!("    }}{comma}"));
    }
    lines.push("  ],".to_string());
    let layer_orders: BTreeMap<_, Vec<_>> = session
        .layer_orders
        .iter()
        .map(|(&appearance, order)| {
            (
                appearance.calibration_key(),
                order
                    .iter()
                    .map(|layer| layer.asset_id(appearance))
                    .collect(),
            )
        })
        .collect();
    lines.push(format!(
        "  \"draw_order_back_to_front\": {},",
        serde_json::to_string(&layer_orders).expect("layer IDs are serializable")
    ));
    let mut visibility = BTreeMap::<_, BTreeMap<_, _>>::new();
    for (&(appearance, layer), &visible) in &session.layer_visibility {
        visibility
            .entry(appearance.calibration_key())
            .or_default()
            .insert(layer.asset_id(appearance), visible);
    }
    lines.push(format!(
        "  \"layer_visibility\": {}",
        serde_json::to_string(&visibility).expect("layer visibility is serializable")
    ));
    lines.push("}".to_string());
    lines.join("\n")
}

fn fmt_num(v: f32) -> String {
    if (v - v.round()).abs() < 1.0e-4 {
        format!("{}", v.round() as i32)
    } else {
        format!("{v:.4}")
            .trim_end_matches('0')
            .trim_end_matches('.')
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{LocalPose, evaluate, humanoid_v0};

    #[test]
    fn effective_pivot_y_convention() {
        assert_eq!(effective_pivot([20.0, 43.0], 5.0, 2.0), [15.0, 45.0]);
        assert_eq!(effective_pivot([24.0, 45.0], 0.0, -3.0), [24.0, 42.0]);
    }

    #[test]
    fn reset_restores_authored_nonzero_hand_rotation() {
        let mut session = AttachmentCalibSession {
            enabled: true,
            selected: RigidAttachId::HandNear,
            ..Default::default()
        };
        session.set_override(
            RigidAttachId::HandNear,
            AttachOverride {
                offset_x_px: 1.0,
                offset_y_px: -2.0,
                rot_deg_delta: 5.0,
            },
        );
        assert!(
            (session
                .snapshot()
                .resolve(RigidAttachId::HandNear)
                .local_rotation_deg
                - (connect::HAND_NEAR_LOCAL_ROT.to_degrees() + 5.0))
                .abs()
                < 1.0e-3
        );
        session.reset_selected();
        let r = session.snapshot().resolve(RigidAttachId::HandNear);
        assert_eq!(r.pivot_px, connect::HAND_NEAR);
        assert!((r.local_rotation_deg - connect::HAND_NEAR_LOCAL_ROT.to_degrees()).abs() < 1.0e-3);
        assert!((r.authored_local_rotation_deg - (-67.5)).abs() < 1.0e-3);
    }

    #[test]
    fn independent_near_far_overrides() {
        let mut session = AttachmentCalibSession {
            enabled: true,
            ..Default::default()
        };
        session.set_override(
            RigidAttachId::HandNear,
            AttachOverride {
                offset_x_px: 2.0,
                offset_y_px: 0.0,
                rot_deg_delta: 1.0,
            },
        );
        session.set_override(
            RigidAttachId::HandFar,
            AttachOverride {
                offset_x_px: -1.0,
                offset_y_px: 3.0,
                rot_deg_delta: -2.0,
            },
        );
        let near = session.snapshot().resolve(RigidAttachId::HandNear);
        let far = session.snapshot().resolve(RigidAttachId::HandFar);
        assert_eq!(
            near.pivot_px,
            [connect::HAND_NEAR[0] - 2.0, connect::HAND_NEAR[1]]
        );
        assert_eq!(
            far.pivot_px,
            [connect::HAND_FAR[0] + 1.0, connect::HAND_FAR[1] + 3.0]
        );
        assert!((near.local_rotation_delta_deg - 1.0).abs() < 1.0e-5);
        assert!((far.local_rotation_delta_deg + 2.0).abs() < 1.0e-5);
    }

    #[test]
    fn export_round_trips_absolute_values() {
        let mut session = AttachmentCalibSession {
            enabled: true,
            selected: RigidAttachId::HandNear,
            ..Default::default()
        };
        session.set_override(
            RigidAttachId::HandNear,
            AttachOverride {
                offset_x_px: 1.5,
                offset_y_px: -0.5,
                rot_deg_delta: 2.5,
            },
        );
        let json: serde_json::Value = serde_json::from_str(&session.export_json()).unwrap();
        let attachment = &json["attachments"][0];
        let expected = [connect::HAND_NEAR[0] - 1.5, connect::HAND_NEAR[1] - 0.5];
        assert_eq!(attachment["id"], "hand_near");
        assert_eq!(attachment["pivot_px"], serde_json::json!(expected));
        assert_eq!(attachment["local_rotation_deg"].as_f64(), Some(-65.0));
    }

    #[test]
    fn disabled_calib_is_identity() {
        let mut session = AttachmentCalibSession {
            enabled: false,
            ..Default::default()
        };
        session.set_override(
            RigidAttachId::HandNear,
            AttachOverride {
                offset_x_px: 10.0,
                offset_y_px: 10.0,
                rot_deg_delta: 45.0,
            },
        );
        let r = session.snapshot().resolve(RigidAttachId::HandNear);
        assert_eq!(r.pivot_px, connect::HAND_NEAR);
        assert!((r.local_rotation_deg - connect::HAND_NEAR_LOCAL_ROT.to_degrees()).abs() < 1.0e-3);
    }

    #[test]
    fn landmark_moves_with_offset_both_facings_and_scales() {
        let def = humanoid_v0();
        let local = LocalPose::from_bind(def);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        let xf = world.get(HAND_FRONT).unwrap();
        let root = world.get(ROOT).unwrap().translation;
        let authored = RigidAttachId::HandNear.authored_pivot_px();
        let landmark = RigidAttachId::HandNear.anatomical_landmark_px();
        let base = art_pixel_to_world(
            xf.translation,
            xf.rotation,
            connect::HAND_NEAR_LOCAL_ROT,
            authored,
            landmark,
            root,
            1.15,
            Facing::Right,
        );
        let pivoted = effective_pivot(authored, 5.0, 0.0);
        let moved = art_pixel_to_world(
            xf.translation,
            xf.rotation,
            connect::HAND_NEAR_LOCAL_ROT,
            pivoted,
            landmark,
            root,
            1.15,
            Facing::Right,
        );
        assert!(
            (moved[0] - base[0]).hypot(moved[1] - base[1]) > 1.0e-4,
            "offset must displace landmark in world"
        );
        let left = art_pixel_to_world(
            xf.translation,
            xf.rotation,
            connect::HAND_NEAR_LOCAL_ROT,
            pivoted,
            landmark,
            root,
            1.15,
            Facing::Left,
        );
        assert!((left[0] + moved[0] - root[0] * 2.0).abs() < 1.0e-4);
        assert!((left[1] - moved[1]).abs() < 1.0e-4);
        let scaled = art_pixel_to_world(
            xf.translation,
            xf.rotation,
            connect::HAND_NEAR_LOCAL_ROT,
            pivoted,
            landmark,
            root,
            2.0,
            Facing::Right,
        );
        let bone = scale_about_root(xf.translation, root, 2.0);
        let bone_115 = scale_about_root(xf.translation, root, 1.15);
        let d115 = (moved[0] - bone_115[0]).hypot(moved[1] - bone_115[1]);
        let d2 = (scaled[0] - bone[0]).hypot(scaled[1] - bone[1]);
        assert!((d2 / d115 - 2.0 / 1.15).abs() < 1.0e-3);
    }
}

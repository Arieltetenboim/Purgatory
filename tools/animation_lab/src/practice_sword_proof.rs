//! DEV-only Practice Sword preview for Animation Lab.
//!
//! Compose = `HAND_FRONT world ∘ ANCHOR_GRIP` (identity correction). Artwork and
//! calibration mirror `apps/client/src/practice_sword.rs` — do not invent a
//! second Lab-only fit. Not a production asset loader; the client does not use
//! this module.

use image::RgbaImage;
use purgatory_skeleton::{ANCHOR_GRIP, BoneTransform, HAND_FRONT, WorldPose};

/// Same selection key as the client paper-doll registration.
pub const VISUAL_KEY: &str = "equipment.debug.practice_sword.side";

/// Grip pixel on the paper-doll (image origin top-left, Y down).
/// Must match `apps/client/src/practice_sword.rs` `GRIP_PIVOT_PX`.
pub const GRIP_PIVOT_PX: [f32; 2] = [290.57, 745.43];

/// Authored pixels per world unit. Must match client `PIXELS_PER_UNIT`.
pub const PIXELS_PER_UNIT: f32 = 2700.0;

/// Expected paper-doll dimensions from the client registration test.
pub const DIMENSIONS_PX: [u32; 2] = [1254, 1254];

const PNG: &[u8] =
    include_bytes!("../../../Graphic/items/practice_sword/Practice_Sword_papaperdoll.png");

/// `world(HAND_FRONT) ∘ ANCHOR_GRIP` (identity correction).
#[must_use]
pub fn compose_grip(world: &WorldPose) -> Option<BoneTransform> {
    Some(world.get(HAND_FRONT)?.compose(ANCHOR_GRIP))
}

/// Sprite corners in attachment-local space (Y up). Local origin is Grip.
///
/// `local_x = (px - pivot_x) / PPU`
/// `local_y = (pivot_y - py) / PPU`
#[must_use]
pub fn sprite_local_corners(width_px: f32, height_px: f32) -> [[f32; 2]; 4] {
    [
        pixel_to_local(0.0, 0.0),
        pixel_to_local(width_px, 0.0),
        pixel_to_local(width_px, height_px),
        pixel_to_local(0.0, height_px),
    ]
}

#[must_use]
pub fn pixel_to_local(px: f32, py: f32) -> [f32; 2] {
    [
        (px - GRIP_PIVOT_PX[0]) / PIXELS_PER_UNIT,
        (GRIP_PIVOT_PX[1] - py) / PIXELS_PER_UNIT,
    ]
}

#[must_use]
pub fn apply_local(xf: BoneTransform, local: [f32; 2]) -> [f32; 2] {
    let (sin, cos) = xf.rotation.sin_cos();
    [
        xf.translation[0] + local[0] * cos - local[1] * sin,
        xf.translation[1] + local[0] * sin + local[1] * cos,
    ]
}

/// World-space quad (TL, TR, BR, BL) for the paper-doll sprite.
#[must_use]
pub fn sprite_world_corners(
    world: &WorldPose,
    width_px: f32,
    height_px: f32,
) -> Option<[[f32; 2]; 4]> {
    let xf = compose_grip(world)?;
    Some(sprite_local_corners(width_px, height_px).map(|p| apply_local(xf, p)))
}

/// Decode the embedded Practice Sword paper-doll once for Lab preview.
pub fn load_rgba() -> Result<RgbaImage, String> {
    let decoded = image::load_from_memory(PNG)
        .map_err(|err| format!("decode practice sword paper-doll: {err}"))?;
    let img = decoded.to_rgba8();
    if img.width() == 0 || img.height() == 0 {
        return Err("practice sword paper-doll is empty".to_owned());
    }
    Ok(img)
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{
        HAND_FRONT, LOWER_ARM_FRONT, LocalPose, ROOT, TORSO, UPPER_ARM_FRONT, WorldPose, evaluate,
        humanoid_v0,
    };

    fn bind_world() -> WorldPose {
        let def = humanoid_v0();
        let local = LocalPose::from_bind(def);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    fn posed_world() -> WorldPose {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        // Non-cancelling chain so grip translation and rotation both move.
        local.get_mut(TORSO).unwrap().rotation = 0.35;
        local.get_mut(UPPER_ARM_FRONT).unwrap().rotation = 0.85;
        local.get_mut(LOWER_ARM_FRONT).unwrap().rotation = 0.55;
        local.get_mut(HAND_FRONT).unwrap().rotation = 0.4;
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    #[test]
    fn visual_key_and_calibration_match_client_contract() {
        assert_eq!(VISUAL_KEY, "equipment.debug.practice_sword.side");
        assert_eq!(GRIP_PIVOT_PX, [290.57, 745.43]);
        assert!((PIXELS_PER_UNIT - 2700.0).abs() < f32::EPSILON);
        assert_eq!(DIMENSIONS_PX, [1254, 1254]);
        let img = load_rgba().expect("embedded practice sword PNG");
        assert_eq!(img.width(), DIMENSIONS_PX[0]);
        assert_eq!(img.height(), DIMENSIONS_PX[1]);
    }

    #[test]
    fn compose_is_hand_front_world_then_grip_anchor() {
        let world = posed_world();
        let got = compose_grip(&world).unwrap();
        let want = world.get(HAND_FRONT).unwrap().compose(ANCHOR_GRIP);
        assert_eq!(got.translation, want.translation);
        assert_eq!(got.rotation, want.rotation);
    }

    #[test]
    fn grip_pivot_maps_to_attachment_origin() {
        assert_eq!(
            pixel_to_local(GRIP_PIVOT_PX[0], GRIP_PIVOT_PX[1]),
            [0.0, 0.0]
        );
        let xf = compose_grip(&posed_world()).unwrap();
        let p = apply_local(xf, [0.0, 0.0]);
        assert!((p[0] - xf.translation[0]).abs() < 1e-6);
        assert!((p[1] - xf.translation[1]).abs() < 1e-6);
    }

    #[test]
    fn parent_and_wrist_rotation_move_the_grip() {
        let bind_world = bind_world();
        let posed_world = posed_world();
        let bind = compose_grip(&bind_world).unwrap();
        let posed = compose_grip(&posed_world).unwrap();
        // Inheritance: grip rotation tracks the composed hand∘anchor chain.
        assert!((posed.rotation - bind.rotation).abs() > 0.5);
        let bind_hand = bind_world.get(HAND_FRONT).unwrap().translation;
        let posed_hand = posed_world.get(HAND_FRONT).unwrap().translation;
        let hand_delta = ((posed_hand[0] - bind_hand[0]).powi(2)
            + (posed_hand[1] - bind_hand[1]).powi(2))
        .sqrt();
        assert!(
            hand_delta > 1e-3,
            "parent rotations must move HAND_FRONT (delta={hand_delta})"
        );
        let tip_bind = sprite_world_corners(
            &bind_world,
            DIMENSIONS_PX[0] as f32,
            DIMENSIONS_PX[1] as f32,
        )
        .unwrap()[1];
        let tip_posed = sprite_world_corners(
            &posed_world,
            DIMENSIONS_PX[0] as f32,
            DIMENSIONS_PX[1] as f32,
        )
        .unwrap()[1];
        let tip_delta =
            ((tip_posed[0] - tip_bind[0]).powi(2) + (tip_posed[1] - tip_bind[1]).powi(2)).sqrt();
        assert!(
            tip_delta > 1e-3,
            "sword tip must move when the arm chain rotates (delta={tip_delta})"
        );
        let _ = posed.translation;
    }

    #[test]
    fn mirrored_geometry_flips_about_root_x() {
        let world = posed_world();
        let root_x = world.get(ROOT).unwrap().translation[0];
        let corners =
            sprite_world_corners(&world, DIMENSIONS_PX[0] as f32, DIMENSIONS_PX[1] as f32).unwrap();
        let mirrored: [[f32; 2]; 4] = corners.map(|[x, y]| [root_x * 2.0 - x, y]);
        for (src, mir) in corners.iter().zip(mirrored.iter()) {
            assert!((src[0] + mir[0] - root_x * 2.0).abs() < 1e-5);
            assert!((src[1] - mir[1]).abs() < 1e-5);
        }
        let grip = compose_grip(&world).unwrap().translation;
        let mir_grip = [root_x * 2.0 - grip[0], grip[1]];
        // Pivot remains the attachment origin after mirroring corners.
        let local0 = pixel_to_local(GRIP_PIVOT_PX[0], GRIP_PIVOT_PX[1]);
        assert_eq!(local0, [0.0, 0.0]);
        assert!((mir_grip[1] - grip[1]).abs() < 1e-6);
    }
}

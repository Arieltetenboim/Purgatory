//! Phase 8E: client character presentation + equipment attachment composition.
//! Phase 8F-A: centralized semantic draw-order contract (no per-item z).
//! Phase 8F-B: Front/Back visibility on the same layer table.
//! Phase 8F-C: activity → PresentationView (ClimbBack → Back).
//! Phase 8F-D: ClimbBack samples authored climb_back.anim.
//! Phase 8F-E: PresentationView selects equipment Side/Back visual keys.
//! Phase 8F-F: 8F closeout (no new presentation features).
//!
//! Local predicted pose and remote interpolated replica feed one common
//! [`CharacterPresentationState`] → [`SkeletonInput`] → skeleton evaluate path.
//! Equipped ContentIds resolve to [`BoundAttachment`]s on equipment change only.
//! The skeleton crate never sees EntityId, World, protocol, or local vs remote.

#![allow(dead_code)]

mod adapters;
mod anchors;
mod arm_authoring;
mod attachment_calib;
mod bone_map;
mod collection;
mod compose;
mod debug_visual;
mod draw_order;
mod full_body;
mod master_v1;
mod oneshot_table;
mod preview;
mod resolve;
mod skeleton_input;
mod smooth_arm;
// macOS requires the winit event loop on the main thread and has no
// `with_any_thread`; libtest runs tests on worker threads, so this window
// capture cannot run there at all.
#[cfg(all(test, not(target_os = "macos")))]
mod smooth_capture;
mod smooth_chain;
mod state;
mod weighted_mesh;

pub(crate) use adapters::{
    LocalMotion, RemoteMotion, SocialNpcMotion, apply_climb_back_overlay,
    apply_local_dialogue_facing, equipment_view_from_replica, from_local_with_presentation,
    from_remote_with_presentation, from_social_npc,
};
#[cfg(feature = "dev-diagnostics")]
pub(crate) use attachment_calib::{AttachmentCalibSession, RigidAttachId};
pub(crate) use collection::{
    CharacterPresentationSet, DialogueAnimationRequest, PresentationEntityKey,
};
pub(crate) use debug_visual::presentation_debug_quads_with_assets;
#[cfg(feature = "dev-diagnostics")]
pub(crate) use debug_visual::presentation_draw_with_assets_calib;
// Used by the dev overlay and the (non-macOS) smooth_capture test.
#[cfg(any(all(test, not(target_os = "macos")), feature = "dev-diagnostics"))]
pub(crate) use full_body::FullBodyAppearance;
pub(crate) use full_body::register_assets as register_full_body_assets;
pub(crate) use oneshot_table::PresentationOneShotTable;
pub(crate) use skeleton_input::skeleton_root;
#[cfg(test)]
pub(crate) use skeleton_input::{CHARACTER_COLLISION_FOOT_OVERLAP, SOLE_GROUND_ALIGN_TOLERANCE};
pub(crate) use smooth_arm::{register_smooth_skin_texture, register_smooth_sleeve_texture};
pub(crate) use state::{Facing, PresentationActivity, PresentationView, immunity_flash_visible};
#[cfg(any(test, feature = "dev-diagnostics"))]
pub(crate) use weighted_mesh::ElbowInspect;
pub(crate) use weighted_mesh::{
    ArmEquipment, ArmMeshKind, ArmSurface, register_anatomical_arm_texture,
    register_diagnostic_arm_texture, register_equipment_textures, register_neutral_arm_texture,
    register_sleeve_arm_texture,
};
// Arm prototype controls are only driven from the dev-diagnostics overlay.
// The non-macOS smooth_capture test also drives the arm prototype.
#[cfg(any(all(test, not(target_os = "macos")), feature = "dev-diagnostics"))]
pub(crate) use weighted_mesh::{ArmPrototypeMode, ArmPrototypeParams};
#[cfg(feature = "dev-diagnostics")]
pub(crate) use weighted_mesh::{
    ElbowCorrection, LimbTarget, advance_arm_diagnostic, diagnostic_depth_enabled,
    forearm_proof_radians, hand_wander,
};

#[cfg(test)]
mod n10b_tests;
#[cfg(test)]
mod n10f_tests;
#[cfg(test)]
mod phase8e_tests;
#[cfg(test)]
mod phase8f_a_tests;
#[cfg(test)]
mod phase8f_b_tests;
#[cfg(test)]
mod phase8f_c_tests;
#[cfg(test)]
mod phase8f_d_tests;
#[cfg(test)]
mod phase8f_e_tests;
#[cfg(test)]
mod phase8f_f_tests;
#[cfg(test)]
mod tests;

pub(crate) use preview::FrontendCharacterPreview;

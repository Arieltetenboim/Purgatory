//! Shared character presentation math for Development Master V1.
//!
//! Owns art-space retarget and CPU linear-blend skinning so the game client and
//! Animation Lab share one assembly path. GPU upload, AssetRuntime, and Lab
//! egui painting stay with their respective binaries.

pub mod facing;
pub mod master_v1;
pub mod scale;
pub mod weighted_mesh;

pub use facing::Facing;
pub use scale::{sanitize_preview_scale, scale_about_root, unscale_about_root};

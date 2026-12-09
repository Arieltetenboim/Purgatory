//! A7.0 Animation Lab library: document model, history, preview evaluation.

pub mod clipboard;
pub mod debug_vis;
pub mod document;
pub mod headwear_proof;
pub mod history;
pub mod io;
pub mod master_v1_preview;
pub mod practice_sword_proof;
pub mod preview;
pub mod session;
pub mod snap;
pub mod timeline;
pub mod viewport;

#[cfg(test)]
mod tests;

/// Human-facing Animation Lab editor version (`tools/animation_lab/VERSION`).
///
/// Independent of the root game `VERSION`. See `docs/VERSIONING.md`.
#[must_use]
pub fn editor_version() -> &'static str {
    include_str!(concat!(env!("CARGO_MANIFEST_DIR"), "/VERSION")).trim()
}

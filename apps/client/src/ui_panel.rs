//! Compatibility facade for historical `ui_panel` imports.
//!
//! Production player windows and chrome live in [`crate::player_ui`].
//! This module re-exports that surface so existing debug/frontend call sites
//! keep compiling during the modularization.

pub(crate) use crate::player_ui::*;

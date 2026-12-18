//! Authored panel/window chrome and the local production-UI proof.

use std::collections::HashMap;
use std::time::Duration;

use purgatory_common::{ContentId, ItemInstanceId};
use purgatory_content::{ContentRegistry, ItemCategory};
use purgatory_protocol::{InventoryEntry, ReplicatedEquipment};
use purgatory_simulation::EquipmentSlot;
use serde::Deserialize;
use winit::event::ElementState;
use winit::keyboard::{KeyCode, PhysicalKey};

use crate::asset_runtime::{AssetRuntime, ResolvedVisual};
use crate::assets::ClientAssetLoader;
use crate::display::{
    DisplaySettings, RESOLUTION_PRESETS, RenderScale, Resolution, UI_SCALE_PRESETS, UiScale,
    WindowMode,
};
use crate::renderer::text::measure_text;
use crate::renderer::{
    PixelViewport, SpriteTextureId, TextAlignment, TextBlock, TextContent, TextStyle, UiRect,
    UiTexturedQuad, UiTexturedRect,
};
use crate::ui_v2::{
    UiV2Catalog, UiV2Image, UiV2NineSlice, load_ui_v2_catalog, load_ui_v2_image,
    load_ui_v2_nine_slice, load_ui_v2_state_family,
};

// Production player UI. File-split with `include!` so ownership stays clear while
// preserving the historical single-module privacy boundary (no second window manager).

include!("chrome.rs");
include!("shared.rs");
include!("settings.rs");
mod resource_meter;
use resource_meter::ResourceMeterAnimator;
include!("hud.rs");
include!("attributes.rs");
include!("skills.rs");
include!("inventory.rs");
include!("equipment.rs");
include!("channel.rs");

#[cfg(test)]
mod tests {
    include!("tests.rs");
}

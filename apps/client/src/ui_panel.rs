//! Authored panel/window chrome and the local production-UI proof.

use std::collections::HashMap;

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
use crate::renderer::{
    PixelViewport, SpriteTextureId, TextAlignment, TextBlock, TextContent, TextStyle,
    UiTexturedQuad, UiTexturedRect,
};
use crate::ui_v2::{
    UiV2Catalog, UiV2Image, UiV2NineSlice, load_ui_v2_catalog, load_ui_v2_image,
    load_ui_v2_nine_slice, load_ui_v2_state_family,
};

const ATLAS_PNG: &[u8] = include_bytes!("../../../Graphic/ui/ATLAS.png");
const ATLAS_METADATA: &str = include_str!("../../../Graphic/ui/ATLAS.ui.json");
const ATLAS_TEXTURE_FILE: &str = "ATLAS.png";
const TITLE_FONT_SIZE_UNITS: f32 = 13.0;
const TITLE_MAX_HEADER_HEIGHT_FRACTION: f32 = 2.0 / 3.0;
const TITLE_LEFT_INSET_UNITS: f32 = 4.0;
const HEADER_CONTENT_OFFSET_UNITS: f32 = 2.0;
const TITLE_CONTROL_GAP_UNITS: f32 = 5.0;
const HEADER_ICON_SIZE_UNITS: f32 = 16.0;
const HEADER_ICON_GAP_UNITS: f32 = 3.0;
const SETTINGS_SECTION_FONT_SIZE_UNITS: f32 = 12.0;
const SETTINGS_ROW_FONT_SIZE_UNITS: f32 = 10.5;
const SETTINGS_VALUE_FONT_SIZE_UNITS: f32 = 9.5;
const SETTINGS_BUTTON_WIDTH_UNITS: f32 = 112.0;
/// Authored V2 button face. A shorter destination squashes the vertical gradient.
const SETTINGS_BUTTON_HEIGHT_UNITS: f32 = 44.0;
const SETTINGS_LABEL_COLUMN_UNITS: f32 = 132.0;
const SETTINGS_CONTROL_GAP_UNITS: f32 = 8.0;
const SETTINGS_CONTENT_PAD_UNITS: f32 = 16.0;
const SETTINGS_HEADER_GAP_UNITS: f32 = 8.0;
const SETTINGS_SECTION_GAP_UNITS: f32 = 10.0;
const SETTINGS_HEADING_HEIGHT_UNITS: f32 = 14.0;
const SETTINGS_HEADING_GAP_UNITS: f32 = 4.0;
const SETTINGS_ROW_GAP_UNITS: f32 = 6.0;
const SETTINGS_BOTTOM_INSET_UNITS: f32 = 16.0;
const SETTINGS_LAUNCHER_WIDTH_UNITS: f32 = 108.0;
const SETTINGS_LAUNCHER_INSET_UNITS: f32 = 10.0;
const SETTINGS_LAUNCHER_ICON_SIZE_UNITS: f32 = 14.0;
const SETTINGS_LAUNCHER_ICON_INSET_UNITS: f32 = 6.0;
const SETTINGS_LAUNCHER_FONT_SIZE_UNITS: f32 = 9.5;
const SETTINGS_TEXT_COLOR: [f32; 4] = [0.05, 0.07, 0.1, 1.0];
const SETTINGS_DISABLED_TEXT_COLOR: [f32; 4] = [0.36, 0.39, 0.43, 1.0];
const HUD_MAX_WIDTH_UNITS: f32 = 820.0;
const HUD_MIN_WIDTH_UNITS: f32 = 540.0;
const HUD_HEIGHT_UNITS: f32 = 108.0;
const HUD_PREVIEW_EXTRA_HEIGHT_UNITS: f32 = 52.0;
const HUD_BOTTOM_INSET_UNITS: f32 = 10.0;
const HUD_SIDE_PAD_UNITS: f32 = 16.0;
const HUD_TOP_PAD_UNITS: f32 = 12.0;
const HUD_SECTION_GAP_UNITS: f32 = 10.0;
const HUD_BAR_HEIGHT_UNITS: f32 = 12.0;
const HUD_BAR_GAP_UNITS: f32 = 6.0;
const HUD_BUTTON_HEIGHT_UNITS: f32 = 34.0;
const HUD_BUTTON_GAP_UNITS: f32 = 6.0;
const HUD_BUTTON_MIN_WIDTH_UNITS: f32 = 78.0;
const HUD_TITLE_FONT_SIZE_UNITS: f32 = 12.5;
const HUD_BODY_FONT_SIZE_UNITS: f32 = 10.0;
const HUD_SMALL_FONT_SIZE_UNITS: f32 = 9.0;
const HUD_BODY_BORDER_UNITS: [f32; 4] = [10.0, 10.0, 10.0, 10.0];
const HUD_TRACK_BORDER_UNITS: [f32; 4] = [4.0, 4.0, 4.0, 4.0];
const HUD_FILL_BORDER_UNITS: [f32; 4] = [4.0, 4.0, 4.0, 4.0];
/// Logical Inventory geometry. V2 PNGs are source artwork and are not these sizes.
const INVENTORY_SLOT_SIZE_UNITS: f32 = 44.0;
const INVENTORY_SLOT_GAP_UNITS: f32 = 4.0;
const INVENTORY_GRID_PADDING_UNITS: f32 = 6.0;
const INVENTORY_TAB_HEIGHT_UNITS: f32 = 24.0;
const INVENTORY_TAB_HEADER_GAP_UNITS: f32 = 2.0;
const INVENTORY_HEADER_HEIGHT_UNITS: f32 = 34.0;
const INVENTORY_HEADER_INSET_UNITS: f32 = 8.0;
const INVENTORY_HEADER_TOP_INSET_UNITS: f32 = 6.0;
const INVENTORY_CLOSE_SIZE_UNITS: f32 = 18.0;
const INVENTORY_CLOSE_INSET_UNITS: f32 = 4.0;
const INVENTORY_CLOSE_RIGHT_INSET_UNITS: f32 = 6.0;
const INVENTORY_BAG_SIZE_UNITS: f32 = 18.0;
const INVENTORY_BAG_INSET_UNITS: f32 = 6.0;
const INVENTORY_FOOTER_HEIGHT_UNITS: f32 = 28.0;
const INVENTORY_FOOTER_GAP_UNITS: f32 = 4.0;
const INVENTORY_FOOTER_CONTENT_INSET_UNITS: f32 = 6.0;
const INVENTORY_COIN_SIZE_UNITS: f32 = 16.0;
const INVENTORY_MENU_SIZE_UNITS: f32 = 18.0;
const INVENTORY_CONTROL_GAP_UNITS: f32 = 6.0;
const INVENTORY_PANEL_BORDER_UNITS: [f32; 4] = [10.0, 10.0, 10.0, 12.0];
/// Destination corners for `tabbed_content_body_9slice`. Source slices are 8 px;
/// compact Inventory samples that artwork at the same half density as the tabs.
const INVENTORY_TABBED_BORDER_UNITS: [f32; 4] = [4.0, 4.0, 4.0, 4.0];
/// Logical height of `tabbed_content_top_edge`. Its source is 8 px tall.
const INVENTORY_TABBED_RAIL_HEIGHT_UNITS: f32 = 4.0;
/// Straight shoulder kept between each body corner and the tab strip.
const INVENTORY_TAB_SHOULDER_UNITS: f32 = 4.0;
const INVENTORY_HEADER_BORDER_UNITS: [f32; 4] = [6.0, 6.0, 6.0, 6.0];
const INVENTORY_FOOTER_BORDER_UNITS: [f32; 4] = [6.0, 6.0, 6.0, 6.0];
const INVENTORY_TOOLTIP_BORDER_UNITS: [f32; 4] = [8.0, 8.0, 8.0, 10.0];
const INVENTORY_TAB_FONT_SIZE_UNITS: f32 = 9.0;
const INVENTORY_TAB_TEXT_PADDING_UNITS: f32 = 2.0;
const CURRENCY_FONT_SIZE_UNITS: f32 = 10.5;
#[cfg_attr(not(test), allow(dead_code))]
const TAB_EMBOLDEN_OFFSET_UNITS: f32 = 0.35;
const TAB_TEXT_COLOR: [f32; 4] = [0.03, 0.045, 0.07, 1.0];
const GOLD_TEXT_COLOR: [f32; 4] = [0.48, 0.3, 0.035, 1.0];
const SILVER_TEXT_COLOR: [f32; 4] = [0.2, 0.27, 0.36, 1.0];
const INVENTORY_TAB_LABELS: [&str; 5] = ["Equip", "Cons.", "Mats", "Tools", "Misc"];
const INVENTORY_SLOT_COLUMNS: usize = 5;
const INVENTORY_SLOT_ROWS: usize = 4;
const INVENTORY_SLOT_COUNT: usize = INVENTORY_SLOT_COLUMNS * INVENTORY_SLOT_ROWS;
const INVENTORY_TAB_GAP_UNITS: f32 = 0.0;
const INVENTORY_ICON_INSET_UNITS: f32 = 4.0;
const INVENTORY_QUANTITY_FONT_SIZE_UNITS: f32 = 10.5;
const INVENTORY_QUANTITY_INSET_UNITS: f32 = 3.0;
const INVENTORY_QUANTITY_COLOR: [f32; 4] = [0.04, 0.055, 0.08, 1.0];
const EQUIPMENT_SLOT_COLUMNS: usize = 2;
const EQUIPMENT_SLOT_ROWS: usize = 3;
const EQUIPMENT_SLOT_COUNT: usize = EQUIPMENT_SLOT_COLUMNS * EQUIPMENT_SLOT_ROWS;
const EQUIPMENT_SLOT_SIZE_UNITS: f32 = INVENTORY_SLOT_SIZE_UNITS;
const EQUIPMENT_COLUMN_GAP_UNITS: f32 = 10.0;
const EQUIPMENT_ROW_GAP_UNITS: f32 = 4.0;
const EQUIPMENT_LABEL_FONT_SIZE_UNITS: f32 = 7.0;
const EQUIPMENT_LABEL_GAP_UNITS: f32 = 2.0;
/// Inset from the header's side edges to the slot columns.
const EQUIPMENT_CONTENT_INSET_UNITS: f32 = 20.0;
/// Gap between the header bottom and the first equipment slot.
const EQUIPMENT_HEADER_GAP_UNITS: f32 = 6.0;
/// Cream margin under the last slot label.
const EQUIPMENT_BOTTOM_INSET_UNITS: f32 = 20.0;
const EQUIPMENT_LABEL_COLOR: [f32; 4] = [0.08, 0.11, 0.16, 1.0];
const EQUIPMENT_SLOT_LABELS: [&str; EquipmentSlot::COUNT] =
    ["Headwear", "Bodywear", "Pants", "Gloves", "Boots", "Weapon"];
const ITEM_DRAG_THRESHOLD_PX: f32 = 4.0;
const INVENTORY_TOOLTIP_WIDTH_UNITS: f32 = 218.0;
const INVENTORY_TOOLTIP_OFFSET_UNITS: f32 = 10.0;
const INVENTORY_TOOLTIP_PADDING_UNITS: f32 = 12.0;
const INVENTORY_TOOLTIP_FONT_SIZE_UNITS: f32 = 11.0;
const INVENTORY_TOOLTIP_LINE_GAP_UNITS: f32 = 4.0;
const INVENTORY_TOOLTIP_TITLE_COLOR: [f32; 4] = [0.96, 0.94, 0.88, 1.0];
const INVENTORY_TOOLTIP_DETAIL_COLOR: [f32; 4] = [0.78, 0.84, 0.86, 1.0];
const INVENTORY_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [-56.0, -24.0];
const EQUIPMENT_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [56.0, 24.0];
const ITEM_PLACEHOLDER_VISUAL_KEY: &str = "item.placeholder";
const ITEM_PLACEHOLDER_SIZE_PX: u32 = 32;
const INVENTORY_TAB_CATEGORIES: [ItemCategory; 5] = [
    ItemCategory::Equipment,
    ItemCategory::Consumable,
    ItemCategory::Material,
    ItemCategory::Tool,
    ItemCategory::Misc,
];
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ProofPanelMode {
    #[default]
    Hidden,
    Normal,
}

impl ProofPanelMode {
    fn logical_size(self, size_units: [f32; 2]) -> Option<[f32; 2]> {
        match self {
            Self::Hidden => None,
            Self::Normal => Some(size_units),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum PanelStyle {
    #[default]
    Base,
    Blue,
    Brown,
    Dark1,
    Dark2,
    Light1,
}

impl PanelStyle {
    pub(crate) const ALL: [Self; 6] = [
        Self::Base,
        Self::Blue,
        Self::Brown,
        Self::Dark1,
        Self::Dark2,
        Self::Light1,
    ];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Base => "Base",
            Self::Blue => "Blue",
            Self::Brown => "Brown",
            Self::Dark1 => "Dark 1",
            Self::Dark2 => "Dark 2",
            Self::Light1 => "Light 1",
        }
    }

    fn tint(self) -> [f32; 4] {
        match self {
            Self::Base => [1.0, 1.0, 1.0, 1.0],
            Self::Blue => [0.82, 0.9, 1.0, 1.0],
            Self::Brown => [1.0, 0.88, 0.74, 1.0],
            Self::Dark1 => [0.72, 0.76, 0.84, 1.0],
            Self::Dark2 => [0.58, 0.62, 0.72, 1.0],
            Self::Light1 => [1.0, 0.96, 0.88, 1.0],
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct SourceInsets {
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct DestinationBorders {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

impl DestinationBorders {
    fn scaled(self, scale: f32) -> Self {
        Self {
            left: self.left * scale,
            right: self.right * scale,
            top: self.top * scale,
            bottom: self.bottom * scale,
        }
    }

    fn clamped_to_source(self, source: SourceInsets) -> Self {
        Self {
            left: self.left.min(source.left as f32),
            right: self.right.min(source.right as f32),
            top: self.top.min(source.top as f32),
            bottom: self.bottom.min(source.bottom as f32),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct HorizontalInsetsPx {
    left: u32,
    right: u32,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct HorizontalCapsUnits {
    left: f32,
    right: f32,
}

impl HorizontalCapsUnits {
    fn scaled(self, scale: f32) -> Self {
        Self {
            left: self.left * scale,
            right: self.right * scale,
        }
    }

    fn clamped_to_source(self, source: HorizontalInsetsPx) -> Self {
        Self {
            left: self.left.min(source.left as f32),
            right: self.right.min(source.right as f32),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq)]
#[serde(deny_unknown_fields)]
struct SourceRectPx {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl SourceRectPx {
    fn uv_bounds(self, source_size_px: [u32; 2]) -> ([f32; 2], [f32; 2]) {
        let width = source_size_px[0] as f32;
        let height = source_size_px[1] as f32;
        (
            [
                (self.x as f32 + 0.5) / width,
                (self.y as f32 + 0.5) / height,
            ],
            [
                (self.x as f32 + self.width as f32 - 0.5) / width,
                (self.y as f32 + self.height as f32 - 0.5) / height,
            ],
        )
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct CloseButtonStates {
    normal: SourceRectPx,
    hover: SourceRectPx,
    pressed: SourceRectPx,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
#[cfg_attr(not(test), allow(dead_code))]
struct TabStates {
    normal: SourceRectPx,
    selected: SourceRectPx,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct ButtonStates {
    normal: SourceRectPx,
    hover: SourceRectPx,
    pressed: SourceRectPx,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ButtonStyles {
    beige: ButtonStates,
    red: ButtonStates,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct SmallButtonStyles {
    confirm: CloseButtonStates,
    close: CloseButtonStates,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct UiAtlasMetadata {
    schema_version: u32,
    id: String,
    texture: String,
    dimensions_px: [u32; 2],
    window: SourceRectPx,
    slot: SourceRectPx,
    message_window: SourceRectPx,
    window_slice_px: SourceInsets,
    window_border_units: DestinationBorders,
    message_window_slice_px: SourceInsets,
    message_window_border_units: DestinationBorders,
    buttons: ButtonStyles,
    small_buttons: SmallButtonStyles,
    button_slice_px: HorizontalInsetsPx,
    button_cap_units: HorizontalCapsUnits,
    button_height_units: f32,
    close_size_units: [f32; 2],
    close_right_inset_units: f32,
    icons: HashMap<String, SourceRectPx>,
}

#[derive(Clone, Copy, Debug)]
struct PanelAsset {
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    source_rect: SourceRectPx,
    slice_px: SourceInsets,
    border_units: DestinationBorders,
    tint: [f32; 4],
}

#[derive(Clone, Copy, Debug)]
struct PanelVariants {
    assets: [PanelAsset; 6],
}

impl PanelVariants {
    fn selected(self, style: PanelStyle) -> PanelAsset {
        let mut panel = self.assets[0];
        panel.tint = style.tint();
        panel
    }
}

const ATLAS_ICON_NAMES: [&str; 8] = [
    "skull",
    "bag",
    "sword",
    "speech",
    "scroll",
    "gear",
    "magnifier",
    "group",
];

#[derive(Clone, Copy, Debug)]
struct AtlasIcons {
    regions: [SourceRectPx; 8],
}

impl AtlasIcons {
    fn source(self, name: &str) -> Option<SourceRectPx> {
        ATLAS_ICON_NAMES
            .iter()
            .position(|candidate| *candidate == name)
            .map(|index| self.regions[index])
    }
}

#[derive(Clone, Copy, Debug)]
struct CloseButtonAsset {
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    states: CloseButtonStates,
    size_units: [f32; 2],
    right_inset_units: f32,
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct UiTabAssets {
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    states: TabStates,
    slice_px: HorizontalInsetsPx,
    cap_units: HorizontalCapsUnits,
    height_units: f32,
    font_size_units: f32,
    horizontal_text_padding_units: f32,
    gap_units: f32,
}

#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct UiSlotAssets {
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    source_rect: SourceRectPx,
    size_units: [f32; 2],
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum UiButtonState {
    Normal,
    Hover,
    Pressed,
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct UiButtonAssets {
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    variants: [ButtonStates; 6],
    variant: usize,
    slice_px: HorizontalInsetsPx,
    cap_units: HorizontalCapsUnits,
    pub(crate) height_units: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct UiItemIconVisual {
    texture: SpriteTextureId,
    uv_min: [f32; 2],
    uv_max: [f32; 2],
    dimensions_px: [u32; 2],
}

#[derive(Debug)]
pub(crate) struct UiItemIconAssets {
    fallback: UiItemIconVisual,
    by_definition: HashMap<ContentId, UiItemIconVisual>,
}

#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug)]
pub(crate) struct UiWindowAssets {
    panels: PanelVariants,
    #[allow(dead_code)]
    message_panel: PanelAsset,
    close_button: CloseButtonAsset,
    #[allow(dead_code)]
    icons: AtlasIcons,
    panel_style: PanelStyle,
}

#[cfg_attr(not(test), allow(dead_code))]
impl UiWindowAssets {
    pub(crate) fn load_embedded(assets: &mut AssetRuntime) -> Result<Self, String> {
        let metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA)
            .map_err(|error| format!("parse UI atlas metadata: {error}"))?;
        let (texture, source_size_px) = register_metadata_texture(
            assets,
            &metadata.id,
            &metadata.texture,
            ATLAS_TEXTURE_FILE,
            ATLAS_PNG,
            "atlas",
        )?;
        validate_atlas_metadata(&metadata, source_size_px)?;
        let panel = PanelAsset {
            texture,
            source_size_px,
            source_rect: metadata.window,
            slice_px: metadata.window_slice_px,
            border_units: metadata.window_border_units,
            tint: PanelStyle::Base.tint(),
        };
        let message_panel = PanelAsset {
            texture,
            source_size_px,
            source_rect: metadata.message_window,
            slice_px: metadata.message_window_slice_px,
            border_units: metadata.message_window_border_units,
            tint: [1.0; 4],
        };
        let close_button = CloseButtonAsset {
            texture,
            source_size_px,
            states: metadata.small_buttons.close,
            size_units: metadata.close_size_units,
            right_inset_units: metadata.close_right_inset_units,
        };

        Ok(Self {
            panels: PanelVariants { assets: [panel; 6] },
            message_panel,
            close_button,
            icons: AtlasIcons {
                regions: std::array::from_fn(|index| metadata.icons[ATLAS_ICON_NAMES[index]]),
            },
            panel_style: PanelStyle::default(),
        })
    }

    pub(crate) fn with_panel_style(mut self, style: PanelStyle) -> Self {
        self.panel_style = style;
        self
    }

    fn panel(self) -> PanelAsset {
        self.panels.selected(self.panel_style)
    }

    fn icon_rect(self, name: &str, bounds: ScreenRect, tint: [f32; 4]) -> Option<UiTexturedRect> {
        let source = self.icons.source(name)?;
        let panel = self.panel();
        let (uv_min, uv_max) = source.uv_bounds(panel.source_size_px);
        Some(UiTexturedRect {
            min: bounds.min,
            max: bounds.max,
            texture: panel.texture,
            uv_min,
            uv_max,
            tint,
        })
    }

    pub(crate) fn proof_frame(
        self,
        window: &mut ProofPanelWindow,
        title: &str,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<UiWindowFrame>, String> {
        self.proof_frame_with_icon(window, title, None, viewport, pixels_per_unit, cursor)
    }

    fn proof_frame_with_icon(
        self,
        window: &mut ProofPanelWindow,
        title: &str,
        icon: Option<&str>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<UiWindowFrame>, String> {
        let Some(layout) = self.layout(window, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let panel = self.panels.selected(self.panel_style);
        let destination_borders = panel
            .border_units
            .scaled(pixels_per_unit)
            .clamped_to_source(panel.slice_px);
        let mut textured_rects = assemble_nine_slice_region(
            layout.window,
            panel.texture,
            panel.source_size_px,
            panel.source_rect,
            panel.slice_px,
            destination_borders,
            panel.tint,
        )?;

        let source = match window.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => self.close_button.states.normal,
            CloseButtonVisual::Hover => self.close_button.states.hover,
            CloseButtonVisual::Pressed => self.close_button.states.pressed,
        };
        let (uv_min, uv_max) = source.uv_bounds(self.close_button.source_size_px);
        textured_rects.push(UiTexturedRect {
            min: layout.close_button.min,
            max: layout.close_button.max,
            texture: self.close_button.texture,
            uv_min,
            uv_max,
            tint: [1.0; 4],
        });
        let mut title_anchor_x = layout.header.min[0] + TITLE_LEFT_INSET_UNITS * pixels_per_unit;
        let header_content_scale =
            destination_borders.top / panel.border_units.top.max(f32::EPSILON);
        if let Some(icon) = icon {
            let header_content_offset = HEADER_CONTENT_OFFSET_UNITS * header_content_scale;
            let icon_size = (HEADER_ICON_SIZE_UNITS * pixels_per_unit)
                .min((destination_borders.top - header_content_offset * 2.0).max(1.0));
            let icon_min = [
                title_anchor_x,
                layout.header.min[1]
                    + ((layout.header.height() - icon_size) * 0.5).max(0.0)
                    + header_content_offset,
            ];
            if let Some(icon_rect) = self.icon_rect(
                icon,
                ScreenRect {
                    min: icon_min,
                    max: [icon_min[0] + icon_size, icon_min[1] + icon_size],
                },
                [1.0; 4],
            ) {
                textured_rects.push(icon_rect);
                title_anchor_x +=
                    (HEADER_ICON_SIZE_UNITS + HEADER_ICON_GAP_UNITS) * pixels_per_unit;
            }
        }

        let title_font_size = (TITLE_FONT_SIZE_UNITS * pixels_per_unit)
            .min(destination_borders.top * TITLE_MAX_HEADER_HEIGHT_FRACTION);
        let title_anchor = [
            title_anchor_x,
            layout.header.min[1]
                + ((layout.header.height() - title_font_size) * 0.5).max(0.0)
                + HEADER_CONTENT_OFFSET_UNITS * header_content_scale,
        ];
        let title_max_width = (layout.close_button.min[0]
            - TITLE_CONTROL_GAP_UNITS * pixels_per_unit
            - title_anchor[0])
            .max(1.0);
        Ok(Some(UiWindowFrame {
            textured_rects,
            title: TextBlock {
                content: TextContent(title.to_owned()),
                style: TextStyle::at_size(
                    title_font_size / pixels_per_unit,
                    [1.0; 4],
                    TextAlignment::Left,
                ),
                anchor: title_anchor,
                max_width: Some(title_max_width),
                clip: None,
            },
        }))
    }

    pub(crate) fn message_chrome(
        self,
        title: &str,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<UiMessageChrome>, String> {
        let mut window = ProofPanelWindow {
            mode: ProofPanelMode::Normal,
            size_units: [400.0, 180.0],
            ..ProofPanelWindow::default()
        };
        let Some(layout) = self.layout(&mut window, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let Some(frame) =
            self.proof_frame(&mut window, title, viewport, pixels_per_unit, cursor)?
        else {
            return Ok(None);
        };
        Ok(Some(UiMessageChrome {
            frame,
            window: layout.window,
            close_button: layout.close_button,
        }))
    }

    fn layout(
        self,
        window: &mut ProofPanelWindow,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<UiWindowLayout>, String> {
        let Some(placed) = place_proof_window(window, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let panel = self.panel();
        let destination_borders = panel
            .border_units
            .scaled(pixels_per_unit)
            .clamped_to_source(panel.slice_px);
        let header_content_scale =
            destination_borders.top / panel.border_units.top.max(f32::EPSILON);
        let header = ScreenRect {
            min: [
                placed.min[0] + panel.border_units.left * pixels_per_unit,
                placed.min[1],
            ],
            max: [
                placed.max[0] - panel.border_units.right * pixels_per_unit,
                placed.min[1] + destination_borders.top,
            ],
        };
        let button_size = [
            (self.close_button.size_units[0] * pixels_per_unit).min(
                self.close_button
                    .states
                    .normal
                    .width
                    .min(self.close_button.states.hover.width)
                    .min(self.close_button.states.pressed.width) as f32,
            ),
            (self.close_button.size_units[1] * pixels_per_unit).min(
                self.close_button
                    .states
                    .normal
                    .height
                    .min(self.close_button.states.hover.height)
                    .min(self.close_button.states.pressed.height) as f32,
            ),
        ];
        let close_max_x = header.max[0] - self.close_button.right_inset_units * pixels_per_unit;
        let close_min_y = header.min[1]
            + ((header.height() - button_size[1]) * 0.5).max(0.0)
            + HEADER_CONTENT_OFFSET_UNITS * header_content_scale;
        let close_button = ScreenRect {
            min: [close_max_x - button_size[0], close_min_y],
            max: [close_max_x, close_min_y + button_size[1]],
        };
        Ok(Some(UiWindowLayout {
            window: placed,
            header,
            close_button,
        }))
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl UiTabAssets {
    pub(crate) fn load_embedded(assets: &mut AssetRuntime) -> Result<Self, String> {
        let metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA)
            .map_err(|error| format!("parse UI atlas metadata for tabs: {error}"))?;
        let (texture, source_size_px) = register_metadata_texture(
            assets,
            &metadata.id,
            &metadata.texture,
            ATLAS_TEXTURE_FILE,
            ATLAS_PNG,
            "atlas",
        )?;
        validate_atlas_metadata(&metadata, source_size_px)?;
        Ok(Self {
            texture,
            source_size_px,
            states: TabStates {
                normal: metadata.buttons.beige.normal,
                selected: metadata.buttons.red.normal,
            },
            slice_px: metadata.button_slice_px,
            cap_units: metadata.button_cap_units,
            height_units: metadata.button_height_units,
            font_size_units: 10.5,
            horizontal_text_padding_units: 4.0,
            gap_units: 1.0,
        })
    }

    pub(crate) fn frame(
        self,
        tabs: &UiTabs,
        labels: &[&str],
        bounds: ScreenRect,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<UiTabsFrame, String> {
        validate_pixels_per_unit(pixels_per_unit)?;
        if labels.is_empty() {
            return Err("UI tabs require at least one label".to_string());
        }
        let mut textured_rects = Vec::with_capacity(labels.len() * 3);
        let mut texts = Vec::with_capacity(labels.len() * 2);
        let mut emboldened_texts = Vec::with_capacity(labels.len());
        for (index, label) in labels.iter().enumerate() {
            let hit_rect = tab_rect(
                bounds,
                index,
                labels.len(),
                self.gap_units * pixels_per_unit,
            );
            let hovered = cursor.is_some_and(|cursor| hit_rect.contains(cursor));
            let pressed = hovered && tabs.pressed_index == Some(index);
            let selected = tabs.selected_index() == index;
            let source = if selected {
                self.states.selected
            } else {
                self.states.normal
            };
            let mut draw_rect = hit_rect;
            if pressed {
                draw_rect.min[1] += pixels_per_unit;
                draw_rect.max[1] += pixels_per_unit;
            }
            let tint = if selected || hovered {
                [1.0; 4]
            } else {
                [0.92, 0.94, 0.98, 1.0]
            };
            textured_rects.extend(assemble_horizontal_three_slice_region(
                draw_rect,
                self.texture,
                self.source_size_px,
                source,
                self.slice_px,
                self.cap_units
                    .scaled(pixels_per_unit)
                    .clamped_to_source(self.slice_px),
                tint,
            )?);

            let font_size = self.font_size_units * pixels_per_unit;
            let center_x = (draw_rect.min[0] + draw_rect.max[0]) * 0.5;
            let anchor_y = draw_rect.min[1] + ((draw_rect.height() - font_size) * 0.5).max(0.0);
            let max_width = Some(
                (draw_rect.width() - self.horizontal_text_padding_units * 2.0 * pixels_per_unit)
                    .max(1.0),
            );
            let embolden_offset = TAB_EMBOLDEN_OFFSET_UNITS * pixels_per_unit;
            texts.push(tab_text_block(
                label,
                self.font_size_units,
                [center_x - embolden_offset, anchor_y],
                max_width,
            ));
            emboldened_texts.push(tab_text_block(
                label,
                self.font_size_units,
                [center_x + embolden_offset, anchor_y],
                max_width,
            ));
        }
        texts.extend(emboldened_texts);
        Ok(UiTabsFrame {
            textured_rects,
            texts,
        })
    }
}

#[cfg_attr(not(test), allow(dead_code))]
fn tab_text_block(
    label: &str,
    font_size: f32,
    anchor: [f32; 2],
    max_width: Option<f32>,
) -> TextBlock {
    TextBlock {
        content: TextContent(label.to_string()),
        style: TextStyle::at_size(font_size, TAB_TEXT_COLOR, TextAlignment::Center),
        anchor,
        max_width,
        clip: None,
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl UiSlotAssets {
    pub(crate) fn load_embedded(assets: &mut AssetRuntime) -> Result<Self, String> {
        let metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA)
            .map_err(|error| format!("parse UI atlas metadata for slots: {error}"))?;
        let (texture, source_size_px) = register_metadata_texture(
            assets,
            &metadata.id,
            &metadata.texture,
            ATLAS_TEXTURE_FILE,
            ATLAS_PNG,
            "atlas",
        )?;
        validate_atlas_metadata(&metadata, source_size_px)?;
        Ok(Self {
            texture,
            source_size_px,
            source_rect: metadata.slot,
            size_units: [44.0, 44.0],
        })
    }
}

#[cfg_attr(not(test), allow(dead_code))]
impl UiButtonAssets {
    pub(crate) fn load_embedded(assets: &mut AssetRuntime) -> Result<Self, String> {
        let metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA)
            .map_err(|error| format!("parse UI atlas metadata for buttons: {error}"))?;
        let (texture, source_size_px) = register_metadata_texture(
            assets,
            &metadata.id,
            &metadata.texture,
            ATLAS_TEXTURE_FILE,
            ATLAS_PNG,
            "atlas",
        )?;
        validate_atlas_metadata(&metadata, source_size_px)?;
        let variants = [
            metadata.buttons.beige,
            metadata.buttons.red,
            metadata.buttons.beige,
            metadata.buttons.red,
            metadata.buttons.beige,
            metadata.buttons.red,
        ];
        Ok(Self {
            texture,
            source_size_px,
            variants,
            variant: 0,
            slice_px: metadata.button_slice_px,
            cap_units: metadata.button_cap_units,
            height_units: metadata.button_height_units,
        })
    }

    pub(crate) fn frame(
        self,
        bounds: ScreenRect,
        state: UiButtonState,
        pixels_per_unit: f32,
    ) -> Result<Vec<UiTexturedRect>, String> {
        validate_pixels_per_unit(pixels_per_unit)?;
        let states = self.variants[self.variant];
        let source = match state {
            UiButtonState::Normal => states.normal,
            UiButtonState::Hover => states.hover,
            UiButtonState::Pressed => states.pressed,
        };
        assemble_horizontal_three_slice_region(
            bounds,
            self.texture,
            self.source_size_px,
            source,
            self.slice_px,
            self.cap_units
                .scaled(pixels_per_unit)
                .clamped_to_source(self.slice_px),
            [1.0; 4],
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SettingsControl {
    Fullscreen,
    Resolution,
    RenderQuality,
    UiScale,
    ChangeChannel,
    #[cfg(feature = "dev-diagnostics")]
    ReturnToLogin,
    ExitGame,
}

const SETTINGS_CONTROLS: &[SettingsControl] = &[
    SettingsControl::Fullscreen,
    SettingsControl::Resolution,
    SettingsControl::RenderQuality,
    SettingsControl::UiScale,
    SettingsControl::ChangeChannel,
    #[cfg(feature = "dev-diagnostics")]
    SettingsControl::ReturnToLogin,
    SettingsControl::ExitGame,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SettingsAction {
    SetWindowMode(WindowMode),
    SetResolution(Resolution),
    SetRenderScale(RenderScale),
    SetUiScale(UiScale),
    ChangeChannel(u32),
    #[cfg(feature = "dev-diagnostics")]
    ReturnToLogin,
    ExitGame,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SettingsSessionState {
    pub(crate) current_channel: u32,
    pub(crate) pending_channel: Option<u32>,
    pub(crate) max_channel: u32,
}

pub(crate) struct SettingsV2Assets {
    panel: UiV2NineSlice,
    header: UiV2NineSlice,
    close: [UiV2Image; 3],
    buttons: [UiV2NineSlice; 4],
    gear: UiV2Image,
}

impl SettingsV2Assets {
    pub(crate) fn load(runtime: &mut AssetRuntime) -> Result<Self, String> {
        let catalog = load_ui_v2_catalog(runtime)?;
        let mut loader = ClientAssetLoader::new(runtime);
        let panel = load_ui_v2_nine_slice(&mut loader, &catalog, "panel_body_9slice")?;
        let header = load_ui_v2_nine_slice(&mut loader, &catalog, "panel_header_9slice")?;
        let close = array3(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &[
                "close_button_normal",
                "close_button_hover",
                "close_button_pressed",
            ],
        )?)?;
        let buttons = load_v2_text_buttons(
            &mut loader,
            &catalog,
            &[
                "button_normal",
                "button_hover",
                "button_pressed",
                "button_disabled",
            ],
        )?
        .try_into()
        .map_err(|_| "V2 text button family length is not 4".to_string())?;
        let gear = load_ui_v2_image(&mut loader, &catalog, "icon_gear")?;
        Ok(Self {
            panel,
            header,
            close,
            buttons,
            gear,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SettingsSection {
    Display,
    Graphics,
    Session,
}

fn settings_section(control: SettingsControl) -> SettingsSection {
    match control {
        SettingsControl::Fullscreen | SettingsControl::Resolution => SettingsSection::Display,
        SettingsControl::RenderQuality | SettingsControl::UiScale => SettingsSection::Graphics,
        SettingsControl::ChangeChannel => SettingsSection::Session,
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => SettingsSection::Session,
        SettingsControl::ExitGame => SettingsSection::Session,
    }
}

fn settings_section_rows(section: SettingsSection) -> f32 {
    SETTINGS_CONTROLS
        .iter()
        .filter(|control| settings_section(**control) == section)
        .count() as f32
}

fn settings_section_block(rows: f32) -> f32 {
    SETTINGS_HEADING_HEIGHT_UNITS
        + SETTINGS_HEADING_GAP_UNITS
        + rows * SETTINGS_BUTTON_HEIGHT_UNITS
        + (rows - 1.0).max(0.0) * SETTINGS_ROW_GAP_UNITS
}

fn settings_window_size() -> [f32; 2] {
    let sections = [
        SettingsSection::Display,
        SettingsSection::Graphics,
        SettingsSection::Session,
    ];
    let mut content = 0.0;
    for (index, section) in sections.iter().enumerate() {
        if index > 0 {
            content += SETTINGS_SECTION_GAP_UNITS;
        }
        content += settings_section_block(settings_section_rows(*section));
    }
    [
        INVENTORY_HEADER_INSET_UNITS * 2.0
            + SETTINGS_CONTENT_PAD_UNITS * 2.0
            + SETTINGS_LABEL_COLUMN_UNITS
            + SETTINGS_CONTROL_GAP_UNITS
            + SETTINGS_BUTTON_WIDTH_UNITS,
        INVENTORY_HEADER_TOP_INSET_UNITS
            + INVENTORY_HEADER_HEIGHT_UNITS
            + SETTINGS_HEADER_GAP_UNITS
            + content
            + SETTINGS_BOTTOM_INSET_UNITS,
    ]
}

struct SettingsLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    gear: ScreenRect,
    display_heading: ScreenRect,
    graphics_heading: ScreenRect,
    session_heading: ScreenRect,
    controls: Vec<(SettingsControl, ScreenRect)>,
}

impl SettingsLayout {
    #[cfg(test)]
    fn control(&self, control: SettingsControl) -> Option<ScreenRect> {
        self.controls
            .iter()
            .find_map(|(candidate, bounds)| (*candidate == control).then_some(*bounds))
    }
}

fn layout_settings(window: ScreenRect, pixels_per_unit: f32) -> Result<SettingsLayout, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let scale = pixels_per_unit;
    let header = ScreenRect {
        min: [
            window.min[0] + INVENTORY_HEADER_INSET_UNITS * scale,
            window.min[1] + INVENTORY_HEADER_TOP_INSET_UNITS * scale,
        ],
        max: [
            window.max[0] - INVENTORY_HEADER_INSET_UNITS * scale,
            window.min[1]
                + (INVENTORY_HEADER_TOP_INSET_UNITS + INVENTORY_HEADER_HEIGHT_UNITS) * scale,
        ],
    };
    let close_size = INVENTORY_CLOSE_SIZE_UNITS * scale;
    let close_max_x = header.max[0] - INVENTORY_CLOSE_RIGHT_INSET_UNITS * scale;
    let close_min_y = header.min[1] + INVENTORY_CLOSE_INSET_UNITS * scale;
    let close_button = ScreenRect {
        min: [close_max_x - close_size, close_min_y],
        max: [close_max_x, close_min_y + close_size],
    };
    let gear_size = INVENTORY_BAG_SIZE_UNITS * scale;
    let gear_min_x = header.min[0] + INVENTORY_BAG_INSET_UNITS * scale;
    let gear_min_y = header.min[1] + (header.height() - gear_size) * 0.5;
    let gear = ScreenRect {
        min: [gear_min_x, gear_min_y],
        max: [gear_min_x + gear_size, gear_min_y + gear_size],
    };
    let content_left = header.min[0] + SETTINGS_CONTENT_PAD_UNITS * scale;
    let content_right = header.max[0] - SETTINGS_CONTENT_PAD_UNITS * scale;
    let button_width = SETTINGS_BUTTON_WIDTH_UNITS * scale;
    let button_height = SETTINGS_BUTTON_HEIGHT_UNITS * scale;
    let mut y = header.max[1] + SETTINGS_HEADER_GAP_UNITS * scale;
    let mut display_heading = None;
    let mut graphics_heading = None;
    let mut session_heading = None;
    let mut controls = Vec::with_capacity(SETTINGS_CONTROLS.len());
    let mut previous = None;
    for control in SETTINGS_CONTROLS.iter().copied() {
        let section = settings_section(control);
        if previous != Some(section) {
            if previous.is_some() {
                y += SETTINGS_SECTION_GAP_UNITS * scale;
            }
            let heading = ScreenRect {
                min: [content_left, y],
                max: [content_right, y + SETTINGS_HEADING_HEIGHT_UNITS * scale],
            };
            match section {
                SettingsSection::Display => display_heading = Some(heading),
                SettingsSection::Graphics => graphics_heading = Some(heading),
                SettingsSection::Session => session_heading = Some(heading),
            }
            y = heading.max[1] + SETTINGS_HEADING_GAP_UNITS * scale;
            previous = Some(section);
        } else {
            y += SETTINGS_ROW_GAP_UNITS * scale;
        }
        let button = ScreenRect {
            min: [content_right - button_width, y],
            max: [content_right, y + button_height],
        };
        y = button.max[1];
        controls.push((control, button));
    }
    let Some(display_heading) = display_heading else {
        return Err("settings layout is missing the Display section".to_string());
    };
    let Some(graphics_heading) = graphics_heading else {
        return Err("settings layout is missing the Graphics section".to_string());
    };
    let Some(session_heading) = session_heading else {
        return Err("settings layout is missing the Session section".to_string());
    };
    let bottom = window.max[1] - y;
    let controls_fit = controls.iter().all(|(_, button)| {
        button.min[0] > content_left
            && button.max[0] <= window.max[0]
            && button.min[1] >= header.max[1]
            && button.max[1] <= window.max[1]
            && button.width() > 0.0
            && button.height() > 0.0
    });
    let inside = header.min[0] >= window.min[0]
        && header.max[0] <= window.max[0]
        && close_button.max[1] <= header.max[1]
        && close_button.min[0] >= header.min[0]
        && gear.max[0] < close_button.min[0]
        && gear.max[1] <= header.max[1]
        && controls.len() == SETTINGS_CONTROLS.len()
        && controls_fit
        && (bottom - SETTINGS_BOTTOM_INSET_UNITS * scale).abs() < 0.6;
    if !inside {
        return Err("settings layout does not fit its window".to_string());
    }
    Ok(SettingsLayout {
        window,
        header,
        close_button,
        gear,
        display_heading,
        graphics_heading,
        session_heading,
        controls,
    })
}

fn settings_v2_button(
    buttons: &[UiV2NineSlice; 4],
    enabled: bool,
    hovered: bool,
    pressed: bool,
) -> &UiV2NineSlice {
    if !enabled {
        &buttons[3]
    } else if hovered && pressed {
        &buttons[2]
    } else if hovered {
        &buttons[1]
    } else {
        &buttons[0]
    }
}

fn settings_title(layout: &SettingsLayout, pixels_per_unit: f32) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.gear.max[0] + TITLE_CONTROL_GAP_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    TextBlock {
        content: TextContent("SETTINGS".to_owned()),
        style: TextStyle::at_size(
            TITLE_FONT_SIZE_UNITS,
            [1.0, 1.0, 1.0, 1.0],
            TextAlignment::Left,
        ),
        anchor: title_anchor,
        max_width: Some(max_width),
        clip: None,
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsWindow {
    chrome: ProofPanelWindow,
    pressed_control: Option<SettingsControl>,
    completed_action: Option<SettingsAction>,
}

impl Default for SettingsWindow {
    fn default() -> Self {
        Self {
            chrome: ProofPanelWindow::with_size(settings_window_size()),
            pressed_control: None,
            completed_action: None,
        }
    }
}

impl SettingsWindow {
    #[cfg(test)]
    fn default_session_state() -> SettingsSessionState {
        SettingsSessionState {
            current_channel: 0,
            pending_channel: None,
            max_channel: 0,
        }
    }

    pub(crate) fn open(&mut self) {
        self.chrome.open();
    }

    pub(crate) fn close(&mut self) {
        self.chrome.close();
        self.pressed_control = None;
        self.completed_action = None;
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    fn layout(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<SettingsLayout>, String> {
        let Some(window) = place_proof_window(&mut self.chrome, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        Ok(Some(layout_settings(window, pixels_per_unit)?))
    }

    #[cfg(test)]
    pub(crate) fn frame(
        &mut self,
        assets: &SettingsV2Assets,
        settings: DisplaySettings,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<SettingsWindowFrame>, String> {
        self.frame_with_session(
            assets,
            settings,
            Self::default_session_state(),
            viewport,
            pixels_per_unit,
            cursor,
        )
    }

    pub(crate) fn frame_with_session(
        &mut self,
        assets: &SettingsV2Assets,
        settings: DisplaySettings,
        session: SettingsSessionState,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<SettingsWindowFrame>, String> {
        let Some(layout) = self.layout(viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let mut skin_quads = Vec::new();
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.window,
            &assets.panel,
            INVENTORY_PANEL_BORDER_UNITS,
            pixels_per_unit,
        )?;
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.header,
            &assets.header,
            INVENTORY_HEADER_BORDER_UNITS,
            pixels_per_unit,
        )?;
        let mut texts = vec![settings_title(&layout, pixels_per_unit)];
        texts.push(settings_heading(
            "Display",
            layout.display_heading,
            pixels_per_unit,
        ));
        texts.push(settings_heading(
            "Graphics",
            layout.graphics_heading,
            pixels_per_unit,
        ));
        texts.push(settings_heading(
            "Session",
            layout.session_heading,
            pixels_per_unit,
        ));
        let content_left = layout.header.min[0] + SETTINGS_CONTENT_PAD_UNITS * pixels_per_unit;
        for (control, bounds) in layout.controls {
            let enabled = settings_control_enabled(control, settings, session);
            let hovered = enabled && cursor.is_some_and(|cursor| bounds.contains(cursor));
            let pressed = hovered && self.pressed_control == Some(control);
            skin_quads.extend(compose_v2_text_button(
                bounds,
                settings_v2_button(&assets.buttons, enabled, hovered, pressed),
                pixels_per_unit,
            )?);
            let row_font = SETTINGS_ROW_FONT_SIZE_UNITS * pixels_per_unit;
            let color = if enabled {
                SETTINGS_TEXT_COLOR
            } else {
                SETTINGS_DISABLED_TEXT_COLOR
            };
            texts.push(settings_text(
                settings_control_name(control),
                SETTINGS_ROW_FONT_SIZE_UNITS,
                color,
                [
                    content_left,
                    bounds.min[1] + ((bounds.height() - row_font) * 0.5).max(0.0),
                ],
                TextAlignment::Left,
                Some(
                    (bounds.min[0] - content_left - SETTINGS_CONTROL_GAP_UNITS * pixels_per_unit)
                        .max(1.0),
                ),
            ));
            texts.push(button_label_text(
                &settings_control_value(control, settings, session),
                bounds,
                SETTINGS_VALUE_FONT_SIZE_UNITS,
                color,
                pixels_per_unit,
            ));
        }
        skin_quads.push(compose_stretched_quad(layout.gear, assets.gear.texture)?);
        let close_texture = match self.chrome.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);
        Ok(Some(SettingsWindowFrame { skin_quads, texts }))
    }

    #[cfg(test)]
    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        settings: DisplaySettings,
    ) -> bool {
        self.apply_pointer_button_with_session(
            state,
            cursor,
            viewport,
            pixels_per_unit,
            settings,
            Self::default_session_state(),
        )
    }

    pub(crate) fn apply_pointer_button_with_session(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        settings: DisplaySettings,
        session: SettingsSessionState,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        let hit = cursor.and_then(|point| {
            layout.controls.iter().find_map(|(control, bounds)| {
                (settings_control_enabled(*control, settings, session) && bounds.contains(point))
                    .then_some(*control)
            })
        });
        match state {
            ElementState::Pressed if hit.is_some() => {
                self.pressed_control = hit;
                true
            }
            ElementState::Released if self.pressed_control.is_some() => {
                let pressed = self.pressed_control.take();
                if pressed == hit {
                    self.completed_action =
                        pressed.and_then(|control| settings_action(control, settings, session));
                }
                true
            }
            _ => self.chrome.apply_chrome_pointer(
                Some(WindowChromeLayout {
                    window: layout.window,
                    header: layout.header,
                    close_button: layout.close_button,
                }),
                state,
                cursor,
                pixels_per_unit,
            ),
        }
    }

    pub(crate) fn pointer_moved(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.chrome.pointer_moved(cursor, viewport, pixels_per_unit)
    }

    pub(crate) fn contains_window(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.layout(viewport, pixels_per_unit)
            .ok()
            .flatten()
            .is_some_and(|layout| layout.window.contains(cursor))
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.chrome.cancel_pointer_interaction();
        self.pressed_control = None;
    }

    pub(crate) fn take_completed_action(&mut self) -> Option<SettingsAction> {
        self.completed_action.take()
    }
}

pub(crate) struct SettingsWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SettingsLauncher {
    pressed: bool,
    open_requested: bool,
}

impl SettingsLauncher {
    pub(crate) fn frame(
        &self,
        assets: &SettingsV2Assets,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<SettingsLauncherFrame, String> {
        let bounds = settings_launcher_bounds(viewport, pixels_per_unit)?;
        let hovered = cursor.is_some_and(|cursor| bounds.contains(cursor));
        let mut skin_quads = compose_v2_text_button(
            bounds,
            settings_v2_button(&assets.buttons, true, hovered, hovered && self.pressed),
            pixels_per_unit,
        )?;
        let icon_size = SETTINGS_LAUNCHER_ICON_SIZE_UNITS * pixels_per_unit;
        let icon_min = [
            bounds.min[0] + SETTINGS_LAUNCHER_ICON_INSET_UNITS * pixels_per_unit,
            bounds.min[1] + ((bounds.height() - icon_size) * 0.5).max(0.0),
        ];
        let icon = ScreenRect {
            min: icon_min,
            max: [icon_min[0] + icon_size, icon_min[1] + icon_size],
        };
        skin_quads.push(compose_stretched_quad(icon, assets.gear.texture)?);
        let content = button_content_bounds(bounds, pixels_per_unit);
        let font_size = SETTINGS_LAUNCHER_FONT_SIZE_UNITS * pixels_per_unit;
        let text_left =
            (icon.max[0] + SETTINGS_CONTROL_GAP_UNITS * pixels_per_unit).max(content.min[0]);
        let text_right = content.max[0];
        let text = settings_text(
            "SETTINGS",
            SETTINGS_LAUNCHER_FONT_SIZE_UNITS,
            SETTINGS_TEXT_COLOR,
            [
                (text_left + text_right) * 0.5,
                content.min[1] + ((content.height() - font_size) * 0.5).max(0.0),
            ],
            TextAlignment::Center,
            Some((text_right - text_left).max(1.0)),
        );
        Ok(SettingsLauncherFrame {
            skin_quads,
            texts: vec![text],
        })
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(bounds) = settings_launcher_bounds(viewport, pixels_per_unit) else {
            self.pressed = false;
            return false;
        };
        match state {
            ElementState::Pressed => {
                self.pressed = cursor.is_some_and(|cursor| bounds.contains(cursor));
                self.pressed
            }
            ElementState::Released => {
                if !self.pressed {
                    return false;
                }
                self.pressed = false;
                self.open_requested = cursor.is_some_and(|cursor| bounds.contains(cursor));
                true
            }
        }
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.pressed = false;
    }

    pub(crate) fn take_open_requested(&mut self) -> bool {
        std::mem::take(&mut self.open_requested)
    }
}

pub(crate) struct SettingsLauncherFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[allow(clippy::enum_variant_names)]
pub(crate) enum GameplayHudAction {
    OpenAttributes,
    OpenSkills,
    OpenInventory,
    OpenEquipment,
    OpenSettings,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GameplayHudLiveData<'a> {
    pub(crate) character_name: Option<&'a str>,
    pub(crate) health: Option<(f32, f32)>,
    pub(crate) channel: u32,
    pub(crate) map_name: Option<&'a str>,
    pub(crate) attributes_enabled: bool,
    pub(crate) skills_enabled: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct GameplayHudPreviewData<'a> {
    pub(crate) profession: &'a str,
    pub(crate) level: u32,
    pub(crate) hp: (f32, f32),
    pub(crate) mp: (f32, f32),
    pub(crate) stamina: (f32, f32),
    pub(crate) xp: (u32, u32),
}

pub(crate) struct GameplayHudAssets {
    body: UiV2NineSlice,
    buttons: [UiV2NineSlice; 4],
    status_track: UiV2NineSlice,
    status_hp: UiV2NineSlice,
    status_mp: UiV2NineSlice,
    status_exp: UiV2NineSlice,
}

impl GameplayHudAssets {
    pub(crate) fn load(runtime: &mut AssetRuntime) -> Result<Self, String> {
        let catalog = load_ui_v2_catalog(runtime)?;
        let mut loader = ClientAssetLoader::new(runtime);
        let body = load_ui_v2_nine_slice(&mut loader, &catalog, "hotbar_body_9slice")?;
        let buttons = load_v2_text_buttons(
            &mut loader,
            &catalog,
            &[
                "button_normal",
                "button_hover",
                "button_pressed",
                "button_disabled",
            ],
        )?
        .try_into()
        .map_err(|_| "V2 text button family length is not 4".to_string())?;
        let status_track = load_ui_v2_nine_slice(&mut loader, &catalog, "status_track_9slice")?;
        let status_hp = load_ui_v2_nine_slice(&mut loader, &catalog, "status_hp_fill_9slice")?;
        let status_mp = load_ui_v2_nine_slice(&mut loader, &catalog, "status_mp_fill_9slice")?;
        let status_exp = load_ui_v2_nine_slice(&mut loader, &catalog, "status_exp_fill_9slice")?;
        Ok(Self {
            body,
            buttons,
            status_track,
            status_hp,
            status_mp,
            status_exp,
        })
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct GameplayHud {
    pressed: Option<GameplayHudAction>,
}

pub(crate) struct GameplayHudFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
    button_hits: Vec<(GameplayHudAction, ScreenRect, bool)>,
}

impl GameplayHud {
    pub(crate) fn frame(
        &self,
        assets: &GameplayHudAssets,
        live: GameplayHudLiveData<'_>,
        preview: Option<GameplayHudPreviewData<'_>>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<GameplayHudFrame, String> {
        let bounds = gameplay_hud_bounds(viewport, pixels_per_unit, preview.is_some())?;
        let mut skin_quads = compose_nine_slice_with_borders(
            bounds.min,
            [
                bounds.width() / pixels_per_unit,
                bounds.height() / pixels_per_unit,
            ],
            pixels_per_unit,
            assets.body.texture,
            assets.body.size_px,
            assets.body.slice_ltrb,
            HUD_BODY_BORDER_UNITS,
        )?;
        let mut texts = Vec::new();
        let mut button_hits = Vec::new();
        let content = ScreenRect {
            min: [
                bounds.min[0] + HUD_SIDE_PAD_UNITS * pixels_per_unit,
                bounds.min[1] + HUD_TOP_PAD_UNITS * pixels_per_unit,
            ],
            max: [
                bounds.max[0] - HUD_SIDE_PAD_UNITS * pixels_per_unit,
                bounds.max[1] - HUD_TOP_PAD_UNITS * pixels_per_unit,
            ],
        };
        let preview_extra = if preview.is_some() {
            HUD_PREVIEW_EXTRA_HEIGHT_UNITS * pixels_per_unit
        } else {
            0.0
        };
        let buttons_height = HUD_BUTTON_HEIGHT_UNITS * pixels_per_unit;
        let buttons_top = content.max[1] - buttons_height;
        let info_bounds = ScreenRect {
            min: content.min,
            max: [
                content.max[0],
                (buttons_top - HUD_SECTION_GAP_UNITS * pixels_per_unit).max(content.min[1]),
            ],
        };
        let live_name = live.character_name.unwrap_or("Adventurer");
        texts.push(hud_text(
            live_name,
            HUD_TITLE_FONT_SIZE_UNITS,
            SETTINGS_TEXT_COLOR,
            info_bounds.min,
            TextAlignment::Left,
            Some(info_bounds.width() * 0.5),
        ));
        let world_text = match live.map_name {
            Some(map) => format!("Channel {}  |  {map}", live.channel + 1),
            None => format!("Channel {}", live.channel + 1),
        };
        texts.push(hud_text(
            &world_text,
            HUD_BODY_FONT_SIZE_UNITS,
            SETTINGS_TEXT_COLOR,
            [
                info_bounds.min[0],
                info_bounds.min[1]
                    + (HUD_TITLE_FONT_SIZE_UNITS + HUD_BAR_GAP_UNITS) * pixels_per_unit,
            ],
            TextAlignment::Left,
            Some(info_bounds.width() * 0.5),
        ));
        if let Some(preview) = preview {
            let right_x = info_bounds.max[0] - info_bounds.width() * 0.36;
            texts.push(hud_text(
                &format!("Lv. {}  {}", preview.level, preview.profession),
                HUD_BODY_FONT_SIZE_UNITS,
                SETTINGS_TEXT_COLOR,
                [right_x, info_bounds.min[1]],
                TextAlignment::Left,
                Some((info_bounds.max[0] - right_x).max(1.0)),
            ));
        }
        let bars_top = info_bounds.min[1]
            + ((HUD_TITLE_FONT_SIZE_UNITS + HUD_BODY_FONT_SIZE_UNITS) * 1.2) * pixels_per_unit
            + preview_extra * 0.15;
        let bars_bounds = ScreenRect {
            min: [info_bounds.min[0], bars_top],
            max: [info_bounds.max[0], info_bounds.max[1]],
        };
        let live_bar_height = HUD_BAR_HEIGHT_UNITS * pixels_per_unit;
        let meter_rows: usize = if preview.is_some() { 4 } else { 1 };
        let meter_gap = HUD_BAR_GAP_UNITS * pixels_per_unit;
        let meter_total_height =
            live_bar_height * meter_rows as f32 + meter_gap * (meter_rows.saturating_sub(1)) as f32;
        let start_y = (bars_bounds.min[1]
            + (bars_bounds.height() - meter_total_height).max(0.0) * 0.5)
            .max(bars_bounds.min[1]);
        let mut meter_y = start_y;
        if let Some((current, max)) = live.health {
            hud_meter(
                &mut skin_quads,
                &mut texts,
                &assets.status_track,
                &assets.status_hp,
                None,
                "HP",
                current,
                max,
                bars_bounds.min[0],
                meter_y,
                bars_bounds.width(),
                live_bar_height,
                pixels_per_unit,
            )?;
            meter_y += live_bar_height + meter_gap;
        }
        if let Some(preview) = preview {
            hud_meter(
                &mut skin_quads,
                &mut texts,
                &assets.status_track,
                &assets.status_mp,
                None,
                "MP",
                preview.mp.0,
                preview.mp.1,
                bars_bounds.min[0],
                meter_y,
                bars_bounds.width(),
                live_bar_height,
                pixels_per_unit,
            )?;
            meter_y += live_bar_height + meter_gap;
            hud_meter(
                &mut skin_quads,
                &mut texts,
                &assets.status_track,
                &assets.status_hp,
                Some([0.53, 0.77, 0.33, 1.0]),
                "STA",
                preview.stamina.0,
                preview.stamina.1,
                bars_bounds.min[0],
                meter_y,
                bars_bounds.width(),
                live_bar_height,
                pixels_per_unit,
            )?;
            meter_y += live_bar_height + meter_gap;
            hud_meter(
                &mut skin_quads,
                &mut texts,
                &assets.status_track,
                &assets.status_exp,
                None,
                "XP",
                preview.xp.0 as f32,
                preview.xp.1 as f32,
                bars_bounds.min[0],
                meter_y,
                bars_bounds.width(),
                live_bar_height,
                pixels_per_unit,
            )?;
        }

        // Live production omits unavailable launchers; preview shows the full future row.
        let mut buttons = Vec::new();
        if live.attributes_enabled || preview.is_some() {
            buttons.push((
                GameplayHudAction::OpenAttributes,
                "Attributes",
                live.attributes_enabled,
            ));
        }
        if live.skills_enabled || preview.is_some() {
            buttons.push((GameplayHudAction::OpenSkills, "Skills", live.skills_enabled));
        }
        buttons.push((GameplayHudAction::OpenInventory, "Inventory", true));
        buttons.push((GameplayHudAction::OpenEquipment, "Equipment", true));
        buttons.push((GameplayHudAction::OpenSettings, "Settings", true));
        let row_width = content.width();
        let gap_count = buttons.len().saturating_sub(1) as f32;
        let button_width = ((row_width - HUD_BUTTON_GAP_UNITS * pixels_per_unit * gap_count)
            / buttons.len() as f32)
            .max(HUD_BUTTON_MIN_WIDTH_UNITS * pixels_per_unit);
        let total_width = button_width * buttons.len() as f32
            + HUD_BUTTON_GAP_UNITS * pixels_per_unit * gap_count;
        let mut button_x = content.min[0] + ((row_width - total_width).max(0.0) * 0.5);
        for (action, label, enabled) in buttons {
            let bounds = ScreenRect {
                min: [button_x, buttons_top],
                max: [button_x + button_width, buttons_top + buttons_height],
            };
            let hovered = cursor.is_some_and(|cursor| bounds.contains(cursor));
            let pressed = self.pressed == Some(action) && hovered;
            skin_quads.extend(compose_v2_text_button(
                bounds,
                settings_v2_button(&assets.buttons, enabled, hovered, pressed),
                pixels_per_unit,
            )?);
            let color = if enabled {
                SETTINGS_TEXT_COLOR
            } else {
                SETTINGS_DISABLED_TEXT_COLOR
            };
            let content_bounds = button_content_bounds(bounds, pixels_per_unit);
            texts.push(settings_text(
                label,
                HUD_SMALL_FONT_SIZE_UNITS,
                color,
                [
                    (content_bounds.min[0] + content_bounds.max[0]) * 0.5,
                    content_bounds.min[1]
                        + ((content_bounds.height() - HUD_SMALL_FONT_SIZE_UNITS * pixels_per_unit)
                            * 0.5)
                            .max(0.0),
                ],
                TextAlignment::Center,
                Some(content_bounds.width().max(1.0)),
            ));
            button_hits.push((action, bounds, enabled));
            button_x += button_width + HUD_BUTTON_GAP_UNITS * pixels_per_unit;
        }

        Ok(GameplayHudFrame {
            skin_quads,
            texts,
            button_hits,
        })
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        frame: &GameplayHudFrame,
        state: ElementState,
        cursor: Option<[f32; 2]>,
    ) -> Option<GameplayHudAction> {
        let hovered = cursor.and_then(|cursor| {
            frame
                .button_hits
                .iter()
                .find_map(|(action, bounds, enabled)| {
                    (*enabled && bounds.contains(cursor)).then_some(*action)
                })
        });
        match state {
            ElementState::Pressed => {
                self.pressed = hovered;
                None
            }
            ElementState::Released => {
                let action = (self.pressed == hovered).then_some(hovered).flatten();
                self.pressed = None;
                action
            }
        }
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.pressed = None;
    }
}

fn gameplay_hud_bounds(
    viewport: PixelViewport,
    pixels_per_unit: f32,
    preview: bool,
) -> Result<ScreenRect, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let width = (viewport.width as f32 - 32.0)
        .min(HUD_MAX_WIDTH_UNITS * pixels_per_unit)
        .max(HUD_MIN_WIDTH_UNITS * pixels_per_unit);
    let height = (HUD_HEIGHT_UNITS
        + if preview {
            HUD_PREVIEW_EXTRA_HEIGHT_UNITS
        } else {
            0.0
        })
        * pixels_per_unit;
    let min_x = viewport.x as f32 + ((viewport.width as f32 - width) * 0.5).max(0.0);
    let max_y =
        viewport.y as f32 + viewport.height as f32 - HUD_BOTTOM_INSET_UNITS * pixels_per_unit;
    Ok(ScreenRect {
        min: [min_x, max_y - height],
        max: [min_x + width, max_y],
    })
}

fn hud_text(
    text: &str,
    font_size: f32,
    color: [f32; 4],
    anchor: [f32; 2],
    alignment: TextAlignment,
    max_width: Option<f32>,
) -> TextBlock {
    settings_text(text, font_size, color, anchor, alignment, max_width)
}

#[allow(clippy::too_many_arguments)]
fn hud_meter(
    skin_quads: &mut Vec<UiTexturedQuad>,
    texts: &mut Vec<TextBlock>,
    track: &UiV2NineSlice,
    fill: &UiV2NineSlice,
    tint: Option<[f32; 4]>,
    label: &str,
    current: f32,
    max: f32,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    pixels_per_unit: f32,
) -> Result<(), String> {
    let track_bounds = ScreenRect {
        min: [x, y],
        max: [x + width, y + height],
    };
    skin_quads.extend(compose_nine_slice_with_borders(
        track_bounds.min,
        [
            track_bounds.width() / pixels_per_unit,
            track_bounds.height() / pixels_per_unit,
        ],
        pixels_per_unit,
        track.texture,
        track.size_px,
        track.slice_ltrb,
        HUD_TRACK_BORDER_UNITS,
    )?);
    if let Some(fill_bounds) = hud_meter_fill_bounds(track_bounds, current, max) {
        let mut fill_quads = compose_nine_slice_with_borders(
            fill_bounds.min,
            [
                fill_bounds.width() / pixels_per_unit,
                fill_bounds.height() / pixels_per_unit,
            ],
            pixels_per_unit,
            fill.texture,
            fill.size_px,
            fill.slice_ltrb,
            HUD_FILL_BORDER_UNITS,
        )?;
        if let Some(tint) = tint {
            for quad in &mut fill_quads {
                quad.tint = tint;
            }
        }
        skin_quads.extend(fill_quads);
    }
    let value = hud_meter_value_text(label, current, max);
    texts.push(settings_text(
        &value,
        HUD_SMALL_FONT_SIZE_UNITS,
        INVENTORY_TOOLTIP_TITLE_COLOR,
        [
            track_bounds.min[0] + 8.0 * pixels_per_unit,
            track_bounds.min[1]
                + ((track_bounds.height() - HUD_SMALL_FONT_SIZE_UNITS * pixels_per_unit) * 0.5)
                    .max(0.0),
        ],
        TextAlignment::Left,
        Some(track_bounds.width() - 16.0 * pixels_per_unit),
    ));
    Ok(())
}

fn hud_meter_fill_bounds(track_bounds: ScreenRect, current: f32, max: f32) -> Option<ScreenRect> {
    if !current.is_finite() || !max.is_finite() || max <= 0.0 {
        return None;
    }
    let fill = (current / max).clamp(0.0, 1.0);
    if fill <= 0.0 {
        return None;
    }
    let inset = 1.0;
    let min = [track_bounds.min[0] + inset, track_bounds.min[1] + inset];
    let max_x = min[0] + (track_bounds.width() - inset * 2.0) * fill;
    Some(ScreenRect {
        min,
        max: [max_x.max(min[0] + 1.0), track_bounds.max[1] - inset],
    })
}

fn hud_meter_value_text(label: &str, current: f32, max: f32) -> String {
    if !current.is_finite() || !max.is_finite() || max <= 0.0 {
        return format!("{label}  -- / --");
    }
    format!("{label}  {:.0} / {:.0}", current.max(0.0), max.max(0.0))
}

const ATTRIBUTES_WINDOW_WIDTH_UNITS: f32 = 268.0;
const ATTRIBUTES_WINDOW_HEIGHT_UNITS: f32 = 392.0;
const ATTRIBUTES_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [72.0, -36.0];
const ATTRIBUTES_CONTENT_PAD_UNITS: f32 = 10.0;
const ATTRIBUTES_SECTION_GAP_UNITS: f32 = 8.0;
const ATTRIBUTES_ROW_GAP_UNITS: f32 = 3.0;
const ATTRIBUTES_ROW_HEIGHT_UNITS: f32 = 16.0;
const ATTRIBUTES_HEADING_HEIGHT_UNITS: f32 = 16.0;
const ATTRIBUTES_BODY_FONT_SIZE_UNITS: f32 = 10.0;
const ATTRIBUTES_PRIMARY: [&str; 6] = ["STR", "DEX", "AGI", "VIT", "INT", "WIS"];
const ATTRIBUTES_DERIVED: [&str; 8] = [
    "Physical Attack",
    "Magic Attack",
    "Physical Defense",
    "Magic Defense",
    "Accuracy",
    "Evasion",
    "Critical Chance",
    "Attack Speed",
];

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AttributesLiveData {
    pub(crate) character_name: Option<String>,
    pub(crate) health: Option<(f32, f32)>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct AttributesPreviewData {
    pub(crate) profession: &'static str,
    pub(crate) level: u32,
    pub(crate) xp: (u32, u32),
    pub(crate) attribute_points: u32,
    pub(crate) primary: [u32; 6],
    pub(crate) base: [u32; 6],
    pub(crate) equipment: [i32; 6],
    pub(crate) derived: [u32; 8],
    pub(crate) mp: (f32, f32),
    pub(crate) stamina: (f32, f32),
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct AttributesWindow {
    chrome: ProofPanelWindow,
}

pub(crate) struct AttributesWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
}

struct AttributesLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    content: ScreenRect,
}

impl Default for AttributesWindow {
    fn default() -> Self {
        Self {
            chrome: ProofPanelWindow::with_size_and_center_offset(
                [
                    ATTRIBUTES_WINDOW_WIDTH_UNITS,
                    ATTRIBUTES_WINDOW_HEIGHT_UNITS,
                ],
                ATTRIBUTES_INITIAL_CENTER_OFFSET_UNITS,
            ),
        }
    }
}

impl AttributesWindow {
    pub(crate) fn open(&mut self) {
        self.chrome.open();
    }

    pub(crate) fn close(&mut self) {
        self.chrome.close();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    pub(crate) fn apply_key(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) -> bool {
        if physical_key != PhysicalKey::Code(KeyCode::KeyC) {
            return false;
        }
        self.chrome
            .apply_key(PhysicalKey::Code(KeyCode::KeyI), state, repeat)
    }

    fn layout(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<AttributesLayout>, String> {
        let Some(window) = place_proof_window(&mut self.chrome, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let header = ScreenRect {
            min: window.min,
            max: [
                window.max[0],
                window.min[1] + INVENTORY_HEADER_HEIGHT_UNITS * pixels_per_unit,
            ],
        };
        let close_button = ScreenRect {
            min: [
                header.max[0]
                    - (INVENTORY_CLOSE_INSET_UNITS + INVENTORY_CLOSE_SIZE_UNITS) * pixels_per_unit,
                header.min[1] + INVENTORY_CLOSE_INSET_UNITS * pixels_per_unit,
            ],
            max: [
                header.max[0] - INVENTORY_CLOSE_INSET_UNITS * pixels_per_unit,
                header.min[1]
                    + (INVENTORY_CLOSE_INSET_UNITS + INVENTORY_CLOSE_SIZE_UNITS) * pixels_per_unit,
            ],
        };
        let pad = ATTRIBUTES_CONTENT_PAD_UNITS * pixels_per_unit;
        let content = ScreenRect {
            min: [window.min[0] + pad, header.max[1] + pad * 0.5],
            max: [window.max[0] - pad, window.max[1] - pad],
        };
        Ok(Some(AttributesLayout {
            window,
            header,
            close_button,
            content,
        }))
    }

    pub(crate) fn frame(
        &mut self,
        assets: &SettingsV2Assets,
        live: AttributesLiveData,
        preview: Option<AttributesPreviewData>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<AttributesWindowFrame>, String> {
        let Some(layout) = self.layout(viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let mut skin_quads = Vec::new();
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.window,
            &assets.panel,
            INVENTORY_PANEL_BORDER_UNITS,
            pixels_per_unit,
        )?;
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.header,
            &assets.header,
            INVENTORY_HEADER_BORDER_UNITS,
            pixels_per_unit,
        )?;
        let mut texts = vec![attributes_title(&layout, pixels_per_unit)];
        let close_texture = match self.chrome.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);

        let mut cursor_y = layout.content.min[1];
        let row_h = ATTRIBUTES_ROW_HEIGHT_UNITS * pixels_per_unit;
        let gap = ATTRIBUTES_ROW_GAP_UNITS * pixels_per_unit;
        let section_gap = ATTRIBUTES_SECTION_GAP_UNITS * pixels_per_unit;
        let heading_h = ATTRIBUTES_HEADING_HEIGHT_UNITS * pixels_per_unit;

        texts.push(settings_heading(
            "Character",
            ScreenRect {
                min: [layout.content.min[0], cursor_y],
                max: [layout.content.max[0], cursor_y + heading_h],
            },
            pixels_per_unit,
        ));
        cursor_y += heading_h + gap;
        let name = live.character_name.as_deref().unwrap_or("Adventurer");
        texts.push(attributes_row_text(
            &format!("Name  {name}"),
            layout.content.min[0],
            cursor_y,
            layout.content.width(),
            pixels_per_unit,
        ));
        cursor_y += row_h + gap;
        if let Some(preview) = preview {
            texts.push(attributes_row_text(
                &format!("Profession  {}", preview.profession),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                pixels_per_unit,
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_row_text(
                &format!("Level  {}", preview.level),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                pixels_per_unit,
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_row_text(
                &format!("Experience  {} / {}", preview.xp.0, preview.xp.1),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                pixels_per_unit,
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_row_text(
                &format!("Attribute Points  {}", preview.attribute_points),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                pixels_per_unit,
            ));
            cursor_y += row_h + section_gap;
        } else {
            cursor_y += section_gap;
        }

        texts.push(settings_heading(
            "Resources",
            ScreenRect {
                min: [layout.content.min[0], cursor_y],
                max: [layout.content.max[0], cursor_y + heading_h],
            },
            pixels_per_unit,
        ));
        cursor_y += heading_h + gap;
        let hp_text = match live.health {
            Some((current, max)) => hud_meter_value_text("HP", current, max),
            None => "HP  -- / --".to_string(),
        };
        texts.push(attributes_row_text(
            &hp_text,
            layout.content.min[0],
            cursor_y,
            layout.content.width(),
            pixels_per_unit,
        ));
        cursor_y += row_h + gap;
        if let Some(preview) = preview {
            texts.push(attributes_row_text(
                &hud_meter_value_text("MP", preview.mp.0, preview.mp.1),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                pixels_per_unit,
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_row_text(
                &hud_meter_value_text("STA", preview.stamina.0, preview.stamina.1),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                pixels_per_unit,
            ));
            cursor_y += row_h + section_gap;

            texts.push(settings_heading(
                "Primary Attributes",
                ScreenRect {
                    min: [layout.content.min[0], cursor_y],
                    max: [layout.content.max[0], cursor_y + heading_h],
                },
                pixels_per_unit,
            ));
            cursor_y += heading_h + gap;
            for (index, label) in ATTRIBUTES_PRIMARY.iter().enumerate() {
                texts.push(attributes_row_text(
                    &format!(
                        "{label}  {}  (base {} / eq {:+})",
                        preview.primary[index], preview.base[index], preview.equipment[index]
                    ),
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
                    pixels_per_unit,
                ));
                cursor_y += row_h + gap;
            }
            cursor_y += section_gap - gap;

            texts.push(settings_heading(
                "Derived Statistics",
                ScreenRect {
                    min: [layout.content.min[0], cursor_y],
                    max: [layout.content.max[0], cursor_y + heading_h],
                },
                pixels_per_unit,
            ));
            cursor_y += heading_h + gap;
            for (index, label) in ATTRIBUTES_DERIVED.iter().enumerate() {
                texts.push(attributes_row_text(
                    &format!("{label}  {}", preview.derived[index]),
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
                    pixels_per_unit,
                ));
                cursor_y += row_h + gap;
            }
            let _ = cursor_y;
        }

        Ok(Some(AttributesWindowFrame { skin_quads, texts }))
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        self.chrome.apply_chrome_pointer(
            Some(WindowChromeLayout {
                window: layout.window,
                header: layout.header,
                close_button: layout.close_button,
            }),
            state,
            cursor,
            pixels_per_unit,
        )
    }

    pub(crate) fn pointer_moved(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.chrome.pointer_moved(cursor, viewport, pixels_per_unit)
    }

    pub(crate) fn contains_window(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.layout(viewport, pixels_per_unit)
            .ok()
            .flatten()
            .is_some_and(|layout| layout.window.contains(cursor))
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.chrome.cancel_pointer_interaction();
    }
}

fn attributes_title(layout: &AttributesLayout, pixels_per_unit: f32) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.header.min[0] + ATTRIBUTES_CONTENT_PAD_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    TextBlock {
        content: TextContent("CHARACTER".to_owned()),
        style: TextStyle::at_size(
            TITLE_FONT_SIZE_UNITS,
            [1.0, 1.0, 1.0, 1.0],
            TextAlignment::Left,
        ),
        anchor: title_anchor,
        max_width: Some(max_width),
        clip: None,
    }
}

fn attributes_row_text(
    text: &str,
    x: f32,
    y: f32,
    max_width: f32,
    pixels_per_unit: f32,
) -> TextBlock {
    let _ = pixels_per_unit;
    settings_text(
        text,
        ATTRIBUTES_BODY_FONT_SIZE_UNITS,
        SETTINGS_TEXT_COLOR,
        [x, y],
        TextAlignment::Left,
        Some(max_width.max(1.0)),
    )
}

const SKILLS_WINDOW_WIDTH_UNITS: f32 = 300.0;
const SKILLS_WINDOW_HEIGHT_UNITS: f32 = 360.0;
const SKILLS_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [-92.0, -20.0];
const SKILLS_CONTENT_PAD_UNITS: f32 = 10.0;
const SKILLS_SECTION_GAP_UNITS: f32 = 8.0;
const SKILLS_ROW_GAP_UNITS: f32 = 2.0;
const SKILLS_ENTRY_GAP_UNITS: f32 = 8.0;
const SKILLS_ROW_HEIGHT_UNITS: f32 = 15.0;
const SKILLS_HEADING_HEIGHT_UNITS: f32 = 16.0;
const SKILLS_BODY_FONT_SIZE_UNITS: f32 = 10.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum SkillSourceKind {
    Innate,
    Equipment,
    Learned,
}

impl SkillSourceKind {
    fn label(self) -> &'static str {
        match self {
            Self::Innate => "Innate",
            Self::Equipment => "Equipment",
            Self::Learned => "Learned",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SkillEntryView {
    pub(crate) name: String,
    pub(crate) description: String,
    pub(crate) source: SkillSourceKind,
    pub(crate) availability: String,
    pub(crate) cooldown: String,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SkillsLiveData {
    pub(crate) entries: Vec<SkillEntryView>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct SkillsPreviewData {
    pub(crate) skill_points: u32,
    pub(crate) rank: u32,
    pub(crate) rank_cap: u32,
    pub(crate) next_rank_effect: &'static str,
    pub(crate) advancement_requirement: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SkillsWindow {
    chrome: ProofPanelWindow,
}

pub(crate) struct SkillsWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
}

struct SkillsLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    content: ScreenRect,
}

impl Default for SkillsWindow {
    fn default() -> Self {
        Self {
            chrome: ProofPanelWindow::with_size_and_center_offset(
                [SKILLS_WINDOW_WIDTH_UNITS, SKILLS_WINDOW_HEIGHT_UNITS],
                SKILLS_INITIAL_CENTER_OFFSET_UNITS,
            ),
        }
    }
}

impl SkillsWindow {
    pub(crate) fn open(&mut self) {
        self.chrome.open();
    }

    pub(crate) fn close(&mut self) {
        self.chrome.close();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    pub(crate) fn apply_key(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) -> bool {
        if physical_key != PhysicalKey::Code(KeyCode::KeyK) {
            return false;
        }
        self.chrome
            .apply_key(PhysicalKey::Code(KeyCode::KeyI), state, repeat)
    }

    fn layout(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<SkillsLayout>, String> {
        let Some(window) = place_proof_window(&mut self.chrome, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let header = ScreenRect {
            min: window.min,
            max: [
                window.max[0],
                window.min[1] + INVENTORY_HEADER_HEIGHT_UNITS * pixels_per_unit,
            ],
        };
        let close_button = ScreenRect {
            min: [
                header.max[0]
                    - (INVENTORY_CLOSE_INSET_UNITS + INVENTORY_CLOSE_SIZE_UNITS) * pixels_per_unit,
                header.min[1] + INVENTORY_CLOSE_INSET_UNITS * pixels_per_unit,
            ],
            max: [
                header.max[0] - INVENTORY_CLOSE_INSET_UNITS * pixels_per_unit,
                header.min[1]
                    + (INVENTORY_CLOSE_INSET_UNITS + INVENTORY_CLOSE_SIZE_UNITS) * pixels_per_unit,
            ],
        };
        let pad = SKILLS_CONTENT_PAD_UNITS * pixels_per_unit;
        let content = ScreenRect {
            min: [window.min[0] + pad, header.max[1] + pad * 0.5],
            max: [window.max[0] - pad, window.max[1] - pad],
        };
        Ok(Some(SkillsLayout {
            window,
            header,
            close_button,
            content,
        }))
    }

    pub(crate) fn frame(
        &mut self,
        assets: &SettingsV2Assets,
        live: &SkillsLiveData,
        preview: Option<SkillsPreviewData>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<SkillsWindowFrame>, String> {
        let Some(layout) = self.layout(viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let mut skin_quads = Vec::new();
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.window,
            &assets.panel,
            INVENTORY_PANEL_BORDER_UNITS,
            pixels_per_unit,
        )?;
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.header,
            &assets.header,
            INVENTORY_HEADER_BORDER_UNITS,
            pixels_per_unit,
        )?;
        let mut texts = vec![skills_title(&layout, pixels_per_unit)];
        let close_texture = match self.chrome.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);

        let mut cursor_y = layout.content.min[1];
        let row_h = SKILLS_ROW_HEIGHT_UNITS * pixels_per_unit;
        let gap = SKILLS_ROW_GAP_UNITS * pixels_per_unit;
        let entry_gap = SKILLS_ENTRY_GAP_UNITS * pixels_per_unit;
        let section_gap = SKILLS_SECTION_GAP_UNITS * pixels_per_unit;
        let heading_h = SKILLS_HEADING_HEIGHT_UNITS * pixels_per_unit;

        texts.push(settings_heading(
            "Available Skills",
            ScreenRect {
                min: [layout.content.min[0], cursor_y],
                max: [layout.content.max[0], cursor_y + heading_h],
            },
            pixels_per_unit,
        ));
        cursor_y += heading_h + gap;
        if live.entries.is_empty() {
            texts.push(skills_row_text(
                "No skills available.",
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
            ));
            cursor_y += row_h + section_gap;
        } else {
            for entry in &live.entries {
                texts.push(skills_row_text(
                    &format!("{}  [{}]", entry.name, entry.source.label()),
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
                ));
                cursor_y += row_h + gap;
                texts.push(skills_row_text(
                    &entry.description,
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
                ));
                cursor_y += row_h + gap;
                texts.push(skills_row_text(
                    &format!("{}  |  {}", entry.availability, entry.cooldown),
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
                ));
                cursor_y += row_h + entry_gap;
            }
            cursor_y += section_gap - entry_gap;
        }

        if let Some(preview) = preview {
            texts.push(settings_heading(
                "Progression Preview",
                ScreenRect {
                    min: [layout.content.min[0], cursor_y],
                    max: [layout.content.max[0], cursor_y + heading_h],
                },
                pixels_per_unit,
            ));
            cursor_y += heading_h + gap;
            for line in [
                format!("Skill Points  {}", preview.skill_points),
                format!("Rank  {} / Cap {}", preview.rank, preview.rank_cap),
                format!("Next Rank  {}", preview.next_rank_effect),
                format!("Requires  {}", preview.advancement_requirement),
                "Upgrade  [preview only]".to_owned(),
            ] {
                texts.push(skills_row_text(
                    &line,
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
                ));
                cursor_y += row_h + gap;
            }
            let _ = cursor_y;
        }

        Ok(Some(SkillsWindowFrame { skin_quads, texts }))
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        self.chrome.apply_chrome_pointer(
            Some(WindowChromeLayout {
                window: layout.window,
                header: layout.header,
                close_button: layout.close_button,
            }),
            state,
            cursor,
            pixels_per_unit,
        )
    }

    pub(crate) fn pointer_moved(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.chrome.pointer_moved(cursor, viewport, pixels_per_unit)
    }

    pub(crate) fn contains_window(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.layout(viewport, pixels_per_unit)
            .ok()
            .flatten()
            .is_some_and(|layout| layout.window.contains(cursor))
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.chrome.cancel_pointer_interaction();
    }
}

fn skills_title(layout: &SkillsLayout, pixels_per_unit: f32) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.header.min[0] + SKILLS_CONTENT_PAD_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    TextBlock {
        content: TextContent("SKILLS".to_owned()),
        style: TextStyle::at_size(
            TITLE_FONT_SIZE_UNITS,
            [1.0, 1.0, 1.0, 1.0],
            TextAlignment::Left,
        ),
        anchor: title_anchor,
        max_width: Some(max_width),
        clip: None,
    }
}

fn skills_row_text(text: &str, x: f32, y: f32, max_width: f32) -> TextBlock {
    settings_text(
        text,
        SKILLS_BODY_FONT_SIZE_UNITS,
        SETTINGS_TEXT_COLOR,
        [x, y],
        TextAlignment::Left,
        Some(max_width.max(1.0)),
    )
}

fn settings_launcher_bounds(
    viewport: PixelViewport,
    pixels_per_unit: f32,
) -> Result<ScreenRect, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let width = SETTINGS_LAUNCHER_WIDTH_UNITS * pixels_per_unit;
    let height = SETTINGS_BUTTON_HEIGHT_UNITS * pixels_per_unit;
    let inset = SETTINGS_LAUNCHER_INSET_UNITS * pixels_per_unit;
    let max = [
        viewport.x as f32 + viewport.width as f32 - inset,
        viewport.y as f32 + inset + height,
    ];
    Ok(ScreenRect {
        min: [max[0] - width, max[1] - height],
        max,
    })
}

fn settings_heading(label: &str, bounds: ScreenRect, pixels_per_unit: f32) -> TextBlock {
    let font_px = SETTINGS_SECTION_FONT_SIZE_UNITS * pixels_per_unit;
    settings_text(
        label,
        SETTINGS_SECTION_FONT_SIZE_UNITS,
        SETTINGS_TEXT_COLOR,
        [
            bounds.min[0],
            bounds.min[1] + ((bounds.height() - font_px) * 0.5).max(0.0),
        ],
        TextAlignment::Left,
        Some(bounds.width().max(1.0)),
    )
}

fn next_settings_channel(session: SettingsSessionState) -> Option<u32> {
    if session.max_channel == 0 {
        return None;
    }
    Some((session.current_channel + 1) % (session.max_channel + 1))
}

fn settings_control_enabled(
    control: SettingsControl,
    settings: DisplaySettings,
    session: SettingsSessionState,
) -> bool {
    match control {
        SettingsControl::Resolution => settings.window_mode == WindowMode::Windowed,
        SettingsControl::ChangeChannel => {
            session.pending_channel.is_none() && next_settings_channel(session).is_some()
        }
        _ => true,
    }
}

fn settings_control_name(control: SettingsControl) -> &'static str {
    match control {
        SettingsControl::Fullscreen => "Fullscreen",
        SettingsControl::Resolution => "Resolution",
        SettingsControl::RenderQuality => "Render Quality",
        SettingsControl::UiScale => "UI Scale",
        SettingsControl::ChangeChannel => "Change Channel",
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => "Return to Login",
        SettingsControl::ExitGame => "Exit Game",
    }
}

fn settings_control_value(
    control: SettingsControl,
    settings: DisplaySettings,
    session: SettingsSessionState,
) -> String {
    match control {
        SettingsControl::Fullscreen => match settings.window_mode {
            WindowMode::Windowed => "OFF".to_string(),
            WindowMode::BorderlessFullscreen => "ON".to_string(),
        },
        SettingsControl::Resolution => format!("{} ▼", settings.resolution.label()),
        SettingsControl::RenderQuality => {
            format!("{} ▼", render_quality_label(settings.render_scale))
        }
        SettingsControl::UiScale => format!("{}% ▼", settings.ui_scale.percent()),
        SettingsControl::ChangeChannel => {
            let current = session.current_channel + 1;
            match session.pending_channel {
                Some(target) => format!("{current} -> {}...", target + 1),
                None => next_settings_channel(session)
                    .map(|target| format!("{current} -> {} ▼", target + 1))
                    .unwrap_or_else(|| current.to_string()),
            }
        }
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => "RETURN".to_string(),
        SettingsControl::ExitGame => "EXIT".to_string(),
    }
}

fn render_quality_label(scale: RenderScale) -> &'static str {
    if scale == RenderScale::DEFAULT {
        "High"
    } else {
        "Performance"
    }
}

fn settings_action(
    control: SettingsControl,
    settings: DisplaySettings,
    session: SettingsSessionState,
) -> Option<SettingsAction> {
    match control {
        SettingsControl::Fullscreen => {
            Some(SettingsAction::SetWindowMode(match settings.window_mode {
                WindowMode::Windowed => WindowMode::BorderlessFullscreen,
                WindowMode::BorderlessFullscreen => WindowMode::Windowed,
            }))
        }
        SettingsControl::Resolution if settings.window_mode != WindowMode::Windowed => None,
        SettingsControl::Resolution => {
            let current = RESOLUTION_PRESETS
                .iter()
                .position(|preset| *preset == settings.resolution)
                .unwrap_or(0);
            Some(SettingsAction::SetResolution(
                RESOLUTION_PRESETS[(current + 1) % RESOLUTION_PRESETS.len()],
            ))
        }
        SettingsControl::RenderQuality => Some(SettingsAction::SetRenderScale(
            if settings.render_scale == RenderScale::DEFAULT {
                RenderScale::PERFORMANCE_FALLBACK
            } else {
                RenderScale::DEFAULT
            },
        )),
        SettingsControl::UiScale => {
            let current = UI_SCALE_PRESETS
                .iter()
                .position(|preset| (preset.get() - settings.ui_scale.get()).abs() < 0.001)
                .unwrap_or(1);
            Some(SettingsAction::SetUiScale(
                UI_SCALE_PRESETS[(current + 1) % UI_SCALE_PRESETS.len()],
            ))
        }
        SettingsControl::ChangeChannel => {
            next_settings_channel(session).map(SettingsAction::ChangeChannel)
        }
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => Some(SettingsAction::ReturnToLogin),
        SettingsControl::ExitGame => Some(SettingsAction::ExitGame),
    }
}

fn settings_text(
    text: &str,
    font_size: f32,
    color: [f32; 4],
    anchor: [f32; 2],
    alignment: TextAlignment,
    max_width: Option<f32>,
) -> TextBlock {
    TextBlock {
        content: TextContent(text.to_string()),
        style: TextStyle::at_size(font_size, color, alignment),
        anchor,
        max_width,
        clip: None,
    }
}

impl UiItemIconAssets {
    pub(crate) fn load_placeholder(
        assets: &mut AssetRuntime,
        registry: &ContentRegistry,
    ) -> Result<Self, String> {
        let texture = assets.register_image(
            "ui.inventory.item.placeholder",
            placeholder_item_icon_image(),
        )?;
        let resolved = ResolvedVisual {
            texture,
            rect_px: [0, 0, ITEM_PLACEHOLDER_SIZE_PX, ITEM_PLACEHOLDER_SIZE_PX],
            uv: [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            pivot_px: [0.0, 0.0],
            dimensions_px: [ITEM_PLACEHOLDER_SIZE_PX, ITEM_PLACEHOLDER_SIZE_PX],
            pixels_per_unit: 1.0,
        };
        assets.register_visual(ITEM_PLACEHOLDER_VISUAL_KEY, resolved)?;
        let fallback = ui_item_icon_visual(resolved);
        for presentation in registry.iter_item_presentations() {
            register_item_icon_file(assets, &presentation.icon);
        }
        let mut by_definition = HashMap::new();
        for presentation in registry.iter_item_presentations() {
            match assets.visual(&presentation.icon).copied() {
                Some(visual) => {
                    by_definition.insert(presentation.content_id, ui_item_icon_visual(visual));
                }
                None => eprintln!(
                    "PURGATORY item icon fallback: definition='{}' missing visual='{}'",
                    presentation.authored_id, presentation.icon
                ),
            }
        }
        Ok(Self {
            fallback,
            by_definition,
        })
    }

    fn resolve(&self, definition: ContentId) -> UiItemIconVisual {
        self.by_definition
            .get(&definition)
            .copied()
            .unwrap_or(self.fallback)
    }

    pub(crate) fn world_sprite(
        &self,
        definition: ContentId,
    ) -> Option<(crate::renderer::SpriteTextureId, [[f32; 2]; 4])> {
        let icon = self.by_definition.get(&definition).copied()?;
        let u0 = icon.uv_min[0];
        let v0 = icon.uv_min[1];
        let u1 = icon.uv_max[0];
        let v1 = icon.uv_max[1];
        Some((icon.texture, [[u0, v1], [u1, v1], [u1, v0], [u0, v0]]))
    }
}

fn register_item_icon_file(assets: &mut AssetRuntime, key: &str) {
    if key.is_empty() || key == ITEM_PLACEHOLDER_VISUAL_KEY || assets.visual(key).is_some() {
        return;
    }
    let path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../Graphic/items")
        .join(format!("{key}.png"));
    let Ok(bytes) = std::fs::read(&path) else {
        return;
    };
    let Ok(image) = image::load_from_memory(&bytes).map(|image| image.to_rgba8()) else {
        return;
    };
    let width = image.width();
    let height = image.height();
    if width == 0 || height == 0 {
        return;
    }
    let Ok(texture) = assets.register_image(key, image) else {
        return;
    };
    let resolved = ResolvedVisual {
        texture,
        rect_px: [0, 0, width, height],
        uv: [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
        pivot_px: [0.0, 0.0],
        dimensions_px: [width, height],
        pixels_per_unit: 1.0,
    };
    let _ = assets.register_visual(key, resolved);
}

fn ui_item_icon_visual(visual: ResolvedVisual) -> UiItemIconVisual {
    UiItemIconVisual {
        texture: visual.texture,
        uv_min: visual.uv[3],
        uv_max: visual.uv[1],
        dimensions_px: visual.dimensions_px,
    }
}

fn placeholder_item_icon_image() -> image::RgbaImage {
    let mut image = image::RgbaImage::new(ITEM_PLACEHOLDER_SIZE_PX, ITEM_PLACEHOLDER_SIZE_PX);
    let center = (ITEM_PLACEHOLDER_SIZE_PX / 2) as i32;
    for y in 3..ITEM_PLACEHOLDER_SIZE_PX - 3 {
        for x in 3..ITEM_PLACEHOLDER_SIZE_PX - 3 {
            let distance = (x as i32 - center).abs() + (y as i32 - center).abs();
            if distance <= 13 {
                let color = if distance >= 11 {
                    image::Rgba([55, 72, 94, 255])
                } else {
                    image::Rgba([226, 214, 177, 255])
                };
                image.put_pixel(x, y, color);
            }
        }
    }
    const QUESTION_MARK: [&str; 7] = [
        "01110", "10001", "00001", "00110", "00100", "00000", "00100",
    ];
    for (row, pixels) in QUESTION_MARK.iter().enumerate() {
        for (column, pixel) in pixels.bytes().enumerate() {
            if pixel == b'1' {
                for offset_y in 0..2 {
                    for offset_x in 0..2 {
                        image.put_pixel(
                            11 + column as u32 * 2 + offset_x,
                            8 + row as u32 * 2 + offset_y,
                            image::Rgba([38, 48, 64, 255]),
                        );
                    }
                }
            }
        }
    }
    image
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct UiTabs {
    selected_index: usize,
    pressed_index: Option<usize>,
}

impl UiTabs {
    pub(crate) fn selected_index(&self) -> usize {
        self.selected_index
    }

    pub(crate) fn pressed_index(&self) -> Option<usize> {
        self.pressed_index
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        bounds: ScreenRect,
        tab_count: usize,
        gap: f32,
    ) -> bool {
        if !finite_non_negative(gap) {
            self.pressed_index = None;
            return false;
        }
        match state {
            ElementState::Pressed => {
                self.pressed_index =
                    cursor.and_then(|cursor| tab_at(bounds, tab_count, gap, cursor));
                self.pressed_index.is_some()
            }
            ElementState::Released => {
                let Some(pressed) = self.pressed_index.take() else {
                    return false;
                };
                if cursor.and_then(|cursor| tab_at(bounds, tab_count, gap, cursor)) == Some(pressed)
                {
                    self.selected_index = pressed;
                }
                true
            }
        }
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.pressed_index = None;
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct UiTabsFrame {
    pub(crate) textured_rects: Vec<UiTexturedRect>,
    pub(crate) texts: Vec<TextBlock>,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
struct UiCurrencyDisplay {
    gold: u64,
    silver: u64,
}

impl UiCurrencyDisplay {
    fn frame(self, bounds: ScreenRect, pixels_per_unit: f32) -> Result<Vec<TextBlock>, String> {
        validate_pixels_per_unit(pixels_per_unit)?;
        if !bounds.min.into_iter().chain(bounds.max).all(f32::is_finite)
            || bounds.width() <= 0.0
            || bounds.height() < CURRENCY_FONT_SIZE_UNITS * pixels_per_unit
        {
            return Err("inventory currency bounds are too small".to_string());
        }
        let font_size = CURRENCY_FONT_SIZE_UNITS * pixels_per_unit;
        let anchor_y = bounds.min[1] + ((bounds.height() - font_size) * 0.5).max(0.0);
        let column_width = bounds.width() * 0.5;
        Ok(vec![
            TextBlock {
                content: TextContent(format!("Gold: {}", self.gold)),
                style: TextStyle::at_size(
                    CURRENCY_FONT_SIZE_UNITS,
                    GOLD_TEXT_COLOR,
                    TextAlignment::Center,
                ),
                anchor: [bounds.min[0] + column_width * 0.5, anchor_y],
                max_width: Some(column_width),
                clip: None,
            },
            TextBlock {
                content: TextContent(format!("Silver: {}", self.silver)),
                style: TextStyle::at_size(
                    CURRENCY_FONT_SIZE_UNITS,
                    SILVER_TEXT_COLOR,
                    TextAlignment::Center,
                ),
                anchor: [bounds.min[0] + column_width * 1.5, anchor_y],
                max_width: Some(column_width),
                clip: None,
            },
        ])
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InventoryTabVisual {
    Active,
    Inactive,
    Hover,
    Pressed,
}

fn resolve_inventory_tab_visual(
    selected: bool,
    hovered: bool,
    pressed: bool,
) -> InventoryTabVisual {
    if pressed {
        InventoryTabVisual::Pressed
    } else if selected {
        InventoryTabVisual::Active
    } else if hovered {
        InventoryTabVisual::Hover
    } else {
        InventoryTabVisual::Inactive
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum InventorySlotVisual {
    Normal,
    Hover,
    Selected,
}

fn resolve_inventory_slot_visual(selected: bool, hovered: bool) -> InventorySlotVisual {
    if selected {
        InventorySlotVisual::Selected
    } else if hovered {
        InventorySlotVisual::Hover
    } else {
        InventorySlotVisual::Normal
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct InventoryV2Metrics {
    tab_overlap: f32,
}

impl InventoryV2Metrics {
    fn compact(tab_overlap: f32) -> Self {
        Self { tab_overlap }
    }

    fn validate(self) -> Result<(), String> {
        if !(self.tab_overlap.is_finite()
            && self.tab_overlap >= 0.0
            && self.tab_overlap < INVENTORY_TAB_HEIGHT_UNITS)
        {
            return Err("inventory tab overlap does not fit the tab".to_string());
        }
        let [left, top, right, bottom] = INVENTORY_PANEL_BORDER_UNITS;
        let [header_left, header_top, header_right, header_bottom] = INVENTORY_HEADER_BORDER_UNITS;
        let [footer_left, footer_top, footer_right, footer_bottom] = INVENTORY_FOOTER_BORDER_UNITS;
        let close_bottom = INVENTORY_HEADER_TOP_INSET_UNITS
            + INVENTORY_CLOSE_INSET_UNITS
            + INVENTORY_CLOSE_SIZE_UNITS;
        let header_limit = INVENTORY_HEADER_TOP_INSET_UNITS + INVENTORY_HEADER_HEIGHT_UNITS;
        if left <= 0.0
            || top <= 0.0
            || right <= 0.0
            || bottom <= 0.0
            || header_left <= 0.0
            || header_right <= 0.0
            || footer_left <= 0.0
            || footer_right <= 0.0
            || header_top + header_bottom >= INVENTORY_HEADER_HEIGHT_UNITS
            || footer_top + footer_bottom >= INVENTORY_FOOTER_HEIGHT_UNITS
            || close_bottom > header_limit
            || INVENTORY_FOOTER_HEIGHT_UNITS < INVENTORY_COIN_SIZE_UNITS
            || INVENTORY_FOOTER_HEIGHT_UNITS < INVENTORY_MENU_SIZE_UNITS
            || INVENTORY_FOOTER_HEIGHT_UNITS < CURRENCY_FONT_SIZE_UNITS
            || INVENTORY_HEADER_HEIGHT_UNITS < INVENTORY_BAG_SIZE_UNITS
            || INVENTORY_HEADER_HEIGHT_UNITS < INVENTORY_CLOSE_SIZE_UNITS
            || INVENTORY_TABBED_BORDER_UNITS
                .iter()
                .any(|border| *border <= 0.0)
            || INVENTORY_TABBED_RAIL_HEIGHT_UNITS <= 0.0
            || INVENTORY_TAB_SHOULDER_UNITS <= 0.0
        {
            return Err("inventory V2 geometry is invalid".to_string());
        }
        let [tab_left, _, tab_right, _] = INVENTORY_TABBED_BORDER_UNITS;
        let strip =
            inventory_inner_size()[0] - tab_left - tab_right - INVENTORY_TAB_SHOULDER_UNITS * 2.0;
        if strip <= INVENTORY_TAB_LABELS.len() as f32 {
            return Err("inventory tab strip does not fit inside the content corners".to_string());
        }
        Ok(())
    }

    fn window_size(self) -> Result<[f32; 2], String> {
        self.validate()?;
        let inner = inventory_inner_size();
        Ok([
            inner[0] + INVENTORY_HEADER_INSET_UNITS * 2.0,
            INVENTORY_HEADER_TOP_INSET_UNITS
                + INVENTORY_HEADER_HEIGHT_UNITS
                + INVENTORY_TAB_HEADER_GAP_UNITS
                + INVENTORY_TAB_HEIGHT_UNITS
                - self.tab_overlap
                + inner[1]
                + INVENTORY_FOOTER_GAP_UNITS
                + INVENTORY_FOOTER_HEIGHT_UNITS
                + INVENTORY_PANEL_BORDER_UNITS[3],
        ])
    }
}

fn inventory_grid_size() -> [f32; 2] {
    let columns = INVENTORY_SLOT_COLUMNS as f32;
    let rows = INVENTORY_SLOT_ROWS as f32;
    [
        columns * INVENTORY_SLOT_SIZE_UNITS + (columns - 1.0) * INVENTORY_SLOT_GAP_UNITS,
        rows * INVENTORY_SLOT_SIZE_UNITS + (rows - 1.0) * INVENTORY_SLOT_GAP_UNITS,
    ]
}

fn inventory_inner_size() -> [f32; 2] {
    let grid = inventory_grid_size();
    let [left, top, right, bottom] = INVENTORY_PANEL_BORDER_UNITS;
    [
        left + INVENTORY_GRID_PADDING_UNITS + grid[0] + INVENTORY_GRID_PADDING_UNITS + right,
        top + INVENTORY_GRID_PADDING_UNITS + grid[1] + INVENTORY_GRID_PADDING_UNITS + bottom,
    ]
}

pub(crate) struct InventoryV2Assets {
    metrics: InventoryV2Metrics,
    panel: UiV2NineSlice,
    tabbed_body: UiV2NineSlice,
    tabbed_rail: UiV2Image,
    header: UiV2NineSlice,
    footer: UiV2NineSlice,
    tooltip: UiV2NineSlice,
    close: [UiV2Image; 3],
    tabs: [UiV2Image; 4],
    slots: [UiV2Image; 3],
    bag: UiV2Image,
    coin: UiV2Image,
    menu: [UiV2Image; 3],
}

impl InventoryV2Assets {
    pub(crate) fn load(runtime: &mut AssetRuntime) -> Result<Self, String> {
        let catalog = load_ui_v2_catalog(runtime)?;
        let overlap_px = shared_tab_overlap(&catalog)? as f32;
        let mut loader = ClientAssetLoader::new(runtime);
        let panel = load_ui_v2_nine_slice(&mut loader, &catalog, "panel_body_9slice")?;
        let tabbed_body =
            load_ui_v2_nine_slice(&mut loader, &catalog, "tabbed_content_body_9slice")?;
        let tabbed_rail = load_ui_v2_image(&mut loader, &catalog, "tabbed_content_top_edge")?;
        let header = load_ui_v2_nine_slice(&mut loader, &catalog, "panel_header_9slice")?;
        let footer = load_ui_v2_nine_slice(&mut loader, &catalog, "inventory_footer_9slice")?;
        let tooltip = load_ui_v2_nine_slice(&mut loader, &catalog, "tooltip_body_9slice")?;
        let close = array3(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &[
                "close_button_normal",
                "close_button_hover",
                "close_button_pressed",
            ],
        )?)?;
        let tabs = array4(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &["tab_active", "tab_inactive", "tab_hover", "tab_pressed"],
        )?)?;
        let slots = array3(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &["slot_normal", "slot_hover", "slot_selected"],
        )?)?;
        let menu = array3(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &[
                "menu_list_button_normal",
                "menu_list_button_hover",
                "menu_list_button_pressed",
            ],
        )?)?;
        let bag = load_ui_v2_image(&mut loader, &catalog, "icon_bag")?;
        let coin = load_ui_v2_image(&mut loader, &catalog, "icon_coin")?;
        let source_height = tabs[0].size_px[1] as f32;
        if source_height <= overlap_px {
            return Err("inventory tab overlap does not fit the tab artwork".to_string());
        }
        let metrics =
            InventoryV2Metrics::compact(overlap_px / source_height * INVENTORY_TAB_HEIGHT_UNITS);
        metrics.validate()?;
        Ok(Self {
            metrics,
            panel,
            tabbed_body,
            tabbed_rail,
            header,
            footer,
            tooltip,
            close,
            tabs,
            slots,
            bag,
            coin,
            menu,
        })
    }

    pub(crate) fn metrics(&self) -> InventoryV2Metrics {
        self.metrics
    }
}

fn shared_tab_overlap(catalog: &crate::ui_v2::UiV2Catalog) -> Result<u32, String> {
    let names = ["tab_active", "tab_inactive", "tab_hover", "tab_pressed"];
    let mut overlap = None;
    for name in names {
        let info = catalog.get(name)?;
        let Some(value) = info.content_overlap else {
            return Err(format!("UI V2 asset {name} is missing contentOverlap"));
        };
        if let Some(previous) = overlap
            && previous != value
        {
            return Err(format!(
                "UI V2 asset {name} contentOverlap {value} does not match {previous}"
            ));
        }
        overlap = Some(value);
    }
    overlap.ok_or_else(|| "UI V2 tab family is missing contentOverlap".to_string())
}

fn array2(images: Vec<UiV2Image>) -> Result<[UiV2Image; 2], String> {
    images
        .try_into()
        .map_err(|_| "UI V2 state family length is not 2".to_string())
}

fn array3(images: Vec<UiV2Image>) -> Result<[UiV2Image; 3], String> {
    images
        .try_into()
        .map_err(|_| "UI V2 state family length is not 3".to_string())
}

fn array4(images: Vec<UiV2Image>) -> Result<[UiV2Image; 4], String> {
    images
        .try_into()
        .map_err(|_| "UI V2 state family length is not 4".to_string())
}

/// Load a textual V2 button family. Every state must share one horizontal slice.
pub(crate) fn load_v2_text_buttons(
    loader: &mut ClientAssetLoader<'_>,
    catalog: &UiV2Catalog,
    names: &[&str],
) -> Result<Vec<UiV2NineSlice>, String> {
    if names.is_empty() {
        return Err("V2 text button family is empty".to_string());
    }
    let mut loaded: Vec<UiV2NineSlice> = Vec::with_capacity(names.len());
    for name in names {
        let image = load_ui_v2_nine_slice(loader, catalog, name)?;
        if let Some(first) = loaded.first()
            && (image.size_px != first.size_px || image.slice_ltrb != first.slice_ltrb)
        {
            return Err(format!(
                "V2 text button {name} does not share the family slice"
            ));
        }
        if image.slice_ltrb[1] != 0 || image.slice_ltrb[3] != 0 {
            return Err(format!(
                "V2 text button {name} slice {:?} is not a horizontal 3-slice",
                image.slice_ltrb
            ));
        }
        loaded.push(image);
    }
    Ok(loaded)
}

struct InventoryLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    bag: ScreenRect,
    tabs: [ScreenRect; INVENTORY_TAB_LABELS.len()],
    inner: ScreenRect,
    slots: [ScreenRect; INVENTORY_SLOT_COUNT],
    footer: ScreenRect,
    coin: ScreenRect,
    menu_button: ScreenRect,
    currency: ScreenRect,
}

fn layout_inventory(
    metrics: InventoryV2Metrics,
    window: ScreenRect,
    pixels_per_unit: f32,
) -> Result<InventoryLayout, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    metrics.validate()?;
    let scale = pixels_per_unit;
    let inner_size = [
        inventory_inner_size()[0] * scale,
        inventory_inner_size()[1] * scale,
    ];
    let header = ScreenRect {
        min: [
            window.min[0] + INVENTORY_HEADER_INSET_UNITS * scale,
            window.min[1] + INVENTORY_HEADER_TOP_INSET_UNITS * scale,
        ],
        max: [
            window.max[0] - INVENTORY_HEADER_INSET_UNITS * scale,
            window.min[1]
                + (INVENTORY_HEADER_TOP_INSET_UNITS + INVENTORY_HEADER_HEIGHT_UNITS) * scale,
        ],
    };
    let close_size = INVENTORY_CLOSE_SIZE_UNITS * scale;
    let close_max_x = header.max[0] - INVENTORY_CLOSE_RIGHT_INSET_UNITS * scale;
    let close_min_y = header.min[1] + INVENTORY_CLOSE_INSET_UNITS * scale;
    let close_button = ScreenRect {
        min: [close_max_x - close_size, close_min_y],
        max: [close_max_x, close_min_y + close_size],
    };
    let bag_size = INVENTORY_BAG_SIZE_UNITS * scale;
    let bag_min_x = header.min[0] + INVENTORY_BAG_INSET_UNITS * scale;
    let bag_min_y = header.min[1] + (header.height() - bag_size) * 0.5;
    let bag = ScreenRect {
        min: [bag_min_x, bag_min_y],
        max: [bag_min_x + bag_size, bag_min_y + bag_size],
    };
    let inner = ScreenRect {
        min: [
            header.min[0],
            header.max[1]
                + (INVENTORY_TAB_HEADER_GAP_UNITS + INVENTORY_TAB_HEIGHT_UNITS
                    - metrics.tab_overlap)
                    * scale,
        ],
        max: [
            header.max[0],
            header.max[1]
                + (INVENTORY_TAB_HEADER_GAP_UNITS + INVENTORY_TAB_HEIGHT_UNITS
                    - metrics.tab_overlap)
                    * scale
                + inner_size[1],
        ],
    };
    let tab_height = INVENTORY_TAB_HEIGHT_UNITS * scale;
    let tab_top = header.max[1] + INVENTORY_TAB_HEADER_GAP_UNITS * scale;
    let strip_min =
        inner.min[0] + (INVENTORY_TABBED_BORDER_UNITS[0] + INVENTORY_TAB_SHOULDER_UNITS) * scale;
    let strip_max =
        inner.max[0] - (INVENTORY_TABBED_BORDER_UNITS[2] + INVENTORY_TAB_SHOULDER_UNITS) * scale;
    let tab_width = (strip_max - strip_min) / INVENTORY_TAB_LABELS.len() as f32;
    let mut tabs = [ScreenRect {
        min: [0.0, 0.0],
        max: [0.0, 0.0],
    }; INVENTORY_TAB_LABELS.len()];
    for (index, tab) in tabs.iter_mut().enumerate() {
        let min_x = strip_min + index as f32 * tab_width;
        *tab = ScreenRect {
            min: [min_x, tab_top],
            max: [min_x + tab_width, tab_top + tab_height],
        };
    }
    let slot_size = INVENTORY_SLOT_SIZE_UNITS * scale;
    let slot_gap = INVENTORY_SLOT_GAP_UNITS * scale;
    let slot_origin_x =
        inner.min[0] + (INVENTORY_PANEL_BORDER_UNITS[0] + INVENTORY_GRID_PADDING_UNITS) * scale;
    let slot_origin_y =
        inner.min[1] + (INVENTORY_PANEL_BORDER_UNITS[1] + INVENTORY_GRID_PADDING_UNITS) * scale;
    let mut slots = [ScreenRect {
        min: [0.0, 0.0],
        max: [0.0, 0.0],
    }; INVENTORY_SLOT_COUNT];
    for row in 0..INVENTORY_SLOT_ROWS {
        for column in 0..INVENTORY_SLOT_COLUMNS {
            let min = [
                slot_origin_x + column as f32 * (slot_size + slot_gap),
                slot_origin_y + row as f32 * (slot_size + slot_gap),
            ];
            slots[row * INVENTORY_SLOT_COLUMNS + column] = ScreenRect {
                min,
                max: [min[0] + slot_size, min[1] + slot_size],
            };
        }
    }
    let footer = ScreenRect {
        min: [
            inner.min[0],
            inner.max[1] + INVENTORY_FOOTER_GAP_UNITS * scale,
        ],
        max: [
            inner.max[0],
            inner.max[1] + (INVENTORY_FOOTER_GAP_UNITS + INVENTORY_FOOTER_HEIGHT_UNITS) * scale,
        ],
    };
    let coin_size = INVENTORY_COIN_SIZE_UNITS * scale;
    let menu_size = INVENTORY_MENU_SIZE_UNITS * scale;
    let content_inset = INVENTORY_FOOTER_CONTENT_INSET_UNITS * scale;
    let coin = ScreenRect {
        min: [
            footer.min[0] + content_inset,
            footer.min[1] + (footer.height() - coin_size) * 0.5,
        ],
        max: [
            footer.min[0] + content_inset + coin_size,
            footer.min[1] + (footer.height() - coin_size) * 0.5 + coin_size,
        ],
    };
    let menu_button = ScreenRect {
        min: [
            footer.max[0] - content_inset - menu_size,
            footer.min[1] + (footer.height() - menu_size) * 0.5,
        ],
        max: [
            footer.max[0] - content_inset,
            footer.min[1] + (footer.height() - menu_size) * 0.5 + menu_size,
        ],
    };
    let currency = ScreenRect {
        min: [
            coin.max[0] + INVENTORY_CONTROL_GAP_UNITS * scale,
            footer.min[1],
        ],
        max: [
            menu_button.min[0] - INVENTORY_CONTROL_GAP_UNITS * scale,
            footer.max[1],
        ],
    };
    let content_bottom = window.max[1] - INVENTORY_PANEL_BORDER_UNITS[3] * scale;
    let slots_inside = slots.iter().all(|slot| {
        slot.min[0] > inner.min[0]
            && slot.max[0] < inner.max[0]
            && slot.min[1] > inner.min[1]
            && slot.max[1] < inner.max[1]
    });
    let inside = header.max[0] <= window.max[0]
        && header.min[0] >= window.min[0]
        && close_button.max[1] <= header.max[1]
        && bag.max[0] < close_button.min[0]
        && tabs[tabs.len() - 1].max[0] <= inner.max[0] + 0.01
        && slots_inside
        && footer.max[1] <= content_bottom + 0.01
        && footer.max[0] <= window.max[0]
        && currency.width() > CURRENCY_FONT_SIZE_UNITS * scale
        && currency.height() + 0.01 >= CURRENCY_FONT_SIZE_UNITS * scale
        && coin.max[0] < menu_button.min[0]
        && (inner.max[0] - inner.min[0] - inner_size[0]).abs() < 0.05
        && (inner.max[1] - inner.min[1] - inner_size[1]).abs() < 0.05;
    if !inside {
        return Err("inventory layout does not fit its window".to_string());
    }
    Ok(InventoryLayout {
        window,
        header,
        close_button,
        bag,
        tabs,
        inner,
        slots,
        footer,
        coin,
        menu_button,
        currency,
    })
}

fn fixture_inventory_metrics() -> InventoryV2Metrics {
    InventoryV2Metrics::compact(2.0)
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct InventoryWindow {
    chrome: ProofPanelWindow,
    metrics: InventoryV2Metrics,
    tabs: UiTabs,
    currency: UiCurrencyDisplay,
    selected_item: Option<ItemInstanceId>,
    pressed_item: Option<ItemInstanceId>,
    pressed_position: Option<[f32; 2]>,
    dragging_item: Option<ItemInstanceId>,
    completed_drag: Option<ItemInstanceId>,
    completed_click: Option<ItemInstanceId>,
    menu_pressed: bool,
    slot_hit_regions: Vec<ScreenRect>,
    item_hit_regions: Vec<(ScreenRect, ItemInstanceId)>,
}

impl Default for InventoryWindow {
    fn default() -> Self {
        Self::new(fixture_inventory_metrics())
    }
}

pub(crate) struct InventoryWindowFrameInput<'a> {
    pub(crate) assets: &'a InventoryV2Assets,
    pub(crate) item_icon_assets: &'a UiItemIconAssets,
    pub(crate) entries: &'a [InventoryEntry],
    pub(crate) registry: &'a ContentRegistry,
    pub(crate) viewport: PixelViewport,
    pub(crate) pixels_per_unit: f32,
    pub(crate) cursor: Option<[f32; 2]>,
    pub(crate) outcome_label: Option<&'a str>,
}

pub(crate) struct InventoryWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) item_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
    pub(crate) tooltip_quads: Vec<UiTexturedQuad>,
    pub(crate) tooltip_texts: Vec<TextBlock>,
    pub(crate) drag_preview: Vec<UiTexturedQuad>,
}

impl InventoryWindow {
    pub(crate) fn new(metrics: InventoryV2Metrics) -> Self {
        let size = metrics
            .window_size()
            .expect("inventory metrics must describe a valid window");
        Self {
            chrome: ProofPanelWindow::with_size_and_center_offset(
                size,
                INVENTORY_INITIAL_CENTER_OFFSET_UNITS,
            ),
            metrics,
            tabs: UiTabs::default(),
            currency: UiCurrencyDisplay::default(),
            selected_item: None,
            pressed_item: None,
            pressed_position: None,
            dragging_item: None,
            completed_drag: None,
            completed_click: None,
            menu_pressed: false,
            slot_hit_regions: Vec::new(),
            item_hit_regions: Vec::new(),
        }
    }

    pub(crate) fn open(&mut self) {
        self.chrome.open();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    pub(crate) fn close(&mut self) {
        self.chrome.close();
    }

    pub(crate) fn apply_key(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) -> bool {
        if physical_key != PhysicalKey::Code(KeyCode::KeyI) {
            return false;
        }
        self.chrome.apply_key(physical_key, state, repeat)
    }

    fn layout(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<InventoryLayout>, String> {
        let Some(window) = place_proof_window(&mut self.chrome, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        Ok(Some(layout_inventory(
            self.metrics,
            window,
            pixels_per_unit,
        )?))
    }

    pub(crate) fn frame(
        &mut self,
        input: InventoryWindowFrameInput<'_>,
    ) -> Result<Option<InventoryWindowFrame>, String> {
        let InventoryWindowFrameInput {
            assets,
            item_icon_assets,
            entries,
            registry,
            viewport,
            pixels_per_unit,
            cursor,
            outcome_label,
        } = input;
        let Some(layout) = self.layout(viewport, pixels_per_unit)? else {
            self.slot_hit_regions.clear();
            self.item_hit_regions.clear();
            return Ok(None);
        };
        let category = INVENTORY_TAB_CATEGORIES[self.tabs.selected_index()];
        let visible = visible_inventory_entries(registry, entries, category, layout.slots.len());
        self.slot_hit_regions = layout.slots.to_vec();
        self.item_hit_regions = visible
            .iter()
            .zip(self.slot_hit_regions.iter().copied())
            .map(|(entry, bounds)| (bounds, entry.item_instance_id))
            .collect();
        if self.selected_item.is_some_and(|selected| {
            !entries
                .iter()
                .any(|entry| entry.item_instance_id == selected)
        }) {
            self.selected_item = None;
        }
        let hovered_item = cursor.and_then(|cursor| self.item_at(cursor));
        let mut skin_quads = Vec::new();
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.window,
            &assets.panel,
            INVENTORY_PANEL_BORDER_UNITS,
            pixels_per_unit,
        )?;
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.header,
            &assets.header,
            INVENTORY_HEADER_BORDER_UNITS,
            pixels_per_unit,
        )?;
        let mut background_tabs = Vec::new();
        let mut foreground_tab = None;
        for (index, tab) in layout.tabs.iter().copied().enumerate() {
            let hovered = cursor.is_some_and(|cursor| tab.contains(cursor));
            let pressed = hovered && self.tabs.pressed_index == Some(index);
            let selected = self.tabs.selected_index() == index;
            let visual = resolve_inventory_tab_visual(selected, hovered, pressed);
            let texture = match visual {
                InventoryTabVisual::Active => assets.tabs[0].texture,
                InventoryTabVisual::Inactive => assets.tabs[1].texture,
                InventoryTabVisual::Hover => assets.tabs[2].texture,
                InventoryTabVisual::Pressed => assets.tabs[3].texture,
            };
            let quad = compose_stretched_quad(tab, texture)?;
            if matches!(
                visual,
                InventoryTabVisual::Active | InventoryTabVisual::Pressed
            ) {
                foreground_tab = Some(quad);
            } else {
                background_tabs.push(quad);
            }
        }
        skin_quads.extend(background_tabs);
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.inner,
            &assets.tabbed_body,
            INVENTORY_TABBED_BORDER_UNITS,
            pixels_per_unit,
        )?;
        let active_tab = layout.tabs[self.tabs.selected_index()];
        for rail in inventory_content_rails(layout.inner, active_tab, pixels_per_unit) {
            skin_quads.push(compose_stretched_quad(rail, assets.tabbed_rail.texture)?);
        }
        if let Some(quad) = foreground_tab {
            skin_quads.push(quad);
        }
        for (index, slot) in layout.slots.iter().copied().enumerate() {
            let item = self.item_hit_regions.get(index).map(|(_, item)| *item);
            let visual = resolve_inventory_slot_visual(
                item.is_some() && item == self.selected_item,
                item.is_some() && item == hovered_item,
            );
            let texture = match visual {
                InventorySlotVisual::Normal => assets.slots[0].texture,
                InventorySlotVisual::Hover => assets.slots[1].texture,
                InventorySlotVisual::Selected => assets.slots[2].texture,
            };
            skin_quads.push(compose_stretched_quad(slot, texture)?);
        }
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.footer,
            &assets.footer,
            INVENTORY_FOOTER_BORDER_UNITS,
            pixels_per_unit,
        )?;
        skin_quads.push(compose_stretched_quad(layout.bag, assets.bag.texture)?);
        let close_visual = self.chrome.close_button_visual(cursor, layout.close_button);
        let close_texture = match close_visual {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);
        skin_quads.push(compose_stretched_quad(layout.coin, assets.coin.texture)?);
        let menu_hovered = cursor.is_some_and(|cursor| layout.menu_button.contains(cursor));
        let menu_texture = if self.menu_pressed && menu_hovered {
            assets.menu[2].texture
        } else if menu_hovered {
            assets.menu[1].texture
        } else {
            assets.menu[0].texture
        };
        skin_quads.push(compose_stretched_quad(layout.menu_button, menu_texture)?);

        let item_frame = inventory_items_frame(
            registry,
            item_icon_assets,
            entries,
            category,
            &layout.slots,
            pixels_per_unit,
            self.dragging_item,
        )?;
        let mut texts = Vec::new();
        texts.push(inventory_title(&layout, pixels_per_unit));
        texts.extend(inventory_tab_labels(&layout.tabs, pixels_per_unit)?);
        texts.extend(self.currency.frame(layout.currency, pixels_per_unit)?);
        texts.extend(item_frame.texts);
        if let Some(label) = outcome_label {
            texts.push(TextBlock {
                content: TextContent(label.to_owned()),
                style: TextStyle::at_size(
                    TITLE_FONT_SIZE_UNITS,
                    [1.0, 1.0, 1.0, 1.0],
                    TextAlignment::Left,
                ),
                anchor: [
                    layout.footer.min[0] + 4.0 * pixels_per_unit,
                    layout.footer.min[1] + 2.0 * pixels_per_unit,
                ],
                max_width: Some(layout.footer.width().max(1.0)),
                clip: None,
            });
        }

        let mut tooltip_quads = Vec::new();
        let mut tooltip_texts = Vec::new();
        if let Some(item) = hovered_item
            && let Some(entry) = entries.iter().find(|entry| entry.item_instance_id == item)
        {
            let tooltip = inventory_tooltip_frame(
                assets,
                registry,
                entry,
                cursor.expect("hovered item requires cursor"),
                viewport,
                pixels_per_unit,
            )?;
            tooltip_quads = tooltip.quads;
            tooltip_texts = tooltip.texts;
        }
        let mut drag_preview = Vec::new();
        if let (Some(item), Some(cursor)) = (self.dragging_item, cursor)
            && let Some(entry) = entries.iter().find(|entry| entry.item_instance_id == item)
        {
            drag_preview.push(inventory_drag_preview(
                item_icon_assets.resolve(entry.definition),
                cursor,
                pixels_per_unit,
            )?);
        }
        Ok(Some(InventoryWindowFrame {
            skin_quads,
            item_quads: item_frame.quads,
            texts,
            tooltip_quads,
            tooltip_texts,
            drag_preview,
        }))
    }

    pub(crate) fn pointer_moved(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.update_drag(cursor);
        self.chrome.pointer_moved(cursor, viewport, pixels_per_unit) || self.is_dragging()
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        let selected_tab_before = self.tabs.selected_index();
        let tab_bounds = ScreenRect {
            min: layout.tabs[0].min,
            max: layout.tabs[layout.tabs.len() - 1].max,
        };
        if self.tabs.apply_pointer_button(
            state,
            cursor,
            tab_bounds,
            INVENTORY_TAB_LABELS.len(),
            INVENTORY_TAB_GAP_UNITS * pixels_per_unit,
        ) {
            self.pressed_item = None;
            if state == ElementState::Released && self.tabs.selected_index() != selected_tab_before
            {
                self.selected_item = None;
            }
            self.menu_pressed = false;
            return true;
        }

        let hit_menu = cursor.is_some_and(|cursor| layout.menu_button.contains(cursor));
        match state {
            ElementState::Pressed if hit_menu => {
                self.menu_pressed = true;
                self.pressed_item = None;
                self.pressed_position = None;
                self.dragging_item = None;
                return true;
            }
            ElementState::Released if self.menu_pressed => {
                self.menu_pressed = false;
                return true;
            }
            _ => {}
        }

        let hit_item = cursor.and_then(|cursor| self.item_at(cursor));
        let hit_slot = cursor.is_some_and(|cursor| {
            self.slot_hit_regions
                .iter()
                .copied()
                .any(|slot| slot.contains(cursor))
        });
        match state {
            ElementState::Pressed if hit_slot => {
                self.pressed_item = hit_item;
                self.pressed_position = cursor;
                self.dragging_item = None;
                if hit_item.is_none() {
                    self.selected_item = None;
                }
                return true;
            }
            ElementState::Released => {
                let pressed = self.pressed_item.take();
                self.pressed_position = None;
                if let Some(pressed) = pressed {
                    if self.dragging_item.take().is_some() {
                        self.completed_drag = Some(pressed);
                    } else if hit_item == Some(pressed) {
                        self.selected_item = Some(pressed);
                        self.completed_click = Some(pressed);
                    }
                    return true;
                }
                if hit_slot {
                    return true;
                }
            }
            ElementState::Pressed => {}
        }

        self.chrome.apply_chrome_pointer(
            Some(WindowChromeLayout {
                window: layout.window,
                header: layout.header,
                close_button: layout.close_button,
            }),
            state,
            cursor,
            pixels_per_unit,
        )
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.chrome.cancel_pointer_interaction();
        self.tabs.cancel_pointer_interaction();
        self.pressed_item = None;
        self.pressed_position = None;
        self.dragging_item = None;
        self.completed_drag = None;
        self.completed_click = None;
        self.menu_pressed = false;
    }

    pub(crate) fn take_completed_drag(&mut self) -> Option<ItemInstanceId> {
        self.completed_drag.take()
    }

    pub(crate) fn take_completed_click(&mut self) -> Option<ItemInstanceId> {
        self.completed_click.take()
    }

    pub(crate) fn contains_window(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.layout(viewport, pixels_per_unit)
            .ok()
            .flatten()
            .is_some_and(|layout| layout.window.contains(cursor))
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.dragging_item.is_some()
    }

    fn update_drag(&mut self, cursor: [f32; 2]) {
        let Some(item) = self.pressed_item else {
            return;
        };
        let Some(origin) = self.pressed_position else {
            return;
        };
        let dx = cursor[0] - origin[0];
        let dy = cursor[1] - origin[1];
        if dx.mul_add(dx, dy * dy) >= ITEM_DRAG_THRESHOLD_PX.powi(2) {
            self.dragging_item = Some(item);
        }
    }

    fn item_at(&self, cursor: [f32; 2]) -> Option<ItemInstanceId> {
        self.item_hit_regions
            .iter()
            .find_map(|(bounds, item)| bounds.contains(cursor).then_some(*item))
    }
}

fn inventory_content_rails(
    inner: ScreenRect,
    active_tab: ScreenRect,
    pixels_per_unit: f32,
) -> [ScreenRect; 2] {
    let corner_left = INVENTORY_TABBED_BORDER_UNITS[0] * pixels_per_unit;
    let corner_right = INVENTORY_TABBED_BORDER_UNITS[2] * pixels_per_unit;
    let rail_height = INVENTORY_TABBED_RAIL_HEIGHT_UNITS * pixels_per_unit;
    let top = inner.min[1];
    let bottom = top + rail_height;
    [
        ScreenRect {
            min: [inner.min[0] + corner_left, top],
            max: [active_tab.min[0], bottom],
        },
        ScreenRect {
            min: [active_tab.max[0], top],
            max: [inner.max[0] - corner_right, bottom],
        },
    ]
}

fn inventory_title(layout: &InventoryLayout, pixels_per_unit: f32) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.bag.max[0] + TITLE_CONTROL_GAP_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    TextBlock {
        content: TextContent("Item Inventory".to_owned()),
        style: TextStyle::at_size(
            TITLE_FONT_SIZE_UNITS,
            [1.0, 1.0, 1.0, 1.0],
            TextAlignment::Left,
        ),
        anchor: title_anchor,
        max_width: Some(max_width),
        clip: None,
    }
}

fn inventory_tab_labels(
    tabs: &[ScreenRect],
    pixels_per_unit: f32,
) -> Result<Vec<TextBlock>, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let font_px = INVENTORY_TAB_FONT_SIZE_UNITS * pixels_per_unit;
    let padding = INVENTORY_TAB_TEXT_PADDING_UNITS * pixels_per_unit;
    Ok(tabs
        .iter()
        .zip(INVENTORY_TAB_LABELS)
        .map(|(tab, label)| TextBlock {
            content: TextContent(label.to_string()),
            style: TextStyle::at_size(
                INVENTORY_TAB_FONT_SIZE_UNITS,
                TAB_TEXT_COLOR,
                TextAlignment::Center,
            ),
            anchor: [
                (tab.min[0] + tab.max[0]) * 0.5,
                tab.min[1] + ((tab.height() - font_px) * 0.5).max(0.0),
            ],
            max_width: Some((tab.width() - padding * 2.0).max(1.0)),
            clip: None,
        })
        .collect())
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DragSource {
    Inventory(ItemInstanceId),
    Equipped(u8),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DragDestination {
    Inventory,
    Equipment(u8),
    EquipmentWindow,
    Outside,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DragResolution {
    Equip {
        item_instance_id: ItemInstanceId,
        slot: u8,
    },
    Unequip {
        slot: u8,
    },
    Drop {
        item_instance_id: ItemInstanceId,
    },
    Noop,
}

pub(crate) fn resolve_drag(
    source: DragSource,
    destination: DragDestination,
    inventory_equipment_slot: Option<u8>,
) -> DragResolution {
    match (source, destination) {
        (DragSource::Inventory(item_instance_id), DragDestination::Equipment(slot))
            if inventory_equipment_slot == Some(slot) =>
        {
            DragResolution::Equip {
                item_instance_id,
                slot,
            }
        }
        (DragSource::Equipped(slot), DragDestination::Inventory) => {
            DragResolution::Unequip { slot }
        }
        (DragSource::Inventory(item_instance_id), DragDestination::Outside) => {
            DragResolution::Drop { item_instance_id }
        }
        _ => DragResolution::Noop,
    }
}

const _: () = assert!(EQUIPMENT_SLOT_COUNT == EquipmentSlot::COUNT);

pub(crate) struct EquipmentV2Assets {
    panel: UiV2NineSlice,
    header: UiV2NineSlice,
    close: [UiV2Image; 3],
    slots: [UiV2Image; 2],
    helmet: UiV2Image,
}

impl EquipmentV2Assets {
    pub(crate) fn load(runtime: &mut AssetRuntime) -> Result<Self, String> {
        let catalog = load_ui_v2_catalog(runtime)?;
        let mut loader = ClientAssetLoader::new(runtime);
        let panel = load_ui_v2_nine_slice(&mut loader, &catalog, "panel_body_9slice")?;
        let header = load_ui_v2_nine_slice(&mut loader, &catalog, "panel_header_9slice")?;
        let close = array3(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &[
                "close_button_normal",
                "close_button_hover",
                "close_button_pressed",
            ],
        )?)?;
        let slots = array2(load_ui_v2_state_family(
            &mut loader,
            &catalog,
            &["slot_normal", "slot_hover"],
        )?)?;
        let helmet = load_ui_v2_image(&mut loader, &catalog, "icon_helmet")?;
        Ok(Self {
            panel,
            header,
            close,
            slots,
            helmet,
        })
    }
}

fn equipment_label_block_units() -> f32 {
    EQUIPMENT_LABEL_GAP_UNITS + EQUIPMENT_LABEL_FONT_SIZE_UNITS
}

fn equipment_grid_size() -> [f32; 2] {
    let columns = EQUIPMENT_SLOT_COLUMNS as f32;
    let rows = EQUIPMENT_SLOT_ROWS as f32;
    let label = equipment_label_block_units();
    [
        columns * EQUIPMENT_SLOT_SIZE_UNITS + (columns - 1.0) * EQUIPMENT_COLUMN_GAP_UNITS,
        rows * (EQUIPMENT_SLOT_SIZE_UNITS + label) + (rows - 1.0) * EQUIPMENT_ROW_GAP_UNITS,
    ]
}

fn equipment_window_size() -> [f32; 2] {
    let grid = equipment_grid_size();
    [
        INVENTORY_HEADER_INSET_UNITS * 2.0 + EQUIPMENT_CONTENT_INSET_UNITS * 2.0 + grid[0],
        INVENTORY_HEADER_TOP_INSET_UNITS
            + INVENTORY_HEADER_HEIGHT_UNITS
            + EQUIPMENT_HEADER_GAP_UNITS
            + grid[1]
            + EQUIPMENT_BOTTOM_INSET_UNITS,
    ]
}

struct EquipmentLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    helmet: ScreenRect,
    slots: [ScreenRect; EQUIPMENT_SLOT_COUNT],
    labels: [ScreenRect; EQUIPMENT_SLOT_COUNT],
}

fn layout_equipment(window: ScreenRect, pixels_per_unit: f32) -> Result<EquipmentLayout, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let scale = pixels_per_unit;
    let header = ScreenRect {
        min: [
            window.min[0] + INVENTORY_HEADER_INSET_UNITS * scale,
            window.min[1] + INVENTORY_HEADER_TOP_INSET_UNITS * scale,
        ],
        max: [
            window.max[0] - INVENTORY_HEADER_INSET_UNITS * scale,
            window.min[1]
                + (INVENTORY_HEADER_TOP_INSET_UNITS + INVENTORY_HEADER_HEIGHT_UNITS) * scale,
        ],
    };
    let close_size = INVENTORY_CLOSE_SIZE_UNITS * scale;
    let close_max_x = header.max[0] - INVENTORY_CLOSE_RIGHT_INSET_UNITS * scale;
    let close_min_y = header.min[1] + INVENTORY_CLOSE_INSET_UNITS * scale;
    let close_button = ScreenRect {
        min: [close_max_x - close_size, close_min_y],
        max: [close_max_x, close_min_y + close_size],
    };
    let helmet_size = INVENTORY_BAG_SIZE_UNITS * scale;
    let helmet_min_x = header.min[0] + INVENTORY_BAG_INSET_UNITS * scale;
    let helmet_min_y = header.min[1] + (header.height() - helmet_size) * 0.5;
    let helmet = ScreenRect {
        min: [helmet_min_x, helmet_min_y],
        max: [helmet_min_x + helmet_size, helmet_min_y + helmet_size],
    };
    let slot_size = EQUIPMENT_SLOT_SIZE_UNITS * scale;
    let column_gap = EQUIPMENT_COLUMN_GAP_UNITS * scale;
    let row_gap = EQUIPMENT_ROW_GAP_UNITS * scale;
    let label_gap = EQUIPMENT_LABEL_GAP_UNITS * scale;
    let label_height = EQUIPMENT_LABEL_FONT_SIZE_UNITS * scale;
    let row_stride = slot_size + label_gap + label_height + row_gap;
    let origin = [
        header.min[0] + EQUIPMENT_CONTENT_INSET_UNITS * scale,
        header.max[1] + EQUIPMENT_HEADER_GAP_UNITS * scale,
    ];
    let mut slots = [ScreenRect {
        min: [0.0, 0.0],
        max: [0.0, 0.0],
    }; EQUIPMENT_SLOT_COUNT];
    let mut labels = slots;
    for row in 0..EQUIPMENT_SLOT_ROWS {
        for column in 0..EQUIPMENT_SLOT_COLUMNS {
            let index = row * EQUIPMENT_SLOT_COLUMNS + column;
            let min = [
                origin[0] + column as f32 * (slot_size + column_gap),
                origin[1] + row as f32 * row_stride,
            ];
            let slot = ScreenRect {
                min,
                max: [min[0] + slot_size, min[1] + slot_size],
            };
            let label_min_y = slot.max[1] + label_gap;
            labels[index] = ScreenRect {
                min: [slot.min[0], label_min_y],
                max: [slot.max[0], label_min_y + label_height],
            };
            slots[index] = slot;
        }
    }
    let content_fits = slots.iter().zip(labels.iter()).all(|(slot, label)| {
        slot.min[0] >= window.min[0]
            && slot.max[0] <= window.max[0]
            && slot.min[1] >= header.max[1]
            && label.max[1] <= window.max[1]
            && label.min[1] + 0.01 >= slot.max[1]
            && label.max[0] <= window.max[0]
    });
    let inside = header.min[0] >= window.min[0]
        && header.max[0] <= window.max[0]
        && close_button.min[0] >= header.min[0]
        && close_button.max[1] <= header.max[1]
        && helmet.max[0] < close_button.min[0]
        && helmet.min[1] >= header.min[1]
        && helmet.max[1] <= header.max[1]
        && content_fits;
    if !inside {
        return Err("equipment layout does not fit its window".to_string());
    }
    Ok(EquipmentLayout {
        window,
        header,
        close_button,
        helmet,
        slots,
        labels,
    })
}

fn equipment_title(layout: &EquipmentLayout, pixels_per_unit: f32) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.helmet.max[0] + TITLE_CONTROL_GAP_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    TextBlock {
        content: TextContent("Equipment".to_owned()),
        style: TextStyle::at_size(
            TITLE_FONT_SIZE_UNITS,
            [1.0, 1.0, 1.0, 1.0],
            TextAlignment::Left,
        ),
        anchor: title_anchor,
        max_width: Some(max_width),
        clip: None,
    }
}

fn equipment_labels(
    layout: &EquipmentLayout,
    pixels_per_unit: f32,
) -> Result<Vec<TextBlock>, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    Ok(layout
        .labels
        .iter()
        .zip(EQUIPMENT_SLOT_LABELS)
        .map(|(label, text)| TextBlock {
            content: TextContent(text.to_string()),
            style: TextStyle::at_size(
                EQUIPMENT_LABEL_FONT_SIZE_UNITS,
                EQUIPMENT_LABEL_COLOR,
                TextAlignment::Center,
            ),
            anchor: [(label.min[0] + label.max[0]) * 0.5, label.min[1]],
            max_width: Some(label.width().max(1.0)),
            clip: None,
        })
        .collect())
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct EquipmentWindow {
    chrome: ProofPanelWindow,
    slot_hit_regions: Vec<ScreenRect>,
    occupied_slots: [Option<ContentId>; EquipmentSlot::COUNT],
    pressed_slot: Option<u8>,
    pressed_position: Option<[f32; 2]>,
    dragging_slot: Option<u8>,
    completed_drag: Option<u8>,
    completed_click: Option<u8>,
}

pub(crate) struct EquipmentWindowFrameInput<'a> {
    pub(crate) assets: &'a EquipmentV2Assets,
    pub(crate) item_icon_assets: &'a UiItemIconAssets,
    pub(crate) equipment: Option<ReplicatedEquipment>,
    pub(crate) viewport: PixelViewport,
    pub(crate) pixels_per_unit: f32,
    pub(crate) cursor: Option<[f32; 2]>,
}

impl Default for EquipmentWindow {
    fn default() -> Self {
        Self {
            chrome: ProofPanelWindow::with_size_and_center_offset(
                equipment_window_size(),
                EQUIPMENT_INITIAL_CENTER_OFFSET_UNITS,
            ),
            slot_hit_regions: Vec::new(),
            occupied_slots: [None; EquipmentSlot::COUNT],
            pressed_slot: None,
            pressed_position: None,
            dragging_slot: None,
            completed_drag: None,
            completed_click: None,
        }
    }
}

impl EquipmentWindow {
    pub(crate) fn open(&mut self) {
        self.chrome.open();
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    pub(crate) fn close(&mut self) {
        self.chrome.close();
    }

    pub(crate) fn apply_key(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) -> bool {
        if physical_key != PhysicalKey::Code(KeyCode::KeyO) {
            return false;
        }
        self.chrome
            .apply_key(PhysicalKey::Code(KeyCode::KeyI), state, repeat)
    }

    fn layout(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<EquipmentLayout>, String> {
        let Some(window) = place_proof_window(&mut self.chrome, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        Ok(Some(layout_equipment(window, pixels_per_unit)?))
    }

    pub(crate) fn frame(
        &mut self,
        input: EquipmentWindowFrameInput<'_>,
    ) -> Result<Option<EquipmentWindowFrame>, String> {
        let EquipmentWindowFrameInput {
            assets,
            item_icon_assets,
            equipment,
            viewport,
            pixels_per_unit,
            cursor,
        } = input;
        let Some(layout) = self.layout(viewport, pixels_per_unit)? else {
            self.slot_hit_regions.clear();
            return Ok(None);
        };
        self.slot_hit_regions = layout.slots.to_vec();
        self.occupied_slots =
            std::array::from_fn(|index| equipment.and_then(|state| state.get(index as u8)));
        let mut skin_quads = Vec::new();
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.window,
            &assets.panel,
            INVENTORY_PANEL_BORDER_UNITS,
            pixels_per_unit,
        )?;
        push_inventory_nine_slice(
            &mut skin_quads,
            layout.header,
            &assets.header,
            INVENTORY_HEADER_BORDER_UNITS,
            pixels_per_unit,
        )?;
        for slot in layout.slots {
            let hovered = cursor.is_some_and(|point| slot.contains(point));
            let texture = if hovered {
                assets.slots[1].texture
            } else {
                assets.slots[0].texture
            };
            skin_quads.push(compose_stretched_quad(slot, texture)?);
        }
        skin_quads.push(compose_stretched_quad(
            layout.helmet,
            assets.helmet.texture,
        )?);
        let close_texture = match self.chrome.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);
        let item_quads = equipment_items_frame(
            item_icon_assets,
            &self.occupied_slots,
            &layout.slots,
            pixels_per_unit,
            self.dragging_slot,
        )?;
        let mut texts = vec![equipment_title(&layout, pixels_per_unit)];
        texts.extend(equipment_labels(&layout, pixels_per_unit)?);
        let mut drag_preview = Vec::new();
        if let (Some(slot), Some(cursor)) = (self.dragging_slot, cursor)
            && let Some(definition) = self.occupied_slots[usize::from(slot)]
        {
            drag_preview.push(inventory_drag_preview(
                item_icon_assets.resolve(definition),
                cursor,
                pixels_per_unit,
            )?);
        }
        Ok(Some(EquipmentWindowFrame {
            skin_quads,
            item_quads,
            texts,
            drag_preview,
        }))
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        let hit_slot = cursor.and_then(|point| self.slot_at(point));
        match state {
            ElementState::Pressed if hit_slot.is_some() => {
                self.pressed_slot =
                    hit_slot.filter(|slot| self.occupied_slots[usize::from(*slot)].is_some());
                self.pressed_position = cursor;
                self.dragging_slot = None;
                return true;
            }
            ElementState::Released => {
                let pressed = self.pressed_slot.take();
                self.pressed_position = None;
                if let Some(slot) = pressed {
                    if self.dragging_slot.take().is_some() {
                        self.completed_drag = Some(slot);
                    } else if hit_slot == Some(slot) {
                        self.completed_click = Some(slot);
                    }
                    return true;
                }
                if hit_slot.is_some() {
                    return true;
                }
            }
            ElementState::Pressed => {}
        }
        self.chrome.apply_chrome_pointer(
            Some(WindowChromeLayout {
                window: layout.window,
                header: layout.header,
                close_button: layout.close_button,
            }),
            state,
            cursor,
            pixels_per_unit,
        )
    }

    pub(crate) fn pointer_moved(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.update_drag(cursor);
        self.chrome.pointer_moved(cursor, viewport, pixels_per_unit) || self.is_dragging()
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.chrome.cancel_pointer_interaction();
        self.pressed_slot = None;
        self.pressed_position = None;
        self.dragging_slot = None;
        self.completed_drag = None;
        self.completed_click = None;
    }

    pub(crate) fn take_completed_drag(&mut self) -> Option<u8> {
        self.completed_drag.take()
    }

    pub(crate) fn take_completed_click(&mut self) -> Option<u8> {
        self.completed_click.take()
    }

    pub(crate) fn slot_at(&self, cursor: [f32; 2]) -> Option<u8> {
        self.slot_hit_regions
            .iter()
            .position(|bounds| bounds.contains(cursor))
            .and_then(|index| u8::try_from(index).ok())
    }

    pub(crate) fn contains_window(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.layout(viewport, pixels_per_unit)
            .ok()
            .flatten()
            .is_some_and(|layout| layout.window.contains(cursor))
    }

    pub(crate) fn is_dragging(&self) -> bool {
        self.dragging_slot.is_some()
    }

    fn update_drag(&mut self, cursor: [f32; 2]) {
        let Some(slot) = self.pressed_slot else {
            return;
        };
        let Some(origin) = self.pressed_position else {
            return;
        };
        let dx = cursor[0] - origin[0];
        let dy = cursor[1] - origin[1];
        if dx.mul_add(dx, dy * dy) >= ITEM_DRAG_THRESHOLD_PX.powi(2) {
            self.dragging_slot = Some(slot);
        }
    }
}

pub(crate) struct EquipmentWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) item_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
    pub(crate) drag_preview: Vec<UiTexturedQuad>,
}

struct UiInventoryItemsFrame {
    quads: Vec<UiTexturedQuad>,
    texts: Vec<TextBlock>,
}

struct UiInventoryTooltipFrame {
    quads: Vec<UiTexturedQuad>,
    texts: Vec<TextBlock>,
}

fn visible_inventory_entries<'a>(
    registry: &ContentRegistry,
    entries: &'a [InventoryEntry],
    category: ItemCategory,
    capacity: usize,
) -> Vec<&'a InventoryEntry> {
    let mut visible: Vec<&InventoryEntry> = entries
        .iter()
        .filter(|entry| {
            registry
                .item_by_id(entry.definition)
                .map(|definition| definition.category)
                .unwrap_or(ItemCategory::Misc)
                == category
        })
        .collect();
    visible.sort_by_key(|entry| entry.slot);
    visible.truncate(capacity);
    visible
}

fn inventory_items_frame(
    registry: &ContentRegistry,
    item_icon_assets: &UiItemIconAssets,
    entries: &[InventoryEntry],
    category: ItemCategory,
    slots: &[ScreenRect],
    pixels_per_unit: f32,
    dragging_item: Option<ItemInstanceId>,
) -> Result<UiInventoryItemsFrame, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let visible = visible_inventory_entries(registry, entries, category, slots.len());

    let mut quads = Vec::with_capacity(visible.len());
    let mut texts = Vec::new();
    for (entry, slot) in visible.into_iter().zip(slots.iter().copied()) {
        if dragging_item == Some(entry.item_instance_id) {
            continue;
        }
        let icon = item_icon_assets.resolve(entry.definition);
        let icon_bounds = fit_item_icon(slot, icon.dimensions_px, pixels_per_unit)?;
        quads.push(compose_uv_quad(
            icon_bounds,
            icon.texture,
            icon.uv_min,
            icon.uv_max,
        )?);
        if entry.quantity > 1 {
            let font_size = INVENTORY_QUANTITY_FONT_SIZE_UNITS * pixels_per_unit;
            let inset = INVENTORY_QUANTITY_INSET_UNITS * pixels_per_unit;
            texts.push(TextBlock {
                content: TextContent(entry.quantity.to_string()),
                style: TextStyle::at_size(
                    INVENTORY_QUANTITY_FONT_SIZE_UNITS,
                    INVENTORY_QUANTITY_COLOR,
                    TextAlignment::Right,
                ),
                anchor: [slot.max[0] - inset, slot.max[1] - font_size - inset],
                max_width: Some((slot.max[0] - slot.min[0] - inset * 2.0).max(1.0)),
                clip: None,
            });
        }
    }
    Ok(UiInventoryItemsFrame { quads, texts })
}

fn inventory_drag_preview(
    icon: UiItemIconVisual,
    cursor: [f32; 2],
    pixels_per_unit: f32,
) -> Result<UiTexturedQuad, String> {
    let preview = drag_preview_icon(icon, cursor, pixels_per_unit)?;
    compose_uv_quad(
        ScreenRect {
            min: preview.min,
            max: preview.max,
        },
        preview.texture,
        preview.uv_min,
        preview.uv_max,
    )
}

fn equipment_items_frame(
    item_icon_assets: &UiItemIconAssets,
    occupied_slots: &[Option<ContentId>; EquipmentSlot::COUNT],
    slots: &[ScreenRect],
    pixels_per_unit: f32,
    dragging_slot: Option<u8>,
) -> Result<Vec<UiTexturedQuad>, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let mut quads = Vec::new();
    for (index, (definition, slot)) in occupied_slots.iter().zip(slots.iter().copied()).enumerate()
    {
        if dragging_slot == u8::try_from(index).ok() {
            continue;
        }
        let Some(definition) = definition else {
            continue;
        };
        let icon = item_icon_assets.resolve(*definition);
        let icon_bounds = fit_item_icon(slot, icon.dimensions_px, pixels_per_unit)?;
        quads.push(compose_uv_quad(
            icon_bounds,
            icon.texture,
            icon.uv_min,
            icon.uv_max,
        )?);
    }
    Ok(quads)
}

fn drag_preview_icon(
    icon: UiItemIconVisual,
    cursor: [f32; 2],
    pixels_per_unit: f32,
) -> Result<UiTexturedRect, String> {
    let half_slot = 20.0 * pixels_per_unit;
    let slot = UiTexturedRect {
        min: [cursor[0] - half_slot, cursor[1] - half_slot],
        max: [cursor[0] + half_slot, cursor[1] + half_slot],
        texture: icon.texture,
        uv_min: icon.uv_min,
        uv_max: icon.uv_max,
        tint: [1.0; 4],
    };
    let bounds = fit_item_icon(
        ScreenRect {
            min: slot.min,
            max: slot.max,
        },
        icon.dimensions_px,
        pixels_per_unit,
    )?;
    Ok(UiTexturedRect {
        min: bounds.min,
        max: bounds.max,
        texture: icon.texture,
        uv_min: icon.uv_min,
        uv_max: icon.uv_max,
        tint: [1.0; 4],
    })
}

fn inventory_tooltip_content(
    definition: Option<&purgatory_content::ItemDefinition>,
    presentation: Option<&purgatory_content::ItemPresentation>,
    entry: &InventoryEntry,
) -> (String, String, String) {
    if let Some(definition) = definition {
        let title = presentation
            .map(|item| item.display_name.trim())
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| definition.authored_id.clone());
        let description = presentation
            .map(|item| item.description.trim().to_string())
            .unwrap_or_default();
        (
            title,
            format!(
                "{} | Qty {} | Stack {}",
                definition.category.as_str(),
                entry.quantity,
                definition.stack_limit
            ),
            description,
        )
    } else {
        (
            "Unknown item".to_string(),
            format!("misc | Qty {} | definition unavailable", entry.quantity),
            String::new(),
        )
    }
}

fn inventory_tooltip_bounds(
    cursor: [f32; 2],
    viewport: PixelViewport,
    pixels_per_unit: f32,
    description_present: bool,
) -> Result<ScreenRect, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let width = INVENTORY_TOOLTIP_WIDTH_UNITS * pixels_per_unit;
    let line_count = if description_present { 3.0 } else { 2.0 };
    let height = (INVENTORY_TOOLTIP_FONT_SIZE_UNITS * line_count
        + INVENTORY_TOOLTIP_LINE_GAP_UNITS * (line_count - 1.0)
        + INVENTORY_TOOLTIP_PADDING_UNITS * 2.0)
        * pixels_per_unit;
    let offset = INVENTORY_TOOLTIP_OFFSET_UNITS * pixels_per_unit;
    let viewport_min = [viewport.x as f32, viewport.y as f32];
    let viewport_max = [
        viewport.x as f32 + viewport.width as f32,
        viewport.y as f32 + viewport.height as f32,
    ];
    let mut min = [cursor[0] + offset, cursor[1] + offset];
    if min[0] + width > viewport_max[0] {
        min[0] = (cursor[0] - offset - width).max(viewport_min[0]);
    }
    if min[1] + height > viewport_max[1] {
        min[1] = (cursor[1] - offset - height).max(viewport_min[1]);
    }
    min[0] = min[0].clamp(
        viewport_min[0],
        (viewport_max[0] - width).max(viewport_min[0]),
    );
    min[1] = min[1].clamp(
        viewport_min[1],
        (viewport_max[1] - height).max(viewport_min[1]),
    );
    Ok(ScreenRect {
        min,
        max: [min[0] + width, min[1] + height],
    })
}

fn inventory_tooltip_frame(
    assets: &InventoryV2Assets,
    registry: &ContentRegistry,
    entry: &InventoryEntry,
    cursor: [f32; 2],
    viewport: PixelViewport,
    pixels_per_unit: f32,
) -> Result<UiInventoryTooltipFrame, String> {
    let (title, detail, description) = inventory_tooltip_content(
        registry.item_by_id(entry.definition),
        registry.item_presentation_by_id(entry.definition),
        entry,
    );
    let bounds =
        inventory_tooltip_bounds(cursor, viewport, pixels_per_unit, !description.is_empty())?;
    let width = bounds.width();
    let padding = INVENTORY_TOOLTIP_PADDING_UNITS * pixels_per_unit;
    let font_size = INVENTORY_TOOLTIP_FONT_SIZE_UNITS * pixels_per_unit;
    let line_gap = INVENTORY_TOOLTIP_LINE_GAP_UNITS * pixels_per_unit;
    let text_width = (width - padding * 2.0).max(1.0);
    let title_anchor = [bounds.min[0] + padding, bounds.min[1] + padding];
    let detail_anchor = [title_anchor[0], title_anchor[1] + font_size + line_gap];
    let mut texts = vec![
        TextBlock {
            content: TextContent(title),
            style: TextStyle::at_size(
                INVENTORY_TOOLTIP_FONT_SIZE_UNITS,
                INVENTORY_TOOLTIP_TITLE_COLOR,
                TextAlignment::Left,
            ),
            anchor: title_anchor,
            max_width: Some(text_width),
            clip: None,
        },
        TextBlock {
            content: TextContent(detail),
            style: TextStyle::at_size(
                INVENTORY_TOOLTIP_FONT_SIZE_UNITS,
                INVENTORY_TOOLTIP_DETAIL_COLOR,
                TextAlignment::Left,
            ),
            anchor: detail_anchor,
            max_width: Some(text_width),
            clip: None,
        },
    ];
    if !description.is_empty() {
        texts.push(TextBlock {
            content: TextContent(description),
            style: TextStyle::at_size(
                INVENTORY_TOOLTIP_FONT_SIZE_UNITS,
                INVENTORY_TOOLTIP_DETAIL_COLOR,
                TextAlignment::Left,
            ),
            anchor: [detail_anchor[0], detail_anchor[1] + font_size + line_gap],
            max_width: Some(text_width),
            clip: None,
        });
    }
    let quads = compose_nine_slice_with_borders(
        bounds.min,
        [
            bounds.width() / pixels_per_unit,
            bounds.height() / pixels_per_unit,
        ],
        pixels_per_unit,
        assets.tooltip.texture,
        assets.tooltip.size_px,
        assets.tooltip.slice_ltrb,
        INVENTORY_TOOLTIP_BORDER_UNITS,
    )?;
    Ok(UiInventoryTooltipFrame { quads, texts })
}

fn fit_item_icon(
    slot: ScreenRect,
    dimensions_px: [u32; 2],
    pixels_per_unit: f32,
) -> Result<ScreenRect, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    if dimensions_px.contains(&0) {
        return Err("inventory item icon dimensions must be non-zero".to_string());
    }
    let inset = INVENTORY_ICON_INSET_UNITS * pixels_per_unit;
    let available = [
        slot.max[0] - slot.min[0] - inset * 2.0,
        slot.max[1] - slot.min[1] - inset * 2.0,
    ];
    if available[0] <= 0.0 || available[1] <= 0.0 {
        return Err("inventory slot is too small for an item icon".to_string());
    }
    let scale =
        (available[0] / dimensions_px[0] as f32).min(available[1] / dimensions_px[1] as f32);
    let size = [
        dimensions_px[0] as f32 * scale,
        dimensions_px[1] as f32 * scale,
    ];
    let min = [
        slot.min[0] + (slot.max[0] - slot.min[0] - size[0]) * 0.5,
        slot.min[1] + (slot.max[1] - slot.min[1] - size[1]) * 0.5,
    ];
    Ok(ScreenRect {
        min,
        max: [min[0] + size[0], min[1] + size[1]],
    })
}

fn tab_rect(bounds: ScreenRect, index: usize, count: usize, gap: f32) -> ScreenRect {
    let width = (bounds.width() - gap * count.saturating_sub(1) as f32) / count as f32;
    let min_x = bounds.min[0] + index as f32 * (width + gap);
    ScreenRect {
        min: [min_x, bounds.min[1]],
        max: [
            if index + 1 == count {
                bounds.max[0]
            } else {
                min_x + width
            },
            bounds.max[1],
        ],
    }
}

fn tab_at(bounds: ScreenRect, count: usize, gap: f32, cursor: [f32; 2]) -> Option<usize> {
    if count == 0 || !bounds.contains(cursor) {
        return None;
    }
    (0..count).find(|&index| tab_rect(bounds, index, count, gap).contains(cursor))
}

fn register_metadata_texture(
    assets: &mut AssetRuntime,
    id: &str,
    authored_texture: &str,
    expected_texture: &str,
    png: &[u8],
    kind: &str,
) -> Result<(SpriteTextureId, [u32; 2]), String> {
    if authored_texture != expected_texture {
        return Err(format!(
            "UI {kind} {id} names texture {authored_texture:?}; expected {expected_texture:?}"
        ));
    }
    let texture = assets.register_png(id, png)?;
    let source_size = assets
        .resource(texture)
        .map(|resource| [resource.image.width(), resource.image.height()])
        .ok_or_else(|| format!("UI {kind} {id} texture registration was lost"))?;
    Ok((texture, source_size))
}

fn validate_atlas_metadata(
    metadata: &UiAtlasMetadata,
    source_size_px: [u32; 2],
) -> Result<(), String> {
    validate_schema_and_id(metadata.schema_version, &metadata.id, "atlas")?;
    if source_size_px != metadata.dimensions_px {
        return Err(format!(
            "UI atlas dimensions {:?} do not match decoded texture {:?}",
            metadata.dimensions_px, source_size_px
        ));
    }
    let windows = [metadata.window, metadata.message_window];
    if [metadata.window, metadata.slot, metadata.message_window]
        .into_iter()
        .any(|rect| !source_rect_fits(rect, source_size_px))
        || source_rects_overlap(metadata.window, metadata.slot)
        || source_rects_overlap(metadata.window, metadata.message_window)
        || source_rects_overlap(metadata.slot, metadata.message_window)
        || metadata.window_slice_px.left + metadata.window_slice_px.right >= metadata.window.width
        || metadata.window_slice_px.top + metadata.window_slice_px.bottom >= metadata.window.height
        || metadata.message_window_slice_px.left + metadata.message_window_slice_px.right
            >= metadata.message_window.width
        || metadata.message_window_slice_px.top + metadata.message_window_slice_px.bottom
            >= metadata.message_window.height
        || ![
            metadata.window_border_units.left,
            metadata.window_border_units.right,
            metadata.window_border_units.top,
            metadata.window_border_units.bottom,
            metadata.message_window_border_units.left,
            metadata.message_window_border_units.right,
            metadata.message_window_border_units.top,
            metadata.message_window_border_units.bottom,
        ]
        .into_iter()
        .all(finite_positive)
    {
        return Err("UI atlas window regions or slice geometry are invalid".to_string());
    }
    let button_regions = [
        ("beige", metadata.buttons.beige),
        ("red", metadata.buttons.red),
    ];
    for (name, states) in button_regions {
        let regions = [states.normal, states.hover, states.pressed];
        if !regions
            .into_iter()
            .all(|rect| source_rect_fits(rect, source_size_px))
            || !regions
                .windows(2)
                .all(|pair| pair[0].width == pair[1].width && pair[0].x == pair[1].x)
            || regions.iter().any(|rect| rect.width < 2 || rect.height < 2)
            || regions
                .windows(2)
                .any(|pair| source_rects_overlap(pair[0], pair[1]))
            || metadata.button_slice_px.left + metadata.button_slice_px.right >= states.normal.width
        {
            return Err(format!("UI atlas button variant {name} is invalid"));
        }
    }
    let small_button_regions = [
        ("confirm", metadata.small_buttons.confirm),
        ("close", metadata.small_buttons.close),
    ];
    if !small_button_regions
        .iter()
        .flat_map(|(_, states)| [states.normal, states.hover, states.pressed])
        .all(|rect| source_rect_fits(rect, source_size_px))
        || !metadata.close_size_units.into_iter().all(finite_positive)
        || !finite_non_negative(metadata.close_right_inset_units)
    {
        return Err("UI atlas small-button metadata is invalid".to_string());
    }
    let mut all_regions = windows.to_vec();
    for (_, states) in button_regions {
        all_regions.extend([states.normal, states.hover, states.pressed]);
    }
    for (_, states) in small_button_regions {
        all_regions.extend([states.normal, states.hover, states.pressed]);
    }
    all_regions.extend(metadata.icons.values().copied());
    if metadata.icons.len() != ATLAS_ICON_NAMES.len()
        || metadata
            .icons
            .values()
            .any(|rect| !source_rect_fits(*rect, source_size_px))
    {
        return Err("UI atlas icon metadata is incomplete or out of bounds".to_string());
    }
    if all_regions.iter().enumerate().any(|(index, left)| {
        all_regions
            .iter()
            .skip(index + 1)
            .any(|right| source_rects_overlap(*left, *right))
    }) {
        return Err("UI atlas source regions overlap".to_string());
    }
    Ok(())
}

fn validate_schema_and_id(schema_version: u32, id: &str, kind: &str) -> Result<(), String> {
    if schema_version != 1 {
        return Err(format!(
            "UI {kind} {id} has unsupported schema_version {schema_version}"
        ));
    }
    if id.trim().is_empty() {
        return Err(format!("UI {kind} metadata id must not be empty"));
    }
    Ok(())
}

fn source_rect_fits(rect: SourceRectPx, source_size_px: [u32; 2]) -> bool {
    rect.width > 0
        && rect.height > 0
        && rect
            .x
            .checked_add(rect.width)
            .is_some_and(|x| x <= source_size_px[0])
        && rect
            .y
            .checked_add(rect.height)
            .is_some_and(|y| y <= source_size_px[1])
}

fn source_rects_overlap(left: SourceRectPx, right: SourceRectPx) -> bool {
    left.x < right.x.saturating_add(right.width)
        && right.x < left.x.saturating_add(left.width)
        && left.y < right.y.saturating_add(right.height)
        && right.y < left.y.saturating_add(left.height)
}

fn finite_positive(value: f32) -> bool {
    value.is_finite() && value > 0.0
}

fn finite_non_negative(value: f32) -> bool {
    value.is_finite() && value >= 0.0
}

fn validate_pixels_per_unit(pixels_per_unit: f32) -> Result<(), String> {
    if finite_positive(pixels_per_unit) {
        Ok(())
    } else {
        Err("UI window pixels-per-unit must be finite and positive".to_string())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum PointerInteraction {
    #[default]
    None,
    Drag {
        grab_offset_units: [f32; 2],
    },
    CloseArmed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CloseButtonVisual {
    Normal,
    Hover,
    Pressed,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ProofPanelWindow {
    mode: ProofPanelMode,
    size_units: [f32; 2],
    /// Applied once, relative to a perfectly centered window.
    initial_center_offset_units: [f32; 2],
    /// Relative to the gameplay viewport in logical UI units.
    top_left_units: Option<[f32; 2]>,
    interaction: PointerInteraction,
}

impl Default for ProofPanelWindow {
    fn default() -> Self {
        Self::with_size([282.0, 440.0])
    }
}

impl ProofPanelWindow {
    pub(crate) fn with_size(size_units: [f32; 2]) -> Self {
        Self::with_size_and_center_offset(size_units, [0.0, 0.0])
    }

    fn with_size_and_center_offset(
        size_units: [f32; 2],
        initial_center_offset_units: [f32; 2],
    ) -> Self {
        Self {
            mode: ProofPanelMode::Hidden,
            size_units,
            initial_center_offset_units,
            top_left_units: None,
            interaction: PointerInteraction::None,
        }
    }

    /// Applies one physical-key event. Returns true only when this proof owns it.
    pub(crate) fn apply_key(
        &mut self,
        physical_key: PhysicalKey,
        state: ElementState,
        repeat: bool,
    ) -> bool {
        if state != ElementState::Pressed || repeat {
            return false;
        }
        let PhysicalKey::Code(code) = physical_key else {
            return false;
        };
        self.mode = match code {
            KeyCode::KeyI if self.mode == ProofPanelMode::Normal => ProofPanelMode::Hidden,
            KeyCode::KeyI => ProofPanelMode::Normal,
            _ => return false,
        };
        self.interaction = PointerInteraction::None;
        true
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.mode == ProofPanelMode::Normal
    }

    pub(crate) fn open(&mut self) {
        self.mode = ProofPanelMode::Normal;
        self.interaction = PointerInteraction::None;
    }

    pub(crate) fn close(&mut self) {
        self.mode = ProofPanelMode::Hidden;
        self.interaction = PointerInteraction::None;
    }

    pub(crate) fn pointer_moved(
        &mut self,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let PointerInteraction::Drag { grab_offset_units } = self.interaction else {
            return false;
        };
        let Some(window_size_units) = self.mode.logical_size(self.size_units) else {
            self.interaction = PointerInteraction::None;
            return false;
        };
        if validate_pixels_per_unit(pixels_per_unit).is_err() {
            return false;
        }
        let viewport_size_units = [
            viewport.width as f32 / pixels_per_unit,
            viewport.height as f32 / pixels_per_unit,
        ];
        let cursor_units = [
            (cursor[0] - viewport.x as f32) / pixels_per_unit,
            (cursor[1] - viewport.y as f32) / pixels_per_unit,
        ];
        let next = clamp_top_left(
            [
                cursor_units[0] - grab_offset_units[0],
                cursor_units[1] - grab_offset_units[1],
            ],
            window_size_units,
            viewport_size_units,
        );
        let changed = self.top_left_units != Some(next);
        self.top_left_units = Some(next);
        changed
    }

    #[cfg(test)]
    pub(crate) fn apply_pointer_button(
        &mut self,
        assets: UiWindowAssets,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let chrome = assets
            .layout(self, viewport, pixels_per_unit)
            .ok()
            .flatten()
            .map(|layout| WindowChromeLayout {
                window: layout.window,
                header: layout.header,
                close_button: layout.close_button,
            });
        self.apply_chrome_pointer(chrome, state, cursor, pixels_per_unit)
    }

    pub(crate) fn placed_bounds(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<ScreenRect>, String> {
        place_proof_window(self, viewport, pixels_per_unit)
    }

    pub(crate) fn apply_chrome_pointer(
        &mut self,
        chrome: Option<WindowChromeLayout>,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        pixels_per_unit: f32,
    ) -> bool {
        let Some(layout) = chrome else {
            self.interaction = PointerInteraction::None;
            return false;
        };
        match state {
            ElementState::Pressed => {
                let Some(cursor) = cursor else {
                    return false;
                };
                if layout.close_button.contains(cursor) {
                    self.interaction = PointerInteraction::CloseArmed;
                    return true;
                }
                if layout.header.contains(cursor) {
                    self.interaction = PointerInteraction::Drag {
                        grab_offset_units: [
                            (cursor[0] - layout.window.min[0]) / pixels_per_unit,
                            (cursor[1] - layout.window.min[1]) / pixels_per_unit,
                        ],
                    };
                    return true;
                }
                self.interaction = PointerInteraction::None;
                layout.window.contains(cursor)
            }
            ElementState::Released => {
                let interaction = std::mem::take(&mut self.interaction);
                match interaction {
                    PointerInteraction::None => false,
                    PointerInteraction::Drag { .. } => true,
                    PointerInteraction::CloseArmed => {
                        if cursor.is_some_and(|cursor| layout.close_button.contains(cursor)) {
                            self.mode = ProofPanelMode::Hidden;
                        }
                        true
                    }
                }
            }
        }
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.interaction = PointerInteraction::None;
    }

    pub(crate) fn close_button_visual(
        self,
        cursor: Option<[f32; 2]>,
        close_button: ScreenRect,
    ) -> CloseButtonVisual {
        let hovered = cursor.is_some_and(|cursor| close_button.contains(cursor));
        if hovered && self.interaction == PointerInteraction::CloseArmed {
            CloseButtonVisual::Pressed
        } else if hovered {
            CloseButtonVisual::Hover
        } else {
            CloseButtonVisual::Normal
        }
    }
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct UiWindowFrame {
    pub(crate) textured_rects: Vec<UiTexturedRect>,
    pub(crate) title: TextBlock,
}

#[cfg_attr(not(test), allow(dead_code))]
pub(crate) struct UiMessageChrome {
    #[allow(dead_code)]
    pub(crate) frame: UiWindowFrame,
    pub(crate) window: ScreenRect,
    #[allow(dead_code)]
    pub(crate) close_button: ScreenRect,
}

pub(crate) struct WindowChromeLayout {
    pub(crate) window: ScreenRect,
    pub(crate) header: ScreenRect,
    pub(crate) close_button: ScreenRect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct UiWindowLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct ScreenRect {
    pub(crate) min: [f32; 2],
    pub(crate) max: [f32; 2],
}

impl ScreenRect {
    pub(crate) fn width(self) -> f32 {
        self.max[0] - self.min[0]
    }

    pub(crate) fn height(self) -> f32 {
        self.max[1] - self.min[1]
    }

    pub(crate) fn contains(self, point: [f32; 2]) -> bool {
        point[0] >= self.min[0]
            && point[0] <= self.max[0]
            && point[1] >= self.min[1]
            && point[1] <= self.max[1]
    }
}

/// Internal padding for V2 textual buttons. Logical units, scaled with the UI.
pub(crate) const BUTTON_TEXT_PAD_X: f32 = 5.0;
pub(crate) const BUTTON_TEXT_PAD_Y: f32 = 2.0;

pub(crate) fn button_content_bounds(bounds: ScreenRect, pixels_per_unit: f32) -> ScreenRect {
    let pad_x = BUTTON_TEXT_PAD_X * pixels_per_unit;
    let pad_y = BUTTON_TEXT_PAD_Y * pixels_per_unit;
    ScreenRect {
        min: [bounds.min[0] + pad_x, bounds.min[1] + pad_y],
        max: [
            (bounds.max[0] - pad_x).max(bounds.min[0] + pad_x),
            (bounds.max[1] - pad_y).max(bounds.min[1] + pad_y),
        ],
    }
}

pub(crate) fn button_label_text(
    label: &str,
    bounds: ScreenRect,
    font_units: f32,
    color: [f32; 4],
    pixels_per_unit: f32,
) -> TextBlock {
    let content = button_content_bounds(bounds, pixels_per_unit);
    let font_px = font_units * pixels_per_unit;
    TextBlock {
        content: TextContent(label.to_owned()),
        style: TextStyle::at_size(font_units, color, TextAlignment::Center),
        anchor: [
            (content.min[0] + content.max[0]) * 0.5,
            content.min[1] + ((content.height() - font_px) * 0.5).max(0.0),
        ],
        max_width: Some(content.width().max(1.0)),
        clip: None,
    }
}

fn clamp_top_left(position: [f32; 2], window_size: [f32; 2], viewport_size: [f32; 2]) -> [f32; 2] {
    let max = [
        (viewport_size[0] - window_size[0]).max(0.0),
        (viewport_size[1] - window_size[1]).max(0.0),
    ];
    [
        position[0].clamp(0.0, max[0]),
        position[1].clamp(0.0, max[1]),
    ]
}

fn place_proof_window(
    window: &mut ProofPanelWindow,
    viewport: PixelViewport,
    pixels_per_unit: f32,
) -> Result<Option<ScreenRect>, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let Some(window_size_units) = window.mode.logical_size(window.size_units) else {
        return Ok(None);
    };
    let viewport_size_units = [
        viewport.width as f32 / pixels_per_unit,
        viewport.height as f32 / pixels_per_unit,
    ];
    let centered = [
        ((viewport_size_units[0] - window_size_units[0]) * 0.5).max(0.0),
        ((viewport_size_units[1] - window_size_units[1]) * 0.5).max(0.0),
    ];
    let initial = [
        centered[0] + window.initial_center_offset_units[0],
        centered[1] + window.initial_center_offset_units[1],
    ];
    let top_left_units = window.top_left_units.get_or_insert(initial);
    *top_left_units = clamp_top_left(*top_left_units, window_size_units, viewport_size_units);
    let window_min = [
        viewport.x as f32 + top_left_units[0] * pixels_per_unit,
        viewport.y as f32 + top_left_units[1] * pixels_per_unit,
    ];
    Ok(Some(ScreenRect {
        min: window_min,
        max: [
            window_min[0] + window_size_units[0] * pixels_per_unit,
            window_min[1] + window_size_units[1] * pixels_per_unit,
        ],
    }))
}

/// Standalone nine-slice for a full V2 texture.
///
/// `size_units` is the destination in logical UI units. Borders are the source
/// slice insets scaled once by `pixels_per_unit`, the same scale as the
/// destination. Borders shrink only when the destination cannot hold them.
///
/// Pieces are [`UiTexturedQuad`]s. [`UiTexturedRect`] repeats its source when
/// the destination is larger than that source, which nine-slice stretch must not do.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn compose_standalone_nine_slice(
    origin_px: [f32; 2],
    size_units: [f32; 2],
    pixels_per_unit: f32,
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    slice_ltrb: [u32; 4],
) -> Result<Vec<UiTexturedQuad>, String> {
    let [left, top, right, bottom] = slice_ltrb;
    compose_nine_slice_with_borders(
        origin_px,
        size_units,
        pixels_per_unit,
        texture,
        source_size_px,
        slice_ltrb,
        [left as f32, top as f32, right as f32, bottom as f32],
    )
}

/// Nine-slice whose destination border thickness is chosen by layout.
///
/// `slice_ltrb` stays in source pixels and only splits UVs. `border_units`
/// is the logical thickness of those edges after UI Scale.
pub(crate) fn compose_nine_slice_with_borders(
    origin_px: [f32; 2],
    size_units: [f32; 2],
    pixels_per_unit: f32,
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    slice_ltrb: [u32; 4],
    border_units: [f32; 4],
) -> Result<Vec<UiTexturedQuad>, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    if !origin_px.into_iter().all(f32::is_finite) {
        return Err("UI nine-slice origin is invalid".to_string());
    }
    if !size_units.into_iter().all(finite_positive) {
        return Err("UI nine-slice destination is invalid".to_string());
    }
    let [left, top, right, bottom] = slice_ltrb;
    if left.saturating_add(right) >= source_size_px[0]
        || top.saturating_add(bottom) >= source_size_px[1]
        || source_size_px[0] == 0
        || source_size_px[1] == 0
    {
        return Err(format!(
            "UI nine-slice insets {slice_ltrb:?} do not fit {}x{}",
            source_size_px[0], source_size_px[1]
        ));
    }

    let destination_px = [
        size_units[0] * pixels_per_unit,
        size_units[1] * pixels_per_unit,
    ];
    let [
        border_left_units,
        border_top_units,
        border_right_units,
        border_bottom_units,
    ] = border_units;
    if !border_units.into_iter().all(finite_non_negative) {
        return Err("UI nine-slice destination border is invalid".to_string());
    }
    let (border_left, border_right) = fit_nine_slice_axis(
        border_left_units * pixels_per_unit,
        border_right_units * pixels_per_unit,
        destination_px[0],
    )?;
    let (border_top, border_bottom) = fit_nine_slice_axis(
        border_top_units * pixels_per_unit,
        border_bottom_units * pixels_per_unit,
        destination_px[1],
    )?;
    let mut regions = assemble_nine_slice(
        ScreenRect {
            min: origin_px,
            max: [
                origin_px[0] + destination_px[0],
                origin_px[1] + destination_px[1],
            ],
        },
        texture,
        source_size_px,
        SourceInsets {
            left,
            right,
            top,
            bottom,
        },
        DestinationBorders {
            left: border_left,
            right: border_right,
            top: border_top,
            bottom: border_bottom,
        },
        [1.0, 1.0, 1.0, 1.0],
    )?;
    regions.retain(|rect| {
        rect.min
            .iter()
            .chain(rect.max.iter())
            .all(|value| value.is_finite())
            && rect.max[0] > rect.min[0]
            && rect.max[1] > rect.min[1]
            && rect.uv_max[0] > rect.uv_min[0]
            && rect.uv_max[1] > rect.uv_min[1]
    });
    Ok(regions.into_iter().map(stretch_nine_slice_piece).collect())
}

/// Horizontal 3-slice for a textual V2 button.
///
/// Left and right caps stay at the manifest inset scaled by UI scale. Only the
/// center changes width. The full source height maps uniformly into `bounds`,
/// so callers should size that height to the authored button height.
pub(crate) fn compose_v2_text_button(
    bounds: ScreenRect,
    asset: &UiV2NineSlice,
    pixels_per_unit: f32,
) -> Result<Vec<UiTexturedQuad>, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let [left, top, right, bottom] = asset.slice_ltrb;
    if top != 0 || bottom != 0 || left == 0 || right == 0 {
        return Err(format!(
            "V2 text button slice {:?} is not a horizontal 3-slice",
            asset.slice_ltrb
        ));
    }
    if left.saturating_add(right) >= asset.size_px[0] || asset.size_px[1] == 0 {
        return Err("V2 text button slice does not fit the artwork".to_string());
    }
    let (cap_left, cap_right) = fit_nine_slice_axis(
        left as f32 * pixels_per_unit,
        right as f32 * pixels_per_unit,
        bounds.width(),
    )?;
    let source_width = asset.size_px[0] as f32;
    let u = [
        0.0,
        left as f32 / source_width,
        (asset.size_px[0] - right) as f32 / source_width,
        1.0,
    ];
    let x = [
        bounds.min[0],
        bounds.min[0] + cap_left,
        bounds.max[0] - cap_right,
        bounds.max[0],
    ];
    let mut quads = Vec::with_capacity(3);
    for column in 0..3 {
        if x[column + 1] <= x[column] {
            continue;
        }
        quads.push(compose_uv_quad(
            ScreenRect {
                min: [x[column], bounds.min[1]],
                max: [x[column + 1], bounds.max[1]],
            },
            asset.texture,
            [u[column], 0.0],
            [u[column + 1], 1.0],
        )?);
    }
    if quads.len() != 3 {
        return Err("V2 text button slice produced no center".to_string());
    }
    Ok(quads)
}

/// Map one full source image across one destination. Quad submission does not tile.
pub(crate) fn compose_stretched_quad(
    bounds: ScreenRect,
    texture: SpriteTextureId,
) -> Result<UiTexturedQuad, String> {
    compose_uv_quad(bounds, texture, [0.0, 0.0], [1.0, 1.0])
}

/// Map one source UV rectangle once across one destination. Does not tile.
pub(crate) fn compose_uv_quad(
    bounds: ScreenRect,
    texture: SpriteTextureId,
    uv_min: [f32; 2],
    uv_max: [f32; 2],
) -> Result<UiTexturedQuad, String> {
    if !bounds
        .min
        .into_iter()
        .chain(bounds.max)
        .chain(uv_min)
        .chain(uv_max)
        .all(f32::is_finite)
        || bounds.width() <= 0.0
        || bounds.height() <= 0.0
        || uv_max[0] <= uv_min[0]
        || uv_max[1] <= uv_min[1]
    {
        return Err("UI image destination is invalid".to_string());
    }
    Ok(UiTexturedQuad {
        corners: [
            bounds.min,
            [bounds.max[0], bounds.min[1]],
            bounds.max,
            [bounds.min[0], bounds.max[1]],
        ],
        uvs: [
            uv_min,
            [uv_max[0], uv_min[1]],
            uv_max,
            [uv_min[0], uv_max[1]],
        ],
        texture,
        tint: [1.0, 1.0, 1.0, 1.0],
    })
}

fn push_inventory_nine_slice(
    quads: &mut Vec<UiTexturedQuad>,
    bounds: ScreenRect,
    asset: &UiV2NineSlice,
    border_units: [f32; 4],
    pixels_per_unit: f32,
) -> Result<(), String> {
    quads.extend(compose_nine_slice_with_borders(
        bounds.min,
        [
            bounds.width() / pixels_per_unit,
            bounds.height() / pixels_per_unit,
        ],
        pixels_per_unit,
        asset.texture,
        asset.size_px,
        asset.slice_ltrb,
        border_units,
    )?);
    Ok(())
}

/// Map one source UV rectangle across the whole destination. Quad submission
/// leaves `rect_size` at zero, so the UI texture shader samples `uv` directly.
fn stretch_nine_slice_piece(rect: UiTexturedRect) -> UiTexturedQuad {
    UiTexturedQuad {
        corners: [
            rect.min,
            [rect.max[0], rect.min[1]],
            rect.max,
            [rect.min[0], rect.max[1]],
        ],
        uvs: [
            rect.uv_min,
            [rect.uv_max[0], rect.uv_min[1]],
            rect.uv_max,
            [rect.uv_min[0], rect.uv_max[1]],
        ],
        texture: rect.texture,
        tint: rect.tint,
    }
}

fn fit_nine_slice_axis(start: f32, end: f32, span: f32) -> Result<(f32, f32), String> {
    if !start.is_finite() || !end.is_finite() || start < 0.0 || end < 0.0 || !span.is_finite() {
        return Err("UI nine-slice destination is invalid".to_string());
    }
    if span <= 0.0 {
        return Err("UI nine-slice destination is invalid".to_string());
    }
    let sum = start + end;
    if sum < span {
        return Ok((start, end));
    }
    let center = (span * 0.01).clamp(f32::EPSILON, span * 0.5);
    let scale = (span - center) / sum;
    let fitted_start = start * scale;
    let fitted_end = end * scale;
    if fitted_start + fitted_end >= span {
        let scale = span * (1.0 - f32::EPSILON) / sum;
        return Ok((start * scale, end * scale));
    }
    Ok((fitted_start, fitted_end))
}

fn assemble_nine_slice(
    destination: ScreenRect,
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    source: SourceInsets,
    borders: DestinationBorders,
    tint: [f32; 4],
) -> Result<Vec<UiTexturedRect>, String> {
    assemble_nine_slice_region(
        destination,
        texture,
        source_size_px,
        SourceRectPx {
            x: 0,
            y: 0,
            width: source_size_px[0],
            height: source_size_px[1],
        },
        source,
        borders,
        tint,
    )
}

fn assemble_nine_slice_region(
    destination: ScreenRect,
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    source_rect: SourceRectPx,
    source: SourceInsets,
    borders: DestinationBorders,
    tint: [f32; 4],
) -> Result<Vec<UiTexturedRect>, String> {
    if !destination
        .min
        .into_iter()
        .chain(destination.max)
        .all(f32::is_finite)
        || destination.width() <= borders.left + borders.right
        || destination.height() <= borders.top + borders.bottom
        || !source_rect_fits(source_rect, source_size_px)
        || source.left + source.right >= source_rect.width
        || source.top + source.bottom >= source_rect.height
    {
        return Err(
            "UI panel target is invalid or smaller than its destination borders".to_string(),
        );
    }

    let source_x = [
        source_rect.x as f32,
        (source_rect.x + source.left) as f32,
        (source_rect.x + source_rect.width - source.right) as f32,
        (source_rect.x + source_rect.width) as f32,
    ];
    let source_y = [
        source_rect.y as f32,
        (source_rect.y + source.top) as f32,
        (source_rect.y + source_rect.height - source.bottom) as f32,
        (source_rect.y + source_rect.height) as f32,
    ];
    let destination_x = [
        destination.min[0],
        destination.min[0] + borders.left,
        destination.max[0] - borders.right,
        destination.max[0],
    ];
    let destination_y = [
        destination.min[1],
        destination.min[1] + borders.top,
        destination.max[1] - borders.bottom,
        destination.max[1],
    ];
    let mut regions = Vec::with_capacity(9);
    for row in 0..3 {
        for column in 0..3 {
            let source_piece = SourceRectPx {
                x: source_x[column] as u32,
                y: source_y[row] as u32,
                width: (source_x[column + 1] - source_x[column]) as u32,
                height: (source_y[row + 1] - source_y[row]) as u32,
            };
            let (uv_min, uv_max) = source_piece.uv_bounds(source_size_px);
            regions.push(UiTexturedRect {
                min: [destination_x[column], destination_y[row]],
                max: [destination_x[column + 1], destination_y[row + 1]],
                texture,
                uv_min,
                uv_max,
                tint,
            });
        }
    }
    Ok(regions)
}

#[allow(dead_code)]
fn assemble_horizontal_three_slice(
    destination: ScreenRect,
    texture: SpriteTextureId,
    source_size_px: [u32; 2],
    source: HorizontalInsetsPx,
    caps: HorizontalCapsUnits,
    tint: [f32; 4],
) -> Result<Vec<UiTexturedRect>, String> {
    assemble_horizontal_three_slice_region(
        destination,
        texture,
        source_size_px,
        SourceRectPx {
            x: 0,
            y: 0,
            width: source_size_px[0],
            height: source_size_px[1],
        },
        source,
        caps,
        tint,
    )
}

fn assemble_horizontal_three_slice_region(
    destination: ScreenRect,
    texture: SpriteTextureId,
    texture_size_px: [u32; 2],
    source_rect: SourceRectPx,
    source: HorizontalInsetsPx,
    caps: HorizontalCapsUnits,
    tint: [f32; 4],
) -> Result<Vec<UiTexturedRect>, String> {
    if !destination
        .min
        .into_iter()
        .chain(destination.max)
        .all(f32::is_finite)
        || destination.width() <= caps.left + caps.right
        || destination.height() <= 0.0
        || !source_rect_fits(source_rect, texture_size_px)
        || source.left.saturating_add(source.right) >= source_rect.width
    {
        return Err("UI horizontal 3-slice target or source geometry is invalid".to_string());
    }
    let source_x = [
        source_rect.x as f32,
        (source_rect.x + source.left) as f32,
        (source_rect.x + source_rect.width - source.right) as f32,
        (source_rect.x + source_rect.width) as f32,
    ];
    let destination_x = [
        destination.min[0],
        destination.min[0] + caps.left,
        destination.max[0] - caps.right,
        destination.max[0],
    ];
    let draw_height = destination.height().min(source_rect.height as f32);
    let draw_max_y = destination.min[1] + draw_height;
    let source_y = [
        source_rect.y as f32,
        (source_rect.y + source_rect.height) as f32,
    ];
    let mut regions = Vec::with_capacity(3);
    for column in 0..3 {
        let source_piece = SourceRectPx {
            x: source_x[column] as u32,
            y: source_y[0] as u32,
            width: (source_x[column + 1] - source_x[column]) as u32,
            height: (source_y[1] - source_y[0]) as u32,
        };
        let (uv_min, uv_max) = source_piece.uv_bounds(texture_size_px);
        regions.push(UiTexturedRect {
            min: [destination_x[column], destination.min[1]],
            max: [destination_x[column + 1], draw_max_y],
            texture,
            uv_min,
            uv_max,
            tint,
        });
    }
    Ok(regions)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn button_label_padding_stays_inside_at_each_ui_scale() {
        let bounds = ScreenRect {
            min: [10.0, 20.0],
            max: [122.0, 42.0],
        };
        for scale in [0.9_f32, 1.0, 1.25] {
            let scaled = ScreenRect {
                min: [bounds.min[0] * scale, bounds.min[1] * scale],
                max: [bounds.max[0] * scale, bounds.max[1] * scale],
            };
            let content = button_content_bounds(scaled, scale);
            assert!(content.width() < scaled.width() - 1.0);
            assert!((content.min[0] - scaled.min[0] - BUTTON_TEXT_PAD_X * scale).abs() < 0.01);
            assert!((scaled.max[0] - content.max[0] - BUTTON_TEXT_PAD_X * scale).abs() < 0.01);
            assert!((content.min[1] - scaled.min[1] - BUTTON_TEXT_PAD_Y * scale).abs() < 0.01);
            assert!((scaled.max[1] - content.max[1] - BUTTON_TEXT_PAD_Y * scale).abs() < 0.01);
            let label = button_label_text("OK", scaled, 11.0, [0.0, 0.0, 0.0, 1.0], scale);
            let max_width = label.max_width.expect("label width");
            assert!(max_width < scaled.width());
            assert!((max_width - content.width()).abs() < 0.01);
            let font_px = 11.0 * scale;
            assert!(label.anchor[1] >= content.min[1] - 0.01);
            assert!(label.anchor[1] + font_px <= content.max[1] + 0.01);
        }
    }

    fn inventory_registry() -> ContentRegistry {
        purgatory_content::load_registry(
            &purgatory_content::default_content_root(),
            purgatory_content::LoadMode::Shared,
        )
        .unwrap()
    }

    fn placeholder_item_icons(registry: &ContentRegistry) -> UiItemIconAssets {
        UiItemIconAssets::load_placeholder(&mut AssetRuntime::new(), registry).unwrap()
    }

    fn embedded_assets() -> UiWindowAssets {
        UiWindowAssets::load_embedded(&mut AssetRuntime::new()).unwrap()
    }

    fn embedded_button_assets() -> UiButtonAssets {
        UiButtonAssets::load_embedded(&mut AssetRuntime::new()).unwrap()
    }

    fn embedded_tab_assets() -> UiTabAssets {
        UiTabAssets::load_embedded(&mut AssetRuntime::new()).unwrap()
    }

    fn synthetic_inventory_assets() -> InventoryV2Assets {
        let metrics = fixture_inventory_metrics();
        let image = |id: u32, size: [u32; 2]| UiV2Image {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
        };
        let slice = |id: u32, size: [u32; 2], slice_ltrb: [u32; 4]| UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
            slice_ltrb,
        };
        InventoryV2Assets {
            metrics,
            panel: slice(11, [288, 192], [14, 14, 14, 18]),
            tabbed_body: slice(15, [288, 192], [8, 8, 8, 8]),
            tabbed_rail: image(16, [64, 8]),
            header: slice(14, [270, 40], [8, 8, 8, 8]),
            footer: slice(12, [288, 40], [10, 10, 10, 10]),
            tooltip: slice(13, [224, 112], [14, 14, 14, 18]),
            close: [
                image(21, [36, 36]),
                image(22, [36, 36]),
                image(23, [36, 36]),
            ],
            tabs: [
                image(31, [120, 48]),
                image(32, [120, 48]),
                image(33, [120, 48]),
                image(34, [120, 48]),
            ],
            slots: [
                image(41, [72, 72]),
                image(42, [72, 72]),
                image(43, [72, 72]),
            ],
            bag: image(51, [48, 48]),
            coin: image(52, [48, 48]),
            menu: [
                image(61, [36, 36]),
                image(62, [36, 36]),
                image(63, [36, 36]),
            ],
        }
    }

    fn synthetic_equipment_assets() -> EquipmentV2Assets {
        let image = |id: u32, size: [u32; 2]| UiV2Image {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
        };
        let slice = |id: u32, size: [u32; 2], slice_ltrb: [u32; 4]| UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
            slice_ltrb,
        };
        EquipmentV2Assets {
            panel: slice(71, [288, 192], [14, 14, 14, 18]),
            header: slice(72, [270, 40], [8, 8, 8, 8]),
            close: [
                image(73, [36, 36]),
                image(74, [36, 36]),
                image(75, [36, 36]),
            ],
            slots: [image(76, [72, 72]), image(77, [72, 72])],
            helmet: image(78, [48, 48]),
        }
    }

    fn equipment_frame_input<'a>(
        assets: &'a EquipmentV2Assets,
        icons: &'a UiItemIconAssets,
        equipment: Option<ReplicatedEquipment>,
        cursor: Option<[f32; 2]>,
        pixels_per_unit: f32,
    ) -> EquipmentWindowFrameInput<'a> {
        EquipmentWindowFrameInput {
            assets,
            item_icon_assets: icons,
            equipment,
            viewport: viewport(),
            pixels_per_unit,
            cursor,
        }
    }

    fn inventory_frame_input<'a>(
        assets: &'a InventoryV2Assets,
        icons: &'a UiItemIconAssets,
        registry: &'a ContentRegistry,
        entries: &'a [InventoryEntry],
        cursor: Option<[f32; 2]>,
    ) -> InventoryWindowFrameInput<'a> {
        InventoryWindowFrameInput {
            assets,
            item_icon_assets: icons,
            entries,
            registry,
            viewport: viewport(),
            pixels_per_unit: 1.0,
            cursor,
            outcome_label: None,
        }
    }

    fn viewport() -> PixelViewport {
        PixelViewport {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        }
    }

    fn normal_window() -> ProofPanelWindow {
        let mut window = ProofPanelWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        window
    }

    #[test]
    fn embedded_metadata_parses_and_validates_against_decoded_textures() {
        let mut runtime = AssetRuntime::new();
        let assets = UiWindowAssets::load_embedded(&mut runtime).unwrap();
        assert_eq!(assets.panel().source_size_px, [192, 192]);
        assert_eq!(
            assets.panel().source_rect,
            SourceRectPx {
                x: 1,
                y: 0,
                width: 60,
                height: 60
            }
        );
        assert_eq!(assets.close_button.source_size_px, [192, 192]);
        assert_eq!(assets.panel().slice_px.left, 9);
        assert_eq!(assets.panel().slice_px.top, 24);
        assert_eq!(
            assets.panel().border_units,
            DestinationBorders {
                left: 9.0,
                right: 9.0,
                top: 24.0,
                bottom: 9.0,
            }
        );
        for style in PanelStyle::ALL {
            let panel = assets.with_panel_style(style).panel();
            let rect = panel.source_rect;
            assert!(rect.width >= 58);
            assert!(rect.width <= 60);
            assert!(rect.y <= 1);
            assert!(rect.height >= 58);
            assert!(rect.height <= 60);
        }
        assert_eq!(runtime.resource_count(), 1);
        assert_eq!(
            runtime
                .resource(assets.close_button.texture)
                .unwrap()
                .image
                .get_pixel(0, 0)
                .0[3],
            0
        );
    }

    #[test]
    fn panel_variants_share_metadata_geometry_and_texture() {
        let assets = embedded_assets();
        let base = assets.panel();
        let textures: Vec<_> = PanelStyle::ALL
            .into_iter()
            .map(|style| {
                let panel = assets.with_panel_style(style).panel();
                assert_eq!(panel.source_size_px, base.source_size_px);
                assert_eq!(panel.source_rect, base.source_rect);
                assert_eq!(panel.slice_px, base.slice_px);
                assert_eq!(panel.border_units, base.border_units);
                assert!(panel.source_rect.width >= 58);
                assert!(panel.source_rect.height >= 58);
                panel.texture
            })
            .collect();
        assert_eq!(textures.len(), 6);
        assert_eq!(
            textures
                .windows(2)
                .filter(|pair| pair[0] != pair[1])
                .count(),
            0
        );
        assert_eq!(base.tint, [1.0; 4]);
        assert!(
            PanelStyle::ALL
                .into_iter()
                .map(PanelStyle::tint)
                .any(|tint| tint != [1.0; 4])
        );
    }

    #[test]
    fn button_states_use_explicit_sheet_regions_and_preserve_three_slice_caps() {
        let button = embedded_button_assets();
        assert_eq!(button.source_size_px, [192, 192]);
        assert_eq!(button.variants[0].normal.y, 69);
        assert_eq!(button.variants[0].hover.y, 87);
        assert_eq!(button.variants[0].hover.height, 18);
        assert_eq!(button.variants[0].pressed.y, 105);
        assert_eq!(button.height_units, 18.0);
        for state in [
            UiButtonState::Normal,
            UiButtonState::Hover,
            UiButtonState::Pressed,
        ] {
            let regions = button
                .frame(
                    ScreenRect {
                        min: [10.0, 20.0],
                        max: [210.0, 52.0],
                    },
                    state,
                    1.0,
                )
                .unwrap();
            assert_eq!(regions.len(), 3);
            assert_eq!(regions[0].size(), [8.0, 18.0]);
            assert_eq!(regions[2].size(), [8.0, 18.0]);
            assert_eq!(regions[1].size(), [184.0, 18.0]);
        }
    }

    #[test]
    fn settings_actions_map_to_existing_display_types() {
        let settings = DisplaySettings::default_dev();
        let session = SettingsSessionState {
            current_channel: 0,
            pending_channel: None,
            max_channel: 1,
        };
        assert_eq!(
            settings_action(SettingsControl::Fullscreen, settings, session),
            Some(SettingsAction::SetWindowMode(
                WindowMode::BorderlessFullscreen
            ))
        );
        assert_eq!(
            settings_action(SettingsControl::RenderQuality, settings, session),
            Some(SettingsAction::SetRenderScale(
                RenderScale::PERFORMANCE_FALLBACK
            ))
        );
        assert_eq!(
            settings_action(SettingsControl::Resolution, settings, session),
            Some(SettingsAction::SetResolution(RESOLUTION_PRESETS[1]))
        );
        assert_eq!(render_quality_label(RenderScale::DEFAULT), "High");
        assert_eq!(
            render_quality_label(RenderScale::PERFORMANCE_FALLBACK),
            "Performance"
        );
        assert_eq!(
            settings_action(SettingsControl::UiScale, settings, session),
            Some(SettingsAction::SetUiScale(UiScale::P110))
        );
        assert_eq!(
            settings_action(SettingsControl::ChangeChannel, settings, session),
            Some(SettingsAction::ChangeChannel(1))
        );
        #[cfg(feature = "dev-diagnostics")]
        assert_eq!(
            settings_action(SettingsControl::ReturnToLogin, settings, session),
            Some(SettingsAction::ReturnToLogin)
        );
        assert_eq!(
            settings_action(SettingsControl::ExitGame, settings, session),
            Some(SettingsAction::ExitGame)
        );

        let mut fullscreen = settings;
        fullscreen.window_mode = WindowMode::BorderlessFullscreen;
        assert!(!settings_control_enabled(
            SettingsControl::Resolution,
            fullscreen,
            session
        ));
        assert_eq!(
            settings_action(SettingsControl::Resolution, fullscreen, session),
            None
        );
    }

    fn synthetic_settings_assets() -> SettingsV2Assets {
        let image = |id: u32, size: [u32; 2]| UiV2Image {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
        };
        let slice = |id: u32, size: [u32; 2], slice_ltrb: [u32; 4]| UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
            slice_ltrb,
        };
        SettingsV2Assets {
            panel: slice(81, [288, 192], [14, 14, 14, 18]),
            header: slice(82, [270, 40], [8, 8, 8, 8]),
            close: [
                image(83, [36, 36]),
                image(84, [36, 36]),
                image(85, [36, 36]),
            ],
            buttons: [
                slice(86, [112, 44], [10, 0, 10, 0]),
                slice(87, [112, 44], [10, 0, 10, 0]),
                slice(88, [112, 44], [10, 0, 10, 0]),
                slice(89, [112, 44], [10, 0, 10, 0]),
            ],
            gear: image(90, [48, 48]),
        }
    }

    fn open_settings() -> SettingsWindow {
        let mut window = SettingsWindow::default();
        window.open();
        window
    }

    fn rect_center(bounds: ScreenRect) -> [f32; 2] {
        [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ]
    }

    fn assert_sliced_button(pieces: &[&UiTexturedQuad], bounds: ScreenRect, scale: f32) {
        assert_eq!(pieces.len(), 3);
        let cap = 10.0 * scale;
        assert!((pieces[0].corners[0][0] - bounds.min[0]).abs() < 0.05);
        assert!((pieces[0].corners[0][1] - bounds.min[1]).abs() < 0.05);
        assert!((pieces[0].corners[2][0] - (bounds.min[0] + cap)).abs() < 0.05);
        assert!((pieces[0].corners[2][1] - bounds.max[1]).abs() < 0.05);
        assert!((pieces[2].corners[2][0] - bounds.max[0]).abs() < 0.05);
        assert!((pieces[2].corners[0][0] - (bounds.max[0] - cap)).abs() < 0.05);
        assert!(pieces[1].corners[0][0] + 0.05 >= pieces[0].corners[2][0]);
        assert!(pieces[1].corners[2][0] <= pieces[2].corners[0][0] + 0.05);
        assert!(pieces[0].uvs[1][0] <= pieces[1].uvs[0][0] + 0.0001);
        assert!(pieces[1].uvs[1][0] <= pieces[2].uvs[0][0] + 0.0001);
        assert!((pieces[0].uvs[2][1] - 1.0).abs() < 0.001);
    }

    fn settings_button_quads<'a>(
        frame: &'a SettingsWindowFrame,
        assets: &SettingsV2Assets,
    ) -> Vec<&'a UiTexturedQuad> {
        frame
            .skin_quads
            .iter()
            .filter(|quad| {
                assets
                    .buttons
                    .iter()
                    .any(|button| button.texture == quad.texture)
            })
            .collect()
    }

    fn assert_settings_textures(frame: &SettingsWindowFrame, assets: &SettingsV2Assets) {
        let mut allowed = vec![
            assets.panel.texture,
            assets.header.texture,
            assets.gear.texture,
        ];
        allowed.extend(assets.close.iter().map(|image| image.texture));
        allowed.extend(assets.buttons.iter().map(|image| image.texture));
        assert!(
            frame.skin_quads.iter().all(|quad| {
                allowed.contains(&quad.texture) && quad.tint == [1.0, 1.0, 1.0, 1.0]
            })
        );
    }

    #[test]
    fn settings_window_uses_game_chrome_gear_title_and_close_button() {
        let assets = synthetic_settings_assets();
        let mut settings_window = open_settings();
        let frame = settings_window
            .frame(
                &assets,
                DisplaySettings::default_dev(),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(frame.texts.iter().any(|text| text.content.0 == "SETTINGS"));
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0 == "Render Quality")
        );
        assert!(frame.texts.iter().any(|text| text.content.0 == "Session"));
        #[cfg(feature = "dev-diagnostics")]
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0 == "Return to Login")
        );
        assert!(frame.texts.iter().any(|text| text.content.0 == "Exit Game"));
        let layout = settings_window.layout(viewport(), 1.0).unwrap().unwrap();
        assert!(frame.skin_quads.iter().any(|quad| {
            quad.texture == assets.gear.texture
                && quad.corners[0] == layout.gear.min
                && quad.corners[2] == layout.gear.max
        }));
        let close = frame.skin_quads.last().unwrap();
        assert_eq!(close.texture, assets.close[0].texture);
        assert_eq!(close.corners[0], layout.close_button.min);
        assert_eq!(close.corners[2], layout.close_button.max);

        let cursor = layout.close_button.min;
        assert!(settings_window.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
            DisplaySettings::default_dev(),
        ));
        assert!(settings_window.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
            DisplaySettings::default_dev(),
        ));
        assert!(!settings_window.is_visible());
    }

    #[test]
    fn settings_session_buttons_emit_player_actions() {
        let settings = DisplaySettings::default_dev();
        let mut settings_window = open_settings();
        let layout = settings_window.layout(viewport(), 1.0).unwrap().unwrap();

        #[cfg(feature = "dev-diagnostics")]
        let session_actions = [
            (
                SettingsControl::ReturnToLogin,
                SettingsAction::ReturnToLogin,
            ),
            (SettingsControl::ExitGame, SettingsAction::ExitGame),
        ];
        #[cfg(not(feature = "dev-diagnostics"))]
        let session_actions = [(SettingsControl::ExitGame, SettingsAction::ExitGame)];

        for (control, expected) in session_actions {
            let bounds = layout.control(control).unwrap();
            let cursor = rect_center(bounds);
            assert!(settings_window.apply_pointer_button(
                ElementState::Pressed,
                Some(cursor),
                viewport(),
                1.0,
                settings,
            ));
            assert!(settings_window.apply_pointer_button(
                ElementState::Released,
                Some(cursor),
                viewport(),
                1.0,
                settings,
            ));
            assert_eq!(settings_window.take_completed_action(), Some(expected));
        }
    }

    #[test]
    fn settings_launcher_requests_open_only_after_inside_click() {
        let mut launcher = SettingsLauncher::default();
        let bounds = settings_launcher_bounds(viewport(), 1.0).unwrap();
        let cursor = [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ];
        assert!(launcher.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert!(launcher.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert!(launcher.take_open_requested());
        assert!(!launcher.take_open_requested());
    }

    #[test]
    fn settings_v2_assets_resolve_by_logical_name() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        assert!(
            assets
                .buttons
                .iter()
                .all(|button| button.size_px == [112, 44])
        );
        assert_ne!(assets.buttons[0].texture, assets.buttons[1].texture);
        assert_ne!(assets.buttons[1].texture, assets.buttons[2].texture);
        assert_ne!(assets.buttons[2].texture, assets.buttons[3].texture);
        assert_eq!(assets.gear.size_px, [48, 48]);
        assert_eq!(assets.close[0].size_px, assets.close[1].size_px);
        assert_eq!(assets.close[1].size_px, assets.close[2].size_px);
        assert_ne!(assets.close[0].texture, assets.close[2].texture);
        assert_ne!(assets.panel.texture, assets.header.texture);
        assert!(assets.panel.slice_ltrb.iter().all(|inset| *inset > 0));
        assert!(assets.header.slice_ltrb.iter().all(|inset| *inset > 0));
        let size = settings_window_size();
        assert!((300.0..=340.0).contains(&size[0]));
        // Height follows the 44 px button face, and the session section now has
        // one additional production channel row while still fitting a 720 px
        // viewport at 125%.
        assert!((400.0..=520.0).contains(&size[1]));
        assert_ne!(size, [360.0, 290.0]);
        assert_ne!(size, [360.0, 261.0]);
    }

    #[test]
    fn settings_layout_places_chrome_sections_and_controls() {
        let mut window = open_settings();
        let layout = window.layout(viewport(), 1.0).unwrap().unwrap();
        let size = settings_window_size();
        assert!((layout.window.width() - size[0]).abs() < 0.01);
        assert!((layout.window.height() - size[1]).abs() < 0.01);
        assert!(layout.header.min[0] > layout.window.min[0]);
        assert!(layout.header.max[0] < layout.window.max[0]);
        assert!(layout.close_button.min[0] >= layout.header.min[0]);
        assert!(layout.close_button.max[0] <= layout.header.max[0]);
        assert!(layout.close_button.max[1] <= layout.header.max[1]);
        assert!(layout.gear.max[0] < layout.close_button.min[0]);
        assert!(layout.gear.max[1] <= layout.header.max[1]);
        assert_eq!(layout.controls.len(), SETTINGS_CONTROLS.len());
        for (_, bounds) in &layout.controls {
            assert!(bounds.min[0] > layout.window.min[0]);
            assert!(bounds.max[0] <= layout.window.max[0]);
            assert!(bounds.min[1] > layout.header.max[1]);
            assert!(bounds.max[1] < layout.window.max[1]);
            assert!((bounds.width() - SETTINGS_BUTTON_WIDTH_UNITS).abs() < 0.01);
            assert!((bounds.height() - SETTINGS_BUTTON_HEIGHT_UNITS).abs() < 0.01);
        }
        assert!(layout.display_heading.max[1] <= layout.graphics_heading.min[1]);
        assert!(layout.graphics_heading.max[1] <= layout.session_heading.min[1]);
        let frame = window
            .frame(
                &synthetic_settings_assets(),
                DisplaySettings::default_dev(),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        for label in ["Display", "Graphics", "Session"] {
            assert!(frame.texts.iter().any(|text| text.content.0 == label));
        }
        for control in SETTINGS_CONTROLS {
            let name = settings_control_name(*control);
            assert!(frame.texts.iter().any(|text| text.content.0 == name));
        }
        for (_, bounds) in &layout.controls {
            let label = frame
                .texts
                .iter()
                .find(|text| {
                    text.anchor[0] >= bounds.min[0]
                        && text.anchor[0] <= bounds.max[0]
                        && text.anchor[1] >= bounds.min[1]
                        && text.anchor[1] <= bounds.max[1]
                })
                .expect("settings value label");
            assert!(label.max_width.is_some_and(|width| width < bounds.width()));
            let content = button_content_bounds(*bounds, 1.0);
            assert!(label.anchor[1] >= content.min[1] - 0.01);
            assert!(label.anchor[1] + SETTINGS_VALUE_FONT_SIZE_UNITS <= content.max[1] + 0.01);
        }
    }

    #[test]
    fn settings_button_states_follow_pointer() {
        let assets = synthetic_settings_assets();
        let settings = DisplaySettings::default_dev();
        let mut window = open_settings();
        let fullscreen = window
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .control(SettingsControl::Fullscreen)
            .unwrap();
        let cursor = rect_center(fullscreen);
        let normal = window
            .frame(&assets, settings, viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            settings_button_quads(&normal, &assets)[0].texture,
            assets.buttons[0].texture
        );
        let hover = window
            .frame(&assets, settings, viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            settings_button_quads(&hover, &assets)[0].texture,
            assets.buttons[1].texture
        );
        assert!(window.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
            settings,
        ));
        let pressed = window
            .frame(&assets, settings, viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        let quad = settings_button_quads(&pressed, &assets)[0];
        assert_eq!(quad.texture, assets.buttons[2].texture);
        assert_eq!(quad.tint, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(quad.corners[0], fullscreen.min);
    }

    #[test]
    fn disabled_resolution_uses_authored_button_and_emits_no_action() {
        let assets = synthetic_settings_assets();
        let mut settings = DisplaySettings::default_dev();
        settings.window_mode = WindowMode::BorderlessFullscreen;
        let mut window = open_settings();
        let resolution = window
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .control(SettingsControl::Resolution)
            .unwrap();
        let cursor = rect_center(resolution);
        let frame = window
            .frame(&assets, settings, viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        let pieces = settings_button_quads(&frame, &assets);
        let resolution_pieces = &pieces[3..6];
        assert!(
            resolution_pieces
                .iter()
                .all(|quad| quad.texture == assets.buttons[3].texture)
        );
        assert_ne!(resolution_pieces[0].texture, assets.buttons[0].texture);
        assert_sliced_button(resolution_pieces, resolution, 1.0);
        assert!(window.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
            settings,
        ));
        window.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
            settings,
        );
        assert_eq!(window.take_completed_action(), None);
        assert!(window.is_visible());
    }

    #[test]
    fn settings_rendered_controls_match_layout_hits() {
        let assets = synthetic_settings_assets();
        let mut window = open_settings();
        let frame = window
            .frame(
                &assets,
                DisplaySettings::default_dev(),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let layout = window.layout(viewport(), 1.0).unwrap().unwrap();
        let buttons = settings_button_quads(&frame, &assets);
        assert_eq!(buttons.len(), layout.controls.len() * 3);
        for (pieces, (_, bounds)) in buttons.chunks(3).zip(&layout.controls) {
            assert_sliced_button(pieces, *bounds, 1.0);
        }
        let close = frame.skin_quads.last().unwrap();
        assert_eq!(close.corners[0], layout.close_button.min);
        assert_eq!(close.corners[2], layout.close_button.max);
        assert_settings_textures(&frame, &assets);
    }

    #[test]
    fn settings_launcher_uses_v2_button_states_and_matching_hit() {
        let assets = synthetic_settings_assets();
        let mut launcher = SettingsLauncher::default();
        let bounds = settings_launcher_bounds(viewport(), 1.0).unwrap();
        let cursor = rect_center(bounds);
        let normal = launcher.frame(&assets, viewport(), 1.0, None).unwrap();
        assert_eq!(normal.skin_quads[0].texture, assets.buttons[0].texture);
        assert_eq!(normal.skin_quads[3].texture, assets.gear.texture);
        assert_sliced_button(
            &normal.skin_quads[..3].iter().collect::<Vec<_>>(),
            bounds,
            1.0,
        );
        let hover = launcher
            .frame(&assets, viewport(), 1.0, Some(cursor))
            .unwrap();
        assert_eq!(hover.skin_quads[0].texture, assets.buttons[1].texture);
        assert!(launcher.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
        ));
        let pressed = launcher
            .frame(&assets, viewport(), 1.0, Some(cursor))
            .unwrap();
        assert_eq!(pressed.skin_quads[0].texture, assets.buttons[2].texture);
        assert_sliced_button(
            &pressed.skin_quads[..3].iter().collect::<Vec<_>>(),
            bounds,
            1.0,
        );
        assert!(pressed.skin_quads[3].corners[0][0] >= bounds.min[0]);
        assert!(pressed.skin_quads[3].corners[2][0] <= bounds.max[0]);
        assert!(pressed.skin_quads[3].corners[2][1] <= bounds.max[1]);
    }

    #[test]
    fn settings_layout_and_hits_scale_together() {
        let assets = synthetic_settings_assets();
        for scale in [0.9, 1.0, 1.25] {
            let mut window = open_settings();
            let frame = window
                .frame(
                    &assets,
                    DisplaySettings::default_dev(),
                    viewport(),
                    scale,
                    None,
                )
                .unwrap()
                .unwrap();
            let layout = window.layout(viewport(), scale).unwrap().unwrap();
            let size = settings_window_size();
            assert!((layout.window.width() / scale - size[0]).abs() < 0.01);
            assert!((layout.window.height() / scale - size[1]).abs() < 0.01);
            assert!((layout.header.height() / scale - INVENTORY_HEADER_HEIGHT_UNITS).abs() < 0.01);
            assert!(
                (layout.close_button.width() / scale - INVENTORY_CLOSE_SIZE_UNITS).abs() < 0.01
            );
            assert!(layout.close_button.min[0] >= layout.header.min[0]);
            assert!(layout.close_button.max[0] <= layout.header.max[0]);
            assert!(layout.close_button.max[1] <= layout.header.max[1]);
            let buttons = settings_button_quads(&frame, &assets);
            assert_eq!(buttons.len(), layout.controls.len() * 3);
            for (pieces, (_, bounds)) in buttons.chunks(3).zip(&layout.controls) {
                assert!((bounds.width() / scale - SETTINGS_BUTTON_WIDTH_UNITS).abs() < 0.01);
                assert!((bounds.height() / scale - SETTINGS_BUTTON_HEIGHT_UNITS).abs() < 0.01);
                assert_sliced_button(pieces, *bounds, scale);
            }
            let close = frame.skin_quads.last().unwrap();
            assert_eq!(close.corners[0], layout.close_button.min);
            assert_eq!(close.corners[2], layout.close_button.max);
            let launcher_bounds = settings_launcher_bounds(viewport(), scale).unwrap();
            let launcher = SettingsLauncher::default()
                .frame(&assets, viewport(), scale, None)
                .unwrap();
            assert_sliced_button(
                &launcher.skin_quads[..3].iter().collect::<Vec<_>>(),
                launcher_bounds,
                scale,
            );
            assert!((launcher_bounds.width() / scale - SETTINGS_LAUNCHER_WIDTH_UNITS).abs() < 0.01);
            assert!((launcher_bounds.height() / scale - SETTINGS_BUTTON_HEIGHT_UNITS).abs() < 0.01);
            let launcher_text = launcher
                .texts
                .iter()
                .find(|text| text.content.0 == "SETTINGS")
                .expect("launcher label");
            let content = button_content_bounds(launcher_bounds, scale);
            assert!(
                launcher_text
                    .max_width
                    .is_some_and(|width| width < launcher_bounds.width())
            );
            assert!(launcher_text.anchor[1] >= content.min[1] - 0.01);
            assert!(
                launcher_text.anchor[1] + SETTINGS_LAUNCHER_FONT_SIZE_UNITS * scale
                    <= content.max[1] + 0.01
            );
            assert!(launcher_text.anchor[0] <= content.max[0] + 0.01);
        }
    }

    #[test]
    fn atlas_fixed_chrome_never_upscales_at_supported_ui_scales() {
        let assets = embedded_assets();
        let mut window = normal_window();
        for pixels_per_unit in [1.0, 1.5, 2.0, 3.0] {
            let frame = assets
                .proof_frame(&mut window, "Panel", viewport(), pixels_per_unit, None)
                .unwrap()
                .unwrap();
            let panel = assets.panel();
            for index in [0, 2, 6, 8] {
                let region = frame.textured_rects[index];
                assert!(
                    region.max[0] - region.min[0]
                        <= panel.slice_px.left.max(panel.slice_px.right) as f32
                );
                assert!(
                    region.max[1] - region.min[1]
                        <= panel.slice_px.top.max(panel.slice_px.bottom) as f32
                );
            }
            let close = frame.textured_rects[9];
            let close_source = assets.close_button.states.normal;
            assert!(close.max[0] - close.min[0] <= close_source.width as f32);
            assert!(close.max[1] - close.min[1] <= close_source.height as f32);
        }

        let button = embedded_button_assets();
        for pixels_per_unit in [1.0, 1.5, 2.0, 3.0] {
            let regions = button
                .frame(
                    ScreenRect {
                        min: [10.0, 20.0],
                        max: [410.0, 52.0],
                    },
                    UiButtonState::Normal,
                    pixels_per_unit,
                )
                .unwrap();
            assert!(regions[0].max[0] - regions[0].min[0] <= button.slice_px.left as f32);
            assert!(regions[2].max[0] - regions[2].min[0] <= button.slice_px.right as f32);
        }
    }

    #[test]
    fn atlas_source_partitions_are_disjoint() {
        let metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA).unwrap();
        let panels = [metadata.window, metadata.slot, metadata.message_window];
        assert!(
            panels
                .windows(2)
                .all(|pair| !source_rects_overlap(pair[0], pair[1]))
        );

        let button = embedded_button_assets();
        for states in [button.variants[0], button.variants[1]] {
            assert!(!source_rects_overlap(states.normal, states.hover));
            assert!(!source_rects_overlap(states.hover, states.pressed));
            assert!(!source_rects_overlap(states.normal, states.pressed));
        }
        let close = metadata.small_buttons.close;
        assert!(!source_rects_overlap(close.normal, close.hover));
        assert!(!source_rects_overlap(close.hover, close.pressed));
        assert!(!source_rects_overlap(close.normal, close.pressed));
    }

    #[test]
    fn inventory_equipment_and_message_windows_resolve_individual_sizes() {
        let assets = embedded_assets();
        let mut inventory = InventoryWindow::default();
        let mut equipment = EquipmentWindow::default();
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let inventory_layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let expected = inventory.metrics.window_size().unwrap();
        assert_eq!(
            [
                inventory_layout.window.width(),
                inventory_layout.window.height()
            ],
            expected
        );
        let equipment_layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        assert_eq!(
            [
                equipment_layout.window.width(),
                equipment_layout.window.height()
            ],
            equipment_window_size()
        );
        let message = assets
            .message_chrome("Message", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            [message.window.width(), message.window.height()],
            [400.0, 180.0]
        );
    }

    #[test]
    fn embedded_tab_metadata_parses_and_matches_two_state_sheet() {
        let mut runtime = AssetRuntime::new();
        let assets = UiTabAssets::load_embedded(&mut runtime).unwrap();
        assert_eq!(assets.source_size_px, [192, 192]);
        assert_eq!(assets.states.normal.x, 5);
        assert_eq!(assets.states.normal.width, 50);
        assert_eq!(assets.states.selected.x, 70);
        assert_eq!(assets.states.selected.width, 50);
        assert_eq!(assets.slice_px.left, 8);
        assert_eq!(assets.slice_px.right, 8);
        assert_eq!(assets.height_units, 18.0);
        assert_eq!(assets.font_size_units, 10.5);
        assert_eq!(assets.gap_units, 1.0);
        assert_eq!(runtime.resource_count(), 1);
        assert_eq!(
            runtime
                .resource(assets.texture)
                .unwrap()
                .image
                .get_pixel(0, 0)
                .0[3],
            0
        );
    }

    #[test]
    fn embedded_slot_metadata_parses_as_transparent_square() {
        let mut runtime = AssetRuntime::new();
        let assets = UiSlotAssets::load_embedded(&mut runtime).unwrap();
        let image = &runtime.resource(assets.texture).unwrap().image;
        assert_eq!(image.width(), image.height());
        assert!(image.width() > 0);
        assert_eq!(assets.size_units, [44.0, 44.0]);
        assert_eq!(assets.source_size_px, [image.width(), image.height()]);
        assert!(assets.source_rect.width > 0 && assets.source_rect.height > 0);
        assert_eq!(runtime.resource_count(), 1);
        assert_eq!(image.get_pixel(0, 0).0[3], 0);
        assert!(image.get_pixel(image.width() / 2, image.height() / 2).0[3] > 0);
    }

    #[test]
    fn tabs_component_accepts_arbitrary_text_labels() {
        let assets = embedded_tab_assets();
        let tabs = UiTabs::default();
        let frame = assets
            .frame(
                &tabs,
                &["First", "Second"],
                ScreenRect {
                    min: [10.0, 20.0],
                    max: [210.0, 44.0],
                },
                1.0,
                None,
            )
            .unwrap();
        assert_eq!(frame.textured_rects.len(), 6);
        assert_eq!(frame.texts.len(), 4);
        assert_eq!(frame.texts[0].content.0, "First");
        assert_eq!(frame.texts[1].content.0, "Second");
        assert_eq!(frame.texts[2].content.0, "First");
        assert_eq!(frame.texts[3].content.0, "Second");
        assert!(
            ((frame.texts[2].anchor[0] - frame.texts[0].anchor[0]) - 0.7).abs()
                < f32::EPSILON * 32.0
        );
        assert_eq!(
            frame.textured_rects[3].min[0] - frame.textured_rects[2].max[0],
            1.0
        );
        assert_eq!(frame.textured_rects[0].uv_min[0], 70.5 / 192.0);
        assert_eq!(frame.textured_rects[3].uv_min[0], 5.5 / 192.0);
    }

    #[test]
    fn inventory_window_composes_five_tabs_and_changes_selection_on_click_release() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        let frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                None,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            frame.skin_quads.len(),
            9 * 4 + 2 + INVENTORY_SLOT_COUNT + 5 + 4
        );
        assert!(frame.item_quads.is_empty());
        assert_eq!(frame.texts.len(), 8);
        assert_eq!(frame.texts[0].content.0, "Item Inventory");
        assert_eq!(frame.texts[1].content.0, "Equip");
        assert_eq!(frame.texts[2].content.0, "Cons.");
        assert_eq!(frame.texts[3].content.0, "Mats");
        assert_eq!(frame.texts[4].content.0, "Tools");
        assert_eq!(frame.texts[5].content.0, "Misc");
        assert_eq!(frame.texts[6].content.0, "Gold: 0");
        assert_eq!(frame.texts[7].content.0, "Silver: 0");
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let first_slot = frame
            .skin_quads
            .iter()
            .find(|quad| quad.corners[0] == layout.slots[0].min)
            .expect("first slot");
        assert_eq!(first_slot.texture, assets.slots[0].texture);
        assert_eq!(first_slot.uvs[0], [0.0, 0.0]);
        assert_eq!(first_slot.uvs[2], [1.0, 1.0]);
        assert!(
            (first_slot.corners[2][0] - first_slot.corners[0][0] - INVENTORY_SLOT_SIZE_UNITS).abs()
                < 0.01
        );
        let tab_quads: Vec<_> = frame
            .skin_quads
            .iter()
            .filter(|quad| assets.tabs.iter().any(|tab| tab.texture == quad.texture))
            .collect();
        assert_eq!(tab_quads.len(), 5);
        assert_eq!(tab_quads[4].texture, assets.tabs[0].texture);
        assert!(
            tab_quads[..4]
                .iter()
                .all(|quad| quad.texture == assets.tabs[1].texture)
        );

        let close = frame
            .skin_quads
            .iter()
            .find(|quad| quad.texture == assets.close[0].texture)
            .expect("close quad");
        assert_eq!(close.corners[0], layout.close_button.min);
        assert_eq!(close.corners[2], layout.close_button.max);
        let materials = layout.tabs[2];
        let cursor = [
            (materials.min[0] + materials.max[0]) * 0.5,
            (materials.min[1] + materials.max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.tabs.selected_index, 2);

        let outside = [layout.window.min[0] - 4.0, layout.window.min[1] - 4.0];
        assert!(!inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(outside),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.tabs.pressed_index, None);
        assert_eq!(inventory.tabs.selected_index, 2);
    }

    #[test]
    fn inventory_items_filter_by_tab_and_stack_quantity_overlays_the_first_slot() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let sword = purgatory_common::ITEM_PRACTICE_SWORD;
        let potion = purgatory_common::ITEM_SMALL_POTION;
        let entries = [
            InventoryEntry {
                slot: 9,
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(2),
                definition: potion,
                quantity: 12,
            },
            InventoryEntry {
                slot: 3,
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(1),
                definition: sword,
                quantity: 1,
            },
        ];
        let mut inventory = InventoryWindow::new(assets.metrics);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));

        let equip = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(equip.item_quads.len(), 1);
        assert_eq!(equip.texts.len(), 8);
        let first_slot = inventory.layout(viewport(), 1.0).unwrap().unwrap().slots[0];
        let sword_icon = &equip.item_quads[0];
        assert_eq!(sword_icon.texture, item_icons.resolve(sword).texture);
        assert_eq!(sword_icon.uvs[0], item_icons.resolve(sword).uv_min);
        assert_eq!(sword_icon.uvs[2], item_icons.resolve(sword).uv_max);
        assert_eq!(sword_icon.corners[0][0] - first_slot.min[0], 4.0);
        assert_eq!(first_slot.max[0] - sword_icon.corners[2][0], 4.0);

        inventory.tabs.selected_index = 1;
        let consumables = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            consumables.item_quads[0].texture,
            item_icons.resolve(potion).texture
        );
        assert_eq!(consumables.texts.len(), 9);
        assert_eq!(consumables.texts[8].content.0, "12");
        assert_eq!(consumables.texts[8].style.alignment, TextAlignment::Right);
    }

    #[test]
    fn inventory_item_hover_tooltip_and_click_selection_share_visible_slot_mapping() {
        let assets = synthetic_inventory_assets();
        let registry = ContentRegistry::new();
        let item_icons = placeholder_item_icons(&registry);
        let definition = ContentId::from_authored("item.unknown.client_mapping").unwrap();
        let item = ItemInstanceId::from_raw(41);
        let entries = [InventoryEntry {
            slot: 7,
            item_instance_id: item,
            definition,
            quantity: 1,
        }];
        let mut inventory = InventoryWindow::new(assets.metrics);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        inventory.tabs.selected_index = 4;
        inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        let first_hit = inventory.item_hit_regions[0].0;
        let cursor = [
            (first_hit.min[0] + first_hit.max[0]) * 0.5,
            (first_hit.min[1] + first_hit.max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.selected_item, None);
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.selected_item, Some(item));
        assert_eq!(inventory.take_completed_click(), Some(item));
        assert_eq!(inventory.take_completed_drag(), None);

        let frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let selected_slot = frame
            .skin_quads
            .iter()
            .find(|quad| quad.corners[0] == layout.slots[0].min)
            .expect("selected slot");
        assert_eq!(selected_slot.texture, assets.slots[2].texture);
        assert_eq!(frame.item_quads.len(), 1);
        assert_eq!(frame.tooltip_quads.len(), 9);
        assert_eq!(frame.tooltip_quads[0].texture, assets.tooltip.texture);
        assert!(
            frame
                .tooltip_texts
                .iter()
                .any(|text| text.content.0 == "Unknown item")
        );
        assert!(frame.tooltip_texts.iter().any(|text| {
            text.content.0.contains("misc")
                && text.content.0.contains("Qty 1")
                && text.content.0.contains("definition unavailable")
        }));
    }

    #[test]
    fn inventory_tooltip_content_uses_isolated_item_presentation_fixture() {
        let definition = purgatory_content::ItemDefinition {
            content_id: ContentId::from_raw(30_006),
            authored_id: "item.synthetic.tooltip".into(),
            domain: purgatory_content::ContentDomain::Shared,
            category: ItemCategory::Equipment,
            stack_limit: 9,
            drop_requires_confirmation: false,
        };
        let presentation = purgatory_content::ItemPresentation {
            content_id: definition.content_id,
            authored_id: definition.authored_id.clone(),
            icon: "item.synthetic.tooltip".into(),
            display_name: "Synthetic Blade".into(),
            description: "Synthetic tooltip description.".into(),
        };
        let entry = InventoryEntry {
            slot: 0,
            item_instance_id: ItemInstanceId::from_raw(99),
            definition: definition.content_id,
            quantity: 3,
        };

        let (title, detail, description) =
            inventory_tooltip_content(Some(&definition), Some(&presentation), &entry);
        assert_eq!(title, "Synthetic Blade");
        assert_eq!(detail, "equipment | Qty 3 | Stack 9");
        assert_eq!(description, "Synthetic tooltip description.");
    }

    #[test]
    fn unknown_inventory_definition_uses_placeholder_in_misc() {
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let unknown = ContentId::from_authored("item.unknown.client_mismatch").unwrap();
        let entries = [InventoryEntry {
            slot: 0,
            item_instance_id: purgatory_common::ItemInstanceId::from_raw(1),
            definition: unknown,
            quantity: 1,
        }];
        let slots = [ScreenRect {
            min: [10.0, 20.0],
            max: [54.0, 64.0],
        }];
        let frame = inventory_items_frame(
            &registry,
            &item_icons,
            &entries,
            ItemCategory::Misc,
            &slots,
            1.0,
            None,
        )
        .unwrap();
        assert_eq!(frame.quads.len(), 1);
        assert_eq!(frame.quads[0].texture, item_icons.fallback.texture);
        assert_eq!(frame.quads[0].uvs[0], item_icons.fallback.uv_min);
        assert_eq!(frame.quads[0].uvs[2], item_icons.fallback.uv_max);
        assert!(frame.texts.is_empty());
    }

    #[test]
    fn currency_display_formats_runtime_gold_and_silver_values() {
        let texts = UiCurrencyDisplay {
            gold: 12,
            silver: 34,
        }
        .frame(
            ScreenRect {
                min: [10.0, 20.0],
                max: [210.0, 42.0],
            },
            1.0,
        )
        .unwrap();

        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0].content.0, "Gold: 12");
        assert_eq!(texts[1].content.0, "Silver: 34");
        assert_eq!(texts[0].anchor[0], 60.0);
        assert_eq!(texts[1].anchor[0], 160.0);
    }

    #[test]
    fn inventory_window_owns_i_but_not_the_old_double_size_proof_key() {
        let mut inventory = InventoryWindow::default();
        assert!(!inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
    }

    #[test]
    fn inventory_and_equipment_hotkeys_and_close_buttons_are_independent() {
        let mut inventory = InventoryWindow::default();
        let mut equipment = EquipmentWindow::default();

        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Hidden);

        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(
            equipment
                .layout(viewport(), 1.0)
                .unwrap()
                .unwrap()
                .window
                .width(),
            equipment_window_size()[0]
        );

        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Normal);
        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Hidden);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));

        let inventory_close = inventory
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button
            .min;
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(inventory_close),
            viewport(),
            1.0,
        ));
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(inventory_close),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Normal);

        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        let equipment_close = equipment
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button
            .min;
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(equipment_close),
            viewport(),
            1.0,
        ));
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some(equipment_close),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Hidden);
    }

    #[test]
    fn equipment_same_slot_release_is_click_and_elsewhere_is_drag() {
        let mut equipment = EquipmentWindow {
            chrome: normal_window(),
            ..EquipmentWindow::default()
        };
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let bounds = ScreenRect {
            min: [layout.window.min[0] + 30.0, layout.window.min[1] + 60.0],
            max: [layout.window.min[0] + 70.0, layout.window.min[1] + 100.0],
        };
        equipment.slot_hit_regions = vec![bounds];
        equipment.occupied_slots[0] = Some(ContentId::from_token(1));
        let cursor = [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ];
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        equipment.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX - 1.0, cursor[1]],
            viewport(),
            1.0,
        );
        assert!(!equipment.is_dragging());
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert_eq!(equipment.take_completed_click(), Some(0));
        assert_eq!(equipment.take_completed_drag(), None);

        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert!(equipment.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX + 1.0, cursor[1]],
            viewport(),
            1.0
        ));
        assert!(equipment.is_dragging());
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some([bounds.max[0] + 20.0, bounds.max[1] + 20.0]),
            viewport(),
            1.0
        ));
        assert_eq!(equipment.take_completed_click(), None);
        assert_eq!(equipment.take_completed_drag(), Some(0));
        assert!(!equipment.is_dragging());
    }

    #[test]
    fn drag_preview_uses_the_source_content_icon_and_is_cursor_centered() {
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let definition =
            ContentId::from_authored("equipment.debug.practice_sword").expect("sword id");
        let cursor = [100.0, 80.0];
        let preview = drag_preview_icon(item_icons.resolve(definition), cursor, 1.0).unwrap();

        assert_eq!(preview.texture, item_icons.resolve(definition).texture);
        assert_eq!(
            [
                (preview.min[0] + preview.max[0]) * 0.5,
                (preview.min[1] + preview.max[1]) * 0.5
            ],
            cursor
        );
    }

    #[test]
    fn drag_resolution_accepts_only_matching_equipment_slots() {
        let item = ItemInstanceId::from_raw(7);
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Equipment(5),
                Some(5)
            ),
            DragResolution::Equip {
                item_instance_id: item,
                slot: 5
            }
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Equipment(4),
                Some(5)
            ),
            DragResolution::Noop
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Equipment(5),
                None
            ),
            DragResolution::Noop
        );
    }

    #[test]
    fn drag_resolution_handles_unequip_drop_and_no_ops_without_mutation() {
        let item = ItemInstanceId::from_raw(8);
        assert_eq!(
            resolve_drag(DragSource::Equipped(2), DragDestination::Inventory, None),
            DragResolution::Unequip { slot: 2 }
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Outside,
                Some(0)
            ),
            DragResolution::Drop {
                item_instance_id: item
            }
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Inventory,
                Some(0)
            ),
            DragResolution::Noop
        );
        assert_eq!(
            resolve_drag(DragSource::Equipped(1), DragDestination::Equipment(3), None),
            DragResolution::Noop
        );
    }

    #[test]
    fn invalid_slice_and_button_state_metadata_are_rejected() {
        let mut metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA).unwrap();
        metadata.window = SourceRectPx {
            x: 1500,
            y: 900,
            width: 100,
            height: 200,
        };
        assert!(validate_atlas_metadata(&metadata, [768, 283]).is_err());
        metadata = serde_json::from_str(ATLAS_METADATA).unwrap();
        metadata.small_buttons.close.normal.width = 500;
        metadata.small_buttons.close.normal.x = 1200;
        assert!(validate_atlas_metadata(&metadata, [768, 283]).is_err());
    }

    #[test]
    fn window_frame_composes_integrated_window_and_title() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let frame = assets
            .proof_frame(&mut window, "Inventory", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(frame.textured_rects.len(), 10);
        assert_eq!(frame.textured_rects[0].size(), [9.0, 24.0]);
        assert_eq!(frame.textured_rects[9].size(), [14.0, 12.0]);
        assert_eq!(
            frame.textured_rects[9].uv_min,
            [162.5 / 192.0, 105.5 / 192.0]
        );
        assert_eq!(
            frame.textured_rects[9].uv_max,
            [179.5 / 192.0, 122.5 / 192.0]
        );
        assert_eq!(frame.title.content.0, "Inventory");
    }

    #[test]
    fn normal_windows_start_staggered_around_viewport_center() {
        let mut inventory = InventoryWindow::default();
        inventory.chrome.mode = ProofPanelMode::Normal;
        let inventory_layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let mut equipment = EquipmentWindow::default();
        equipment.chrome.mode = ProofPanelMode::Normal;
        let equipment_layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let center = |rect: ScreenRect| {
            [
                (rect.min[0] + rect.max[0]) * 0.5,
                (rect.min[1] + rect.max[1]) * 0.5,
            ]
        };

        let size = inventory.metrics.window_size().unwrap();
        let centered = [
            ((1280.0 - size[0]) * 0.5).max(0.0),
            ((720.0 - size[1]) * 0.5).max(0.0),
        ];
        let expected_top_left = clamp_top_left(
            [
                centered[0] + INVENTORY_INITIAL_CENTER_OFFSET_UNITS[0],
                centered[1] + INVENTORY_INITIAL_CENTER_OFFSET_UNITS[1],
            ],
            size,
            [1280.0, 720.0],
        );
        assert_eq!(
            center(inventory_layout.window),
            [
                expected_top_left[0] + size[0] * 0.5,
                expected_top_left[1] + size[1] * 0.5,
            ]
        );
        let equipment_size = equipment_window_size();
        let equipment_centered = [
            ((1280.0 - equipment_size[0]) * 0.5).max(0.0),
            ((720.0 - equipment_size[1]) * 0.5).max(0.0),
        ];
        let equipment_top_left = clamp_top_left(
            [
                equipment_centered[0] + EQUIPMENT_INITIAL_CENTER_OFFSET_UNITS[0],
                equipment_centered[1] + EQUIPMENT_INITIAL_CENTER_OFFSET_UNITS[1],
            ],
            equipment_size,
            [1280.0, 720.0],
        );
        assert_eq!(
            center(equipment_layout.window),
            [
                equipment_top_left[0] + equipment_size[0] * 0.5,
                equipment_top_left[1] + equipment_size[1] * 0.5,
            ]
        );
        assert_ne!(inventory_layout.window.min, equipment_layout.window.min);
    }

    #[test]
    fn integrated_nine_slice_keeps_header_and_corners_fixed() {
        let assets = embedded_assets();
        let mut equipment = ProofPanelWindow::with_size([250.0, 300.0]);
        equipment.mode = ProofPanelMode::Normal;
        let equipment_frame = assets
            .proof_frame(&mut equipment, "Equipment", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        let mut dialog = ProofPanelWindow::with_size([400.0, 180.0]);
        dialog.mode = ProofPanelMode::Normal;
        let dialog_frame = assets
            .proof_frame(&mut dialog, "Dialog", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(equipment_frame.textured_rects[0].size(), [9.0, 24.0]);
        assert_eq!(dialog_frame.textured_rects[0].size(), [9.0, 24.0]);
        assert_eq!(equipment_frame.textured_rects[4].size(), [232.0, 267.0]);
        assert_eq!(dialog_frame.textured_rects[4].size(), [382.0, 147.0]);
        assert_eq!(equipment_frame.textured_rects[8].size(), [9.0, 9.0]);
        assert_eq!(dialog_frame.textured_rects[8].size(), [9.0, 9.0]);
    }

    fn synthetic_nine_slice(size_units: [f32; 2], pixels_per_unit: f32) -> Vec<UiTexturedQuad> {
        compose_standalone_nine_slice(
            [10.0, 20.0],
            size_units,
            pixels_per_unit,
            crate::renderer::SpriteTextureId::from_raw(4),
            [100, 80],
            [10, 20, 12, 8],
        )
        .unwrap()
    }

    fn piece_size(piece: &UiTexturedQuad) -> [f32; 2] {
        [
            piece.corners[2][0] - piece.corners[0][0],
            piece.corners[2][1] - piece.corners[0][1],
        ]
    }

    fn assert_stretch_piece(piece: &UiTexturedQuad) {
        let size = piece_size(piece);
        assert!(size[0] > 0.0 && size[1] > 0.0);
        assert_eq!(piece.uvs[1], [piece.uvs[2][0], piece.uvs[0][1]]);
        assert_eq!(piece.uvs[3], [piece.uvs[0][0], piece.uvs[2][1]]);
        assert!(piece.uvs[2][0] > piece.uvs[0][0]);
        assert!(piece.uvs[2][1] > piece.uvs[0][1]);
    }

    #[test]
    fn standalone_nine_slice_keeps_corners_fixed_and_stretches_center() {
        let native = synthetic_nine_slice([100.0, 80.0], 1.0);
        assert_eq!(native.len(), 9);
        native.iter().for_each(assert_stretch_piece);
        assert_eq!(piece_size(&native[0]), [10.0, 20.0]);
        assert_eq!(piece_size(&native[2]), [12.0, 20.0]);
        assert_eq!(piece_size(&native[6]), [10.0, 8.0]);
        assert_eq!(piece_size(&native[1]), [78.0, 20.0]);
        assert_eq!(piece_size(&native[4]), [78.0, 52.0]);
        assert_eq!(piece_size(&native[3]), [10.0, 52.0]);
        assert_ne!(native[0].uvs, native[4].uvs);

        let wide = synthetic_nine_slice([160.0, 80.0], 1.0);
        assert_eq!(piece_size(&wide[0]), piece_size(&native[0]));
        assert_eq!(wide[0].uvs, native[0].uvs);
        assert_eq!(wide[2].uvs, native[2].uvs);
        assert_eq!(wide[4].uvs, native[4].uvs);
        assert_eq!(piece_size(&wide[1]), [138.0, 20.0]);
        assert_eq!(piece_size(&wide[4]), [138.0, 52.0]);
        assert_eq!(piece_size(&wide[3]), piece_size(&native[3]));

        let tall = synthetic_nine_slice([100.0, 140.0], 1.0);
        assert_eq!(tall[0].uvs, native[0].uvs);
        assert_eq!(tall[6].uvs, native[6].uvs);
        assert_eq!(piece_size(&tall[0]), piece_size(&native[0]));
        assert_eq!(piece_size(&tall[3]), [10.0, 112.0]);
        assert_eq!(piece_size(&tall[4]), [78.0, 112.0]);
        assert_eq!(piece_size(&tall[6]), piece_size(&native[6]));
    }

    #[test]
    fn standalone_nine_slice_scales_borders_with_pixels_per_unit() {
        let scaled = synthetic_nine_slice([100.0, 80.0], 2.0);
        assert_eq!(piece_size(&scaled[0]), [20.0, 40.0]);
        assert_eq!(piece_size(&scaled[2]), [24.0, 40.0]);
        assert_eq!(piece_size(&scaled[6]), [20.0, 16.0]);
        assert_eq!(piece_size(&scaled[4]), [156.0, 104.0]);
        let width =
            piece_size(&scaled[0])[0] + piece_size(&scaled[1])[0] + piece_size(&scaled[2])[0];
        let height =
            piece_size(&scaled[0])[1] + piece_size(&scaled[3])[1] + piece_size(&scaled[6])[1];
        assert!((width - 200.0).abs() < 0.001);
        assert!((height - 160.0).abs() < 0.001);
        assert_eq!(
            scaled[0].uvs,
            synthetic_nine_slice([100.0, 80.0], 1.0)[0].uvs
        );
    }

    #[test]
    fn standalone_nine_slice_too_small_destination_stays_positive() {
        let pieces = synthetic_nine_slice([8.0, 6.0], 1.0);
        assert_eq!(pieces.len(), 9);
        let mut width = 0.0;
        let mut height = 0.0;
        for (index, piece) in pieces.iter().enumerate() {
            assert_stretch_piece(piece);
            let size = piece_size(piece);
            assert!(piece.corners[2][0] > piece.corners[0][0]);
            assert!(piece.corners[2][1] > piece.corners[0][1]);
            assert!(piece.corners[0][0] >= 10.0 - f32::EPSILON);
            assert!(piece.corners[2][0] <= 18.0 + f32::EPSILON);
            assert!(piece.corners[0][1] >= 20.0 - f32::EPSILON);
            assert!(piece.corners[2][1] <= 26.0 + f32::EPSILON);
            if index < 3 {
                width += size[0];
            }
            if index % 3 == 0 {
                height += size[1];
            }
        }
        assert!((width - 8.0).abs() < 0.05);
        assert!((height - 6.0).abs() < 0.05);
        assert!(piece_size(&pieces[0])[0] < 10.0);
        assert!(piece_size(&pieces[0])[1] < 20.0);
    }

    #[test]
    fn enlarged_ui_keeps_title_inside_fixed_header_chrome() {
        let assets = embedded_assets();
        let mut window = ProofPanelWindow::with_size([250.0, 300.0]);
        window.mode = ProofPanelMode::Normal;
        let frame = assets
            .proof_frame(&mut window, "SETTINGS", viewport(), 1.25, None)
            .unwrap()
            .unwrap();
        let layout = assets
            .layout(&mut window, viewport(), 1.25)
            .unwrap()
            .unwrap();

        assert_eq!(layout.header.height(), 24.0);
        assert_eq!(frame.title.style.font_size * 1.25, 16.0);
        assert!(frame.title.style.font_size < TITLE_FONT_SIZE_UNITS);
        assert!(
            frame.title.anchor[1] + frame.title.style.font_size * 1.25 <= layout.header.max[1],
            "scaled title must remain inside the rendered header"
        );
    }

    #[test]
    fn inventory_presentation_is_independent_of_atlas_chrome() {
        let window_assets = embedded_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let assets = synthetic_inventory_assets();
        let equipment_assets = synthetic_equipment_assets();
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let inventory_frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                None,
            ))
            .unwrap()
            .unwrap();
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let equipment_frame = equipment
            .frame(equipment_frame_input(
                &equipment_assets,
                &item_icons,
                None,
                None,
                1.0,
            ))
            .unwrap()
            .unwrap();
        let atlas = window_assets.panel().texture;
        assert!(
            inventory_frame
                .skin_quads
                .iter()
                .all(|quad| quad.texture != atlas)
        );
        assert!(
            equipment_frame
                .skin_quads
                .iter()
                .all(|quad| { quad.texture != atlas && quad.tint == [1.0, 1.0, 1.0, 1.0] })
        );
        assert!(equipment_frame.item_quads.is_empty());
    }

    #[test]
    fn close_button_visual_tracks_hover_and_press_without_moving_hit_bounds() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let layout = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap();
        let cursor = [
            layout.close_button.min[0] + 2.0,
            layout.close_button.min[1] + 2.0,
        ];
        let hover = assets
            .proof_frame(&mut window, "Panel", viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            hover.textured_rects[9].uv_min,
            [162.5 / 192.0, 69.5 / 192.0]
        );
        let before = layout.close_button;
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        let pressed = assets
            .proof_frame(&mut window, "Panel", viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            pressed.textured_rects[9].uv_min,
            [162.5 / 192.0, 87.5 / 192.0]
        );
        assert_eq!(
            assets
                .layout(&mut window, viewport(), 1.0)
                .unwrap()
                .unwrap()
                .close_button,
            before
        );
    }

    #[test]
    fn close_requires_press_and_release_inside_button() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let close = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button;
        let inside = close.min;
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(inside),
            viewport(),
            1.0
        ));
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Released,
            Some([0.0, 0.0]),
            viewport(),
            1.0
        ));
        assert_eq!(window.mode, ProofPanelMode::Normal);

        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(inside),
            viewport(),
            1.0
        ));
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Released,
            Some(inside),
            viewport(),
            1.0
        ));
        assert_eq!(window.mode, ProofPanelMode::Hidden);
    }

    #[test]
    fn header_drag_preserves_grab_offset_and_clamps_to_viewport() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let layout = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap();
        let grab = [layout.header.min[0] + 80.0, layout.header.min[1] + 10.0];
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(grab),
            viewport(),
            1.0
        ));
        assert!(window.pointer_moved([-100.0, 100.0], viewport(), 1.0));
        assert_eq!(window.top_left_units, Some([0.0, 90.0]));
        assert!(window.pointer_moved([2000.0, 1000.0], viewport(), 1.0));
        assert_eq!(window.top_left_units, Some([998.0, 280.0]));
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Released,
            Some([2000.0, 1000.0]),
            viewport(),
            1.0
        ));
    }

    #[test]
    fn panel_consumes_pointer_press_but_outside_does_not() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let layout = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap();
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some([layout.window.min[0] + 100.0, layout.window.min[1] + 100.0]),
            viewport(),
            1.0
        ));
        assert!(!window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some([10.0, 10.0]),
            viewport(),
            1.0
        ));
    }

    #[test]
    fn keyboard_transitions_are_deterministic_and_ignore_release_repeat() {
        let mut window = ProofPanelWindow::default();
        assert!(!window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Released,
            false
        ));
        assert!(!window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            true
        ));
        assert_eq!(window.mode, ProofPanelMode::Hidden);

        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(window.mode, ProofPanelMode::Normal);
        assert!(!window.apply_key(
            PhysicalKey::Code(KeyCode::KeyP),
            ElementState::Pressed,
            false
        ));
    }

    #[test]
    fn closing_and_reopening_preserves_session_position() {
        let mut window = InventoryWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        window.chrome.top_left_units = Some([31.0, 17.0]);
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert!(!window.is_visible());
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert!(window.is_visible());
        assert_eq!(window.chrome.top_left_units, Some([31.0, 17.0]));
    }

    #[test]
    fn stretched_quad_maps_one_source_image_without_tiling() {
        let bounds = ScreenRect {
            min: [10.0, 20.0],
            max: [70.0, 50.0],
        };
        let quad = compose_stretched_quad(bounds, SpriteTextureId::from_raw(7)).unwrap();
        assert_eq!(quad.corners[0], bounds.min);
        assert_eq!(quad.corners[2], bounds.max);
        assert_eq!(quad.uvs, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        assert_eq!(quad.texture, SpriteTextureId::from_raw(7));
    }

    #[test]
    fn inventory_tab_visual_resolver_uses_authored_states() {
        assert_eq!(
            resolve_inventory_tab_visual(true, false, false),
            InventoryTabVisual::Active
        );
        assert_eq!(
            resolve_inventory_tab_visual(false, false, false),
            InventoryTabVisual::Inactive
        );
        assert_eq!(
            resolve_inventory_tab_visual(false, true, false),
            InventoryTabVisual::Hover
        );
        assert_eq!(
            resolve_inventory_tab_visual(true, true, false),
            InventoryTabVisual::Active
        );
        assert_eq!(
            resolve_inventory_tab_visual(false, true, true),
            InventoryTabVisual::Pressed
        );
        assert_eq!(
            resolve_inventory_tab_visual(true, true, true),
            InventoryTabVisual::Pressed
        );
    }

    #[test]
    fn inventory_slot_visual_resolver_uses_authored_states() {
        assert_eq!(
            resolve_inventory_slot_visual(false, false),
            InventorySlotVisual::Normal
        );
        assert_eq!(
            resolve_inventory_slot_visual(false, true),
            InventorySlotVisual::Hover
        );
        assert_eq!(
            resolve_inventory_slot_visual(true, true),
            InventorySlotVisual::Selected
        );
        assert_eq!(
            resolve_inventory_slot_visual(true, false),
            InventorySlotVisual::Selected
        );
    }

    #[test]
    fn inventory_layout_fits_header_tabs_slots_footer_and_scales() {
        let metrics = fixture_inventory_metrics();
        let size = metrics.window_size().unwrap();
        let window = ScreenRect {
            min: [100.0, 40.0],
            max: [100.0 + size[0], 40.0 + size[1]],
        };
        let layout = layout_inventory(metrics, window, 1.0).unwrap();
        assert!((size[0] - 284.0).abs() < 0.01);
        assert!((size[1] - 330.0).abs() < 0.01);
        assert!(layout.header.min[0] > layout.window.min[0]);
        assert!(layout.header.max[0] < layout.window.max[0]);
        assert!(layout.inner.min[1] > layout.header.max[1]);
        assert!(layout.close_button.max[1] <= layout.header.max[1]);
        assert!(
            (layout.close_button.min[1] - layout.header.min[1] - INVENTORY_CLOSE_INSET_UNITS).abs()
                < 0.01
        );
        assert_eq!(layout.tabs.len(), 5);
        assert_eq!(layout.slots.len(), INVENTORY_SLOT_COUNT);
        let overlap = layout.tabs[0].max[1] - layout.inner.min[1];
        assert!((overlap - metrics.tab_overlap).abs() < 0.01);
        assert!(layout.tabs[0].min[1] < layout.inner.min[1]);
        let corner = INVENTORY_TABBED_BORDER_UNITS[0];
        let shoulder = INVENTORY_TAB_SHOULDER_UNITS;
        assert!((layout.tabs[0].min[0] - (layout.inner.min[0] + corner + shoulder)).abs() < 0.01);
        assert!((layout.tabs[4].max[0] - (layout.inner.max[0] - corner - shoulder)).abs() < 0.01);
        for tab in &layout.tabs[1..] {
            assert!((tab.max[1] - layout.inner.min[1] - overlap).abs() < 0.01);
            assert!(tab.max[1] <= layout.slots[0].min[1]);
        }
        assert!(layout.slots.iter().all(|slot| {
            slot.min[0] > layout.inner.min[0]
                && slot.max[0] < layout.inner.max[0]
                && slot.min[1] > layout.inner.min[1]
                && slot.max[1] < layout.inner.max[1]
        }));
        assert!(layout.footer.min[1] >= layout.slots[INVENTORY_SLOT_COUNT - 1].max[1]);
        assert!(layout.footer.contains(layout.coin.min) && layout.footer.contains(layout.coin.max));
        assert!(
            layout.footer.contains(layout.menu_button.min)
                && layout.footer.contains(layout.menu_button.max)
        );
        assert!(layout.window.contains(layout.footer.max));

        let scaled_window = ScreenRect {
            min: [0.0, 0.0],
            max: [size[0] * 1.25, size[1] * 1.25],
        };
        let scaled = layout_inventory(metrics, scaled_window, 1.25).unwrap();
        assert!((scaled.window.width() - layout.window.width() * 1.25).abs() < 0.05);
        assert!((scaled.slots[0].width() - layout.slots[0].width() * 1.25).abs() < 0.05);
        assert!((scaled.tabs[0].height() - layout.tabs[0].height() * 1.25).abs() < 0.05);
        assert!((scaled.close_button.width() - layout.close_button.width() * 1.25).abs() < 0.05);
        assert!((scaled.coin.width() - layout.coin.width() * 1.25).abs() < 0.05);
        assert!((scaled.menu_button.height() - layout.menu_button.height() * 1.25).abs() < 0.05);
        assert!((scaled.inner.width() - layout.inner.width() * 1.25).abs() < 0.05);
    }

    #[test]
    fn inventory_item_drag_crosses_the_existing_threshold() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let item = purgatory_common::ItemInstanceId::from_raw(1);
        let entries = [InventoryEntry {
            slot: 0,
            item_instance_id: item,
            definition: purgatory_common::ITEM_PRACTICE_SWORD,
            quantity: 1,
        }];
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        let hit = inventory.item_hit_regions[0].0;
        let cursor = [
            (hit.min[0] + hit.max[0]) * 0.5,
            (hit.min[1] + hit.max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        inventory.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX - 1.0, cursor[1]],
            viewport(),
            1.0,
        );
        assert!(!inventory.is_dragging());
        assert!(inventory.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX + 1.0, cursor[1]],
            viewport(),
            1.0
        ));
        assert!(inventory.is_dragging());
        let frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                Some([cursor[0] + 20.0, cursor[1]]),
            ))
            .unwrap()
            .unwrap();
        assert!(frame.item_quads.is_empty());
        assert_eq!(frame.drag_preview.len(), 1);
        let icon = item_icons.resolve(entries[0].definition);
        assert_eq!(frame.drag_preview[0].uvs[0], icon.uv_min);
        assert_eq!(frame.drag_preview[0].uvs[2], icon.uv_max);
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some([cursor[0] + 30.0, cursor[1]]),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.take_completed_drag(), Some(item));
        assert_eq!(inventory.take_completed_click(), None);
    }

    #[test]
    fn inventory_tooltip_clamps_to_the_viewport() {
        let viewport = viewport();
        let cursor = [viewport.width as f32 - 4.0, viewport.height as f32 - 4.0];
        let bounds = inventory_tooltip_bounds(cursor, viewport, 1.0, true).unwrap();
        assert!(bounds.max[0] <= viewport.width as f32 + 0.01);
        assert!(bounds.max[1] <= viewport.height as f32 + 0.01);
        assert!(bounds.min[0] >= 0.0);
        assert!(bounds.width() > bounds.height());
        let short = inventory_tooltip_bounds([20.0, 20.0], viewport, 1.0, false).unwrap();
        let tall = inventory_tooltip_bounds([20.0, 20.0], viewport, 1.0, true).unwrap();
        assert!(tall.height() > short.height());
        let scaled = inventory_tooltip_bounds([20.0, 20.0], viewport, 1.25, false).unwrap();
        assert!((scaled.width() - short.width() * 1.25).abs() < 0.05);
    }

    #[test]
    fn stretched_quad_downscales_a_high_resolution_source_without_tiling() {
        let quad = compose_stretched_quad(
            ScreenRect {
                min: [4.0, 8.0],
                max: [56.0, 32.0],
            },
            SpriteTextureId::from_raw(7),
        )
        .unwrap();
        assert_eq!(quad.uvs[0], [0.0, 0.0]);
        assert_eq!(quad.uvs[2], [1.0, 1.0]);
        assert!((quad.corners[2][0] - quad.corners[0][0] - 52.0).abs() < 0.001);
        assert!((quad.corners[2][1] - quad.corners[0][1] - 24.0).abs() < 0.001);
    }

    #[test]
    fn nine_slice_keeps_source_pixel_insets_when_the_destination_is_smaller() {
        let pieces = compose_nine_slice_with_borders(
            [0.0, 0.0],
            [48.0, 36.0],
            1.0,
            SpriteTextureId::from_raw(8),
            [288, 192],
            [14, 14, 14, 18],
            [6.0, 5.0, 6.0, 7.0],
        )
        .unwrap();
        assert_eq!(pieces.len(), 9);
        assert!((pieces[0].uvs[2][0] - (14.0 - 0.5) / 288.0).abs() < 0.0001);
        assert!((pieces[0].uvs[2][1] - (14.0 - 0.5) / 192.0).abs() < 0.0001);
        assert!((pieces[0].corners[1][0] - pieces[0].corners[0][0] - 6.0).abs() < 0.01);
        assert!((pieces[0].corners[3][1] - pieces[0].corners[0][1] - 5.0).abs() < 0.01);
        assert!((pieces[8].uvs[0][0] - (288.0 - 14.0 + 0.5) / 288.0).abs() < 0.0001);
        assert!((pieces[8].uvs[0][1] - (192.0 - 18.0 + 0.5) / 192.0).abs() < 0.0001);
    }

    #[test]
    fn inventory_window_renders_owner_failure_label() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let mut input = inventory_frame_input(&assets, &item_icons, &registry, &[], None);
        input.outcome_label = Some("Drop rejected: StateBlocked");
        let frame = inventory.frame(input).unwrap().unwrap();
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0 == "Drop rejected: StateBlocked"),
            "inventory window must present the owner-visible failure"
        );
        let quiet = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                None,
            ))
            .unwrap()
            .unwrap();
        assert!(
            quiet
                .texts
                .iter()
                .all(|text| text.content.0 != "Drop rejected: StateBlocked")
        );
    }

    #[test]
    fn inventory_tabbed_content_rails_follow_the_active_tab() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let mut body_by_scale: Vec<(u32, Vec<[[f32; 2]; 4]>)> = Vec::new();
        for selected in [0_usize, 2, 4] {
            inventory.tabs.selected_index = selected;
            for (scale_key, pixels_per_unit) in [(90_u32, 0.9_f32), (100, 1.0), (125, 1.25)] {
                let frame = inventory
                    .frame(InventoryWindowFrameInput {
                        assets: &assets,
                        item_icon_assets: &item_icons,
                        entries: &[],
                        registry: &registry,
                        viewport: viewport(),
                        pixels_per_unit,
                        cursor: None,
                        outcome_label: None,
                    })
                    .unwrap()
                    .unwrap();
                let layout = inventory
                    .layout(viewport(), pixels_per_unit)
                    .unwrap()
                    .unwrap();
                let body: Vec<_> = frame
                    .skin_quads
                    .iter()
                    .filter(|quad| quad.texture == assets.tabbed_body.texture)
                    .collect();
                assert_eq!(body.len(), 9, "inner body must stay a complete nine-slice");
                let corners: Vec<_> = body.iter().map(|quad| quad.corners).collect();
                if let Some((_, previous)) = body_by_scale.iter().find(|(key, _)| *key == scale_key)
                {
                    assert_eq!(&corners, previous);
                } else {
                    body_by_scale.push((scale_key, corners));
                }
                let border = INVENTORY_TABBED_BORDER_UNITS[0] * pixels_per_unit;
                let shoulder = INVENTORY_TAB_SHOULDER_UNITS * pixels_per_unit;
                let active = layout.tabs[selected];
                assert!(active.min[0] >= layout.inner.min[0] + border + shoulder - 0.6);
                assert!(active.max[0] <= layout.inner.max[0] - border - shoulder + 0.6);
                if selected == 0 {
                    assert!(
                        (active.min[0] - (layout.inner.min[0] + border + shoulder)).abs() < 0.6
                    );
                }
                if selected == 4 {
                    assert!(
                        (active.max[0] - (layout.inner.max[0] - border - shoulder)).abs() < 0.6
                    );
                }
                assert!(body.iter().any(|quad| {
                    (quad.corners[0][0] - layout.inner.min[0]).abs() < 0.6
                        && (quad.corners[0][1] - layout.inner.min[1]).abs() < 0.6
                        && (quad.corners[1][0] - quad.corners[0][0] - border).abs() < 0.6
                }));
                assert!(body.iter().any(|quad| {
                    (quad.corners[1][0] - layout.inner.max[0]).abs() < 0.6
                        && (quad.corners[0][1] - layout.inner.min[1]).abs() < 0.6
                        && (quad.corners[1][0] - quad.corners[0][0] - border).abs() < 0.6
                }));
                assert!(body.iter().any(|quad| {
                    (quad.corners[0][1] - layout.inner.min[1]).abs() < 0.6
                        && quad.corners[0][0] <= active.min[0] + 0.6
                        && quad.corners[1][0] >= active.max[0] - 0.6
                }));
                let rails: Vec<_> = frame
                    .skin_quads
                    .iter()
                    .filter(|quad| quad.texture == assets.tabbed_rail.texture)
                    .collect();
                assert_eq!(rails.len(), 2);
                let left = rails
                    .iter()
                    .find(|quad| (quad.corners[1][0] - active.min[0]).abs() < 0.6)
                    .expect("left rail");
                let right = rails
                    .iter()
                    .find(|quad| (quad.corners[0][0] - active.max[0]).abs() < 0.6)
                    .expect("right rail");
                assert!((left.corners[0][0] - (layout.inner.min[0] + border)).abs() < 0.6);
                assert!((right.corners[1][0] - (layout.inner.max[0] - border)).abs() < 0.6);
                let rail_height = INVENTORY_TABBED_RAIL_HEIGHT_UNITS * pixels_per_unit;
                assert!((left.corners[2][1] - left.corners[0][1] - rail_height).abs() < 0.6);
                assert!((right.corners[2][1] - right.corners[0][1] - rail_height).abs() < 0.6);
                assert!(left.corners[1][0] - left.corners[0][0] > 0.5);
                assert!(right.corners[1][0] - right.corners[0][0] > 0.5);
                assert!(left.corners[1][0] <= active.min[0] + 0.6);
                assert!(right.corners[0][0] >= active.max[0] - 0.6);
                for (other, tab) in layout.tabs.iter().enumerate() {
                    if other == selected {
                        continue;
                    }
                    let overlaps_rail = rails.iter().any(|quad| {
                        quad.corners[1][0].min(tab.max[0]) - quad.corners[0][0].max(tab.min[0])
                            > 0.5
                    });
                    assert!(
                        overlaps_rail,
                        "inactive tab {other} opened another rail gap while {selected} is active"
                    );
                }
                let body_first = frame
                    .skin_quads
                    .iter()
                    .position(|quad| quad.texture == assets.tabbed_body.texture)
                    .unwrap();
                let rail_last = frame
                    .skin_quads
                    .iter()
                    .rposition(|quad| quad.texture == assets.tabbed_rail.texture)
                    .unwrap();
                let inactive_last = frame
                    .skin_quads
                    .iter()
                    .rposition(|quad| quad.texture == assets.tabs[1].texture)
                    .unwrap();
                let active_at = frame
                    .skin_quads
                    .iter()
                    .rposition(|quad| quad.texture == assets.tabs[0].texture)
                    .unwrap();
                assert!(inactive_last < body_first);
                assert!(rail_last < active_at);
                assert!(
                    frame.skin_quads[active_at + 1..]
                        .iter()
                        .all(|quad| quad.texture != assets.tabbed_rail.texture)
                );
            }
        }

        inventory.tabs.selected_index = 0;
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let cursor = [
            (layout.tabs[0].min[0] + layout.tabs[0].max[0]) * 0.5,
            (layout.tabs[0].min[1] + layout.tabs[0].max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        let pressed = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        assert!(
            pressed
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.tabs[3].texture)
        );
        let rails: Vec<_> = pressed
            .skin_quads
            .iter()
            .filter(|quad| quad.texture == assets.tabbed_rail.texture)
            .collect();
        assert_eq!(rails.len(), 2);
        assert!((rails[0].corners[1][0] - layout.tabs[0].min[0]).abs() < 0.6);
        assert!((rails[1].corners[0][0] - layout.tabs[0].max[0]).abs() < 0.6);
        assert_eq!(
            pressed
                .skin_quads
                .iter()
                .filter(|quad| quad.texture == assets.tabbed_body.texture)
                .count(),
            9
        );
        let pressed_body = pressed
            .skin_quads
            .iter()
            .position(|quad| quad.texture == assets.tabbed_body.texture)
            .unwrap();
        let pressed_rail = pressed
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabbed_rail.texture)
            .unwrap();
        let pressed_tab = pressed
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabs[3].texture)
            .unwrap();
        let inactive_tab = pressed
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabs[1].texture)
            .unwrap();
        assert!(inactive_tab < pressed_body);
        assert!(pressed_rail < pressed_tab);

        let hover_cursor = [
            (layout.tabs[2].min[0] + layout.tabs[2].max[0]) * 0.5,
            (layout.tabs[2].min[1] + layout.tabs[2].max[1]) * 0.5,
        ];
        let hover = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(hover_cursor),
            ))
            .unwrap()
            .unwrap();
        let hover_body = hover
            .skin_quads
            .iter()
            .position(|quad| quad.texture == assets.tabbed_body.texture)
            .unwrap();
        let hover_tab = hover
            .skin_quads
            .iter()
            .position(|quad| quad.texture == assets.tabs[2].texture)
            .unwrap();
        let hover_active = hover
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabs[0].texture)
            .unwrap();
        let hover_rail = hover
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabbed_rail.texture)
            .unwrap();
        assert!(hover_tab < hover_body);
        assert!(hover_rail < hover_active);
    }

    #[test]
    fn inventory_item_uv_quad_maps_an_arbitrary_region_once() {
        let quad = compose_uv_quad(
            ScreenRect {
                min: [2.0, 3.0],
                max: [42.0, 33.0],
            },
            SpriteTextureId::from_raw(9),
            [0.15, 0.25],
            [0.55, 0.8],
        )
        .unwrap();
        assert_eq!(
            quad.uvs,
            [[0.15, 0.25], [0.55, 0.25], [0.55, 0.8], [0.15, 0.8]]
        );
        assert_eq!(quad.corners[0], [2.0, 3.0]);
        assert_eq!(quad.corners[2], [42.0, 33.0]);
    }

    #[test]
    fn inventory_tooltip_padding_keeps_text_inside_the_body() {
        let assets = synthetic_inventory_assets();
        let registry = ContentRegistry::new();
        let entry = InventoryEntry {
            slot: 0,
            item_instance_id: ItemInstanceId::from_raw(3),
            definition: ContentId::from_authored("item.unknown.tooltip_padding").unwrap(),
            quantity: 1,
        };
        let cursor = [40.0, 50.0];
        let frame =
            inventory_tooltip_frame(&assets, &registry, &entry, cursor, viewport(), 1.0).unwrap();
        let bounds = inventory_tooltip_bounds(cursor, viewport(), 1.0, false).unwrap();
        let padding = INVENTORY_TOOLTIP_PADDING_UNITS;
        assert!((padding - 12.0).abs() < 0.01);
        let font = INVENTORY_TOOLTIP_FONT_SIZE_UNITS;
        for text in &frame.texts {
            assert!(text.anchor[0] >= bounds.min[0] + padding - 0.01);
            assert!(text.anchor[1] >= bounds.min[1] + padding - 0.01);
            let max_width = text.max_width.expect("tooltip text width");
            assert!(text.anchor[0] + max_width <= bounds.max[0] - padding + 0.01);
            assert!(text.anchor[1] + font <= bounds.max[1] - padding + 0.01);
        }
    }

    #[test]
    fn inventory_menu_button_tracks_hover_and_press_without_opening_a_menu() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let cursor = [
            (layout.menu_button.min[0] + layout.menu_button.max[0]) * 0.5,
            (layout.menu_button.min[1] + layout.menu_button.max[1]) * 0.5,
        ];
        let hover = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        assert!(
            hover
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.menu[1].texture)
        );
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        let pressed = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        assert!(
            pressed
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.menu[2].texture)
        );
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.tabs.selected_index(), 0);
        assert_eq!(inventory.take_completed_click(), None);
        assert_eq!(inventory.take_completed_drag(), None);
    }

    #[test]
    fn inventory_v2_assets_load_compatible_state_families() {
        let mut runtime = AssetRuntime::new();
        let assets = InventoryV2Assets::load(&mut runtime).unwrap();
        assert_eq!(assets.slots[0].size_px, assets.slots[1].size_px);
        assert_eq!(assets.slots[1].size_px, assets.slots[2].size_px);
        assert_eq!(assets.tabs[0].size_px, assets.tabs[3].size_px);
        assert_eq!(assets.close[0].size_px, assets.close[2].size_px);
        assert_eq!(assets.menu[0].size_px, assets.menu[1].size_px);
        assert_eq!(assets.menu[1].size_px, assets.menu[2].size_px);
        assert_eq!(assets.tabbed_body.size_px, [288, 192]);
        assert_eq!(assets.tabbed_body.slice_ltrb, [8, 8, 8, 8]);
        assert_eq!(assets.tabbed_rail.size_px, [64, 8]);
        assert_ne!(assets.tabbed_body.texture, assets.panel.texture);
        assert!(assets.metrics.tab_overlap > 0.0);
        let size = assets.metrics.window_size().unwrap();
        assert!((280.0..=310.0).contains(&size[0]));
        assert!((300.0..=330.0).contains(&size[1]));
        assert!(assets.metrics.window_size().is_ok());
    }

    #[test]
    fn equipment_v2_assets_resolve_by_logical_name() {
        let mut runtime = AssetRuntime::new();
        let assets = EquipmentV2Assets::load(&mut runtime).unwrap();
        assert_eq!(assets.slots[0].size_px, [72, 72]);
        assert_eq!(assets.slots[1].size_px, [72, 72]);
        assert_ne!(assets.slots[0].texture, assets.slots[1].texture);
        assert_eq!(assets.helmet.size_px, [48, 48]);
        assert_eq!(assets.close[0].size_px, assets.close[1].size_px);
        assert_eq!(assets.close[1].size_px, assets.close[2].size_px);
        assert_ne!(assets.close[0].texture, assets.close[2].texture);
        assert_ne!(assets.panel.texture, assets.header.texture);
        assert!(assets.panel.slice_ltrb.iter().all(|inset| *inset > 0));
        assert!(assets.header.slice_ltrb.iter().all(|inset| *inset > 0));
        let size = equipment_window_size();
        assert!((145.0..=175.0).contains(&size[0]));
        assert!((205.0..=235.0).contains(&size[1]));
        assert_ne!(size, [250.0, 300.0]);
    }

    #[test]
    fn equipment_layout_keeps_six_ordered_slots_and_matching_hits() {
        let assets = synthetic_equipment_assets();
        let registry = inventory_registry();
        let icons = placeholder_item_icons(&registry);
        let mut equipment = EquipmentWindow::default();
        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        let frame = equipment
            .frame(equipment_frame_input(&assets, &icons, None, None, 1.0))
            .unwrap()
            .unwrap();
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        assert_eq!(layout.slots.len(), EquipmentSlot::COUNT);
        assert_eq!(equipment.slot_hit_regions, layout.slots.to_vec());
        let slot_quads: Vec<_> = frame
            .skin_quads
            .iter()
            .filter(|quad| {
                quad.texture == assets.slots[0].texture || quad.texture == assets.slots[1].texture
            })
            .collect();
        assert_eq!(slot_quads.len(), EquipmentSlot::COUNT);
        for (quad, hit) in slot_quads.iter().zip(equipment.slot_hit_regions.iter()) {
            assert_eq!(quad.corners[0], hit.min);
            assert_eq!(quad.corners[2], hit.max);
            assert_eq!(quad.tint, [1.0, 1.0, 1.0, 1.0]);
        }
        assert!(layout.slots[1].min[0] > layout.slots[0].max[0]);
        assert!((layout.slots[0].min[1] - layout.slots[1].min[1]).abs() < 0.01);
        assert!(layout.slots[2].min[1] > layout.labels[0].max[1]);
        assert!(layout.labels[0].min[1] + 0.01 >= layout.slots[0].max[1]);
        for (index, slot) in EquipmentSlot::ALL.iter().enumerate() {
            assert_eq!(*slot as u8 as usize, index);
            assert_eq!(
                frame.texts[index + 1].content.0,
                EQUIPMENT_SLOT_LABELS[index]
            );
            assert!(layout.window.contains(layout.slots[index].min));
            assert!(layout.window.contains(layout.slots[index].max));
            assert!(layout.slots[index].min[1] >= layout.header.max[1]);
        }
        assert_eq!(frame.texts[0].content.0, "Equipment");
        assert!(
            frame
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.helmet.texture)
        );
        assert!(
            frame
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.close[0].texture)
        );
        assert!((layout.slots[0].width() - EQUIPMENT_SLOT_SIZE_UNITS).abs() < 0.01);
        assert!(layout.close_button.max[0] <= layout.header.max[0] + 0.01);
        assert!(layout.close_button.max[1] <= layout.header.max[1] + 0.01);
        assert!(layout.helmet.max[0] < layout.close_button.min[0]);
        assert!(layout.header.contains(layout.close_button.min));
    }

    #[test]
    fn equipment_slot_hover_uses_v2_artwork_without_tint() {
        let assets = synthetic_equipment_assets();
        let registry = inventory_registry();
        let icons = placeholder_item_icons(&registry);
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let slot = layout.slots[EquipmentSlot::Gloves as usize];
        let cursor = [
            (slot.min[0] + slot.max[0]) * 0.5,
            (slot.min[1] + slot.max[1]) * 0.5,
        ];
        let frame = equipment
            .frame(equipment_frame_input(
                &assets,
                &icons,
                None,
                Some(cursor),
                1.0,
            ))
            .unwrap()
            .unwrap();
        let slot_quads: Vec<_> = frame
            .skin_quads
            .iter()
            .filter(|quad| {
                quad.texture == assets.slots[0].texture || quad.texture == assets.slots[1].texture
            })
            .collect();
        assert_eq!(slot_quads.len(), EquipmentSlot::COUNT);
        for (index, quad) in slot_quads.iter().enumerate() {
            let expected = if index == EquipmentSlot::Gloves as usize {
                assets.slots[1].texture
            } else {
                assets.slots[0].texture
            };
            assert_eq!(quad.texture, expected);
            assert_eq!(quad.tint, [1.0, 1.0, 1.0, 1.0]);
        }
    }

    #[test]
    fn equipment_item_and_drag_preview_sample_uvs_once() {
        let assets = synthetic_equipment_assets();
        let registry = inventory_registry();
        let icons = placeholder_item_icons(&registry);
        let sword = ContentId::from_authored("equipment.debug.practice_sword").expect("sword id");
        let mut replicated = ReplicatedEquipment::empty();
        assert!(replicated.set(EquipmentSlot::Weapon as u8, Some(sword)));
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let resting = equipment
            .frame(equipment_frame_input(
                &assets,
                &icons,
                Some(replicated),
                None,
                1.0,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(resting.item_quads.len(), 1);
        assert!(resting.drag_preview.is_empty());
        let icon = icons.resolve(sword);
        let slot = equipment.layout(viewport(), 1.0).unwrap().unwrap().slots
            [EquipmentSlot::Weapon as usize];
        let bounds = fit_item_icon(slot, icon.dimensions_px, 1.0).unwrap();
        let expected = compose_uv_quad(bounds, icon.texture, icon.uv_min, icon.uv_max).unwrap();
        assert_eq!(resting.item_quads[0].corners, expected.corners);
        assert_eq!(resting.item_quads[0].uvs, expected.uvs);
        assert_eq!(resting.item_quads[0].uvs[0], icon.uv_min);
        assert_eq!(resting.item_quads[0].uvs[2], icon.uv_max);
        assert!(slot.contains(resting.item_quads[0].corners[0]));
        assert!(slot.contains(resting.item_quads[0].corners[2]));

        let cursor = [
            (slot.min[0] + slot.max[0]) * 0.5,
            (slot.min[1] + slot.max[1]) * 0.5,
        ];
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert!(equipment.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX + 2.0, cursor[1]],
            viewport(),
            1.0
        ));
        let drag_cursor = [cursor[0] + 28.0, cursor[1] + 10.0];
        let dragging = equipment
            .frame(equipment_frame_input(
                &assets,
                &icons,
                Some(replicated),
                Some(drag_cursor),
                1.0,
            ))
            .unwrap()
            .unwrap();
        assert!(dragging.item_quads.is_empty());
        assert_eq!(dragging.drag_preview.len(), 1);
        let expected_drag = inventory_drag_preview(icon, drag_cursor, 1.0).unwrap();
        assert_eq!(dragging.drag_preview[0].corners, expected_drag.corners);
        assert_eq!(dragging.drag_preview[0].uvs, expected_drag.uvs);
        assert_eq!(dragging.drag_preview[0].uvs[0], icon.uv_min);
        assert_eq!(dragging.drag_preview[0].uvs[2], icon.uv_max);
    }

    #[test]
    fn equipment_header_and_close_scale_with_ui_scale() {
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let mut reference: Option<([f32; 2], [f32; 2])> = None;
        for scale in [0.9_f32, 1.0, 1.25] {
            let layout = equipment.layout(viewport(), scale).unwrap().unwrap();
            assert!((layout.header.height() - INVENTORY_HEADER_HEIGHT_UNITS * scale).abs() < 0.05);
            assert!(
                (layout.close_button.width() - INVENTORY_CLOSE_SIZE_UNITS * scale).abs() < 0.05
            );
            assert!((layout.close_button.height() - layout.close_button.width()).abs() < 0.05);
            assert!((layout.slots[0].width() - EQUIPMENT_SLOT_SIZE_UNITS * scale).abs() < 0.05);
            assert!((layout.window.width() - equipment_window_size()[0] * scale).abs() < 0.05);
            assert!((layout.window.height() - equipment_window_size()[1] * scale).abs() < 0.05);
            assert!(layout.header.contains(layout.close_button.min));
            assert!(layout.close_button.max[0] <= layout.header.max[0] + 0.01);
            assert!(layout.close_button.max[1] <= layout.header.max[1] + 0.01);
            let close_offset = [
                (layout.close_button.min[0] - layout.window.min[0]) / scale,
                (layout.close_button.min[1] - layout.window.min[1]) / scale,
            ];
            let header_offset = [
                (layout.header.min[0] - layout.window.min[0]) / scale,
                (layout.header.min[1] - layout.window.min[1]) / scale,
            ];
            if let Some((previous_close, previous_header)) = reference {
                assert!((close_offset[0] - previous_close[0]).abs() < 0.05);
                assert!((close_offset[1] - previous_close[1]).abs() < 0.05);
                assert!((header_offset[0] - previous_header[0]).abs() < 0.05);
                assert!((header_offset[1] - previous_header[1]).abs() < 0.05);
            }
            reference = Some((close_offset, header_offset));
        }
    }

    #[test]
    fn equipment_header_drag_moves_the_window_and_close_hides_it() {
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let header_point = [
            (layout.helmet.max[0] + layout.close_button.min[0]) * 0.5,
            (layout.header.min[1] + layout.header.max[1]) * 0.5,
        ];
        assert!(layout.header.contains(header_point));
        assert!(!layout.close_button.contains(header_point));
        assert!(layout.slots.iter().all(|slot| !slot.contains(header_point)));
        let before = layout.window.min;
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(header_point),
            viewport(),
            1.0
        ));
        assert!(equipment.pointer_moved(
            [header_point[0] + 36.0, header_point[1] + 18.0],
            viewport(),
            1.0
        ));
        let moved = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        assert!(moved.window.min[0] > before[0] + 10.0);
        assert!(moved.window.min[1] > before[1] + 5.0);
        assert!(equipment.is_visible());
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some([header_point[0] + 36.0, header_point[1] + 18.0]),
            viewport(),
            1.0
        ));
        let close = equipment
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button
            .min;
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(close),
            viewport(),
            1.0
        ));
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some(close),
            viewport(),
            1.0
        ));
        assert!(!equipment.is_visible());
    }

    #[test]
    fn gameplay_hud_live_mode_shows_only_authoritative_sections() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let hud = GameplayHud::default();
        let frame = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((42.0, 50.0)),
                    channel: 2,
                    map_name: Some("map.dev.start"),
                    attributes_enabled: false,
                    skills_enabled: false,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"Ariel"));
        assert!(labels.contains(&"Channel 3  |  map.dev.start"));
        assert!(labels.contains(&"HP  42 / 50"));
        assert!(!labels.iter().any(|label| label.starts_with("Lv.")));
        assert!(!labels.iter().any(|label| label.starts_with("MP ")));
        assert!(!labels.iter().any(|label| label.starts_with("STA ")));
        assert!(!labels.iter().any(|label| label.starts_with("XP ")));
    }

    #[test]
    fn gameplay_hud_buttons_consume_pointer_only_for_enabled_actions() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let mut hud = GameplayHud::default();
        let frame = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((42.0, 50.0)),
                    channel: 0,
                    map_name: None,
                    attributes_enabled: false,
                    skills_enabled: false,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        let inventory_bounds = frame
            .button_hits
            .iter()
            .find_map(|(action, bounds, _)| {
                (*action == GameplayHudAction::OpenInventory).then_some(*bounds)
            })
            .unwrap();
        let inventory_cursor = [
            (inventory_bounds.min[0] + inventory_bounds.max[0]) * 0.5,
            (inventory_bounds.min[1] + inventory_bounds.max[1]) * 0.5,
        ];
        assert_eq!(
            hud.apply_pointer_button(&frame, ElementState::Pressed, Some(inventory_cursor)),
            None
        );
        assert_eq!(
            hud.apply_pointer_button(&frame, ElementState::Released, Some(inventory_cursor)),
            Some(GameplayHudAction::OpenInventory)
        );

        assert!(frame.button_hits.iter().all(|(action, _, _)| *action
            != GameplayHudAction::OpenAttributes
            && *action != GameplayHudAction::OpenSkills));
    }

    #[test]
    fn gameplay_hud_preview_expands_upward_without_moving_bottom_anchor() {
        let live = gameplay_hud_bounds(viewport(), 1.0, false).unwrap();
        let preview = gameplay_hud_bounds(viewport(), 1.0, true).unwrap();
        assert!((live.max[1] - preview.max[1]).abs() < 0.01);
        assert!(preview.min[1] < live.min[1]);
        assert!((live.min[0] - preview.min[0]).abs() < 0.01);
        assert!((live.max[0] - preview.max[0]).abs() < 0.01);
    }

    #[test]
    fn attributes_window_live_mode_omits_unavailable_progression_rows() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = AttributesWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyC),
            ElementState::Pressed,
            false
        ));
        let frame = window
            .frame(
                &assets,
                AttributesLiveData {
                    character_name: Some("Ariel".to_owned()),
                    health: Some((42.0, 50.0)),
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"CHARACTER"));
        assert!(labels.contains(&"Name  Ariel"));
        assert!(labels.contains(&"HP  42 / 50"));
        assert!(!labels.iter().any(|label| label.starts_with("Profession")));
        assert!(!labels.iter().any(|label| label.starts_with("STR")));
        assert!(!labels.iter().any(|label| label.contains("Physical Attack")));
    }

    #[test]
    fn attributes_window_preview_shows_full_future_layout() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = AttributesWindow::default();
        window.open();
        let frame = window
            .frame(
                &assets,
                AttributesLiveData {
                    character_name: Some("Ariel".to_owned()),
                    health: Some((42.0, 50.0)),
                },
                Some(AttributesPreviewData {
                    profession: "Beginner",
                    level: 12,
                    xp: (1_280, 2_000),
                    attribute_points: 5,
                    primary: [14, 12, 13, 15, 10, 11],
                    base: [12, 12, 12, 12, 10, 10],
                    equipment: [2, 0, 1, 3, 0, 1],
                    derived: [28, 16, 22, 14, 110, 95, 8, 100],
                    mp: (34.0, 60.0),
                    stamina: (55.0, 80.0),
                }),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.iter().any(|label| label.starts_with("Profession")));
        assert!(labels.iter().any(|label| label.starts_with("STR")));
        assert!(labels.iter().any(|label| label.contains("Physical Attack")));
        assert!(labels.iter().any(|label| label.starts_with("MP")));
    }

    #[test]
    fn skills_window_live_mode_lists_authoritative_entries_without_progression() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = SkillsWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyK),
            ElementState::Pressed,
            false
        ));
        let live = SkillsLiveData {
            entries: vec![
                SkillEntryView {
                    name: "Basic Punch".to_owned(),
                    description: "Unarmed melee strike available without a weapon.".to_owned(),
                    source: SkillSourceKind::Innate,
                    availability: "Available".to_owned(),
                    cooldown: "Ready".to_owned(),
                },
                SkillEntryView {
                    name: "Dash".to_owned(),
                    description: "Short grounded burst of movement.".to_owned(),
                    source: SkillSourceKind::Learned,
                    availability: "On cooldown".to_owned(),
                    cooldown: "12 ticks remaining".to_owned(),
                },
            ],
        };
        let frame = window
            .frame(&assets, &live, None, viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"SKILLS"));
        assert!(labels.iter().any(|label| label.contains("Basic Punch")));
        assert!(labels.iter().any(|label| label.contains("[Innate]")));
        assert!(labels.iter().any(|label| label.contains("Dash")));
        assert!(
            labels
                .iter()
                .any(|label| label.contains("12 ticks remaining"))
        );
        assert!(!labels.iter().any(|label| label.starts_with("Skill Points")));
        assert!(!labels.iter().any(|label| label.contains("Upgrade")));
    }

    #[test]
    fn skills_window_preview_exposes_future_progression_layout() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = SkillsWindow::default();
        window.open();
        let frame = window
            .frame(
                &assets,
                &SkillsLiveData {
                    entries: vec![SkillEntryView {
                        name: "Basic Punch".to_owned(),
                        description: "Unarmed melee strike available without a weapon.".to_owned(),
                        source: SkillSourceKind::Innate,
                        availability: "Available".to_owned(),
                        cooldown: "Ready".to_owned(),
                    }],
                },
                Some(SkillsPreviewData {
                    skill_points: 3,
                    rank: 1,
                    rank_cap: 5,
                    next_rank_effect: "+1 strike damage",
                    advancement_requirement: "Level 15",
                }),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.iter().any(|label| label.starts_with("Skill Points")));
        assert!(labels.iter().any(|label| label.starts_with("Rank")));
        assert!(labels.iter().any(|label| label.contains("Upgrade")));
    }
}

// --- atlas chrome / panel / button assets (ui_panel.rs:28-980) ---
const ATLAS_PNG: &[u8] = include_bytes!("../../../../Graphic/ui/ATLAS.png");
const ATLAS_METADATA: &str = include_str!("../../../../Graphic/ui/ATLAS.ui.json");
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
/// Production status rail height at UI scale 1.0 (HUD Art Kit V1 @ 1280).
const HUD_HEIGHT_UNITS: f32 = 48.0;
/// Preview adds the optional chat rail plus upper log/quickslot band (156 − 48).
const HUD_PREVIEW_EXTRA_HEIGHT_UNITS: f32 = 108.0;
const HUD_BOTTOM_INSET_UNITS: f32 = 0.0;
const HUD_SIDE_INSET_UNITS: f32 = 0.0;
const HUD_CHAT_HEIGHT_UNITS: f32 = 34.0;
const HUD_RAIL_INSET_UNITS: f32 = 4.0;
const HUD_LEVEL_WIDTH_UNITS: f32 = 86.0;
const HUD_LEVEL_HEIGHT_UNITS: f32 = 40.0;
const HUD_IDENTITY_WIDTH_UNITS: f32 = 163.0;
const HUD_IDENTITY_HEIGHT_UNITS: f32 = 40.0;
const HUD_METER_WIDTH_UNITS: f32 = 183.0;
const HUD_METER_TRACK_HEIGHT_UNITS: f32 = 18.0;
const HUD_METER_GAP_X_UNITS: f32 = 14.0;
const HUD_METER_LABEL_GAP_UNITS: f32 = 3.0;
const HUD_SEGMENT_COUNT: usize = 8;
const HUD_SEGMENT_WIDTH_UNITS: f32 = 21.0;
const HUD_SEGMENT_HEIGHT_UNITS: f32 = 10.0;
const HUD_SEGMENT_STEP_UNITS: f32 = 22.0;
const HUD_SEGMENT_INSET_UNITS: f32 = 4.0;
const HUD_ICON_CHROME_WIDTH_UNITS: f32 = 37.0;
const HUD_ICON_CHROME_HEIGHT_UNITS: f32 = 33.0;
const HUD_ICON_GAP_UNITS: f32 = 1.0;
const HUD_ICON_SIZE_UNITS: f32 = 32.0;
const HUD_ICON_INSET_UNITS: f32 = 2.5;
const HUD_TITLE_FONT_SIZE_UNITS: f32 = 16.0;
const HUD_BODY_FONT_SIZE_UNITS: f32 = 14.0;
const HUD_SMALL_FONT_SIZE_UNITS: f32 = 14.0;
const HUD_LEVEL_FONT_SIZE_UNITS: f32 = 17.0;
const HUD_LEVEL_VALUE_FONT_SIZE_UNITS: f32 = 23.0;
const HUD_METER_LABEL_FONT_SIZE_UNITS: f32 = 16.0;
const HUD_METER_VALUE_FONT_SIZE_UNITS: f32 = 14.0;
const HUD_RAIL_BORDER_UNITS: [f32; 4] = [2.0, 4.0, 2.0, 4.0];
const HUD_CHAT_BORDER_UNITS: [f32; 4] = [2.0, 4.0, 2.0, 4.0];
/// Light text on dark HUD chrome (do not reuse Settings cream-panel ink).
const HUD_TEXT_COLOR: [f32; 4] = [1.0, 0.97, 0.90, 1.0];
const HUD_INK_TEXT_COLOR: [f32; 4] = [0.09, 0.18, 0.25, 1.0];
const HUD_LEVEL_VALUE_COLOR: [f32; 4] = [1.0, 0.71, 0.22, 1.0];
const HUD_METER_TEXT_COLOR: [f32; 4] = [0.98, 0.97, 0.92, 1.0];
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


// --- UiTabs component (ui_panel.rs:3190-3245) ---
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

// --- atlas validate, ProofPanelWindow, ScreenRect, compose helpers (ui_panel.rs:5207-6205) ---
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

    pub(crate) fn set_size_units(&mut self, size_units: [f32; 2]) {
        if size_units.into_iter().all(finite_positive) {
            self.size_units = size_units;
        }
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


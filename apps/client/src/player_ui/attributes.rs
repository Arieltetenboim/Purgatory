// --- attributes window (ui_panel.rs:2128-2537) ---
const ATTRIBUTES_WINDOW_WIDTH_UNITS: f32 = 280.0;
const ATTRIBUTES_WINDOW_HEIGHT_LIVE_UNITS: f32 = 220.0;
const ATTRIBUTES_WINDOW_HEIGHT_PREVIEW_UNITS: f32 = 420.0;
const ATTRIBUTES_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [72.0, -36.0];
const ATTRIBUTES_CONTENT_PAD_UNITS: f32 = 12.0;
const ATTRIBUTES_SECTION_GAP_UNITS: f32 = 10.0;
const ATTRIBUTES_ROW_GAP_UNITS: f32 = 4.0;
const ATTRIBUTES_ROW_HEIGHT_UNITS: f32 = 18.0;
const ATTRIBUTES_HEADING_HEIGHT_UNITS: f32 = 18.0;
const ATTRIBUTES_NAME_FONT_SIZE_UNITS: f32 = 13.0;
const ATTRIBUTES_BODY_FONT_SIZE_UNITS: f32 = 11.0;
const ATTRIBUTES_LABEL_COLOR: [f32; 4] = [0.28, 0.32, 0.38, 1.0];
const ATTRIBUTES_VALUE_COLOR: [f32; 4] = [0.05, 0.07, 0.1, 1.0];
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
                    ATTRIBUTES_WINDOW_HEIGHT_LIVE_UNITS,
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
        let height = if preview.is_some() {
            ATTRIBUTES_WINDOW_HEIGHT_PREVIEW_UNITS
        } else {
            ATTRIBUTES_WINDOW_HEIGHT_LIVE_UNITS
        };
        self.chrome
            .set_size_units([ATTRIBUTES_WINDOW_WIDTH_UNITS, height]);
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

        let name = live.character_name.as_deref().unwrap_or("Adventurer");
        texts.push(attributes_row_text(
            name,
            layout.content.min[0],
            cursor_y,
            layout.content.width(),
            ATTRIBUTES_NAME_FONT_SIZE_UNITS,
            ATTRIBUTES_VALUE_COLOR,
        ));
        cursor_y += ATTRIBUTES_NAME_FONT_SIZE_UNITS * pixels_per_unit + gap;
        if let Some(preview) = preview {
            texts.push(attributes_labeled_row(
                "Profession",
                preview.profession,
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_labeled_row(
                "Level",
                &preview.level.to_string(),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_labeled_row(
                "Experience",
                &format!("{} / {}", preview.xp.0, preview.xp.1),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_labeled_row(
                "Attribute Points",
                &preview.attribute_points.to_string(),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
            ));
            cursor_y += row_h + section_gap;
        } else {
            cursor_y += section_gap * 0.5;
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
            ATTRIBUTES_BODY_FONT_SIZE_UNITS,
            ATTRIBUTES_VALUE_COLOR,
        ));
        cursor_y += row_h + gap;
        if let Some(preview) = preview {
            texts.push(attributes_row_text(
                &hud_meter_value_text("MP", preview.mp.0, preview.mp.1),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                ATTRIBUTES_BODY_FONT_SIZE_UNITS,
                ATTRIBUTES_VALUE_COLOR,
            ));
            cursor_y += row_h + gap;
            texts.push(attributes_row_text(
                &hud_meter_value_text("STA", preview.stamina.0, preview.stamina.1),
                layout.content.min[0],
                cursor_y,
                layout.content.width(),
                ATTRIBUTES_BODY_FONT_SIZE_UNITS,
                ATTRIBUTES_VALUE_COLOR,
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
                texts.push(attributes_labeled_row(
                    label,
                    &format!(
                        "{}  (base {} / eq {:+})",
                        preview.primary[index], preview.base[index], preview.equipment[index]
                    ),
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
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
                texts.push(attributes_labeled_row(
                    label,
                    &preview.derived[index].to_string(),
                    layout.content.min[0],
                    cursor_y,
                    layout.content.width(),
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
    font_size: f32,
    color: [f32; 4],
) -> TextBlock {
    settings_text(
        text,
        font_size,
        color,
        [x, y],
        TextAlignment::Left,
        Some(max_width.max(1.0)),
    )
}

fn attributes_labeled_row(
    label: &str,
    value: &str,
    x: f32,
    y: f32,
    max_width: f32,
) -> TextBlock {
    attributes_row_text(
        &format!("{label}  {value}"),
        x,
        y,
        max_width,
        ATTRIBUTES_BODY_FONT_SIZE_UNITS,
        ATTRIBUTES_LABEL_COLOR,
    )
}


// --- skills window (ui_panel.rs:2539-2881) ---
const SKILLS_WINDOW_WIDTH_UNITS: f32 = 320.0;
const SKILLS_WINDOW_HEIGHT_UNITS: f32 = 360.0;
const SKILLS_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [-92.0, -20.0];
const SKILLS_CONTENT_PAD_UNITS: f32 = 10.0;
const SKILLS_SECTION_GAP_UNITS: f32 = 10.0;
const SKILLS_ROW_GAP_UNITS: f32 = 3.0;
const SKILLS_ENTRY_GAP_UNITS: f32 = 12.0;
const SKILLS_FALLBACK_ROW_HEIGHT_UNITS: f32 = 15.0;
const SKILLS_HEADING_HEIGHT_UNITS: f32 = 16.0;
const SKILLS_NAME_FONT_SIZE_UNITS: f32 = 11.5;
const SKILLS_BODY_FONT_SIZE_UNITS: f32 = 10.0;
const SKILLS_STATUS_FONT_SIZE_UNITS: f32 = 9.5;
const SKILLS_DESC_COLOR: [f32; 4] = [0.22, 0.26, 0.32, 1.0];
const SKILLS_STATUS_COLOR: [f32; 4] = [0.12, 0.28, 0.22, 1.0];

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
        let gap = SKILLS_ROW_GAP_UNITS * pixels_per_unit;
        let entry_gap = SKILLS_ENTRY_GAP_UNITS * pixels_per_unit;
        let section_gap = SKILLS_SECTION_GAP_UNITS * pixels_per_unit;
        let heading_h = SKILLS_HEADING_HEIGHT_UNITS * pixels_per_unit;
        let content_width = layout.content.width();
        let content_clip = Some(layout.content);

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
            let block = skills_text_block(
                "No skills available.",
                SKILLS_BODY_FONT_SIZE_UNITS,
                SETTINGS_TEXT_COLOR,
                layout.content.min[0],
                cursor_y,
                content_width,
                content_clip,
            );
            cursor_y += skills_block_height(&block, pixels_per_unit) + section_gap;
            texts.push(block);
        } else {
            for entry in &live.entries {
                if cursor_y >= layout.content.max[1] {
                    break;
                }
                let name = skills_text_block(
                    &format!("{}  [{}]", entry.name, entry.source.label()),
                    SKILLS_NAME_FONT_SIZE_UNITS,
                    SETTINGS_TEXT_COLOR,
                    layout.content.min[0],
                    cursor_y,
                    content_width,
                    content_clip,
                );
                cursor_y += skills_block_height(&name, pixels_per_unit) + gap;
                texts.push(name);

                let description = skills_text_block(
                    &entry.description,
                    SKILLS_BODY_FONT_SIZE_UNITS,
                    SKILLS_DESC_COLOR,
                    layout.content.min[0],
                    cursor_y,
                    content_width,
                    content_clip,
                );
                cursor_y += skills_block_height(&description, pixels_per_unit) + gap;
                texts.push(description);

                let status = skills_text_block(
                    &format!("{}  |  {}", entry.availability, entry.cooldown),
                    SKILLS_STATUS_FONT_SIZE_UNITS,
                    SKILLS_STATUS_COLOR,
                    layout.content.min[0],
                    cursor_y,
                    content_width,
                    content_clip,
                );
                cursor_y += skills_block_height(&status, pixels_per_unit) + entry_gap;
                texts.push(status);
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
                let block = skills_text_block(
                    &line,
                    SKILLS_BODY_FONT_SIZE_UNITS,
                    SETTINGS_TEXT_COLOR,
                    layout.content.min[0],
                    cursor_y,
                    content_width,
                    content_clip,
                );
                cursor_y += skills_block_height(&block, pixels_per_unit) + gap;
                texts.push(block);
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

fn skills_text_block(
    text: &str,
    font_size: f32,
    color: [f32; 4],
    x: f32,
    y: f32,
    max_width: f32,
    clip: Option<ScreenRect>,
) -> TextBlock {
    let mut block = settings_text(
        text,
        font_size,
        color,
        [x, y],
        TextAlignment::Left,
        Some(max_width.max(1.0)),
    );
    block.clip = clip.map(|rect| [rect.min[0], rect.min[1], rect.max[0], rect.max[1]]);
    block
}

fn skills_block_height(block: &TextBlock, pixels_per_unit: f32) -> f32 {
    measure_text(block, pixels_per_unit)
        .map(|metrics| metrics.height.max(1.0))
        .unwrap_or_else(|| SKILLS_FALLBACK_ROW_HEIGHT_UNITS * pixels_per_unit)
}


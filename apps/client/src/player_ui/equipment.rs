// --- equipment window + frame (ui_panel.rs:4361-4848) ---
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


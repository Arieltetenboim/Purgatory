// --- item icon assets (ui_panel.rs:3112-3188) ---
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

// --- currency + inventory tab/slot visual resolvers (ui_panel.rs:3247-3331) ---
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

// --- drag policy types + resolve_drag (ui_panel.rs:4308-4359) ---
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

// --- drag preview + fit_item_icon + tab_rect helpers (ui_panel.rs:4926-5205) ---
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


// --- inventory metrics/assets/window (ui_panel.rs:3333-4306) ---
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

// --- inventory item frame helpers (ui_panel.rs:4850-4924) ---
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


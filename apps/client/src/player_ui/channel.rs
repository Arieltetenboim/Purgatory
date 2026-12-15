// --- player Channel window (Phase 13.1 S2 UI) ---
const CHANNEL_WINDOW_WIDTH_UNITS: f32 = 320.0;
const CHANNEL_WINDOW_HEIGHT_UNITS: f32 = 340.0;
const CHANNEL_INITIAL_CENTER_OFFSET_UNITS: [f32; 2] = [-40.0, -20.0];
const CHANNEL_CONTENT_PAD_UNITS: f32 = 12.0;
const CHANNEL_ROW_HEIGHT_UNITS: f32 = 36.0;
const CHANNEL_ROW_GAP_UNITS: f32 = 4.0;
const CHANNEL_NAME_FONT_SIZE_UNITS: f32 = 11.5;
const CHANNEL_STATUS_FONT_SIZE_UNITS: f32 = 10.0;
const CHANNEL_META_FONT_SIZE_UNITS: f32 = 9.5;
const CHANNEL_BAR_HEIGHT_UNITS: f32 = 6.0;
const CHANNEL_CANCEL_HEIGHT_UNITS: f32 = 28.0;
const CHANNEL_CANCEL_GAP_UNITS: f32 = 8.0;
const CHANNEL_STATUS_AVAILABLE: [f32; 4] = [0.12, 0.42, 0.22, 1.0];
const CHANNEL_STATUS_CURRENT: [f32; 4] = [0.18, 0.32, 0.55, 1.0];
const CHANNEL_STATUS_FULL: [f32; 4] = [0.55, 0.28, 0.12, 1.0];
const CHANNEL_STATUS_UNAVAILABLE: [f32; 4] = [0.40, 0.40, 0.42, 1.0];
const CHANNEL_BAR_TRACK: [f32; 4] = [0.78, 0.80, 0.84, 1.0];
const CHANNEL_ROW_HOVER: [f32; 4] = [0.92, 0.94, 0.97, 0.95];
const CHANNEL_ROW_DISABLED: [f32; 4] = [0.88, 0.89, 0.91, 0.75];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ChannelWindowAction {
    Select(u32),
    Cancel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChannelRowKind {
    Available,
    Current,
    Full,
    Unavailable,
}

impl ChannelRowKind {
    #[cfg(test)]
    fn label(self) -> &'static str {
        match self {
            Self::Available => "Available",
            Self::Current => "Current",
            Self::Full => "Full",
            Self::Unavailable => "Unavailable",
        }
    }

    fn color(self) -> [f32; 4] {
        match self {
            Self::Available => CHANNEL_STATUS_AVAILABLE,
            Self::Current => CHANNEL_STATUS_CURRENT,
            Self::Full => CHANNEL_STATUS_FULL,
            Self::Unavailable => CHANNEL_STATUS_UNAVAILABLE,
        }
    }

    fn selectable(self) -> bool {
        matches!(self, Self::Available)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChannelWindowLiveData {
    pub(crate) membership: Option<u32>,
    pub(crate) transferring_to: Option<u32>,
    pub(crate) directory: Option<purgatory_protocol::ChannelDirectory>,
    pub(crate) loading: bool,
    pub(crate) timed_out: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ChannelWindow {
    chrome: ProofPanelWindow,
    scroll_rows: u32,
    pressed_row: Option<u32>,
    pressed_cancel: bool,
    completed_action: Option<ChannelWindowAction>,
    opened_at: Option<std::time::Instant>,
}

pub(crate) struct ChannelWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) rects: Vec<UiRect>,
    pub(crate) texts: Vec<TextBlock>,
}

struct ChannelLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    content: ScreenRect,
    cancel_button: ScreenRect,
    rows: Vec<(u32, ScreenRect, ChannelRowKind)>,
}

impl Default for ChannelWindow {
    fn default() -> Self {
        Self {
            chrome: ProofPanelWindow::with_size_and_center_offset(
                [CHANNEL_WINDOW_WIDTH_UNITS, CHANNEL_WINDOW_HEIGHT_UNITS],
                CHANNEL_INITIAL_CENTER_OFFSET_UNITS,
            ),
            scroll_rows: 0,
            pressed_row: None,
            pressed_cancel: false,
            completed_action: None,
            opened_at: None,
        }
    }
}

impl ChannelWindow {
    pub(crate) fn open(&mut self) {
        self.scroll_rows = 0;
        self.pressed_row = None;
        self.pressed_cancel = false;
        self.completed_action = None;
        self.opened_at = Some(std::time::Instant::now());
        self.chrome.open();
    }

    pub(crate) fn close(&mut self) {
        self.pressed_row = None;
        self.pressed_cancel = false;
        self.completed_action = None;
        self.opened_at = None;
        self.chrome.close();
    }

    /// True when the window has been open long enough without a directory.
    pub(crate) fn directory_wait_timed_out(&self) -> bool {
        self.opened_at
            .is_some_and(|at| at.elapsed() > std::time::Duration::from_secs(4))
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    pub(crate) fn take_action(&mut self) -> Option<ChannelWindowAction> {
        self.completed_action.take()
    }

    fn classify_row(
        row: &purgatory_protocol::ChannelDirectoryRow,
        membership: Option<u32>,
    ) -> ChannelRowKind {
        if membership == Some(row.id) {
            return ChannelRowKind::Current;
        }
        match row.status {
            purgatory_protocol::ChannelDirectoryRowStatus::Up => ChannelRowKind::Available,
            purgatory_protocol::ChannelDirectoryRowStatus::Full => ChannelRowKind::Full,
            purgatory_protocol::ChannelDirectoryRowStatus::Down => ChannelRowKind::Unavailable,
        }
    }

    fn layout(
        &mut self,
        live: &ChannelWindowLiveData,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<ChannelLayout>, String> {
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
        let pad = CHANNEL_CONTENT_PAD_UNITS * pixels_per_unit;
        let cancel_h = CHANNEL_CANCEL_HEIGHT_UNITS * pixels_per_unit;
        let cancel_gap = CHANNEL_CANCEL_GAP_UNITS * pixels_per_unit;
        let cancel_button = ScreenRect {
            min: [
                window.min[0] + pad,
                window.max[1] - pad - cancel_h,
            ],
            max: [window.max[0] - pad, window.max[1] - pad],
        };
        let content = ScreenRect {
            min: [window.min[0] + pad, header.max[1] + pad * 0.5],
            max: [
                window.max[0] - pad,
                cancel_button.min[1] - cancel_gap,
            ],
        };

        let mut rows = Vec::new();
        if let Some(directory) = live.directory.as_ref()
            && directory.availability != purgatory_protocol::ChannelDirectoryAvailability::Unavailable
        {
            let row_h = CHANNEL_ROW_HEIGHT_UNITS * pixels_per_unit;
            let row_gap = CHANNEL_ROW_GAP_UNITS * pixels_per_unit;
            let selectable_others = directory
                .channels
                .iter()
                .any(|row| Self::classify_row(row, live.membership).selectable());
            let banner_h = if !selectable_others {
                (CHANNEL_STATUS_FONT_SIZE_UNITS + 8.0) * pixels_per_unit
            } else if directory.availability
                == purgatory_protocol::ChannelDirectoryAvailability::Stale
            {
                (CHANNEL_STATUS_FONT_SIZE_UNITS + 6.0) * pixels_per_unit
            } else {
                0.0
            };
            let list_top = content.min[1] + banner_h;
            let list_height = (content.max[1] - list_top).max(0.0);
            let visible = ((list_height + row_gap) / (row_h + row_gap))
                .floor()
                .max(1.0) as usize;
            let total = directory.channels.len();
            let max_scroll = total.saturating_sub(visible) as u32;
            if self.scroll_rows > max_scroll {
                self.scroll_rows = max_scroll;
            }
            let start = self.scroll_rows as usize;
            let end = (start + visible).min(total);
            let mut y = list_top;
            for row in &directory.channels[start..end] {
                let kind = Self::classify_row(row, live.membership);
                let bounds = ScreenRect {
                    min: [content.min[0], y],
                    max: [content.max[0], y + row_h],
                };
                rows.push((row.id, bounds, kind));
                y += row_h + row_gap;
            }
        }

        Ok(Some(ChannelLayout {
            window,
            header,
            close_button,
            content,
            cancel_button,
            rows,
        }))
    }

    pub(crate) fn frame(
        &mut self,
        assets: &SettingsV2Assets,
        live: &ChannelWindowLiveData,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<ChannelWindowFrame>, String> {
        let Some(layout) = self.layout(live, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        let mut skin_quads = Vec::new();
        let mut rects = Vec::new();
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
        let mut texts = vec![channel_title(&layout, live.membership, pixels_per_unit)];
        let close_texture = match self.chrome.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);

        let content_width = layout.content.width().max(1.0);
        if live.transferring_to.is_some() {
            texts.push(channel_body_text(
                "Changing channel...",
                layout.content.min[0],
                layout.content.min[1],
                content_width,
                SETTINGS_TEXT_COLOR,
                CHANNEL_NAME_FONT_SIZE_UNITS,
            ));
        } else if live.timed_out && live.directory.is_none() {
            texts.push(channel_body_text(
                "Channel list timed out. Close and reopen to retry.",
                layout.content.min[0],
                layout.content.min[1],
                content_width,
                SETTINGS_TEXT_COLOR,
                CHANNEL_NAME_FONT_SIZE_UNITS,
            ));
        } else if live.loading && live.directory.is_none() {
            texts.push(channel_body_text(
                "Loading channels...",
                layout.content.min[0],
                layout.content.min[1],
                content_width,
                SETTINGS_TEXT_COLOR,
                CHANNEL_NAME_FONT_SIZE_UNITS,
            ));
        } else if live
            .directory
            .as_ref()
            .is_some_and(|d| d.availability == purgatory_protocol::ChannelDirectoryAvailability::Unavailable)
        {
            texts.push(channel_body_text(
                "Channel list is unavailable right now.",
                layout.content.min[0],
                layout.content.min[1],
                content_width,
                SETTINGS_TEXT_COLOR,
                CHANNEL_NAME_FONT_SIZE_UNITS,
            ));
        } else if let Some(directory) = live.directory.as_ref() {
            if directory.availability == purgatory_protocol::ChannelDirectoryAvailability::Stale {
                texts.push(channel_body_text(
                    "Directory may be out of date.",
                    layout.content.min[0],
                    layout.content.min[1],
                    content_width,
                    SETTINGS_DISABLED_TEXT_COLOR,
                    CHANNEL_STATUS_FONT_SIZE_UNITS,
                ));
            }
            let selectable_others = directory
                .channels
                .iter()
                .any(|row| Self::classify_row(row, live.membership).selectable());
            if !selectable_others {
                // Banner occupies reserved space above rows (see layout).
                texts.push(channel_body_text(
                    "No other channel is currently available.",
                    layout.content.min[0],
                    layout.content.min[1],
                    content_width,
                    SETTINGS_TEXT_COLOR,
                    CHANNEL_STATUS_FONT_SIZE_UNITS,
                ));
            }
            for (id, bounds, kind) in &layout.rows {
                let row = directory
                    .channels
                    .iter()
                    .find(|row| row.id == *id)
                    .expect("layout row must exist in directory");
                let hovered = cursor.is_some_and(|c| bounds.contains(c));
                let selectable = kind.selectable() && live.transferring_to.is_none();
                if selectable && hovered {
                    rects.push(UiRect {
                        min: bounds.min,
                        max: bounds.max,
                        color: CHANNEL_ROW_HOVER,
                    });
                } else if !selectable {
                    rects.push(UiRect {
                        min: bounds.min,
                        max: bounds.max,
                        color: CHANNEL_ROW_DISABLED,
                    });
                }
                let name_y = bounds.min[1] + 4.0 * pixels_per_unit;
                let players = if row.capacity == 0 && row.players == 0 {
                    None
                } else {
                    Some(row.players)
                };
                let capacity = if row.capacity == 0 {
                    None
                } else {
                    Some(row.capacity)
                };
                let status = crate::channel_occupancy::busy_label(
                    row.status,
                    row.players,
                    row.capacity,
                    *kind == ChannelRowKind::Current,
                );
                texts.push(channel_body_text(
                    &row.name,
                    bounds.min[0] + 6.0 * pixels_per_unit,
                    name_y,
                    content_width * 0.55,
                    SETTINGS_TEXT_COLOR,
                    CHANNEL_NAME_FONT_SIZE_UNITS,
                ));
                texts.push(channel_body_text(
                    status,
                    bounds.min[0] + content_width * 0.58,
                    name_y,
                    content_width * 0.4,
                    kind.color(),
                    CHANNEL_STATUS_FONT_SIZE_UNITS,
                ));
                let pop = crate::channel_occupancy::population_label(players, capacity);
                let meta_y = name_y + CHANNEL_NAME_FONT_SIZE_UNITS * pixels_per_unit + 2.0;
                texts.push(channel_body_text(
                    &pop,
                    bounds.min[0] + 6.0 * pixels_per_unit,
                    meta_y,
                    content_width * 0.35,
                    SETTINGS_DISABLED_TEXT_COLOR,
                    CHANNEL_META_FONT_SIZE_UNITS,
                ));
                let bar_x = bounds.min[0] + content_width * 0.40;
                let bar_w = content_width * 0.55;
                let bar_y = meta_y + 2.0 * pixels_per_unit;
                let bar_h = CHANNEL_BAR_HEIGHT_UNITS * pixels_per_unit;
                rects.push(UiRect {
                    min: [bar_x, bar_y],
                    max: [bar_x + bar_w, bar_y + bar_h],
                    color: CHANNEL_BAR_TRACK,
                });
                let occupancy = crate::channel_occupancy::occupancy_bar(players, capacity);
                if occupancy.known && occupancy.fill > 0.0 {
                    rects.push(UiRect {
                        min: [bar_x, bar_y],
                        max: [bar_x + bar_w * occupancy.fill, bar_y + bar_h],
                        color: occupancy.color,
                    });
                }
            }
        } else {
            texts.push(channel_body_text(
                "Channel list is unavailable right now.",
                layout.content.min[0],
                layout.content.min[1],
                content_width,
                SETTINGS_TEXT_COLOR,
                CHANNEL_NAME_FONT_SIZE_UNITS,
            ));
        }

        let cancel_enabled = live.transferring_to.is_none();
        let cancel_hovered =
            cancel_enabled && cursor.is_some_and(|c| layout.cancel_button.contains(c));
        let cancel_pressed = cancel_hovered && self.pressed_cancel;
        skin_quads.extend(compose_v2_text_button(
            layout.cancel_button,
            settings_v2_button(&assets.buttons, cancel_enabled, cancel_hovered, cancel_pressed),
            pixels_per_unit,
        )?);
        texts.push(button_label_text(
            "Cancel",
            layout.cancel_button,
            SETTINGS_VALUE_FONT_SIZE_UNITS,
            if cancel_enabled {
                SETTINGS_TEXT_COLOR
            } else {
                SETTINGS_DISABLED_TEXT_COLOR
            },
            pixels_per_unit,
        ));

        Ok(Some(ChannelWindowFrame {
            skin_quads,
            rects,
            texts,
        }))
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        live: &ChannelWindowLiveData,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(live, viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        let hit_row = cursor.and_then(|point| {
            layout.rows.iter().find_map(|(id, bounds, kind)| {
                (kind.selectable() && live.transferring_to.is_none() && bounds.contains(point))
                    .then_some(*id)
            })
        });
        let hit_cancel = cursor.is_some_and(|point| {
            live.transferring_to.is_none() && layout.cancel_button.contains(point)
        });
        match state {
            ElementState::Pressed if hit_row.is_some() => {
                self.pressed_row = hit_row;
                self.pressed_cancel = false;
                true
            }
            ElementState::Pressed if hit_cancel => {
                self.pressed_cancel = true;
                self.pressed_row = None;
                true
            }
            ElementState::Released if self.pressed_row.is_some() || self.pressed_cancel => {
                let pressed_row = self.pressed_row.take();
                let pressed_cancel = self.pressed_cancel;
                self.pressed_cancel = false;
                if pressed_cancel && hit_cancel {
                    self.completed_action = Some(ChannelWindowAction::Cancel);
                } else if pressed_row.is_some() && pressed_row == hit_row {
                    self.completed_action =
                        pressed_row.map(ChannelWindowAction::Select);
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
        live: &ChannelWindowLiveData,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        self.layout(live, viewport, pixels_per_unit)
            .ok()
            .flatten()
            .is_some_and(|layout| layout.window.contains(cursor))
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.pressed_row = None;
        self.pressed_cancel = false;
        self.chrome.cancel_pointer_interaction();
    }

    pub(crate) fn scroll(&mut self, delta_rows: i32) {
        if delta_rows == 0 {
            return;
        }
        if delta_rows > 0 {
            self.scroll_rows = self.scroll_rows.saturating_add(delta_rows as u32);
        } else {
            self.scroll_rows = self.scroll_rows.saturating_sub((-delta_rows) as u32);
        }
    }
}

fn channel_title(
    layout: &ChannelLayout,
    membership: Option<u32>,
    pixels_per_unit: f32,
) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.header.min[0] + CHANNEL_CONTENT_PAD_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    let title = match membership {
        Some(channel) => format!("CHANNELS — CH. {channel}"),
        None => "CHANNELS".to_owned(),
    };
    TextBlock {
        content: TextContent(title),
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

fn channel_body_text(
    text: &str,
    x: f32,
    y: f32,
    max_width: f32,
    color: [f32; 4],
    font_size: f32,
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

#[cfg(test)]
fn channel_row_kind_for_tests(
    status: purgatory_protocol::ChannelDirectoryRowStatus,
    row_id: u32,
    membership: Option<u32>,
) -> ChannelRowKind {
    let row = purgatory_protocol::ChannelDirectoryRow {
        id: row_id,
        name: format!("Channel {row_id}"),
        players: 0,
        capacity: 64,
        status,
    };
    ChannelWindow::classify_row(&row, membership)
}

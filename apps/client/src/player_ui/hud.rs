// --- gameplay HUD (ui_panel.rs:1650-2126) ---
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


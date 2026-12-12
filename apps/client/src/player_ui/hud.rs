// --- gameplay HUD ---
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

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct GameplayHud {
    pressed: Option<GameplayHudAction>,
    hp_meter: ResourceMeterAnimator,
    hp_identity: Option<String>,
}

pub(crate) struct GameplayHudFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
    button_hits: Vec<(GameplayHudAction, ScreenRect, bool)>,
}

impl GameplayHud {
    pub(crate) fn tick_hp(
        &mut self,
        character_name: Option<&str>,
        health: Option<(f32, f32)>,
        dt: Duration,
    ) {
        let identity = character_name.map(str::to_owned);
        if identity != self.hp_identity {
            self.hp_identity = identity;
            match health {
                Some((current, max)) => self.hp_meter.reset(current, max),
                None => self.hp_meter.clear(),
            }
            return;
        }
        match health {
            Some((current, max)) => {
                self.hp_meter.set_authoritative(current, max);
                self.hp_meter.tick(dt);
            }
            None => self.hp_meter.clear(),
        }
    }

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

        let identity_width = content.width() * HUD_IDENTITY_FRACTION;
        let meter_width = content.width() * HUD_METER_FRACTION;
        let buttons_width = (content.width()
            - identity_width
            - meter_width
            - HUD_SECTION_GAP_UNITS * pixels_per_unit * 2.0)
            .max(HUD_BUTTON_MIN_WIDTH_UNITS * pixels_per_unit);

        let identity = ScreenRect {
            min: content.min,
            max: [content.min[0] + identity_width, content.max[1]],
        };
        let meters = ScreenRect {
            min: [
                identity.max[0] + HUD_SECTION_GAP_UNITS * pixels_per_unit,
                content.min[1],
            ],
            max: [
                identity.max[0] + HUD_SECTION_GAP_UNITS * pixels_per_unit + meter_width,
                content.max[1],
            ],
        };
        let buttons_bounds = ScreenRect {
            min: [
                meters.max[0] + HUD_SECTION_GAP_UNITS * pixels_per_unit,
                content.min[1],
            ],
            max: [
                meters.max[0] + HUD_SECTION_GAP_UNITS * pixels_per_unit + buttons_width,
                content.max[1],
            ],
        };

        let live_name = live.character_name.unwrap_or("Adventurer");
        texts.push(hud_text(
            live_name,
            HUD_TITLE_FONT_SIZE_UNITS,
            HUD_TEXT_COLOR,
            [
                identity.min[0],
                identity.min[1]
                    + ((identity.height() * 0.5 - HUD_TITLE_FONT_SIZE_UNITS * pixels_per_unit)
                        .max(0.0)),
            ],
            TextAlignment::Left,
            Some(identity.width().max(1.0)),
        ));
        let world_text = match live.map_name {
            Some(map) => format!("Ch {} · {map}", live.channel + 1),
            None => format!("Ch {}", live.channel + 1),
        };
        texts.push(hud_text(
            &world_text,
            HUD_BODY_FONT_SIZE_UNITS,
            HUD_MUTED_TEXT_COLOR,
            [
                identity.min[0],
                identity.min[1]
                    + identity.height() * 0.5
                    + HUD_BAR_GAP_UNITS * 0.25 * pixels_per_unit,
            ],
            TextAlignment::Left,
            Some(identity.width().max(1.0)),
        ));
        if let Some(preview) = preview {
            texts.push(hud_text(
                &format!("Lv.{} {}", preview.level, preview.profession),
                HUD_BODY_FONT_SIZE_UNITS,
                HUD_MUTED_TEXT_COLOR,
                [
                    identity.min[0],
                    identity.max[1] - HUD_BODY_FONT_SIZE_UNITS * pixels_per_unit,
                ],
                TextAlignment::Left,
                Some(identity.width().max(1.0)),
            ));
        }

        let live_bar_height = HUD_BAR_HEIGHT_UNITS * pixels_per_unit;
        let meter_rows: usize = if preview.is_some() { 3 } else { 1 };
        let meter_gap = HUD_BAR_GAP_UNITS * pixels_per_unit;
        let meter_total_height =
            live_bar_height * meter_rows as f32 + meter_gap * (meter_rows.saturating_sub(1)) as f32;
        let mut meter_y = (meters.min[1] + (meters.height() - meter_total_height).max(0.0) * 0.5)
            .max(meters.min[1]);
        if let Some((current, max)) = live.health {
            let visual = self
                .hp_meter
                .numeric()
                .map(|_| self.hp_meter.visual_current())
                .unwrap_or(current);
            let trail = self.hp_meter.trail_current();
            hud_meter(
                &mut skin_quads,
                &mut texts,
                &assets.status_track,
                &assets.status_hp,
                None,
                Some([0.85, 0.55, 0.28, 0.85]),
                "HP",
                current,
                max,
                visual,
                trail,
                meters.min[0],
                meter_y,
                meters.width(),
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
                None,
                "MP",
                preview.mp.0,
                preview.mp.1,
                preview.mp.0,
                None,
                meters.min[0],
                meter_y,
                meters.width(),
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
                None,
                "XP",
                preview.xp.0 as f32,
                preview.xp.1 as f32,
                preview.xp.0 as f32,
                None,
                meters.min[0],
                meter_y,
                meters.width(),
                live_bar_height,
                pixels_per_unit,
            )?;
        }

        let mut buttons = Vec::new();
        if live.attributes_enabled || preview.is_some() {
            buttons.push((
                GameplayHudAction::OpenAttributes,
                "Attrs",
                live.attributes_enabled,
            ));
        }
        if live.skills_enabled || preview.is_some() {
            buttons.push((GameplayHudAction::OpenSkills, "Skills", live.skills_enabled));
        }
        buttons.push((GameplayHudAction::OpenInventory, "Items", true));
        buttons.push((GameplayHudAction::OpenEquipment, "Gear", true));
        buttons.push((GameplayHudAction::OpenSettings, "Menu", true));

        let buttons_height = HUD_BUTTON_HEIGHT_UNITS * pixels_per_unit;
        let buttons_top = buttons_bounds.min[1]
            + ((buttons_bounds.height() - buttons_height).max(0.0) * 0.5);
        let gap_count = buttons.len().saturating_sub(1) as f32;
        let button_width = ((buttons_bounds.width()
            - HUD_BUTTON_GAP_UNITS * pixels_per_unit * gap_count)
            / buttons.len() as f32)
            .max(HUD_BUTTON_MIN_WIDTH_UNITS * pixels_per_unit * 0.75);
        let total_width = button_width * buttons.len() as f32
            + HUD_BUTTON_GAP_UNITS * pixels_per_unit * gap_count;
        let mut button_x =
            buttons_bounds.min[0] + ((buttons_bounds.width() - total_width).max(0.0) * 0.5);
        for (action, label, enabled) in buttons {
            let hit = ScreenRect {
                min: [button_x, buttons_top],
                max: [button_x + button_width, buttons_top + buttons_height],
            };
            let hovered = cursor.is_some_and(|cursor| hit.contains(cursor));
            let pressed = self.pressed == Some(action) && hovered;
            skin_quads.extend(compose_v2_text_button(
                hit,
                settings_v2_button(&assets.buttons, enabled, hovered, pressed),
                pixels_per_unit,
            )?);
            let color = if enabled {
                HUD_BUTTON_TEXT_COLOR
            } else {
                HUD_DISABLED_TEXT_COLOR
            };
            let content_bounds = button_content_bounds(hit, pixels_per_unit);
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
            button_hits.push((action, hit, enabled));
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

/// Logical HUD height used for layout and camera bottom safe-area.
#[must_use]
pub(crate) fn gameplay_hud_height_units(preview: bool) -> f32 {
    HUD_HEIGHT_UNITS
        + if preview {
            HUD_PREVIEW_EXTRA_HEIGHT_UNITS
        } else {
            0.0
        }
}

/// Convert the persistent HUD strip into world units for camera containment.
#[must_use]
pub(crate) fn gameplay_hud_bottom_safe_world(
    viewport_height_world: f32,
    surface_height_px: u32,
    pixels_per_unit: f32,
    preview: bool,
) -> f32 {
    if surface_height_px == 0
        || !viewport_height_world.is_finite()
        || viewport_height_world <= 0.0
        || !pixels_per_unit.is_finite()
        || pixels_per_unit <= 0.0
    {
        return 0.0;
    }
    let hud_px = gameplay_hud_height_units(preview) * pixels_per_unit;
    hud_px * viewport_height_world / surface_height_px as f32
}

fn gameplay_hud_bounds(
    viewport: PixelViewport,
    pixels_per_unit: f32,
    preview: bool,
) -> Result<ScreenRect, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let side = HUD_SIDE_INSET_UNITS * pixels_per_unit;
    let width = (viewport.width as f32 - side * 2.0).max(1.0);
    let height = gameplay_hud_height_units(preview) * pixels_per_unit;
    let min_x = viewport.x as f32 + side;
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
    fill_tint: Option<[f32; 4]>,
    trail_tint: Option<[f32; 4]>,
    label: &str,
    numeric_current: f32,
    max: f32,
    visual_current: f32,
    trail_current: Option<f32>,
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
    if let Some(trail) = trail_current
        && let Some(trail_bounds) = hud_meter_fill_bounds(track_bounds, trail, max)
    {
        let mut trail_quads = compose_nine_slice_with_borders(
            trail_bounds.min,
            [
                trail_bounds.width() / pixels_per_unit,
                trail_bounds.height() / pixels_per_unit,
            ],
            pixels_per_unit,
            fill.texture,
            fill.size_px,
            fill.slice_ltrb,
            HUD_FILL_BORDER_UNITS,
        )?;
        if let Some(tint) = trail_tint {
            for quad in &mut trail_quads {
                quad.tint = tint;
            }
        }
        skin_quads.extend(trail_quads);
    }
    if let Some(fill_bounds) = hud_meter_fill_bounds(track_bounds, visual_current, max) {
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
        if let Some(tint) = fill_tint {
            for quad in &mut fill_quads {
                quad.tint = tint;
            }
        }
        skin_quads.extend(fill_quads);
    }
    let value = hud_meter_value_text(label, numeric_current, max);
    texts.push(settings_text(
        &value,
        HUD_SMALL_FONT_SIZE_UNITS,
        HUD_METER_TEXT_COLOR,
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

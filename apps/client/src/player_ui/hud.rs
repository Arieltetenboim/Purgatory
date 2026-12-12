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
    rail: UiV2NineSlice,
    dark: UiV2NineSlice,
    cream: UiV2NineSlice,
    dark_buttons: [UiV2NineSlice; 4],
    cream_buttons: [UiV2NineSlice; 4],
    track: UiV2NineSlice,
    hp: UiV2NineSlice,
    mp: UiV2NineSlice,
    sta: UiV2NineSlice,
    exp: UiV2NineSlice,
    empty: UiV2NineSlice,
    trail: UiV2NineSlice,
    chat: UiV2NineSlice,
    input: UiV2NineSlice,
    log: UiV2NineSlice,
    key: UiV2NineSlice,
    down: UiV2Image,
    minus: UiV2Image,
    icons_32: [UiV2Image; 5],
    icons_64: [UiV2Image; 5],
}

impl GameplayHudAssets {
    pub(crate) fn load(runtime: &mut AssetRuntime) -> Result<Self, String> {
        let catalog = load_ui_v2_catalog(runtime)?;
        let mut loader = ClientAssetLoader::new(runtime);
        let dark_buttons = [
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_dark_normal")?,
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_dark_hover")?,
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_dark_pressed")?,
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_dark_disabled")?,
        ];
        let cream_buttons = [
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_cream_normal")?,
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_cream_hover")?,
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_cream_pressed")?,
            load_ui_v2_nine_slice(&mut loader, &catalog, "hud_cream_disabled")?,
        ];
        let icons_32 = [
            load_ui_v2_image(&mut loader, &catalog, "hud_character_32")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_skills_32")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_inventory_32")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_equipment_32")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_settings_32")?,
        ];
        let icons_64 = [
            load_ui_v2_image(&mut loader, &catalog, "hud_character_64")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_skills_64")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_inventory_64")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_equipment_64")?,
            load_ui_v2_image(&mut loader, &catalog, "hud_settings_64")?,
        ];
        Ok(Self {
            rail: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_rail")?,
            dark: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_dark")?,
            cream: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_cream")?,
            dark_buttons,
            cream_buttons,
            track: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_track")?,
            hp: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_hp")?,
            mp: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_mp")?,
            sta: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_sta")?,
            exp: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_exp")?,
            empty: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_empty")?,
            trail: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_trail")?,
            chat: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_chat")?,
            input: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_input")?,
            log: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_log")?,
            key: load_ui_v2_nine_slice(&mut loader, &catalog, "hud_key")?,
            down: load_ui_v2_image(&mut loader, &catalog, "hud_down")?,
            minus: load_ui_v2_image(&mut loader, &catalog, "hud_minus")?,
            icons_32,
            icons_64,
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
        let mut skin_quads = Vec::new();
        let mut texts = Vec::new();
        let mut button_hits = Vec::new();
        let s = pixels_per_unit;
        let rail = ScreenRect {
            min: [
                bounds.min[0],
                bounds.max[1] - HUD_HEIGHT_UNITS * s,
            ],
            max: bounds.max,
        };
        push_hud_nine(
            &mut skin_quads,
            rail,
            &assets.rail,
            HUD_RAIL_BORDER_UNITS,
            s,
        )?;

        if preview.is_some() {
            push_hud_preview_chrome(
                &mut skin_quads,
                &mut texts,
                assets,
                bounds,
                rail,
                s,
            )?;
        }

        let identity_x = rail.min[0] + 6.0 * s;
        let identity_y = rail.min[1] + HUD_RAIL_INSET_UNITS * s;
        let mut cursor_x = identity_x;
        if let Some(preview) = preview {
            let level = ScreenRect {
                min: [cursor_x, identity_y],
                max: [
                    cursor_x + HUD_LEVEL_WIDTH_UNITS * s,
                    identity_y + HUD_LEVEL_HEIGHT_UNITS * s,
                ],
            };
            skin_quads.push(compose_stretched_quad(
                level,
                assets.dark_buttons[0].texture,
            )?);
            texts.push(hud_text(
                "LV.",
                HUD_LEVEL_FONT_SIZE_UNITS,
                HUD_TEXT_COLOR,
                [level.min[0] + 11.0 * s, level.min[1] + 15.0 * s],
                TextAlignment::Left,
                Some(36.0 * s),
            ));
            texts.push(hud_text(
                &preview.level.to_string(),
                HUD_LEVEL_VALUE_FONT_SIZE_UNITS,
                HUD_LEVEL_VALUE_COLOR,
                [level.min[0] + 44.0 * s, level.min[1] + 12.0 * s],
                TextAlignment::Left,
                Some(36.0 * s),
            ));
            cursor_x = level.max[0] + 3.0 * s;
        }

        let identity_width = if preview.is_some() {
            HUD_IDENTITY_WIDTH_UNITS * s
        } else {
            (HUD_LEVEL_WIDTH_UNITS + 3.0 + HUD_IDENTITY_WIDTH_UNITS) * s
        };
        let identity = ScreenRect {
            min: [cursor_x, identity_y],
            max: [
                cursor_x + identity_width,
                identity_y + HUD_IDENTITY_HEIGHT_UNITS * s,
            ],
        };
        skin_quads.push(compose_stretched_quad(identity, assets.cream.texture)?);
        let live_name = live.character_name.unwrap_or("Adventurer");
        if let Some(preview) = preview {
            texts.push(hud_text(
                preview.profession,
                HUD_BODY_FONT_SIZE_UNITS,
                HUD_INK_TEXT_COLOR,
                [identity.min[0] + 16.0 * s, identity.min[1] + 8.0 * s],
                TextAlignment::Left,
                Some(identity.width() - 24.0 * s),
            ));
            texts.push(hud_text(
                live_name,
                HUD_TITLE_FONT_SIZE_UNITS,
                HUD_INK_TEXT_COLOR,
                [identity.min[0] + 16.0 * s, identity.min[1] + 22.0 * s],
                TextAlignment::Left,
                Some(identity.width() - 24.0 * s),
            ));
        } else {
            texts.push(hud_text(
                live_name,
                HUD_TITLE_FONT_SIZE_UNITS,
                HUD_INK_TEXT_COLOR,
                [identity.min[0] + 16.0 * s, identity.min[1] + 8.0 * s],
                TextAlignment::Left,
                Some(identity.width() - 24.0 * s),
            ));
            let world_text = match live.map_name {
                Some(map) => format!("Ch {} · {map}", live.channel + 1),
                None => format!("Ch {}", live.channel + 1),
            };
            texts.push(hud_text(
                &world_text,
                HUD_BODY_FONT_SIZE_UNITS,
                HUD_INK_TEXT_COLOR,
                [identity.min[0] + 16.0 * s, identity.min[1] + 22.0 * s],
                TextAlignment::Left,
                Some(identity.width() - 24.0 * s),
            ));
        }

        let meters_x = identity.max[0] + 10.0 * s;
        let meter_y = rail.min[1] + 23.0 * s;
        let meter_width = HUD_METER_WIDTH_UNITS * s;
        let meter_step = (HUD_METER_WIDTH_UNITS + HUD_METER_GAP_X_UNITS) * s;
        if let Some((current, max)) = live.health {
            let visual = self
                .hp_meter
                .numeric()
                .map(|_| self.hp_meter.visual_current())
                .unwrap_or(current);
            let trail = self.hp_meter.trail_current();
            hud_segmented_meter(
                &mut skin_quads,
                &mut texts,
                &assets.track,
                &assets.empty,
                &assets.hp,
                Some(&assets.trail),
                "HP",
                &hud_meter_count_text(current, max),
                max,
                visual,
                trail,
                meters_x,
                meter_y,
                meter_width,
                s,
            )?;
        }
        if let Some(preview) = preview {
            let meters = [
                (
                    "MP",
                    hud_meter_count_text(preview.mp.0, preview.mp.1),
                    preview.mp.0,
                    preview.mp.1,
                    &assets.mp,
                ),
                (
                    "STA",
                    hud_meter_count_text(preview.stamina.0, preview.stamina.1),
                    preview.stamina.0,
                    preview.stamina.1,
                    &assets.sta,
                ),
                (
                    "EXP",
                    format!("{:.2}%", xp_percent(preview.xp.0, preview.xp.1)),
                    preview.xp.0 as f32,
                    preview.xp.1.max(1) as f32,
                    &assets.exp,
                ),
            ];
            for (index, (label, count, current, max, fill)) in meters.into_iter().enumerate() {
                hud_segmented_meter(
                    &mut skin_quads,
                    &mut texts,
                    &assets.track,
                    &assets.empty,
                    fill,
                    None,
                    label,
                    &count,
                    max,
                    current,
                    None,
                    meters_x + meter_step * (index as f32 + 1.0),
                    meter_y,
                    meter_width,
                    s,
                )?;
            }
        }

        let launchers = launcher_defs(live, preview.is_some());
        let icon_band_y = if preview.is_some() {
            rail.min[1] - HUD_CHAT_HEIGHT_UNITS * s + 1.0 * s
        } else {
            rail.min[1] + ((rail.height() - HUD_ICON_CHROME_HEIGHT_UNITS * s) * 0.5).max(0.0)
        };
        // Production: right edge of the status rail. Preview: kit x=1084 @ 1280.
        let mut icon_x = if preview.is_some() {
            rail.max[0] - 196.0 * s
        } else {
            let icons_total = launchers.len() as f32 * HUD_ICON_CHROME_WIDTH_UNITS * s
                + launchers.len().saturating_sub(1) as f32 * HUD_ICON_GAP_UNITS * s;
            rail.max[0] - 6.0 * s - icons_total
        };
        let use_64 = s >= 1.5;
        for (action, enabled, label, shortcut, icon_index) in launchers {
            let hit = ScreenRect {
                min: [icon_x, icon_band_y],
                max: [
                    icon_x + HUD_ICON_CHROME_WIDTH_UNITS * s,
                    icon_band_y + HUD_ICON_CHROME_HEIGHT_UNITS * s,
                ],
            };
            let hovered = cursor.is_some_and(|cursor| hit.contains(cursor));
            let pressed = self.pressed == Some(action) && hovered;
            let chrome = settings_v2_button(&assets.dark_buttons, enabled, hovered, pressed);
            // Prefer a single stretched chrome quad: destination is near source size.
            skin_quads.push(compose_stretched_quad(hit, chrome.texture)?);
            let icon = if use_64 {
                assets.icons_64[icon_index]
            } else {
                assets.icons_32[icon_index]
            };
            let icon_bounds = ScreenRect {
                min: [
                    hit.min[0] + HUD_ICON_INSET_UNITS * s,
                    hit.min[1] + (hit.height() - HUD_ICON_SIZE_UNITS * s) * 0.5,
                ],
                max: [
                    hit.min[0] + HUD_ICON_INSET_UNITS * s + HUD_ICON_SIZE_UNITS * s,
                    hit.min[1]
                        + (hit.height() - HUD_ICON_SIZE_UNITS * s) * 0.5
                        + HUD_ICON_SIZE_UNITS * s,
                ],
            };
            skin_quads.push(compose_stretched_quad(icon_bounds, icon.texture)?);
            if hovered {
                let tip = match shortcut {
                    Some(key) => format!("{label} ({key})"),
                    None => label.to_owned(),
                };
                texts.push(hud_text(
                    &tip,
                    HUD_SMALL_FONT_SIZE_UNITS,
                    HUD_TEXT_COLOR,
                    [
                        (hit.min[0] + hit.max[0]) * 0.5,
                        hit.min[1] - 18.0 * s,
                    ],
                    TextAlignment::Center,
                    Some(160.0 * s),
                ));
            }
            button_hits.push((action, hit, enabled));
            icon_x += (HUD_ICON_CHROME_WIDTH_UNITS + HUD_ICON_GAP_UNITS) * s;
        }

        if preview.is_some() {
            // Visual-only MENU / SHORTCUT examples — no hit targets.
            let menu = ScreenRect {
                min: [rail.max[0] - (6.0 + 120.0 + 4.0 + 96.0) * s, identity_y],
                max: [
                    rail.max[0] - (6.0 + 120.0 + 4.0) * s,
                    identity_y + HUD_LEVEL_HEIGHT_UNITS * s,
                ],
            };
            let shortcut = ScreenRect {
                min: [rail.max[0] - (6.0 + 120.0) * s, identity_y],
                max: [rail.max[0] - 6.0 * s, identity_y + HUD_LEVEL_HEIGHT_UNITS * s],
            };
            skin_quads.push(compose_stretched_quad(
                menu,
                assets.cream_buttons[0].texture,
            )?);
            skin_quads.push(compose_stretched_quad(
                shortcut,
                assets.cream_buttons[0].texture,
            )?);
            texts.push(hud_text(
                "MENU",
                HUD_TITLE_FONT_SIZE_UNITS,
                HUD_INK_TEXT_COLOR,
                [
                    (menu.min[0] + menu.max[0]) * 0.5,
                    menu.min[1] + 12.0 * s,
                ],
                TextAlignment::Center,
                Some(menu.width()),
            ));
            texts.push(hud_text(
                "SHORTCUT",
                HUD_BODY_FONT_SIZE_UNITS,
                HUD_INK_TEXT_COLOR,
                [
                    (shortcut.min[0] + shortcut.max[0]) * 0.5,
                    shortcut.min[1] + 13.0 * s,
                ],
                TextAlignment::Center,
                Some(shortcut.width()),
            ));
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

fn launcher_defs(
    live: GameplayHudLiveData<'_>,
    preview: bool,
) -> Vec<(GameplayHudAction, bool, &'static str, Option<&'static str>, usize)> {
    let mut launchers = Vec::new();
    if live.attributes_enabled || preview {
        launchers.push((
            GameplayHudAction::OpenAttributes,
            live.attributes_enabled || preview,
            "Attributes",
            Some("C"),
            0,
        ));
    }
    if live.skills_enabled || preview {
        launchers.push((
            GameplayHudAction::OpenSkills,
            live.skills_enabled || preview,
            "Skills",
            Some("K"),
            1,
        ));
    }
    launchers.push((
        GameplayHudAction::OpenInventory,
        true,
        "Inventory",
        Some("I"),
        2,
    ));
    launchers.push((
        GameplayHudAction::OpenEquipment,
        true,
        "Equipment",
        Some("O"),
        3,
    ));
    launchers.push((
        GameplayHudAction::OpenSettings,
        true,
        "Settings",
        None,
        4,
    ));
    launchers
}

fn push_hud_preview_chrome(
    skin_quads: &mut Vec<UiTexturedQuad>,
    texts: &mut Vec<TextBlock>,
    assets: &GameplayHudAssets,
    bounds: ScreenRect,
    rail: ScreenRect,
    s: f32,
) -> Result<(), String> {
    let chat = ScreenRect {
        min: [bounds.min[0], rail.min[1] - HUD_CHAT_HEIGHT_UNITS * s],
        max: [bounds.max[0], rail.min[1]],
    };
    push_hud_nine(skin_quads, chat, &assets.chat, HUD_CHAT_BORDER_UNITS, s)?;

    let channel = ScreenRect {
        min: [chat.min[0] + 5.0 * s, chat.min[1] + 3.0 * s],
        max: [chat.min[0] + 89.0 * s, chat.min[1] + 32.0 * s],
    };
    skin_quads.push(compose_stretched_quad(
        channel,
        assets.cream_buttons[0].texture,
    )?);
    texts.push(hud_text(
        "Local",
        HUD_BODY_FONT_SIZE_UNITS,
        HUD_INK_TEXT_COLOR,
        [channel.min[0] + 17.0 * s, channel.min[1] + 8.0 * s],
        TextAlignment::Left,
        Some(50.0 * s),
    ));
    let down = ScreenRect {
        min: [channel.max[0] - 18.0 * s, channel.min[1] + 12.0 * s],
        max: [channel.max[0] - 8.0 * s, channel.min[1] + 18.0 * s],
    };
    skin_quads.push(compose_stretched_quad(down, assets.down.texture)?);

    let input = ScreenRect {
        min: [chat.min[0] + 92.0 * s, chat.min[1] + 5.0 * s],
        max: [chat.max[0] - 196.0 * s, chat.min[1] + 30.0 * s],
    };
    skin_quads.push(compose_stretched_quad(input, assets.input.texture)?);

    let minus_btn = ScreenRect {
        min: [chat.max[0] - 196.0 * s + 12.0 * s, chat.min[1] + 3.0 * s],
        max: [chat.max[0] - 196.0 * s + 41.0 * s, chat.min[1] + 32.0 * s],
    };
    skin_quads.push(compose_stretched_quad(
        minus_btn,
        assets.dark_buttons[0].texture,
    )?);
    let minus = ScreenRect {
        min: [minus_btn.min[0] + 10.0 * s, minus_btn.min[1] + 12.0 * s],
        max: [minus_btn.min[0] + 20.0 * s, minus_btn.min[1] + 18.0 * s],
    };
    skin_quads.push(compose_stretched_quad(minus, assets.minus.texture)?);

    let log = ScreenRect {
        min: [bounds.min[0], bounds.min[1] + 12.0 * s],
        max: [bounds.min[0] + 395.0 * s, bounds.min[1] + 70.0 * s],
    };
    skin_quads.push(compose_stretched_quad(log, assets.log.texture)?);
    for (index, line) in [
        "Welcome to Channel 1.",
        "You have gained 12 EXP.",
        "You picked up a mushroom cap.",
    ]
    .into_iter()
    .enumerate()
    {
        texts.push(hud_text(
            line,
            HUD_BODY_FONT_SIZE_UNITS,
            HUD_TEXT_COLOR,
            [
                log.min[0] + 8.0 * s,
                log.min[1] + (17.0 + index as f32 * 17.0) * s,
            ],
            TextAlignment::Left,
            Some(log.width() - 16.0 * s),
        ));
    }

    let keys = ScreenRect {
        min: [bounds.max[0] - 136.0 * s, bounds.min[1] + 3.0 * s],
        max: [bounds.max[0] - 6.0 * s, bounds.min[1] + 71.0 * s],
    };
    skin_quads.push(compose_stretched_quad(keys, assets.dark.texture)?);
    for (index, key) in ["Q", "W", "E", "R", "A", "S", "D", "F"]
        .into_iter()
        .enumerate()
    {
        let col = index % 4;
        let row = index / 4;
        let tile = ScreenRect {
            min: [
                keys.min[0] + (5.0 + col as f32 * 30.0) * s,
                keys.min[1] + (5.0 + row as f32 * 30.0) * s,
            ],
            max: [
                keys.min[0] + (35.0 + col as f32 * 30.0) * s,
                keys.min[1] + (35.0 + row as f32 * 30.0) * s,
            ],
        };
        // One stretched key face keeps the preview under the UI textured budget.
        skin_quads.push(compose_stretched_quad(tile, assets.key.texture)?);
        texts.push(hud_text(
            key,
            HUD_BODY_FONT_SIZE_UNITS,
            HUD_INK_TEXT_COLOR,
            [
                (tile.min[0] + tile.max[0]) * 0.5,
                tile.min[1] + 8.0 * s,
            ],
            TextAlignment::Center,
            Some(tile.width()),
        ));
    }
    Ok(())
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

fn push_hud_nine(
    skin_quads: &mut Vec<UiTexturedQuad>,
    bounds: ScreenRect,
    asset: &UiV2NineSlice,
    border_units: [f32; 4],
    pixels_per_unit: f32,
) -> Result<(), String> {
    skin_quads.extend(compose_nine_slice_with_borders(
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

#[allow(clippy::too_many_arguments)]
fn hud_segmented_meter(
    skin_quads: &mut Vec<UiTexturedQuad>,
    texts: &mut Vec<TextBlock>,
    track: &UiV2NineSlice,
    empty: &UiV2NineSlice,
    fill: &UiV2NineSlice,
    trail: Option<&UiV2NineSlice>,
    label: &str,
    count: &str,
    max: f32,
    visual_current: f32,
    trail_current: Option<f32>,
    x: f32,
    y: f32,
    width: f32,
    pixels_per_unit: f32,
) -> Result<(), String> {
    let s = pixels_per_unit;
    let track_bounds = ScreenRect {
        min: [x, y],
        max: [x + width, y + HUD_METER_TRACK_HEIGHT_UNITS * s],
    };
    // Stretch keeps segmented meters inside the per-composition UI textured budget.
    skin_quads.push(compose_stretched_quad(track_bounds, track.texture)?);

    texts.push(hud_text(
        label,
        HUD_METER_LABEL_FONT_SIZE_UNITS,
        HUD_METER_TEXT_COLOR,
        [x + 3.0 * s, y - (HUD_METER_LABEL_FONT_SIZE_UNITS + HUD_METER_LABEL_GAP_UNITS) * s],
        TextAlignment::Left,
        Some(48.0 * s),
    ));
    let count_text = if count.starts_with('[') {
        count.to_owned()
    } else {
        format!("[{count}]")
    };
    texts.push(hud_text(
        &count_text,
        HUD_METER_VALUE_FONT_SIZE_UNITS,
        HUD_METER_TEXT_COLOR,
        [
            x + 3.0 * s + 28.0 * s,
            y - (HUD_METER_VALUE_FONT_SIZE_UNITS + HUD_METER_LABEL_GAP_UNITS) * s,
        ],
        TextAlignment::Left,
        Some(width - 32.0 * s),
    ));

    let inner = ScreenRect {
        min: [
            track_bounds.min[0] + HUD_SEGMENT_INSET_UNITS * s,
            track_bounds.min[1] + HUD_SEGMENT_INSET_UNITS * s,
        ],
        max: [
            track_bounds.min[0]
                + HUD_SEGMENT_INSET_UNITS * s
                + HUD_SEGMENT_STEP_UNITS * (HUD_SEGMENT_COUNT as f32 - 1.0) * s
                + HUD_SEGMENT_WIDTH_UNITS * s,
            track_bounds.min[1] + HUD_SEGMENT_INSET_UNITS * s + HUD_SEGMENT_HEIGHT_UNITS * s,
        ],
    };
    push_meter_segments(skin_quads, empty, inner, 1.0, s)?;
    if let Some(trail_asset) = trail
        && let Some(trail_value) = trail_current
    {
        let trail_fraction = resource_fraction(trail_value, max);
        if trail_fraction > 0.0 {
            push_meter_segments(skin_quads, trail_asset, inner, trail_fraction, s)?;
        }
    }
    let fill_fraction = resource_fraction(visual_current, max);
    if fill_fraction > 0.0 {
        push_meter_segments(skin_quads, fill, inner, fill_fraction, s)?;
    }
    Ok(())
}

fn push_meter_segments(
    skin_quads: &mut Vec<UiTexturedQuad>,
    asset: &UiV2NineSlice,
    inner: ScreenRect,
    fraction: f32,
    pixels_per_unit: f32,
) -> Result<(), String> {
    let s = pixels_per_unit;
    let fraction = fraction.clamp(0.0, 1.0);
    if fraction <= 0.0 {
        return Ok(());
    }
    let fill_width = inner.width() * fraction;
    let fill_right = inner.min[0] + fill_width;
    for index in 0..HUD_SEGMENT_COUNT {
        let seg_min_x = inner.min[0] + index as f32 * HUD_SEGMENT_STEP_UNITS * s;
        let seg_max_x = seg_min_x + HUD_SEGMENT_WIDTH_UNITS * s;
        if seg_min_x >= fill_right {
            break;
        }
        let visible_max = seg_max_x.min(fill_right);
        let visible_width = visible_max - seg_min_x;
        if visible_width <= 0.0 {
            continue;
        }
        let u_max = (visible_width / (HUD_SEGMENT_WIDTH_UNITS * s)).clamp(0.0, 1.0);
        skin_quads.push(compose_uv_quad(
            ScreenRect {
                min: [seg_min_x, inner.min[1]],
                max: [visible_max, inner.max[1]],
            },
            asset.texture,
            [0.0, 0.0],
            [u_max.max(0.001), 1.0],
        )?);
    }
    Ok(())
}

fn resource_fraction(current: f32, max: f32) -> f32 {
    if !current.is_finite() || !max.is_finite() || max <= 0.0 {
        return 0.0;
    }
    (current / max).clamp(0.0, 1.0)
}

fn hud_meter_count_text(current: f32, max: f32) -> String {
    if !current.is_finite() || !max.is_finite() || max <= 0.0 {
        "-- / --".to_owned()
    } else {
        format!("{:.0} / {:.0}", current.max(0.0), max.max(0.0))
    }
}

fn hud_meter_value_text(label: &str, current: f32, max: f32) -> String {
    if !current.is_finite() || !max.is_finite() || max <= 0.0 {
        format!("{label}  -- / --")
    } else {
        format!("{label}  {:.0} / {:.0}", current.max(0.0), max.max(0.0))
    }
}

fn xp_percent(current: u32, max: u32) -> f32 {
    if max == 0 {
        0.0
    } else {
        (current as f32 / max as f32) * 100.0
    }
}

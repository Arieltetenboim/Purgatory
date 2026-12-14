// --- settings window + launcher (ui_panel.rs:981-1648) ---
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SettingsControl {
    Fullscreen,
    Resolution,
    RenderQuality,
    UiScale,
    ChangeChannel,
    #[cfg(feature = "dev-diagnostics")]
    ReturnToLogin,
    ExitGame,
}

const SETTINGS_CONTROLS: &[SettingsControl] = &[
    SettingsControl::Fullscreen,
    SettingsControl::Resolution,
    SettingsControl::RenderQuality,
    SettingsControl::UiScale,
    SettingsControl::ChangeChannel,
    #[cfg(feature = "dev-diagnostics")]
    SettingsControl::ReturnToLogin,
    SettingsControl::ExitGame,
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum SettingsAction {
    SetWindowMode(WindowMode),
    SetResolution(Resolution),
    SetRenderScale(RenderScale),
    SetUiScale(UiScale),
    ChangeChannel(u32),
    #[cfg(feature = "dev-diagnostics")]
    ReturnToLogin,
    ExitGame,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SettingsSessionState {
    pub(crate) first_channel: u32,
    pub(crate) current_channel: u32,
    pub(crate) pending_channel: Option<u32>,
    pub(crate) max_channel: u32,
}

pub(crate) struct SettingsV2Assets {
    panel: UiV2NineSlice,
    header: UiV2NineSlice,
    close: [UiV2Image; 3],
    buttons: [UiV2NineSlice; 4],
    gear: UiV2Image,
}

impl SettingsV2Assets {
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
        let gear = load_ui_v2_image(&mut loader, &catalog, "icon_gear")?;
        Ok(Self {
            panel,
            header,
            close,
            buttons,
            gear,
        })
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum SettingsSection {
    Display,
    Graphics,
    Session,
}

fn settings_section(control: SettingsControl) -> SettingsSection {
    match control {
        SettingsControl::Fullscreen | SettingsControl::Resolution => SettingsSection::Display,
        SettingsControl::RenderQuality | SettingsControl::UiScale => SettingsSection::Graphics,
        SettingsControl::ChangeChannel => SettingsSection::Session,
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => SettingsSection::Session,
        SettingsControl::ExitGame => SettingsSection::Session,
    }
}

fn settings_section_rows(section: SettingsSection) -> f32 {
    SETTINGS_CONTROLS
        .iter()
        .filter(|control| settings_section(**control) == section)
        .count() as f32
}

fn settings_section_block(rows: f32) -> f32 {
    SETTINGS_HEADING_HEIGHT_UNITS
        + SETTINGS_HEADING_GAP_UNITS
        + rows * SETTINGS_BUTTON_HEIGHT_UNITS
        + (rows - 1.0).max(0.0) * SETTINGS_ROW_GAP_UNITS
}

fn settings_window_size() -> [f32; 2] {
    let sections = [
        SettingsSection::Display,
        SettingsSection::Graphics,
        SettingsSection::Session,
    ];
    let mut content = 0.0;
    for (index, section) in sections.iter().enumerate() {
        if index > 0 {
            content += SETTINGS_SECTION_GAP_UNITS;
        }
        content += settings_section_block(settings_section_rows(*section));
    }
    [
        INVENTORY_HEADER_INSET_UNITS * 2.0
            + SETTINGS_CONTENT_PAD_UNITS * 2.0
            + SETTINGS_LABEL_COLUMN_UNITS
            + SETTINGS_CONTROL_GAP_UNITS
            + SETTINGS_BUTTON_WIDTH_UNITS,
        INVENTORY_HEADER_TOP_INSET_UNITS
            + INVENTORY_HEADER_HEIGHT_UNITS
            + SETTINGS_HEADER_GAP_UNITS
            + content
            + SETTINGS_BOTTOM_INSET_UNITS,
    ]
}

struct SettingsLayout {
    window: ScreenRect,
    header: ScreenRect,
    close_button: ScreenRect,
    gear: ScreenRect,
    display_heading: ScreenRect,
    graphics_heading: ScreenRect,
    session_heading: ScreenRect,
    controls: Vec<(SettingsControl, ScreenRect)>,
}

impl SettingsLayout {
    #[cfg(test)]
    fn control(&self, control: SettingsControl) -> Option<ScreenRect> {
        self.controls
            .iter()
            .find_map(|(candidate, bounds)| (*candidate == control).then_some(*bounds))
    }
}

fn layout_settings(window: ScreenRect, pixels_per_unit: f32) -> Result<SettingsLayout, String> {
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
    let gear_size = INVENTORY_BAG_SIZE_UNITS * scale;
    let gear_min_x = header.min[0] + INVENTORY_BAG_INSET_UNITS * scale;
    let gear_min_y = header.min[1] + (header.height() - gear_size) * 0.5;
    let gear = ScreenRect {
        min: [gear_min_x, gear_min_y],
        max: [gear_min_x + gear_size, gear_min_y + gear_size],
    };
    let content_left = header.min[0] + SETTINGS_CONTENT_PAD_UNITS * scale;
    let content_right = header.max[0] - SETTINGS_CONTENT_PAD_UNITS * scale;
    let button_width = SETTINGS_BUTTON_WIDTH_UNITS * scale;
    let button_height = SETTINGS_BUTTON_HEIGHT_UNITS * scale;
    let mut y = header.max[1] + SETTINGS_HEADER_GAP_UNITS * scale;
    let mut display_heading = None;
    let mut graphics_heading = None;
    let mut session_heading = None;
    let mut controls = Vec::with_capacity(SETTINGS_CONTROLS.len());
    let mut previous = None;
    for control in SETTINGS_CONTROLS.iter().copied() {
        let section = settings_section(control);
        if previous != Some(section) {
            if previous.is_some() {
                y += SETTINGS_SECTION_GAP_UNITS * scale;
            }
            let heading = ScreenRect {
                min: [content_left, y],
                max: [content_right, y + SETTINGS_HEADING_HEIGHT_UNITS * scale],
            };
            match section {
                SettingsSection::Display => display_heading = Some(heading),
                SettingsSection::Graphics => graphics_heading = Some(heading),
                SettingsSection::Session => session_heading = Some(heading),
            }
            y = heading.max[1] + SETTINGS_HEADING_GAP_UNITS * scale;
            previous = Some(section);
        } else {
            y += SETTINGS_ROW_GAP_UNITS * scale;
        }
        let button = ScreenRect {
            min: [content_right - button_width, y],
            max: [content_right, y + button_height],
        };
        y = button.max[1];
        controls.push((control, button));
    }
    let Some(display_heading) = display_heading else {
        return Err("settings layout is missing the Display section".to_string());
    };
    let Some(graphics_heading) = graphics_heading else {
        return Err("settings layout is missing the Graphics section".to_string());
    };
    let Some(session_heading) = session_heading else {
        return Err("settings layout is missing the Session section".to_string());
    };
    let bottom = window.max[1] - y;
    let controls_fit = controls.iter().all(|(_, button)| {
        button.min[0] > content_left
            && button.max[0] <= window.max[0]
            && button.min[1] >= header.max[1]
            && button.max[1] <= window.max[1]
            && button.width() > 0.0
            && button.height() > 0.0
    });
    let inside = header.min[0] >= window.min[0]
        && header.max[0] <= window.max[0]
        && close_button.max[1] <= header.max[1]
        && close_button.min[0] >= header.min[0]
        && gear.max[0] < close_button.min[0]
        && gear.max[1] <= header.max[1]
        && controls.len() == SETTINGS_CONTROLS.len()
        && controls_fit
        && (bottom - SETTINGS_BOTTOM_INSET_UNITS * scale).abs() < 0.6;
    if !inside {
        return Err("settings layout does not fit its window".to_string());
    }
    Ok(SettingsLayout {
        window,
        header,
        close_button,
        gear,
        display_heading,
        graphics_heading,
        session_heading,
        controls,
    })
}

fn settings_v2_button(
    buttons: &[UiV2NineSlice; 4],
    enabled: bool,
    hovered: bool,
    pressed: bool,
) -> &UiV2NineSlice {
    if !enabled {
        &buttons[3]
    } else if hovered && pressed {
        &buttons[2]
    } else if hovered {
        &buttons[1]
    } else {
        &buttons[0]
    }
}

fn settings_title(layout: &SettingsLayout, pixels_per_unit: f32) -> TextBlock {
    let font_px = TITLE_FONT_SIZE_UNITS * pixels_per_unit;
    let title_anchor = [
        layout.gear.max[0] + TITLE_CONTROL_GAP_UNITS * pixels_per_unit,
        layout.header.min[1] + (layout.header.height() - font_px).max(0.0) * 0.5,
    ];
    let max_width =
        (layout.close_button.min[0] - TITLE_CONTROL_GAP_UNITS * pixels_per_unit - title_anchor[0])
            .max(1.0);
    TextBlock {
        content: TextContent("SETTINGS".to_owned()),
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

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SettingsWindow {
    chrome: ProofPanelWindow,
    pressed_control: Option<SettingsControl>,
    completed_action: Option<SettingsAction>,
}

impl Default for SettingsWindow {
    fn default() -> Self {
        Self {
            chrome: ProofPanelWindow::with_size(settings_window_size()),
            pressed_control: None,
            completed_action: None,
        }
    }
}

impl SettingsWindow {
    #[cfg(test)]
    fn default_session_state() -> SettingsSessionState {
        SettingsSessionState {
            first_channel: 0,
            current_channel: 0,
            pending_channel: None,
            max_channel: 0,
        }
    }

    pub(crate) fn open(&mut self) {
        self.chrome.open();
    }

    pub(crate) fn close(&mut self) {
        self.chrome.close();
        self.pressed_control = None;
        self.completed_action = None;
    }

    pub(crate) fn is_visible(&self) -> bool {
        self.chrome.is_visible()
    }

    fn layout(
        &mut self,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> Result<Option<SettingsLayout>, String> {
        let Some(window) = place_proof_window(&mut self.chrome, viewport, pixels_per_unit)? else {
            return Ok(None);
        };
        Ok(Some(layout_settings(window, pixels_per_unit)?))
    }

    #[cfg(test)]
    pub(crate) fn frame(
        &mut self,
        assets: &SettingsV2Assets,
        settings: DisplaySettings,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<SettingsWindowFrame>, String> {
        self.frame_with_session(
            assets,
            settings,
            Self::default_session_state(),
            viewport,
            pixels_per_unit,
            cursor,
        )
    }

    pub(crate) fn frame_with_session(
        &mut self,
        assets: &SettingsV2Assets,
        settings: DisplaySettings,
        session: SettingsSessionState,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<Option<SettingsWindowFrame>, String> {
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
        let mut texts = vec![settings_title(&layout, pixels_per_unit)];
        texts.push(settings_heading(
            "Display",
            layout.display_heading,
            pixels_per_unit,
        ));
        texts.push(settings_heading(
            "Graphics",
            layout.graphics_heading,
            pixels_per_unit,
        ));
        texts.push(settings_heading(
            "Session",
            layout.session_heading,
            pixels_per_unit,
        ));
        let content_left = layout.header.min[0] + SETTINGS_CONTENT_PAD_UNITS * pixels_per_unit;
        for (control, bounds) in layout.controls {
            let enabled = settings_control_enabled(control, settings, session);
            let hovered = enabled && cursor.is_some_and(|cursor| bounds.contains(cursor));
            let pressed = hovered && self.pressed_control == Some(control);
            skin_quads.extend(compose_v2_text_button(
                bounds,
                settings_v2_button(&assets.buttons, enabled, hovered, pressed),
                pixels_per_unit,
            )?);
            let row_font = SETTINGS_ROW_FONT_SIZE_UNITS * pixels_per_unit;
            let color = if enabled {
                SETTINGS_TEXT_COLOR
            } else {
                SETTINGS_DISABLED_TEXT_COLOR
            };
            texts.push(settings_text(
                settings_control_name(control),
                SETTINGS_ROW_FONT_SIZE_UNITS,
                color,
                [
                    content_left,
                    bounds.min[1] + ((bounds.height() - row_font) * 0.5).max(0.0),
                ],
                TextAlignment::Left,
                Some(
                    (bounds.min[0] - content_left - SETTINGS_CONTROL_GAP_UNITS * pixels_per_unit)
                        .max(1.0),
                ),
            ));
            texts.push(button_label_text(
                &settings_control_value(control, settings, session),
                bounds,
                SETTINGS_VALUE_FONT_SIZE_UNITS,
                color,
                pixels_per_unit,
            ));
        }
        skin_quads.push(compose_stretched_quad(layout.gear, assets.gear.texture)?);
        let close_texture = match self.chrome.close_button_visual(cursor, layout.close_button) {
            CloseButtonVisual::Normal => assets.close[0].texture,
            CloseButtonVisual::Hover => assets.close[1].texture,
            CloseButtonVisual::Pressed => assets.close[2].texture,
        };
        skin_quads.push(compose_stretched_quad(layout.close_button, close_texture)?);
        Ok(Some(SettingsWindowFrame { skin_quads, texts }))
    }

    #[cfg(test)]
    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        settings: DisplaySettings,
    ) -> bool {
        self.apply_pointer_button_with_session(
            state,
            cursor,
            viewport,
            pixels_per_unit,
            settings,
            Self::default_session_state(),
        )
    }

    pub(crate) fn apply_pointer_button_with_session(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        settings: DisplaySettings,
        session: SettingsSessionState,
    ) -> bool {
        let Ok(Some(layout)) = self.layout(viewport, pixels_per_unit) else {
            self.cancel_pointer_interaction();
            return false;
        };
        let hit = cursor.and_then(|point| {
            layout.controls.iter().find_map(|(control, bounds)| {
                (settings_control_enabled(*control, settings, session) && bounds.contains(point))
                    .then_some(*control)
            })
        });
        match state {
            ElementState::Pressed if hit.is_some() => {
                self.pressed_control = hit;
                true
            }
            ElementState::Released if self.pressed_control.is_some() => {
                let pressed = self.pressed_control.take();
                if pressed == hit {
                    self.completed_action =
                        pressed.and_then(|control| settings_action(control, settings, session));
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
        self.pressed_control = None;
    }

    pub(crate) fn take_completed_action(&mut self) -> Option<SettingsAction> {
        self.completed_action.take()
    }
}

pub(crate) struct SettingsWindowFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub(crate) struct SettingsLauncher {
    pressed: bool,
    open_requested: bool,
}

impl SettingsLauncher {
    pub(crate) fn frame(
        &self,
        assets: &SettingsV2Assets,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        cursor: Option<[f32; 2]>,
    ) -> Result<SettingsLauncherFrame, String> {
        let bounds = settings_launcher_bounds(viewport, pixels_per_unit)?;
        let hovered = cursor.is_some_and(|cursor| bounds.contains(cursor));
        let mut skin_quads = compose_v2_text_button(
            bounds,
            settings_v2_button(&assets.buttons, true, hovered, hovered && self.pressed),
            pixels_per_unit,
        )?;
        let icon_size = SETTINGS_LAUNCHER_ICON_SIZE_UNITS * pixels_per_unit;
        let icon_min = [
            bounds.min[0] + SETTINGS_LAUNCHER_ICON_INSET_UNITS * pixels_per_unit,
            bounds.min[1] + ((bounds.height() - icon_size) * 0.5).max(0.0),
        ];
        let icon = ScreenRect {
            min: icon_min,
            max: [icon_min[0] + icon_size, icon_min[1] + icon_size],
        };
        skin_quads.push(compose_stretched_quad(icon, assets.gear.texture)?);
        let content = button_content_bounds(bounds, pixels_per_unit);
        let font_size = SETTINGS_LAUNCHER_FONT_SIZE_UNITS * pixels_per_unit;
        let text_left =
            (icon.max[0] + SETTINGS_CONTROL_GAP_UNITS * pixels_per_unit).max(content.min[0]);
        let text_right = content.max[0];
        let text = settings_text(
            "SETTINGS",
            SETTINGS_LAUNCHER_FONT_SIZE_UNITS,
            SETTINGS_TEXT_COLOR,
            [
                (text_left + text_right) * 0.5,
                content.min[1] + ((content.height() - font_size) * 0.5).max(0.0),
            ],
            TextAlignment::Center,
            Some((text_right - text_left).max(1.0)),
        );
        Ok(SettingsLauncherFrame {
            skin_quads,
            texts: vec![text],
        })
    }

    pub(crate) fn apply_pointer_button(
        &mut self,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        let Ok(bounds) = settings_launcher_bounds(viewport, pixels_per_unit) else {
            self.pressed = false;
            return false;
        };
        match state {
            ElementState::Pressed => {
                self.pressed = cursor.is_some_and(|cursor| bounds.contains(cursor));
                self.pressed
            }
            ElementState::Released => {
                if !self.pressed {
                    return false;
                }
                self.pressed = false;
                self.open_requested = cursor.is_some_and(|cursor| bounds.contains(cursor));
                true
            }
        }
    }

    pub(crate) fn cancel_pointer_interaction(&mut self) {
        self.pressed = false;
    }

    pub(crate) fn take_open_requested(&mut self) -> bool {
        std::mem::take(&mut self.open_requested)
    }
}

pub(crate) struct SettingsLauncherFrame {
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    pub(crate) texts: Vec<TextBlock>,
}

// --- settings helpers + settings_text + UiItemIconAssets impl (ui_panel.rs:2883-3110) ---
fn settings_launcher_bounds(
    viewport: PixelViewport,
    pixels_per_unit: f32,
) -> Result<ScreenRect, String> {
    validate_pixels_per_unit(pixels_per_unit)?;
    let width = SETTINGS_LAUNCHER_WIDTH_UNITS * pixels_per_unit;
    let height = SETTINGS_BUTTON_HEIGHT_UNITS * pixels_per_unit;
    let inset = SETTINGS_LAUNCHER_INSET_UNITS * pixels_per_unit;
    let max = [
        viewport.x as f32 + viewport.width as f32 - inset,
        viewport.y as f32 + inset + height,
    ];
    Ok(ScreenRect {
        min: [max[0] - width, max[1] - height],
        max,
    })
}

fn settings_heading(label: &str, bounds: ScreenRect, pixels_per_unit: f32) -> TextBlock {
    let font_px = SETTINGS_SECTION_FONT_SIZE_UNITS * pixels_per_unit;
    settings_text(
        label,
        SETTINGS_SECTION_FONT_SIZE_UNITS,
        SETTINGS_TEXT_COLOR,
        [
            bounds.min[0],
            bounds.min[1] + ((bounds.height() - font_px) * 0.5).max(0.0),
        ],
        TextAlignment::Left,
        Some(bounds.width().max(1.0)),
    )
}

fn next_settings_channel(session: SettingsSessionState) -> Option<u32> {
    if session.max_channel <= session.first_channel {
        return None;
    }
    Some(if session.current_channel >= session.max_channel {
        session.first_channel
    } else {
        session.current_channel + 1
    })
}

fn settings_control_enabled(
    control: SettingsControl,
    settings: DisplaySettings,
    session: SettingsSessionState,
) -> bool {
    match control {
        SettingsControl::Resolution => settings.window_mode == WindowMode::Windowed,
        SettingsControl::ChangeChannel => session.pending_channel.is_none(),
        _ => true,
    }
}

fn settings_control_name(control: SettingsControl) -> &'static str {
    match control {
        SettingsControl::Fullscreen => "Fullscreen",
        SettingsControl::Resolution => "Resolution",
        SettingsControl::RenderQuality => "Render Quality",
        SettingsControl::UiScale => "UI Scale",
        SettingsControl::ChangeChannel => "Change Channel",
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => "Return to Login",
        SettingsControl::ExitGame => "Exit Game",
    }
}

fn settings_control_value(
    control: SettingsControl,
    settings: DisplaySettings,
    session: SettingsSessionState,
) -> String {
    match control {
        SettingsControl::Fullscreen => match settings.window_mode {
            WindowMode::Windowed => "OFF".to_string(),
            WindowMode::BorderlessFullscreen => "ON".to_string(),
        },
        SettingsControl::Resolution => format!("{} ▼", settings.resolution.label()),
        SettingsControl::RenderQuality => {
            format!("{} ▼", render_quality_label(settings.render_scale))
        }
        SettingsControl::UiScale => format!("{}% ▼", settings.ui_scale.percent()),
        SettingsControl::ChangeChannel => {
            let offset = 1 - session.first_channel;
            let current = session.current_channel + offset;
            match session.pending_channel {
                Some(target) => format!("{current} -> {}...", target + offset),
                None => next_settings_channel(session)
                    .map(|target| format!("{current} -> {} ▼", target + offset))
                    .unwrap_or_else(|| current.to_string()),
            }
        }
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => "RETURN".to_string(),
        SettingsControl::ExitGame => "EXIT".to_string(),
    }
}

fn render_quality_label(scale: RenderScale) -> &'static str {
    if scale == RenderScale::DEFAULT {
        "High"
    } else {
        "Performance"
    }
}

fn settings_action(
    control: SettingsControl,
    settings: DisplaySettings,
    session: SettingsSessionState,
) -> Option<SettingsAction> {
    match control {
        SettingsControl::Fullscreen => {
            Some(SettingsAction::SetWindowMode(match settings.window_mode {
                WindowMode::Windowed => WindowMode::BorderlessFullscreen,
                WindowMode::BorderlessFullscreen => WindowMode::Windowed,
            }))
        }
        SettingsControl::Resolution if settings.window_mode != WindowMode::Windowed => None,
        SettingsControl::Resolution => {
            let current = RESOLUTION_PRESETS
                .iter()
                .position(|preset| *preset == settings.resolution)
                .unwrap_or(0);
            Some(SettingsAction::SetResolution(
                RESOLUTION_PRESETS[(current + 1) % RESOLUTION_PRESETS.len()],
            ))
        }
        SettingsControl::RenderQuality => Some(SettingsAction::SetRenderScale(
            if settings.render_scale == RenderScale::DEFAULT {
                RenderScale::PERFORMANCE_FALLBACK
            } else {
                RenderScale::DEFAULT
            },
        )),
        SettingsControl::UiScale => {
            let current = UI_SCALE_PRESETS
                .iter()
                .position(|preset| (preset.get() - settings.ui_scale.get()).abs() < 0.001)
                .unwrap_or(1);
            Some(SettingsAction::SetUiScale(
                UI_SCALE_PRESETS[(current + 1) % UI_SCALE_PRESETS.len()],
            ))
        }
        // Always emit — App opens the picker (or "no other channel" dialog).
        // Do not silently cycle into unregistered ids when max_channel is wrong.
        SettingsControl::ChangeChannel => {
            Some(SettingsAction::ChangeChannel(session.current_channel))
        }
        #[cfg(feature = "dev-diagnostics")]
        SettingsControl::ReturnToLogin => Some(SettingsAction::ReturnToLogin),
        SettingsControl::ExitGame => Some(SettingsAction::ExitGame),
    }
}

fn settings_text(
    text: &str,
    font_size: f32,
    color: [f32; 4],
    anchor: [f32; 2],
    alignment: TextAlignment,
    max_width: Option<f32>,
) -> TextBlock {
    TextBlock {
        content: TextContent(text.to_string()),
        style: TextStyle::at_size(font_size, color, alignment),
        anchor,
        max_width,
        clip: None,
    }
}

impl UiItemIconAssets {
    pub(crate) fn load_placeholder(
        assets: &mut AssetRuntime,
        registry: &ContentRegistry,
    ) -> Result<Self, String> {
        let texture = assets.register_image(
            "ui.inventory.item.placeholder",
            placeholder_item_icon_image(),
        )?;
        let resolved = ResolvedVisual {
            texture,
            rect_px: [0, 0, ITEM_PLACEHOLDER_SIZE_PX, ITEM_PLACEHOLDER_SIZE_PX],
            uv: [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]],
            pivot_px: [0.0, 0.0],
            dimensions_px: [ITEM_PLACEHOLDER_SIZE_PX, ITEM_PLACEHOLDER_SIZE_PX],
            pixels_per_unit: 1.0,
        };
        assets.register_visual(ITEM_PLACEHOLDER_VISUAL_KEY, resolved)?;
        let fallback = ui_item_icon_visual(resolved);
        for presentation in registry.iter_item_presentations() {
            register_item_icon_file(assets, &presentation.icon);
        }
        let mut by_definition = HashMap::new();
        for presentation in registry.iter_item_presentations() {
            match assets.visual(&presentation.icon).copied() {
                Some(visual) => {
                    by_definition.insert(presentation.content_id, ui_item_icon_visual(visual));
                }
                None => eprintln!(
                    "PURGATORY item icon fallback: definition='{}' missing visual='{}'",
                    presentation.authored_id, presentation.icon
                ),
            }
        }
        Ok(Self {
            fallback,
            by_definition,
        })
    }

    fn resolve(&self, definition: ContentId) -> UiItemIconVisual {
        self.by_definition
            .get(&definition)
            .copied()
            .unwrap_or(self.fallback)
    }

    pub(crate) fn world_sprite(
        &self,
        definition: ContentId,
    ) -> Option<(crate::renderer::SpriteTextureId, [[f32; 2]; 4])> {
        let icon = self.by_definition.get(&definition).copied()?;
        let u0 = icon.uv_min[0];
        let v0 = icon.uv_min[1];
        let u1 = icon.uv_max[0];
        let v1 = icon.uv_max[1];
        Some((icon.texture, [[u0, v1], [u1, v1], [u1, v0], [u0, v0]]))
    }
}

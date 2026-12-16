// --- unit tests body (ui_panel.rs:6209-9586) ---
    use super::*;

    #[test]
    fn button_label_padding_stays_inside_at_each_ui_scale() {
        let bounds = ScreenRect {
            min: [10.0, 20.0],
            max: [122.0, 42.0],
        };
        for scale in [0.9_f32, 1.0, 1.25] {
            let scaled = ScreenRect {
                min: [bounds.min[0] * scale, bounds.min[1] * scale],
                max: [bounds.max[0] * scale, bounds.max[1] * scale],
            };
            let content = button_content_bounds(scaled, scale);
            assert!(content.width() < scaled.width() - 1.0);
            assert!((content.min[0] - scaled.min[0] - BUTTON_TEXT_PAD_X * scale).abs() < 0.01);
            assert!((scaled.max[0] - content.max[0] - BUTTON_TEXT_PAD_X * scale).abs() < 0.01);
            assert!((content.min[1] - scaled.min[1] - BUTTON_TEXT_PAD_Y * scale).abs() < 0.01);
            assert!((scaled.max[1] - content.max[1] - BUTTON_TEXT_PAD_Y * scale).abs() < 0.01);
            let label = button_label_text("OK", scaled, 11.0, [0.0, 0.0, 0.0, 1.0], scale);
            let max_width = label.max_width.expect("label width");
            assert!(max_width < scaled.width());
            assert!((max_width - content.width()).abs() < 0.01);
            let font_px = 11.0 * scale;
            assert!(label.anchor[1] >= content.min[1] - 0.01);
            assert!(label.anchor[1] + font_px <= content.max[1] + 0.01);
        }
    }

    fn inventory_registry() -> ContentRegistry {
        purgatory_content::load_registry(
            &purgatory_content::default_content_root(),
            purgatory_content::LoadMode::Shared,
        )
        .unwrap()
    }

    fn placeholder_item_icons(registry: &ContentRegistry) -> UiItemIconAssets {
        UiItemIconAssets::load_placeholder(&mut AssetRuntime::new(), registry).unwrap()
    }

    fn embedded_assets() -> UiWindowAssets {
        UiWindowAssets::load_embedded(&mut AssetRuntime::new()).unwrap()
    }

    fn embedded_button_assets() -> UiButtonAssets {
        UiButtonAssets::load_embedded(&mut AssetRuntime::new()).unwrap()
    }

    fn embedded_tab_assets() -> UiTabAssets {
        UiTabAssets::load_embedded(&mut AssetRuntime::new()).unwrap()
    }

    fn synthetic_inventory_assets() -> InventoryV2Assets {
        let metrics = fixture_inventory_metrics();
        let image = |id: u32, size: [u32; 2]| UiV2Image {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
        };
        let slice = |id: u32, size: [u32; 2], slice_ltrb: [u32; 4]| UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
            slice_ltrb,
        };
        InventoryV2Assets {
            metrics,
            panel: slice(11, [288, 192], [14, 14, 14, 18]),
            tabbed_body: slice(15, [288, 192], [8, 8, 8, 8]),
            tabbed_rail: image(16, [64, 8]),
            header: slice(14, [270, 40], [8, 8, 8, 8]),
            footer: slice(12, [288, 40], [10, 10, 10, 10]),
            tooltip: slice(13, [224, 112], [14, 14, 14, 18]),
            close: [
                image(21, [36, 36]),
                image(22, [36, 36]),
                image(23, [36, 36]),
            ],
            tabs: [
                image(31, [120, 48]),
                image(32, [120, 48]),
                image(33, [120, 48]),
                image(34, [120, 48]),
            ],
            slots: [
                image(41, [72, 72]),
                image(42, [72, 72]),
                image(43, [72, 72]),
            ],
            bag: image(51, [48, 48]),
            coin: image(52, [48, 48]),
            menu: [
                image(61, [36, 36]),
                image(62, [36, 36]),
                image(63, [36, 36]),
            ],
        }
    }

    fn synthetic_equipment_assets() -> EquipmentV2Assets {
        let image = |id: u32, size: [u32; 2]| UiV2Image {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
        };
        let slice = |id: u32, size: [u32; 2], slice_ltrb: [u32; 4]| UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
            slice_ltrb,
        };
        EquipmentV2Assets {
            panel: slice(71, [288, 192], [14, 14, 14, 18]),
            header: slice(72, [270, 40], [8, 8, 8, 8]),
            close: [
                image(73, [36, 36]),
                image(74, [36, 36]),
                image(75, [36, 36]),
            ],
            slots: [image(76, [72, 72]), image(77, [72, 72])],
            helmet: image(78, [48, 48]),
        }
    }

    fn equipment_frame_input<'a>(
        assets: &'a EquipmentV2Assets,
        icons: &'a UiItemIconAssets,
        equipment: Option<ReplicatedEquipment>,
        cursor: Option<[f32; 2]>,
        pixels_per_unit: f32,
    ) -> EquipmentWindowFrameInput<'a> {
        EquipmentWindowFrameInput {
            assets,
            item_icon_assets: icons,
            equipment,
            viewport: viewport(),
            pixels_per_unit,
            cursor,
        }
    }

    fn inventory_frame_input<'a>(
        assets: &'a InventoryV2Assets,
        icons: &'a UiItemIconAssets,
        registry: &'a ContentRegistry,
        entries: &'a [InventoryEntry],
        cursor: Option<[f32; 2]>,
    ) -> InventoryWindowFrameInput<'a> {
        InventoryWindowFrameInput {
            assets,
            item_icon_assets: icons,
            entries,
            registry,
            viewport: viewport(),
            pixels_per_unit: 1.0,
            cursor,
            outcome_label: None,
        }
    }

    fn viewport() -> PixelViewport {
        PixelViewport {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        }
    }

    fn normal_window() -> ProofPanelWindow {
        let mut window = ProofPanelWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        window
    }

    #[test]
    fn embedded_metadata_parses_and_validates_against_decoded_textures() {
        let mut runtime = AssetRuntime::new();
        let assets = UiWindowAssets::load_embedded(&mut runtime).unwrap();
        assert_eq!(assets.panel().source_size_px, [192, 192]);
        assert_eq!(
            assets.panel().source_rect,
            SourceRectPx {
                x: 1,
                y: 0,
                width: 60,
                height: 60
            }
        );
        assert_eq!(assets.close_button.source_size_px, [192, 192]);
        assert_eq!(assets.panel().slice_px.left, 9);
        assert_eq!(assets.panel().slice_px.top, 24);
        assert_eq!(
            assets.panel().border_units,
            DestinationBorders {
                left: 9.0,
                right: 9.0,
                top: 24.0,
                bottom: 9.0,
            }
        );
        for style in PanelStyle::ALL {
            let panel = assets.with_panel_style(style).panel();
            let rect = panel.source_rect;
            assert!(rect.width >= 58);
            assert!(rect.width <= 60);
            assert!(rect.y <= 1);
            assert!(rect.height >= 58);
            assert!(rect.height <= 60);
        }
        assert_eq!(runtime.resource_count(), 1);
        assert_eq!(
            runtime
                .resource(assets.close_button.texture)
                .unwrap()
                .image
                .get_pixel(0, 0)
                .0[3],
            0
        );
    }

    #[test]
    fn panel_variants_share_metadata_geometry_and_texture() {
        let assets = embedded_assets();
        let base = assets.panel();
        let textures: Vec<_> = PanelStyle::ALL
            .into_iter()
            .map(|style| {
                let panel = assets.with_panel_style(style).panel();
                assert_eq!(panel.source_size_px, base.source_size_px);
                assert_eq!(panel.source_rect, base.source_rect);
                assert_eq!(panel.slice_px, base.slice_px);
                assert_eq!(panel.border_units, base.border_units);
                assert!(panel.source_rect.width >= 58);
                assert!(panel.source_rect.height >= 58);
                panel.texture
            })
            .collect();
        assert_eq!(textures.len(), 6);
        assert_eq!(
            textures
                .windows(2)
                .filter(|pair| pair[0] != pair[1])
                .count(),
            0
        );
        assert_eq!(base.tint, [1.0; 4]);
        assert!(
            PanelStyle::ALL
                .into_iter()
                .map(PanelStyle::tint)
                .any(|tint| tint != [1.0; 4])
        );
    }

    #[test]
    fn button_states_use_explicit_sheet_regions_and_preserve_three_slice_caps() {
        let button = embedded_button_assets();
        assert_eq!(button.source_size_px, [192, 192]);
        assert_eq!(button.variants[0].normal.y, 69);
        assert_eq!(button.variants[0].hover.y, 87);
        assert_eq!(button.variants[0].hover.height, 18);
        assert_eq!(button.variants[0].pressed.y, 105);
        assert_eq!(button.height_units, 18.0);
        for state in [
            UiButtonState::Normal,
            UiButtonState::Hover,
            UiButtonState::Pressed,
        ] {
            let regions = button
                .frame(
                    ScreenRect {
                        min: [10.0, 20.0],
                        max: [210.0, 52.0],
                    },
                    state,
                    1.0,
                )
                .unwrap();
            assert_eq!(regions.len(), 3);
            assert_eq!(regions[0].size(), [8.0, 18.0]);
            assert_eq!(regions[2].size(), [8.0, 18.0]);
            assert_eq!(regions[1].size(), [184.0, 18.0]);
        }
    }

    #[test]
    fn settings_actions_map_to_existing_display_types() {
        let settings = DisplaySettings::default_dev();
        let session = SettingsSessionState {
            first_channel: 0,
            current_channel: None,
            pending_channel: None,
            max_channel: 1,
        };
        assert_eq!(
            settings_action(SettingsControl::Fullscreen, settings, session),
            Some(SettingsAction::SetWindowMode(
                WindowMode::BorderlessFullscreen
            ))
        );
        assert_eq!(
            settings_action(SettingsControl::RenderQuality, settings, session),
            Some(SettingsAction::SetRenderScale(
                RenderScale::PERFORMANCE_FALLBACK
            ))
        );
        assert_eq!(
            settings_action(SettingsControl::Resolution, settings, session),
            Some(SettingsAction::SetResolution(RESOLUTION_PRESETS[1]))
        );
        assert_eq!(render_quality_label(RenderScale::DEFAULT), "High");
        assert_eq!(
            render_quality_label(RenderScale::PERFORMANCE_FALLBACK),
            "Performance"
        );
        assert_eq!(
            settings_action(SettingsControl::UiScale, settings, session),
            Some(SettingsAction::SetUiScale(UiScale::P110))
        );
        // Opens the picker path (App ignores the id); never invents a next id.
        assert_eq!(
            settings_action(SettingsControl::ChangeChannel, settings, session),
            Some(SettingsAction::ChangeChannel(0))
        );
        #[cfg(feature = "dev-diagnostics")]
        assert_eq!(
            settings_action(SettingsControl::ReturnToLogin, settings, session),
            Some(SettingsAction::ReturnToLogin)
        );
        assert_eq!(
            settings_action(SettingsControl::ExitGame, settings, session),
            Some(SettingsAction::ExitGame)
        );

        let mut fullscreen = settings;
        fullscreen.window_mode = WindowMode::BorderlessFullscreen;
        assert!(!settings_control_enabled(
            SettingsControl::Resolution,
            fullscreen,
            session
        ));
        assert_eq!(
            settings_action(SettingsControl::Resolution, fullscreen, session),
            None
        );
    }

    fn synthetic_settings_assets() -> SettingsV2Assets {
        let image = |id: u32, size: [u32; 2]| UiV2Image {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
        };
        let slice = |id: u32, size: [u32; 2], slice_ltrb: [u32; 4]| UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: size,
            slice_ltrb,
        };
        SettingsV2Assets {
            panel: slice(81, [288, 192], [14, 14, 14, 18]),
            header: slice(82, [270, 40], [8, 8, 8, 8]),
            close: [
                image(83, [36, 36]),
                image(84, [36, 36]),
                image(85, [36, 36]),
            ],
            buttons: [
                slice(86, [112, 44], [10, 0, 10, 0]),
                slice(87, [112, 44], [10, 0, 10, 0]),
                slice(88, [112, 44], [10, 0, 10, 0]),
                slice(89, [112, 44], [10, 0, 10, 0]),
            ],
            gear: image(90, [48, 48]),
        }
    }

    fn open_settings() -> SettingsWindow {
        let mut window = SettingsWindow::default();
        window.open();
        window
    }

    fn rect_center(bounds: ScreenRect) -> [f32; 2] {
        [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ]
    }

    fn assert_sliced_button(pieces: &[&UiTexturedQuad], bounds: ScreenRect, scale: f32) {
        assert_eq!(pieces.len(), 3);
        let cap = 10.0 * scale;
        assert!((pieces[0].corners[0][0] - bounds.min[0]).abs() < 0.05);
        assert!((pieces[0].corners[0][1] - bounds.min[1]).abs() < 0.05);
        assert!((pieces[0].corners[2][0] - (bounds.min[0] + cap)).abs() < 0.05);
        assert!((pieces[0].corners[2][1] - bounds.max[1]).abs() < 0.05);
        assert!((pieces[2].corners[2][0] - bounds.max[0]).abs() < 0.05);
        assert!((pieces[2].corners[0][0] - (bounds.max[0] - cap)).abs() < 0.05);
        assert!(pieces[1].corners[0][0] + 0.05 >= pieces[0].corners[2][0]);
        assert!(pieces[1].corners[2][0] <= pieces[2].corners[0][0] + 0.05);
        assert!(pieces[0].uvs[1][0] <= pieces[1].uvs[0][0] + 0.0001);
        assert!(pieces[1].uvs[1][0] <= pieces[2].uvs[0][0] + 0.0001);
        assert!((pieces[0].uvs[2][1] - 1.0).abs() < 0.001);
    }

    fn settings_button_quads<'a>(
        frame: &'a SettingsWindowFrame,
        assets: &SettingsV2Assets,
    ) -> Vec<&'a UiTexturedQuad> {
        frame
            .skin_quads
            .iter()
            .filter(|quad| {
                assets
                    .buttons
                    .iter()
                    .any(|button| button.texture == quad.texture)
            })
            .collect()
    }

    fn assert_settings_textures(frame: &SettingsWindowFrame, assets: &SettingsV2Assets) {
        let mut allowed = vec![
            assets.panel.texture,
            assets.header.texture,
            assets.gear.texture,
        ];
        allowed.extend(assets.close.iter().map(|image| image.texture));
        allowed.extend(assets.buttons.iter().map(|image| image.texture));
        assert!(
            frame.skin_quads.iter().all(|quad| {
                allowed.contains(&quad.texture) && quad.tint == [1.0, 1.0, 1.0, 1.0]
            })
        );
    }

    #[test]
    fn settings_window_uses_game_chrome_gear_title_and_close_button() {
        let assets = synthetic_settings_assets();
        let mut settings_window = open_settings();
        let frame = settings_window
            .frame(
                &assets,
                DisplaySettings::default_dev(),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        assert!(frame.texts.iter().any(|text| text.content.0 == "SETTINGS"));
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0 == "Render Quality")
        );
        assert!(frame.texts.iter().any(|text| text.content.0 == "Session"));
        #[cfg(feature = "dev-diagnostics")]
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0 == "Return to Login")
        );
        assert!(frame.texts.iter().any(|text| text.content.0 == "Exit Game"));
        let layout = settings_window.layout(viewport(), 1.0).unwrap().unwrap();
        assert!(frame.skin_quads.iter().any(|quad| {
            quad.texture == assets.gear.texture
                && quad.corners[0] == layout.gear.min
                && quad.corners[2] == layout.gear.max
        }));
        let close = frame.skin_quads.last().unwrap();
        assert_eq!(close.texture, assets.close[0].texture);
        assert_eq!(close.corners[0], layout.close_button.min);
        assert_eq!(close.corners[2], layout.close_button.max);

        let cursor = layout.close_button.min;
        assert!(settings_window.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
            DisplaySettings::default_dev(),
        ));
        assert!(settings_window.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
            DisplaySettings::default_dev(),
        ));
        assert!(!settings_window.is_visible());
    }

    #[test]
    fn settings_session_buttons_emit_player_actions() {
        let settings = DisplaySettings::default_dev();
        let mut settings_window = open_settings();
        let layout = settings_window.layout(viewport(), 1.0).unwrap().unwrap();

        #[cfg(feature = "dev-diagnostics")]
        let session_actions = [
            (
                SettingsControl::ReturnToLogin,
                SettingsAction::ReturnToLogin,
            ),
            (SettingsControl::ExitGame, SettingsAction::ExitGame),
        ];
        #[cfg(not(feature = "dev-diagnostics"))]
        let session_actions = [(SettingsControl::ExitGame, SettingsAction::ExitGame)];

        for (control, expected) in session_actions {
            let bounds = layout.control(control).unwrap();
            let cursor = rect_center(bounds);
            assert!(settings_window.apply_pointer_button(
                ElementState::Pressed,
                Some(cursor),
                viewport(),
                1.0,
                settings,
            ));
            assert!(settings_window.apply_pointer_button(
                ElementState::Released,
                Some(cursor),
                viewport(),
                1.0,
                settings,
            ));
            assert_eq!(settings_window.take_completed_action(), Some(expected));
        }
    }

    #[test]
    fn settings_launcher_requests_open_only_after_inside_click() {
        let mut launcher = SettingsLauncher::default();
        let bounds = settings_launcher_bounds(viewport(), 1.0).unwrap();
        let cursor = [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ];
        assert!(launcher.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert!(launcher.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert!(launcher.take_open_requested());
        assert!(!launcher.take_open_requested());
    }

    #[test]
    fn settings_v2_assets_resolve_by_logical_name() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        assert!(
            assets
                .buttons
                .iter()
                .all(|button| button.size_px == [112, 44])
        );
        assert_ne!(assets.buttons[0].texture, assets.buttons[1].texture);
        assert_ne!(assets.buttons[1].texture, assets.buttons[2].texture);
        assert_ne!(assets.buttons[2].texture, assets.buttons[3].texture);
        assert_eq!(assets.gear.size_px, [48, 48]);
        assert_eq!(assets.close[0].size_px, assets.close[1].size_px);
        assert_eq!(assets.close[1].size_px, assets.close[2].size_px);
        assert_ne!(assets.close[0].texture, assets.close[2].texture);
        assert_ne!(assets.panel.texture, assets.header.texture);
        assert!(assets.panel.slice_ltrb.iter().all(|inset| *inset > 0));
        assert!(assets.header.slice_ltrb.iter().all(|inset| *inset > 0));
        let size = settings_window_size();
        assert!((300.0..=340.0).contains(&size[0]));
        // Height follows the 44 px button face, and the session section now has
        // one additional production channel row while still fitting a 720 px
        // viewport at 125%.
        assert!((400.0..=520.0).contains(&size[1]));
        assert_ne!(size, [360.0, 290.0]);
        assert_ne!(size, [360.0, 261.0]);
    }

    #[test]
    fn settings_layout_places_chrome_sections_and_controls() {
        let mut window = open_settings();
        let layout = window.layout(viewport(), 1.0).unwrap().unwrap();
        let size = settings_window_size();
        assert!((layout.window.width() - size[0]).abs() < 0.01);
        assert!((layout.window.height() - size[1]).abs() < 0.01);
        assert!(layout.header.min[0] > layout.window.min[0]);
        assert!(layout.header.max[0] < layout.window.max[0]);
        assert!(layout.close_button.min[0] >= layout.header.min[0]);
        assert!(layout.close_button.max[0] <= layout.header.max[0]);
        assert!(layout.close_button.max[1] <= layout.header.max[1]);
        assert!(layout.gear.max[0] < layout.close_button.min[0]);
        assert!(layout.gear.max[1] <= layout.header.max[1]);
        assert_eq!(layout.controls.len(), SETTINGS_CONTROLS.len());
        for (_, bounds) in &layout.controls {
            assert!(bounds.min[0] > layout.window.min[0]);
            assert!(bounds.max[0] <= layout.window.max[0]);
            assert!(bounds.min[1] > layout.header.max[1]);
            assert!(bounds.max[1] < layout.window.max[1]);
            assert!((bounds.width() - SETTINGS_BUTTON_WIDTH_UNITS).abs() < 0.01);
            assert!((bounds.height() - SETTINGS_BUTTON_HEIGHT_UNITS).abs() < 0.01);
        }
        assert!(layout.display_heading.max[1] <= layout.graphics_heading.min[1]);
        assert!(layout.graphics_heading.max[1] <= layout.session_heading.min[1]);
        let frame = window
            .frame(
                &synthetic_settings_assets(),
                DisplaySettings::default_dev(),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        for label in ["Display", "Graphics", "Session"] {
            assert!(frame.texts.iter().any(|text| text.content.0 == label));
        }
        let session = SettingsWindow::default_session_state();
        for control in SETTINGS_CONTROLS {
            let name = settings_control_name(*control, session);
            assert!(frame.texts.iter().any(|text| text.content.0 == name));
        }
        for (_, bounds) in &layout.controls {
            let label = frame
                .texts
                .iter()
                .find(|text| {
                    text.anchor[0] >= bounds.min[0]
                        && text.anchor[0] <= bounds.max[0]
                        && text.anchor[1] >= bounds.min[1]
                        && text.anchor[1] <= bounds.max[1]
                })
                .expect("settings value label");
            assert!(label.max_width.is_some_and(|width| width < bounds.width()));
            let content = button_content_bounds(*bounds, 1.0);
            assert!(label.anchor[1] >= content.min[1] - 0.01);
            assert!(label.anchor[1] + SETTINGS_VALUE_FONT_SIZE_UNITS <= content.max[1] + 0.01);
        }
    }

    #[test]
    fn settings_button_states_follow_pointer() {
        let assets = synthetic_settings_assets();
        let settings = DisplaySettings::default_dev();
        let mut window = open_settings();
        let fullscreen = window
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .control(SettingsControl::Fullscreen)
            .unwrap();
        let cursor = rect_center(fullscreen);
        let normal = window
            .frame(&assets, settings, viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            settings_button_quads(&normal, &assets)[0].texture,
            assets.buttons[0].texture
        );
        let hover = window
            .frame(&assets, settings, viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            settings_button_quads(&hover, &assets)[0].texture,
            assets.buttons[1].texture
        );
        assert!(window.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
            settings,
        ));
        let pressed = window
            .frame(&assets, settings, viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        let quad = settings_button_quads(&pressed, &assets)[0];
        assert_eq!(quad.texture, assets.buttons[2].texture);
        assert_eq!(quad.tint, [1.0, 1.0, 1.0, 1.0]);
        assert_eq!(quad.corners[0], fullscreen.min);
    }

    #[test]
    fn disabled_resolution_uses_authored_button_and_emits_no_action() {
        let assets = synthetic_settings_assets();
        let mut settings = DisplaySettings::default_dev();
        settings.window_mode = WindowMode::BorderlessFullscreen;
        let mut window = open_settings();
        let resolution = window
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .control(SettingsControl::Resolution)
            .unwrap();
        let cursor = rect_center(resolution);
        let frame = window
            .frame(&assets, settings, viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        let pieces = settings_button_quads(&frame, &assets);
        let resolution_pieces = &pieces[3..6];
        assert!(
            resolution_pieces
                .iter()
                .all(|quad| quad.texture == assets.buttons[3].texture)
        );
        assert_ne!(resolution_pieces[0].texture, assets.buttons[0].texture);
        assert_sliced_button(resolution_pieces, resolution, 1.0);
        assert!(window.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
            settings,
        ));
        window.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
            settings,
        );
        assert_eq!(window.take_completed_action(), None);
        assert!(window.is_visible());
    }

    #[test]
    fn settings_rendered_controls_match_layout_hits() {
        let assets = synthetic_settings_assets();
        let mut window = open_settings();
        let frame = window
            .frame(
                &assets,
                DisplaySettings::default_dev(),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let layout = window.layout(viewport(), 1.0).unwrap().unwrap();
        let buttons = settings_button_quads(&frame, &assets);
        assert_eq!(buttons.len(), layout.controls.len() * 3);
        for (pieces, (_, bounds)) in buttons.chunks(3).zip(&layout.controls) {
            assert_sliced_button(pieces, *bounds, 1.0);
        }
        let close = frame.skin_quads.last().unwrap();
        assert_eq!(close.corners[0], layout.close_button.min);
        assert_eq!(close.corners[2], layout.close_button.max);
        assert_settings_textures(&frame, &assets);
    }

    #[test]
    fn settings_launcher_uses_v2_button_states_and_matching_hit() {
        let assets = synthetic_settings_assets();
        let mut launcher = SettingsLauncher::default();
        let bounds = settings_launcher_bounds(viewport(), 1.0).unwrap();
        let cursor = rect_center(bounds);
        let normal = launcher.frame(&assets, viewport(), 1.0, None).unwrap();
        assert_eq!(normal.skin_quads[0].texture, assets.buttons[0].texture);
        assert_eq!(normal.skin_quads[3].texture, assets.gear.texture);
        assert_sliced_button(
            &normal.skin_quads[..3].iter().collect::<Vec<_>>(),
            bounds,
            1.0,
        );
        let hover = launcher
            .frame(&assets, viewport(), 1.0, Some(cursor))
            .unwrap();
        assert_eq!(hover.skin_quads[0].texture, assets.buttons[1].texture);
        assert!(launcher.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
        ));
        let pressed = launcher
            .frame(&assets, viewport(), 1.0, Some(cursor))
            .unwrap();
        assert_eq!(pressed.skin_quads[0].texture, assets.buttons[2].texture);
        assert_sliced_button(
            &pressed.skin_quads[..3].iter().collect::<Vec<_>>(),
            bounds,
            1.0,
        );
        assert!(pressed.skin_quads[3].corners[0][0] >= bounds.min[0]);
        assert!(pressed.skin_quads[3].corners[2][0] <= bounds.max[0]);
        assert!(pressed.skin_quads[3].corners[2][1] <= bounds.max[1]);
    }

    #[test]
    fn settings_layout_and_hits_scale_together() {
        let assets = synthetic_settings_assets();
        for scale in [0.9, 1.0, 1.25] {
            let mut window = open_settings();
            let frame = window
                .frame(
                    &assets,
                    DisplaySettings::default_dev(),
                    viewport(),
                    scale,
                    None,
                )
                .unwrap()
                .unwrap();
            let layout = window.layout(viewport(), scale).unwrap().unwrap();
            let size = settings_window_size();
            assert!((layout.window.width() / scale - size[0]).abs() < 0.01);
            assert!((layout.window.height() / scale - size[1]).abs() < 0.01);
            assert!((layout.header.height() / scale - INVENTORY_HEADER_HEIGHT_UNITS).abs() < 0.01);
            assert!(
                (layout.close_button.width() / scale - INVENTORY_CLOSE_SIZE_UNITS).abs() < 0.01
            );
            assert!(layout.close_button.min[0] >= layout.header.min[0]);
            assert!(layout.close_button.max[0] <= layout.header.max[0]);
            assert!(layout.close_button.max[1] <= layout.header.max[1]);
            let buttons = settings_button_quads(&frame, &assets);
            assert_eq!(buttons.len(), layout.controls.len() * 3);
            for (pieces, (_, bounds)) in buttons.chunks(3).zip(&layout.controls) {
                assert!((bounds.width() / scale - SETTINGS_BUTTON_WIDTH_UNITS).abs() < 0.01);
                assert!((bounds.height() / scale - SETTINGS_BUTTON_HEIGHT_UNITS).abs() < 0.01);
                assert_sliced_button(pieces, *bounds, scale);
            }
            let close = frame.skin_quads.last().unwrap();
            assert_eq!(close.corners[0], layout.close_button.min);
            assert_eq!(close.corners[2], layout.close_button.max);
            let launcher_bounds = settings_launcher_bounds(viewport(), scale).unwrap();
            let launcher = SettingsLauncher::default()
                .frame(&assets, viewport(), scale, None)
                .unwrap();
            assert_sliced_button(
                &launcher.skin_quads[..3].iter().collect::<Vec<_>>(),
                launcher_bounds,
                scale,
            );
            assert!((launcher_bounds.width() / scale - SETTINGS_LAUNCHER_WIDTH_UNITS).abs() < 0.01);
            assert!((launcher_bounds.height() / scale - SETTINGS_BUTTON_HEIGHT_UNITS).abs() < 0.01);
            let launcher_text = launcher
                .texts
                .iter()
                .find(|text| text.content.0 == "SETTINGS")
                .expect("launcher label");
            let content = button_content_bounds(launcher_bounds, scale);
            assert!(
                launcher_text
                    .max_width
                    .is_some_and(|width| width < launcher_bounds.width())
            );
            assert!(launcher_text.anchor[1] >= content.min[1] - 0.01);
            assert!(
                launcher_text.anchor[1] + SETTINGS_LAUNCHER_FONT_SIZE_UNITS * scale
                    <= content.max[1] + 0.01
            );
            assert!(launcher_text.anchor[0] <= content.max[0] + 0.01);
        }
    }

    #[test]
    fn atlas_fixed_chrome_never_upscales_at_supported_ui_scales() {
        let assets = embedded_assets();
        let mut window = normal_window();
        for pixels_per_unit in [1.0, 1.5, 2.0, 3.0] {
            let frame = assets
                .proof_frame(&mut window, "Panel", viewport(), pixels_per_unit, None)
                .unwrap()
                .unwrap();
            let panel = assets.panel();
            for index in [0, 2, 6, 8] {
                let region = frame.textured_rects[index];
                assert!(
                    region.max[0] - region.min[0]
                        <= panel.slice_px.left.max(panel.slice_px.right) as f32
                );
                assert!(
                    region.max[1] - region.min[1]
                        <= panel.slice_px.top.max(panel.slice_px.bottom) as f32
                );
            }
            let close = frame.textured_rects[9];
            let close_source = assets.close_button.states.normal;
            assert!(close.max[0] - close.min[0] <= close_source.width as f32);
            assert!(close.max[1] - close.min[1] <= close_source.height as f32);
        }

        let button = embedded_button_assets();
        for pixels_per_unit in [1.0, 1.5, 2.0, 3.0] {
            let regions = button
                .frame(
                    ScreenRect {
                        min: [10.0, 20.0],
                        max: [410.0, 52.0],
                    },
                    UiButtonState::Normal,
                    pixels_per_unit,
                )
                .unwrap();
            assert!(regions[0].max[0] - regions[0].min[0] <= button.slice_px.left as f32);
            assert!(regions[2].max[0] - regions[2].min[0] <= button.slice_px.right as f32);
        }
    }

    #[test]
    fn atlas_source_partitions_are_disjoint() {
        let metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA).unwrap();
        let panels = [metadata.window, metadata.slot, metadata.message_window];
        assert!(
            panels
                .windows(2)
                .all(|pair| !source_rects_overlap(pair[0], pair[1]))
        );

        let button = embedded_button_assets();
        for states in [button.variants[0], button.variants[1]] {
            assert!(!source_rects_overlap(states.normal, states.hover));
            assert!(!source_rects_overlap(states.hover, states.pressed));
            assert!(!source_rects_overlap(states.normal, states.pressed));
        }
        let close = metadata.small_buttons.close;
        assert!(!source_rects_overlap(close.normal, close.hover));
        assert!(!source_rects_overlap(close.hover, close.pressed));
        assert!(!source_rects_overlap(close.normal, close.pressed));
    }

    #[test]
    fn inventory_equipment_and_message_windows_resolve_individual_sizes() {
        let assets = embedded_assets();
        let mut inventory = InventoryWindow::default();
        let mut equipment = EquipmentWindow::default();
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let inventory_layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let expected = inventory.metrics.window_size().unwrap();
        assert_eq!(
            [
                inventory_layout.window.width(),
                inventory_layout.window.height()
            ],
            expected
        );
        let equipment_layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        assert_eq!(
            [
                equipment_layout.window.width(),
                equipment_layout.window.height()
            ],
            equipment_window_size()
        );
        let message = assets
            .message_chrome("Message", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(
            [message.window.width(), message.window.height()],
            [400.0, 180.0]
        );
    }

    #[test]
    fn embedded_tab_metadata_parses_and_matches_two_state_sheet() {
        let mut runtime = AssetRuntime::new();
        let assets = UiTabAssets::load_embedded(&mut runtime).unwrap();
        assert_eq!(assets.source_size_px, [192, 192]);
        assert_eq!(assets.states.normal.x, 5);
        assert_eq!(assets.states.normal.width, 50);
        assert_eq!(assets.states.selected.x, 70);
        assert_eq!(assets.states.selected.width, 50);
        assert_eq!(assets.slice_px.left, 8);
        assert_eq!(assets.slice_px.right, 8);
        assert_eq!(assets.height_units, 18.0);
        assert_eq!(assets.font_size_units, 10.5);
        assert_eq!(assets.gap_units, 1.0);
        assert_eq!(runtime.resource_count(), 1);
        assert_eq!(
            runtime
                .resource(assets.texture)
                .unwrap()
                .image
                .get_pixel(0, 0)
                .0[3],
            0
        );
    }

    #[test]
    fn embedded_slot_metadata_parses_as_transparent_square() {
        let mut runtime = AssetRuntime::new();
        let assets = UiSlotAssets::load_embedded(&mut runtime).unwrap();
        let image = &runtime.resource(assets.texture).unwrap().image;
        assert_eq!(image.width(), image.height());
        assert!(image.width() > 0);
        assert_eq!(assets.size_units, [44.0, 44.0]);
        assert_eq!(assets.source_size_px, [image.width(), image.height()]);
        assert!(assets.source_rect.width > 0 && assets.source_rect.height > 0);
        assert_eq!(runtime.resource_count(), 1);
        assert_eq!(image.get_pixel(0, 0).0[3], 0);
        assert!(image.get_pixel(image.width() / 2, image.height() / 2).0[3] > 0);
    }

    #[test]
    fn tabs_component_accepts_arbitrary_text_labels() {
        let assets = embedded_tab_assets();
        let tabs = UiTabs::default();
        let frame = assets
            .frame(
                &tabs,
                &["First", "Second"],
                ScreenRect {
                    min: [10.0, 20.0],
                    max: [210.0, 44.0],
                },
                1.0,
                None,
            )
            .unwrap();
        assert_eq!(frame.textured_rects.len(), 6);
        assert_eq!(frame.texts.len(), 4);
        assert_eq!(frame.texts[0].content.0, "First");
        assert_eq!(frame.texts[1].content.0, "Second");
        assert_eq!(frame.texts[2].content.0, "First");
        assert_eq!(frame.texts[3].content.0, "Second");
        assert!(
            ((frame.texts[2].anchor[0] - frame.texts[0].anchor[0]) - 0.7).abs()
                < f32::EPSILON * 32.0
        );
        assert_eq!(
            frame.textured_rects[3].min[0] - frame.textured_rects[2].max[0],
            1.0
        );
        assert_eq!(frame.textured_rects[0].uv_min[0], 70.5 / 192.0);
        assert_eq!(frame.textured_rects[3].uv_min[0], 5.5 / 192.0);
    }

    #[test]
    fn inventory_window_composes_five_tabs_and_changes_selection_on_click_release() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        let frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                None,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            frame.skin_quads.len(),
            9 * 4 + 2 + INVENTORY_SLOT_COUNT + 5 + 4
        );
        assert!(frame.item_quads.is_empty());
        assert_eq!(frame.texts.len(), 8);
        assert_eq!(frame.texts[0].content.0, "Item Inventory");
        assert_eq!(frame.texts[1].content.0, "Equip");
        assert_eq!(frame.texts[2].content.0, "Cons.");
        assert_eq!(frame.texts[3].content.0, "Mats");
        assert_eq!(frame.texts[4].content.0, "Tools");
        assert_eq!(frame.texts[5].content.0, "Misc");
        assert_eq!(frame.texts[6].content.0, "Gold: 0");
        assert_eq!(frame.texts[7].content.0, "Silver: 0");
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let first_slot = frame
            .skin_quads
            .iter()
            .find(|quad| quad.corners[0] == layout.slots[0].min)
            .expect("first slot");
        assert_eq!(first_slot.texture, assets.slots[0].texture);
        assert_eq!(first_slot.uvs[0], [0.0, 0.0]);
        assert_eq!(first_slot.uvs[2], [1.0, 1.0]);
        assert!(
            (first_slot.corners[2][0] - first_slot.corners[0][0] - INVENTORY_SLOT_SIZE_UNITS).abs()
                < 0.01
        );
        let tab_quads: Vec<_> = frame
            .skin_quads
            .iter()
            .filter(|quad| assets.tabs.iter().any(|tab| tab.texture == quad.texture))
            .collect();
        assert_eq!(tab_quads.len(), 5);
        assert_eq!(tab_quads[4].texture, assets.tabs[0].texture);
        assert!(
            tab_quads[..4]
                .iter()
                .all(|quad| quad.texture == assets.tabs[1].texture)
        );

        let close = frame
            .skin_quads
            .iter()
            .find(|quad| quad.texture == assets.close[0].texture)
            .expect("close quad");
        assert_eq!(close.corners[0], layout.close_button.min);
        assert_eq!(close.corners[2], layout.close_button.max);
        let materials = layout.tabs[2];
        let cursor = [
            (materials.min[0] + materials.max[0]) * 0.5,
            (materials.min[1] + materials.max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.tabs.selected_index, 2);

        let outside = [layout.window.min[0] - 4.0, layout.window.min[1] - 4.0];
        assert!(!inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(outside),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.tabs.pressed_index, None);
        assert_eq!(inventory.tabs.selected_index, 2);
    }

    #[test]
    fn inventory_items_filter_by_tab_and_stack_quantity_overlays_the_first_slot() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let sword = purgatory_common::ITEM_PRACTICE_SWORD;
        let potion = purgatory_common::ITEM_SMALL_POTION;
        let entries = [
            InventoryEntry {
                slot: 9,
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(2),
                definition: potion,
                quantity: 12,
            },
            InventoryEntry {
                slot: 3,
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(1),
                definition: sword,
                quantity: 1,
            },
        ];
        let mut inventory = InventoryWindow::new(assets.metrics);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));

        let equip = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(equip.item_quads.len(), 1);
        assert_eq!(equip.texts.len(), 8);
        let first_slot = inventory.layout(viewport(), 1.0).unwrap().unwrap().slots[0];
        let sword_icon = &equip.item_quads[0];
        assert_eq!(sword_icon.texture, item_icons.resolve(sword).texture);
        assert_eq!(sword_icon.uvs[0], item_icons.resolve(sword).uv_min);
        assert_eq!(sword_icon.uvs[2], item_icons.resolve(sword).uv_max);
        assert_eq!(sword_icon.corners[0][0] - first_slot.min[0], 4.0);
        assert_eq!(first_slot.max[0] - sword_icon.corners[2][0], 4.0);

        inventory.tabs.selected_index = 1;
        let consumables = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(
            consumables.item_quads[0].texture,
            item_icons.resolve(potion).texture
        );
        assert_eq!(consumables.texts.len(), 9);
        assert_eq!(consumables.texts[8].content.0, "12");
        assert_eq!(consumables.texts[8].style.alignment, TextAlignment::Right);
    }

    #[test]
    fn inventory_item_hover_tooltip_and_click_selection_share_visible_slot_mapping() {
        let assets = synthetic_inventory_assets();
        let registry = ContentRegistry::new();
        let item_icons = placeholder_item_icons(&registry);
        let definition = ContentId::from_authored("item.unknown.client_mapping").unwrap();
        let item = ItemInstanceId::from_raw(41);
        let entries = [InventoryEntry {
            slot: 7,
            item_instance_id: item,
            definition,
            quantity: 1,
        }];
        let mut inventory = InventoryWindow::new(assets.metrics);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        inventory.tabs.selected_index = 4;
        inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        let first_hit = inventory.item_hit_regions[0].0;
        let cursor = [
            (first_hit.min[0] + first_hit.max[0]) * 0.5,
            (first_hit.min[1] + first_hit.max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.selected_item, None);
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.selected_item, Some(item));
        assert_eq!(inventory.take_completed_click(), Some(item));
        assert_eq!(inventory.take_completed_drag(), None);

        let frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let selected_slot = frame
            .skin_quads
            .iter()
            .find(|quad| quad.corners[0] == layout.slots[0].min)
            .expect("selected slot");
        assert_eq!(selected_slot.texture, assets.slots[2].texture);
        assert_eq!(frame.item_quads.len(), 1);
        assert_eq!(frame.tooltip_quads.len(), 9);
        assert_eq!(frame.tooltip_quads[0].texture, assets.tooltip.texture);
        assert!(
            frame
                .tooltip_texts
                .iter()
                .any(|text| text.content.0 == "Unknown item")
        );
        assert!(frame.tooltip_texts.iter().any(|text| {
            text.content.0.contains("misc")
                && text.content.0.contains("Qty 1")
                && text.content.0.contains("definition unavailable")
        }));
    }

    #[test]
    fn inventory_tooltip_content_uses_isolated_item_presentation_fixture() {
        let definition = purgatory_content::ItemDefinition {
            content_id: ContentId::from_raw(30_006),
            authored_id: "item.synthetic.tooltip".into(),
            domain: purgatory_content::ContentDomain::Shared,
            category: ItemCategory::Equipment,
            stack_limit: 9,
            drop_requires_confirmation: false,
        };
        let presentation = purgatory_content::ItemPresentation {
            content_id: definition.content_id,
            authored_id: definition.authored_id.clone(),
            icon: "item.synthetic.tooltip".into(),
            display_name: "Synthetic Blade".into(),
            description: "Synthetic tooltip description.".into(),
        };
        let entry = InventoryEntry {
            slot: 0,
            item_instance_id: ItemInstanceId::from_raw(99),
            definition: definition.content_id,
            quantity: 3,
        };

        let (title, detail, description) =
            inventory_tooltip_content(Some(&definition), Some(&presentation), &entry);
        assert_eq!(title, "Synthetic Blade");
        assert_eq!(detail, "equipment | Qty 3 | Stack 9");
        assert_eq!(description, "Synthetic tooltip description.");
    }

    #[test]
    fn unknown_inventory_definition_uses_placeholder_in_misc() {
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let unknown = ContentId::from_authored("item.unknown.client_mismatch").unwrap();
        let entries = [InventoryEntry {
            slot: 0,
            item_instance_id: purgatory_common::ItemInstanceId::from_raw(1),
            definition: unknown,
            quantity: 1,
        }];
        let slots = [ScreenRect {
            min: [10.0, 20.0],
            max: [54.0, 64.0],
        }];
        let frame = inventory_items_frame(
            &registry,
            &item_icons,
            &entries,
            ItemCategory::Misc,
            &slots,
            1.0,
            None,
        )
        .unwrap();
        assert_eq!(frame.quads.len(), 1);
        assert_eq!(frame.quads[0].texture, item_icons.fallback.texture);
        assert_eq!(frame.quads[0].uvs[0], item_icons.fallback.uv_min);
        assert_eq!(frame.quads[0].uvs[2], item_icons.fallback.uv_max);
        assert!(frame.texts.is_empty());
    }

    #[test]
    fn red_bandana_item_icon_loads_from_graphic_items_png() {
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let bandana = purgatory_common::ITEM_DEBUG_BANDANA_RED;
        let sword = purgatory_common::ITEM_PRACTICE_SWORD;
        let bandana_icon = item_icons.resolve(bandana);
        let sword_icon = item_icons.resolve(sword);
        assert_ne!(
            bandana_icon.texture, item_icons.fallback.texture,
            "red bandana must resolve Graphic/items/item.red_bandana.png, not the placeholder"
        );
        assert_eq!(bandana_icon.dimensions_px, [32, 32]);
        assert_ne!(
            bandana_icon.texture, sword_icon.texture,
            "bandana and practice sword must use distinct icon textures"
        );
    }

    #[test]
    fn currency_display_formats_runtime_gold_and_silver_values() {
        let texts = UiCurrencyDisplay {
            gold: 12,
            silver: 34,
        }
        .frame(
            ScreenRect {
                min: [10.0, 20.0],
                max: [210.0, 42.0],
            },
            1.0,
        )
        .unwrap();

        assert_eq!(texts.len(), 2);
        assert_eq!(texts[0].content.0, "Gold: 12");
        assert_eq!(texts[1].content.0, "Silver: 34");
        assert_eq!(texts[0].anchor[0], 60.0);
        assert_eq!(texts[1].anchor[0], 160.0);
    }

    #[test]
    fn inventory_window_owns_i_but_not_the_old_double_size_proof_key() {
        let mut inventory = InventoryWindow::default();
        assert!(!inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
    }

    #[test]
    fn inventory_and_equipment_hotkeys_and_close_buttons_are_independent() {
        let mut inventory = InventoryWindow::default();
        let mut equipment = EquipmentWindow::default();

        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Hidden);

        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(
            equipment
                .layout(viewport(), 1.0)
                .unwrap()
                .unwrap()
                .window
                .width(),
            equipment_window_size()[0]
        );

        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Normal);
        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Hidden);
        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));

        let inventory_close = inventory
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button
            .min;
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(inventory_close),
            viewport(),
            1.0,
        ));
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(inventory_close),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Hidden);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Normal);

        assert!(inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        let equipment_close = equipment
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button
            .min;
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(equipment_close),
            viewport(),
            1.0,
        ));
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some(equipment_close),
            viewport(),
            1.0,
        ));
        assert_eq!(inventory.chrome.mode, ProofPanelMode::Normal);
        assert_eq!(equipment.chrome.mode, ProofPanelMode::Hidden);
    }

    #[test]
    fn equipment_same_slot_release_is_click_and_elsewhere_is_drag() {
        let mut equipment = EquipmentWindow {
            chrome: normal_window(),
            ..EquipmentWindow::default()
        };
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let bounds = ScreenRect {
            min: [layout.window.min[0] + 30.0, layout.window.min[1] + 60.0],
            max: [layout.window.min[0] + 70.0, layout.window.min[1] + 100.0],
        };
        equipment.slot_hit_regions = vec![bounds];
        equipment.occupied_slots[0] = Some(ContentId::from_token(1));
        let cursor = [
            (bounds.min[0] + bounds.max[0]) * 0.5,
            (bounds.min[1] + bounds.max[1]) * 0.5,
        ];
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        equipment.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX - 1.0, cursor[1]],
            viewport(),
            1.0,
        );
        assert!(!equipment.is_dragging());
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert_eq!(equipment.take_completed_click(), Some(0));
        assert_eq!(equipment.take_completed_drag(), None);

        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert!(equipment.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX + 1.0, cursor[1]],
            viewport(),
            1.0
        ));
        assert!(equipment.is_dragging());
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some([bounds.max[0] + 20.0, bounds.max[1] + 20.0]),
            viewport(),
            1.0
        ));
        assert_eq!(equipment.take_completed_click(), None);
        assert_eq!(equipment.take_completed_drag(), Some(0));
        assert!(!equipment.is_dragging());
    }

    #[test]
    fn drag_preview_uses_the_source_content_icon_and_is_cursor_centered() {
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let definition =
            ContentId::from_authored("equipment.debug.practice_sword").expect("sword id");
        let cursor = [100.0, 80.0];
        let preview = drag_preview_icon(item_icons.resolve(definition), cursor, 1.0).unwrap();

        assert_eq!(preview.texture, item_icons.resolve(definition).texture);
        assert_eq!(
            [
                (preview.min[0] + preview.max[0]) * 0.5,
                (preview.min[1] + preview.max[1]) * 0.5
            ],
            cursor
        );
    }

    #[test]
    fn drag_resolution_accepts_only_matching_equipment_slots() {
        let item = ItemInstanceId::from_raw(7);
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Equipment(5),
                Some(5)
            ),
            DragResolution::Equip {
                item_instance_id: item,
                slot: 5
            }
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Equipment(4),
                Some(5)
            ),
            DragResolution::Noop
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Equipment(5),
                None
            ),
            DragResolution::Noop
        );
    }

    #[test]
    fn drag_resolution_handles_unequip_drop_and_no_ops_without_mutation() {
        let item = ItemInstanceId::from_raw(8);
        assert_eq!(
            resolve_drag(DragSource::Equipped(2), DragDestination::Inventory, None),
            DragResolution::Unequip { slot: 2 }
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Outside,
                Some(0)
            ),
            DragResolution::Drop {
                item_instance_id: item
            }
        );
        assert_eq!(
            resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Inventory,
                Some(0)
            ),
            DragResolution::Noop
        );
        assert_eq!(
            resolve_drag(DragSource::Equipped(1), DragDestination::Equipment(3), None),
            DragResolution::Noop
        );
    }

    #[test]
    fn invalid_slice_and_button_state_metadata_are_rejected() {
        let mut metadata: UiAtlasMetadata = serde_json::from_str(ATLAS_METADATA).unwrap();
        metadata.window = SourceRectPx {
            x: 1500,
            y: 900,
            width: 100,
            height: 200,
        };
        assert!(validate_atlas_metadata(&metadata, [768, 283]).is_err());
        metadata = serde_json::from_str(ATLAS_METADATA).unwrap();
        metadata.small_buttons.close.normal.width = 500;
        metadata.small_buttons.close.normal.x = 1200;
        assert!(validate_atlas_metadata(&metadata, [768, 283]).is_err());
    }

    #[test]
    fn window_frame_composes_integrated_window_and_title() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let frame = assets
            .proof_frame(&mut window, "Inventory", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(frame.textured_rects.len(), 10);
        assert_eq!(frame.textured_rects[0].size(), [9.0, 24.0]);
        assert_eq!(frame.textured_rects[9].size(), [14.0, 12.0]);
        assert_eq!(
            frame.textured_rects[9].uv_min,
            [162.5 / 192.0, 105.5 / 192.0]
        );
        assert_eq!(
            frame.textured_rects[9].uv_max,
            [179.5 / 192.0, 122.5 / 192.0]
        );
        assert_eq!(frame.title.content.0, "Inventory");
    }

    #[test]
    fn normal_windows_start_staggered_around_viewport_center() {
        let mut inventory = InventoryWindow::default();
        inventory.chrome.mode = ProofPanelMode::Normal;
        let inventory_layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let mut equipment = EquipmentWindow::default();
        equipment.chrome.mode = ProofPanelMode::Normal;
        let equipment_layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let center = |rect: ScreenRect| {
            [
                (rect.min[0] + rect.max[0]) * 0.5,
                (rect.min[1] + rect.max[1]) * 0.5,
            ]
        };

        let size = inventory.metrics.window_size().unwrap();
        let centered = [
            ((1280.0 - size[0]) * 0.5).max(0.0),
            ((720.0 - size[1]) * 0.5).max(0.0),
        ];
        let expected_top_left = clamp_top_left(
            [
                centered[0] + INVENTORY_INITIAL_CENTER_OFFSET_UNITS[0],
                centered[1] + INVENTORY_INITIAL_CENTER_OFFSET_UNITS[1],
            ],
            size,
            [1280.0, 720.0],
        );
        assert_eq!(
            center(inventory_layout.window),
            [
                expected_top_left[0] + size[0] * 0.5,
                expected_top_left[1] + size[1] * 0.5,
            ]
        );
        let equipment_size = equipment_window_size();
        let equipment_centered = [
            ((1280.0 - equipment_size[0]) * 0.5).max(0.0),
            ((720.0 - equipment_size[1]) * 0.5).max(0.0),
        ];
        let equipment_top_left = clamp_top_left(
            [
                equipment_centered[0] + EQUIPMENT_INITIAL_CENTER_OFFSET_UNITS[0],
                equipment_centered[1] + EQUIPMENT_INITIAL_CENTER_OFFSET_UNITS[1],
            ],
            equipment_size,
            [1280.0, 720.0],
        );
        assert_eq!(
            center(equipment_layout.window),
            [
                equipment_top_left[0] + equipment_size[0] * 0.5,
                equipment_top_left[1] + equipment_size[1] * 0.5,
            ]
        );
        assert_ne!(inventory_layout.window.min, equipment_layout.window.min);
    }

    #[test]
    fn integrated_nine_slice_keeps_header_and_corners_fixed() {
        let assets = embedded_assets();
        let mut equipment = ProofPanelWindow::with_size([250.0, 300.0]);
        equipment.mode = ProofPanelMode::Normal;
        let equipment_frame = assets
            .proof_frame(&mut equipment, "Equipment", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        let mut dialog = ProofPanelWindow::with_size([400.0, 180.0]);
        dialog.mode = ProofPanelMode::Normal;
        let dialog_frame = assets
            .proof_frame(&mut dialog, "Dialog", viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        assert_eq!(equipment_frame.textured_rects[0].size(), [9.0, 24.0]);
        assert_eq!(dialog_frame.textured_rects[0].size(), [9.0, 24.0]);
        assert_eq!(equipment_frame.textured_rects[4].size(), [232.0, 267.0]);
        assert_eq!(dialog_frame.textured_rects[4].size(), [382.0, 147.0]);
        assert_eq!(equipment_frame.textured_rects[8].size(), [9.0, 9.0]);
        assert_eq!(dialog_frame.textured_rects[8].size(), [9.0, 9.0]);
    }

    fn synthetic_nine_slice(size_units: [f32; 2], pixels_per_unit: f32) -> Vec<UiTexturedQuad> {
        compose_standalone_nine_slice(
            [10.0, 20.0],
            size_units,
            pixels_per_unit,
            crate::renderer::SpriteTextureId::from_raw(4),
            [100, 80],
            [10, 20, 12, 8],
        )
        .unwrap()
    }

    fn piece_size(piece: &UiTexturedQuad) -> [f32; 2] {
        [
            piece.corners[2][0] - piece.corners[0][0],
            piece.corners[2][1] - piece.corners[0][1],
        ]
    }

    fn assert_stretch_piece(piece: &UiTexturedQuad) {
        let size = piece_size(piece);
        assert!(size[0] > 0.0 && size[1] > 0.0);
        assert_eq!(piece.uvs[1], [piece.uvs[2][0], piece.uvs[0][1]]);
        assert_eq!(piece.uvs[3], [piece.uvs[0][0], piece.uvs[2][1]]);
        assert!(piece.uvs[2][0] > piece.uvs[0][0]);
        assert!(piece.uvs[2][1] > piece.uvs[0][1]);
    }

    #[test]
    fn standalone_nine_slice_keeps_corners_fixed_and_stretches_center() {
        let native = synthetic_nine_slice([100.0, 80.0], 1.0);
        assert_eq!(native.len(), 9);
        native.iter().for_each(assert_stretch_piece);
        assert_eq!(piece_size(&native[0]), [10.0, 20.0]);
        assert_eq!(piece_size(&native[2]), [12.0, 20.0]);
        assert_eq!(piece_size(&native[6]), [10.0, 8.0]);
        assert_eq!(piece_size(&native[1]), [78.0, 20.0]);
        assert_eq!(piece_size(&native[4]), [78.0, 52.0]);
        assert_eq!(piece_size(&native[3]), [10.0, 52.0]);
        assert_ne!(native[0].uvs, native[4].uvs);

        let wide = synthetic_nine_slice([160.0, 80.0], 1.0);
        assert_eq!(piece_size(&wide[0]), piece_size(&native[0]));
        assert_eq!(wide[0].uvs, native[0].uvs);
        assert_eq!(wide[2].uvs, native[2].uvs);
        assert_eq!(wide[4].uvs, native[4].uvs);
        assert_eq!(piece_size(&wide[1]), [138.0, 20.0]);
        assert_eq!(piece_size(&wide[4]), [138.0, 52.0]);
        assert_eq!(piece_size(&wide[3]), piece_size(&native[3]));

        let tall = synthetic_nine_slice([100.0, 140.0], 1.0);
        assert_eq!(tall[0].uvs, native[0].uvs);
        assert_eq!(tall[6].uvs, native[6].uvs);
        assert_eq!(piece_size(&tall[0]), piece_size(&native[0]));
        assert_eq!(piece_size(&tall[3]), [10.0, 112.0]);
        assert_eq!(piece_size(&tall[4]), [78.0, 112.0]);
        assert_eq!(piece_size(&tall[6]), piece_size(&native[6]));
    }

    #[test]
    fn standalone_nine_slice_scales_borders_with_pixels_per_unit() {
        let scaled = synthetic_nine_slice([100.0, 80.0], 2.0);
        assert_eq!(piece_size(&scaled[0]), [20.0, 40.0]);
        assert_eq!(piece_size(&scaled[2]), [24.0, 40.0]);
        assert_eq!(piece_size(&scaled[6]), [20.0, 16.0]);
        assert_eq!(piece_size(&scaled[4]), [156.0, 104.0]);
        let width =
            piece_size(&scaled[0])[0] + piece_size(&scaled[1])[0] + piece_size(&scaled[2])[0];
        let height =
            piece_size(&scaled[0])[1] + piece_size(&scaled[3])[1] + piece_size(&scaled[6])[1];
        assert!((width - 200.0).abs() < 0.001);
        assert!((height - 160.0).abs() < 0.001);
        assert_eq!(
            scaled[0].uvs,
            synthetic_nine_slice([100.0, 80.0], 1.0)[0].uvs
        );
    }

    #[test]
    fn standalone_nine_slice_too_small_destination_stays_positive() {
        let pieces = synthetic_nine_slice([8.0, 6.0], 1.0);
        assert_eq!(pieces.len(), 9);
        let mut width = 0.0;
        let mut height = 0.0;
        for (index, piece) in pieces.iter().enumerate() {
            assert_stretch_piece(piece);
            let size = piece_size(piece);
            assert!(piece.corners[2][0] > piece.corners[0][0]);
            assert!(piece.corners[2][1] > piece.corners[0][1]);
            assert!(piece.corners[0][0] >= 10.0 - f32::EPSILON);
            assert!(piece.corners[2][0] <= 18.0 + f32::EPSILON);
            assert!(piece.corners[0][1] >= 20.0 - f32::EPSILON);
            assert!(piece.corners[2][1] <= 26.0 + f32::EPSILON);
            if index < 3 {
                width += size[0];
            }
            if index % 3 == 0 {
                height += size[1];
            }
        }
        assert!((width - 8.0).abs() < 0.05);
        assert!((height - 6.0).abs() < 0.05);
        assert!(piece_size(&pieces[0])[0] < 10.0);
        assert!(piece_size(&pieces[0])[1] < 20.0);
    }

    #[test]
    fn enlarged_ui_keeps_title_inside_fixed_header_chrome() {
        let assets = embedded_assets();
        let mut window = ProofPanelWindow::with_size([250.0, 300.0]);
        window.mode = ProofPanelMode::Normal;
        let frame = assets
            .proof_frame(&mut window, "SETTINGS", viewport(), 1.25, None)
            .unwrap()
            .unwrap();
        let layout = assets
            .layout(&mut window, viewport(), 1.25)
            .unwrap()
            .unwrap();

        assert_eq!(layout.header.height(), 24.0);
        assert_eq!(frame.title.style.font_size * 1.25, 16.0);
        assert!(frame.title.style.font_size < TITLE_FONT_SIZE_UNITS);
        assert!(
            frame.title.anchor[1] + frame.title.style.font_size * 1.25 <= layout.header.max[1],
            "scaled title must remain inside the rendered header"
        );
    }

    #[test]
    fn inventory_presentation_is_independent_of_atlas_chrome() {
        let window_assets = embedded_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let assets = synthetic_inventory_assets();
        let equipment_assets = synthetic_equipment_assets();
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let inventory_frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                None,
            ))
            .unwrap()
            .unwrap();
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let equipment_frame = equipment
            .frame(equipment_frame_input(
                &equipment_assets,
                &item_icons,
                None,
                None,
                1.0,
            ))
            .unwrap()
            .unwrap();
        let atlas = window_assets.panel().texture;
        assert!(
            inventory_frame
                .skin_quads
                .iter()
                .all(|quad| quad.texture != atlas)
        );
        assert!(
            equipment_frame
                .skin_quads
                .iter()
                .all(|quad| { quad.texture != atlas && quad.tint == [1.0, 1.0, 1.0, 1.0] })
        );
        assert!(equipment_frame.item_quads.is_empty());
    }

    #[test]
    fn close_button_visual_tracks_hover_and_press_without_moving_hit_bounds() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let layout = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap();
        let cursor = [
            layout.close_button.min[0] + 2.0,
            layout.close_button.min[1] + 2.0,
        ];
        let hover = assets
            .proof_frame(&mut window, "Panel", viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            hover.textured_rects[9].uv_min,
            [162.5 / 192.0, 69.5 / 192.0]
        );
        let before = layout.close_button;
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        let pressed = assets
            .proof_frame(&mut window, "Panel", viewport(), 1.0, Some(cursor))
            .unwrap()
            .unwrap();
        assert_eq!(
            pressed.textured_rects[9].uv_min,
            [162.5 / 192.0, 87.5 / 192.0]
        );
        assert_eq!(
            assets
                .layout(&mut window, viewport(), 1.0)
                .unwrap()
                .unwrap()
                .close_button,
            before
        );
    }

    #[test]
    fn close_requires_press_and_release_inside_button() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let close = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button;
        let inside = close.min;
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(inside),
            viewport(),
            1.0
        ));
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Released,
            Some([0.0, 0.0]),
            viewport(),
            1.0
        ));
        assert_eq!(window.mode, ProofPanelMode::Normal);

        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(inside),
            viewport(),
            1.0
        ));
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Released,
            Some(inside),
            viewport(),
            1.0
        ));
        assert_eq!(window.mode, ProofPanelMode::Hidden);
    }

    #[test]
    fn header_drag_preserves_grab_offset_and_clamps_to_viewport() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let layout = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap();
        let grab = [layout.header.min[0] + 80.0, layout.header.min[1] + 10.0];
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some(grab),
            viewport(),
            1.0
        ));
        assert!(window.pointer_moved([-100.0, 100.0], viewport(), 1.0));
        assert_eq!(window.top_left_units, Some([0.0, 90.0]));
        assert!(window.pointer_moved([2000.0, 1000.0], viewport(), 1.0));
        assert_eq!(window.top_left_units, Some([998.0, 280.0]));
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Released,
            Some([2000.0, 1000.0]),
            viewport(),
            1.0
        ));
    }

    #[test]
    fn panel_consumes_pointer_press_but_outside_does_not() {
        let assets = embedded_assets();
        let mut window = normal_window();
        let layout = assets
            .layout(&mut window, viewport(), 1.0)
            .unwrap()
            .unwrap();
        assert!(window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some([layout.window.min[0] + 100.0, layout.window.min[1] + 100.0]),
            viewport(),
            1.0
        ));
        assert!(!window.apply_pointer_button(
            assets,
            ElementState::Pressed,
            Some([10.0, 10.0]),
            viewport(),
            1.0
        ));
    }

    #[test]
    fn keyboard_transitions_are_deterministic_and_ignore_release_repeat() {
        let mut window = ProofPanelWindow::default();
        assert!(!window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Released,
            false
        ));
        assert!(!window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            true
        ));
        assert_eq!(window.mode, ProofPanelMode::Hidden);

        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert_eq!(window.mode, ProofPanelMode::Normal);
        assert!(!window.apply_key(
            PhysicalKey::Code(KeyCode::KeyP),
            ElementState::Pressed,
            false
        ));
    }

    #[test]
    fn closing_and_reopening_preserves_session_position() {
        let mut window = InventoryWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        window.chrome.top_left_units = Some([31.0, 17.0]);
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert!(!window.is_visible());
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false
        ));
        assert!(window.is_visible());
        assert_eq!(window.chrome.top_left_units, Some([31.0, 17.0]));
    }

    #[test]
    fn stretched_quad_maps_one_source_image_without_tiling() {
        let bounds = ScreenRect {
            min: [10.0, 20.0],
            max: [70.0, 50.0],
        };
        let quad = compose_stretched_quad(bounds, SpriteTextureId::from_raw(7)).unwrap();
        assert_eq!(quad.corners[0], bounds.min);
        assert_eq!(quad.corners[2], bounds.max);
        assert_eq!(quad.uvs, [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
        assert_eq!(quad.texture, SpriteTextureId::from_raw(7));
    }

    #[test]
    fn inventory_tab_visual_resolver_uses_authored_states() {
        assert_eq!(
            resolve_inventory_tab_visual(true, false, false),
            InventoryTabVisual::Active
        );
        assert_eq!(
            resolve_inventory_tab_visual(false, false, false),
            InventoryTabVisual::Inactive
        );
        assert_eq!(
            resolve_inventory_tab_visual(false, true, false),
            InventoryTabVisual::Hover
        );
        assert_eq!(
            resolve_inventory_tab_visual(true, true, false),
            InventoryTabVisual::Active
        );
        assert_eq!(
            resolve_inventory_tab_visual(false, true, true),
            InventoryTabVisual::Pressed
        );
        assert_eq!(
            resolve_inventory_tab_visual(true, true, true),
            InventoryTabVisual::Pressed
        );
    }

    #[test]
    fn inventory_slot_visual_resolver_uses_authored_states() {
        assert_eq!(
            resolve_inventory_slot_visual(false, false),
            InventorySlotVisual::Normal
        );
        assert_eq!(
            resolve_inventory_slot_visual(false, true),
            InventorySlotVisual::Hover
        );
        assert_eq!(
            resolve_inventory_slot_visual(true, true),
            InventorySlotVisual::Selected
        );
        assert_eq!(
            resolve_inventory_slot_visual(true, false),
            InventorySlotVisual::Selected
        );
    }

    #[test]
    fn inventory_layout_fits_header_tabs_slots_footer_and_scales() {
        let metrics = fixture_inventory_metrics();
        let size = metrics.window_size().unwrap();
        let window = ScreenRect {
            min: [100.0, 40.0],
            max: [100.0 + size[0], 40.0 + size[1]],
        };
        let layout = layout_inventory(metrics, window, 1.0).unwrap();
        assert!((size[0] - 284.0).abs() < 0.01);
        assert!((size[1] - 330.0).abs() < 0.01);
        assert!(layout.header.min[0] > layout.window.min[0]);
        assert!(layout.header.max[0] < layout.window.max[0]);
        assert!(layout.inner.min[1] > layout.header.max[1]);
        assert!(layout.close_button.max[1] <= layout.header.max[1]);
        assert!(
            (layout.close_button.min[1] - layout.header.min[1] - INVENTORY_CLOSE_INSET_UNITS).abs()
                < 0.01
        );
        assert_eq!(layout.tabs.len(), 5);
        assert_eq!(layout.slots.len(), INVENTORY_SLOT_COUNT);
        let overlap = layout.tabs[0].max[1] - layout.inner.min[1];
        assert!((overlap - metrics.tab_overlap).abs() < 0.01);
        assert!(layout.tabs[0].min[1] < layout.inner.min[1]);
        let corner = INVENTORY_TABBED_BORDER_UNITS[0];
        let shoulder = INVENTORY_TAB_SHOULDER_UNITS;
        assert!((layout.tabs[0].min[0] - (layout.inner.min[0] + corner + shoulder)).abs() < 0.01);
        assert!((layout.tabs[4].max[0] - (layout.inner.max[0] - corner - shoulder)).abs() < 0.01);
        for tab in &layout.tabs[1..] {
            assert!((tab.max[1] - layout.inner.min[1] - overlap).abs() < 0.01);
            assert!(tab.max[1] <= layout.slots[0].min[1]);
        }
        assert!(layout.slots.iter().all(|slot| {
            slot.min[0] > layout.inner.min[0]
                && slot.max[0] < layout.inner.max[0]
                && slot.min[1] > layout.inner.min[1]
                && slot.max[1] < layout.inner.max[1]
        }));
        assert!(layout.footer.min[1] >= layout.slots[INVENTORY_SLOT_COUNT - 1].max[1]);
        assert!(layout.footer.contains(layout.coin.min) && layout.footer.contains(layout.coin.max));
        assert!(
            layout.footer.contains(layout.menu_button.min)
                && layout.footer.contains(layout.menu_button.max)
        );
        assert!(layout.window.contains(layout.footer.max));

        let scaled_window = ScreenRect {
            min: [0.0, 0.0],
            max: [size[0] * 1.25, size[1] * 1.25],
        };
        let scaled = layout_inventory(metrics, scaled_window, 1.25).unwrap();
        assert!((scaled.window.width() - layout.window.width() * 1.25).abs() < 0.05);
        assert!((scaled.slots[0].width() - layout.slots[0].width() * 1.25).abs() < 0.05);
        assert!((scaled.tabs[0].height() - layout.tabs[0].height() * 1.25).abs() < 0.05);
        assert!((scaled.close_button.width() - layout.close_button.width() * 1.25).abs() < 0.05);
        assert!((scaled.coin.width() - layout.coin.width() * 1.25).abs() < 0.05);
        assert!((scaled.menu_button.height() - layout.menu_button.height() * 1.25).abs() < 0.05);
        assert!((scaled.inner.width() - layout.inner.width() * 1.25).abs() < 0.05);
    }

    #[test]
    fn inventory_item_drag_crosses_the_existing_threshold() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let item = purgatory_common::ItemInstanceId::from_raw(1);
        let entries = [InventoryEntry {
            slot: 0,
            item_instance_id: item,
            definition: purgatory_common::ITEM_PRACTICE_SWORD,
            quantity: 1,
        }];
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                None,
            ))
            .unwrap()
            .unwrap();
        let hit = inventory.item_hit_regions[0].0;
        let cursor = [
            (hit.min[0] + hit.max[0]) * 0.5,
            (hit.min[1] + hit.max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        inventory.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX - 1.0, cursor[1]],
            viewport(),
            1.0,
        );
        assert!(!inventory.is_dragging());
        assert!(inventory.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX + 1.0, cursor[1]],
            viewport(),
            1.0
        ));
        assert!(inventory.is_dragging());
        let frame = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &entries,
                Some([cursor[0] + 20.0, cursor[1]]),
            ))
            .unwrap()
            .unwrap();
        assert!(frame.item_quads.is_empty());
        assert_eq!(frame.drag_preview.len(), 1);
        let icon = item_icons.resolve(entries[0].definition);
        assert_eq!(frame.drag_preview[0].uvs[0], icon.uv_min);
        assert_eq!(frame.drag_preview[0].uvs[2], icon.uv_max);
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some([cursor[0] + 30.0, cursor[1]]),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.take_completed_drag(), Some(item));
        assert_eq!(inventory.take_completed_click(), None);
    }

    #[test]
    fn inventory_tooltip_clamps_to_the_viewport() {
        let viewport = viewport();
        let cursor = [viewport.width as f32 - 4.0, viewport.height as f32 - 4.0];
        let bounds = inventory_tooltip_bounds(cursor, viewport, 1.0, true).unwrap();
        assert!(bounds.max[0] <= viewport.width as f32 + 0.01);
        assert!(bounds.max[1] <= viewport.height as f32 + 0.01);
        assert!(bounds.min[0] >= 0.0);
        assert!(bounds.width() > bounds.height());
        let short = inventory_tooltip_bounds([20.0, 20.0], viewport, 1.0, false).unwrap();
        let tall = inventory_tooltip_bounds([20.0, 20.0], viewport, 1.0, true).unwrap();
        assert!(tall.height() > short.height());
        let scaled = inventory_tooltip_bounds([20.0, 20.0], viewport, 1.25, false).unwrap();
        assert!((scaled.width() - short.width() * 1.25).abs() < 0.05);
    }

    #[test]
    fn stretched_quad_downscales_a_high_resolution_source_without_tiling() {
        let quad = compose_stretched_quad(
            ScreenRect {
                min: [4.0, 8.0],
                max: [56.0, 32.0],
            },
            SpriteTextureId::from_raw(7),
        )
        .unwrap();
        assert_eq!(quad.uvs[0], [0.0, 0.0]);
        assert_eq!(quad.uvs[2], [1.0, 1.0]);
        assert!((quad.corners[2][0] - quad.corners[0][0] - 52.0).abs() < 0.001);
        assert!((quad.corners[2][1] - quad.corners[0][1] - 24.0).abs() < 0.001);
    }

    #[test]
    fn nine_slice_keeps_source_pixel_insets_when_the_destination_is_smaller() {
        let pieces = compose_nine_slice_with_borders(
            [0.0, 0.0],
            [48.0, 36.0],
            1.0,
            SpriteTextureId::from_raw(8),
            [288, 192],
            [14, 14, 14, 18],
            [6.0, 5.0, 6.0, 7.0],
        )
        .unwrap();
        assert_eq!(pieces.len(), 9);
        assert!((pieces[0].uvs[2][0] - (14.0 - 0.5) / 288.0).abs() < 0.0001);
        assert!((pieces[0].uvs[2][1] - (14.0 - 0.5) / 192.0).abs() < 0.0001);
        assert!((pieces[0].corners[1][0] - pieces[0].corners[0][0] - 6.0).abs() < 0.01);
        assert!((pieces[0].corners[3][1] - pieces[0].corners[0][1] - 5.0).abs() < 0.01);
        assert!((pieces[8].uvs[0][0] - (288.0 - 14.0 + 0.5) / 288.0).abs() < 0.0001);
        assert!((pieces[8].uvs[0][1] - (192.0 - 18.0 + 0.5) / 192.0).abs() < 0.0001);
    }

    #[test]
    fn inventory_window_renders_owner_failure_label() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let mut input = inventory_frame_input(&assets, &item_icons, &registry, &[], None);
        input.outcome_label = Some("Drop rejected: StateBlocked");
        let frame = inventory.frame(input).unwrap().unwrap();
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0 == "Drop rejected: StateBlocked"),
            "inventory window must present the owner-visible failure"
        );
        let quiet = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                None,
            ))
            .unwrap()
            .unwrap();
        assert!(
            quiet
                .texts
                .iter()
                .all(|text| text.content.0 != "Drop rejected: StateBlocked")
        );
    }

    #[test]
    fn inventory_tabbed_content_rails_follow_the_active_tab() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let mut body_by_scale: Vec<(u32, Vec<[[f32; 2]; 4]>)> = Vec::new();
        for selected in [0_usize, 2, 4] {
            inventory.tabs.selected_index = selected;
            for (scale_key, pixels_per_unit) in [(90_u32, 0.9_f32), (100, 1.0), (125, 1.25)] {
                let frame = inventory
                    .frame(InventoryWindowFrameInput {
                        assets: &assets,
                        item_icon_assets: &item_icons,
                        entries: &[],
                        registry: &registry,
                        viewport: viewport(),
                        pixels_per_unit,
                        cursor: None,
                        outcome_label: None,
                    })
                    .unwrap()
                    .unwrap();
                let layout = inventory
                    .layout(viewport(), pixels_per_unit)
                    .unwrap()
                    .unwrap();
                let body: Vec<_> = frame
                    .skin_quads
                    .iter()
                    .filter(|quad| quad.texture == assets.tabbed_body.texture)
                    .collect();
                assert_eq!(body.len(), 9, "inner body must stay a complete nine-slice");
                let corners: Vec<_> = body.iter().map(|quad| quad.corners).collect();
                if let Some((_, previous)) = body_by_scale.iter().find(|(key, _)| *key == scale_key)
                {
                    assert_eq!(&corners, previous);
                } else {
                    body_by_scale.push((scale_key, corners));
                }
                let border = INVENTORY_TABBED_BORDER_UNITS[0] * pixels_per_unit;
                let shoulder = INVENTORY_TAB_SHOULDER_UNITS * pixels_per_unit;
                let active = layout.tabs[selected];
                assert!(active.min[0] >= layout.inner.min[0] + border + shoulder - 0.6);
                assert!(active.max[0] <= layout.inner.max[0] - border - shoulder + 0.6);
                if selected == 0 {
                    assert!(
                        (active.min[0] - (layout.inner.min[0] + border + shoulder)).abs() < 0.6
                    );
                }
                if selected == 4 {
                    assert!(
                        (active.max[0] - (layout.inner.max[0] - border - shoulder)).abs() < 0.6
                    );
                }
                assert!(body.iter().any(|quad| {
                    (quad.corners[0][0] - layout.inner.min[0]).abs() < 0.6
                        && (quad.corners[0][1] - layout.inner.min[1]).abs() < 0.6
                        && (quad.corners[1][0] - quad.corners[0][0] - border).abs() < 0.6
                }));
                assert!(body.iter().any(|quad| {
                    (quad.corners[1][0] - layout.inner.max[0]).abs() < 0.6
                        && (quad.corners[0][1] - layout.inner.min[1]).abs() < 0.6
                        && (quad.corners[1][0] - quad.corners[0][0] - border).abs() < 0.6
                }));
                assert!(body.iter().any(|quad| {
                    (quad.corners[0][1] - layout.inner.min[1]).abs() < 0.6
                        && quad.corners[0][0] <= active.min[0] + 0.6
                        && quad.corners[1][0] >= active.max[0] - 0.6
                }));
                let rails: Vec<_> = frame
                    .skin_quads
                    .iter()
                    .filter(|quad| quad.texture == assets.tabbed_rail.texture)
                    .collect();
                assert_eq!(rails.len(), 2);
                let left = rails
                    .iter()
                    .find(|quad| (quad.corners[1][0] - active.min[0]).abs() < 0.6)
                    .expect("left rail");
                let right = rails
                    .iter()
                    .find(|quad| (quad.corners[0][0] - active.max[0]).abs() < 0.6)
                    .expect("right rail");
                assert!((left.corners[0][0] - (layout.inner.min[0] + border)).abs() < 0.6);
                assert!((right.corners[1][0] - (layout.inner.max[0] - border)).abs() < 0.6);
                let rail_height = INVENTORY_TABBED_RAIL_HEIGHT_UNITS * pixels_per_unit;
                assert!((left.corners[2][1] - left.corners[0][1] - rail_height).abs() < 0.6);
                assert!((right.corners[2][1] - right.corners[0][1] - rail_height).abs() < 0.6);
                assert!(left.corners[1][0] - left.corners[0][0] > 0.5);
                assert!(right.corners[1][0] - right.corners[0][0] > 0.5);
                assert!(left.corners[1][0] <= active.min[0] + 0.6);
                assert!(right.corners[0][0] >= active.max[0] - 0.6);
                for (other, tab) in layout.tabs.iter().enumerate() {
                    if other == selected {
                        continue;
                    }
                    let overlaps_rail = rails.iter().any(|quad| {
                        quad.corners[1][0].min(tab.max[0]) - quad.corners[0][0].max(tab.min[0])
                            > 0.5
                    });
                    assert!(
                        overlaps_rail,
                        "inactive tab {other} opened another rail gap while {selected} is active"
                    );
                }
                let body_first = frame
                    .skin_quads
                    .iter()
                    .position(|quad| quad.texture == assets.tabbed_body.texture)
                    .unwrap();
                let rail_last = frame
                    .skin_quads
                    .iter()
                    .rposition(|quad| quad.texture == assets.tabbed_rail.texture)
                    .unwrap();
                let inactive_last = frame
                    .skin_quads
                    .iter()
                    .rposition(|quad| quad.texture == assets.tabs[1].texture)
                    .unwrap();
                let active_at = frame
                    .skin_quads
                    .iter()
                    .rposition(|quad| quad.texture == assets.tabs[0].texture)
                    .unwrap();
                assert!(inactive_last < body_first);
                assert!(rail_last < active_at);
                assert!(
                    frame.skin_quads[active_at + 1..]
                        .iter()
                        .all(|quad| quad.texture != assets.tabbed_rail.texture)
                );
            }
        }

        inventory.tabs.selected_index = 0;
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let cursor = [
            (layout.tabs[0].min[0] + layout.tabs[0].max[0]) * 0.5,
            (layout.tabs[0].min[1] + layout.tabs[0].max[1]) * 0.5,
        ];
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        let pressed = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        assert!(
            pressed
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.tabs[3].texture)
        );
        let rails: Vec<_> = pressed
            .skin_quads
            .iter()
            .filter(|quad| quad.texture == assets.tabbed_rail.texture)
            .collect();
        assert_eq!(rails.len(), 2);
        assert!((rails[0].corners[1][0] - layout.tabs[0].min[0]).abs() < 0.6);
        assert!((rails[1].corners[0][0] - layout.tabs[0].max[0]).abs() < 0.6);
        assert_eq!(
            pressed
                .skin_quads
                .iter()
                .filter(|quad| quad.texture == assets.tabbed_body.texture)
                .count(),
            9
        );
        let pressed_body = pressed
            .skin_quads
            .iter()
            .position(|quad| quad.texture == assets.tabbed_body.texture)
            .unwrap();
        let pressed_rail = pressed
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabbed_rail.texture)
            .unwrap();
        let pressed_tab = pressed
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabs[3].texture)
            .unwrap();
        let inactive_tab = pressed
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabs[1].texture)
            .unwrap();
        assert!(inactive_tab < pressed_body);
        assert!(pressed_rail < pressed_tab);

        let hover_cursor = [
            (layout.tabs[2].min[0] + layout.tabs[2].max[0]) * 0.5,
            (layout.tabs[2].min[1] + layout.tabs[2].max[1]) * 0.5,
        ];
        let hover = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(hover_cursor),
            ))
            .unwrap()
            .unwrap();
        let hover_body = hover
            .skin_quads
            .iter()
            .position(|quad| quad.texture == assets.tabbed_body.texture)
            .unwrap();
        let hover_tab = hover
            .skin_quads
            .iter()
            .position(|quad| quad.texture == assets.tabs[2].texture)
            .unwrap();
        let hover_active = hover
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabs[0].texture)
            .unwrap();
        let hover_rail = hover
            .skin_quads
            .iter()
            .rposition(|quad| quad.texture == assets.tabbed_rail.texture)
            .unwrap();
        assert!(hover_tab < hover_body);
        assert!(hover_rail < hover_active);
    }

    #[test]
    fn inventory_item_uv_quad_maps_an_arbitrary_region_once() {
        let quad = compose_uv_quad(
            ScreenRect {
                min: [2.0, 3.0],
                max: [42.0, 33.0],
            },
            SpriteTextureId::from_raw(9),
            [0.15, 0.25],
            [0.55, 0.8],
        )
        .unwrap();
        assert_eq!(
            quad.uvs,
            [[0.15, 0.25], [0.55, 0.25], [0.55, 0.8], [0.15, 0.8]]
        );
        assert_eq!(quad.corners[0], [2.0, 3.0]);
        assert_eq!(quad.corners[2], [42.0, 33.0]);
    }

    #[test]
    fn inventory_tooltip_padding_keeps_text_inside_the_body() {
        let assets = synthetic_inventory_assets();
        let registry = ContentRegistry::new();
        let entry = InventoryEntry {
            slot: 0,
            item_instance_id: ItemInstanceId::from_raw(3),
            definition: ContentId::from_authored("item.unknown.tooltip_padding").unwrap(),
            quantity: 1,
        };
        let cursor = [40.0, 50.0];
        let frame =
            inventory_tooltip_frame(&assets, &registry, &entry, cursor, viewport(), 1.0).unwrap();
        let bounds = inventory_tooltip_bounds(cursor, viewport(), 1.0, false).unwrap();
        let padding = INVENTORY_TOOLTIP_PADDING_UNITS;
        assert!((padding - 12.0).abs() < 0.01);
        let font = INVENTORY_TOOLTIP_FONT_SIZE_UNITS;
        for text in &frame.texts {
            assert!(text.anchor[0] >= bounds.min[0] + padding - 0.01);
            assert!(text.anchor[1] >= bounds.min[1] + padding - 0.01);
            let max_width = text.max_width.expect("tooltip text width");
            assert!(text.anchor[0] + max_width <= bounds.max[0] - padding + 0.01);
            assert!(text.anchor[1] + font <= bounds.max[1] - padding + 0.01);
        }
    }

    #[test]
    fn inventory_menu_button_tracks_hover_and_press_without_opening_a_menu() {
        let assets = synthetic_inventory_assets();
        let registry = inventory_registry();
        let item_icons = placeholder_item_icons(&registry);
        let mut inventory = InventoryWindow::new(assets.metrics);
        inventory.apply_key(
            PhysicalKey::Code(KeyCode::KeyI),
            ElementState::Pressed,
            false,
        );
        let layout = inventory.layout(viewport(), 1.0).unwrap().unwrap();
        let cursor = [
            (layout.menu_button.min[0] + layout.menu_button.max[0]) * 0.5,
            (layout.menu_button.min[1] + layout.menu_button.max[1]) * 0.5,
        ];
        let hover = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        assert!(
            hover
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.menu[1].texture)
        );
        assert!(inventory.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        let pressed = inventory
            .frame(inventory_frame_input(
                &assets,
                &item_icons,
                &registry,
                &[],
                Some(cursor),
            ))
            .unwrap()
            .unwrap();
        assert!(
            pressed
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.menu[2].texture)
        );
        assert!(inventory.apply_pointer_button(
            ElementState::Released,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert_eq!(inventory.tabs.selected_index(), 0);
        assert_eq!(inventory.take_completed_click(), None);
        assert_eq!(inventory.take_completed_drag(), None);
    }

    #[test]
    fn inventory_v2_assets_load_compatible_state_families() {
        let mut runtime = AssetRuntime::new();
        let assets = InventoryV2Assets::load(&mut runtime).unwrap();
        assert_eq!(assets.slots[0].size_px, assets.slots[1].size_px);
        assert_eq!(assets.slots[1].size_px, assets.slots[2].size_px);
        assert_eq!(assets.tabs[0].size_px, assets.tabs[3].size_px);
        assert_eq!(assets.close[0].size_px, assets.close[2].size_px);
        assert_eq!(assets.menu[0].size_px, assets.menu[1].size_px);
        assert_eq!(assets.menu[1].size_px, assets.menu[2].size_px);
        assert_eq!(assets.tabbed_body.size_px, [288, 192]);
        assert_eq!(assets.tabbed_body.slice_ltrb, [8, 8, 8, 8]);
        assert_eq!(assets.tabbed_rail.size_px, [64, 8]);
        assert_ne!(assets.tabbed_body.texture, assets.panel.texture);
        assert!(assets.metrics.tab_overlap > 0.0);
        let size = assets.metrics.window_size().unwrap();
        assert!((280.0..=310.0).contains(&size[0]));
        assert!((300.0..=330.0).contains(&size[1]));
        assert!(assets.metrics.window_size().is_ok());
    }

    #[test]
    fn equipment_v2_assets_resolve_by_logical_name() {
        let mut runtime = AssetRuntime::new();
        let assets = EquipmentV2Assets::load(&mut runtime).unwrap();
        assert_eq!(assets.slots[0].size_px, [72, 72]);
        assert_eq!(assets.slots[1].size_px, [72, 72]);
        assert_ne!(assets.slots[0].texture, assets.slots[1].texture);
        assert_eq!(assets.helmet.size_px, [48, 48]);
        assert_eq!(assets.close[0].size_px, assets.close[1].size_px);
        assert_eq!(assets.close[1].size_px, assets.close[2].size_px);
        assert_ne!(assets.close[0].texture, assets.close[2].texture);
        assert_ne!(assets.panel.texture, assets.header.texture);
        assert!(assets.panel.slice_ltrb.iter().all(|inset| *inset > 0));
        assert!(assets.header.slice_ltrb.iter().all(|inset| *inset > 0));
        let size = equipment_window_size();
        assert!((145.0..=175.0).contains(&size[0]));
        assert!((205.0..=235.0).contains(&size[1]));
        assert_ne!(size, [250.0, 300.0]);
    }

    #[test]
    fn equipment_layout_keeps_six_ordered_slots_and_matching_hits() {
        let assets = synthetic_equipment_assets();
        let registry = inventory_registry();
        let icons = placeholder_item_icons(&registry);
        let mut equipment = EquipmentWindow::default();
        assert!(equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false
        ));
        let frame = equipment
            .frame(equipment_frame_input(&assets, &icons, None, None, 1.0))
            .unwrap()
            .unwrap();
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        assert_eq!(layout.slots.len(), EquipmentSlot::COUNT);
        assert_eq!(equipment.slot_hit_regions, layout.slots.to_vec());
        let slot_quads: Vec<_> = frame
            .skin_quads
            .iter()
            .filter(|quad| {
                quad.texture == assets.slots[0].texture || quad.texture == assets.slots[1].texture
            })
            .collect();
        assert_eq!(slot_quads.len(), EquipmentSlot::COUNT);
        for (quad, hit) in slot_quads.iter().zip(equipment.slot_hit_regions.iter()) {
            assert_eq!(quad.corners[0], hit.min);
            assert_eq!(quad.corners[2], hit.max);
            assert_eq!(quad.tint, [1.0, 1.0, 1.0, 1.0]);
        }
        assert!(layout.slots[1].min[0] > layout.slots[0].max[0]);
        assert!((layout.slots[0].min[1] - layout.slots[1].min[1]).abs() < 0.01);
        assert!(layout.slots[2].min[1] > layout.labels[0].max[1]);
        assert!(layout.labels[0].min[1] + 0.01 >= layout.slots[0].max[1]);
        for (index, slot) in EquipmentSlot::ALL.iter().enumerate() {
            assert_eq!(*slot as u8 as usize, index);
            assert_eq!(
                frame.texts[index + 1].content.0,
                EQUIPMENT_SLOT_LABELS[index]
            );
            assert!(layout.window.contains(layout.slots[index].min));
            assert!(layout.window.contains(layout.slots[index].max));
            assert!(layout.slots[index].min[1] >= layout.header.max[1]);
        }
        assert_eq!(frame.texts[0].content.0, "Equipment");
        assert!(
            frame
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.helmet.texture)
        );
        assert!(
            frame
                .skin_quads
                .iter()
                .any(|quad| quad.texture == assets.close[0].texture)
        );
        assert!((layout.slots[0].width() - EQUIPMENT_SLOT_SIZE_UNITS).abs() < 0.01);
        assert!(layout.close_button.max[0] <= layout.header.max[0] + 0.01);
        assert!(layout.close_button.max[1] <= layout.header.max[1] + 0.01);
        assert!(layout.helmet.max[0] < layout.close_button.min[0]);
        assert!(layout.header.contains(layout.close_button.min));
    }

    #[test]
    fn equipment_slot_hover_uses_v2_artwork_without_tint() {
        let assets = synthetic_equipment_assets();
        let registry = inventory_registry();
        let icons = placeholder_item_icons(&registry);
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let slot = layout.slots[EquipmentSlot::Gloves as usize];
        let cursor = [
            (slot.min[0] + slot.max[0]) * 0.5,
            (slot.min[1] + slot.max[1]) * 0.5,
        ];
        let frame = equipment
            .frame(equipment_frame_input(
                &assets,
                &icons,
                None,
                Some(cursor),
                1.0,
            ))
            .unwrap()
            .unwrap();
        let slot_quads: Vec<_> = frame
            .skin_quads
            .iter()
            .filter(|quad| {
                quad.texture == assets.slots[0].texture || quad.texture == assets.slots[1].texture
            })
            .collect();
        assert_eq!(slot_quads.len(), EquipmentSlot::COUNT);
        for (index, quad) in slot_quads.iter().enumerate() {
            let expected = if index == EquipmentSlot::Gloves as usize {
                assets.slots[1].texture
            } else {
                assets.slots[0].texture
            };
            assert_eq!(quad.texture, expected);
            assert_eq!(quad.tint, [1.0, 1.0, 1.0, 1.0]);
        }
    }

    #[test]
    fn equipment_item_and_drag_preview_sample_uvs_once() {
        let assets = synthetic_equipment_assets();
        let registry = inventory_registry();
        let icons = placeholder_item_icons(&registry);
        let sword = ContentId::from_authored("equipment.debug.practice_sword").expect("sword id");
        let mut replicated = ReplicatedEquipment::empty();
        assert!(replicated.set(EquipmentSlot::Weapon as u8, Some(sword)));
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let resting = equipment
            .frame(equipment_frame_input(
                &assets,
                &icons,
                Some(replicated),
                None,
                1.0,
            ))
            .unwrap()
            .unwrap();
        assert_eq!(resting.item_quads.len(), 1);
        assert!(resting.drag_preview.is_empty());
        let icon = icons.resolve(sword);
        let slot = equipment.layout(viewport(), 1.0).unwrap().unwrap().slots
            [EquipmentSlot::Weapon as usize];
        let bounds = fit_item_icon(slot, icon.dimensions_px, 1.0).unwrap();
        let expected = compose_uv_quad(bounds, icon.texture, icon.uv_min, icon.uv_max).unwrap();
        assert_eq!(resting.item_quads[0].corners, expected.corners);
        assert_eq!(resting.item_quads[0].uvs, expected.uvs);
        assert_eq!(resting.item_quads[0].uvs[0], icon.uv_min);
        assert_eq!(resting.item_quads[0].uvs[2], icon.uv_max);
        assert!(slot.contains(resting.item_quads[0].corners[0]));
        assert!(slot.contains(resting.item_quads[0].corners[2]));

        let cursor = [
            (slot.min[0] + slot.max[0]) * 0.5,
            (slot.min[1] + slot.max[1]) * 0.5,
        ];
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(cursor),
            viewport(),
            1.0
        ));
        assert!(equipment.pointer_moved(
            [cursor[0] + ITEM_DRAG_THRESHOLD_PX + 2.0, cursor[1]],
            viewport(),
            1.0
        ));
        let drag_cursor = [cursor[0] + 28.0, cursor[1] + 10.0];
        let dragging = equipment
            .frame(equipment_frame_input(
                &assets,
                &icons,
                Some(replicated),
                Some(drag_cursor),
                1.0,
            ))
            .unwrap()
            .unwrap();
        assert!(dragging.item_quads.is_empty());
        assert_eq!(dragging.drag_preview.len(), 1);
        let expected_drag = inventory_drag_preview(icon, drag_cursor, 1.0).unwrap();
        assert_eq!(dragging.drag_preview[0].corners, expected_drag.corners);
        assert_eq!(dragging.drag_preview[0].uvs, expected_drag.uvs);
        assert_eq!(dragging.drag_preview[0].uvs[0], icon.uv_min);
        assert_eq!(dragging.drag_preview[0].uvs[2], icon.uv_max);
    }

    #[test]
    fn equipment_header_and_close_scale_with_ui_scale() {
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let mut reference: Option<([f32; 2], [f32; 2])> = None;
        for scale in [0.9_f32, 1.0, 1.25] {
            let layout = equipment.layout(viewport(), scale).unwrap().unwrap();
            assert!((layout.header.height() - INVENTORY_HEADER_HEIGHT_UNITS * scale).abs() < 0.05);
            assert!(
                (layout.close_button.width() - INVENTORY_CLOSE_SIZE_UNITS * scale).abs() < 0.05
            );
            assert!((layout.close_button.height() - layout.close_button.width()).abs() < 0.05);
            assert!((layout.slots[0].width() - EQUIPMENT_SLOT_SIZE_UNITS * scale).abs() < 0.05);
            assert!((layout.window.width() - equipment_window_size()[0] * scale).abs() < 0.05);
            assert!((layout.window.height() - equipment_window_size()[1] * scale).abs() < 0.05);
            assert!(layout.header.contains(layout.close_button.min));
            assert!(layout.close_button.max[0] <= layout.header.max[0] + 0.01);
            assert!(layout.close_button.max[1] <= layout.header.max[1] + 0.01);
            let close_offset = [
                (layout.close_button.min[0] - layout.window.min[0]) / scale,
                (layout.close_button.min[1] - layout.window.min[1]) / scale,
            ];
            let header_offset = [
                (layout.header.min[0] - layout.window.min[0]) / scale,
                (layout.header.min[1] - layout.window.min[1]) / scale,
            ];
            if let Some((previous_close, previous_header)) = reference {
                assert!((close_offset[0] - previous_close[0]).abs() < 0.05);
                assert!((close_offset[1] - previous_close[1]).abs() < 0.05);
                assert!((header_offset[0] - previous_header[0]).abs() < 0.05);
                assert!((header_offset[1] - previous_header[1]).abs() < 0.05);
            }
            reference = Some((close_offset, header_offset));
        }
    }

    #[test]
    fn equipment_header_drag_moves_the_window_and_close_hides_it() {
        let mut equipment = EquipmentWindow::default();
        equipment.apply_key(
            PhysicalKey::Code(KeyCode::KeyO),
            ElementState::Pressed,
            false,
        );
        let layout = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        let header_point = [
            (layout.helmet.max[0] + layout.close_button.min[0]) * 0.5,
            (layout.header.min[1] + layout.header.max[1]) * 0.5,
        ];
        assert!(layout.header.contains(header_point));
        assert!(!layout.close_button.contains(header_point));
        assert!(layout.slots.iter().all(|slot| !slot.contains(header_point)));
        let before = layout.window.min;
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(header_point),
            viewport(),
            1.0
        ));
        assert!(equipment.pointer_moved(
            [header_point[0] + 36.0, header_point[1] + 18.0],
            viewport(),
            1.0
        ));
        let moved = equipment.layout(viewport(), 1.0).unwrap().unwrap();
        assert!(moved.window.min[0] > before[0] + 10.0);
        assert!(moved.window.min[1] > before[1] + 5.0);
        assert!(equipment.is_visible());
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some([header_point[0] + 36.0, header_point[1] + 18.0]),
            viewport(),
            1.0
        ));
        let close = equipment
            .layout(viewport(), 1.0)
            .unwrap()
            .unwrap()
            .close_button
            .min;
        assert!(equipment.apply_pointer_button(
            ElementState::Pressed,
            Some(close),
            viewport(),
            1.0
        ));
        assert!(equipment.apply_pointer_button(
            ElementState::Released,
            Some(close),
            viewport(),
            1.0
        ));
        assert!(!equipment.is_visible());
    }

    #[test]
    fn gameplay_hud_live_mode_shows_only_authoritative_sections() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let hud = GameplayHud::default();
        let frame = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((42.0, 50.0)),
                    channel: 2,
                    map_name: Some("map.dev.start"),
                    attributes_enabled: false,
                    skills_enabled: false,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"Ariel"));
        assert!(labels.contains(&"Ch 3 · map.dev.start"));
        assert!(labels.contains(&"HP"));
        assert!(labels.contains(&"[42 / 50]"));
        assert!(!labels.iter().any(|label| label.starts_with("LV.")));
        assert!(!labels.contains(&"MP"));
        assert!(!labels.contains(&"STA"));
        assert!(!labels.contains(&"EXP"));
        assert!(frame.skin_quads.len() <= 128);
    }

    #[test]
    fn gameplay_hud_buttons_consume_pointer_only_for_enabled_actions() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let mut hud = GameplayHud::default();
        let frame = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((42.0, 50.0)),
                    channel: 0,
                    map_name: None,
                    attributes_enabled: false,
                    skills_enabled: false,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        let inventory_bounds = frame
            .button_hits
            .iter()
            .find_map(|(action, bounds, _)| {
                (*action == GameplayHudAction::OpenInventory).then_some(*bounds)
            })
            .unwrap();
        let inventory_cursor = [
            (inventory_bounds.min[0] + inventory_bounds.max[0]) * 0.5,
            (inventory_bounds.min[1] + inventory_bounds.max[1]) * 0.5,
        ];
        assert_eq!(
            hud.apply_pointer_button(&frame, ElementState::Pressed, Some(inventory_cursor)),
            None
        );
        assert_eq!(
            hud.apply_pointer_button(&frame, ElementState::Released, Some(inventory_cursor)),
            Some(GameplayHudAction::OpenInventory)
        );

        assert!(frame.button_hits.iter().all(|(action, _, _)| *action
            != GameplayHudAction::OpenAttributes
            && *action != GameplayHudAction::OpenSkills));
    }

    #[test]
    fn gameplay_hud_preview_expands_upward_without_moving_bottom_anchor() {
        let live = gameplay_hud_bounds(viewport(), 1.0, false).unwrap();
        let preview = gameplay_hud_bounds(viewport(), 1.0, true).unwrap();
        assert!((live.max[1] - preview.max[1]).abs() < 0.01);
        assert!(preview.min[1] < live.min[1]);
        assert!((live.min[0] - preview.min[0]).abs() < 0.01);
        assert!((live.max[0] - preview.max[0]).abs() < 0.01);
        assert!(live.height() <= 64.0);
        assert!((live.max[1] - (viewport().y + viewport().height) as f32).abs() < 0.01);
    }

    #[test]
    fn gameplay_hud_bottom_safe_world_scales_with_surface() {
        let tall = gameplay_hud_bottom_safe_world(9.0, 720, 1.0, false);
        let short = gameplay_hud_bottom_safe_world(9.0, 360, 1.0, false);
        assert!(tall > 0.0);
        assert!(short > tall);
        assert!((tall - gameplay_hud_height_units(false) * 9.0 / 720.0).abs() < 0.001);
    }

    #[test]
    fn gameplay_hud_loads_hud_v1_art_kit_assets() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        assert_eq!(assets.rail.size_px, [48, 40]);
        assert_eq!(assets.track.size_px, [104, 18]);
        assert_eq!(assets.hp.size_px, [24, 10]);
        assert_eq!(assets.empty.size_px, [24, 10]);
        assert_eq!(assets.trail.size_px, [24, 10]);
        assert_eq!(assets.icons_32[0].size_px, [32, 32]);
        assert_eq!(assets.icons_64[4].size_px, [64, 64]);
        assert_eq!(
            runtime.texture_for_key("hud_rail"),
            Some(assets.rail.texture)
        );
        assert_eq!(
            runtime.texture_for_key("hud_character_32"),
            Some(assets.icons_32[0].texture)
        );
    }

    #[test]
    fn gameplay_hud_segment_fill_clips_partial_segments() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let mut hud = GameplayHud::default();
        hud.tick_hp(Some("Ariel"), Some((51.0, 100.0)), Duration::ZERO);
        let mid = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((51.0, 100.0)),
                    channel: 0,
                    map_name: None,
                    attributes_enabled: true,
                    skills_enabled: true,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        hud.tick_hp(Some("Ariel"), Some((59.0, 100.0)), Duration::ZERO);
        let high = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((59.0, 100.0)),
                    channel: 0,
                    map_name: None,
                    attributes_enabled: true,
                    skills_enabled: true,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        assert_ne!(mid.skin_quads.len(), 0);
        // Continuous clip must differentiate partial fills that share a segment count.
        assert_ne!(
            mid.skin_quads
                .iter()
                .map(|quad| (quad.corners, quad.uvs))
                .collect::<Vec<_>>(),
            high.skin_quads
                .iter()
                .map(|quad| (quad.corners, quad.uvs))
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn gameplay_hud_preview_stays_isolated_from_live_labels() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let hud = GameplayHud::default();
        let frame = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("Ariel"),
                    health: Some((42.0, 50.0)),
                    channel: 0,
                    map_name: Some("map.dev.start"),
                    attributes_enabled: true,
                    skills_enabled: true,
                },
                Some(GameplayHudPreviewData {
                    profession: "Beginner",
                    level: 12,
                    hp: (92.0, 100.0),
                    mp: (34.0, 60.0),
                    stamina: (55.0, 80.0),
                    xp: (1_280, 2_000),
                }),
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"LV."));
        assert!(labels.contains(&"12"));
        assert!(labels.contains(&"Beginner"));
        assert!(labels.contains(&"MP"));
        assert!(labels.contains(&"STA"));
        assert!(labels.contains(&"EXP"));
        assert!(labels.contains(&"MENU"));
        assert!(labels.contains(&"SHORTCUT"));
        assert!(labels.contains(&"Local"));
        assert!(frame.skin_quads.len() <= 128);
        assert!(frame.button_hits.iter().all(|(action, _, _)| {
            matches!(
                action,
                GameplayHudAction::OpenAttributes
                    | GameplayHudAction::OpenSkills
                    | GameplayHudAction::OpenInventory
                    | GameplayHudAction::OpenEquipment
                    | GameplayHudAction::OpenSettings
            )
        }));
        assert!(!frame.button_hits.is_empty());
    }

    #[test]
    fn gameplay_hud_character_switch_resets_hp_visuals() {
        let mut runtime = AssetRuntime::new();
        let assets = GameplayHudAssets::load(&mut runtime).unwrap();
        let mut hud = GameplayHud::default();
        hud.tick_hp(Some("A"), Some((80.0, 100.0)), Duration::ZERO);
        hud.tick_hp(
            Some("A"),
            Some((20.0, 100.0)),
            Duration::from_millis(16),
        );
        let damaged = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("A"),
                    health: Some((20.0, 100.0)),
                    channel: 0,
                    map_name: None,
                    attributes_enabled: true,
                    skills_enabled: true,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        hud.tick_hp(Some("B"), Some((100.0, 100.0)), Duration::ZERO);
        let switched = hud
            .frame(
                &assets,
                GameplayHudLiveData {
                    character_name: Some("B"),
                    health: Some((100.0, 100.0)),
                    channel: 0,
                    map_name: None,
                    attributes_enabled: true,
                    skills_enabled: true,
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap();
        assert!(damaged.texts.iter().any(|text| text.content.0 == "[20 / 100]"));
        assert!(switched.texts.iter().any(|text| text.content.0 == "[100 / 100]"));
        assert_ne!(
            damaged
                .skin_quads
                .iter()
                .map(|quad| quad.corners)
                .collect::<Vec<_>>(),
            switched
                .skin_quads
                .iter()
                .map(|quad| quad.corners)
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn attributes_window_live_mode_omits_unavailable_progression_rows() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = AttributesWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyC),
            ElementState::Pressed,
            false
        ));
        let frame = window
            .frame(
                &assets,
                AttributesLiveData {
                    character_name: Some("Ariel".to_owned()),
                    health: Some((42.0, 50.0)),
                },
                None,
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"CHARACTER"));
        assert!(labels.contains(&"Ariel"));
        assert!(!labels.contains(&"Character"));
        assert!(labels.contains(&"HP  42 / 50"));
        assert!(!labels.iter().any(|label| label.starts_with("Profession")));
        assert!(!labels.iter().any(|label| label.starts_with("STR")));
        assert!(!labels.iter().any(|label| label.contains("Physical Attack")));
    }

    #[test]
    fn attributes_window_preview_shows_full_future_layout() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = AttributesWindow::default();
        window.open();
        let frame = window
            .frame(
                &assets,
                AttributesLiveData {
                    character_name: Some("Ariel".to_owned()),
                    health: Some((42.0, 50.0)),
                },
                Some(AttributesPreviewData {
                    profession: "Beginner",
                    level: 12,
                    xp: (1_280, 2_000),
                    attribute_points: 5,
                    primary: [14, 12, 13, 15, 10, 11],
                    base: [12, 12, 12, 12, 10, 10],
                    equipment: [2, 0, 1, 3, 0, 1],
                    derived: [28, 16, 22, 14, 110, 95, 8, 100],
                    mp: (34.0, 60.0),
                    stamina: (55.0, 80.0),
                }),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.iter().any(|label| label.starts_with("Profession")));
        assert!(labels.iter().any(|label| label.starts_with("STR")));
        assert!(labels.iter().any(|label| label.contains("Physical Attack")));
        assert!(labels.iter().any(|label| label.starts_with("MP")));
    }

    #[test]
    fn skills_window_live_mode_lists_authoritative_entries_without_progression() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = SkillsWindow::default();
        assert!(window.apply_key(
            PhysicalKey::Code(KeyCode::KeyK),
            ElementState::Pressed,
            false
        ));
        let live = SkillsLiveData {
            entries: vec![
                SkillEntryView {
                    name: "Basic Punch".to_owned(),
                    description: "Unarmed melee strike available without a weapon.".to_owned(),
                    source: SkillSourceKind::Innate,
                    availability: "Usable".to_owned(),
                    cooldown: "—".to_owned(),
                },
                SkillEntryView {
                    name: "Dash".to_owned(),
                    description: "Short grounded burst of movement.".to_owned(),
                    source: SkillSourceKind::Learned,
                    availability: "On cooldown".to_owned(),
                    cooldown: "~1.0s remaining".to_owned(),
                },
            ],
        };
        let frame = window
            .frame(&assets, &live, None, viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.contains(&"SKILLS"));
        assert!(labels.iter().any(|label| label.contains("Basic Punch")));
        assert!(labels.iter().any(|label| label.contains("[Innate]")));
        assert!(labels.iter().any(|label| label.contains("Dash")));
        assert!(
            labels
                .iter()
                .any(|label| label.contains("~1.0s remaining"))
        );
        assert!(!labels.iter().any(|label| label.starts_with("Skill Points")));
        assert!(!labels.iter().any(|label| label.contains("Upgrade")));
    }

    #[test]
    fn skills_window_multiline_description_does_not_overlap_status() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = SkillsWindow::default();
        window.open();
        let live = SkillsLiveData {
            entries: vec![SkillEntryView {
                name: "Very Long Skill Name That May Wrap Across The Header".to_owned(),
                description: "This description is intentionally long enough that it wraps onto multiple lines inside the skills window content column so status text cannot reuse a fixed one-row advance.".to_owned(),
                source: SkillSourceKind::Equipment,
                availability: "Usable".to_owned(),
                cooldown: "—".to_owned(),
            }],
        };
        let frame = window
            .frame(&assets, &live, None, viewport(), 1.0, None)
            .unwrap()
            .unwrap();
        let description = frame
            .texts
            .iter()
            .find(|text| text.content.0.contains("intentionally long"))
            .expect("description");
        let status = frame
            .texts
            .iter()
            .find(|text| text.content.0.contains("Usable"))
            .expect("status");
        let description_bottom = description.anchor[1]
            + super::measure_text(description, 1.0)
                .map(|metrics| metrics.height)
                .unwrap_or(15.0);
        assert!(
            status.anchor[1] >= description_bottom - 0.5,
            "status overlapped description: status_y={} description_bottom={}",
            status.anchor[1],
            description_bottom
        );
    }

    #[test]
    fn skills_window_preview_exposes_future_progression_layout() {
        let mut runtime = AssetRuntime::new();
        let assets = SettingsV2Assets::load(&mut runtime).unwrap();
        let mut window = SkillsWindow::default();
        window.open();
        let frame = window
            .frame(
                &assets,
                &SkillsLiveData {
                    entries: vec![SkillEntryView {
                        name: "Basic Punch".to_owned(),
                        description: "Unarmed melee strike available without a weapon.".to_owned(),
                        source: SkillSourceKind::Innate,
                        availability: "Usable".to_owned(),
                        cooldown: "—".to_owned(),
                    }],
                },
                Some(SkillsPreviewData {
                    skill_points: 3,
                    rank: 1,
                    rank_cap: 5,
                    next_rank_effect: "+1 strike damage",
                    advancement_requirement: "Level 15",
                }),
                viewport(),
                1.0,
                None,
            )
            .unwrap()
            .unwrap();
        let labels: Vec<&str> = frame
            .texts
            .iter()
            .map(|text| text.content.0.as_str())
            .collect();
        assert!(labels.iter().any(|label| label.starts_with("Skill Points")));
        assert!(labels.iter().any(|label| label.starts_with("Rank")));
        assert!(labels.iter().any(|label| label.contains("Upgrade")));
    }


    #[test]
    fn settings_change_channel_label_never_invents_membership() {
        let known = SettingsSessionState {
            first_channel: 1,
            current_channel: Some(3),
            pending_channel: None,
            max_channel: 3,
        };
        assert_eq!(
            settings_control_name(SettingsControl::ChangeChannel, known),
            "Change Channel — CH. 3"
        );
        let unknown = SettingsSessionState {
            current_channel: None,
            ..known
        };
        assert_eq!(
            settings_control_name(SettingsControl::ChangeChannel, unknown),
            "Change Channel — …"
        );
        assert_eq!(
            settings_control_value(SettingsControl::ChangeChannel, DisplaySettings::default_dev(), known),
            "OPEN ▼"
        );
    }

    #[test]
    fn channel_rows_mark_current_full_and_down_unselectable() {
        use purgatory_protocol::ChannelDirectoryRowStatus as S;
        assert!(channel_row_kind_for_tests(S::Up, 2, Some(1)).selectable());
        assert!(!channel_row_kind_for_tests(S::Up, 1, Some(1)).selectable());
        assert!(!channel_row_kind_for_tests(S::Full, 2, Some(1)).selectable());
        assert!(!channel_row_kind_for_tests(S::Down, 2, Some(1)).selectable());
        assert_eq!(
            channel_row_kind_for_tests(S::Full, 2, Some(1)).label(),
            "Full"
        );
    }

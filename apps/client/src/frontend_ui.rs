//! Production frontend presentation and input. Navigation stays in FrontendRuntime.
use purgatory_common::{DEV_LOGIN_MAX_LEN, DevLogin};
use winit::keyboard::{Key, KeyCode, NamedKey, PhysicalKey};

use crate::frontend_runtime::{
    CHARACTER_NAME_MAX, CharacterAreaMode, CharacterSlotState, CreationState, FrontendAction,
    FrontendRuntime, FrontendSession, FrontendStage,
};
use crate::platform_clipboard::UiClipboard;
use crate::renderer::{
    DrawQuad, PixelViewport, SpriteTextureId, TextAlignment, TextBlock, TextContent, TextStyle,
    UiRect, UiTexturedQuad, UiTexturedRect,
};
use crate::ui_controls::UiTextNav;
use crate::ui_panel::ScreenRect;
use crate::ui_textbox::{
    UiTextBoxDraw, UiTextBoxProfile, UiTextBoxSkin, UiTextBoxState, UiTextBoxStyle,
    UiTextEditPolicy, UiTextKeyOutcome, UiTextMode, draw_textbox, textbox_local_x, textbox_metrics,
};
use std::time::Instant;

#[derive(Clone, Copy)]
pub(crate) struct FrontendUiAssets {
    pub(crate) logo: SpriteTextureId,
    pub(crate) logo_aspect: f32,
    pub(crate) textbox_ui: UiTextBoxSkin,
}

pub(crate) struct FrontendView<'a> {
    pub(crate) runtime: &'a FrontendRuntime,
    pub(crate) login: &'a str,
    pub(crate) status: &'a str,
    pub(crate) client_version: &'a str,
    pub(crate) server_version: &'a str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Control {
    Username,
    Password,
    /// Switch between signing in and creating an account.
    ToggleRegister,
    CharacterName,
    Action(FrontendAction),
}

/// Longest password accepted by the account service (ADR-0079).
pub(crate) const PASSWORD_MAX_BYTES: usize = 128;

/// What the login panel will do on Continue.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LoginForm {
    has_password: bool,
    register: bool,
    allow_dev_login: bool,
}

impl LoginForm {
    /// Name valid, and either a password or (development builds) none.
    fn can_continue(self, login: &str) -> bool {
        DevLogin::parse(login).is_ok() && (self.has_password || self.allow_dev_login)
    }

    fn continue_label(self) -> &'static str {
        match (self.has_password, self.register) {
            (false, _) => "CONTINUE (DEV LOGIN)",
            (true, false) => "LOG IN",
            (true, true) => "CREATE ACCOUNT",
        }
    }
}

pub(crate) struct FrontendUi {
    username: UiTextBoxState,
    character_name: UiTextBoxState,
    password_focused: bool,
    pressed: Option<Control>,
    /// Held only until Continue hands it to the network thread.
    password: String,
    register: bool,
    /// Empty password means a development login (`dev-login` feature).
    allow_dev_login: bool,
}

// Derivable only in a shipping build, where `cfg!(... "dev-login")` is false;
// a derive would turn development logins off in every build.
#[allow(clippy::derivable_impls)]
impl Default for FrontendUi {
    fn default() -> Self {
        Self {
            username: UiTextBoxState::default(),
            character_name: UiTextBoxState::default(),
            password_focused: false,
            pressed: None,
            password: String::new(),
            register: false,
            allow_dev_login: cfg!(any(test, feature = "dev-login")),
        }
    }
}

impl FrontendUi {
    pub(crate) fn reset_input(&mut self) {
        self.username.blur();
        self.character_name.blur();
        self.password_focused = false;
        self.username.clear_sensitive();
        self.character_name.clear_sensitive();
        self.pressed = None;
    }

    fn username_policy() -> UiTextEditPolicy {
        UiTextEditPolicy {
            mode: UiTextMode::Text,
            max_chars: DEV_LOGIN_MAX_LEN,
            accept: |ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || matches!(ch, '_' | '.'),
            enabled: true,
            read_only: false,
            invalid: false,
        }
    }

    fn character_policy() -> UiTextEditPolicy {
        UiTextEditPolicy {
            mode: UiTextMode::Text,
            max_chars: CHARACTER_NAME_MAX,
            accept: |ch| ch.is_ascii_alphanumeric(),
            enabled: true,
            read_only: false,
            invalid: false,
        }
    }

    fn field_metrics(bounds: ScreenRect, scale: f32) -> crate::ui_controls::UiTextMetrics {
        textbox_metrics(
            UiTextBoxProfile::for_style(UiTextBoxStyle::Ui),
            bounds,
            scale,
        )
    }

    fn login_form(&self) -> LoginForm {
        LoginForm {
            has_password: !self.password.is_empty(),
            register: self.register,
            allow_dev_login: self.allow_dev_login,
        }
    }

    /// The login to send for `username`, taking the typed password out of
    /// the UI. `None` when the form cannot continue.
    pub(crate) fn take_login_request(
        &mut self,
        username: &str,
    ) -> Option<crate::network::LoginRequest> {
        if !self.login_form().can_continue(username) {
            return None;
        }
        if self.password.is_empty() {
            return Some(crate::network::LoginRequest::Dev {
                name: username.to_string(),
                preferred_channel: None,
            });
        }
        Some(crate::network::LoginRequest::Account {
            username: username.to_string(),
            password: std::mem::take(&mut self.password),
            register: self.register,
            preferred_channel: None,
        })
    }

    /// Account credentials for directory discovery without consuming the password.
    pub(crate) fn account_discover_request(
        &self,
        username: &str,
    ) -> Option<(String, String, bool)> {
        if self.password.is_empty() || !self.login_form().can_continue(username) {
            return None;
        }
        Some((username.to_string(), self.password.clone(), self.register))
    }

    /// Connect request for a chosen authoritative channel (DEV or Account).
    pub(crate) fn take_account_login_for_channel(
        &mut self,
        username: &str,
        channel: u32,
    ) -> Option<crate::network::LoginRequest> {
        if self.password.is_empty() {
            if !self.login_form().can_continue(username) {
                return None;
            }
            return Some(crate::network::LoginRequest::Dev {
                name: username.to_string(),
                preferred_channel: Some(channel),
            });
        }
        Some(crate::network::LoginRequest::Account {
            username: username.to_string(),
            password: std::mem::take(&mut self.password),
            register: self.register,
            preferred_channel: Some(channel),
        })
    }

    #[allow(dead_code, clippy::collapsible_if, clippy::too_many_arguments)]
    pub(crate) fn key(
        &mut self,
        runtime: &mut FrontendRuntime,
        login: &mut String,
        key: &Key,
        text: Option<&str>,
        repeat: bool,
        nav: UiTextNav,
        clipboard: Option<&mut dyn UiClipboard>,
    ) -> Option<FrontendAction> {
        self.key_with_physical(
            runtime,
            login,
            key,
            PhysicalKey::Code(KeyCode::Enter),
            text,
            repeat,
            nav,
            clipboard,
        )
    }

    #[allow(clippy::collapsible_if, clippy::too_many_arguments)]
    pub(crate) fn key_with_physical(
        &mut self,
        runtime: &mut FrontendRuntime,
        login: &mut String,
        key: &Key,
        physical_key: PhysicalKey,
        text: Option<&str>,
        repeat: bool,
        nav: UiTextNav,
        clipboard: Option<&mut dyn UiClipboard>,
    ) -> Option<FrontendAction> {
        let stage = runtime.visible_stage()?;
        if runtime.handoff != crate::frontend_runtime::EnterHandoff::Idle
            || runtime.character_area.creation == CreationState::Pending
            || runtime.session == FrontendSession::Pending
        {
            return None;
        }
        let metrics = Self::field_metrics(
            ScreenRect {
                min: [0.0, 0.0],
                max: [420.0, 46.0],
            },
            1.0,
        );
        let forced_submit = Key::Named(NamedKey::Enter);
        let key = if physical_key == PhysicalKey::Code(KeyCode::NumpadEnter)
            && *key != Key::Named(NamedKey::Enter)
        {
            &forced_submit
        } else {
            key
        };
        if stage == FrontendStage::Login
            && *key == Key::Named(NamedKey::Tab)
            && (self.username.is_focused() || self.password_focused)
        {
            self.password_focused = !self.password_focused;
            if self.password_focused {
                self.username.blur();
            } else {
                let _ = self.username.apply_press(
                    true,
                    420.0,
                    login,
                    metrics,
                    Self::username_policy(),
                    Instant::now(),
                );
            }
            return None;
        }
        if stage == FrontendStage::Login && self.password_focused {
            match key {
                Key::Named(NamedKey::Backspace) => {
                    self.password.pop();
                }
                Key::Named(NamedKey::Enter) if !repeat && self.login_form().can_continue(login) => {
                    self.reset_input();
                    return Some(FrontendAction::ContinueFromLogin);
                }
                Key::Named(NamedKey::Escape) => {
                    self.password.clear();
                    self.reset_input();
                }
                _ => {
                    for ch in text
                        .unwrap_or_default()
                        .chars()
                        .filter(|ch| !ch.is_control())
                    {
                        if self.password.len() + ch.len_utf8() > PASSWORD_MAX_BYTES {
                            break;
                        }
                        self.password.push(ch);
                    }
                }
            }
            return None;
        }
        if self.username.is_focused() {
            let outcome = self.username.apply_key(
                login,
                key,
                text,
                repeat,
                nav,
                metrics,
                Self::username_policy(),
                clipboard,
            );
            match outcome {
                UiTextKeyOutcome::Cancel => return None,
                UiTextKeyOutcome::Commit if !repeat && self.login_form().can_continue(login) => {
                    self.reset_input();
                    return Some(FrontendAction::ContinueFromLogin);
                }
                UiTextKeyOutcome::Ignored if *key == Key::Named(NamedKey::Escape) && !repeat => {}
                _ => return None,
            }
        } else if self.character_name.is_focused() {
            if let Some(draft) = runtime.character_area.draft.as_mut() {
                let outcome = self.character_name.apply_key(
                    &mut draft.name,
                    key,
                    text,
                    repeat,
                    nav,
                    metrics,
                    Self::character_policy(),
                    clipboard,
                );
                match outcome {
                    UiTextKeyOutcome::Cancel => return None,
                    UiTextKeyOutcome::Commit if !repeat && runtime.character_area.can_create() => {
                        self.reset_input();
                        return Some(FrontendAction::CreateCharacter);
                    }
                    _ => return None,
                }
            }
        }
        if *key == Key::Named(NamedKey::Escape) && !repeat {
            self.reset_input();
            return Some(FrontendAction::Back);
        }
        None
    }

    pub(crate) fn pointer(
        &mut self,
        runtime: &FrontendRuntime,
        login: &str,
        viewport: PixelViewport,
        cursor: Option<[f32; 2]>,
        pressed: bool,
    ) -> Option<FrontendAction> {
        let hit = cursor.and_then(|point| {
            controls_for(runtime, login, self.login_form())
                .into_iter()
                .find(|(bounds, _)| Layout(viewport).rect(*bounds).contains(point))
                .map(|(_, control)| control)
        });
        if pressed {
            // Locked slots/background must not steal creation input focus.
            if hit.is_some()
                || !matches!(
                    runtime.character_area.mode,
                    CharacterAreaMode::Creating { .. }
                )
            {
                self.password_focused = hit == Some(Control::Password);
                let now = Instant::now();
                let layout = Layout(viewport);
                match hit {
                    Some(Control::Username) => {
                        self.character_name.blur();
                        let bounds = layout.rect(USERNAME);
                        let local = cursor
                            .map(|p| {
                                textbox_local_x(
                                    p[0],
                                    bounds,
                                    UiTextBoxProfile::for_style(UiTextBoxStyle::Ui),
                                    layout.scale(),
                                    self.username.scroll(),
                                )
                            })
                            .unwrap_or(0.0);
                        let _ = self.username.apply_press(
                            true,
                            local,
                            login,
                            Self::field_metrics(bounds, layout.scale()),
                            Self::username_policy(),
                            now,
                        );
                    }
                    Some(Control::CharacterName) => {
                        self.username.blur();
                        if let Some(draft) = runtime.character_area.draft.as_ref() {
                            let bounds = layout.rect(name_bounds_units(runtime, self.login_form()));
                            let local = cursor
                                .map(|p| {
                                    textbox_local_x(
                                        p[0],
                                        bounds,
                                        UiTextBoxProfile::for_style(UiTextBoxStyle::Ui),
                                        layout.scale(),
                                        self.character_name.scroll(),
                                    )
                                })
                                .unwrap_or(0.0);
                            let _ = self.character_name.apply_press(
                                true,
                                local,
                                &draft.name,
                                Self::field_metrics(bounds, layout.scale()),
                                Self::character_policy(),
                                now,
                            );
                        }
                    }
                    _ => {
                        self.username.blur();
                        self.character_name.blur();
                    }
                }
            }
            self.pressed = hit;
            return None;
        }
        let previous = self.pressed.take();
        if hit == previous && hit == Some(Control::ToggleRegister) {
            self.register = !self.register;
            return None;
        }
        if hit == previous
            && let Some(Control::Action(action)) = hit
        {
            self.reset_input();
            return Some(action);
        }
        None
    }

    pub(crate) fn frame(
        &self,
        view: FrontendView<'_>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
        assets: FrontendUiAssets,
        cursor: Option<[f32; 2]>,
    ) -> FrontendFrame {
        let FrontendView {
            runtime,
            login,
            status,
            client_version,
            server_version,
        } = view;
        let mut frame = FrontendFrame::default();
        let Some(stage) = runtime.visible_stage() else {
            return frame;
        };
        let layout = Layout(viewport);
        let now = Instant::now();
        let label =
            |frame: &mut FrontendFrame, text: &str, x: f32, y: f32, width: f32, size: f32| {
                frame.texts.push(TextBlock {
                    content: TextContent(text.to_owned()),
                    style: TextStyle::at_size(
                        size * layout.scale() / pixels_per_unit,
                        [0.94, 0.88, 0.73, 1.0],
                        TextAlignment::Center,
                    ),
                    anchor: layout.point([x, y]),
                    max_width: Some(width * layout.scale()),
                    clip: None,
                });
            };
        label(&mut frame, status, 640.0, 655.0, 340.0, 13.0);
        match stage {
            FrontendStage::Login => {
                label(
                    &mut frame,
                    &format!("Client v{client_version}"),
                    640.0,
                    678.0,
                    420.0,
                    12.0,
                );
                label(
                    &mut frame,
                    &format!("Server v{server_version}"),
                    640.0,
                    696.0,
                    420.0,
                    12.0,
                );
                let width = 460.0_f32.min(170.0 * assets.logo_aspect);
                let bounds =
                    layout.rect([640.0 - width / 2.0, 85.0, width, width / assets.logo_aspect]);
                frame.textured_rects.push(UiTexturedRect {
                    min: bounds.min,
                    max: bounds.max,
                    texture: assets.logo,
                    uv_min: [0.0, 0.0],
                    uv_max: [1.0, 1.0],
                    tint: [1.0; 4],
                });
                frame
                    .rects
                    .push(layout.fill([405.0, 280.0, 470.0, 310.0], [0.025, 0.03, 0.04, 0.94]));
                label(&mut frame, "USERNAME", 640.0, 304.0, 380.0, 17.0);
                let username_bounds = layout.rect(USERNAME);
                let username_invalid = !login.is_empty() && DevLogin::parse(login).is_err();
                if let Ok(drawn) = draw_textbox(UiTextBoxDraw {
                    bounds: username_bounds,
                    skin: &assets.textbox_ui,
                    profile: UiTextBoxProfile::for_style(UiTextBoxStyle::Ui),
                    value: login,
                    placeholder: "Click to enter username",
                    state: &self.username,
                    policy: UiTextEditPolicy {
                        invalid: username_invalid,
                        ..Self::username_policy()
                    },
                    hovered: inside_bounds(username_bounds, cursor),
                    scale: layout.scale(),
                    now,
                    show_reveal: false,
                    icons: None,
                }) {
                    frame.skin_quads.extend(drawn.quads);
                    frame.textbox_rects.extend(drawn.rects);
                    frame.texts.extend(drawn.texts);
                }
                // Same field treatment as the username; the text is masked.
                frame.rects.push(layout.fill(
                    PASSWORD,
                    if self.password_focused {
                        [0.12, 0.15, 0.19, 1.0]
                    } else {
                        [0.07, 0.08, 0.10, 1.0]
                    },
                ));
                let masked = "\u{2022}".repeat(self.password.chars().count());
                let shown = if self.password_focused {
                    format!("{masked}|")
                } else if self.password.is_empty() {
                    if self.allow_dev_login {
                        "Password (empty: development login)".into()
                    } else {
                        "Click to enter password".into()
                    }
                } else {
                    masked
                };
                label(&mut frame, &shown, 640.0, 412.0, 390.0, 17.0);
                let form = self.login_form();
                if !form.can_continue(login) {
                    frame
                        .rects
                        .push(layout.fill(CONTINUE, [0.10, 0.10, 0.10, 0.95]));
                    label(&mut frame, form.continue_label(), 640.0, 481.0, 300.0, 17.0);
                }
                label(
                    &mut frame,
                    if self.register {
                        "Have an account? Log in"
                    } else {
                        "New here? Create an account"
                    },
                    640.0,
                    529.0,
                    300.0,
                    14.0,
                );
                label(
                    &mut frame,
                    if DevLogin::parse(login).is_ok() {
                        "Password: 10–128 characters"
                    } else {
                        "Name 2–32: a–z, 0–9, _ or .; no leading, trailing or double dots"
                    },
                    640.0,
                    562.0,
                    440.0,
                    12.0,
                );
            }
            FrontendStage::ChannelSelect => {
                frame
                    .rects
                    .push(layout.fill([40.0, 170.0, 1200.0, 470.0], [0.025, 0.03, 0.04, 0.94]));
                label(&mut frame, "SELECT CHANNEL", 640.0, 200.0, 420.0, 28.0);
                let subtitle = channel_select_subtitle(runtime);
                label(&mut frame, subtitle, 640.0, 240.0, 720.0, 16.0);
                paint_login_channel_cards(&mut frame, &layout, runtime, pixels_per_unit);
            }
            FrontendStage::CharacterSelect => {
                if let Some(reason) = runtime.enter_rejection {
                    let message = match reason {
                        purgatory_protocol::CharacterEnterRejection::NotOwned => {
                            "Character is not owned by this profile"
                        }
                        purgatory_protocol::CharacterEnterRejection::Occupied => {
                            "Character is already in the world"
                        }
                        purgatory_protocol::CharacterEnterRejection::StorageFailure => {
                            "Character storage unavailable. Try again"
                        }
                        purgatory_protocol::CharacterEnterRejection::GameplayEnterFailure => {
                            "World entry failed. Try again"
                        }
                        purgatory_protocol::CharacterEnterRejection::InvalidSelection => {
                            "Invalid character selection"
                        }
                    };
                    label(&mut frame, message, 640.0, 610.0, 800.0, 16.0);
                }
                label(&mut frame, "CHARACTERS", 640.0, 54.0, 1100.0, 28.0);
                label(
                    &mut frame,
                    "Select a character to enter the world",
                    640.0,
                    99.0,
                    1100.0,
                    16.0,
                );
                for (slot, state) in runtime.character_area.slots.iter().enumerate() {
                    let bounds = slot_bounds(slot as u8);
                    let x = bounds[0] + bounds[2] / 2.0;
                    let selected = runtime.character_area.selected_slot == Some(slot as u8);
                    frame.rects.push(layout.fill(
                        bounds,
                        if selected {
                            [0.12, 0.14, 0.17, 0.96]
                        } else {
                            [0.025, 0.03, 0.04, 0.88]
                        },
                    ));
                    if runtime.character_area.mode
                        == (CharacterAreaMode::Creating { slot: slot as u8 })
                    {
                        label(&mut frame, "NEW CHARACTER", x, 181.0, 300.0, 22.0);
                        label(&mut frame, "NAME", x + 62.0, 218.0, 195.0, 15.0);
                        let name = runtime
                            .character_area
                            .draft
                            .as_ref()
                            .map(|draft| draft.name.as_str())
                            .unwrap_or("");
                        let name_rect = layout.rect(name_bounds(slot as u8));
                        let name_invalid = !name.is_empty()
                            && crate::frontend_runtime::validate_character_name(name).is_err();
                        if let Ok(drawn) = draw_textbox(UiTextBoxDraw {
                            bounds: name_rect,
                            skin: &assets.textbox_ui,
                            profile: UiTextBoxProfile::for_style(UiTextBoxStyle::Ui),
                            value: name,
                            placeholder: "Click to enter",
                            state: &self.character_name,
                            policy: UiTextEditPolicy {
                                invalid: name_invalid,
                                ..Self::character_policy()
                            },
                            hovered: inside_bounds(name_rect, cursor),
                            scale: layout.scale(),
                            now,
                            show_reveal: false,
                            icons: None,
                        }) {
                            frame.skin_quads.extend(drawn.quads);
                            frame.textbox_rects.extend(drawn.rects);
                            frame.texts.extend(drawn.texts);
                        }
                        let status = match runtime.character_area.creation {
                            CreationState::Idle => "3–12 letters or numbers",
                            CreationState::Pending => "Creating...",
                            CreationState::Unknown => {
                                "Creation was not confirmed. Check the roster."
                            }
                            CreationState::Rejected(reason) => match reason {
                                purgatory_protocol::CharacterCreateRejection::InvalidName => {
                                    "Invalid name"
                                }
                                purgatory_protocol::CharacterCreateRejection::NameTaken => {
                                    "Name taken"
                                }
                                purgatory_protocol::CharacterCreateRejection::RosterFull => {
                                    "Roster full"
                                }
                                purgatory_protocol::CharacterCreateRejection::StorageFailure => {
                                    "Server failure. Retry."
                                }
                                purgatory_protocol::CharacterCreateRejection::Unregistered => {
                                    "Username is not registered"
                                }
                            },
                        };
                        label(&mut frame, status, x + 62.0, 286.0, 195.0, 12.0);
                        label(
                            &mut frame,
                            "APPEARANCE — LOCKED",
                            x + 62.0,
                            315.0,
                            195.0,
                            14.0,
                        );
                        for (index, heading) in APPEARANCE_ROWS.iter().enumerate() {
                            label(
                                &mut frame,
                                &format!("{heading}: DEFAULT"),
                                x + 62.0,
                                340.0 + index as f32 * 20.0,
                                195.0,
                                13.0,
                            );
                        }
                        label(&mut frame, "ATTRIBUTES", x, 484.0, 300.0, 15.0);
                        label(
                            &mut frame,
                            "Customization available later",
                            x,
                            506.0,
                            300.0,
                            12.0,
                        );
                        if !runtime.character_area.can_create() {
                            frame.rects.push(
                                layout.fill(create_button(slot as u8), [0.10, 0.10, 0.10, 0.95]),
                            );
                            label(&mut frame, "CREATE", x - 78.0, 550.0, 140.0, 16.0);
                        }
                    } else {
                        let name = match state {
                            CharacterSlotState::Empty => "EMPTY",
                            CharacterSlotState::Occupied { name, .. } => name,
                        };
                        label(&mut frame, name, x, 190.0, 300.0, 22.0);
                        label(
                            &mut frame,
                            match state {
                                CharacterSlotState::Empty => "NEW CHARACTER",
                                CharacterSlotState::Occupied { .. } => "CHARACTER",
                            },
                            x,
                            465.0,
                            295.0,
                            15.0,
                        );
                        label(
                            &mut frame,
                            if selected { "SELECTED" } else { "" },
                            x,
                            420.0,
                            295.0,
                            16.0,
                        );
                    }
                }
            }
            FrontendStage::Intro => {}
        }
        for (bounds, control) in controls_for(runtime, login, self.login_form()) {
            let Control::Action(action) = control else {
                continue;
            };
            if let FrontendAction::SelectCharacter(slot) = action
                && runtime.character_area.create_slot() == Some(slot)
            {
                continue;
            }
            // Entire character area selects; its bottom control marks the affordance.
            let button_bounds = if let FrontendAction::SelectCharacter(slot) = action {
                slot_button(slot)
            } else {
                bounds
            };
            // Channel cards are painted with occupancy bars in the ChannelSelect stage.
            if matches!(action, FrontendAction::SelectChannel(_)) {
                continue;
            }
            let hit_bounds = layout.rect(bounds);
            let hover = cursor.is_some_and(|point| hit_bounds.contains(point));
            // Broad frontend controls use the existing flat primitive: the small
            // production atlas intentionally tiles instead of upscaling its 18px art.
            let [x, y, width, height] = button_bounds;
            let color = if hover && self.pressed == Some(control) {
                [0.36, 0.29, 0.18, 1.0]
            } else if hover {
                [0.72, 0.62, 0.42, 1.0]
            } else {
                [0.55, 0.46, 0.31, 1.0]
            };
            frame
                .rects
                .push(layout.fill(button_bounds, [0.83, 0.73, 0.51, 1.0]));
            frame
                .rects
                .push(layout.fill([x + 2.0, y + 2.0, width - 4.0, height - 4.0], color));
            let text = match action {
                FrontendAction::ContinueFromLogin => self.login_form().continue_label().into(),
                FrontendAction::SelectChannel(_) => continue,
                FrontendAction::RetryChannels => "RETRY".into(),
                FrontendAction::SelectCharacter(slot) => {
                    if runtime.selected_character() == Some(slot) {
                        "SELECTED"
                    } else {
                        "SELECT"
                    }
                    .into()
                }
                FrontendAction::BeginCreate(_) => "CREATE NEW CHARACTER".into(),
                FrontendAction::CancelCreation => "CANCEL".into(),
                FrontendAction::CreateCharacter => "CREATE".into(),
                FrontendAction::EnterWorld => "ENTER WORLD".into(),
                FrontendAction::Back => "BACK".into(),
            };
            let [x, y, width, height] = button_bounds;
            frame.texts.push(TextBlock {
                content: TextContent(text),
                style: TextStyle::at_size(
                    16.0 * layout.scale() / pixels_per_unit,
                    [0.04, 0.03, 0.02, 1.0],
                    TextAlignment::Center,
                ),
                anchor: layout.point([x + width / 2.0, y + (height - 19.2) / 2.0]),
                max_width: Some((width - 16.0) * layout.scale()),
                clip: None,
            });
        }
        frame
    }
}

#[derive(Default)]
pub(crate) struct FrontendFrame {
    pub(crate) rects: Vec<UiRect>,
    pub(crate) textured_rects: Vec<UiTexturedRect>,
    pub(crate) texts: Vec<TextBlock>,
    pub(crate) preview_quads: Vec<UiTexturedQuad>,
    pub(crate) skin_quads: Vec<UiTexturedQuad>,
    /// Selection / caret overlays from shared TextBox draw (above skins).
    pub(crate) textbox_rects: Vec<UiRect>,
}

pub(crate) fn has_character_preview(runtime: &FrontendRuntime) -> bool {
    runtime.visible_stage() == Some(FrontendStage::CharacterSelect)
        && (runtime
            .character_area
            .slots
            .iter()
            .any(|slot| *slot != CharacterSlotState::Empty)
            || matches!(
                runtime.character_area.mode,
                CharacterAreaMode::Creating { .. }
            ))
}

/// Rest-pose Master V1 body box used to fit every character card.
///
/// Equipment, texture padding, and later idle frames must not change this box.
/// The same profile therefore keeps the same body scale, foot line, and
/// horizontal center. Equipment uses that transform and may be clipped to the card.
#[derive(Clone, Copy, Debug)]
pub(crate) struct PreviewBodyFit {
    min: [f32; 2],
    max: [f32; 2],
}

impl PreviewBodyFit {
    pub(crate) fn from_quads(quads: &[DrawQuad]) -> Option<Self> {
        let mut min = [f32::INFINITY; 2];
        let mut max = [f32::NEG_INFINITY; 2];
        let mut any = false;
        for point in quads.iter().flat_map(|quad| quad.world_corners()) {
            if !point[0].is_finite() || !point[1].is_finite() {
                continue;
            }
            any = true;
            for axis in 0..2 {
                min[axis] = min[axis].min(point[axis]);
                max[axis] = max[axis].max(point[axis]);
            }
        }
        if !any || max[0] <= min[0] || max[1] <= min[1] {
            return None;
        }
        Some(Self { min, max })
    }

    /// Body box of the production mesh at the rest sample. Not the current frame.
    pub(crate) fn from_rest(
        assets: &crate::asset_runtime::AssetRuntime,
        pack: &crate::character_assets::CharacterVisualPack,
        registry: &purgatory_content::ContentRegistry,
    ) -> Option<Self> {
        let mut preview = crate::character_presentation::FrontendCharacterPreview::new();
        preview.advance(true, registry, 0.0);
        Self::from_quads(&preview.slot_quads(assets, pack)[0])
    }

    pub(crate) fn scale_for(self, width: f32, height: f32) -> f32 {
        (width / (self.max[0] - self.min[0])).min(height / (self.max[1] - self.min[1]))
    }

    fn card(slot: usize, creating: bool) -> [f32; 4] {
        let left = 60.0 + slot as f32 * 400.0;
        if creating {
            [left + 15.0, 235.0, 115.0, 235.0]
        } else {
            [left + 110.0, 245.0, 140.0, 165.0]
        }
    }

    pub(crate) fn place(
        self,
        viewport: PixelViewport,
        slot: usize,
        creating: bool,
        point: [f32; 2],
    ) -> [f32; 2] {
        let [x, y, width, height] = Self::card(slot, creating);
        let scale = self.scale_for(width, height);
        Layout(viewport).point([
            x + width / 2.0 + (point[0] - (self.min[0] + self.max[0]) / 2.0) * scale,
            y + height / 2.0 - (point[1] - (self.min[1] + self.max[1]) / 2.0) * scale,
        ])
    }
}

impl FrontendFrame {
    pub(crate) fn add_previews(
        &mut self,
        runtime: &FrontendRuntime,
        viewport: PixelViewport,
        bodies: &[Vec<DrawQuad>; 3],
        fit: &PreviewBodyFit,
    ) {
        if runtime.visible_stage() != Some(FrontendStage::CharacterSelect) {
            return;
        }
        let layout = Layout(viewport);
        for (slot, state) in runtime.character_area.slots.iter().enumerate() {
            let creating =
                runtime.character_area.mode == (CharacterAreaMode::Creating { slot: slot as u8 });
            if !creating && *state == CharacterSlotState::Empty {
                continue;
            }
            let base = &bodies[slot];
            if base.is_empty() {
                continue;
            }
            let [x, y, width, height] = PreviewBodyFit::card(slot, creating);
            let card = layout.rect([x, y, width, height]);
            for quad in base {
                let Some(texture) = quad.sprite_texture_id() else {
                    continue;
                };
                let corners = quad
                    .world_corners()
                    .map(|point| fit.place(viewport, slot, creating, point));
                for (corners, uvs) in clip_quad(corners, quad.uvs(), card) {
                    self.preview_quads.push(UiTexturedQuad {
                        corners,
                        uvs,
                        texture,
                        tint: quad.color,
                    });
                }
            }
        }
    }
}

type ClipVert = ([f32; 2], [f32; 2]);
type ClipQuad = ([[f32; 2]; 4], [[f32; 2]; 4]);

fn clip_quad(corners: [[f32; 2]; 4], uvs: [[f32; 2]; 4], card: ScreenRect) -> Vec<ClipQuad> {
    if corners.iter().all(|point| card.contains(*point)) {
        return vec![(corners, uvs)];
    }
    if !quad_hits_card(corners, card) {
        return Vec::new();
    }
    let mut poly: Vec<ClipVert> = corners.into_iter().zip(uvs).collect();
    let planes = [
        (0usize, card.min[0], true),
        (0, card.max[0], false),
        (1, card.min[1], true),
        (1, card.max[1], false),
    ];
    for (axis, edge, keep_greater) in planes {
        if poly.is_empty() {
            break;
        }
        let mut next = Vec::with_capacity(poly.len() + 1);
        let count = poly.len();
        for index in 0..count {
            let current = poly[index];
            let previous = poly[(index + count - 1) % count];
            let current_inside = inside_plane(current.0, axis, edge, keep_greater);
            let previous_inside = inside_plane(previous.0, axis, edge, keep_greater);
            if current_inside {
                if !previous_inside {
                    next.push(cross_plane(previous, current, axis, edge));
                }
                next.push(current);
            } else if previous_inside {
                next.push(cross_plane(previous, current, axis, edge));
            }
        }
        poly = next;
    }
    fan_quads(poly)
}

fn inside_plane(point: [f32; 2], axis: usize, edge: f32, keep_greater: bool) -> bool {
    if keep_greater {
        point[axis] >= edge
    } else {
        point[axis] <= edge
    }
}

fn cross_plane(start: ClipVert, end: ClipVert, axis: usize, edge: f32) -> ClipVert {
    let span = end.0[axis] - start.0[axis];
    let t = if span.abs() <= f32::EPSILON {
        0.0
    } else {
        ((edge - start.0[axis]) / span).clamp(0.0, 1.0)
    };
    (
        [
            start.0[0] + (end.0[0] - start.0[0]) * t,
            start.0[1] + (end.0[1] - start.0[1]) * t,
        ],
        [
            start.1[0] + (end.1[0] - start.1[0]) * t,
            start.1[1] + (end.1[1] - start.1[1]) * t,
        ],
    )
}

fn fan_quads(poly: Vec<ClipVert>) -> Vec<ClipQuad> {
    if poly.len() < 3 {
        return Vec::new();
    }
    if poly.len() <= 4 {
        return vec![quad_from(&poly, &[0, 1, 2, poly.len() - 1])];
    }
    (1..poly.len() - 1)
        .map(|index| quad_from(&poly, &[0, index, index + 1, index + 1]))
        .collect()
}

fn quad_from(poly: &[ClipVert], indices: &[usize; 4]) -> ClipQuad {
    let mut corners = [[0.0; 2]; 4];
    let mut uvs = [[0.0; 2]; 4];
    for (slot, index) in indices.iter().copied().enumerate() {
        corners[slot] = poly[index].0;
        uvs[slot] = poly[index].1;
    }
    (corners, uvs)
}

fn quad_hits_card(corners: [[f32; 2]; 4], card: ScreenRect) -> bool {
    let mut min = [f32::INFINITY; 2];
    let mut max = [f32::NEG_INFINITY; 2];
    for point in corners {
        for axis in 0..2 {
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
    }
    max[0] >= card.min[0] && min[0] <= card.max[0] && max[1] >= card.min[1] && min[1] <= card.max[1]
}

fn name_bounds_units(runtime: &FrontendRuntime, form: LoginForm) -> [f32; 4] {
    // Match character creation name field placement used by controls().
    for (bounds, control) in controls_for(runtime, "", form) {
        if matches!(control, Control::CharacterName) {
            return bounds;
        }
    }
    [430.0, 336.0, 420.0, 48.0]
}

/// Logical username field; height follows UI TextBox V1 profile (46).
const USERNAME: [f32; 4] = [430.0, 336.0, 420.0, 46.0];

fn inside_bounds(bounds: ScreenRect, cursor: Option<[f32; 2]>) -> bool {
    cursor.is_some_and(|point| bounds.contains(point))
}
const PASSWORD: [f32; 4] = [430.0, 400.0, 420.0, 48.0];
const TOGGLE_REGISTER: [f32; 4] = [500.0, 522.0, 280.0, 28.0];
const CONTINUE: [f32; 4] = [480.0, 466.0, 320.0, 48.0];
const BACK: [f32; 4] = [60.0, 640.0, 180.0, 44.0];
fn slot_bounds(slot: u8) -> [f32; 4] {
    [60.0 + f32::from(slot) * 400.0, 160.0, 360.0, 440.0]
}
fn slot_button(slot: u8) -> [f32; 4] {
    [90.0 + f32::from(slot) * 400.0, 525.0, 300.0, 48.0]
}
const APPEARANCE_ROWS: [&str; 7] = [
    "Eyes",
    "Hair",
    "Hair Color",
    "Eye Color",
    "Shirt",
    "Pants",
    "Shoes",
];
fn name_bounds(slot: u8) -> [f32; 4] {
    [204.0 + f32::from(slot) * 400.0, 242.0, 196.0, 38.0]
}
fn create_button(slot: u8) -> [f32; 4] {
    [90.0 + f32::from(slot) * 400.0, 535.0, 144.0, 48.0]
}
fn cancel_button(slot: u8) -> [f32; 4] {
    [246.0 + f32::from(slot) * 400.0, 535.0, 144.0, 48.0]
}

fn channel_select_subtitle(runtime: &FrontendRuntime) -> &'static str {
    match runtime.login_directory.as_ref() {
        None if runtime.discovering_channels || runtime.session == FrontendSession::Pending => {
            "Loading channels..."
        }
        None => "Channel list unavailable.",
        Some(directory)
            if directory.availability
                == purgatory_protocol::ChannelDirectoryAvailability::Unavailable =>
        {
            "Channel list unavailable."
        }
        Some(directory) if directory.channels.is_empty() => "No channels currently available.",
        Some(_) => "Select a gameplay channel",
    }
}

const LOGIN_CHANNEL_BAR_TRACK: [f32; 4] = [0.78, 0.80, 0.84, 1.0];
const LOGIN_CHANNEL_CARD_BORDER: [f32; 4] = [0.83, 0.73, 0.51, 1.0];
const LOGIN_CHANNEL_CARD_UP: [f32; 4] = [0.55, 0.46, 0.31, 1.0];
const LOGIN_CHANNEL_CARD_DISABLED: [f32; 4] = [0.34, 0.34, 0.36, 1.0];
const LOGIN_CHANNEL_CARD_CURRENT: [f32; 4] = [0.28, 0.38, 0.55, 1.0];
/// Compact login channel card height (logical units at 1280×720).
const LOGIN_CHANNEL_CARD_HEIGHT: f32 = 82.0;

/// Card bounds for every directory row (including Full / Down), sorted by id.
fn login_channel_card_layout(runtime: &FrontendRuntime) -> Vec<(u32, [f32; 4])> {
    let Some(directory) = runtime.login_directory.as_ref() else {
        return Vec::new();
    };
    if directory.availability == purgatory_protocol::ChannelDirectoryAvailability::Unavailable {
        return Vec::new();
    }
    let mut ids: Vec<u32> = directory.channels.iter().map(|row| row.id).collect();
    ids.sort_unstable();
    ids.dedup();
    if ids.is_empty() {
        return Vec::new();
    }
    // Compact responsive grid: up to three columns so nine channels stay clear of
    // the title, subtitle, and Back button at 1280×720.
    let columns = ids.len().clamp(1, 3);
    let gap_x = 14.0_f32;
    let gap_y = 10.0_f32;
    let width =
        ((900.0 - gap_x * (columns.saturating_sub(1) as f32)) / columns as f32).clamp(140.0, 280.0);
    let height = LOGIN_CHANNEL_CARD_HEIGHT;
    let rows = ids.len().div_ceil(columns);
    let total_w = columns as f32 * width + (columns.saturating_sub(1) as f32) * gap_x;
    let total_h = rows as f32 * height + (rows.saturating_sub(1) as f32) * gap_y;
    let start_x = ((1280.0 - total_w) * 0.5).max(40.0);
    // Keep the block between the subtitle (~230) and the Back button (640).
    let start_y = ((720.0 - total_h) * 0.5).clamp(248.0, 300.0);
    ids.into_iter()
        .enumerate()
        .map(|(index, id)| {
            let col = index % columns;
            let row = index / columns;
            let x = start_x + col as f32 * (width + gap_x);
            let y = start_y + row as f32 * (height + gap_y);
            (id, [x, y, width, height])
        })
        .collect()
}

fn paint_login_channel_cards(
    frame: &mut FrontendFrame,
    layout: &Layout,
    runtime: &FrontendRuntime,
    pixels_per_unit: f32,
) {
    let Some(directory) = runtime.login_directory.as_ref() else {
        return;
    };
    let scale = layout.scale() / pixels_per_unit;
    for (id, bounds) in login_channel_card_layout(runtime) {
        let Some(row) = directory.channels.iter().find(|row| row.id == id) else {
            continue;
        };
        let selectable = row.status == purgatory_protocol::ChannelDirectoryRowStatus::Up;
        // A bootstrap connection does not make a full channel playable.
        let current = selectable && runtime.account_channel == Some(id);
        let [x, y, width, height] = bounds;
        let fill = if current {
            LOGIN_CHANNEL_CARD_CURRENT
        } else if selectable {
            LOGIN_CHANNEL_CARD_UP
        } else {
            LOGIN_CHANNEL_CARD_DISABLED
        };
        frame
            .rects
            .push(layout.fill(bounds, LOGIN_CHANNEL_CARD_BORDER));
        frame
            .rects
            .push(layout.fill([x + 2.0, y + 2.0, width - 4.0, height - 4.0], fill));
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
        let status =
            crate::channel_occupancy::busy_label(row.status, row.players, row.capacity, current);
        let pop = crate::channel_occupancy::population_label(players, capacity);
        let text_color = if selectable {
            [0.04, 0.03, 0.02, 1.0]
        } else {
            [0.18, 0.18, 0.20, 1.0]
        };
        // Compact vertical rhythm (height 82): name → status → population → bar.
        // SELECTED replaces the population line so the occupancy bar never overlaps text.
        let selected = runtime.selected_channel() == Some(id) && selectable;
        frame.texts.push(TextBlock {
            content: TextContent(row.name.clone()),
            style: TextStyle::at_size(14.0 * scale, text_color, TextAlignment::Center),
            anchor: layout.point([x + width / 2.0, y + 10.0]),
            max_width: Some((width - 16.0) * layout.scale()),
            clip: None,
        });
        frame.texts.push(TextBlock {
            content: TextContent(status.to_string()),
            style: TextStyle::at_size(11.0 * scale, text_color, TextAlignment::Center),
            anchor: layout.point([x + width / 2.0, y + 28.0]),
            max_width: Some((width - 16.0) * layout.scale()),
            clip: None,
        });
        let mid_line = if selected {
            format!("SELECTED · {pop}")
        } else {
            pop
        };
        frame.texts.push(TextBlock {
            content: TextContent(mid_line),
            style: TextStyle::at_size(11.0 * scale, text_color, TextAlignment::Center),
            anchor: layout.point([x + width / 2.0, y + 46.0]),
            max_width: Some((width - 16.0) * layout.scale()),
            clip: None,
        });
        let bar_x = x + 14.0;
        let bar_w = width - 28.0;
        let bar_y = y + height - 18.0;
        let bar_h = 8.0;
        frame
            .rects
            .push(layout.fill([bar_x, bar_y, bar_w, bar_h], LOGIN_CHANNEL_BAR_TRACK));
        let occupancy = crate::channel_occupancy::occupancy_bar(players, capacity);
        if occupancy.known && occupancy.fill > 0.0 {
            frame.rects.push(layout.fill(
                [bar_x, bar_y, bar_w * occupancy.fill, bar_h],
                occupancy.color,
            ));
        }
    }
}

/// Login channel hit targets from the authoritative directory (selectable rows only).
fn login_channel_actions(runtime: &FrontendRuntime) -> Vec<([f32; 4], Control)> {
    let action = |bounds, intent| (bounds, Control::Action(intent));
    let mut controls = Vec::new();
    let cards = login_channel_card_layout(runtime);
    if cards.is_empty() {
        if !runtime.discovering_channels {
            controls.push(action(
                [540.0, 360.0, 200.0, 48.0],
                FrontendAction::RetryChannels,
            ));
        }
        return controls;
    }
    let directory = runtime.login_directory.as_ref();
    for (id, bounds) in cards {
        let selectable = directory
            .and_then(|directory| directory.channels.iter().find(|row| row.id == id))
            .is_some_and(|row| row.status == purgatory_protocol::ChannelDirectoryRowStatus::Up);
        if selectable {
            controls.push(action(bounds, FrontendAction::SelectChannel(id)));
        }
    }
    controls
}

#[cfg(test)]
fn controls(runtime: &FrontendRuntime, login: &str) -> Vec<([f32; 4], Control)> {
    controls_for(
        runtime,
        login,
        LoginForm {
            has_password: false,
            register: false,
            allow_dev_login: true,
        },
    )
}

fn controls_for(
    runtime: &FrontendRuntime,
    login: &str,
    form: LoginForm,
) -> Vec<([f32; 4], Control)> {
    if runtime.handoff != crate::frontend_runtime::EnterHandoff::Idle
        || runtime.character_area.creation == CreationState::Pending
        || runtime.session == FrontendSession::Pending
    {
        return Vec::new();
    }
    let action = |bounds, intent| (bounds, Control::Action(intent));
    match runtime.visible_stage() {
        Some(FrontendStage::Login) => {
            let mut controls = vec![
                (USERNAME, Control::Username),
                (PASSWORD, Control::Password),
                (TOGGLE_REGISTER, Control::ToggleRegister),
            ];
            if form.can_continue(login) {
                controls.push(action(CONTINUE, FrontendAction::ContinueFromLogin));
            }
            controls
        }
        Some(FrontendStage::ChannelSelect) => {
            let mut controls = login_channel_actions(runtime);
            controls.push(action(BACK, FrontendAction::Back));
            controls
        }
        Some(FrontendStage::CharacterSelect) => match runtime.character_area.mode {
            CharacterAreaMode::Creating { slot } => {
                let mut controls = vec![
                    (name_bounds(slot), Control::CharacterName),
                    action(cancel_button(slot), FrontendAction::CancelCreation),
                    action(BACK, FrontendAction::Back),
                ];
                if runtime.character_area.can_create() {
                    controls.push(action(create_button(slot), FrontendAction::CreateCharacter));
                }
                controls
            }
            CharacterAreaMode::Browsing => {
                let mut controls: Vec<_> = (0..3)
                    .map(|slot| action(slot_bounds(slot), FrontendAction::SelectCharacter(slot)))
                    .collect();
                if let Some(slot) = runtime.character_area.create_slot() {
                    // Create replaces the selected area's Select affordance and wins hit testing.
                    controls.insert(
                        0,
                        action(slot_button(slot), FrontendAction::BeginCreate(slot)),
                    );
                }
                if runtime.enter_character().is_some() {
                    controls.insert(
                        0,
                        action([950.0, 640.0, 270.0, 44.0], FrontendAction::EnterWorld),
                    );
                }
                controls.push(action(BACK, FrontendAction::Back));
                controls
            }
        },
        _ => Vec::new(),
    }
}

/// Shared framebuffer transform for drawing and hit testing; fits the constrained viewport.
struct Layout(PixelViewport);
impl Layout {
    fn scale(&self) -> f32 {
        self.0.width as f32 / 1280.0
    }
    fn point(&self, [x, y]: [f32; 2]) -> [f32; 2] {
        [
            self.0.x as f32 + x * self.scale(),
            self.0.y as f32 + y * self.scale(),
        ]
    }
    fn rect(&self, [x, y, width, height]: [f32; 4]) -> ScreenRect {
        ScreenRect {
            min: self.point([x, y]),
            max: self.point([x + width, y + height]),
        }
    }
    fn fill(&self, bounds: [f32; 4], color: [f32; 4]) -> UiRect {
        let bounds = self.rect(bounds);
        UiRect {
            min: bounds.min,
            max: bounds.max,
            color,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontend_scene::FrontendScene;

    #[test]
    fn frontend_enter_click_sends_selected_id_once_at_black_and_waits_for_world() {
        use crate::frontend_runtime::EnterHandoff;
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        let mut ui = FrontendUi::default();
        assert!(runtime.enter_character().is_none());
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        assert!(runtime.enter_character().is_none());
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        assert!(runtime.enter_character().is_none());
        runtime.act(FrontendAction::CancelCreation, &mut scene);
        runtime.act(FrontendAction::SelectCharacter(2), &mut scene);
        assert_eq!(runtime.enter_character().unwrap().raw(), 20);
        assert_eq!(
            click(&mut ui, &runtime, "dev.local", [1050.0, 660.0]),
            Some(FrontendAction::EnterWorld)
        );
        runtime.act(FrontendAction::EnterWorld, &mut scene);
        assert!(matches!(runtime.handoff, EnterHandoff::FadingOut { .. }));
        assert!(controls(&runtime, "dev.local").is_empty());
        assert!(runtime.gameplay_input_locked());
        assert_eq!(runtime.advance_handoff(0.15), None);
        assert!(runtime.enter_alpha() > 0.0 && runtime.enter_alpha() < 1.0);
        assert_eq!(runtime.advance_handoff(0.15).unwrap().raw(), 20);
        assert_eq!(runtime.enter_alpha(), 1.0);
        assert_eq!(runtime.advance_handoff(50.0), None);
        runtime.gameplay_ready();
        runtime.world_ready(false);
        runtime.advance_handoff(50.0);
        assert_eq!(runtime.handoff, EnterHandoff::WaitingForWorldReady);
        assert_eq!(runtime.enter_alpha(), 1.0);
        assert!(runtime.gameplay_input_locked());
        runtime.world_ready(true);
        assert!(!runtime.gameplay_input_locked());
        runtime.advance_handoff(0.2);
        assert!((runtime.enter_alpha() - 0.5).abs() < 0.001);
        runtime.advance_handoff(0.2);
        assert_eq!(runtime.handoff, EnterHandoff::Idle);
    }

    #[test]
    fn frontend_enter_rejection_preserves_roster_selection_and_allows_retry() {
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        runtime.act(FrontendAction::SelectCharacter(2), &mut scene);
        let slots = runtime.character_area.slots.clone();
        for reason in [
            purgatory_protocol::CharacterEnterRejection::NotOwned,
            purgatory_protocol::CharacterEnterRejection::Occupied,
        ] {
            runtime.act(FrontendAction::EnterWorld, &mut scene);
            runtime.advance_handoff(0.3);
            runtime.enter_rejected(reason);
            runtime.advance_handoff(0.4);
            assert_eq!(runtime.character_area.slots, slots);
            assert_eq!(runtime.enter_character().unwrap().raw(), 20);
            assert_eq!(runtime.enter_rejection, Some(reason));
        }
    }

    #[test]
    fn frontend_creation_input_focus_filter_backspace_enter_and_cancel() {
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        let mut ui = FrontendUi::default();
        let mut login = "login".to_owned();
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        let key = Key::Character("a".into());
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("Lost"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(runtime.character_area.draft.as_ref().unwrap().name, "");
        assert_eq!(click(&mut ui, &runtime, &login, [562.0, 550.0]), None);
        click(&mut ui, &runtime, &login, [690.0, 260.0]);
        assert!(ui.character_name.is_focused());
        assert_eq!(click(&mut ui, &runtime, &login, [240.0, 550.0]), None);
        assert!(ui.character_name.is_focused());
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("Ab _.-!@אבé"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(runtime.character_area.draft.as_ref().unwrap().name, "Ab");
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None
            ),
            None
        );
        assert!(
            !controls(&runtime, &login)
                .iter()
                .any(|(_, control)| *control == Control::Action(FrontendAction::CreateCharacter))
        );
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("3"),
            false,
            UiTextNav::default(),
            None,
        );
        assert!(
            controls(&runtime, &login)
                .iter()
                .any(|(_, control)| *control == Control::Action(FrontendAction::CreateCharacter))
        );
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                true,
                UiTextNav::default(),
                None
            ),
            None
        );
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("1234567890123"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(
            runtime.character_area.draft.as_ref().unwrap().name,
            "Ab3123456789"
        );
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Named(NamedKey::Backspace),
            None,
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(
            runtime.character_area.draft.as_ref().unwrap().name,
            "Ab312345678"
        );
        let action = ui
            .key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None,
            )
            .unwrap();
        assert_eq!(action, FrontendAction::CreateCharacter);
        runtime.act(action, &mut scene);
        assert_eq!(runtime.character_area.slots[1], CharacterSlotState::Empty);
        assert_eq!(runtime.character_area.creation, CreationState::Pending);
        assert_eq!(login, "login");
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None
            ),
            None
        );

        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        click(&mut ui, &runtime, &login, [690.0, 260.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("Discard"),
            false,
            UiTextNav::default(),
            None,
        );
        // First Escape cancels only the in-field edit (restore + blur).
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Escape),
                None,
                false,
                UiTextNav::default(),
                None
            ),
            None
        );
        assert!(!ui.character_name.is_focused());
        assert_eq!(runtime.character_area.draft.as_ref().unwrap().name, "");
        // Second Escape leaves creation via Back.
        let action = ui
            .key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Escape),
                None,
                false,
                UiTextNav::default(),
                None,
            )
            .unwrap();
        runtime.act(action, &mut scene);
        assert!(runtime.character_area.draft.is_none());
        assert!(scene.is_at(crate::frontend_scene::FrontendSceneStop::Character));
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        let action = click(&mut ui, &runtime, &login, [718.0, 550.0]).unwrap();
        assert_eq!(action, FrontendAction::CancelCreation);
        runtime.act(action, &mut scene);
        assert!(runtime.character_area.draft.is_none());
    }

    #[test]
    fn frontend_creation_click_create_requires_valid_name() {
        for name in [
            "",
            "Ab",
            "ABC",
            "abc123",
            "Abc123Def456",
            "Abc123Def4567",
            "Ab_",
        ] {
            let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
            runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
            runtime.act(FrontendAction::BeginCreate(1), &mut scene);
            runtime.character_area.draft.as_mut().unwrap().name = name.into();
            let expected = crate::frontend_runtime::validate_character_name(name)
                .is_ok()
                .then_some(FrontendAction::CreateCharacter);
            let mut ui = FrontendUi::default();
            assert_eq!(click(&mut ui, &runtime, "", [562.0, 555.0]), expected);
            if let Some(action) = expected {
                runtime.act(action, &mut scene);
                assert_eq!(runtime.selected_character(), None);
                assert_eq!(runtime.character_area.creation, CreationState::Pending);
            }
        }
    }

    fn at(stage: FrontendStage) -> (FrontendRuntime, FrontendScene) {
        let mut runtime = FrontendRuntime::new();
        runtime.session = crate::frontend_runtime::FrontendSession::Ready;
        runtime.character_area.slots[0] = CharacterSlotState::Occupied {
            character_id: purgatory_common::CharacterId::from_raw(10),
            name: "Wanderer".into(),
        };
        runtime.character_area.slots[2] = CharacterSlotState::Occupied {
            character_id: purgatory_common::CharacterId::from_raw(20),
            name: "Warden".into(),
        };
        let mut scene = FrontendScene::new();
        runtime.request(stage, &mut scene);
        runtime.advance(1.0, &mut scene);
        (runtime, scene)
    }

    fn viewport() -> PixelViewport {
        PixelViewport {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        }
    }

    fn click(
        ui: &mut FrontendUi,
        runtime: &FrontendRuntime,
        login: &str,
        point: [f32; 2],
    ) -> Option<FrontendAction> {
        assert_eq!(
            ui.pointer(runtime, login, viewport(), Some(point), true),
            None
        );
        ui.pointer(runtime, login, viewport(), Some(point), false)
    }

    #[test]
    fn frontend_login_ctrl_a_selects_and_ctrl_c_copies() {
        use crate::platform_clipboard::MemoryClipboard;
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut ui = FrontendUi::default();
        let mut login = String::new();
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("a".into()),
            Some("dev.local"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login, "dev.local");
        assert!(ui.username.selection().is_none());
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("a".into()),
            Some("a"),
            false,
            UiTextNav {
                shift: false,
                word: true,
            },
            None,
        );
        assert_eq!(ui.username.selection(), Some((0, login.chars().count())));
        let mut clip = MemoryClipboard::default();
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("c".into()),
            Some("c"),
            false,
            UiTextNav {
                shift: false,
                word: true,
            },
            Some(&mut clip),
        );
        assert_eq!(clip.text.as_deref(), Some("dev.local"));
        assert_eq!(login, "dev.local");
    }

    #[test]
    fn frontend_login_focus_characters_backspace_and_length() {
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut ui = FrontendUi::default();
        let mut login = String::new();
        let key = Key::Character("a".into());
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("a"),
            false,
            UiTextNav::default(),
            None,
        );
        assert!(login.is_empty());
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some("abc_09.defAZ /\\é\n"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login, "abc_09.def");
        assert!(DevLogin::parse(&login).is_ok());
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Named(NamedKey::Backspace),
            None,
            true,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login, "abc_09.de");
        ui.key(
            &mut runtime,
            &mut login,
            &key,
            Some(&"x".repeat(40)),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login.len(), DEV_LOGIN_MAX_LEN);
        click(&mut ui, &runtime, &login, [1.0, 1.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Named(NamedKey::Backspace),
            None,
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login.len(), DEV_LOGIN_MAX_LEN);
    }

    #[test]
    fn frontend_login_enter_and_button_share_full_validation() {
        let (mut runtime, _) = at(FrontendStage::Login);
        for raw in ["", "a", ".ab", "ab.", "a..b", "Ab", "valid_09.name"] {
            let mut login = raw.to_string();
            let mut ui = FrontendUi::default();
            click(&mut ui, &runtime, &login, [640.0, 355.0]);
            let expected = DevLogin::parse(raw)
                .is_ok()
                .then_some(FrontendAction::ContinueFromLogin);
            assert_eq!(
                ui.key(
                    &mut runtime,
                    &mut login,
                    &Key::Named(NamedKey::Enter),
                    None,
                    false,
                    UiTextNav::default(),
                    None
                ),
                expected
            );
            assert_eq!(click(&mut ui, &runtime, &login, [640.0, 490.0]), expected);
        }
    }

    #[test]
    fn frontend_login_numpad_enter_uses_the_same_submission_path() {
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut login = "valid_09.name".to_string();
        let mut ui = FrontendUi::default();
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        assert_eq!(
            ui.key_with_physical(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                PhysicalKey::Code(KeyCode::NumpadEnter),
                None,
                false,
                UiTextNav::default(),
                None
            ),
            Some(FrontendAction::ContinueFromLogin)
        );
    }

    #[test]
    fn frontend_pointer_release_must_match_and_travel_locks_all_input() {
        let (mut runtime, mut scene) = at(FrontendStage::Login);
        let mut ui = FrontendUi::default();
        let mut login = "test".to_owned();
        ui.pointer(&runtime, &login, viewport(), Some([640.0, 490.0]), true);
        assert_eq!(
            ui.pointer(&runtime, &login, viewport(), Some([1.0, 1.0]), false),
            None
        );
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        runtime.act(FrontendAction::ContinueFromLogin, &mut scene);
        assert!(controls(&runtime, &login).is_empty());
        assert_eq!(click(&mut ui, &runtime, &login, [640.0, 490.0]), None);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("x".into()),
            Some("x"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(login, "test");
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Escape),
                None,
                false,
                UiTextNav::default(),
                None
            ),
            None
        );
    }

    #[test]
    fn frontend_empty_slot_requires_selection_then_create_and_locks_other_slots() {
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        let mut ui = FrontendUi::default();
        let action = click(&mut ui, &runtime, "", [640.0, 550.0]).unwrap();
        assert_eq!(action, FrontendAction::SelectCharacter(1));
        runtime.act(action, &mut scene);
        let action = click(&mut ui, &runtime, "", [640.0, 550.0]).unwrap();
        assert_eq!(action, FrontendAction::BeginCreate(1));
        runtime.act(action, &mut scene);
        assert_eq!(click(&mut ui, &runtime, "", [240.0, 550.0]), None);
        let action = ui
            .key(
                &mut runtime,
                &mut String::new(),
                &Key::Named(NamedKey::Escape),
                None,
                false,
                UiTextNav::default(),
                None,
            )
            .unwrap();
        runtime.act(action, &mut scene);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert_eq!(
            runtime.visible_stage(),
            Some(FrontendStage::CharacterSelect)
        );
    }

    #[test]
    fn frontend_login_and_navigation_leave_gameplay_disabled() {
        let lifecycle = crate::lifecycle::ClientLifecycle::new("127.0.0.1:5001".parse().unwrap());
        let (mut runtime, mut scene) = at(FrontendStage::Login);
        let mut ui = FrontendUi::default();
        let mut login = String::new();
        let mut gameplay = crate::input::ActionState::default();
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        for (character, action) in [
            ("a", crate::input::Action::MoveLeft),
            ("d", crate::input::Action::MoveRight),
            (" ", crate::input::Action::Jump),
        ] {
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Character(character.into()),
                Some(character),
                false,
                UiTextNav::default(),
                None,
            );
            if lifecycle.gameplay_actions_allowed() {
                gameplay.set_action(action, true, false);
            }
        }
        assert_eq!(login, "ad");
        assert_eq!(gameplay.move_axis(), purgatory_protocol::MoveAxis::Neutral);
        assert!(!gameplay.jump_pending());
        let action = ui
            .key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None,
            )
            .unwrap();
        for action in [
            action,
            FrontendAction::SelectChannel(1),
            FrontendAction::SelectCharacter(1),
            FrontendAction::BeginCreate(1),
        ] {
            runtime.act(action, &mut scene);
            runtime.advance(1.0, &mut scene);
            assert_eq!(
                lifecycle.screen(),
                crate::lifecycle::ClientScreen::Connection
            );
            assert!(!lifecycle.gameplay_actions_allowed());
        }
    }

    #[test]
    fn frontend_occupied_empty_and_creation_idle_previews() {
        let (mut runtime, _) = at(FrontendStage::CharacterSelect);
        let mut assets = crate::asset_runtime::AssetRuntime::new();
        crate::character_presentation::register_full_body_assets(&mut assets).unwrap();
        let pack = crate::character_assets::embedded_character_visual_pack(&mut assets).unwrap();
        let registry = purgatory_content::ContentRegistry::new();
        let mut preview = crate::character_presentation::FrontendCharacterPreview::new();
        let viewport = crate::renderer::constrained_pixel_viewport(1280, 720).unwrap();
        // Occupied slots share the ordinary Idle request, regardless of selection.
        assert!(has_character_preview(&runtime));
        preview.advance(has_character_preview(&runtime), &registry, 0.125);
        let bodies = preview.slot_quads(&assets, &pack);
        assert!(
            bodies[0].len() > 14,
            "character select uses the production mesh, not the 14-quad legacy body"
        );
        let mut frame = FrontendFrame::default();
        let fit = PreviewBodyFit::from_quads(&bodies[0]).expect("rest body");
        frame.add_previews(&runtime, viewport, &bodies, &fit);
        assert_eq!(frame.preview_quads.len(), bodies[0].len() * 2);
        runtime.character_area.slots.fill(CharacterSlotState::Empty);
        assert!(!has_character_preview(&runtime));
        preview.advance(has_character_preview(&runtime), &registry, 0.125);
        assert!(preview.slot_quads(&assets, &pack).iter().all(Vec::is_empty));
        runtime.character_area.mode = CharacterAreaMode::Creating { slot: 1 };
        assert!(has_character_preview(&runtime));
        preview.advance(has_character_preview(&runtime), &registry, 0.125);
        let first = preview.quads(&assets, &pack);
        preview.advance(true, &registry, 0.25);
        let second = preview.quads(&assets, &pack);
        assert!(
            first
                .iter()
                .zip(&second)
                .any(|(a, b)| a.world_corners() != b.world_corners())
        );
        let mut frame = FrontendFrame::default();
        let creating_bodies = std::array::from_fn(|_| second.clone());
        let fit = PreviewBodyFit::from_quads(&second).expect("rest body");
        frame.add_previews(&runtime, viewport, &creating_bodies, &fit);
        assert_eq!(frame.preview_quads.len(), second.len());
    }

    #[test]
    fn preview_scale_follows_the_body_not_equipment_or_the_frame() {
        let body = DrawQuad::textured_sprite(
            SpriteTextureId::from_raw(1),
            [0.0, 1.0],
            [[-0.3, -1.0], [0.3, -1.0], [0.3, 1.0], [-0.3, 1.0]],
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            0.0,
        );
        let oversized = DrawQuad::textured_sprite(
            SpriteTextureId::from_raw(2),
            [0.2, 1.0],
            [[-0.1, -0.1], [8.0, -0.1], [8.0, 8.0], [-0.1, 8.0]],
            [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            0.0,
        );
        let fit = PreviewBodyFit::from_quads(&[body]).expect("body");
        let expanded = PreviewBodyFit::from_quads(&[body, oversized]).expect("expanded");
        assert!(
            fit.scale_for(140.0, 165.0) > expanded.scale_for(140.0, 165.0) * 2.0,
            "fitting every quad would shrink the body"
        );
        let (mut runtime, _) = at(FrontendStage::CharacterSelect);
        runtime.character_area.slots.fill(CharacterSlotState::Empty);
        runtime.character_area.slots[0] = CharacterSlotState::Occupied {
            character_id: purgatory_common::CharacterId::from_raw(1),
            name: "Ada".into(),
        };
        runtime.character_area.selected_slot = None;
        let bare = std::array::from_fn(|_| vec![body]);
        let armed = std::array::from_fn(|_| vec![body, oversized]);
        let view_1280 = crate::renderer::constrained_pixel_viewport(1280, 720).unwrap();
        let mut bare_frame = FrontendFrame::default();
        bare_frame.add_previews(&runtime, view_1280, &bare, &fit);
        let mut armed_frame = FrontendFrame::default();
        armed_frame.add_previews(&runtime, view_1280, &armed, &fit);
        let body_quads = |frame: &FrontendFrame| {
            frame
                .preview_quads
                .iter()
                .filter(|quad| quad.texture == SpriteTextureId::from_raw(1))
                .map(|quad| quad.corners)
                .collect::<Vec<_>>()
        };
        assert_eq!(body_quads(&bare_frame), body_quads(&armed_frame));
        assert!(
            armed_frame
                .preview_quads
                .iter()
                .any(|quad| quad.texture == SpriteTextureId::from_raw(2)),
            "oversized equipment is drawn when it still meets the card"
        );
        let card = Layout(view_1280).rect(PreviewBodyFit::card(0, false));
        for quad in armed_frame
            .preview_quads
            .iter()
            .filter(|quad| quad.texture == SpriteTextureId::from_raw(2))
        {
            for corner in quad.corners {
                assert!(
                    card.contains(corner),
                    "clipped equipment left the card: {corner:?} card {card:?}"
                );
            }
        }
        runtime.character_area.selected_slot = Some(0);
        let mut selected = FrontendFrame::default();
        selected.add_previews(&runtime, view_1280, &bare, &fit);
        assert_eq!(body_quads(&bare_frame), body_quads(&selected));
        let view_1920 = crate::renderer::constrained_pixel_viewport(1920, 1080).unwrap();
        let fraction = |viewport: crate::renderer::PixelViewport| {
            let placed = fit.place(viewport, 0, false, [0.0, 0.0]);
            let scale = viewport.width as f32 / 1280.0;
            [
                (placed[0] - viewport.x as f32) / scale,
                (placed[1] - viewport.y as f32) / scale,
            ]
        };
        let low = fraction(view_1280);
        let high = fraction(view_1920);
        assert!(
            (low[0] - high[0]).abs() < 0.01 && (low[1] - high[1]).abs() < 0.01,
            "1280 and 1920 must share the card layout, {low:?} vs {high:?}"
        );
    }

    #[test]
    fn a_partial_quad_is_clipped_to_the_card_without_losing_uvs() {
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let uvs = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let card = ScreenRect {
            min: [5.0, 0.0],
            max: [10.0, 10.0],
        };
        let pieces = clip_quad(corners, uvs, card);
        assert!(!pieces.is_empty());
        for (clipped, _) in &pieces {
            for point in *clipped {
                assert!(card.contains(point), "{point:?}");
            }
        }
        assert!(
            pieces
                .iter()
                .any(|(_, uvs)| { uvs.iter().any(|uv| (uv[0] - 0.5).abs() < 0.02) })
        );
        let inside = clip_quad(
            corners,
            uvs,
            ScreenRect {
                min: [-1.0, -1.0],
                max: [11.0, 11.0],
            },
        );
        assert_eq!(inside, vec![(corners, uvs)]);
        assert!(
            clip_quad(
                corners,
                uvs,
                ScreenRect {
                    min: [20.0, 20.0],
                    max: [30.0, 30.0],
                },
            )
            .is_empty()
        );
    }

    #[test]
    fn frontend_frames_and_hits_fit_resized_constrained_viewports() {
        let mut assets = crate::asset_runtime::AssetRuntime::new();
        crate::character_presentation::register_full_body_assets(&mut assets).unwrap();
        let logo = assets
            .register_image("test.logo", image::RgbaImage::new(4, 1))
            .unwrap();
        let pack = crate::character_assets::embedded_character_visual_pack(&mut assets).unwrap();
        let mut presentation = crate::character_presentation::FrontendCharacterPreview::new();
        presentation.advance(true, &purgatory_content::ContentRegistry::new(), 0.1);
        let preview = presentation.quads(&assets, &pack);
        assert!(preview.len() > 14);
        assert!(preview.iter().all(|quad| quad.is_textured()));
        let slice = |id: u32| crate::ui_v2::UiV2NineSlice {
            texture: SpriteTextureId::from_raw(id),
            size_px: [128, 46],
            slice_ltrb: [9, 9, 9, 9],
        };
        let assets = FrontendUiAssets {
            logo,
            logo_aspect: 4.0,
            textbox_ui: UiTextBoxSkin {
                normal: slice(1),
                hover: slice(2),
                focused: slice(3),
                invalid: slice(4),
                disabled: slice(5),
            },
        };
        for (width, height) in [
            (1280, 720),
            (800, 600),
            (2560, 1080),
            (1920, 1080),
            (1920, 1009),
        ] {
            let viewport = crate::renderer::constrained_pixel_viewport(width, height).unwrap();
            let outer = ScreenRect {
                min: [viewport.x as f32, viewport.y as f32],
                max: [
                    (viewport.x + viewport.width) as f32,
                    (viewport.y + viewport.height) as f32,
                ],
            };
            for stage in [
                FrontendStage::Login,
                FrontendStage::ChannelSelect,
                FrontendStage::CharacterSelect,
            ] {
                let (mut runtime, mut scene) = at(stage);
                for creating in [false, true] {
                    if creating && stage == FrontendStage::CharacterSelect {
                        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
                        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
                    }
                    for ppp in [1.0, 1.5, 2.0] {
                        let mut frame = FrontendUi::default().frame(
                            FrontendView {
                                runtime: &runtime,
                                login: "dev.local",
                                status: "Disconnected",
                                client_version: "12.0.0",
                                server_version: "12.0.0",
                            },
                            viewport,
                            ppp,
                            assets,
                            None,
                        );
                        let bodies = std::array::from_fn(|_| preview.clone());
                        let fit = PreviewBodyFit::from_quads(&preview).expect("rest body");
                        frame.add_previews(&runtime, viewport, &bodies, &fit);
                        if stage == FrontendStage::CharacterSelect {
                            assert_eq!(
                                frame.preview_quads.len(),
                                preview.len() * if creating { 3 } else { 2 }
                            );
                            assert!(
                                frame
                                    .preview_quads
                                    .iter()
                                    .flat_map(|quad| quad.corners)
                                    .all(|point| outer.contains(point))
                            );
                            if creating {
                                for row in APPEARANCE_ROWS {
                                    assert!(frame.texts.iter().any(|text| text.content.0 == format!("{row}: DEFAULT")));
                                }
                                for expected in [
                                    "APPEARANCE — LOCKED",
                                    "ATTRIBUTES",
                                    "Customization available later",
                                    "CREATE",
                                    "CANCEL",
                                ] {
                                    assert!(
                                        frame.texts.iter().any(|text| text.content.0 == expected)
                                    );
                                }
                            }
                        }
                        assert!(!frame.texts.is_empty());
                        if stage == FrontendStage::Login {
                            let button = Layout(viewport).rect(CONTINUE);
                            assert!(
                                frame
                                    .rects
                                    .iter()
                                    .any(|rect| rect.min == button.min && rect.max == button.max)
                            );
                            assert!(
                                frame
                                    .texts
                                    .iter()
                                    .any(|text| text.content.0 == "Client v12.0.0")
                            );
                            assert!(
                                frame
                                    .texts
                                    .iter()
                                    .any(|text| text.content.0 == "Server v12.0.0")
                            );
                        }
                        for (min, max) in frame
                            .rects
                            .iter()
                            .chain(frame.textbox_rects.iter())
                            .map(|rect| (rect.min, rect.max))
                            .chain(frame.textured_rects.iter().map(|rect| (rect.min, rect.max)))
                            .chain(frame.skin_quads.iter().flat_map(|quad| {
                                [
                                    (quad.corners[0], quad.corners[1]),
                                    (quad.corners[2], quad.corners[3]),
                                ]
                            }))
                        {
                            assert!(outer.contains(min) && outer.contains(max));
                        }
                        assert!(frame.texts.iter().all(|text| outer.contains(text.anchor)));
                        assert!(frame.rects.len() < 64 && frame.textured_rects.len() < 128);
                        assert!(frame.skin_quads.len() < 256);
                        if stage == FrontendStage::Login {
                            assert!(!frame.skin_quads.is_empty());
                            assert!(!frame.texts.iter().any(|text| text.content.0.contains('|')));
                        }
                    }
                    for (bounds, _) in controls(&runtime, "dev.local") {
                        let rect = Layout(viewport).rect(bounds);
                        assert!(outer.contains(rect.min) && outer.contains(rect.max));
                    }
                }
            }
        }
    }

    #[test]
    fn frontend_password_is_masked_tab_switches_and_continue_takes_it() {
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut ui = FrontendUi::default();
        let mut login = "ann.player".to_owned();
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Named(NamedKey::Tab),
            None,
            false,
            UiTextNav::default(),
            None,
        );
        assert!(ui.password_focused && !ui.username.is_focused());
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("x".into()),
            Some("pässword 1\u{7}"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(ui.password, "pässword 1");
        assert_eq!(
            login, "ann.player",
            "typing a password leaves the name alone"
        );
        assert_eq!(ui.login_form().continue_label(), "LOG IN");
        click(&mut ui, &runtime, &login, [640.0, 536.0]);
        assert_eq!(ui.login_form().continue_label(), "CREATE ACCOUNT");
        let request = ui.take_login_request(&login).unwrap();
        assert_eq!(
            request,
            crate::network::LoginRequest::Account {
                username: "ann.player".into(),
                password: "pässword 1".into(),
                register: true,
                preferred_channel: None,
            }
        );
        assert!(!format!("{request:?}").contains("pässword"));
        assert!(
            ui.password.is_empty(),
            "the UI no longer holds the password"
        );
        click(&mut ui, &runtime, &login, [640.0, 420.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("x".into()),
            Some(&"p".repeat(PASSWORD_MAX_BYTES + 9)),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(ui.password.len(), PASSWORD_MAX_BYTES);
    }

    #[test]
    fn frontend_without_development_login_a_password_is_required() {
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut ui = FrontendUi {
            allow_dev_login: false,
            ..FrontendUi::default()
        };
        let mut login = "ann.player".to_owned();
        click(&mut ui, &runtime, &login, [640.0, 355.0]);
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None,
            ),
            None
        );
        assert_eq!(click(&mut ui, &runtime, &login, [640.0, 490.0]), None);
        assert!(ui.take_login_request(&login).is_none());
        click(&mut ui, &runtime, &login, [640.0, 420.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("s".into()),
            Some("secret-pass"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(
            click(&mut ui, &runtime, &login, [640.0, 490.0]),
            Some(FrontendAction::ContinueFromLogin)
        );
        assert!(matches!(
            ui.take_login_request(&login),
            Some(crate::network::LoginRequest::Account {
                register: false,
                ..
            })
        ));
    }

    #[test]
    fn frontend_enter_submits_once_and_a_pending_login_does_not_submit_again() {
        let (mut runtime, _) = at(FrontendStage::Login);
        let mut ui = FrontendUi {
            allow_dev_login: false,
            ..FrontendUi::default()
        };
        let mut login = "ann.player".to_owned();
        click(&mut ui, &runtime, &login, [640.0, 420.0]);
        ui.key(
            &mut runtime,
            &mut login,
            &Key::Character("s".into()),
            Some("secret-pass"),
            false,
            UiTextNav::default(),
            None,
        );
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                true,
                UiTextNav::default(),
                None,
            ),
            None,
            "a repeated Enter does not submit a second login"
        );
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None,
            ),
            Some(FrontendAction::ContinueFromLogin)
        );
        runtime.session = crate::frontend_runtime::FrontendSession::Pending;
        assert_eq!(
            ui.key(
                &mut runtime,
                &mut login,
                &Key::Named(NamedKey::Enter),
                None,
                false,
                UiTextNav::default(),
                None,
            ),
            None,
            "login stays submitted once while the attempt is pending"
        );
    }

    #[test]
    fn frontend_empty_password_is_a_development_login_in_dev_builds() {
        let mut ui = FrontendUi::default();
        assert_eq!(
            ui.take_login_request("dev.local"),
            Some(crate::network::LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: None
            })
        );
        assert!(ui.take_login_request("Bad Name").is_none());
    }

    #[test]
    fn channel_select_shows_loading_unavailable_empty_and_retry() {
        let (mut runtime, _) = at(FrontendStage::ChannelSelect);
        runtime.login_directory = None;
        runtime.discovering_channels = true;
        assert_eq!(channel_select_subtitle(&runtime), "Loading channels...");
        assert!(
            !login_channel_actions(&runtime)
                .iter()
                .any(|(_, c)| matches!(c, Control::Action(FrontendAction::RetryChannels)))
        );

        runtime.discovering_channels = false;
        assert_eq!(
            channel_select_subtitle(&runtime),
            "Channel list unavailable."
        );
        assert!(
            login_channel_actions(&runtime)
                .iter()
                .any(|(_, c)| matches!(c, Control::Action(FrontendAction::RetryChannels)))
        );

        runtime.login_directory = Some(purgatory_protocol::ChannelDirectory {
            availability: purgatory_protocol::ChannelDirectoryAvailability::Unavailable,
            current_channel: 0,
            channels: vec![],
        });
        assert_eq!(
            channel_select_subtitle(&runtime),
            "Channel list unavailable."
        );

        runtime.login_directory = Some(purgatory_protocol::ChannelDirectory {
            availability: purgatory_protocol::ChannelDirectoryAvailability::Ok,
            current_channel: 0,
            channels: vec![],
        });
        assert_eq!(
            channel_select_subtitle(&runtime),
            "No channels currently available."
        );
        assert!(
            login_channel_actions(&runtime)
                .iter()
                .any(|(_, c)| matches!(c, Control::Action(FrontendAction::RetryChannels)))
        );
    }

    fn directory_ids(ids: &[u32]) -> purgatory_protocol::ChannelDirectory {
        purgatory_protocol::ChannelDirectory {
            availability: purgatory_protocol::ChannelDirectoryAvailability::Ok,
            current_channel: ids.first().copied().unwrap_or(0),
            channels: ids
                .iter()
                .map(|&id| purgatory_protocol::ChannelDirectoryRow {
                    id,
                    name: format!("Channel {id}"),
                    players: 0,
                    capacity: 200,
                    status: purgatory_protocol::ChannelDirectoryRowStatus::Up,
                })
                .collect(),
        }
    }

    #[test]
    fn channel_select_lists_two_authoritative_channels_in_bounded_grid() {
        let (mut runtime, _) = at(FrontendStage::ChannelSelect);
        runtime.login_directory = Some(directory_ids(&[1, 2]));
        let cards = login_channel_card_layout(&runtime);
        assert_eq!(
            cards.iter().map(|(id, _)| *id).collect::<Vec<_>>(),
            vec![1, 2]
        );
        let actions = login_channel_actions(&runtime);
        let ids: Vec<_> = actions
            .iter()
            .filter_map(|(_, c)| match c {
                Control::Action(FrontendAction::SelectChannel(id)) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, vec![1, 2]);
        for (_, bounds) in &cards {
            assert!((bounds[3] - LOGIN_CHANNEL_CARD_HEIGHT).abs() < 0.01);
            assert!(bounds[0] >= 0.0 && bounds[0] + bounds[2] <= 1280.0);
            assert!(bounds[1] >= 0.0 && bounds[1] + bounds[3] <= 720.0);
            // Clear of Back (y=640) and above the subtitle band.
            assert!(bounds[1] + bounds[3] <= 620.0, "{bounds:?}");
            assert!(bounds[1] >= 240.0, "{bounds:?}");
        }
    }

    #[test]
    fn channel_select_compact_grid_fits_one_through_nine() {
        for count in [1usize, 2, 3, 4, 6, 9] {
            let ids: Vec<u32> = (1..=count as u32).collect();
            let (mut runtime, _) = at(FrontendStage::ChannelSelect);
            runtime.login_directory = Some(directory_ids(&ids));
            let cards = login_channel_card_layout(&runtime);
            assert_eq!(cards.len(), count, "count={count}");
            let columns = count.clamp(1, 3);
            let rows = count.div_ceil(columns);
            let mut distinct_ys: Vec<f32> = cards.iter().map(|(_, b)| b[1]).collect();
            distinct_ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
            distinct_ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
            assert_eq!(distinct_ys.len(), rows, "count={count} rows");
            for (_, bounds) in &cards {
                assert!(
                    (bounds[3] - LOGIN_CHANNEL_CARD_HEIGHT).abs() < 0.01,
                    "count={count} {bounds:?}"
                );
                assert!(
                    bounds[0] >= 0.0 && bounds[0] + bounds[2] <= 1280.0,
                    "{bounds:?}"
                );
                assert!(
                    bounds[1] >= 0.0 && bounds[1] + bounds[3] <= 720.0,
                    "{bounds:?}"
                );
                assert!(bounds[1] + bounds[3] <= 620.0, "crowds Back: {bounds:?}");
            }
            // Vertical gap stays compact between stacked rows.
            if rows > 1 {
                let mut ys: Vec<_> = cards.iter().map(|(_, b)| b[1]).collect();
                ys.sort_by(|a, b| a.partial_cmp(b).unwrap());
                ys.dedup_by(|a, b| (*a - *b).abs() < 0.01);
                let gap = ys[1] - ys[0] - LOGIN_CHANNEL_CARD_HEIGHT;
                assert!((8.0..=12.0).contains(&gap), "count={count} gap={gap}");
            }
        }
    }

    #[test]
    fn channel_select_supports_nine_channels_without_overflow() {
        let (mut runtime, _) = at(FrontendStage::ChannelSelect);
        runtime.login_directory = Some(directory_ids(&[1, 2, 3, 4, 5, 6, 7, 8, 9]));
        let cards = login_channel_card_layout(&runtime);
        assert_eq!(cards.len(), 9);
        for (_, bounds) in &cards {
            assert!(
                bounds[0] >= 0.0 && bounds[0] + bounds[2] <= 1280.0,
                "{bounds:?}"
            );
            assert!(
                bounds[1] >= 0.0 && bounds[1] + bounds[3] <= 720.0,
                "{bounds:?}"
            );
        }
        assert_eq!(login_channel_actions(&runtime).len(), 9);
        // Mid-line stays above the occupancy bar inside the compact card.
        let mut scene = FrontendScene::new();
        runtime.act(FrontendAction::SelectChannel(1), &mut scene);
        let mut frame = FrontendFrame::default();
        let layout = Layout(crate::renderer::constrained_pixel_viewport(1280, 720).unwrap());
        paint_login_channel_cards(&mut frame, &layout, &runtime, 1.0);
        assert!(
            frame
                .texts
                .iter()
                .any(|text| text.content.0.starts_with("SELECTED"))
        );
        let (_, first) = cards[0];
        let bar_top = first[1] + first[3] - 18.0;
        let mid_y = first[1] + 46.0;
        assert!(mid_y + 12.0 <= bar_top, "mid-line overlaps bar");
    }

    #[test]
    fn channel_select_keeps_full_visible_but_not_selectable() {
        let (mut runtime, _) = at(FrontendStage::ChannelSelect);
        let mut directory = directory_ids(&[1, 2]);
        directory.channels[1].status = purgatory_protocol::ChannelDirectoryRowStatus::Full;
        directory.channels[1].players = 200;
        runtime.account_channel = Some(2);
        runtime.login_directory = Some(directory);
        let mut frame = FrontendFrame::default();
        let layout = Layout(crate::renderer::constrained_pixel_viewport(1280, 720).unwrap());
        paint_login_channel_cards(&mut frame, &layout, &runtime, 1.0);
        assert!(frame.texts.iter().any(|text| text.content.0 == "Full"));
        let cards = login_channel_card_layout(&runtime);
        assert_eq!(cards.len(), 2);
        let selectable: Vec<_> = login_channel_actions(&runtime)
            .iter()
            .filter_map(|(_, c)| match c {
                Control::Action(FrontendAction::SelectChannel(id)) => Some(*id),
                _ => None,
            })
            .collect();
        assert_eq!(selectable, vec![1]);
    }

    #[test]
    fn selecting_channel_builds_dev_login_with_preferred_destination() {
        let mut ui = FrontendUi::default();
        assert_eq!(
            ui.take_account_login_for_channel("dev.local", 2),
            Some(crate::network::LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: Some(2),
            })
        );
    }
}

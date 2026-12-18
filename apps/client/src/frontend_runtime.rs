//! Local frontend navigation. Lifecycle owns Connection/Game; the scene owns camera motion.

use crate::frontend_scene::{FrontendScene, FrontendSceneStop};
use purgatory_common::CharacterId;
use purgatory_protocol::{CharacterCreateRejection, CharacterSummary, CreateCharacterResult};
use std::time::{Duration, Instant};

/// Intro presentation time, supplied by the client frame delta (never wall-clock reads).
const INTRO_DELAY_SECONDS: f32 = 1.25;
/// Bound for an unanswered ListChannels / Auth directory request on Channel Select.
pub(crate) const CHANNEL_DIRECTORY_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrontendStage {
    Intro,
    Login,
    ChannelSelect,
    CharacterSelect,
}

impl FrontendStage {
    fn stop(self) -> FrontendSceneStop {
        match self {
            Self::Intro => FrontendSceneStop::Intro,
            Self::Login => FrontendSceneStop::Login,
            Self::ChannelSelect => FrontendSceneStop::Channel,
            Self::CharacterSelect => FrontendSceneStop::Character,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FrontendAction {
    ContinueFromLogin,
    /// Authoritative channel id (1..=99), never a zero-based UI slot.
    SelectChannel(u32),
    /// Re-request the authoritative channel directory from the open session.
    RetryChannels,
    SelectCharacter(u8),
    BeginCreate(u8),
    CancelCreation,
    CreateCharacter,
    EnterWorld,
    Back,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CharacterSlotState {
    Empty,
    Occupied {
        character_id: CharacterId,
        name: String,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CharacterAreaMode {
    Browsing,
    Creating { slot: u8 },
}

pub(crate) const CHARACTER_NAME_MAX: usize = purgatory_common::CHARACTER_NAME_MAX_LEN;
pub(crate) use purgatory_common::CharacterNameError;

pub(crate) fn validate_character_name(name: &str) -> Result<(), CharacterNameError> {
    purgatory_common::CharacterName::parse(name).map(|_| ())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct CharacterCreationDraft {
    pub(crate) slot: u8,
    pub(crate) name: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum CreationState {
    Idle,
    Pending,
    Rejected(CharacterCreateRejection),
    /// The database outcome is not known. This is not a rejection.
    Unknown,
}

/// A submitted create that the UI may dismiss without cancelling.
#[derive(Clone, Debug, Eq, PartialEq)]
struct OutstandingCreate {
    epoch: u64,
    name: String,
    slot: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FrontendSession {
    Disconnected,
    Pending,
    Ready,
}

/// Projection of the latest authoritative ordered roster.
pub(crate) struct CharacterArea {
    pub(crate) slots: [CharacterSlotState; 3],
    pub(crate) creation: CreationState,
    pub(crate) selected_id: Option<CharacterId>,
    pub(crate) mode: CharacterAreaMode,
    pub(crate) selected_slot: Option<u8>,
    pub(crate) draft: Option<CharacterCreationDraft>,
    /// In-flight create. Survives leaving the creation screen.
    outstanding: Option<OutstandingCreate>,
}

impl CharacterArea {
    fn new() -> Self {
        Self {
            slots: std::array::from_fn(|_| CharacterSlotState::Empty),
            creation: CreationState::Idle,
            selected_id: None,
            mode: CharacterAreaMode::Browsing,
            selected_slot: None,
            draft: None,
            outstanding: None,
        }
    }

    pub(crate) fn can_create(&self) -> bool {
        self.outstanding.is_none()
            && !matches!(
                self.creation,
                CreationState::Pending | CreationState::Unknown
            )
            && self.draft.as_ref().is_some_and(|draft| {
                self.mode == (CharacterAreaMode::Creating { slot: draft.slot })
                    && self.slots.get(usize::from(draft.slot)) == Some(&CharacterSlotState::Empty)
                    && validate_character_name(&draft.name).is_ok()
            })
    }

    /// Leave the creation screen. An in-flight database operation stays outstanding.
    fn cancel_creation(&mut self) {
        self.mode = CharacterAreaMode::Browsing;
        self.draft = None;
        self.creation = CreationState::Idle;
    }

    pub(crate) fn create_slot(&self) -> Option<u8> {
        self.selected_slot.filter(|&slot| {
            self.mode == CharacterAreaMode::Browsing
                && self.slots.get(usize::from(slot)) == Some(&CharacterSlotState::Empty)
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum EnterHandoff {
    Idle,
    FadingOut {
        character_id: CharacterId,
        elapsed: f32,
    },
    WaitingForGameplay,
    WaitingForWorldReady,
    FadingIn {
        elapsed: f32,
    },
}

pub(crate) struct FrontendRuntime {
    pub(crate) handoff: EnterHandoff,
    pub(crate) enter_rejection: Option<purgatory_protocol::CharacterEnterRejection>,
    pub(crate) session: FrontendSession,
    stage: FrontendStage,
    target: Option<FrontendStage>,
    intro_elapsed: f32,
    /// Authoritative channel id chosen on the login selector.
    selected_channel: Option<u32>,
    /// Connected channel id after a gameplay Hello, when known.
    pub(crate) account_channel: Option<u32>,
    /// Directory shown on the login ChannelSelect screen.
    pub(crate) login_directory: Option<purgatory_protocol::ChannelDirectory>,
    /// True while account directory discovery is in flight.
    pub(crate) discovering_channels: bool,
    /// Wall deadline for the in-flight directory request (None when idle).
    channels_discover_deadline: Option<Instant>,
    pub(crate) character_area: CharacterArea,
    /// Bumped when the authenticated account changes so a late create cannot
    /// write the previous account's result into the new one.
    account_epoch: u64,
    /// Equipped slot name and content id, keyed by character. Empty on the
    /// channel login path, which does not receive appearance.
    appearances: std::collections::HashMap<CharacterId, Vec<(String, u32)>>,
}

#[derive(Debug)]
pub(crate) struct LobbyCard {
    pub(crate) character_id: CharacterId,
    pub(crate) name: String,
    pub(crate) roster_position: u8,
    pub(crate) equipped: Vec<(String, u32)>,
}

impl FrontendRuntime {
    pub(crate) fn new() -> Self {
        Self {
            handoff: EnterHandoff::Idle,
            enter_rejection: None,
            session: FrontendSession::Disconnected,
            stage: FrontendStage::Intro,
            target: None,
            intro_elapsed: 0.0,
            selected_channel: None,
            account_channel: None,
            login_directory: None,
            discovering_channels: false,
            channels_discover_deadline: None,
            character_area: CharacterArea::new(),
            account_epoch: 0,
            appearances: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn create_in_flight(&self) -> bool {
        self.character_area.outstanding.is_some()
            || self.character_area.creation == CreationState::Pending
    }

    /// Drop in-flight creation for the account that is no longer on screen.
    pub(crate) fn retire_account_operations(&mut self) {
        self.account_epoch = self.account_epoch.wrapping_add(1);
        self.character_area.outstanding = None;
        if matches!(
            self.character_area.creation,
            CreationState::Pending | CreationState::Unknown
        ) {
            self.character_area.cancel_creation();
        }
    }

    pub(crate) fn appearance_pairs(&self, id: CharacterId) -> &[(String, u32)] {
        self.appearances.get(&id).map(Vec::as_slice).unwrap_or(&[])
    }

    pub(crate) fn show_lobby_roster(
        &mut self,
        cards: &[LobbyCard],
        channel: Option<u32>,
        scene: &mut FrontendScene,
        keep_pending: bool,
    ) {
        self.session = FrontendSession::Ready;
        if let Some(channel) = channel {
            self.account_channel = Some(channel);
            self.selected_channel = Some(channel);
        }
        self.character_area.slots = std::array::from_fn(|_| CharacterSlotState::Empty);
        self.appearances.clear();
        for card in cards {
            let index = usize::from(card.roster_position);
            if index >= self.character_area.slots.len() {
                continue;
            }
            self.character_area.slots[index] = CharacterSlotState::Occupied {
                character_id: card.character_id,
                name: card.name.clone(),
            };
            self.appearances
                .insert(card.character_id, card.equipped.clone());
        }
        self.character_area.selected_id = self
            .character_area
            .selected_id
            .filter(|id| self.appearances.contains_key(id));
        self.character_area.selected_slot = self.character_area.selected_id.and_then(|id| {
            self.character_area.slots.iter().position(|slot| {
                matches!(slot, CharacterSlotState::Occupied { character_id, .. } if *character_id == id)
            }).map(|index| index as u8)
        });
        let pending = self.character_area.creation;
        let draft = self.character_area.draft.clone();
        let mode = self.character_area.mode;
        let appeared = self
            .character_area
            .outstanding
            .as_ref()
            .is_some_and(|op| cards.iter().any(|card| card.name == op.name));
        if appeared {
            self.character_area.outstanding = None;
        }
        let keep_pending = keep_pending && !appeared;
        if !(keep_pending && pending == CreationState::Pending) {
            self.character_area.cancel_creation();
        }
        self.request(FrontendStage::CharacterSelect, scene);
        if keep_pending && pending == CreationState::Pending {
            self.character_area.creation = pending;
            self.character_area.draft = draft;
            self.character_area.mode = mode;
        }
    }

    /// Record a committed character without clearing the rest of the roster.
    pub(crate) fn note_committed_character(&mut self, id: CharacterId, name: String, slot: u8) {
        let index = usize::from(slot);
        if index < self.character_area.slots.len() {
            self.character_area.slots[index] = CharacterSlotState::Occupied {
                character_id: id,
                name,
            };
        }
        self.character_area.selected_id = Some(id);
        self.character_area.selected_slot = Some(slot);
        self.character_area.outstanding = None;
        self.character_area.cancel_creation();
    }

    /// Start (or restart) a bounded channel-directory wait. Returns false when a
    /// request is already outstanding so callers can avoid flooding ListChannels.
    pub(crate) fn begin_channel_discovery(&mut self) -> bool {
        if self.discovering_channels {
            return false;
        }
        self.discovering_channels = true;
        self.channels_discover_deadline = Some(Instant::now() + CHANNEL_DIRECTORY_TIMEOUT);
        true
    }

    pub(crate) fn finish_channel_discovery(&mut self) {
        self.discovering_channels = false;
        self.channels_discover_deadline = None;
    }

    /// Clear the loading state when the directory request exceeds the bound.
    pub(crate) fn poll_channel_discovery_timeout(&mut self) {
        let Some(deadline) = self.channels_discover_deadline else {
            return;
        };
        if Instant::now() >= deadline {
            self.finish_channel_discovery();
        }
    }

    /// No foreground is painted or accepts input during travel (or during Intro).
    pub(crate) fn visible_stage(&self) -> Option<FrontendStage> {
        (self.target.is_none() && self.stage != FrontendStage::Intro).then_some(self.stage)
    }

    pub(crate) fn selected_channel(&self) -> Option<u32> {
        self.selected_channel
    }

    fn channel_selectable(&self, channel: u32) -> bool {
        if !purgatory_protocol::channel_id_valid(channel) {
            return false;
        }
        let Some(directory) = self.login_directory.as_ref() else {
            return self.account_channel == Some(channel);
        };
        if directory.availability == purgatory_protocol::ChannelDirectoryAvailability::Unavailable {
            return false;
        }
        directory.channels.iter().any(|row| {
            row.id == channel && row.status == purgatory_protocol::ChannelDirectoryRowStatus::Up
        })
    }

    pub(crate) fn selected_character(&self) -> Option<u8> {
        self.character_area.selected_slot.filter(|&slot| {
            matches!(
                self.character_area.slots.get(usize::from(slot)),
                Some(CharacterSlotState::Occupied { .. })
            )
        })
    }

    pub(crate) fn selected_character_name(&self) -> Option<&str> {
        let slot = usize::from(self.selected_character()?);
        match self.character_area.slots.get(slot)? {
            CharacterSlotState::Occupied { name, .. } => Some(name.as_str()),
            CharacterSlotState::Empty => None,
        }
    }

    /// Also used by diagnostic shortcuts; active transitions cannot be retargeted.
    pub(crate) fn request(&mut self, stage: FrontendStage, scene: &mut FrontendScene) {
        if self.handoff != EnterHandoff::Idle || self.target.is_some() || stage == self.stage {
            return;
        }
        self.target = Some(stage);
        self.character_area.cancel_creation();
        scene.request(stage.stop());
    }

    pub(crate) fn act(&mut self, action: FrontendAction, scene: &mut FrontendScene) {
        if self.handoff != EnterHandoff::Idle {
            return;
        }
        if action == FrontendAction::EnterWorld {
            if let Some(character_id) = self.enter_character() {
                self.enter_rejection = None;
                self.handoff = EnterHandoff::FadingOut {
                    character_id,
                    elapsed: 0.0,
                };
            }
            return;
        }
        if self.character_area.creation == CreationState::Pending {
            if matches!(
                action,
                FrontendAction::Back | FrontendAction::CancelCreation
            ) {
                self.character_area.cancel_creation();
            }
            return;
        }
        if self.target.is_some() {
            return;
        }
        if self.stage == FrontendStage::CharacterSelect
            && matches!(self.character_area.mode, CharacterAreaMode::Creating { .. })
        {
            if matches!(
                action,
                FrontendAction::Back | FrontendAction::CancelCreation
            ) {
                self.character_area.cancel_creation();
            } else if action == FrontendAction::CreateCharacter
                && self.character_area.can_create()
                && let Some(draft) = self.character_area.draft.clone()
            {
                self.character_area.outstanding = Some(OutstandingCreate {
                    epoch: self.account_epoch,
                    name: draft.name,
                    slot: draft.slot,
                });
                self.character_area.creation = CreationState::Pending;
            }
            return;
        }
        let next = match (self.stage, action) {
            (FrontendStage::Login, FrontendAction::ContinueFromLogin)
                if self.session == FrontendSession::Ready =>
            {
                FrontendStage::ChannelSelect
            }
            (FrontendStage::ChannelSelect, FrontendAction::RetryChannels) => {
                // App arms discovery + ListChannels; ignore clicks while in flight.
                if !self.discovering_channels {
                    self.login_directory = None;
                }
                return;
            }
            (FrontendStage::ChannelSelect, FrontendAction::SelectChannel(channel))
                if self.channel_selectable(channel) =>
            {
                self.selected_channel = Some(channel);
                // Already connected to this channel (dev / prior connect): advance.
                if self.account_channel == Some(channel) && self.session == FrontendSession::Ready {
                    FrontendStage::CharacterSelect
                } else {
                    // App reconnects to the selected channel before character select.
                    return;
                }
            }
            (FrontendStage::CharacterSelect, FrontendAction::SelectCharacter(slot @ 0..=2)) => {
                self.character_area.selected_slot = Some(slot);
                self.character_area.selected_id = match self.character_area.slots[usize::from(slot)]
                {
                    CharacterSlotState::Occupied { character_id, .. } => Some(character_id),
                    CharacterSlotState::Empty => None,
                };
                return;
            }
            (FrontendStage::CharacterSelect, FrontendAction::BeginCreate(slot)) => {
                if self.character_area.outstanding.is_some() {
                    return;
                }
                if self.character_area.create_slot() == Some(slot) {
                    self.character_area.mode = CharacterAreaMode::Creating { slot };
                    self.character_area.draft = Some(CharacterCreationDraft {
                        slot,
                        name: String::new(),
                    });
                }
                return;
            }
            (FrontendStage::CharacterSelect, FrontendAction::Back) => FrontendStage::ChannelSelect,
            (FrontendStage::ChannelSelect, FrontendAction::Back) => FrontendStage::Login,
            _ => return,
        };
        self.request(next, scene);
    }

    pub(crate) fn replace_roster(&mut self, roster: &[CharacterSummary]) {
        self.character_area.slots = std::array::from_fn(|slot| {
            roster.get(slot).map_or(CharacterSlotState::Empty, |entry| {
                CharacterSlotState::Occupied {
                    character_id: entry.character_id,
                    name: entry.display_name.clone(),
                }
            })
        });
        self.character_area.selected_slot = self.character_area.selected_id.and_then(|id| {
            roster
                .iter()
                .position(|entry| entry.character_id == id)
                .map(|i| i as u8)
        });
        if self.character_area.selected_slot.is_none() {
            self.character_area.selected_id = None;
        }
        self.appearances.clear();
    }

    pub(crate) fn session_ready(
        &mut self,
        roster: &[CharacterSummary],
        channel: Option<u32>,
        scene: &mut FrontendScene,
    ) {
        self.account_channel = channel.filter(|&id| purgatory_protocol::channel_id_valid(id));
        self.session = FrontendSession::Ready;
        self.finish_channel_discovery();
        self.replace_roster(roster);
        if self
            .selected_channel
            .is_some_and(|id| self.account_channel == Some(id))
        {
            self.request(FrontendStage::CharacterSelect, scene);
        } else {
            self.request(FrontendStage::ChannelSelect, scene);
        }
    }

    pub(crate) fn account_directory_ready(
        &mut self,
        directory: purgatory_protocol::ChannelDirectory,
        scene: &mut FrontendScene,
    ) {
        self.finish_channel_discovery();
        self.login_directory = Some(directory);
        self.session = FrontendSession::Ready;
        self.request(FrontendStage::ChannelSelect, scene);
    }

    pub(crate) fn create_result(&mut self, result: &CreateCharacterResult) {
        let operation = self.character_area.outstanding.clone().or_else(|| {
            if self.character_area.creation != CreationState::Pending {
                return None;
            }
            self.character_area
                .draft
                .as_ref()
                .map(|draft| OutstandingCreate {
                    epoch: self.account_epoch,
                    name: draft.name.clone(),
                    slot: draft.slot,
                })
        });
        let Some(operation) = operation else {
            return;
        };
        if operation.epoch != self.account_epoch {
            self.character_area.outstanding = None;
            if self.character_area.creation == CreationState::Pending {
                self.character_area.cancel_creation();
            }
            return;
        }
        match result {
            CreateCharacterResult::Created { roster } => {
                // Another session for this DEV profile may have created earlier entries.
                // Global uniqueness plus the preserved name identifies our accepted name.
                let created = roster
                    .iter()
                    .find(|entry| entry.display_name == operation.name)
                    .map(|entry| entry.character_id);
                self.character_area.selected_id = created;
                self.replace_roster(roster);
                self.character_area.outstanding = None;
                self.character_area.cancel_creation();
            }
            CreateCharacterResult::Rejected(reason) => {
                let stayed = self.character_area.creation == CreationState::Pending
                    && self.character_area.mode
                        == (CharacterAreaMode::Creating {
                            slot: operation.slot,
                        });
                self.character_area.outstanding = None;
                if stayed {
                    self.character_area.creation = CreationState::Rejected(*reason);
                } else if self.character_area.creation == CreationState::Pending {
                    self.character_area.cancel_creation();
                }
            }
        }
    }

    /// The create was submitted and its outcome is not known.
    pub(crate) fn note_creation_unknown(&mut self) {
        let current = self
            .character_area
            .outstanding
            .as_ref()
            .is_none_or(|operation| operation.epoch == self.account_epoch);
        if !current {
            self.character_area.outstanding = None;
            if self.character_area.creation == CreationState::Pending {
                self.character_area.cancel_creation();
            }
            return;
        }
        if self.character_area.creation == CreationState::Pending {
            self.character_area.creation = CreationState::Unknown;
        }
    }

    pub(crate) fn enter_character(&self) -> Option<CharacterId> {
        if self.visible_stage() != Some(FrontendStage::CharacterSelect)
            || self.session != FrontendSession::Ready
            || self.character_area.mode != CharacterAreaMode::Browsing
            || self.character_area.creation == CreationState::Pending
            || self.handoff != EnterHandoff::Idle
        {
            return None;
        }
        let id = self.character_area.selected_id?;
        self.character_area.slots.iter().any(|s| matches!(s, CharacterSlotState::Occupied { character_id, .. } if *character_id == id)).then_some(id)
    }

    pub(crate) fn gameplay_input_locked(&self) -> bool {
        matches!(
            self.handoff,
            EnterHandoff::FadingOut { .. }
                | EnterHandoff::WaitingForGameplay
                | EnterHandoff::WaitingForWorldReady
        )
    }

    pub(crate) fn enter_alpha(&self) -> f32 {
        match self.handoff {
            EnterHandoff::Idle => 0.0,
            EnterHandoff::FadingOut { elapsed, .. } => (elapsed / 0.30).min(1.0),
            EnterHandoff::WaitingForGameplay | EnterHandoff::WaitingForWorldReady => 1.0,
            EnterHandoff::FadingIn { elapsed } => (1.0 - elapsed / 0.40).max(0.0),
        }
    }

    /// Yield entry once at black. World readiness comes from applied presentation.
    pub(crate) fn advance_handoff(&mut self, dt: f32) -> Option<CharacterId> {
        if !dt.is_finite() || dt <= 0.0 {
            return None;
        }
        match self.handoff {
            EnterHandoff::FadingOut {
                character_id,
                elapsed,
            } => {
                let elapsed = elapsed + dt;
                if elapsed >= 0.30 {
                    self.handoff = EnterHandoff::WaitingForGameplay;
                    return Some(character_id);
                }
                self.handoff = EnterHandoff::FadingOut {
                    character_id,
                    elapsed,
                };
            }
            EnterHandoff::FadingIn { elapsed } => {
                let elapsed = elapsed + dt;
                self.handoff = if elapsed >= 0.40 {
                    EnterHandoff::Idle
                } else {
                    EnterHandoff::FadingIn { elapsed }
                };
            }
            _ => {}
        }
        None
    }

    pub(crate) fn gameplay_ready(&mut self) {
        if self.handoff == EnterHandoff::WaitingForGameplay {
            self.handoff = EnterHandoff::WaitingForWorldReady;
        }
    }

    pub(crate) fn world_ready(&mut self, ready: bool) {
        if ready && self.handoff == EnterHandoff::WaitingForWorldReady {
            self.handoff = EnterHandoff::FadingIn { elapsed: 0.0 };
        }
    }

    pub(crate) fn enter_rejected(&mut self, reason: purgatory_protocol::CharacterEnterRejection) {
        if self.handoff == EnterHandoff::WaitingForGameplay {
            self.enter_rejection = Some(reason);
            self.handoff = EnterHandoff::FadingIn { elapsed: 0.0 };
        }
    }

    /// A rejected Lobby login must leave the form usable. Pending ignores input.
    pub(crate) fn login_rejected(&mut self) {
        if self.session == FrontendSession::Pending {
            self.session = FrontendSession::Disconnected;
        }
    }

    pub(crate) fn disconnected(&mut self, scene: &mut FrontendScene) {
        self.handoff = EnterHandoff::Idle;
        self.enter_rejection = None;
        self.session = FrontendSession::Disconnected;
        self.character_area = CharacterArea::new();
        self.selected_channel = None;
        self.account_channel = None;
        self.login_directory = None;
        self.appearances.clear();
        self.finish_channel_discovery();
        self.target = Some(FrontendStage::Login);
        scene.request(FrontendSceneStop::Login);
    }

    pub(crate) fn advance(&mut self, dt: f32, scene: &mut FrontendScene) {
        if !dt.is_finite() || dt <= 0.0 {
            return;
        }
        if let Some(target) = self.target {
            scene.advance(dt);
            if scene.is_at(target.stop()) {
                self.stage = target;
                self.target = None;
                self.intro_elapsed = 0.0;
            }
        } else if self.stage == FrontendStage::Intro {
            self.intro_elapsed += dt;
            if self.intro_elapsed >= INTRO_DELAY_SECONDS {
                self.request(FrontendStage::Login, scene);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_rejected_login_returns_the_form() {
        let mut runtime = super::FrontendRuntime::new();
        runtime.session = super::FrontendSession::Pending;
        runtime.login_rejected();
        assert_eq!(runtime.session, super::FrontendSession::Disconnected);
        runtime.session = super::FrontendSession::Ready;
        runtime.login_rejected();
        assert_eq!(runtime.session, super::FrontendSession::Ready);
    }

    #[test]
    fn frontend_character_name_contract() {
        for name in ["ABC", "abc123", "Ab3", "Abc123Def456"] {
            assert_eq!(super::validate_character_name(name), Ok(()), "{name}");
        }
        for name in [
            "",
            "AB",
            "Abc123Def4567",
            "A B",
            "A_B",
            "A.B",
            "A-B",
            "A!B",
            "A@B",
            "אבג",
            "Abé",
        ] {
            assert!(super::validate_character_name(name).is_err(), "{name}");
        }
    }

    #[test]
    fn frontend_creation_waits_for_authority_and_preserves_camera_and_case() {
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        let camera = scene.source_rect();
        for slot in [0, 2] {
            runtime.act(FrontendAction::SelectCharacter(slot), &mut scene);
            runtime.act(FrontendAction::BeginCreate(slot), &mut scene);
            assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
            assert!(runtime.character_area.draft.is_none());
        }
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        assert_eq!(runtime.character_area.draft.as_ref().unwrap().name, "");
        for name in ["", "Ab", "abc_", "Abc123Def4567", "אבג"] {
            runtime.character_area.draft.as_mut().unwrap().name = name.into();
            assert!(!runtime.character_area.can_create());
            runtime.act(FrontendAction::CreateCharacter, &mut scene);
            assert_eq!(runtime.character_area.slots[1], CharacterSlotState::Empty);
        }
        for action in [
            FrontendAction::SelectCharacter(0),
            FrontendAction::SelectChannel(99),
            FrontendAction::BeginCreate(2),
        ] {
            runtime.act(action, &mut scene);
            assert_eq!(
                runtime.character_area.mode,
                CharacterAreaMode::Creating { slot: 1 }
            );
            assert_eq!(runtime.character_area.selected_slot, Some(1));
        }
        runtime.character_area.draft.as_mut().unwrap().name = "Hero123".into();
        assert!(runtime.character_area.can_create());
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        assert_eq!(runtime.character_area.slots[1], CharacterSlotState::Empty);
        assert_eq!(runtime.character_area.creation, CreationState::Pending);
        runtime.create_result(&CreateCharacterResult::Created {
            roster: vec![
                CharacterSummary {
                    character_id: CharacterId::from_raw(10),
                    display_name: "Wanderer".into(),
                },
                CharacterSummary {
                    character_id: CharacterId::from_raw(30),
                    display_name: "Hero123".into(),
                },
                CharacterSummary {
                    character_id: CharacterId::from_raw(20),
                    display_name: "Warden".into(),
                },
            ],
        });
        assert_eq!(
            runtime.character_area.selected_id,
            Some(CharacterId::from_raw(30))
        );
        assert_eq!(runtime.character_area.slots.len(), 3);
        assert_eq!(
            runtime.character_area.slots[1],
            CharacterSlotState::Occupied {
                character_id: purgatory_common::CharacterId::from_raw(30),
                name: "Hero123".into()
            }
        );
        assert_eq!(runtime.selected_character(), Some(1));
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert!(runtime.character_area.draft.is_none());
        assert_eq!(
            runtime.visible_stage(),
            Some(FrontendStage::CharacterSelect)
        );
        assert_eq!(scene.source_rect(), camera);
        assert!(scene.is_at(FrontendSceneStop::Character));
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        assert!(runtime.character_area.draft.is_none());
        runtime.act(FrontendAction::Back, &mut scene);
        runtime.advance(1.0, &mut scene);
        assert_eq!(runtime.visible_stage(), Some(FrontendStage::ChannelSelect));
        assert_eq!(
            runtime.character_area.slots[1],
            CharacterSlotState::Occupied {
                character_id: purgatory_common::CharacterId::from_raw(30),
                name: "Hero123".into()
            }
        );
    }

    #[test]
    fn frontend_cancel_and_dev_navigation_discard_drafts() {
        for action in [FrontendAction::CancelCreation, FrontendAction::Back] {
            let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
            let camera = scene.source_rect();
            runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
            runtime.act(FrontendAction::BeginCreate(1), &mut scene);
            runtime.character_area.draft.as_mut().unwrap().name = "Abandoned".into();
            runtime.act(action, &mut scene);
            assert!(runtime.character_area.draft.is_none());
            assert_eq!(runtime.character_area.slots[1], CharacterSlotState::Empty);
            assert_eq!(runtime.selected_character(), None);
            assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
            assert_eq!(scene.source_rect(), camera);
            assert!(scene.is_at(FrontendSceneStop::Character));
            runtime.act(FrontendAction::BeginCreate(1), &mut scene);
            assert_eq!(runtime.character_area.draft.as_ref().unwrap().name, "");
        }
        for destination in [
            FrontendStage::Intro,
            FrontendStage::Login,
            FrontendStage::ChannelSelect,
        ] {
            let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
            runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
            runtime.act(FrontendAction::BeginCreate(1), &mut scene);
            runtime.character_area.draft.as_mut().unwrap().name = "Discard".into();
            runtime.request(destination, &mut scene);
            assert!(runtime.character_area.draft.is_none());
            assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
            runtime.advance(1.0, &mut scene);
            runtime.request(FrontendStage::CharacterSelect, &mut scene);
            runtime.advance(1.0, &mut scene);
            assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        }
    }
    use super::*;

    pub(super) fn at(stage: FrontendStage) -> (FrontendRuntime, FrontendScene) {
        let mut runtime = FrontendRuntime::new();
        runtime.session = crate::frontend_runtime::FrontendSession::Ready;
        runtime.login_directory = Some(test_directory(&[1, 2]));
        runtime.account_channel = Some(1);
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
        if stage != FrontendStage::Intro {
            runtime.advance(1.0, &mut scene);
        }
        (runtime, scene)
    }

    pub(crate) fn test_directory(ids: &[u32]) -> purgatory_protocol::ChannelDirectory {
        purgatory_protocol::ChannelDirectory {
            availability: purgatory_protocol::ChannelDirectoryAvailability::Ok,
            current_channel: 0,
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
    fn stages_use_the_locked_camera_stops() {
        for (stage, stop) in [
            (FrontendStage::Intro, FrontendSceneStop::Intro),
            (FrontendStage::Login, FrontendSceneStop::Login),
            (FrontendStage::ChannelSelect, FrontendSceneStop::Channel),
            (FrontendStage::CharacterSelect, FrontendSceneStop::Character),
        ] {
            let (_, scene) = at(stage);
            assert!(scene.is_at(stop));
        }
    }

    #[test]
    fn startup_and_intro_delay() {
        let (mut runtime, mut scene) = at(FrontendStage::Intro);
        assert_eq!(runtime.stage, FrontendStage::Intro);
        assert!(scene.is_at(FrontendSceneStop::Intro));
        assert_eq!(runtime.visible_stage(), None);
        runtime.advance(INTRO_DELAY_SECONDS - 0.25, &mut scene);
        assert_eq!(runtime.target, None);
        runtime.advance(0.25, &mut scene);
        assert_eq!(runtime.target, Some(FrontendStage::Login));
        assert_eq!(runtime.stage, FrontendStage::Intro);
        assert!(!scene.is_at(FrontendSceneStop::Login));
        runtime.advance(1.0, &mut scene);
        assert_eq!(runtime.visible_stage(), Some(FrontendStage::Login));
    }

    #[test]
    fn forward_and_back_wait_for_camera_arrival() {
        for (from, action, to) in [
            (
                FrontendStage::Login,
                FrontendAction::ContinueFromLogin,
                FrontendStage::ChannelSelect,
            ),
            (
                FrontendStage::ChannelSelect,
                FrontendAction::SelectChannel(1),
                FrontendStage::CharacterSelect,
            ),
            (
                FrontendStage::CharacterSelect,
                FrontendAction::Back,
                FrontendStage::ChannelSelect,
            ),
            (
                FrontendStage::ChannelSelect,
                FrontendAction::Back,
                FrontendStage::Login,
            ),
        ] {
            let (mut runtime, mut scene) = at(from);
            runtime.act(action, &mut scene);
            assert_eq!(runtime.target, Some(to));
            assert_eq!(runtime.visible_stage(), None);
            runtime.advance(0.5, &mut scene);
            assert_eq!(runtime.stage, from);
            assert!(!scene.is_at(to.stop()));
            runtime.advance(0.5, &mut scene);
            assert_eq!(runtime.stage, to);
            assert_eq!(runtime.target, None);
            assert_eq!(runtime.visible_stage(), Some(to));
            assert!(scene.is_at(to.stop()));
        }
    }

    #[test]
    fn login_and_intro_back_and_current_stage_requests_are_noops() {
        for stage in [
            FrontendStage::Intro,
            FrontendStage::Login,
            FrontendStage::ChannelSelect,
            FrontendStage::CharacterSelect,
        ] {
            let (mut runtime, mut scene) = at(stage);
            runtime.request(stage, &mut scene);
            assert_eq!(runtime.target, None);
            assert!(scene.is_at(stage.stop()));
            if matches!(stage, FrontendStage::Intro | FrontendStage::Login) {
                runtime.act(FrontendAction::Back, &mut scene);
                assert_eq!(runtime.target, None);
            }
        }
    }

    #[test]
    fn transition_ignores_spam_back_selection_and_diagnostic_retarget() {
        let (mut runtime, mut scene) = at(FrontendStage::ChannelSelect);
        runtime.act(FrontendAction::SelectChannel(1), &mut scene);
        runtime.advance(0.5, &mut scene);
        let rect = scene.source_rect();
        for action in [
            FrontendAction::Back,
            FrontendAction::ContinueFromLogin,
            FrontendAction::SelectChannel(2),
            FrontendAction::SelectCharacter(2),
        ] {
            runtime.act(action, &mut scene);
        }
        runtime.request(FrontendStage::Login, &mut scene);
        assert_eq!(scene.source_rect(), rect);
        assert_eq!(runtime.selected_channel(), Some(1));
        assert_eq!(runtime.selected_character(), None);
        assert_eq!(runtime.stage, FrontendStage::ChannelSelect);
        runtime.advance(0.5, &mut scene);
        assert_eq!(
            runtime.visible_stage(),
            Some(FrontendStage::CharacterSelect)
        );
    }

    #[test]
    fn local_selections_persist_through_forward_and_back() {
        let (mut runtime, mut scene) = at(FrontendStage::Login);
        for action in [
            FrontendAction::ContinueFromLogin,
            FrontendAction::SelectChannel(1),
            FrontendAction::SelectCharacter(2),
            FrontendAction::Back,
            FrontendAction::Back,
            FrontendAction::ContinueFromLogin,
            FrontendAction::SelectChannel(1),
        ] {
            runtime.act(action, &mut scene);
            runtime.advance(1.0, &mut scene);
        }
        assert_eq!(
            runtime.visible_stage(),
            Some(FrontendStage::CharacterSelect)
        );
        assert_eq!(runtime.selected_channel(), Some(1));
        assert_eq!(runtime.selected_character(), Some(2));
        assert_eq!(runtime.target, None); // Character selection never enters Game.
    }

    #[test]
    fn invalid_dt_actions_and_slots_are_ignored() {
        let (mut runtime, mut scene) = at(FrontendStage::Intro);
        for dt in [f32::NAN, f32::INFINITY, -1.0, 0.0] {
            runtime.advance(dt, &mut scene);
        }
        assert_eq!(runtime.intro_elapsed, 0.0);
        for stage in [
            FrontendStage::Intro,
            FrontendStage::Login,
            FrontendStage::ChannelSelect,
            FrontendStage::CharacterSelect,
        ] {
            let (mut runtime, mut scene) = at(stage);
            runtime.act(FrontendAction::SelectChannel(99), &mut scene);
            runtime.act(FrontendAction::SelectCharacter(9), &mut scene);
            assert_eq!(runtime.target, None);
            assert_eq!(runtime.selected_channel(), None);
            assert_eq!(runtime.selected_character(), None);
        }
    }

    #[test]
    fn diagnostic_intro_restarts_presentation_delay_after_arrival() {
        let (mut runtime, mut scene) = at(FrontendStage::Login);
        runtime.request(FrontendStage::Intro, &mut scene);
        runtime.advance(1.0, &mut scene);
        assert_eq!(runtime.intro_elapsed, 0.0);
        runtime.advance(INTRO_DELAY_SECONDS, &mut scene);
        assert_eq!(runtime.target, Some(FrontendStage::Login));
    }

    #[test]
    fn character_roster_distinguishes_area_selection_from_playable_selection() {
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert_eq!(runtime.character_area.slots.len(), 3);
        assert!(matches!(
            runtime.character_area.slots[0],
            CharacterSlotState::Occupied { .. }
        ));
        assert_eq!(runtime.character_area.slots[1], CharacterSlotState::Empty);
        runtime.act(FrontendAction::SelectCharacter(0), &mut scene);
        assert_eq!(runtime.selected_character(), Some(0));
        assert_eq!(runtime.character_area.create_slot(), None);
        runtime.act(FrontendAction::BeginCreate(0), &mut scene);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        assert_eq!(runtime.character_area.selected_slot, Some(1));
        assert_eq!(runtime.selected_character(), None);
        assert_eq!(runtime.character_area.create_slot(), Some(1));
    }

    #[test]
    fn creation_cancel_and_back_stay_at_character_camera_then_browsing_back_travels() {
        for cancel in [FrontendAction::CancelCreation, FrontendAction::Back] {
            let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
            runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
            let rect = scene.source_rect();
            runtime.act(FrontendAction::BeginCreate(1), &mut scene);
            assert_eq!(
                runtime.character_area.mode,
                CharacterAreaMode::Creating { slot: 1 }
            );
            assert_eq!(runtime.character_area.create_slot(), None);
            runtime.act(FrontendAction::SelectCharacter(0), &mut scene);
            runtime.act(FrontendAction::BeginCreate(2), &mut scene);
            assert_eq!(runtime.character_area.selected_slot, Some(1));
            runtime.advance(2.0, &mut scene);
            assert_eq!(scene.source_rect(), rect);
            assert!(scene.is_at(FrontendSceneStop::Character));
            runtime.act(cancel, &mut scene);
            assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
            assert_eq!(
                runtime.visible_stage(),
                Some(FrontendStage::CharacterSelect)
            );
            assert_eq!(scene.source_rect(), rect);
            runtime.act(FrontendAction::Back, &mut scene);
            assert_eq!(runtime.target, Some(FrontendStage::ChannelSelect));
            assert_eq!(runtime.visible_stage(), None);
            runtime.act(FrontendAction::BeginCreate(1), &mut scene);
            assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        }
    }

    #[test]
    fn diagnostic_departure_discards_creation_mode() {
        let (mut runtime, mut scene) = at(FrontendStage::CharacterSelect);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.request(FrontendStage::Login, &mut scene);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        runtime.advance(1.0, &mut scene);
        runtime.request(FrontendStage::CharacterSelect, &mut scene);
        runtime.advance(1.0, &mut scene);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
    }
}
#[cfg(test)]
mod pregame_tests {
    use super::*;
    use crate::lifecycle::{ClientLifecycle, ClientScreen};
    use crate::network::NetworkFailureKind;
    use crate::network::state::{ConnectionState, NetworkEvent};

    fn roster(count: usize) -> Vec<CharacterSummary> {
        (0..count)
            .map(|i| CharacterSummary {
                character_id: CharacterId::from_raw(70 + i as u64),
                display_name: format!("Hero{i}"),
            })
            .collect()
    }

    #[test]
    fn frontend_authoritative_slots_pending_rejections_success_and_disconnect() {
        let mut runtime = FrontendRuntime::new();
        let mut scene = FrontendScene::new();
        for count in [0, 1, 3] {
            runtime.replace_roster(&roster(count));
            assert_eq!(runtime.character_area.slots.len(), 3);
            for (slot, state) in runtime.character_area.slots.iter().enumerate() {
                assert_eq!(
                    matches!(state, CharacterSlotState::Occupied { .. }),
                    slot < count
                );
            }
        }
        runtime.login_directory = Some(super::tests::test_directory(&[1]));
        runtime.session_ready(&[], Some(1), &mut scene);
        runtime.advance(1.0, &mut scene);
        runtime.selected_channel = Some(1);
        runtime.act(FrontendAction::SelectChannel(1), &mut scene);
        runtime.advance(1.0, &mut scene);
        runtime.act(FrontendAction::SelectCharacter(0), &mut scene);
        runtime.act(FrontendAction::BeginCreate(0), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "Hero0".into();
        let camera = scene.source_rect();
        for reason in [
            CharacterCreateRejection::NameTaken,
            CharacterCreateRejection::RosterFull,
            CharacterCreateRejection::InvalidName,
            CharacterCreateRejection::StorageFailure,
            CharacterCreateRejection::Unregistered,
        ] {
            runtime.act(FrontendAction::CreateCharacter, &mut scene);
            assert_eq!(runtime.character_area.creation, CreationState::Pending);
            assert!(!runtime.character_area.can_create());
            runtime.act(FrontendAction::CreateCharacter, &mut scene);
            assert_eq!(runtime.character_area.creation, CreationState::Pending);
            runtime.create_result(&CreateCharacterResult::Rejected(reason));
            assert_eq!(runtime.character_area.draft.as_ref().unwrap().name, "Hero0");
            assert_eq!(
                runtime.character_area.mode,
                CharacterAreaMode::Creating { slot: 0 }
            );
            assert_eq!(
                runtime.character_area.creation,
                CreationState::Rejected(reason)
            );
            assert_eq!(runtime.character_area.slots[0], CharacterSlotState::Empty);
        }
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        runtime.create_result(&CreateCharacterResult::Created { roster: roster(1) });
        assert_eq!(
            runtime.character_area.selected_id,
            Some(CharacterId::from_raw(70))
        );
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert_eq!(scene.source_rect(), camera);
        assert_eq!(
            runtime.visible_stage(),
            Some(FrontendStage::CharacterSelect)
        );
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "Hero1".into();
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        runtime.disconnected(&mut scene);
        runtime.advance(1.0, &mut scene);
        assert_eq!(runtime.visible_stage(), Some(FrontendStage::Login));
        assert!(
            runtime
                .character_area
                .slots
                .iter()
                .all(|s| *s == CharacterSlotState::Empty)
        );
        assert_eq!(runtime.character_area.selected_id, None);
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
    }

    #[test]
    fn a_cancelled_draft_does_not_stay_pending_and_a_late_result_stays_honest() {
        let (mut runtime, mut scene) = super::tests::at(FrontendStage::CharacterSelect);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "LateHero".into();
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        runtime.act(FrontendAction::CancelCreation, &mut scene);
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert!(runtime.character_area.draft.is_none());
        assert!(!runtime.character_area.can_create());
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        assert!(runtime.character_area.draft.is_none());
        runtime.create_result(&CreateCharacterResult::Rejected(
            CharacterCreateRejection::NameTaken,
        ));
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert!(
            runtime.character_area.outstanding.is_none(),
            "outstanding {:?}",
            runtime
                .character_area
                .outstanding
                .as_ref()
                .map(|op| &op.name)
        );
        assert_eq!(runtime.character_area.selected_slot, Some(1));
        assert_eq!(runtime.character_area.create_slot(), Some(1));
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "LateHero".into();
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        runtime.act(FrontendAction::Back, &mut scene);
        runtime.create_result(&CreateCharacterResult::Created {
            roster: vec![CharacterSummary {
                character_id: CharacterId::from_raw(70),
                display_name: "LateHero".into(),
            }],
        });
        assert!(matches!(
            runtime.character_area.slots[0],
            CharacterSlotState::Occupied { ref name, .. } if name == "LateHero"
        ));
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "Other".into();
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        runtime.note_creation_unknown();
        assert_eq!(runtime.character_area.creation, CreationState::Unknown);
        assert!(!runtime.character_area.can_create());
        let before = runtime.character_area.slots.clone();
        runtime.retire_account_operations();
        runtime.create_result(&CreateCharacterResult::Created { roster: roster(3) });
        assert_eq!(runtime.character_area.slots, before);
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
    }

    #[test]
    fn frontend_lifecycle_filters_stale_roster_and_create_and_reconnects() {
        let mut life = ClientLifecycle::new(purgatory_protocol::dev_socket_addr());
        let a = life.try_begin_connect().unwrap();
        life.apply(NetworkEvent::Handshaking { attempt_id: a });
        let ready = |attempt_id, count| NetworkEvent::FrontendSessionReady {
            attempt_id,
            ready: purgatory_protocol::FrontendSessionReady {
                connection_id: purgatory_protocol::ConnectionId::from_raw(9),
                roster: roster(count),
            },
            channel: None,
        };
        assert!(life.apply(ready(a, 0)));
        assert_eq!(life.view().state, ConnectionState::Connected);
        assert_eq!(life.screen(), ClientScreen::Connection);
        assert!(!life.gameplay_actions_allowed());
        life.apply(NetworkEvent::Disconnected {
            attempt_id: a,
            kind: NetworkFailureKind::TransportLost,
        });
        let b = life.try_begin_connect().unwrap();
        assert_ne!(a, b);
        life.apply(NetworkEvent::Handshaking { attempt_id: b });
        assert!(!life.apply(ready(a, 3)));
        assert!(!life.apply(NetworkEvent::CharacterCreateResult {
            attempt_id: a,
            result: CreateCharacterResult::Created { roster: roster(3) }
        }));
        assert!(life.apply(ready(b, 1)));
        assert_eq!(life.screen(), ClientScreen::Connection);
        // A generic Connected event never authorizes gameplay; only explicit Welcome delivery does.
        assert!(life.apply(NetworkEvent::GameplayReady { attempt_id: b }));
        assert_eq!(life.screen(), ClientScreen::Game);
    }
    #[test]
    fn frontend_create_selects_own_name_when_another_session_created_first() {
        let mut runtime = FrontendRuntime::new();
        runtime.character_area.mode = CharacterAreaMode::Creating { slot: 0 };
        runtime.character_area.creation = CreationState::Pending;
        runtime.character_area.draft = Some(CharacterCreationDraft {
            slot: 0,
            name: "Hero1".into(),
        });
        runtime.create_result(&CreateCharacterResult::Created { roster: roster(2) });
        assert_eq!(
            runtime.character_area.selected_id,
            Some(CharacterId::from_raw(71))
        );
        assert_eq!(runtime.character_area.selected_slot, Some(1));
    }
}

#[cfg(test)]
mod account_channel_tests {
    use super::*;
    #[test]
    fn account_session_only_enters_the_connected_channel() {
        let (mut runtime, mut scene) = super::tests::at(FrontendStage::Login);
        runtime.login_directory = Some(super::tests::test_directory(&[3]));
        runtime.session_ready(&[], Some(3), &mut scene);
        runtime.advance(1.0, &mut scene);
        runtime.act(FrontendAction::SelectChannel(1), &mut scene);
        assert_eq!(runtime.selected_channel(), None);
        runtime.act(FrontendAction::SelectChannel(3), &mut scene);
        assert_eq!(runtime.selected_channel(), Some(3));
        runtime.disconnected(&mut scene);
        assert_eq!(runtime.account_channel, None);
    }

    #[test]
    fn selecting_non_default_channel_does_not_silently_advance() {
        let (mut runtime, mut scene) = super::tests::at(FrontendStage::ChannelSelect);
        runtime.login_directory = Some(super::tests::test_directory(&[1, 2]));
        runtime.account_channel = Some(1);
        runtime.session = FrontendSession::Ready;
        runtime.act(FrontendAction::SelectChannel(2), &mut scene);
        assert_eq!(runtime.selected_channel(), Some(2));
        assert_eq!(
            runtime.target, None,
            "must wait for reconnect, not fake advance"
        );
        assert_eq!(runtime.visible_stage(), Some(FrontendStage::ChannelSelect));
        runtime.act(FrontendAction::SelectChannel(1), &mut scene);
        assert_eq!(runtime.selected_channel(), Some(1));
        assert_eq!(runtime.target, Some(FrontendStage::CharacterSelect));
    }

    #[test]
    fn lobby_roster_keeps_equipment_on_the_character_id() {
        let (mut runtime, mut scene) = super::tests::at(FrontendStage::ChannelSelect);
        let ada = CharacterId::from_raw(11);
        let bea = CharacterId::from_raw(12);
        runtime.show_lobby_roster(
            &[
                LobbyCard {
                    character_id: ada,
                    name: "Ada".into(),
                    roster_position: 0,
                    equipped: vec![("weapon".into(), 30_006)],
                },
                LobbyCard {
                    character_id: bea,
                    name: "Bea".into(),
                    roster_position: 2,
                    equipped: Vec::new(),
                },
            ],
            Some(2),
            &mut scene,
            false,
        );
        assert_eq!(
            runtime.appearance_pairs(ada),
            &[("weapon".to_string(), 30_006)]
        );
        assert!(runtime.appearance_pairs(bea).is_empty());
        assert!(matches!(
            runtime.character_area.slots[1],
            CharacterSlotState::Empty
        ));
        runtime.show_lobby_roster(
            &[LobbyCard {
                character_id: bea,
                name: "Bea".into(),
                roster_position: 0,
                equipped: Vec::new(),
            }],
            Some(2),
            &mut scene,
            false,
        );
        assert!(runtime.appearance_pairs(ada).is_empty());
        assert!(matches!(
            runtime.character_area.slots[0],
            CharacterSlotState::Occupied { character_id, .. } if character_id == bea
        ));
        runtime.disconnected(&mut scene);
        assert!(runtime.appearance_pairs(bea).is_empty());
    }

    #[test]
    fn a_second_create_click_stays_pending_and_back_leaves_it() {
        let (mut runtime, mut scene) = super::tests::at(FrontendStage::CharacterSelect);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "Hero123".into();
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        assert_eq!(runtime.character_area.creation, CreationState::Pending);
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        assert_eq!(runtime.character_area.creation, CreationState::Pending);
        runtime.act(FrontendAction::Back, &mut scene);
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
        assert_eq!(runtime.character_area.mode, CharacterAreaMode::Browsing);
        assert_eq!(
            runtime.visible_stage(),
            Some(FrontendStage::CharacterSelect)
        );
    }

    #[test]
    fn a_roster_refresh_does_not_clear_a_pending_create() {
        let (mut runtime, mut scene) = super::tests::at(FrontendStage::CharacterSelect);
        runtime.act(FrontendAction::SelectCharacter(1), &mut scene);
        runtime.act(FrontendAction::BeginCreate(1), &mut scene);
        runtime.character_area.draft.as_mut().unwrap().name = "Hero123".into();
        runtime.act(FrontendAction::CreateCharacter, &mut scene);
        runtime.show_lobby_roster(
            &[LobbyCard {
                character_id: CharacterId::from_raw(7),
                name: "Existing".into(),
                roster_position: 0,
                equipped: Vec::new(),
            }],
            Some(1),
            &mut scene,
            true,
        );
        assert_eq!(runtime.character_area.creation, CreationState::Pending);
        assert_eq!(
            runtime
                .character_area
                .draft
                .as_ref()
                .map(|draft| draft.name.as_str()),
            Some("Hero123")
        );
        runtime.note_committed_character(CharacterId::from_raw(8), "Hero123".into(), 1);
        assert_eq!(runtime.character_area.creation, CreationState::Idle);
        assert!(matches!(
            runtime.character_area.slots[1],
            CharacterSlotState::Occupied { character_id, .. } if character_id == CharacterId::from_raw(8)
        ));
        assert!(matches!(
            runtime.character_area.slots[0],
            CharacterSlotState::Occupied { character_id, .. } if character_id == CharacterId::from_raw(7)
        ));
    }

    #[test]
    fn channel_discovery_blocks_duplicate_begin_until_finished() {
        let mut runtime = FrontendRuntime::new();
        assert!(runtime.begin_channel_discovery());
        assert!(!runtime.begin_channel_discovery());
        runtime.finish_channel_discovery();
        assert!(runtime.begin_channel_discovery());
    }
}

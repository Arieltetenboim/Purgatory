//! Explicit client connection state. Not a pile of booleans.

use std::fmt;
use std::net::SocketAddr;
use std::time::{Duration, Instant};

use purgatory_protocol::{ConnectionId, DEFAULT_DEV_HOST, DEFAULT_DEV_PORT, DisconnectReason};

use super::diagnostics::{
    DiagKind, NETWORK_HISTORY_CAP, NetworkCounters, NetworkDiagEvent, NetworkHistory, RttStats,
};
use super::failure::{FailureOrigin, NetworkFailureKind};

/// Client-local generation for one connect attempt. Never sent on the wire.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Hash)]
pub struct ConnectionAttemptId(u64);

impl ConnectionAttemptId {
    pub const NONE: Self = Self(0);

    #[must_use]
    pub const fn from_raw(raw: u64) -> Self {
        Self(raw)
    }

    #[must_use]
    pub const fn get(self) -> u64 {
        self.0
    }

    #[must_use]
    pub const fn is_none(self) -> bool {
        self.0 == 0
    }
}

impl fmt::Display for ConnectionAttemptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Client-side session lifecycle (NetworkState equivalent).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ConnectionState {
    Disconnected,
    Connecting,
    Handshaking,
    /// Transport/session active; does not imply gameplay entry.
    Connected,
    Rejected,
}

impl ConnectionState {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Disconnected => "Disconnected",
            Self::Connecting => "Connecting",
            Self::Handshaking => "Handshaking",
            Self::Connected => "Connected",
            Self::Rejected => "Rejected",
        }
    }
}

/// Commands from the UI thread.
///
/// Connect is `try_send` on a bounded mpsc (never block winit). Disconnect and
/// Shutdown are delivered via the runtime watch control plane so they cannot
/// be stranded behind Connect pressure.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum NetworkCommand {
    EnterCharacter {
        attempt_id: ConnectionAttemptId,
        character_id: purgatory_common::CharacterId,
        channel: u32,
    },
    CreateCharacter {
        attempt_id: ConnectionAttemptId,
        name: String,
    },
    Connect {
        attempt_id: ConnectionAttemptId,
        login: LoginRequest,
    },
    /// Account HTTP sign-in only: returns the authoritative channel directory
    /// without opening a gameplay session.
    DiscoverAccount {
        attempt_id: ConnectionAttemptId,
        username: String,
        password: String,
        register: bool,
    },
    Disconnect,
    Shutdown,
}

/// How a Connect proves who the player is (ADR-0079).
#[derive(Clone, Eq, PartialEq)]
pub enum LoginRequest {
    /// Development login (servers built with `dev-login` only).
    ///
    /// `preferred_channel` selects a destination from the Director's public
    /// loopback channel list when set. `None` connects to the configured
    /// default endpoint (single server, or the directory session) and
    /// discovers membership after `FrontendSessionReady`. Account login is
    /// unchanged and still uses the account service.
    Dev {
        name: String,
        preferred_channel: Option<u32>,
    },
    /// Sign in to the account service, optionally registering first, then
    /// enter the selected (or sole) listed channel with the session token.
    Account {
        username: String,
        password: String,
        register: bool,
        /// Authoritative channel id from the account directory. `None` keeps
        /// the historical first-listed placement only when the directory has
        /// exactly one channel.
        preferred_channel: Option<u32>,
    },
    /// Lobby admission ticket for one character on one destination channel.
    /// The ticket is retried until Welcome or a refusal. It is not a second login.
    Admission {
        address: String,
        server_name: String,
        channel: u32,
        ticket: Vec<u8>,
        character_id: purgatory_common::CharacterId,
    },
}

impl std::fmt::Debug for LoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Dev {
                name,
                preferred_channel,
            } => f
                .debug_struct("Dev")
                .field("name", name)
                .field("preferred_channel", preferred_channel)
                .finish(),
            Self::Account {
                username,
                register,
                preferred_channel,
                ..
            } => f
                .debug_struct("Account")
                .field("username", username)
                .field("password", &"<redacted>")
                .field("register", register)
                .field("preferred_channel", preferred_channel)
                .finish(),
            Self::Admission {
                address,
                server_name,
                channel,
                character_id,
                ..
            } => f
                .debug_struct("Admission")
                .field("address", address)
                .field("server_name", server_name)
                .field("channel", channel)
                .field("ticket", &"<redacted>")
                .field("character_id", character_id)
                .finish(),
        }
    }
}

/// Semantic events consumed by presentation. No Quinn types.
#[derive(Clone, Debug)]
pub enum NetworkEvent {
    CharacterEnterRejected {
        attempt_id: ConnectionAttemptId,
        reason: purgatory_protocol::CharacterEnterRejection,
    },
    FrontendSessionReady {
        attempt_id: ConnectionAttemptId,
        ready: purgatory_protocol::FrontendSessionReady,
        /// Channel id of the connect target, when the login named one
        /// (an account login's channel list); `None` for a development
        /// login to a configured address.
        channel: Option<u32>,
    },
    CharacterCreateResult {
        attempt_id: ConnectionAttemptId,
        result: purgatory_protocol::CreateCharacterResult,
    },
    /// Only emitted for authoritative Welcome, never generic connectivity.
    GameplayReady {
        attempt_id: ConnectionAttemptId,
    },
    Connecting {
        attempt_id: ConnectionAttemptId,
    },
    Handshaking {
        attempt_id: ConnectionAttemptId,
    },
    Connected {
        attempt_id: ConnectionAttemptId,
        connection_id: ConnectionId,
        protocol_version: u32,
        server_tick_rate: u32,
        /// Channel id of the connect target, when known.
        channel: Option<u32>,
    },
    Rejected {
        attempt_id: ConnectionAttemptId,
        reason: DisconnectReason,
    },
    Disconnected {
        attempt_id: ConnectionAttemptId,
        kind: NetworkFailureKind,
    },
    RttUpdated {
        attempt_id: ConnectionAttemptId,
        rtt: Duration,
    },
    Interact {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerInteract,
    },
    DialogueLine {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerDialogueLine,
    },
    DialogueChoiceAccepted {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerDialogueChoiceAccepted,
    },
    Equipment {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerEquipment,
    },
    Item {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerItem,
    },
    Inventory {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerInventory,
    },
    PresentationOneShot {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerPresentationOneShot,
    },
    Ability {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerAbility,
    },
    AbilityGrants {
        attempt_id: ConnectionAttemptId,
        event: purgatory_protocol::ServerAbilityGrants,
    },
    /// The server moved this character's lease to `channel` (protocol v37):
    /// the runtime is reconnecting there with the ticket. Gameplay state of
    /// the old channel is gone; UI state stays.
    ChannelTransferStarted {
        attempt_id: ConnectionAttemptId,
        channel: u32,
    },
    /// The target channel admitted the ticket and entered the character.
    ChannelChanged {
        attempt_id: ConnectionAttemptId,
        channel: u32,
        connection_id: ConnectionId,
    },
    /// The server refused a channel change; the character stays.
    ChannelChangeRejected {
        attempt_id: ConnectionAttemptId,
        reason: purgatory_protocol::ChangeChannelRejection,
    },
    /// Authoritative channel directory (protocol v39).
    ChannelDirectory {
        attempt_id: ConnectionAttemptId,
        directory: purgatory_protocol::ChannelDirectory,
    },
    /// Account sign-in succeeded; gameplay connect has not started.
    AccountDirectory {
        attempt_id: ConnectionAttemptId,
        directory: purgatory_protocol::ChannelDirectory,
    },
}

impl NetworkEvent {
    #[must_use]
    pub const fn attempt_id(&self) -> ConnectionAttemptId {
        match *self {
            Self::FrontendSessionReady { attempt_id, .. }
            | Self::CharacterEnterRejected { attempt_id, .. }
            | Self::CharacterCreateResult { attempt_id, .. }
            | Self::GameplayReady { attempt_id }
            | Self::Connecting { attempt_id }
            | Self::Handshaking { attempt_id }
            | Self::Connected { attempt_id, .. }
            | Self::Rejected { attempt_id, .. }
            | Self::Disconnected { attempt_id, .. }
            | Self::RttUpdated { attempt_id, .. }
            | Self::Interact { attempt_id, .. }
            | Self::DialogueLine { attempt_id, .. }
            | Self::DialogueChoiceAccepted { attempt_id, .. }
            | Self::Equipment { attempt_id, .. }
            | Self::Item { attempt_id, .. }
            | Self::Inventory { attempt_id, .. }
            | Self::PresentationOneShot { attempt_id, .. }
            | Self::Ability { attempt_id, .. }
            | Self::AbilityGrants { attempt_id, .. }
            | Self::ChannelTransferStarted { attempt_id, .. }
            | Self::ChannelChanged { attempt_id, .. }
            | Self::ChannelChangeRejected { attempt_id, .. }
            | Self::ChannelDirectory { attempt_id, .. }
            | Self::AccountDirectory { attempt_id, .. } => attempt_id,
        }
    }

    /// Lifecycle-critical events must not be dropped under telemetry pressure.
    /// Interaction control is gameplay, not RTT telemetry.
    #[must_use]
    pub const fn is_lifecycle(&self) -> bool {
        !matches!(self, Self::RttUpdated { .. })
    }
}

/// UI-thread copy of network status. Updated only from [`NetworkEvent`]
/// (or explicit local connect/disconnect ownership).
#[derive(Clone, Debug)]
pub struct NetworkView {
    pub state: ConnectionState,
    pub active_attempt: ConnectionAttemptId,
    pub server: SocketAddr,
    pub protocol_version: Option<u32>,
    pub connection_id: Option<ConnectionId>,
    pub server_tick_rate: Option<u32>,
    pub rtt: Option<Duration>,
    pub rtt_stats: RttStats,
    pub connected_since: Option<Instant>,
    pub last_failure: Option<NetworkFailureKind>,
    pub last_failure_origin: Option<FailureOrigin>,
    pub messages_tx: u64,
    pub messages_rx: u64,
    pub counters: NetworkCounters,
    pub history: NetworkHistory,
    /// Owner-private inventory baseline received over the reliable control path.
    pub inventory: Vec<purgatory_protocol::InventoryEntry>,
    /// Session-local apply count. Later snapshots replace earlier ones for this attempt.
    pub inventory_generation: u64,
    /// Latest owner-visible item outcome for this session.
    pub last_item_result: Option<purgatory_protocol::ServerItem>,
    /// Latest owner-visible equipment outcome for this session.
    pub last_equipment_result: Option<purgatory_protocol::ServerEquipment>,
    /// Player-visible inventory failure text for the latest rejected outcome.
    pub inventory_failure_label: Option<String>,
    /// Owner-private authoritative ability grants. Empty until the baseline arrives.
    pub ability_grants: Vec<purgatory_common::ContentId>,
    /// Channel of the current session, when known: the connect target's
    /// channel (account login) or the channel a change arrived on.
    pub channel: Option<u32>,
    /// Set while the runtime reconnects to another channel.
    pub transferring_to: Option<u32>,
    /// Latest authoritative directory from the current session.
    pub channel_directory: Option<purgatory_protocol::ChannelDirectory>,
    next_attempt: u64,
}

impl NetworkView {
    #[must_use]
    pub fn new(server: SocketAddr) -> Self {
        Self {
            state: ConnectionState::Disconnected,
            active_attempt: ConnectionAttemptId::NONE,
            server,
            protocol_version: None,
            connection_id: None,
            server_tick_rate: None,
            rtt: None,
            rtt_stats: RttStats::default(),
            connected_since: None,
            last_failure: None,
            last_failure_origin: None,
            messages_tx: 0,
            messages_rx: 0,
            counters: NetworkCounters::default(),
            history: NetworkHistory::new(),
            inventory: Vec::new(),
            inventory_generation: 0,
            last_item_result: None,
            last_equipment_result: None,
            inventory_failure_label: None,
            ability_grants: Vec::new(),
            channel: None,
            transferring_to: None,
            channel_directory: None,
            next_attempt: 0,
        }
    }

    #[must_use]
    pub fn can_connect(&self) -> bool {
        matches!(
            self.state,
            ConnectionState::Disconnected | ConnectionState::Rejected
        )
    }

    /// Start a new attempt. None if Connecting/Handshaking/Connected.
    pub fn try_begin_connect(&mut self) -> Option<ConnectionAttemptId> {
        if !self.can_connect() {
            return None;
        }
        self.next_attempt = self.next_attempt.saturating_add(1);
        let id = ConnectionAttemptId::from_raw(self.next_attempt);
        self.active_attempt = id;
        self.state = ConnectionState::Connecting;
        self.counters.reconnect_attempts = self.counters.reconnect_attempts.saturating_add(1);
        self.clear_session_local();
        Some(id)
    }

    /// Retire the active attempt immediately. Does not wait for the runtime.
    pub fn invalidate_attempt(&mut self) {
        let attempt = self.active_attempt.get();
        let cid = self.connection_id.map(ConnectionId::get).unwrap_or(0);
        self.active_attempt = ConnectionAttemptId::NONE;
        self.state = ConnectionState::Disconnected;
        self.set_failure(
            NetworkFailureKind::ClientRequestedDisconnect,
            FailureOrigin::Local,
        );
        self.history.push(
            DiagKind::Disconnected,
            attempt,
            cid,
            self.state,
            self.last_failure,
        );
        self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
        self.clear_session_local();
    }

    /// Connect command never reached the runtime.
    pub fn fail_unsent_connect(&mut self) {
        let attempt = self.active_attempt.get();
        self.active_attempt = ConnectionAttemptId::NONE;
        self.state = ConnectionState::Disconnected;
        self.set_failure(NetworkFailureKind::ConnectFailed, FailureOrigin::Local);
        self.history.push(
            DiagKind::Disconnected,
            attempt,
            0,
            self.state,
            self.last_failure,
        );
        self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
        self.clear_session_local();
    }

    pub fn note_stale(&mut self, record_history: bool, attempt_id: u64) {
        self.counters.stale_events_ignored = self.counters.stale_events_ignored.saturating_add(1);
        if record_history {
            self.history.push(
                DiagKind::StaleIgnored,
                attempt_id,
                self.connection_id.map(ConnectionId::get).unwrap_or(0),
                self.state,
                None,
            );
        }
    }

    pub fn set_dropped_telemetry(&mut self, dropped: u64) {
        self.counters.dropped_telemetry = dropped;
    }

    pub fn clear_history(&mut self) {
        self.history.clear();
    }

    fn set_failure(&mut self, kind: NetworkFailureKind, origin: FailureOrigin) {
        self.last_failure = Some(kind);
        self.last_failure_origin = Some(origin);
    }

    pub fn clear_session_local(&mut self) {
        self.connection_id = None;
        self.protocol_version = None;
        self.server_tick_rate = None;
        self.rtt = None;
        self.rtt_stats.reset();
        self.connected_since = None;
        self.inventory.clear();
        self.inventory_generation = 0;
        self.last_item_result = None;
        self.last_equipment_result = None;
        self.inventory_failure_label = None;
        self.ability_grants.clear();
        self.channel = None;
        self.transferring_to = None;
        self.channel_directory = None;
    }

    pub fn apply_trusted(&mut self, event: NetworkEvent) {
        match event {
            NetworkEvent::FrontendSessionReady {
                attempt_id,
                ready,
                channel,
            } => {
                self.apply_trusted(NetworkEvent::Connected {
                    attempt_id,
                    connection_id: ready.connection_id,
                    protocol_version: purgatory_protocol::PROTOCOL_VERSION,
                    server_tick_rate: 0,
                    channel,
                });
                self.server_tick_rate = None;
            }
            NetworkEvent::CharacterEnterRejected { .. }
            | NetworkEvent::CharacterCreateResult { .. }
            | NetworkEvent::GameplayReady { .. } => {}
            NetworkEvent::Connecting { attempt_id } => {
                self.state = ConnectionState::Connecting;
                self.clear_session_local();
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
                self.history
                    .push(DiagKind::Connecting, attempt_id.get(), 0, self.state, None);
            }
            NetworkEvent::Handshaking { attempt_id } => {
                self.state = ConnectionState::Handshaking;
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
                self.history
                    .push(DiagKind::Handshaking, attempt_id.get(), 0, self.state, None);
            }
            NetworkEvent::Connected {
                attempt_id,
                connection_id,
                protocol_version,
                server_tick_rate,
                channel,
            } => {
                self.state = ConnectionState::Connected;
                self.connection_id = Some(connection_id);
                self.channel = channel;
                self.protocol_version = Some(protocol_version);
                self.server_tick_rate = Some(server_tick_rate);
                self.connected_since = Some(Instant::now());
                self.last_failure = None;
                self.last_failure_origin = None;
                self.messages_tx = self.messages_tx.saturating_add(1);
                self.messages_rx = self.messages_rx.saturating_add(1);
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
                self.history.push(
                    DiagKind::Connected,
                    attempt_id.get(),
                    connection_id.get(),
                    self.state,
                    None,
                );
            }
            NetworkEvent::Rejected {
                attempt_id, reason, ..
            } => {
                let kind = NetworkFailureKind::from_disconnect(&reason);
                self.state = ConnectionState::Rejected;
                self.set_failure(kind, FailureOrigin::Wire);
                self.clear_session_local();
                self.messages_rx = self.messages_rx.saturating_add(1);
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
                self.history.push(
                    DiagKind::Rejected,
                    attempt_id.get(),
                    0,
                    self.state,
                    Some(kind),
                );
            }
            NetworkEvent::Disconnected {
                attempt_id, kind, ..
            } => {
                self.state = ConnectionState::Disconnected;
                self.set_failure(kind, kind.origin());
                self.clear_session_local();
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
                self.history.push(
                    DiagKind::Disconnected,
                    attempt_id.get(),
                    0,
                    self.state,
                    Some(kind),
                );
            }
            NetworkEvent::RttUpdated { rtt, .. } => {
                self.rtt = Some(rtt);
                self.rtt_stats.observe(rtt);
                self.messages_tx = self.messages_tx.saturating_add(1);
                self.messages_rx = self.messages_rx.saturating_add(1);
                self.counters.telemetry_events = self.counters.telemetry_events.saturating_add(1);
            }
            NetworkEvent::Interact { .. } => {}
            NetworkEvent::DialogueLine { .. } | NetworkEvent::DialogueChoiceAccepted { .. } => {}
            NetworkEvent::Equipment { event, .. } => {
                if self.state == ConnectionState::Connected {
                    self.last_equipment_result = Some(event);
                    match event {
                        purgatory_protocol::ServerEquipment::Rejected { reason, .. } => {
                            self.inventory_failure_label =
                                Some(format!("Equipment rejected: {reason}"));
                        }
                        purgatory_protocol::ServerEquipment::Accepted { .. } => {
                            if self
                                .inventory_failure_label
                                .as_deref()
                                .is_some_and(|label| label.starts_with("Equipment rejected:"))
                            {
                                self.inventory_failure_label = None;
                            }
                        }
                    }
                    self.messages_rx = self.messages_rx.saturating_add(1);
                }
            }
            NetworkEvent::Item { event, .. } => {
                if self.state == ConnectionState::Connected {
                    self.last_item_result = Some(event);
                    match event {
                        purgatory_protocol::ServerItem::PickupRejected { reason, .. } => {
                            self.inventory_failure_label =
                                Some(format!("Pickup rejected: {reason:?}"));
                        }
                        purgatory_protocol::ServerItem::DropRejected { reason, .. } => {
                            self.inventory_failure_label =
                                Some(format!("Drop rejected: {reason:?}"));
                        }
                        purgatory_protocol::ServerItem::PickupAccepted { .. } => {
                            if self
                                .inventory_failure_label
                                .as_deref()
                                .is_some_and(|label| label.starts_with("Pickup rejected:"))
                            {
                                self.inventory_failure_label = None;
                            }
                        }
                        purgatory_protocol::ServerItem::DropAccepted { .. } => {
                            if self
                                .inventory_failure_label
                                .as_deref()
                                .is_some_and(|label| label.starts_with("Drop rejected:"))
                            {
                                self.inventory_failure_label = None;
                            }
                        }
                    }
                    self.messages_rx = self.messages_rx.saturating_add(1);
                }
            }
            NetworkEvent::Inventory { event, .. } => {
                if self.state != ConnectionState::Connected {
                    return;
                }
                self.inventory = event.entries;
                self.inventory_generation = self.inventory_generation.saturating_add(1);
                self.messages_rx = self.messages_rx.saturating_add(1);
            }
            NetworkEvent::PresentationOneShot { .. } => {}
            NetworkEvent::Ability { .. } => {}
            NetworkEvent::AbilityGrants { event, .. } => {
                self.ability_grants = event.abilities;
                self.messages_rx = self.messages_rx.saturating_add(1);
            }
            NetworkEvent::ChannelTransferStarted { channel, .. } => {
                // The old channel's owner state is gone; the target sends
                // its own baselines after entry.
                self.transferring_to = Some(channel);
                self.inventory.clear();
                self.ability_grants.clear();
                self.rtt = None;
                self.rtt_stats.reset();
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
            }
            NetworkEvent::ChannelChanged {
                channel,
                connection_id,
                ..
            } => {
                self.transferring_to = None;
                self.channel = Some(channel);
                self.connection_id = Some(connection_id);
                self.connected_since = Some(Instant::now());
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
            }
            NetworkEvent::ChannelChangeRejected { .. } => {
                self.messages_rx = self.messages_rx.saturating_add(1);
            }
            NetworkEvent::ChannelDirectory { directory, .. } => {
                self.messages_rx = self.messages_rx.saturating_add(1);
                self.channel_directory = Some(directory.clone());
                // Establish membership after admission without opening Settings.
                // Never overwrite a newer successful transfer with a stale list.
                if self.transferring_to.is_none() && directory.current_channel != 0 {
                    self.channel = Some(directory.current_channel);
                }
            }
            NetworkEvent::AccountDirectory { directory, .. } => {
                // Directory discovery finished; release the connect attempt so
                // the selected channel can open a real gameplay session next.
                self.channel_directory = Some(directory.clone());
                self.state = ConnectionState::Disconnected;
                self.active_attempt = ConnectionAttemptId::NONE;
                self.counters.lifecycle_events = self.counters.lifecycle_events.saturating_add(1);
            }
        }
    }

    #[must_use]
    pub fn frontend_status(&self) -> &'static str {
        match self.state {
            ConnectionState::Connecting => "Connecting...",
            ConnectionState::Handshaking => "Handshaking...",
            ConnectionState::Connected => "Connected",
            ConnectionState::Rejected | ConnectionState::Disconnected => self
                .last_failure
                .map(NetworkFailureKind::frontend_status)
                .unwrap_or("Disconnected"),
        }
    }

    #[must_use]
    pub fn snapshot(&self, client_screen: &'static str) -> NetworkSnapshot {
        NetworkSnapshot {
            client_screen,
            state: self.state,
            server_host: DEFAULT_DEV_HOST,
            server_port: self.server.port(),
            protocol_version: self.protocol_version,
            connection_id: self.connection_id,
            attempt_id: self.active_attempt.get(),
            rtt: self.rtt_stats.latest,
            rtt_min: self.rtt_stats.min,
            rtt_max: self.rtt_stats.max,
            rtt_ewma: self.rtt_stats.ewma,
            connected_for: self.connected_since.map(|t| t.elapsed()),
            last_failure: self.last_failure,
            last_failure_retryable: self.last_failure.is_some_and(NetworkFailureKind::retryable),
            last_status: self
                .last_failure
                .map(NetworkFailureKind::debug_label)
                .unwrap_or("—"),
            transport: "QUIC",
            messages_tx: self.messages_tx,
            messages_rx: self.messages_rx,
            lifecycle_events: self.counters.lifecycle_events,
            telemetry_events: self.counters.telemetry_events,
            events_dropped: self.counters.dropped_telemetry,
            stale_events_ignored: self.counters.stale_events_ignored,
            reconnect_attempts: self.counters.reconnect_attempts,
            can_connect: self.can_connect(),
            history: self.history.snapshot_newest_first(),
            history_len: if self.history.is_empty() {
                0
            } else {
                self.history.len().min(NetworkHistory::cap()) as u8
            },
        }
    }
}

/// Copy-friendly debug overlay fields.
#[derive(Clone, Copy, Debug)]
pub struct NetworkSnapshot {
    pub client_screen: &'static str,
    pub state: ConnectionState,
    pub server_host: &'static str,
    pub server_port: u16,
    pub protocol_version: Option<u32>,
    pub connection_id: Option<ConnectionId>,
    pub attempt_id: u64,
    pub rtt: Option<Duration>,
    pub rtt_min: Option<Duration>,
    pub rtt_max: Option<Duration>,
    pub rtt_ewma: Option<Duration>,
    pub connected_for: Option<Duration>,
    pub last_failure: Option<NetworkFailureKind>,
    pub last_failure_retryable: bool,
    pub last_status: &'static str,
    pub transport: &'static str,
    pub messages_tx: u64,
    pub messages_rx: u64,
    pub lifecycle_events: u64,
    pub telemetry_events: u64,
    pub events_dropped: u64,
    pub stale_events_ignored: u64,
    pub reconnect_attempts: u64,
    pub can_connect: bool,
    pub history: [Option<NetworkDiagEvent>; NETWORK_HISTORY_CAP],
    pub history_len: u8,
}

impl Default for NetworkSnapshot {
    fn default() -> Self {
        Self {
            client_screen: "Connection",
            state: ConnectionState::Disconnected,
            server_host: DEFAULT_DEV_HOST,
            server_port: DEFAULT_DEV_PORT,
            protocol_version: None,
            connection_id: None,
            attempt_id: 0,
            rtt: None,
            rtt_min: None,
            rtt_max: None,
            rtt_ewma: None,
            connected_for: None,
            last_failure: None,
            last_failure_retryable: false,
            last_status: "—",
            transport: "QUIC",
            messages_tx: 0,
            messages_rx: 0,
            lifecycle_events: 0,
            telemetry_events: 0,
            events_dropped: 0,
            stale_events_ignored: 0,
            reconnect_attempts: 0,
            can_connect: true,
            history: [None; NETWORK_HISTORY_CAP],
            history_len: 0,
        }
    }
}

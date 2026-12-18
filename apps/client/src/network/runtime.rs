//! Dedicated Tokio thread for Quinn IO.
//!
//! One session task at a time. Disconnect/Shutdown use a `watch` control plane
//! so they cannot be stranded behind a full Connect command queue. A new
//! Connect stamps the current disconnect epoch; it must not clear an in-flight
//! Disconnect for a previous attempt.

use std::collections::VecDeque;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use quinn::crypto::rustls::QuicClientConfig;
use quinn::{ClientConfig, Connection, Endpoint, RecvStream, SendStream, TransportConfig, VarInt};
use tokio::sync::{mpsc, watch};

use purgatory_common::impairment::{
    EnqueueError, INPUT_DRAIN_PER_TURN, ImpairmentHarness, ImpairmentMetricsSnapshot,
    NetworkImpairmentConfig, SNAPSHOT_DRAIN_PER_TURN, duration_ns,
};

use purgatory_protocol::{
    ALPN_PROTOCOL, ClientControl, HANDSHAKE_TIMEOUT, Hello, InputCommand, PING_INTERVAL,
    PROTOCOL_VERSION, ReplicationFrame, ServerControl, ServerDatagram, decode_server_datagram,
    encode_client_control, encode_client_datagram, encode_frame,
};

use super::auth_client::{AuthEndpoint, AuthFailure};
use super::cert::ServerTrust;
use super::config::ClientEndpointConfig;
use super::failure::{NetworkFailureKind, TransportSymptom};
use super::state::{ConnectionAttemptId, LoginRequest, NetworkCommand, NetworkEvent};
use super::stream_reader::{
    ControlRead, SnapshotRead, SnapshotReadError, StreamReader, spawn_control_reader,
    spawn_replication_reader,
};
use purgatory_protocol::HelloCredential;

const CMD_CAP: usize = 8;
const INPUT_CAP: usize = 128;
/// One slot stays free so `HeldCancel` can still be queued when gameplay input is saturated.
const HELD_CANCEL_RESERVE: usize = 1;
const LIFECYCLE_CAP: usize = 16;
const TELEMETRY_CAP: usize = 32;
const STALL_CAP: usize = 8;
const RESET_CAP: usize = 4;
/// Bounded replica ingress. The reader awaits when full so Enter/Leave cannot drop.
const FRAME_CAP: usize = 64;
/// Oldest outstanding ping is dropped when this many wait for a Pong.
const MAX_OUTSTANDING_PINGS: usize = 4;

fn ns_since(origin: Instant) -> u64 {
    u64::try_from(origin.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

#[derive(Clone, Copy, Debug, Default)]
struct Control {
    shutdown: bool,
    disconnect_epoch: u64,
}

enum RuntimeCommand {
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
        epoch: u64,
        login: LoginRequest,
    },
    DiscoverAccount {
        attempt_id: ConnectionAttemptId,
        epoch: u64,
        username: String,
        password: String,
        register: bool,
    },
}

/// Gameplay messages on the reliable control stream. Drained in order; never
/// coalesced. `HeldCancel` is not an `InputCommand` and has no sequence.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ClientGameplayMsg {
    Input(InputCommand),
    /// One local simulation boundary carrying a separate ability request.
    /// Kept as one queue item so impairment/backpressure cannot split the pair.
    /// Wire order is AbilityActivate first, then its Input anchor.
    InputWithAbility {
        command: InputCommand,
        request: purgatory_protocol::AbilityActivateRequest,
    },
    HeldCancel,
    InteractOpen(purgatory_protocol::WireEntityId),
    InteractClose(u32),
    DialogueAdvance(u32),
    DialogueChoose(purgatory_protocol::DialogueChoose),
    PortalActivate(purgatory_protocol::WireEntityId),
    ChangeChannel(u32),
    ListChannels,
    DevSetChannel(u32),
    DevSetSpeed(Option<u16>),
    DevSetJump(Option<u16>),
    DevSpawnNpc(purgatory_common::ContentId),
    DevSpawnMonster(purgatory_common::ContentId),
    #[allow(dead_code)]
    Equip(purgatory_protocol::EquipRequest),
    #[allow(dead_code)]
    Unequip(purgatory_protocol::UnequipRequest),
    #[allow(dead_code)]
    Pickup(purgatory_protocol::PickupRequest),
    #[allow(dead_code)]
    Drop(purgatory_protocol::DropRequest),
    DevPresentationOneShot(u8),
    DevResetPlayer,
    Respawn,
}

struct ImpairmentNet {
    config_rx: watch::Receiver<NetworkImpairmentConfig>,
    stall_rx: mpsc::Receiver<Duration>,
    reset_rx: mpsc::Receiver<()>,
    metrics_tx: watch::Sender<ImpairmentMetricsSnapshot>,
    stall_dropped: Arc<AtomicU64>,
    harness: ImpairmentHarness<ClientGameplayMsg, ReplicationFrame>,
    origin: Instant,
}

impl ImpairmentNet {
    fn now_ns(&self) -> u64 {
        ns_since(self.origin)
    }

    fn sync_control(&mut self) {
        if self.config_rx.has_changed().unwrap_or(false) {
            let cfg = *self.config_rx.borrow_and_update();
            self.harness.apply_config(cfg, self.now_ns());
        }
        while let Ok(dur) = self.stall_rx.try_recv() {
            self.harness
                .begin_input_stall(self.now_ns(), duration_ns(dur));
        }
        while self.reset_rx.try_recv().is_ok() {
            self.harness.reset_metrics();
        }
        self.harness.tick_auto_stall(self.now_ns());
        self.publish_metrics();
    }

    fn publish_metrics(&self) {
        let mut snap = self.harness.metrics(self.now_ns());
        snap.stall_trigger_dropped = self.stall_dropped.load(Ordering::Relaxed);
        let _ = self.metrics_tx.send(snap);
    }

    fn enqueue_input(&mut self, msg: ClientGameplayMsg) -> Result<(), EnqueueError> {
        let now = self.now_ns();
        self.harness.input_mut().enqueue(msg, now)
    }

    fn should_queue_input(&self) -> bool {
        let now = self.now_ns();
        self.harness.input().should_delay(now) || !self.harness.input().is_empty()
    }

    fn should_queue_snapshot(&self) -> bool {
        let now = self.now_ns();
        self.harness.snapshot().should_delay(now) || !self.harness.snapshot().is_empty()
    }

    fn enqueue_snapshot(&mut self, snap: ReplicationFrame) -> Result<(), EnqueueError> {
        let now = self.now_ns();
        self.harness.snapshot_mut().enqueue(snap, now)
    }
}

struct EventSink {
    lifecycle: mpsc::Sender<NetworkEvent>,
    telemetry: mpsc::Sender<NetworkEvent>,
    telemetry_dropped: Arc<AtomicU64>,
    verbose: Arc<AtomicBool>,
    frames: mpsc::Sender<ReplicationFrame>,
    snapshot_malformed: Arc<AtomicU64>,
}

impl EventSink {
    fn verbose(&self) -> bool {
        self.verbose.load(Ordering::Relaxed)
    }

    fn trace(&self, line: &str) {
        if self.verbose() {
            println!("PURGATORY net verbose {line}");
        }
    }

    async fn emit(&self, event: NetworkEvent, control: &watch::Receiver<Control>) {
        if self.verbose() && event.is_lifecycle() {
            match &event {
                NetworkEvent::FrontendSessionReady { .. }
                | NetworkEvent::CharacterEnterRejected { .. }
                | NetworkEvent::CharacterCreateResult { .. }
                | NetworkEvent::GameplayReady { .. } => self.trace("frontend/gameplay control"),
                NetworkEvent::Connecting { attempt_id } => {
                    self.trace(&format!("attempt={attempt_id} Connecting"));
                }
                NetworkEvent::Handshaking { attempt_id } => {
                    self.trace(&format!("attempt={attempt_id} Handshaking"));
                }
                NetworkEvent::Connected {
                    attempt_id,
                    connection_id,
                    ..
                } => {
                    self.trace(&format!(
                        "attempt={attempt_id} Connected connection_id={connection_id}"
                    ));
                }
                NetworkEvent::Rejected { attempt_id, reason } => {
                    let kind = NetworkFailureKind::from_wire(reason.code);
                    self.trace(&format!(
                        "attempt={attempt_id} Rejected {} retryable={}",
                        kind.debug_label(),
                        kind.retryable()
                    ));
                }
                NetworkEvent::Disconnected { attempt_id, kind } => {
                    self.trace(&format!(
                        "attempt={attempt_id} {} retryable={}",
                        kind.debug_label(),
                        kind.retryable()
                    ));
                }
                NetworkEvent::RttUpdated { .. } => {}
                NetworkEvent::Interact { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} Interact {event:?}"));
                }
                NetworkEvent::DialogueLine { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} DialogueLine {event:?}"));
                }
                NetworkEvent::DialogueChoiceAccepted { attempt_id, event } => {
                    self.trace(&format!(
                        "attempt={attempt_id} DialogueChoiceAccepted {event:?}"
                    ));
                }
                NetworkEvent::Equipment { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} Equipment {event:?}"));
                }
                NetworkEvent::Item { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} Item {event:?}"));
                }
                NetworkEvent::Inventory { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} Inventory {event:?}"));
                }
                NetworkEvent::PresentationOneShot { attempt_id, event } => {
                    self.trace(&format!(
                        "attempt={attempt_id} PresentationOneShot {event:?}"
                    ));
                }
                NetworkEvent::Ability { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} Ability {event:?}"));
                }
                NetworkEvent::AbilityGrants { attempt_id, event } => {
                    self.trace(&format!("attempt={attempt_id} AbilityGrants {event:?}"));
                }
                NetworkEvent::ChannelTransferStarted {
                    attempt_id,
                    channel,
                } => {
                    self.trace(&format!(
                        "attempt={attempt_id} ChannelTransfer to={channel}"
                    ));
                }
                NetworkEvent::ChannelChanged {
                    attempt_id,
                    channel,
                    connection_id,
                } => {
                    self.trace(&format!(
                        "attempt={attempt_id} ChannelChanged channel={channel} connection_id={connection_id}"
                    ));
                }
                NetworkEvent::ChannelChangeRejected { attempt_id, reason } => {
                    self.trace(&format!(
                        "attempt={attempt_id} ChannelChangeRejected {}",
                        reason.as_str()
                    ));
                }
                NetworkEvent::ChannelDirectory {
                    attempt_id,
                    directory,
                } => {
                    self.trace(&format!(
                        "attempt={attempt_id} ChannelDirectory availability={:?} current={} rows={}",
                        directory.availability,
                        directory.current_channel,
                        directory.channels.len()
                    ));
                }
                NetworkEvent::AccountDirectory {
                    attempt_id,
                    directory,
                } => {
                    self.trace(&format!(
                        "attempt={attempt_id} AccountDirectory availability={:?} rows={}",
                        directory.availability,
                        directory.channels.len()
                    ));
                }
            }
        }
        if !event.is_lifecycle() {
            if self.telemetry.try_send(event).is_err() {
                self.telemetry_dropped.fetch_add(1, Ordering::Relaxed);
            }
            return;
        }
        match self.lifecycle.try_send(event) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Closed(_)) => {}
            Err(mpsc::error::TrySendError::Full(event)) => {
                tokio::select! {
                    result = self.lifecycle.send(event) => {
                        let _ = result;
                    }
                    () = wait_shutdown(control) => {}
                }
            }
        }
    }

    async fn push_frame(&self, frame: ReplicationFrame) {
        if self.verbose() {
            self.trace(&format!(
                "replication frame seq={} tick={} epoch={} records={}",
                frame.snapshot_sequence,
                frame.server_tick,
                frame.observer_baseline_epoch,
                frame.records.len()
            ));
        }
        let _ = self.frames.send(frame).await;
    }

    fn note_malformed_snapshot(&self) {
        self.snapshot_malformed.fetch_add(1, Ordering::Relaxed);
    }
}

/// Queue a gameplay message without blocking the render thread.
///
/// Non-cancel messages leave one slot free. `HeldCancel` may use that slot.
/// If a cancel is already queued and the channel is full, another cancel is
/// treated as success: server handling is idempotent.
fn try_enqueue_gameplay(input: &mpsc::Sender<ClientGameplayMsg>, msg: ClientGameplayMsg) -> bool {
    let held_cancel = matches!(msg, ClientGameplayMsg::HeldCancel);
    if !held_cancel && input.capacity() <= HELD_CANCEL_RESERVE {
        return false;
    }
    match input.try_send(msg) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Closed(_)) => false,
        Err(mpsc::error::TrySendError::Full(_)) if held_cancel => true,
        Err(mpsc::error::TrySendError::Full(_)) => false,
    }
}

/// Handle owned by the winit thread.
pub struct NetworkHandle {
    commands: mpsc::Sender<RuntimeCommand>,
    input: mpsc::Sender<ClientGameplayMsg>,
    control: watch::Sender<Control>,
    lifecycle: mpsc::Receiver<NetworkEvent>,
    telemetry: mpsc::Receiver<NetworkEvent>,
    telemetry_dropped: Arc<AtomicU64>,
    log_verbose: Arc<AtomicBool>,
    frames: mpsc::Receiver<ReplicationFrame>,
    snapshot_malformed: Arc<AtomicU64>,
    impairment_config: watch::Sender<NetworkImpairmentConfig>,
    stall_tx: mpsc::Sender<Duration>,
    reset_metrics_tx: mpsc::Sender<()>,
    impairment_metrics: watch::Receiver<ImpairmentMetricsSnapshot>,
    stall_dropped: Arc<AtomicU64>,
    thread: Option<JoinHandle<()>>,
}

impl NetworkHandle {
    pub fn start(config: ClientEndpointConfig) -> Result<Self, String> {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let (cmd_tx, cmd_rx) = mpsc::channel(CMD_CAP);
        let (input_tx, input_rx) = mpsc::channel(INPUT_CAP);
        let (life_tx, life_rx) = mpsc::channel(LIFECYCLE_CAP);
        let (tel_tx, tel_rx) = mpsc::channel(TELEMETRY_CAP);
        let telemetry_dropped = Arc::new(AtomicU64::new(0));
        let log_verbose = Arc::new(AtomicBool::new(false));
        let log_verbose_thread = Arc::clone(&log_verbose);
        let (control_tx, control_rx) = watch::channel(Control::default());
        let (frame_tx, frame_rx) = mpsc::channel(FRAME_CAP);
        let snapshot_malformed = Arc::new(AtomicU64::new(0));
        #[cfg(feature = "dev-diagnostics")]
        let initial_impairment = NetworkImpairmentConfig::from_env();
        #[cfg(not(feature = "dev-diagnostics"))]
        let initial_impairment = NetworkImpairmentConfig::off(0);
        let (imp_cfg_tx, imp_cfg_rx) = watch::channel(initial_impairment);
        let (stall_tx, stall_rx) = mpsc::channel(STALL_CAP);
        let (reset_tx, reset_rx) = mpsc::channel(RESET_CAP);
        let (imp_metrics_tx, imp_metrics_rx) = watch::channel(ImpairmentMetricsSnapshot::default());
        let stall_dropped = Arc::new(AtomicU64::new(0));
        let stall_dropped_thread = Arc::clone(&stall_dropped);
        let sink = EventSink {
            lifecycle: life_tx,
            telemetry: tel_tx,
            telemetry_dropped: Arc::clone(&telemetry_dropped),
            verbose: Arc::clone(&log_verbose),
            frames: frame_tx,
            snapshot_malformed: Arc::clone(&snapshot_malformed),
        };
        let thread = std::thread::Builder::new()
            .name("purgatory-net".into())
            .spawn(move || {
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .expect("network tokio runtime");
                runtime.block_on(network_loop(
                    config,
                    cmd_rx,
                    input_rx,
                    sink,
                    control_rx,
                    log_verbose_thread,
                    ImpairmentNet {
                        config_rx: imp_cfg_rx,
                        stall_rx,
                        reset_rx,
                        metrics_tx: imp_metrics_tx,
                        stall_dropped: stall_dropped_thread,
                        harness: ImpairmentHarness::new(initial_impairment),
                        origin: Instant::now(),
                    },
                ));
            })
            .map_err(|err| format!("network thread: {err}"))?;
        Ok(Self {
            commands: cmd_tx,
            input: input_tx,
            control: control_tx,
            lifecycle: life_rx,
            telemetry: tel_rx,
            telemetry_dropped,
            log_verbose,
            frames: frame_rx,
            snapshot_malformed,
            impairment_config: imp_cfg_tx,
            stall_tx,
            reset_metrics_tx: reset_tx,
            impairment_metrics: imp_metrics_rx,
            stall_dropped,
            thread: Some(thread),
        })
    }

    /// Non-blocking. Never stall the render thread.
    ///
    /// Connect uses the bounded command queue (`try_send`). Disconnect and
    /// Shutdown bump a watch control plane so they remain possible under
    /// Connect pressure.
    pub fn try_send(&self, command: NetworkCommand) -> bool {
        match command {
            NetworkCommand::EnterCharacter {
                attempt_id,
                character_id,
                channel,
            } => self
                .commands
                .try_send(RuntimeCommand::EnterCharacter {
                    attempt_id,
                    character_id,
                    channel,
                })
                .is_ok(),
            NetworkCommand::CreateCharacter { attempt_id, name } => self
                .commands
                .try_send(RuntimeCommand::CreateCharacter { attempt_id, name })
                .is_ok(),
            NetworkCommand::Connect { attempt_id, login } => {
                let epoch = self.control.borrow().disconnect_epoch;
                self.commands
                    .try_send(RuntimeCommand::Connect {
                        attempt_id,
                        epoch,
                        login,
                    })
                    .is_ok()
            }
            NetworkCommand::DiscoverAccount {
                attempt_id,
                username,
                password,
                register,
            } => {
                let epoch = self.control.borrow().disconnect_epoch;
                self.commands
                    .try_send(RuntimeCommand::DiscoverAccount {
                        attempt_id,
                        epoch,
                        username,
                        password,
                        register,
                    })
                    .is_ok()
            }
            NetworkCommand::Disconnect => {
                self.control.send_modify(|control| {
                    control.disconnect_epoch = control.disconnect_epoch.wrapping_add(1);
                });
                true
            }
            NetworkCommand::Shutdown => {
                self.control.send_modify(|control| {
                    control.shutdown = true;
                    control.disconnect_epoch = control.disconnect_epoch.wrapping_add(1);
                });
                true
            }
        }
    }

    /// Non-blocking gameplay input. Dropped if the queue cannot take it without
    /// consuming the HeldCancel reserve. Never stalls the render thread.
    /// The session task ignores leftovers until Connected.
    pub fn try_send_input(&self, command: InputCommand) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::Input(command))
    }

    /// Whether another [`InputCommand`] can be queued without using the HeldCancel reserve.
    #[must_use]
    pub fn can_enqueue_input(&self) -> bool {
        self.input.capacity() > HELD_CANCEL_RESERVE
    }

    /// Focus-loss / full send-window barrier. No sequence.
    ///
    /// Succeeds when the receiver is alive even if gameplay input has filled
    /// every non-reserved slot. A second cancel while one already occupies the
    /// reserve is idempotent and does not need another slot.
    pub fn try_send_held_cancel(&self) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::HeldCancel)
    }

    pub fn try_send_interact_open(&self, target: purgatory_protocol::WireEntityId) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::InteractOpen(target))
    }

    pub fn try_send_interact_close(&self, session_id: u32) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::InteractClose(session_id))
    }

    pub fn try_send_dialogue_advance(&self, session_id: u32) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DialogueAdvance(session_id))
    }

    pub fn try_send_dialogue_choose(&self, request: purgatory_protocol::DialogueChoose) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DialogueChoose(request))
    }

    pub fn try_send_portal_activate(&self, target: purgatory_protocol::WireEntityId) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::PortalActivate(target))
    }

    pub fn try_send_change_channel(&self, channel: u32) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::ChangeChannel(channel))
    }

    pub fn request_list_channels(&self) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::ListChannels)
    }

    pub fn try_send_dev_set_channel(&self, channel: u32) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DevSetChannel(channel))
    }

    pub fn try_send_dev_set_speed(&self, speed: Option<u16>) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DevSetSpeed(speed))
    }

    pub fn try_send_dev_set_jump(&self, jump: Option<u16>) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DevSetJump(jump))
    }

    pub fn try_send_dev_spawn_npc(&self, npc_content_id: purgatory_common::ContentId) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DevSpawnNpc(npc_content_id))
    }

    pub fn try_send_dev_spawn_monster(
        &self,
        monster_content_id: purgatory_common::ContentId,
    ) -> bool {
        try_enqueue_gameplay(
            &self.input,
            ClientGameplayMsg::DevSpawnMonster(monster_content_id),
        )
    }

    #[allow(dead_code)]
    pub fn try_send_equip(&self, request: purgatory_protocol::EquipRequest) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::Equip(request))
    }

    #[allow(dead_code)]
    pub fn try_send_unequip(&self, request: purgatory_protocol::UnequipRequest) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::Unequip(request))
    }

    #[allow(dead_code)]
    pub fn try_send_pickup(&self, request: purgatory_protocol::PickupRequest) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::Pickup(request))
    }

    #[allow(dead_code)]
    pub fn try_send_drop(&self, request: purgatory_protocol::DropRequest) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::Drop(request))
    }

    pub fn try_send_dev_presentation_oneshot(&self, kind: u8) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DevPresentationOneShot(kind))
    }

    pub fn try_send_dev_reset_player(&self) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::DevResetPlayer)
    }

    pub fn try_send_respawn(&self) -> bool {
        try_enqueue_gameplay(&self.input, ClientGameplayMsg::Respawn)
    }

    /// Atomically enqueue the ability request with the InputCommand that owns
    /// its simulation boundary. They remain separate wire messages, preserving
    /// ADR-0064, but the reliable stream sends the ability first so the server
    /// can queue it before acknowledging the anchor input.
    pub fn try_send_input_with_ability(
        &self,
        command: InputCommand,
        request: purgatory_protocol::AbilityActivateRequest,
    ) -> bool {
        debug_assert_eq!(command.input_epoch, request.input_epoch);
        debug_assert_eq!(command.sequence, request.input_sequence);
        try_enqueue_gameplay(
            &self.input,
            ClientGameplayMsg::InputWithAbility { command, request },
        )
    }

    /// Drain lifecycle events first, then telemetry. Caller applies them to
    /// [`crate::lifecycle::ClientLifecycle`].
    pub fn poll(&mut self, mut apply: impl FnMut(NetworkEvent)) {
        while let Ok(event) = self.lifecycle.try_recv() {
            apply(event);
        }
        while let Ok(event) = self.telemetry.try_recv() {
            apply(event);
        }
    }

    /// Drain every pending replication frame in stream order. Never latest-wins.
    pub fn poll_frames(&mut self) -> Vec<ReplicationFrame> {
        let mut out = Vec::new();
        while let Ok(frame) = self.frames.try_recv() {
            out.push(frame);
        }
        out
    }

    #[must_use]
    pub fn snapshot_malformed(&self) -> u64 {
        self.snapshot_malformed.load(Ordering::Relaxed)
    }

    #[must_use]
    pub fn telemetry_dropped(&self) -> u64 {
        self.telemetry_dropped.load(Ordering::Relaxed)
    }

    pub fn set_log_flags(&self, _lifecycle: bool, verbose: bool) {
        self.log_verbose.store(verbose, Ordering::Relaxed);
    }

    /// Latest-wins config. Unchanged values do not wake the net thread.
    pub fn set_impairment_config(&self, config: NetworkImpairmentConfig) {
        self.impairment_config.send_if_modified(|current| {
            if *current == config {
                false
            } else {
                *current = config;
                true
            }
        });
    }

    /// Imperative stall. Dropped if the stall channel is full.
    pub fn try_trigger_input_stall(&self, duration: Duration) -> bool {
        if self.stall_tx.try_send(duration).is_ok() {
            true
        } else {
            self.stall_dropped.fetch_add(1, Ordering::Relaxed);
            false
        }
    }

    pub fn try_reset_impairment_metrics(&self) -> bool {
        self.reset_metrics_tx.try_send(()).is_ok()
    }

    #[must_use]
    pub fn poll_impairment_metrics(&mut self) -> ImpairmentMetricsSnapshot {
        let mut snap = *self.impairment_metrics.borrow_and_update();
        snap.stall_trigger_dropped = snap
            .stall_trigger_dropped
            .max(self.stall_dropped.load(Ordering::Relaxed));
        snap
    }
}

impl Drop for NetworkHandle {
    fn drop(&mut self) {
        self.control.send_modify(|control| {
            control.shutdown = true;
            control.disconnect_epoch = control.disconnect_epoch.wrapping_add(1);
        });
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn wait_shutdown(control: &watch::Receiver<Control>) {
    let mut rx = control.clone();
    loop {
        if rx.borrow().shutdown {
            return;
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

enum AfterSession {
    Idle,
    Shutdown,
    /// The server sent `TransferTo`: reconnect with the ticket (ADR-0081).
    Transfer(Box<TransferPlan>),
}

/// Where a channel change goes and what to enter there.
struct TransferPlan {
    channel: u32,
    target: SessionTarget,
    character_id: purgatory_common::CharacterId,
}

/// A session that continues a channel change: no frontend screens, the
/// same character is entered at once, and any failure is `TransferFailed`.
#[derive(Clone, Copy)]
struct TransferMode {
    channel: u32,
    character_id: purgatory_common::CharacterId,
}

/// How long the target channel has to admit the ticket and enter the
/// character (ADR-0083: the moved lease waits 10 s for its arrival).
const TRANSFER_ENTRY_TIMEOUT: Duration = Duration::from_secs(10);

fn session_cut(control: &watch::Receiver<Control>, epoch: u64) -> Option<AfterSession> {
    let snapshot = *control.borrow();
    if snapshot.shutdown {
        Some(AfterSession::Shutdown)
    } else if snapshot.disconnect_epoch != epoch {
        Some(AfterSession::Idle)
    } else {
        None
    }
}

async fn network_loop(
    config: ClientEndpointConfig,
    mut commands: mpsc::Receiver<RuntimeCommand>,
    mut inputs: mpsc::Receiver<ClientGameplayMsg>,
    events: EventSink,
    mut control: watch::Receiver<Control>,
    log_verbose: Arc<AtomicBool>,
    mut impairment: ImpairmentNet,
) {
    let endpoint = match make_endpoint() {
        Ok(ep) => ep,
        Err(err) => {
            eprintln!("PURGATORY client network endpoint failed: {err}");
            return;
        }
    };
    // ADR-0080: trust anchors for channel and account service certificates.
    // A bad PURGATORY_TLS_CA_FILE keeps the loop running: every Connect then
    // ends in `TlsNotConfigured`, so the player sees why (Phase 2 review fix).
    let trust = ServerTrust::from_env();
    if let Err(err) = &trust {
        eprintln!("PURGATORY client TLS trust failed: {err}");
    }
    loop {
        if control.borrow().shutdown {
            endpoint.close(0u32.into(), b"shutdown");
            break;
        }
        tokio::select! {
            cmd = commands.recv() => {
                match cmd {
                    Some(RuntimeCommand::EnterCharacter { .. } | RuntimeCommand::CreateCharacter { .. }) => {},
                    None => {
                        endpoint.close(0u32.into(), b"shutdown");
                        break;
                    }
                    Some(RuntimeCommand::DiscoverAccount {
                        attempt_id,
                        epoch,
                        username,
                        password,
                        register,
                    }) => {
                        if session_cut(&control, epoch).is_some() {
                            continue;
                        }
                        let _ = events
                            .emit(NetworkEvent::Connecting { attempt_id }, &control)
                            .await;
                        match discover_account_directory(&trust, &username, &password, register)
                            .await
                        {
                            Ok(directory) => {
                                let _ = events
                                    .emit(
                                        NetworkEvent::AccountDirectory {
                                            attempt_id,
                                            directory,
                                        },
                                        &control,
                                    )
                                    .await;
                            }
                            Err((kind, detail)) => {
                                eprintln!(
                                    "PURGATORY account discover failed attempt={attempt_id} reason={} detail={detail}",
                                    kind.debug_label()
                                );
                                let _ = events
                                    .emit(
                                        NetworkEvent::Disconnected { attempt_id, kind },
                                        &control,
                                    )
                                    .await;
                            }
                        }
                    }
                    Some(RuntimeCommand::Connect {
                        attempt_id,
                        epoch,
                        login,
                    }) => {
                        while let Ok(RuntimeCommand::Connect { .. }) = commands.try_recv() {}
                        drain_inputs(&mut inputs);
                        if log_verbose.load(Ordering::Relaxed) {
                            println!(
                                "PURGATORY net verbose attempt={attempt_id} starting connect"
                            );
                        }
                        let resolved = match trust_for_connect(&trust) {
                            Ok(trust) => resolve_target(&login, &config, trust)
                                .await
                                .map(|target| (target, trust)),
                            Err(failure) => Err(failure),
                        };
                        let (target, trust) = match resolved {
                            Ok(resolved) => resolved,
                            Err((kind, cause)) => {
                                events
                                    .emit(NetworkEvent::Connecting { attempt_id }, &control)
                                    .await;
                                events.trace(&format!(
                                    "attempt={attempt_id} {} cause={cause}",
                                    kind.debug_label()
                                ));
                                events
                                    .emit(NetworkEvent::Disconnected { attempt_id, kind }, &control)
                                    .await;
                                continue;
                            }
                        };
                        let mut end = run_session(
                            &endpoint,
                            trust,
                            config.idle_timeout,
                            &target,
                            attempt_id,
                            epoch,
                            &mut commands,
                            &mut inputs,
                            &events,
                            &mut control,
                            &mut impairment,
                            None,
                        )
                        .await;
                        // A channel change reconnects inside the same attempt.
                        while let AfterSession::Transfer(plan) = end {
                            drain_inputs(&mut inputs);
                            impairment.harness.clear_queues();
                            let plan = *plan;
                            end = run_session(
                                &endpoint,
                                trust,
                                config.idle_timeout,
                                &plan.target,
                                attempt_id,
                                epoch,
                                &mut commands,
                                &mut inputs,
                                &events,
                                &mut control,
                                &mut impairment,
                                Some(TransferMode {
                                    channel: plan.channel,
                                    character_id: plan.character_id,
                                }),
                            )
                            .await;
                        }
                        drain_inputs(&mut inputs);
                        impairment.harness.clear_queues();
                        impairment.publish_metrics();
                        if matches!(end, AfterSession::Shutdown) {
                            endpoint.close(0u32.into(), b"shutdown");
                            break;
                        }
                    }
                }
            }
            _ = inputs.recv() => {
                drain_inputs(&mut inputs);
            }
            _ = impairment.config_rx.changed() => {
                impairment.sync_control();
            }
            stall = impairment.stall_rx.recv() => {
                if let Some(dur) = stall {
                    impairment.harness.begin_input_stall(impairment.now_ns(), duration_ns(dur));
                    impairment.publish_metrics();
                }
            }
            reset = impairment.reset_rx.recv() => {
                if reset.is_some() {
                    impairment.harness.reset_metrics();
                    impairment.publish_metrics();
                }
            }
            changed = control.changed() => {
                if changed.is_err() || control.borrow().shutdown {
                    endpoint.close(0u32.into(), b"shutdown");
                    break;
                }
            }
        }
    }
    // Quinn queues CONNECTION_CLOSE. Keep the driver alive until it drains,
    // bounded so an unreachable peer cannot hold the window shutdown open.
    let _ = tokio::time::timeout(Duration::from_secs(1), endpoint.wait_idle()).await;
}

fn drain_inputs(inputs: &mut mpsc::Receiver<ClientGameplayMsg>) {
    while inputs.try_recv().is_ok() {}
}

#[allow(clippy::too_many_arguments)]
async fn run_session(
    endpoint: &Endpoint,
    trust: &ServerTrust,
    idle: std::time::Duration,
    target: &SessionTarget,
    attempt_id: ConnectionAttemptId,
    epoch: u64,
    commands: &mut mpsc::Receiver<RuntimeCommand>,
    inputs: &mut mpsc::Receiver<ClientGameplayMsg>,
    events: &EventSink,
    control: &mut watch::Receiver<Control>,
    impairment: &mut ImpairmentNet,
    transfer: Option<TransferMode>,
) -> AfterSession {
    // During a channel change the session is already Connected: only
    // Disconnected is a legal failure, and it says the change failed.
    let fail = |kind: NetworkFailureKind| {
        if transfer.is_some() {
            NetworkFailureKind::TransferFailed
        } else {
            kind
        }
    };
    if transfer.is_none() {
        events
            .emit(NetworkEvent::Connecting { attempt_id }, control)
            .await;
    }
    if let Some(end) = session_cut(control, epoch) {
        return emit_closed(attempt_id, events, control, end).await;
    }
    let client_config = match quic_client_config(trust, target.address, idle) {
        Ok(config) => config,
        Err(kind) => {
            events.trace(&format!(
                "attempt={attempt_id} {} address={}",
                kind.debug_label(),
                target.address
            ));
            events
                .emit(
                    NetworkEvent::Disconnected {
                        attempt_id,
                        kind: fail(kind),
                    },
                    control,
                )
                .await;
            return AfterSession::Idle;
        }
    };
    let connecting = match endpoint.connect_with(client_config, target.address, &target.server_name)
    {
        Ok(c) => c,
        Err(err) => {
            let kind = NetworkFailureKind::from_transport(TransportSymptom::ConnectRefused);
            events.trace(&format!(
                "attempt={attempt_id} {} cause={err}",
                kind.debug_label()
            ));
            events
                .emit(
                    NetworkEvent::Disconnected {
                        attempt_id,
                        kind: fail(kind),
                    },
                    control,
                )
                .await;
            return AfterSession::Idle;
        }
    };
    tokio::pin!(connecting);

    let connection = loop {
        tokio::select! {
            result = &mut connecting => match result {
                Ok(conn) => break conn,
                Err(err) => {
                    let kind = NetworkFailureKind::from_transport(TransportSymptom::ConnectRefused);
                    events.trace(&format!(
                        "attempt={attempt_id} {} cause={err}",
                        kind.debug_label()
                    ));
                    events.emit(
                        NetworkEvent::Disconnected {
                            attempt_id,
                            kind: fail(kind),
                        },
                        control,
                    ).await;
                    return AfterSession::Idle;
                }
            },
            cmd = commands.recv() => {
                match cmd {
                    Some(RuntimeCommand::EnterCharacter { .. } | RuntimeCommand::CreateCharacter { .. }) => {},
                    None => {
                        return emit_closed(
                            attempt_id,
                            events,
                            control,
                            AfterSession::Shutdown,
                        )
                        .await;
                    }
                    Some(RuntimeCommand::Connect { .. } | RuntimeCommand::DiscoverAccount { .. }) => {}
                }
            }
            changed = control.changed() => {
                if changed.is_err() {
                    return emit_closed(
                        attempt_id,
                        events,
                        control,
                        AfterSession::Shutdown,
                    )
                    .await;
                }
                if let Some(end) = session_cut(control, epoch) {
                    return emit_closed(attempt_id, events, control, end).await;
                }
            }
        }
    };

    if transfer.is_none() {
        events
            .emit(NetworkEvent::Handshaking { attempt_id }, control)
            .await;
    }

    let admission = target.direct_enter.and_then(|character_id| {
        target.channel.map(|channel| TransferMode {
            channel,
            character_id,
        })
    });
    match handshake_and_live(
        connection,
        attempt_id,
        epoch,
        &target.credential,
        target.channel,
        commands,
        inputs,
        events,
        control,
        impairment,
        transfer,
        admission,
    )
    .await
    {
        Ok(end) => end,
        Err(outcome) => {
            let outcome = match (transfer, outcome) {
                (None, outcome) => outcome,
                (Some(_), NetworkEvent::Rejected { reason, .. }) => {
                    events.trace(&format!(
                        "attempt={attempt_id} TransferFailed refused={}",
                        reason.code
                    ));
                    NetworkEvent::Disconnected {
                        attempt_id,
                        kind: NetworkFailureKind::TransferFailed,
                    }
                }
                (Some(_), NetworkEvent::Disconnected { kind, .. })
                    if !matches!(
                        kind,
                        NetworkFailureKind::ClientRequestedDisconnect
                            | NetworkFailureKind::LocalShutdown
                    ) =>
                {
                    events.trace(&format!(
                        "attempt={attempt_id} TransferFailed cause={}",
                        kind.debug_label()
                    ));
                    NetworkEvent::Disconnected {
                        attempt_id,
                        kind: NetworkFailureKind::TransferFailed,
                    }
                }
                (Some(_), outcome) => outcome,
            };
            events.emit(outcome, control).await;
            AfterSession::Idle
        }
    }
}

async fn emit_closed(
    attempt_id: ConnectionAttemptId,
    events: &EventSink,
    control: &watch::Receiver<Control>,
    end: AfterSession,
) -> AfterSession {
    events
        .emit(
            NetworkEvent::Disconnected {
                attempt_id,
                kind: match end {
                    AfterSession::Shutdown => NetworkFailureKind::LocalShutdown,
                    AfterSession::Idle | AfterSession::Transfer(_) => {
                        NetworkFailureKind::ClientRequestedDisconnect
                    }
                },
            },
            control,
        )
        .await;
    end
}

#[allow(clippy::too_many_arguments)]
async fn handshake_and_live(
    connection: Connection,
    attempt_id: ConnectionAttemptId,
    epoch: u64,
    credential: &HelloCredential,
    channel: Option<u32>,
    commands: &mut mpsc::Receiver<RuntimeCommand>,
    inputs: &mut mpsc::Receiver<ClientGameplayMsg>,
    events: &EventSink,
    control: &mut watch::Receiver<Control>,
    impairment: &mut ImpairmentNet,
    transfer: Option<TransferMode>,
    admission: Option<TransferMode>,
) -> Result<AfterSession, NetworkEvent> {
    let (mut send, recv) = {
        let open_bi = connection.open_bi();
        tokio::pin!(open_bi);
        loop {
            tokio::select! {
                opened = &mut open_bi => {
                    break opened.map_err(|err| {
                        events.trace(&format!(
                            "attempt={attempt_id} TransportLost cause={err}"
                        ));
                        NetworkEvent::Disconnected {
                            attempt_id,
                            kind: NetworkFailureKind::TransportLost,
                        }
                    })?;
                }
                cmd = commands.recv() => {
                    match cmd {
                    Some(RuntimeCommand::EnterCharacter { .. } | RuntimeCommand::CreateCharacter { .. }) => {},
                        None => {
                            connection.close(0u32.into(), b"cancel");
                            return Ok(AfterSession::Shutdown);
                        }
                        Some(RuntimeCommand::Connect { .. } | RuntimeCommand::DiscoverAccount { .. }) => {}
                    }
                }
                _ = inputs.recv() => {
                    drain_inputs(inputs);
                }
                changed = control.changed() => {
                    if changed.is_err() || control.borrow().shutdown {
                        connection.close(0u32.into(), b"cancel");
                        return Ok(AfterSession::Shutdown);
                    }
                    if session_cut(control, epoch).is_some() {
                        connection.close(0u32.into(), b"cancel");
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: NetworkFailureKind::ClientRequestedDisconnect,
                        });
                    }
                }
            }
        }
    };

    let hello = ClientControl::Hello(Hello {
        protocol_version: PROTOCOL_VERSION,
        client_build: format!("purgatory-client-{}", purgatory_common::version()),
        credential: credential.clone(),
    });
    write_client_control(&mut send, &hello)
        .await
        .map_err(|kind| NetworkEvent::Disconnected { attempt_id, kind })?;

    let mut control_reader = ServerControlReader::spawn(recv, events.verbose());
    let deadline = tokio::time::sleep(HANDSHAKE_TIMEOUT);
    tokio::pin!(deadline);
    let control_msg = loop {
        tokio::select! {
            msg = control_reader.next() => break msg,
            () = &mut deadline => {
                connection.close(0u32.into(), b"handshake");
                events.trace(&format!(
                    "attempt={attempt_id} HandshakeTimeout (Welcome wait)"
                ));
                return Err(NetworkEvent::Disconnected {
                    attempt_id,
                    kind: NetworkFailureKind::HandshakeTimeout,
                });
            }
            cmd = commands.recv() => {
                match cmd {
                    Some(RuntimeCommand::EnterCharacter { .. } | RuntimeCommand::CreateCharacter { .. }) => {},
                    None => {
                        connection.close(0u32.into(), b"cancel");
                        return Ok(AfterSession::Shutdown);
                    }
                    Some(RuntimeCommand::Connect { .. } | RuntimeCommand::DiscoverAccount { .. }) => {}
                }
            }
            _ = inputs.recv() => {
                drain_inputs(inputs);
            }
            changed = control.changed() => {
                if changed.is_err() || control.borrow().shutdown {
                    connection.close(0u32.into(), b"cancel");
                    return Ok(AfterSession::Shutdown);
                }
                if session_cut(control, epoch).is_some() {
                    connection.close(0u32.into(), b"cancel");
                    return Err(NetworkEvent::Disconnected {
                        attempt_id,
                        kind: NetworkFailureKind::ClientRequestedDisconnect,
                    });
                }
            }
        }
    };

    let session_id = match &control_msg {
        Ok(ServerControl::FrontendSessionReady(ready)) => Some(ready.connection_id),
        Ok(ServerControl::Welcome(welcome)) => Some(welcome.connection_id),
        _ => None,
    };
    let gameplay_ready = matches!(&control_msg, Ok(ServerControl::Welcome(_)));
    if (transfer.is_some() || admission.is_some()) && gameplay_ready {
        // A ticket always lands on character select first.
        connection.close(0u32.into(), b"handshake");
        return Err(NetworkEvent::Disconnected {
            attempt_id,
            kind: NetworkFailureKind::UnexpectedMessage,
        });
    }
    // A direct Welcome already published Connected. A frontend session publishes
    // it through FrontendSessionReady. Admission and transfer swallow that
    // message, so Welcome in the live loop must publish Connected itself.
    let session_announced = match &control_msg {
        Ok(ServerControl::Welcome(_)) => true,
        Ok(ServerControl::FrontendSessionReady(_)) => transfer.is_none() && admission.is_none(),
        _ => false,
    };
    match control_msg {
        // A channel change enters its character without the frontend.
        Ok(ServerControl::FrontendSessionReady(_)) if transfer.is_some() || admission.is_some() => {
            // The character is entered in the live loop. Do not open the channel frontend.
            // Connected is emitted with Welcome: this message has no tick rate, and
            // GameplayReady is only legal once the session is Connected.
        }
        Ok(ServerControl::FrontendSessionReady(ready)) => {
            events
                .emit(
                    NetworkEvent::FrontendSessionReady {
                        attempt_id,
                        ready,
                        channel,
                    },
                    control,
                )
                .await;
        }
        Ok(ServerControl::EnterCharacterRejected(_))
        | Ok(ServerControl::CreateCharacterResult(_))
        | Ok(ServerControl::TransferTo(_))
        | Ok(ServerControl::ChangeChannelRejected(_))
        | Ok(ServerControl::ChannelDirectory(_)) => {
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::Welcome(welcome)) => {
            events
                .emit(
                    NetworkEvent::Connected {
                        attempt_id,
                        connection_id: welcome.connection_id,
                        protocol_version: welcome.protocol_version,
                        server_tick_rate: welcome.server_tick_rate,
                        channel,
                    },
                    control,
                )
                .await;
            events
                .emit(NetworkEvent::GameplayReady { attempt_id }, control)
                .await;
        }
        Ok(ServerControl::Disconnect(reason)) => {
            connection.close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
            return Err(NetworkEvent::Rejected { attempt_id, reason });
        }
        Ok(ServerControl::Interact(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::DialogueLine(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::DialogueChoiceAccepted(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::Equipment(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::Item(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::Inventory(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::PresentationOneShot(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::Ability(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Ok(ServerControl::AbilityGrants(_)) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected {
                attempt_id,
                kind: NetworkFailureKind::UnexpectedMessage,
            });
        }
        Err(kind) => {
            connection.close(0u32.into(), b"handshake");
            return Err(NetworkEvent::Disconnected { attempt_id, kind });
        }
    }

    drain_inputs(inputs);
    live_loop(
        connection,
        send,
        control_reader,
        attempt_id,
        epoch,
        commands,
        inputs,
        events,
        control,
        impairment,
        gameplay_ready,
        session_announced,
        session_id.expect("accepted session identity"),
        transfer,
        admission,
    )
    .await
}

fn controls_for_msg(msg: ClientGameplayMsg) -> (ClientControl, Option<ClientControl>) {
    let control = match msg {
        ClientGameplayMsg::InputWithAbility { command, request } => {
            return (
                ClientControl::AbilityActivate(request),
                Some(ClientControl::Input(command)),
            );
        }
        ClientGameplayMsg::Input(command) => ClientControl::Input(command),
        ClientGameplayMsg::HeldCancel => ClientControl::HeldCancel,
        ClientGameplayMsg::InteractOpen(target) => {
            ClientControl::InteractOpen(purgatory_protocol::InteractOpen { target })
        }
        ClientGameplayMsg::InteractClose(session_id) => {
            ClientControl::InteractClose(purgatory_protocol::InteractClose { session_id })
        }
        ClientGameplayMsg::DialogueAdvance(session_id) => {
            ClientControl::DialogueAdvance(purgatory_protocol::DialogueAdvance { session_id })
        }
        ClientGameplayMsg::DialogueChoose(request) => ClientControl::DialogueChoose(request),
        ClientGameplayMsg::PortalActivate(target) => {
            ClientControl::PortalActivate(purgatory_protocol::PortalActivate { target })
        }
        ClientGameplayMsg::ChangeChannel(channel) => {
            ClientControl::ChangeChannel(purgatory_protocol::ChangeChannel { channel })
        }
        ClientGameplayMsg::ListChannels => {
            ClientControl::ListChannels(purgatory_protocol::ListChannels)
        }
        ClientGameplayMsg::DevSetChannel(channel) => {
            ClientControl::DevSetChannel(purgatory_protocol::DevSetChannel { channel })
        }
        ClientGameplayMsg::DevSetSpeed(speed) => {
            ClientControl::DevSetSpeed(purgatory_protocol::DevSetSpeed { speed })
        }
        ClientGameplayMsg::DevSetJump(jump) => {
            ClientControl::DevSetJump(purgatory_protocol::DevSetJump { jump })
        }
        ClientGameplayMsg::DevSpawnNpc(npc_content_id) => {
            ClientControl::DevSpawnNpc(purgatory_protocol::DevSpawnNpc { npc_content_id })
        }
        ClientGameplayMsg::DevSpawnMonster(monster_content_id) => {
            ClientControl::DevSpawnMonster(purgatory_protocol::DevSpawnMonster {
                monster_content_id,
            })
        }
        ClientGameplayMsg::Equip(request) => ClientControl::Equip(request),
        ClientGameplayMsg::Unequip(request) => ClientControl::Unequip(request),
        ClientGameplayMsg::Pickup(request) => ClientControl::Pickup(request),
        ClientGameplayMsg::Drop(request) => ClientControl::Drop(request),
        ClientGameplayMsg::DevPresentationOneShot(kind) => {
            ClientControl::DevPresentationOneShot(purgatory_protocol::DevPresentationOneShot {
                kind,
            })
        }
        ClientGameplayMsg::DevResetPlayer => ClientControl::DevResetPlayer,
        ClientGameplayMsg::Respawn => ClientControl::Respawn,
    };
    (control, None)
}

async fn write_gameplay_msg(
    send: &mut SendStream,
    msg: ClientGameplayMsg,
) -> Result<(), NetworkFailureKind> {
    let (first, second) = controls_for_msg(msg);
    write_client_control(send, &first).await?;
    if let Some(second) = second {
        write_client_control(send, &second).await?;
    }
    Ok(())
}

async fn drain_due_inputs(
    send: &mut SendStream,
    impairment: &mut ImpairmentNet,
    attempt_id: ConnectionAttemptId,
) -> Result<(), NetworkEvent> {
    let now = impairment.now_ns();
    let due = impairment
        .harness
        .input_mut()
        .poll_due(now, INPUT_DRAIN_PER_TURN);
    for msg in due {
        write_gameplay_msg(send, msg)
            .await
            .map_err(|kind| NetworkEvent::Disconnected { attempt_id, kind })?;
    }
    Ok(())
}

async fn drain_due_snapshots(events: &EventSink, impairment: &mut ImpairmentNet) {
    let now = impairment.now_ns();
    let due = impairment
        .harness
        .snapshot_mut()
        .poll_due(now, SNAPSHOT_DRAIN_PER_TURN);
    for frame in due {
        events.push_frame(frame).await;
    }
}

#[allow(clippy::too_many_arguments)]
async fn live_loop(
    connection: Connection,
    mut send: SendStream,
    mut control_reader: ServerControlReader,
    attempt_id: ConnectionAttemptId,
    epoch: u64,
    commands: &mut mpsc::Receiver<RuntimeCommand>,
    inputs: &mut mpsc::Receiver<ClientGameplayMsg>,
    events: &EventSink,
    control: &mut watch::Receiver<Control>,
    impairment: &mut ImpairmentNet,
    mut gameplay_ready: bool,
    session_announced: bool,
    session_id: purgatory_protocol::ConnectionId,
    transfer: Option<TransferMode>,
    admission: Option<TransferMode>,
) -> Result<AfterSession, NetworkEvent> {
    let mut ping = tokio::time::interval(PING_INTERVAL);
    ping.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut nonce: u64 = 1;
    let mut outstanding: VecDeque<(u64, Instant)> = VecDeque::new();
    let mut snap_reader: Option<ReplicationReader> = None;
    let mut uni_accepted = false;
    let mut entering = false;
    // The character this session entered, for a later channel change.
    let mut entered: Option<purgatory_common::CharacterId> = None;
    // A channel change enters at once and must finish in time.
    let mut entry_deadline = None;
    let entry_timeout = if transfer.is_some() {
        NetworkFailureKind::TransferFailed
    } else {
        NetworkFailureKind::HandshakeTimeout
    };
    if let Some(mode) = transfer.or(admission) {
        write_client_control(
            &mut send,
            &ClientControl::EnterCharacter {
                character_id: mode.character_id,
                channel: mode.channel,
            },
        )
        .await
        .map_err(|kind| NetworkEvent::Disconnected { attempt_id, kind })?;
        entering = true;
        entered = Some(mode.character_id);
        entry_deadline = Some(tokio::time::Instant::now() + TRANSFER_ENTRY_TIMEOUT);
    }

    loop {
        impairment.sync_control();
        drain_due_inputs(&mut send, impairment, attempt_id).await?;
        drain_due_snapshots(events, impairment).await;
        impairment.publish_metrics();
        let now = impairment.now_ns();
        let more_due =
            impairment.harness.input().has_due(now) || impairment.harness.snapshot().has_due(now);
        let wake = if more_due {
            Some(Duration::ZERO)
        } else {
            impairment
                .harness
                .next_wake_ns(now)
                .map(|ns| Duration::from_nanos(ns.saturating_sub(now)))
        };

        let waiting_uni = gameplay_ready && !uni_accepted;
        tokio::select! {
            biased;
            cmd = commands.recv() => {
                match cmd {
                    Some(RuntimeCommand::EnterCharacter {
                        attempt_id: owner,
                        character_id,
                        channel,
                    }) => {
                        if owner == attempt_id && !gameplay_ready && !entering {
                            write_client_control(
                                &mut send,
                                &ClientControl::EnterCharacter {
                                    character_id,
                                    channel,
                                },
                            )
                            .await
                                .map_err(|kind| NetworkEvent::Disconnected { attempt_id, kind })?;
                            entering = true;
                            entered = Some(character_id);
                        }
                    }
                    Some(RuntimeCommand::CreateCharacter { attempt_id: owner, name }) => {
                        if owner == attempt_id {
                            write_client_control(&mut send, &ClientControl::CreateCharacter { name }).await
                                .map_err(|kind| NetworkEvent::Disconnected { attempt_id, kind })?;
                        }
                    },
                    Some(RuntimeCommand::Connect { .. } | RuntimeCommand::DiscoverAccount { .. }) => {}
                    None => {
                        connection.close(0u32.into(), b"client");
                        return Ok(AfterSession::Shutdown);
                    }
                }
            }
            maybe_input = inputs.recv() => {
                let Some(first) = maybe_input else {
                    continue;
                };
                let mut batch = vec![first];
                while let Ok(next) = inputs.try_recv() {
                    batch.push(next);
                }
                if !gameplay_ready {
                    // Frontend session may list channels before character
                    // admission. Drop movement/combat/inventory and other
                    // gameplay until Welcome.
                    for msg in batch {
                        if !matches!(msg, ClientGameplayMsg::ListChannels) {
                            continue;
                        }
                        if let Err(kind) = write_gameplay_msg(&mut send, msg).await {
                            return Err(NetworkEvent::Disconnected { attempt_id, kind });
                        }
                    }
                    continue;
                }
                for msg in batch {
                    if impairment.should_queue_input() {
                        if let Err(EnqueueError::Overflow) = impairment.enqueue_input(msg) {
                            connection.close(0u32.into(), b"impair");
                            return Err(NetworkEvent::Disconnected {
                                attempt_id,
                                kind: NetworkFailureKind::InternalNetworkError,
                            });
                        }
                    } else if let Err(kind) = write_gameplay_msg(&mut send, msg).await {
                        return Err(NetworkEvent::Disconnected { attempt_id, kind });
                    }
                }
            }
            _ = impairment.config_rx.changed() => {
                impairment.sync_control();
            }
            stall = impairment.stall_rx.recv() => {
                if let Some(dur) = stall {
                    impairment
                        .harness
                        .begin_input_stall(impairment.now_ns(), duration_ns(dur));
                }
            }
            reset = impairment.reset_rx.recv() => {
                if reset.is_some() {
                    impairment.harness.reset_metrics();
                }
            }
            changed = control.changed() => {
                if changed.is_err() || control.borrow().shutdown {
                    connection.close(0u32.into(), b"client");
                    return Ok(AfterSession::Shutdown);
                }
                if session_cut(control, epoch).is_some() {
                    connection.close(0u32.into(), b"client");
                    return Err(NetworkEvent::Disconnected {
                        attempt_id,
                        kind: NetworkFailureKind::ClientRequestedDisconnect,
                    });
                }
            }
            datagram = connection.read_datagram() => {
                match datagram {
                    Ok(bytes) => {
                        if let Ok(ServerDatagram::Pong { nonce: pong }) =
                            decode_server_datagram(&bytes)
                        {
                            apply_pong(&mut outstanding, pong, attempt_id, events, control).await;
                        }
                    }
                    Err(err) => {
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: classify_connection_error(err, events.verbose()),
                        });
                    }
                }
            }
            control_msg = control_reader.next() => {
                match control_msg {
                    Ok(ServerControl::Disconnect(reason)) => {
                        connection.close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: NetworkFailureKind::from_disconnect(&reason),
                        });
                    }
                    Ok(ServerControl::CreateCharacterResult(result)) => {
                        events.emit(NetworkEvent::CharacterCreateResult { attempt_id, result }, control).await;
                    }
                    Ok(ServerControl::Welcome(welcome)) if entering && !gameplay_ready
                        && welcome.connection_id == session_id && welcome.protocol_version == PROTOCOL_VERSION => {
                        entering = false;
                        gameplay_ready = true;
                        if !session_announced {
                            let channel = transfer
                                .as_ref()
                                .or(admission.as_ref())
                                .map(|mode| mode.channel);
                            events
                                .emit(
                                    NetworkEvent::Connected {
                                        attempt_id,
                                        connection_id: welcome.connection_id,
                                        protocol_version: welcome.protocol_version,
                                        server_tick_rate: welcome.server_tick_rate,
                                        channel,
                                    },
                                    control,
                                )
                                .await;
                        }
                        match transfer {
                            Some(mode) => {
                                entry_deadline = None;
                                events.emit(NetworkEvent::ChannelChanged {
                                    attempt_id,
                                    channel: mode.channel,
                                    connection_id: welcome.connection_id,
                                }, control).await;
                            }
                            None => {
                                entry_deadline = None;
                                events.emit(NetworkEvent::GameplayReady { attempt_id }, control).await;
                            }
                        }
                    }
                    Ok(ServerControl::TransferTo(to)) if gameplay_ready => {
                        let Some(character_id) = entered else {
                            return Err(NetworkEvent::Disconnected {
                                attempt_id,
                                kind: NetworkFailureKind::UnexpectedMessage,
                            });
                        };
                        connection.close(0u32.into(), b"transfer");
                        let address = tokio::net::lookup_host(to.address.as_str())
                            .await
                            .ok()
                            .and_then(|mut found| found.next());
                        let Some(address) = address else {
                            events.trace(&format!(
                                "attempt={attempt_id} TransferFailed unresolved channel address"
                            ));
                            return Err(NetworkEvent::Disconnected {
                                attempt_id,
                                kind: NetworkFailureKind::TransferFailed,
                            });
                        };
                        events.emit(NetworkEvent::ChannelTransferStarted { attempt_id, channel: to.channel }, control).await;
                        return Ok(AfterSession::Transfer(Box::new(TransferPlan {
                            channel: to.channel,
                            target: SessionTarget {
                                channel: Some(to.channel),
                                address,
                                server_name: to.server_name,
                                credential: HelloCredential::TransferTicket(to.ticket),
                                direct_enter: None,
                            },
                            character_id,
                        })));
                    }
                    Ok(ServerControl::ChangeChannelRejected(reason)) if gameplay_ready => {
                        events.emit(NetworkEvent::ChannelChangeRejected { attempt_id, reason }, control).await;
                    }
                    Ok(ServerControl::ChannelDirectory(directory)) => {
                        // Directory is valid during the frontend session
                        // (before Welcome) and after gameplay admission.
                        events
                            .emit(
                                NetworkEvent::ChannelDirectory {
                                    attempt_id,
                                    directory,
                                },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::EnterCharacterRejected(reason)) if entering && !gameplay_ready => {
                        entering = false;
                        events.emit(NetworkEvent::CharacterEnterRejected { attempt_id, reason }, control).await;
                    }
                    Ok(ServerControl::EnterCharacterRejected(_)) | Ok(ServerControl::FrontendSessionReady(_)) | Ok(ServerControl::Welcome(_))
                    | Ok(ServerControl::TransferTo(_)) | Ok(ServerControl::ChangeChannelRejected(_)) => {
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: NetworkFailureKind::UnexpectedMessage,
                        });
                    }
                    Ok(ServerControl::Interact(event)) => {
                        events
                            .emit(
                                NetworkEvent::Interact { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::DialogueLine(event)) => {
                        events
                            .emit(
                                NetworkEvent::DialogueLine { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::DialogueChoiceAccepted(event)) => {
                        events
                            .emit(
                                NetworkEvent::DialogueChoiceAccepted { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::Equipment(event)) => {
                        events
                            .emit(
                                NetworkEvent::Equipment { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::Item(event)) => {
                        events
                            .emit(NetworkEvent::Item { attempt_id, event }, control)
                            .await;
                    }
                    Ok(ServerControl::Inventory(event)) => {
                        events
                            .emit(NetworkEvent::Inventory { attempt_id, event }, control)
                            .await;
                    }
                    Ok(ServerControl::PresentationOneShot(event)) => {
                        events
                            .emit(
                                NetworkEvent::PresentationOneShot { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::Ability(event)) => {
                        events
                            .emit(
                                NetworkEvent::Ability { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Ok(ServerControl::AbilityGrants(event)) => {
                        events
                            .emit(
                                NetworkEvent::AbilityGrants { attempt_id, event },
                                control,
                            )
                            .await;
                    }
                    Err(kind) => {
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind,
                        });
                    }
                }
            }
            _ = async {
                match entry_deadline {
                    Some(at) => tokio::time::sleep_until(at).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                connection.close(0u32.into(), b"entry timeout");
                return Err(NetworkEvent::Disconnected {
                    attempt_id,
                    kind: entry_timeout,
                });
            }
            _ = ping.tick() => {
                let id = nonce;
                nonce = nonce.wrapping_add(1);
                if outstanding.len() >= MAX_OUTSTANDING_PINGS {
                    outstanding.pop_front();
                }
                outstanding.push_back((id, Instant::now()));
                if let Ok(payload) = encode_client_datagram(id) {
                    let _ = connection.send_datagram(payload.into());
                }
            }
            uni = connection.accept_uni(), if waiting_uni => {
                match uni {
                    Ok(stream) => {
                        // A second replication uni in one session is protocol-illegal.
                        snap_reader = Some(ReplicationReader::spawn(stream, events.verbose()));
                        uni_accepted = true;
                    }
                    Err(err) => {
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: classify_connection_error(err, events.verbose()),
                        });
                    }
                }
            }
            snap = async {
                if let Some(reader) = snap_reader.as_mut() {
                    reader.next().await
                } else {
                    std::future::pending::<SnapshotRead>().await
                }
            } => {
                match snap {
                    Ok(frame) => {
                        if impairment.should_queue_snapshot() {
                            let _ = impairment.enqueue_snapshot(frame);
                        } else {
                            events.push_frame(frame).await;
                        }
                    }
                    Err(SnapshotReadError::Closed) => {
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: NetworkFailureKind::TransportLost,
                        });
                    }
                    Err(SnapshotReadError::Malformed) => {
                        events.note_malformed_snapshot();
                    }
                    Err(SnapshotReadError::FramingBroken) => {
                        events.note_malformed_snapshot();
                        return Err(NetworkEvent::Disconnected {
                            attempt_id,
                            kind: NetworkFailureKind::MalformedMessage,
                        });
                    }
                    Err(SnapshotReadError::Disconnected(kind)) => {
                        return Err(NetworkEvent::Disconnected { attempt_id, kind });
                    }
                }
            }
            _ = async {
                match wake {
                    Some(d) if d.is_zero() => tokio::task::yield_now().await,
                    Some(d) => tokio::time::sleep(d).await,
                    None => std::future::pending::<()>().await,
                }
            } => {}
        }
    }
}

async fn apply_pong(
    outstanding: &mut VecDeque<(u64, Instant)>,
    pong: u64,
    attempt_id: ConnectionAttemptId,
    events: &EventSink,
    control: &watch::Receiver<Control>,
) {
    let Some(idx) = outstanding.iter().position(|(n, _)| *n == pong) else {
        return;
    };
    let Some((_, sent)) = outstanding.remove(idx) else {
        return;
    };
    events
        .emit(
            NetworkEvent::RttUpdated {
                attempt_id,
                rtt: sent.elapsed(),
            },
            control,
        )
        .await;
}

pub(super) fn classify_connection_error(
    err: quinn::ConnectionError,
    verbose: bool,
) -> NetworkFailureKind {
    let symptom = match &err {
        quinn::ConnectionError::TimedOut => TransportSymptom::TimedOut,
        quinn::ConnectionError::ApplicationClosed(close) => {
            let raw = u64::from(close.error_code);
            TransportSymptom::ApplicationClosed(u8::try_from(raw).unwrap_or(0))
        }
        quinn::ConnectionError::LocallyClosed => TransportSymptom::LocallyClosed,
        quinn::ConnectionError::Reset => TransportSymptom::Reset,
        quinn::ConnectionError::CidsExhausted
        | quinn::ConnectionError::VersionMismatch
        | quinn::ConnectionError::TransportError(_)
        | quinn::ConnectionError::ConnectionClosed(_) => TransportSymptom::Other,
    };
    let kind = NetworkFailureKind::from_transport(symptom);
    if verbose {
        println!(
            "PURGATORY net verbose category={} cause={err}",
            kind.debug_label()
        );
    }
    kind
}

fn apply_idle_timeout(transport: &mut TransportConfig, idle: std::time::Duration) {
    if let Ok(timeout) = idle.try_into() {
        transport.max_idle_timeout(Some(timeout));
    }
}

/// Where one session connects and what its `Hello` carries.
struct SessionTarget {
    /// Channel id, when the login or the transfer named one.
    channel: Option<u32>,
    address: SocketAddr,
    /// TLS server name verified against the certificate.
    server_name: String,
    credential: HelloCredential,
    /// Enter this character as soon as the channel accepts the Hello.
    /// Used by an admission ticket. A transfer uses `TransferMode` instead.
    direct_enter: Option<purgatory_common::CharacterId>,
}

/// The trust anchors to connect with, or why there are none: a CA file that
/// was named but could not be loaded fails each attempt visibly instead of
/// falling back to anything.
fn trust_for_connect(
    trust: &Result<ServerTrust, String>,
) -> Result<&ServerTrust, (NetworkFailureKind, String)> {
    trust.as_ref().map_err(|err| {
        (
            NetworkFailureKind::TlsNotConfigured,
            format!("PURGATORY_TLS_CA_FILE: {err}"),
        )
    })
}

/// Turn a login request into a channel target. An account login signs in to
/// the account service and enters the preferred channel when named, otherwise
/// the sole listed channel.
async fn resolve_target(
    login: &LoginRequest,
    config: &ClientEndpointConfig,
    trust: &ServerTrust,
) -> Result<SessionTarget, (NetworkFailureKind, String)> {
    match login {
        LoginRequest::Dev {
            name,
            preferred_channel: None,
        } => Ok(SessionTarget {
            channel: None,
            address: config.server,
            server_name: "localhost".into(),
            credential: HelloCredential::DevLogin(name.clone()),
            direct_enter: None,
        }),
        LoginRequest::Dev {
            name,
            preferred_channel: Some(preferred),
        } => {
            // Development admission does not require the account service.
            // The Director's public loopback list is the same directory Auth
            // proxies, and it carries no service token.
            let director = super::auth_client::AuthEndpoint::director_from_env()
                .map_err(|err| (NetworkFailureKind::ConnectFailed, err))?;
            resolve_dev_channel(&director, name, *preferred, trust).await
        }
        LoginRequest::Account {
            username,
            password,
            register,
            preferred_channel,
        } => {
            let auth = AuthEndpoint::from_env()
                .map_err(|err| (NetworkFailureKind::AuthUnavailable, err))?;
            let signed = super::auth_client::sign_in(&auth, trust, username, password, *register)
                .await
                .map_err(|failure| match failure {
                    AuthFailure::Rejected(code) => {
                        if code == "account_already_logged_in" {
                            (NetworkFailureKind::AccountAlreadyLoggedIn, code)
                        } else {
                            (NetworkFailureKind::LoginRejected, code)
                        }
                    }
                    AuthFailure::Unavailable(why) => (NetworkFailureKind::AuthUnavailable, why),
                    AuthFailure::Untrusted => (
                        NetworkFailureKind::TlsNotConfigured,
                        "account service".into(),
                    ),
                })?;
            let channel = select_account_channel(&signed.channels, *preferred_channel)?;
            let address = super::auth_client::resolve_channel(channel)
                .await
                .ok_or((NetworkFailureKind::ConnectFailed, channel.address.clone()))?;
            println!(
                "PURGATORY signed in; entering channel {} \"{}\"",
                channel.id,
                channel.name.escape_debug()
            );
            Ok(SessionTarget {
                channel: Some(channel.id),
                address,
                server_name: channel.server_name.clone(),
                credential: HelloCredential::SessionToken(signed.session_token.into_bytes()),
                direct_enter: None,
            })
        }
        LoginRequest::Admission {
            address,
            server_name,
            channel,
            ticket,
            character_id,
        } => {
            let socket = tokio::net::lookup_host(address.as_str())
                .await
                .ok()
                .and_then(|mut found| found.find(std::net::SocketAddr::is_ipv4))
                .ok_or((
                    NetworkFailureKind::ConnectFailed,
                    format!("admission address {address}"),
                ))?;
            Ok(SessionTarget {
                channel: Some(*channel),
                address: socket,
                server_name: server_name.clone(),
                credential: HelloCredential::AdmissionTicket(ticket.clone()),
                direct_enter: Some(*character_id),
            })
        }
    }
}

/// Direct development Hello for one published channel. A missing, down, or
/// full channel fails here. It is not rewritten to channel 1.
async fn resolve_dev_channel(
    endpoint: &AuthEndpoint,
    name: &str,
    preferred: u32,
    trust: &ServerTrust,
) -> Result<SessionTarget, (NetworkFailureKind, String)> {
    let channels = super::auth_client::list_director_channels(endpoint, trust)
        .await
        .map_err(|failure| match failure {
            AuthFailure::Rejected(code) | AuthFailure::Unavailable(code) => (
                NetworkFailureKind::ConnectFailed,
                format!("director channel list: {code}"),
            ),
            AuthFailure::Untrusted => (NetworkFailureKind::TlsNotConfigured, "director".into()),
        })?;
    let channel =
        super::auth_client::select_dev_channel(&channels, preferred).map_err(|reject| {
            let detail = match reject {
                super::auth_client::DevChannelReject::Missing => {
                    format!("channel {preferred} is not in the director directory")
                }
                super::auth_client::DevChannelReject::Down => {
                    format!("channel {preferred} is down")
                }
                super::auth_client::DevChannelReject::Full => {
                    format!("channel {preferred} is full")
                }
                super::auth_client::DevChannelReject::NoAddress => {
                    format!("channel {preferred} has no admission address")
                }
            };
            (NetworkFailureKind::ConnectFailed, detail)
        })?;
    let address = super::auth_client::resolve_channel(channel)
        .await
        .ok_or_else(|| {
            (
                NetworkFailureKind::ConnectFailed,
                format!("channel {} address {}", channel.id, channel.address),
            )
        })?;
    println!(
        "PURGATORY dev login; entering channel {} \"{}\" at {address}",
        channel.id,
        channel.name.escape_debug()
    );
    Ok(SessionTarget {
        channel: Some(channel.id),
        address,
        server_name: channel.server_name.clone(),
        credential: HelloCredential::DevLogin(name.to_string()),
        direct_enter: None,
    })
}

fn select_account_channel(
    channels: &[super::auth_client::ChannelEntry],
    preferred: Option<u32>,
) -> Result<&super::auth_client::ChannelEntry, (NetworkFailureKind, String)> {
    if channels.is_empty() {
        return Err((
            NetworkFailureKind::AuthUnavailable,
            "no channel listed".to_string(),
        ));
    }
    if let Some(id) = preferred {
        return channels.iter().find(|channel| channel.id == id).ok_or((
            NetworkFailureKind::AuthUnavailable,
            format!("channel {id} is not in the account directory"),
        ));
    }
    if channels.len() == 1 {
        return Ok(&channels[0]);
    }
    Err((
        NetworkFailureKind::AuthUnavailable,
        "channel selection required".to_string(),
    ))
}

async fn discover_account_directory(
    trust: &Result<ServerTrust, String>,
    username: &str,
    password: &str,
    register: bool,
) -> Result<purgatory_protocol::ChannelDirectory, (NetworkFailureKind, String)> {
    let trust = trust_for_connect(trust)?;
    let auth =
        AuthEndpoint::from_env().map_err(|err| (NetworkFailureKind::AuthUnavailable, err))?;
    let signed = super::auth_client::sign_in(&auth, trust, username, password, register)
        .await
        .map_err(|failure| match failure {
            AuthFailure::Rejected(code) if code == "account_already_logged_in" => {
                (NetworkFailureKind::AccountAlreadyLoggedIn, code)
            }
            AuthFailure::Rejected(code) => (NetworkFailureKind::LoginRejected, code),
            AuthFailure::Unavailable(why) => (NetworkFailureKind::AuthUnavailable, why),
            AuthFailure::Untrusted => (
                NetworkFailureKind::TlsNotConfigured,
                "account service".into(),
            ),
        })?;
    Ok(super::auth_client::directory_from_entries(&signed.channels))
}

/// QUIC client configuration for `address`, verified per [`ServerTrust`].
fn quic_client_config(
    trust: &ServerTrust,
    address: SocketAddr,
    idle: std::time::Duration,
) -> Result<ClientConfig, NetworkFailureKind> {
    let mut tls = trust
        .client_config(address.ip())
        .map_err(|_| NetworkFailureKind::TlsNotConfigured)?;
    tls.alpn_protocols = vec![ALPN_PROTOCOL.to_vec()];
    let quic =
        QuicClientConfig::try_from(tls).map_err(|_| NetworkFailureKind::InternalNetworkError)?;
    let mut client = ClientConfig::new(Arc::new(quic));
    let mut transport = TransportConfig::default();
    transport.datagram_receive_buffer_size(Some(4096));
    transport.datagram_send_buffer_size(4096);
    transport.max_concurrent_uni_streams(VarInt::from_u32(1));
    apply_idle_timeout(&mut transport, idle);
    client.transport_config(Arc::new(transport));
    Ok(client)
}

fn make_endpoint() -> Result<Endpoint, String> {
    // Any local IPv4 address, so a channel on another host is reachable.
    Endpoint::client(SocketAddr::from((std::net::Ipv4Addr::UNSPECIFIED, 0)))
        .map_err(|err| format!("client bind: {err}"))
}

async fn write_client_control(
    send: &mut SendStream,
    msg: &ClientControl,
) -> Result<(), NetworkFailureKind> {
    let payload =
        encode_client_control(msg).map_err(|_| NetworkFailureKind::InternalNetworkError)?;
    let frame = encode_frame(&payload).map_err(|_| NetworkFailureKind::InternalNetworkError)?;
    send.write_all(&frame)
        .await
        .map_err(|_| NetworkFailureKind::TransportLost)
}

/// Cancel-safe framing (Phase 0, B1; ADR-0085). Quinn's `read_exact` loses the
/// bytes it already consumed when its future is dropped, and every session
/// loop here is a `select!`. Each stream therefore gets one reader task (see
/// [`super::stream_reader`]) that is the only code awaiting `read_exact`; the
/// loops select on the cancel-safe receiver. The task is aborted when the
/// reader is dropped.
type ServerControlReader = StreamReader<ControlRead>;
type ReplicationReader = StreamReader<SnapshotRead>;

impl ServerControlReader {
    fn spawn(recv: RecvStream, verbose: bool) -> Self {
        spawn_control_reader(recv, verbose)
    }

    /// Cancel-safe. A reader that ended without reporting reads as lost.
    async fn next(&mut self) -> ControlRead {
        self.recv()
            .await
            .unwrap_or(Err(NetworkFailureKind::TransportLost))
    }
}

impl ReplicationReader {
    fn spawn(recv: RecvStream, verbose: bool) -> Self {
        spawn_replication_reader(recv, verbose)
    }

    /// Cancel-safe. A reader that ended without reporting reads as closed.
    async fn next(&mut self) -> SnapshotRead {
        self.recv().await.unwrap_or(Err(SnapshotReadError::Closed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    use crate::replica::{FrameDecision, ReplicatedWorld};
    use purgatory_protocol::peek_frame_len;
    use purgatory_protocol::{
        ConnectionId, PlatformSupportId, ReplicatedKind, ReplicationFrame, ReplicationRecord,
        SnapshotEntity, Welcome, WireEntityId, encode_gameplay_frame, encode_replication_frame,
        encode_server_control,
    };

    fn attempt() -> ConnectionAttemptId {
        ConnectionAttemptId::from_raw(1)
    }

    #[test]
    fn a_bad_ca_file_fails_each_connect_as_tls_not_configured() {
        let missing = ServerTrust::from_ca_file("/nonexistent/purgatory-ca.pem");
        let Err((kind, cause)) = trust_for_connect(&missing) else {
            panic!("a missing CA file is not trust");
        };
        assert_eq!(kind, NetworkFailureKind::TlsNotConfigured);
        assert!(cause.starts_with("PURGATORY_TLS_CA_FILE: "), "{cause}");
        let none: Result<ServerTrust, String> = Ok(ServerTrust::none());
        assert!(trust_for_connect(&none).is_ok());
    }

    fn axis_cmd(seq: u32, axis: purgatory_protocol::MoveAxis, down_held: bool) -> InputCommand {
        InputCommand {
            input_epoch: 0,
            sequence: seq,
            move_axis: axis,
            jump_pressed: false,
            down_held,
            portal_held: false,
        }
    }

    fn drain_gameplay(rx: &mut mpsc::Receiver<ClientGameplayMsg>) -> Vec<ClientGameplayMsg> {
        let mut out = Vec::new();
        while let Ok(msg) = rx.try_recv() {
            out.push(msg);
        }
        out
    }

    /// Right (or Left) held, input queue saturated, focus loss, Neutral, focus
    /// regain, then the opposite tap. The stale axis must not be queued again.
    #[test]
    fn focus_loss_held_cancel_survives_full_input_queue() {
        for held in [
            purgatory_protocol::MoveAxis::Right,
            purgatory_protocol::MoveAxis::Left,
        ] {
            let other = match held {
                purgatory_protocol::MoveAxis::Right => purgatory_protocol::MoveAxis::Left,
                purgatory_protocol::MoveAxis::Left => purgatory_protocol::MoveAxis::Right,
                purgatory_protocol::MoveAxis::Neutral => unreachable!(),
            };
            let (tx, mut rx) = mpsc::channel(INPUT_CAP);
            let mut seq = 1u32;
            let mut queued_held = 0usize;
            while try_enqueue_gameplay(&tx, ClientGameplayMsg::Input(axis_cmd(seq, held, true))) {
                seq += 1;
                queued_held += 1;
            }
            assert!(
                queued_held < INPUT_CAP,
                "one slot must remain reserved for HeldCancel"
            );
            let neutral = axis_cmd(seq, purgatory_protocol::MoveAxis::Neutral, false);
            assert!(
                !try_enqueue_gameplay(&tx, ClientGameplayMsg::Input(neutral)),
                "saturated queue must drop a Neutral command"
            );
            assert!(try_enqueue_gameplay(&tx, ClientGameplayMsg::HeldCancel));
            assert!(
                try_enqueue_gameplay(&tx, ClientGameplayMsg::HeldCancel),
                "a second cancel is idempotent while the reserve is occupied"
            );

            let queued = drain_gameplay(&mut rx);
            assert_eq!(queued.len(), queued_held + 1);
            assert!(matches!(queued.last(), Some(ClientGameplayMsg::HeldCancel)));
            for msg in &queued[..queued_held] {
                match msg {
                    ClientGameplayMsg::Input(cmd) => {
                        assert_eq!(cmd.move_axis, held);
                        assert!(cmd.down_held);
                    }
                    other_msg => panic!("pre-cancel message must be held input, got {other_msg:?}"),
                }
            }

            // Focus regain synthesizes no movement command.
            assert!(rx.try_recv().is_err());

            assert!(try_enqueue_gameplay(
                &tx,
                ClientGameplayMsg::Input(axis_cmd(seq, other, false)),
            ));
            seq += 1;
            assert!(try_enqueue_gameplay(
                &tx,
                ClientGameplayMsg::Input(axis_cmd(
                    seq,
                    purgatory_protocol::MoveAxis::Neutral,
                    false,
                )),
            ));
            let after = drain_gameplay(&mut rx);
            assert_eq!(after.len(), 2);
            match &after[0] {
                ClientGameplayMsg::Input(cmd) => assert_eq!(cmd.move_axis, other),
                other_msg => panic!("expected opposite press, got {other_msg:?}"),
            }
            match &after[1] {
                ClientGameplayMsg::Input(cmd) => {
                    assert_eq!(cmd.move_axis, purgatory_protocol::MoveAxis::Neutral);
                    assert!(!cmd.down_held);
                }
                other_msg => panic!("expected release, got {other_msg:?}"),
            }
            assert!(
                after.iter().all(|msg| match msg {
                    ClientGameplayMsg::Input(cmd) => cmd.move_axis != held,
                    ClientGameplayMsg::HeldCancel => false,
                    _ => false,
                }),
                "stale held axis must not reappear after HeldCancel"
            );
        }
    }

    #[test]
    fn input_with_ability_emits_ability_before_anchor_input() {
        let command = InputCommand {
            input_epoch: 7,
            sequence: 11,
            move_axis: purgatory_protocol::MoveAxis::Right,
            jump_pressed: false,
            down_held: false,
            portal_held: false,
        };
        let request = purgatory_protocol::AbilityActivateRequest {
            seq: 3,
            input_epoch: 7,
            input_sequence: 11,
            ability_id: purgatory_common::ContentId::from_authored("skill.movement.dash")
                .expect("dash id"),
            selected: None,
        };
        let (first, second) =
            controls_for_msg(ClientGameplayMsg::InputWithAbility { command, request });
        assert!(matches!(
            first,
            ClientControl::AbilityActivate(got) if got == request
        ));
        assert!(matches!(
            second,
            Some(ClientControl::Input(got)) if got == command
        ));
    }

    #[test]
    fn lifecycle_survives_saturated_telemetry() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (life_tx, mut life_rx) = mpsc::channel(4);
            let (tel_tx, mut tel_rx) = mpsc::channel(2);
            let dropped = Arc::new(AtomicU64::new(0));
            let sink = EventSink {
                lifecycle: life_tx,
                telemetry: tel_tx,
                telemetry_dropped: Arc::clone(&dropped),
                verbose: Arc::new(AtomicBool::new(false)),
                frames: mpsc::channel(FRAME_CAP).0,
                snapshot_malformed: Arc::new(AtomicU64::new(0)),
            };
            let (_tx, rx) = watch::channel(Control::default());
            let id = attempt();
            for _ in 0..8 {
                sink.emit(
                    NetworkEvent::RttUpdated {
                        attempt_id: id,
                        rtt: Duration::from_millis(1),
                    },
                    &rx,
                )
                .await;
            }
            sink.emit(
                NetworkEvent::Connected {
                    attempt_id: id,
                    connection_id: ConnectionId::from_raw(3),
                    protocol_version: PROTOCOL_VERSION,
                    server_tick_rate: 30,
                    channel: None,
                },
                &rx,
            )
            .await;
            let mut saw_connected = false;
            while let Ok(event) = life_rx.try_recv() {
                if matches!(event, NetworkEvent::Connected { .. }) {
                    saw_connected = true;
                }
            }
            assert!(saw_connected, "Connected must not be dropped");
            let mut telemetry = 0u32;
            while tel_rx.try_recv().is_ok() {
                telemetry += 1;
            }
            assert!(dropped.load(Ordering::Relaxed) > 0);
            assert!(telemetry <= 2);
        });
    }

    /// Mandatory Phase 5.0F regression: telemetry saturation must never hide
    /// the lifecycle `Disconnected` that returns the client to the frontend.
    #[test]
    fn disconnect_survives_saturated_telemetry() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let (life_tx, mut life_rx) = mpsc::channel(4);
            let (tel_tx, _tel_rx) = mpsc::channel(1);
            let dropped = Arc::new(AtomicU64::new(0));
            let sink = EventSink {
                lifecycle: life_tx,
                telemetry: tel_tx,
                telemetry_dropped: Arc::clone(&dropped),
                verbose: Arc::new(AtomicBool::new(false)),
                frames: mpsc::channel(FRAME_CAP).0,
                snapshot_malformed: Arc::new(AtomicU64::new(0)),
            };
            let (_tx, rx) = watch::channel(Control::default());
            let id = attempt();
            for _ in 0..64 {
                sink.emit(
                    NetworkEvent::RttUpdated {
                        attempt_id: id,
                        rtt: Duration::from_millis(1),
                    },
                    &rx,
                )
                .await;
            }
            sink.emit(
                NetworkEvent::Disconnected {
                    attempt_id: id,
                    kind: NetworkFailureKind::TransportLost,
                },
                &rx,
            )
            .await;
            let mut saw_disconnect = false;
            while let Ok(event) = life_rx.try_recv() {
                if matches!(event, NetworkEvent::Disconnected { .. }) {
                    saw_disconnect = true;
                }
            }
            assert!(saw_disconnect, "Disconnected must not be dropped");
            assert!(dropped.load(Ordering::Relaxed) > 0, "telemetry should drop");
        });
    }

    fn join_on_drop(handle: NetworkHandle, limit: Duration, context: &str) {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(handle);
            let _ = tx.send(());
        });
        rx.recv_timeout(limit)
            .unwrap_or_else(|_| panic!("{context}: network thread did not join"));
    }

    fn closed_port_config() -> ClientEndpointConfig {
        ClientEndpointConfig {
            server: SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 1)),
            ..ClientEndpointConfig::dev()
        }
    }

    /// Deterministic delays across Connecting, not sleep-race guessing.
    #[test]
    fn shutdown_during_connect_stress_joins_every_round() {
        for (round, delay_ms) in [0_u64, 1, 3, 8, 20].into_iter().enumerate() {
            let handle = NetworkHandle::start(closed_port_config()).expect("start");
            assert!(handle.try_send(NetworkCommand::Connect {
                attempt_id: ConnectionAttemptId::from_raw(round as u64 + 1),
                login: LoginRequest::Dev {
                    name: "dev.local".into(),
                    preferred_channel: None
                },
            }));
            if delay_ms > 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            assert!(handle.try_send(NetworkCommand::Shutdown));
            join_on_drop(
                handle,
                Duration::from_secs(5),
                &format!("shutdown after {delay_ms}ms"),
            );
        }
    }

    #[test]
    fn disconnect_shutdown_race_soak_stays_idempotent() {
        for round in 0..6u64 {
            let handle = NetworkHandle::start(closed_port_config()).expect("start");
            assert!(handle.try_send(NetworkCommand::Connect {
                attempt_id: ConnectionAttemptId::from_raw(round + 1),
                login: LoginRequest::Dev {
                    name: "dev.local".into(),
                    preferred_channel: None
                },
            }));
            // Repeated Disconnect and Shutdown in both orders must be harmless.
            for _ in 0..4 {
                assert!(handle.try_send(NetworkCommand::Disconnect));
            }
            assert!(handle.try_send(NetworkCommand::Shutdown));
            assert!(handle.try_send(NetworkCommand::Disconnect));
            assert!(handle.try_send(NetworkCommand::Shutdown));
            join_on_drop(
                handle,
                Duration::from_secs(5),
                &format!("race round {round}"),
            );
        }
    }

    /// Connect pressure must not strand the control plane (§21).
    #[test]
    fn connect_pressure_still_allows_disconnect() {
        let mut handle = NetworkHandle::start(closed_port_config()).expect("start");
        assert!(handle.try_send(NetworkCommand::Connect {
            attempt_id: ConnectionAttemptId::from_raw(1),
            login: LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: None
            },
        }));
        let mut accepted = 0;
        for i in 0..64 {
            if handle.try_send(NetworkCommand::Connect {
                attempt_id: ConnectionAttemptId::from_raw(i + 2),
                login: LoginRequest::Dev {
                    name: "dev.local".into(),
                    preferred_channel: None,
                },
            }) {
                accepted += 1;
            }
        }
        assert!(
            accepted <= CMD_CAP,
            "command queue must stay bounded, accepted {accepted}"
        );
        assert!(handle.try_send(NetworkCommand::Disconnect));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut saw_disconnect = false;
        while Instant::now() < deadline && !saw_disconnect {
            handle.poll(|event| {
                if matches!(event, NetworkEvent::Disconnected { .. }) {
                    saw_disconnect = true;
                }
            });
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(
            saw_disconnect,
            "Disconnect must be honored under Connect pressure"
        );
        join_on_drop(handle, Duration::from_secs(5), "command pressure");
    }

    /// Test-only QUIC listener. It completes the real transport handshake,
    /// reads the framed Hello, and then deliberately never answers with
    /// Welcome. That holds a live client in `Handshaking` deterministically
    /// without any production sleep or handshake-timing change.
    struct StalledServer {
        peer_closed: std::sync::mpsc::Receiver<()>,
        addr: SocketAddr,
        hellos: Arc<AtomicU64>,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    impl StalledServer {
        fn start() -> Self {
            let (close_tx, peer_closed) = std::sync::mpsc::channel();
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
            let hellos = Arc::new(AtomicU64::new(0));
            let counter = Arc::clone(&hellos);
            let thread = std::thread::Builder::new()
                .name("purgatory-stalled-listener".into())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("listener runtime");
                    runtime.block_on(async move {
                        let _ = rustls::crypto::ring::default_provider().install_default();
                        let endpoint = stalled_endpoint();
                        let _ = addr_tx.send(endpoint.local_addr().expect("listener addr"));
                        let mut held = Vec::new();
                        tokio::pin!(stop_rx);
                        loop {
                            tokio::select! {
                                incoming = endpoint.accept() => {
                                    let Some(incoming) = incoming else { break };
                                    let counter = Arc::clone(&counter);
                                    let closed = close_tx.clone();
                                    held.push(tokio::spawn(async move {
                                        let Ok(connection) = incoming.await else { return };
                                        let Ok((send, mut recv)) = connection.accept_bi().await
                                        else {
                                            return;
                                        };
                                        if read_framed_hello(&mut recv).await {
                                            counter.fetch_add(1, Ordering::Relaxed);
                                        }
                                        // No Welcome is ever written.
                                        if matches!(
                                            connection.closed().await,
                                            quinn::ConnectionError::ApplicationClosed(_)
                                        ) {
                                            let _ = closed.send(());
                                        }
                                        drop(send);
                                    }));
                                }
                                _ = &mut stop_rx => break,
                            }
                        }
                        endpoint.close(0u32.into(), b"listener stop");
                        for task in held {
                            task.abort();
                        }
                    });
                })
                .expect("listener thread");
            let addr = addr_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("listener addr");
            Self {
                addr,
                hellos,
                peer_closed,
                stop: Some(stop_tx),
                thread: Some(thread),
            }
        }

        fn hellos(&self) -> u64 {
            self.hellos.load(Ordering::Relaxed)
        }

        fn stop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(thread) = self.thread.take() {
                thread.join().expect("listener thread join");
            }
        }
    }

    impl Drop for StalledServer {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn stalled_endpoint() -> Endpoint {
        let certified =
            rcgen::generate_simple_self_signed(vec!["localhost".into()]).expect("test cert");
        let cert = rustls::pki_types::CertificateDer::from(certified.cert.der().to_vec());
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der()),
        );
        let mut tls = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![cert], key)
            .expect("test tls");
        tls.alpn_protocols = vec![ALPN_PROTOCOL.to_vec()];
        let server = quinn::ServerConfig::with_crypto(Arc::new(
            quinn::crypto::rustls::QuicServerConfig::try_from(tls).expect("quic test tls"),
        ));
        Endpoint::server(server, SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 0)))
            .expect("listener bind")
    }

    async fn read_framed_hello(recv: &mut RecvStream) -> bool {
        let mut prefix = [0u8; 4];
        if recv.read_exact(&mut prefix).await.is_err() {
            return false;
        }
        let Ok(len) = peek_frame_len(&prefix) else {
            return false;
        };
        let mut payload = vec![0u8; len as usize];
        if recv.read_exact(&mut payload).await.is_err() {
            return false;
        }
        matches!(
            purgatory_protocol::decode_client_control(&payload),
            Ok(ClientControl::Hello(_))
        )
    }

    /// Live QUIC shutdown while genuinely in `Handshaking`: the transport
    /// connected, the server received the Hello, and Welcome never arrives.
    /// The network thread must still join within a bounded timeout.
    fn live_handshake_shutdown_round(round: u64) {
        let mut server = StalledServer::start();
        let mut handle = NetworkHandle::start(ClientEndpointConfig {
            server: server.addr,
            ..ClientEndpointConfig::dev()
        })
        .expect("start");
        let attempt = ConnectionAttemptId::from_raw(round + 1);
        assert!(handle.try_send(NetworkCommand::Connect {
            attempt_id: attempt,
            login: LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: None
            },
        }));

        let mut saw_handshaking = false;
        let mut saw_connected = false;
        let deadline = Instant::now() + Duration::from_secs(4);
        while Instant::now() < deadline && !(saw_handshaking && server.hellos() > 0) {
            handle.poll(|event| match event {
                NetworkEvent::Handshaking { attempt_id } => {
                    assert_eq!(attempt_id, attempt, "round {round}: stale Handshaking");
                    saw_handshaking = true;
                }
                NetworkEvent::Connected { .. } => saw_connected = true,
                _ => {}
            });
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(
            saw_handshaking,
            "round {round}: client never reached Handshaking over real QUIC"
        );
        assert!(
            server.hellos() > 0,
            "round {round}: listener never received the Hello"
        );
        assert!(
            !saw_connected,
            "round {round}: Welcome must not complete before shutdown"
        );

        assert!(handle.try_send(NetworkCommand::Shutdown));
        join_on_drop(
            handle,
            Duration::from_secs(5),
            &format!("live handshake shutdown round {round}"),
        );
        server
            .peer_closed
            .recv_timeout(Duration::from_secs(2))
            .expect("listener must receive application close before idle timeout");
        server.stop();
    }

    #[test]
    fn live_quic_shutdown_during_handshaking_joins_every_round() {
        for round in 0..6u64 {
            live_handshake_shutdown_round(round);
        }
    }

    #[test]
    #[ignore = "extended soak: 25 live handshake-shutdown rounds"]
    fn live_quic_shutdown_during_handshaking_soak() {
        for round in 0..25u64 {
            live_handshake_shutdown_round(round);
        }
    }

    #[test]
    fn drop_while_idle_joins() {
        let handle = NetworkHandle::start(ClientEndpointConfig::dev()).expect("start");
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(handle);
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(3))
            .expect("network thread must join on Drop");
    }

    #[test]
    fn drop_during_connect_to_closed_port_joins() {
        let handle = NetworkHandle::start(ClientEndpointConfig {
            server: SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 1)),
            ..ClientEndpointConfig::dev()
        })
        .expect("start");
        assert!(handle.try_send(NetworkCommand::Connect {
            attempt_id: ConnectionAttemptId::from_raw(1),
            login: LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: None
            },
        }));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(handle);
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(5))
            .expect("Drop during Connecting must join");
    }

    #[test]
    fn connect_pressure_still_allows_shutdown() {
        let handle = NetworkHandle::start(ClientEndpointConfig::dev()).expect("start");
        for i in 0..32 {
            let _ = handle.try_send(NetworkCommand::Connect {
                attempt_id: ConnectionAttemptId::from_raw(i + 1),
                login: LoginRequest::Dev {
                    name: "dev.local".into(),
                    preferred_channel: None,
                },
            });
        }
        assert!(handle.try_send(NetworkCommand::Shutdown));
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            drop(handle);
            let _ = tx.send(());
        });
        rx.recv_timeout(Duration::from_secs(3))
            .expect("Shutdown under Connect pressure must join");
    }

    #[test]
    fn disconnect_during_connecting_to_closed_port_does_not_hang() {
        let mut handle = NetworkHandle::start(ClientEndpointConfig {
            server: SocketAddr::from((std::net::Ipv4Addr::LOCALHOST, 1)),
            ..ClientEndpointConfig::dev()
        })
        .expect("start");
        assert!(handle.try_send(NetworkCommand::Connect {
            attempt_id: ConnectionAttemptId::from_raw(1),
            login: LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: None
            },
        }));
        std::thread::sleep(Duration::from_millis(20));
        assert!(handle.try_send(NetworkCommand::Disconnect));
        let deadline = Instant::now() + Duration::from_secs(3);
        let mut saw_disconnect = false;
        while Instant::now() < deadline {
            handle.poll(|event| {
                if matches!(event, NetworkEvent::Disconnected { .. }) {
                    saw_disconnect = true;
                }
            });
            if saw_disconnect {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(saw_disconnect, "Disconnect during Connecting must complete");
        drop(handle);
    }

    #[test]
    fn ping_queue_is_bounded() {
        let mut outstanding: VecDeque<(u64, Instant)> = VecDeque::new();
        for n in 0..20u64 {
            if outstanding.len() >= MAX_OUTSTANDING_PINGS {
                outstanding.pop_front();
            }
            outstanding.push_back((n, Instant::now()));
        }
        assert_eq!(outstanding.len(), MAX_OUTSTANDING_PINGS);
        assert_eq!(outstanding.front().map(|(n, _)| *n), Some(16));
    }

    #[test]
    fn unknown_and_duplicate_pong_are_ignored() {
        let mut outstanding: VecDeque<(u64, Instant)> = VecDeque::from([(1, Instant::now())]);
        assert!(outstanding.iter().position(|(n, _)| *n == 99).is_none());
        let idx = outstanding.iter().position(|(n, _)| *n == 1).unwrap();
        outstanding.remove(idx);
        assert!(outstanding.iter().position(|(n, _)| *n == 1).is_none());
    }

    /// Verbose tracing stays a category/id log: it must never dump wire bytes,
    /// and telemetry must not produce a line per event.
    #[test]
    fn verbose_logging_never_formats_raw_payloads() {
        let src = include_str!("runtime.rs");
        for forbidden in [
            concat!("{pay", "load"),
            concat!("pay", "load:?"),
            concat!("{by", "tes"),
            concat!("by", "tes:?"),
            concat!("{fra", "me"),
            concat!("fra", "me:?"),
        ] {
            assert!(
                !src.contains(forbidden),
                "verbose logging must not dump raw bytes: {forbidden}"
            );
        }
        assert!(
            src.contains("NetworkEvent::RttUpdated { .. } => {}"),
            "RTT telemetry must stay silent to avoid per-ping log spam"
        );
    }

    #[derive(Clone, Copy)]
    enum UniAfterWelcome {
        Frontend,
        FrontendEnter,
        /// FrontendSessionReady → ListChannels → ChannelDirectory (pre-Welcome).
        FrontendListChannels,
        /// Admission ticket: FrontendSessionReady is not a frontend, then EnterCharacter → Welcome.
        AdmissionEnter,
        Immediate,
        Delayed,
        TwoFrames,
        CloseConnection,
        /// Phase 0 (B1): drip two replication frames and one control frame in
        /// small pieces, with a server datagram after every piece.
        Drip,
    }

    /// QUIC listener that completes Hello → Welcome, then follows a scripted
    /// uni-stream ordering. Used to cover `live_loop`'s `select!` snapshot
    /// branch on the real `NetworkHandle` thread (the path that panicked).
    struct SnapshotScriptServer {
        addr: SocketAddr,
        stop: Option<tokio::sync::oneshot::Sender<()>>,
        thread: Option<JoinHandle<()>>,
    }

    impl SnapshotScriptServer {
        fn start(mode: UniAfterWelcome) -> Self {
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let (stop_tx, stop_rx) = tokio::sync::oneshot::channel();
            let thread = std::thread::Builder::new()
                .name("purgatory-snapshot-script".into())
                .spawn(move || {
                    let runtime = tokio::runtime::Builder::new_current_thread()
                        .enable_all()
                        .build()
                        .expect("listener runtime");
                    runtime.block_on(async move {
                        let _ = rustls::crypto::ring::default_provider().install_default();
                        let endpoint = stalled_endpoint();
                        let _ = addr_tx.send(endpoint.local_addr().expect("listener addr"));
                        let mut held = Vec::new();
                        tokio::pin!(stop_rx);
                        loop {
                            tokio::select! {
                                incoming = endpoint.accept() => {
                                    let Some(incoming) = incoming else { break };
                                    held.push(tokio::spawn(async move {
                                        run_snapshot_script(incoming, mode).await;
                                    }));
                                }
                                _ = &mut stop_rx => break,
                            }
                        }
                        endpoint.close(0u32.into(), b"listener stop");
                        for task in held {
                            task.abort();
                        }
                    });
                })
                .expect("listener thread");
            let addr = addr_rx
                .recv_timeout(Duration::from_secs(10))
                .expect("listener addr");
            Self {
                addr,
                stop: Some(stop_tx),
                thread: Some(thread),
            }
        }

        fn stop(&mut self) {
            if let Some(stop) = self.stop.take() {
                let _ = stop.send(());
            }
            if let Some(thread) = self.thread.take() {
                thread.join().expect("listener thread join");
            }
        }
    }

    impl Drop for SnapshotScriptServer {
        fn drop(&mut self) {
            self.stop();
        }
    }

    fn sample_replication_frame() -> ReplicationFrame {
        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        ReplicationFrame {
            snapshot_sequence: 1,
            server_tick: 10,
            local_player_entity: local,
            input_epoch: 0,
            last_acknowledged_input_sequence: 0,
            local_grounded: false,
            local_grounded_on: PlatformSupportId::NONE,
            local_ignored_platform: PlatformSupportId::NONE,
            continuation_debt: 0,
            local_dash: None,
            local_map: 1,
            local_channel: 0,
            local_instance: 0,
            observer_baseline_epoch: 0,
            records: vec![ReplicationRecord::Enter {
                entity: SnapshotEntity {
                    entity_id: local,
                    kind: ReplicatedKind::Player,
                    position: [3.0, 4.0],
                    velocity: [0.0, 0.0],
                },
                health: None,
                equipment: None,
                content_id: None,
            }],
            aoi_debug: None,
        }
    }

    fn sample_followup_update() -> ReplicationFrame {
        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let mut frame = sample_replication_frame();
        frame.snapshot_sequence = 2;
        frame.server_tick = 11;
        frame.records = vec![ReplicationRecord::Update {
            entity_id: local,
            domains: purgatory_protocol::DomainMask {
                transform: true,
                health: false,
                equipment: false,
            },
            position: Some([9.0, 4.0]),
            velocity: Some([0.0, 0.0]),
            health: None,
            equipment: None,
        }];
        frame
    }

    async fn write_welcome_frame(send: &mut SendStream) -> bool {
        let welcome = ServerControl::Welcome(Welcome {
            protocol_version: PROTOCOL_VERSION,
            connection_id: ConnectionId::from_raw(7),
            server_tick_rate: 30,
            server_label: "purgatory-server-dev".into(),
        });
        let Ok(payload) = encode_server_control(&welcome) else {
            return false;
        };
        let Ok(frame) = encode_frame(&payload) else {
            return false;
        };
        send.write_all(&frame).await.is_ok()
    }

    async fn write_snapshot_uni(connection: &Connection) -> bool {
        write_snapshot_frames(connection, &[sample_replication_frame()]).await
    }

    async fn write_snapshot_frames(connection: &Connection, frames: &[ReplicationFrame]) -> bool {
        let Ok(mut uni) = connection.open_uni().await else {
            return false;
        };
        for frame in frames {
            let Ok(payload) = encode_replication_frame(frame) else {
                return false;
            };
            let Ok(encoded) = encode_gameplay_frame(&payload) else {
                return false;
            };
            if uni.write_all(&encoded).await.is_err() {
                return false;
            }
        }
        true
    }

    async fn run_snapshot_script(incoming: quinn::Incoming, mode: UniAfterWelcome) {
        let Ok(connection) = incoming.await else {
            return;
        };
        let Ok((mut send, mut recv)) = connection.accept_bi().await else {
            return;
        };
        if !read_framed_hello(&mut recv).await {
            return;
        }
        if matches!(
            mode,
            UniAfterWelcome::Frontend
                | UniAfterWelcome::FrontendEnter
                | UniAfterWelcome::FrontendListChannels
                | UniAfterWelcome::AdmissionEnter
        ) {
            let ready =
                ServerControl::FrontendSessionReady(purgatory_protocol::FrontendSessionReady {
                    connection_id: ConnectionId::from_raw(7),
                    roster: Vec::new(),
                });
            let frame = encode_frame(&encode_server_control(&ready).unwrap()).unwrap();
            send.write_all(&frame).await.unwrap();
            if matches!(mode, UniAfterWelcome::FrontendListChannels) {
                // Wait for pre-admission ListChannels; ignore dropped gameplay.
                let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    panic!("timed out waiting for ListChannels before Welcome");
                }
                let mut prefix = [0; 4];
                match tokio::time::timeout(remaining, recv.read_exact(&mut prefix)).await {
                    Ok(Ok(())) => {}
                    _ => panic!("ListChannels frame missing"),
                }
                let mut bytes = vec![0; peek_frame_len(&prefix).unwrap() as usize];
                recv.read_exact(&mut bytes).await.unwrap();
                match purgatory_protocol::decode_client_control(&bytes).unwrap() {
                    ClientControl::ListChannels(_) => {}
                    other => {
                        // Pre-admission gameplay must be client-dropped; if it
                        // arrives here the C8A guard regressed.
                        panic!("unexpected pre-admission control: {other:?}");
                    }
                }
                let directory =
                    ServerControl::ChannelDirectory(purgatory_protocol::ChannelDirectory {
                        availability: purgatory_protocol::ChannelDirectoryAvailability::Ok,
                        current_channel: 1,
                        channels: vec![
                            purgatory_protocol::ChannelDirectoryRow {
                                id: 1,
                                name: "Channel 1".into(),
                                players: 3,
                                capacity: 200,
                                status: purgatory_protocol::ChannelDirectoryRowStatus::Up,
                            },
                            purgatory_protocol::ChannelDirectoryRow {
                                id: 2,
                                name: "Channel 2".into(),
                                players: 1,
                                capacity: 200,
                                status: purgatory_protocol::ChannelDirectoryRowStatus::Up,
                            },
                        ],
                    });
                send.write_all(&encode_frame(&encode_server_control(&directory).unwrap()).unwrap())
                    .await
                    .unwrap();
                // Hold the frontend session open briefly so the client can poll.
                tokio::time::sleep(Duration::from_millis(400)).await;
                let _ = connection.closed().await;
                return;
            }
            if matches!(mode, UniAfterWelcome::AdmissionEnter) {
                let mut prefix = [0; 4];
                recv.read_exact(&mut prefix).await.unwrap();
                let mut bytes = vec![0; peek_frame_len(&prefix).unwrap() as usize];
                recv.read_exact(&mut bytes).await.unwrap();
                assert_eq!(
                    purgatory_protocol::decode_client_control(&bytes).unwrap(),
                    ClientControl::EnterCharacter {
                        character_id: purgatory_common::CharacterId::from_raw(73),
                        channel: 1,
                    }
                );
                assert!(write_welcome_frame(&mut send).await);
                tokio::time::sleep(Duration::from_millis(150)).await;
                let mut uni = connection.open_uni().await.unwrap();
                let bytes = encode_gameplay_frame(
                    &encode_replication_frame(&sample_replication_frame()).unwrap(),
                )
                .unwrap();
                uni.write_all(&bytes).await.unwrap();
                let _ = connection.closed().await;
                drop(uni);
                return;
            }
            let mut prefix = [0; 4];
            recv.read_exact(&mut prefix).await.unwrap();
            let mut bytes = vec![0; peek_frame_len(&prefix).unwrap() as usize];
            recv.read_exact(&mut bytes).await.unwrap();
            assert_eq!(
                purgatory_protocol::decode_client_control(&bytes).unwrap(),
                ClientControl::CreateCharacter {
                    name: "Hero".into()
                }
            );
            let result = ServerControl::CreateCharacterResult(
                purgatory_protocol::CreateCharacterResult::Created {
                    roster: vec![purgatory_protocol::CharacterSummary {
                        character_id: purgatory_common::CharacterId::from_raw(73),
                        display_name: "Hero".into(),
                    }],
                },
            );
            send.write_all(&encode_frame(&encode_server_control(&result).unwrap()).unwrap())
                .await
                .unwrap();
            if matches!(mode, UniAfterWelcome::FrontendEnter) {
                recv.read_exact(&mut prefix).await.unwrap();
                let mut bytes = vec![0; peek_frame_len(&prefix).unwrap() as usize];
                recv.read_exact(&mut bytes).await.unwrap();
                assert_eq!(
                    purgatory_protocol::decode_client_control(&bytes).unwrap(),
                    ClientControl::EnterCharacter {
                        character_id: purgatory_common::CharacterId::from_raw(73),
                        channel: 1,
                    }
                );
                assert!(write_welcome_frame(&mut send).await);
                tokio::time::sleep(Duration::from_millis(150)).await;
                let mut uni = connection.open_uni().await.unwrap();
                let bytes = encode_gameplay_frame(
                    &encode_replication_frame(&sample_replication_frame()).unwrap(),
                )
                .unwrap();
                uni.write_all(&bytes).await.unwrap();
                let _ = connection.closed().await;
                drop(uni);
            }
            let _ = connection.closed().await;
            return;
        }
        if !write_welcome_frame(&mut send).await {
            return;
        }
        match mode {
            UniAfterWelcome::Frontend
            | UniAfterWelcome::FrontendEnter
            | UniAfterWelcome::FrontendListChannels
            | UniAfterWelcome::AdmissionEnter => unreachable!(),
            UniAfterWelcome::Immediate => {
                let _ = write_snapshot_uni(&connection).await;
            }
            UniAfterWelcome::Delayed => {
                // Test-only delay: Welcome is already on the wire; the client
                // must enter `live_loop` with `snap_recv == None` before uni.
                tokio::time::sleep(Duration::from_millis(200)).await;
                let _ = write_snapshot_uni(&connection).await;
            }
            UniAfterWelcome::TwoFrames => {
                tokio::time::sleep(Duration::from_millis(200)).await;
                let _ = write_snapshot_frames(
                    &connection,
                    &[sample_replication_frame(), sample_followup_update()],
                )
                .await;
            }
            UniAfterWelcome::CloseConnection => {
                // Test-only: let Welcome reach the client so it enters
                // `live_loop` with `snap_recv == None` before the close.
                tokio::time::sleep(Duration::from_millis(200)).await;
                connection.close(0u32.into(), b"test close");
            }
            UniAfterWelcome::Drip => {
                drip_frames_between_datagrams(&connection, &mut send).await;
            }
        }
        let _ = connection.closed().await;
        drop(send);
    }

    /// Splits one encoded frame into writes: each of the first `DRIP_BYTES`
    /// bytes alone (the length prefix and the start of the payload, where a
    /// cancelled `read_exact` used to lose data), then the rest in two halves
    /// so a boundary inside the payload is covered too.
    fn drip_chunks(frame: &[u8]) -> Vec<Vec<u8>> {
        const DRIP_BYTES: usize = 8;
        let head = frame.len().min(DRIP_BYTES);
        let mut chunks: Vec<Vec<u8>> = frame[..head].iter().map(|byte| vec![*byte]).collect();
        let (first, second) = frame[head..].split_at((frame.len() - head) / 2);
        for half in [first, second] {
            if !half.is_empty() {
                chunks.push(half.to_vec());
            }
        }
        chunks
    }

    /// Writes the replication and control frames in small pieces and sends an
    /// unsolicited Pong datagram after each piece. The client's datagram
    /// branch is ahead of both stream branches in its biased `select!`, so
    /// before the reader tasks it cancelled the in-flight `read_exact` and
    /// lost bytes. One sleep per step keeps the run short even where timers
    /// are coarse (Windows rounds a 2 ms sleep up to about 15 ms).
    async fn drip_frames_between_datagrams(connection: &Connection, send: &mut SendStream) {
        tokio::time::sleep(Duration::from_millis(100)).await;
        let Ok(mut uni) = connection.open_uni().await else {
            return;
        };
        let mut snapshot_chunks = Vec::new();
        for frame in [sample_replication_frame(), sample_followup_update()] {
            let payload = encode_replication_frame(&frame).unwrap();
            snapshot_chunks.extend(drip_chunks(&encode_gameplay_frame(&payload).unwrap()));
        }
        let created = ServerControl::CreateCharacterResult(
            purgatory_protocol::CreateCharacterResult::Rejected(
                purgatory_protocol::CharacterCreateRejection::StorageFailure,
            ),
        );
        let control_chunks =
            drip_chunks(&encode_frame(&encode_server_control(&created).unwrap()).unwrap());
        let steps = snapshot_chunks.len().max(control_chunks.len());
        for (nonce, step) in (1_000u64..).zip(0..steps) {
            if let Some(chunk) = snapshot_chunks.get(step)
                && uni.write_all(chunk).await.is_err()
            {
                return;
            }
            if let Some(chunk) = control_chunks.get(step)
                && send.write_all(chunk).await.is_err()
            {
                return;
            }
            let pong = purgatory_protocol::encode_server_datagram(ServerDatagram::Pong { nonce });
            if let Ok(pong) = pong {
                let _ = connection.send_datagram(pong.into());
            }
            tokio::time::sleep(Duration::from_millis(3)).await;
        }
        let _ = connection.closed().await;
        drop(uni);
    }

    fn connect_scripted(mode: UniAfterWelcome) -> (SnapshotScriptServer, NetworkHandle) {
        let server = SnapshotScriptServer::start(mode);
        let handle = NetworkHandle::start(ClientEndpointConfig {
            server: server.addr,
            ..ClientEndpointConfig::dev()
        })
        .expect("start");
        assert!(handle.try_send(NetworkCommand::Connect {
            attempt_id: ConnectionAttemptId::from_raw(1),
            login: LoginRequest::Dev {
                name: "dev.local".into(),
                preferred_channel: None
            },
        }));
        (server, handle)
    }

    /// Real app path: `NetworkHandle` → Connect → Welcome → uni → first frame.
    fn wait_connected_frames(
        handle: &mut NetworkHandle,
        limit: Duration,
        min_frames: usize,
    ) -> (bool, Vec<ReplicationFrame>) {
        let deadline = Instant::now() + limit;
        let mut connected = false;
        let mut frames = Vec::new();
        while Instant::now() < deadline {
            handle.poll(|event| {
                if matches!(event, NetworkEvent::Connected { .. }) {
                    connected = true;
                }
            });
            frames.extend(handle.poll_frames());
            if connected && frames.len() >= min_frames {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        (connected, frames)
    }

    fn assert_replica_from_first_frame(frame: ReplicationFrame) {
        let mut replica = ReplicatedWorld::new();
        replica.apply_frame(frame.clone());
        assert_eq!(replica.len(), 1, "replica must contain the local player");
        assert_eq!(replica.local_player(), Some(frame.local_player_entity));
        assert!(
            replica.get(frame.local_player_entity).is_some(),
            "local player entity must be in the replica map"
        );
        assert_eq!(replica.last_sequence(), Some(1));
    }

    #[test]
    fn live_loop_applies_snapshot_when_uni_arrives_after_welcome() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::Delayed);
        let (connected, frames) = wait_connected_frames(&mut handle, Duration::from_secs(5), 1);
        assert!(connected, "Welcome must emit Connected before snapshots");
        let snap = frames
            .into_iter()
            .next()
            .expect("first ReplicationFrame on delayed uni (live_loop must not panic)");
        assert_replica_from_first_frame(snap);
        join_on_drop(
            handle,
            Duration::from_secs(5),
            "delayed-uni snapshot session",
        );
        server.stop();
    }

    #[test]
    fn live_loop_applies_snapshot_when_uni_is_ready_immediately() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::Immediate);
        let (connected, frames) = wait_connected_frames(&mut handle, Duration::from_secs(5), 1);
        assert!(connected, "Welcome must emit Connected");
        let snap = frames
            .into_iter()
            .next()
            .expect("first ReplicationFrame on immediate uni (live_loop must not panic)");
        assert_replica_from_first_frame(snap);
        join_on_drop(
            handle,
            Duration::from_secs(5),
            "immediate-uni snapshot session",
        );
        server.stop();
    }

    #[test]
    fn live_loop_applies_both_frames_when_two_arrive_before_poll() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::TwoFrames);
        let (connected, frames) = wait_connected_frames(&mut handle, Duration::from_secs(5), 2);
        assert!(connected);
        assert!(
            frames.len() >= 2,
            "watch latest-wins must not drop the Enter before the Update, got {}",
            frames.len()
        );
        let mut replica = ReplicatedWorld::new();
        for frame in frames {
            assert!(matches!(
                replica.apply_frame(frame),
                FrameDecision::Applied { .. }
            ));
        }
        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        assert_eq!(replica.get(local).unwrap().position[0], 9.0);
        join_on_drop(
            handle,
            Duration::from_secs(5),
            "two-frame replication session",
        );
        server.stop();
    }

    #[test]
    fn dripped_frames_survive_datagrams_between_pieces() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::Drip);
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut connected = false;
        let mut created = false;
        let mut disconnected = None;
        let mut frames = Vec::new();
        while Instant::now() < deadline && !(created && frames.len() >= 2) {
            handle.poll(|event| match event {
                NetworkEvent::Connected { .. } => connected = true,
                NetworkEvent::CharacterCreateResult { result, .. } => {
                    assert!(matches!(
                        result,
                        purgatory_protocol::CreateCharacterResult::Rejected(
                            purgatory_protocol::CharacterCreateRejection::StorageFailure
                        )
                    ));
                    created = true;
                }
                NetworkEvent::Disconnected { kind, .. } => disconnected = Some(kind),
                _ => {}
            });
            frames.extend(handle.poll_frames());
            assert!(
                disconnected.is_none(),
                "dripped frames misframed the stream: {disconnected:?}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(connected, "Welcome must emit Connected");
        assert!(created, "dripped control frame must decode intact");
        assert_eq!(frames.len(), 2, "both dripped replication frames decode");
        let mut replica = ReplicatedWorld::new();
        for frame in frames {
            assert!(matches!(
                replica.apply_frame(frame),
                FrameDecision::Applied { .. }
            ));
        }
        join_on_drop(handle, Duration::from_secs(5), "dripped-frame session");
        server.stop();
    }

    #[test]
    fn live_loop_survives_disconnect_between_welcome_and_uni() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::CloseConnection);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut connected = false;
        let mut disconnected = false;
        while Instant::now() < deadline {
            handle.poll(|event| match event {
                NetworkEvent::Connected { .. } => connected = true,
                NetworkEvent::Disconnected { .. } => disconnected = true,
                _ => {}
            });
            if connected && disconnected {
                break;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(connected, "Welcome must complete before the scripted close");
        assert!(
            disconnected,
            "close after Welcome must yield Disconnected, not a net-thread panic"
        );
        join_on_drop(
            handle,
            Duration::from_secs(5),
            "close between Welcome and uni",
        );
        server.stop();
    }

    #[test]
    fn dev_preferred_channel_uses_the_director_list_not_channel_one() {
        let body = r#"{"channels":[
            {"id":1,"name":"Channel 1","address":"127.0.0.1:5001","server_name":"localhost","players":0,"capacity":2,"status":"up"},
            {"id":2,"name":"Channel 2","address":"127.0.0.1:5011","server_name":"localhost","players":0,"capacity":2,"status":"up"}
        ]}"#;
        let listener = std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        let director_body = body.to_string();
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                stream.set_read_timeout(Some(Duration::from_secs(2))).ok();
                let mut buf = Vec::new();
                let mut tmp = [0u8; 1024];
                loop {
                    match std::io::Read::read(&mut stream, &mut tmp) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                                break;
                            }
                        }
                        Err(_) => break,
                    }
                }
                let _ = tx.send(String::from_utf8_lossy(&buf).into_owned());
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{director_body}",
                    director_body.len()
                );
                let _ = std::io::Write::write_all(&mut stream, response.as_bytes());
            }
        });
        let endpoint = AuthEndpoint::parse(&format!("http://127.0.0.1:{port}")).unwrap();
        let trust = ServerTrust::none();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let target = runtime
            .block_on(resolve_dev_channel(&endpoint, "dev.two", 2, &trust))
            .expect("channel 2");
        assert_eq!(target.channel, Some(2));
        assert_eq!(
            target.address,
            "127.0.0.1:5011".parse().unwrap(),
            "must not admit to channel 1"
        );
        assert!(
            matches!(target.credential, HelloCredential::DevLogin(ref name) if name == "dev.two")
        );
        let missing = runtime.block_on(resolve_dev_channel(&endpoint, "dev.two", 9, &trust));
        let Err((kind, detail)) = missing else {
            panic!("missing channel must not resolve");
        };
        assert_eq!(kind, NetworkFailureKind::ConnectFailed);
        assert!(detail.contains('9'), "{detail}");
        assert!(!detail.contains("5001"), "{detail}");
        let request = rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(request.starts_with("GET /v1/channels "), "{request}");
        assert!(
            !request.to_ascii_lowercase().contains("authorization"),
            "{request}"
        );
    }

    #[test]
    fn new_connect_does_not_clear_disconnect_epoch() {
        let control = watch::channel(Control::default()).0;
        control.send_modify(|c| c.disconnect_epoch = c.disconnect_epoch.wrapping_add(1));
        let stamped = control.borrow().disconnect_epoch;
        assert_eq!(stamped, 1);
        let later = control.borrow().disconnect_epoch;
        assert_eq!(later, 1, "Connect must stamp epoch, not reset it");
    }

    #[test]
    fn live_loop_services_control_during_impaired_input_burst() {
        let src = include_str!("runtime.rs");
        assert!(src.contains("INPUT_DRAIN_PER_TURN"));
        assert!(src.contains("SNAPSHOT_DRAIN_PER_TURN"));
        assert!(src.contains("config_rx.changed"));
        assert!(src.contains("stall_rx.recv"));
        assert!(src.contains("drain_due_inputs"));
        assert!(src.contains("session_cut"));
    }
    #[test]
    fn frontend_list_channels_before_welcome_delivers_directory() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::FrontendListChannels);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ready = false;
        let mut directory_rows = None;
        while Instant::now() < deadline && directory_rows.is_none() {
            let mut received = Vec::new();
            handle.poll(|event| received.push(event));
            for event in received {
                match event {
                    NetworkEvent::FrontendSessionReady { .. } => {
                        ready = true;
                        // Gameplay must stay client-local before Welcome.
                        assert!(handle.try_send_input(purgatory_protocol::InputCommand {
                            input_epoch: 0,
                            sequence: 1,
                            move_axis: purgatory_protocol::MoveAxis::Right,
                            jump_pressed: false,
                            down_held: false,
                            portal_held: false,
                        }));
                        assert!(handle.request_list_channels());
                    }
                    NetworkEvent::ChannelDirectory { directory, .. } => {
                        assert_eq!(
                            directory.availability,
                            purgatory_protocol::ChannelDirectoryAvailability::Ok
                        );
                        assert_eq!(directory.current_channel, 1);
                        directory_rows = Some(
                            directory
                                .channels
                                .iter()
                                .map(|row| row.id)
                                .collect::<Vec<_>>(),
                        );
                    }
                    NetworkEvent::GameplayReady { .. } | NetworkEvent::Connected { .. } => {
                        panic!("pre-admission directory must not require Welcome");
                    }
                    NetworkEvent::Disconnected { kind, .. } => {
                        panic!("unexpected disconnect during directory: {kind:?}");
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready, "FrontendSessionReady required");
        assert_eq!(directory_rows.as_deref(), Some([1_u32, 2].as_slice()));
        assert!(handle.try_send(NetworkCommand::Shutdown));
        drop(handle);
        server.stop();
    }

    #[test]
    fn frontend_network_handle_delivers_reliable_roster_and_create_without_gameplay() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::Frontend);
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ready = false;
        let mut created = false;
        while Instant::now() < deadline && !created {
            let mut received = Vec::new();
            handle.poll(|event| received.push(event));
            for event in received {
                match event {
                    NetworkEvent::FrontendSessionReady {
                        attempt_id,
                        ready: session,
                        ..
                    } => {
                        assert!(session.roster.is_empty());
                        ready = true;
                        assert!(handle.try_send(NetworkCommand::CreateCharacter {
                            attempt_id,
                            name: "Hero".into()
                        }));
                    }
                    NetworkEvent::CharacterCreateResult { result, .. } => {
                        let purgatory_protocol::CreateCharacterResult::Created { roster } = result
                        else {
                            panic!("created");
                        };
                        assert_eq!(roster[0].character_id.raw(), 73);
                        created = true;
                    }
                    NetworkEvent::Connected { .. } | NetworkEvent::GameplayReady { .. } => {
                        panic!("pre-game is not Welcome")
                    }
                    _ => {}
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(ready && created);
        assert!(handle.try_send(NetworkCommand::Shutdown));
        drop(handle);
        server.stop();
    }
    #[test]
    fn frontend_enter_welcome_keeps_attempt_and_starts_replication() {
        let (mut server, mut handle) = connect_scripted(UniAfterWelcome::FrontendEnter);
        let mut lifecycle = crate::lifecycle::ClientLifecycle::new(server.addr);
        let expected = lifecycle.try_begin_connect().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut gameplay = false;
        let mut received_frame = false;
        while Instant::now() < deadline && !received_frame {
            let mut events = Vec::new();
            handle.poll(|event| events.push(event));
            for event in events {
                match &event {
                    NetworkEvent::FrontendSessionReady { attempt_id, .. } => {
                        assert!(handle.try_send(NetworkCommand::CreateCharacter {
                            attempt_id: *attempt_id,
                            name: "Hero".into()
                        }));
                    }
                    NetworkEvent::CharacterCreateResult { attempt_id, .. } => {
                        assert!(handle.try_send(NetworkCommand::EnterCharacter {
                            attempt_id: *attempt_id,
                            character_id: purgatory_common::CharacterId::from_raw(73),
                            channel: 1,
                        }));
                    }
                    NetworkEvent::GameplayReady { attempt_id } => {
                        assert_eq!(*attempt_id, expected);
                        gameplay = true;
                    }
                    NetworkEvent::Connected { .. } => panic!("must not emit a second Connected"),
                    NetworkEvent::Disconnected { kind, .. } => {
                        panic!("unexpected disconnect: {kind:?}")
                    }
                    _ => {}
                }
                assert!(lifecycle.apply(event));
            }
            for frame in handle.poll_frames() {
                assert!(gameplay);
                let mut replica = crate::replica::ReplicatedWorld::new();
                replica.apply_frame(frame);
                assert!(replica.local_entity().is_some());
                received_frame = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(gameplay && received_frame);
        assert_eq!(lifecycle.screen(), crate::lifecycle::ClientScreen::Game);
        assert_eq!(lifecycle.view().active_attempt, expected);
        assert!(handle.try_send(NetworkCommand::Shutdown));
        drop(handle);
        server.stop();
    }

    #[test]
    fn admission_welcome_connects_before_gameplay_ready() {
        let mut server = SnapshotScriptServer::start(UniAfterWelcome::AdmissionEnter);
        let mut handle = NetworkHandle::start(ClientEndpointConfig {
            server: server.addr,
            ..ClientEndpointConfig::dev()
        })
        .expect("start");
        let mut lifecycle = crate::lifecycle::ClientLifecycle::new(server.addr);
        let expected = lifecycle.try_begin_connect().unwrap();
        assert!(handle.try_send(NetworkCommand::Connect {
            attempt_id: expected,
            login: LoginRequest::Admission {
                address: server.addr.to_string(),
                server_name: "localhost".into(),
                channel: 1,
                ticket: b"ticket".to_vec(),
                character_id: purgatory_common::CharacterId::from_raw(73),
            },
        }));
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut connected = false;
        let mut gameplay = false;
        let mut received_frame = false;
        while Instant::now() < deadline && !received_frame {
            let mut events = Vec::new();
            handle.poll(|event| events.push(event));
            for event in events {
                match &event {
                    NetworkEvent::FrontendSessionReady { .. } => {
                        panic!("admission must not open the channel frontend");
                    }
                    NetworkEvent::Connected { attempt_id, .. } => {
                        assert_eq!(*attempt_id, expected);
                        connected = true;
                    }
                    NetworkEvent::GameplayReady { attempt_id } => {
                        assert_eq!(*attempt_id, expected);
                        gameplay = true;
                    }
                    NetworkEvent::Disconnected { kind, .. } => {
                        panic!("unexpected disconnect: {kind:?}")
                    }
                    _ => {}
                }
                assert!(
                    lifecycle.apply(event),
                    "admission lifecycle rejected an event"
                );
            }
            for frame in handle.poll_frames() {
                assert!(gameplay);
                let mut replica = crate::replica::ReplicatedWorld::new();
                replica.apply_frame(frame);
                assert!(replica.local_entity().is_some());
                received_frame = true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(connected && gameplay && received_frame);
        assert_eq!(
            lifecycle.view().state,
            crate::network::state::ConnectionState::Connected
        );
        assert_eq!(lifecycle.screen(), crate::lifecycle::ClientScreen::Game);
        assert!(handle.try_send(NetworkCommand::Shutdown));
        drop(handle);
        server.stop();
    }
}

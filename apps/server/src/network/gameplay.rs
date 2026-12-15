//! Authoritative gameplay input. Network tasks never touch [`World`].
//!
//! Late-collapse is intentional authoritative input compaction: after
//! Continuation starvation, a prefix of delayed commands is acknowledged in
//! one `tick_player` (latest held + `jump_pressed` OR). Intermediate historical
//! held commands may be acknowledged without individual physics steps.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use purgatory_common::{
    ChannelId, CharacterId, ContentId, DEFAULT_RESTORE_POINT, InstanceId, MAP1, MAP1_AUTHORED,
    MAP2, MAP2_AUTHORED, RestoreIntent, WorldAddress,
};
use purgatory_content::{
    ContentRegistry, EquipmentAuthError, LoadMode, RestorePolicy, authorize_equip,
    default_content_root, entity_spawn_request, load_registry, map_plan, monster_spawn_request,
    resolve_restore, runtime_placement, spawn_point_position, world_address_for_map,
};
use purgatory_persistence::{PersistentCharacter, PersistentCharacterSnapshot};
use purgatory_protocol::{
    AbilityActivateRequest, AbilityCommandReject, ConnectionId, DEV_CHANNEL_MAX, DialogueAdvance,
    DialogueChoose, DropRejectReason, DropRequest, EquipRequest, EquipmentRejectReason,
    InputCommand, InteractCloseReason, InteractRejectReason, InventoryEntry, MAX_GRANTED_ABILITIES,
    MoveAxis, PickupRejectReason, PickupRequest, ServerAbility, ServerAbilityGrants, ServerControl,
    ServerDialogueChoiceAccepted, ServerDialogueLine, ServerEquipment, ServerInteract,
    ServerInventory, ServerItem, ServerPresentationOneShot, UnequipRequest, WireEntityId,
};
use purgatory_simulation::{
    AbilityActivation, AbilityRejectReason, AbilityRequest, ActionEnd, ActionGateContext,
    ActionKind, Cadence, CommandClass, CommandDenial, EntityId, EntityKind, EquipmentSlot, Health,
    InputGateReason, InteractionCloseReason, InteractionReject, ItemRuntimeError,
    PLAYER_HALF_EXTENTS, PLAYER_HEALTH_MAX, PlayerInput, PlayerState, PresentationOneShotKind,
    RuntimeSpawnRequest, ScheduleOwner, SimulationTick, TICK_RATE_HZ, Transform, WorkLane, World,
    validate_command_preamble,
};

use super::dialogue::{
    ActiveDialogue, AdvanceResult, ChoiceResult, DialogueRuntime, RuntimeConditions,
};
use super::dialogue_actions::{execute_dialogue_actions, preview_dialogue_actions};
use super::narrative::NarrativeRuntime;
use super::persist::{PersistenceHandle, SaveHandoff};
use super::replication::{
    InterestFanoutIndex, ObserverReplicationState, PublishPolicyInput, ReplicationPipe,
    publish_observer_frame,
};
use super::replication_fanout::ReplicationFanoutAccounting;
use super::replication_policy::{PolicyMode, PopulationClass, population_class_from_env};
use super::tick_domains::TickDomainSample;

/// How a command compared against the last accepted sequence in this epoch.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SeqDecision {
    Accept,
    Duplicate,
    Stale,
    Gap,
    Overflow,
    OldEpoch,
}

const SESSION_QUEUE_CAP: usize = 128;
const DEV_SPEED_MIN_HUNDREDTHS: u16 = 50;
const DEV_SPEED_MAX_HUNDREDTHS: u16 = 2_400;
const DEV_JUMP_MIN_HUNDREDTHS: u16 = 100;
const DEV_JUMP_MAX_HUNDREDTHS: u16 = 3_000;
const DEV_SPAWNED_NPC_CAP: usize = 64;
const DEV_SPAWNED_MONSTER_CAP: usize = 64;
/// Share of each DEV spawn cap one connection may hold (review #11), so one
/// client cannot use up the whole cap for everyone.
const DEV_SPAWNED_PER_CONNECTION_CAP: usize = 16;
/// Prevent rapid close/reopen churn without making one player's dialogue lock
/// the NPC for other players. The authoritative server runs at 30 Hz.
const DIALOGUE_REOPEN_COOLDOWN_TICKS: u64 = TICK_RATE_HZ as u64 / 2;
/// Transient N10 proof bootstrap documented by Welcome authoring. Phase 12 may
/// replace this integration seed with persisted character narrative data.
const WELCOME_NARRATIVE_INITIAL_FACTS: [(&str, bool); 3] = [
    ("welcome.workshop.package_needed", true),
    ("welcome.workshop.package_at_inn", true),
    ("welcome.workshop.package_delivered", false),
];

fn validate_dev_narrative_id(kind: &str, value: &str) -> Result<(), String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{kind} id must not be empty"));
    }
    if trimmed.len() > 160 {
        return Err(format!("{kind} id is too long"));
    }
    if trimmed != value {
        return Err(format!("{kind} id must not contain surrounding whitespace"));
    }
    Ok(())
}

fn live_basic_strike_id() -> ContentId {
    purgatory_common::ABILITY_BASIC_STRIKE
}

fn live_dash_id() -> ContentId {
    purgatory_common::ABILITY_MOVEMENT_DASH
}

fn dialogue_line(active: ActiveDialogue) -> ServerDialogueLine {
    ServerDialogueLine {
        session_id: active.session_id,
        target: super::snapshot::to_wire_id(active.target),
        npc_content_id: active.npc_content_id,
        beat_index: active.beat_index.raw(),
        // Protocol v25 carried line identity. Runtime progression is now
        // Beat-based; zero remains the compatible presentation anchor.
        line_index: 0,
    }
}

fn map_ability_reject(reason: AbilityRejectReason) -> AbilityCommandReject {
    match reason {
        AbilityRejectReason::InvalidDefinition => AbilityCommandReject::InvalidRequest,
        AbilityRejectReason::MissingActor => AbilityCommandReject::StateBlocked,
        AbilityRejectReason::MissingTarget => AbilityCommandReject::InvalidActivation,
        AbilityRejectReason::ActorDead => AbilityCommandReject::ActorDead,
        AbilityRejectReason::TargetDead => AbilityCommandReject::InvalidActivation,
        AbilityRejectReason::OutOfRange => AbilityCommandReject::InvalidActivation,
        AbilityRejectReason::OnCooldown => AbilityCommandReject::OnCooldown,
        AbilityRejectReason::Busy => AbilityCommandReject::Busy,
        AbilityRejectReason::RequiresGrounded => AbilityCommandReject::RequiresGrounded,
        AbilityRejectReason::Gate(_) => AbilityCommandReject::StateBlocked,
    }
}

/// Server-side transition input barrier. Not Phase 6F action-state.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum InputGate {
    #[default]
    Open,
    Locked {
        reason: InputGateReason,
        remaining_ticks: u16,
    },
}

impl InputGate {
    #[must_use]
    fn locked(reason: InputGateReason) -> Self {
        Self::Locked {
            reason,
            remaining_ticks: reason.lock_ticks(),
        }
    }

    #[must_use]
    fn is_locked(self) -> bool {
        matches!(self, Self::Locked { remaining_ticks, .. } if remaining_ticks > 0)
    }

    #[must_use]
    fn reason(self) -> Option<InputGateReason> {
        match self {
            Self::Open => None,
            Self::Locked { reason, .. } => Some(reason),
        }
    }

    fn tick(&mut self) {
        let Self::Locked {
            remaining_ticks, ..
        } = self
        else {
            return;
        };
        *remaining_ticks = remaining_ticks.saturating_sub(1);
        if *remaining_ticks == 0 {
            *self = Self::Open;
        }
    }
}

/// Per-session command queue and acknowledgement state.
pub struct SessionInput {
    pub input_epoch: u16,
    pub last_received_seq: Option<u32>,
    pub last_acknowledged_seq: Option<u32>,
    /// Unmatched Continuation steps. Saturates; never wraps.
    pub unmatched_continuation_ticks: u16,
    pub move_axis: MoveAxis,
    pub down_held: bool,
    queue: VecDeque<InputCommand>,
    pub late_collapse_count: u64,
    pub late_collapse_max_batch: u16,
    pub held_cancel_count: u64,
    gate: InputGate,
    ui_locked: bool,
}

impl Default for SessionInput {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionInput {
    #[must_use]
    pub fn new() -> Self {
        Self {
            input_epoch: 0,
            last_received_seq: None,
            last_acknowledged_seq: None,
            unmatched_continuation_ticks: 0,
            move_axis: MoveAxis::Neutral,
            down_held: false,
            queue: VecDeque::new(),
            late_collapse_count: 0,
            late_collapse_max_batch: 0,
            held_cancel_count: 0,
            gate: InputGate::Open,
            ui_locked: false,
        }
    }

    /// `u32` sequences do not wrap within an epoch. First Accept of an epoch
    /// must be sequence 1.
    #[must_use]
    pub fn classify(last: Option<u32>, next: u32) -> SeqDecision {
        match last {
            None if next == 1 => SeqDecision::Accept,
            None => SeqDecision::Gap,
            Some(prev) if next == prev => SeqDecision::Duplicate,
            Some(prev) if next > prev && next == prev.saturating_add(1) => SeqDecision::Accept,
            Some(prev) if next > prev => SeqDecision::Gap,
            Some(_) => SeqDecision::Stale,
        }
    }

    pub fn apply(&mut self, cmd: InputCommand) -> SeqDecision {
        if cmd.input_epoch < self.input_epoch {
            return SeqDecision::OldEpoch;
        }
        if cmd.input_epoch > self.input_epoch {
            return SeqDecision::Gap;
        }
        let decision = Self::classify(self.last_received_seq, cmd.sequence);
        if decision != SeqDecision::Accept {
            return decision;
        }
        if self.queue.len() >= SESSION_QUEUE_CAP {
            return SeqDecision::Overflow;
        }
        self.last_received_seq = Some(cmd.sequence);
        self.queue.push_back(cmd);
        decision
    }

    /// Idempotent barrier: idle held state, flush queue, cancel-ack through
    /// last received sequence without simulating those commands.
    pub fn held_cancel(&mut self) {
        self.queue.clear();
        self.move_axis = MoveAxis::Neutral;
        self.down_held = false;
        self.last_acknowledged_seq = self.last_received_seq;
        self.unmatched_continuation_ticks = 0;
        self.held_cancel_count = self.held_cancel_count.saturating_add(1);
    }

    /// Lifecycle rebase. `None` if epoch is `u16::MAX` (do not wrap to 0).
    pub fn bump_epoch(&mut self) -> Option<u16> {
        if self.input_epoch == u16::MAX {
            return None;
        }
        self.input_epoch = self.input_epoch.saturating_add(1);
        self.queue.clear();
        self.last_received_seq = None;
        self.last_acknowledged_seq = None;
        self.unmatched_continuation_ticks = 0;
        self.move_axis = MoveAxis::Neutral;
        self.down_held = false;
        self.gate = InputGate::Open;
        self.ui_locked = false;
        Some(self.input_epoch)
    }

    /// Neutralize held/queued movement and bar gameplay until the presentation
    /// FadeOut + min Hold window elapses (earliest honest FadeIn).
    pub fn lock_transition(&mut self, reason: InputGateReason) {
        self.queue.clear();
        self.move_axis = MoveAxis::Neutral;
        self.down_held = false;
        self.unmatched_continuation_ticks = 0;
        self.gate = InputGate::locked(reason);
    }

    #[must_use]
    pub fn input_gated(&self) -> bool {
        self.gate.is_locked()
    }

    #[must_use]
    pub fn input_gate_reason(&self) -> Option<InputGateReason> {
        self.gate.reason()
    }

    /// Dialogue/UI input lock. Unlike transition gates, this neutralizes new
    /// player intent without zeroing authoritative physics velocity.
    pub fn lock_ui(&mut self) {
        self.queue.clear();
        self.move_axis = MoveAxis::Neutral;
        self.down_held = false;
        self.last_acknowledged_seq = self.last_received_seq;
        self.unmatched_continuation_ticks = 0;
        self.ui_locked = true;
    }

    pub fn unlock_ui(&mut self) {
        self.queue.clear();
        self.move_axis = MoveAxis::Neutral;
        self.down_held = false;
        self.last_acknowledged_seq = self.last_received_seq;
        self.unmatched_continuation_ticks = 0;
        self.ui_locked = false;
    }

    #[must_use]
    #[cfg(test)]
    pub fn ui_locked(&self) -> bool {
        self.ui_locked
    }

    /// Ack queued commands as idle. Do not adopt their held movement.
    fn ack_queued_as_idle(&mut self) {
        while let Some(cmd) = self.queue.pop_front() {
            self.last_acknowledged_seq = Some(cmd.sequence);
        }
        self.move_axis = MoveAxis::Neutral;
        self.down_held = false;
        self.unmatched_continuation_ticks = 0;
    }

    /// Drop held movement without counting a client held-cancel.
    fn neutralize_held(&mut self) {
        self.ack_queued_as_idle();
    }

    /// One player simulation step's input. Does not run physics.
    #[must_use]
    pub fn take_for_tick(&mut self) -> PlayerInput {
        if self.ui_locked {
            self.ack_queued_as_idle();
            return PlayerInput::idle();
        }
        if self.gate.is_locked() {
            self.ack_queued_as_idle();
            self.gate.tick();
            return PlayerInput::idle();
        }
        if self.queue.is_empty() {
            self.unmatched_continuation_ticks = self.unmatched_continuation_ticks.saturating_add(1);
            return PlayerInput {
                move_axis: self.move_axis.to_i8(),
                jump_pressed: false,
                down_held: self.down_held,
            };
        }
        let debt = self.unmatched_continuation_ticks;
        if debt == 0 {
            let cmd = self.queue.pop_front().expect("queue non-empty");
            self.consume_one(cmd)
        } else {
            self.late_collapse(debt)
        }
    }

    fn consume_one(&mut self, cmd: InputCommand) -> PlayerInput {
        self.move_axis = cmd.move_axis;
        self.down_held = cmd.down_held;
        self.last_acknowledged_seq = Some(cmd.sequence);
        PlayerInput {
            move_axis: cmd.move_axis.to_i8(),
            jump_pressed: cmd.jump_pressed,
            down_held: cmd.down_held,
        }
    }

    fn late_collapse(&mut self, debt: u16) -> PlayerInput {
        let n = (debt as usize).min(self.queue.len());
        debug_assert!(n >= 1);
        let mut jump = false;
        let mut last = None;
        for _ in 0..n {
            let cmd = self.queue.pop_front().expect("prefix");
            jump |= cmd.jump_pressed;
            last = Some(cmd);
        }
        let cmd = last.expect("n >= 1");
        self.move_axis = cmd.move_axis;
        self.down_held = cmd.down_held;
        self.last_acknowledged_seq = Some(cmd.sequence);
        self.unmatched_continuation_ticks = debt.saturating_sub(n as u16);
        self.late_collapse_count = self.late_collapse_count.saturating_add(1);
        self.late_collapse_max_batch = self.late_collapse_max_batch.max(n as u16);
        PlayerInput {
            move_axis: cmd.move_axis.to_i8(),
            jump_pressed: jump,
            down_held: cmd.down_held,
        }
    }

    #[must_use]
    pub fn last_acknowledged(&self) -> u32 {
        self.last_acknowledged_seq.unwrap_or(0)
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn queued_len(&self) -> usize {
        self.queue.len()
    }
}

const OWNER_NOTICE_CAP: usize = 32;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum OwnerPrivateNotice {
    Item(ServerItem),
    Equipment(ServerEquipment),
    Interact(ServerInteract),
    ChannelChangeRejected(purgatory_protocol::ChangeChannelRejection),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChannelChangeSource {
    Production,
    Dev,
}

pub struct PlayerBinding {
    pub entity: EntityId,
    pub character_id: Option<CharacterId>,
    persistence_revision: u64,
    /// Revision last loaded at entry, returned by a durable command, or
    /// reported committed by the persistence worker. Queue acceptance does
    /// not change it.
    committed_revision: u64,
    /// Snapshots admitted to the worker and not yet reported. A revision here
    /// is not a database commit.
    snapshots: SnapshotAdmission,
    restore: RestoreIntent,
    /// Last health value written, or the value loaded at entry. Thousandths of a point.
    stored_health_milli: Option<u32>,
    health_revision: u64,
    pub input: SessionInput,
    replication: Option<ReplicationPipe>,
    interest: ObserverReplicationState,
    interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
    last_equipment_seq: Option<u32>,
    last_equipment_result: Option<ServerEquipment>,
    last_ability_seq: Option<u32>,
    last_ability_result: Option<ServerAbility>,
    pending_abilities: VecDeque<AbilityActivateRequest>,
    last_pickup_seq: Option<u32>,
    last_pickup_result: Option<ServerItem>,
    last_drop_seq: Option<u32>,
    last_drop_result: Option<ServerItem>,
    /// Latest owner-private inventory baseline failed to enter the interact channel.
    inventory_sync_pending: bool,
    /// Latest owner-private ability-grant baseline failed to enter the interact channel.
    ability_grants_sync_pending: bool,
    /// Undelivered owner-private outcomes, oldest first. Bounded and session-local.
    pending_owner_notices: VecDeque<OwnerPrivateNotice>,
    /// One bounded recovery slot for an outcome that arrived while the queue was full.
    overflow_owner_notice: Option<OwnerPrivateNotice>,
    /// The session cannot present owner-private delivery as synchronized.
    owner_delivery_overflowed: bool,
    dialogue_reopen_after_tick: u64,
    authority: Option<purgatory_persistence::LeaseAuthority>,
    /// Local character-lease deadline. `None` is file mode, which has no lease.
    lease_deadline: Option<super::lease_clock::LocalLeaseDeadline>,
    authority_lost: bool,
    /// A committed command could not be applied. Player control stays stopped
    /// until that character is restored or the session is stopped.
    reconcile_required: bool,
    /// The latest durable reply was lost, so the database may already differ
    /// from `World`. Player control stays stopped until that same command key
    /// returns a definite result. A command that is still in flight does not
    /// set this.
    commit_uncertain: bool,
    pending_durable: u32,
    detach_when_idle: bool,
    /// A same-process reconnect took this character's handoff snapshot and is
    /// saving it (Phase 0, F5). Player control and new durable commands stop
    /// until the save settles; a failed save thaws the binding.
    reconnect_frozen: bool,
}

/// One character's snapshot handoffs that the worker has not reported yet.
///
/// Ordering rule: `committed_revision` advances when a snapshot report says
/// that revision committed, or when a durable command result is adopted.
/// Accepted and deferred handoffs do not advance it. A failed report does
/// not advance it. A drop, pickup, equip, or dialogue command is held while
/// a queued or deferred revision is still above `committed_revision`, then
/// rewritten to the adopted revision before it is submitted. Once submitted,
/// the command keeps its identity, expected revisions, and payload, including
/// across an unknown-outcome retry. A later snapshot at or below that command
/// result is overtaken and does not move `committed_revision` again.
struct SnapshotAdmission {
    queued: VecDeque<u64>,
    deferred: Option<u64>,
}

struct PickupCommit {
    item: purgatory_common::ItemInstanceId,
    slot: u16,
    durable: bool,
    definition: ContentId,
    quantity: u32,
    stack_limit: u32,
}

enum InFlight {
    Drop,
    Pickup,
    Equipment,
}

fn effect_connection(effect: &super::durable_play::DurableEffect) -> Option<ConnectionId> {
    match effect {
        super::durable_play::DurableEffect::RetireGround { .. } => None,
        super::durable_play::DurableEffect::Drop { connection_id, .. }
        | super::durable_play::DurableEffect::Pickup { connection_id, .. }
        | super::durable_play::DurableEffect::Equip { connection_id, .. }
        | super::durable_play::DurableEffect::Unequip { connection_id, .. }
        | super::durable_play::DurableEffect::Dialogue { connection_id, .. }
        | super::durable_play::DurableEffect::Heard { connection_id, .. } => Some(*connection_id),
    }
}

struct DurablePending {
    command: purgatory_persistence::DurableCommand,
    lease: Option<purgatory_persistence::LeaseAuthority>,
    effect: super::durable_play::DurableEffect,
    reserved: Vec<purgatory_common::ItemInstanceId>,
    /// Set when the command is handed to the persistence worker. A submitted
    /// command keeps the identity, expected revisions, and payload it carried.
    submitted: bool,
}

struct ReconcileJob {
    connection_id: ConnectionId,
    character_id: CharacterId,
    revision: u64,
}

/// SplitMix64. Seeded once when the owner is created, never from the tick.
struct LootRng {
    state: u64,
}

impl LootRng {
    fn from_entropy() -> Self {
        Self::from_seed(loot_entropy())
    }

    fn from_seed(seed: u64) -> Self {
        Self { state: seed | 1 }
    }

    fn next_u32(&mut self) -> u32 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^= z >> 31;
        (z >> 32) as u32
    }
}

fn loot_entropy() -> u64 {
    use std::sync::atomic::{AtomicU64, Ordering};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let step = COUNTER.fetch_add(1, Ordering::Relaxed);
    let local = 0u8;
    let address = &local as *const u8 as u64;
    let tick = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_nanos() as u64)
        .unwrap_or(0);
    address
        ^ tick.rotate_left(17)
        ^ u64::from(std::process::id()).wrapping_mul(0x9E37)
        ^ step.wrapping_mul(0xBF58_476D_1CE4_E5B9)
}

/// Simulation-thread owner of `World` and `ConnectionId → EntityId`.
pub struct GameplayOwner {
    world: World,
    registry: ContentRegistry,
    dialogues: DialogueRuntime,
    narrative: NarrativeRuntime,
    bindings: HashMap<ConnectionId, PlayerBinding>,
    channel_capacity: usize,
    occupancy: HashMap<CharacterId, ConnectionId>,
    /// Set by a channel-generation stop. A binding created afterward must not
    /// enter `World`; the stop may already have been drained.
    admission_stopped: bool,
    /// Local channel-generation deadline. `None` means this process has no
    /// claimed channel, including file mode.
    channel_deadline: Option<super::lease_clock::LocalLeaseDeadline>,
    persist: Option<PersistenceHandle>,
    ticks: u64,
    pub input_received: u64,
    pub input_accepted: u64,
    pub input_duplicate: u64,
    pub input_stale: u64,
    pub input_queue_overflow: u64,
    pub snapshots_built: u64,
    pub snapshot_build_count: u64,
    pub snapshot_sequence: u32,
    pub last_snapshot_entities: u16,
    pub snapshot_send_failed: u64,
    pub player_entity_spawned: u64,
    pub player_entity_despawned: u64,
    pub duplicate_session_detected: u64,
    pub session_queue_max: u64,
    pub snapshot_build_time_max_us: u64,
    pub aoi_enters: u64,
    pub aoi_leaves: u64,
    pub aoi_updates: u64,
    pub aoi_churn_reentry: u64,
    pub aoi_update_bytes: u64,
    pub oldest_pending_ticks: u64,
    pub max_deferred_ticks: u64,
    pub replication_queue_depth_max: u64,
    pub command_rejects_gate: u64,
    pub command_rejects_other: u64,
    pub observer_pending_updates: u64,
    pub observer_pending_enters: u64,
    pub cadence_deferred_updates: u64,
    pub writer_queue_push_fail_total: u64,
    /// Cumulative micros spent in persist try_save during the current tick window.
    persist_enqueue_us: u64,
    placement: LoadPlacement,
    trace_relevance: bool,
    trace_snapshot: bool,
    runtime_probe: RuntimeProbe,
    /// Bounded bookkeeping for transient NPCs created by the DEV overlay.
    /// `World` owns the entities; this list only enforces the tool cap.
    dev_spawned_npcs: Vec<EntityId>,
    dev_spawned_monsters: Vec<EntityId>,
    /// Which connection asked for each DEV spawn, for the per-connection cap.
    dev_spawn_requester: HashMap<EntityId, ConnectionId>,
    load_pressure: super::load_pressure::LoadPressure,
    /// Shared entity → Known-observer reverse index (6G.7B).
    interest_fanout: InterestFanoutIndex,
    replication_fanout_accounting: ReplicationFanoutAccounting,
    replication_policy_mode: PolicyMode,
    population_class: PopulationClass,
    last_observer_bytes: HashMap<ConnectionId, u32>,
    tick_overrun_hint: bool,
    pressure: Option<std::sync::Arc<super::network_pressure::NetworkPressureBook>>,
    durable_tokens: u64,
    durable_outbound: Vec<u64>,
    durable_pending: HashMap<u64, DurablePending>,
    /// Same-key retry is not due before this instant. An unknown commit stays
    /// reserved until that retry returns a definite result.
    durable_retry_at: HashMap<u64, std::time::Instant>,
    reconcile_outbound: Vec<ReconcileJob>,
    reconcile_reserved: HashMap<ConnectionId, Vec<purgatory_common::ItemInstanceId>>,
    reconcile_effects: HashMap<ConnectionId, super::durable_play::DurableEffect>,
    reserved_items: HashSet<purgatory_common::ItemInstanceId>,
    durable_items: HashSet<purgatory_common::ItemInstanceId>,
    /// Ids reserved by PostgreSQL and not yet shown in `World`.
    id_pool: VecDeque<purgatory_common::ItemInstanceId>,
    id_replenish_inflight: bool,
    /// File mode has no durable allocator. Stop asking after that refusal.
    id_reserve_unavailable: bool,
    /// Visible ids that are reserved but not yet a database row.
    reserved_visible: HashSet<purgatory_common::ItemInstanceId>,
    /// Times the network loop asked for a new id range. `simulate_tick` must
    /// leave this at zero.
    #[cfg(test)]
    id_reserve_requests: u32,
    /// Time the claimed channel has been running. Tests advance it directly.
    ground_elapsed: Duration,
    live_ground: HashMap<purgatory_common::ItemInstanceId, LiveGround>,
    /// One entry per item, ordered by due time. Removal is one map operation.
    ground_expiry: BTreeMap<(Duration, u64), ()>,
    /// Due items whose pickup is still waiting on the persistence worker.
    /// A wake inspects only a bounded prefix of this queue.
    ground_deferred: VecDeque<purgatory_common::ItemInstanceId>,
    ground_deferred_member: HashSet<purgatory_common::ItemInstanceId>,
    /// Items inspected by the latest ground wake. Tests use this as the
    /// representative cost of `promote_due_ground`.
    #[cfg_attr(not(test), allow(dead_code))]
    ground_wake_ops: u32,
    /// Map entries removed by the latest `forget_ground_item`.
    #[cfg_attr(not(test), allow(dead_code))]
    ground_remove_ops: u32,
    /// Rolled drops still waiting for a reserved id. Already manifested rows are gone.
    pending_loot: VecDeque<PendingMonsterLoot>,
    closed_loot_addresses: HashSet<WorldAddress>,
    loot_rng: LootRng,
    #[cfg(test)]
    monster_drop_overrides: HashMap<ContentId, Vec<purgatory_content::MonsterDropEntry>>,
    loot_manifested: u64,
    loot_allocation_deferred: u64,
    loot_abandoned: u64,
    /// Per-connection input mailboxes (Phase 1, review M6), drained after the
    /// shared input queue in connection-id order. A mailbox goes away when
    /// its connection drops the last sender.
    input_mailboxes: BTreeMap<ConnectionId, tokio::sync::mpsc::Receiver<InputUpdate>>,
    /// Deepest input queue (the shared queue or any one connection's
    /// mailbox) found at the start of the last [`Self::drain`]. Feeds the
    /// `input_queue_current` / `input_queue_max` stats, which before Phase 1's
    /// review fixes saw only the shared queue and so read 0 once input moved
    /// to per-connection mailboxes.
    input_depth_at_drain: u64,
    /// Results the client waits for (pickup, inventory, equipment, ability,
    /// interact, dialogue) that found the connection's interact channel full
    /// and were dropped. Atomic so the `&self` send helpers can count.
    interact_results_dropped: AtomicU64,
    /// Presentation one-shots not queued because the connection already held
    /// its share of them (see [`ONESHOT_QUEUE_BUDGET`]), or the channel was full.
    oneshots_dropped: AtomicU64,
}

/// Most presentation one-shots that may wait in one connection's interact
/// channel at once. The channel holds 16 messages shared with the results the
/// client waits for; a one-shot is cosmetic and short-lived, so it may use only
/// this many slots and is dropped (and counted) beyond that. A burst of them
/// can then never fill the channel and displace a pickup or dialogue result.
const ONESHOT_QUEUE_BUDGET: usize = 4;

/// Ordinary ground stays visible for 200 seconds. Monster loot is exclusive to
/// the killer until 40 seconds have elapsed.
const GROUND_EXCLUSIVE_WINDOW: Duration = Duration::from_secs(40);
const GROUND_LIFETIME: Duration = Duration::from_secs(200);
/// Database retires and local despawns started from one wake.
const GROUND_RETIRE_BATCH: usize = 8;
/// Unmanifested drop plans kept from one channel. A full queue abandons the new plan.
const MAX_PENDING_MONSTER_LOOT: usize = 32;
/// Ids requested from PostgreSQL when the local pool runs low.
pub(crate) const ID_RESERVE_BATCH: u32 = 32;
const ID_RESERVE_LOW_WATER: usize = 8;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum GroundOrigin {
    PlayerDrop,
    MonsterLoot { killer: CharacterId },
}

/// Drops from one death that do not yet have a reserved id.
struct PendingMonsterLoot {
    killer: CharacterId,
    address: WorldAddress,
    position: [f32; 2],
    remaining: Vec<purgatory_content::RolledMonsterDrop>,
}

#[derive(Clone, Copy, Debug)]
struct LiveGround {
    visible_at: Duration,
    expires_at: Duration,
    origin: GroundOrigin,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum LoadPlacement {
    Cluster,
    /// Pack every spawn inside a small shared AOI (mutual relevance hotspot).
    Hotspot,
    Spread,
    MultiMap,
}

/// Opt-in DEV demonstration of scheduler/spawn. Off unless `PURGATORY_RUNTIME_PROBE=1`.
struct RuntimeProbe {
    enabled: bool,
    armed: bool,
}

impl RuntimeProbe {
    fn from_env() -> Self {
        let enabled = matches!(
            std::env::var("PURGATORY_RUNTIME_PROBE")
                .unwrap_or_default()
                .to_ascii_lowercase()
                .as_str(),
            "1" | "true" | "yes" | "on"
        );
        Self {
            enabled,
            armed: false,
        }
    }
}

fn load_placement_from_env() -> LoadPlacement {
    match std::env::var("PURGATORY_LOAD_PLACEMENT")
        .unwrap_or_default()
        .to_ascii_lowercase()
        .as_str()
    {
        "hotspot" => LoadPlacement::Hotspot,
        "spread" => LoadPlacement::Spread,
        "maps" | "multimap" => LoadPlacement::MultiMap,
        _ => LoadPlacement::Cluster,
    }
}

/// The old connection's event sender, returned by a reconnect when its queue
/// was full and the supersede message could not be queued. The caller delivers
/// [`superseded_disconnect`] through it with an awaited send.
pub type UndeliveredSupersede = Option<tokio::sync::mpsc::Sender<ServerControl>>;

/// What the old connection of a same-process reconnect is told before it closes.
pub fn superseded_disconnect() -> ServerControl {
    ServerControl::Disconnect(purgatory_protocol::DisconnectReason::new(
        purgatory_protocol::DisconnectReasonCode::AlreadyConnected,
        "superseded",
    ))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EnterError {
    ChannelFull,
    Occupied,
    RestoreFailed,
    SpawnFailed,
    Pending,
    /// Channel admission was already stopped before this entry ran.
    AuthorityLost,
}

pub enum LifecycleCmd {
    /// Hand the owner this connection's input mailbox (Phase 1, review M6).
    /// Sent before any input, on the same FIFO as Attach and Enter.
    BindInput {
        connection_id: ConnectionId,
        input: tokio::sync::mpsc::Receiver<InputUpdate>,
    },
    Attach {
        connection_id: ConnectionId,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
    },
    #[allow(dead_code)]
    Enter {
        connection_id: ConnectionId,
        character: PersistentCharacter,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
        reply: tokio::sync::oneshot::Sender<Result<(), EnterError>>,
    },
    #[allow(dead_code)]
    SetAuthority {
        connection_id: ConnectionId,
        authority: purgatory_persistence::LeaseAuthority,
    },
    LoseAuthority {
        connection_id: ConnectionId,
    },
    FreezeForReconnect {
        character_id: CharacterId,
        reply: tokio::sync::oneshot::Sender<
            Result<
                (
                    ConnectionId,
                    purgatory_persistence::LeaseAuthority,
                    PersistentCharacterSnapshot,
                ),
                EnterError,
            >,
        >,
    },
    CompleteReconnectStop {
        connection_id: ConnectionId,
        saved: bool,
        reply: tokio::sync::oneshot::Sender<Result<UndeliveredSupersede, EnterError>>,
    },
    FreezeForTransfer {
        connection_id: ConnectionId,
        reply: tokio::sync::oneshot::Sender<
            Result<
                (
                    purgatory_persistence::LeaseAuthority,
                    PersistentCharacterSnapshot,
                ),
                EnterError,
            >,
        >,
    },
    CompleteTransferStop {
        connection_id: ConnectionId,
        moved: bool,
        saved_revision: Option<u64>,
        reply: tokio::sync::oneshot::Sender<Result<(), EnterError>>,
    },
    PrepareLogout {
        connection_id: ConnectionId,
        reply: tokio::sync::oneshot::Sender<
            Result<
                Option<(
                    purgatory_persistence::LeaseAuthority,
                    PersistentCharacterSnapshot,
                )>,
                EnterError,
            >,
        >,
    },
    /// Capture leased logout state without removing the runtime entity.
    StageLogoutHandoff {
        connection_id: ConnectionId,
        reply: tokio::sync::oneshot::Sender<
            Result<
                Option<(
                    purgatory_persistence::LeaseAuthority,
                    PersistentCharacterSnapshot,
                )>,
                EnterError,
            >,
        >,
    },
    /// Remove a previously staged logout character after pending handoff reserve.
    ConfirmStagedLogout {
        connection_id: ConnectionId,
        reply: tokio::sync::oneshot::Sender<Result<(), EnterError>>,
    },
    EnterRestored {
        connection_id: ConnectionId,
        owned: purgatory_persistence::OwnedRestore,
        runtime_channel: ChannelId,
        authority: Option<purgatory_persistence::LeaseAuthority>,
        lease_deadline: Option<super::lease_clock::LocalLeaseDeadline>,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
        reply: tokio::sync::oneshot::Sender<Result<(), EnterError>>,
    },
    NoteLeaseDeadline {
        connection_id: ConnectionId,
        deadline: super::lease_clock::LocalLeaseDeadline,
    },
    NoteChannelDeadline {
        deadline: super::lease_clock::LocalLeaseDeadline,
    },
    InstallReservedIds {
        ids: Result<Vec<purgatory_common::ItemInstanceId>, purgatory_persistence::PersistError>,
    },
    #[allow(dead_code)]
    BeginDurable {
        connection_id: ConnectionId,
        reply: tokio::sync::oneshot::Sender<bool>,
    },
    #[allow(dead_code)]
    FinishDurable {
        connection_id: ConnectionId,
        revision: u64,
    },
    LoseAllAuthority,
    AbandonAdmission {
        connection_id: ConnectionId,
        reply: tokio::sync::oneshot::Sender<()>,
    },
    Detach {
        connection_id: ConnectionId,
    },
    SettleDurable {
        token: u64,
        result: Result<
            purgatory_persistence::DurableCommandResult,
            purgatory_persistence::PersistError,
        >,
    },
    ReconcileDurable {
        connection_id: ConnectionId,
        revision: u64,
        restore: Result<purgatory_persistence::OwnedRestore, purgatory_persistence::PersistError>,
    },
}

#[derive(Clone, Debug)]
pub enum DevNarrativeCommand {
    SetFact { fact_id: String, value: bool },
    ClearFact { fact_id: String },
    MarkNpcMet { npc_authored_id: String },
    Reset,
}

pub enum InputUpdate {
    Command {
        connection_id: ConnectionId,
        command: InputCommand,
    },
    HeldCancel {
        connection_id: ConnectionId,
    },
    InteractOpen {
        connection_id: ConnectionId,
        target: WireEntityId,
    },
    InteractClose {
        connection_id: ConnectionId,
        session_id: u32,
    },
    DialogueAdvance {
        connection_id: ConnectionId,
        request: DialogueAdvance,
    },
    DialogueChoose {
        connection_id: ConnectionId,
        request: DialogueChoose,
    },
    PortalActivate {
        connection_id: ConnectionId,
        target: WireEntityId,
    },
    DevTransition {
        connection_id: ConnectionId,
        map_authored: String,
        portal_id: Option<String>,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    DevSetChannel {
        connection_id: ConnectionId,
        channel: u32,
    },
    ChangeChannel {
        connection_id: ConnectionId,
        channel: u32,
    },
    DevSetSpeed {
        connection_id: ConnectionId,
        speed: Option<u16>,
    },
    DevSetJump {
        connection_id: ConnectionId,
        jump: Option<u16>,
    },
    DevSpawnNpc {
        connection_id: ConnectionId,
        npc_content_id: ContentId,
    },
    DevSpawnMonster {
        connection_id: ConnectionId,
        monster_content_id: ContentId,
    },
    DevSpawnItem {
        connection_id: ConnectionId,
        item_content_id: ContentId,
        quantity: u32,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    DevNarrative {
        connection_id: ConnectionId,
        command: DevNarrativeCommand,
        reply: tokio::sync::oneshot::Sender<Result<(), String>>,
    },
    Equip {
        connection_id: ConnectionId,
        request: EquipRequest,
    },
    Unequip {
        connection_id: ConnectionId,
        request: UnequipRequest,
    },
    DevPresentationOneShot {
        connection_id: ConnectionId,
        kind: u8,
    },
    DevResetPlayer {
        connection_id: ConnectionId,
    },
    Respawn {
        connection_id: ConnectionId,
    },
    AbilityActivate {
        connection_id: ConnectionId,
        request: AbilityActivateRequest,
    },
    /// Rate-limiter dropped the activate before gameplay saw it. The gameplay
    /// owner still answers so a consecutive drop consumes the seq (#149)
    /// without replacing an older command's cached result.
    AbilityActivateDropped {
        connection_id: ConnectionId,
        seq: u32,
    },
    Pickup {
        connection_id: ConnectionId,
        request: PickupRequest,
    },
    Drop {
        connection_id: ConnectionId,
        request: DropRequest,
    },
}

/// Cloneable senders. Connection tasks only `try_send`; they never lock World.
#[derive(Clone)]
pub struct GameplayTx {
    pub lifecycle: tokio::sync::mpsc::Sender<LifecycleCmd>,
    pub input: tokio::sync::mpsc::Sender<InputUpdate>,
}

/// Capacity of one connection's input mailbox (Phase 1, review M6). The
/// owner drains every mailbox each tick, so a client within its input rate
/// limit never fills it unless the tick stalls.
pub const CONNECTION_INPUT_MAILBOX_CAP: usize = 64;

impl GameplayTx {
    /// Bind a fresh input mailbox for `connection_id` and return senders that
    /// route this connection's input there instead of the shared queue.
    /// `None` when the owner is gone.
    pub async fn with_connection_mailbox(&self, connection_id: ConnectionId) -> Option<Self> {
        let (input, rx) = tokio::sync::mpsc::channel(CONNECTION_INPUT_MAILBOX_CAP);
        self.lifecycle
            .send(LifecycleCmd::BindInput {
                connection_id,
                input: rx,
            })
            .await
            .ok()?;
        Some(Self {
            lifecycle: self.lifecycle.clone(),
            input,
        })
    }

    #[allow(dead_code)]
    pub fn attach(&self, connection_id: ConnectionId) {
        self.attach_with_snapshots(connection_id, None, None);
    }

    pub fn attach_with_snapshots(
        &self,
        connection_id: ConnectionId,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
    ) -> bool {
        self.lifecycle
            .try_send(LifecycleCmd::Attach {
                connection_id,
                replication,
                interact,
            })
            .is_ok()
    }

    /// Await backpressure so occupancy is released even if the lifecycle
    /// channel is full. Used on the live session teardown path.
    pub async fn send_detach(&self, connection_id: ConnectionId) -> bool {
        self.lifecycle
            .send(LifecycleCmd::Detach { connection_id })
            .await
            .is_ok()
    }

    /// Non-blocking detach for Drop guards. Idempotent in [`GameplayOwner::detach`].
    pub fn try_detach(&self, connection_id: ConnectionId) -> bool {
        self.lifecycle
            .try_send(LifecycleCmd::Detach { connection_id })
            .is_ok()
    }

    #[allow(dead_code)]
    pub async fn enter(
        &self,
        connection_id: ConnectionId,
        character: PersistentCharacter,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
    ) -> Result<Result<(), EnterError>, ()> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::Enter {
                connection_id,
                character,
                replication,
                interact,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    #[allow(clippy::too_many_arguments)]
    pub async fn enter_restored(
        &self,
        connection_id: ConnectionId,
        owned: purgatory_persistence::OwnedRestore,
        runtime_channel: ChannelId,
        authority: Option<purgatory_persistence::LeaseAuthority>,
        lease_deadline: Option<super::lease_clock::LocalLeaseDeadline>,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
    ) -> Result<Result<(), EnterError>, ()> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::EnterRestored {
                connection_id,
                owned,
                runtime_channel,
                authority,
                lease_deadline,
                replication,
                interact,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    pub fn try_note_lease_deadline(
        &self,
        connection_id: ConnectionId,
        deadline: super::lease_clock::LocalLeaseDeadline,
    ) -> bool {
        self.lifecycle
            .try_send(LifecycleCmd::NoteLeaseDeadline {
                connection_id,
                deadline,
            })
            .is_ok()
    }

    pub fn try_note_channel_deadline(
        &self,
        deadline: super::lease_clock::LocalLeaseDeadline,
    ) -> bool {
        self.lifecycle
            .try_send(LifecycleCmd::NoteChannelDeadline { deadline })
            .is_ok()
    }

    /// Remove a character that entered after its authority had already ended.
    /// Nothing is saved.
    pub async fn abandon_admission(&self, connection_id: ConnectionId) -> Result<(), ()> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::AbandonAdmission {
                connection_id,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    pub async fn freeze_for_reconnect(
        &self,
        character_id: CharacterId,
    ) -> Result<
        Result<
            (
                ConnectionId,
                purgatory_persistence::LeaseAuthority,
                PersistentCharacterSnapshot,
            ),
            EnterError,
        >,
        (),
    > {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::FreezeForReconnect {
                character_id,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    /// Non-blocking thaw for Drop guards: queue `CompleteReconnectStop` with
    /// `saved: false` and no reply. Idempotent in the owner: a binding that is
    /// gone or no longer frozen answers `Occupied`, which nobody reads.
    pub fn try_thaw_reconnect(&self, connection_id: ConnectionId) -> bool {
        let (reply, _unread) = tokio::sync::oneshot::channel();
        self.lifecycle
            .try_send(LifecycleCmd::CompleteReconnectStop {
                connection_id,
                saved: false,
                reply,
            })
            .is_ok()
    }

    /// Awaited form of [`Self::try_thaw_reconnect`], for when the lifecycle
    /// queue was full.
    pub async fn send_thaw_reconnect(&self, connection_id: ConnectionId) -> bool {
        let (reply, _unread) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::CompleteReconnectStop {
                connection_id,
                saved: false,
                reply,
            })
            .await
            .is_ok()
    }

    pub async fn complete_reconnect_stop(
        &self,
        connection_id: ConnectionId,
        saved: bool,
    ) -> Result<Result<UndeliveredSupersede, EnterError>, ()> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::CompleteReconnectStop {
                connection_id,
                saved,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    /// Channel change, first half (ADR-0081): freeze this connection's
    /// character and take its handoff snapshot.
    pub async fn freeze_for_transfer(
        &self,
        connection_id: ConnectionId,
    ) -> Result<
        Result<
            (
                purgatory_persistence::LeaseAuthority,
                PersistentCharacterSnapshot,
            ),
            EnterError,
        >,
        (),
    > {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::FreezeForTransfer {
                connection_id,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    /// Channel change, second half: remove the character without a save
    /// (`moved`) or thaw it, adopting `saved_revision` when the handoff save
    /// committed.
    pub async fn complete_transfer_stop(
        &self,
        connection_id: ConnectionId,
        moved: bool,
        saved_revision: Option<u64>,
    ) -> Result<Result<(), EnterError>, ()> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::CompleteTransferStop {
                connection_id,
                moved,
                saved_revision,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    pub async fn prepare_logout(
        &self,
        connection_id: ConnectionId,
    ) -> Result<
        Result<
            Option<(
                purgatory_persistence::LeaseAuthority,
                PersistentCharacterSnapshot,
            )>,
            EnterError,
        >,
        (),
    > {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::PrepareLogout {
                connection_id,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    pub async fn stage_logout_handoff(
        &self,
        connection_id: ConnectionId,
    ) -> Result<
        Result<
            Option<(
                purgatory_persistence::LeaseAuthority,
                PersistentCharacterSnapshot,
            )>,
            EnterError,
        >,
        (),
    > {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::StageLogoutHandoff {
                connection_id,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    pub async fn confirm_staged_logout(
        &self,
        connection_id: ConnectionId,
    ) -> Result<Result<(), EnterError>, ()> {
        let (reply, rx) = tokio::sync::oneshot::channel();
        self.lifecycle
            .send(LifecycleCmd::ConfirmStagedLogout {
                connection_id,
                reply,
            })
            .await
            .map_err(|_| ())?;
        rx.await.map_err(|_| ())
    }

    pub async fn lose_authority(&self, connection_id: ConnectionId) -> bool {
        self.lifecycle
            .send(LifecycleCmd::LoseAuthority { connection_id })
            .await
            .is_ok()
    }

    pub async fn lose_all_authority(&self) -> bool {
        self.lifecycle
            .send(LifecycleCmd::LoseAllAuthority)
            .await
            .is_ok()
    }

    /// Non-blocking probe (tests / diagnostics). Production goes through
    /// `handshake::hand_off_input` on the connection's own mailbox.
    #[allow(dead_code)]
    pub fn try_input(&self, connection_id: ConnectionId, command: InputCommand) -> bool {
        self.input
            .try_send(InputUpdate::Command {
                connection_id,
                command,
            })
            .is_ok()
    }

    #[allow(dead_code)]
    pub fn try_held_cancel(&self, connection_id: ConnectionId) -> bool {
        self.input
            .try_send(InputUpdate::HeldCancel { connection_id })
            .is_ok()
    }

    // Authoritative gameplay input must not be silently discarded: sequences
    // are contiguous and `jump_pressed` is an edge. The connection task hands
    // every control-stream update (input, interact, dialogue, equipment,
    // abilities, dev commands) to its own mailbox with `try_send` and, when
    // that mailbox is full, keeps the update and pauses its control reader
    // instead of dropping it or awaiting inside its select loop (Phase 1,
    // review M6; `handshake::hand_off_input`). The `send_*` methods below are
    // for the DEV_ADMIN listener, which has no connection mailbox.

    pub async fn send_dev_set_channel(&self, connection_id: ConnectionId, channel: u32) -> bool {
        self.input
            .send(InputUpdate::DevSetChannel {
                connection_id,
                channel,
            })
            .await
            .is_ok()
    }

    pub async fn send_dev_spawn_npc(
        &self,
        connection_id: ConnectionId,
        npc_content_id: ContentId,
    ) -> bool {
        self.input
            .send(InputUpdate::DevSpawnNpc {
                connection_id,
                npc_content_id,
            })
            .await
            .is_ok()
    }

    pub async fn send_dev_spawn_monster(
        &self,
        connection_id: ConnectionId,
        monster_content_id: ContentId,
    ) -> bool {
        self.input
            .send(InputUpdate::DevSpawnMonster {
                connection_id,
                monster_content_id,
            })
            .await
            .is_ok()
    }

    pub async fn send_dev_spawn_item(
        &self,
        connection_id: ConnectionId,
        item_content_id: ContentId,
        quantity: u32,
    ) -> Result<(), String> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.input
            .try_send(InputUpdate::DevSpawnItem {
                connection_id,
                item_content_id,
                quantity,
                reply,
            })
            .map_err(|error| match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) => {
                    "gameplay command queue full".to_string()
                }
                tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                    "gameplay command queue closed".to_string()
                }
            })?;
        result
            .await
            .map_err(|_| "gameplay owner dropped command reply".to_string())?
    }

    pub async fn send_dev_narrative(
        &self,
        connection_id: ConnectionId,
        command: DevNarrativeCommand,
    ) -> Result<(), String> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.input
            .try_send(InputUpdate::DevNarrative {
                connection_id,
                command,
                reply,
            })
            .map_err(|error| match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) => {
                    "gameplay command queue full".to_string()
                }
                tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                    "gameplay command queue closed".to_string()
                }
            })?;
        result
            .await
            .map_err(|_| "gameplay owner dropped command reply".to_string())?
    }

    pub async fn send_dev_reset_player(&self, connection_id: ConnectionId) -> bool {
        self.input
            .send(InputUpdate::DevResetPlayer { connection_id })
            .await
            .is_ok()
    }

    pub async fn send_dev_transition(
        &self,
        connection_id: ConnectionId,
        map_authored: String,
        portal_id: Option<String>,
    ) -> Result<(), String> {
        let (reply, result) = tokio::sync::oneshot::channel();
        self.input
            .try_send(InputUpdate::DevTransition {
                connection_id,
                map_authored,
                portal_id,
                reply,
            })
            .map_err(|error| match error {
                tokio::sync::mpsc::error::TrySendError::Full(_) => {
                    "gameplay command queue full".to_string()
                }
                tokio::sync::mpsc::error::TrySendError::Closed(_) => {
                    "gameplay command queue closed".to_string()
                }
            })?;
        result
            .await
            .map_err(|_| "gameplay owner dropped command reply".to_string())?
    }
}

const LIFECYCLE_CAP: usize = 64;
const INPUT_CAP: usize = 128;

#[must_use]
#[allow(dead_code)]
pub const fn lifecycle_cap() -> usize {
    LIFECYCLE_CAP
}

#[must_use]
#[allow(dead_code)]
pub const fn input_cap() -> usize {
    INPUT_CAP
}

/// Create gameplay channels sized for the active server config.
#[must_use]
pub fn gameplay_channels(
    lifecycle_cap: usize,
    input_cap: usize,
) -> (
    GameplayTx,
    tokio::sync::mpsc::Receiver<LifecycleCmd>,
    tokio::sync::mpsc::Receiver<InputUpdate>,
) {
    let (life_tx, life_rx) = tokio::sync::mpsc::channel(lifecycle_cap.max(1));
    let (input_tx, input_rx) = tokio::sync::mpsc::channel(input_cap.max(1));
    (
        GameplayTx {
            lifecycle: life_tx,
            input: input_tx,
        },
        life_rx,
        input_rx,
    )
}

impl GameplayOwner {
    /// Content-backed MAP1 + MAP2; runtime still supports lazy ensure/destroy.
    #[must_use]
    pub fn new() -> Self {
        let registry =
            load_registry(&default_content_root(), LoadMode::Full).unwrap_or_else(|err| {
                panic!("PURGATORY server content invalid:\n{err}");
            });
        Self::with_registry(registry)
    }

    #[must_use]
    pub fn with_registry(registry: ContentRegistry) -> Self {
        let mut world = World::with_item_mint_epoch(super::item_mint_epoch());
        instantiate_startup_maps(&mut world, &registry);
        #[cfg(test)]
        install_map1_test_interaction_fixtures(&mut world, &registry);
        log_dev_interaction_fixtures(&world);
        Self {
            world,
            registry,
            dialogues: DialogueRuntime::default(),
            narrative: NarrativeRuntime::default(),
            bindings: HashMap::new(),
            channel_capacity: usize::MAX,
            occupancy: HashMap::new(),
            admission_stopped: false,
            channel_deadline: None,
            persist: None,
            ticks: 0,
            input_received: 0,
            input_accepted: 0,
            input_duplicate: 0,
            input_stale: 0,
            input_queue_overflow: 0,
            snapshots_built: 0,
            snapshot_build_count: 0,
            snapshot_sequence: 0,
            last_snapshot_entities: 0,
            snapshot_send_failed: 0,
            player_entity_spawned: 0,
            player_entity_despawned: 0,
            duplicate_session_detected: 0,
            session_queue_max: 0,
            snapshot_build_time_max_us: 0,
            aoi_enters: 0,
            aoi_leaves: 0,
            aoi_updates: 0,
            aoi_churn_reentry: 0,
            aoi_update_bytes: 0,
            oldest_pending_ticks: 0,
            max_deferred_ticks: 0,
            replication_queue_depth_max: 0,
            command_rejects_gate: 0,
            command_rejects_other: 0,
            observer_pending_updates: 0,
            observer_pending_enters: 0,
            cadence_deferred_updates: 0,
            writer_queue_push_fail_total: 0,
            persist_enqueue_us: 0,
            placement: load_placement_from_env(),
            trace_relevance: false,
            trace_snapshot: false,
            runtime_probe: RuntimeProbe::from_env(),
            dev_spawned_npcs: Vec::new(),
            dev_spawned_monsters: Vec::new(),
            dev_spawn_requester: HashMap::new(),
            load_pressure: super::load_pressure::LoadPressure::from_process_env(),
            interest_fanout: InterestFanoutIndex::new(),
            replication_fanout_accounting: ReplicationFanoutAccounting::default(),
            replication_policy_mode: PolicyMode::from_env(),
            population_class: population_class_from_env(),
            last_observer_bytes: HashMap::new(),
            tick_overrun_hint: false,
            pressure: None,
            durable_tokens: 1,
            durable_outbound: Vec::new(),
            durable_pending: HashMap::new(),
            durable_retry_at: HashMap::new(),
            reconcile_outbound: Vec::new(),
            reconcile_reserved: HashMap::new(),
            reconcile_effects: HashMap::new(),
            reserved_items: HashSet::new(),
            durable_items: HashSet::new(),
            id_pool: VecDeque::new(),
            id_replenish_inflight: false,
            id_reserve_unavailable: false,
            reserved_visible: HashSet::new(),
            #[cfg(test)]
            id_reserve_requests: 0,
            ground_elapsed: Duration::ZERO,
            live_ground: HashMap::new(),
            ground_expiry: BTreeMap::new(),
            ground_deferred: VecDeque::new(),
            ground_deferred_member: HashSet::new(),
            ground_wake_ops: 0,
            ground_remove_ops: 0,
            pending_loot: VecDeque::new(),
            closed_loot_addresses: HashSet::new(),
            loot_rng: LootRng::from_entropy(),
            #[cfg(test)]
            monster_drop_overrides: HashMap::new(),
            loot_manifested: 0,
            loot_allocation_deferred: 0,
            loot_abandoned: 0,
            input_mailboxes: BTreeMap::new(),
            input_depth_at_drain: 0,
            interact_results_dropped: AtomicU64::new(0),
            oneshots_dropped: AtomicU64::new(0),
        }
    }

    pub fn durable_content_rules(&self) -> purgatory_persistence::DurableContentRules {
        super::durable_play::rules_from_registry(&self.registry)
    }

    pub fn set_persist(&mut self, persist: PersistenceHandle) {
        self.persist = Some(persist);
    }

    pub fn set_pressure(
        &mut self,
        pressure: std::sync::Arc<super::network_pressure::NetworkPressureBook>,
    ) {
        self.pressure = Some(pressure);
    }

    pub fn flush_persistent_snapshots(&mut self) {
        let ids: Vec<ConnectionId> = self.bindings.keys().copied().collect();
        for id in ids {
            self.request_save(id);
        }
    }

    #[must_use]
    #[allow(dead_code)] // diagnostic accessors used by tests and the quality gate
    pub fn world(&self) -> &World {
        &self.world
    }

    #[cfg(test)]
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn runtime_stats(&self) -> purgatory_simulation::RuntimeStats {
        self.world.runtime_stats()
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn ticks(&self) -> u64 {
        self.ticks
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn player_count(&self) -> usize {
        self.bindings.len()
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn entity_of(&self, id: ConnectionId) -> Option<EntityId> {
        self.bindings.get(&id).map(|b| b.entity)
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn last_seq(&self, id: ConnectionId) -> Option<u32> {
        self.bindings
            .get(&id)
            .and_then(|b| b.input.last_acknowledged_seq)
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn last_received(&self, id: ConnectionId) -> Option<u32> {
        self.bindings
            .get(&id)
            .and_then(|b| b.input.last_received_seq)
    }

    #[cfg(test)]
    pub fn stand_on_first_oneway(&mut self, id: ConnectionId) -> bool {
        use purgatory_simulation::PlatformKind;
        let Some(entity) = self.entity_of(id) else {
            return false;
        };
        let Some(view) = self.world.iter_platforms().find(|view| {
            view.platform.kind == PlatformKind::OneWay
                && self.world.address_of(view.id) == self.world.address_of(entity)
        }) else {
            return false;
        };
        let x = view.transform.position[0];
        let Some(surface_y) = view.platform.surface_y_at(view.transform, x) else {
            return false;
        };
        let (transform, state) = PlayerState::standing_on_at(view.id, surface_y, x);
        let previous = {
            let Some((t, player)) = self.world.player_parts_mut_for(entity) else {
                return false;
            };
            let previous = t.position;
            *t = transform;
            *player = state;
            previous
        };
        self.world.refresh_spatial(entity, previous);
        true
    }

    #[cfg(test)]
    pub fn set_player_x(&mut self, id: ConnectionId, x: f32) -> bool {
        let Some(entity) = self.entity_of(id) else {
            return false;
        };
        let Some(prev) = self.world.transform_of(entity) else {
            return false;
        };
        let mut next = prev;
        next.position[0] = x;
        self.world.set_transform(entity, next)
    }

    #[cfg(test)]
    pub fn set_entity_address(
        &mut self,
        id: ConnectionId,
        address: purgatory_simulation::WorldAddress,
    ) -> bool {
        let Some(entity) = self.entity_of(id) else {
            return false;
        };
        self.world.set_address(entity, address)
    }

    #[must_use]
    #[allow(dead_code)]
    pub fn contains_entity(&self, id: EntityId) -> bool {
        self.world.contains(id)
    }

    pub fn attach(&mut self, connection_id: ConnectionId) {
        if self.bindings.contains_key(&connection_id) {
            self.duplicate_session_detected = self.duplicate_session_detected.saturating_add(1);
            return;
        }
        let address = self.map_a_address();
        let n = self.bindings.len();
        let spawn_address = match self.placement {
            LoadPlacement::MultiMap if n % 2 == 1 => self.map_b_address(),
            _ => address,
        };
        let base_spawn = self
            .registry
            .map_by_map_id(spawn_address.map)
            .and_then(|map| map.spawn_points.iter().find(|spawn| spawn.id == "default"))
            .map(|spawn| spawn.position)
            .unwrap_or([0.0, 0.0]);
        let spawn_x = match self.placement {
            // Default cluster and hotspot both pack near spawn. Hotspot keeps
            // every index within ~2 wu so AOI leave rects fully overlap.
            LoadPlacement::Cluster | LoadPlacement::MultiMap => base_spawn[0],
            LoadPlacement::Hotspot => base_spawn[0] + (n as f32 % 8.0) * 0.25,
            LoadPlacement::Spread => base_spawn[0] + (n as f32 % 8.0) * 5.0,
        };
        let _ = self.spawn_player_binding(
            connection_id,
            spawn_address,
            [spawn_x, base_spawn[1]],
            None,
            0,
            RestoreIntent::map1_default(),
            None,
            None,
            true,
        );
    }

    pub fn enter(
        &mut self,
        connection_id: ConnectionId,
        character: PersistentCharacter,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
    ) -> Result<(), EnterError> {
        self.enter_placed(
            connection_id,
            character,
            ChannelId::DEFAULT,
            replication,
            interact,
            true,
        )
    }

    pub(super) fn set_channel_capacity(&mut self, capacity: u32) {
        self.channel_capacity = capacity as usize;
    }

    pub(super) fn population(&self) -> usize {
        self.occupancy.len()
    }

    fn enter_placed(
        &mut self,
        connection_id: ConnectionId,
        character: PersistentCharacter,
        runtime_channel: ChannelId,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
        seed_welcome: bool,
    ) -> Result<(), EnterError> {
        if self.bindings.contains_key(&connection_id) {
            self.duplicate_session_detected = self.duplicate_session_detected.saturating_add(1);
            return Err(EnterError::Occupied);
        }
        let character_id = character.character_id;
        if self.occupancy.contains_key(&character_id) {
            return Err(EnterError::Occupied);
        }
        // Serialized with all other entries, before spawning or publishing a binding.
        if self.population() >= self.channel_capacity {
            return Err(EnterError::ChannelFull);
        }
        self.occupancy.insert(character_id, connection_id);
        let logical = resolve_restore(&self.registry, &character.restore);
        let Some((address, spawn_pos)) = runtime_placement(&self.registry, &logical) else {
            self.occupancy.remove(&character_id);
            return Err(EnterError::RestoreFailed);
        };
        let address = WorldAddress::new(address.map, runtime_channel, address.instance);
        let plan = match map_plan(&self.registry, &logical.map_authored, address) {
            Ok(plan) => plan,
            Err(_) => {
                self.occupancy.remove(&character_id);
                return Err(EnterError::RestoreFailed);
            }
        };
        if self.world.ensure_map(&plan).is_err() {
            self.occupancy.remove(&character_id);
            return Err(EnterError::RestoreFailed);
        }
        match self.spawn_player_binding(
            connection_id,
            address,
            spawn_pos,
            Some(character_id),
            character.persistence_revision,
            character.restore.clone(),
            replication,
            interact,
            seed_welcome,
        ) {
            true => {
                self.apply_stored_health(connection_id, &character);
                Ok(())
            }
            false => {
                self.occupancy.remove(&character_id);
                Err(EnterError::SpawnFailed)
            }
        }
    }

    fn apply_stored_health(
        &mut self,
        connection_id: ConnectionId,
        character: &purgatory_persistence::PersistentCharacter,
    ) {
        let Some(milli) = character.current_health_milli else {
            if let Some(binding) = self.bindings.get_mut(&connection_id) {
                binding.health_revision = character.health_revision;
            }
            return;
        };
        let Some(entity) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            return;
        };
        let Some(max) = self.world.health_of(entity).map(|health| health.max) else {
            return;
        };
        let current = purgatory_persistence::current_from_milli(milli, max);
        let _ = self.world.set_health(entity, Health { current, max });
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.health_revision = character.health_revision;
            binding.stored_health_milli = self
                .world
                .health_of(entity)
                .map(|health| purgatory_persistence::health_milli(health.current, health.max));
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn spawn_player_binding(
        &mut self,
        connection_id: ConnectionId,
        spawn_address: WorldAddress,
        spawn_position: [f32; 2],
        character_id: Option<CharacterId>,
        persistence_revision: u64,
        restore: RestoreIntent,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
        seed_welcome: bool,
    ) -> bool {
        let floor = self
            .world
            .iter_platforms()
            .filter(|view| self.world.address_of(view.id) == Some(spawn_address))
            .filter_map(|view| {
                let surface_y = view
                    .platform
                    .surface_y_at(view.transform, spawn_position[0])?;
                let center_y = surface_y + PLAYER_HALF_EXTENTS[1];
                Some(((center_y - spawn_position[1]).abs(), view, surface_y))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0));
        let Some((_, view, surface_y)) = floor else {
            return false;
        };
        let (transform, state) = PlayerState::standing_on_at(view.id, surface_y, spawn_position[0]);
        let entity = self.world.spawn_player_at(spawn_address, transform, state);
        let _ = self
            .world
            .set_health(entity, Health::full(PLAYER_HEALTH_MAX));
        let spawned_health_milli = self
            .world
            .health_of(entity)
            .map(|health| purgatory_persistence::health_milli(health.current, health.max));
        let _ = self.world.grant_ability(entity, live_basic_strike_id());
        self.narrative.initialize_actor(entity);
        if seed_welcome {
            for (fact, value) in WELCOME_NARRATIVE_INITIAL_FACTS {
                self.narrative.set_fact(entity, fact, value);
            }
        }
        self.bindings.insert(
            connection_id,
            PlayerBinding {
                entity,
                character_id,
                persistence_revision,
                committed_revision: persistence_revision,
                snapshots: SnapshotAdmission {
                    queued: VecDeque::new(),
                    deferred: None,
                },
                restore,
                input: SessionInput::new(),
                replication,
                interest: ObserverReplicationState::new(),
                interact,
                stored_health_milli: spawned_health_milli,
                health_revision: 0,
                last_equipment_seq: None,
                last_equipment_result: None,
                last_ability_seq: None,
                last_ability_result: None,
                pending_abilities: VecDeque::new(),
                last_pickup_seq: None,
                last_pickup_result: None,
                last_drop_seq: None,
                last_drop_result: None,
                inventory_sync_pending: false,
                ability_grants_sync_pending: false,
                pending_owner_notices: VecDeque::new(),
                overflow_owner_notice: None,
                owner_delivery_overflowed: false,
                dialogue_reopen_after_tick: 0,
                authority: None,
                lease_deadline: None,
                authority_lost: false,
                reconcile_required: false,
                commit_uncertain: false,
                pending_durable: 0,
                detach_when_idle: false,
                reconnect_frozen: false,
            },
        );
        self.player_entity_spawned = self.player_entity_spawned.saturating_add(1);
        self.send_inventory_snapshot(connection_id);
        self.send_ability_grants(connection_id);
        true
    }

    fn inventory_snapshot(&self, entity: EntityId) -> ServerInventory {
        let entries = self
            .world
            .inventory_snapshot(entity)
            .into_iter()
            .map(|(slot, item_instance_id, record)| InventoryEntry {
                slot,
                item_instance_id,
                definition: record.definition,
                quantity: record.quantity,
            })
            .collect();
        ServerInventory { entries }
    }

    fn send_inventory_snapshot(&mut self, connection_id: ConnectionId) {
        self.flush_owner_notices(connection_id);
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        if binding.interact.is_some() && !binding.pending_owner_notices.is_empty() {
            if let Some(binding) = self.bindings.get_mut(&connection_id) {
                binding.inventory_sync_pending = true;
            }
            return;
        }
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        let Some(tx) = binding.interact.clone() else {
            return;
        };
        let snapshot = self.inventory_snapshot(binding.entity);
        match tx.try_send(ServerControl::Inventory(snapshot)) {
            Ok(()) => {
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.inventory_sync_pending = false;
                }
                self.clear_owner_delivery_overflow(connection_id);
            }
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                let already_pending = self
                    .bindings
                    .get(&connection_id)
                    .is_some_and(|binding| binding.inventory_sync_pending);
                if !already_pending {
                    println!("11C_INVENTORY response dropped (interact channel full or closed)");
                }
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.inventory_sync_pending = true;
                }
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.inventory_sync_pending = false;
                    binding.ability_grants_sync_pending = false;
                    binding.pending_owner_notices.clear();
                    binding.overflow_owner_notice = None;
                    binding.owner_delivery_overflowed = false;
                }
            }
        }
    }

    fn owner_notice_message(notice: OwnerPrivateNotice) -> ServerControl {
        match notice {
            OwnerPrivateNotice::Item(event) => ServerControl::Item(event),
            OwnerPrivateNotice::Equipment(event) => ServerControl::Equipment(event),
            OwnerPrivateNotice::Interact(event) => ServerControl::Interact(event),
            OwnerPrivateNotice::ChannelChangeRejected(reason) => {
                ServerControl::ChangeChannelRejected(reason)
            }
        }
    }

    fn enqueue_owner_notice(&mut self, connection_id: ConnectionId, notice: OwnerPrivateNotice) {
        let overflowed = {
            let Some(binding) = self.bindings.get_mut(&connection_id) else {
                return;
            };
            if binding.pending_owner_notices.len() < OWNER_NOTICE_CAP {
                binding.pending_owner_notices.push_back(notice);
                false
            } else if binding.overflow_owner_notice.is_none() {
                // Keep the queued outcomes. The extra notice stays in one recovery slot,
                // and the session is not treated as synchronized until recovery finishes.
                binding.overflow_owner_notice = Some(notice);
                binding.owner_delivery_overflowed = true;
                binding.inventory_sync_pending = true;
                binding.ability_grants_sync_pending = true;
                eprintln!(
                    "owner-private outcome queue reached {OWNER_NOTICE_CAP}; session is not synchronized until bounded recovery delivers the retained outcomes"
                );
                false
            } else {
                binding.owner_delivery_overflowed = true;
                binding.inventory_sync_pending = false;
                eprintln!(
                    "owner-private outcome queue overflowed past the bounded recovery slot; stopping the session"
                );
                true
            }
        };
        if overflowed {
            self.detach(connection_id);
        }
    }

    fn admit_overflow_notice(&mut self, connection_id: ConnectionId) {
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        if binding.pending_owner_notices.len() >= OWNER_NOTICE_CAP {
            return;
        }
        if let Some(notice) = binding.overflow_owner_notice.take() {
            binding.pending_owner_notices.push_back(notice);
        }
    }

    fn clear_owner_delivery_overflow(&mut self, connection_id: ConnectionId) {
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        if binding.owner_delivery_overflowed
            && binding.pending_owner_notices.is_empty()
            && binding.overflow_owner_notice.is_none()
            && !binding.inventory_sync_pending
            && !binding.ability_grants_sync_pending
        {
            binding.owner_delivery_overflowed = false;
        }
    }

    fn flush_owner_notices(&mut self, connection_id: ConnectionId) {
        loop {
            self.admit_overflow_notice(connection_id);
            let Some(notice) = self
                .bindings
                .get(&connection_id)
                .and_then(|binding| binding.pending_owner_notices.front().copied())
            else {
                return;
            };
            let Some(tx) = self
                .bindings
                .get(&connection_id)
                .and_then(|binding| binding.interact.clone())
            else {
                return;
            };
            match tx.try_send(Self::owner_notice_message(notice)) {
                Ok(()) => {
                    if let Some(binding) = self.bindings.get_mut(&connection_id) {
                        binding.pending_owner_notices.pop_front();
                    }
                }
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => return,
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                    if let Some(binding) = self.bindings.get_mut(&connection_id) {
                        binding.pending_owner_notices.clear();
                        binding.overflow_owner_notice = None;
                        binding.inventory_sync_pending = false;
                        binding.ability_grants_sync_pending = false;
                        binding.owner_delivery_overflowed = false;
                    }
                    return;
                }
            }
        }
    }

    fn send_owner_notice(&mut self, connection_id: ConnectionId, notice: OwnerPrivateNotice) {
        self.flush_owner_notices(connection_id);
        if self
            .bindings
            .get(&connection_id)
            .is_some_and(|binding| !binding.pending_owner_notices.is_empty())
        {
            self.enqueue_owner_notice(connection_id, notice);
            return;
        }
        let Some(tx) = self
            .bindings
            .get(&connection_id)
            .and_then(|binding| binding.interact.clone())
        else {
            self.enqueue_owner_notice(connection_id, notice);
            return;
        };
        match tx.try_send(Self::owner_notice_message(notice)) {
            Ok(()) => {}
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                let empty = self
                    .bindings
                    .get(&connection_id)
                    .is_some_and(|binding| binding.pending_owner_notices.is_empty());
                if empty {
                    match notice {
                        OwnerPrivateNotice::Item(_) => {
                            println!(
                                "11B2_PICKUP response dropped (interact channel full or closed)"
                            );
                        }
                        OwnerPrivateNotice::Equipment(_) => {
                            println!("8C_EQUIP response dropped (interact channel full or closed)");
                        }
                        OwnerPrivateNotice::Interact(_)
                        | OwnerPrivateNotice::ChannelChangeRejected(_) => {}
                    }
                }
                self.enqueue_owner_notice(connection_id, notice);
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.pending_owner_notices.clear();
                    binding.overflow_owner_notice = None;
                    binding.inventory_sync_pending = false;
                    binding.ability_grants_sync_pending = false;
                    binding.owner_delivery_overflowed = false;
                }
            }
        }
    }

    /// One bounded retry per connection. Resends queued owner-private outcomes
    /// in order, then the current authoritative inventory and ability grants.
    fn retry_owner_private_delivery(&mut self) {
        let ids: Vec<ConnectionId> = self.bindings.keys().copied().collect();
        for connection_id in ids {
            let needs_retry = self.bindings.get(&connection_id).is_some_and(|binding| {
                !binding.pending_owner_notices.is_empty()
                    || binding.overflow_owner_notice.is_some()
                    || binding.inventory_sync_pending
                    || binding.ability_grants_sync_pending
                    || binding.owner_delivery_overflowed
            });
            if !needs_retry {
                continue;
            }
            self.flush_owner_notices(connection_id);
            if !self.bindings.contains_key(&connection_id) {
                continue;
            }
            if self
                .bindings
                .get(&connection_id)
                .is_some_and(|binding| binding.inventory_sync_pending)
            {
                self.send_inventory_snapshot(connection_id);
            }
            if self
                .bindings
                .get(&connection_id)
                .is_some_and(|binding| binding.ability_grants_sync_pending)
            {
                self.send_ability_grants(connection_id);
            }
            self.clear_owner_delivery_overflow(connection_id);
        }
    }

    fn send_item_result(&mut self, connection_id: ConnectionId, event: ServerItem) {
        self.send_owner_notice(connection_id, OwnerPrivateNotice::Item(event));
    }

    fn send_equipment_notice(&mut self, connection_id: ConnectionId, event: ServerEquipment) {
        self.send_owner_notice(connection_id, OwnerPrivateNotice::Equipment(event));
    }

    fn note_dialogue_failure(
        &mut self,
        connection_id: ConnectionId,
        session_id: u32,
        actor: EntityId,
    ) {
        let _ = self.world.close_interaction(
            actor,
            purgatory_simulation::InteractionSessionId(session_id),
        );
        self.finish_dialogue(actor);
        self.send_owner_notice(
            connection_id,
            OwnerPrivateNotice::Interact(ServerInteract::Closed {
                session_id,
                reason: InteractCloseReason::Requested,
            }),
        );
        self.send_inventory_snapshot(connection_id);
    }

    fn send_ability_grants(&mut self, connection_id: ConnectionId) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        let Some(tx) = binding.interact.clone() else {
            return;
        };
        let abilities = self.world.granted_abilities(binding.entity);
        if abilities.len() > MAX_GRANTED_ABILITIES {
            eprintln!(
                "9C_ABILITY grant baseline refused: {} grants exceed protocol cap {}",
                abilities.len(),
                MAX_GRANTED_ABILITIES
            );
            return;
        }
        match tx.try_send(ServerControl::AbilityGrants(ServerAbilityGrants {
            abilities,
        })) {
            Ok(()) => {
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.ability_grants_sync_pending = false;
                }
                self.clear_owner_delivery_overflow(connection_id);
            }
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                let already_pending = self
                    .bindings
                    .get(&connection_id)
                    .is_some_and(|binding| binding.ability_grants_sync_pending);
                if !already_pending {
                    println!("9C_ABILITY grant baseline dropped (interact channel full or closed)");
                }
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.ability_grants_sync_pending = true;
                }
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.ability_grants_sync_pending = false;
                    binding.inventory_sync_pending = false;
                    binding.pending_owner_notices.clear();
                    binding.overflow_owner_notice = None;
                    binding.owner_delivery_overflowed = false;
                }
            }
        }
    }

    /// Authoritative progression seam for an NPC/reward system. The caller
    /// decides that the reward was earned; this method validates content,
    /// records a learned grant, and refreshes the owner-private baseline.
    pub fn grant_player_ability(
        &mut self,
        connection_id: ConnectionId,
        ability_id: ContentId,
    ) -> bool {
        if self.registry.ability_by_id(ability_id).is_none() {
            return false;
        }
        let Some(actor) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            return false;
        };
        let grants_before = self.world.granted_abilities(actor);
        if !grants_before.contains(&ability_id) && grants_before.len() >= MAX_GRANTED_ABILITIES {
            return false;
        }
        if !self.world.grant_learned_ability(actor, ability_id) {
            return false;
        }
        if self.world.granted_abilities(actor) != grants_before {
            self.send_ability_grants(connection_id);
        }
        true
    }

    pub fn set_channel_deadline(
        &mut self,
        deadline: Option<super::lease_clock::LocalLeaseDeadline>,
    ) {
        self.channel_deadline = deadline;
    }

    fn deadline_expired(deadline: Option<super::lease_clock::LocalLeaseDeadline>) -> bool {
        deadline.is_some_and(|bound| !bound.reply_still_authorizes(tokio::time::Instant::now()))
    }

    fn deadlines_block_entry(
        &self,
        lease_deadline: Option<super::lease_clock::LocalLeaseDeadline>,
    ) -> bool {
        Self::deadline_expired(self.channel_deadline) || Self::deadline_expired(lease_deadline)
    }

    fn player_actions_blocked(&self, connection_id: ConnectionId) -> bool {
        if Self::deadline_expired(self.channel_deadline) {
            return true;
        }
        self.bindings.get(&connection_id).is_some_and(|binding| {
            binding.authority_lost
                || binding.reconcile_required
                || binding.commit_uncertain
                || binding.owner_delivery_overflowed
                || binding.reconnect_frozen
                || Self::deadline_expired(binding.lease_deadline)
        })
    }

    fn resolve_requested_ability_id(
        &self,
        actor: EntityId,
        requested_ability_id: ContentId,
    ) -> Result<ContentId, AbilityCommandReject> {
        if requested_ability_id != live_basic_strike_id() {
            return Ok(requested_ability_id);
        }
        let Some(weapon_definition) = self.world.equipment_slot(actor, EquipmentSlot::Weapon)
        else {
            return Ok(requested_ability_id);
        };
        let Some(weapon_ability_id) = purgatory_common::weapon_basic_attack(weapon_definition)
        else {
            eprintln!(
                "13D_PUNCH basic attack mapping missing actor={actor} weapon={weapon_definition}"
            );
            return Err(AbilityCommandReject::UnknownAbility);
        };
        Ok(weapon_ability_id)
    }

    fn control_ended(channel_expired: bool, binding: &PlayerBinding) -> bool {
        channel_expired
            || binding.authority_lost
            || binding.reconcile_required
            || binding.commit_uncertain
            || binding.owner_delivery_overflowed
            || binding.reconnect_frozen
            || Self::deadline_expired(binding.lease_deadline)
    }

    /// Drop player-controlled work that has not landed yet. Damage and movement
    /// already integrated on earlier ticks stay. Gravity and other bodies are
    /// left to the normal tick.
    fn stop_uncommitted_player_actions(&mut self) {
        let channel_expired = Self::deadline_expired(self.channel_deadline);
        let stopped: Vec<(ConnectionId, EntityId)> = self
            .bindings
            .iter()
            .filter(|(_, binding)| Self::control_ended(channel_expired, binding))
            .map(|(id, binding)| (*id, binding.entity))
            .collect();
        for (connection_id, entity) in stopped {
            if let Some(action) = self.world.active_action(entity) {
                let _ = self.world.end_action(action.id, ActionEnd::Interrupted);
            }
            let _ = self.world.clear_player_dash(entity);
            self.reject_pending_abilities(connection_id, AbilityCommandReject::StaleInputAnchor);
        }
    }

    fn note_channel_deadline(&mut self, deadline: super::lease_clock::LocalLeaseDeadline) {
        self.channel_deadline = Some(deadline);
    }

    fn note_lease_deadline(
        &mut self,
        connection_id: ConnectionId,
        deadline: super::lease_clock::LocalLeaseDeadline,
    ) {
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.lease_deadline = Some(deadline);
        }
    }

    pub fn set_authority(
        &mut self,
        connection_id: ConnectionId,
        authority: purgatory_persistence::LeaseAuthority,
    ) {
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.authority = Some(authority);
            binding.authority_lost = false;
        }
    }

    pub fn lose_authority(&mut self, connection_id: ConnectionId) {
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.authority_lost = true;
        }
    }

    /// The revision the next durable command of this connection expects.
    #[cfg(test)]
    pub(crate) fn committed_revision_of(&self, connection_id: ConnectionId) -> Option<u64> {
        self.bindings
            .get(&connection_id)
            .map(|binding| binding.committed_revision)
    }

    pub fn begin_durable(&mut self, connection_id: ConnectionId) -> bool {
        if Self::deadline_expired(self.channel_deadline) {
            return false;
        }
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return false;
        };
        if binding.authority_lost
            || binding.reconnect_frozen
            || binding.pending_durable > 0
            || Self::deadline_expired(binding.lease_deadline)
        {
            return false;
        }
        binding.pending_durable = 1;
        true
    }

    pub fn finish_durable(&mut self, connection_id: ConnectionId, revision: u64) {
        let detach = if let Some(binding) = self.bindings.get_mut(&connection_id) {
            if revision > binding.persistence_revision {
                binding.persistence_revision = revision;
            }
            if revision > binding.committed_revision {
                binding.committed_revision = revision;
            }
            binding.commit_uncertain = false;
            binding.pending_durable = binding.pending_durable.saturating_sub(1);
            binding.pending_durable == 0 && binding.detach_when_idle
        } else {
            false
        };
        if detach {
            self.detach(connection_id);
        }
    }

    /// First half of a same-process reconnect (Phase 0, F5). Takes the old
    /// session's handoff snapshot and freezes that binding, but leaves the
    /// character in `World`. The caller saves the snapshot under the old lease
    /// and then calls [`Self::complete_reconnect_stop`]. Saving before the
    /// character leaves `World` means a failed save loses nothing: the old
    /// session thaws and keeps playing.
    pub fn freeze_for_reconnect(
        &mut self,
        character_id: CharacterId,
    ) -> Result<
        (
            ConnectionId,
            purgatory_persistence::LeaseAuthority,
            PersistentCharacterSnapshot,
        ),
        EnterError,
    > {
        let Some(connection_id) = self.occupancy.get(&character_id).copied() else {
            return Err(EnterError::Occupied);
        };
        {
            let Some(binding) = self.bindings.get(&connection_id) else {
                return Err(EnterError::Occupied);
            };
            if binding.pending_durable > 0 {
                return Err(EnterError::Pending);
            }
            if binding.authority_lost || binding.reconnect_frozen {
                return Err(EnterError::Occupied);
            }
        }
        self.sync_live_health(connection_id);
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return Err(EnterError::Occupied);
        };
        let Some(authority) = binding.authority.clone() else {
            return Err(EnterError::Occupied);
        };
        let cooldowns = super::cooldown_continuity::capture_ability_cooldowns(
            &self.world,
            binding.entity,
            super::cooldown_continuity::unix_now_ms(),
        );
        let Some(snapshot) = logout_snapshot(binding, Some(cooldowns)) else {
            return Err(EnterError::Occupied);
        };
        binding.reconnect_frozen = true;
        Ok((connection_id, authority, snapshot))
    }

    /// Second half of a same-process reconnect. After a committed handoff save
    /// the old session is told it was superseded and leaves `World` without a
    /// second save. After a failed save the old session thaws instead.
    ///
    /// The owner cannot await, so it queues the supersede message with
    /// `try_send`. If the old connection's event queue is full, the sender is
    /// returned and the caller must deliver [`superseded_disconnect`] with an
    /// awaited send; dropping the message would leave the old connection open
    /// on a character it no longer owns.
    pub fn complete_reconnect_stop(
        &mut self,
        connection_id: ConnectionId,
        saved: bool,
    ) -> Result<UndeliveredSupersede, EnterError> {
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return Err(EnterError::Occupied);
        };
        if !binding.reconnect_frozen {
            return Err(EnterError::Occupied);
        }
        if !saved {
            binding.reconnect_frozen = false;
            if binding.detach_when_idle {
                // The old connection already ended while frozen. Queue its
                // save as a plain detach would; the lease then expires.
                self.unlink(connection_id, true);
            }
            return Ok(None);
        }
        let character_id = binding.character_id;
        let mut undelivered = None;
        if let Some(tx) = &binding.interact {
            // The old connection task closes itself on this message.
            match tx.try_send(superseded_disconnect()) {
                Ok(()) => {}
                // The task is already gone; there is nothing left to close.
                Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => {}
                Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                    undelivered = Some(tx.clone());
                }
            }
        }
        // A frozen binding cannot start a durable command, so this unlink is
        // not deferred.
        self.unlink(connection_id, false);
        if character_id.is_some_and(|id| self.occupancy.contains_key(&id)) {
            return Err(EnterError::Occupied);
        }
        Ok(undelivered)
    }

    /// First half of a channel change (ADR-0081). Like
    /// [`Self::freeze_for_reconnect`], but for this connection's own
    /// character: the caller saves the snapshot under the lease, asks the
    /// World Director to move the lease, then calls
    /// [`Self::complete_transfer_stop`]. A frozen character takes no player
    /// actions and starts no durable command.
    ///
    /// A dead character, one in a dialogue and one in a private instance
    /// cannot change channel (`Occupied`, sent as `Busy`).
    pub fn freeze_for_transfer(
        &mut self,
        connection_id: ConnectionId,
    ) -> Result<
        (
            purgatory_persistence::LeaseAuthority,
            PersistentCharacterSnapshot,
        ),
        EnterError,
    > {
        {
            let Some(binding) = self.bindings.get(&connection_id) else {
                return Err(EnterError::Occupied);
            };
            if binding.pending_durable > 0 {
                return Err(EnterError::Pending);
            }
            if binding.authority_lost
                || binding.reconnect_frozen
                || binding.reconcile_required
                || binding.commit_uncertain
                || binding.detach_when_idle
            {
                return Err(EnterError::Occupied);
            }
            let actor = binding.entity;
            let dead = self
                .world
                .health_of(actor)
                .is_some_and(|health| health.is_dead());
            let in_dialogue = self.dialogues.active(actor).is_some();
            let in_instance = self.world.address_of(actor).is_some_and(|address| {
                address.instance != purgatory_simulation::InstanceId::DEFAULT
            });
            if dead || in_dialogue || in_instance {
                return Err(EnterError::Occupied);
            }
        }
        if Self::deadline_expired(self.channel_deadline) {
            return Err(EnterError::AuthorityLost);
        }
        self.sync_live_health(connection_id);
        let safe_restore = {
            let Some(binding) = self.bindings.get(&connection_id) else {
                return Err(EnterError::Occupied);
            };
            let actor = binding.entity;
            let Some(address) = self.world.address_of(actor) else {
                return Err(EnterError::Occupied);
            };
            let Some(map) = self.registry.map_by_map_id(address.map) else {
                return Err(EnterError::Occupied);
            };
            authored_safe_point_intent(&self.registry, &map.authored_id)
        };
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return Err(EnterError::Occupied);
        };
        if Self::deadline_expired(binding.lease_deadline) {
            return Err(EnterError::AuthorityLost);
        }
        let Some(authority) = binding.authority.clone() else {
            return Err(EnterError::Occupied);
        };
        // Channel transfer restores at the destination map Safe Point (owner
        // decision). Do not carry exact source X/Y across membership.
        binding.restore = safe_restore;
        let cooldowns = super::cooldown_continuity::capture_ability_cooldowns(
            &self.world,
            binding.entity,
            super::cooldown_continuity::unix_now_ms(),
        );
        let Some(snapshot) = logout_snapshot(binding, Some(cooldowns)) else {
            return Err(EnterError::Occupied);
        };
        binding.reconnect_frozen = true;
        Ok((authority, snapshot))
    }

    /// Second half of a channel change. `moved`: the lease now belongs to
    /// the target channel, so the character leaves `World` without a second
    /// save (any write would fail with `LeaseLost` anyway). Otherwise the
    /// character thaws and keeps playing here.
    ///
    /// `saved_revision` is the revision the caller's handoff save committed
    /// (the snapshot from [`Self::freeze_for_transfer`]), or `None` when it
    /// did not commit. A thaw after a committed save adopts it like a save
    /// report, so the next durable command expects the stored revision.
    pub fn complete_transfer_stop(
        &mut self,
        connection_id: ConnectionId,
        moved: bool,
        saved_revision: Option<u64>,
    ) -> Result<(), EnterError> {
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return Err(EnterError::Occupied);
        };
        if !binding.reconnect_frozen {
            return Err(EnterError::Occupied);
        }
        if moved {
            // A frozen binding cannot start a durable command, so this unlink
            // is not deferred.
            self.unlink(connection_id, false);
            return Ok(());
        }
        binding.reconnect_frozen = false;
        if let Some(revision) = saved_revision {
            if revision > binding.committed_revision {
                binding.committed_revision = revision;
            }
            if revision > binding.persistence_revision {
                binding.persistence_revision = revision;
            }
        }
        if binding.detach_when_idle {
            self.unlink(connection_id, true);
        }
        Ok(())
    }

    /// Remove a leased character from `World` without a save. Test helper for
    /// the two-step reconnect above.
    #[cfg(test)]
    pub fn stop_for_reconnect(
        &mut self,
        character_id: CharacterId,
    ) -> Result<
        (
            purgatory_persistence::LeaseAuthority,
            PersistentCharacterSnapshot,
        ),
        EnterError,
    > {
        let (connection_id, authority, snapshot) = self.freeze_for_reconnect(character_id)?;
        self.complete_reconnect_stop(connection_id, true)?;
        Ok((authority, snapshot))
    }

    /// Stop the session in `World`. A leased character returns its snapshot so
    /// the connection task can await the save and then release. File mode
    /// keeps the queued save. Pending durable work stays in `World` and returns
    /// `EnterError::Pending` without scheduling a detach.
    pub fn prepare_logout(
        &mut self,
        connection_id: ConnectionId,
    ) -> Result<
        Option<(
            purgatory_persistence::LeaseAuthority,
            PersistentCharacterSnapshot,
        )>,
        EnterError,
    > {
        if let Some(binding) = self.bindings.get_mut(&connection_id)
            && binding.reconnect_frozen
        {
            binding.detach_when_idle = true;
            return Ok(None);
        }
        match self.stage_logout_handoff(connection_id)? {
            Some(pair) => {
                self.unlink(connection_id, false);
                Ok(Some(pair))
            }
            None => {
                // File / no-lease path: queue ordinary save when still allowed.
                if self.bindings.contains_key(&connection_id) {
                    self.unlink(connection_id, true);
                }
                Ok(None)
            }
        }
    }

    /// Capture leased logout state without removing the runtime entity.
    /// Used so pending-handoff capacity can be reserved before ownership is
    /// surrendered. Authority loss still returns the retained lease identity
    /// for same-process outage settlement; it does not authorize a foreign write.
    pub fn stage_logout_handoff(
        &mut self,
        connection_id: ConnectionId,
    ) -> Result<
        Option<(
            purgatory_persistence::LeaseAuthority,
            PersistentCharacterSnapshot,
        )>,
        EnterError,
    > {
        if let Some(binding) = self.bindings.get_mut(&connection_id)
            && binding.reconnect_frozen
        {
            binding.detach_when_idle = true;
            return Ok(None);
        }
        self.sync_live_health(connection_id);
        let Some(binding) = self.bindings.get(&connection_id) else {
            return Ok(None);
        };
        if binding.pending_durable > 0 {
            // The waiting connection retains responsibility for save and release.
            // Only the timeout path may request a deferred detach.
            return Err(EnterError::Pending);
        }
        let Some(authority) = binding.authority.clone() else {
            return Ok(None);
        };
        let cooldowns = super::cooldown_continuity::capture_ability_cooldowns(
            &self.world,
            binding.entity,
            super::cooldown_continuity::unix_now_ms(),
        );
        let snapshot =
            logout_snapshot(binding, Some(cooldowns)).ok_or(EnterError::RestoreFailed)?;
        Ok(Some((authority, snapshot)))
    }

    /// Remove a character after pending handoff capacity was reserved.
    pub fn confirm_staged_logout(&mut self, connection_id: ConnectionId) -> Result<(), EnterError> {
        if !self.bindings.contains_key(&connection_id) {
            return Ok(());
        }
        if self
            .bindings
            .get(&connection_id)
            .is_some_and(|binding| binding.pending_durable > 0)
        {
            return Err(EnterError::Pending);
        }
        self.unlink(connection_id, false);
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub fn enter_restored(
        &mut self,
        connection_id: ConnectionId,
        owned: purgatory_persistence::OwnedRestore,
        runtime_channel: ChannelId,
        authority: Option<purgatory_persistence::LeaseAuthority>,
        replication: Option<ReplicationPipe>,
        interact: Option<tokio::sync::mpsc::Sender<ServerControl>>,
        lease_deadline: Option<super::lease_clock::LocalLeaseDeadline>,
    ) -> Result<(), EnterError> {
        if self.admission_stopped || self.deadlines_block_entry(lease_deadline) {
            return Err(EnterError::AuthorityLost);
        }
        let character = owned.character.clone();
        self.enter_placed(
            connection_id,
            character,
            runtime_channel,
            replication,
            interact,
            authority.is_none(),
        )?;
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.lease_deadline = lease_deadline;
        }
        if let Some(authority) = authority {
            self.set_authority(connection_id, authority);
            if self.apply_durable_restore(connection_id, &owned).is_err() {
                self.unlink(connection_id, false);
                return Err(EnterError::RestoreFailed);
            }
        }
        Ok(())
    }

    fn apply_durable_restore(
        &mut self,
        connection_id: ConnectionId,
        owned: &purgatory_persistence::OwnedRestore,
    ) -> Result<(), EnterError> {
        use purgatory_persistence::{CharacterItemLocation, ItemOwner};
        let entity = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
            .ok_or(EnterError::RestoreFailed)?;
        for item in &owned.items {
            let ItemOwner::Character {
                character_id,
                location,
            } = item.owner
            else {
                return Err(EnterError::RestoreFailed);
            };
            if character_id != owned.character.character_id {
                return Err(EnterError::RestoreFailed);
            }
            let Some(definition) = self.registry.item_by_id(item.definition_content_id) else {
                return Err(EnterError::RestoreFailed);
            };
            if item.quantity == 0 || item.quantity > definition.stack_limit {
                return Err(EnterError::RestoreFailed);
            }
            let restored = match location {
                CharacterItemLocation::Inventory { slot } => self.world.restore_inventory_item(
                    entity,
                    item.item_instance_id,
                    item.definition_content_id,
                    item.quantity,
                    definition.stack_limit,
                    slot,
                ),
                CharacterItemLocation::Equipped { slot } => {
                    let equipment_slot = durable_equipment_slot(slot);
                    if authorize_equip(&self.registry, equipment_slot, item.definition_content_id)
                        .is_err()
                    {
                        return Err(EnterError::RestoreFailed);
                    }
                    self.world.restore_equipped_item(
                        entity,
                        item.item_instance_id,
                        item.definition_content_id,
                        item.quantity,
                        definition.stack_limit,
                        equipment_slot,
                    )
                }
            };
            if restored.is_err() {
                return Err(EnterError::RestoreFailed);
            }
            self.durable_items.insert(item.item_instance_id);
        }
        for (fact, value) in &owned.narrative.facts {
            self.narrative.set_fact(entity, fact, *value);
        }
        for npc in &owned.narrative.npcs_met {
            self.narrative.mark_npc_met(entity, npc);
        }
        for (npc_raw, beat_id) in &owned.narrative.dialogue_heard {
            let npc_id = ContentId::from_raw(*npc_raw);
            let Some(dialogue) = self.registry.npc_dialogue_by_id(npc_id) else {
                return Err(EnterError::RestoreFailed);
            };
            let Some(index) = dialogue
                .beats
                .iter()
                .position(|beat| beat.id == *beat_id)
                .and_then(|index| u32::try_from(index).ok())
            else {
                return Err(EnterError::RestoreFailed);
            };
            self.narrative.mark_dialogue_heard(
                entity,
                npc_id,
                purgatory_content::DialogueBeatIndex::from_raw(index),
            );
        }
        for ability_raw in &owned.narrative.learned_abilities {
            let ability_id = ContentId::from_raw(*ability_raw);
            if self.registry.ability_by_id(ability_id).is_none()
                || !self.world.grant_learned_ability(entity, ability_id)
            {
                return Err(EnterError::RestoreFailed);
            }
        }
        super::cooldown_continuity::apply_ability_cooldowns(
            &mut self.world,
            entity,
            &owned.ability_cooldowns,
            super::cooldown_continuity::unix_now_ms(),
        );
        self.send_inventory_snapshot(connection_id);
        self.send_ability_grants(connection_id);
        Ok(())
    }

    pub fn lose_all_authority(&mut self) {
        self.admission_stopped = true;
        for binding in self.bindings.values_mut() {
            if binding.authority.is_some() {
                binding.authority_lost = true;
            }
        }
        self.flush_pending_monster_loot();
    }

    pub fn detach(&mut self, connection_id: ConnectionId) {
        self.unlink(connection_id, true);
    }

    fn unlink(&mut self, connection_id: ConnectionId, save: bool) {
        if self
            .bindings
            .get(&connection_id)
            .is_some_and(|binding| binding.pending_durable > 0)
        {
            if let Some(binding) = self.bindings.get_mut(&connection_id) {
                binding.detach_when_idle = true;
            }
            return;
        }
        self.sync_live_health(connection_id);
        if let Some(binding) = self.bindings.remove(&connection_id) {
            self.dialogues.forget_actor(binding.entity);
            self.narrative.forget_actor(binding.entity);
            if let Some(character_id) = binding.character_id {
                self.occupancy.remove(&character_id);
                let cooldowns = super::cooldown_continuity::capture_ability_cooldowns(
                    &self.world,
                    binding.entity,
                    super::cooldown_continuity::unix_now_ms(),
                );
                let snapshot = PersistentCharacterSnapshot {
                    character_id,
                    persistence_revision: binding.persistence_revision.saturating_add(1),
                    restore: binding.restore.clone(),
                    instance_exit: None,
                    current_health_milli: binding.stored_health_milli,
                    health_revision: binding.health_revision,
                    ability_cooldowns: Some(cooldowns),
                };
                if save && binding.authority_lost {
                    eprintln!(
                        "PURGATORY persist save refused: lease authority lost character={character_id}"
                    );
                } else if save {
                    self.emit_save(&snapshot, binding.authority.clone());
                }
            }
            let closed = self
                .world
                .close_sessions_involving(binding.entity, InteractionCloseReason::Disconnected);
            if let Some(tx) = &binding.interact {
                for (session, reason) in closed {
                    let _ = self.deliver_result(
                        tx,
                        ServerControl::Interact(ServerInteract::Closed {
                            session_id: session.id.get(),
                            reason: map_close_reason(reason),
                        }),
                    );
                }
            }
            self.interest_fanout.clear_observer(binding.entity);
            self.interest_fanout.clear_subject(binding.entity);
            self.world.despawn(binding.entity);
            self.forget_departed_durable_items();
            self.player_entity_despawned = self.player_entity_despawned.saturating_add(1);
        }
    }

    /// Drop registrations whose records left `World` with a character.
    /// A ground item that is still manifested stays registered.
    fn forget_departed_durable_items(&mut self) {
        self.durable_items
            .retain(|id| self.world.item_record(*id).is_some());
    }

    fn sync_live_health(&mut self, connection_id: ConnectionId) {
        let Some(entity) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            return;
        };
        let Some(health) = self.world.health_of(entity) else {
            return;
        };
        if !health.current.is_finite() || !health.max.is_finite() {
            return;
        }
        let milli = purgatory_persistence::health_milli(health.current, health.max);
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        if binding.stored_health_milli != Some(milli) {
            binding.health_revision = binding.health_revision.saturating_add(1);
            binding.stored_health_milli = Some(milli);
        }
    }

    fn health_changed(&self, connection_id: ConnectionId) -> bool {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return false;
        };
        let Some(health) = self.world.health_of(binding.entity) else {
            return false;
        };
        if !health.current.is_finite() || !health.max.is_finite() {
            return false;
        }
        let milli = purgatory_persistence::health_milli(health.current, health.max);
        binding.stored_health_milli != Some(milli)
    }

    /// Enqueue a snapshot when live HP differs from the last committed value.
    /// The persistence worker performs the SQL; this stays off the simulation clock.
    fn persist_changed_health(&mut self) {
        if self.persist.is_none() {
            return;
        }
        let changed: Vec<ConnectionId> = self
            .bindings
            .keys()
            .copied()
            .filter(|id| self.health_changed(*id))
            .collect();
        for connection_id in changed {
            self.request_save(connection_id);
        }
    }

    fn request_save(&mut self, connection_id: ConnectionId) {
        self.sync_live_health(connection_id);
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        let Some(character_id) = binding.character_id else {
            return;
        };
        let cooldowns = super::cooldown_continuity::capture_ability_cooldowns(
            &self.world,
            binding.entity,
            super::cooldown_continuity::unix_now_ms(),
        );
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        binding.persistence_revision = binding.persistence_revision.saturating_add(1);
        let snapshot = PersistentCharacterSnapshot {
            character_id,
            persistence_revision: binding.persistence_revision,
            restore: binding.restore.clone(),
            instance_exit: None,
            current_health_milli: binding.stored_health_milli,
            health_revision: binding.health_revision,
            ability_cooldowns: Some(cooldowns),
        };
        let lease = binding.authority.clone();
        if binding.authority_lost {
            eprintln!(
                "PURGATORY persist save refused: lease authority lost character={character_id}"
            );
            return;
        }
        self.emit_save(&snapshot, lease);
    }

    fn emit_save(
        &mut self,
        snapshot: &PersistentCharacterSnapshot,
        lease: Option<purgatory_persistence::LeaseAuthority>,
    ) {
        let Some(persist) = self.persist.clone() else {
            return;
        };
        let t0 = std::time::Instant::now();
        let handoff = persist.try_save_leased(snapshot.clone(), lease);
        match handoff {
            SaveHandoff::Accepted => {}
            SaveHandoff::DeferredLatest => {
                let diagnostics = persist.diagnostics();
                if diagnostics.queue_full.is_power_of_two() {
                    eprintln!(
                        "PURGATORY persist queue pressure full={} deferred={} replaced={} stale_ignored={}",
                        diagnostics.queue_full,
                        diagnostics.deferred_latest,
                        diagnostics.coalesced_replaced,
                        diagnostics.coalesced_stale_ignored
                    );
                }
            }
            SaveHandoff::Closed => {
                let diagnostics = persist.diagnostics();
                eprintln!(
                    "PURGATORY persist handoff closed character={} revision={} closed_total={} save_failures={}",
                    snapshot.character_id,
                    snapshot.persistence_revision,
                    diagnostics.worker_closed,
                    diagnostics.save_failures
                );
            }
        }
        let us = u64::try_from(t0.elapsed().as_micros()).unwrap_or(u64::MAX);
        self.persist_enqueue_us = self.persist_enqueue_us.saturating_add(us);
        self.note_snapshot_admission(
            snapshot.character_id,
            snapshot.persistence_revision,
            handoff,
            persist.parked_snapshot_revision(snapshot.character_id),
        );
    }

    /// Record a handoff. This does not change `committed_revision`.
    fn note_snapshot_admission(
        &mut self,
        character_id: CharacterId,
        revision: u64,
        handoff: SaveHandoff,
        parked_revision: Option<u64>,
    ) {
        let Some(connection_id) = self.occupancy.get(&character_id).copied() else {
            return;
        };
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        match handoff {
            SaveHandoff::Accepted => binding.snapshots.queued.push_back(revision),
            SaveHandoff::DeferredLatest => {
                binding.snapshots.deferred = Some(parked_revision.unwrap_or(revision));
            }
            SaveHandoff::Closed => {}
        }
    }

    /// Apply worker save reports. An applied snapshot raises `committed_revision`
    /// only when its revision is newer. A successful ignored snapshot, an
    /// independent health update, and a failed or unknown save clear the handoff
    /// and leave the committed revision unchanged. A newer database revision is
    /// not adopted from an ignored report.
    pub(crate) fn adopt_snapshot_reports(&mut self) {
        let Some(persist) = self.persist.clone() else {
            return;
        };
        for report in persist.take_save_reports() {
            let Some(connection_id) = self.occupancy.get(&report.character_id).copied() else {
                continue;
            };
            let Some(binding) = self.bindings.get_mut(&connection_id) else {
                continue;
            };
            if binding.snapshots.deferred == Some(report.revision) {
                binding.snapshots.deferred = None;
            }
            if let Some(index) = binding
                .snapshots
                .queued
                .iter()
                .position(|queued| *queued == report.revision)
            {
                binding.snapshots.queued.remove(index);
            }
            let _independent_health = report.health_applied;
            if !report.committed || !report.applied {
                continue;
            }
            if report.revision > binding.committed_revision {
                binding.committed_revision = report.revision;
            }
            if report.revision > binding.persistence_revision {
                binding.persistence_revision = report.revision;
            }
        }
    }

    fn note_persistent_restore(&mut self, connection_id: ConnectionId, restore: RestoreIntent) {
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        if binding.character_id.is_none() {
            return;
        }
        binding.restore = restore;
        self.request_save(connection_id);
    }
}

fn logout_snapshot(
    binding: &PlayerBinding,
    ability_cooldowns: Option<Vec<purgatory_persistence::DurableAbilityCooldown>>,
) -> Option<PersistentCharacterSnapshot> {
    let character_id = binding.character_id?;
    Some(PersistentCharacterSnapshot {
        character_id,
        persistence_revision: binding.persistence_revision.saturating_add(1),
        restore: binding.restore.clone(),
        instance_exit: None,
        current_health_milli: binding.stored_health_milli,
        health_revision: binding.health_revision,
        ability_cooldowns,
    })
}

/// Channel-transfer restore target: the map's authored Safe Point (or default).
fn authored_safe_point_intent(registry: &ContentRegistry, map_authored: &str) -> RestoreIntent {
    let point_id = registry
        .map(map_authored)
        .and_then(|map| match &map.restore {
            Some(RestorePolicy::SafePoint { point_id }) => Some(point_id.as_str()),
            _ => None,
        })
        .unwrap_or(DEFAULT_RESTORE_POINT);
    RestoreIntent {
        map_authored: map_authored.to_string(),
        point_id: point_id.to_string(),
        checkpoint_id: None,
    }
}

fn durable_equipment_slot(slot: purgatory_persistence::DurableEquipmentSlot) -> EquipmentSlot {
    use purgatory_persistence::DurableEquipmentSlot as Slot;
    match slot {
        Slot::Headwear => EquipmentSlot::Headwear,
        Slot::Bodywear => EquipmentSlot::Bodywear,
        Slot::Pants => EquipmentSlot::Pants,
        Slot::Gloves => EquipmentSlot::Gloves,
        Slot::Boots => EquipmentSlot::Boots,
        Slot::Weapon => EquipmentSlot::Weapon,
    }
}

impl GameplayOwner {
    fn input_connection(update: &InputUpdate) -> Option<ConnectionId> {
        Some(match update {
            InputUpdate::Command { connection_id, .. }
            | InputUpdate::HeldCancel { connection_id }
            | InputUpdate::InteractOpen { connection_id, .. }
            | InputUpdate::InteractClose { connection_id, .. }
            | InputUpdate::DialogueAdvance { connection_id, .. }
            | InputUpdate::DialogueChoose { connection_id, .. }
            | InputUpdate::PortalActivate { connection_id, .. }
            | InputUpdate::DevTransition { connection_id, .. }
            | InputUpdate::ChangeChannel { connection_id, .. }
            | InputUpdate::DevSetChannel { connection_id, .. }
            | InputUpdate::DevSetSpeed { connection_id, .. }
            | InputUpdate::DevSetJump { connection_id, .. }
            | InputUpdate::DevSpawnNpc { connection_id, .. }
            | InputUpdate::DevSpawnMonster { connection_id, .. }
            | InputUpdate::DevSpawnItem { connection_id, .. }
            | InputUpdate::DevNarrative { connection_id, .. }
            | InputUpdate::Equip { connection_id, .. }
            | InputUpdate::Unequip { connection_id, .. }
            | InputUpdate::DevPresentationOneShot { connection_id, .. }
            | InputUpdate::DevResetPlayer { connection_id }
            | InputUpdate::Respawn { connection_id }
            | InputUpdate::AbilityActivate { connection_id, .. }
            | InputUpdate::AbilityActivateDropped { connection_id, .. }
            | InputUpdate::Pickup { connection_id, .. }
            | InputUpdate::Drop { connection_id, .. } => *connection_id,
        })
    }

    pub fn apply_input(&mut self, update: InputUpdate) -> SeqDecision {
        if let Some(connection_id) = Self::input_connection(&update)
            && self.player_actions_blocked(connection_id)
        {
            return SeqDecision::Stale;
        }
        if matches!(
            &update,
            InputUpdate::InteractOpen { .. }
                | InputUpdate::InteractClose { .. }
                | InputUpdate::DialogueAdvance { .. }
                | InputUpdate::DialogueChoose { .. }
                | InputUpdate::PortalActivate { .. }
                | InputUpdate::DevTransition { .. }
                | InputUpdate::ChangeChannel { .. }
                | InputUpdate::DevSetChannel { .. }
                | InputUpdate::DevSetSpeed { .. }
                | InputUpdate::DevSetJump { .. }
                | InputUpdate::DevSpawnNpc { .. }
                | InputUpdate::DevSpawnMonster { .. }
                | InputUpdate::DevSpawnItem { .. }
                | InputUpdate::DevNarrative { .. }
                | InputUpdate::Equip { .. }
                | InputUpdate::Unequip { .. }
                | InputUpdate::DevPresentationOneShot { .. }
                | InputUpdate::DevResetPlayer { .. }
                | InputUpdate::Respawn { .. }
                | InputUpdate::AbilityActivate { .. }
                | InputUpdate::AbilityActivateDropped { .. }
                | InputUpdate::Pickup { .. }
                | InputUpdate::Drop { .. }
        ) {
            match update {
                InputUpdate::InteractOpen {
                    connection_id,
                    target,
                } => self.handle_interact_open(connection_id, target),
                InputUpdate::InteractClose {
                    connection_id,
                    session_id,
                } => self.handle_interact_close(connection_id, session_id),
                InputUpdate::DialogueAdvance {
                    connection_id,
                    request,
                } => self.handle_dialogue_advance(connection_id, request),
                InputUpdate::DialogueChoose {
                    connection_id,
                    request,
                } => self.handle_dialogue_choice(connection_id, request),
                InputUpdate::PortalActivate {
                    connection_id,
                    target,
                } => self.handle_portal_activate(connection_id, target),
                InputUpdate::DevTransition {
                    connection_id,
                    map_authored,
                    portal_id,
                    reply,
                } => {
                    let result = self.handle_dev_transition(
                        connection_id,
                        &map_authored,
                        portal_id.as_deref(),
                    );
                    let _ = reply.send(result);
                }
                InputUpdate::ChangeChannel {
                    connection_id,
                    channel,
                } => self.handle_change_channel(connection_id, channel),
                InputUpdate::DevSetChannel {
                    connection_id,
                    channel,
                } => self.handle_dev_set_channel(connection_id, channel),
                InputUpdate::DevSetSpeed {
                    connection_id,
                    speed,
                } => self.handle_dev_set_speed(connection_id, speed),
                InputUpdate::DevSetJump {
                    connection_id,
                    jump,
                } => self.handle_dev_set_jump(connection_id, jump),
                InputUpdate::DevSpawnNpc {
                    connection_id,
                    npc_content_id,
                } => self.handle_dev_spawn_npc(connection_id, npc_content_id),
                InputUpdate::DevSpawnMonster {
                    connection_id,
                    monster_content_id,
                } => self.handle_dev_spawn_monster(connection_id, monster_content_id),
                InputUpdate::DevSpawnItem {
                    connection_id,
                    item_content_id,
                    quantity,
                    reply,
                } => {
                    let result =
                        self.handle_dev_spawn_item(connection_id, item_content_id, quantity);
                    let _ = reply.send(result);
                }
                InputUpdate::DevNarrative {
                    connection_id,
                    command,
                    reply,
                } => {
                    let result = self.handle_dev_narrative(connection_id, command);
                    let _ = reply.send(result);
                }
                InputUpdate::Equip {
                    connection_id,
                    request,
                } => self.handle_equip(connection_id, request),
                InputUpdate::Unequip {
                    connection_id,
                    request,
                } => self.handle_unequip(connection_id, request),
                InputUpdate::DevPresentationOneShot {
                    connection_id,
                    kind,
                } => self.handle_dev_presentation_oneshot(connection_id, kind),
                InputUpdate::DevResetPlayer { connection_id } => {
                    self.handle_dev_reset_player(connection_id)
                }
                InputUpdate::Respawn { connection_id } => self.handle_respawn(connection_id),
                InputUpdate::AbilityActivate {
                    connection_id,
                    request,
                } => self.handle_ability_activate(connection_id, request),
                InputUpdate::AbilityActivateDropped { connection_id, seq } => {
                    self.handle_ability_activate_dropped(connection_id, seq)
                }
                InputUpdate::Pickup {
                    connection_id,
                    request,
                } => self.handle_pickup(connection_id, request),
                InputUpdate::Drop {
                    connection_id,
                    request,
                } => self.handle_drop(connection_id, request),
                _ => {}
            }
            return SeqDecision::Accept;
        }
        self.input_received = self.input_received.saturating_add(1);
        match update {
            InputUpdate::HeldCancel { connection_id } => {
                let Some(binding) = self.bindings.get_mut(&connection_id) else {
                    self.input_stale = self.input_stale.saturating_add(1);
                    return SeqDecision::Stale;
                };
                let entity = binding.entity;
                binding.input.held_cancel();
                self.reject_pending_abilities(
                    connection_id,
                    AbilityCommandReject::StaleInputAnchor,
                );
                if self.world.release_portal_reentry(entity) {
                    println!(
                        "6C_PORTAL reentry_unlock actor={entity} reason=held_cancel tick={}",
                        self.ticks
                    );
                }
                SeqDecision::Accept
            }
            InputUpdate::Command {
                connection_id,
                command,
            } => {
                let Some(binding) = self.bindings.get_mut(&connection_id) else {
                    self.input_stale = self.input_stale.saturating_add(1);
                    return SeqDecision::Stale;
                };
                let entity = binding.entity;
                let portal_held = command.portal_held;
                let seq = command.sequence;
                let epoch = command.input_epoch;
                let decision = binding.input.apply(command);
                match decision {
                    SeqDecision::Accept => {
                        self.input_accepted = self.input_accepted.saturating_add(1);
                        if !portal_held && self.world.release_portal_reentry(entity) {
                            println!(
                                "6C_PORTAL reentry_unlock actor={entity} reason=up_released tick={} seq={seq} epoch={epoch}",
                                self.ticks
                            );
                        }
                    }
                    SeqDecision::Duplicate => {
                        self.input_duplicate = self.input_duplicate.saturating_add(1);
                    }
                    SeqDecision::Overflow => {
                        self.input_queue_overflow = self.input_queue_overflow.saturating_add(1);
                    }
                    SeqDecision::Stale | SeqDecision::Gap | SeqDecision::OldEpoch => {
                        self.input_stale = self.input_stale.saturating_add(1)
                    }
                }
                decision
            }
            InputUpdate::InteractOpen { .. }
            | InputUpdate::InteractClose { .. }
            | InputUpdate::DialogueAdvance { .. }
            | InputUpdate::DialogueChoose { .. }
            | InputUpdate::PortalActivate { .. }
            | InputUpdate::DevTransition { .. }
            | InputUpdate::ChangeChannel { .. }
            | InputUpdate::DevSetChannel { .. }
            | InputUpdate::DevSetSpeed { .. }
            | InputUpdate::DevSetJump { .. }
            | InputUpdate::DevSpawnNpc { .. }
            | InputUpdate::DevSpawnMonster { .. }
            | InputUpdate::DevSpawnItem { .. }
            | InputUpdate::DevNarrative { .. }
            | InputUpdate::Equip { .. }
            | InputUpdate::Unequip { .. }
            | InputUpdate::DevPresentationOneShot { .. }
            | InputUpdate::DevResetPlayer { .. }
            | InputUpdate::Respawn { .. }
            | InputUpdate::AbilityActivate { .. }
            | InputUpdate::AbilityActivateDropped { .. }
            | InputUpdate::Pickup { .. }
            | InputUpdate::Drop { .. } => {
                unreachable!(
                    "interaction/dialogue/portal/channel/speed/jump/dev-spawn/equipment/oneshot/reset/ability/pickup/drop handled above"
                )
            }
        }
    }

    pub fn drain(
        &mut self,
        lifecycle: &mut tokio::sync::mpsc::Receiver<LifecycleCmd>,
        input: &mut tokio::sync::mpsc::Receiver<InputUpdate>,
    ) {
        while let Ok(cmd) = lifecycle.try_recv() {
            match cmd {
                LifecycleCmd::BindInput {
                    connection_id,
                    input,
                } => {
                    self.input_mailboxes.insert(connection_id, input);
                }
                LifecycleCmd::Attach {
                    connection_id,
                    replication,
                    interact,
                } => {
                    self.attach(connection_id);
                    if let Some(binding) = self.bindings.get_mut(&connection_id) {
                        binding.replication = replication;
                        binding.interact = interact;
                    }
                    self.send_inventory_snapshot(connection_id);
                    self.send_ability_grants(connection_id);
                }
                LifecycleCmd::Enter {
                    connection_id,
                    character,
                    replication,
                    interact,
                    reply,
                } => {
                    let result = self.enter(connection_id, character, replication, interact);
                    let _ = reply.send(result);
                }
                LifecycleCmd::SetAuthority {
                    connection_id,
                    authority,
                } => self.set_authority(connection_id, authority),
                LifecycleCmd::LoseAuthority { connection_id } => self.lose_authority(connection_id),
                LifecycleCmd::FreezeForReconnect {
                    character_id,
                    reply,
                } => {
                    let frozen = self.freeze_for_reconnect(character_id);
                    if let Err(Ok((connection_id, _, _))) = reply.send(frozen) {
                        // The reconnecting task is gone, so nobody will save
                        // this handoff or complete it: thaw the old session.
                        // (Ported from the review-fix branch, d301c59.)
                        let _ = self.complete_reconnect_stop(connection_id, false);
                    }
                }
                LifecycleCmd::CompleteReconnectStop {
                    connection_id,
                    saved,
                    reply,
                } => {
                    let _ = reply.send(self.complete_reconnect_stop(connection_id, saved));
                }
                LifecycleCmd::FreezeForTransfer {
                    connection_id,
                    reply,
                } => {
                    let _ = reply.send(self.freeze_for_transfer(connection_id));
                }
                LifecycleCmd::CompleteTransferStop {
                    connection_id,
                    moved,
                    saved_revision,
                    reply,
                } => {
                    let _ = reply.send(self.complete_transfer_stop(
                        connection_id,
                        moved,
                        saved_revision,
                    ));
                }
                LifecycleCmd::PrepareLogout {
                    connection_id,
                    reply,
                } => {
                    let _ = reply.send(self.prepare_logout(connection_id));
                }
                LifecycleCmd::StageLogoutHandoff {
                    connection_id,
                    reply,
                } => {
                    let _ = reply.send(self.stage_logout_handoff(connection_id));
                }
                LifecycleCmd::ConfirmStagedLogout {
                    connection_id,
                    reply,
                } => {
                    let _ = reply.send(self.confirm_staged_logout(connection_id));
                }
                LifecycleCmd::EnterRestored {
                    connection_id,
                    owned,
                    runtime_channel,
                    authority,
                    lease_deadline,
                    replication,
                    interact,
                    reply,
                } => {
                    let result = self.enter_restored(
                        connection_id,
                        owned,
                        runtime_channel,
                        authority,
                        replication,
                        interact,
                        lease_deadline,
                    );
                    let _ = reply.send(result);
                }
                LifecycleCmd::NoteLeaseDeadline {
                    connection_id,
                    deadline,
                } => self.note_lease_deadline(connection_id, deadline),
                LifecycleCmd::NoteChannelDeadline { deadline } => {
                    self.note_channel_deadline(deadline);
                }
                LifecycleCmd::InstallReservedIds { ids } => match ids {
                    Ok(ids) => self.install_reserved_ids(ids),
                    Err(err) => self.fail_id_replenish(&err),
                },
                LifecycleCmd::LoseAllAuthority => self.lose_all_authority(),
                LifecycleCmd::AbandonAdmission {
                    connection_id,
                    reply,
                } => {
                    self.unlink(connection_id, false);
                    let _ = reply.send(());
                }
                LifecycleCmd::BeginDurable {
                    connection_id,
                    reply,
                } => {
                    let _ = reply.send(self.begin_durable(connection_id));
                }
                LifecycleCmd::FinishDurable {
                    connection_id,
                    revision,
                } => self.finish_durable(connection_id, revision),
                LifecycleCmd::Detach { connection_id } => self.detach(connection_id),
                LifecycleCmd::SettleDurable { token, result } => {
                    self.settle_durable(token, result);
                }
                LifecycleCmd::ReconcileDurable {
                    connection_id,
                    revision,
                    restore,
                } => match restore {
                    Ok(restore) => {
                        if !self.complete_reconcile(connection_id, revision, restore) {
                            eprintln!(
                                "PURGATORY durable reconcile could not apply the committed character"
                            );
                        }
                    }
                    Err(err) => {
                        eprintln!("PURGATORY durable reconcile read failed: {err}");
                    }
                },
            }
        }
        let shared_depth = input.len();
        while let Ok(update) = input.try_recv() {
            let _ = self.apply_input(update);
        }
        let mailbox_depth = self.drain_input_mailboxes();
        self.input_depth_at_drain = shared_depth.max(mailbox_depth) as u64;
    }

    /// Results dropped because a connection's interact channel was full.
    #[must_use]
    pub fn interact_results_dropped(&self) -> u64 {
        self.interact_results_dropped.load(Ordering::Relaxed)
    }

    /// One-shots dropped by the per-connection budget or a full channel.
    #[must_use]
    pub fn oneshots_dropped(&self) -> u64 {
        self.oneshots_dropped.load(Ordering::Relaxed)
    }

    /// Queue a result the client waits for. A full channel drops it and is
    /// counted in [`Self::interact_results_dropped`]; a closed channel is a
    /// connection that is going away and is not counted.
    fn deliver_result(
        &self,
        tx: &tokio::sync::mpsc::Sender<ServerControl>,
        event: ServerControl,
    ) -> bool {
        match tx.try_send(event) {
            Ok(()) => true,
            Err(tokio::sync::mpsc::error::TrySendError::Full(_)) => {
                self.interact_results_dropped
                    .fetch_add(1, Ordering::Relaxed);
                false
            }
            Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    /// Queue a presentation one-shot on the lossy path: at most
    /// [`ONESHOT_QUEUE_BUDGET`] of them wait in the channel at once, so the
    /// rest of its slots stay free for [`Self::deliver_result`].
    fn deliver_oneshot(
        &self,
        tx: &tokio::sync::mpsc::Sender<ServerControl>,
        event: ServerControl,
    ) -> bool {
        // Slots in use now. Results share them, so this counts them too and
        // the budget only ever makes a one-shot drop earlier, never later.
        let queued = tx.max_capacity().saturating_sub(tx.capacity());
        let budget = ONESHOT_QUEUE_BUDGET.min(tx.max_capacity() / 2);
        if queued >= budget || tx.try_send(event).is_err() {
            self.oneshots_dropped.fetch_add(1, Ordering::Relaxed);
            return false;
        }
        true
    }

    /// Deepest input queue at the start of the last drain: the shared queue
    /// or the fullest connection mailbox, whichever held more.
    #[must_use]
    pub fn input_depth_at_drain(&self) -> u64 {
        self.input_depth_at_drain
    }

    /// Apply everything queued in each connection's mailbox. A mailbox holds
    /// at most [`CONNECTION_INPUT_MAILBOX_CAP`] updates, so one connection's
    /// share of a tick is bounded, and a full mailbox stalls only that
    /// connection's control reader, never another connection or any
    /// connection's outbound replication.
    /// Returns the largest number of updates one mailbox held when its drain
    /// began.
    fn drain_input_mailboxes(&mut self) -> usize {
        let mut mailboxes = std::mem::take(&mut self.input_mailboxes);
        let mut deepest = 0usize;
        mailboxes.retain(|_, rx| {
            deepest = deepest.max(rx.len());
            loop {
                match rx.try_recv() {
                    Ok(update) => {
                        let _ = self.apply_input(update);
                    }
                    Err(tokio::sync::mpsc::error::TryRecvError::Empty) => break true,
                    Err(tokio::sync::mpsc::error::TryRecvError::Disconnected) => break false,
                }
            }
        });
        // A BindInput applied during this drain cannot exist (lifecycle is
        // drained first), so nothing in `self.input_mailboxes` is lost here.
        debug_assert!(self.input_mailboxes.is_empty());
        self.input_mailboxes = mailboxes;
        deepest
    }

    /// Whether a same-process reconnect has frozen this connection (tests).
    #[cfg(test)]
    #[must_use]
    pub fn is_reconnect_frozen(&self, connection_id: ConnectionId) -> bool {
        self.bindings
            .get(&connection_id)
            .is_some_and(|binding| binding.reconnect_frozen)
    }

    /// Number of bound input mailboxes (tests).
    #[cfg(test)]
    #[must_use]
    pub fn input_mailbox_count(&self) -> usize {
        self.input_mailboxes.len()
    }

    /// 6G.6 capacity artifact: interest-invalidation locality snapshot.
    #[must_use]
    pub fn world_interest_locality(&self) -> purgatory_common::InterestLocalitySnapshot {
        self.world.interest_locality_snapshot()
    }

    /// 6G.7B capacity artifact: replication dirty fan-out discovery snapshot.
    #[must_use]
    pub fn replication_fanout_snapshot(&self) -> purgatory_common::ReplicationFanoutSnapshot {
        self.replication_fanout_accounting.snapshot()
    }

    pub fn set_tick_overrun_hint(&mut self, overrun: bool) {
        self.tick_overrun_hint = overrun;
    }

    /// One simulation tick for every attached player. Packet count is irrelevant.
    /// Returns coarse domain timings for capacity characterization (6G.2).
    pub fn simulate_tick(&mut self, dt: f32) -> TickDomainSample {
        let tick_t0 = std::time::Instant::now();
        let mut sample = TickDomainSample::default();
        self.persist_enqueue_us = 0;
        let detail = purgatory_common::capacity_detail_enabled();

        let tick = SimulationTick::from_count(self.ticks.saturating_add(1));
        let map_a = self.map_a_address();

        let mut drain_us = purgatory_simulation::DrainApplyTiming::default();
        if detail {
            // Phase 7.5A: fold begin_tick / gauge refresh into lifecycle leaf.
            let t0 = std::time::Instant::now();
            self.world.begin_tick(tick);
            self.load_pressure.maintain(&mut self.world, map_a, tick);
            if !self.load_pressure.is_active() {
                self.maybe_arm_runtime_probe(tick);
            }
            self.stop_uncommitted_player_actions();
            sample.entity_lifecycle += t0.elapsed();
            drain_us = drain_us.saturating_add(self.world.drain_critical_scheduler());
        } else {
            let services_t0 = std::time::Instant::now();
            self.world.begin_tick(tick);
            self.load_pressure.maintain(&mut self.world, map_a, tick);
            if !self.load_pressure.is_active() {
                self.maybe_arm_runtime_probe(tick);
            }
            self.stop_uncommitted_player_actions();
            self.world.drain_critical_scheduler();
            sample.gameplay_services += services_t0.elapsed();
        }

        let input_t0 = std::time::Instant::now();
        let channel_expired = Self::deadline_expired(self.channel_deadline);
        let dead_actors: HashSet<EntityId> = self
            .bindings
            .values()
            .filter(|binding| {
                self.world
                    .health_of(binding.entity)
                    .is_some_and(|health| health.is_dead())
            })
            .map(|binding| binding.entity)
            .collect();
        let ids: Vec<(
            ConnectionId,
            EntityId,
            PlayerInput,
            bool,
            bool,
            Vec<AbilityActivateRequest>,
        )> = self
            .bindings
            .iter_mut()
            .map(|(cid, binding)| {
                let stopped = Self::control_ended(channel_expired, binding);
                let dead = dead_actors.contains(&binding.entity);
                if stopped || dead {
                    binding.input.neutralize_held();
                }
                let gated = binding.input.input_gated();
                let reason = binding.input.input_gate_reason();
                let entity = binding.entity;
                let player_input = if stopped {
                    PlayerInput::idle()
                } else {
                    binding.input.take_for_tick()
                };
                let ack = binding.input.last_acknowledged();
                let mut due_abilities = Vec::new();
                if !stopped {
                    while binding.pending_abilities.front().is_some_and(|request| {
                        request.input_epoch == binding.input.input_epoch
                            && request.input_sequence <= ack
                    }) {
                        due_abilities.push(
                            binding
                                .pending_abilities
                                .pop_front()
                                .expect("front checked"),
                        );
                    }
                }
                if gated && !binding.input.input_gated() {
                    println!("6D_INPUT unlock actor={entity} reason={reason:?}");
                }
                (*cid, entity, player_input, gated, stopped, due_abilities)
            })
            .collect();
        sample.commands_input += input_t0.elapsed();

        let move_t0 = std::time::Instant::now();
        for (connection_id, entity, player_input, gated, stopped, due_abilities) in ids {
            if let Some((_, player)) = self.world.player_parts_mut_for(entity) {
                if gated {
                    player.velocity = [0.0, 0.0];
                } else if stopped {
                    player.velocity[0] = 0.0;
                }
            }
            self.world
                .note_player_horizontal_intent(entity, player_input.move_axis);
            for request in due_abilities {
                self.finish_ability_activation(connection_id, request);
            }
            self.world.tick_player(entity, dt, player_input);
        }
        sample.simulation_movement += move_t0.elapsed();

        let npc_t0 = std::time::Instant::now();
        self.world.tick_npcs(dt);
        self.load_pressure.drive_npc_workload(&mut self.world, tick);
        sample.npc_activity += npc_t0.elapsed();

        if detail {
            let life_t0 = std::time::Instant::now();
            self.world.maintain_portal_reentry();
            let closed = self.world.maintain_interaction_sessions();
            self.emit_closed(closed);
            self.fanout_presentation_runtime_events();
            sample.entity_lifecycle += life_t0.elapsed();
            let cad_t0 = std::time::Instant::now();
            self.world.pump_cadence();
            sample.cadence += cad_t0.elapsed();
            drain_us = drain_us.saturating_add(self.world.drain_deferred_scheduler());
            sample.scheduler += Duration::from_micros(drain_us.scheduler_us);
            sample.actions += Duration::from_micros(drain_us.actions_us);
            sample.effects += Duration::from_micros(drain_us.effects_us);
            sample.entity_lifecycle += Duration::from_micros(drain_us.lifecycle_us);
            sample.scheduler += Duration::from_micros(drain_us.other_us);
        } else {
            let services2_t0 = std::time::Instant::now();
            self.world.maintain_portal_reentry();
            let closed = self.world.maintain_interaction_sessions();
            self.emit_closed(closed);
            self.fanout_presentation_runtime_events();
            self.world.pump_cadence();
            self.world.drain_deferred_scheduler();
            sample.gameplay_services += services2_t0.elapsed();
        }

        self.persist_changed_health();
        self.ticks = tick.get();
        let pub_t = self.publish_snapshots(detail);
        sample.spatial_aoi += Duration::from_micros(pub_t.aoi_us);
        sample.replication_discover += Duration::from_micros(pub_t.discover_us);
        if detail {
            sample.replication_policy += Duration::from_micros(pub_t.policy_us);
            sample.replication_encode += Duration::from_micros(pub_t.encode_us);
            sample.replication_enqueue += Duration::from_micros(pub_t.enqueue_us);
        } else {
            sample.replication += Duration::from_micros(pub_t.replicate_us);
        }
        self.retry_owner_private_delivery();
        sample.persistence_enqueue += Duration::from_micros(self.persist_enqueue_us);
        sample.total = tick_t0.elapsed();
        sample
    }

    fn maybe_arm_runtime_probe(&mut self, tick: SimulationTick) {
        if !self.runtime_probe.enabled || self.runtime_probe.armed {
            return;
        }
        self.runtime_probe.armed = true;
        let _ = self.world.register_cadence(Cadence::EveryN { n: 30 }, 6);
        let due = tick.saturating_add_ticks(30);
        let req = RuntimeSpawnRequest::transient_at(self.map_a_address())
            .with_transform(Transform::from_position([self.map_a_spawn()[0] + 6.0, 2.0]))
            .visible();
        if self
            .world
            .schedule_spawn(req, due, ScheduleOwner::World, WorkLane::Deferred)
            .is_some()
        {
            println!("6F_PROBE scheduled visible generic at tick {}", due.get());
        }
    }

    fn command_actor(
        &mut self,
        connection_id: ConnectionId,
        class: CommandClass,
    ) -> Result<EntityId, CommandDenial> {
        let Some(binding) = self.bindings.get(&connection_id) else {
            self.command_rejects_other = self.command_rejects_other.saturating_add(1);
            return Err(CommandDenial::Disconnected);
        };
        let transition = binding.input.input_gate_reason();
        let busy = self.world.active_action(binding.entity).is_some();
        match validate_command_preamble(Some(binding.entity), transition, busy, class) {
            Ok(actor) => Ok(actor),
            Err(denial) => {
                if denial.is_gate() {
                    self.command_rejects_gate = self.command_rejects_gate.saturating_add(1);
                } else {
                    self.command_rejects_other = self.command_rejects_other.saturating_add(1);
                }
                Err(denial)
            }
        }
    }

    fn begin_transition_input_barrier(
        &mut self,
        connection_id: ConnectionId,
        reason: InputGateReason,
    ) {
        self.reject_pending_abilities(connection_id, AbilityCommandReject::StaleInputAnchor);
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        let entity = binding.entity;
        binding.input.lock_transition(reason);
        if let Some(action) = self.world.active_action(entity) {
            let _ = self.world.end_action(action.id, ActionEnd::Interrupted);
        }
        if let Some((_, player)) = self.world.player_parts_mut_for(entity) {
            player.velocity = [0.0, 0.0];
        }
        println!(
            "6D_INPUT barrier actor={entity} reason={reason:?} ticks={}",
            reason.lock_ticks()
        );
    }

    fn map_b_address(&self) -> WorldAddress {
        world_address_for_map(
            &self.registry,
            MAP2,
            ChannelId::DEFAULT,
            InstanceId::DEFAULT,
        )
        .expect("MAP2 registered")
    }

    fn map_a_address(&self) -> WorldAddress {
        world_address_for_map(
            &self.registry,
            MAP1,
            ChannelId::DEFAULT,
            InstanceId::DEFAULT,
        )
        .expect("MAP1 registered")
    }

    fn map_a_spawn(&self) -> [f32; 2] {
        self.registry
            .map(MAP1_AUTHORED)
            .and_then(|map| map.spawn_points.iter().find(|spawn| spawn.id == "default"))
            .map(|spawn| spawn.position)
            .expect("MAP1 default spawn")
    }

    fn default_spawn_for_actor(&self, actor: EntityId) -> Option<(WorldAddress, [f32; 2])> {
        let address = self.world.address_of(actor)?;
        let map = self.registry.map_by_map_id(address.map)?;
        let position = spawn_point_position(&self.registry, &map.authored_id, "default")?;
        Some((address, position))
    }

    fn ensure_dev_transition_map(
        &mut self,
        actor: EntityId,
        map_authored: &str,
    ) -> Result<WorldAddress, InteractionReject> {
        let dest_content = self
            .registry
            .map(map_authored)
            .map(|map| map.content_id)
            .ok_or(InteractionReject::Unavailable)?;
        let current = self
            .world
            .address_of(actor)
            .ok_or(InteractionReject::Unavailable)?;
        let dest = world_address_for_map(
            &self.registry,
            dest_content,
            current.channel,
            current.instance,
        )
        .ok_or(InteractionReject::Unavailable)?;
        let plan = map_plan(&self.registry, map_authored, dest)
            .map_err(|_| InteractionReject::Unavailable)?;
        self.world
            .ensure_map(&plan)
            .map_err(|_| InteractionReject::Unavailable)?;
        Ok(dest)
    }

    fn finalize_map_transition(
        &mut self,
        connection_id: ConnectionId,
        actor: EntityId,
        dest: WorldAddress,
        anchor: [f32; 2],
        portal_lock: Option<EntityId>,
    ) -> Result<(), InteractionReject> {
        let pos = self.standing_pose_on_map(dest, anchor[0]).unwrap_or(anchor);
        if !self.world.transition_entity(actor, dest, pos) {
            return Err(InteractionReject::Unavailable);
        }
        let floor_id = self
            .world
            .iter_platforms()
            .find(|v| {
                self.world
                    .address_of(v.id)
                    .is_some_and(|a| a.compatible_with(dest))
                    && pos[0] >= v.aabb().min_x()
                    && pos[0] <= v.aabb().max_x()
            })
            .map(|v| v.id);
        if let Some(floor_id) = floor_id
            && let Some((_, player)) = self.world.player_parts_mut_for(actor)
        {
            player.grounded = true;
            player.grounded_on = Some(floor_id);
            player.velocity = [0.0, 0.0];
        }
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            self.interest_fanout.clear_observer(binding.entity);
            binding.interest.bump_epoch();
            if let Some(pipe) = &binding.replication {
                pipe.purge_older_than(binding.interest.epoch);
            }
            if binding.input.bump_epoch().is_none() {
                return Err(InteractionReject::Unavailable);
            }
        }
        self.begin_transition_input_barrier(connection_id, InputGateReason::MapTransition);
        if let Some(portal) = portal_lock {
            self.world.lock_portal_reentry(actor, portal);
        } else {
            self.world.release_portal_reentry(actor);
        }
        let epoch = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.interest.epoch)
            .unwrap_or(0);
        let pose = self
            .world
            .transform_of(actor)
            .map(|transform| transform.position)
            .unwrap_or(pos);
        println!(
            "6D_POSE server_dest_ready actor={actor} dest={dest} pose=({:.3},{:.3}) epoch={epoch} before_tick=true",
            pose[0], pose[1]
        );
        self.publish_snapshots(false);
        Ok(())
    }

    fn handle_dev_transition(
        &mut self,
        connection_id: ConnectionId,
        map_authored: &str,
        portal_id: Option<&str>,
    ) -> Result<(), String> {
        let actor = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
            .ok_or_else(|| format!("connection {connection_id} has no gameplay binding"))?;
        match self.registry.map(map_authored) {
            None => return Err(format!("unknown authored map {map_authored}")),
            Some(map) if !map.is_gameplay_ready() => {
                return Err(format!("GAMEPLAY NOT READY · {map_authored}"));
            }
            Some(_) => {}
        }
        let dest = self
            .ensure_dev_transition_map(actor, map_authored)
            .map_err(|_| format!("cannot prepare authored map {map_authored}"))?;

        if let Some(portal_id) = portal_id {
            let portal_content = self
                .registry
                .portal_content_id(map_authored, portal_id)
                .ok_or_else(|| format!("portal {portal_id} is not placed on {map_authored}"))?;
            let portal = self
                .world
                .entity_with_content_at(dest, portal_content)
                .ok_or_else(|| {
                    format!("portal {portal_id} did not instantiate on {map_authored}")
                })?;
            let anchor = self
                .world
                .transform_of(portal)
                .map(|transform| transform.position)
                .ok_or_else(|| format!("portal {portal_id} has no runtime transform"))?;
            self.finalize_map_transition(connection_id, actor, dest, anchor, Some(portal))
                .map_err(|_| format!("transition to {map_authored} · {portal_id} failed"))?;
        } else {
            let map = self
                .registry
                .map(map_authored)
                .ok_or_else(|| format!("unknown authored map {map_authored}"))?;
            let spawn = map
                .spawn_points
                .iter()
                .find(|spawn| spawn.id == "default")
                .or_else(|| map.spawn_points.first())
                .map(|spawn| spawn.position)
                .ok_or_else(|| format!("GAMEPLAY NOT READY · {map_authored}"))?;
            self.finalize_map_transition(connection_id, actor, dest, spawn, None)
                .map_err(|_| format!("transition to {map_authored} · Default Spawn failed"))?;
        }
        Ok(())
    }

    fn apply_content_transition(
        &mut self,
        connection_id: ConnectionId,
        actor: EntityId,
        tr: &purgatory_content::TransitionRef,
    ) -> Result<EntityId, InteractionReject> {
        let dest_portal_content = self
            .registry
            .portal_content_id(&tr.map_authored, &tr.portal_authored)
            .ok_or(InteractionReject::Unavailable)?;
        let dest = self.ensure_dev_transition_map(actor, &tr.map_authored)?;
        let Some(dest_portal) = self.world.entity_with_content_at(dest, dest_portal_content) else {
            return Err(InteractionReject::Unavailable);
        };
        let Some(portal_pos) = self.world.transform_of(dest_portal).map(|t| t.position) else {
            return Err(InteractionReject::Unavailable);
        };
        self.finalize_map_transition(connection_id, actor, dest, portal_pos, Some(dest_portal))?;
        Ok(dest_portal)
    }

    fn standing_pose_on_map(&self, address: WorldAddress, x: f32) -> Option<[f32; 2]> {
        let view = self.world.iter_platforms().find(|v| {
            self.world
                .address_of(v.id)
                .is_some_and(|a| a.compatible_with(address))
                && v.platform.surface_y_at(v.transform, x).is_some()
        })?;
        let surface_y = view.platform.surface_y_at(view.transform, x)?;
        Some(
            PlayerState::standing_on_at(view.id, surface_y, x)
                .0
                .position,
        )
    }

    fn handle_equip(&mut self, connection_id: ConnectionId, request: EquipRequest) {
        self.handle_equipment_request(
            connection_id,
            request.seq,
            request.slot,
            Some(request.item_instance_id),
        );
    }

    fn handle_unequip(&mut self, connection_id: ConnectionId, request: UnequipRequest) {
        self.handle_equipment_request(connection_id, request.seq, request.slot, None);
    }

    fn handle_equipment_request(
        &mut self,
        connection_id: ConnectionId,
        seq: u32,
        slot: u8,
        item_instance_id: Option<purgatory_common::ItemInstanceId>,
    ) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        match SessionInput::classify(binding.last_equipment_seq, seq) {
            SeqDecision::Duplicate => {
                if let Some(event) = binding.last_equipment_result {
                    self.send_equipment_notice(connection_id, event);
                }
                return;
            }
            SeqDecision::Stale => {
                self.send_equipment_notice(
                    connection_id,
                    ServerEquipment::Rejected {
                        seq,
                        reason: EquipmentRejectReason::StaleRequest,
                    },
                );
                return;
            }
            SeqDecision::Gap | SeqDecision::Overflow | SeqDecision::OldEpoch => {
                self.send_equipment_notice(
                    connection_id,
                    ServerEquipment::Rejected {
                        seq,
                        reason: EquipmentRejectReason::InvalidRequest,
                    },
                );
                return;
            }
            SeqDecision::Accept => {}
        }

        if self.stages_durable(connection_id) {
            self.stage_equipment(connection_id, seq, slot, item_instance_id);
            return;
        }

        let grants_before = self
            .bindings
            .get(&connection_id)
            .map(|binding| self.world.granted_abilities(binding.entity))
            .unwrap_or_default();
        let result = self.apply_equipment_mutation(connection_id, slot, item_instance_id);
        let event = match result {
            Ok(()) => ServerEquipment::Accepted { seq },
            Err(reason) => ServerEquipment::Rejected { seq, reason },
        };
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.last_equipment_seq = Some(seq);
            binding.last_equipment_result = Some(event);
        }
        self.send_equipment_notice(connection_id, event);
        if matches!(event, ServerEquipment::Accepted { .. }) {
            self.send_inventory_snapshot(connection_id);
            let grants_changed = self.bindings.get(&connection_id).is_some_and(|binding| {
                self.world.granted_abilities(binding.entity) != grants_before
            });
            if grants_changed {
                self.send_ability_grants(connection_id);
            }
        }
    }

    fn send_ability_result(
        &self,
        tx: Option<&tokio::sync::mpsc::Sender<ServerControl>>,
        event: ServerAbility,
    ) {
        if let Some(tx) = tx
            && !self.deliver_result(tx, ServerControl::Ability(event))
        {
            println!("9C_ABILITY response dropped (interact channel full or closed)");
        }
    }

    fn reject_pending_abilities(
        &mut self,
        connection_id: ConnectionId,
        reason: AbilityCommandReject,
    ) {
        let Some(binding) = self.bindings.get_mut(&connection_id) else {
            return;
        };
        let interact_tx = binding.interact.clone();
        let pending = std::mem::take(&mut binding.pending_abilities);
        let mut events = Vec::with_capacity(pending.len());
        for request in pending {
            let event = ServerAbility::Rejected {
                seq: request.seq,
                reason,
            };
            if binding.last_ability_seq == Some(request.seq) {
                binding.last_ability_result = Some(event);
            }
            events.push(event);
        }
        for event in events {
            self.send_ability_result(interact_tx.as_ref(), event);
        }
    }

    fn handle_ability_activate_dropped(&mut self, connection_id: ConnectionId, seq: u32) {
        let reply = {
            let Some(binding) = self.bindings.get_mut(&connection_id) else {
                return;
            };
            let tx = binding.interact.clone();
            match SessionInput::classify(binding.last_ability_seq, seq) {
                // The dropped command is the next legal seq. Consume it so the
                // client's following seq is Accept, and cache this Busy result
                // with that seq (#149).
                SeqDecision::Accept => {
                    let event = ServerAbility::Rejected {
                        seq,
                        reason: AbilityCommandReject::Busy,
                    };
                    binding.last_ability_seq = Some(seq);
                    binding.last_ability_result = Some(event);
                    Some((tx, event))
                }
                // Idempotent replay. A second copy must not replace the cached
                // result of the command this seq already names.
                SeqDecision::Duplicate => binding.last_ability_result.map(|event| (tx, event)),
                // Gap and stale do not consume a seq. Leave the previous
                // command's seq and cached result paired.
                SeqDecision::Stale => Some((
                    tx,
                    ServerAbility::Rejected {
                        seq,
                        reason: AbilityCommandReject::StaleRequest,
                    },
                )),
                SeqDecision::Gap | SeqDecision::Overflow | SeqDecision::OldEpoch => Some((
                    tx,
                    ServerAbility::Rejected {
                        seq,
                        reason: AbilityCommandReject::InvalidRequest,
                    },
                )),
            }
        };
        if let Some((tx, event)) = reply {
            self.send_ability_result(tx.as_ref(), event);
        }
    }

    fn handle_ability_activate(
        &mut self,
        connection_id: ConnectionId,
        request: AbilityActivateRequest,
    ) {
        let interact_tx = self
            .bindings
            .get(&connection_id)
            .and_then(|b| b.interact.clone());
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        match SessionInput::classify(binding.last_ability_seq, request.seq) {
            SeqDecision::Duplicate => {
                if let Some(event) = binding.last_ability_result {
                    self.send_ability_result(interact_tx.as_ref(), event);
                }
                return;
            }
            SeqDecision::Stale => {
                self.send_ability_result(
                    interact_tx.as_ref(),
                    ServerAbility::Rejected {
                        seq: request.seq,
                        reason: AbilityCommandReject::StaleRequest,
                    },
                );
                return;
            }
            SeqDecision::Gap | SeqDecision::Overflow | SeqDecision::OldEpoch => {
                self.send_ability_result(
                    interact_tx.as_ref(),
                    ServerAbility::Rejected {
                        seq: request.seq,
                        reason: AbilityCommandReject::InvalidRequest,
                    },
                );
                return;
            }
            SeqDecision::Accept => {}
        }

        let input_epoch = binding.input.input_epoch;
        let last_ack = binding.input.last_acknowledged();
        let last_received = binding.input.last_received_seq.unwrap_or(0);
        let next_input = last_received.saturating_add(1);
        let pending_full = binding.pending_abilities.len() >= 8;
        let interact_tx = binding.interact.clone();
        let actor = binding.entity;
        let resolved_ability_id = match self.resolve_requested_ability_id(actor, request.ability_id)
        {
            Ok(id) => id,
            Err(reason) => {
                let event = ServerAbility::Rejected {
                    seq: request.seq,
                    reason,
                };
                if let Some(binding) = self.bindings.get_mut(&connection_id) {
                    binding.last_ability_seq = Some(request.seq);
                    binding.last_ability_result = Some(event);
                }
                self.send_ability_result(interact_tx.as_ref(), event);
                return;
            }
        };
        let duplicate_pending_ability = binding.pending_abilities.iter().any(|pending| {
            self.resolve_requested_ability_id(actor, pending.ability_id)
                .ok()
                .unwrap_or(pending.ability_id)
                == resolved_ability_id
        });
        let dash_pending = binding
            .pending_abilities
            .iter()
            .any(|pending| pending.ability_id == live_dash_id());
        let dash_action_active = self.world.active_action(actor).is_some_and(|action| {
            matches!(
                action.kind,
                ActionKind::Ability { id } if id == live_dash_id()
            )
        });
        let reject = if request.input_epoch < input_epoch || request.input_sequence <= last_ack {
            Some(AbilityCommandReject::StaleInputAnchor)
        } else if request.input_epoch != input_epoch
            || request.input_sequence > next_input
            || pending_full
        {
            Some(AbilityCommandReject::InvalidInputAnchor)
        } else if dash_pending
            || duplicate_pending_ability
            || self.world.player_dash_of(actor).is_some()
            || dash_action_active
        {
            Some(AbilityCommandReject::Busy)
        } else {
            match self.registry.ability_by_id(resolved_ability_id) {
                None => Some(AbilityCommandReject::UnknownAbility),
                Some(def) if !self.world.ability_granted(actor, def.id) => {
                    Some(AbilityCommandReject::NotGranted)
                }
                Some(def)
                    if matches!(def.activation, AbilityActivation::Independent)
                        != request.selected.is_none() =>
                {
                    Some(AbilityCommandReject::InvalidActivation)
                }
                Some(_) => None,
            }
        };
        if let Some(reason) = reject {
            let event = ServerAbility::Rejected {
                seq: request.seq,
                reason,
            };
            if let Some(binding) = self.bindings.get_mut(&connection_id) {
                binding.last_ability_seq = Some(request.seq);
                binding.last_ability_result = Some(event);
            }
            self.send_ability_result(interact_tx.as_ref(), event);
            return;
        }

        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.last_ability_seq = Some(request.seq);
            binding.last_ability_result = None;
            binding.pending_abilities.push_back(request);
        }
    }

    fn finish_ability_activation(
        &mut self,
        connection_id: ConnectionId,
        request: AbilityActivateRequest,
    ) {
        let event = match self.apply_ability_activate(connection_id, request) {
            Ok(()) => ServerAbility::Accepted { seq: request.seq },
            Err(reason) => ServerAbility::Rejected {
                seq: request.seq,
                reason,
            },
        };
        let interact_tx = self
            .bindings
            .get(&connection_id)
            .and_then(|binding| binding.interact.clone());
        if let Some(binding) = self.bindings.get_mut(&connection_id)
            && binding.last_ability_seq == Some(request.seq)
        {
            binding.last_ability_result = Some(event);
        }
        self.send_ability_result(interact_tx.as_ref(), event);
        if matches!(event, ServerAbility::Accepted { .. }) {
            self.fanout_presentation_runtime_events();
        }
    }

    fn handle_pickup(&mut self, connection_id: ConnectionId, request: PickupRequest) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        match SessionInput::classify(binding.last_pickup_seq, request.seq) {
            SeqDecision::Duplicate => {
                if let Some(event) = binding.last_pickup_result {
                    self.send_item_result(connection_id, event);
                }
                return;
            }
            SeqDecision::Stale => {
                self.send_item_result(
                    connection_id,
                    ServerItem::PickupRejected {
                        seq: request.seq,
                        reason: PickupRejectReason::StaleRequest,
                    },
                );
                return;
            }
            SeqDecision::Gap | SeqDecision::Overflow | SeqDecision::OldEpoch => {
                self.send_item_result(
                    connection_id,
                    ServerItem::PickupRejected {
                        seq: request.seq,
                        reason: PickupRejectReason::InvalidRequest,
                    },
                );
                return;
            }
            SeqDecision::Accept => {}
        }

        if self.stages_durable(connection_id) {
            self.stage_pickup(connection_id, request);
            return;
        }

        let result = self.apply_pickup(connection_id, request.target);
        let event = match result {
            Ok((item_instance_id, slot)) => ServerItem::PickupAccepted {
                seq: request.seq,
                item_instance_id,
                slot,
            },
            Err(reason) => ServerItem::PickupRejected {
                seq: request.seq,
                reason,
            },
        };
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.last_pickup_seq = Some(request.seq);
            binding.last_pickup_result = Some(event);
        }
        self.send_item_result(connection_id, event);
        if matches!(event, ServerItem::PickupAccepted { .. }) {
            self.send_inventory_snapshot(connection_id);
        }
    }

    fn handle_drop(&mut self, connection_id: ConnectionId, request: DropRequest) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        match SessionInput::classify(binding.last_drop_seq, request.seq) {
            SeqDecision::Duplicate => {
                if let Some(event) = binding.last_drop_result {
                    self.send_item_result(connection_id, event);
                }
                return;
            }
            SeqDecision::Stale => {
                self.send_item_result(
                    connection_id,
                    ServerItem::DropRejected {
                        seq: request.seq,
                        reason: DropRejectReason::StaleRequest,
                    },
                );
                return;
            }
            SeqDecision::Gap | SeqDecision::Overflow | SeqDecision::OldEpoch => {
                self.send_item_result(
                    connection_id,
                    ServerItem::DropRejected {
                        seq: request.seq,
                        reason: DropRejectReason::InvalidRequest,
                    },
                );
                return;
            }
            SeqDecision::Accept => {}
        }

        if self.stages_durable(connection_id) {
            self.stage_drop(connection_id, request);
            return;
        }

        let event = match self.apply_drop(connection_id, request.item_instance_id) {
            Ok(()) => {
                self.note_player_ground(request.item_instance_id);
                ServerItem::DropAccepted { seq: request.seq }
            }
            Err(reason) => ServerItem::DropRejected {
                seq: request.seq,
                reason,
            },
        };
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            binding.last_drop_seq = Some(request.seq);
            binding.last_drop_result = Some(event);
        }
        self.send_item_result(connection_id, event);
        if matches!(event, ServerItem::DropAccepted { .. }) {
            self.send_inventory_snapshot(connection_id);
        }
    }

    fn apply_pickup(
        &mut self,
        connection_id: ConnectionId,
        target: WireEntityId,
    ) -> Result<(purgatory_common::ItemInstanceId, u16), PickupRejectReason> {
        let actor = self
            .command_actor(connection_id, CommandClass::Pickup)
            .map_err(|_| PickupRejectReason::StateBlocked)?;
        let target_entity = super::snapshot::from_wire_id(target);
        let Some(item) = self.world.item_instance_at_world_drop(target_entity) else {
            return Err(PickupRejectReason::TargetMissing);
        };
        if !self.ground_collectible(connection_id, item) {
            return Err(PickupRejectReason::StateBlocked);
        }
        let picked = self
            .world
            .pickup_world_drop(actor, target_entity)
            .map_err(|reason| match reason {
                ItemRuntimeError::PickupTargetMissing(_)
                | ItemRuntimeError::MissingItem(_)
                | ItemRuntimeError::InvalidPickupActor => PickupRejectReason::TargetMissing,
                ItemRuntimeError::PickupWrongAddress => PickupRejectReason::WrongAddress,
                ItemRuntimeError::PickupOutOfRange => PickupRejectReason::OutOfRange,
                ItemRuntimeError::InventoryFull(_) => PickupRejectReason::InventoryFull,
                _ => PickupRejectReason::InvalidRequest,
            })?;
        self.forget_ground_item(item);
        Ok(picked)
    }

    fn apply_drop(
        &mut self,
        connection_id: ConnectionId,
        item_instance_id: purgatory_common::ItemInstanceId,
    ) -> Result<(), DropRejectReason> {
        let actor = self
            .command_actor(connection_id, CommandClass::Drop)
            .map_err(|_| DropRejectReason::StateBlocked)?;
        self.world
            .drop_inventory_item(actor, item_instance_id)
            .map(|_| ())
            .map_err(|reason| match reason {
                ItemRuntimeError::ItemNotInInventory { .. } => DropRejectReason::ItemNotInInventory,
                ItemRuntimeError::InvalidPickupActor => DropRejectReason::StateBlocked,
                _ => DropRejectReason::InvalidRequest,
            })
    }

    fn apply_ability_activate(
        &mut self,
        connection_id: ConnectionId,
        request: AbilityActivateRequest,
    ) -> Result<(), AbilityCommandReject> {
        let actor = match self.command_actor(connection_id, CommandClass::Ability) {
            Ok(actor) => actor,
            Err(CommandDenial::Disconnected) | Err(CommandDenial::MissingActor) => {
                return Err(AbilityCommandReject::StateBlocked);
            }
            Err(CommandDenial::TransitionLocked) | Err(CommandDenial::Busy) => {
                return Err(AbilityCommandReject::StateBlocked);
            }
        };
        let resolved_ability_id = self.resolve_requested_ability_id(actor, request.ability_id)?;
        let def = self
            .registry
            .ability_by_id(resolved_ability_id)
            .cloned()
            .ok_or(AbilityCommandReject::UnknownAbility)?;
        if !self.world.ability_granted(actor, def.id) {
            return Err(AbilityCommandReject::NotGranted);
        }
        let selected = match def.activation {
            AbilityActivation::Independent => {
                if request.selected.is_some() {
                    return Err(AbilityCommandReject::InvalidActivation);
                }
                None
            }
            AbilityActivation::SelectedEntity => {
                let Some(wire) = request.selected else {
                    return Err(AbilityCommandReject::InvalidActivation);
                };
                Some(super::snapshot::from_wire_id(wire))
            }
        };
        match self.world.request_ability(
            AbilityRequest {
                actor,
                selected,
                definition: &def,
            },
            ActionGateContext::in_world(),
        ) {
            Ok(_) => Ok(()),
            Err(reason) => Err(map_ability_reject(reason)),
        }
    }

    fn apply_equipment_mutation(
        &mut self,
        connection_id: ConnectionId,
        slot: u8,
        item_instance_id: Option<purgatory_common::ItemInstanceId>,
    ) -> Result<(), EquipmentRejectReason> {
        let actor = match self.command_actor(connection_id, CommandClass::Equipment) {
            Ok(actor) => actor,
            Err(CommandDenial::Disconnected) | Err(CommandDenial::MissingActor) => {
                return Err(EquipmentRejectReason::StateBlocked);
            }
            Err(CommandDenial::TransitionLocked) | Err(CommandDenial::Busy) => {
                return Err(EquipmentRejectReason::StateBlocked);
            }
        };
        if self.world.kind(actor) != Some(EntityKind::Player) {
            return Err(EquipmentRejectReason::InvalidRequest);
        }
        let Some(slot) = EquipmentSlot::from_u8(slot) else {
            return Err(EquipmentRejectReason::InvalidRequest);
        };
        if let Some(item_instance_id) = item_instance_id {
            let Some(record) = self.world.item_record(item_instance_id) else {
                return Err(EquipmentRejectReason::InvalidRequest);
            };
            match authorize_equip(&self.registry, slot, record.definition) {
                Ok(()) => {}
                Err(EquipmentAuthError::UnknownContent) => {
                    return Err(EquipmentRejectReason::UnknownContent);
                }
                Err(EquipmentAuthError::SlotMismatch) => {
                    return Err(EquipmentRejectReason::SlotMismatch);
                }
            }
            if self
                .world
                .equip_item(actor, item_instance_id, slot)
                .is_err()
            {
                return Err(EquipmentRejectReason::InvalidRequest);
            }
        } else if self.world.unequip_item(actor, slot).is_err() {
            return Err(EquipmentRejectReason::StateBlocked);
        }
        Ok(())
    }

    fn handle_interact_open(&mut self, connection_id: ConnectionId, target: WireEntityId) {
        let interact_tx = self
            .bindings
            .get(&connection_id)
            .and_then(|b| b.interact.clone());
        let actor = match self.command_actor(connection_id, CommandClass::Interact) {
            Ok(actor) => actor,
            Err(CommandDenial::Disconnected) => {
                println!(
                    "6B_INTERACT validate other connection={connection_id} target={target} reason=no_binding"
                );
                return;
            }
            Err(reason) => {
                println!(
                    "6B_INTERACT rejected connection={connection_id} target={target} reason={}",
                    reason.as_str()
                );
                if let Some(tx) = interact_tx {
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::Interact(ServerInteract::Rejected {
                            target,
                            reason: InteractRejectReason::Unavailable,
                        }),
                    );
                }
                return;
            }
        };
        let target_id = super::snapshot::from_wire_id(target);
        let is_social_npc = self
            .world
            .interactable_of(target_id)
            .is_some_and(|interactable| {
                interactable.kind == purgatory_simulation::InteractableKind::Npc
            });
        if is_social_npc
            && self
                .bindings
                .get(&connection_id)
                .is_some_and(|binding| self.ticks < binding.dialogue_reopen_after_tick)
        {
            let remaining_ticks = self
                .bindings
                .get(&connection_id)
                .map(|binding| {
                    binding
                        .dialogue_reopen_after_tick
                        .saturating_sub(self.ticks)
                })
                .unwrap_or_default();
            println!(
                "N10_DIALOGUE rejected actor={actor} target={target} reason=reopen_cooldown remaining_ticks={remaining_ticks}"
            );
            if let Some(tx) = interact_tx {
                let _ = self.deliver_result(
                    &tx,
                    ServerControl::Interact(ServerInteract::Rejected {
                        target,
                        reason: InteractRejectReason::Unavailable,
                    }),
                );
            }
            return;
        }
        let session = match self.world.try_open_interaction(actor, target_id) {
            Ok(session) => {
                println!(
                    "6B_INTERACT validate opened actor={actor} target={target} session={}",
                    session.id.get()
                );
                session
            }
            Err(reason) => {
                println!(
                    "6B_INTERACT validate {} actor={actor} target={target}",
                    interact_reject_trace(reason)
                );
                let event = ServerInteract::Rejected {
                    target,
                    reason: map_reject(reason),
                };
                println!("6B_INTERACT response {event:?}");
                if let Some(tx) = interact_tx {
                    let _ = self.deliver_result(&tx, ServerControl::Interact(event));
                }
                return;
            }
        };

        if self.dialogues.active(actor).is_some_and(|dialogue| {
            dialogue.session_id != session.id.get() || dialogue.target != target_id
        }) {
            self.clear_dialogue(actor);
        }

        let dialogue_line = if is_social_npc {
            match self.begin_or_resume_dialogue(actor, session.id.get(), target_id) {
                Some(line) => Some(line),
                None => {
                    let _ = self.world.close_interaction(actor, session.id);
                    self.clear_dialogue(actor);
                    let event = ServerInteract::Rejected {
                        target,
                        reason: InteractRejectReason::Unavailable,
                    };
                    println!("N10_DIALOGUE rejected actor={actor} target={target} reason=no_entry");
                    if let Some(tx) = interact_tx {
                        let _ = self.deliver_result(&tx, ServerControl::Interact(event));
                    }
                    return;
                }
            }
        } else {
            None
        };

        let event = if session.state == purgatory_simulation::InteractionSessionState::Updated {
            ServerInteract::Updated {
                session_id: session.id.get(),
                target,
            }
        } else {
            ServerInteract::Opened {
                session_id: session.id.get(),
                target,
            }
        };
        println!("6B_INTERACT response {event:?}");
        if let Some(tx) = &interact_tx {
            if !self.deliver_result(tx, ServerControl::Interact(event)) {
                println!("6B_INTERACT response dropped (interact channel full or closed)");
            }
        } else {
            println!("6B_INTERACT response dropped (no interact channel)");
        }
        if let (Some(tx), Some(line)) = (interact_tx, dialogue_line)
            && !self.deliver_result(&tx, ServerControl::DialogueLine(line))
        {
            println!("N10_DIALOGUE line dropped (interact channel full or closed)");
        }
    }

    fn begin_or_resume_dialogue(
        &mut self,
        actor: EntityId,
        session_id: u32,
        target: EntityId,
    ) -> Option<ServerDialogueLine> {
        let npc_content_id = self.world.content_id_of(target)?;
        let definition = self.registry.npc_dialogue_by_id(npc_content_id)?;
        let active = match self.dialogues.active(actor) {
            Some(active)
                if active.session_id == session_id
                    && active.target == target
                    && active.npc_content_id == npc_content_id =>
            {
                active
            }
            _ => {
                let conditions = RuntimeConditions {
                    world: &self.world,
                    registry: &self.registry,
                    actor,
                    narrative: &self.narrative,
                };
                let beat_index = definition.select_entry(&conditions)?;
                self.dialogues
                    .begin(actor, session_id, target, npc_content_id, beat_index)
            }
        };
        if let Some(binding) = self.bindings.values_mut().find(|b| b.entity == actor) {
            binding.input.lock_ui();
        }
        Some(dialogue_line(active))
    }

    fn handle_dialogue_advance(&mut self, connection_id: ConnectionId, request: DialogueAdvance) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        let actor = binding.entity;
        let tx = binding.interact.clone();
        let Some(session) = self.world.interaction_session_of(actor) else {
            return;
        };
        if session.id.get() != request.session_id {
            return;
        }
        let Some(active) = self.dialogues.active(actor) else {
            return;
        };
        if active.session_id != request.session_id || active.target != session.target {
            return;
        }
        let Some(definition) = self.registry.npc_dialogue_by_id(active.npc_content_id) else {
            self.clear_dialogue(actor);
            return;
        };
        let result = self
            .dialogues
            .advance(actor, request.session_id, definition);
        match result {
            AdvanceResult::WaitingForChoice(active) => {
                if let Some(tx) = tx {
                    let _ = self
                        .deliver_result(&tx, ServerControl::DialogueLine(dialogue_line(active)));
                }
            }
            AdvanceResult::Complete(active) => {
                if self.stages_durable(connection_id) {
                    let beat_id = definition
                        .beat(active.beat_index)
                        .map(|beat| beat.id.clone());
                    self.stage_heard(connection_id, active, beat_id);
                    return;
                }
                self.narrative
                    .mark_dialogue_heard(actor, active.npc_content_id, active.beat_index);
                let _ = self.world.close_interaction(
                    actor,
                    purgatory_simulation::InteractionSessionId(active.session_id),
                );
                self.finish_dialogue(actor);
                if let Some(tx) = tx {
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::Interact(ServerInteract::Closed {
                            session_id: active.session_id,
                            reason: InteractCloseReason::Requested,
                        }),
                    );
                }
            }
            AdvanceResult::Invalid => {}
        }
    }

    fn handle_dialogue_choice(&mut self, connection_id: ConnectionId, request: DialogueChoose) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        let actor = binding.entity;
        let tx = binding.interact.clone();
        let Some(session) = self.world.interaction_session_of(actor) else {
            return;
        };
        if session.id.get() != request.session_id {
            return;
        }
        let Some(active) = self.dialogues.active(actor) else {
            return;
        };
        if active.session_id != request.session_id || active.target != session.target {
            return;
        }
        let Some(definition) = self.registry.npc_dialogue_by_id(active.npc_content_id) else {
            self.clear_dialogue(actor);
            return;
        };
        let Some(plan) = self.dialogues.plan_choice(
            actor,
            request.session_id,
            purgatory_content::DialogueBeatIndex::from_raw(request.beat_index),
            request.choice_index,
            definition,
        ) else {
            return;
        };
        if self.stages_durable(connection_id) {
            let beat_id = definition
                .beat(plan.accepted.beat_index)
                .map(|beat| beat.id.clone());
            self.stage_dialogue(connection_id, plan, beat_id);
            return;
        }
        let action_outcome = match execute_dialogue_actions(
            &plan.actions,
            actor,
            &self.registry,
            &mut self.world,
            &mut self.narrative,
        ) {
            Ok(outcome) => outcome,
            Err(error) => {
                println!(
                    "N10_DIALOGUE action rejected actor={actor} session={} beat={} choice={} error={error:?}",
                    request.session_id, request.beat_index, request.choice_index
                );
                return;
            }
        };
        for ability_id in action_outcome.abilities_to_grant.iter().copied() {
            let _ = self.grant_player_ability(connection_id, ability_id);
        }
        self.narrative.mark_dialogue_heard(
            actor,
            plan.accepted.npc_content_id,
            plan.accepted.beat_index,
        );
        let result = self.dialogues.commit_choice(plan);
        match result {
            ChoiceResult::Continue {
                accepted,
                choice_index,
                next,
            } => {
                if let Some(tx) = tx {
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::DialogueChoiceAccepted(ServerDialogueChoiceAccepted {
                            session_id: accepted.session_id,
                            beat_index: accepted.beat_index.raw(),
                            choice_index,
                        }),
                    );
                    let _ =
                        self.deliver_result(&tx, ServerControl::DialogueLine(dialogue_line(next)));
                }
            }
            ChoiceResult::Complete {
                accepted,
                choice_index,
            } => {
                if let Some(tx) = tx {
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::DialogueChoiceAccepted(ServerDialogueChoiceAccepted {
                            session_id: accepted.session_id,
                            beat_index: accepted.beat_index.raw(),
                            choice_index,
                        }),
                    );
                    let _ = self.world.close_interaction(
                        actor,
                        purgatory_simulation::InteractionSessionId(accepted.session_id),
                    );
                    self.finish_dialogue(actor);
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::Interact(ServerInteract::Closed {
                            session_id: accepted.session_id,
                            reason: InteractCloseReason::Requested,
                        }),
                    );
                } else {
                    let _ = self.world.close_interaction(
                        actor,
                        purgatory_simulation::InteractionSessionId(accepted.session_id),
                    );
                    self.finish_dialogue(actor);
                }
            }
            ChoiceResult::Invalid => {}
        }
        if action_outcome.inventory_changed {
            self.send_inventory_snapshot(connection_id);
        }
    }

    fn handle_dev_presentation_oneshot(&mut self, connection_id: ConnectionId, kind: u8) {
        let Some(kind) = PresentationOneShotKind::from_u8(kind) else {
            println!("A5_ONESHOT reject connection={connection_id} reason=invalid_kind");
            return;
        };
        let Some(binding) = self.bindings.get(&connection_id) else {
            println!("A5_ONESHOT reject connection={connection_id} reason=no_binding");
            return;
        };
        let actor = binding.entity;
        if self.world.kind(actor) != Some(EntityKind::Player) {
            println!("A5_ONESHOT reject connection={connection_id} reason=not_player");
            return;
        }
        let started = match self.world.try_start_presentation_oneshot(actor, kind) {
            Ok(oneshot) => oneshot,
            Err(_) => {
                println!(
                    "A5_ONESHOT blocked connection={connection_id} actor={actor} kind={kind:?} reason=hurt_active"
                );
                return;
            }
        };
        let until_tick = u32::try_from(started.until_tick.get()).unwrap_or(u32::MAX);
        let event = ServerControl::PresentationOneShot(ServerPresentationOneShot {
            entity: WireEntityId {
                index: actor.index(),
                generation: actor.generation(),
            },
            kind: started.kind.as_u8(),
            until_tick,
        });
        println!(
            "A5_ONESHOT start actor={actor} kind={:?} until_tick={until_tick}",
            started.kind
        );
        self.broadcast_presentation_oneshot(actor, event);
    }

    fn handle_dev_reset_player(&mut self, connection_id: ConnectionId) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            println!("DEV_RESET reject connection={connection_id} reason=no_binding");
            return;
        };
        let actor = binding.entity;
        if self.world.kind(actor) != Some(EntityKind::Player) {
            println!("DEV_RESET reject connection={connection_id} reason=not_player");
            return;
        }
        let Some((address, position)) = self.default_spawn_for_actor(actor) else {
            println!(
                "DEV_RESET reject connection={connection_id} actor={actor} reason=no_default_spawn"
            );
            return;
        };
        if !self.world.restore_player_for_placement(actor, false) {
            println!(
                "DEV_RESET reject connection={connection_id} actor={actor} reason=restore_failed"
            );
            return;
        }
        if !self.world.transition_entity(actor, address, position) {
            println!(
                "DEV_RESET reject connection={connection_id} actor={actor} reason=transition_failed"
            );
            return;
        }
        println!("DEV_RESET spawn actor={actor} connection={connection_id}");
    }

    fn handle_respawn(&mut self, connection_id: ConnectionId) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            return;
        };
        let actor = binding.entity;
        if self.world.kind(actor) != Some(EntityKind::Player) {
            return;
        }
        let Some((address, position)) = self.default_spawn_for_actor(actor) else {
            println!(
                "RESPAWN reject connection={connection_id} actor={actor} reason=no_default_spawn"
            );
            return;
        };
        if !self.world.restore_player_for_placement(actor, true) {
            return;
        }
        if !self.world.transition_entity(actor, address, position) {
            println!(
                "RESPAWN reject connection={connection_id} actor={actor} reason=transition_failed"
            );
            return;
        }
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            let _ = binding.input.bump_epoch();
        }
        self.reject_pending_abilities(connection_id, AbilityCommandReject::StaleInputAnchor);
        println!("RESPAWN actor={actor} connection={connection_id}");
    }

    /// Send a presentation one-shot to the actor's own connection and to
    /// every observer that has the actor in its known set.
    ///
    /// Before the Phase 1 review fixes this went to every connection on the
    /// server, whatever map or channel it was on: about 16,000 small control
    /// messages a second with 300 bots on one map, in the runs where bot
    /// connections failed with quinn's "too many gaps in stream buffer" (see
    /// `docs/MMO_OVERHAUL_PROGRESS.md`). An observer that does not know the
    /// actor has no replica to play the one-shot on.
    fn broadcast_presentation_oneshot(&self, actor: EntityId, event: ServerControl) {
        for binding in self.bindings.values() {
            if binding.entity != actor && !self.interest_fanout.knows(binding.entity, actor) {
                continue;
            }
            if let Some(tx) = binding.interact.as_ref()
                && !self.deliver_oneshot(tx, event.clone())
            {
                println!("A5_ONESHOT fanout dropped (interact channel full or closed)");
            }
        }
    }

    /// Give `observer` the live one-shots of the entities its last publish
    /// sent an Enter for (ADR-0078). A one-shot that started before the
    /// actor entered the observer's known set was filtered out of
    /// [`Self::broadcast_presentation_oneshot`]; the Enter record carries no
    /// one-shot, so without this the observer would never see it.
    fn deliver_live_oneshots_on_enter(
        &self,
        observer: EntityId,
        tx: &tokio::sync::mpsc::Sender<ServerControl>,
        entered: &[EntityId],
    ) {
        for &actor in entered {
            if actor == observer {
                // The actor's own connection always gets its one-shots.
                continue;
            }
            let Some(live) = self.world.presentation_oneshot_of(actor) else {
                continue;
            };
            let event = ServerControl::PresentationOneShot(ServerPresentationOneShot {
                entity: WireEntityId {
                    index: actor.index(),
                    generation: actor.generation(),
                },
                kind: live.kind.as_u8(),
                until_tick: u32::try_from(live.until_tick.get()).unwrap_or(u32::MAX),
            });
            if !self.deliver_oneshot(tx, event) {
                println!("A5_ONESHOT enter delivery dropped (interact channel full or closed)");
            }
        }
    }

    fn fanout_presentation_runtime_events(&mut self) {
        use purgatory_simulation::RuntimeEvent;
        self.flush_pending_monster_loot();
        let events = self.world.commit_runtime_events();
        for event in events {
            match event {
                RuntimeEvent::PresentationOneShotStarted {
                    entity,
                    kind,
                    until_tick,
                } => {
                    let until = u32::try_from(until_tick).unwrap_or(u32::MAX);
                    let wire = ServerControl::PresentationOneShot(ServerPresentationOneShot {
                        entity: WireEntityId {
                            index: entity.index(),
                            generation: entity.generation(),
                        },
                        kind: kind.as_u8(),
                        until_tick: until,
                    });
                    println!(
                        "9D_PRESENTATION start actor={entity} kind={kind:?} until_tick={until}"
                    );
                    self.broadcast_presentation_oneshot(entity, wire);
                }
                RuntimeEvent::PresentationOneShotCleared { entity } => {
                    let wire = ServerControl::PresentationOneShot(ServerPresentationOneShot {
                        entity: WireEntityId {
                            index: entity.index(),
                            generation: entity.generation(),
                        },
                        kind: 0,
                        until_tick: 0,
                    });
                    println!("9D_PRESENTATION clear actor={entity}");
                    self.broadcast_presentation_oneshot(entity, wire);
                }
                RuntimeEvent::NpcDied { entity, killer } => {
                    self.plan_monster_loot(entity, killer);
                }
                _ => {}
            }
        }
    }

    fn reject_channel_change(
        &mut self,
        connection_id: ConnectionId,
        channel: u32,
        reason: purgatory_protocol::ChangeChannelRejection,
        source: ChannelChangeSource,
        detail: &str,
    ) {
        println!(
            "6D_CHANNEL reject connection={connection_id} channel={channel} source={source:?} reason={reason:?} detail={detail}"
        );
        if source == ChannelChangeSource::Production {
            self.enqueue_owner_notice(
                connection_id,
                OwnerPrivateNotice::ChannelChangeRejected(reason),
            );
            self.flush_owner_notices(connection_id);
        }
    }

    fn handle_change_channel_impl(
        &mut self,
        connection_id: ConnectionId,
        channel: u32,
        source: ChannelChangeSource,
    ) {
        if channel > DEV_CHANNEL_MAX {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::UnknownChannel,
                source,
                "invalid_channel",
            );
            return;
        }
        let Some(binding) = self.bindings.get(&connection_id) else {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Unavailable,
                source,
                "no_binding",
            );
            return;
        };
        if binding.input.input_gated() {
            let _ = self.command_actor(connection_id, CommandClass::DevChannel);
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Busy,
                source,
                "input_gated",
            );
            return;
        }
        let actor = binding.entity;
        let Some(current) = self.world.address_of(actor) else {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Unavailable,
                source,
                "no_address",
            );
            return;
        };
        let dest = WorldAddress::new(current.map, ChannelId::from_raw(channel), current.instance);
        if dest == current {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::UnknownChannel,
                source,
                "no_op",
            );
            return;
        }
        let Some(map_authored) = self
            .registry
            .map_by_map_id(dest.map)
            .map(|map| map.authored_id.clone())
        else {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Unavailable,
                source,
                "no_map",
            );
            return;
        };
        let Ok(plan) = map_plan(&self.registry, &map_authored, dest) else {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Unavailable,
                source,
                "map_plan",
            );
            return;
        };
        if self.world.ensure_map(&plan).is_err() {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Unavailable,
                source,
                "ensure_map",
            );
            return;
        }
        let known_before = binding.interest.known_count();
        let epoch_before = binding.interest.epoch;
        let interact_tx = binding.interact.clone();
        let existing = self.world.interaction_session_of(actor);
        let pose = self.world.transform_of(actor).map(|t| t.position);
        if !self.world.set_address(actor, dest) {
            self.reject_channel_change(
                connection_id,
                channel,
                purgatory_protocol::ChangeChannelRejection::Unavailable,
                source,
                "set_address",
            );
            return;
        }
        if existing.is_some() {
            self.clear_dialogue(actor);
        }
        if let (Some(tx), Some(session)) = (interact_tx, existing) {
            let _ = self.deliver_result(
                &tx,
                ServerControl::Interact(ServerInteract::Closed {
                    session_id: session.id.get(),
                    reason: InteractCloseReason::AddressChanged,
                }),
            );
            println!(
                "6D_CHANNEL session_closed actor={actor} session={} reason=AddressChanged",
                session.id.get()
            );
        }
        let placed_pose = if source == ChannelChangeSource::Production {
            // Owner decision: production channel change restores to the map
            // Safe Point. Dev membership probes may keep the current pose.
            match self.place_actor_at_safe_point(actor, dest) {
                Some(safe_pose) => {
                    if let Some(binding) = self.bindings.get_mut(&connection_id) {
                        binding.restore =
                            authored_safe_point_intent(&self.registry, &map_authored);
                    }
                    Some(safe_pose)
                }
                None => {
                    self.reject_channel_change(
                        connection_id,
                        channel,
                        purgatory_protocol::ChangeChannelRejection::Unavailable,
                        source,
                        "safe_point",
                    );
                    return;
                }
            }
        } else if let Some(pos) = pose {
            let floor_id = self
                .world
                .iter_platforms()
                .find(|v| {
                    self.world
                        .address_of(v.id)
                        .is_some_and(|a| a.compatible_with(dest))
                        && pos[0] >= v.aabb().min_x()
                        && pos[0] <= v.aabb().max_x()
                })
                .map(|v| v.id);
            if let Some(floor_id) = floor_id
                && let Some((_, player)) = self.world.player_parts_mut_for(actor)
            {
                player.grounded_on = Some(floor_id);
            }
            Some(pos)
        } else {
            None
        };
        if let Some(binding) = self.bindings.get_mut(&connection_id) {
            self.interest_fanout.clear_observer(binding.entity);
            binding.interest.bump_epoch();
            if let Some(pipe) = &binding.replication {
                pipe.purge_older_than(binding.interest.epoch);
            }
            if binding.input.bump_epoch().is_none() {
                self.reject_channel_change(
                    connection_id,
                    channel,
                    purgatory_protocol::ChangeChannelRejection::Unavailable,
                    source,
                    "epoch_wrap",
                );
                return;
            }
        }
        self.begin_transition_input_barrier(connection_id, InputGateReason::MembershipTransition);
        self.publish_snapshots(false);
        let epoch = self
            .bindings
            .get(&connection_id)
            .map(|b| b.interest.epoch)
            .unwrap_or(0);
        println!(
            "6D_CHANNEL transition actor={actor} from={current} to={dest} source={source:?} epoch={epoch_before}->{epoch} known_cleared={known_before} pose=({:.3},{:.3})",
            placed_pose.map(|p| p[0]).unwrap_or(f32::NAN),
            placed_pose.map(|p| p[1]).unwrap_or(f32::NAN)
        );
    }

    /// Place an already-addressed actor on the map's authored Safe Point.
    fn place_actor_at_safe_point(
        &mut self,
        actor: EntityId,
        dest: WorldAddress,
    ) -> Option<[f32; 2]> {
        let map = self.registry.map_by_map_id(dest.map)?;
        let intent = authored_safe_point_intent(&self.registry, &map.authored_id);
        let logical = resolve_restore(&self.registry, &intent);
        let spawn_position =
            spawn_point_position(&self.registry, &logical.map_authored, &logical.point_id)?;
        let floor = self
            .world
            .iter_platforms()
            .filter(|view| self.world.address_of(view.id) == Some(dest))
            .filter_map(|view| {
                let surface_y = view
                    .platform
                    .surface_y_at(view.transform, spawn_position[0])?;
                let center_y = surface_y + PLAYER_HALF_EXTENTS[1];
                Some(((center_y - spawn_position[1]).abs(), view, surface_y))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))?;
        let (_, view, surface_y) = floor;
        let (transform, state) =
            PlayerState::standing_on_at(view.id, surface_y, spawn_position[0]);
        let placed = transform.position;
        let previous = {
            let (t, player) = self.world.player_parts_mut_for(actor)?;
            let previous = t.position;
            *t = transform;
            *player = state;
            previous
        };
        self.world.refresh_spatial(actor, previous);
        Some(placed)
    }

    fn handle_change_channel(&mut self, connection_id: ConnectionId, channel: u32) {
        self.handle_change_channel_impl(connection_id, channel, ChannelChangeSource::Production);
    }

    fn handle_dev_set_channel(&mut self, connection_id: ConnectionId, channel: u32) {
        self.handle_change_channel_impl(connection_id, channel, ChannelChangeSource::Dev);
    }

    fn handle_dev_set_speed(&mut self, connection_id: ConnectionId, speed: Option<u16>) {
        let Some(actor) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            println!("DEV_SPEED reject connection={connection_id} reason=no_binding");
            return;
        };
        let applied = speed.map(|raw| {
            raw.clamp(DEV_SPEED_MIN_HUNDREDTHS, DEV_SPEED_MAX_HUNDREDTHS) as f32 / 100.0
        });
        if !self.world.set_player_speed_override(actor, applied) {
            println!("DEV_SPEED reject connection={connection_id} reason=not_player");
            return;
        }
        match (speed, applied) {
            (Some(requested), Some(effective)) => println!(
                "DEV_SPEED apply connection={connection_id} requested={requested} effective={effective:.2}"
            ),
            (None, None) => println!(
                "DEV_SPEED reset connection={connection_id} effective={:.2}",
                purgatory_simulation::FootnoteConfig::DEFAULT.max_ground_speed
            ),
            _ => unreachable!("speed request and effective speed have matching presence"),
        }
    }

    fn handle_dev_set_jump(&mut self, connection_id: ConnectionId, jump: Option<u16>) {
        let Some(actor) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            println!("DEV_JUMP reject connection={connection_id} reason=no_binding");
            return;
        };
        let applied = jump
            .map(|raw| raw.clamp(DEV_JUMP_MIN_HUNDREDTHS, DEV_JUMP_MAX_HUNDREDTHS) as f32 / 100.0);
        if !self.world.set_player_jump_speed_override(actor, applied) {
            println!("DEV_JUMP reject connection={connection_id} reason=not_player");
            return;
        }
        match (jump, applied) {
            (Some(requested), Some(effective)) => println!(
                "DEV_JUMP apply connection={connection_id} requested={requested} effective={effective:.2}"
            ),
            (None, None) => println!(
                "DEV_JUMP reset connection={connection_id} effective={:.2}",
                purgatory_simulation::FootnoteConfig::DEFAULT.jump_velocity
            ),
            _ => unreachable!("jump request and effective jump have matching presence"),
        }
    }

    fn handle_dev_spawn_npc(&mut self, connection_id: ConnectionId, npc_content_id: ContentId) {
        let Some(actor) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            println!("DEV_NPC_SPAWN reject connection={connection_id} reason=no_binding");
            return;
        };
        let Some(address) = self.world.address_of(actor) else {
            println!("DEV_NPC_SPAWN reject connection={connection_id} reason=no_address");
            return;
        };
        let Some(position) = self.world.transform_of(actor).map(|value| value.position) else {
            println!("DEV_NPC_SPAWN reject connection={connection_id} reason=no_transform");
            return;
        };
        let spawnable = self
            .registry
            .entity_by_id(npc_content_id)
            .is_some_and(|entity| {
                entity.interactable == Some(purgatory_simulation::InteractableKind::Npc)
            })
            && self.registry.npc_dialogue_by_id(npc_content_id).is_some();
        if !spawnable {
            println!(
                "DEV_NPC_SPAWN reject connection={connection_id} npc={npc_content_id} reason=not_spawnable_runtime_npc"
            );
            return;
        }
        self.prune_dev_spawns();
        if self.dev_spawned_npcs.len() >= DEV_SPAWNED_NPC_CAP {
            println!(
                "DEV_NPC_SPAWN reject connection={connection_id} npc={npc_content_id} reason=cap cap={DEV_SPAWNED_NPC_CAP}"
            );
            return;
        }
        if self.dev_spawns_by(connection_id, &self.dev_spawned_npcs)
            >= DEV_SPAWNED_PER_CONNECTION_CAP
        {
            println!(
                "DEV_NPC_SPAWN reject connection={connection_id} npc={npc_content_id} reason=connection_cap cap={DEV_SPAWNED_PER_CONNECTION_CAP}"
            );
            return;
        }
        let Ok(request) = entity_spawn_request(&self.registry, npc_content_id, address, position)
        else {
            println!(
                "DEV_NPC_SPAWN reject connection={connection_id} npc={npc_content_id} reason=content_projection"
            );
            return;
        };
        let Some(entity) = self.world.spawn(request) else {
            println!(
                "DEV_NPC_SPAWN reject connection={connection_id} npc={npc_content_id} reason=world_spawn"
            );
            return;
        };
        self.dev_spawned_npcs.push(entity);
        self.dev_spawn_requester.insert(entity, connection_id);
        println!(
            "DEV_NPC_SPAWN spawned connection={connection_id} actor={actor} entity={entity} npc={npc_content_id} address={address} position=({:.3},{:.3}) count={}",
            position[0],
            position[1],
            self.dev_spawned_npcs.len()
        );
    }

    /// Forget DEV spawns that are no longer in `World` (review #11). Before
    /// this, the cap counted every spawn since the server started.
    fn prune_dev_spawns(&mut self) {
        let world = &self.world;
        self.dev_spawned_npcs
            .retain(|entity| world.contains(*entity));
        self.dev_spawned_monsters
            .retain(|entity| world.contains(*entity));
        self.dev_spawn_requester
            .retain(|entity, _| world.contains(*entity));
    }

    fn dev_spawns_by(&self, connection_id: ConnectionId, spawned: &[EntityId]) -> usize {
        spawned
            .iter()
            .filter(|entity| self.dev_spawn_requester.get(entity) == Some(&connection_id))
            .count()
    }

    fn handle_dev_spawn_monster(
        &mut self,
        connection_id: ConnectionId,
        monster_content_id: ContentId,
    ) {
        let Some(actor) = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
        else {
            println!("DEV_MONSTER_SPAWN reject connection={connection_id} reason=no_binding");
            return;
        };
        let Some(address) = self.world.address_of(actor) else {
            println!("DEV_MONSTER_SPAWN reject connection={connection_id} reason=no_address");
            return;
        };
        let Some(position) = self.world.transform_of(actor).map(|value| value.position) else {
            println!("DEV_MONSTER_SPAWN reject connection={connection_id} reason=no_transform");
            return;
        };
        if self.registry.monster_by_id(monster_content_id).is_none() {
            println!(
                "DEV_MONSTER_SPAWN reject connection={connection_id} monster={monster_content_id} reason=not_authored_monster"
            );
            return;
        }
        self.prune_dev_spawns();
        if self.dev_spawned_monsters.len() >= DEV_SPAWNED_MONSTER_CAP {
            println!(
                "DEV_MONSTER_SPAWN reject connection={connection_id} monster={monster_content_id} reason=cap cap={DEV_SPAWNED_MONSTER_CAP}"
            );
            return;
        }
        if self.dev_spawns_by(connection_id, &self.dev_spawned_monsters)
            >= DEV_SPAWNED_PER_CONNECTION_CAP
        {
            println!(
                "DEV_MONSTER_SPAWN reject connection={connection_id} monster={monster_content_id} reason=connection_cap cap={DEV_SPAWNED_PER_CONNECTION_CAP}"
            );
            return;
        }

        let floor_position = [position[0] + 1.5, position[1] - PLAYER_HALF_EXTENTS[1]];
        let Ok(request) = monster_spawn_request(
            &self.registry,
            monster_content_id,
            address,
            floor_position,
            self.ticks as u32 ^ monster_content_id.token() as u32,
            SimulationTick::from_count(self.ticks),
        ) else {
            println!(
                "DEV_MONSTER_SPAWN reject connection={connection_id} monster={monster_content_id} reason=content_projection"
            );
            return;
        };
        let spawn_position = request
            .transform
            .map(|transform| transform.position)
            .unwrap_or(floor_position);
        let Some(entity) = self.world.spawn(request) else {
            println!(
                "DEV_MONSTER_SPAWN reject connection={connection_id} monster={monster_content_id} reason=world_spawn"
            );
            return;
        };
        self.dev_spawned_monsters.push(entity);
        self.dev_spawn_requester.insert(entity, connection_id);
        println!(
            "DEV_MONSTER_SPAWN spawned connection={connection_id} actor={actor} entity={entity} monster={monster_content_id} address={address} position=({:.3},{:.3}) count={}",
            spawn_position[0],
            spawn_position[1],
            self.dev_spawned_monsters.len()
        );
    }

    fn handle_dev_spawn_item(
        &mut self,
        connection_id: ConnectionId,
        item_content_id: ContentId,
        quantity: u32,
    ) -> Result<(), String> {
        let actor = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
            .ok_or_else(|| format!("connection {connection_id} has no gameplay binding"))?;
        if self.world.kind(actor) != Some(EntityKind::Player) {
            return Err(format!(
                "connection {connection_id} is not bound to a player"
            ));
        }
        let address = self
            .world
            .address_of(actor)
            .ok_or_else(|| format!("connection {connection_id} player has no world address"))?;
        let position = self
            .world
            .transform_of(actor)
            .map(|value| value.position)
            .ok_or_else(|| format!("connection {connection_id} player has no transform"))?;

        let item = self
            .registry
            .item_by_id(item_content_id)
            .ok_or_else(|| format!("ContentId {item_content_id} is not an authored item"))?;
        if quantity == 0 {
            return Err("item quantity must be greater than zero".to_string());
        }
        if quantity > item.stack_limit {
            return Err(format!(
                "item quantity {quantity} exceeds authored stack limit {}",
                item.stack_limit
            ));
        }
        let stack_limit = item.stack_limit;
        let spawn_position = [position[0] + 0.75, position[1] + 0.25];
        if self.id_pool.is_empty() {
            return Err("no reserved item id is available".to_string());
        }
        self.manifest_reserved_drop(
            address,
            spawn_position,
            item_content_id,
            quantity,
            stack_limit,
            GroundOrigin::PlayerDrop,
        )
        .map_err(|error| format!("world-drop spawn failed: {error:?}"))?;

        println!(
            "DEV_ITEM_SPAWN spawned connection={connection_id} actor={actor} item={item_content_id} quantity={quantity} address={address} position=({:.3},{:.3})",
            spawn_position[0], spawn_position[1]
        );
        Ok(())
    }

    fn handle_dev_narrative(
        &mut self,
        connection_id: ConnectionId,
        command: DevNarrativeCommand,
    ) -> Result<(), String> {
        let actor = self
            .bindings
            .get(&connection_id)
            .map(|binding| binding.entity)
            .ok_or_else(|| format!("connection {connection_id} has no gameplay binding"))?;
        if self.world.kind(actor) != Some(EntityKind::Player) {
            return Err(format!(
                "connection {connection_id} is not bound to a player"
            ));
        }

        match command {
            DevNarrativeCommand::SetFact { fact_id, value } => {
                validate_dev_narrative_id("fact", &fact_id)?;
                self.close_dialogue_for_dev_narrative(connection_id, actor);
                self.narrative.set_fact(actor, &fact_id, value);
                println!(
                    "DEV_NARRATIVE set_fact connection={connection_id} actor={actor} fact={fact_id} value={value}"
                );
            }
            DevNarrativeCommand::ClearFact { fact_id } => {
                validate_dev_narrative_id("fact", &fact_id)?;
                self.close_dialogue_for_dev_narrative(connection_id, actor);
                self.narrative.clear_fact(actor, &fact_id);
                println!(
                    "DEV_NARRATIVE clear_fact connection={connection_id} actor={actor} fact={fact_id}"
                );
            }
            DevNarrativeCommand::MarkNpcMet { npc_authored_id } => {
                validate_dev_narrative_id("npc", &npc_authored_id)?;
                if self.registry.npc_dialogue(&npc_authored_id).is_none() {
                    return Err(format!(
                        "{npc_authored_id} is not an authored runtime NPC dialogue"
                    ));
                }
                self.close_dialogue_for_dev_narrative(connection_id, actor);
                self.narrative.mark_npc_met(actor, &npc_authored_id);
                println!(
                    "DEV_NARRATIVE mark_npc_met connection={connection_id} actor={actor} npc={npc_authored_id}"
                );
            }
            DevNarrativeCommand::Reset => {
                self.close_dialogue_for_dev_narrative(connection_id, actor);
                self.narrative.reset_actor(actor);
                for (fact, value) in WELCOME_NARRATIVE_INITIAL_FACTS {
                    self.narrative.set_fact(actor, fact, value);
                }
                println!(
                    "DEV_NARRATIVE reset connection={connection_id} actor={actor} defaults={}",
                    WELCOME_NARRATIVE_INITIAL_FACTS.len()
                );
            }
        }
        Ok(())
    }

    fn close_dialogue_for_dev_narrative(&mut self, connection_id: ConnectionId, actor: EntityId) {
        let session = self.world.interaction_session_of(actor);
        if let Some(session) = session {
            let _ = self.world.close_interaction(actor, session.id);
            let tx = self
                .bindings
                .get(&connection_id)
                .and_then(|binding| binding.interact.clone());
            if let Some(tx) = tx {
                let _ = self.deliver_result(
                    &tx,
                    ServerControl::Interact(ServerInteract::Closed {
                        session_id: session.id.get(),
                        reason: InteractCloseReason::Requested,
                    }),
                );
            }
        }
        self.clear_dialogue(actor);
    }

    fn handle_portal_activate(&mut self, connection_id: ConnectionId, target: WireEntityId) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            println!(
                "6C_PORTAL portal_activate connection={connection_id} target={target} reason=no_binding"
            );
            return;
        };
        let actor = binding.entity;
        let epoch_before = binding.input.input_epoch;
        let interact_tx = binding.interact.clone();
        let gated = binding.input.input_gated();
        let target_id = super::snapshot::from_wire_id(target);
        let addr_before = self
            .world
            .address_of(actor)
            .map(|a| a.to_string())
            .unwrap_or_else(|| "-".into());
        let locked = self.world.portal_reentry_locked(actor, target_id);
        println!(
            "6C_PORTAL activate_recv actor={actor} target={target} addr={addr_before} epoch={epoch_before} tick={} reentry_locked={locked} input_gated={gated}",
            self.ticks
        );
        if gated {
            let _ = self.command_actor(connection_id, CommandClass::Portal);
            println!(
                "6C_PORTAL rejected actor={actor} target={target} reason=input_gated locked={locked} addr={addr_before}"
            );
            if let Some(tx) = interact_tx {
                let _ = self.deliver_result(
                    &tx,
                    ServerControl::Interact(ServerInteract::Rejected {
                        target,
                        reason: InteractRejectReason::Unavailable,
                    }),
                );
            }
            return;
        }
        if let Err(reason) = self.world.validate_portal_activate(actor, target_id) {
            println!(
                "6C_PORTAL rejected actor={actor} target={target} reason={} locked={locked} addr={addr_before}",
                interact_reject_trace(reason)
            );
            if let Some(tx) = interact_tx {
                let _ = self.deliver_result(
                    &tx,
                    ServerControl::Interact(ServerInteract::Rejected {
                        target,
                        reason: map_reject(reason),
                    }),
                );
            }
            return;
        }
        let Some(tr) = self
            .world
            .content_id_of(target_id)
            .and_then(|id| self.registry.portal_transition_by_id(id))
        else {
            println!("6C_PORTAL rejected actor={actor} target={target} reason=no_link");
            if let Some(tx) = interact_tx {
                let _ = self.deliver_result(
                    &tx,
                    ServerControl::Interact(ServerInteract::Rejected {
                        target,
                        reason: InteractRejectReason::Unavailable,
                    }),
                );
            }
            return;
        };
        let existing = self.world.interaction_session_of(actor);
        match self.apply_content_transition(connection_id, actor, &tr) {
            Ok(dest_portal) => {
                let addr_after = self
                    .world
                    .address_of(actor)
                    .map(|a| a.to_string())
                    .unwrap_or_else(|| "-".into());
                let dest_pos = self
                    .world
                    .transform_of(dest_portal)
                    .map(|t| t.position)
                    .unwrap_or([f32::NAN, f32::NAN]);
                let pose = self
                    .world
                    .transform_of(actor)
                    .map(|t| t.position)
                    .unwrap_or([f32::NAN, f32::NAN]);
                let epoch_after = self
                    .bindings
                    .get(&connection_id)
                    .map(|b| b.input.input_epoch)
                    .unwrap_or(epoch_before);
                println!(
                    "6C_PORTAL accepted actor={actor} dest_map={} dest_portal={} dest_entity={dest_portal} addr {addr_before} -> {addr_after} pose=({:.2},{:.2}) dest_pose=({:.2},{:.2}) epoch {epoch_before} -> {epoch_after} reentry_lock=on",
                    tr.map_authored, tr.portal_authored, pose[0], pose[1], dest_pos[0], dest_pos[1]
                );
                if existing.is_some() {
                    self.clear_dialogue(actor);
                }
                if let (Some(tx), Some(session)) = (interact_tx, existing) {
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::Interact(ServerInteract::Closed {
                            session_id: session.id.get(),
                            reason: InteractCloseReason::AddressChanged,
                        }),
                    );
                }
                let restore = RestoreIntent {
                    map_authored: tr.map_authored.clone(),
                    point_id: "default".into(),
                    checkpoint_id: None,
                };
                let logical = resolve_restore(&self.registry, &restore);
                self.note_persistent_restore(
                    connection_id,
                    RestoreIntent {
                        map_authored: logical.map_authored,
                        point_id: logical.point_id,
                        checkpoint_id: logical.checkpoint_id,
                    },
                );
            }
            Err(reason) => {
                println!(
                    "6C_PORTAL transition_failed actor={actor} reason={}",
                    interact_reject_trace(reason)
                );
                if let Some(tx) = interact_tx {
                    let _ = self.deliver_result(
                        &tx,
                        ServerControl::Interact(ServerInteract::Rejected {
                            target,
                            reason: map_reject(reason),
                        }),
                    );
                }
            }
        }
    }

    fn handle_interact_close(&mut self, connection_id: ConnectionId, session_id: u32) {
        let Some(binding) = self.bindings.get(&connection_id) else {
            println!(
                "6B_INTERACT recv InteractClose connection={connection_id} session={session_id} reason=no_binding"
            );
            return;
        };
        let actor = binding.entity;
        let interact_tx = binding.interact.clone();
        let event = match self.world.close_interaction(
            actor,
            purgatory_simulation::InteractionSessionId(session_id),
        ) {
            Ok(session) => {
                self.finish_dialogue(actor);
                ServerInteract::Closed {
                    session_id: session.id.get(),
                    reason: InteractCloseReason::Requested,
                }
            }
            Err(_) => ServerInteract::Rejected {
                target: WireEntityId {
                    index: 0,
                    generation: 0,
                },
                reason: InteractRejectReason::InvalidSession,
            },
        };
        println!("6B_INTERACT response {event:?}");
        if let Some(tx) = interact_tx {
            let _ = self.deliver_result(&tx, ServerControl::Interact(event));
        }
    }

    fn clear_dialogue(&mut self, actor: EntityId) {
        self.dialogues.remove(actor);
        if let Some(binding) = self.bindings.values_mut().find(|b| b.entity == actor) {
            binding.input.unlock_ui();
        }
    }

    fn finish_dialogue(&mut self, actor: EntityId) {
        if self.dialogues.active(actor).is_none() {
            self.clear_dialogue(actor);
            return;
        }
        let reopen_after_tick = self.ticks.saturating_add(DIALOGUE_REOPEN_COOLDOWN_TICKS);
        self.clear_dialogue(actor);
        if let Some(binding) = self
            .bindings
            .values_mut()
            .find(|binding| binding.entity == actor)
        {
            binding.dialogue_reopen_after_tick = reopen_after_tick;
        }
    }

    fn emit_closed(
        &mut self,
        closed: Vec<(
            purgatory_simulation::InteractionSession,
            InteractionCloseReason,
        )>,
    ) {
        for (session, reason) in closed {
            self.finish_dialogue(session.actor);
            let Some(tx) = self
                .bindings
                .values()
                .find(|b| b.entity == session.actor)
                .and_then(|b| b.interact.clone())
            else {
                continue;
            };
            let _ = self.deliver_result(
                &tx,
                ServerControl::Interact(ServerInteract::Closed {
                    session_id: session.id.get(),
                    reason: map_close_reason(reason),
                }),
            );
        }
    }

    /// Returns AOI / replication instrumentation splits (non-overlapping).
    fn publish_snapshots(&mut self, _detail: bool) -> PublishTimings {
        self.snapshot_sequence = self.snapshot_sequence.saturating_add(1);
        self.snapshots_built = self.snapshots_built.saturating_add(1);
        let mut last_entities = 0u16;
        let mut timings = PublishTimings::default();
        if verbose_snapshots() {
            println!(
                "snapshot seq={} tick={}",
                self.snapshot_sequence, self.ticks,
            );
        }

        // 6G.7B: dirty entity → interested observers before per-observer pack.
        let discover_t0 = std::time::Instant::now();
        let dirty = self.world.drain_replication_dirty();
        let mut dirty_entities = 0u32;
        let mut dirty_transform = 0u32;
        let mut dirty_health = 0u32;
        let mut interested = 0u32;
        let entity_to_cid: rustc_hash::FxHashMap<EntityId, ConnectionId> = self
            .bindings
            .iter()
            .map(|(cid, b)| (b.entity, *cid))
            .collect();
        for (subject, mask) in dirty {
            dirty_entities = dirty_entities.saturating_add(1);
            if mask.transform {
                dirty_transform = dirty_transform.saturating_add(1);
            }
            if mask.health {
                dirty_health = dirty_health.saturating_add(1);
            }
            // 7.5: iterate fan-out observers without an intermediate Vec (discover path).
            for obs in self.interest_fanout.observers(subject) {
                // Enqueue all Known interested; domain/cadence/priority policy runs at emit.
                interested = interested.saturating_add(1);
                if let Some(cid) = entity_to_cid.get(&obs)
                    && let Some(binding) = self.bindings.get_mut(cid)
                {
                    binding.interest.queue_pending_update(subject);
                }
            }
        }
        self.replication_fanout_accounting.note_dirty_pass(
            dirty_entities,
            dirty_transform,
            dirty_health,
            interested,
        );
        // Include observer-id collection in discover handoff (7.5A).
        let ids: Vec<ConnectionId> = self.bindings.keys().copied().collect();
        timings.discover_us = u64::try_from(discover_t0.elapsed().as_micros()).unwrap_or(u64::MAX);

        let mut observer_pending_updates = 0u64;
        let mut observer_pending_enters = 0u64;
        let mut cadence_deferred_updates = 0u64;
        let policy_mode = self.replication_policy_mode;
        let population = self.population_class;
        let overrun_hint = self.tick_overrun_hint;
        // Observers that were sent Enter records this publish, with the
        // entities entered (ADR-0078).
        let mut entered_by_observer: Vec<(
            EntityId,
            tokio::sync::mpsc::Sender<ServerControl>,
            Vec<EntityId>,
        )> = Vec::new();
        for cid in ids {
            // Phase 7.5A: attribute per-observer prep + post-frame counters to
            // enqueue (existing leaf) so detail remainder is not inflated by glue.
            let outer_t0 = std::time::Instant::now();
            let Some(binding) = self.bindings.get_mut(&cid) else {
                continue;
            };
            let Some(pipe) = binding.replication.clone() else {
                continue;
            };
            if !self.trace_relevance {
                self.trace_relevance = true;
                let visible = self.world.spatial_candidates(binding.entity);
                println!(
                    "6B_TRACE relevance observer={} visible={}",
                    binding.entity,
                    visible.len()
                );
            }
            let recent_bytes = self.last_observer_bytes.get(&cid).copied().unwrap_or(0);
            let overrides = super::replication_policy::RelationOverrides::default();
            let policy = PublishPolicyInput {
                mode: policy_mode,
                population,
                overrides: &overrides,
                recent_observer_bytes: recent_bytes,
                tick_overrun_hint: overrun_hint,
            };
            let prep_us = u64::try_from(outer_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
            let build_start = std::time::Instant::now();
            let stats = publish_observer_frame(
                &mut binding.interest,
                &pipe,
                &mut self.world,
                &mut self.interest_fanout,
                binding.entity,
                self.snapshot_sequence,
                self.ticks,
                binding.input.input_epoch,
                binding.input.last_acknowledged(),
                binding.input.unmatched_continuation_ticks,
                policy,
            );
            let build_us = u64::try_from(build_start.elapsed().as_micros()).unwrap_or(u64::MAX);
            let post_t0 = std::time::Instant::now();
            self.snapshot_build_time_max_us = self.snapshot_build_time_max_us.max(build_us);
            self.snapshot_build_count = self.snapshot_build_count.saturating_add(1);
            timings.aoi_us = timings.aoi_us.saturating_add(stats.aoi_us);
            timings.replicate_us = timings.replicate_us.saturating_add(stats.replicate_us);
            timings.policy_us = timings.policy_us.saturating_add(stats.policy_us);
            timings.encode_us = timings.encode_us.saturating_add(stats.encode_us);
            last_entities = last_entities.max(stats.known as u16);
            self.aoi_enters = self.aoi_enters.saturating_add(u64::from(stats.enters));
            self.aoi_leaves = self.aoi_leaves.saturating_add(u64::from(stats.leaves));
            self.aoi_updates = self.aoi_updates.saturating_add(u64::from(stats.updates));
            self.aoi_churn_reentry = self
                .aoi_churn_reentry
                .saturating_add(u64::from(stats.churn_reentry));
            self.aoi_update_bytes = self.aoi_update_bytes.saturating_add(u64::from(stats.bytes));
            self.last_observer_bytes.insert(cid, stats.bytes);
            if stats.enters > 0
                && let Some(tx) = binding.interact.clone()
            {
                entered_by_observer.push((binding.entity, tx, binding.interest.take_entered()));
            }
            self.oldest_pending_ticks = self.oldest_pending_ticks.max(stats.oldest_pending_ticks);
            self.max_deferred_ticks = self.max_deferred_ticks.max(stats.oldest_pending_ticks);
            self.replication_queue_depth_max = self
                .replication_queue_depth_max
                .max(u64::from(stats.queue_depth));
            if stats.mailbox_merge != 0 {
                self.writer_queue_push_fail_total =
                    self.writer_queue_push_fail_total.saturating_add(1);
            }
            if let Some(book) = &self.pressure {
                book.note_queue(cid.get(), stats.queue_depth, stats.mailbox_merge != 0);
                let encoded = stats.frame_encoded != 0;
                let enqueued = stats.frame_enqueued != 0;
                let enqueue_attempted = encoded;
                book.note_outbound_publish(
                    encoded,
                    u64::from(stats.bytes),
                    enqueue_attempted,
                    enqueued,
                );
            }
            observer_pending_updates =
                observer_pending_updates.saturating_add(u64::from(stats.pending_updates));
            observer_pending_enters = observer_pending_enters
                .saturating_add(u64::from(binding.interest.want_enter_count()));
            cadence_deferred_updates =
                cadence_deferred_updates.saturating_add(u64::from(stats.cadence_deferred));
            self.replication_fanout_accounting.note_observer_publish(
                stats.known_relationships_present,
                stats.known_relationships_scanned,
                stats.updates,
                stats.serialize_attempts,
                stats.budget_deferred_updates,
                stats.cadence_deferred,
                stats.recovery_rescues,
            );
            self.replication_fanout_accounting.note_policy(
                stats.policy_eligible,
                stats.policy_domain_suppressed,
                stats.priority_deferred,
                stats.state_coalesced,
                stats.bytes,
            );
            if !self.trace_snapshot {
                self.trace_snapshot = true;
                println!(
                    "6D_TRACE frame cid={cid} enters={} leaves={} updates={} bytes={}",
                    stats.enters, stats.leaves, stats.updates, stats.bytes
                );
            }
            let post_us = u64::try_from(post_t0.elapsed().as_micros()).unwrap_or(u64::MAX);
            timings.enqueue_us = timings
                .enqueue_us
                .saturating_add(stats.enqueue_us)
                .saturating_add(prep_us)
                .saturating_add(post_us);
        }
        for (observer, tx, entered) in &entered_by_observer {
            self.deliver_live_oneshots_on_enter(*observer, tx, entered);
        }
        self.last_snapshot_entities = last_entities;
        self.observer_pending_updates = observer_pending_updates;
        self.observer_pending_enters = observer_pending_enters;
        self.cadence_deferred_updates = cadence_deferred_updates;
        let session_t0 = std::time::Instant::now();
        let mut session_max = 0u64;
        for binding in self.bindings.values() {
            session_max = session_max.max(binding.input.queued_len() as u64);
        }
        self.session_queue_max = self.session_queue_max.max(session_max);
        timings.enqueue_us = timings
            .enqueue_us
            .saturating_add(u64::try_from(session_t0.elapsed().as_micros()).unwrap_or(u64::MAX));
        timings
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct PublishTimings {
    aoi_us: u64,
    discover_us: u64,
    replicate_us: u64,
    policy_us: u64,
    encode_us: u64,
    enqueue_us: u64,
}

#[cfg(test)]
fn install_map1_test_interaction_fixtures(world: &mut World, registry: &ContentRegistry) {
    let address = world_address_for_map(registry, MAP1, ChannelId::DEFAULT, InstanceId::DEFAULT)
        .expect("MAP1 test address");
    let spawn = spawn_point_position(registry, MAP1_AUTHORED, "default").expect("MAP1 test spawn");
    for (authored, offset_x) in [
        ("npc.welcome.traveler_stayed", 0.75_f32),
        ("entity.interactable.chest", -0.75_f32),
    ] {
        let definition = registry
            .entity(authored)
            .unwrap_or_else(|| panic!("test fixture definition {authored}"));
        let request = entity_spawn_request(
            registry,
            definition.content_id,
            address,
            [spawn[0] + offset_x, spawn[1]],
        )
        .unwrap_or_else(|error| panic!("test fixture {authored}: {error}"));
        world
            .spawn(request)
            .unwrap_or_else(|| panic!("spawn test fixture {authored}"));
    }
}

fn instantiate_startup_maps(world: &mut World, registry: &ContentRegistry) {
    for (authored, content_id) in [(MAP1_AUTHORED, MAP1), (MAP2_AUTHORED, MAP2)] {
        let Some(addr) = world_address_for_map(
            registry,
            content_id,
            ChannelId::DEFAULT,
            InstanceId::DEFAULT,
        ) else {
            panic!("no MapId for {authored}");
        };
        let plan = map_plan(registry, authored, addr).unwrap_or_else(|err| {
            panic!("map plan {authored}: {err}");
        });
        world.ensure_map(&plan).unwrap_or_else(|err| {
            panic!("instantiate {authored}: {err:?}");
        });
    }
}

fn log_dev_interaction_fixtures(world: &purgatory_simulation::World) {
    let mut n = 0u32;
    for id in world.iter() {
        if world.interactable_of(id).is_none() {
            continue;
        }
        n += 1;
        let pos = world
            .transform_of(id)
            .map(|t| t.position)
            .unwrap_or([f32::NAN, f32::NAN]);
        let addr = world
            .address_of(id)
            .map(|a| a.to_string())
            .unwrap_or_else(|| "-".into());
        println!(
            "6B_TRACE spawn id={id} pos=({:.3},{:.3}) address={addr}",
            pos[0], pos[1]
        );
    }
    println!("6B_TRACE spawn count={n} (startup once, not per tick)");
}

fn verbose_snapshots() -> bool {
    std::env::var_os("PURGATORY_NET_VERBOSE").is_some()
}

fn map_reject(reason: InteractionReject) -> InteractRejectReason {
    match reason {
        InteractionReject::TargetMissing => InteractRejectReason::TargetMissing,
        InteractionReject::StaleId => InteractRejectReason::StaleId,
        InteractionReject::WrongAddress => InteractRejectReason::WrongAddress,
        InteractionReject::OutOfRange => InteractRejectReason::OutOfRange,
        InteractionReject::NotInteractable => InteractRejectReason::NotInteractable,
        InteractionReject::Unavailable => InteractRejectReason::Unavailable,
        InteractionReject::InvalidSession => InteractRejectReason::InvalidSession,
        InteractionReject::ReentryLocked => InteractRejectReason::OutOfRange,
    }
}

fn interact_reject_trace(reason: InteractionReject) -> &'static str {
    match reason {
        InteractionReject::TargetMissing => "target_missing",
        InteractionReject::StaleId => "stale_id",
        InteractionReject::WrongAddress => "wrong_address",
        InteractionReject::OutOfRange => "out_of_range",
        InteractionReject::NotInteractable => "not_interactable",
        InteractionReject::Unavailable => "unavailable",
        InteractionReject::InvalidSession => "invalid_session",
        InteractionReject::ReentryLocked => "reentry_locked",
    }
}

fn map_close_reason(reason: InteractionCloseReason) -> InteractCloseReason {
    match reason {
        InteractionCloseReason::Requested => InteractCloseReason::Requested,
        InteractionCloseReason::TargetGone => InteractCloseReason::TargetGone,
        InteractionCloseReason::AddressChanged => InteractCloseReason::AddressChanged,
        InteractionCloseReason::OutOfRange => InteractCloseReason::OutOfRange,
        InteractionCloseReason::Disconnected => InteractCloseReason::Disconnected,
    }
}

impl Default for GameplayOwner {
    fn default() -> Self {
        Self::new()
    }
}

include!("durable_owner_methods.rs");

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_common::MONSTER_MOSS_CRAB;
    include!("monster_loot_tests.rs");

    fn test_lease(
        character_id: CharacterId,
        generation: u64,
    ) -> purgatory_persistence::LeaseAuthority {
        purgatory_persistence::LeaseAuthority {
            login: purgatory_common::DevLogin::parse("dev.local").unwrap(),
            character_id,
            generation,
        }
    }
    use purgatory_protocol::{ReplicationRecord, SnapshotEntity, decode_replication_frame};
    use purgatory_simulation::{ActionKind, ActionPhase};
    use std::collections::HashMap;

    struct ReplicaView {
        epoch: u32,
        sequence: u32,
        local_player_entity: WireEntityId,
        last_acknowledged_input_sequence: u32,
        input_epoch: u16,
        local_grounded: bool,
        local_map: u32,
        local_channel: u32,
        local_instance: u32,
        entities: HashMap<WireEntityId, SnapshotEntity>,
        content: HashMap<WireEntityId, Option<ContentId>>,
        humanoid: HashMap<WireEntityId, bool>,
        saw_update_before_enter: bool,
    }

    impl ReplicaView {
        fn new() -> Self {
            Self {
                epoch: 0,
                sequence: 0,
                local_player_entity: WireEntityId {
                    index: 0,
                    generation: 0,
                },
                last_acknowledged_input_sequence: 0,
                input_epoch: 0,
                local_grounded: false,
                local_map: 0,
                local_channel: 0,
                local_instance: 0,
                entities: HashMap::new(),
                content: HashMap::new(),
                humanoid: HashMap::new(),
                saw_update_before_enter: false,
            }
        }

        fn apply_payload(&mut self, payload: &[u8]) {
            let frame = decode_replication_frame(payload).expect("frame");
            if frame.observer_baseline_epoch < self.epoch {
                return;
            }
            if frame.observer_baseline_epoch > self.epoch {
                self.entities.clear();
                self.content.clear();
                self.humanoid.clear();
                self.epoch = frame.observer_baseline_epoch;
            }
            self.sequence = frame.snapshot_sequence;
            self.local_player_entity = frame.local_player_entity;
            self.last_acknowledged_input_sequence = frame.last_acknowledged_input_sequence;
            self.input_epoch = frame.input_epoch;
            self.local_grounded = frame.local_grounded;
            self.local_map = frame.local_map;
            self.local_channel = frame.local_channel;
            self.local_instance = frame.local_instance;
            for rec in frame.records {
                match rec {
                    ReplicationRecord::Enter {
                        entity,
                        content_id,
                        equipment,
                        ..
                    } => {
                        let id = entity.entity_id;
                        self.content.insert(id, content_id);
                        self.humanoid.insert(id, equipment.is_some());
                        self.entities.insert(id, entity);
                    }
                    ReplicationRecord::Update {
                        entity_id,
                        position,
                        velocity,
                        ..
                    } => {
                        if let Some(e) = self.entities.get_mut(&entity_id) {
                            if let Some(p) = position {
                                e.position = p;
                            }
                            if let Some(v) = velocity {
                                e.velocity = v;
                            }
                        } else {
                            self.saw_update_before_enter = true;
                        }
                    }
                    ReplicationRecord::Leave { entity_id } => {
                        self.entities.remove(&entity_id);
                        self.content.remove(&entity_id);
                        self.humanoid.remove(&entity_id);
                    }
                }
            }
        }

        fn player_count(&self) -> usize {
            self.entities
                .values()
                .filter(|e| e.kind == purgatory_protocol::ReplicatedKind::Player)
                .count()
        }
    }

    fn bind_pipe(owner: &mut GameplayOwner, id: ConnectionId) -> ReplicationPipe {
        let (pipe, _rx) = ReplicationPipe::new();
        owner.bindings.get_mut(&id).unwrap().replication = Some(pipe.clone());
        pipe
    }

    fn drain(pipe: &ReplicationPipe, view: &mut ReplicaView) {
        while let Some(frame) = pipe.pop() {
            view.apply_payload(&frame.payload);
        }
    }

    fn cmd(seq: u32, axis: MoveAxis, jump: bool, down: bool) -> InputCommand {
        InputCommand {
            input_epoch: 0,
            sequence: seq,
            move_axis: axis,
            jump_pressed: jump,
            down_held: down,
            portal_held: false,
        }
    }

    /// Phase 1 (review M6): a connection's mailbox is bound on the lifecycle
    /// queue, drained every tick, and dropped once the connection's senders go.
    #[tokio::test]
    async fn connection_input_mailbox_is_drained_and_released() {
        let (shared, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(41);
        owner.attach(id);
        let own = shared
            .with_connection_mailbox(id)
            .await
            .expect("owner alive");
        for seq in 1..=3 {
            own.input
                .try_send(InputUpdate::Command {
                    connection_id: id,
                    command: cmd(seq, MoveAxis::Right, false, false),
                })
                .expect("mailbox has room");
        }
        let accepted_before = owner.input_accepted;
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_mailbox_count(), 1);
        assert_eq!(owner.input_accepted, accepted_before + 3);
        assert_eq!(own.input.capacity(), CONNECTION_INPUT_MAILBOX_CAP);

        // Another connection's full mailbox does not hold this one up.
        let other = ConnectionId::from_raw(42);
        owner.attach(other);
        let flood = shared.with_connection_mailbox(other).await.unwrap();
        while flood
            .input
            .try_send(InputUpdate::HeldCancel {
                connection_id: other,
            })
            .is_ok()
        {}
        own.input
            .try_send(InputUpdate::Command {
                connection_id: id,
                command: cmd(4, MoveAxis::Right, false, false),
            })
            .expect("own mailbox is independent of the flood");
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_accepted, accepted_before + 4);

        drop(own);
        drop(flood);
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_mailbox_count(), 0);
    }

    /// Review fix (Phase 0/1, B.3): the depth stat is the deepest of the
    /// shared queue and any one connection's mailbox when a drain begins.
    #[tokio::test]
    async fn input_depth_at_drain_is_the_deepest_queue_when_the_drain_began() {
        let (shared, mut life_rx, mut input_rx) = gameplay_channels(16, 16);
        let mut owner = GameplayOwner::new();
        assert_eq!(owner.input_depth_at_drain(), 0);
        let a = ConnectionId::from_raw(51);
        let b = ConnectionId::from_raw(52);
        owner.attach(a);
        owner.attach(b);
        let box_a = shared.with_connection_mailbox(a).await.unwrap();
        let box_b = shared.with_connection_mailbox(b).await.unwrap();
        let queue = |tx: &GameplayTx, id: ConnectionId, count: u32| {
            for seq in 1..=count {
                tx.input
                    .try_send(InputUpdate::Command {
                        connection_id: id,
                        command: cmd(seq, MoveAxis::Right, false, false),
                    })
                    .expect("queue has room");
            }
        };

        // One mailbox holds 5: the depth is that mailbox's, not the sum.
        queue(&box_a, a, 5);
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_depth_at_drain(), 5);

        // The fullest mailbox wins over a shallower one.
        queue(&box_a, a, 3);
        queue(&box_b, b, 7);
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_depth_at_drain(), 7);

        // A deeper shared queue wins over the mailboxes.
        queue(&shared, a, 9);
        queue(&box_b, b, 2);
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_depth_at_drain(), 9);

        // Everything was applied, so the next drain starts empty.
        owner.drain(&mut life_rx, &mut input_rx);
        assert_eq!(owner.input_depth_at_drain(), 0);
    }

    fn latch_cmd(epoch: u16, seq: u32, portal_held: bool) -> InputCommand {
        InputCommand {
            input_epoch: epoch,
            sequence: seq,
            move_axis: MoveAxis::Neutral,
            jump_pressed: false,
            down_held: false,
            portal_held,
        }
    }

    fn cmd_epoch(epoch: u16, seq: u32, axis: MoveAxis, jump: bool, down: bool) -> InputCommand {
        InputCommand {
            input_epoch: epoch,
            sequence: seq,
            move_axis: axis,
            jump_pressed: jump,
            down_held: down,
            portal_held: false,
        }
    }

    fn command_update(id: ConnectionId, command: InputCommand) -> InputUpdate {
        InputUpdate::Command {
            connection_id: id,
            command,
        }
    }

    fn expire_input_gate(owner: &mut GameplayOwner) {
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        let n = purgatory_simulation::map_transition_input_lock_ticks()
            .max(purgatory_simulation::membership_transition_input_lock_ticks())
            .saturating_add(1);
        for _ in 0..n {
            owner.simulate_tick(dt);
        }
    }

    fn expire_dialogue_reopen_cooldown(owner: &mut GameplayOwner) {
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        for _ in 0..DIALOGUE_REOPEN_COOLDOWN_TICKS {
            owner.simulate_tick(dt);
        }
    }

    #[test]
    fn dev_spawn_item_uses_authoritative_world_drop_path() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        fund_ids(&mut owner, 85_000, 1);
        let item = purgatory_common::ITEM_SMALL_POTION;
        let before = owner.world().iter().count();

        owner
            .handle_dev_spawn_item(connection, item, 1)
            .expect("spawn item");

        assert_eq!(owner.world().iter().count(), before + 1);
    }

    #[test]
    fn dev_spawn_item_rejects_non_item_content() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        let not_item = ContentId::from_authored("skill.basic.strike").expect("ability id");

        let error = owner
            .handle_dev_spawn_item(connection, not_item, 1)
            .expect_err("non-item must be rejected");

        assert!(error.contains("not an authored item"));
    }

    #[test]
    fn dev_spawn_item_rejects_quantity_above_authored_stack_limit() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        let item = purgatory_common::ITEM_SMALL_POTION;
        let stack_limit = owner
            .registry
            .item_by_id(item)
            .expect("item definition")
            .stack_limit;

        let error = owner
            .handle_dev_spawn_item(connection, item, stack_limit.saturating_add(1))
            .expect_err("oversized stack must be rejected");

        assert!(error.contains("exceeds authored stack limit"));
    }

    #[test]
    fn detach_retains_latest_snapshot_when_persist_queue_is_full() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(77);
        let character_id = CharacterId::from_raw(77);
        owner.attach(connection);
        {
            let binding = owner.bindings.get_mut(&connection).unwrap();
            binding.character_id = Some(character_id);
            binding.persistence_revision = 5;
            binding.restore = RestoreIntent {
                map_authored: MAP2_AUTHORED.into(),
                point_id: "default".into(),
                checkpoint_id: None,
            };
        }
        let persist = PersistenceHandle::saturated_for_test();
        owner.set_persist(persist.clone());

        owner.detach(connection);

        assert!(!owner.bindings.contains_key(&connection));
        let deferred = persist.deferred_for_test(character_id).unwrap();
        assert_eq!(deferred.character_id, character_id);
        assert_eq!(deferred.persistence_revision, 6);
        assert_eq!(deferred.restore.map_authored, MAP2_AUTHORED);
        let diagnostics = persist.diagnostics();
        assert_eq!(diagnostics.queue_full, 1);
        assert_eq!(diagnostics.deferred_latest, 1);
    }

    #[test]
    fn dev_spawn_item_rejects_disconnected_target() {
        let mut owner = GameplayOwner::new();
        let item = ContentId::from_authored("item.debug.small_potion").expect("item id");

        let error = owner
            .handle_dev_spawn_item(ConnectionId::from_raw(999), item, 1)
            .expect_err("missing binding must be rejected");

        assert!(error.contains("no gameplay binding"));
    }

    #[test]
    fn dev_narrative_reset_restores_welcome_defaults_and_is_actor_scoped() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let actor_a = owner.entity_of(a).expect("actor a");
        let actor_b = owner.entity_of(b).expect("actor b");

        owner
            .narrative
            .set_fact(actor_a, "welcome.workshop.package_needed", false);
        owner.narrative.set_fact(actor_b, "fact.other", true);
        owner
            .narrative
            .mark_npc_met(actor_a, "npc.welcome.traveler_stayed");

        owner
            .handle_dev_narrative(a, DevNarrativeCommand::Reset)
            .expect("reset");

        assert!(
            owner
                .narrative
                .fact(actor_a, "welcome.workshop.package_needed")
        );
        assert!(
            owner
                .narrative
                .fact(actor_a, "welcome.workshop.package_at_inn")
        );
        assert!(
            !owner
                .narrative
                .fact(actor_a, "welcome.workshop.package_delivered")
        );
        assert!(
            !owner
                .narrative
                .npc_met(actor_a, "npc.welcome.traveler_stayed")
        );
        assert!(owner.narrative.fact(actor_b, "fact.other"));
    }

    #[test]
    fn dev_narrative_fact_changes_are_actor_scoped() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let actor_a = owner.entity_of(a).expect("actor a");
        let actor_b = owner.entity_of(b).expect("actor b");

        owner
            .handle_dev_narrative(
                a,
                DevNarrativeCommand::SetFact {
                    fact_id: "fact.dev.test".into(),
                    value: true,
                },
            )
            .expect("set fact");
        assert!(owner.narrative.fact(actor_a, "fact.dev.test"));
        assert!(!owner.narrative.fact(actor_b, "fact.dev.test"));

        owner
            .handle_dev_narrative(
                a,
                DevNarrativeCommand::ClearFact {
                    fact_id: "fact.dev.test".into(),
                },
            )
            .expect("clear fact");
        assert!(!owner.narrative.fact(actor_a, "fact.dev.test"));
    }

    #[test]
    fn dev_narrative_rejects_disconnected_target_and_unknown_npc() {
        let mut owner = GameplayOwner::new();
        let disconnected = owner
            .handle_dev_narrative(ConnectionId::from_raw(999), DevNarrativeCommand::Reset)
            .expect_err("missing binding");
        assert!(disconnected.contains("no gameplay binding"));

        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        let unknown = owner
            .handle_dev_narrative(
                a,
                DevNarrativeCommand::MarkNpcMet {
                    npc_authored_id: "npc.does.not.exist".into(),
                },
            )
            .expect_err("unknown npc");
        assert!(unknown.contains("not an authored runtime NPC dialogue"));
    }

    #[test]
    fn first_sequence_must_be_one() {
        let mut s = SessionInput::new();
        assert_eq!(
            s.apply(cmd(2, MoveAxis::Right, false, false)),
            SeqDecision::Gap
        );
        assert_eq!(
            s.apply(cmd(1, MoveAxis::Right, false, false)),
            SeqDecision::Accept
        );
        assert_eq!(s.last_received_seq, Some(1));
        assert_eq!(s.last_acknowledged_seq, None);
        assert_eq!(s.queued_len(), 1);
    }

    #[test]
    fn duplicate_is_ignored() {
        let mut s = SessionInput::new();
        assert_eq!(
            s.apply(cmd(1, MoveAxis::Right, false, false)),
            SeqDecision::Accept
        );
        assert_eq!(
            s.apply(cmd(1, MoveAxis::Left, true, true)),
            SeqDecision::Duplicate
        );
        assert_eq!(s.queued_len(), 1);
        assert_eq!(s.move_axis, MoveAxis::Neutral);
    }

    #[test]
    fn dialogue_ui_lock_neutralizes_input_without_transition_gate() {
        let mut s = SessionInput::new();
        assert_eq!(
            s.apply(cmd(1, MoveAxis::Right, true, false)),
            SeqDecision::Accept
        );
        s.lock_ui();
        assert!(s.ui_locked());
        assert!(!s.input_gated(), "UI lock must not zero physics velocity");
        assert_eq!(s.take_for_tick(), PlayerInput::idle());
        assert_eq!(s.last_acknowledged(), 1);

        s.unlock_ui();
        assert!(!s.ui_locked());
        assert!(!s.input_gated());
    }

    #[test]
    fn stale_is_ignored() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Neutral, false, false));
        s.apply(cmd(2, MoveAxis::Neutral, false, false));
        assert_eq!(
            s.apply(cmd(1, MoveAxis::Right, true, false)),
            SeqDecision::Stale
        );
        assert_eq!(s.queued_len(), 2);
    }

    #[test]
    fn wrap_is_stale_no_wrap_within_session() {
        assert_eq!(
            SessionInput::classify(Some(u32::MAX), 0),
            SeqDecision::Stale
        );
        assert_eq!(SessionInput::classify(None, 0), SeqDecision::Gap);
        assert_eq!(SessionInput::classify(None, 1), SeqDecision::Accept);
        assert_eq!(SessionInput::classify(Some(1), 2), SeqDecision::Accept);
        assert_eq!(SessionInput::classify(Some(1), 3), SeqDecision::Gap);
    }

    #[test]
    fn right_then_neutral_consumes_one_per_tick() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Right, false, false));
        s.apply(cmd(2, MoveAxis::Neutral, false, false));
        let first = s.take_for_tick();
        assert_eq!(first.move_axis, 1);
        assert_eq!(s.last_acknowledged(), 1);
        let second = s.take_for_tick();
        assert_eq!(second.move_axis, 0);
        assert_eq!(s.last_acknowledged(), 2);
    }

    #[test]
    fn jump_consumed_once_then_continuation_is_not_a_jump() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Neutral, true, false));
        let first = s.take_for_tick();
        let second = s.take_for_tick();
        assert!(first.jump_pressed);
        assert!(!second.jump_pressed);
        assert_eq!(s.unmatched_continuation_ticks, 1);
    }

    #[test]
    fn duplicate_jump_does_not_double_jump() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Neutral, true, false));
        s.apply(cmd(1, MoveAxis::Neutral, true, false));
        let input = s.take_for_tick();
        assert!(input.jump_pressed);
        assert!(!s.take_for_tick().jump_pressed);
    }

    #[test]
    fn queued_jump_is_not_or_ed_into_earlier_tick() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Right, false, false));
        s.apply(cmd(2, MoveAxis::Neutral, true, false));
        let first = s.take_for_tick();
        assert_eq!(first.move_axis, 1);
        assert!(!first.jump_pressed);
        let second = s.take_for_tick();
        assert_eq!(second.move_axis, 0);
        assert!(second.jump_pressed);
    }

    #[test]
    fn continuation_debt_saturates_and_does_not_wrap() {
        let mut s = SessionInput::new();
        s.unmatched_continuation_ticks = u16::MAX;
        let _ = s.take_for_tick();
        assert_eq!(s.unmatched_continuation_ticks, u16::MAX);
    }

    #[test]
    fn k_zero_queue_depth_three_does_not_collapse() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Right, false, false));
        s.apply(cmd(2, MoveAxis::Left, false, false));
        s.apply(cmd(3, MoveAxis::Neutral, false, false));
        assert_eq!(s.unmatched_continuation_ticks, 0);
        let first = s.take_for_tick();
        assert_eq!(first.move_axis, 1);
        assert_eq!(s.last_acknowledged(), 1);
        assert_eq!(s.queued_len(), 2);
        assert_eq!(s.unmatched_continuation_ticks, 0);
        assert_eq!(s.late_collapse_count, 0);
    }

    #[test]
    fn split_hol_late_collapse_keeps_remainder_debt() {
        let mut s = SessionInput::new();
        for _ in 0..5 {
            let _ = s.take_for_tick();
        }
        assert_eq!(s.unmatched_continuation_ticks, 5);
        s.apply(cmd(1, MoveAxis::Right, false, false));
        s.apply(cmd(2, MoveAxis::Right, false, false));
        let first = s.take_for_tick();
        assert_eq!(first.move_axis, 1);
        assert_eq!(s.last_acknowledged(), 2);
        assert_eq!(s.unmatched_continuation_ticks, 3);
        assert_eq!(s.late_collapse_count, 1);
        s.apply(cmd(3, MoveAxis::Left, false, false));
        s.apply(cmd(4, MoveAxis::Left, false, false));
        s.apply(cmd(5, MoveAxis::Neutral, false, false));
        let second = s.take_for_tick();
        assert_eq!(second.move_axis, 0);
        assert_eq!(s.last_acknowledged(), 5);
        assert_eq!(s.unmatched_continuation_ticks, 0);
        assert_eq!(s.queued_len(), 0);
    }

    #[test]
    fn late_collapse_ors_jump_and_acks_prefix_in_one_tick() {
        let mut s = SessionInput::new();
        for _ in 0..3 {
            let _ = s.take_for_tick();
        }
        s.apply(cmd(1, MoveAxis::Right, false, false));
        s.apply(cmd(2, MoveAxis::Right, true, false));
        s.apply(cmd(3, MoveAxis::Neutral, false, false));
        let input = s.take_for_tick();
        assert!(input.jump_pressed);
        assert_eq!(input.move_axis, 0);
        assert_eq!(s.last_acknowledged(), 3);
        assert_eq!(s.unmatched_continuation_ticks, 0);
        assert_eq!(s.late_collapse_count, 1);
    }

    #[test]
    fn held_cancel_is_idempotent() {
        let mut s = SessionInput::new();
        s.apply(cmd(1, MoveAxis::Right, false, true));
        s.apply(cmd(2, MoveAxis::Right, false, true));
        s.apply(cmd(3, MoveAxis::Left, true, false));
        s.held_cancel();
        assert_eq!(s.queued_len(), 0);
        assert_eq!(s.move_axis, MoveAxis::Neutral);
        assert!(!s.down_held);
        assert_eq!(s.last_acknowledged_seq, Some(3));
        assert_eq!(s.unmatched_continuation_ticks, 0);
        assert_eq!(s.held_cancel_count, 1);
        s.held_cancel();
        assert_eq!(s.last_acknowledged_seq, Some(3));
        assert_eq!(s.queued_len(), 0);
        assert_eq!(s.held_cancel_count, 2);
        assert_eq!(s.take_for_tick().move_axis, 0);
    }

    /// Focus loss is a HeldCancel boundary: latched Right/Left/Down does not
    /// survive, focus regain adds nothing, and a later opposite tap cannot
    /// restore the pre-focus axis.
    #[test]
    fn focus_loss_held_cancel_stays_neutral_across_regain() {
        for held in [MoveAxis::Right, MoveAxis::Left] {
            let other = match held {
                MoveAxis::Right => MoveAxis::Left,
                MoveAxis::Left => MoveAxis::Right,
                MoveAxis::Neutral => unreachable!(),
            };
            let mut s = SessionInput::new();
            assert_eq!(s.apply(cmd(1, held, false, true)), SeqDecision::Accept);
            let consumed = s.take_for_tick();
            assert_eq!(consumed.move_axis, held.to_i8());
            assert!(consumed.down_held);
            let latched = s.take_for_tick();
            assert_eq!(latched.move_axis, held.to_i8());
            assert!(latched.down_held);
            assert_eq!(s.apply(cmd(2, held, false, true)), SeqDecision::Accept);
            s.held_cancel();
            assert_eq!(s.move_axis, MoveAxis::Neutral);
            assert!(!s.down_held);
            assert_eq!(s.queued_len(), 0);
            let regained = s.take_for_tick();
            assert_eq!(regained.move_axis, 0);
            assert!(!regained.down_held);
            let still = s.take_for_tick();
            assert_eq!(still.move_axis, 0);
            assert!(!still.down_held);
            assert_eq!(s.apply(cmd(3, other, false, false)), SeqDecision::Accept);
            assert_eq!(s.take_for_tick().move_axis, other.to_i8());
            assert_eq!(
                s.apply(cmd(4, MoveAxis::Neutral, false, false)),
                SeqDecision::Accept
            );
            assert_eq!(s.take_for_tick().move_axis, 0);
            assert_eq!(s.take_for_tick().move_axis, 0);
            assert_ne!(s.move_axis, held);
        }
    }

    #[test]
    fn epoch_at_max_next_bump_does_not_wrap() {
        let mut s = SessionInput::new();
        s.input_epoch = u16::MAX;
        assert!(s.bump_epoch().is_none());
        assert_eq!(s.input_epoch, u16::MAX);
        assert_eq!(s.last_received_seq, None);
    }

    #[test]
    fn old_epoch_is_rejected() {
        let mut s = SessionInput::new();
        assert_eq!(s.bump_epoch(), Some(1));
        let mut old = cmd(1, MoveAxis::Right, false, false);
        old.input_epoch = 0;
        assert_eq!(s.apply(old), SeqDecision::OldEpoch);
        let mut next = cmd(1, MoveAxis::Right, false, false);
        next.input_epoch = 1;
        assert_eq!(s.apply(next), SeqDecision::Accept);
    }

    #[test]
    fn transition_lock_neutralizes_and_ignores_queued_movement() {
        let mut s = SessionInput::new();
        assert_eq!(
            s.apply(cmd(1, MoveAxis::Right, false, false)),
            SeqDecision::Accept
        );
        assert_eq!(s.take_for_tick().move_axis, 1);
        assert_eq!(s.bump_epoch(), Some(1));
        s.lock_transition(InputGateReason::MapTransition);
        assert!(s.input_gated());
        assert_eq!(s.input_gate_reason(), Some(InputGateReason::MapTransition));
        assert_eq!(s.queued_len(), 0);
        let mut held = cmd(1, MoveAxis::Right, true, true);
        held.input_epoch = 1;
        assert_eq!(s.apply(held), SeqDecision::Accept);
        assert_eq!(s.queued_len(), 1);
        let ticks = InputGateReason::MapTransition.lock_ticks();
        for i in 0..ticks {
            let input = s.take_for_tick();
            assert_eq!(input.move_axis, 0, "tick {i} must stay idle while gated");
            assert!(!input.jump_pressed);
            assert!(!input.down_held);
            assert_eq!(s.move_axis, MoveAxis::Neutral);
        }
        assert!(!s.input_gated());
        assert_eq!(s.input_gate_reason(), None);
        assert_eq!(s.queued_len(), 0);
        let continued = s.take_for_tick();
        assert_eq!(
            continued.move_axis, 0,
            "stale gated command must not become continuation"
        );
        let mut resume = cmd(2, MoveAxis::Right, false, false);
        resume.input_epoch = 1;
        assert_eq!(s.apply(resume), SeqDecision::Accept);
        assert_eq!(s.take_for_tick().move_axis, 1);
    }

    #[test]
    fn old_epoch_still_rejected_while_gated() {
        let mut s = SessionInput::new();
        assert_eq!(s.bump_epoch(), Some(1));
        s.lock_transition(InputGateReason::MapTransition);
        let mut old = cmd(1, MoveAxis::Right, false, false);
        old.input_epoch = 0;
        assert_eq!(s.apply(old), SeqDecision::OldEpoch);
        assert_eq!(s.take_for_tick().move_axis, 0);
    }

    #[test]
    fn reconnect_starts_clean() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Right, true, true)));
        let old = owner.entity_of(a).expect("entity");
        owner.detach(a);
        assert!(!owner.contains_entity(old));
        assert_eq!(owner.player_count(), 0);
        owner.attach(a);
        let new = owner.entity_of(a).expect("new");
        assert_ne!(old, new);
        assert!(!owner.contains_entity(old), "stale EntityId is dead");
        assert_eq!(owner.last_seq(a), None);
        let grounded = owner.world().player_body_of(new).unwrap();
        assert!(grounded.grounded);
        assert_eq!(grounded.velocity, [0.0, 0.0]);
    }

    #[test]
    fn channel_capacity_counts_gameplay_and_reopens_on_detach() {
        let mut owner = GameplayOwner::new();
        owner.set_channel_capacity(1);
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        let player = |id| PersistentCharacter::new_default(CharacterId::from_raw(id));
        assert_eq!(owner.population(), 0);
        assert_eq!(owner.enter(a, player(7), None, None), Ok(()));
        assert_eq!(
            owner.enter(b, player(8), None, None),
            Err(EnterError::ChannelFull)
        );
        assert!(owner.entity_of(b).is_none());
        assert_eq!(owner.population(), 1);
        owner.detach(a);
        assert_eq!(owner.population(), 0);
        assert_eq!(owner.enter(b, player(8), None, None), Ok(()));
    }

    #[test]
    fn character_occupancy_rejects_second_session_and_reconnect_gets_new_entity() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        assert_eq!(owner.enter(a, character.clone(), None, None), Ok(()));
        let first = owner.entity_of(a).expect("spawned");
        assert_eq!(
            owner.enter(b, character.clone(), None, None),
            Err(EnterError::Occupied)
        );
        assert!(owner.entity_of(b).is_none());
        owner.detach(a);
        let c = ConnectionId::from_raw(3);
        assert_eq!(owner.enter(c, character, None, None), Ok(()));
        let second = owner.entity_of(c).expect("respawned");
        assert_ne!(first, second);
        assert!(!owner.contains_entity(first));
    }

    #[test]
    fn pending_durable_blocks_detach_and_same_character_reconnect() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 1));
        assert!(owner.begin_durable(connection));
        assert_eq!(
            owner
                .stop_for_reconnect(character.character_id)
                .unwrap_err(),
            EnterError::Pending
        );
        assert!(owner.entity_of(connection).is_some());
        owner.detach(connection);
        assert!(owner.entity_of(connection).is_some());
        owner.finish_durable(connection, 4);
        assert!(owner.entity_of(connection).is_none());
    }

    #[test]
    fn logout_with_pending_durable_hands_back_the_snapshot_after_settle() {
        // Phase 0, F4: a pending logout no longer schedules a detach that
        // saves without releasing. The caller retries and gets the handoff.
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 2));
        assert!(owner.begin_durable(connection));
        assert_eq!(
            owner.prepare_logout(connection).unwrap_err(),
            EnterError::Pending
        );
        owner.finish_durable(connection, 4);
        assert!(
            owner.entity_of(connection).is_some(),
            "a pending logout must not turn into a detach that skips the release"
        );
        let (authority, snapshot) = owner
            .prepare_logout(connection)
            .unwrap()
            .expect("leased handoff");
        assert_eq!(authority.generation, 2);
        assert_eq!(snapshot.persistence_revision, 5);
        assert!(owner.entity_of(connection).is_none());
        assert!(!owner.occupancy.contains_key(&character.character_id));
    }

    #[test]
    fn a_dropped_freeze_reply_thaws_the_old_session() {
        // Review-fix branch (d301c59), ported at the merge: if the
        // reconnecting task is gone before the owner answers, nobody will save
        // or complete the handoff, so the old session must not stay frozen.
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 1));
        let entity = owner.entity_of(connection).unwrap();
        let (lifecycle_tx, mut lifecycle_rx) = tokio::sync::mpsc::channel(4);
        let (_input_tx, mut input_rx) = tokio::sync::mpsc::channel(4);
        let (reply, reply_rx) = tokio::sync::oneshot::channel();
        drop(reply_rx);
        lifecycle_tx
            .try_send(LifecycleCmd::FreezeForReconnect {
                character_id: character.character_id,
                reply,
            })
            .unwrap();
        owner.drain(&mut lifecycle_rx, &mut input_rx);
        assert_eq!(owner.entity_of(connection), Some(entity));
        assert!(
            !owner.player_actions_blocked(connection),
            "thawed: the player acts again"
        );
        assert!(
            owner.freeze_for_reconnect(character.character_id).is_ok(),
            "a later reconnect can freeze it again"
        );
    }

    #[test]
    fn reconnect_freeze_keeps_the_character_until_the_save_settles() {
        // Phase 0, F5: the handoff save happens before the old session leaves
        // `World`, so a failed save loses nothing.
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        owner
            .enter(connection, character.clone(), None, Some(tx))
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 3));
        let entity = owner.entity_of(connection).unwrap();

        let (frozen, authority, snapshot) =
            owner.freeze_for_reconnect(character.character_id).unwrap();
        assert_eq!(frozen, connection);
        assert_eq!(authority.generation, 3);
        assert_eq!(
            snapshot.persistence_revision,
            character.persistence_revision.saturating_add(1)
        );
        assert!(owner.contains_entity(entity), "still in World while saving");
        assert!(
            !owner.begin_durable(connection),
            "frozen stops new commands"
        );
        assert_eq!(
            owner
                .freeze_for_reconnect(character.character_id)
                .unwrap_err(),
            EnterError::Occupied,
            "a second reconnect cannot take the same handoff"
        );

        owner.complete_reconnect_stop(connection, false).unwrap();
        assert!(
            owner.contains_entity(entity),
            "a failed save thaws the session"
        );
        assert!(owner.begin_durable(connection));
        owner.finish_durable(connection, 1);
        while let Ok(message) = rx.try_recv() {
            assert!(
                !matches!(message, ServerControl::Disconnect(_)),
                "a thawed session is not told to leave"
            );
        }

        owner.freeze_for_reconnect(character.character_id).unwrap();
        owner.complete_reconnect_stop(connection, true).unwrap();
        assert!(!owner.contains_entity(entity));
        assert!(!owner.occupancy.contains_key(&character.character_id));
        let mut superseded = false;
        while let Ok(message) = rx.try_recv() {
            superseded |= matches!(message, ServerControl::Disconnect(_));
        }
        assert!(superseded, "the old connection is told to close");
    }

    #[test]
    fn transfer_freeze_forces_safe_point_restore_not_source_xy() {
        let mut owner = GameplayOwner::new();
        let mut character = PersistentCharacter::new_default(CharacterId::from_raw(17));
        character.restore = RestoreIntent {
            map_authored: MAP1_AUTHORED.into(),
            point_id: "default".into(),
            checkpoint_id: Some("would_be_checkpoint".into()),
        };
        let connection = ConnectionId::from_raw(17);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 1));
        assert!(owner.set_player_x(connection, -8.0));
        let (_, snapshot) = owner.freeze_for_transfer(connection).unwrap();
        assert_eq!(snapshot.restore.map_authored, MAP1_AUTHORED);
        assert_eq!(snapshot.restore.point_id, "default");
        assert_eq!(
            snapshot.restore.checkpoint_id, None,
            "channel transfer must use Safe Point, not a checkpoint carry"
        );
        assert_eq!(
            owner.bindings[&connection].restore.checkpoint_id,
            None,
            "binding restore follows the transfer Safe Point intent"
        );
        owner
            .complete_transfer_stop(connection, false, None)
            .unwrap();
    }

    #[test]
    fn transfer_freeze_saves_then_leaves_without_a_second_save_or_thaws() {
        // Phase 3 (ADR-0081): a channel change freezes the character, the
        // caller saves and asks the Director, then the character either
        // leaves World (moved) or thaws (refused).
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(4);
        owner
            .enter(connection, character.clone(), None, Some(tx))
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 3));
        let entity = owner.entity_of(connection).unwrap();

        assert!(owner.begin_durable(connection));
        assert_eq!(
            owner.freeze_for_transfer(connection).unwrap_err(),
            EnterError::Pending,
            "a pending durable command settles first"
        );
        owner.finish_durable(connection, 2);
        let (authority, snapshot) = owner.freeze_for_transfer(connection).unwrap();
        assert_eq!(authority.generation, 3);
        assert_eq!(snapshot.persistence_revision, 3);
        assert!(owner.contains_entity(entity), "still in World while saving");
        assert!(
            !owner.begin_durable(connection),
            "frozen stops new commands"
        );
        assert_eq!(
            owner.freeze_for_transfer(connection).unwrap_err(),
            EnterError::Occupied,
            "one change at a time"
        );
        assert_eq!(
            owner
                .freeze_for_reconnect(character.character_id)
                .unwrap_err(),
            EnterError::Occupied,
            "a reconnect cannot take a character that is changing channel"
        );

        owner
            .complete_transfer_stop(connection, false, None)
            .unwrap();
        assert!(owner.contains_entity(entity), "a refused change thaws");
        assert!(owner.begin_durable(connection));
        owner.finish_durable(connection, 3);

        owner.freeze_for_transfer(connection).unwrap();
        owner
            .complete_transfer_stop(connection, true, None)
            .unwrap();
        assert!(!owner.contains_entity(entity));
        assert!(!owner.occupancy.contains_key(&character.character_id));
        assert!(
            owner.prepare_logout(connection).unwrap().is_none(),
            "a moved character has nothing left to save or release"
        );
        while let Ok(message) = rx.try_recv() {
            assert!(
                !matches!(message, ServerControl::Disconnect(_)),
                "the moving connection closes itself; it is not superseded"
            );
        }
        assert_eq!(
            owner
                .complete_transfer_stop(connection, true, None)
                .unwrap_err(),
            EnterError::Occupied
        );
    }

    #[test]
    fn a_thaw_after_a_committed_transfer_save_adopts_its_revision() {
        // Phase 3 review: the handoff save commits revision r+1 before the
        // Director answers. A refused or settled-as-not-moved change thaws;
        // the next durable command must expect r+1, not r (StateBlocked).
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(9));
        let connection = ConnectionId::from_raw(3);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 4));
        assert!(owner.begin_durable(connection));
        owner.finish_durable(connection, 2);

        let (_, snapshot) = owner.freeze_for_transfer(connection).unwrap();
        assert_eq!(snapshot.persistence_revision, 3);
        owner
            .complete_transfer_stop(connection, false, Some(snapshot.persistence_revision))
            .unwrap();
        let binding = &owner.bindings[&connection];
        assert_eq!(
            binding.committed_revision, 3,
            "the saved revision is adopted"
        );
        assert_eq!(binding.persistence_revision, 3);
        assert_eq!(
            owner.durable_context(connection).unwrap().2,
            3,
            "the next durable command expects the stored revision"
        );
        let (_, next) = owner.freeze_for_transfer(connection).unwrap();
        assert_eq!(next.persistence_revision, 4, "the next save follows it");

        // A thaw after a failed save adopts nothing.
        owner
            .complete_transfer_stop(connection, false, None)
            .unwrap();
        assert_eq!(owner.bindings[&connection].committed_revision, 3);
        // An older revision never lowers the committed one.
        owner.freeze_for_transfer(connection).unwrap();
        owner
            .complete_transfer_stop(connection, false, Some(1))
            .unwrap();
        assert_eq!(owner.bindings[&connection].committed_revision, 3);
    }

    #[test]
    fn a_dead_character_or_one_in_a_dialogue_cannot_change_channel() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(10));
        let connection = ConnectionId::from_raw(4);
        let (tx, _rx) = tokio::sync::mpsc::channel(16);
        owner
            .enter(connection, character.clone(), None, Some(tx))
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 1));
        let actor = owner.entity_of(connection).unwrap();

        move_player_to_content(&mut owner, connection, "npc.welcome.traveler_stayed");
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: connection,
            target: wire_id(traveler),
        });
        assert!(owner.dialogues.active(actor).is_some(), "dialogue opened");
        assert_eq!(
            owner.freeze_for_transfer(connection).unwrap_err(),
            EnterError::Occupied,
            "a dialogue blocks a channel change"
        );
        owner.dialogues.forget_actor(actor);
        let (_, _) = owner.freeze_for_transfer(connection).unwrap();
        owner
            .complete_transfer_stop(connection, false, None)
            .unwrap();

        let max = owner.world().health_of(actor).unwrap().max;
        assert!(owner.world_mut().apply_damage(actor, max * 2.0));
        assert!(owner.world().health_of(actor).unwrap().is_dead());
        assert_eq!(
            owner.freeze_for_transfer(connection).unwrap_err(),
            EnterError::Occupied,
            "a dead character cannot change channel"
        );
    }

    #[test]
    fn a_lost_lease_or_an_unfrozen_binding_cannot_transfer() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(8));
        let connection = ConnectionId::from_raw(2);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        assert_eq!(
            owner.freeze_for_transfer(connection).unwrap_err(),
            EnterError::Occupied,
            "no lease, nothing to move"
        );
        owner.set_authority(connection, test_lease(character.character_id, 1));
        assert_eq!(
            owner
                .complete_transfer_stop(connection, true, None)
                .unwrap_err(),
            EnterError::Occupied,
            "only a frozen binding can be moved"
        );
        owner.lose_authority(connection);
        assert_eq!(
            owner.freeze_for_transfer(connection).unwrap_err(),
            EnterError::Occupied
        );
        assert_eq!(
            owner
                .freeze_for_transfer(ConnectionId::from_raw(99))
                .unwrap_err(),
            EnterError::Occupied
        );
    }

    #[test]
    fn reconnect_hands_back_the_sender_when_the_old_queue_is_full() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        owner
            .enter(connection, character.clone(), None, Some(tx.clone()))
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 3));
        // Drain whatever entry queued, then fill the queue with a message
        // that cannot be mistaken for the supersede close.
        while rx.try_recv().is_ok() {}
        let marker = || {
            ServerControl::EnterCharacterRejected(
                purgatory_protocol::CharacterEnterRejection::NotOwned,
            )
        };
        let mut filled = 0;
        while tx.try_send(marker()).is_ok() {
            filled += 1;
        }
        assert_eq!(filled, 2);
        owner.freeze_for_reconnect(character.character_id).unwrap();
        let undelivered = owner
            .complete_reconnect_stop(connection, true)
            .unwrap()
            .expect("a full queue returns the sender to the caller");
        assert!(!owner.occupancy.contains_key(&character.character_id));
        drop(tx);
        // The caller's awaited send completes once the old loop drains a slot.
        let seen = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap()
            .block_on(async {
                let send =
                    tokio::spawn(async move { undelivered.send(superseded_disconnect()).await });
                let mut seen = Vec::new();
                while let Some(message) = rx.recv().await {
                    seen.push(message);
                }
                send.await
                    .unwrap()
                    .expect("the awaited send reaches the old loop");
                seen
            });
        assert_eq!(seen.len(), filled + 1, "markers then the close: {seen:?}");
        assert!(
            seen[..filled]
                .iter()
                .all(|message| matches!(message, ServerControl::EnterCharacterRejected(_))),
            "the queued messages come first: {seen:?}"
        );
        assert!(
            matches!(seen.last(), Some(ServerControl::Disconnect(reason))
                if reason.code == purgatory_protocol::DisconnectReasonCode::AlreadyConnected),
            "the supersede close is the last message the old loop sees: {seen:?}"
        );
    }

    #[test]
    fn logout_during_a_failed_reconnect_save_still_detaches() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 3));
        owner.freeze_for_reconnect(character.character_id).unwrap();
        assert_eq!(owner.prepare_logout(connection), Ok(None));
        assert!(
            owner.entity_of(connection).is_some(),
            "the reconnect owns it"
        );
        owner.complete_reconnect_stop(connection, false).unwrap();
        assert!(owner.entity_of(connection).is_none());
        assert!(!owner.occupancy.contains_key(&character.character_id));
    }

    #[test]
    fn same_process_reconnect_removes_the_old_entity_before_the_new_enter() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let first_connection = ConnectionId::from_raw(1);
        owner
            .enter(first_connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(first_connection, test_lease(character.character_id, 3));
        let first = owner.entity_of(first_connection).unwrap();
        let (authority, snapshot) = owner.stop_for_reconnect(character.character_id).unwrap();
        assert_eq!(authority.generation, 3);
        assert_eq!(
            snapshot.persistence_revision,
            character.persistence_revision.saturating_add(1)
        );
        assert!(!owner.contains_entity(first));
        assert!(!owner.occupancy.contains_key(&character.character_id));
        let second_connection = ConnectionId::from_raw(2);
        owner
            .enter(second_connection, character, None, None)
            .unwrap();
        assert_ne!(owner.entity_of(second_connection).unwrap(), first);
    }

    #[test]
    fn committed_revision_is_visible_on_the_next_snapshot() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 1));
        assert!(owner.begin_durable(connection));
        owner.finish_durable(connection, 9);
        let (_, snapshot) = owner.stop_for_reconnect(character.character_id).unwrap();
        assert_eq!(snapshot.persistence_revision, 10);
    }

    #[test]
    fn lost_authority_rejects_gameplay_input() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        owner.lose_authority(connection);
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );
        assert_eq!(owner.ticks(), 0);
    }

    fn owned_restore(character: PersistentCharacter) -> purgatory_persistence::OwnedRestore {
        purgatory_persistence::OwnedRestore {
            character,
            items: Vec::new(),
            narrative: purgatory_persistence::CharacterNarrativeState::default(),
            ability_cooldowns: Vec::new(),
        }
    }

    fn lease_deadline_from_now() -> crate::network::lease_clock::LocalLeaseDeadline {
        crate::network::lease_clock::LocalLeaseDeadline::from_request(
            tokio::time::Instant::now(),
            purgatory_persistence::CHARACTER_LEASE_EXPIRY,
        )
    }

    async fn advance_past_expiry() {
        tokio::time::advance(
            purgatory_persistence::CHARACTER_LEASE_EXPIRY + std::time::Duration::from_millis(50),
        )
        .await;
        tokio::task::yield_now().await;
    }

    fn horizontal(owner: &GameplayOwner, connection: ConnectionId) -> f32 {
        owner
            .world()
            .player_body_of(owner.entity_of(connection).unwrap())
            .unwrap()
            .position[0]
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn expired_character_deadline_rejects_input_before_the_stop_message() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(11));
        let connection = ConnectionId::from_raw(4);
        let (tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        owner
            .enter_restored(
                connection,
                owned_restore(character.clone()),
                ChannelId::DEFAULT,
                Some(test_lease(character.character_id, 1)),
                None,
                None,
                Some(lease_deadline_from_now()),
            )
            .unwrap();
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        let before = horizontal(&owner, connection);
        tx.lifecycle
            .try_send(LifecycleCmd::LoseAuthority {
                connection_id: connection,
            })
            .unwrap();
        assert_eq!(life_rx.len(), 1, "the stop message must still be queued");
        advance_past_expiry().await;
        let accepted = owner.input_accepted;
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(2, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );
        assert_eq!(owner.input_accepted, accepted);
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "held input must not move the player after the local deadline"
        );
        assert_eq!(life_rx.len(), 1, "the stop message was drained");
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn expired_channel_deadline_rejects_input_before_the_stop_message() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(12));
        let connection = ConnectionId::from_raw(5);
        let (tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        owner.set_channel_deadline(Some(lease_deadline_from_now()));
        owner
            .enter_restored(
                connection,
                owned_restore(character),
                ChannelId::DEFAULT,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        let before = horizontal(&owner, connection);
        tx.lifecycle
            .try_send(LifecycleCmd::LoseAllAuthority)
            .unwrap();
        assert_eq!(life_rx.len(), 1);
        advance_past_expiry().await;
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(2, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert_eq!(horizontal(&owner, connection), before);
        assert_eq!(life_rx.len(), 1);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn file_mode_without_a_deadline_still_simulates_input() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(6);
        let character = PersistentCharacter::new_default(CharacterId::from_raw(13));
        owner.enter(connection, character, None, None).unwrap();
        advance_past_expiry().await;
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        let before = horizontal(&owner, connection);
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert!(horizontal(&owner, connection) > before);
    }

    fn tick_dt() -> f32 {
        purgatory_simulation::TICK_DURATION.as_secs_f32()
    }

    fn enter_leased(
        owner: &mut GameplayOwner,
        connection: ConnectionId,
        character_id: u64,
    ) -> crate::network::lease_clock::LocalLeaseDeadline {
        let character = PersistentCharacter::new_default(CharacterId::from_raw(character_id));
        let deadline = lease_deadline_from_now();
        owner
            .enter_restored(
                connection,
                owned_restore(character.clone()),
                ChannelId::DEFAULT,
                Some(test_lease(character.character_id, 1)),
                None,
                None,
                Some(deadline),
            )
            .unwrap();
        deadline
    }

    fn hold_right(owner: &mut GameplayOwner, connection: ConnectionId) -> f32 {
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        horizontal(owner, connection)
    }

    fn start_dash(owner: &mut GameplayOwner, connection: ConnectionId) -> f32 {
        let actor = owner.entity_of(connection).unwrap();
        assert!(owner.world_mut().grant_ability(actor, dash_id()));
        owner.apply_input(command_update(
            connection,
            cmd(1, MoveAxis::Right, false, false),
        ));
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: connection,
            request: AbilityActivateRequest {
                seq: 1,
                input_epoch: 0,
                input_sequence: 1,
                ability_id: dash_id(),
                selected: None,
            },
        });
        owner.simulate_tick(tick_dt());
        let dash = owner
            .world()
            .player_dash_of(actor)
            .expect("Dash must already be active");
        assert!(dash.remaining_ticks > 0);
        horizontal(owner, connection)
    }

    fn arm_strike_for_next_tick(owner: &mut GameplayOwner, connection: ConnectionId) -> EntityId {
        let actor = owner.entity_of(connection).unwrap();
        let pos = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let dummy = owner
            .world_mut()
            .spawn(
                RuntimeSpawnRequest::transient_at(address)
                    .with_transform(Transform::from_position([pos[0] + 1.0, pos[1]]))
                    .with_health(Health::full(10.0))
                    .visible(),
            )
            .expect("dummy");
        activate_strike(owner, connection, 1, None);
        for _ in 0..2 {
            owner.simulate_tick(tick_dt());
            assert_eq!(owner.world().health_of(dummy).unwrap().current, 10.0);
            assert_eq!(
                owner.world().active_action(actor).expect("windup").phase,
                ActionPhase::Windup
            );
        }
        dummy
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_held_movement_after_character_renewal_rejected() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(21);
        let deadline = enter_leased(&mut owner, connection, 21);
        let before = hold_right(&mut owner, connection);
        owner.lose_authority(connection);
        assert!(
            deadline.reply_still_authorizes(tokio::time::Instant::now()),
            "the local deadline must still be in the future"
        );
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(2, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "held movement moved after character authority was lost"
        );
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_held_movement_after_channel_renewal_rejected() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(22);
        let channel = lease_deadline_from_now();
        owner.set_channel_deadline(Some(channel));
        let character = enter_leased(&mut owner, connection, 22);
        let before = hold_right(&mut owner, connection);
        owner.lose_all_authority();
        assert!(channel.reply_still_authorizes(tokio::time::Instant::now()));
        assert!(character.reply_still_authorizes(tokio::time::Instant::now()));
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(2, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "held movement moved after channel authority was lost"
        );
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_dash_on_expired_character_deadline() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(23);
        let (tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        enter_leased(&mut owner, connection, 23);
        let before = start_dash(&mut owner, connection);
        tx.lifecycle
            .try_send(LifecycleCmd::LoseAuthority {
                connection_id: connection,
            })
            .unwrap();
        advance_past_expiry().await;
        assert_eq!(life_rx.len(), 1, "the stop message must still be queued");
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "Dash moved on the first tick after the character deadline"
        );
        assert_eq!(life_rx.len(), 1);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_dash_on_expired_channel_deadline() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(24);
        let (tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        owner.set_channel_deadline(Some(lease_deadline_from_now()));
        let character = PersistentCharacter::new_default(CharacterId::from_raw(24));
        owner
            .enter_restored(
                connection,
                owned_restore(character),
                ChannelId::DEFAULT,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let before = start_dash(&mut owner, connection);
        tx.lifecycle
            .try_send(LifecycleCmd::LoseAllAuthority)
            .unwrap();
        advance_past_expiry().await;
        assert_eq!(life_rx.len(), 1);
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "Dash moved on the first tick after the channel deadline"
        );
        assert_eq!(life_rx.len(), 1);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_dash_after_character_renewal_rejected() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(25);
        let deadline = enter_leased(&mut owner, connection, 25);
        let before = start_dash(&mut owner, connection);
        owner.lose_authority(connection);
        assert!(deadline.reply_still_authorizes(tokio::time::Instant::now()));
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "Dash moved after character authority was lost"
        );
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_dash_after_channel_renewal_rejected() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(26);
        let channel = lease_deadline_from_now();
        owner.set_channel_deadline(Some(channel));
        enter_leased(&mut owner, connection, 26);
        let before = start_dash(&mut owner, connection);
        owner.lose_all_authority();
        assert!(channel.reply_still_authorizes(tokio::time::Instant::now()));
        owner.simulate_tick(tick_dt());
        assert_eq!(
            horizontal(&owner, connection),
            before,
            "Dash moved after channel authority was lost"
        );
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_due_windup_on_expired_character_deadline() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(27);
        let (tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        enter_leased(&mut owner, connection, 27);
        let dummy = arm_strike_for_next_tick(&mut owner, connection);
        tx.lifecycle
            .try_send(LifecycleCmd::LoseAuthority {
                connection_id: connection,
            })
            .unwrap();
        advance_past_expiry().await;
        assert_eq!(life_rx.len(), 1);
        owner.simulate_tick(tick_dt());
        assert_eq!(
            owner.world().health_of(dummy).unwrap().current,
            10.0,
            "windup damage landed on the first tick after the character deadline"
        );
        assert_eq!(life_rx.len(), 1);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_due_windup_on_expired_channel_deadline() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(28);
        let (tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        owner.set_channel_deadline(Some(lease_deadline_from_now()));
        let character = PersistentCharacter::new_default(CharacterId::from_raw(28));
        owner
            .enter_restored(
                connection,
                owned_restore(character),
                ChannelId::DEFAULT,
                None,
                None,
                None,
                None,
            )
            .unwrap();
        let dummy = arm_strike_for_next_tick(&mut owner, connection);
        tx.lifecycle
            .try_send(LifecycleCmd::LoseAllAuthority)
            .unwrap();
        advance_past_expiry().await;
        assert_eq!(life_rx.len(), 1);
        owner.simulate_tick(tick_dt());
        assert_eq!(
            owner.world().health_of(dummy).unwrap().current,
            10.0,
            "windup damage landed on the first tick after the channel deadline"
        );
        assert_eq!(life_rx.len(), 1);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_file_mode_dash_still_moves() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(29);
        let character = PersistentCharacter::new_default(CharacterId::from_raw(29));
        owner.enter(connection, character, None, None).unwrap();
        let before = start_dash(&mut owner, connection);
        advance_past_expiry().await;
        owner.simulate_tick(tick_dt());
        assert!(
            horizontal(&owner, connection) > before,
            "file mode stopped Dash without a deadline"
        );
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn authority_stops_committed_strike_after_character_deadline() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(30);
        let (_tx, life_rx, _input_rx) = gameplay_channels(8, 8);
        enter_leased(&mut owner, connection, 30);
        let actor = owner.entity_of(connection).unwrap();
        let pos = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let dummy = owner
            .world_mut()
            .spawn(
                RuntimeSpawnRequest::transient_at(address)
                    .with_transform(Transform::from_position([pos[0] + 1.0, pos[1]]))
                    .with_health(Health::full(10.0))
                    .visible(),
            )
            .expect("dummy");
        activate_strike(&mut owner, connection, 1, None);
        tick_ability(&mut owner, 8);
        let health = owner.world().health_of(dummy).unwrap().current;
        assert!(
            (health - 5.0).abs() < 1e-4,
            "strike did not commit before the deadline: {health}"
        );
        advance_past_expiry().await;
        owner.simulate_tick(tick_dt());
        assert_eq!(owner.world().health_of(dummy).unwrap().current, health);
        assert!(life_rx.is_empty());
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn expired_character_deadline_does_not_spawn_before_entry() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(14));
        let connection = ConnectionId::from_raw(7);
        let (pipe, _wake) = ReplicationPipe::new();
        let deadline = lease_deadline_from_now();
        advance_past_expiry().await;
        let result = owner.enter_restored(
            connection,
            owned_restore(character),
            ChannelId::DEFAULT,
            Some(test_lease(CharacterId::from_raw(14), 1)),
            Some(pipe.clone()),
            None,
            Some(deadline),
        );
        assert!(
            matches!(result, Err(EnterError::AuthorityLost)),
            "expired entry was accepted: ok={} entity={:?}",
            result.is_ok(),
            owner.entity_of(connection)
        );
        assert!(owner.entity_of(connection).is_none());
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert_eq!(pipe.len(), 0, "expired entry replicated a player");
        assert_eq!(owner.player_entity_spawned, 0);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn expired_channel_deadline_does_not_spawn_before_entry() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(15));
        let connection = ConnectionId::from_raw(8);
        let (pipe, _wake) = ReplicationPipe::new();
        owner.set_channel_deadline(Some(lease_deadline_from_now()));
        advance_past_expiry().await;
        let result = owner.enter_restored(
            connection,
            owned_restore(character),
            ChannelId::DEFAULT,
            None,
            Some(pipe.clone()),
            None,
            None,
        );
        assert!(
            matches!(result, Err(EnterError::AuthorityLost)),
            "expired channel still entered: ok={} entity={:?}",
            result.is_ok(),
            owner.entity_of(connection)
        );
        assert!(owner.entity_of(connection).is_none());
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert_eq!(pipe.len(), 0);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn stalled_lease_renewal_stops_gameplay_before_another_world_takes_input() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::{Arc, Mutex};

        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(7));
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(connection, character.clone(), None, None)
            .unwrap();
        owner.set_authority(connection, test_lease(character.character_id, 1));
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );

        let (late_tx, late_rx) = tokio::sync::oneshot::channel::<()>();
        let late_rx = Arc::new(Mutex::new(Some(late_rx)));
        let started = Arc::new(AtomicBool::new(false));
        let started_flag = started.clone();
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let expiry = purgatory_persistence::CHARACTER_LEASE_EXPIRY;
        let renewal = purgatory_persistence::CHARACTER_LEASE_RENEWAL;
        let supervise = tokio::spawn(crate::network::lease_clock::supervise_renewal(
            move || {
                let started_flag = started_flag.clone();
                let late_rx = late_rx.clone();
                async move {
                    started_flag.store(true, Ordering::SeqCst);
                    let rx = late_rx.lock().expect("lock").take().expect("one renewal");
                    let _ = rx.await;
                    Ok(())
                }
            },
            crate::network::lease_clock::LocalLeaseDeadline::from_request(
                tokio::time::Instant::now(),
                expiry,
            ),
            renewal,
            stop_rx,
            |_| {},
        ));
        tokio::task::yield_now().await;
        tokio::time::advance(renewal + std::time::Duration::from_millis(50)).await;
        tokio::task::yield_now().await;
        assert!(
            started.load(Ordering::SeqCst),
            "renewal did not start before the deadline"
        );
        tokio::time::advance(expiry.saturating_sub(renewal) + std::time::Duration::from_millis(50))
            .await;
        tokio::task::yield_now().await;
        assert!(
            supervise.is_finished(),
            "local deadline did not stop a renewal still blocked on the worker"
        );
        let stop = supervise.await.unwrap();
        assert!(crate::network::lease_clock::authority_ends(stop));
        assert!(late_tx.is_closed());
        owner.lose_authority(connection);
        assert_eq!(
            owner.apply_input(command_update(
                connection,
                cmd(2, MoveAxis::Right, false, false),
            )),
            SeqDecision::Stale
        );

        let mut takeover = GameplayOwner::new();
        let takeover_connection = ConnectionId::from_raw(2);
        takeover
            .enter(takeover_connection, character, None, None)
            .unwrap();
        assert_eq!(
            takeover.apply_input(command_update(
                takeover_connection,
                cmd(1, MoveAxis::Right, false, false),
            )),
            SeqDecision::Accept
        );
        let channel_live = AtomicBool::new(true);
        if crate::network::lease_clock::authority_ends(stop) {
            channel_live.store(false, Ordering::Relaxed);
        }
        assert!(!channel_live.load(Ordering::Relaxed));
    }

    #[test]
    fn packet_burst_does_not_create_ticks() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        for seq in 1..=50 {
            owner.apply_input(command_update(
                a,
                cmd(seq, MoveAxis::Right, seq == 1, false),
            ));
        }
        assert_eq!(owner.ticks(), 0);
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        assert_eq!(owner.ticks(), 1);
        let body = owner
            .world()
            .player_body_of(owner.entity_of(a).unwrap())
            .unwrap();
        assert!(body.position[0] > owner.map_a_spawn()[0]);
    }

    #[test]
    fn a_input_does_not_move_b() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let ea = owner.entity_of(a).unwrap();
        let eb = owner.entity_of(b).unwrap();
        assert_ne!(ea, eb);
        let bx0 = owner.world().player_body_of(eb).unwrap().position[0];
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Right, false, false)));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        for _ in 0..12 {
            owner.simulate_tick(dt);
        }
        let ax = owner.world().player_body_of(ea).unwrap().position[0];
        let bx = owner.world().player_body_of(eb).unwrap().position[0];
        assert!(ax > owner.map_a_spawn()[0]);
        assert!((bx - bx0).abs() < 0.05, "B must stay put");
    }

    #[test]
    fn left_moves_negative_x() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        let entity = owner.entity_of(a).unwrap();
        let mut t = owner.world().transform_of(entity).unwrap();
        t.position[0] = owner.map_a_spawn()[0];
        owner.world.set_transform(entity, t);
        let x0 = owner.world().player_body_of(entity).unwrap().position[0];
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Left, false, false)));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        for _ in 0..12 {
            owner.simulate_tick(dt);
        }
        let x = owner.world().player_body_of(entity).unwrap().position[0];
        assert!(x < x0 - 0.2, "left should decrease x: {x0} -> {x}");
    }

    #[test]
    fn jump_from_solid_leaves_ground() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        let grounded = owner
            .world()
            .player_body_of(owner.entity_of(a).unwrap())
            .unwrap();
        assert!(grounded.grounded);
        let y0 = grounded.position[1];
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Neutral, true, false)));
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        let body = owner
            .world()
            .player_body_of(owner.entity_of(a).unwrap())
            .unwrap();
        assert!(
            !body.grounded && (body.velocity[1] > 0.0 || body.position[1] > y0 + 0.05),
            "jump from solid: grounded={} vy={} y0={y0} y={}",
            body.grounded,
            body.velocity[1],
            body.position[1]
        );
    }

    #[test]
    fn down_jump_on_oneway_uses_drop_through() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        assert!(owner.stand_on_first_oneway(a));
        let before = owner
            .world()
            .player_body_of(owner.entity_of(a).unwrap())
            .unwrap();
        assert!(before.grounded);
        let platform = before.grounded_on;
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Neutral, true, true)));
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        let body = owner
            .world()
            .player_body_of(owner.entity_of(a).unwrap())
            .unwrap();
        assert!(!body.grounded);
        assert_eq!(body.ignored_platform, platform);
        assert!(body.velocity[1] < 0.0);
    }

    #[test]
    fn replication_queue_does_not_block_ticks() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let pipe_a = bind_pipe(&mut owner, a);
        let pipe_b = bind_pipe(&mut owner, b);
        let start_x = owner.map_a_spawn()[0];
        assert!(owner.set_player_x(a, start_x));
        assert!(owner.set_player_x(b, start_x));
        owner.apply_input(InputUpdate::DevSpawnMonster {
            connection_id: a,
            monster_content_id: MONSTER_MOSS_CRAB,
        });
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        for _ in 0..40 {
            owner.simulate_tick(dt);
        }
        assert_eq!(owner.ticks(), 40);
        assert_eq!(owner.snapshot_sequence, 40);
        assert!(pipe_a.len() <= super::super::replication::WRITER_QUEUE_CAP);
        assert!(pipe_b.len() <= super::super::replication::WRITER_QUEUE_CAP);
        let mut view_a = ReplicaView::new();
        drain(&pipe_a, &mut view_a);
        let mut view_b = ReplicaView::new();
        drain(&pipe_b, &mut view_b);
        assert_eq!(
            view_a
                .entities
                .values()
                .filter(|e| e.kind == purgatory_protocol::ReplicatedKind::Player)
                .count(),
            2
        );
        assert_eq!(
            view_b
                .entities
                .values()
                .filter(|e| e.kind == purgatory_protocol::ReplicatedKind::Player)
                .count(),
            2
        );
        assert_ne!(view_a.local_player_entity, view_b.local_player_entity);
        assert_eq!(
            view_a.local_player_entity,
            super::super::snapshot::to_wire_id(owner.entity_of(a).unwrap())
        );
        for _ in 0..8 {
            owner.simulate_tick(dt);
        }
        assert_eq!(owner.ticks(), 48);
        drain(&pipe_b, &mut view_b);
        assert!(view_b.sequence >= 1);
    }

    #[test]
    fn two_clients_movement_appears_in_shared_snapshot() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let pipe = bind_pipe(&mut owner, a);
        let start_x = owner.map_a_spawn()[0];
        assert!(owner.set_player_x(a, start_x));
        assert!(owner.set_player_x(b, start_x));
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Right, false, false)));
        owner.apply_input(command_update(b, cmd(1, MoveAxis::Left, false, false)));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        let mut view = ReplicaView::new();
        for _ in 0..12 {
            owner.simulate_tick(dt);
            drain(&pipe, &mut view);
        }
        assert_eq!(
            view.entities
                .values()
                .filter(|e| e.kind == purgatory_protocol::ReplicatedKind::Player)
                .count(),
            2
        );
        let ea = super::super::snapshot::to_wire_id(owner.entity_of(a).unwrap());
        let eb = super::super::snapshot::to_wire_id(owner.entity_of(b).unwrap());
        let ax = view.entities.get(&ea).unwrap().position[0];
        let bx = view.entities.get(&eb).unwrap().position[0];
        assert!(ax > start_x + 0.2, "A right from {start_x}, got {ax}");
        assert!(bx < start_x - 0.2, "B left from {start_x}, got {bx}");
    }

    #[test]
    fn snapshot_relevance_excludes_incompatible_world_address() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let pipe = bind_pipe(&mut owner, a);
        let other = purgatory_simulation::WorldAddress::new(
            purgatory_simulation::MapId::from_raw(1),
            purgatory_simulation::ChannelId::DEFAULT,
            purgatory_simulation::InstanceId::from_raw(2),
        );
        assert!(owner.set_entity_address(b, other));
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        let mut view = ReplicaView::new();
        drain(&pipe, &mut view);
        let ea = super::super::snapshot::to_wire_id(owner.entity_of(a).unwrap());
        let eb = super::super::snapshot::to_wire_id(owner.entity_of(b).unwrap());
        assert!(view.entities.contains_key(&ea));
        assert!(!view.entities.contains_key(&eb));
        assert!(owner.contains_entity(owner.entity_of(b).unwrap()));
    }

    #[test]
    fn channel_transition_isolates_then_rejoins_without_despawn() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let pipe_a = bind_pipe(&mut owner, a);
        let pipe_b = bind_pipe(&mut owner, b);
        assert!(owner.set_player_x(a, -8.0));
        assert!(owner.set_player_x(b, -8.0));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let mut view_a = ReplicaView::new();
        let mut view_b = ReplicaView::new();
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert_eq!(view_a.player_count(), 2);
        assert_eq!(view_b.player_count(), 2);
        assert_eq!(view_a.local_channel, 0);
        assert_eq!(view_b.local_channel, 0);

        let entity_a = owner.entity_of(a).unwrap();
        let entity_b = owner.entity_of(b).unwrap();
        let pose_b = owner.world().transform_of(entity_b).unwrap().position;
        let epoch_a0 = owner.bindings.get(&a).unwrap().interest.epoch;
        let epoch_b0 = owner.bindings.get(&b).unwrap().interest.epoch;
        let known_b0 = owner.bindings.get(&b).unwrap().interest.known_count();
        assert!(known_b0 >= 1);

        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: b,
            channel: 1,
        });
        assert_eq!(owner.entity_of(b), Some(entity_b));
        assert_eq!(
            owner.world().lifecycle_of(entity_b),
            Some(purgatory_simulation::EntityLifecycle::Active)
        );
        assert_eq!(
            owner.world().address_of(entity_b).unwrap().channel,
            purgatory_simulation::ChannelId::from_raw(1)
        );
        assert_eq!(
            owner.world().address_of(entity_a).unwrap().channel,
            purgatory_simulation::ChannelId::DEFAULT
        );
        assert_eq!(
            owner.world().transform_of(entity_b).unwrap().position,
            pose_b
        );
        let epoch_b1 = owner.bindings.get(&b).unwrap().interest.epoch;
        assert!(epoch_b1 > epoch_b0);
        assert_eq!(owner.bindings.get(&a).unwrap().interest.epoch, epoch_a0);
        assert!(
            !owner.bindings.get(&b).unwrap().interest.is_known(entity_a),
            "old-channel remote must not remain Known after B's epoch reset"
        );

        owner.simulate_tick(dt);
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        let wa = super::super::snapshot::to_wire_id(entity_a);
        let wb = super::super::snapshot::to_wire_id(entity_b);
        assert!(view_a.entities.contains_key(&wa));
        assert!(!view_a.entities.contains_key(&wb));
        assert!(view_b.entities.contains_key(&wb));
        assert!(!view_b.entities.contains_key(&wa));
        assert_eq!(view_a.player_count(), 1);
        assert_eq!(view_b.player_count(), 1);
        assert_eq!(view_a.local_channel, 0);
        assert_eq!(view_b.local_channel, 1);
        assert!(!view_a.saw_update_before_enter);
        assert!(!view_b.saw_update_before_enter);
        assert_eq!(view_a.epoch, epoch_a0);
        assert_eq!(view_b.epoch, epoch_b1);

        let membership_ticks =
            purgatory_simulation::membership_transition_input_lock_ticks().saturating_add(1);
        for _ in 0..membership_ticks {
            owner.simulate_tick(dt);
            drain(&pipe_a, &mut view_a);
            drain(&pipe_b, &mut view_b);
        }

        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: a,
            channel: 1,
        });
        assert_eq!(owner.entity_of(a), Some(entity_a));
        assert_eq!(
            owner.world().lifecycle_of(entity_a),
            Some(purgatory_simulation::EntityLifecycle::Active)
        );
        owner.simulate_tick(dt);
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert_eq!(view_a.player_count(), 2);
        assert_eq!(view_b.player_count(), 2);
        assert!(view_a.entities.contains_key(&wb));
        assert!(view_b.entities.contains_key(&wa));
        assert_eq!(view_a.local_channel, 1);
        assert_eq!(view_b.local_channel, 1);
        assert!(!view_a.saw_update_before_enter);
        assert!(!view_b.saw_update_before_enter);
        assert!(owner.bindings.get(&a).unwrap().interest.epoch > epoch_a0);

        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: b,
            channel: 0,
        });
        owner.simulate_tick(dt);
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert!(!view_a.entities.contains_key(&wb));
        assert!(!view_b.entities.contains_key(&wa));
        assert_eq!(view_a.local_channel, 1);
        assert_eq!(view_b.local_channel, 0);
        assert_eq!(
            owner.world().lifecycle_of(entity_b),
            Some(purgatory_simulation::EntityLifecycle::Active)
        );
    }

    #[test]
    fn dev_reset_player_moves_bound_actor_to_spawn() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let displaced_x = owner.map_a_spawn()[0] + 2.0;
        assert!(owner.set_player_x(id, displaced_x));
        let actor = owner.entity_of(id).unwrap();
        let before = owner.world().transform_of(actor).unwrap().position;
        assert!((before[0] - displaced_x).abs() < 0.05);
        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });
        assert_eq!(owner.entity_of(id), Some(actor));
        let after = owner.world().transform_of(actor).unwrap().position;
        assert!(
            (after[0] - owner.map_a_spawn()[0]).abs() < 0.05,
            "authoritative spawn x, got {}",
            after[0]
        );
        let (_, player) = owner.world().get_player(actor).unwrap();
        assert_eq!(player.velocity, [0.0, 0.0]);
    }

    #[test]
    fn authoritative_speed_override_drives_movement_and_reset_restores_default() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();

        owner.apply_input(InputUpdate::DevSetSpeed {
            connection_id: id,
            speed: Some(0),
        });
        assert_eq!(
            owner
                .world()
                .get_player(actor)
                .unwrap()
                .1
                .movement_speed_override,
            Some(0.5)
        );
        owner.apply_input(InputUpdate::DevSetSpeed {
            connection_id: id,
            speed: Some(2_400),
        });
        assert_eq!(
            owner
                .world()
                .get_player(actor)
                .unwrap()
                .1
                .movement_speed_override,
            Some(24.0)
        );
        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        for _ in 0..8 {
            owner.simulate_tick(dt);
        }
        assert!(
            owner.world().get_player(actor).unwrap().1.velocity[0]
                > purgatory_simulation::FootnoteConfig::DEFAULT.max_ground_speed
        );

        owner.apply_input(InputUpdate::DevSetSpeed {
            connection_id: id,
            speed: None,
        });
        assert_eq!(
            owner
                .world()
                .get_player(actor)
                .unwrap()
                .1
                .movement_speed_override,
            None
        );
        owner.apply_input(InputUpdate::HeldCancel { connection_id: id });
        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });
        owner.apply_input(command_update(id, cmd(2, MoveAxis::Right, false, false)));
        for _ in 0..8 {
            owner.simulate_tick(dt);
        }
        assert!(
            (owner.world().get_player(actor).unwrap().1.velocity[0]
                - purgatory_simulation::FootnoteConfig::DEFAULT.max_ground_speed)
                .abs()
                < 0.05
        );
    }

    #[test]
    fn authoritative_jump_override_drives_jump_and_reset_restores_default() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();

        owner.apply_input(InputUpdate::DevSetJump {
            connection_id: id,
            jump: Some(0),
        });
        assert_eq!(
            owner
                .world()
                .get_player(actor)
                .unwrap()
                .1
                .jump_speed_override,
            Some(1.0)
        );
        owner.apply_input(InputUpdate::DevSetJump {
            connection_id: id,
            jump: Some(2_000),
        });
        assert_eq!(
            owner
                .world()
                .get_player(actor)
                .unwrap()
                .1
                .jump_speed_override,
            Some(20.0)
        );

        owner.apply_input(InputUpdate::DevSetJump {
            connection_id: id,
            jump: None,
        });
        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });
        assert_eq!(
            owner
                .world()
                .get_player(actor)
                .unwrap()
                .1
                .jump_speed_override,
            None
        );
    }

    #[test]
    fn channel_transition_rejects_out_of_range_and_is_idempotent() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let addr = owner.world().address_of(actor).unwrap();
        let epoch = owner.bindings.get(&id).unwrap().interest.epoch;
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: id,
            channel: 99,
        });
        assert_eq!(owner.world().address_of(actor), Some(addr));
        assert_eq!(owner.bindings.get(&id).unwrap().interest.epoch, epoch);
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: id,
            channel: 0,
        });
        assert_eq!(owner.world().address_of(actor), Some(addr));
        assert_eq!(owner.bindings.get(&id).unwrap().interest.epoch, epoch);
    }

    #[test]
    fn production_change_channel_isolates_then_rejoins_at_safe_point() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let pipe_a = bind_pipe(&mut owner, a);
        let pipe_b = bind_pipe(&mut owner, b);
        assert!(owner.set_player_x(a, -8.0));
        assert!(owner.set_player_x(b, -8.0));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let mut view_a = ReplicaView::new();
        let mut view_b = ReplicaView::new();
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert_eq!(view_a.player_count(), 2);
        assert_eq!(view_b.player_count(), 2);

        let entity_a = owner.entity_of(a).unwrap();
        let entity_b = owner.entity_of(b).unwrap();
        let pose_before = owner.world().transform_of(entity_b).unwrap().position;
        let health_b = owner.world().health_of(entity_b).unwrap().current;
        let safe = authored_default(&owner, MAP1_AUTHORED);
        owner.apply_input(InputUpdate::ChangeChannel {
            connection_id: b,
            channel: 1,
        });
        assert_eq!(
            owner.world().address_of(entity_b).unwrap().channel,
            ChannelId::from_raw(1)
        );
        let pose_after = owner.world().transform_of(entity_b).unwrap().position;
        assert!(
            (pose_after[0] - safe[0]).abs() < 0.05 && (pose_after[1] - safe[1]).abs() < 0.05,
            "production channel change must restore Safe Point, got {pose_after:?} expected {safe:?}"
        );
        assert!(
            (pose_before[0] - pose_after[0]).abs() > 0.05,
            "must not keep the displaced source pose across production channel change"
        );
        assert_eq!(owner.world().health_of(entity_b).unwrap().current, health_b);

        owner.simulate_tick(dt);
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert_eq!(view_a.player_count(), 1);
        assert_eq!(view_b.player_count(), 1);
        assert_eq!(view_a.local_channel, 0);
        assert_eq!(view_b.local_channel, 1);

        let membership_ticks =
            purgatory_simulation::membership_transition_input_lock_ticks().saturating_add(1);
        for _ in 0..membership_ticks {
            owner.simulate_tick(dt);
            drain(&pipe_a, &mut view_a);
            drain(&pipe_b, &mut view_b);
        }
        owner.apply_input(InputUpdate::ChangeChannel {
            connection_id: a,
            channel: 1,
        });
        owner.simulate_tick(dt);
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert_eq!(view_a.player_count(), 2);
        assert_eq!(view_b.player_count(), 2);
        assert_eq!(view_a.local_channel, 1);
        assert_eq!(view_b.local_channel, 1);
        assert_eq!(owner.entity_of(a), Some(entity_a));
        assert_eq!(owner.entity_of(b), Some(entity_b));
    }

    #[test]
    fn production_change_channel_rejects_invalid_busy_and_preserves_membership() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let addr = owner.world().address_of(actor).unwrap();
        let epoch = owner.bindings.get(&id).unwrap().interest.epoch;

        owner.apply_input(InputUpdate::ChangeChannel {
            connection_id: id,
            channel: 99,
        });
        assert_eq!(owner.world().address_of(actor), Some(addr));
        assert_eq!(owner.bindings.get(&id).unwrap().interest.epoch, epoch);
        match rx.try_recv().expect("invalid reject") {
            ServerControl::ChangeChannelRejected(
                purgatory_protocol::ChangeChannelRejection::UnknownChannel,
            ) => {}
            other => panic!("expected InvalidSelection, got {other:?}"),
        }

        owner.apply_input(InputUpdate::ChangeChannel {
            connection_id: id,
            channel: 1,
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().channel,
            ChannelId::from_raw(1)
        );
        assert!(owner.bindings.get(&id).unwrap().input.input_gated());
        owner.apply_input(InputUpdate::ChangeChannel {
            connection_id: id,
            channel: 0,
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().channel,
            ChannelId::from_raw(1),
            "busy reject must preserve current membership"
        );
        match rx.try_recv().expect("busy reject") {
            ServerControl::ChangeChannelRejected(
                purgatory_protocol::ChangeChannelRejection::Busy,
            ) => {}
            other => panic!("expected Busy, got {other:?}"),
        }
    }

    #[test]
    fn enter_restored_honors_requested_runtime_channel() {
        let mut owner = GameplayOwner::new();
        let character = PersistentCharacter::new_default(CharacterId::from_raw(42));
        let restore_map = character.restore.map_authored.clone();
        let connection = ConnectionId::from_raw(9);
        let (pipe, _wake) = ReplicationPipe::new();
        owner
            .enter_restored(
                connection,
                owned_restore(character),
                ChannelId::from_raw(2),
                None,
                Some(pipe),
                None,
                None,
            )
            .expect("enter restored");
        let actor = owner.entity_of(connection).expect("spawned");
        let address = owner.world().address_of(actor).expect("address");
        assert_eq!(address.channel, ChannelId::from_raw(2));
        assert_eq!(
            owner
                .registry
                .map_by_map_id(address.map)
                .map(|map| map.authored_id.as_str()),
            Some(restore_map.as_str()),
            "runtime channel must not rewrite durable restore map"
        );
    }

    #[test]
    fn channel_transition_closes_world_interaction_session() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let pose = owner.world().transform_of(actor).unwrap().position;
        let target = nearby_test_interactable(&owner, actor);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(target),
        });
        let opened = match rx.try_recv().expect("opened") {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected Opened, got {other:?}"),
        };
        if owner.dialogues.active(actor).is_some() {
            assert!(matches!(
                rx.try_recv().expect("dialogue line"),
                ServerControl::DialogueLine(_)
            ));
            assert!(owner.bindings.get(&id).unwrap().input.ui_locked());
        }
        assert!(owner.world().interaction_session_of(actor).is_some());
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: id,
            channel: 1,
        });
        assert_eq!(owner.entity_of(id), Some(actor));
        assert_eq!(
            owner.world().lifecycle_of(actor),
            Some(purgatory_simulation::EntityLifecycle::Active)
        );
        assert_eq!(owner.world().transform_of(actor).unwrap().position, pose);
        assert!(
            owner.world().interaction_session_of(actor).is_none(),
            "world-bound session must close on Channel change"
        );
        assert!(owner.dialogues.active(actor).is_none());
        assert!(!owner.bindings.get(&id).unwrap().input.ui_locked());
        match rx.try_recv().expect("closed") {
            ServerControl::Interact(ServerInteract::Closed { session_id, reason }) => {
                assert_eq!(session_id, opened);
                assert_eq!(reason, InteractCloseReason::AddressChanged);
            }
            other => panic!("expected Closed AddressChanged, got {other:?}"),
        }
    }

    #[test]
    fn portal_preserves_current_channel_id() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let pipe = bind_pipe(&mut owner, id);
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let mut view = ReplicaView::new();
        drain(&pipe, &mut view);
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: id,
            channel: 1,
        });
        expire_input_gate(&mut owner);
        let actor = owner.entity_of(id).unwrap();
        assert_eq!(
            owner.world().address_of(actor).unwrap().channel,
            purgatory_simulation::ChannelId::from_raw(1)
        );
        let map_before = owner.world().address_of(actor).unwrap().map;
        let dest_addr = owner.world().address_of(actor).unwrap();
        let portal = find_portal_at(&owner, MAP1_AUTHORED, "portal.001", dest_addr);
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest = owner.world().address_of(actor).unwrap();
        assert_eq!(dest.channel, purgatory_simulation::ChannelId::from_raw(1));
        assert_eq!(dest.instance, purgatory_simulation::InstanceId::DEFAULT);
        assert_ne!(dest.map, map_before);
        assert_eq!(
            owner.world().lifecycle_of(actor),
            Some(purgatory_simulation::EntityLifecycle::Active)
        );
    }

    #[test]
    fn late_jump_after_walk_off_is_authoritative_correction() {
        // Jump was valid when the client predicted it (grounded) but invalid
        // when the delayed command is late-collapsed after Continuation left
        // the player airborne. This is compaction, not reconcile failure.
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        let entity = owner.entity_of(a).unwrap();
        assert!(owner.world().player_body_of(entity).unwrap().grounded);
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Neutral, true, false)));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        assert!(!owner.world().player_body_of(entity).unwrap().grounded);
        owner.simulate_tick(dt);
        assert!(
            !owner.world().player_body_of(entity).unwrap().grounded,
            "one Continuation tick must keep the jumper airborne"
        );
        let debt = owner
            .bindings
            .get(&a)
            .unwrap()
            .input
            .unmatched_continuation_ticks;
        assert!(debt >= 1);
        let vy_air = owner.world().player_body_of(entity).unwrap().velocity[1];
        owner.apply_input(command_update(a, cmd(2, MoveAxis::Neutral, true, false)));
        owner.simulate_tick(dt);
        let body = owner.world().player_body_of(entity).unwrap();
        assert!(
            !body.grounded,
            "late-collapsed jump must not re-ground from air"
        );
        assert!(
            body.velocity[1] <= vy_air + 0.01,
            "airborne jump is ignored: before vy={vy_air} after vy={}",
            body.velocity[1]
        );
        assert_eq!(owner.last_seq(a), Some(2));
    }

    #[test]
    fn repeated_held_cancel_is_idempotent_on_owner() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        for seq in 1..=4 {
            owner.apply_input(command_update(a, cmd(seq, MoveAxis::Right, false, true)));
        }
        assert_eq!(
            owner.apply_input(InputUpdate::HeldCancel { connection_id: a }),
            SeqDecision::Accept
        );
        assert_eq!(owner.last_seq(a), Some(4));
        assert_eq!(
            owner.apply_input(InputUpdate::HeldCancel { connection_id: a }),
            SeqDecision::Accept
        );
        assert_eq!(owner.last_seq(a), Some(4));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let body = owner
            .world()
            .player_body_of(owner.entity_of(a).unwrap())
            .unwrap();
        assert!((body.velocity[0]).abs() < 0.05);
    }

    #[test]
    fn two_recipients_snapshots_differ_in_ack_header() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        owner.attach(a);
        owner.attach(b);
        let pipe_a = bind_pipe(&mut owner, a);
        let pipe_b = bind_pipe(&mut owner, b);
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Right, false, false)));
        owner.apply_input(command_update(b, cmd(1, MoveAxis::Left, false, false)));
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let mut view_a = ReplicaView::new();
        let mut view_b = ReplicaView::new();
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        assert_eq!(view_a.last_acknowledged_input_sequence, 1);
        assert_eq!(view_b.last_acknowledged_input_sequence, 1);
        assert_ne!(view_a.local_player_entity, view_b.local_player_entity);
        assert_eq!(view_a.input_epoch, 0);
        assert_eq!(view_b.input_epoch, 0);
        assert!(view_a.local_grounded);
        assert!(view_b.local_grounded);
    }

    #[test]
    fn impairment_stall_then_burst_late_collapses_and_clears_debt() {
        use purgatory_common::impairment::{INPUT_DRAIN_PER_TURN, ImpairmentLane, OverflowPolicy};
        const TICK_NS: u64 = 33_333_333;
        const STALL_NS: u64 = 500_000_000;
        let ticks = (STALL_NS / TICK_NS) as u32;
        let mut lane: ImpairmentLane<InputCommand> =
            ImpairmentLane::new(256, OverflowPolicy::Fail, 1);
        let mut session = SessionInput::new();
        let mut now = 0_u64;
        lane.begin_stall(now, STALL_NS);
        for seq in 1..=ticks {
            lane.enqueue(cmd(seq, MoveAxis::Right, false, false), now)
                .unwrap();
            let _ = session.take_for_tick();
            now += TICK_NS;
        }
        assert_eq!(session.unmatched_continuation_ticks, ticks as u16);
        assert_eq!(session.queued_len(), 0);
        assert!(lane.poll_due(STALL_NS.saturating_sub(1), 256).is_empty());
        now = STALL_NS;
        let mut released = Vec::new();
        loop {
            let batch = lane.poll_due(now, INPUT_DRAIN_PER_TURN);
            if batch.is_empty() {
                break;
            }
            released.extend(batch);
        }
        assert_eq!(released.len(), ticks as usize);
        for command in released {
            assert_eq!(session.apply(command), SeqDecision::Accept);
        }
        let collapsed = session.take_for_tick();
        assert_eq!(collapsed.move_axis, 1);
        assert_eq!(session.last_acknowledged(), ticks);
        assert_eq!(session.unmatched_continuation_ticks, 0);
        assert_eq!(session.queued_len(), 0);
        assert_eq!(session.late_collapse_count, 1);
        assert_eq!(session.late_collapse_max_batch, ticks as u16);
    }

    fn wire_id(id: EntityId) -> WireEntityId {
        WireEntityId {
            index: id.index(),
            generation: id.generation(),
        }
    }

    fn nearby_test_interactable(owner: &GameplayOwner, actor: EntityId) -> EntityId {
        let actor_x = owner.world().transform_of(actor).unwrap().position[0];
        owner
            .world()
            .iter()
            .find(|&eid| {
                owner
                    .world()
                    .interactable_of(eid)
                    .is_some_and(|cap| cap.kind != purgatory_simulation::InteractableKind::Portal)
                    && owner.world().address_of(eid) == owner.world().address_of(actor)
                    && {
                        let x = owner.world().transform_of(eid).unwrap().position[0];
                        (x - actor_x).abs() < purgatory_simulation::INTERACT_RANGE
                    }
            })
            .expect("nearby MAP1 test interactable")
    }

    fn far_test_interactable(owner: &GameplayOwner, actor: EntityId) -> EntityId {
        let actor_x = owner.world().transform_of(actor).unwrap().position[0];
        owner
            .world()
            .iter()
            .find(|&eid| {
                owner
                    .world()
                    .interactable_of(eid)
                    .is_some_and(|cap| cap.kind != purgatory_simulation::InteractableKind::Portal)
                    && owner.world().address_of(eid) == owner.world().address_of(actor)
                    && {
                        let x = owner.world().transform_of(eid).unwrap().position[0];
                        (x - actor_x).abs() > purgatory_simulation::INTERACT_RANGE
                    }
            })
            .expect("far MAP1 test interactable")
    }

    #[test]
    fn interact_open_nearby_fixture_opens() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let target = nearby_test_interactable(&owner, actor);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(target),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Opened { target: opened, .. }) => {
                assert_eq!(opened, wire_id(target));
            }
            other => panic!("expected Opened, got {other:?}"),
        }
    }

    #[test]
    fn interact_open_far_fixture_rejects_out_of_range() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let target = far_test_interactable(&owner, actor);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(target),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Rejected {
                reason,
                target: rejected,
            }) => {
                assert_eq!(reason, InteractRejectReason::OutOfRange);
                assert_eq!(rejected, wire_id(target));
            }
            other => panic!("expected Rejected OutOfRange, got {other:?}"),
        }
    }

    #[test]
    fn interact_open_other_player_rejects_not_interactable() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        let b = ConnectionId::from_raw(2);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(a);
        owner.attach(b);
        owner.bindings.get_mut(&a).unwrap().interact = Some(tx);
        let other = owner.entity_of(b).unwrap();
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: a,
            target: wire_id(other),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::NotInteractable);
            }
            other => panic!("expected Rejected NotInteractable, got {other:?}"),
        }
    }

    fn find_content(owner: &GameplayOwner, authored: &str) -> EntityId {
        let cid = owner
            .registry
            .entity(authored)
            .unwrap_or_else(|| panic!("missing definition {authored}"))
            .content_id;
        owner
            .world()
            .iter()
            .find(|&eid| owner.world().content_id_of(eid) == Some(cid))
            .unwrap_or_else(|| panic!("missing {authored}"))
    }

    fn find_portal(owner: &GameplayOwner, map_authored: &str, portal_id: &str) -> EntityId {
        let content = owner
            .registry
            .portal_content_id(map_authored, portal_id)
            .unwrap_or_else(|| panic!("missing portal {map_authored}/{portal_id}"));
        owner
            .world()
            .iter()
            .find(|&eid| owner.world().content_id_of(eid) == Some(content))
            .unwrap_or_else(|| panic!("portal not instantiated {map_authored}/{portal_id}"))
    }

    fn find_portal_at(
        owner: &GameplayOwner,
        map_authored: &str,
        portal_id: &str,
        address: purgatory_simulation::WorldAddress,
    ) -> EntityId {
        let content = owner
            .registry
            .portal_content_id(map_authored, portal_id)
            .unwrap_or_else(|| panic!("missing portal {map_authored}/{portal_id}"));
        owner
            .world()
            .iter()
            .find(|&eid| {
                owner.world().content_id_of(eid) == Some(content)
                    && owner.world().address_of(eid) == Some(address)
            })
            .unwrap_or_else(|| panic!("portal not instantiated at {address}"))
    }

    fn move_player_to_map1_portal(owner: &mut GameplayOwner, id: ConnectionId) {
        let portal = find_portal(owner, MAP1_AUTHORED, "portal.001");
        let x = owner
            .world()
            .transform_of(portal)
            .expect("MAP1 portal transform")
            .position[0];
        assert!(owner.set_player_x(id, x));
    }

    fn move_player_to_content(owner: &mut GameplayOwner, id: ConnectionId, authored: &str) {
        let target = find_content(owner, authored);
        let x = owner
            .world()
            .transform_of(target)
            .unwrap_or_else(|| panic!("{authored} transform"))
            .position[0];
        assert!(owner.set_player_x(id, x));
    }

    #[test]
    fn portal_e_does_not_activate() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(portal),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::NotInteractable);
            }
            other => panic!("expected Rejected NotInteractable, got {other:?}"),
        }
        let actor = owner.entity_of(id).unwrap();
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(1)
        );
    }

    #[test]
    fn portal_outside_zone_rejected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        assert!(owner.set_player_x(id, 4.0));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::OutOfRange);
            }
            other => panic!("expected Rejected OutOfRange, got {other:?}"),
        }
    }

    #[test]
    fn entity_e5_map1_runtime_proof() {
        use purgatory_common::{
            MONSTER_DEV_MIXED_DROPS, MONSTER_MOSS_CRAB, MONSTER_SHROOM,
            content_catalog::NPC_WELCOME_GATE_WATCHMAN,
        };
        use std::collections::BTreeSet;

        fn authored_identities(
            owner: &GameplayOwner,
            address: purgatory_simulation::WorldAddress,
        ) -> BTreeSet<(u8, u64, bool)> {
            owner
                .world()
                .iter()
                .filter(|&id| owner.world().address_of(id) == Some(address))
                .filter(|&id| owner.world().player_body_of(id).is_none())
                .filter_map(|id| {
                    let content = owner.world().content_id_of(id)?;
                    let interactable = owner.world().interactable_of(id);
                    let kind = if interactable.is_some_and(|cap| {
                        cap.kind == purgatory_simulation::InteractableKind::Portal
                    }) {
                        1u8
                    } else if interactable
                        .is_some_and(|cap| cap.kind == purgatory_simulation::InteractableKind::Npc)
                        || owner.world().npc_of(id).is_some()
                    {
                        2
                    } else {
                        return None;
                    };
                    let humanoid = owner.world().equipment_of(id).is_some();
                    Some((kind, content.token(), humanoid))
                })
                .collect()
        }

        let mut owner = GameplayOwner::new();
        let client_a = ConnectionId::from_raw(1);
        let client_b = ConnectionId::from_raw(2);
        assert_eq!(
            owner.enter(
                client_a,
                PersistentCharacter::new_default(CharacterId::from_raw(11)),
                None,
                None,
            ),
            Ok(())
        );
        assert_eq!(
            owner.enter(
                client_b,
                PersistentCharacter::new_default(CharacterId::from_raw(12)),
                None,
                None,
            ),
            Ok(())
        );

        let actor_a = owner.entity_of(client_a).expect("client A");
        let actor_b = owner.entity_of(client_b).expect("client B");
        let map1 = owner.world().address_of(actor_a).expect("MAP1 address");
        assert_eq!(owner.world().address_of(actor_b), Some(map1));
        let map1_id = owner.registry.map_id(MAP1).expect("MAP1 MapId");
        assert_eq!(map1.map, map1_id);

        let identities = authored_identities(&owner, map1);
        let portal_content = {
            let portals: Vec<_> = owner
                .world()
                .iter()
                .filter(|&id| {
                    owner.world().address_of(id) == Some(map1)
                        && owner.world().interactable_of(id).is_some_and(|cap| {
                            cap.kind == purgatory_simulation::InteractableKind::Portal
                        })
                })
                .collect();
            assert_eq!(portals.len(), 1, "MAP1 has one authored portal");
            owner
                .world()
                .content_id_of(portals[0])
                .expect("portal content")
        };
        let transition = owner
            .registry
            .portal_transition_by_id(portal_content)
            .expect("MAP1 portal link");
        assert_eq!(transition.map_authored, MAP2_AUTHORED);
        assert_eq!(transition.portal_authored, "portal.001");

        let npc = owner
            .world()
            .entity_with_content_at(map1, NPC_WELCOME_GATE_WATCHMAN)
            .expect("MAP1 NPC");
        assert!(
            owner.world().equipment_of(npc).is_some(),
            "MAP1 NPC keeps the humanoid presentation facet"
        );
        let shroom = owner
            .world()
            .entity_with_content_at(map1, MONSTER_SHROOM)
            .expect("authored Shroom");
        let mixed_drops: Vec<_> = owner
            .world()
            .iter()
            .filter(|&id| {
                owner.world().address_of(id) == Some(map1)
                    && owner.world().content_id_of(id) == Some(MONSTER_DEV_MIXED_DROPS)
            })
            .collect();
        assert_eq!(
            mixed_drops.len(),
            2,
            "MAP1 keeps both authored mixed-drops placements"
        );
        assert!(owner.world().equipment_of(shroom).is_none());
        for &mob in &mixed_drops {
            assert!(owner.world().equipment_of(mob).is_none());
        }
        // Moss Crab is not on the approved map1 roster; prove distinct monster
        // definitions through a controlled fixture instead of production content.
        let spawn = owner
            .world()
            .transform_of(actor_a)
            .expect("actor spawn")
            .position;
        let crab_request = monster_spawn_request(
            &owner.registry,
            MONSTER_MOSS_CRAB,
            map1,
            [spawn[0] + 4.0, spawn[1]],
            42,
            SimulationTick::from_count(owner.ticks()),
        )
        .expect("moss crab fixture request");
        let crab = owner
            .world_mut()
            .spawn(crab_request)
            .expect("moss crab fixture");
        let shroom_bounds = owner
            .world()
            .npc_of(shroom)
            .expect("shroom runtime")
            .runtime_config
            .half_extents;
        let crab_bounds = owner
            .world()
            .npc_of(crab)
            .expect("crab runtime")
            .runtime_config
            .half_extents;
        assert_ne!(
            shroom_bounds, crab_bounds,
            "two monster definitions stay distinct"
        );
        assert!(owner.world_mut().despawn(crab));
        assert!(identities.contains(&(1, portal_content.token(), false)));
        assert!(identities.contains(&(2, NPC_WELCOME_GATE_WATCHMAN.token(), true)));
        assert!(identities.contains(&(2, MONSTER_SHROOM.token(), false)));
        assert!(identities.contains(&(2, MONSTER_DEV_MIXED_DROPS.token(), false)));
        assert!(
            !identities.contains(&(2, MONSTER_MOSS_CRAB.token(), false)),
            "approved map1 roster does not place Moss Crab"
        );

        let pipe_a = bind_pipe(&mut owner, client_a);
        let pipe_b = bind_pipe(&mut owner, client_b);
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        let mut view_a = ReplicaView::new();
        let mut view_b = ReplicaView::new();
        drain(&pipe_a, &mut view_a);
        drain(&pipe_b, &mut view_b);
        let observed = |view: &ReplicaView| -> BTreeSet<(u8, u64, bool)> {
            view.entities
                .iter()
                .filter(|(_, entity)| entity.kind != purgatory_protocol::ReplicatedKind::Player)
                .filter_map(|(id, entity)| {
                    let content = (*view.content.get(id)?)?;
                    let kind = match entity.kind {
                        purgatory_protocol::ReplicatedKind::Portal => 1,
                        purgatory_protocol::ReplicatedKind::Npc => 2,
                        _ => return None,
                    };
                    Some((
                        kind,
                        content.token(),
                        *view.humanoid.get(id).unwrap_or(&false),
                    ))
                })
                .collect()
        };
        let shared = observed(&view_a);
        assert_eq!(
            shared,
            observed(&view_b),
            "both clients see one authoritative MAP1"
        );
        assert_eq!(shared, identities);

        let portal = owner
            .world()
            .entity_with_content_at(map1, portal_content)
            .expect("portal entity");
        let portal_x = owner.world().transform_of(portal).unwrap().position[0];
        assert!(owner.set_player_x(client_a, portal_x));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: client_a,
            target: wire_id(portal),
        });
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        assert_eq!(
            owner.world().address_of(actor_a),
            owner.world().address_of(dest_portal),
            "MAP1 portal arrives on the linked portal's map"
        );
        let dest_x = owner.world().transform_of(dest_portal).unwrap().position[0];
        assert!((owner.world().transform_of(actor_a).unwrap().position[0] - dest_x).abs() < 0.05);
        assert_eq!(owner.world().address_of(actor_b), Some(map1));
        assert!(owner.world().contains(shroom));
        for &mob in &mixed_drops {
            assert!(owner.world().contains(mob));
        }
        assert!(owner.world().contains(npc));

        let mut restarted = GameplayOwner::new();
        assert_eq!(
            restarted.enter(
                ConnectionId::from_raw(3),
                PersistentCharacter::new_default(CharacterId::from_raw(13)),
                None,
                None,
            ),
            Ok(())
        );
        let restarted_actor = restarted.entity_of(ConnectionId::from_raw(3)).unwrap();
        let restarted_map = restarted.world().address_of(restarted_actor).unwrap();
        assert_eq!(
            authored_identities(&restarted, restarted_map),
            identities,
            "restart reloads the same authored MAP1 entities"
        );
    }

    #[test]
    fn portal_a_to_b_arrives_at_linked_portal() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest = owner.world().address_of(actor).expect("address");
        assert_eq!(dest.map, purgatory_simulation::MapId::from_raw(2));
        let pos = owner.world().transform_of(actor).unwrap().position;
        let dest_pos = owner.world().transform_of(dest_portal).unwrap().position;
        assert!(
            (pos[0] - dest_pos[0]).abs() < 0.05,
            "must arrive at Map B portal x={}, got {}",
            dest_pos[0],
            pos[0]
        );
        assert_eq!(
            owner.world().lifecycle_of(actor),
            Some(purgatory_simulation::EntityLifecycle::Active)
        );
        assert!(owner.world().interaction_session_of(actor).is_none());
        assert_eq!(owner.bindings.get(&id).unwrap().input.input_epoch, 1);
        let visible = owner.world().relevance_for(actor);
        let map_a_traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        assert!(
            !visible.contains(&map_a_traveler),
            "Map A Traveler must not be relevant on Map B"
        );
        assert!(visible.contains(&dest_portal));
    }

    #[test]
    fn held_movement_does_not_drift_during_portal_input_barrier() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest_pos = owner.world().transform_of(dest_portal).unwrap().position;
        let arrived = owner.world().transform_of(actor).unwrap().position;
        assert!((arrived[0] - dest_pos[0]).abs() < 0.05);
        assert!(owner.bindings.get(&id).unwrap().input.input_gated());
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        let lock_ticks = InputGateReason::MapTransition.lock_ticks();
        for seq in 1..=u32::from(lock_ticks) {
            owner.apply_input(command_update(
                id,
                cmd_epoch(epoch, seq, MoveAxis::Right, false, false),
            ));
            owner.simulate_tick(dt);
            let pos = owner.world().transform_of(actor).unwrap().position;
            assert!(
                (pos[0] - dest_pos[0]).abs() < 0.05,
                "held Right must not move dest pose during barrier: dest={} got={}",
                dest_pos[0],
                pos[0]
            );
            let vel = owner.world().player_body_of(actor).unwrap().velocity;
            assert!(
                vel[0].abs() < 1e-4,
                "authoritative velocity must stay neutral"
            );
        }
        assert!(!owner.bindings.get(&id).unwrap().input.input_gated());
        let next_seq = u32::from(lock_ticks) + 1;
        owner.apply_input(command_update(
            id,
            cmd_epoch(epoch, next_seq, MoveAxis::Right, false, false),
        ));
        owner.simulate_tick(dt);
        let after = owner.world().transform_of(actor).unwrap().position[0];
        assert!(
            after > dest_pos[0] + 0.01,
            "held movement must resume after unlock, dest={} after={after}",
            dest_pos[0]
        );
    }

    #[test]
    fn queued_pre_transition_command_cannot_move_destination() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.apply_input(command_update(id, cmd(2, MoveAxis::Right, true, false)));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest_x = owner.world().transform_of(dest_portal).unwrap().position[0];
        assert!((owner.world().transform_of(actor).unwrap().position[0] - dest_x).abs() < 0.05);
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        owner.apply_input(command_update(
            id,
            cmd_epoch(epoch, 1, MoveAxis::Right, true, true),
        ));
        owner.simulate_tick(dt);
        let pos = owner.world().transform_of(actor).unwrap().position;
        assert!((pos[0] - dest_x).abs() < 0.05);
        let vel = owner.world().player_body_of(actor).unwrap().velocity;
        assert!(
            vel[0].abs() < 1e-3 && vel[1].abs() < 1e-3,
            "queued jump must not fire on destination during barrier, vel={vel:?}"
        );
    }

    #[test]
    fn gated_jump_and_interact_do_not_execute() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest_x = owner.world().transform_of(dest_portal).unwrap().position[0];
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        owner.apply_input(command_update(
            id,
            cmd_epoch(epoch, 1, MoveAxis::Neutral, true, false),
        ));
        owner.simulate_tick(dt);
        let body = owner.world().player_body_of(actor).unwrap();
        assert!(body.grounded, "gated jump must not launch");
        assert!((owner.world().transform_of(actor).unwrap().position[0] - dest_x).abs() < 0.05);

        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(dest_portal),
        });
        match rx.try_recv().expect("gated interact reject") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::Unavailable);
            }
            other => panic!("expected Unavailable, got {other:?}"),
        }
        assert!(owner.world().interaction_session_of(actor).is_none());

        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(dest_portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2),
            "portal during barrier must not bounce"
        );
    }

    #[test]
    fn channel_held_movement_does_not_drift_through_membership_ready() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        assert!(owner.set_player_x(id, owner.map_a_spawn()[0]));
        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.simulate_tick(dt);
        owner.simulate_tick(dt);
        let pose_before = owner.world().transform_of(actor).unwrap().position;
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: id,
            channel: 1,
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().channel,
            purgatory_simulation::ChannelId::from_raw(1)
        );
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        assert!(owner.bindings.get(&id).unwrap().input.input_gated());
        let lock_ticks = InputGateReason::MembershipTransition.lock_ticks();
        for seq in 1..=u32::from(lock_ticks) {
            owner.apply_input(command_update(
                id,
                cmd_epoch(epoch, seq, MoveAxis::Right, false, false),
            ));
            owner.simulate_tick(dt);
            let pose = owner.world().transform_of(actor).unwrap().position;
            assert!(
                (pose[0] - pose_before[0]).abs() < 0.05 && (pose[1] - pose_before[1]).abs() < 0.05,
                "channel barrier must keep pose stable"
            );
        }
        assert!(!owner.bindings.get(&id).unwrap().input.input_gated());
        let next_seq = u32::from(lock_ticks) + 1;
        owner.apply_input(command_update(
            id,
            cmd_epoch(epoch, next_seq, MoveAxis::Right, false, false),
        ));
        owner.simulate_tick(dt);
        let after = owner.world().transform_of(actor).unwrap().position[0];
        assert!(after > pose_before[0] + 0.01);
    }

    #[test]
    fn normal_movement_outside_transition_unchanged() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        let start = owner.world().transform_of(actor).unwrap().position[0];
        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.simulate_tick(dt);
        owner.apply_input(command_update(id, cmd(2, MoveAxis::Right, false, false)));
        owner.simulate_tick(dt);
        let after = owner.world().transform_of(actor).unwrap().position[0];
        assert!(after > start + 0.05);
        assert!(!owner.bindings.get(&id).unwrap().input.input_gated());
    }

    #[test]
    fn portal_new_epoch_first_self_enter_is_destination_pose() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let pipe = bind_pipe(&mut owner, id);
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let mut view = ReplicaView::new();
        drain(&pipe, &mut view);
        let epoch_before = owner.bindings.get(&id).unwrap().interest.epoch;
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let world_pose = owner.world().transform_of(actor).unwrap().position;
        let dest_pos = owner.world().transform_of(dest_portal).unwrap().position;
        let epoch_after = owner.bindings.get(&id).unwrap().interest.epoch;
        assert!(
            epoch_after > epoch_before,
            "epoch must bump after dest pose"
        );
        assert!(
            (world_pose[0] - dest_pos[0]).abs() < 0.05,
            "world dest pose must be established before new-epoch baseline"
        );
        let mut saw_self = false;
        while let Some(queued) = pipe.pop() {
            let frame = decode_replication_frame(&queued.payload).expect("frame");
            if frame.observer_baseline_epoch != epoch_after {
                continue;
            }
            let local = frame.local_player_entity;
            let enter = frame.records.iter().find_map(|rec| match rec {
                ReplicationRecord::Enter { entity, .. } if entity.entity_id == local => {
                    Some(entity.position)
                }
                _ => None,
            });
            let pose = enter.expect("first new-epoch frame must Enter self");
            assert!(
                (pose[0] - world_pose[0]).abs() < 1e-4 && (pose[1] - world_pose[1]).abs() < 1e-4,
                "self Enter must match dest Transform ({:.3},{:.3}), got ({:.3},{:.3})",
                world_pose[0],
                world_pose[1],
                pose[0],
                pose[1]
            );
            assert!(
                (pose[0] - dest_pos[0]).abs() < 0.05,
                "self Enter must be linked portal dest, got {}",
                pose[0]
            );
            saw_self = true;
            view.apply_payload(&queued.payload);
        }
        assert!(
            saw_self,
            "new-epoch baseline must be published before the next tick"
        );
        let presented = view
            .entities
            .get(&view.local_player_entity)
            .expect("known self")
            .position;
        assert!((presented[0] - dest_pos[0]).abs() < 0.05);
    }

    #[test]
    fn portal_b_to_a_arrives_at_linked_portal() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let a_portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let b_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(a_portal),
        });
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(b_portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2),
            "held/reentry lock must block bounce-back"
        );
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        owner.apply_input(command_update(id, latch_cmd(epoch, 1, true)));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(b_portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2),
            "portal_held true must keep the reentry lock"
        );
        owner.apply_input(command_update(id, latch_cmd(epoch, 2, false)));
        assert!(
            !owner.world().portal_reentry_locked(actor, b_portal),
            "Up release must clear the lock without leaving the zone"
        );
        expire_input_gate(&mut owner);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(b_portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(1)
        );
        let pos = owner.world().transform_of(actor).unwrap().position;
        let a_pos = owner.world().transform_of(a_portal).unwrap().position;
        assert!((pos[0] - a_pos[0]).abs() < 0.05);
    }

    #[test]
    fn portal_return_trip_does_not_require_leaving_the_zone() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let a_portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let b_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(a_portal),
        });
        let dest_x = owner.world().transform_of(b_portal).unwrap().position[0];
        let actor_x = owner.world().transform_of(actor).unwrap().position[0];
        assert!(
            (actor_x - dest_x).abs() < 0.05,
            "must remain centered on dest portal"
        );
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        owner.apply_input(command_update(id, latch_cmd(epoch, 1, false)));
        expire_input_gate(&mut owner);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(b_portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(1)
        );
    }

    #[test]
    fn invalid_portal_destination_rejected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        assert!(owner.world_mut().despawn(dest_portal));
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::Unavailable);
            }
            other => panic!("expected Rejected Unavailable, got {other:?}"),
        }
        let actor = owner.entity_of(id).unwrap();
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(1)
        );
    }

    #[test]
    fn social_npc_choice_follows_authored_continuation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        move_player_to_content(&mut owner, id, "npc.welcome.traveler_stayed");
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(traveler),
        });
        let session_id = match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected Opened, got {other:?}"),
        };
        let first_line = match rx.try_recv().expect("dialogue line") {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected DialogueLine, got {other:?}"),
        };
        assert_eq!(first_line.session_id, session_id);
        assert_eq!(first_line.target, wire_id(traveler));
        assert_eq!(first_line.npc_content_id, ContentId::from_raw(20_001));
        assert_eq!((first_line.beat_index, first_line.line_index), (0, 0));
        assert!(owner.bindings.get(&id).unwrap().input.ui_locked());

        owner.apply_input(InputUpdate::DialogueAdvance {
            connection_id: id,
            request: DialogueAdvance {
                session_id: session_id.saturating_add(1),
            },
        });
        assert!(rx.try_recv().is_err(), "stale session must not advance");

        owner.apply_input(InputUpdate::DialogueAdvance {
            connection_id: id,
            request: DialogueAdvance { session_id },
        });
        let waiting_beat = match rx.try_recv().expect("beat remains while choices wait") {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected DialogueLine, got {other:?}"),
        };
        assert_eq!(waiting_beat, first_line);

        owner.apply_input(InputUpdate::DialogueChoose {
            connection_id: id,
            request: DialogueChoose {
                session_id,
                beat_index: 99,
                choice_index: 0,
            },
        });
        assert!(rx.try_recv().is_err(), "stale Beat must not select");
        let actor = owner.entity_of(id).unwrap();
        assert!(
            !owner
                .narrative
                .npc_met(actor, "npc.welcome.traveler_stayed"),
            "invalid choice intent must not dispatch authored actions"
        );

        owner.apply_input(InputUpdate::DialogueChoose {
            connection_id: id,
            request: DialogueChoose {
                session_id,
                beat_index: 0,
                choice_index: 0,
            },
        });
        assert_eq!(
            rx.try_recv().expect("choice accepted"),
            ServerControl::DialogueChoiceAccepted(ServerDialogueChoiceAccepted {
                session_id,
                beat_index: 0,
                choice_index: 0,
            })
        );
        let continuation = match rx.try_recv().expect("authored continuation") {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected continuation DialogueLine, got {other:?}"),
        };
        assert_eq!(continuation.beat_index, 1);
        assert!(owner.narrative.dialogue_heard(
            actor,
            ContentId::from_raw(20_001),
            purgatory_content::DialogueBeatIndex::from_raw(0)
        ));
        assert!(
            owner
                .narrative
                .npc_met(actor, "npc.welcome.traveler_stayed")
        );

        owner.apply_input(InputUpdate::DialogueAdvance {
            connection_id: id,
            request: DialogueAdvance { session_id },
        });
        assert!(matches!(
            rx.try_recv().expect("closed"),
            ServerControl::Interact(ServerInteract::Closed {
                session_id: closed,
                ..
            }) if closed == session_id
        ));
        assert!(!owner.bindings.get(&id).unwrap().input.ui_locked());
        assert!(owner.dialogues.active(actor).is_none());

        expire_dialogue_reopen_cooldown(&mut owner);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(traveler),
        });
        let reopened_session = match rx.try_recv().expect("reopened") {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected reopened interaction, got {other:?}"),
        };
        assert_ne!(reopened_session, session_id);
        let reopened_line = match rx.try_recv().expect("reopened dialogue line") {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected reopened DialogueLine, got {other:?}"),
        };
        assert_eq!(reopened_line.npc_content_id, first_line.npc_content_id);
        assert_ne!(
            reopened_line.beat_index, first_line.beat_index,
            "Mark NPC Met must change the next eligible ENTRY beat"
        );
        assert!(owner.bindings.get(&id).unwrap().input.ui_locked());
    }

    #[test]
    fn dialogue_reopen_cooldown_is_per_player_and_tick_bounded() {
        let mut owner = GameplayOwner::new();
        let player_a = ConnectionId::from_raw(1);
        let player_b = ConnectionId::from_raw(2);
        let (tx_a, mut rx_a) = tokio::sync::mpsc::channel(8);
        let (tx_b, mut rx_b) = tokio::sync::mpsc::channel(8);
        owner.attach(player_a);
        owner.attach(player_b);
        owner.bindings.get_mut(&player_a).unwrap().interact = Some(tx_a);
        owner.bindings.get_mut(&player_b).unwrap().interact = Some(tx_b);
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        move_player_to_content(&mut owner, player_a, "npc.welcome.traveler_stayed");
        move_player_to_content(&mut owner, player_b, "npc.welcome.traveler_stayed");

        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: player_a,
            target: wire_id(traveler),
        });
        let first_session = match rx_a.try_recv().expect("player A opened") {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected player A Opened, got {other:?}"),
        };
        assert!(matches!(
            rx_a.try_recv().expect("player A dialogue"),
            ServerControl::DialogueLine(_)
        ));
        owner.apply_input(InputUpdate::InteractClose {
            connection_id: player_a,
            session_id: first_session,
        });
        assert!(matches!(
            rx_a.try_recv().expect("player A closed"),
            ServerControl::Interact(ServerInteract::Closed { .. })
        ));

        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: player_a,
            target: wire_id(traveler),
        });
        assert!(matches!(
            rx_a.try_recv().expect("cooldown rejection"),
            ServerControl::Interact(ServerInteract::Rejected {
                reason: InteractRejectReason::Unavailable,
                ..
            })
        ));
        let actor_a = owner.entity_of(player_a).unwrap();
        assert!(owner.world().interaction_session_of(actor_a).is_none());

        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: player_b,
            target: wire_id(traveler),
        });
        assert!(matches!(
            rx_b.try_recv().expect("player B is independent"),
            ServerControl::Interact(ServerInteract::Opened { .. })
        ));
        assert!(matches!(
            rx_b.try_recv().expect("player B dialogue"),
            ServerControl::DialogueLine(_)
        ));

        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        for _ in 0..DIALOGUE_REOPEN_COOLDOWN_TICKS.saturating_sub(1) {
            owner.simulate_tick(dt);
        }
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: player_a,
            target: wire_id(traveler),
        });
        assert!(matches!(
            rx_a.try_recv().expect("last cooldown tick rejection"),
            ServerControl::Interact(ServerInteract::Rejected {
                reason: InteractRejectReason::Unavailable,
                ..
            })
        ));

        owner.simulate_tick(dt);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: player_a,
            target: wire_id(traveler),
        });
        let reopened_session = match rx_a.try_recv().expect("cooldown expired") {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected player A reopen, got {other:?}"),
        };
        assert_ne!(reopened_session, first_session);
        assert!(matches!(
            rx_a.try_recv().expect("reopened dialogue"),
            ServerControl::DialogueLine(_)
        ));
    }

    #[test]
    fn traveler_workshop_package_flow_updates_authoritative_player_state() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(32);
        owner.attach(connection);
        owner.bindings.get_mut(&connection).unwrap().interact = Some(tx);
        let actor = owner.entity_of(connection).unwrap();
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        move_player_to_content(&mut owner, connection, "npc.welcome.traveler_stayed");

        // Complete the higher-priority first meeting so the seeded package
        // situation becomes the next eligible Traveler ENTRY beat.
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: connection,
            target: wire_id(traveler),
        });
        let intro_session = match rx.try_recv().unwrap() {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected intro Opened, got {other:?}"),
        };
        let intro = match rx.try_recv().unwrap() {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected intro line, got {other:?}"),
        };
        let traveler_definition = owner
            .registry
            .npc_dialogue("npc.welcome.traveler_stayed")
            .unwrap();
        let intro_index = traveler_definition
            .beats
            .iter()
            .position(|beat| beat.id == "intro")
            .unwrap() as u32;
        let leave_index = traveler_definition.beats[intro_index as usize]
            .choices
            .iter()
            .position(|choice| choice.id == "leave")
            .unwrap() as u32;
        assert_eq!(intro.beat_index, intro_index);
        owner.apply_input(InputUpdate::DialogueChoose {
            connection_id: connection,
            request: DialogueChoose {
                session_id: intro_session,
                beat_index: intro_index,
                choice_index: leave_index,
            },
        });
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::DialogueChoiceAccepted(_)
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::Interact(ServerInteract::Closed { .. })
        ));

        expire_dialogue_reopen_cooldown(&mut owner);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: connection,
            target: wire_id(traveler),
        });
        let package_session = match rx.try_recv().unwrap() {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected package Opened, got {other:?}"),
        };
        let package_line = match rx.try_recv().unwrap() {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected package line, got {other:?}"),
        };
        let traveler_definition = owner
            .registry
            .npc_dialogue("npc.welcome.traveler_stayed")
            .unwrap();
        let package_index = traveler_definition
            .beats
            .iter()
            .position(|beat| beat.id == "workshop_package_unknown")
            .unwrap() as u32;
        let take_index = traveler_definition.beats[package_index as usize]
            .choices
            .iter()
            .position(|choice| choice.id == "take_package")
            .unwrap() as u32;
        let take_continuation_index = traveler_definition
            .beats
            .iter()
            .position(|beat| beat.id == "take_package")
            .unwrap() as u32;
        assert_eq!(package_line.beat_index, package_index);

        owner.apply_input(InputUpdate::DialogueChoose {
            connection_id: connection,
            request: DialogueChoose {
                session_id: package_session,
                beat_index: package_index,
                choice_index: take_index,
            },
        });
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::DialogueChoiceAccepted(_)
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::DialogueLine(_)
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::Inventory(ServerInventory { ref entries }) if entries.len() == 1
        ));
        let package = owner.registry.item("item.package").unwrap();
        assert!(
            owner
                .world
                .inventory_snapshot(actor)
                .iter()
                .any(|(_, _, record)| {
                    record.definition == package.content_id && record.quantity == 1
                })
        );
        assert!(
            !owner
                .narrative
                .fact(actor, "welcome.workshop.package_at_inn")
        );
        assert!(owner.narrative.dialogue_heard(
            actor,
            purgatory_common::NPC_WELCOME_TRAVELER_STAYED,
            purgatory_content::DialogueBeatIndex::from_raw(package_index)
        ));

        // Closing during the authored continuation must not roll back the
        // already accepted Give Item / Set Fact actions.
        owner.apply_input(InputUpdate::InteractClose {
            connection_id: connection,
            session_id: package_session,
        });
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::Interact(ServerInteract::Closed { .. })
        ));
        assert_eq!(owner.world.inventory_count(actor), 1);
        assert!(!owner.narrative.dialogue_heard(
            actor,
            purgatory_common::NPC_WELCOME_TRAVELER_STAYED,
            purgatory_content::DialogueBeatIndex::from_raw(take_continuation_index)
        ));
        expire_dialogue_reopen_cooldown(&mut owner);

        let other_connection = ConnectionId::from_raw(2);
        owner.attach(other_connection);
        let other_actor = owner.entity_of(other_connection).unwrap();
        assert!(
            owner
                .narrative
                .fact(other_actor, "welcome.workshop.package_at_inn"),
            "one player's accepted action must not leak into another player's state"
        );
        assert_eq!(owner.world.inventory_count(other_actor), 0);

        owner.apply_input(InputUpdate::DevSpawnNpc {
            connection_id: connection,
            npc_content_id: purgatory_common::allocated_id_for_label(
                "npc.welcome.workshop_craftsperson",
            )
            .unwrap(),
        });
        let workshop = *owner.dev_spawned_npcs.last().unwrap();
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: connection,
            target: wire_id(workshop),
        });
        let workshop_session = match rx.try_recv().unwrap() {
            ServerControl::Interact(ServerInteract::Opened { session_id, .. }) => session_id,
            other => panic!("expected workshop Opened, got {other:?}"),
        };
        let workshop_line = match rx.try_recv().unwrap() {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected workshop line, got {other:?}"),
        };
        let workshop_definition = owner
            .registry
            .npc_dialogue("npc.welcome.workshop_craftsperson")
            .unwrap();
        let delivery_index = workshop_definition
            .beats
            .iter()
            .position(|beat| beat.id == "package_delivery_first_meeting")
            .unwrap() as u32;
        let handover_index = workshop_definition.beats[delivery_index as usize]
            .choices
            .iter()
            .position(|choice| choice.id == "hand_over_package")
            .unwrap() as u32;
        assert_eq!(workshop_line.beat_index, delivery_index);

        owner.apply_input(InputUpdate::DialogueChoose {
            connection_id: connection,
            request: DialogueChoose {
                session_id: workshop_session,
                beat_index: delivery_index,
                choice_index: handover_index,
            },
        });
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::DialogueChoiceAccepted(_)
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::Interact(ServerInteract::Closed { .. })
        ));
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::Inventory(ServerInventory { ref entries }) if entries.is_empty()
        ));
        assert_eq!(owner.world.inventory_count(actor), 0);
        assert!(
            owner
                .narrative
                .npc_met(actor, "npc.welcome.workshop_craftsperson")
        );
        assert!(
            owner
                .narrative
                .fact(actor, "welcome.workshop.package_delivered")
        );
        assert!(
            !owner
                .narrative
                .fact(actor, "welcome.workshop.package_needed")
        );

        expire_dialogue_reopen_cooldown(&mut owner);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: connection,
            target: wire_id(traveler),
        });
        assert!(matches!(
            rx.try_recv().unwrap(),
            ServerControl::Interact(ServerInteract::Opened { .. })
        ));
        let post_delivery = match rx.try_recv().unwrap() {
            ServerControl::DialogueLine(line) => line,
            other => panic!("expected post-delivery Traveler line, got {other:?}"),
        };
        let post_delivery_beat = owner
            .registry
            .npc_dialogue("npc.welcome.traveler_stayed")
            .and_then(|definition| {
                definition.beat(purgatory_content::DialogueBeatIndex::from_raw(
                    post_delivery.beat_index,
                ))
            })
            .map(|beat| beat.id.as_str());
        assert_eq!(post_delivery_beat, Some("lore_roofs"));
    }

    #[test]
    fn dev_spawn_monster_resolves_authored_definition_and_spawns_near_player() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        let actor = owner.entity_of(connection).expect("bound actor");
        let actor_address = owner.world().address_of(actor).expect("actor address");
        let before = owner
            .world()
            .iter()
            .filter(|&entity| owner.world().content_id_of(entity) == Some(MONSTER_MOSS_CRAB))
            .count();

        owner.apply_input(InputUpdate::DevSpawnMonster {
            connection_id: connection,
            monster_content_id: MONSTER_MOSS_CRAB,
        });

        let spawned = *owner
            .dev_spawned_monsters
            .last()
            .expect("DEV-spawned Monster");
        assert_eq!(owner.world().address_of(spawned), Some(actor_address));
        assert_eq!(
            owner.world().content_id_of(spawned),
            Some(MONSTER_MOSS_CRAB)
        );
        assert!(owner.world().npc_of(spawned).is_some());
        assert_eq!(
            owner.world().health_of(spawned),
            owner
                .registry
                .monster_by_id(MONSTER_MOSS_CRAB)
                .map(|definition| Health::full(definition.health_max))
        );
        assert_eq!(
            before + 1,
            owner
                .world()
                .iter()
                .filter(|&entity| owner.world().content_id_of(entity) == Some(MONSTER_MOSS_CRAB))
                .count()
        );
    }

    #[test]
    fn dev_spawn_two_monster_types_preserve_identity_and_per_entity_geometry() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);

        let content_ids = [MONSTER_MOSS_CRAB, purgatory_common::MONSTER_SHROOM];
        for content_id in content_ids {
            owner.apply_input(InputUpdate::DevSpawnMonster {
                connection_id: connection,
                monster_content_id: content_id,
            });
        }

        let spawned = &owner.dev_spawned_monsters[owner.dev_spawned_monsters.len() - 2..];
        for (&entity, content_id) in spawned.iter().zip(content_ids) {
            let definition = owner
                .registry
                .monster_by_id(content_id)
                .cloned()
                .expect("authored Monster definition");
            let npc = owner.world().npc_of(entity).expect("spawned Monster NPC");

            assert_eq!(owner.world().content_id_of(entity), Some(content_id));
            assert_eq!(
                npc.runtime_config.half_extents,
                definition.collision_bounds.half_extents()
            );
            assert_eq!(
                npc.runtime_config.collision_center_offset,
                definition.collision_bounds.center_offset()
            );
            let projected = monster_spawn_request(
                &owner.registry,
                content_id,
                WorldAddress::DEV,
                [0.0, 0.0],
                1,
                SimulationTick::from_count(0),
            )
            .expect("shared Monster projection");
            assert_eq!(
                npc.runtime_config,
                projected.npc.expect("projected Monster NPC").runtime_config
            );
        }

        let moss = owner.world().npc_of(spawned[0]).unwrap().runtime_config;
        let shroom = owner.world().npc_of(spawned[1]).unwrap().runtime_config;
        assert_ne!(
            moss.approach_bounds.unwrap().top,
            shroom.approach_bounds.unwrap().top,
            "distinct authored collision bounds must remain per Monster"
        );
    }

    #[test]
    fn dev_spawn_npc_uses_authoritative_player_pose_and_stays_transient() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        assert!(owner.set_player_x(connection, -9.25));
        let actor = owner.entity_of(connection).expect("bound actor");
        let expected_address = owner.world().address_of(actor).expect("actor address");
        let expected_position = owner
            .world()
            .transform_of(actor)
            .expect("actor transform")
            .position;

        owner.apply_input(InputUpdate::DevSpawnNpc {
            connection_id: connection,
            npc_content_id: purgatory_common::NPC_WELCOME_TRAVELER_STAYED,
        });

        let spawned = *owner.dev_spawned_npcs.last().expect("DEV-spawned NPC");
        assert_ne!(spawned, actor);
        assert_eq!(owner.world().address_of(spawned), Some(expected_address));
        assert_eq!(
            owner
                .world()
                .transform_of(spawned)
                .map(|value| value.position),
            Some(expected_position)
        );
        assert_eq!(
            owner.world().content_id_of(spawned),
            Some(purgatory_common::NPC_WELCOME_TRAVELER_STAYED)
        );
        assert!(owner.world().persistent_id_of(spawned).is_none());
        assert_eq!(
            owner
                .world()
                .interactable_of(spawned)
                .map(|value| value.kind),
            Some(purgatory_simulation::InteractableKind::Npc)
        );
        assert!(
            owner
                .world()
                .equipment_of(spawned)
                .is_some_and(|state| state.is_empty())
        );

        owner.detach(connection);
        assert!(
            owner.world().contains(spawned),
            "DEV NPC lifetime is server memory, not the requesting connection"
        );
    }

    #[test]
    fn dev_spawn_cap_is_per_connection_and_prunes_departed_entities() {
        // Review #11: one client could fill the global cap for everyone, and
        // entities that left `World` still counted.
        let mut owner = GameplayOwner::new();
        let first = ConnectionId::from_raw(1);
        let second = ConnectionId::from_raw(2);
        owner.attach(first);
        owner.attach(second);
        let spawn = |owner: &mut GameplayOwner, connection_id| {
            owner.apply_input(InputUpdate::DevSpawnMonster {
                connection_id,
                monster_content_id: MONSTER_MOSS_CRAB,
            });
        };
        for _ in 0..DEV_SPAWNED_PER_CONNECTION_CAP + 4 {
            spawn(&mut owner, first);
        }
        assert_eq!(
            owner.dev_spawned_monsters.len(),
            DEV_SPAWNED_PER_CONNECTION_CAP,
            "one connection stops at its share"
        );
        spawn(&mut owner, second);
        assert_eq!(
            owner.dev_spawned_monsters.len(),
            DEV_SPAWNED_PER_CONNECTION_CAP + 1,
            "another connection can still spawn"
        );
        let gone = owner.dev_spawned_monsters[0];
        assert!(owner.world_mut().despawn(gone));
        spawn(&mut owner, first);
        assert_eq!(
            owner.dev_spawned_monsters.len(),
            DEV_SPAWNED_PER_CONNECTION_CAP + 1,
            "a despawned entity frees its slot"
        );
        assert!(!owner.dev_spawned_monsters.contains(&gone));
    }

    #[test]
    fn dev_spawn_npc_rejects_non_npc_content() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        owner.apply_input(InputUpdate::DevSpawnNpc {
            connection_id: connection,
            npc_content_id: purgatory_common::ITEM_PRACTICE_SWORD,
        });
        assert!(owner.dev_spawned_npcs.is_empty());
    }

    #[test]
    fn social_npc_e_interaction_out_of_range_is_rejected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(traveler),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::OutOfRange);
            }
            other => panic!("expected OutOfRange, got {other:?}"),
        }
    }

    #[test]
    fn replacing_dialogue_with_generic_interaction_releases_ui_lock() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        move_player_to_content(&mut owner, id, "npc.welcome.traveler_stayed");
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(traveler),
        });
        assert!(matches!(
            rx.try_recv().expect("opened"),
            ServerControl::Interact(ServerInteract::Opened { .. })
        ));
        assert!(matches!(
            rx.try_recv().expect("dialogue"),
            ServerControl::DialogueLine(_)
        ));

        let chest = find_content(&owner, "entity.interactable.chest");
        move_player_to_content(&mut owner, id, "entity.interactable.chest");
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(chest),
        });
        assert!(matches!(
            rx.try_recv().expect("generic interaction"),
            ServerControl::Interact(
                ServerInteract::Opened { target, .. }
                    | ServerInteract::Updated { target, .. }
            ) if target == wire_id(chest)
        ));
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.dialogues.active(actor).is_none());
        assert!(!owner.bindings.get(&id).unwrap().input.ui_locked());
    }

    #[test]
    fn generic_e_opens_chest() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let chest = find_content(&owner, "entity.interactable.chest");
        move_player_to_content(&mut owner, id, "entity.interactable.chest");
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(chest),
        });
        match rx.try_recv().expect("response") {
            ServerControl::Interact(ServerInteract::Opened { .. }) => {}
            other => panic!("expected Opened, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_and_activation_zone_agree_on_centered_portal() {
        use purgatory_protocol::ReplicatedKind;
        use purgatory_simulation::in_portal_activation_zone;

        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        move_player_to_map1_portal(&mut owner, id);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let actor_pos = owner.world().transform_of(actor).unwrap().position;
        let portal_pos = owner.world().transform_of(portal).unwrap().position;
        owner
            .world()
            .validate_portal_activate(actor, portal)
            .expect("authored portal x at standing y is inside the activation zone");
        assert!(in_portal_activation_zone(actor_pos, portal_pos));

        let visible = owner.world().relevance_for(actor);
        let snap = super::super::snapshot::build(1, 1, actor, owner.world(), &visible, 0, 0, 0);
        let snap_player = snap
            .entities
            .iter()
            .find(|e| e.entity_id == snap.local_player_entity)
            .expect("player");
        let snap_portal = snap
            .entities
            .iter()
            .find(|e| e.kind == ReplicatedKind::Portal)
            .expect("portal");
        assert_eq!(snap_player.position, actor_pos);
        assert_eq!(snap_portal.position, portal_pos);
        assert_eq!(snap_portal.entity_id, wire_id(portal));
        assert!(in_portal_activation_zone(
            snap_player.position,
            snap_portal.position
        ));
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2)
        );
    }

    #[test]
    fn stale_world_interact_after_portal_rejected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let map_a_traveler = find_content(&owner, "npc.welcome.traveler_stayed");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2)
        );
        expire_input_gate(&mut owner);
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(map_a_traveler),
        });
        match rx.try_recv().expect("stale-world interact reject") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::WrongAddress);
            }
            other => panic!("expected WrongAddress, got {other:?}"),
        }
        assert!(owner.world().interaction_session_of(actor).is_none());
    }

    #[test]
    fn old_world_portal_after_transition_rejected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let portal_a = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal_a),
        });
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2)
        );
        expire_input_gate(&mut owner);
        while rx.try_recv().is_ok() {}
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal_a),
        });
        match rx.try_recv().expect("old-world portal reject") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert_eq!(reason, InteractRejectReason::WrongAddress);
            }
            other => panic!("expected WrongAddress, got {other:?}"),
        }
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2),
            "must stay on destination map"
        );
    }

    #[test]
    fn repeated_portal_activation_single_transition() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest_x = owner.world().transform_of(dest_portal).unwrap().position[0];
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2)
        );
        // Immediate retries while gated / reentry-locked must not bounce maps.
        for _ in 0..4 {
            owner.apply_input(InputUpdate::PortalActivate {
                connection_id: id,
                target: wire_id(portal),
            });
            owner.apply_input(InputUpdate::PortalActivate {
                connection_id: id,
                target: wire_id(dest_portal),
            });
        }
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            purgatory_simulation::MapId::from_raw(2)
        );
        let pos = owner.world().transform_of(actor).unwrap().position[0];
        assert!((pos - dest_x).abs() < 0.05, "no double-teleport drift");
    }

    #[test]
    fn old_epoch_command_after_portal_is_ignored() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let portal = find_portal(&owner, MAP1_AUTHORED, "portal.001");
        let dest_portal = find_portal(&owner, MAP2_AUTHORED, "portal.001");
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        move_player_to_map1_portal(&mut owner, id);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(portal),
        });
        let dest_x = owner.world().transform_of(dest_portal).unwrap().position[0];
        let epoch = owner.bindings.get(&id).unwrap().input.input_epoch;
        assert!(epoch >= 1);
        let decision = owner.apply_input(command_update(
            id,
            cmd_epoch(0, 1, MoveAxis::Right, false, false),
        ));
        assert_eq!(decision, SeqDecision::OldEpoch);
        owner.simulate_tick(dt);
        let pos = owner.world().transform_of(actor).unwrap().position[0];
        assert!((pos - dest_x).abs() < 0.05);
    }

    #[test]
    fn detach_then_old_connection_commands_are_stale() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let old = owner.entity_of(id).unwrap();
        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.detach(id);
        assert!(!owner.contains_entity(old));
        let decision = owner.apply_input(command_update(id, cmd(2, MoveAxis::Left, true, false)));
        assert_eq!(decision, SeqDecision::Stale);
        assert_eq!(owner.player_count(), 0);
        owner.apply_input(InputUpdate::PortalActivate {
            connection_id: id,
            target: wire_id(old),
        });
        assert_eq!(owner.player_count(), 0);
    }

    #[test]
    fn reconnect_entity_not_controlled_by_prior_detached_session_context() {
        let mut owner = GameplayOwner::new();
        let a = ConnectionId::from_raw(1);
        owner.attach(a);
        let e1 = owner.entity_of(a).unwrap();
        owner.apply_input(command_update(a, cmd(1, MoveAxis::Right, false, false)));
        owner.detach(a);
        owner.attach(a);
        let e2 = owner.entity_of(a).unwrap();
        assert_ne!(e1, e2);
        assert!(!owner.contains_entity(e1));
        // Fresh session starts at seq gap unless seq=1; old high seq is Gap/Stale.
        let decision = owner.apply_input(command_update(a, cmd(99, MoveAxis::Left, false, false)));
        assert!(
            matches!(decision, SeqDecision::Gap | SeqDecision::Stale),
            "stale reconnect seq must not accept, got {decision:?}"
        );
        let start = owner.world().transform_of(e2).unwrap().position[0];
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        owner.simulate_tick(dt);
        let after = owner.world().transform_of(e2).unwrap().position[0];
        assert!(
            (after - start).abs() < 0.05,
            "rejected seq must not move e2"
        );
    }

    #[test]
    fn stale_entity_generation_interact_cannot_hit_replacement() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let stale = nearby_test_interactable(&owner, actor);
        assert!(owner.world_mut().despawn(stale));
        // The stale generation must fail even before a replacement exists.
        owner.apply_input(InputUpdate::InteractOpen {
            connection_id: id,
            target: wire_id(stale),
        });
        match rx.try_recv().expect("stale id reject") {
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                assert!(
                    matches!(
                        reason,
                        InteractRejectReason::StaleId | InteractRejectReason::Unavailable
                    ),
                    "got {reason:?}"
                );
            }
            other => panic!("expected Rejected, got {other:?}"),
        }
    }

    #[test]
    fn duplicate_session_input_does_not_reapply_movement_intent() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        let start = owner.world().transform_of(actor).unwrap().position[0];
        assert_eq!(
            owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false))),
            SeqDecision::Accept
        );
        assert_eq!(
            owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false))),
            SeqDecision::Duplicate
        );
        owner.simulate_tick(dt);
        let mid = owner.world().transform_of(actor).unwrap().position[0];
        assert!(mid > start + 0.01);
        // Duplicate was ignored: only one accepted intent drives the tick.
        assert_eq!(owner.input_duplicate, 1);
    }

    fn debug_sword() -> ContentId {
        purgatory_common::ITEM_PRACTICE_SWORD
    }

    fn owned_debug_sword(
        owner: &mut GameplayOwner,
        actor: EntityId,
    ) -> purgatory_common::ItemInstanceId {
        let position = owner
            .world()
            .transform_of(actor)
            .expect("player transform")
            .position;
        let (item, entity) = owner
            .world_mut()
            .spawn_world_drop_item(WorldAddress::DEV, position, debug_sword(), 1, 1)
            .expect("debug sword drop");
        owner
            .world_mut()
            .pickup_world_drop(actor, entity)
            .expect("debug sword pickup");
        item
    }

    fn owned_item(
        owner: &mut GameplayOwner,
        actor: EntityId,
        definition: ContentId,
    ) -> purgatory_common::ItemInstanceId {
        let position = owner
            .world()
            .transform_of(actor)
            .expect("player transform")
            .position;
        let (item, entity) = owner
            .world_mut()
            .spawn_world_drop_item(WorldAddress::DEV, position, definition, 1, 1)
            .expect("item drop");
        owner
            .world_mut()
            .pickup_world_drop(actor, entity)
            .expect("item pickup");
        item
    }

    fn recv_item(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> ServerItem {
        match rx.try_recv().expect("item result") {
            ServerControl::Item(event) => event,
            other => panic!("expected Item, got {other:?}"),
        }
    }

    #[test]
    fn drop_accepts_owned_item_and_duplicate_is_idempotent() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);

        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert_eq!(recv_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        let _ = rx.try_recv().expect("fresh inventory snapshot");
        let world_drop = owner
            .world()
            .world_drop_entity_for_item(item)
            .expect("accepted item becomes a world drop");
        assert!(!owner.world().inventory_contains(actor, item));

        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert_eq!(recv_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        assert!(rx.try_recv().is_err(), "duplicate must not send a snapshot");
        assert_eq!(
            owner.world().world_drop_entity_for_item(item),
            Some(world_drop),
            "duplicate must not create a second world drop"
        );
    }

    #[test]
    fn drop_rejects_unowned_item_without_mutation() {
        let mut owner = GameplayOwner::new();
        let first = ConnectionId::from_raw(1);
        let second = ConnectionId::from_raw(2);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(first);
        owner.attach(second);
        owner.bindings.get_mut(&first).unwrap().interact = Some(tx);
        let first_actor = owner.entity_of(first).unwrap();
        let second_actor = owner.entity_of(second).unwrap();
        let item = owned_debug_sword(&mut owner, second_actor);
        let inventory_before = owner.world().inventory_count(second_actor);

        owner.apply_input(InputUpdate::Drop {
            connection_id: first,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert_eq!(
            recv_item(&mut rx),
            ServerItem::DropRejected {
                seq: 1,
                reason: DropRejectReason::ItemNotInInventory,
            }
        );
        assert_eq!(
            owner.world().inventory_count(second_actor),
            inventory_before
        );
        assert!(owner.world().world_drop_entity_for_item(item).is_none());
        assert!(!owner.world().inventory_contains(first_actor, item));
    }

    fn recv_equipment(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> ServerEquipment {
        loop {
            match rx.try_recv().expect("equipment result") {
                ServerControl::Equipment(event) => return event,
                ServerControl::AbilityGrants(_) => continue,
                other => panic!("expected Equipment, got {other:?}"),
            }
        }
    }

    fn recv_inventory(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> ServerInventory {
        match rx.try_recv().expect("inventory snapshot") {
            ServerControl::Inventory(snapshot) => snapshot,
            other => panic!("expected Inventory, got {other:?}"),
        }
    }

    fn fill_interact(tx: &tokio::sync::mpsc::Sender<ServerControl>, slots: usize) {
        for _ in 0..slots {
            tx.try_send(ServerControl::AbilityGrants(
                purgatory_protocol::ServerAbilityGrants {
                    abilities: Vec::new(),
                },
            ))
            .expect("saturate interact channel");
        }
    }

    fn drain_interact(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> Vec<ServerControl> {
        let mut drained = Vec::new();
        while let Ok(message) = rx.try_recv() {
            drained.push(message);
        }
        drained
    }

    fn latest_inventory(messages: &[ServerControl]) -> Option<ServerInventory> {
        messages.iter().rev().find_map(|message| match message {
            ServerControl::Inventory(snapshot) => Some(snapshot.clone()),
            _ => None,
        })
    }

    fn attach_interact(
        owner: &mut GameplayOwner,
        id: ConnectionId,
        capacity: usize,
    ) -> tokio::sync::mpsc::Receiver<ServerControl> {
        let (tx, rx) = tokio::sync::mpsc::channel(capacity);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        owner.send_inventory_snapshot(id);
        rx
    }

    #[test]
    fn c2_initial_baseline_delivers_owner_inventory() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(201);
        let mut rx = attach_interact(&mut owner, id, 8);
        let snapshot = recv_inventory(&mut rx);
        assert!(snapshot.entries.is_empty());
        assert!(!owner.bindings.get(&id).unwrap().inventory_sync_pending);
    }

    #[test]
    fn c2_reconnect_baseline_delivers_current_inventory() {
        let mut owner = GameplayOwner::new();
        let first = ConnectionId::from_raw(202);
        let mut first_rx = attach_interact(&mut owner, first, 8);
        let _ = recv_inventory(&mut first_rx);
        let actor = owner.entity_of(first).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner.detach(first);
        let second = ConnectionId::from_raw(203);
        let mut second_rx = attach_interact(&mut owner, second, 8);
        let snapshot = recv_inventory(&mut second_rx);
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.item_instance_id != item)
        );
        assert!(drain_interact(&mut second_rx).is_empty());
        assert!(drain_interact(&mut first_rx).iter().all(|message| {
            !matches!(message, ServerControl::Inventory(_)) || snapshot.entries.is_empty()
        }));
    }

    #[test]
    fn c2_saturated_channel_recovers_without_another_mutation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(204);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        fill_interact(&tx, 8);
        owner.send_inventory_snapshot(id);
        assert!(owner.bindings.get(&id).unwrap().inventory_sync_pending);
        assert!(rx.try_recv().is_ok());
        let _ = drain_interact(&mut rx);
        let started = std::time::Instant::now();
        owner.simulate_tick(tick_dt());
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        let messages = drain_interact(&mut rx);
        assert!(latest_inventory(&messages).is_some());
        assert!(!owner.bindings.get(&id).unwrap().inventory_sync_pending);
    }

    #[test]
    fn c2_pressure_converges_to_latest_authoritative_inventory() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(205);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        let actor = owner.entity_of(id).unwrap();
        let first = owned_debug_sword(&mut owner, actor);
        let second = owned_debug_sword(&mut owner, actor);
        fill_interact(&tx, 8);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: first,
            },
        });
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 2,
                item_instance_id: second,
            },
        });
        assert!(!owner.world().inventory_contains(actor, first));
        assert!(!owner.world().inventory_contains(actor, second));
        assert!(owner.bindings.get(&id).unwrap().inventory_sync_pending);
        let _ = drain_interact(&mut rx);
        owner.simulate_tick(tick_dt());
        let messages = drain_interact(&mut rx);
        let snapshot = latest_inventory(&messages).expect("resynced inventory");
        assert!(snapshot.entries.is_empty());
        assert!(messages.iter().any(|message| matches!(
            message,
            ServerControl::Item(ServerItem::DropAccepted { seq: 1 })
        )));
        assert!(messages.iter().any(|message| matches!(
            message,
            ServerControl::Item(ServerItem::DropAccepted { seq: 2 })
        )));
        let first_drop = messages.iter().position(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::DropAccepted { seq: 1 })
            )
        });
        let second_drop = messages.iter().position(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::DropAccepted { seq: 2 })
            )
        });
        assert!(first_drop < second_drop);
        assert!(
            latest_inventory(&messages).is_some(),
            "pressure recovery must deliver inventory on the receiving channel"
        );
    }

    #[test]
    fn c2_inventory_snapshot_does_not_overtake_pending_notice() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(219);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        fill_interact(&tx, 8);
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: WireEntityId {
                    index: u32::MAX,
                    generation: 1,
                },
            },
        });
        assert!(
            !owner
                .bindings
                .get(&id)
                .unwrap()
                .pending_owner_notices
                .is_empty()
        );
        assert!(rx.try_recv().is_ok());
        owner.send_inventory_snapshot(id);
        let messages = drain_interact(&mut rx);
        let notice_at = messages.iter().position(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::PickupRejected { seq: 1, .. })
            )
        });
        let inventory_at = messages
            .iter()
            .position(|message| matches!(message, ServerControl::Inventory(_)));
        assert!(
            notice_at.is_some(),
            "pending notice must enter the receiving channel: {messages:?}"
        );
        assert!(
            inventory_at.is_none() || notice_at < inventory_at,
            "inventory snapshot overtook a pending notice: {messages:?}"
        );
        owner.simulate_tick(tick_dt());
        let later = drain_interact(&mut rx);
        assert!(
            latest_inventory(&later).is_some() || inventory_at.is_some(),
            "deferred inventory must still reach the receiving channel"
        );
    }

    #[test]
    fn c2_closed_channel_stops_inventory_retry() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(216);
        let (tx, rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        drop(rx);
        owner.send_inventory_snapshot(id);
        assert!(!owner.bindings.get(&id).unwrap().inventory_sync_pending);
        assert!(
            owner
                .bindings
                .get(&id)
                .unwrap()
                .pending_owner_notices
                .is_empty()
        );
        owner.simulate_tick(tick_dt());
        assert!(!owner.bindings.get(&id).unwrap().inventory_sync_pending);

        let pending_id = ConnectionId::from_raw(220);
        let (pending_tx, pending_rx) = tokio::sync::mpsc::channel(8);
        owner.attach(pending_id);
        owner.bindings.get_mut(&pending_id).unwrap().interact = Some(pending_tx.clone());
        fill_interact(&pending_tx, 8);
        owner.apply_input(InputUpdate::Pickup {
            connection_id: pending_id,
            request: PickupRequest {
                seq: 1,
                target: WireEntityId {
                    index: u32::MAX,
                    generation: 1,
                },
            },
        });
        assert!(
            !owner
                .bindings
                .get(&pending_id)
                .unwrap()
                .pending_owner_notices
                .is_empty()
        );
        drop(pending_rx);
        owner.simulate_tick(tick_dt());
        assert!(
            owner
                .bindings
                .get(&pending_id)
                .unwrap()
                .pending_owner_notices
                .is_empty()
        );
        assert!(
            !owner
                .bindings
                .get(&pending_id)
                .unwrap()
                .inventory_sync_pending
        );
        owner.simulate_tick(tick_dt());
        assert!(
            owner
                .bindings
                .get(&pending_id)
                .unwrap()
                .pending_owner_notices
                .is_empty()
        );
    }

    #[test]
    fn c2_idle_tick_does_not_resend_inventory() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(217);
        let mut rx = attach_interact(&mut owner, id, 8);
        let _ = recv_inventory(&mut rx);
        owner.simulate_tick(tick_dt());
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn c3_ability_grant_baseline_recovers_after_saturation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(218);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        fill_interact(&tx, 8);
        let actor = owner.entity_of(id).unwrap();
        assert!(!owner.world().ability_granted(actor, dash_id()));
        assert!(owner.grant_player_ability(id, dash_id()));
        assert!(owner.world().ability_granted(actor, dash_id()));
        assert!(owner.bindings.get(&id).unwrap().ability_grants_sync_pending);
        let _ = drain_interact(&mut rx);
        owner.simulate_tick(tick_dt());
        let messages = drain_interact(&mut rx);
        let recovered = messages.iter().any(|message| {
            matches!(
                message,
                ServerControl::AbilityGrants(ServerAbilityGrants { abilities })
                    if abilities.contains(&dash_id())
            )
        });
        assert!(
            recovered,
            "ability-grant baseline must recover after forced delivery saturation: {messages:?}"
        );
        assert!(!owner.bindings.get(&id).unwrap().ability_grants_sync_pending);
    }

    fn pickup_reject(seq: u32) -> InputUpdate {
        InputUpdate::Pickup {
            connection_id: ConnectionId::from_raw(221),
            request: PickupRequest {
                seq,
                target: WireEntityId {
                    index: u32::MAX,
                    generation: 1,
                },
            },
        }
    }

    #[test]
    fn c3_owner_notice_overflow_keeps_queued_outcomes_until_recovery() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(221);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        fill_interact(&tx, 8);
        for seq in 1..=OWNER_NOTICE_CAP as u32 {
            owner.apply_input(pickup_reject(seq));
        }
        {
            let binding = owner.bindings.get(&id).unwrap();
            assert_eq!(binding.pending_owner_notices.len(), OWNER_NOTICE_CAP);
            assert!(matches!(
                binding.pending_owner_notices.front(),
                Some(OwnerPrivateNotice::Item(ServerItem::PickupRejected {
                    seq: 1,
                    ..
                }))
            ));
            assert!(!binding.owner_delivery_overflowed);
        }
        owner.apply_input(pickup_reject(OWNER_NOTICE_CAP as u32 + 1));
        {
            let binding = owner.bindings.get(&id).unwrap();
            assert_eq!(binding.pending_owner_notices.len(), OWNER_NOTICE_CAP);
            assert!(matches!(
                binding.pending_owner_notices.front(),
                Some(OwnerPrivateNotice::Item(ServerItem::PickupRejected {
                    seq: 1,
                    ..
                }))
            ));
            assert!(matches!(
                binding.overflow_owner_notice,
                Some(OwnerPrivateNotice::Item(ServerItem::PickupRejected {
                    seq: 33,
                    ..
                }))
            ));
            assert!(binding.owner_delivery_overflowed);
            assert!(binding.inventory_sync_pending);
        }
        owner.apply_input(pickup_reject(OWNER_NOTICE_CAP as u32 + 2));
        assert_eq!(
            owner.bindings.get(&id).unwrap().pending_owner_notices.len(),
            OWNER_NOTICE_CAP,
            "blocked actions must not discard retained outcomes"
        );
        let _ = drain_interact(&mut rx);
        let mut messages = Vec::new();
        for _ in 0..12 {
            owner.simulate_tick(tick_dt());
            messages.extend(drain_interact(&mut rx));
        }
        let rejected: Vec<u32> = messages
            .iter()
            .filter_map(|message| match message {
                ServerControl::Item(ServerItem::PickupRejected { seq, .. }) => Some(*seq),
                _ => None,
            })
            .collect();
        assert_eq!(rejected.first().copied(), Some(1), "{rejected:?}");
        assert!(
            rejected.contains(&1) && rejected.contains(&(OWNER_NOTICE_CAP as u32)),
            "retained outcomes must still be delivered: {rejected:?}"
        );
        assert!(
            rejected.contains(&(OWNER_NOTICE_CAP as u32 + 1)),
            "bounded recovery must deliver the overflow outcome: {rejected:?}"
        );
        assert!(
            rejected.windows(2).all(|pair| pair[0] < pair[1]),
            "recovered outcomes must stay ordered: {rejected:?}"
        );
        assert!(
            latest_inventory(&messages).is_some(),
            "recovery must publish the current inventory baseline"
        );
        let binding = owner
            .bindings
            .get(&id)
            .expect("session remains after recovery");
        assert!(binding.pending_owner_notices.is_empty());
        assert!(binding.overflow_owner_notice.is_none());
        assert!(!binding.owner_delivery_overflowed);
        assert!(!binding.inventory_sync_pending);
    }

    #[test]
    fn c3_owner_notice_overflow_stops_the_session_instead_of_dropping_outcomes() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(222);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        fill_interact(&tx, 8);
        for seq in 1..=OWNER_NOTICE_CAP as u32 {
            owner.apply_input(InputUpdate::Pickup {
                connection_id: id,
                request: PickupRequest {
                    seq,
                    target: WireEntityId {
                        index: u32::MAX,
                        generation: 1,
                    },
                },
            });
        }
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: OWNER_NOTICE_CAP as u32 + 1,
                target: WireEntityId {
                    index: u32::MAX,
                    generation: 1,
                },
            },
        });
        assert!(owner.bindings.get(&id).unwrap().owner_delivery_overflowed);
        owner.send_owner_notice(
            id,
            OwnerPrivateNotice::Item(ServerItem::DropAccepted { seq: 9 }),
        );
        assert!(
            owner.entity_of(id).is_none(),
            "a second overflow must stop the session rather than discard a retained outcome"
        );
        assert!(!owner.bindings.contains_key(&id));
        let _ = drain_interact(&mut rx);
    }

    #[test]
    fn c2_pending_pickup_notice_is_not_erased_by_a_later_drop() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(215);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        fill_interact(&tx, 8);
        owner.apply_input(InputUpdate::Pickup {
            connection_id: id,
            request: PickupRequest {
                seq: 1,
                target: WireEntityId {
                    index: u32::MAX,
                    generation: 1,
                },
            },
        });
        let pending_after_pickup = owner
            .bindings
            .get(&id)
            .unwrap()
            .pending_owner_notices
            .iter()
            .any(|notice| {
                matches!(
                    notice,
                    OwnerPrivateNotice::Item(ServerItem::PickupRejected { seq: 1, .. })
                )
            });
        let _ = drain_interact(&mut rx);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        owner.simulate_tick(tick_dt());
        let messages = drain_interact(&mut rx);
        let saw_pickup_reject = messages.iter().any(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::PickupRejected { seq: 1, .. })
            )
        });
        let saw_drop_accept = messages.iter().any(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::DropAccepted { seq: 1 })
            )
        });
        assert!(
            pending_after_pickup,
            "pickup rejection should be retained while the channel is full"
        );
        assert!(
            saw_pickup_reject,
            "later drop delivery erased the undelivered pickup outcome: {messages:?}"
        );
        assert!(
            saw_drop_accept,
            "later drop outcome must still be delivered"
        );
        let pickup_at = messages.iter().position(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::PickupRejected { seq: 1, .. })
            )
        });
        let drop_at = messages.iter().position(|message| {
            matches!(
                message,
                ServerControl::Item(ServerItem::DropAccepted { seq: 1 })
            )
        });
        assert!(
            pickup_at < drop_at,
            "older undelivered outcome must not arrive after a newer outcome"
        );
    }

    #[test]
    fn c2_rejected_drop_does_not_publish_phantom_inventory() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(206);
        let mut rx = attach_interact(&mut owner, id, 8);
        let _ = recv_inventory(&mut rx);
        let actor = owner.entity_of(id).unwrap();
        let missing = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: missing,
            },
        });
        let _ = recv_item(&mut rx);
        let _ = recv_inventory(&mut rx);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 2,
                item_instance_id: missing,
            },
        });
        assert_eq!(
            recv_item(&mut rx),
            ServerItem::DropRejected {
                seq: 2,
                reason: DropRejectReason::ItemNotInInventory,
            }
        );
        assert!(rx.try_recv().is_err());
        assert!(!owner.world().inventory_contains(actor, missing));
    }

    #[test]
    fn c2_pending_durable_drop_does_not_publish_inventory() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(207);
        let mut rx = attach_interact(&mut owner, id, 8);
        let _ = recv_inventory(&mut rx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(207);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        assert!(rx.try_recv().is_err());
        assert!(owner.world().inventory_contains(actor, item));
        let staged = owner.take_durable_commits();
        assert_eq!(staged.len(), 1);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert_eq!(recv_item(&mut rx), ServerItem::DropAccepted { seq: 1 });
        let snapshot = recv_inventory(&mut rx);
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.item_instance_id != item)
        );
        assert!(!owner.world().inventory_contains(actor, item));
    }

    #[test]
    fn c2_committed_inventory_survives_resync_after_saturation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(208);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(208);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        fill_interact(&tx, 8);
        owner.settle_durable(
            staged[0].token,
            Ok(purgatory_persistence::DurableCommandResult {
                revisions: vec![(character, 2)],
                minted_item_ids: Vec::new(),
            }),
        );
        assert!(!owner.world().inventory_contains(actor, item));
        assert!(owner.bindings.get(&id).unwrap().inventory_sync_pending);
        let _ = drain_interact(&mut rx);
        owner.simulate_tick(tick_dt());
        let messages = drain_interact(&mut rx);
        let snapshot = latest_inventory(&messages).expect("committed resync");
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.item_instance_id != item)
        );
    }

    #[test]
    fn c2_other_connection_does_not_receive_private_inventory() {
        let mut owner = GameplayOwner::new();
        let first = ConnectionId::from_raw(209);
        let second = ConnectionId::from_raw(210);
        let mut first_rx = attach_interact(&mut owner, first, 8);
        let mut second_rx = attach_interact(&mut owner, second, 8);
        let _ = recv_inventory(&mut first_rx);
        let _ = recv_inventory(&mut second_rx);
        let actor = owner.entity_of(first).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Drop {
            connection_id: first,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let _ = recv_item(&mut first_rx);
        let snapshot = recv_inventory(&mut first_rx);
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.item_instance_id != item)
        );
        assert!(second_rx.try_recv().is_err());
    }

    #[test]
    fn c2_reconnect_does_not_reuse_previous_session_channel() {
        let mut owner = GameplayOwner::new();
        let first = ConnectionId::from_raw(211);
        let mut first_rx = attach_interact(&mut owner, first, 8);
        let _ = recv_inventory(&mut first_rx);
        let actor = owner.entity_of(first).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner
            .bindings
            .get_mut(&first)
            .unwrap()
            .inventory_sync_pending = true;
        owner.detach(first);
        let second = ConnectionId::from_raw(212);
        let mut second_rx = attach_interact(&mut owner, second, 8);
        let snapshot = recv_inventory(&mut second_rx);
        assert!(
            snapshot
                .entries
                .iter()
                .all(|entry| entry.item_instance_id != item)
        );
        owner.simulate_tick(tick_dt());
        assert!(first_rx.try_recv().is_err());
        assert!(drain_interact(&mut second_rx).is_empty());
        assert!(!owner.bindings.contains_key(&first));
    }

    #[test]
    fn c2_retry_stays_bounded_while_channel_remains_full() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(213);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        fill_interact(&tx, 8);
        owner.send_inventory_snapshot(id);
        let started = std::time::Instant::now();
        for _ in 0..4 {
            owner.simulate_tick(tick_dt());
            assert!(owner.bindings.get(&id).unwrap().inventory_sync_pending);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(1));
        assert_eq!(drain_interact(&mut rx).len(), 8);
    }

    #[test]
    fn c2_unknown_durable_outcome_does_not_publish_inventory() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(214);
        let mut rx = attach_interact(&mut owner, id, 8);
        let _ = recv_inventory(&mut rx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        let character = CharacterId::from_raw(214);
        owner.lease_for_test(id, character, 1, "dev.local", 1, &[item]);
        owner.apply_input(InputUpdate::Drop {
            connection_id: id,
            request: DropRequest {
                seq: 1,
                item_instance_id: item,
            },
        });
        let staged = owner.take_durable_commits();
        owner.settle_durable(
            staged[0].token,
            Err(purgatory_persistence::PersistError::Storage {
                reason: "commit outcome unknown".into(),
            }),
        );
        assert!(rx.try_recv().is_err());
        assert!(owner.world().inventory_contains(actor, item));
        assert!(owner.bindings.get(&id).unwrap().commit_uncertain);
        let retry = owner.durable_retry(staged[0].token).expect("frozen retry");
        assert_eq!(retry.command.key, staged[0].command.key);
    }

    #[test]
    fn equip_creates_domain_and_duplicate_seq_does_not_redirty() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world().equipment_of(actor).is_none());
        let item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: item,
            },
        });
        assert_eq!(
            recv_equipment(&mut rx),
            ServerEquipment::Accepted { seq: 1 }
        );
        assert_eq!(
            owner.world().equipment_slot(actor, EquipmentSlot::Weapon),
            Some(debug_sword())
        );
        let snapshot = recv_inventory(&mut rx);
        assert!(
            !snapshot
                .entries
                .iter()
                .any(|entry| entry.item_instance_id == item),
            "equipped item must not remain in inventory snapshot"
        );
        let _ = owner.world_mut().consume_dirty(actor);
        let revs = owner.world().domain_revs_of(actor).unwrap().equipment;
        let duplicate_item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: duplicate_item,
            },
        });
        assert_eq!(
            recv_equipment(&mut rx),
            ServerEquipment::Accepted { seq: 1 }
        );
        assert!(rx.try_recv().is_err(), "duplicate must not send a snapshot");
        assert!(!owner.world().dirty_of(actor).unwrap().equipment);
        assert_eq!(owner.world().domain_revs_of(actor).unwrap().equipment, revs);
    }

    #[test]
    fn last_unequip_keeps_empty_domain() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: item,
            },
        });
        let _ = recv_equipment(&mut rx);
        let _ = recv_inventory(&mut rx);
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 2,
                slot: EquipmentSlot::Weapon as u8,
            },
        });
        assert_eq!(
            recv_equipment(&mut rx),
            ServerEquipment::Accepted { seq: 2 }
        );
        let snapshot = recv_inventory(&mut rx);
        assert!(
            snapshot
                .entries
                .iter()
                .any(|entry| entry.item_instance_id == item),
            "unequipped item must return to inventory snapshot"
        );
        let state = owner.world().equipment_of(actor).expect("domain remains");
        assert!(state.is_empty());
    }

    #[test]
    fn stale_and_gap_seq_rejected_without_mutation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 0,
                slot: EquipmentSlot::Weapon as u8,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Rejected {
                seq: 0,
                reason: EquipmentRejectReason::InvalidRequest,
            } => {}
            other => panic!("first seq 0 must be InvalidRequest, got {other:?}"),
        }
        let item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: item,
            },
        });
        let _ = recv_equipment(&mut rx);
        let _ = recv_inventory(&mut rx);
        let duplicate_item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: duplicate_item,
            },
        });
        let _ = recv_equipment(&mut rx);
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 0,
                slot: EquipmentSlot::Weapon as u8,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Rejected {
                seq: 0,
                reason: EquipmentRejectReason::StaleRequest,
            } => {}
            other => panic!("seq 0 after last=1 must be StaleRequest, got {other:?}"),
        }
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 4,
                slot: EquipmentSlot::Weapon as u8,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Rejected {
                reason: EquipmentRejectReason::InvalidRequest,
                ..
            } => {}
            other => panic!("gap must be InvalidRequest, got {other:?}"),
        }
        let replacement_item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 2,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: replacement_item,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Accepted { seq: 2 } => {}
            other => panic!("seq 2 same-value Equip must Accept, got {other:?}"),
        }
        let _ = recv_inventory(&mut rx);
        owner.apply_input(InputUpdate::Unequip {
            connection_id: id,
            request: UnequipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Rejected {
                reason: EquipmentRejectReason::StaleRequest,
                ..
            } => {}
            other => panic!("seq 1 after last=2 must be StaleRequest, got {other:?}"),
        }
        assert_eq!(
            owner.world().equipment_slot(actor, EquipmentSlot::Weapon),
            Some(debug_sword()),
            "stale/gap must not mutate"
        );
    }

    #[test]
    fn wrong_slot_and_unknown_content_rejected() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let wrong_slot_item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Headwear as u8,
                item_instance_id: wrong_slot_item,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Rejected {
                reason: EquipmentRejectReason::SlotMismatch,
                ..
            } => {}
            other => panic!("expected SlotMismatch, got {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "rejection must not send a snapshot");
        assert!(owner.world().equipment_of(actor).is_none());
        let unknown_item = owned_item(&mut owner, actor, ContentId::from_token(1));
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 2,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: unknown_item,
            },
        });
        match recv_equipment(&mut rx) {
            ServerEquipment::Rejected {
                reason: EquipmentRejectReason::UnknownContent,
                ..
            } => {}
            other => panic!("expected UnknownContent, got {other:?}"),
        }
        assert!(rx.try_recv().is_err(), "rejection must not send a snapshot");
        assert!(owner.world().equipment_of(actor).is_none());
    }

    #[test]
    fn repeated_same_equip_accepts_without_second_mutation() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 1,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: item,
            },
        });
        let _ = recv_equipment(&mut rx);
        let _ = recv_inventory(&mut rx);
        let _ = owner.world_mut().consume_dirty(actor);
        let revs = owner.world().domain_revs_of(actor).unwrap();
        let replacement_item = owned_debug_sword(&mut owner, actor);
        owner.apply_input(InputUpdate::Equip {
            connection_id: id,
            request: EquipRequest {
                seq: 2,
                slot: EquipmentSlot::Weapon as u8,
                item_instance_id: replacement_item,
            },
        });
        assert_eq!(
            recv_equipment(&mut rx),
            ServerEquipment::Accepted { seq: 2 }
        );
        let _ = recv_inventory(&mut rx);
        assert!(!owner.world().dirty_of(actor).unwrap().equipment);
        let after = owner.world().domain_revs_of(actor).unwrap();
        assert_eq!(after.equipment, revs.equipment);
        assert_eq!(after.transform, revs.transform);
        assert_eq!(after.health, revs.health);
    }

    fn basic_strike_id() -> ContentId {
        live_basic_strike_id()
    }

    fn dash_id() -> ContentId {
        live_dash_id()
    }

    fn recv_ability(rx: &mut tokio::sync::mpsc::Receiver<ServerControl>) -> ServerAbility {
        loop {
            match rx.try_recv().expect("ability result") {
                ServerControl::Ability(event) => return event,
                ServerControl::PresentationOneShot(_) => continue,
                other => panic!("expected Ability, got {other:?}"),
            }
        }
    }

    fn activate_strike(
        owner: &mut GameplayOwner,
        id: ConnectionId,
        seq: u32,
        selected: Option<WireEntityId>,
    ) {
        let input_sequence = owner.last_received(id).unwrap_or(0).saturating_add(1);
        owner.apply_input(command_update(
            id,
            cmd(input_sequence, MoveAxis::Neutral, false, false),
        ));
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq,
                input_epoch: 0,
                input_sequence,
                ability_id: basic_strike_id(),
                selected,
            },
        });
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
    }

    fn tick_ability(owner: &mut GameplayOwner, n: u32) {
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        for _ in 0..n {
            owner.simulate_tick(dt);
        }
    }

    fn health_snapshot(owner: &GameplayOwner) -> Vec<(u32, u32, f32)> {
        let mut rows: Vec<_> = owner
            .world()
            .iter()
            .filter_map(|eid| {
                owner
                    .world()
                    .health_of(eid)
                    .map(|h| (eid.index(), eid.generation(), h.current))
            })
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)));
        rows
    }

    #[test]
    fn live_player_has_health_and_basic_strike_grant() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        owner.apply_input(InputUpdate::DevSpawnMonster {
            connection_id: id,
            monster_content_id: MONSTER_MOSS_CRAB,
        });
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world().health_of(actor).is_some());
        assert!(owner.world().ability_granted(actor, basic_strike_id()));
        assert!(!owner.world().ability_granted(actor, dash_id()));
        let creature = *owner
            .dev_spawned_monsters
            .last()
            .expect("DEV-spawned Moss Crab");
        assert_eq!(
            owner.world().content_id_of(creature),
            Some(MONSTER_MOSS_CRAB)
        );
        let definition = owner
            .registry
            .monster_by_id(MONSTER_MOSS_CRAB)
            .expect("Moss Crab definition");
        assert_eq!(
            owner.world().health_of(creature),
            Some(Health::full(definition.health_max))
        );
        assert_eq!(
            owner
                .world()
                .npc_of(creature)
                .unwrap()
                .runtime_config
                .movement_speed,
            definition.movement_speed
        );
        assert!(!owner.world().ability_granted(creature, basic_strike_id()));
    }

    #[test]
    fn basic_attack_resolves_to_weapon_override_and_back_to_punch() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();

        activate_strike(&mut owner, id, 1, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        assert_eq!(
            owner.world().active_action(actor).unwrap().kind,
            ActionKind::Ability {
                id: basic_strike_id()
            }
        );
        tick_ability(&mut owner, 16);

        let sword = owned_debug_sword(&mut owner, actor);
        owner
            .world_mut()
            .equip_item(actor, sword, EquipmentSlot::Weapon)
            .expect("equip practice sword");
        assert!(
            owner
                .world()
                .ability_granted(actor, purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE)
        );

        activate_strike(&mut owner, id, 2, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 2 });
        assert_eq!(
            owner.world().active_action(actor).unwrap().kind,
            ActionKind::Ability {
                id: purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE
            }
        );
        tick_ability(&mut owner, 16);

        owner
            .world_mut()
            .unequip_item(actor, EquipmentSlot::Weapon)
            .expect("unequip practice sword");
        activate_strike(&mut owner, id, 3, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 3 });
        assert_eq!(
            owner.world().active_action(actor).unwrap().kind,
            ActionKind::Ability {
                id: basic_strike_id()
            }
        );
    }

    #[test]
    fn invalid_weapon_basic_attack_mapping_rejects_without_punch_fallback() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().set_equipment_slot(
            actor,
            EquipmentSlot::Weapon,
            Some(purgatory_common::ITEM_TUNIC),
        ));

        activate_strike(&mut owner, id, 1, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 1,
                reason: AbilityCommandReject::UnknownAbility,
            }
        );
        assert!(
            owner.world().active_action(actor).is_none(),
            "broken weapon mapping must not fall back to Punch"
        );
    }

    #[test]
    fn learned_dash_grant_refreshes_owner_private_baseline_once() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);

        assert!(owner.grant_player_ability(id, dash_id()));
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world().ability_granted(actor, dash_id()));
        let mut abilities = vec![basic_strike_id(), dash_id()];
        abilities.sort_unstable_by_key(|ability| ability.token());
        assert_eq!(
            rx.try_recv().expect("grant baseline"),
            ServerControl::AbilityGrants(ServerAbilityGrants { abilities })
        );

        assert!(!owner.grant_player_ability(id, dash_id()));
        assert!(rx.try_recv().is_err(), "duplicate grant emits no baseline");
    }

    #[test]
    fn live_creature_contact_damage_is_independent_of_aggro() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        owner.apply_input(InputUpdate::DevSpawnMonster {
            connection_id: connection,
            monster_content_id: MONSTER_MOSS_CRAB,
        });
        let player = owner.entity_of(connection).unwrap();
        let creature = *owner
            .dev_spawned_monsters
            .last()
            .expect("DEV-spawned creature");
        let creature_x = owner.world().transform_of(creature).unwrap().position[0];
        assert!(owner.set_player_x(connection, creature_x - 0.5));

        for _ in 0..4 {
            owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        }
        assert_eq!(owner.world().npc_of(creature).unwrap().target, None);
        assert_eq!(
            owner.world().health_of(player).unwrap().current,
            PLAYER_HEALTH_MAX - 1.0
        );

        activate_strike(&mut owner, connection, 1, None);
        tick_ability(&mut owner, 4);
        assert_eq!(owner.world().npc_of(creature).unwrap().target, Some(player));
        assert!(!owner.world().ability_granted(creature, basic_strike_id()));
    }

    #[test]
    fn normal_session_pve_encounter_completes_both_directions_and_respawns() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        owner.apply_input(InputUpdate::DevSpawnMonster {
            connection_id: connection,
            monster_content_id: MONSTER_MOSS_CRAB,
        });
        let player = owner.entity_of(connection).expect("player");
        let creature = *owner
            .dev_spawned_monsters
            .last()
            .expect("live DEV combat creature");
        let creature_x = owner.world().transform_of(creature).unwrap().position[0];
        assert!(owner.set_player_x(connection, creature_x - 1.0));

        // Player -> creature: use the normal network ability command path until
        // the authoritative NPC death lifecycle is entered.
        if let Some(mut npc) = owner.world().npc_of(creature) {
            npc.active = false;
            assert!(owner.world_mut().set_npc(creature, npc));
        }
        for seq in 1..=4 {
            activate_strike(&mut owner, connection, seq, None);
            tick_ability(&mut owner, 16);
        }
        assert_eq!(owner.world().health_of(creature).unwrap().current, 0.0);
        assert!(owner.world().npc_of(creature).unwrap().dead_pending);

        // The dead creature leaves, then the existing scheduled spawn path
        // creates a fresh runtime entity at its authored home.
        for _ in 0..32 {
            owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        }
        let respawned = owner
            .world()
            .iter()
            .find(|&entity| {
                entity != creature
                    && owner.world().content_id_of(entity) == Some(MONSTER_MOSS_CRAB)
                    && owner.world().npc_of(entity).is_some()
            })
            .expect("respawned authored creature");
        assert_ne!(respawned, creature);
        assert_eq!(
            owner.world().content_id_of(respawned),
            Some(MONSTER_MOSS_CRAB),
            "scheduled respawn must preserve authored monster identity"
        );
        let health_max = owner
            .registry
            .monster_by_id(MONSTER_MOSS_CRAB)
            .expect("Moss Crab definition")
            .health_max;
        assert_eq!(
            owner.world().health_of(respawned).unwrap().current,
            health_max
        );

        // Creature -> player: proximity alone is passive. The player first
        // damages the respawned monster, which establishes authoritative aggro.
        let respawned_x = owner.world().transform_of(respawned).unwrap().position[0];
        assert!(owner.set_player_x(connection, respawned_x - 1.0));
        assert!(owner.world_mut().set_health(
            player,
            purgatory_simulation::Health {
                current: 5.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));
        activate_strike(&mut owner, connection, 5, None);
        tick_ability(&mut owner, 4);
        assert_eq!(
            owner.world().npc_of(respawned).unwrap().target,
            Some(player)
        );
        for _ in 0..=400 {
            owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
            if owner.world().health_of(player).unwrap().is_dead() {
                break;
            }
        }
        assert!(owner.world().health_of(player).unwrap().is_dead());
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert!(owner.world().health_of(player).unwrap().is_dead());
        owner.handle_respawn(connection);
        assert_eq!(
            owner.world().health_of(player).unwrap().current,
            purgatory_simulation::Health::respawn_current(PLAYER_HEALTH_MAX)
        );
        assert!(owner.world().health_of(player).unwrap().is_alive());
    }

    #[test]
    fn ability_empty_swing_accepts_and_does_not_change_health() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let before = health_snapshot(&owner);
        activate_strike(&mut owner, id, 1, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        let live = owner.world().active_action(actor).expect("ability started");
        assert_eq!(
            live.kind,
            ActionKind::Ability {
                id: basic_strike_id()
            }
        );
        assert_eq!(live.phase, ActionPhase::Windup);
        tick_ability(&mut owner, 12);
        assert_eq!(health_snapshot(&owner), before);
        assert!(owner.world().active_action(actor).is_none());
    }

    #[test]
    fn ability_forward_query_damages_nearby_combatant() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let pos = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let dummy = owner
            .world_mut()
            .spawn(
                RuntimeSpawnRequest::transient_at(address)
                    .with_transform(Transform::from_position([pos[0] + 1.0, pos[1]]))
                    .with_health(Health::full(10.0))
                    .visible(),
            )
            .expect("dummy");
        activate_strike(&mut owner, id, 1, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        tick_ability(&mut owner, 8);
        assert!((owner.world().health_of(dummy).unwrap().current - 5.0).abs() < 1e-5);
        assert_eq!(
            owner.world().health_of(actor).unwrap().current,
            PLAYER_HEALTH_MAX
        );
    }

    #[test]
    fn ability_seq_gap_stale_and_drop_keep_one_cached_result_across_100_strikes() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        let pos = owner.world().transform_of(actor).unwrap().position;
        let address = owner.world().address_of(actor).unwrap();
        let dummy = owner
            .world_mut()
            .spawn(
                RuntimeSpawnRequest::transient_at(address)
                    .with_transform(Transform::from_position([pos[0] + 1.0, pos[1]]))
                    .with_health(Health::full(1_000.0))
                    .visible(),
            )
            .expect("dummy");

        let cached = |owner: &GameplayOwner| {
            let binding = owner.bindings.get(&id).unwrap();
            (binding.last_ability_seq, binding.last_ability_result)
        };
        let health = |owner: &GameplayOwner| owner.world().health_of(dummy).unwrap().current;

        for seq in 1..=4 {
            activate_strike(&mut owner, id, seq, None);
            assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq });
            tick_ability(&mut owner, 16);
            assert_eq!(
                cached(&owner),
                (Some(seq), Some(ServerAbility::Accepted { seq }))
            );
        }
        let health_after_four = health(&owner);
        assert!((health_after_four - 980.0).abs() < 1e-3);

        activate_strike(&mut owner, id, 7, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 7,
                reason: AbilityCommandReject::InvalidRequest,
            }
        );
        assert_eq!(
            cached(&owner),
            (Some(4), Some(ServerAbility::Accepted { seq: 4 }))
        );
        assert!((health(&owner) - health_after_four).abs() < 1e-3);

        activate_strike(&mut owner, id, 2, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 2,
                reason: AbilityCommandReject::StaleRequest,
            }
        );
        assert_eq!(
            cached(&owner),
            (Some(4), Some(ServerAbility::Accepted { seq: 4 }))
        );

        activate_strike(&mut owner, id, 4, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 4 });
        assert!((health(&owner) - health_after_four).abs() < 1e-3);

        owner.apply_input(InputUpdate::AbilityActivateDropped {
            connection_id: id,
            seq: 9,
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 9,
                reason: AbilityCommandReject::InvalidRequest,
            }
        );
        assert_eq!(
            cached(&owner),
            (Some(4), Some(ServerAbility::Accepted { seq: 4 }))
        );

        owner.apply_input(InputUpdate::AbilityActivateDropped {
            connection_id: id,
            seq: 4,
        });
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 4 });
        assert_eq!(
            cached(&owner),
            (Some(4), Some(ServerAbility::Accepted { seq: 4 }))
        );

        // Client walk: 7 was a gap, so the next probes are 6 then 5.
        activate_strike(&mut owner, id, 6, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 6,
                reason: AbilityCommandReject::InvalidRequest,
            }
        );
        assert_eq!(
            cached(&owner),
            (Some(4), Some(ServerAbility::Accepted { seq: 4 }))
        );
        activate_strike(&mut owner, id, 5, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 5 });
        tick_ability(&mut owner, 16);
        assert!((health(&owner) - (health_after_four - 5.0)).abs() < 1e-3);

        owner.apply_input(InputUpdate::AbilityActivateDropped {
            connection_id: id,
            seq: 6,
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 6,
                reason: AbilityCommandReject::Busy,
            }
        );
        assert_eq!(
            cached(&owner),
            (
                Some(6),
                Some(ServerAbility::Rejected {
                    seq: 6,
                    reason: AbilityCommandReject::Busy,
                })
            )
        );
        let health_after_drop = health(&owner);

        let mut accepts = 0_u32;
        for seq in 7..=106 {
            // Map contact can kill the actor during a long run. Restore health
            // first so each iteration is a legal activation, not an ActorDead reject.
            assert!(owner.world_mut().set_health(
                actor,
                Health {
                    current: PLAYER_HEALTH_MAX,
                    max: PLAYER_HEALTH_MAX,
                },
            ));
            activate_strike(&mut owner, id, seq, None);
            assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq });
            tick_ability(&mut owner, 16);
            while rx.try_recv().is_ok() {}
            accepts = accepts.saturating_add(1);
            assert_eq!(
                cached(&owner),
                (Some(seq), Some(ServerAbility::Accepted { seq }))
            );
        }
        assert_eq!(accepts, 100);
        let health_after_run = health(&owner);
        assert!(health_after_run < health_after_drop);

        activate_strike(&mut owner, id, 106, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 106 });
        assert!((health(&owner) - health_after_run).abs() < 1e-3);
        assert_eq!(
            cached(&owner),
            (Some(106), Some(ServerAbility::Accepted { seq: 106 }))
        );

        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));
        activate_strike(&mut owner, id, 107, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 107,
                reason: AbilityCommandReject::ActorDead,
            }
        );
        assert_eq!(
            cached(&owner),
            (
                Some(107),
                Some(ServerAbility::Rejected {
                    seq: 107,
                    reason: AbilityCommandReject::ActorDead,
                })
            )
        );
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: PLAYER_HEALTH_MAX,
                max: PLAYER_HEALTH_MAX,
            },
        ));
        activate_strike(&mut owner, id, 108, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 108 });
        assert_eq!(
            cached(&owner),
            (Some(108), Some(ServerAbility::Accepted { seq: 108 }))
        );
    }

    #[test]
    fn dash_waits_for_its_input_anchor_and_uses_same_tick_direction() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().grant_ability(actor, dash_id()));
        let start_x = owner.world().transform_of(actor).unwrap().position[0];

        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, true, false)));
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 1,
                input_epoch: 0,
                input_sequence: 1,
                ability_id: dash_id(),
                selected: None,
            },
        });
        assert!(owner.world().active_action(actor).is_none());
        assert!(
            rx.try_recv().is_err(),
            "result waits for authoritative input step"
        );

        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        let dash = owner.world().player_dash_of(actor).expect("Dash active");
        assert_eq!(dash.direction, 1);
        assert_eq!(dash.remaining_ticks, 4);
        let body = owner.world().player_body_of(actor).unwrap();
        assert!(body.position[0] > start_x);
        assert_eq!(body.velocity[1], 0.0, "same-tick jump is ignored by Dash");
    }

    #[test]
    fn dash_spam_does_not_queue_while_pending_or_active() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().grant_ability(actor, dash_id()));

        let request = |seq, input_sequence| AbilityActivateRequest {
            seq,
            input_epoch: 0,
            input_sequence,
            ability_id: dash_id(),
            selected: None,
        };

        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: request(1, 1),
        });
        assert!(
            rx.try_recv().is_err(),
            "first Dash waits for its input boundary"
        );

        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: request(2, 1),
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 2,
                reason: AbilityCommandReject::Busy,
            },
            "same ability must not stack in pending_abilities"
        );

        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 3,
                input_epoch: 0,
                input_sequence: 1,
                ability_id: basic_strike_id(),
                selected: None,
            },
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 3,
                reason: AbilityCommandReject::Busy,
            },
            "pending Dash must lock other ability activation before its boundary"
        );

        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        assert!(owner.world().player_dash_of(actor).is_some());

        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: request(4, 2),
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 4,
                reason: AbilityCommandReject::Busy,
            },
            "Dash reactivation must be swallowed while Dash action/movement is active"
        );
    }

    #[test]
    fn ability_input_anchor_accepts_next_input_then_executes_on_boundary() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().grant_ability(actor, dash_id()));

        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 1,
                input_epoch: 0,
                input_sequence: 1,
                ability_id: dash_id(),
                selected: None,
            },
        });
        assert!(
            rx.try_recv().is_err(),
            "request must wait for its input boundary"
        );
        assert!(owner.world().player_dash_of(actor).is_none());

        owner.apply_input(command_update(id, cmd(1, MoveAxis::Right, false, false)));
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());

        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        let dash = owner.world().player_dash_of(actor).expect("Dash active");
        assert_eq!(dash.direction, 1);
        assert_eq!(dash.remaining_ticks, 4);
    }

    #[test]
    fn ability_input_anchor_rejects_future_and_already_acknowledged_steps() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);

        owner.apply_input(command_update(id, cmd(1, MoveAxis::Neutral, false, false)));
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 1,
                input_epoch: 0,
                input_sequence: 1,
                ability_id: basic_strike_id(),
                selected: None,
            },
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 1,
                reason: AbilityCommandReject::StaleInputAnchor,
            }
        );

        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 2,
                input_epoch: 0,
                input_sequence: 3,
                ability_id: basic_strike_id(),
                selected: None,
            },
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 2,
                reason: AbilityCommandReject::InvalidInputAnchor,
            }
        );
    }

    #[test]
    fn ability_rejects_unknown_ungranted_duplicate_stale_dead_busy_cooldown() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();

        owner.apply_input(command_update(id, cmd(1, MoveAxis::Neutral, false, false)));
        owner.apply_input(InputUpdate::AbilityActivate {
            connection_id: id,
            request: AbilityActivateRequest {
                seq: 1,
                input_epoch: 0,
                input_sequence: 1,
                ability_id: ContentId::from_authored("skill.does.not.exist").unwrap(),
                selected: None,
            },
        });
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 1,
                reason: AbilityCommandReject::UnknownAbility,
            }
        );
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        assert!(owner.world().active_action(actor).is_none());

        owner.world_mut().revoke_ability(actor, basic_strike_id());
        activate_strike(&mut owner, id, 2, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 2,
                reason: AbilityCommandReject::NotGranted,
            }
        );
        assert!(owner.world_mut().grant_ability(actor, basic_strike_id()));

        activate_strike(&mut owner, id, 3, Some(wire_id(actor)));
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 3,
                reason: AbilityCommandReject::InvalidActivation,
            }
        );

        activate_strike(&mut owner, id, 4, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 4 });
        activate_strike(&mut owner, id, 4, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Accepted { seq: 4 },
            "duplicate seq replays last result without a second start"
        );

        activate_strike(&mut owner, id, 5, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 5,
                reason: AbilityCommandReject::OnCooldown,
            }
        );

        activate_strike(&mut owner, id, 4, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 4,
                reason: AbilityCommandReject::StaleRequest,
            }
        );

        tick_ability(&mut owner, 16);
        assert!(owner.world().active_action(actor).is_none());
        assert!(owner.world_mut().apply_damage(actor, PLAYER_HEALTH_MAX));
        activate_strike(&mut owner, id, 6, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 6,
                reason: AbilityCommandReject::ActorDead,
            }
        );
        assert!(owner.world().active_action(actor).is_none());
    }

    #[test]
    fn ability_busy_uses_request_ability_not_a_network_path() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        owner
            .world_mut()
            .try_start_action(
                actor,
                ActionKind::Test { token: 1 },
                ActionGateContext::in_world(),
            )
            .expect("occupy exclusive action");
        activate_strike(&mut owner, id, 1, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 1,
                reason: AbilityCommandReject::Busy,
            }
        );
        let live = owner.world().active_action(actor).unwrap();
        assert_eq!(live.kind, ActionKind::Test { token: 1 });
    }

    #[test]
    fn ability_activate_broadcasts_attack_oneshot() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        activate_strike(&mut owner, id, 1, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        match rx.try_recv().expect("attack oneshot") {
            ServerControl::PresentationOneShot(event) => {
                assert_eq!(event.entity, wire_id(actor));
                assert_eq!(event.kind, PresentationOneShotKind::Attack.as_u8());
                assert!(event.until_tick > 0);
            }
            other => panic!("expected PresentationOneShot, got {other:?}"),
        }
        assert_eq!(
            owner.world().presentation_oneshot_of(actor).map(|o| o.kind),
            Some(PresentationOneShotKind::Attack)
        );
    }

    #[test]
    fn ability_hit_broadcasts_hurt_to_observers() {
        let mut owner = GameplayOwner::new();
        let attacker = ConnectionId::from_raw(1);
        let victim_conn = ConnectionId::from_raw(2);
        let (tx_a, mut rx_a) = tokio::sync::mpsc::channel(16);
        let (tx_v, mut rx_v) = tokio::sync::mpsc::channel(16);
        owner.attach(attacker);
        owner.attach(victim_conn);
        owner.bindings.get_mut(&attacker).unwrap().interact = Some(tx_a);
        owner.bindings.get_mut(&victim_conn).unwrap().interact = Some(tx_v);
        let actor = owner.entity_of(attacker).unwrap();
        let victim = owner.entity_of(victim_conn).unwrap();
        let actor_pos = owner.world().transform_of(actor).unwrap().position;
        let _ = owner.world_mut().set_transform(
            victim,
            Transform::from_position([actor_pos[0] + 1.0, actor_pos[1]]),
        );
        activate_strike(&mut owner, attacker, 1, None);
        assert_eq!(recv_ability(&mut rx_a), ServerAbility::Accepted { seq: 1 });
        tick_ability(&mut owner, 8);
        let mut saw_hurt = false;
        for rx in [&mut rx_a, &mut rx_v] {
            while let Ok(msg) = rx.try_recv() {
                if let ServerControl::PresentationOneShot(event) = msg
                    && event.entity == wire_id(victim)
                    && event.kind == PresentationOneShotKind::Hurt.as_u8()
                {
                    saw_hurt = true;
                }
            }
        }
        assert!(saw_hurt, "valid hit must broadcast Hurt");
        assert!(
            (owner.world().health_of(victim).unwrap().current - (PLAYER_HEALTH_MAX - 5.0)).abs()
                < 1e-5
        );
        assert_eq!(
            owner.world().presentation_oneshot_of(actor).map(|o| o.kind),
            Some(PresentationOneShotKind::Attack)
        );
    }

    /// Review fix (Phase 1, B1): a one-shot reaches the actor and the
    /// observers that know it, not every connection on the server.
    #[test]
    fn presentation_oneshot_reaches_only_the_actor_and_its_observers() {
        let mut owner = GameplayOwner::new();
        let ids = [1, 2, 3].map(ConnectionId::from_raw);
        let mut queues = Vec::new();
        for id in ids {
            let (tx, rx) = tokio::sync::mpsc::channel(8);
            owner.attach(id);
            owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
            queues.push(rx);
        }
        let [actor, watcher, stranger] = ids.map(|id| owner.entity_of(id).unwrap());
        owner.interest_fanout.insert_known(watcher, actor);
        owner.interest_fanout.insert_known(actor, stranger);
        for rx in &mut queues {
            while rx.try_recv().is_ok() {}
        }
        let event = ServerControl::PresentationOneShot(ServerPresentationOneShot {
            entity: wire_id(actor),
            kind: PresentationOneShotKind::Hurt.as_u8(),
            until_tick: 9,
        });
        owner.broadcast_presentation_oneshot(actor, event);
        let got: Vec<usize> = queues
            .iter_mut()
            .map(|rx| {
                std::iter::from_fn(|| rx.try_recv().ok())
                    .filter(|m| matches!(m, ServerControl::PresentationOneShot(_)))
                    .count()
            })
            .collect();
        assert_eq!(got, vec![1, 1, 0], "actor, watcher, stranger");
    }

    /// Review fix (Phase 2 review): a one-shot started in the tick the actor
    /// appears somewhere new used to be filtered out, because the observer
    /// did not know the actor yet when the one-shot fanned out, and the Enter
    /// record carries no one-shot. Reproduced at owner level: no known-set
    /// edge is seeded; the observer learns the actor through replication.
    #[test]
    fn respawn_recovery_reaches_an_observer_at_the_new_place_on_enter() {
        let mut owner = GameplayOwner::new();
        let observer = ConnectionId::from_raw(1);
        let dead = ConnectionId::from_raw(2);
        let (tx_observer, mut rx_observer) = tokio::sync::mpsc::channel(16);
        let (tx_dead, mut rx_dead) = tokio::sync::mpsc::channel(16);
        owner.attach(observer);
        owner.attach(dead);
        owner.bindings.get_mut(&observer).unwrap().interact = Some(tx_observer);
        owner.bindings.get_mut(&dead).unwrap().interact = Some(tx_dead);
        let pipe = bind_pipe(&mut owner, observer);
        bind_pipe(&mut owner, dead);
        let actor = owner.entity_of(dead).unwrap();
        let wire = wire_id(actor);

        // Both share a place at first. The player who will respawn then
        // leaves for channel 1, so the observer drops it.
        let dt = purgatory_simulation::TICK_DURATION.as_secs_f32();
        let mut view = ReplicaView::new();
        owner.simulate_tick(dt);
        drain(&pipe, &mut view);
        assert!(view.entities.contains_key(&wire));
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: dead,
            channel: 1,
        });
        expire_input_gate(&mut owner);
        drain(&pipe, &mut view);
        assert!(
            !view.entities.contains_key(&wire),
            "the setup needs the observer not to know the actor"
        );
        assert!(
            !owner
                .interest_fanout
                .knows(owner.entity_of(observer).unwrap(), actor)
        );
        for rx in [&mut rx_observer, &mut rx_dead] {
            while rx.try_recv().is_ok() {}
        }

        // Respawn starts the recovery one-shot, and the run of runtime events
        // fans out while the observer still does not know the actor.
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));
        owner.handle_respawn(dead);
        assert_eq!(
            owner.world().presentation_oneshot_of(actor).map(|o| o.kind),
            Some(PresentationOneShotKind::RespawnRecovery),
        );
        owner.fanout_presentation_runtime_events();
        let recoveries = |rx: &mut tokio::sync::mpsc::Receiver<ServerControl>| {
            std::iter::from_fn(|| rx.try_recv().ok())
                .filter(|m| {
                    matches!(m, ServerControl::PresentationOneShot(event)
                        if event.entity == wire
                            && event.kind == PresentationOneShotKind::RespawnRecovery.as_u8()
                            && event.until_tick > 0)
                })
                .count()
        };
        assert_eq!(recoveries(&mut rx_dead), 1, "the actor's own connection");
        assert_eq!(recoveries(&mut rx_observer), 0, "not known yet");

        // The actor appears at the observer's place.
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: dead,
            channel: 0,
        });
        owner.simulate_tick(dt);
        drain(&pipe, &mut view);
        assert!(
            view.entities.contains_key(&wire),
            "the observer learned the actor through an Enter record"
        );
        assert_eq!(recoveries(&mut rx_observer), 1, "delivered once, on Enter");
        assert_eq!(owner.oneshots_dropped(), 0);
    }

    /// A one-shot that ended before the Enter is not replayed to the
    /// observer, and a later Enter of an idle actor sends nothing.
    #[test]
    fn enter_delivers_no_oneshot_for_an_actor_without_a_live_one() {
        let mut owner = GameplayOwner::new();
        let observer = ConnectionId::from_raw(1);
        let other = ConnectionId::from_raw(2);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        owner.attach(observer);
        owner.attach(other);
        owner.bindings.get_mut(&observer).unwrap().interact = Some(tx);
        bind_pipe(&mut owner, observer);
        owner.simulate_tick(purgatory_simulation::TICK_DURATION.as_secs_f32());
        let mut oneshots = 0;
        while let Ok(msg) = rx.try_recv() {
            if matches!(msg, ServerControl::PresentationOneShot(_)) {
                oneshots += 1;
            }
        }
        assert_eq!(oneshots, 0);
    }

    /// Review fix (Phase 2 review): one-shots have their own budget in the
    /// interact channel, so a burst cannot displace a pickup, inventory or
    /// other result the client waits for.
    #[test]
    fn a_burst_of_oneshots_cannot_displace_a_pickup_result() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        let actor = owner.entity_of(id).unwrap();
        while rx.try_recv().is_ok() {}
        let event = ServerControl::PresentationOneShot(ServerPresentationOneShot {
            entity: wire_id(actor),
            kind: PresentationOneShotKind::Hurt.as_u8(),
            until_tick: 9,
        });
        for _ in 0..100 {
            owner.broadcast_presentation_oneshot(actor, event.clone());
        }
        assert_eq!(owner.oneshots_dropped(), 100 - ONESHOT_QUEUE_BUDGET as u64);

        owner.send_item_result(
            id,
            ServerItem::PickupAccepted {
                seq: 7,
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(1),
                slot: 0,
            },
        );
        owner.send_inventory_snapshot(id);
        let mut oneshots = 0;
        let mut pickup = false;
        let mut inventory = false;
        while let Ok(msg) = rx.try_recv() {
            match msg {
                ServerControl::PresentationOneShot(_) => oneshots += 1,
                ServerControl::Item(ServerItem::PickupAccepted { seq: 7, .. }) => pickup = true,
                ServerControl::Inventory(_) => inventory = true,
                other => panic!("unexpected {other:?}"),
            }
        }
        assert!(pickup, "the pickup result must arrive");
        assert!(inventory, "the inventory result must arrive");
        assert_eq!(oneshots, ONESHOT_QUEUE_BUDGET);
        assert_eq!(owner.interact_results_dropped(), 0);
    }

    /// Results are never dropped for one-shots, but the channel can still
    /// fill with results; that loss is counted, not silent.
    #[test]
    fn a_full_interact_channel_counts_the_dropped_result() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(2);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx.clone());
        while rx.try_recv().is_ok() {}
        for seq in 0..3 {
            owner.deliver_result(&tx, ServerControl::Item(ServerItem::DropAccepted { seq }));
        }
        assert_eq!(owner.interact_results_dropped(), 1);
        assert_eq!(owner.oneshots_dropped(), 0);
        // A closed channel is a leaving connection, not an overflow.
        drop(rx);
        owner.deliver_result(
            &tx,
            ServerControl::Item(ServerItem::DropAccepted { seq: 9 }),
        );
        assert_eq!(owner.interact_results_dropped(), 1);
    }

    #[test]
    fn respawn_request_restores_same_entity_and_rebases_input() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        let actor = owner.entity_of(connection).expect("actor");
        let spawn = owner.world().transform_of(actor).expect("spawn").position;
        owner.apply_input(command_update(
            connection,
            cmd(1, MoveAxis::Right, false, false),
        ));
        owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        );

        owner.handle_respawn(connection);

        assert_eq!(owner.entity_of(connection), Some(actor));
        assert_eq!(owner.world().transform_of(actor).unwrap().position, spawn);
        assert_eq!(
            owner.world().health_of(actor).unwrap().current,
            Health::respawn_current(PLAYER_HEALTH_MAX)
        );
        assert_eq!(owner.bindings[&connection].input.input_epoch, 1);
        assert_eq!(owner.bindings[&connection].input.queued_len(), 0);
        assert_eq!(
            owner
                .bindings
                .get_mut(&connection)
                .expect("binding")
                .input
                .take_for_tick(),
            PlayerInput::idle()
        );
    }

    #[test]
    fn death_discards_held_movement_before_respawn() {
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner.attach(connection);
        let actor = owner.entity_of(connection).expect("actor");
        owner.apply_input(command_update(
            connection,
            cmd(1, MoveAxis::Right, false, true),
        ));
        owner.simulate_tick(1.0 / 60.0);
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));
        owner.apply_input(command_update(
            connection,
            cmd(2, MoveAxis::Right, false, true),
        ));

        owner.simulate_tick(1.0 / 60.0);

        let continued = owner
            .bindings
            .get_mut(&connection)
            .expect("binding")
            .input
            .take_for_tick();
        assert_eq!(continued, PlayerInput::idle());
        owner.handle_respawn(connection);
        let after = owner
            .bindings
            .get_mut(&connection)
            .expect("binding")
            .input
            .take_for_tick();
        assert_eq!(after, PlayerInput::idle());
    }

    fn authored_default(owner: &GameplayOwner, authored: &str) -> [f32; 2] {
        spawn_point_position(&owner.registry, authored, "default").expect("authored default spawn")
    }

    fn assert_authored_default(owner: &GameplayOwner, actor: EntityId, authored: &str) {
        let expected = authored_default(owner, authored);
        let position = owner
            .world()
            .transform_of(actor)
            .expect("transform")
            .position;
        assert_eq!(position, expected, "{authored} authored default spawn");
        assert!(
            (position[0] - purgatory_simulation::FOOTNOTE_SPAWN_X).abs() > 0.05,
            "P0 fixture x used: {}",
            position[0]
        );
        // Compact FLOOR entry X inside development fixture placement.
        assert!(
            (position[0] - (-2.0)).abs() > 0.05,
            "FLOOR fixture x used: {}",
            position[0]
        );
    }

    fn displace_from_spawn(owner: &mut GameplayOwner, connection: ConnectionId, spawn: [f32; 2]) {
        let actor = owner.entity_of(connection).expect("actor");
        let displaced = [spawn[0] + 5.0, spawn[1] + 2.0];
        assert!(
            owner
                .world_mut()
                .set_transform(actor, Transform::from_position(displaced))
        );
        assert_ne!(owner.world().transform_of(actor).unwrap().position, spawn);
    }

    #[test]
    fn dev_reset_on_map1_lands_on_authored_default() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let spawn = authored_default(&owner, MAP1_AUTHORED);
        displace_from_spawn(&mut owner, id, spawn);
        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });
        assert_eq!(owner.entity_of(id), Some(actor));
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            owner.map_a_address().map
        );
        assert_authored_default(&owner, actor, MAP1_AUTHORED);
        let (_, player) = owner.world().get_player(actor).unwrap();
        assert_eq!(player.velocity, [0.0, 0.0]);
    }

    #[test]
    fn dev_reset_on_map2_lands_on_authored_default() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        owner
            .handle_dev_transition(id, MAP2_AUTHORED, None)
            .expect("MAP2");
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            owner.map_b_address().map
        );
        let spawn = authored_default(&owner, MAP2_AUTHORED);
        assert_ne!(spawn, authored_default(&owner, MAP1_AUTHORED));
        displace_from_spawn(&mut owner, id, spawn);
        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });
        assert_eq!(owner.entity_of(id), Some(actor));
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            owner.map_b_address().map
        );
        assert_authored_default(&owner, actor, MAP2_AUTHORED);
    }

    #[test]
    fn respawn_lands_on_current_map_authored_default() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        owner
            .handle_dev_transition(id, MAP2_AUTHORED, None)
            .expect("MAP2");
        let spawn = authored_default(&owner, MAP2_AUTHORED);
        displace_from_spawn(&mut owner, id, spawn);
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));
        let epoch = owner.bindings[&id].input.input_epoch;
        owner.handle_respawn(id);
        assert_eq!(owner.entity_of(id), Some(actor));
        assert_eq!(
            owner.world().address_of(actor).unwrap().map,
            owner.map_b_address().map
        );
        assert_authored_default(&owner, actor, MAP2_AUTHORED);
        assert_eq!(
            owner.world().health_of(actor).unwrap().current,
            Health::respawn_current(PLAYER_HEALTH_MAX)
        );
        assert_eq!(owner.bindings[&id].input.input_epoch, epoch + 1);
    }

    #[test]
    fn alive_respawn_is_no_op() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let before_pos = owner.world().transform_of(actor).unwrap().position;
        let before_health = owner.world().health_of(actor).unwrap();
        let epoch = owner.bindings[&id].input.input_epoch;

        owner.handle_respawn(id);

        assert_eq!(
            owner.world().transform_of(actor).unwrap().position,
            before_pos
        );
        assert_eq!(owner.world().health_of(actor), Some(before_health));
        assert_eq!(owner.bindings[&id].input.input_epoch, epoch);
    }

    #[test]
    fn dev_reset_restores_full_health_when_dead() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));

        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });

        assert_eq!(
            owner.world().health_of(actor),
            Some(Health::full(PLAYER_HEALTH_MAX))
        );
    }

    #[test]
    fn death_resets_ability_cooldowns_and_respawn_keeps_them_clear() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        owner.attach(id);
        owner.bindings.get_mut(&id).unwrap().interact = Some(tx);
        let actor = owner.entity_of(id).unwrap();
        activate_strike(&mut owner, id, 1, None);
        assert_eq!(recv_ability(&mut rx), ServerAbility::Accepted { seq: 1 });
        activate_strike(&mut owner, id, 2, None);
        assert_eq!(
            recv_ability(&mut rx),
            ServerAbility::Rejected {
                seq: 2,
                reason: AbilityCommandReject::OnCooldown,
            }
        );
        assert!(
            !owner
                .world()
                .ability_cooldown_ready(actor, basic_strike_id())
        );
        // Authoritative lethal damage (bypass post-strike immunity frames).
        assert!(owner.world_mut().apply_damage_with_immunity(
            None,
            actor,
            PLAYER_HEALTH_MAX,
            purgatory_simulation::DamageImmunityPolicy::Bypass,
        ));
        assert!(owner.world().health_of(actor).unwrap().is_dead());
        assert!(
            owner
                .world()
                .ability_cooldown_ready(actor, basic_strike_id()),
            "ADR-0088: death must clear ability cooldowns"
        );

        owner.handle_respawn(id);

        assert!(
            owner
                .world()
                .ability_cooldown_ready(actor, basic_strike_id()),
            "respawn must not restore pre-death cooldowns"
        );
    }

    #[test]
    fn reset_and_respawn_without_default_spawn_preserve_state() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let map = owner.registry.map("map.map3").expect("MAP3");
        assert!(
            map.spawn_points.iter().all(|spawn| spawn.id != "default"),
            "MAP3 must not grow a default spawn"
        );
        let map_id = owner.registry.map_id(map.content_id).expect("MAP3 id");
        let address = WorldAddress::new(map_id, ChannelId::DEFAULT, InstanceId::DEFAULT);
        assert!(owner.set_entity_address(id, address));
        let preserved = [4.25, 3.5];
        assert!(
            owner
                .world_mut()
                .set_transform(actor, Transform::from_position(preserved))
        );
        assert!(owner.world_mut().set_health(
            actor,
            Health {
                current: 0.0,
                max: PLAYER_HEALTH_MAX,
            },
        ));

        owner.apply_input(InputUpdate::DevResetPlayer { connection_id: id });
        assert_eq!(
            owner.world().transform_of(actor).unwrap().position,
            preserved
        );
        assert!(owner.world().health_of(actor).unwrap().is_dead());
        assert!((preserved[0] - purgatory_simulation::FOOTNOTE_SPAWN_X).abs() > 0.05);
        assert!((preserved[0] - (-2.0)).abs() > 0.05);

        owner.handle_respawn(id);
        assert_eq!(owner.entity_of(id), Some(actor));
        assert_eq!(
            owner.world().transform_of(actor).unwrap().position,
            preserved
        );
        assert!(owner.world().health_of(actor).unwrap().is_dead());
        assert_eq!(owner.bindings[&id].input.input_epoch, 0);
    }

    #[test]
    fn same_map_channel_change_preserves_transform() {
        let mut owner = GameplayOwner::new();
        let id = ConnectionId::from_raw(1);
        owner.attach(id);
        let actor = owner.entity_of(id).unwrap();
        let spawn = authored_default(&owner, MAP1_AUTHORED);
        displace_from_spawn(&mut owner, id, spawn);
        let before = owner.world().transform_of(actor).unwrap().position;
        let map = owner.world().address_of(actor).unwrap().map;
        owner.apply_input(InputUpdate::DevSetChannel {
            connection_id: id,
            channel: 1,
        });
        let address = owner.world().address_of(actor).unwrap();
        assert_eq!(address.map, map);
        assert_eq!(address.channel, ChannelId::from_raw(1));
        assert_eq!(owner.world().transform_of(actor).unwrap().position, before);
        assert_eq!(owner.entity_of(id), Some(actor));
    }

    include!("durable_12c_tests.rs");
}

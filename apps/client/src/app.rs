//! Client application loop: platform events, simulation clock, renderer.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use purgatory_common::ContentId;
use purgatory_content::{
    ContentRegistry, LoadMode, default_content_root, geometry_plan, load_registry,
};
use purgatory_protocol::{
    InputCommand, ReplicatedKind, ReplicationFrame, ServerInteract, move_axis_from_i8,
};
use purgatory_simulation::{
    Aabb, ChannelId, INTERACT_RANGE, InstanceId, MapId, PLAYER_HALF_EXTENTS, PlatformKind,
    PlayerInput, PlayerState, SimulationClock, World, WorldAddress, in_portal_activation_zone,
};
#[cfg(feature = "dev-diagnostics")]
use purgatory_simulation::{TICK_DURATION, aoi_policy_rects};
use winit::application::ApplicationHandler;
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::ModifiersState;
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

use crate::camera_follow::{CameraCommit, CameraFollow};
#[cfg(feature = "dev-diagnostics")]
use crate::character_presentation::presentation_draw_with_assets_calib;
#[cfg(not(feature = "dev-diagnostics"))]
use crate::character_presentation::presentation_production_draw;
use crate::character_presentation::{
    CharacterPresentationSet, DialogueAnimationRequest, Facing, LocalMotion, PresentationActivity,
    PresentationEntityKey, PresentationOneShotTable, PresentationView, RemoteMotion,
    SocialNpcMotion, apply_climb_back_overlay, apply_local_dialogue_facing,
    equipment_view_from_replica, from_local_with_presentation, from_remote_with_presentation,
    from_social_npc, immunity_flash_visible, submit_character_draw,
};
use crate::choice_bubble::layout_choice_bubble_in_column;
#[cfg(feature = "dev-diagnostics")]
use crate::debug::aoi_view::{
    band_label, bind_local_player_label_pose, classify_band, compact_world_space_label,
    replica_entity_debug_rows, semantic_label, world_space_label_entries,
    world_space_labels_eligible,
};
#[cfg(feature = "dev-diagnostics")]
use crate::debug::entity_inspector::{self, WorldEntityInput};
#[cfg(feature = "dev-diagnostics")]
use crate::debug::interact_status::{InteractStatusView, note_kind_change, trail_display};
#[cfg(feature = "dev-diagnostics")]
use crate::debug::{
    CameraDiagnostics, CameraMotionDebug, CollisionHistoryEvent, DebugCommand, DebugOverlay,
    DiagnosticsDemand, DiagnosticsFrame, DiscSubject, NetworkDiagnostics, OverlayInit,
    PresentationDiagnostics, RESET_TO_SPAWN_FLASH, RemoteMotionProbe, RuntimeDiagnostics,
    WorldDiagnostics, WorldRosterDiagnostics, aoi_entity_debug_quads, append_debug_gizmos,
    camera_deadzone_quads, footnote_debug_quads, gameplay_receives_keyboard,
    gameplay_receives_pointer, has_persistent_dev_warnings, is_debug_toggle, reset_action_flash,
    reset_player_uses_replica,
};
use crate::dialogue_animation::DialogueAnimationCatalog;
use crate::dialogue_bubble_layout::{BubbleColumn, dialogue_bubble_columns};
use crate::dialogue_runtime::DialogueRuntime;
#[cfg(feature = "dev-diagnostics")]
use crate::display::collect_display_debug;
use crate::display::{
    DisplayController, SurfaceResizeAction, WindowFlush, effective_pixels_per_point,
};
use crate::frontend_ui::{FrontendUi, FrontendUiAssets, FrontendView};
use crate::input::{ActionState, IntentNet};
use crate::interp::{InterpolationBuffer, PresentationPose, interpolated_or_replica_pose};
#[cfg(feature = "dev-diagnostics")]
use crate::jitter_forensics::{CameraJitterMode, ForensicPush, ForensicTrace};
use crate::lifecycle::{ChannelAdmission, ClientLifecycle, ClientScreen};
use crate::local_presentation::{
    FrameLocalPose, LocalPresentation, compose_local_render_pose, remainder_alpha,
};
use crate::map_fade::{
    DestinationReady, MapFade, MembershipReady, ReadinessFlags, TransitionKind,
    TransitionTickEvent, pose_stable, presented_pose_seeded,
    world_interaction_cleared_for_membership,
};
#[cfg(feature = "dev-diagnostics")]
use crate::network::NetworkImpairmentConfig;
use crate::network::{ClientEndpointConfig, LoginRequest, NetworkCommand, NetworkHandle};
use crate::npc_presentation::{
    OverheadSheet, SpriteAnimationPlayer, SpriteSheet, base_activity, clip_name,
};
use crate::platform::{diagnostic_title, window_attributes};
use crate::player_ui::{
    AttributesLiveData, AttributesWindow, AttributesWindowFrame, ChannelWindow,
    ChannelWindowAction, ChannelWindowFrame, ChannelWindowLiveData, DragDestination,
    DragResolution, DragSource, EquipmentV2Assets, EquipmentWindow, EquipmentWindowFrame,
    EquipmentWindowFrameInput, GameplayHud, GameplayHudAction, GameplayHudAssets, GameplayHudFrame,
    GameplayHudLiveData, InventoryV2Assets, InventoryWindow, InventoryWindowFrame,
    InventoryWindowFrameInput, SettingsAction, SettingsLauncher, SettingsLauncherFrame,
    SettingsSessionState, SettingsV2Assets, SettingsWindow, SettingsWindowFrame, SkillEntryView,
    SkillSourceKind, SkillsLiveData, SkillsWindow, SkillsWindowFrame, UiItemIconAssets,
    resolve_drag,
};
#[cfg(feature = "dev-diagnostics")]
use crate::player_ui::{AttributesPreviewData, GameplayHudPreviewData, SkillsPreviewData};
use crate::prediction::{LocalPrediction, local_presentation_pose};
#[cfg(feature = "dev-diagnostics")]
use crate::renderer::rf_diag::{RfVertexProof, rf_probe_proof, rf_scene_quads};
use crate::renderer::{
    Camera, DrawQuad, FOOTNOTE_LOGICAL_HEIGHT, FrameStatus, MAX_QUADS, PixelViewport, Renderer,
    TextAlignment, TextBlock, TextContent, TextStyle, UiComposition, UiRect, clamp_camera_center,
    constrained_pixel_viewport, parallax_quads,
};
#[cfg(feature = "dev-diagnostics")]
use crate::renderer::{PARALLAX_FAR, PARALLAX_MID, PARALLAX_NEAR, parallax_debug_quads};
#[cfg(feature = "dev-diagnostics")]
use crate::replica::ReplicaLifecycleEvent;
use crate::replica::{FrameDecision, ReplicatedEntity, ReplicatedWorld};
use crate::speech_bubble::{SpeechBubbleSpeaker, layout_speech_bubble_in_column};
use crate::ui_controls::UiTextNav;
#[cfg(feature = "dev-diagnostics")]
use crate::ui_debug::{
    UI_DEBUG_MESSAGE_DIALOG_ID, UiDebugEvent, UiDebugWindow, u_key_toggles_ui_debug,
};
use crate::ui_dialog::{
    DialogAction, DialogButton, MessageDialog, MessageDialogFrame, MessageDialogRequest,
    MessageDialogV2Assets,
};
use crate::ui_runtime::UIRuntimeState;

const REMOTE_PLAYER_COLOR: [f32; 4] = [0.72, 0.32, 0.38, 1.0];
const COLLISION_AABB_COLOR: [f32; 4] = [1.0, 0.12, 0.12, 1.0];
const COLLISION_AABB_THICKNESS: f32 = 0.04;
/// Magenta body: distinct from cyan players, brown/green platforms, and the floor.
const INTERACTABLE_BODY_COLOR: [f32; 4] = [0.92, 0.18, 0.72, 1.0];
const INTERACTABLE_CAP_COLOR: [f32; 4] = [1.0, 0.86, 0.12, 1.0];
const PORTAL_COLOR: [f32; 4] = [0.32, 0.92, 0.78, 1.0];
const NPC_DEAD_COLOR: [f32; 4] = [0.38, 0.16, 0.18, 1.0];
const NPC_RESPAWN_COLOR: [f32; 4] = [0.25, 0.95, 0.62, 1.0];
const NPC_STATE_INDICATOR_COLOR: [f32; 4] = [1.0, 0.93, 0.35, 1.0];
const ITEM_DOUBLE_CLICK_INTERVAL: Duration = Duration::from_millis(400);
const TRANSITION_FAIL_DIALOG_ID: u64 = 13_000_500;
const CHANNEL_CHANGE_PENDING_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ItemClickTarget {
    Inventory(purgatory_common::ItemInstanceId),
    Equipped(u8),
}

fn is_item_double_click(
    previous: Option<(ItemClickTarget, Instant)>,
    target: ItemClickTarget,
    now: Instant,
) -> bool {
    previous.is_some_and(|(previous, when)| {
        previous == target && now.duration_since(when) <= ITEM_DOUBLE_CLICK_INTERVAL
    })
}

fn resolve_item_double_click(
    target: ItemClickTarget,
    inventory_equipment_slot: Option<u8>,
) -> DragResolution {
    match target {
        ItemClickTarget::Inventory(item_instance_id) => resolve_drag(
            DragSource::Inventory(item_instance_id),
            inventory_equipment_slot
                .map(DragDestination::Equipment)
                .unwrap_or(DragDestination::Inventory),
            inventory_equipment_slot,
        ),
        ItemClickTarget::Equipped(slot) => {
            resolve_drag(DragSource::Equipped(slot), DragDestination::Inventory, None)
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum DropDispatch {
    Immediate,
    AwaitConfirmation,
    Ignored,
}

fn drop_dispatch(requires_confirmation: Option<bool>, modal_active: bool) -> DropDispatch {
    if modal_active {
        DropDispatch::Ignored
    } else {
        match requires_confirmation {
            Some(true) => DropDispatch::AwaitConfirmation,
            Some(false) => DropDispatch::Immediate,
            None => DropDispatch::Ignored,
        }
    }
}

fn resolve_pending_drop(
    pending: &mut Option<purgatory_common::ItemInstanceId>,
    action: DialogAction,
) -> Option<purgatory_common::ItemInstanceId> {
    let item = pending.take();
    (action == DialogAction::Confirm).then_some(item).flatten()
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NpcVisualCue {
    Normal,
    Hurt,
    Dead,
    Respawn,
}

#[must_use]
fn npc_visual_cue(dead: bool, hurt: bool, respawning: bool) -> NpcVisualCue {
    if dead {
        NpcVisualCue::Dead
    } else if hurt {
        NpcVisualCue::Hurt
    } else if respawning {
        NpcVisualCue::Respawn
    } else {
        NpcVisualCue::Normal
    }
}
/// D5 may pass a live IPC subscriber here. D1 has no IPC consumer.
#[cfg(feature = "dev-diagnostics")]
const DIAGNOSTICS_IPC_SUBSCRIBED: bool = false;
const INTERACTABLE_HALF: [f32; 2] = [0.4, 0.7];
#[cfg(feature = "dev-diagnostics")]
const INTERP_AUTH_GIZMO_COLOR: [f32; 4] = [1.0, 0.85, 0.2, 0.55];
#[cfg(feature = "dev-diagnostics")]
const PREDICT_AUTH_GIZMO_COLOR: [f32; 4] = [0.95, 0.45, 0.15, 0.55];
#[cfg(feature = "dev-diagnostics")]
const PREDICT_POSE_GIZMO_COLOR: [f32; 4] = [0.25, 0.85, 0.55, 0.55];
const SOLID_FLOOR_COLOR: [f32; 4] = [0.22, 0.28, 0.24, 1.0];
const SOLID_PLATFORM_COLOR: [f32; 4] = [0.45, 0.32, 0.18, 1.0];
const ONEWAY_COLOR: [f32; 4] = [0.55, 0.62, 0.85, 1.0];
const MARKER_COLOR: [f32; 4] = [0.91, 0.69, 0.19, 1.0];

/// Source-map remotes/interactables/portals/NPC sprites held until FadeOut is
/// fully black. Authoritative replica may already be the destination epoch.
/// Humanoid social NPCs stay coherent via deferred CharacterPresentationSet sync.
#[derive(Clone, Debug, Default)]
struct FrozenPresentation {
    remotes: Vec<PresentationPose>,
    interactable_quads: Vec<DrawQuad>,
    portal_quads: Vec<DrawQuad>,
    npc_quads: Vec<DrawQuad>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RenderedTransitionFrame {
    observer: (u32, u32, u32),
    epoch: u32,
    local_pose: [f32; 2],
    visuals_ready: bool,
    camera_ready: bool,
    local_character_ready: bool,
}

impl RenderedTransitionFrame {
    fn matches(self, observer: (u32, u32, u32), epoch: u32, local_pose: [f32; 2]) -> bool {
        self.observer == observer
            && self.epoch == epoch
            && pose_stable(self.local_pose, local_pose)
            && self.visuals_ready
            && self.camera_ready
            && self.local_character_ready
    }
}

fn map_transition_camera_synced(
    camera: Camera,
    bounds: purgatory_simulation::WorldBounds,
    local_pose: [f32; 2],
) -> bool {
    let expected = clamp_camera_center(
        local_pose,
        camera.viewport_width,
        camera.viewport_height,
        bounds,
    );
    pose_stable(expected, camera.position)
}

pub fn run() -> Result<(), String> {
    let content_root = default_content_root();
    let registry = load_registry(&content_root, LoadMode::Shared)
        .map_err(|err| format!("PURGATORY client content invalid:\n{err}"))?;
    let dialogue_animations = DialogueAnimationCatalog::load(&content_root);
    for issue in dialogue_animations.issues() {
        eprintln!("N10_DIALOGUE animation fallback: {issue}");
    }
    let event_loop = EventLoop::new().map_err(|err| format!("event loop: {err}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let mut app = ClientApp::new(registry, dialogue_animations)?;
    event_loop
        .run_app(&mut app)
        .map_err(|err| format!("run app: {err}"))?;
    if let Some(err) = app.fatal {
        return Err(err);
    }
    Ok(())
}

struct ClientApp {
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    asset_runtime: crate::asset_runtime::AssetRuntime,
    map_presentations: crate::map_presentation::RuntimeMapPresentationCatalog,
    frontend_runtime: crate::frontend_runtime::FrontendRuntime,
    frontend_scene: crate::frontend_scene::FrontendScene,
    frontend_scene_texture: crate::renderer::SpriteTextureId,
    character_visual_pack: crate::character_assets::CharacterVisualPack,
    preview_body_fit: Option<crate::frontend_ui::PreviewBodyFit>,
    diagnostic_arm_texture: crate::renderer::SpriteTextureId,
    neutral_arm_texture: crate::renderer::SpriteTextureId,
    anatomical_arm_texture: crate::renderer::SpriteTextureId,
    sleeve_arm_texture: crate::renderer::SpriteTextureId,
    smooth_skin_texture: crate::renderer::SpriteTextureId,
    smooth_sleeve_texture: crate::renderer::SpriteTextureId,
    frontend_base_preview: crate::character_presentation::FrontendCharacterPreview,
    lobby: Option<crate::lobby_browse::LobbyBrowse>,
    #[cfg(feature = "dev-diagnostics")]
    debug: Option<DebugOverlay>,
    frontend_ui: FrontendUi,
    frontend_ui_assets: FrontendUiAssets,
    lifecycle: ClientLifecycle,
    clock: SimulationClock,
    world: World,
    actions: ActionState,
    last_input: PlayerInput,
    intent: IntentNet,
    last_instant: Instant,
    last_title_tick: u64,
    fps: f32,
    fatal: Option<String>,
    #[cfg(feature = "dev-diagnostics")]
    last_camera_motion: CameraMotionDebug,
    network: Option<NetworkHandle>,
    replica: ReplicatedWorld,
    interp: InterpolationBuffer,
    prediction: LocalPrediction,
    snapshot_malformed: u64,
    #[cfg(feature = "dev-diagnostics")]
    impairment_seed: u64,
    ui_runtime: UIRuntimeState,
    ui_item_icon_assets: UiItemIconAssets,
    inventory_v2: InventoryV2Assets,
    equipment_v2: EquipmentV2Assets,
    settings_v2: SettingsV2Assets,
    gameplay_hud_assets: GameplayHudAssets,
    message_dialog_v2: MessageDialogV2Assets,
    #[cfg(feature = "dev-diagnostics")]
    ui_debug: UiDebugWindow,
    #[cfg(feature = "dev-diagnostics")]
    ui_debug_pointer: bool,
    text_modifiers: ModifiersState,
    clipboard: crate::platform_clipboard::SystemClipboard,
    inventory_window: InventoryWindow,
    equipment_window: EquipmentWindow,
    settings_window: SettingsWindow,
    pending_channel_change: Option<(u32, Instant)>,
    /// Defer `reset_session_world` until membership FadeOut is fully black.
    pending_membership_world_reset: bool,
    /// Destination frames held until the source world is retired at full black.
    /// Applying them earlier, then clearing the replica, drops the only baseline.
    membership_held_frames: Vec<ReplicationFrame>,
    /// When the last channel-list request was sent, and whether it is unanswered.
    channel_list_sent_at: Option<Instant>,
    channel_list_inflight: bool,
    pending_basic_attack_seq: Option<u32>,
    /// Client-local Basic Strike cadence gate (ticks). Prevents control-rate
    /// floods that silently drop AbilityActivate and permanently Gap the seq.
    basic_attack_ready_at_tick: u64,
    /// One-action buffer: edge while not ready fires once when cadence opens.
    basic_attack_buffered: bool,
    pending_transition_failure: bool,
    gameplay_hud: GameplayHud,
    attributes_window: AttributesWindow,
    skills_window: SkillsWindow,
    channel_window: ChannelWindow,
    settings_launcher: SettingsLauncher,
    normal_window_order: Vec<NormalWindowKind>,
    pointer_window: Option<NormalWindowKind>,
    message_dialog: MessageDialog,
    death_respawn_ui: crate::death_respawn_ui::DeathRespawnUi,
    pending_drop: Option<purgatory_common::ItemInstanceId>,
    dialogue_runtime: DialogueRuntime,
    cursor_position: Option<[f32; 2]>,
    last_item_click: Option<(ItemClickTarget, Instant)>,
    speech_bubble_hit: Option<crate::renderer::UiRect>,
    choice_bubble_hits: Vec<crate::renderer::UiRect>,
    choice_click_edge: Option<usize>,
    bubble_click_edge: bool,
    dialogue_advance_sent_this_frame: bool,
    trace_replica_apply: bool,
    trace_scene: bool,
    trace_malformed: bool,
    last_replica_interactables: usize,
    last_interact_request: String,
    last_interact_result: String,
    #[cfg(feature = "dev-diagnostics")]
    last_interact_kind: Option<crate::ui_runtime::InteractKind>,
    #[cfg(feature = "dev-diagnostics")]
    interact_last_transition: Option<String>,
    #[cfg(feature = "dev-diagnostics")]
    interact_trail: Vec<&'static str>,
    registry: ContentRegistry,
    last_observer: Option<(u32, u32, u32)>,
    map_fade: MapFade,
    frozen_presentation: Option<FrozenPresentation>,
    last_rendered_transition_frame: Option<RenderedTransitionFrame>,
    camera_follow: CameraFollow,
    pending_camera_commit: Option<CameraCommit>,
    pending_center_on_player: bool,
    local_presentation: LocalPresentation,
    frame_local: FrameLocalPose,
    #[cfg(feature = "dev-diagnostics")]
    jitter_trace: ForensicTrace,
    reconciled_this_frame: bool,
    last_ticks_executed: u32,
    network_frames_this_frame: u32,
    #[cfg(feature = "dev-diagnostics")]
    last_jitter_mode: CameraJitterMode,
    skeleton: crate::skeleton_debug::HumanoidDebug,
    characters: CharacterPresentationSet,
    presentation_oneshots: PresentationOneShotTable,
    monster_sheets: HashMap<ContentId, SpriteSheet>,
    accept_sheet: OverheadSheet,
    turn_sheet: OverheadSheet,
    accept_player: SpriteAnimationPlayer,
    turn_player: SpriteAnimationPlayer,
    npc_players:
        HashMap<PresentationEntityKey, (SpriteAnimationPlayer, PresentationActivity, bool)>,
    /// A2 proof playback clock (not Clone; lives on App, not DebugUiState).
    #[cfg(feature = "dev-diagnostics")]
    animation_player: purgatory_animation::AnimationPlayer,
    /// One resolved animation sample `t` for the current frame.
    #[cfg(feature = "dev-diagnostics")]
    selected_animation_sample_t: f32,
    equipment_seq: u32,
    ability_seq: u32,
    pickup_seq: u32,
    drop_seq: u32,
    display: DisplayController,
    dev_login: String,
    /// Login retained while the previous frontend session is retired.
    /// Connect is sent only after that attempt's terminal event, so the
    /// live session cannot consume the command and a stale disconnect
    /// cannot clear the destination.
    pending_channel_login: Option<LoginRequest>,
    /// Ticket already issued for this Lobby entry. Retried until Welcome.
    pending_admission: Option<LoginRequest>,
    admission_tries: u8,
    admission_character: Option<purgatory_common::CharacterId>,

    #[cfg(feature = "dev-diagnostics")]
    rf_elapsed: f32,
    #[cfg(feature = "dev-diagnostics")]
    rf_ab_elapsed: f32,
    #[cfg(feature = "dev-diagnostics")]
    rf_proof: Option<RfVertexProof>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum NormalWindowKind {
    Inventory,
    Equipment,
    Settings,
    Attributes,
    Skills,
    Channel,
}

fn reorder_normal_window(order: &mut Vec<NormalWindowKind>, kind: NormalWindowKind) {
    order.retain(|entry| *entry != kind);
    order.push(kind);
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ChannelPendingOutcome {
    Unchanged,
    MatchedMembership,
    TimedOut,
}

fn poll_pending_channel_change(
    pending: &mut Option<(u32, Instant)>,
    current_channel: u32,
    now: Instant,
    timeout: Duration,
) -> ChannelPendingOutcome {
    let Some((channel, started)) = *pending else {
        return ChannelPendingOutcome::Unchanged;
    };
    if current_channel == channel {
        *pending = None;
        return ChannelPendingOutcome::MatchedMembership;
    }
    if now.saturating_duration_since(started) >= timeout {
        *pending = None;
        return ChannelPendingOutcome::TimedOut;
    }
    ChannelPendingOutcome::Unchanged
}

fn build_skills_live_data(
    grants: &[ContentId],
    weapon: Option<ContentId>,
    dash_remaining_ticks: Option<u64>,
    tick_duration: Duration,
) -> SkillsLiveData {
    let weapon_attack = weapon.and_then(purgatory_common::weapon_basic_attack);
    let mut entries = Vec::new();

    // Never advertise Punch while a weapon is equipped, even if the mapping is broken.
    if weapon.is_none() && grants.contains(&purgatory_common::ABILITY_BASIC_STRIKE) {
        entries.push(SkillEntryView {
            name: "Basic Punch".to_owned(),
            description: "Unarmed melee strike available without a weapon.".to_owned(),
            source: SkillSourceKind::Innate,
            availability: "Usable".to_owned(),
            cooldown: "—".to_owned(),
        });
    }

    if let Some(ability_id) = weapon_attack {
        let (name, description) = skill_presentation_for_id(ability_id);
        entries.push(SkillEntryView {
            name,
            description,
            source: SkillSourceKind::Equipment,
            availability: "Usable".to_owned(),
            cooldown: "—".to_owned(),
        });
    } else if weapon.is_some() {
        entries.push(SkillEntryView {
            name: "Equipped Weapon Attack".to_owned(),
            description: "Equipped weapon has no valid basic-attack mapping.".to_owned(),
            source: SkillSourceKind::Equipment,
            availability: "Unavailable".to_owned(),
            cooldown: "Blocked".to_owned(),
        });
    }

    for ability_id in grants {
        if *ability_id == purgatory_common::ABILITY_BASIC_STRIKE {
            continue;
        }
        if weapon_attack == Some(*ability_id) {
            continue;
        }
        let (name, description) = skill_presentation_for_id(*ability_id);
        let (availability, cooldown) = if *ability_id == purgatory_common::ABILITY_MOVEMENT_DASH {
            match dash_remaining_ticks {
                Some(remaining) if remaining > 0 => (
                    "On cooldown".to_owned(),
                    format!(
                        "~{:.1}s remaining",
                        remaining as f32 * tick_duration.as_secs_f32()
                    ),
                ),
                Some(_) => ("Learned".to_owned(), "Unknown".to_owned()),
                None => ("Learned".to_owned(), "Unknown".to_owned()),
            }
        } else {
            ("Learned".to_owned(), "Unknown".to_owned())
        };
        entries.push(SkillEntryView {
            name,
            description,
            source: SkillSourceKind::Learned,
            availability,
            cooldown,
        });
    }

    SkillsLiveData { entries }
}

fn skill_presentation_for_id(ability_id: ContentId) -> (String, String) {
    match ability_id {
        purgatory_common::ABILITY_BASIC_STRIKE => (
            "Basic Punch".to_owned(),
            "Unarmed melee strike available without a weapon.".to_owned(),
        ),
        purgatory_common::ABILITY_PRACTICE_SWORD_STRIKE => (
            "Practice Sword Strike".to_owned(),
            "Basic melee attack granted by the equipped practice sword.".to_owned(),
        ),
        purgatory_common::ABILITY_MOVEMENT_DASH => (
            "Dash".to_owned(),
            "Short grounded burst of movement.".to_owned(),
        ),
        other => {
            let label =
                purgatory_common::label_for_allocated_id(other).unwrap_or("Unknown ability");
            (
                label.to_owned(),
                format!("Authoritative ability `{label}`."),
            )
        }
    }
}

fn topmost_normal_window(
    order: &[NormalWindowKind],
    mut hit: impl FnMut(NormalWindowKind) -> bool,
) -> Option<NormalWindowKind> {
    order.iter().rev().copied().find(|kind| hit(*kind))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum EscapeCloseTarget {
    None,
    Modal,
    /// Close every visible production player window, including Settings.
    CloseAllWindows,
    /// No player window was visible; open Settings (never on the same press that closed).
    OpenSettings,
}

fn escape_close_target(
    modal_active: bool,
    modal_dismissible: bool,
    order: &[NormalWindowKind],
    visible: impl FnMut(NormalWindowKind) -> bool,
) -> EscapeCloseTarget {
    if modal_active {
        return if modal_dismissible {
            EscapeCloseTarget::Modal
        } else {
            EscapeCloseTarget::None
        };
    }
    if topmost_normal_window(order, visible).is_some() {
        EscapeCloseTarget::CloseAllWindows
    } else {
        EscapeCloseTarget::OpenSettings
    }
}

impl ClientApp {
    fn arm_texture(
        &self,
        mesh: crate::character_presentation::ArmMeshKind,
        surface: crate::character_presentation::ArmSurface,
        equipment: crate::character_presentation::ArmEquipment,
    ) -> crate::renderer::SpriteTextureId {
        use crate::character_presentation::{ArmMeshKind, ArmSurface};
        match (mesh, surface) {
            (ArmMeshKind::Smooth, ArmSurface::Anatomical) if equipment.uses_sleeve() => {
                self.smooth_sleeve_texture
            }
            (ArmMeshKind::Smooth, ArmSurface::Anatomical) => self.smooth_skin_texture,
            (_, ArmSurface::Checker) => self.diagnostic_arm_texture,
            (_, ArmSurface::Neutral) => self.neutral_arm_texture,
            (_, ArmSurface::Anatomical) if equipment.uses_sleeve() => self.sleeve_arm_texture,
            (_, ArmSurface::Anatomical) => self.anatomical_arm_texture,
        }
    }

    fn new(
        registry: ContentRegistry,
        dialogue_animations: DialogueAnimationCatalog,
    ) -> Result<Self, String> {
        let mut asset_runtime = crate::asset_runtime::AssetRuntime::new();
        let map_presentations = crate::map_presentation::RuntimeMapPresentationCatalog::load(
            &mut asset_runtime,
            &registry,
        )?;
        let frontend_scene_texture = crate::assets::ClientAssetLoader::new(&mut asset_runtime)
            .load_png("frontend.scene.guide", "frontend/frontend_scene_guide.png")?;
        let scene_image = &asset_runtime
            .resource(frontend_scene_texture)
            .ok_or("frontend.scene.guide: registered texture missing")?
            .image;
        crate::frontend_scene::validate_dimensions([scene_image.width(), scene_image.height()])?;
        crate::headwear_proof::register_assets(&mut asset_runtime)?;
        let character_visual_pack =
            crate::character_assets::embedded_character_visual_pack(&mut asset_runtime)
                .map_err(|error| format!("PURGATORY character visual pack error: {error}"))?;
        let diagnostic_arm_texture =
            crate::character_presentation::register_diagnostic_arm_texture(&mut asset_runtime)?;
        let neutral_arm_texture =
            crate::character_presentation::register_neutral_arm_texture(&mut asset_runtime)?;
        let anatomical_arm_texture =
            crate::character_presentation::register_anatomical_arm_texture(&mut asset_runtime)?;
        let sleeve_arm_texture =
            crate::character_presentation::register_sleeve_arm_texture(&mut asset_runtime)?;
        let smooth_skin_texture =
            crate::character_presentation::register_smooth_skin_texture(&mut asset_runtime)?;
        let smooth_sleeve_texture =
            crate::character_presentation::register_smooth_sleeve_texture(&mut asset_runtime)?;
        crate::character_presentation::register_equipment_textures(&mut asset_runtime)?;
        crate::character_presentation::register_full_body_assets(&mut asset_runtime)?;
        crate::practice_sword::register_assets(&mut asset_runtime)?;
        let mut monster_sheets = HashMap::new();
        for presentation in registry.iter_monster_presentations() {
            match SpriteSheet::from_sprite_id(&mut asset_runtime, &presentation.sprite_id) {
                Ok(sheet) => {
                    monster_sheets.insert(presentation.content_id, sheet);
                }
                Err(error) => {
                    eprintln!(
                        "PURGATORY monster sprite '{}' ({}) fallback: {error}",
                        presentation.sprite_id, presentation.authored_id
                    );
                }
            }
        }
        let accept_sheet = OverheadSheet::accept(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY accept animation error: {error}"))?;
        let turn_sheet = OverheadSheet::turn(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY turn animation error: {error}"))?;
        let logo = crate::assets::ClientAssetLoader::new(&mut asset_runtime)
            .load_png("frontend.logo", "frontend/LOGO.png")?;
        let logo_aspect = {
            let image = &asset_runtime
                .resource(logo)
                .ok_or("frontend.logo: registered texture missing")?
                .image;
            image.width() as f32 / image.height() as f32
        };
        let frontend_textbox = {
            let catalog = crate::ui_v2::load_ui_v2_catalog(&mut asset_runtime)
                .map_err(|error| format!("PURGATORY frontend textbox catalog: {error}"))?;
            let mut loader = crate::assets::ClientAssetLoader::new(&mut asset_runtime);
            crate::ui_textbox::load_textbox_skin(
                &mut loader,
                &catalog,
                crate::ui_textbox::UiTextBoxStyle::Ui,
            )
            .map_err(|error| format!("PURGATORY frontend textbox skin: {error}"))?
        };
        let preview_body_fit = crate::frontend_ui::PreviewBodyFit::from_rest(
            &asset_runtime,
            &character_visual_pack,
            &registry,
        );
        let frontend_ui_assets = FrontendUiAssets {
            logo,
            logo_aspect,
            textbox_ui: frontend_textbox,
        };

        let inventory_v2 = InventoryV2Assets::load(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY UI V2 inventory asset error: {error}"))?;
        let equipment_v2 = EquipmentV2Assets::load(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY UI V2 equipment asset error: {error}"))?;
        let settings_v2 = SettingsV2Assets::load(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY UI V2 settings asset error: {error}"))?;
        let gameplay_hud_assets = GameplayHudAssets::load(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY gameplay HUD asset error: {error}"))?;
        let message_dialog_v2 = MessageDialogV2Assets::load(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY UI V2 message dialog asset error: {error}"))?;
        let inventory_window = InventoryWindow::new(inventory_v2.metrics());
        let ui_item_icon_assets = UiItemIconAssets::load_placeholder(&mut asset_runtime, &registry)
            .map_err(|error| format!("PURGATORY UI item icon error: {error}"))?;
        #[cfg(feature = "dev-diagnostics")]
        let ui_debug = UiDebugWindow::load(&mut asset_runtime)
            .map_err(|error| format!("PURGATORY UI DEBUG asset error: {error}"))?;
        Ok(Self {
            window: None,
            renderer: None,
            asset_runtime,
            map_presentations,
            frontend_runtime: crate::frontend_runtime::FrontendRuntime::new(),
            frontend_scene: crate::frontend_scene::FrontendScene::new(),
            frontend_scene_texture,
            frontend_base_preview: crate::character_presentation::FrontendCharacterPreview::new(),
            lobby: crate::lobby_browse::LobbyBrowse::from_env(),
            character_visual_pack,
            preview_body_fit,
            diagnostic_arm_texture,
            neutral_arm_texture,
            anatomical_arm_texture,
            sleeve_arm_texture,
            smooth_skin_texture,
            smooth_sleeve_texture,
            #[cfg(feature = "dev-diagnostics")]
            debug: None,
            clock: SimulationClock::new(),
            world: World::new(),
            actions: ActionState::default(),
            last_input: PlayerInput::idle(),
            intent: IntentNet::default(),
            last_instant: Instant::now(),
            last_title_tick: 0,
            fps: 0.0,
            fatal: None,
            #[cfg(feature = "dev-diagnostics")]
            last_camera_motion: CameraMotionDebug::default(),
            lifecycle: ClientLifecycle::new(ClientEndpointConfig::dev().server),
            frontend_ui: FrontendUi::default(),
            frontend_ui_assets,
            network: match NetworkHandle::start(ClientEndpointConfig::dev()) {
                Ok(handle) => Some(handle),
                Err(err) => {
                    eprintln!("PURGATORY client network init failed: {err}");
                    None
                }
            },
            replica: ReplicatedWorld::new(),
            interp: InterpolationBuffer::new(),
            prediction: LocalPrediction::new(),
            snapshot_malformed: 0,
            #[cfg(feature = "dev-diagnostics")]
            impairment_seed: NetworkImpairmentConfig::from_env().seed,
            ui_runtime: UIRuntimeState::Idle,
            ui_item_icon_assets,
            inventory_v2,
            equipment_v2,
            settings_v2,
            gameplay_hud_assets,
            message_dialog_v2,
            #[cfg(feature = "dev-diagnostics")]
            ui_debug,
            #[cfg(feature = "dev-diagnostics")]
            ui_debug_pointer: false,
            text_modifiers: ModifiersState::default(),
            clipboard: crate::platform_clipboard::SystemClipboard::new(),
            inventory_window,
            equipment_window: EquipmentWindow::default(),
            settings_window: SettingsWindow::default(),
            pending_channel_change: None,
            pending_membership_world_reset: false,
            membership_held_frames: Vec::new(),
            channel_list_sent_at: None,
            channel_list_inflight: false,
            pending_transition_failure: false,
            pending_basic_attack_seq: None,
            basic_attack_ready_at_tick: 0,
            basic_attack_buffered: false,
            gameplay_hud: GameplayHud::default(),
            attributes_window: AttributesWindow::default(),
            skills_window: SkillsWindow::default(),
            channel_window: ChannelWindow::default(),
            settings_launcher: SettingsLauncher::default(),
            normal_window_order: vec![
                NormalWindowKind::Inventory,
                NormalWindowKind::Equipment,
                NormalWindowKind::Settings,
                NormalWindowKind::Attributes,
                NormalWindowKind::Skills,
                NormalWindowKind::Channel,
            ],
            pointer_window: None,
            message_dialog: MessageDialog::default(),
            death_respawn_ui: crate::death_respawn_ui::DeathRespawnUi::default(),
            pending_drop: None,
            dialogue_runtime: DialogueRuntime::default(),
            cursor_position: None,
            last_item_click: None,
            speech_bubble_hit: None,
            choice_bubble_hits: Vec::new(),
            choice_click_edge: None,
            bubble_click_edge: false,
            dialogue_advance_sent_this_frame: false,
            trace_replica_apply: false,
            trace_scene: false,
            trace_malformed: false,
            last_replica_interactables: 0,
            last_interact_request: String::new(),
            last_interact_result: String::new(),
            #[cfg(feature = "dev-diagnostics")]
            last_interact_kind: None,
            #[cfg(feature = "dev-diagnostics")]
            interact_last_transition: None,
            #[cfg(feature = "dev-diagnostics")]
            interact_trail: Vec::new(),
            registry,
            last_observer: None,
            map_fade: MapFade::default(),
            frozen_presentation: None,
            last_rendered_transition_frame: None,
            camera_follow: CameraFollow::default(),
            pending_camera_commit: None,
            pending_center_on_player: false,
            local_presentation: LocalPresentation::default(),
            frame_local: FrameLocalPose::default(),
            #[cfg(feature = "dev-diagnostics")]
            jitter_trace: ForensicTrace::default(),
            reconciled_this_frame: false,
            last_ticks_executed: 0,
            network_frames_this_frame: 0,
            #[cfg(feature = "dev-diagnostics")]
            last_jitter_mode: CameraJitterMode::Normal,
            skeleton: crate::skeleton_debug::HumanoidDebug::new(),
            characters: CharacterPresentationSet::with_dialogue_animations(dialogue_animations),
            presentation_oneshots: PresentationOneShotTable::new(),
            monster_sheets,
            accept_sheet,
            turn_sheet,
            accept_player: SpriteAnimationPlayer::new(),
            turn_player: SpriteAnimationPlayer::new(),
            npc_players: HashMap::new(),
            #[cfg(feature = "dev-diagnostics")]
            animation_player: purgatory_animation::AnimationPlayer::new(),
            #[cfg(feature = "dev-diagnostics")]
            selected_animation_sample_t: 0.0,
            equipment_seq: 0,
            ability_seq: 0,
            pickup_seq: 0,
            drop_seq: 0,
            display: DisplayController::new(),
            dev_login: purgatory_common::DEFAULT_DEV_LOGIN.to_string(),
            pending_channel_login: None,
            pending_admission: None,
            admission_tries: 0,
            admission_character: None,

            #[cfg(feature = "dev-diagnostics")]
            rf_elapsed: 0.0,
            #[cfg(feature = "dev-diagnostics")]
            rf_ab_elapsed: 0.0,
            #[cfg(feature = "dev-diagnostics")]
            rf_proof: None,
        })
    }

    #[cfg(feature = "dev-diagnostics")]
    fn debug_overlay_visible(&self) -> bool {
        self.debug.as_ref().is_some_and(DebugOverlay::is_visible)
    }

    #[cfg(feature = "dev-diagnostics")]
    #[must_use]
    fn diagnostics_demand(&self) -> DiagnosticsDemand {
        DiagnosticsDemand::compose(self.debug_overlay_visible(), DIAGNOSTICS_IPC_SUBSCRIBED)
    }

    #[cfg(feature = "dev-diagnostics")]
    fn time_scale(&self) -> f32 {
        self.debug
            .as_ref()
            .map(|d| d.ui.time_scale)
            .unwrap_or(1.0)
            .clamp(0.01, 1.0)
    }

    #[cfg(feature = "dev-diagnostics")]
    fn toggle_debug_overlay(&mut self) {
        if let Some(overlay) = &mut self.debug {
            overlay.toggle();
        }
    }

    fn focus_normal_window(&mut self, kind: NormalWindowKind) {
        reorder_normal_window(&mut self.normal_window_order, kind);
    }

    fn normal_window_contains(
        &mut self,
        kind: NormalWindowKind,
        cursor: [f32; 2],
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        match kind {
            NormalWindowKind::Inventory => {
                self.inventory_window
                    .contains_window(cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Equipment => {
                self.equipment_window
                    .contains_window(cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Settings => {
                self.settings_window
                    .contains_window(cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Attributes => {
                self.attributes_window
                    .contains_window(cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Skills => {
                self.skills_window
                    .contains_window(cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Channel => {
                let live = self.channel_window_live_data();
                self.channel_window
                    .contains_window(&live, cursor, viewport, pixels_per_unit)
            }
        }
    }

    fn normal_window_visible(&self, kind: NormalWindowKind) -> bool {
        match kind {
            NormalWindowKind::Inventory => self.inventory_window.is_visible(),
            NormalWindowKind::Equipment => self.equipment_window.is_visible(),
            NormalWindowKind::Settings => self.settings_window.is_visible(),
            NormalWindowKind::Attributes => self.attributes_window.is_visible(),
            NormalWindowKind::Skills => self.skills_window.is_visible(),
            NormalWindowKind::Channel => self.channel_window.is_visible(),
        }
    }

    fn close_all_normal_windows(&mut self) {
        self.inventory_window.close();
        self.equipment_window.close();
        self.settings_window.close();
        self.attributes_window.close();
        self.skills_window.close();
        self.channel_window.close();
        self.pointer_window = None;
    }

    fn close_normal_window(&mut self, kind: NormalWindowKind) {
        match kind {
            NormalWindowKind::Inventory => self.inventory_window.close(),
            NormalWindowKind::Equipment => self.equipment_window.close(),
            NormalWindowKind::Settings => self.settings_window.close(),
            NormalWindowKind::Attributes => self.attributes_window.close(),
            NormalWindowKind::Skills => self.skills_window.close(),
            NormalWindowKind::Channel => self.channel_window.close(),
        }
        self.pointer_window = None;
    }

    fn cancel_active_modal(&mut self) {
        if !self.message_dialog.is_active() {
            return;
        }
        if !self.message_dialog.is_dismissible() {
            return;
        }
        self.message_dialog.cancel();
        self.resolve_modal_dialogs();
    }

    fn apply_normal_pointer_button(
        &mut self,
        kind: NormalWindowKind,
        state: ElementState,
        cursor: Option<[f32; 2]>,
        viewport: PixelViewport,
        pixels_per_unit: f32,
    ) -> bool {
        match kind {
            NormalWindowKind::Inventory => {
                self.inventory_window
                    .apply_pointer_button(state, cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Equipment => {
                self.equipment_window
                    .apply_pointer_button(state, cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Settings => self.settings_window.apply_pointer_button_with_session(
                state,
                cursor,
                viewport,
                pixels_per_unit,
                self.display.settings(),
                self.settings_session_state(),
            ),
            NormalWindowKind::Attributes => self.attributes_window.apply_pointer_button(
                state,
                cursor,
                viewport,
                pixels_per_unit,
            ),
            NormalWindowKind::Skills => {
                self.skills_window
                    .apply_pointer_button(state, cursor, viewport, pixels_per_unit)
            }
            NormalWindowKind::Channel => {
                let live = self.channel_window_live_data();
                self.channel_window.apply_pointer_button(
                    &live,
                    state,
                    cursor,
                    viewport,
                    pixels_per_unit,
                )
            }
        }
    }

    fn poll_network(&mut self) {
        #[cfg(feature = "dev-diagnostics")]
        if let Some(debug) = &mut self.debug {
            self.lifecycle.set_log_flags(
                debug.ui.log_network_lifecycle,
                debug.ui.verbose_network_trace,
            );
            if let Some(network) = &self.network {
                network.set_log_flags(
                    debug.ui.log_network_lifecycle,
                    debug.ui.verbose_network_trace,
                );
                network.set_impairment_config(NetworkImpairmentConfig::from_profile(
                    debug.ui.impairment_profile,
                    self.impairment_seed,
                ));
            }
        }
        let before = self.lifecycle.screen();
        let mut events = Vec::new();
        let mut dropped = 0;
        let mut frames = Vec::new();
        if let Some(network) = &mut self.network {
            dropped = network.telemetry_dropped();
            self.snapshot_malformed = network.snapshot_malformed();
            network.poll(|event| events.push(event));
            frames = network.poll_frames();
        }
        if let Some(channel) = events.iter().find_map(|event| match event {
            crate::network::state::NetworkEvent::ChannelTransferStarted { channel, .. } => {
                Some(*channel)
            }
            _ => None,
        }) {
            // Arm before this poll's frames so a fast local transfer cannot
            // apply the destination baseline and then have the black reset
            // discard it.
            self.arm_membership_fade(channel);
        }
        for frame in frames {
            if self.pending_membership_world_reset {
                self.membership_held_frames.push(frame);
                continue;
            }
            if !self.ingest_replication_frame(frame) {
                return;
            }
        }
        if self.snapshot_malformed > 0 && !self.trace_malformed {
            self.trace_malformed = true;
            println!(
                "6B_TRACE snapshot_malformed count={}",
                self.snapshot_malformed
            );
        }
        self.lifecycle.set_events_dropped(dropped);
        for event in events {
            let active_attempt = event.attempt_id() == self.lifecycle.view().active_attempt;
            if let crate::network::state::NetworkEvent::Interact { event, .. } = &event {
                let before = self.ui_runtime.to_string();
                println!("6B_INTERACT client_recv {event:?}");
                self.dialogue_runtime.apply_interact(*event);
                self.ui_runtime.apply_server(*event);
                self.note_interact_runtime();
                self.last_interact_result = interact_result_label(*event);
                println!("6B_INTERACT ui_state {before} -> {}", self.ui_runtime);
            }
            if let crate::network::state::NetworkEvent::DialogueLine { event, .. } = &event {
                match self
                    .dialogue_runtime
                    .apply_line(*event, self.ui_runtime, &self.registry)
                {
                    Ok(()) => println!(
                        "N10_DIALOGUE client_line session={} npc={} beat={} line={} text={:?}",
                        event.session_id,
                        event.npc_content_id,
                        event.beat_index,
                        event.line_index,
                        self.dialogue_runtime.text(&self.registry)
                    ),
                    Err(reason) => {
                        eprintln!("N10_DIALOGUE rejected client projection: {reason:?}")
                    }
                }
            }
            if let crate::network::state::NetworkEvent::DialogueChoiceAccepted { event, .. } =
                &event
                && let Err(reason) = self
                    .dialogue_runtime
                    .apply_choice_accepted(*event, &self.registry)
            {
                eprintln!("N10_DIALOGUE rejected choice acknowledgement: {reason:?}");
            }
            if let crate::network::state::NetworkEvent::PresentationOneShot { event, .. } = &event {
                println!("A5_ONESHOT client_recv {event:?}");
                self.presentation_oneshots.apply_server_event(*event);
            }
            if active_attempt
                && let crate::network::state::NetworkEvent::Ability { event, .. } = &event
            {
                let basic_attack_rejected = matches!(
                    *event,
                    purgatory_protocol::ServerAbility::Rejected { seq, reason }
                        if self.pending_basic_attack_seq == Some(seq)
                            && matches!(
                                reason,
                                purgatory_protocol::AbilityCommandReject::UnknownAbility
                                    | purgatory_protocol::AbilityCommandReject::NotGranted
                            )
                );
                if basic_attack_rejected {
                    self.message_dialog.open(MessageDialogRequest {
                        id: 13_000_401,
                        title: "Basic Attack Unavailable".to_string(),
                        body: "The equipped weapon could not provide a valid basic attack. Remove the weapon or reconnect.".to_string(),
                        buttons: vec![DialogButton::new("OK", DialogAction::Confirm)],
                        default_action: Some(DialogAction::Confirm),
                        cancel_action: Some(DialogAction::Confirm),
                        dismissible: true,
                    });
                }
                match *event {
                    purgatory_protocol::ServerAbility::Accepted { seq }
                        if self.pending_basic_attack_seq == Some(seq) =>
                    {
                        self.pending_basic_attack_seq = None;
                    }
                    purgatory_protocol::ServerAbility::Rejected { seq, reason } => {
                        if self.pending_basic_attack_seq == Some(seq) {
                            self.pending_basic_attack_seq = None;
                        }
                        // A gap reject did not consume this seq. Stepping the
                        // cursor down by one makes the next emit a lower seq.
                        // Subtracting one and then adding one would retry the
                        // same rejected seq forever (#149). Stale rejects keep
                        // the cursor so the next emit walks upward.
                        let recovered =
                            ability_seq_after_sequencing_reject(self.ability_seq, seq, reason);
                        if recovered != self.ability_seq {
                            self.ability_seq = recovered;
                            self.basic_attack_ready_at_tick = 0;
                        }
                    }
                    _ => {}
                }
            }
            if active_attempt
                && let crate::network::state::NetworkEvent::Ability { event, .. } = &event
                && let purgatory_protocol::ServerAbility::Rejected { seq, .. } = *event
                && self.prediction.reject_predicted_ability(
                    seq,
                    &self.replica,
                    &mut self.world,
                    self.clock.tick().get(),
                )
            {
                self.local_presentation.request_snap();
            }
            let frontend_event = event.clone();
            if self.lifecycle.apply(event) {
                use crate::network::state::NetworkEvent;
                match frontend_event {
                    NetworkEvent::FrontendSessionReady { ready, channel, .. } => {
                        self.frontend_runtime.session_ready(
                            &ready.roster,
                            channel,
                            &mut self.frontend_scene,
                        );
                        // Frontend session may list channels before character admission.
                        if self.frontend_runtime.begin_channel_discovery() {
                            let sent = self
                                .network
                                .as_ref()
                                .is_some_and(|net| net.request_list_channels());
                            if sent {
                                self.note_channel_list_request();
                            } else {
                                self.frontend_runtime.finish_channel_discovery();
                            }
                        }
                    }
                    NetworkEvent::AccountDirectory { directory, .. } => self
                        .frontend_runtime
                        .account_directory_ready(directory, &mut self.frontend_scene),
                    NetworkEvent::ChannelDirectory { directory, .. } => {
                        if self.frontend_runtime.login_directory.is_none()
                            || self.frontend_runtime.visible_stage()
                                == Some(crate::frontend_runtime::FrontendStage::ChannelSelect)
                        {
                            self.frontend_runtime.login_directory = Some(directory.clone());
                        }
                        // DEV connects without a preferred channel; adopt the
                        // process membership from the authoritative directory.
                        if self.frontend_runtime.account_channel.is_none()
                            && directory.current_channel != 0
                            && purgatory_protocol::channel_id_valid(directory.current_channel)
                        {
                            self.frontend_runtime.account_channel = Some(directory.current_channel);
                        }
                        self.frontend_runtime.finish_channel_discovery();
                        self.channel_list_inflight = false;
                    }
                    NetworkEvent::GameplayReady { .. } => {
                        self.frontend_runtime.gameplay_ready();
                        self.finish_lobby_admission();
                    }
                    NetworkEvent::CharacterEnterRejected { reason, .. } => {
                        self.frontend_runtime.enter_rejected(reason)
                    }
                    NetworkEvent::CharacterCreateResult { result, .. } => {
                        self.frontend_runtime.create_result(&result)
                    }
                    NetworkEvent::Disconnected { .. } | NetworkEvent::Rejected { .. } => {
                        let failure = match &frontend_event {
                            NetworkEvent::Disconnected { kind, .. } => *kind,
                            NetworkEvent::Rejected { reason, .. } => {
                                crate::network::NetworkFailureKind::from_disconnect(reason)
                            }
                            _ => crate::network::NetworkFailureKind::InternalNetworkError,
                        };
                        self.close_channel_transfer_dialog();
                        self.pending_membership_world_reset = false;
                        self.membership_held_frames.clear();
                        if let Some(login) = self.pending_channel_login.take() {
                            self.spawn_channel_admission(login);
                        } else if self.retry_or_keep_admission(failure) {
                        } else {
                            self.frontend_runtime.disconnected(&mut self.frontend_scene);
                        }
                    }
                    NetworkEvent::ChannelTransferStarted { channel, .. } => {
                        // Already armed before this poll's frames. A second
                        // call does not retire the source world again.
                        self.arm_membership_fade(channel);
                        self.pending_drop = None;
                        if self.message_dialog.is_active() {
                            self.message_dialog.close();
                        }
                        let _ = self
                            .message_dialog
                            .open(crate::channel_ui::transfer_dialog(channel));
                    }
                    NetworkEvent::ChannelChanged { channel, .. } => {
                        self.close_channel_transfer_dialog();
                        println!("PURGATORY channel changed to {channel}");
                    }
                    NetworkEvent::ChannelChangeRejected { reason, .. } => {
                        self.pending_channel_change = None;
                        self.pending_membership_world_reset = false;
                        // Rejection is before surrender. Frames held during
                        // Fade Out still belong to the source session.
                        let held = std::mem::take(&mut self.membership_held_frames);
                        for frame in held {
                            if !self.ingest_replication_frame(frame) {
                                return;
                            }
                        }
                        if !self.map_fade.is_idle()
                            && self.map_fade.kind() == crate::map_fade::TransitionKind::Membership
                        {
                            self.map_fade = MapFade::default();
                        }
                        let _ = self
                            .message_dialog
                            .open(crate::channel_ui::refused_dialog(reason));
                    }
                    _ => {}
                }
            }
        }
        self.dialogue_runtime
            .clear_if_target_missing(|target| self.replica.get(target).is_some());
        if self.lifecycle.screen() != before {
            self.on_screen_changed();
        }
    }

    fn on_screen_changed(&mut self) {
        self.actions.clear();
        self.last_input = PlayerInput::idle();
        self.intent.reset();
        self.ui_runtime = UIRuntimeState::Idle;
        self.gameplay_hud.cancel_pointer_interaction();
        self.inventory_window.cancel_pointer_interaction();
        self.dialogue_runtime.clear();
        self.speech_bubble_hit = None;
        self.choice_bubble_hits.clear();
        self.choice_click_edge = None;
        self.bubble_click_edge = false;
        #[cfg(feature = "dev-diagnostics")]
        {
            self.last_interact_kind = None;
            self.interact_last_transition = None;
            self.interact_trail.clear();
        }
        self.last_interact_request.clear();
        self.last_interact_result.clear();
        self.inventory_window.cancel_pointer_interaction();
        self.equipment_window.cancel_pointer_interaction();
        self.attributes_window.cancel_pointer_interaction();
        self.skills_window.cancel_pointer_interaction();
        self.channel_window.cancel_pointer_interaction();
        self.last_item_click = None;
        self.pending_basic_attack_seq = None;
        self.basic_attack_ready_at_tick = 0;
        self.basic_attack_buffered = false;
        self.pending_transition_failure = false;
        if self.lifecycle.screen() != ClientScreen::Game {
            self.pending_channel_change = None;
            self.pending_membership_world_reset = false;
            self.map_fade = MapFade::default();
            self.close_all_normal_windows();
            self.reset_session_world();
        }
        rebase_wall_clock(&mut self.last_instant, Instant::now());
    }

    fn close_channel_transfer_dialog(&mut self) {
        if self.message_dialog.active_id() == Some(crate::channel_ui::CHANNEL_TRANSFER_DIALOG_ID) {
            self.message_dialog.close();
        }
    }

    /// Open the player Channel window (Settings → Change Channel).
    fn open_channel_window(&mut self) {
        if self.message_dialog.is_active() {
            return;
        }
        if self.channel_actions_blocked()
            || self.pending_channel_change.is_some()
            || self.lifecycle.view().transferring_to.is_some()
        {
            return;
        }
        self.channel_window.open();
        self.focus_normal_window(NormalWindowKind::Channel);
        if let Some(network) = &self.network
            && network.request_list_channels()
        {
            self.note_channel_list_request();
        }
    }

    fn note_channel_list_request(&mut self) {
        self.channel_list_sent_at = Some(Instant::now());
        self.channel_list_inflight = true;
    }

    /// Refresh the authoritative channel list while a selector is on screen.
    /// At most one request is outstanding, and not more often than every two
    /// seconds. Closing the selector stops the timer. The frontend stage is
    /// left alone.
    fn refresh_visible_channel_directory(&mut self) {
        let visible = self.channel_window.is_visible()
            || self.frontend_runtime.visible_stage()
                == Some(crate::frontend_runtime::FrontendStage::ChannelSelect);
        if !should_refresh_channel_list(
            visible,
            self.channel_list_inflight,
            self.channel_list_sent_at.map(|at| at.elapsed()),
        ) {
            return;
        }
        self.channel_list_inflight = false;
        let sent = self
            .network
            .as_ref()
            .is_some_and(|network| network.request_list_channels());
        if sent {
            self.note_channel_list_request();
        }
    }

    fn apply_channel_window_actions(&mut self) {
        if self.channel_actions_blocked() {
            // Drop selects queued during the black hold so they cannot fire
            // after the destination is revealed.
            while let Some(action) = self.channel_window.take_action() {
                if matches!(action, ChannelWindowAction::Cancel) {
                    self.channel_window.close();
                }
            }
            return;
        }
        while let Some(action) = self.channel_window.take_action() {
            match action {
                ChannelWindowAction::Cancel => {
                    self.channel_window.close();
                }
                ChannelWindowAction::Select(channel) => {
                    if self.pending_channel_change.is_some() {
                        continue;
                    }
                    if let Some(network) = &self.network {
                        if network.try_send_change_channel(channel) {
                            self.pending_channel_change = Some((channel, Instant::now()));
                            self.channel_window.close();
                        } else {
                            eprintln!(
                                "PURGATORY channel change send failed (input channel full or closed)"
                            );
                        }
                    }
                }
            }
        }
        if !self.channel_window.is_visible() {
            // Closed via chrome X — treat as cancel.
        }
    }

    /// Apply one replication frame to the live replica. Returns false when the
    /// observer baseline is fatal and the caller must stop the frame.
    fn ingest_replication_frame(&mut self, frame: ReplicationFrame) -> bool {
        self.maybe_capture_source_presentation(&frame);
        match self.replica.apply_frame(frame) {
            FrameDecision::IgnoredOlderEpoch => {}
            FrameDecision::Applied { epoch_reset } => {
                if epoch_reset {
                    self.interp.clear();
                    println!(
                        "6D_POSE epoch_reset epoch={} tick={} seq={:?} replica_self={:?} pred_active={} last_observer={:?} new_observer={:?} world_pose={:?} replica_pose={:?}",
                        self.replica.observer_epoch(),
                        self.replica.last_server_tick(),
                        self.replica.last_sequence(),
                        self.replica.local_player(),
                        self.prediction.active(),
                        self.last_observer,
                        self.replica.observer_address(),
                        self.world.player_body().map(|b| b.position),
                        self.replica.local_entity().map(|e| e.position),
                    );
                }
                self.intent.set_epoch(self.replica.input_epoch());
                if let Err(err) = self.apply_observer_baseline_if_due() {
                    eprintln!("{err}");
                    self.fatal = Some(err);
                    return false;
                }
                if self.replica_matches_local_map() {
                    let view = self.replica.to_snapshot_view();
                    self.interp.push(&view);
                    self.prediction.sync_from_replica(
                        &self.replica,
                        &mut self.world,
                        self.clock.tick().get(),
                    );
                    self.apply_presentation_sync_hint();
                    self.reconciled_this_frame = true;
                    self.network_frames_this_frame =
                        self.network_frames_this_frame.saturating_add(1);
                    self.trace_replica_apply_once();
                    self.note_replica_interactable_lifetime();
                }
            }
        }
        true
    }

    /// Start the membership fade once. Later calls in the same transfer do
    /// not reset the source world again.
    fn arm_membership_fade(&mut self, channel: u32) {
        self.pending_channel_change = None;
        if self.pending_membership_world_reset {
            return;
        }
        if let Some(from) = self.last_observer {
            let to = (from.0, channel, from.2);
            let pose = self.presented_local_pose();
            if self
                .map_fade
                .begin_transition(TransitionKind::Membership, from, to, pose)
            {
                println!("6D_CHANNEL transfer_fade_start from={from:?} to={to:?} pose={pose:?}");
                self.pending_membership_world_reset = true;
            }
        } else {
            self.reset_session_world();
        }
    }

    /// Retire the source world once, at full black, then apply only the
    /// destination frames that arrived during Fade Out.
    fn commit_membership_source_reset(&mut self) -> bool {
        if !self.pending_membership_world_reset || !self.map_fade.is_fully_black() {
            return true;
        }
        self.pending_membership_world_reset = false;
        let held = std::mem::take(&mut self.membership_held_frames);
        let dest_channel = self.map_fade.dest_address().1;
        let kept = retain_destination_membership_frames(dest_channel, held);
        println!(
            "6D_CHANNEL membership_reset dest_channel={dest_channel} kept_frames={}",
            kept.len()
        );
        self.reset_session_world();
        for frame in kept {
            if !self.ingest_replication_frame(frame) {
                return false;
            }
        }
        true
    }

    fn channel_actions_blocked(&self) -> bool {
        self.map_fade.kind() == TransitionKind::Membership && !self.map_fade.is_idle()
    }

    /// Drop everything that belongs to the current server session's world
    /// (replica, prediction, presentation, request sequences). Windows stay:
    /// a channel change keeps them, leaving the game screen closes them.
    fn reset_session_world(&mut self) {
        self.actions.clear();
        self.last_input = PlayerInput::idle();
        self.intent.reset();
        self.dialogue_runtime.clear();
        // An open interaction and its bubble hit areas belong to the old
        // session's world.
        self.ui_runtime = UIRuntimeState::Idle;
        self.speech_bubble_hit = None;
        self.choice_bubble_hits.clear();
        self.choice_click_edge = None;
        self.bubble_click_edge = false;
        self.membership_held_frames.clear();
        {
            let before = replica_interactable_count(&self.replica);
            self.replica.clear();
            self.interp.clear();
            self.prediction.clear();
            self.local_presentation.clear();
            self.characters.clear();
            self.npc_players.clear();
            self.presentation_oneshots.clear();
            self.equipment_seq = 0;
            self.ability_seq = 0;
            self.pending_basic_attack_seq = None;
            self.basic_attack_ready_at_tick = 0;
            self.basic_attack_buffered = false;
            self.pickup_seq = 0;
            self.drop_seq = 0;
            self.frame_local = FrameLocalPose::default();
            self.last_observer = None;
            self.frozen_presentation = None;
            self.last_rendered_transition_frame = None;
            self.pending_camera_commit = None;
            if before > 0 {
                println!(
                    "6B_TRACE replica_cleared screen={:?} lost_interactables={before}",
                    self.lifecycle.screen()
                );
            }
            self.trace_replica_apply = false;
            self.trace_scene = false;
            self.trace_malformed = false;
            self.last_replica_interactables = 0;
        }
    }

    fn replica_matches_local_map(&self) -> bool {
        self.last_observer == Some(self.replica.observer_address())
    }

    /// Capture source remotes/NPCs before a dest-epoch `apply_frame` clears them.
    /// Does not delay replica apply, simulation, or networking.
    fn maybe_capture_source_presentation(&mut self, frame: &ReplicationFrame) {
        if self.frozen_presentation.is_some() {
            return;
        }
        if frame.observer_baseline_epoch <= self.replica.observer_epoch() {
            return;
        }
        if self.last_observer != Some(self.replica.observer_address()) {
            return;
        }
        let local_pose = self.presented_local_pose();
        let npc = npc_quads(
            &self.replica,
            &self.interp,
            &self.presentation_oneshots,
            &self.monster_sheets,
            &mut self.npc_players,
            &self.accept_sheet,
            &self.turn_sheet,
            &mut self.accept_player,
            &mut self.turn_player,
            local_pose,
            0.0,
            false,
        );
        self.frozen_presentation = Some(capture_source_presentation(
            &self.interp,
            &self.replica,
            npc,
        ));
    }

    fn release_frozen_presentation_if_committed(&mut self) {
        if self.map_fade.is_fully_black() || self.map_fade.is_idle() || self.map_fade.is_fading_in()
        {
            self.frozen_presentation = None;
        }
    }

    fn presented_local_pose(&self) -> Option<[f32; 2]> {
        local_presentation_pose(
            &self.prediction,
            &self.world,
            &self.replica,
            self.replica_matches_local_map(),
        )
    }

    fn settings_session_state(&self) -> SettingsSessionState {
        // Authoritative membership only — never invent Channel 1 from env.
        let view = self.lifecycle.view();
        let current = view.channel;
        let max_channel = view
            .channel_directory
            .as_ref()
            .map(|directory| {
                directory
                    .channels
                    .iter()
                    .map(|row| row.id)
                    .max()
                    .unwrap_or(0)
            })
            .or(current)
            .unwrap_or(0);
        SettingsSessionState {
            first_channel: view
                .channel_directory
                .as_ref()
                .and_then(|directory| directory.channels.first().map(|row| row.id))
                .or(current)
                .unwrap_or(0),
            current_channel: current,
            pending_channel: self.pending_channel_change.map(|(channel, _)| channel),
            max_channel,
        }
    }

    fn channel_window_live_data(&self) -> ChannelWindowLiveData {
        let view = self.lifecycle.view();
        let waiting = self.channel_window.is_visible() && view.channel_directory.is_none();
        let timed_out = waiting && self.channel_window.directory_wait_timed_out();
        ChannelWindowLiveData {
            membership: view.channel,
            transferring_to: view.transferring_to,
            directory: view.channel_directory.clone(),
            loading: waiting && !timed_out,
            timed_out,
        }
    }

    fn gameplay_hud_live_data(&self) -> GameplayHudLiveData<'_> {
        let health = self
            .replica
            .local_entity()
            .and_then(|entity| entity.health)
            .map(|health| (health.current, health.max));
        GameplayHudLiveData {
            character_name: self.frontend_runtime.selected_character_name(),
            health,
            channel: self.replica.observer_address().1,
            map_name: self
                .registry
                .map_by_map_id(MapId::from_raw(self.replica.observer_address().0))
                .map(|map| {
                    if map.debug_name.is_empty() {
                        map.authored_id.as_str()
                    } else {
                        map.debug_name.as_str()
                    }
                }),
            attributes_enabled: true,
            skills_enabled: true,
        }
    }

    fn attributes_live_data(&self) -> AttributesLiveData {
        AttributesLiveData {
            character_name: self
                .frontend_runtime
                .selected_character_name()
                .map(str::to_owned),
            health: self
                .replica
                .local_entity()
                .and_then(|entity| entity.health)
                .map(|health| (health.current, health.max)),
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn gameplay_hud_preview_data(&self) -> Option<GameplayHudPreviewData<'_>> {
        self.debug_overlay_visible()
            .then_some(GameplayHudPreviewData {
                profession: "Beginner",
                level: 12,
                hp: (92.0, 100.0),
                mp: (34.0, 60.0),
                stamina: (55.0, 80.0),
                xp: (1_280, 2_000),
            })
    }

    #[cfg(feature = "dev-diagnostics")]
    fn attributes_preview_data(&self) -> Option<AttributesPreviewData> {
        self.debug_overlay_visible()
            .then_some(AttributesPreviewData {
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
            })
    }

    fn skills_live_data(&self) -> SkillsLiveData {
        let weapon = self.replica.local_entity().and_then(|entity| {
            entity.equipment.and_then(|equipment| {
                equipment.get(purgatory_simulation::EquipmentSlot::Weapon as u8)
            })
        });
        let dash_remaining = self
            .prediction
            .dash_cooldown_remaining_ticks(self.clock.tick().get());
        build_skills_live_data(
            &self.lifecycle.view().ability_grants,
            weapon,
            Some(dash_remaining),
            purgatory_simulation::TICK_DURATION,
        )
    }

    #[cfg(feature = "dev-diagnostics")]
    fn skills_preview_data(&self) -> Option<SkillsPreviewData> {
        self.debug_overlay_visible().then_some(SkillsPreviewData {
            skill_points: 3,
            rank: 1,
            rank_cap: 5,
            next_rank_effect: "+1 strike damage",
            advancement_requirement: "Level 15",
        })
    }

    fn poll_channel_change_state(&mut self) {
        match poll_pending_channel_change(
            &mut self.pending_channel_change,
            self.replica.observer_address().1,
            Instant::now(),
            CHANNEL_CHANGE_PENDING_TIMEOUT,
        ) {
            ChannelPendingOutcome::TimedOut => {
                self.message_dialog.open(MessageDialogRequest {
                    id: 13_000_303,
                    title: "Channel Change Timed Out".to_string(),
                    body: "No channel-change response arrived. You can try again.".to_string(),
                    buttons: vec![DialogButton::new("OK", DialogAction::Confirm)],
                    default_action: Some(DialogAction::Confirm),
                    cancel_action: Some(DialogAction::Confirm),
                    dismissible: true,
                });
            }
            ChannelPendingOutcome::Unchanged | ChannelPendingOutcome::MatchedMembership => {}
        }
    }

    fn camera_ready_for_transition(
        &self,
        kind: TransitionKind,
        local_pose: Option<[f32; 2]>,
    ) -> bool {
        let Some(renderer) = self.renderer.as_ref() else {
            return true;
        };
        if kind != TransitionKind::Map {
            return true;
        }
        let Some(local_pose) = local_pose else {
            return false;
        };
        map_transition_camera_synced(renderer.camera(), self.world.bounds(), local_pose)
    }

    fn current_transition_frame_matches(&self, local_pose: Option<[f32; 2]>) -> bool {
        let Some(local_pose) = local_pose else {
            return false;
        };
        self.last_rendered_transition_frame.is_some_and(|frame| {
            frame.matches(
                self.replica.observer_address(),
                self.replica.observer_epoch(),
                local_pose,
            )
        })
    }

    fn rendered_transition_frame(
        &self,
        visuals_ready: bool,
        local_pose: Option<[f32; 2]>,
    ) -> Option<RenderedTransitionFrame> {
        if self.lifecycle.screen() != ClientScreen::Game || self.map_fade.is_idle() {
            return None;
        }
        let local_pose = local_pose?;
        let local_character_ready = self.replica.local_player().is_some_and(|id| {
            self.characters
                .get(PresentationEntityKey {
                    index: id.index,
                    generation: id.generation,
                })
                .is_some()
        });
        Some(RenderedTransitionFrame {
            observer: self.replica.observer_address(),
            epoch: self.replica.observer_epoch(),
            local_pose,
            visuals_ready,
            camera_ready: self.camera_ready_for_transition(self.map_fade.kind(), Some(local_pose)),
            local_character_ready,
        })
    }

    fn refresh_character_presentation(&mut self, frame_dt: f32) {
        let local_id = self.replica.local_player();
        let local_player_pose = self
            .frame_local
            .presented
            .or_else(|| self.replica.local_entity().map(|entity| entity.position));
        let dialogue_cue = self.dialogue_runtime.presentation_cue(&self.registry);
        let server_tick = self.replica.last_server_tick();
        self.presentation_oneshots.expire(server_tick);
        let characters: Vec<_> = self
            .replica
            .iter()
            .filter(|entity| {
                entity.kind == ReplicatedKind::Player || is_humanoid_social_npc(entity)
            })
            .collect();
        let interp_poses: Vec<_> = self.interp.poses().to_vec();
        let mut items = Vec::new();
        for entity in characters {
            let key =
                PresentationEntityKey::new(entity.entity_id.index, entity.entity_id.generation);
            let held = self.characters.facing_of(key);
            let equipment = equipment_view_from_replica(entity.equipment);
            let active_oneshot = self.presentation_oneshots.active_of(key, server_tick);
            let mut oneshot = active_oneshot.map(|(activity, _)| activity);
            let mut oneshot_until_tick = active_oneshot.map(|(_, until)| until);
            if Some(entity.entity_id) == local_id
                && self
                    .world
                    .player_id()
                    .and_then(|id| self.world.player_dash_of(id))
                    .is_some()
                && oneshot != Some(PresentationActivity::Hurt)
                // #147: do not present predicted Dash during respawn recovery.
                && oneshot != Some(PresentationActivity::RespawnRecovery)
            {
                oneshot = Some(PresentationActivity::Dash);
                oneshot_until_tick = None;
            }
            let dead = entity.health.is_some_and(|h| h.current <= 0.0);
            let climb_back = {
                #[cfg(feature = "dev-diagnostics")]
                {
                    self.debug
                        .as_ref()
                        .map(|d| d.ui.presentation_force_climb_back)
                        .unwrap_or(false)
                }
                #[cfg(not(feature = "dev-diagnostics"))]
                {
                    false
                }
            };
            let mut horizontal_speed = 0.0_f32;
            let mut state = if is_humanoid_social_npc(&entity) {
                let (pose, _) =
                    interpolated_or_replica_pose(&interp_poses, entity.entity_id, entity.position);
                let mut state = from_social_npc(SocialNpcMotion { pose, equipment }, Facing::Right);
                if dialogue_cue.is_some_and(|cue| cue.target == entity.entity_id)
                    && let Some(player) = local_player_pose
                {
                    state = apply_local_dialogue_facing(state, pose[0], player[0]);
                }
                state
            } else if Some(entity.entity_id) == local_id {
                // Velocity and grounded must come from the same source. Pairing
                // predicted velocity with lagged replica.local_grounded kept
                // airborne locals on Idle/Move (A4 manual-proof failure).
                let (velocity, grounded) = if self.prediction.active() {
                    self.world
                        .player_body()
                        .map(|b| (b.velocity, b.grounded))
                        .unwrap_or((self.frame_local.velocity, self.replica.local_grounded()))
                } else {
                    (entity.velocity, self.replica.local_grounded())
                };
                horizontal_speed = velocity[0].abs();
                from_local_with_presentation(
                    LocalMotion {
                        pose: self.frame_local.presented.unwrap_or(entity.position),
                        velocity,
                        grounded,
                        equipment,
                    },
                    held,
                    oneshot,
                    dead,
                )
            } else {
                let (pose, _) =
                    interpolated_or_replica_pose(&interp_poses, entity.entity_id, entity.position);
                horizontal_speed = entity.velocity[0].abs();
                from_remote_with_presentation(
                    RemoteMotion {
                        pose,
                        velocity: entity.velocity,
                        equipment,
                    },
                    held,
                    oneshot,
                    dead,
                )
            };
            if entity.kind == ReplicatedKind::Player && climb_back && oneshot.is_none() && !dead {
                state = apply_climb_back_overlay(state, true);
            }
            let dialogue_animation = dialogue_cue
                .filter(|cue| cue.target == entity.entity_id)
                .and_then(|cue| {
                    cue.animation.map(|authored_id| DialogueAnimationRequest {
                        revision: cue.revision,
                        authored_id,
                    })
                });
            items.push((
                key,
                state,
                dialogue_animation,
                horizontal_speed,
                oneshot_until_tick,
            ));
        }
        self.characters
            .sync_with_dialogue_motion(items, &self.registry, frame_dt);
    }

    /// Apply Proof UI playback requests, advance A2 player at most once, resolve one sample `t`.
    /// A1/A2 diagnostics only — does not drive CharacterPresentationSet A3 runtime.
    #[cfg(feature = "dev-diagnostics")]
    fn resolve_selected_animation_sample_t(&mut self, frame_dt: f32) {
        if let Some(debug) = self.debug.as_mut() {
            let speed = debug.ui.skeleton_a2_speed;
            let _ = self.animation_player.set_speed(speed);
        }

        let mode = self
            .debug
            .as_ref()
            .map(|d| d.ui.animation_proof_mode)
            .unwrap_or(crate::debug::AnimationProofMode::ManualA1);

        self.selected_animation_sample_t = match mode {
            crate::debug::AnimationProofMode::ManualA1 => self
                .debug
                .as_ref()
                .map(|d| d.ui.skeleton_a1_sample_t)
                .unwrap_or(0.0),
            crate::debug::AnimationProofMode::PlaybackA2 => {
                let clip = purgatory_animation::a1_head_loop_clip();
                let _ = self.animation_player.advance(frame_dt, clip);
                self.animation_player.sample_time(clip)
            }
        };

        if let Some(debug) = self.debug.as_mut() {
            debug.ui.selected_animation_sample_t = self.selected_animation_sample_t;
            debug.ui.animation_player_playing = self.animation_player.playing();
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn advance_arm_diagnostic(&mut self, frame_dt: f32) {
        if let Some(debug) = self.debug.as_mut() {
            crate::character_presentation::advance_arm_diagnostic(
                debug.ui.forearm_proof_playing,
                &mut debug.ui.forearm_proof_elapsed,
                debug.ui.arm_hand_wander,
                &mut debug.ui.arm_hand_wander_elapsed,
                frame_dt,
            );
        }
    }

    fn next_equipment_seq(&mut self) -> u32 {
        self.equipment_seq = self.equipment_seq.saturating_add(1);
        self.equipment_seq
    }

    fn next_drop_seq(&mut self) -> u32 {
        self.drop_seq = self.drop_seq.saturating_add(1);
        self.drop_seq
    }

    fn dispatch_drag_resolution(&mut self, resolution: DragResolution) {
        match resolution {
            DragResolution::Equip {
                item_instance_id,
                slot,
            } => {
                let seq = self.next_equipment_seq();
                let _ = self.network.as_ref().is_some_and(|network| {
                    network.try_send_equip(purgatory_protocol::EquipRequest {
                        seq,
                        slot,
                        item_instance_id,
                    })
                });
            }
            DragResolution::Unequip { slot } => {
                let seq = self.next_equipment_seq();
                let _ = self.network.as_ref().is_some_and(|network| {
                    network.try_send_unequip(purgatory_protocol::UnequipRequest { seq, slot })
                });
            }
            DragResolution::Drop { item_instance_id } => {
                let requires_confirmation = self
                    .lifecycle
                    .view()
                    .inventory
                    .iter()
                    .find(|entry| entry.item_instance_id == item_instance_id)
                    .and_then(|entry| self.registry.item_by_id(entry.definition))
                    .map(|item| item.drop_requires_confirmation);
                match drop_dispatch(requires_confirmation, self.message_dialog.is_active()) {
                    DropDispatch::AwaitConfirmation => {
                        self.open_drop_confirmation(item_instance_id)
                    }
                    DropDispatch::Immediate => self.send_drop(item_instance_id),
                    DropDispatch::Ignored => {}
                }
            }
            DragResolution::Noop => {}
        }
    }

    fn send_drop(&mut self, item_instance_id: purgatory_common::ItemInstanceId) {
        let seq = self.next_drop_seq();
        let _ = self.network.as_ref().is_some_and(|network| {
            network.try_send_drop(purgatory_protocol::DropRequest {
                seq,
                item_instance_id,
            })
        });
    }

    fn open_drop_confirmation(&mut self, item_instance_id: purgatory_common::ItemInstanceId) {
        if !matches!(
            drop_dispatch(Some(true), self.message_dialog.is_active()),
            DropDispatch::AwaitConfirmation
        ) || self.pending_drop.is_some()
        {
            return;
        }
        let opened = self.message_dialog.open(MessageDialogRequest {
            id: u64::from(self.drop_seq).saturating_add(1),
            title: "Drop Item".into(),
            body: "Are you sure you want to drop this item?".into(),
            buttons: vec![
                DialogButton::new("Cancel", DialogAction::Cancel),
                DialogButton::new("Drop", DialogAction::Confirm),
            ],
            default_action: Some(DialogAction::Confirm),
            cancel_action: Some(DialogAction::Cancel),
            dismissible: true,
        });
        if opened {
            self.pending_drop = Some(item_instance_id);
        }
    }

    fn local_authoritative_dead(&self) -> bool {
        crate::death_respawn_ui::authoritative_dead(
            self.replica.local_entity().and_then(|entity| entity.health),
        )
    }

    fn sync_death_respawn_modal(&mut self) {
        if self.lifecycle.screen() != ClientScreen::Game {
            self.death_respawn_ui.clear();
            return;
        }
        let dead = self.local_authoritative_dead();
        self.death_respawn_ui
            .sync_modal(&mut self.message_dialog, dead);
    }

    fn resolve_modal_dialogs(&mut self) {
        let Some(result) = self.message_dialog.take_result() else {
            return;
        };
        if crate::channel_ui::owns(result) {
            // The loading dialog stays until the move ends either way.
            if result.id == crate::channel_ui::CHANNEL_TRANSFER_DIALOG_ID
                && let Some(channel) = self.lifecycle.view().transferring_to
            {
                let _ = self
                    .message_dialog
                    .open(crate::channel_ui::transfer_dialog(channel));
            }
            return;
        }
        #[cfg(feature = "dev-diagnostics")]
        if result.id == UI_DEBUG_MESSAGE_DIALOG_ID {
            return;
        }
        let dialog_id = result.id;
        let action = result.action;
        match crate::death_respawn_ui::DeathRespawnUi::interpret_result(
            result,
            self.death_respawn_ui.respawn_pending(),
        ) {
            crate::death_respawn_ui::DeathRespawnConfirm::NotDeathDialog => {
                if dialog_id == TRANSITION_FAIL_DIALOG_ID {
                    self.pending_transition_failure = false;
                    if matches!(action, DialogAction::Confirm | DialogAction::Ok) {
                        self.request_disconnect();
                    }
                } else if let Some(item_instance_id) =
                    resolve_pending_drop(&mut self.pending_drop, action)
                {
                    self.send_drop(item_instance_id);
                }
            }
            crate::death_respawn_ui::DeathRespawnConfirm::SendRespawn => {
                let sent = self
                    .network
                    .as_ref()
                    .is_some_and(|network| network.try_send_respawn());
                if sent {
                    self.death_respawn_ui.note_respawn_sent();
                } else {
                    self.death_respawn_ui.note_respawn_send_failed();
                }
                self.sync_death_respawn_modal();
            }
            crate::death_respawn_ui::DeathRespawnConfirm::IgnoredPending => {
                self.sync_death_respawn_modal();
            }
        }
    }

    fn resolve_drop_dialog(&mut self) {
        self.resolve_modal_dialogs();
    }

    fn resolve_equipment_drag(&mut self, source: DragSource, cursor: Option<[f32; 2]>) {
        let Some(cursor) = cursor else {
            return;
        };
        let Some((viewport, pixels_per_unit)) = self.production_ui_metrics() else {
            return;
        };
        let destination = match self.equipment_window.slot_at(cursor) {
            Some(slot) => DragDestination::Equipment(slot),
            None if self
                .equipment_window
                .contains_window(cursor, viewport, pixels_per_unit) =>
            {
                DragDestination::EquipmentWindow
            }
            None if self
                .inventory_window
                .contains_window(cursor, viewport, pixels_per_unit) =>
            {
                DragDestination::Inventory
            }
            None => DragDestination::Outside,
        };
        let inventory_equipment_slot = match source {
            DragSource::Inventory(item_instance_id) => self
                .lifecycle
                .view()
                .inventory
                .iter()
                .find(|entry| entry.item_instance_id == item_instance_id)
                .and_then(|entry| self.registry.equipment_by_id(entry.definition))
                .map(|definition| definition.slot as u8),
            DragSource::Equipped(_) => None,
        };
        self.dispatch_drag_resolution(resolve_drag(source, destination, inventory_equipment_slot));
    }

    fn handle_item_click(&mut self, target: ItemClickTarget) {
        let now = Instant::now();
        let is_double = is_item_double_click(self.last_item_click, target, now);
        self.last_item_click = (!is_double).then_some((target, now));
        if is_double {
            let inventory_equipment_slot = match target {
                ItemClickTarget::Inventory(item_instance_id) => self
                    .lifecycle
                    .view()
                    .inventory
                    .iter()
                    .find(|entry| entry.item_instance_id == item_instance_id)
                    .and_then(|entry| self.registry.equipment_by_id(entry.definition))
                    .map(|definition| definition.slot as u8),
                ItemClickTarget::Equipped(_) => None,
            };
            self.dispatch_drag_resolution(resolve_item_double_click(
                target,
                inventory_equipment_slot,
            ));
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn send_debug_equip(&mut self, authored: &str) {
        let Some(def) = self.registry.equipment(authored) else {
            eprintln!("8E_EQUIP unknown authored id {authored}");
            return;
        };
        if self.network.is_none() {
            return;
        }
        let slot = def.slot as u8;
        let seq = self.next_equipment_seq();
        let sent = self.network.as_ref().is_some_and(|network| {
            network.try_send_equip(purgatory_protocol::EquipRequest {
                seq,
                slot,
                // The diagnostics command predates owner-private inventory.
                // It cannot authorize an item without an inventory instance.
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(0),
            })
        });
        if !sent {
            eprintln!("8E_EQUIP send failed seq={seq} id={authored}");
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn send_debug_equip_item(&mut self, item_instance_id: purgatory_common::ItemInstanceId) {
        if !self
            .lifecycle
            .view()
            .inventory
            .iter()
            .any(|entry| entry.item_instance_id == item_instance_id)
        {
            eprintln!("11E_EQUIP item is no longer in synchronized inventory: {item_instance_id}");
            return;
        }
        let seq = self.next_equipment_seq();
        let sent = self.network.as_ref().is_some_and(|network| {
            network.try_send_equip(purgatory_protocol::EquipRequest {
                seq,
                slot: purgatory_simulation::EquipmentSlot::Weapon as u8,
                item_instance_id,
            })
        });
        if !sent {
            eprintln!("11E_EQUIP send failed seq={seq} item={item_instance_id}");
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn send_debug_unequip(&mut self, slot: u8) {
        if purgatory_simulation::EquipmentSlot::from_u8(slot).is_none() {
            return;
        }
        if self.network.is_none() {
            return;
        }
        let seq = self.next_equipment_seq();
        let sent = self.network.as_ref().is_some_and(|network| {
            network.try_send_unequip(purgatory_protocol::UnequipRequest { seq, slot })
        });
        if !sent {
            eprintln!("8E_UNEQUIP send failed seq={seq} slot={slot}");
        }
    }

    /// Predicted/replica source pose. Not the drawn pose.
    fn predicted_local_pose(&self) -> Option<[f32; 2]> {
        self.presented_local_pose()
    }

    fn apply_presentation_sync_hint(&mut self) {
        if !self.prediction.active() {
            self.local_presentation.clear();
            return;
        }
        if self.prediction.last_sync_hard_snap() {
            self.local_presentation.request_snap();
            return;
        }
        self.local_presentation
            .absorb_correction(self.prediction.last_correction_delta());
    }

    fn finalize_local_presentation(&mut self, dt: f32) {
        let predicted = self.predicted_local_pose();
        #[cfg(feature = "dev-diagnostics")]
        let mode = self
            .debug
            .as_ref()
            .map(|d| d.ui.camera_jitter_mode)
            .unwrap_or(CameraJitterMode::Normal);
        #[cfg(feature = "dev-diagnostics")]
        if mode != self.last_jitter_mode {
            self.local_presentation.request_snap();
            self.last_jitter_mode = mode;
        }
        #[cfg(feature = "dev-diagnostics")]
        let use_raw = mode.use_raw_presentation();
        #[cfg(not(feature = "dev-diagnostics"))]
        let use_raw = false;
        let render_target = if use_raw {
            predicted
        } else if let Some(pose) = predicted {
            let vel = self.prediction.last_tick_velocity();
            let current_tick = self.prediction.tick_pose().unwrap_or(pose);
            Some(compose_local_render_pose(
                pose,
                self.prediction.prev_tick_pose(),
                current_tick,
                vel,
                self.clock.remainder(),
            ))
        } else {
            None
        };
        let presented = if use_raw {
            render_target
        } else {
            let p = self.local_presentation.step(render_target, dt);
            debug_assert_eq!(p, self.local_presentation.pose());
            p
        };
        let extra_dx = match (predicted, render_target) {
            (Some(p), Some(r)) => r[0] - p[0],
            _ => 0.0,
        };
        let tick_y = self
            .prediction
            .tick_pose()
            .or(predicted)
            .map(|p| p[1])
            .unwrap_or(0.0);
        let prev_y = self
            .prediction
            .prev_tick_pose()
            .map(|p| p[1])
            .unwrap_or(tick_y);
        let delta = if self.reconciled_this_frame {
            self.prediction.last_correction_delta()
        } else {
            [0.0, 0.0]
        };
        self.frame_local = FrameLocalPose {
            predicted,
            presented,
            replica: self.replica.local_entity().map(|e| e.position),
            velocity: self.prediction.last_tick_velocity(),
            extra_dx,
            interp_alpha: remainder_alpha(self.clock.remainder()),
            prev_y,
            tick_y,
            auth_tick: self.replica.last_server_tick(),
            replica_seq: self.replica.last_sequence().unwrap_or(0),
            correction_delta: delta,
            reconciled: self.reconciled_this_frame,
        };
    }

    fn apply_observer_baseline_if_due(&mut self) -> Result<(), String> {
        let observer = self.replica.observer_address();
        match map_transition_step(
            self.replica.last_sequence().is_some(),
            self.last_observer,
            observer,
            self.map_fade.is_idle(),
            self.map_fade.allows_baseline_swap(),
            self.replica.local_entity().is_some(),
        ) {
            MapTransitionStep::None | MapTransitionStep::WaitFade => Ok(()),
            MapTransitionStep::StartFadeOut => {
                if self.map_fade.begin_transition(
                    TransitionKind::Map,
                    self.last_observer.unwrap_or(observer),
                    observer,
                    self.presented_local_pose(),
                ) {
                    println!(
                        "6C_PORTAL fade_start reason=authoritative_transition from={:?} to={:?} epoch={} tick={} seq={:?}",
                        self.last_observer,
                        observer,
                        self.replica.observer_epoch(),
                        self.replica.last_server_tick(),
                        self.replica.last_sequence()
                    );
                    println!(
                        "6D_LABEL hide maps_aligned=false fade=FadeOut epoch={} reason=unaligned_presentation_world",
                        self.replica.observer_epoch()
                    );
                }
                Ok(())
            }
            MapTransitionStep::StartMembershipFadeOut => {
                if self.map_fade.begin_transition(
                    TransitionKind::Membership,
                    self.last_observer.unwrap_or(observer),
                    observer,
                    self.presented_local_pose(),
                ) {
                    println!(
                        "6D_CHANNEL fade_start from={:?} to={:?} epoch={} pose={:?}",
                        self.last_observer,
                        observer,
                        self.replica.observer_epoch(),
                        self.presented_local_pose()
                    );
                }
                Ok(())
            }
            MapTransitionStep::RetargetAddress => self.retarget_local_address(observer),
            MapTransitionStep::FirstBaseline | MapTransitionStep::SwapBaseline => {
                self.rebuild_local_map(observer)
            }
        }
    }

    fn retarget_local_address(&mut self, observer: (u32, u32, u32)) -> Result<(), String> {
        let Some(last) = self.last_observer else {
            return self.rebuild_local_map(observer);
        };
        if last.0 != observer.0 {
            return self.rebuild_local_map(observer);
        }
        let from = WorldAddress::new(
            MapId::from_raw(last.0),
            ChannelId::from_raw(last.1),
            InstanceId::from_raw(last.2),
        );
        let to = WorldAddress::new(
            MapId::from_raw(observer.0),
            ChannelId::from_raw(observer.1),
            InstanceId::from_raw(observer.2),
        );
        if !self.world.rebind_map_address(from, to) {
            println!(
                "6D_CHANNEL retarget_failed from={from} to={to} epoch={} (no geometry rebuild during membership fade)",
                self.replica.observer_epoch()
            );
            return Ok(());
        }
        self.last_observer = Some(observer);
        self.pending_camera_commit = Some(CameraCommit::PreservePose);
        println!(
            "6D_CHANNEL retarget from={from} to={to} epoch={} fade={} pose={:?}",
            self.replica.observer_epoch(),
            self.map_fade.debug_phase(),
            self.world.player_body().map(|b| b.position)
        );
        Ok(())
    }

    fn rebuild_local_map(&mut self, observer: (u32, u32, u32)) -> Result<(), String> {
        let Some(auth) = self.replica.local_entity() else {
            println!(
                "6D_POSE swap_deferred reason=no_self_enter epoch={} observer={:?}",
                self.replica.observer_epoch(),
                observer
            );
            return Ok(());
        };
        let address = WorldAddress::new(
            MapId::from_raw(observer.0),
            ChannelId::from_raw(observer.1),
            InstanceId::from_raw(observer.2),
        );
        let plan = geometry_plan(&self.registry, address.map, address).map_err(|err| {
            format!(
                "PURGATORY client missing map content for MapId {}: {err}",
                observer.0
            )
        })?;
        self.world = World::new();
        self.world.instantiate_map(&plan).map_err(|err| {
            format!(
                "PURGATORY client failed to instantiate MapId {}: {err:?}",
                observer.0
            )
        })?;
        let Some(seeded) = spawn_local_player_from_replica(&mut self.world, address, &self.replica)
        else {
            println!(
                "6D_POSE swap_deferred reason=spawn_failed epoch={} auth=({:.3},{:.3})",
                self.replica.observer_epoch(),
                auth.position[0],
                auth.position[1]
            );
            return Ok(());
        };
        self.interp.clear();
        self.prediction.clear();
        self.prediction
            .sync_from_replica(&self.replica, &mut self.world, self.clock.tick().get());
        self.local_presentation.request_snap();
        let local_pose = self
            .world
            .player_body()
            .map(|b| b.position)
            .unwrap_or(seeded);
        self.last_observer = Some(observer);
        self.pending_camera_commit = Some(CameraCommit::SnapToPlayer);
        let epoch = self.replica.observer_epoch();
        println!(
            "6C_PORTAL map_ready MapId={} address={} epoch={} tick={} fade_swap=true",
            observer.0,
            address,
            epoch,
            self.replica.last_server_tick()
        );
        println!(
            "6D_POSE map_swapped epoch={} pose=({:.3},{:.3}) auth=({:.3},{:.3}) pred_active={}",
            epoch,
            local_pose[0],
            local_pose[1],
            auth.position[0],
            auth.position[1],
            self.prediction.active()
        );
        println!(
            "6C_TRACE local_map MapId={} address={} name={}",
            observer.0,
            address,
            self.registry
                .map_by_map_id(address.map)
                .map(|m| m.debug_name.as_str())
                .unwrap_or("-")
        );
        Ok(())
    }

    fn maybe_notify_transition_ready(&mut self) {
        if self.map_fade.is_idle() {
            return;
        }
        let flags = self.readiness_flags();
        self.map_fade.set_flags(flags);
        match self.map_fade.kind() {
            TransitionKind::Map => {
                if flags.map_complete() && self.map_fade.destination_ready().is_none() {
                    let local_pose = self.presented_local_pose().unwrap_or([0.0, 0.0]);
                    self.map_fade.notify_destination_ready(DestinationReady {
                        epoch: self.replica.observer_epoch(),
                        local_pose,
                    });
                    println!(
                        "6D_POSE destination_ready epoch={} pose=({:.3},{:.3}) pred_active={}",
                        self.replica.observer_epoch(),
                        local_pose[0],
                        local_pose[1],
                        self.prediction.active()
                    );
                    println!(
                        "6D_LABEL show maps_aligned=true fade={} dest_ready=true epoch={} pose=({:.3},{:.3})",
                        self.map_fade.debug_phase(),
                        self.replica.observer_epoch(),
                        local_pose[0],
                        local_pose[1]
                    );
                }
            }
            TransitionKind::Membership => {
                if flags.membership_complete() && self.map_fade.membership_ready().is_none() {
                    let addr = self.replica.observer_address();
                    self.map_fade.notify_membership_ready(MembershipReady {
                        epoch: self.replica.observer_epoch(),
                        address: addr,
                    });
                    println!(
                        "6D_CHANNEL membership_ready epoch={} address={:?} pose={:?}",
                        self.replica.observer_epoch(),
                        addr,
                        self.presented_local_pose()
                    );
                }
            }
        }
    }

    fn readiness_flags(&self) -> ReadinessFlags {
        let observer = self.replica.observer_address();
        let observer_address = WorldAddress::new(
            MapId::from_raw(observer.0),
            ChannelId::from_raw(observer.1),
            InstanceId::from_raw(observer.2),
        );
        let dest = self.map_fade.dest_address();
        let dest_set = dest != (0, 0, 0);
        let transition_active = !self.map_fade.is_idle();
        let observer_accepted = !dest_set || observer == dest;
        let presentation_matches = self.last_observer == Some(observer);
        let self_entity = self.replica.local_entity();
        let local_pose = self.presented_local_pose();
        let auth_pose = self_entity.map(|e| e.position);
        let visuals_ready = self
            .last_observer
            .map(|observer| {
                self.map_presentations
                    .presentation_loaded(MapId::from_raw(observer.0), &self.registry)
            })
            .unwrap_or(false);
        // Safe Point arrival is authoritative. Comparing with the Fade Out
        // start pose leaves local_seeded false for the whole hold whenever
        // the player was not already standing on that point.
        let pose_ok = presented_pose_seeded(auth_pose, local_pose);
        ReadinessFlags {
            observer_accepted,
            epoch_applied: self.replica.last_sequence().is_some() && observer_accepted,
            geometry_ready: presentation_matches && self.world.map_instantiated(observer_address),
            visuals_ready,
            self_baseline: self_entity.is_some(),
            local_seeded: pose_ok,
            prediction_synced: presentation_matches,
            camera_ready: !transition_active
                || (presentation_matches
                    && self.camera_ready_for_transition(self.map_fade.kind(), local_pose)),
            old_replicas_cleared: presentation_matches || self.interp.poses().is_empty(),
            presentation_matches,
            frame_ready: !transition_active || self.current_transition_frame_matches(local_pose),
            session_closed: world_interaction_cleared_for_membership(self.ui_runtime.kind().name()),
        }
    }

    fn trace_replica_apply_once(&mut self) {
        if self.trace_replica_apply {
            return;
        }
        self.trace_replica_apply = true;
        let mut n = 0u32;
        for entity in self.replica.iter() {
            if entity.kind != ReplicatedKind::Interactable && entity.kind != ReplicatedKind::Portal
            {
                continue;
            }
            n += 1;
            println!(
                "6B_TRACE replica_apply id={} kind={:?} pos=({:.3},{:.3})",
                entity.entity_id, entity.kind, entity.position[0], entity.position[1]
            );
        }
        if n == 0 {
            println!(
                "6B_TRACE replica_apply interactable_count=0 entities={} seq={:?} malformed={}",
                self.replica.len(),
                self.replica.last_sequence(),
                self.snapshot_malformed
            );
        }
    }

    fn note_replica_interactable_lifetime(&mut self) {
        let n = replica_interactable_count(&self.replica);
        if self.last_replica_interactables > 0 && n == 0 {
            println!(
                "6B_TRACE replica_lost_interactables before={} after=0 seq={:?} screen={:?}",
                self.last_replica_interactables,
                self.replica.last_sequence(),
                self.lifecycle.screen()
            );
        }
        self.last_replica_interactables = n;
    }

    fn trace_scene_once(
        &mut self,
        camera: &Camera,
        local_pose: Option<[f32; 2]>,
        interactable_quads: usize,
        total_quads_before_upload: usize,
    ) {
        if self.trace_scene {
            return;
        }
        if self.replica.applied == 0 {
            return;
        }
        self.trace_scene = true;
        let mut n = 0u32;
        for entity in self.replica.iter() {
            if entity.kind != ReplicatedKind::Interactable && entity.kind != ReplicatedKind::Portal
            {
                continue;
            }
            n += 1;
            let ndc = camera.world_to_ndc(entity.position);
            println!(
                "6B_TRACE scene_quad id={} pos=({:.3},{:.3}) ndc=({:.3},{:.3}) camera=({:.3},{:.3}) player={:?} viewport=({:.3},{:.3})",
                entity.entity_id,
                entity.position[0],
                entity.position[1],
                ndc[0],
                ndc[1],
                camera.position[0],
                camera.position[1],
                local_pose,
                camera.viewport_width,
                camera.viewport_height
            );
        }
        if n == 0 {
            println!(
                "6B_TRACE scene_quad interactable_count=0 camera=({:.3},{:.3}) player={:?}",
                camera.position[0], camera.position[1], local_pose
            );
        }
        println!("6B_TRACE rendered_interactable_quads={interactable_quads}");
        if total_quads_before_upload > MAX_QUADS {
            println!("6B_TRACE quad_truncation total={total_quads_before_upload} max={MAX_QUADS}");
        }
    }

    fn sync_roster_preview(&mut self) {
        use crate::character_presentation::{EquipmentView, equipment_view_from_pairs};
        use crate::frontend_runtime::CharacterSlotState;
        for (index, slot) in self
            .frontend_runtime
            .character_area
            .slots
            .iter()
            .enumerate()
        {
            let view = match slot {
                CharacterSlotState::Occupied { character_id, .. } => {
                    equipment_view_from_pairs(self.frontend_runtime.appearance_pairs(*character_id))
                }
                CharacterSlotState::Empty => EquipmentView::empty_present(),
            };
            self.frontend_base_preview.set_roster_equipment(index, view);
        }
    }

    fn poll_lobby(&mut self) {
        use crate::frontend_runtime::CreationState;
        use crate::lobby_browse::{CreateFollowup, LobbyError, LobbyEvent};
        let Some(event) = self.lobby.as_mut().and_then(|lobby| lobby.poll()) else {
            return;
        };
        match event {
            LobbyEvent::SignedIn { directory } => {
                let directory = directory.unwrap_or(purgatory_protocol::ChannelDirectory {
                    availability: purgatory_protocol::ChannelDirectoryAvailability::Unavailable,
                    current_channel: 0,
                    channels: Vec::new(),
                });
                let unavailable = directory.channels.is_empty()
                    && matches!(
                        directory.availability,
                        purgatory_protocol::ChannelDirectoryAvailability::Unavailable
                    );
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.note_open();
                    lobby.notice = if unavailable {
                        "The channel directory is unavailable. This Lobby session is still signed in."
                            .into()
                    } else {
                        "Choose a channel. This does not join it.".into()
                    };
                }
                self.frontend_runtime
                    .account_directory_ready(directory, &mut self.frontend_scene);
            }
            LobbyEvent::Directory(directory) => {
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.notice = "Choose a channel. This does not join it.".into();
                }
                self.frontend_runtime
                    .account_directory_ready(directory, &mut self.frontend_scene);
            }
            LobbyEvent::Roster {
                channel,
                cards,
                from_create,
            } => {
                let pending =
                    self.frontend_runtime.character_area.creation == CreationState::Pending;
                let before = self
                    .lobby
                    .as_ref()
                    .map(|lobby| lobby.ids_before_create().to_vec())
                    .unwrap_or_default();
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.note_roster_ids(
                        &cards
                            .iter()
                            .map(|card| card.character_id.raw())
                            .collect::<Vec<_>>(),
                    );
                }
                let reconcile = self.lobby.as_mut().and_then(|lobby| lobby.take_reconcile());
                let keep_pending = pending && !from_create && reconcile.is_none();
                self.frontend_runtime.show_lobby_roster(
                    &cards,
                    channel,
                    &mut self.frontend_scene,
                    keep_pending,
                );
                if keep_pending {
                    return;
                }
                let newcomers: Vec<_> = cards
                    .iter()
                    .filter(|card| !before.contains(&card.character_id.raw()))
                    .map(|card| card.character_id)
                    .collect();
                let newcomer_ids: Vec<u64> = newcomers.iter().map(|id| id.raw()).collect();
                if from_create {
                    if crate::lobby_browse::select_created_character(true, &newcomer_ids).is_some()
                    {
                        let created = newcomers[0];
                        self.frontend_runtime.character_area.selected_id = Some(created);
                        self.frontend_runtime.character_area.selected_slot = self
                            .frontend_runtime
                            .character_area
                            .slots
                            .iter()
                            .position(|slot| {
                                matches!(
                                    slot,
                                    crate::frontend_runtime::CharacterSlotState::Occupied {
                                        character_id,
                                        ..
                                    } if *character_id == created
                                )
                            })
                            .map(|index| index as u8);
                        if let Some(lobby) = self.lobby.as_mut() {
                            lobby.notice =
                                "Character created. Enter World is not connected.".into();
                        }
                    } else if from_create && !newcomers.is_empty() {
                        if let Some(lobby) = self.lobby.as_mut() {
                            lobby.notice = "Character created. Select it from the roster.".into();
                        }
                    } else {
                        self.frontend_runtime.note_creation_unknown();
                        if let Some(lobby) = self.lobby.as_mut() {
                            lobby.notice =
                                "Creation was not confirmed. Check the roster before trying again."
                                    .into();
                        }
                    }
                } else if reconcile == Some(LobbyError::OutcomeUnknown) {
                    self.frontend_runtime.note_creation_unknown();
                    if let Some(lobby) = self.lobby.as_mut() {
                        lobby.notice =
                            "Creation was not confirmed. Check the roster before trying again."
                                .into();
                    }
                } else if let Some(lobby) = self.lobby.as_mut() {
                    lobby.notice =
                        "Roster loaded from the Lobby. Enter World is not connected.".into();
                }
            }
            LobbyEvent::Committed { character_id } => {
                let draft = self.frontend_runtime.character_area.draft.clone();
                if let Some(draft) = draft {
                    self.frontend_runtime.note_committed_character(
                        purgatory_common::CharacterId::from_raw(character_id),
                        draft.name,
                        draft.slot,
                    );
                } else {
                    self.frontend_runtime.character_area.creation = CreationState::Idle;
                }
                let channel = self.frontend_runtime.selected_channel();
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.notice =
                        "Character created. The roster list could not be refreshed.".into();
                    lobby.roster(channel);
                }
            }
            LobbyEvent::Admitted {
                channel,
                address,
                server_name,
                ticket,
            } => {
                let Some(character_id) = self.admission_character else {
                    if let Some(lobby) = self.lobby.as_mut() {
                        lobby.notice = "Admission arrived without a selected character.".into();
                    }
                    self.frontend_runtime.enter_rejected(
                        purgatory_protocol::CharacterEnterRejection::InvalidSelection,
                    );
                    return;
                };
                let login = LoginRequest::Admission {
                    address,
                    server_name,
                    channel,
                    ticket: ticket.into_bytes(),
                    character_id,
                };
                self.pending_admission = Some(login.clone());
                self.admission_tries = 0;
                self.start_admission_connect(login);
            }
            LobbyEvent::Failed { error } => {
                let pending = self.frontend_runtime.create_in_flight();
                if error.ends_session() {
                    if let Some(lobby) = self.lobby.as_mut() {
                        lobby.notice = error.notice().to_string();
                    }
                    if pending {
                        self.frontend_runtime.create_result(
                            &purgatory_protocol::CreateCharacterResult::Rejected(
                                error.create_rejection(),
                            ),
                        );
                    }
                    self.frontend_runtime.disconnected(&mut self.frontend_scene);
                } else if pending
                    && error
                        .follow_create(self.lobby.as_ref().is_some_and(|lobby| lobby.reconciling()))
                        == CreateFollowup::ReadOnce
                {
                    let channel = self.frontend_runtime.selected_channel();
                    if let Some(lobby) = self.lobby.as_mut() {
                        lobby.arm_reconcile(error);
                        lobby.notice = error.notice().to_string();
                        lobby.roster(channel);
                    }
                } else {
                    if pending {
                        self.frontend_runtime.create_result(
                            &purgatory_protocol::CreateCharacterResult::Rejected(
                                error.create_rejection(),
                            ),
                        );
                    }
                    if let Some(lobby) = self.lobby.as_mut() {
                        lobby.notice = error.notice().to_string();
                    }
                    self.frontend_runtime.login_rejected();
                    if self.admission_character.is_some() && self.pending_admission.is_none() {
                        self.admission_character = None;
                        self.frontend_runtime.enter_rejected(
                            purgatory_protocol::CharacterEnterRejection::GameplayEnterFailure,
                        );
                    }
                }
            }
            LobbyEvent::Closed => {}
        }
    }

    fn lobby_frontend_action(&mut self, action: crate::frontend_runtime::FrontendAction) {
        use crate::frontend_runtime::{CreationState, FrontendAction, FrontendSession};
        if action == FrontendAction::EnterWorld {
            self.frontend_runtime.act(action, &mut self.frontend_scene);
            return;
        }
        if action == FrontendAction::ContinueFromLogin
            && self.frontend_runtime.session != FrontendSession::Ready
        {
            if let Some((username, password, register)) =
                self.frontend_ui.account_discover_request(&self.dev_login)
            {
                self.frontend_runtime.retire_account_operations();
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.abandon_create();
                    lobby.open_account(username, password, register);
                }
                self.frontend_runtime.session = FrontendSession::Pending;
                return;
            }
            if let Some(crate::network::state::LoginRequest::Dev { name, .. }) =
                self.frontend_ui.take_login_request(&self.dev_login)
            {
                self.frontend_runtime.retire_account_operations();
                if let Some(lobby) = self.lobby.as_mut() {
                    lobby.abandon_create();
                    lobby.open_dev(name);
                }
                self.frontend_runtime.session = FrontendSession::Pending;
            }
            return;
        }
        if action == FrontendAction::Back
            && self.frontend_runtime.visible_stage()
                == Some(crate::frontend_runtime::FrontendStage::ChannelSelect)
        {
            if let Some(lobby) = self.lobby.as_mut() {
                lobby.close();
            }
            self.frontend_runtime.disconnected(&mut self.frontend_scene);
            return;
        }
        let can_create = self.frontend_runtime.character_area.can_create();
        let selected_before = self.frontend_runtime.selected_channel();
        self.frontend_runtime.act(action, &mut self.frontend_scene);
        if let FrontendAction::SelectChannel(channel) = action
            && self.frontend_runtime.selected_channel() == Some(channel)
            && selected_before != Some(channel)
            && let Some(lobby) = self.lobby.as_mut()
        {
            lobby.roster(Some(channel));
        }
        if action == FrontendAction::RetryChannels
            && let Some(lobby) = self.lobby.as_mut()
        {
            lobby.refresh_directory();
        }
        if action == FrontendAction::CreateCharacter
            && can_create
            && self.frontend_runtime.character_area.creation == CreationState::Pending
        {
            let name = self
                .frontend_runtime
                .character_area
                .draft
                .as_ref()
                .map(|draft| draft.name.clone())
                .unwrap_or_default();
            let channel = self.frontend_runtime.selected_channel();
            if let Some(lobby) = self.lobby.as_mut() {
                lobby.create(channel, name);
            }
        }
    }

    fn frontend_action(&mut self, action: crate::frontend_runtime::FrontendAction) {
        if self.frontend_runtime.handoff != crate::frontend_runtime::EnterHandoff::Idle {
            return;
        }
        use crate::frontend_runtime::{CreationState, FrontendAction, FrontendSession};
        if self.lobby.is_some() {
            self.lobby_frontend_action(action);
            return;
        }
        if action == FrontendAction::ContinueFromLogin
            && self.frontend_runtime.session != FrontendSession::Ready
        {
            if self
                .frontend_ui
                .account_discover_request(&self.dev_login)
                .is_some()
            {
                self.request_account_discover();
            } else if purgatory_common::DevLogin::parse(&self.dev_login).is_ok() {
                self.frontend_runtime.retire_account_operations();
                self.request_connect();
            }
            return;
        }
        if action == FrontendAction::Back
            && self.frontend_runtime.visible_stage()
                == Some(crate::frontend_runtime::FrontendStage::ChannelSelect)
        {
            self.request_disconnect();
            return;
        }
        let can_create = self.frontend_runtime.character_area.can_create();
        let selected_before = self.frontend_runtime.selected_channel();
        self.frontend_runtime.act(action, &mut self.frontend_scene);
        if let FrontendAction::SelectChannel(channel) = action {
            let selected_now = self.frontend_runtime.selected_channel() == Some(channel);
            if selected_now
                && selected_before != Some(channel)
                && (self.frontend_runtime.account_channel != Some(channel)
                    || self.frontend_runtime.session != FrontendSession::Ready)
            {
                self.request_connect_selected_channel(channel);
            }
        }
        if action == FrontendAction::RetryChannels
            && self.frontend_runtime.begin_channel_discovery()
        {
            let sent = self
                .network
                .as_ref()
                .is_some_and(|net| net.request_list_channels());
            if sent {
                self.note_channel_list_request();
            } else {
                self.frontend_runtime.finish_channel_discovery();
            }
        }
        if action == FrontendAction::CreateCharacter
            && can_create
            && self.frontend_runtime.character_area.creation == CreationState::Pending
        {
            let name = self
                .frontend_runtime
                .character_area
                .draft
                .as_ref()
                .unwrap()
                .name
                .clone();
            let sent = self.network.as_ref().is_some_and(|net| {
                net.try_send(NetworkCommand::CreateCharacter {
                    attempt_id: self.lifecycle.view().active_attempt,
                    name,
                })
            });
            if !sent {
                self.frontend_runtime.create_result(
                    &purgatory_protocol::CreateCharacterResult::Rejected(
                        purgatory_protocol::CharacterCreateRejection::StorageFailure,
                    ),
                );
            }
        }
    }

    fn begin_lobby_entry(&mut self, character_id: purgatory_common::CharacterId) {
        self.admission_character = Some(character_id);
        if let Some(login) = self.pending_admission.clone() {
            self.admission_tries = 0;
            self.start_admission_connect(login);
            return;
        }
        if let Some(lobby) = self.lobby.as_mut() {
            lobby.enter(character_id.raw());
        }
    }

    fn start_admission_connect(&mut self, login: LoginRequest) {
        if !self.lifecycle.view().can_connect() {
            return;
        }
        let Some(id) = self.lifecycle.try_begin_connect() else {
            return;
        };
        self.frontend_runtime.session = crate::frontend_runtime::FrontendSession::Pending;
        println!("PURGATORY admission connect attempt={id}");
        let sent = self.network.as_ref().is_some_and(|net| {
            net.try_send(NetworkCommand::Connect {
                attempt_id: id,
                login,
            })
        });
        if !sent {
            eprintln!("PURGATORY admission connect failed attempt={id} reason=command dropped");
            self.lifecycle.fail_unsent_connect();
            self.frontend_runtime
                .enter_rejected(purgatory_protocol::CharacterEnterRejection::GameplayEnterFailure);
        }
    }

    fn finish_lobby_admission(&mut self) {
        if self.pending_admission.is_none() && self.admission_character.is_none() {
            return;
        }
        self.pending_admission = None;
        self.admission_character = None;
        self.admission_tries = 0;
        if let Some(lobby) = self.lobby.as_mut() {
            lobby.close();
        }
    }

    /// Keep the Lobby session. Retry the same ticket once after a lost reply.
    /// A refusal drops the ticket so the next Enter World can ask for another.
    fn retry_or_keep_admission(&mut self, kind: crate::network::NetworkFailureKind) -> bool {
        use crate::network::NetworkFailureKind as Kind;
        if self.pending_admission.is_none() && self.admission_character.is_none() {
            return false;
        }
        if matches!(kind, Kind::ClientRequestedDisconnect | Kind::LocalShutdown) {
            self.pending_admission = None;
            self.admission_character = None;
            self.admission_tries = 0;
            return false;
        }
        let refused = matches!(
            kind,
            Kind::Unauthenticated
                | Kind::ProtocolRejected
                | Kind::VersionMismatch
                | Kind::MalformedMessage
                | Kind::UnexpectedMessage
                | Kind::AlreadyConnected
                | Kind::AccountAlreadyLoggedIn
                | Kind::UnknownUser
        );
        if refused {
            self.pending_admission = None;
            self.admission_tries = 0;
        }
        let retryable = matches!(
            kind,
            Kind::ConnectFailed
                | Kind::TransportLost
                | Kind::HandshakeTimeout
                | Kind::IdleTimeout
                | Kind::InternalNetworkError
        );
        if retryable
            && self.admission_tries < 1
            && let Some(login) = self.pending_admission.clone()
        {
            self.admission_tries = self.admission_tries.saturating_add(1);
            self.start_admission_connect(login);
            return true;
        }
        self.frontend_runtime
            .enter_rejected(purgatory_protocol::CharacterEnterRejection::GameplayEnterFailure);
        if let Some(lobby) = self.lobby.as_mut() {
            lobby.notice = if self.pending_admission.is_some() {
                "The channel did not confirm entry. Enter World retries this admission.".into()
            } else {
                "The channel refused entry. The Lobby session is still open.".into()
            };
        }
        true
    }

    fn request_connect(&mut self) {
        if !self.lifecycle.view().can_connect() {
            return;
        }
        let Some(login) = self.frontend_ui.take_login_request(&self.dev_login) else {
            return;
        };
        let Some(id) = self.lifecycle.try_begin_connect() else {
            return;
        };
        self.frontend_runtime.session = crate::frontend_runtime::FrontendSession::Pending;
        println!("PURGATORY connect requested attempt={id}");
        let sent = self.network.as_ref().is_some_and(|net| {
            net.try_send(NetworkCommand::Connect {
                attempt_id: id,
                login: login.clone(),
            })
        });
        if !sent {
            eprintln!("PURGATORY connection failed attempt={id} reason=command dropped");
            self.lifecycle.fail_unsent_connect();
            self.frontend_runtime.disconnected(&mut self.frontend_scene);
        }
    }

    fn request_account_discover(&mut self) {
        if !self.lifecycle.view().can_connect() {
            return;
        }
        let Some((username, password, register)) =
            self.frontend_ui.account_discover_request(&self.dev_login)
        else {
            return;
        };
        let Some(id) = self.lifecycle.try_begin_connect() else {
            return;
        };
        self.frontend_runtime.session = crate::frontend_runtime::FrontendSession::Pending;
        self.frontend_runtime.login_directory = None;
        let _ = self.frontend_runtime.begin_channel_discovery();
        println!("PURGATORY account discover requested attempt={id}");
        let sent = self.network.as_ref().is_some_and(|net| {
            net.try_send(NetworkCommand::DiscoverAccount {
                attempt_id: id,
                username,
                password,
                register,
            })
        });
        if !sent {
            eprintln!("PURGATORY account discover failed attempt={id} reason=command dropped");
            self.lifecycle.fail_unsent_connect();
            self.frontend_runtime.disconnected(&mut self.frontend_scene);
        }
    }

    fn request_connect_selected_channel(&mut self, channel: u32) {
        if self.frontend_runtime.account_channel == Some(channel)
            && self.frontend_runtime.session == crate::frontend_runtime::FrontendSession::Ready
        {
            self.frontend_runtime.request(
                crate::frontend_runtime::FrontendStage::CharacterSelect,
                &mut self.frontend_scene,
            );
            return;
        }
        if self.pending_channel_login.is_some() || self.lifecycle.channel_admission_blocked() {
            eprintln!("PURGATORY channel {channel} not started reason=connection in progress");
            return;
        }
        let Some(login) = self
            .frontend_ui
            .take_account_login_for_channel(&self.dev_login, channel)
        else {
            eprintln!("PURGATORY channel {channel} not started reason=login unavailable");
            return;
        };
        match self.lifecycle.begin_channel_admission() {
            ChannelAdmission::Retire(previous) => {
                // Keep the destination until the retired attempt ends. Connect
                // is queued only after that terminal event.
                self.pending_channel_login = Some(login);
                self.frontend_runtime.session = crate::frontend_runtime::FrontendSession::Pending;
                self.frontend_runtime.login_directory = None;
                println!("PURGATORY channel {channel} retiring attempt={previous}");
                let sent = self
                    .network
                    .as_ref()
                    .is_some_and(|net| net.try_send(NetworkCommand::Disconnect));
                if !sent {
                    eprintln!("PURGATORY channel {channel} failed reason=disconnect dropped");
                    self.pending_channel_login = None;
                    let _ = self.lifecycle.request_disconnect();
                    self.frontend_runtime.disconnected(&mut self.frontend_scene);
                }
            }
            ChannelAdmission::Begin(id) => self.send_channel_connect(id, login),
            ChannelAdmission::Busy => {
                eprintln!("PURGATORY channel {channel} not started reason=connection in progress");
                self.frontend_runtime.disconnected(&mut self.frontend_scene);
            }
        }
    }

    fn spawn_channel_admission(&mut self, login: LoginRequest) {
        match self.lifecycle.begin_channel_admission() {
            ChannelAdmission::Begin(id) => self.send_channel_connect(id, login),
            other => {
                eprintln!("PURGATORY channel admission failed reason={other:?}");
                self.frontend_runtime.disconnected(&mut self.frontend_scene);
            }
        }
    }

    fn send_channel_connect(
        &mut self,
        id: crate::network::state::ConnectionAttemptId,
        login: LoginRequest,
    ) {
        let channel = match &login {
            LoginRequest::Dev {
                preferred_channel, ..
            }
            | LoginRequest::Account {
                preferred_channel, ..
            } => *preferred_channel,
            LoginRequest::Admission { channel, .. } => Some(*channel),
        };
        self.frontend_runtime.session = crate::frontend_runtime::FrontendSession::Pending;
        self.frontend_runtime.login_directory = None;
        println!("PURGATORY connect channel={channel:?} attempt={id}");
        let sent = self.network.as_ref().is_some_and(|net| {
            net.try_send(NetworkCommand::Connect {
                attempt_id: id,
                login,
            })
        });
        if !sent {
            eprintln!("PURGATORY connection failed attempt={id} reason=command dropped");
            self.lifecycle.fail_unsent_connect();
            self.frontend_runtime.disconnected(&mut self.frontend_scene);
        }
    }

    fn request_disconnect(&mut self) {
        self.pending_channel_login = None;
        self.pending_admission = None;
        self.admission_character = None;
        self.admission_tries = 0;
        let before = self.lifecycle.screen();
        let should_send = self.lifecycle.request_disconnect();
        self.frontend_runtime.disconnected(&mut self.frontend_scene);
        if should_send && let Some(network) = &self.network {
            let _ = network.try_send(NetworkCommand::Disconnect);
        }
        if self.lifecycle.screen() != before {
            self.on_screen_changed();
        }
    }

    #[must_use]
    fn gameplay_input_locked(&self) -> bool {
        self.frontend_runtime.gameplay_input_locked()
            || transition_gameplay_input_locked(
                self.map_fade.gameplay_input_locked(),
                self.last_observer,
                self.replica.observer_address(),
                self.replica.last_sequence().is_some(),
            )
            || (self.lifecycle.screen() == ClientScreen::Game && self.local_authoritative_dead())
    }

    /// Authoritative respawn recovery oneshot is active for the local player.
    #[must_use]
    fn local_respawn_recovery_active(&self) -> bool {
        let Some(local) = self.replica.local_player() else {
            return false;
        };
        let key = PresentationEntityKey::new(local.index, local.generation);
        self.presentation_oneshots
            .activity_of(key, self.replica.last_server_tick())
            == Some(PresentationActivity::RespawnRecovery)
    }

    fn sample_tick_input(&mut self) -> PlayerInput {
        if self.gameplay_input_locked() {
            if self.local_authoritative_dead() {
                self.actions.clear_held_locomotion();
                self.actions.clear_ability_hold();
                self.basic_attack_buffered = false;
                self.basic_attack_ready_at_tick = 0;
                self.pending_basic_attack_seq = None;
                self.prediction.clear_ability_cooldowns_on_death();
            }
            self.actions.discard_locked_edges();
            if let Some((_, player)) = self.world.player_parts_mut() {
                player.velocity = [0.0, 0.0];
            }
            PlayerInput::idle()
        } else if self.local_respawn_recovery_active() {
            // Server ignores locomotion for the recovery window. Keep held keys
            // so the first post-recovery tick can send the held direction (#146).
            self.actions.discard_locked_edges();
            if let Some((_, player)) = self.world.player_parts_mut() {
                player.velocity = [0.0, 0.0];
            }
            PlayerInput::idle()
        } else if self.dialogue_runtime.is_active() {
            self.actions.discard_dialogue_gameplay_edges();
            PlayerInput::idle()
        } else {
            self.actions.consume_tick_input()
        }
    }

    /// Send one per-tick command from the PlayerInput sample applied on this sim tick.
    fn send_intent_for_tick_input(&mut self, input: PlayerInput) -> Option<InputCommand> {
        if !self.lifecycle.gameplay_actions_allowed() {
            return None;
        }
        if !self.prediction.active() {
            return None;
        }
        self.network.as_ref()?;
        self.intent.set_epoch(self.replica.input_epoch());
        let command = self.intent.emit_tick_with_portal(
            move_axis_from_i8(input.move_axis),
            input.jump_pressed,
            input.down_held,
            self.actions.portal_held(),
        )?;
        if !self.prediction.try_push_pending(command) {
            return None;
        }
        Some(command)
    }

    /// General UI escape. Dialogue uses the existing InteractionSession close
    /// request; there is no dialogue-specific cancellation channel.
    fn poll_escape_request(&mut self) {
        if !self.actions.consume_escape_edge()
            || !self.lifecycle.gameplay_actions_allowed()
            || self.gameplay_input_locked()
        {
            return;
        }
        let UIRuntimeState::Active { session_id, target } = self.ui_runtime else {
            return;
        };
        if self.network.is_none() {
            return;
        }
        self.last_interact_request = format!("EscapeClose {session_id}");
        self.ui_runtime.begin_close(session_id, target);
        self.note_interact_runtime();
        if !self
            .network
            .as_ref()
            .expect("checked")
            .try_send_interact_close(session_id)
        {
            self.last_interact_result = "escape close send failed".into();
        }
    }

    fn try_send_dialogue_advance(&mut self, session_id: u32) -> bool {
        if self.dialogue_advance_sent_this_frame {
            return false;
        }
        let Some(network) = self.network.as_ref() else {
            return false;
        };
        self.dialogue_advance_sent_this_frame = true;
        network.try_send_dialogue_advance(session_id)
    }

    fn try_send_dialogue_choice(&mut self, request: purgatory_protocol::DialogueChoose) -> bool {
        if self.dialogue_advance_sent_this_frame {
            return false;
        }
        let Some(network) = self.network.as_ref() else {
            return false;
        };
        self.dialogue_advance_sent_this_frame = true;
        network.try_send_dialogue_choose(request)
    }

    fn poll_bubble_click_request(&mut self) {
        if let Some(index) = self.choice_click_edge.take() {
            if self.lifecycle.gameplay_actions_allowed()
                && !self.gameplay_input_locked()
                && self.dialogue_runtime.select_choice(index, &self.registry)
                && let Some(request) = self.dialogue_runtime.choice_request(&self.registry)
            {
                self.last_interact_request = format!(
                    "DialogueChoose {}:{}:{}",
                    request.session_id, request.beat_index, request.choice_index
                );
                if !self.try_send_dialogue_choice(request) {
                    self.last_interact_result = "dialogue choice send failed".into();
                }
            }
            return;
        }
        let clicked = std::mem::take(&mut self.bubble_click_edge);
        if !clicked || !self.lifecycle.gameplay_actions_allowed() || self.gameplay_input_locked() {
            return;
        }
        if self.dialogue_runtime.acceptance_pending() {
            return;
        }
        let UIRuntimeState::Active { session_id, .. } = self.ui_runtime else {
            return;
        };
        if self
            .dialogue_runtime
            .active()
            .is_some_and(|dialogue| dialogue.session_id == session_id)
        {
            self.last_interact_request = format!("DialogueClick {session_id}");
            if !self.try_send_dialogue_advance(session_id) {
                self.last_interact_result = "dialogue click send failed".into();
            }
        }
    }

    fn poll_interact_request(&mut self) {
        if !self.actions.consume_interact_edge() {
            return;
        }
        println!("6B_INTERACT input_e pressed=true");
        if !self.lifecycle.gameplay_actions_allowed() {
            self.last_interact_request = "ignored (not in Game)".into();
            println!("6B_INTERACT ignored screen={:?}", self.lifecycle.screen());
            return;
        }
        if self.gameplay_input_locked() {
            self.last_interact_request = "ignored (transition input lock)".into();
            println!("6B_INTERACT ignored reason=transition_input_lock");
            return;
        }
        if self.network.is_none() {
            self.last_interact_request = "ignored (no network)".into();
            println!("6B_INTERACT ignored reason=no_network");
            return;
        }
        match self.ui_runtime {
            UIRuntimeState::Opening { .. } | UIRuntimeState::Closing { .. } => {
                self.last_interact_request = "ignored (in flight)".into();
                println!("6B_INTERACT ignored reason=in_flight");
                return;
            }
            UIRuntimeState::Active { session_id, target } => {
                if self.dialogue_runtime.acceptance_pending() {
                    return;
                }
                if self
                    .dialogue_runtime
                    .active()
                    .is_some_and(|dialogue| dialogue.session_id == session_id)
                {
                    if self.dialogue_advance_sent_this_frame {
                        return;
                    }
                    if let Some(request) = self.dialogue_runtime.choice_request(&self.registry) {
                        self.last_interact_request = format!(
                            "DialogueChoose {}:{}:{}",
                            request.session_id, request.beat_index, request.choice_index
                        );
                        if !self.try_send_dialogue_choice(request) {
                            self.last_interact_result = "dialogue choice send failed".into();
                        }
                    } else {
                        self.last_interact_request = format!("DialogueAdvance {session_id}");
                        if !self.try_send_dialogue_advance(session_id) {
                            self.last_interact_result = "dialogue advance send failed".into();
                        }
                    }
                    return;
                }
                self.last_interact_request = format!("Close {session_id}");
                self.ui_runtime.begin_close(session_id, target);
                self.note_interact_runtime();
                println!("6B_INTERACT send InteractClose session={session_id}");
                if !self
                    .network
                    .as_ref()
                    .expect("checked")
                    .try_send_interact_close(session_id)
                {
                    self.last_interact_result = "send failed".into();
                    println!("6B_INTERACT send failed InteractClose");
                }
                return;
            }
            UIRuntimeState::Idle
            | UIRuntimeState::Rejected { .. }
            | UIRuntimeState::Closed { .. } => {}
        }
        let routing = replica_interact_routing(&self.replica);
        log_interact_routing("6B_INTERACT", &routing);
        if let Some((target, distance)) = routing.nearest_item
            && distance <= INTERACT_RANGE
        {
            self.pickup_seq = self.pickup_seq.saturating_add(1);
            let sent = self.network.as_ref().expect("checked").try_send_pickup(
                purgatory_protocol::PickupRequest {
                    seq: self.pickup_seq,
                    target,
                },
            );
            self.last_interact_request = format!("Pickup {target}");
            self.last_interact_result = if sent {
                "pickup sent".into()
            } else {
                "pickup send failed".into()
            };
            return;
        }
        match interact_open_send_target(&routing) {
            Some(target) => {
                self.last_interact_request = format!("Open {target}");
                self.ui_runtime.begin_open(target);
                self.note_interact_runtime();
                println!("6B_INTERACT send InteractOpen target={target}");
                println!("6B_INTERACT ui_state Idle -> {}", self.ui_runtime);
                if !self
                    .network
                    .as_ref()
                    .expect("checked")
                    .try_send_interact_open(target)
                {
                    self.last_interact_result = "send failed".into();
                    println!("6B_INTERACT send failed InteractOpen target={target}");
                }
            }
            None => {
                println!("6B_INTERACT send InteractOpen skipped (no in-range generic)");
                self.last_interact_request = "Open (no in-range generic)".into();
                self.last_interact_result = "none".into();
            }
        }
    }

    fn note_interact_runtime(&mut self) {
        #[cfg(feature = "dev-diagnostics")]
        {
            let next = self.ui_runtime.kind();
            if let Some(transition) =
                note_kind_change(self.last_interact_kind, next, &mut self.interact_trail)
            {
                self.interact_last_transition = Some(transition);
            }
            self.last_interact_kind = Some(next);
        }
    }

    /// Peek the next ability seq without committing. Commit only after the
    /// paired send succeeds so silent drops / enqueue failures cannot Gap the
    /// server classifier (#149 lockout).
    fn peek_ability_seq(&self) -> u32 {
        self.ability_seq.saturating_add(1)
    }

    fn commit_ability_seq(&mut self, seq: u32) {
        self.ability_seq = seq;
    }

    /// Timing of the equipped weapon's basic attack, when that ability is loaded.
    /// Punch timing remains the fallback for unarmed attacks and unknown weapons.
    fn equipped_weapon_basic_attack_timing(&self) -> Option<purgatory_simulation::AbilityTiming> {
        let weapon = self.replica.local_entity().and_then(|entity| {
            entity.equipment.and_then(|equipment| {
                equipment.get(purgatory_simulation::EquipmentSlot::Weapon as u8)
            })
        })?;
        let ability_id = purgatory_common::weapon_basic_attack(weapon)?;
        self.registry
            .ability_by_id(ability_id)
            .map(|definition| definition.timing)
    }

    fn send_ability_for_tick(&mut self, command: InputCommand) {
        let dash_requested = self.actions.consume_dash_edge();
        let strike_edge = self.actions.consume_ability_edge();
        if self.network.is_none() {
            return;
        }

        // #147: during respawn recovery, consume Dash presses without predicting
        // or arming client cooldown (server would Busy-reject anyway).
        if self.local_respawn_recovery_active() {
            self.basic_attack_buffered = false;
            let _ = self
                .network
                .as_ref()
                .expect("checked")
                .try_send_input(command);
            return;
        }

        let client_tick = self.clock.tick().get();
        let ability_busy = self.prediction.ability_activation_locked(client_tick)
            || self
                .world
                .player_id()
                .is_some_and(|actor| self.world.player_dash_of(actor).is_some());
        let strike_ready = client_tick >= self.basic_attack_ready_at_tick;
        if strike_edge && !strike_ready {
            // Bounded one-action buffer for Basic Attack only.
            self.basic_attack_buffered = true;
        }
        // #149: held / buffered strike fire only on local cadence. Never spam
        // AbilityActivate every tick — control rate silent-drops create Gaps.
        let strike_requested = !ability_busy
            && strike_ready
            && (strike_edge || self.basic_attack_buffered || self.actions.ability_held());

        if !dash_requested && !strike_requested {
            let _ = self
                .network
                .as_ref()
                .expect("checked")
                .try_send_input(command);
            return;
        }
        if !self.lifecycle.gameplay_actions_allowed()
            || self.gameplay_input_locked()
            || self.dialogue_runtime.is_active()
        {
            let _ = self
                .network
                .as_ref()
                .expect("checked")
                .try_send_input(command);
            return;
        }

        // Dash owns the whole local ability window, not only the movement
        // frames. Do not send/predict any Ability while the authored Dash
        // active+recovery window is still live.
        if ability_busy {
            let _ = self
                .network
                .as_ref()
                .expect("checked")
                .try_send_input(command);
            return;
        }
        let requested = [
            (dash_requested, "skill.movement.dash"),
            // The client issues one generic basic-attack request; the server
            // resolves unarmed Punch versus the equipped weapon attack.
            (strike_requested, "skill.basic.strike"),
        ];
        let mut selected = None;
        for (pressed, authored) in requested {
            if !pressed {
                continue;
            }
            let Some(definition) = self.registry.ability(authored) else {
                eprintln!("ABILITY missing {authored} in pack");
                continue;
            };
            if !self
                .lifecycle
                .view()
                .ability_grants
                .contains(&definition.id)
            {
                continue;
            }

            let dash = definition.effects.iter().find_map(|effect| {
                if let purgatory_simulation::AbilityEffect::Dash {
                    speed,
                    duration_ticks,
                } = *effect
                {
                    Some((
                        speed,
                        duration_ticks,
                        definition.timing.cooldown_ticks,
                        definition
                            .timing
                            .windup_ticks
                            .saturating_add(definition.timing.active_ticks)
                            .saturating_add(definition.timing.recovery_ticks),
                    ))
                } else {
                    None
                }
            });
            if dash.is_some() && !self.prediction.dash_prediction_ready(client_tick) {
                continue;
            }
            let strike_cadence = if authored == "skill.basic.strike" {
                Some(basic_attack_cadence_ticks_for_loadout(
                    definition.timing,
                    self.equipped_weapon_basic_attack_timing(),
                ))
            } else {
                None
            };
            selected = Some((authored, definition.id, dash, strike_cadence));
            break;
        }

        let Some((authored, ability_id, dash, strike_cadence)) = selected else {
            let _ = self
                .network
                .as_ref()
                .expect("checked")
                .try_send_input(command);
            return;
        };

        let seq = self.peek_ability_seq();
        let request = purgatory_protocol::AbilityActivateRequest {
            seq,
            input_epoch: command.input_epoch,
            input_sequence: command.sequence,
            ability_id,
            selected: None,
        };

        // Predict Dash before enqueueing so a local precondition failure does
        // not create a request that can only come back as a corrective reject.
        // Do not commit ability_seq on predict failure (#149 Gap lockout).
        if authored == "skill.movement.dash"
            && let Some((speed, duration_ticks, cooldown_ticks, activation_lock_ticks)) = dash
            && !self.prediction.try_predict_dash(
                &mut self.world,
                seq,
                command,
                speed,
                duration_ticks,
                cooldown_ticks,
                activation_lock_ticks,
                client_tick,
            )
        {
            let _ = self
                .network
                .as_ref()
                .expect("checked")
                .try_send_input(command);
            return;
        }

        if !self
            .network
            .as_ref()
            .expect("checked")
            .try_send_input_with_ability(command, request)
        {
            eprintln!("9C_ABILITY paired input send failed seq={seq}");
            if authored == "skill.movement.dash" {
                let _ = self.prediction.reject_predicted_ability(
                    seq,
                    &self.replica,
                    &mut self.world,
                    client_tick,
                );
            }
            // Keep buffered strike; do not commit seq.
            return;
        }

        self.commit_ability_seq(seq);
        if authored == "skill.basic.strike" {
            self.pending_basic_attack_seq = Some(seq);
            self.basic_attack_buffered = false;
            if let Some(cadence) = strike_cadence {
                self.basic_attack_ready_at_tick = client_tick.saturating_add(cadence);
            }
        }
    }

    fn poll_portal_request(&mut self) {
        if !self.actions.consume_portal_edge() {
            return;
        }
        println!(
            "6C_PORTAL up_pressed eligible_check fade_alpha={:.3} epoch={} tick={} seq={:?}",
            self.map_fade.alpha(),
            self.replica.observer_epoch(),
            self.replica.last_server_tick(),
            self.replica.last_sequence()
        );
        if !self.lifecycle.gameplay_actions_allowed() {
            println!("6C_PORTAL up_ignored reason=not_in_game");
            return;
        }
        if self.gameplay_input_locked() {
            println!("6C_PORTAL up_ignored reason=input_gated");
            return;
        }
        if self.dialogue_runtime.is_active() {
            println!("6C_PORTAL up_ignored reason=dialogue_active");
            return;
        }
        if !self.map_fade.is_idle() {
            println!("6C_PORTAL up_ignored reason=fade_in_progress");
            return;
        }
        let Some(network) = self.network.as_ref() else {
            return;
        };
        let routing = replica_interact_routing(&self.replica);
        log_interact_routing("6C_PORTAL", &routing);
        match portal_activate_send_target(&routing) {
            Some(target) => {
                println!(
                    "6C_PORTAL send PortalActivate target={target} fade=idle presented={:?} replica={:?} pred_active={}",
                    self.presented_local_pose(),
                    self.replica.local_entity().map(|e| e.position),
                    self.prediction.active()
                );
                if !network.try_send_portal_activate(target) {
                    self.last_interact_result = "portal send failed".into();
                    println!("6C_PORTAL send_failed target={target}");
                }
            }
            None => {
                println!("6C_PORTAL send_skipped reason=not_in_activation_zone");
            }
        }
    }

    /// Focus-loss: ActionState is already released. Pair a Neutral clock step
    /// with a command when that command can be queued. A full prediction
    /// window, or an input queue that would drop the Neutral command, arms
    /// the existing HeldCancel barrier instead of minting a sequence the
    /// server will never see.
    fn on_focus_loss_input(&mut self) {
        if self.frontend_runtime.gameplay_input_locked() {
            return;
        }
        if !self.lifecycle.gameplay_actions_allowed() {
            return;
        }
        if self.network.is_none() {
            return;
        }
        let use_held_cancel = focus_loss_uses_held_cancel(
            self.prediction.pending_window_full(),
            self.network
                .as_ref()
                .is_some_and(|network| network.can_enqueue_input()),
        );
        if use_held_cancel {
            // Already-pending cancel is enough: do not append a Neutral command
            // behind a barrier, and do not mint one the queue would drop.
            if !self.prediction.cancel_pending() {
                let _ = self.try_arm_held_cancel();
            }
            return;
        }
        let Some(network) = self.network.as_ref() else {
            return;
        };
        self.clock.force_step();
        let input = PlayerInput::idle();
        self.last_input = input;
        let tick = self.clock.tick().get();
        self.prediction.tick(&mut self.world, input, tick);
        self.intent.set_epoch(self.replica.input_epoch());
        if let Some(command) = self.intent.emit_neutral()
            && self.prediction.try_push_pending(command)
        {
            let _ = network.try_send_input(command);
        }
    }

    /// ADR-0031: full send window is a HeldCancel barrier, not silent stall.
    fn send_held_cancel_if_window_full(&mut self) -> bool {
        if !self.prediction.pending_window_full() {
            return false;
        }
        self.try_arm_held_cancel()
    }

    /// Capture the immutable cancel barrier and enqueue `HeldCancel`.
    /// Returns false when a cancel is already pending or the send did not arm.
    fn try_arm_held_cancel(&mut self) -> bool {
        if self.prediction.cancel_pending() {
            return false;
        }
        let Some(network) = self.network.as_ref() else {
            return false;
        };
        let barrier = self.prediction.capture_cancel_barrier();
        if network.try_send_held_cancel() {
            self.prediction.enter_cancel_pending(barrier);
            return true;
        }
        false
    }

    fn advance_simulation(&mut self) {
        let now = Instant::now();
        let elapsed = now.saturating_duration_since(self.last_instant);
        self.last_instant = now;
        let seconds = elapsed.as_secs_f32();
        self.fps = if seconds > 0.0 { 1.0 / seconds } else { 0.0 };

        // Development time scale: scale wall elapsed into the clock only.
        // TICK_RATE_HZ / TICK_DURATION are unchanged.
        #[cfg(feature = "dev-diagnostics")]
        let scale = self.time_scale();
        #[cfg(not(feature = "dev-diagnostics"))]
        let scale = 1.0_f32;
        let scaled = if scale >= 0.999 {
            elapsed
        } else {
            let nanos = (elapsed.as_secs_f64() * f64::from(scale) * 1_000_000_000.0) as u64;
            Duration::from_nanos(nanos)
        };
        let update = self.clock.advance(scaled);
        self.last_ticks_executed = update.ticks_executed;
        let tick_after = self.clock.tick().get();
        let tick_base = tick_after.saturating_sub(u64::from(update.ticks_executed));
        #[cfg(feature = "dev-diagnostics")]
        let detector = self.debug.as_ref().is_some_and(|d| {
            d.ui.position_discontinuity_detector && self.diagnostics_demand().is_active()
        });
        #[cfg(feature = "dev-diagnostics")]
        let log_disc = self
            .debug
            .as_ref()
            .map(|d| d.ui.log_discontinuities)
            .unwrap_or(false);
        #[cfg(feature = "dev-diagnostics")]
        let verbose = self
            .debug
            .as_ref()
            .is_some_and(|d| d.ui.verbose_collision_trace && self.diagnostics_demand().is_active());
        #[cfg(not(feature = "dev-diagnostics"))]
        let verbose = false;
        if update.ticks_executed > 1 {
            self.prediction
                .on_hitch_discontinuity(&self.replica, &mut self.world, tick_after);
            self.local_presentation.request_snap();
            if self.send_held_cancel_if_window_full() {
                return;
            }
            if !self.prediction.pending_window_full() {
                let input = self.sample_tick_input();
                self.last_input = input;
                if let Some(command) = self.send_intent_for_tick_input(input) {
                    self.send_ability_for_tick(command);
                }
                self.prediction.tick(&mut self.world, input, tick_after);
            } else {
                self.prediction.note_input_stall();
            }
            return;
        }
        for step in 0..update.ticks_executed {
            if self.send_held_cancel_if_window_full() || self.prediction.pending_window_full() {
                self.prediction.note_input_stall();
                continue;
            }
            // One sample per tick: predict locally, then send the same sample.
            let input = self.sample_tick_input();
            self.last_input = input;
            let client_tick = tick_base.saturating_add(u64::from(step) + 1);
            if let Some(command) = self.send_intent_for_tick_input(input) {
                self.send_ability_for_tick(command);
            }
            self.prediction.tick(&mut self.world, input, client_tick);
            let tick = client_tick;
            let motion = self.world.last_motion_debug();
            if verbose && (motion.correction[0].abs() > 1e-5 || motion.correction[1].abs() > 1e-5) {
                eprintln!(
                    "PURGATORY collision trace tick={tick} kind={:?} axis={:?} corr={:?} cand={:?} prev={:?} pos={:?}",
                    motion.response_kind,
                    motion.correction_axis,
                    motion.correction,
                    motion.collision_candidate,
                    motion.previous_position,
                    motion.position
                );
            }
            #[cfg(feature = "dev-diagnostics")]
            if detector && motion.discontinuity {
                let ev = CollisionHistoryEvent {
                    tick,
                    subject: DiscSubject::Player,
                    axis: motion.correction_axis,
                    delta: motion.delta,
                    correction: motion.correction,
                    previous_position: motion.previous_position,
                    position: motion.position,
                    velocity: motion.velocity,
                    candidate: motion.collision_candidate,
                    grounded_on: motion.grounded_on,
                    response_kind: motion.response_kind,
                    discontinuity: true,
                };
                if let Some(debug) = &mut self.debug {
                    debug.collision_history.push(ev);
                }
                if log_disc {
                    eprintln!(
                        "PURGATORY player discontinuity tick={tick} delta={:?} corr={:?} cand={:?}",
                        motion.delta, motion.correction, motion.collision_candidate
                    );
                }
            }
            #[cfg(not(feature = "dev-diagnostics"))]
            let _ = (tick, motion);
        }
    }

    fn update_camera(&mut self, dt: f32) {
        let bounds = self.world.bounds();
        #[cfg(feature = "dev-diagnostics")]
        let mode = self
            .debug
            .as_ref()
            .map(|d| d.ui.camera_jitter_mode)
            .unwrap_or(CameraJitterMode::Normal);
        #[cfg(feature = "dev-diagnostics")]
        let player_pos = if mode.follow_raw_prediction() {
            self.frame_local.predicted.unwrap_or([0.0, 0.0])
        } else {
            self.frame_local.presented.unwrap_or([0.0, 0.0])
        };
        #[cfg(not(feature = "dev-diagnostics"))]
        let player_pos = self.frame_local.presented.unwrap_or([0.0, 0.0]);
        #[cfg(feature = "dev-diagnostics")]
        let follow = self
            .debug
            .as_ref()
            .map(|d| d.ui.camera_follow)
            .unwrap_or(true);
        #[cfg(not(feature = "dev-diagnostics"))]
        let follow = true;
        #[cfg(feature = "dev-diagnostics")]
        let log_camera_disc = self
            .debug
            .as_ref()
            .is_some_and(|d| d.ui.log_discontinuities);
        #[cfg(feature = "dev-diagnostics")]
        let record_camera_disc = self
            .debug
            .as_ref()
            .is_some_and(|d| d.ui.position_discontinuity_detector)
            && self.diagnostics_demand().is_active();
        let center_request = self.pending_center_on_player;
        self.pending_center_on_player = false;
        let camera_position = {
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            let commit = self.pending_camera_commit.take();
            let mut camera = renderer.camera();
            #[cfg(feature = "dev-diagnostics")]
            let previous = camera.position;
            let follow_now = follow || center_request;
            let snap = center_request || matches!(commit, Some(CameraCommit::SnapToPlayer));
            if matches!(commit, Some(CameraCommit::PreservePose)) {
                self.camera_follow.seed_from(camera.position);
            }
            #[cfg(feature = "dev-diagnostics")]
            let freeze = (mode.freeze_camera()
                || self.debug.as_ref().is_some_and(|d| d.ui.rf_freeze_camera))
                && !snap;
            #[cfg(not(feature = "dev-diagnostics"))]
            let freeze = false;
            let raw_follow = if freeze {
                self.camera_follow.seed_from(camera.position);
                Some(self.camera_follow.desired)
            } else if follow_now {
                if snap {
                    self.camera_follow.snap(&mut camera, player_pos, bounds);
                } else {
                    let (_, surface_h) = renderer.surface_size();
                    let pixels_per_unit = effective_pixels_per_point(
                        self.window
                            .as_ref()
                            .map(|window| window.scale_factor() as f32)
                            .unwrap_or(1.0),
                        self.display.settings().ui_scale,
                    );
                    let bottom_safe = crate::player_ui::gameplay_hud_bottom_safe_world(
                        camera.viewport_height,
                        surface_h,
                        pixels_per_unit,
                        false,
                    );
                    self.camera_follow.step_with_bottom_safe(
                        &mut camera,
                        player_pos,
                        bounds,
                        dt,
                        bottom_safe,
                    );
                }
                Some(self.camera_follow.desired)
            } else {
                camera.clamp_to_bounds(bounds);
                self.camera_follow.seed_from(camera.position);
                None
            };
            #[cfg(feature = "dev-diagnostics")]
            {
                self.last_camera_motion =
                    CameraMotionDebug::record(previous, camera.position, raw_follow, follow_now);
            }
            #[cfg(not(feature = "dev-diagnostics"))]
            let _ = raw_follow;
            let camera_position = camera.position;
            renderer.set_camera(camera);
            camera_position
        };
        #[cfg(feature = "dev-diagnostics")]
        if record_camera_disc && self.last_camera_motion.discontinuity {
            let tick = self.clock.tick().get();
            let cm = self.last_camera_motion;
            let ev = CollisionHistoryEvent {
                tick,
                subject: DiscSubject::Camera,
                axis: purgatory_simulation::CorrectionAxis::None,
                delta: cm.delta,
                correction: [0.0, 0.0],
                previous_position: cm.previous_position,
                position: camera_position,
                velocity: [0.0, 0.0],
                candidate: None,
                grounded_on: None,
                response_kind: purgatory_simulation::ResponseKind::None,
                discontinuity: true,
            };
            if let Some(debug) = &mut self.debug {
                debug.collision_history.push(ev);
            }
            if log_camera_disc {
                eprintln!(
                    "PURGATORY camera discontinuity tick={tick} prev={:?} delta={:?}",
                    cm.previous_position, cm.delta
                );
            }
        }
        #[cfg(not(feature = "dev-diagnostics"))]
        let _ = camera_position;
    }

    #[cfg(feature = "dev-diagnostics")]
    fn record_jitter_sample(&mut self, dt: f32) {
        if !self.diagnostics_demand().is_active() {
            return;
        }
        let renderer = self.renderer.as_ref();
        let camera = renderer.map(Renderer::camera).unwrap_or(Camera {
            position: [0.0, 0.0],
            viewport_width: 16.0,
            viewport_height: 9.0,
        });
        let window_w = renderer
            .map(|r| r.surface_size().0 as f32)
            .unwrap_or(1280.0);
        let tick_alpha = TICK_DURATION.as_secs_f32().max(1e-6);
        let alpha = self.clock.remainder().as_secs_f32() / tick_alpha;
        self.jitter_trace.push(
            self.frame_local,
            ForensicPush {
                camera: camera.position,
                desired: self.camera_follow.desired,
                following_x: self.camera_follow.following_x,
                offset: self.local_presentation.offset(),
                dt,
                ticks: self.last_ticks_executed,
                net_frames: self.network_frames_this_frame,
                epoch: self.replica.observer_epoch(),
                replica_seq: self.replica.last_sequence().unwrap_or(0),
                fade: self.map_fade.debug_phase(),
                tick_alpha: alpha,
                viewport_width: camera.viewport_width,
                window_width: window_w,
            },
        );
    }

    #[cfg(feature = "dev-diagnostics")]
    fn dump_jitter_trace(&mut self) {
        match self.jitter_trace.dump_csv() {
            Ok(path) => {
                let summary = self.jitter_trace.summary(self.local_presentation.offset());
                let msg = format!(
                    "wrote {} (n≤180 max|Δscr|={:.4} mean|Δpres| tick={:.4} idle={:.4})",
                    path.display(),
                    summary.max_d_screen_x,
                    summary.mean_d_presented_on_tick,
                    summary.mean_d_presented_idle
                );
                if let Some(debug) = self.debug.as_mut() {
                    debug.ui.last_jitter_dump = msg;
                }
            }
            Err(err) => {
                if let Some(debug) = self.debug.as_mut() {
                    debug.ui.last_jitter_dump = format!("dump failed: {err}");
                }
            }
        }
    }

    /// Applies an in-game Settings action. Returns true when the application
    /// should perform the normal full shutdown path.
    fn apply_settings_action(&mut self, action: SettingsAction) -> bool {
        match action {
            SettingsAction::SetWindowMode(mode) => {
                if self.display.set_window_mode(mode) {
                    println!("PURGATORY settings: window mode {}", mode.label());
                }
            }
            SettingsAction::SetResolution(resolution) => {
                if self.display.set_resolution(resolution).is_err() {
                    eprintln!(
                        "PURGATORY settings: rejected invalid resolution {}x{}",
                        resolution.width, resolution.height
                    );
                }
            }
            SettingsAction::SetRenderScale(scale) => {
                if self.display.set_render_scale(scale) {
                    if let Some(renderer) = self.renderer.as_mut() {
                        renderer.set_render_scale(scale);
                    }
                    println!(
                        "PURGATORY settings: render quality scale={}%, fov unchanged",
                        scale.percent()
                    );
                }
            }
            SettingsAction::SetUiScale(scale) => {
                self.display.set_ui_scale(scale);
                println!(
                    "PURGATORY settings: UI scale={}%, world view unchanged",
                    scale.percent()
                );
            }
            SettingsAction::ChangeChannel(_channel) => {
                self.open_channel_window();
            }
            #[cfg(feature = "dev-diagnostics")]
            SettingsAction::ReturnToLogin => {
                self.request_disconnect();
            }
            SettingsAction::ExitGame => return true,
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        false
    }

    fn open_transition_failure_dialog(&mut self, missing: &str) {
        if self.pending_transition_failure {
            return;
        }
        let body = if missing.is_empty() {
            "The destination never became ready. Return to login and re-enter to recover safely."
                .to_owned()
        } else {
            format!(
                "The destination never became ready ({missing}). Return to login and re-enter to recover safely."
            )
        };
        let opened = self.message_dialog.open(MessageDialogRequest {
            id: TRANSITION_FAIL_DIALOG_ID,
            title: "World Transition Failed".to_owned(),
            body,
            buttons: vec![DialogButton::new("Return to Login", DialogAction::Confirm)],
            default_action: Some(DialogAction::Confirm),
            cancel_action: Some(DialogAction::Confirm),
            dismissible: false,
        });
        if opened {
            self.pending_transition_failure = true;
        }
    }

    fn toggle_normal_window(&mut self, kind: NormalWindowKind) {
        if self.normal_window_visible(kind) {
            self.close_normal_window(kind);
            return;
        }
        match kind {
            NormalWindowKind::Inventory => self.inventory_window.open(),
            NormalWindowKind::Equipment => self.equipment_window.open(),
            NormalWindowKind::Settings => self.settings_window.open(),
            NormalWindowKind::Attributes => self.attributes_window.open(),
            NormalWindowKind::Skills => self.skills_window.open(),
            NormalWindowKind::Channel => self.open_channel_window(),
        }
        if kind != NormalWindowKind::Channel {
            self.focus_normal_window(kind);
        }
    }

    fn apply_gameplay_hud_action(&mut self, action: GameplayHudAction) {
        match action {
            GameplayHudAction::OpenSkills => self.toggle_normal_window(NormalWindowKind::Skills),
            GameplayHudAction::OpenAttributes => {
                self.toggle_normal_window(NormalWindowKind::Attributes)
            }
            GameplayHudAction::OpenInventory => {
                self.toggle_normal_window(NormalWindowKind::Inventory)
            }
            GameplayHudAction::OpenEquipment => {
                self.toggle_normal_window(NormalWindowKind::Equipment)
            }
            GameplayHudAction::OpenSettings => {
                self.toggle_normal_window(NormalWindowKind::Settings)
            }
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }

    fn exit_application(&mut self, event_loop: &ActiveEventLoop) {
        println!("PURGATORY client closing");
        if let Some(lobby) = self.lobby.as_mut() {
            lobby.close();
            let deadline = std::time::Instant::now() + std::time::Duration::from_millis(2_000);
            while std::time::Instant::now() < deadline {
                match lobby.poll() {
                    Some(crate::lobby_browse::LobbyEvent::Closed) => break,
                    Some(_) => {}
                    None => std::thread::sleep(std::time::Duration::from_millis(10)),
                }
            }
        }
        if let Some(network) = &self.network {
            let _ = network.try_send(NetworkCommand::Shutdown);
        }
        self.network = None;
        event_loop.exit();
    }

    fn apply_framebuffer_size(&mut self, width: u32, height: u32) {
        match self.display.observe_framebuffer(width, height) {
            SurfaceResizeAction::SkipInvalid | SurfaceResizeAction::Unchanged => {}
            SurfaceResizeAction::Reconfigure { width, height } => {
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.resize(width, height);
                    let bounds = self.world.bounds();
                    let mut cam = renderer.camera();
                    cam.clamp_to_bounds(bounds);
                    renderer.set_camera(cam);
                }
            }
        }
    }

    fn production_ui_metrics(&self) -> Option<(PixelViewport, f32)> {
        let renderer = self.renderer.as_ref()?;
        let window = self.window.as_ref()?;
        let (width, height) = renderer.surface_size();
        let viewport = constrained_pixel_viewport(width, height)?;
        let pixels_per_unit = effective_pixels_per_point(
            window.scale_factor() as f32,
            self.display.settings().ui_scale,
        );
        Some((viewport, pixels_per_unit))
    }

    #[cfg(feature = "dev-diagnostics")]
    fn move_ui_debug_pointer(&mut self, cursor: [f32; 2]) -> bool {
        if !self.ui_debug.is_visible() {
            return false;
        }
        let Some((viewport, pixels_per_unit)) = self.production_ui_metrics() else {
            return false;
        };
        self.ui_debug
            .pointer_moved(cursor, viewport, pixels_per_unit)
    }

    #[cfg(feature = "dev-diagnostics")]
    fn route_ui_debug_pointer(&mut self, state: ElementState) -> bool {
        if !self.ui_debug.is_visible() {
            self.ui_debug_pointer = false;
            return false;
        }
        let Some((viewport, pixels_per_unit)) = self.production_ui_metrics() else {
            return false;
        };
        let inside = self.cursor_position.is_some_and(|cursor| {
            self.ui_debug
                .contains_window(cursor, viewport, pixels_per_unit)
        });
        let capture = self.ui_debug_pointer || (state == ElementState::Pressed && inside);
        if !capture {
            return false;
        }
        if state == ElementState::Pressed {
            self.ui_debug_pointer = true;
        }
        let _ = self.ui_debug.apply_pointer_button(
            state,
            self.cursor_position,
            viewport,
            pixels_per_unit,
        );
        if state == ElementState::Released {
            self.ui_debug_pointer = false;
        }
        true
    }

    #[cfg(feature = "dev-diagnostics")]
    fn open_ui_debug_message_dialog(&mut self) {
        if self.ui_debug.take_event() != Some(UiDebugEvent::OpenMessageDialog) {
            return;
        }
        let _ = self.message_dialog.open(MessageDialogRequest {
            id: UI_DEBUG_MESSAGE_DIALOG_ID,
            title: "UI DEBUG".into(),
            body: "This is a MessageDialog opened by UI DEBUG.".into(),
            buttons: vec![
                DialogButton::new("Cancel", DialogAction::Cancel),
                DialogButton::new("OK", DialogAction::Ok),
            ],
            default_action: Some(DialogAction::Ok),
            cancel_action: Some(DialogAction::Cancel),
            dismissible: true,
        });
    }

    fn flush_display_requests(&mut self) {
        let Some(window) = self.window.clone() else {
            return;
        };
        match self.display.flush_window(&window) {
            WindowFlush::Idle => {}
            WindowFlush::Applied(size) => {
                self.apply_framebuffer_size(size.width, size.height);
                window.request_redraw();
            }
            WindowFlush::PendingEvent => {
                window.request_redraw();
            }
        }
    }

    fn update_title(&mut self) {
        let Some(window) = &self.window else {
            return;
        };
        let tick = self.clock.tick().get();
        let frames = self.renderer.as_ref().map_or(0, Renderer::frames_drawn);
        if tick == self.last_title_tick && !frames.is_multiple_of(30) {
            return;
        }
        self.last_title_tick = tick;
        let (width, height) = self
            .renderer
            .as_ref()
            .map(Renderer::surface_size)
            .unwrap_or((0, 0));
        window.set_title(&diagnostic_title(width, height, tick, frames));
    }

    fn handle_frame(&mut self, event_loop: &ActiveEventLoop) {
        self.dialogue_advance_sent_this_frame = false;
        self.reconciled_this_frame = false;
        self.network_frames_this_frame = 0;
        self.last_ticks_executed = 0;
        self.poll_network();
        self.refresh_visible_channel_directory();
        self.frontend_runtime.poll_channel_discovery_timeout();
        self.resolve_drop_dialog();
        self.sync_death_respawn_modal();
        // Canonical client frame wall delta (same span historically used as fade_dt).
        // Prefer this over fade-named values for animation; do not pre-multiply speed.
        let frame_dt = Instant::now()
            .saturating_duration_since(self.last_instant)
            .as_secs_f32();
        self.dialogue_runtime
            .tick(Duration::from_secs_f32(frame_dt.max(0.0)));
        if self.lifecycle.screen() == ClientScreen::Connection {
            self.frontend_runtime
                .advance(frame_dt, &mut self.frontend_scene);
        }
        if let Some(character_id) = self.frontend_runtime.advance_handoff(frame_dt) {
            if self.lobby.is_some() {
                self.begin_lobby_entry(character_id);
            } else if let Some(channel) = self.frontend_runtime.selected_channel() {
                let sent = self.network.as_ref().is_some_and(|net| {
                    net.try_send(NetworkCommand::EnterCharacter {
                        attempt_id: self.lifecycle.view().active_attempt,
                        character_id,
                        channel,
                    })
                });
                if !sent {
                    self.frontend_runtime.enter_rejected(
                        purgatory_protocol::CharacterEnterRejection::GameplayEnterFailure,
                    );
                }
            } else {
                self.frontend_runtime
                    .enter_rejected(purgatory_protocol::CharacterEnterRejection::InvalidSelection);
            }
        }
        let fade_dt = frame_dt;
        #[cfg(feature = "dev-diagnostics")]
        self.resolve_selected_animation_sample_t(frame_dt);
        #[cfg(feature = "dev-diagnostics")]
        self.advance_arm_diagnostic(frame_dt);
        if simulation_should_advance(self.lifecycle.screen())
            && !self.frontend_runtime.gameplay_input_locked()
        {
            self.advance_simulation();
        } else {
            let now = Instant::now();
            let elapsed = now.saturating_duration_since(self.last_instant);
            rebase_wall_clock(&mut self.last_instant, now);
            let seconds = elapsed.as_secs_f32();
            self.fps = if seconds > 0.0 { 1.0 / seconds } else { 0.0 };
        }
        let fade_before = self.map_fade.debug_phase();
        if let Some(event) = self.map_fade.tick(fade_dt) {
            match &event {
                TransitionTickEvent::Stalled { missing, waited } => {
                    println!(
                        "6D_TRANSITION stalled kind={:?} from={:?} to={:?} missing={missing} waited={waited:.3}",
                        self.map_fade.kind(),
                        self.map_fade.from_address(),
                        self.map_fade.dest_address()
                    );
                }
                TransitionTickEvent::RecoveredFromStall { waited } => {
                    println!(
                        "6D_TRANSITION recovered_from_stall kind={:?} to={:?} waited={waited:.3}",
                        self.map_fade.kind(),
                        self.map_fade.dest_address()
                    );
                }
                TransitionTickEvent::Failed { missing, waited } => {
                    println!(
                        "6D_TRANSITION failed kind={:?} to={:?} missing={missing} waited={waited:.3}",
                        self.map_fade.kind(),
                        self.map_fade.dest_address()
                    );
                    self.open_transition_failure_dialog(missing);
                }
            }
        }
        if let Err(err) = self.apply_observer_baseline_if_due() {
            eprintln!("{err}");
            self.fatal = Some(err);
            return;
        }
        if !self.commit_membership_source_reset() {
            return;
        }
        self.release_frozen_presentation_if_committed();
        if simulation_should_advance(self.lifecycle.screen()) {
            self.finalize_local_presentation(fade_dt);
            self.update_camera(fade_dt);
            #[cfg(feature = "dev-diagnostics")]
            self.record_jitter_sample(fade_dt);
        }
        self.maybe_notify_transition_ready();
        self.poll_channel_change_state();
        if fade_before != "FadeIn" && self.map_fade.debug_phase() == "FadeIn" {
            let pose = self.presented_local_pose();
            println!(
                "6D_POSE fade_in_visible epoch={} pose={:?} ready={:?} fade_alpha={:.3}",
                self.replica.observer_epoch(),
                pose,
                self.map_fade.destination_ready(),
                self.map_fade.alpha()
            );
            println!(
                "6D_INPUT unlock reason=fade_in kind={:?}",
                self.map_fade.kind()
            );
        }
        self.poll_lobby();
        self.poll_escape_request();
        self.poll_bubble_click_request();
        self.poll_interact_request();
        self.poll_portal_request();

        #[cfg(feature = "dev-diagnostics")]
        let overlay_open = self.debug_overlay_visible();
        #[cfg(not(feature = "dev-diagnostics"))]
        let overlay_open = false;
        let on_connection = self.lifecycle.screen() == ClientScreen::Connection;
        self.sync_roster_preview();
        self.frontend_base_preview.advance(
            on_connection && crate::frontend_ui::has_character_preview(&self.frontend_runtime),
            &self.registry,
            frame_dt,
        );
        if on_connection {
            self.characters.clear();
        }
        let camera = self.renderer.as_ref().map(Renderer::camera);
        let Some(camera) = camera else {
            return;
        };

        let mut quads = Vec::new();
        let mut mesh_groups: Vec<Vec<crate::renderer::MeshSplice>> = Vec::new();
        let mut canonical_map_visuals = false;
        let mut characters_seen = 0u32;
        let mut characters_culled = 0u32;
        if !on_connection {
            self.interp.sample(Instant::now());
            // FadeOut may already have the destination replica applied. Keep the
            // source CharacterPresentationSet until blackout so social NPCs and
            // remotes from the destination map cannot appear mid-fade (#145/13B).
            let hold_source_early = self.map_fade.holds_source_presentation();
            if should_refresh_character_presentation(hold_source_early) {
                self.refresh_character_presentation(frame_dt);
            }
            let local_pose = self.frame_local.presented;
            let predicted_pose = self.frame_local.predicted;
            let active_map = self
                .last_observer
                .map(|observer| MapId::from_raw(observer.0));
            canonical_map_visuals = match active_map {
                Some(map_id) => {
                    match self
                        .map_presentations
                        .presentation_mut(map_id, &self.registry)
                    {
                        Ok(Some(presentation)) => {
                            quads.extend(presentation.quads(&camera, frame_dt));
                            true
                        }
                        Ok(None) => {
                            quads = parallax_quads(&camera, self.world.bounds());
                            false
                        }
                        Err(error) => {
                            eprintln!("{error}");
                            self.fatal = Some(error);
                            return;
                        }
                    }
                }
                None => {
                    quads = parallax_quads(&camera, self.world.bounds());
                    false
                }
            };
            let hold_source = self.map_fade.holds_source_presentation();
            let replica_live = self.replica_matches_local_map() && !hold_source;
            let remote_buf: Vec<PresentationPose> = if hold_source {
                self.frozen_presentation
                    .as_ref()
                    .map(|f| f.remotes.clone())
                    .unwrap_or_default()
            } else if replica_live {
                self.interp
                    .poses()
                    .iter()
                    .copied()
                    .filter(|pose| {
                        self.replica.iter().any(|e| {
                            e.entity_id == pose.entity_id && e.kind == ReplicatedKind::Player
                        })
                    })
                    .collect()
            } else {
                Vec::new()
            };
            let remotes: &[PresentationPose] = &remote_buf;
            quads.extend(scene_quads(
                &self.world,
                local_pose,
                remotes,
                crate::skeleton_debug::CHARACTER_VISUAL_SCALE_1,
                {
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.debug
                            .as_ref()
                            .map(|d| d.ui.show_player_aabbs)
                            .unwrap_or(false)
                    }
                    #[cfg(not(feature = "dev-diagnostics"))]
                    {
                        false
                    }
                },
            ));
            if let Some(center) = local_pose {
                #[cfg(feature = "dev-diagnostics")]
                let leg_proof = self
                    .debug
                    .as_ref()
                    .map(|d| d.ui.skeleton_front_leg_proof)
                    .unwrap_or_default();
                #[cfg(not(feature = "dev-diagnostics"))]
                let leg_proof = crate::skeleton_debug::FrontLegProof::Off;
                #[cfg(feature = "dev-diagnostics")]
                let arm_proof = self
                    .debug
                    .as_ref()
                    .map(|d| d.ui.skeleton_front_arm_proof)
                    .unwrap_or_default();
                #[cfg(not(feature = "dev-diagnostics"))]
                let arm_proof = crate::skeleton_debug::FrontArmProof::Off;
                #[cfg(feature = "dev-diagnostics")]
                let sample_t = self.selected_animation_sample_t;
                #[cfg(not(feature = "dev-diagnostics"))]
                let sample_t = 0.0_f32;
                self.skeleton
                    .evaluate_at(center, leg_proof, arm_proof, sample_t);
                let draw_skeleton = {
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.debug
                            .as_ref()
                            .map(|d| d.ui.show_skeleton)
                            .unwrap_or(true)
                    }
                    #[cfg(not(feature = "dev-diagnostics"))]
                    {
                        true
                    }
                };
                if draw_skeleton {
                    let preview_scale = {
                        #[cfg(feature = "dev-diagnostics")]
                        {
                            self.debug
                                .as_ref()
                                .map(|d| {
                                    crate::skeleton_debug::character_visual_scale(
                                        d.ui.skeleton_debug_preview_scale,
                                    )
                                })
                                .unwrap_or(crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115)
                        }
                        #[cfg(not(feature = "dev-diagnostics"))]
                        {
                            crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115
                        }
                    };
                    quads.extend(crate::skeleton_debug::skeleton_overlay_quads(
                        purgatory_skeleton::humanoid_v0(),
                        self.skeleton.world(),
                        preview_scale,
                        true,
                        false,
                    ));
                }
            }
            let draw_placeholders = {
                #[cfg(feature = "dev-diagnostics")]
                {
                    self.debug
                        .as_ref()
                        .map(|d| d.ui.show_placeholder_character)
                        .unwrap_or(true)
                }
                #[cfg(not(feature = "dev-diagnostics"))]
                {
                    true
                }
            };
            if draw_placeholders {
                let preview_scale = {
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.debug
                            .as_ref()
                            .map(|d| {
                                crate::skeleton_debug::character_visual_scale(
                                    d.ui.skeleton_debug_preview_scale,
                                )
                            })
                            .unwrap_or(crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115)
                    }
                    #[cfg(not(feature = "dev-diagnostics"))]
                    {
                        crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115
                    }
                };
                let force_back = {
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.debug
                            .as_ref()
                            .map(|d| d.ui.presentation_view_back)
                            .unwrap_or(false)
                    }
                    #[cfg(not(feature = "dev-diagnostics"))]
                    {
                        false
                    }
                };
                let headwear_cell = {
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.debug
                            .as_ref()
                            .map(|d| d.ui.headwear_side_cell)
                            .unwrap_or(0)
                    }
                    #[cfg(not(feature = "dev-diagnostics"))]
                    {
                        0_u8
                    }
                };
                let bone_map = self.characters.bone_map();
                let mut local_group = None;
                for (key, entry) in self.characters.iter_draw_order() {
                    let replicated = self.replica.iter().find(|entity| {
                        entity.entity_id.index == key.index
                            && entity.entity_id.generation == key.generation
                    });
                    let health = replicated.and_then(|entity| entity.health);
                    if !immunity_flash_visible(
                        health.is_none_or(|h| h.current > 0.0),
                        health.is_some_and(|h| h.damage_immunity_active),
                        self.replica.last_server_tick(),
                    ) {
                        continue;
                    }
                    let view = if force_back {
                        PresentationView::Back
                    } else {
                        entry.state().view
                    };
                    let is_local = self
                        .replica
                        .local_player()
                        .is_some_and(|id| id.index == key.index && id.generation == key.generation);
                    characters_seen += 1;
                    let on_screen = self.renderer.as_ref().is_none_or(|renderer| {
                        renderer
                            .camera()
                            .contains_point_with_margin(entry.state().pose, 4.0)
                    });
                    if !is_local && !on_screen {
                        characters_culled += 1;
                        continue;
                    }
                    #[cfg(feature = "dev-diagnostics")]
                    let draw = {
                        let params = if is_local {
                            self.debug
                                .as_ref()
                                .map(|debug| crate::character_presentation::ArmPrototypeParams {
                                    mode: debug.ui.arm_prototype_mode,
                                    full_body: debug.ui.full_body_appearance,
                                    wireframe: debug.ui.arm_prototype_wireframe,
                                    elbow: debug.ui.arm_elbow_inspect,
                                    forearm_radians: debug.ui.forearm_proof_playing.then(|| {
                                        crate::character_presentation::forearm_proof_radians(
                                            debug.ui.forearm_proof_elapsed,
                                        )
                                    }),
                                    hand_wander: debug.ui.arm_hand_wander.then(|| {
                                        crate::character_presentation::hand_wander(
                                            debug.ui.arm_hand_wander_elapsed,
                                        )
                                    }),
                                    depth_sample:
                                        crate::character_presentation::diagnostic_depth_enabled(
                                            debug.ui.arm_depth_sample,
                                            debug.ui.forearm_proof_playing,
                                        ),
                                    correction: debug.ui.arm_elbow_correction,
                                    pose_shading: debug.ui.arm_pose_shading,
                                    landmarks: debug.ui.arm_landmarks,
                                    connection_boundaries: debug.ui.full_body_connection_boundaries,
                                    isolate_limb: debug.ui.full_body_isolate_limb,
                                    limb_target: debug.ui.full_body_limb,
                                    surface: debug.ui.arm_surface,
                                    equipment: debug.ui.arm_equipment,
                                    mesh: debug.ui.arm_mesh,
                                    validate_geometry: debug.ui.arm_validate_geometry,
                                    diagnostic: Some(self.arm_texture(
                                        debug.ui.arm_mesh,
                                        debug.ui.arm_surface,
                                        debug.ui.arm_equipment,
                                    )),
                                    quad_budget: crate::renderer::MAX_QUADS
                                        .saturating_sub(quads.len()),
                                })
                                .unwrap_or_default()
                        } else {
                            crate::character_presentation::ArmPrototypeParams::default()
                        };
                        let calib_snap = is_local
                            .then(|| {
                                self.debug
                                    .as_ref()
                                    .map(|d| d.ui.attachment_calib.snapshot())
                            })
                            .flatten();
                        let calib_ref = calib_snap.as_ref().filter(|s| s.enabled);
                        let draw = presentation_draw_with_assets_calib(
                            bone_map,
                            entry,
                            &self.asset_runtime,
                            &self.character_visual_pack,
                            preview_scale,
                            true,
                            view,
                            headwear_cell,
                            params,
                            calib_ref,
                        );
                        if is_local
                            && !params.is_passthrough()
                            && let Some(debug) = self.debug.as_mut()
                        {
                            debug.ui.prototype_skin_us = draw.skin_us;
                            debug.ui.prototype_correct_us = draw.correct_us;
                            debug.ui.prototype_shade_us = draw.shade_us;
                            debug.ui.prototype_elbow_retention = draw.metrics.elbow_width_ratio;
                            debug.ui.prototype_outer_ratio = draw.metrics.outer_offset_ratio;
                            debug.ui.prototype_inner_ratio = draw.metrics.inner_offset_ratio;
                            debug.ui.prototype_wrist_error = draw.metrics.wrist_error;
                            debug.ui.prototype_new_inversions = draw.metrics.new_inversions;
                            debug.ui.prototype_prepare_us = draw.prepare_us;
                            debug.ui.prototype_quads = draw.quads.len() as u32;
                            debug.ui.prototype_mesh_vertices = draw.mesh_vertices;
                            debug.ui.prototype_mesh_indices = draw.mesh_indices;
                            debug.ui.prototype_mesh_skipped = draw.mesh_skipped;
                            debug.ui.prototype_rigid_regions = draw.rigid_regions;
                            debug.ui.prototype_smooth_regions = draw.smooth_regions;
                            debug.ui.prototype_weighted_regions = draw.weighted_regions;
                            debug.ui.prototype_draw_runs = draw.draw_runs_upper_bound;
                            debug.ui.prototype_wireframe_skipped = draw.wireframe_skipped;
                            debug.ui.prototype_wireframe_sampled = draw.wireframe_sampled;
                            debug.ui.prototype_wireframe_shown = draw.wireframe_shown;
                            debug.ui.prototype_wireframe_total = draw.wireframe_total;
                        }
                        draw
                    };
                    #[cfg(not(feature = "dev-diagnostics"))]
                    let draw = presentation_production_draw(
                        bone_map,
                        entry,
                        &self.asset_runtime,
                        &self.character_visual_pack,
                        preview_scale,
                        true,
                        view,
                        headwear_cell,
                    );
                    let group_index = mesh_groups.len();
                    if submit_character_draw(&mut quads, &mut mesh_groups, draw) && is_local {
                        local_group = Some(group_index);
                    }
                }
                if let Some(index) = local_group
                    && index != 0
                    && index < mesh_groups.len()
                {
                    let group = mesh_groups.remove(index);
                    mesh_groups.insert(0, group);
                }
            }
            let replica_interactable_quads = visible_interactable_quads(
                hold_source,
                self.frozen_presentation.as_ref(),
                replica_live,
                &self.replica,
            );
            let replica_portal_quads = visible_portal_quads(
                hold_source,
                self.frozen_presentation.as_ref(),
                replica_live,
                &self.replica,
            );
            let replica_npc_quads = visible_npc_quads(
                hold_source,
                self.frozen_presentation.as_ref(),
                replica_live,
                || {
                    npc_quads(
                        &self.replica,
                        &self.interp,
                        &self.presentation_oneshots,
                        &self.monster_sheets,
                        &mut self.npc_players,
                        &self.accept_sheet,
                        &self.turn_sheet,
                        &mut self.accept_player,
                        &mut self.turn_player,
                        local_pose,
                        frame_dt,
                        {
                            #[cfg(feature = "dev-diagnostics")]
                            {
                                self.debug
                                    .as_ref()
                                    .map(|debug| debug.ui.show_overhead_animation_proofs)
                                    .unwrap_or(false)
                            }
                            #[cfg(not(feature = "dev-diagnostics"))]
                            {
                                false
                            }
                        },
                    )
                },
            );
            let interactable_n = replica_interactable_quads.len() + replica_portal_quads.len();
            quads.extend(replica_interactable_quads);
            quads.extend(replica_portal_quads);
            quads.extend(visible_item_drop_quads(
                hold_source,
                replica_live,
                &self.replica,
                &self.ui_item_icon_assets,
            ));
            quads.extend(replica_npc_quads);
            #[cfg(feature = "dev-diagnostics")]
            if replica_live
                && self
                    .debug
                    .as_ref()
                    .is_some_and(|debug| debug.ui.show_npc_aabbs)
            {
                quads.extend(npc_debug_aabb_quads(&self.replica, &self.interp));
            }
            if canonical_map_visuals {
                let map_id = active_map.expect("production map visuals have an active map");
                let presentation = self
                    .map_presentations
                    .presentation_mut(map_id, &self.registry)
                    .expect("presentation was resolved for this frame")
                    .expect("production map has a compiled presentation");
                quads.extend(presentation.foreground_quads(&camera));
            }
            self.trace_scene_once(&camera, local_pose, interactable_n, quads.len());
            #[cfg(feature = "dev-diagnostics")]
            if overlay_open {
                let ui = self
                    .debug
                    .as_ref()
                    .map(|d| d.ui.clone())
                    .unwrap_or_default();
                if ui.show_overlay_gizmos {
                    let mut gizmos = footnote_debug_quads(&self.world, &ui, local_pose);
                    if replica_live {
                        let origin = local_pose.unwrap_or([0.0, 0.0]);
                        let rects = aoi_policy_rects(origin, self.world.bounds());
                        let interp_poses = self.interp.poses();
                        let rows = replica_entity_debug_rows(&self.replica, rects, |id| {
                            interp_poses
                                .iter()
                                .find(|p| p.entity_id == id)
                                .map(|p| p.position)
                                .or_else(|| {
                                    if self.replica.local_player() == Some(id) {
                                        local_pose
                                    } else {
                                        None
                                    }
                                })
                        });
                        gizmos.extend(aoi_entity_debug_quads(&rows));
                    }
                    if ui.show_parallax_debug {
                        gizmos.extend(parallax_debug_quads(&camera));
                    }
                    if ui.show_interpolation_gizmos && replica_live {
                        gizmos.extend(interpolation_gizmos(&self.replica, self.interp.poses()));
                    }
                    if ui.show_prediction_gizmos && replica_live {
                        gizmos.extend(prediction_gizmos(
                            &self.replica,
                            predicted_pose,
                            self.prediction.active(),
                        ));
                    }
                    if ui.show_camera_deadzone {
                        gizmos.extend(camera_deadzone_quads(
                            camera.position,
                            local_pose.unwrap_or([0.0, 0.0]),
                            self.camera_follow.desired,
                            self.camera_follow.config.half_x,
                            self.camera_follow.config.half_y,
                        ));
                    }
                    append_debug_gizmos(&mut quads, gizmos, MAX_QUADS);
                }
            }
            #[cfg(not(feature = "dev-diagnostics"))]
            let _ = (overlay_open, predicted_pose);
            #[cfg(feature = "dev-diagnostics")]
            self.append_rf_scene(&mut quads, &camera, frame_dt);
        }
        let rendered_transition_frame =
            self.rendered_transition_frame(canonical_map_visuals, self.frame_local.presented);
        let ready = self.lifecycle.screen() == ClientScreen::Game
            && self.readiness_flags().map_complete()
            && self.replica.local_player().is_some_and(|id| {
                self.characters
                    .get(PresentationEntityKey {
                        index: id.index,
                        generation: id.generation,
                    })
                    .is_some()
            });
        self.frontend_runtime.world_ready(ready);
        if let Some(fade) = self.map_fade.overlay_quad(&camera) {
            quads.push(fade);
        }

        let viewport = self.renderer.as_ref().and_then(|renderer| {
            let (width, height) = renderer.surface_size();
            constrained_pixel_viewport(width, height)
        });
        let local_player_pose = self.frame_local.presented;
        let dialogue_target_world = if on_connection {
            None
        } else {
            self.dialogue_runtime.active().and_then(|dialogue| {
                self.replica
                    .get(dialogue.target)
                    .map(|target| target.position)
            })
        };
        let bubble_columns = match (local_player_pose, dialogue_target_world, viewport) {
            (Some(player), Some(npc), Some(viewport)) => {
                Some(dialogue_bubble_columns(player, npc, camera, viewport))
            }
            _ => None,
        };
        let speech_bubble = viewport.and_then(|viewport| {
            let text = self.dialogue_runtime.text(&self.registry)?;
            let target = dialogue_target_world?;
            let column = bubble_columns
                .map(|columns| columns.npc)
                .unwrap_or_else(|| BubbleColumn::full(viewport));
            Some(layout_speech_bubble_in_column(
                text,
                target,
                camera,
                viewport,
                column,
                SpeechBubbleSpeaker::Npc,
            ))
        });
        self.speech_bubble_hit = speech_bubble.as_ref().map(|bubble| bubble.hit_bounds);
        let choice_bubble = viewport.and_then(|viewport| {
            let choices = self.dialogue_runtime.choices(&self.registry)?;
            let column = bubble_columns
                .map(|columns| columns.player)
                .unwrap_or_else(|| BubbleColumn::full(viewport));
            Some(layout_choice_bubble_in_column(
                choices,
                self.dialogue_runtime.selected_choice(),
                local_player_pose?,
                camera,
                viewport,
                column,
                self.production_ui_metrics()?.1,
            ))
        });
        let player_response = viewport.and_then(|viewport| {
            let column = bubble_columns
                .map(|columns| columns.player)
                .unwrap_or_else(|| BubbleColumn::full(viewport));
            Some(layout_speech_bubble_in_column(
                self.dialogue_runtime.player_text()?,
                local_player_pose?,
                camera,
                viewport,
                column,
                SpeechBubbleSpeaker::Player,
            ))
        });
        self.choice_bubble_hits = choice_bubble
            .as_ref()
            .map(|bubble| bubble.choice_hits.clone())
            .unwrap_or_default();
        let mut ui_rects: Vec<UiRect> = Vec::new();
        let mut ui_text: Vec<TextBlock> = Vec::new();
        if let Some(bubble) = speech_bubble {
            ui_rects.extend(bubble.rects);
            ui_text.push(bubble.text);
        }
        if let Some(bubble) = choice_bubble {
            ui_rects.extend(bubble.rects);
            ui_text.extend(bubble.texts);
        }
        if let Some(bubble) = player_response {
            ui_rects.extend(bubble.rects);
            ui_text.push(bubble.text);
        }

        let Some(window) = self.window.clone() else {
            return;
        };
        let mut inventory_frame: Option<InventoryWindowFrame> = None;
        let mut equipment_frame: Option<EquipmentWindowFrame> = None;
        let mut settings_frame: Option<SettingsWindowFrame> = None;
        let mut attributes_frame: Option<AttributesWindowFrame> = None;
        let mut skills_frame: Option<SkillsWindowFrame> = None;
        let mut channel_frame: Option<ChannelWindowFrame> = None;
        let mut gameplay_hud_frame: Option<GameplayHudFrame> = None;
        let mut settings_launcher_frame: Option<SettingsLauncherFrame> = None;
        let mut message_frame: Option<MessageDialogFrame> = None;
        #[cfg(feature = "dev-diagnostics")]
        let mut ui_debug_frame = None;
        if !on_connection && let Some(viewport) = viewport {
            let pixels_per_unit = effective_pixels_per_point(
                window.scale_factor() as f32,
                self.display.settings().ui_scale,
            );
            inventory_frame = self
                .inventory_window
                .frame(InventoryWindowFrameInput {
                    assets: &self.inventory_v2,
                    item_icon_assets: &self.ui_item_icon_assets,
                    entries: &self.lifecycle.view().inventory,
                    registry: &self.registry,
                    outcome_label: self.lifecycle.view().inventory_failure_label.as_deref(),
                    viewport,
                    pixels_per_unit,
                    cursor: self.cursor_position,
                })
                .ok()
                .flatten();
            if inventory_frame.is_none()
                && let Some(label) = self.lifecycle.view().inventory_failure_label.as_deref()
            {
                ui_text.push(TextBlock {
                    content: TextContent(label.to_owned()),
                    style: TextStyle::at_size(13.0, [1.0, 0.86, 0.55, 1.0], TextAlignment::Left),
                    anchor: [16.0 * pixels_per_unit, 16.0 * pixels_per_unit],
                    max_width: Some((viewport.width as f32 - 32.0).max(1.0)),
                    clip: None,
                });
            }
            let equipment = self
                .replica
                .local_entity()
                .and_then(|entity| entity.equipment);
            equipment_frame = self
                .equipment_window
                .frame(EquipmentWindowFrameInput {
                    assets: &self.equipment_v2,
                    item_icon_assets: &self.ui_item_icon_assets,
                    equipment,
                    viewport,
                    pixels_per_unit,
                    cursor: self.cursor_position,
                })
                .ok()
                .flatten();
            settings_frame = self
                .settings_window
                .frame_with_session(
                    &self.settings_v2,
                    self.display.settings(),
                    self.settings_session_state(),
                    viewport,
                    pixels_per_unit,
                    self.cursor_position,
                )
                .ok()
                .flatten();
            let attributes_live = self.attributes_live_data();
            #[cfg(feature = "dev-diagnostics")]
            let attributes_preview = self.attributes_preview_data();
            #[cfg(not(feature = "dev-diagnostics"))]
            let attributes_preview = None;
            attributes_frame = self
                .attributes_window
                .frame(
                    &self.settings_v2,
                    attributes_live,
                    attributes_preview,
                    viewport,
                    pixels_per_unit,
                    self.cursor_position,
                )
                .ok()
                .flatten();
            let skills_live = self.skills_live_data();
            #[cfg(feature = "dev-diagnostics")]
            let skills_preview = self.skills_preview_data();
            #[cfg(not(feature = "dev-diagnostics"))]
            let skills_preview = None;
            skills_frame = self
                .skills_window
                .frame(
                    &self.settings_v2,
                    &skills_live,
                    skills_preview,
                    viewport,
                    pixels_per_unit,
                    self.cursor_position,
                )
                .ok()
                .flatten();
            let channel_live = self.channel_window_live_data();
            channel_frame = self
                .channel_window
                .frame(
                    &self.settings_v2,
                    &channel_live,
                    viewport,
                    pixels_per_unit,
                    self.cursor_position,
                )
                .ok()
                .flatten();
            self.apply_channel_window_actions();
            if self.lifecycle.screen() == ClientScreen::Game {
                let (hp_name, hp_health) = {
                    let live = self.gameplay_hud_live_data();
                    (live.character_name.map(str::to_owned), live.health)
                };
                self.gameplay_hud.tick_hp(
                    hp_name.as_deref(),
                    hp_health,
                    Duration::from_secs_f32(frame_dt.max(0.0)),
                );
                let hud_live = self.gameplay_hud_live_data();
                #[cfg(feature = "dev-diagnostics")]
                let hud_preview = self.gameplay_hud_preview_data();
                #[cfg(not(feature = "dev-diagnostics"))]
                let hud_preview = None;
                gameplay_hud_frame = self
                    .gameplay_hud
                    .frame(
                        &self.gameplay_hud_assets,
                        hud_live,
                        hud_preview,
                        viewport,
                        pixels_per_unit,
                        self.cursor_position,
                    )
                    .ok();
            }
            if gameplay_hud_frame.is_none() {
                settings_launcher_frame = self
                    .settings_launcher
                    .frame(
                        &self.settings_v2,
                        viewport,
                        pixels_per_unit,
                        self.cursor_position,
                    )
                    .ok();
            }
            message_frame = self
                .message_dialog
                .frame(
                    &self.message_dialog_v2,
                    viewport,
                    pixels_per_unit,
                    self.cursor_position,
                )
                .ok()
                .flatten();
            #[cfg(feature = "dev-diagnostics")]
            {
                ui_debug_frame = self
                    .ui_debug
                    .frame(viewport, pixels_per_unit, self.cursor_position)
                    .ok()
                    .flatten();
            }
        }
        let scene_rects: Vec<_> = viewport
            .filter(|_| on_connection)
            .map(|viewport| {
                let [uv_min, uv_max] = self.frontend_scene.uv_rect();
                crate::renderer::UiTexturedRect {
                    min: [viewport.x as f32, viewport.y as f32],
                    max: [
                        (viewport.x + viewport.width) as f32,
                        (viewport.y + viewport.height) as f32,
                    ],
                    texture: self.frontend_scene_texture,
                    uv_min,
                    uv_max,
                    tint: [1.0; 4],
                }
            })
            .into_iter()
            .collect();
        let frontend_frame = viewport.filter(|_| on_connection).map(|viewport| {
            let mut frame = self.frontend_ui.frame(
                FrontendView {
                    runtime: &self.frontend_runtime,
                    login: &self.dev_login,
                    status: self
                        .lobby
                        .as_ref()
                        .map(|lobby| lobby.notice.as_str())
                        .filter(|notice| !notice.is_empty())
                        .unwrap_or_else(|| self.lifecycle.view().frontend_status()),
                    client_version: purgatory_common::version(),
                    server_version: purgatory_common::version(),
                },
                viewport,
                effective_pixels_per_point(
                    window.scale_factor() as f32,
                    self.display.settings().ui_scale,
                ),
                self.frontend_ui_assets,
                self.cursor_position,
            );
            if let Some(fit) = &self.preview_body_fit {
                frame.add_previews(
                    &self.frontend_runtime,
                    viewport,
                    &self
                        .frontend_base_preview
                        .slot_quads(&self.asset_runtime, &self.character_visual_pack),
                    fit,
                );
            }
            frame
        });
        let mut ui_compositions = Vec::with_capacity(7);
        ui_compositions.push(UiComposition::new(&scene_rects, &[], &[]));
        if let Some(frame) = &frontend_frame {
            // Panels/buttons under TextBox skins; caret/selection over skins with texts.
            ui_compositions.push(UiComposition::new(&[], &frame.rects, &[]));
            let mut textbox = UiComposition::new(&[], &frame.textbox_rects, &[]);
            textbox.textured_quads = &frame.skin_quads;
            ui_compositions.push(textbox);
            let mut composition = UiComposition::new(&frame.textured_rects, &[], &frame.texts);
            composition.textured_quads = &frame.preview_quads;
            ui_compositions.push(composition);
        }

        ui_compositions.push(UiComposition::new(&[], &ui_rects, &ui_text));
        if let Some(frame) = gameplay_hud_frame.as_ref() {
            let mut composition = UiComposition::new(&[], &[], &frame.texts);
            composition.textured_quads = &frame.skin_quads;
            ui_compositions.push(composition);
        }
        if let Some(frame) = settings_launcher_frame.as_ref() {
            let mut composition = UiComposition::new(&[], &[], &frame.texts);
            composition.textured_quads = &frame.skin_quads;
            ui_compositions.push(composition);
        }
        for kind in &self.normal_window_order {
            match kind {
                NormalWindowKind::Inventory => {
                    if let Some(frame) = inventory_frame.as_ref() {
                        let mut skins = UiComposition::new(&[], &[], &[]);
                        skins.textured_quads = &frame.skin_quads;
                        ui_compositions.push(skins);
                        let mut items = UiComposition::new(&[], &[], &frame.texts);
                        items.textured_quads = &frame.item_quads;
                        ui_compositions.push(items);
                        if !frame.tooltip_quads.is_empty() || !frame.tooltip_texts.is_empty() {
                            let mut tooltip = UiComposition::new(&[], &[], &frame.tooltip_texts);
                            tooltip.textured_quads = &frame.tooltip_quads;
                            ui_compositions.push(tooltip);
                        }
                        if !frame.drag_preview.is_empty() {
                            let mut drag = UiComposition::new(&[], &[], &[]);
                            drag.textured_quads = &frame.drag_preview;
                            ui_compositions.push(drag);
                        }
                    }
                }
                NormalWindowKind::Equipment => {
                    if let Some(frame) = equipment_frame.as_ref() {
                        let mut skins = UiComposition::new(&[], &[], &[]);
                        skins.textured_quads = &frame.skin_quads;
                        ui_compositions.push(skins);
                        let mut items = UiComposition::new(&[], &[], &frame.texts);
                        items.textured_quads = &frame.item_quads;
                        ui_compositions.push(items);
                        if !frame.drag_preview.is_empty() {
                            let mut drag = UiComposition::new(&[], &[], &[]);
                            drag.textured_quads = &frame.drag_preview;
                            ui_compositions.push(drag);
                        }
                    }
                }
                NormalWindowKind::Settings => {
                    if let Some(frame) = settings_frame.as_ref() {
                        let mut skins = UiComposition::new(&[], &[], &frame.texts);
                        skins.textured_quads = &frame.skin_quads;
                        ui_compositions.push(skins);
                    }
                }
                NormalWindowKind::Attributes => {
                    if let Some(frame) = attributes_frame.as_ref() {
                        let mut skins = UiComposition::new(&[], &[], &frame.texts);
                        skins.textured_quads = &frame.skin_quads;
                        ui_compositions.push(skins);
                    }
                }
                NormalWindowKind::Skills => {
                    if let Some(frame) = skills_frame.as_ref() {
                        let mut skins = UiComposition::new(&[], &[], &frame.texts);
                        skins.textured_quads = &frame.skin_quads;
                        ui_compositions.push(skins);
                    }
                }
                NormalWindowKind::Channel => {
                    if let Some(frame) = channel_frame.as_ref() {
                        let mut skins = UiComposition::new(&[], &frame.rects, &frame.texts);
                        skins.textured_quads = &frame.skin_quads;
                        ui_compositions.push(skins);
                    }
                }
            }
        }
        let enter_overlay: Vec<UiRect> = viewport
            .filter(|_| self.frontend_runtime.enter_alpha() > 0.0)
            .map(|v| UiRect {
                min: [v.x as f32, v.y as f32],
                max: [(v.x + v.width) as f32, (v.y + v.height) as f32],
                color: [0.0, 0.0, 0.0, self.frontend_runtime.enter_alpha()],
            })
            .into_iter()
            .collect();
        for layer in ui_stack_order() {
            match layer {
                UiStackLayer::GameUi | UiStackLayer::NormalWindows => {}
                UiStackLayer::UiDebug =>
                {
                    #[cfg(feature = "dev-diagnostics")]
                    if let Some(frame) = ui_debug_frame.as_ref() {
                        let mut composition = UiComposition::new(&[], &frame.rects, &frame.texts);
                        composition.textured_quads = &frame.skin_quads;
                        ui_compositions.push(composition);
                    }
                }
                UiStackLayer::MessageDialog => {
                    if let Some(frame) = message_frame.as_ref() {
                        let mut composition = UiComposition::new(&[], &[], &frame.texts);
                        composition.textured_quads = &frame.skin_quads;
                        ui_compositions.push(composition);
                    }
                }
                UiStackLayer::ScreenFade => {
                    ui_compositions.push(UiComposition::new(&[], &enter_overlay, &[]));
                }
            }
        }
        #[cfg(feature = "dev-diagnostics")]
        let demand = self.diagnostics_demand();
        #[cfg(feature = "dev-diagnostics")]
        let persistent = self
            .debug
            .as_ref()
            .is_some_and(|d| has_persistent_dev_warnings(&d.ui));
        #[cfg(feature = "dev-diagnostics")]
        let frame = if demand.is_active() {
            self.assemble_diagnostics_frame(on_connection)
        } else if on_connection || persistent {
            self.display_only_frame(&window)
        } else {
            DiagnosticsFrame::default()
        };

        #[cfg(feature = "dev-diagnostics")]
        let mut actions = Vec::new();

        if let Some(renderer) = self.renderer.as_mut() {
            renderer.note_character_visibility(
                characters_seen.saturating_sub(characters_culled),
                characters_culled,
            );
        }
        let status = {
            let Some(renderer) = self.renderer.as_mut() else {
                return;
            };
            #[cfg(feature = "dev-diagnostics")]
            {
                let show_ab = self.debug.as_ref().is_some_and(|d| d.ui.show_rf_ab);
                if show_ab {
                    if frame_dt.is_finite() && frame_dt > 0.0 && frame_dt < 1.0 {
                        self.rf_ab_elapsed += frame_dt;
                    }
                } else {
                    self.rf_ab_elapsed = 0.0;
                }
                renderer.set_rf_ab_proof(show_ab.then_some(self.rf_ab_elapsed));
                let overlay = self.debug.as_mut();
                let mesh_group_slices: Vec<&[crate::renderer::MeshSplice]> =
                    mesh_groups.iter().map(Vec::as_slice).collect();
                renderer.render(
                    &quads,
                    &mesh_group_slices,
                    &ui_compositions,
                    effective_pixels_per_point(
                        window.scale_factor() as f32,
                        self.display.settings().ui_scale,
                    ),
                    |pass| {
                        let Some(overlay) = overlay else {
                            return Vec::new();
                        };
                        let (extras, commands) = overlay.submit_frame(&window, pass, &frame);
                        actions = commands;
                        extras
                    },
                )
            }
            #[cfg(not(feature = "dev-diagnostics"))]
            {
                let _ = (&window, on_connection);
                let mesh_group_slices: Vec<&[crate::renderer::MeshSplice]> =
                    mesh_groups.iter().map(Vec::as_slice).collect();
                renderer.render(
                    &quads,
                    &mesh_group_slices,
                    &ui_compositions,
                    effective_pixels_per_point(
                        window.scale_factor() as f32,
                        self.display.settings().ui_scale,
                    ),
                    |_| Vec::new(),
                )
            }
        };

        #[cfg(feature = "dev-diagnostics")]
        {
            self.apply_debug_commands(actions);
        }

        self.flush_display_requests();

        match status {
            FrameStatus::Drawn => {
                self.last_rendered_transition_frame = rendered_transition_frame;
            }
            FrameStatus::Skipped => {}
            FrameStatus::NeedsReconfigure => {
                self.last_rendered_transition_frame = None;
                if let Some(renderer) = self.renderer.as_mut() {
                    renderer.reconfigure();
                }
            }
            FrameStatus::DeviceLost => {
                self.fatal = Some("GPU surface validation failure".to_string());
                event_loop.exit();
                return;
            }
        }
        #[cfg(feature = "dev-diagnostics")]
        if let (Some(renderer), Some(debug)) = (self.renderer.as_ref(), self.debug.as_mut()) {
            debug.ui.prototype_submit_us = renderer.last_submit_us();
            let submit = renderer.last_submit_stats();
            if submit.groups_skipped > 0 || renderer.mesh_overflow_skips() > 0 {
                debug.ui.prototype_mesh_skipped = true;
            }
        }
        self.update_title();
    }

    #[cfg(feature = "dev-diagnostics")]
    fn display_only_frame(&self, window: &winit::window::Window) -> DiagnosticsFrame {
        let surface = self
            .renderer
            .as_ref()
            .map(|r| r.surface_size())
            .unwrap_or((0, 0));
        let mut display = collect_display_debug(window, surface, &self.display.settings());
        display.gameplay_pixel = self.renderer.as_ref().and_then(|renderer| {
            renderer
                .gameplay_pixel_viewport()
                .map(|vp| (vp.x, vp.y, vp.width, vp.height))
        });
        if let Some(renderer) = self.renderer.as_ref() {
            display.internal_render = renderer.internal_render_extent();
            display.internal_render_clamped = renderer.internal_render_clamped();
            display.render_scale_percent = renderer.render_scale().percent();
            display.world_msaa_samples = renderer.world_msaa_sample_count();
            display.world_msaa_4x_supported = renderer.msaa_4x_supported();
        }
        DiagnosticsFrame::display_only(display)
    }

    #[cfg(feature = "dev-diagnostics")]
    fn assemble_diagnostics_frame(&mut self, on_connection: bool) -> DiagnosticsFrame {
        use purgatory_simulation::TICK_RATE_HZ;

        let impairment = self
            .network
            .as_mut()
            .map(|n| n.poll_impairment_metrics())
            .unwrap_or_default();

        let Some(window) = self.window.as_ref() else {
            return self.empty_diagnostics_frame();
        };
        let Some(renderer) = self.renderer.as_ref() else {
            return self.empty_diagnostics_frame();
        };
        let cam = renderer.camera();
        let (physics, roster) = WorldRosterDiagnostics::from_world(&self.world, self.last_input);
        let mut display =
            collect_display_debug(window, renderer.surface_size(), &self.display.settings());
        display.gameplay_pixel = renderer
            .gameplay_pixel_viewport()
            .map(|vp| (vp.x, vp.y, vp.width, vp.height));
        display.internal_render = renderer.internal_render_extent();
        display.internal_render_clamped = renderer.internal_render_clamped();
        display.render_scale_percent = renderer.render_scale().percent();
        display.world_msaa_samples = renderer.world_msaa_sample_count();
        display.world_msaa_4x_supported = renderer.msaa_4x_supported();
        let runtime = RuntimeDiagnostics {
            frames: renderer.frames_drawn(),
            tick: self.clock.tick().get(),
            tick_rate_hz: TICK_RATE_HZ,
            window_width: renderer.surface_size().0,
            window_height: renderer.surface_size().1,
            display,
            fps: self.fps,
        };
        let map_id = self.last_observer.map(|(m, _, _)| m).unwrap_or(0);
        let replica_addr = self.replica.observer_address();
        let input_locked = self.gameplay_input_locked();
        let sim_local_pose = self.presented_local_pose();
        let origin = sim_local_pose.unwrap_or([0.0, 0.0]);
        let rects = aoi_policy_rects(origin, self.world.bounds());
        let interp_poses = self.interp.poses();
        let rows = replica_entity_debug_rows(&self.replica, rects, |id| {
            if self.replica.local_player() == Some(id) {
                self.frame_local.presented.or(sim_local_pose)
            } else {
                interp_poses
                    .iter()
                    .find(|p| p.entity_id == id)
                    .map(|p| p.position)
            }
        });
        let inspector = entity_inspector::build(
            roster.entities.iter().map(WorldEntityInput::from),
            physics.player.map(|p| p.id),
            &rows,
        );
        let mut replica_label_world = world_space_label_entries(
            world_space_labels_eligible(
                self.replica_matches_local_map(),
                self.map_fade.is_idle(),
                self.map_fade.presentation_ready(),
            ),
            &rows,
            |r| compact_world_space_label(r.role).to_string(),
        );
        bind_local_player_label_pose(&mut replica_label_world, self.frame_local.presented);
        let aoi = self.replica.aoi_debug();
        let world = WorldDiagnostics {
            roster,
            stage_name: "content",
            map_id,
            map_debug_name: self
                .registry
                .map_by_map_id(MapId::from_raw(map_id))
                .map(|m| m.debug_name.clone())
                .unwrap_or_else(|| "-".into()),
            observer_address: if self.replica.last_sequence().is_some() {
                format!(
                    "map={} ch={} inst={}",
                    replica_addr.0, replica_addr.1, replica_addr.2
                )
            } else {
                self.last_observer
                    .map(|(m, c, i)| format!("map={m} ch={c} inst={i}"))
                    .unwrap_or_else(|| "-".into())
            },
            observer_map: replica_addr.0,
            observer_channel: replica_addr.1,
            observer_instance: replica_addr.2,
            transition_banner: self.map_fade.debug_banner().unwrap_or_default(),
            transition_missing: if self.map_fade.is_idle() {
                String::new()
            } else {
                self.map_fade.flags().missing_csv(self.map_fade.kind())
            },
            transition_stalled: self.map_fade.stalled(),
            input_gate_label: input_gate_debug_label(
                input_locked,
                self.map_fade.is_idle(),
                matches!(self.map_fade.kind(), TransitionKind::Map),
                self.last_observer,
                replica_addr,
            )
            .into(),
            input_movement_neutral: input_locked,
            content_registry_count: self.registry.definition_count() as u32,
            content_map_labels: self
                .registry
                .iter_maps()
                .map(|m| {
                    format!(
                        "{} => MapId {}",
                        m.authored_id,
                        self.registry
                            .map_id(m.content_id)
                            .map(|id| id.to_string())
                            .unwrap_or_else(|| "-".into())
                    )
                })
                .collect(),
            observer_entity: self.replica.local_player().map(|id| id.to_string()),
            observer_enter_bounds: format!(
                "[{:.1},{:.1}] x [{:.1},{:.1}]",
                rects.enter.min_x(),
                rects.enter.max_x(),
                rects.enter.min_y(),
                rects.enter.max_y()
            ),
            observer_leave_bounds: format!(
                "[{:.1},{:.1}] x [{:.1},{:.1}]",
                rects.leave.min_x(),
                rects.leave.max_x(),
                rects.leave.min_y(),
                rects.leave.max_y()
            ),
            aoi_candidates: aoi.map(|d| d.candidates),
            aoi_known: aoi.map(|d| d.known),
            aoi_want_enter: aoi.map(|d| d.want_enter),
            aoi_want_leave: aoi.map(|d| d.want_leave),
            replica_entity_rows: rows
                .iter()
                .map(|r| {
                    let recent = r.recent.map(|s| format!(" · {s}")).unwrap_or_default();
                    format!("{} | {}{recent}", r.label, r.band_label)
                })
                .collect(),
            replica_recent_left: self
                .replica
                .recent_lifecycle()
                .filter(|n| n.event == ReplicaLifecycleEvent::Left)
                .map(|n| {
                    format!(
                        "{} Left @ tick {}",
                        semantic_label(n.kind, n.entity_id, false),
                        n.tick
                    )
                })
                .collect(),
            replica_label_world,
            inspector,
        };
        let routing = replica_interact_routing(&self.replica);
        let interp = self.interp.diagnostics();
        let pred = self.prediction.diagnostics(&self.world, &self.replica);
        let network = NetworkDiagnostics {
            lifecycle: self.lifecycle.snapshot(),
            inventory: self.lifecycle.view().inventory.clone(),
            net_input_seq: self.intent.sequence,
            net_input_sent: self.intent.commands_sent,
            net_move_axis: self.intent.move_axis.to_i8(),
            net_jump: self.intent.jump_pressed,
            net_down: self.intent.down_held,
            replica_seq: self.replica.last_sequence(),
            replica_tick: self.replica.last_server_tick(),
            replica_entities: self.replica.len() as u32,
            replica_epoch: self.replica.observer_epoch(),
            replica_frame_enters: self.replica.last_frame_enters(),
            replica_frame_updates: self.replica.last_frame_updates(),
            replica_frame_leaves: self.replica.last_frame_leaves(),
            replica_total_enters: self.replica.total_enters(),
            replica_total_updates: self.replica.total_updates(),
            replica_total_leaves: self.replica.total_leaves(),
            replica_local: self.replica.local_player().map(|id| id.to_string()),
            replica_stale: self.replica.stale_ignored,
            replica_duplicate: self.replica.duplicate_ignored,
            replica_malformed: self.snapshot_malformed,
            replica_age_ms: self
                .replica
                .snapshot_age(Instant::now())
                .map(|d| d.as_millis() as u64),
            interact_ui: self.ui_runtime.to_string(),
            interact_status: InteractStatusView::from_runtime(
                &self.ui_runtime,
                self.interact_last_transition.clone(),
                &trail_display(&self.interact_trail),
            ),
            interact_nearest: routing.nearest_interaction.map(|(id, _)| id.to_string()),
            interact_nearest_distance: routing.nearest_interaction.map(|(_, dist)| dist),
            interact_nearest_portal: routing.nearest_portal.map(|(id, _)| id.to_string()),
            interact_nearest_portal_distance: routing.nearest_portal.map(|(_, dist)| dist),
            portal_eligible: routing.portal_eligible,
            interact_last_request: if self.last_interact_request.is_empty() {
                "-".into()
            } else {
                self.last_interact_request.clone()
            },
            interact_last_result: if self.last_interact_result.is_empty() {
                "-".into()
            } else {
                self.last_interact_result.clone()
            },
            replica_interactables: replica_kind_labels(&self.replica, ReplicatedKind::Interactable),
            replica_portals: replica_kind_labels(&self.replica, ReplicatedKind::Portal),
            replica_player_pos: self.replica.local_entity().map(|e| e.position),
            nearest_portal_pos: routing.nearest_portal_pos,
            interp,
            remote_motion: remote_motion_probe(
                &self.replica,
                &self.interp,
                &self.characters,
                self.replica
                    .local_entity()
                    .map(|e| aoi_policy_rects(e.position, self.world.bounds())),
            ),
            pred,
            impairment,
        };
        let camera = CameraDiagnostics {
            position: cam.position,
            viewport_width: cam.viewport_width,
            viewport_height: cam.viewport_height,
            parallax_far: PARALLAX_FAR,
            parallax_mid: PARALLAX_MID,
            parallax_near: PARALLAX_NEAR,
            motion: self.last_camera_motion,
            presented_player_pos: self.frame_local.presented,
            desired: self.camera_follow.desired,
            deadzone_half_x: self.camera_follow.config.half_x,
            deadzone_half_y: self.camera_follow.config.half_y,
            smooth_time_x: self.camera_follow.config.smooth_time_x,
            smooth_time_y: self.camera_follow.config.smooth_time_y,
            following_x: self.camera_follow.following_x,
            following_y: self.camera_follow.following_y,
            jitter: self.jitter_trace.summary(self.local_presentation.offset()),
        };
        let mut presentation = PresentationDiagnostics {
            skeleton_inspect: None,
            characters: self.characters.len(),
            bound: 0,
            hidden: 0,
            missing: Vec::new(),
        };
        if !on_connection
            && self.frame_local.presented.is_some()
            && let Some(renderer) = self.renderer.as_ref()
        {
            let idx = self
                .debug
                .as_ref()
                .map(|d| d.ui.skeleton_inspect_index.min(15))
                .unwrap_or(0);
            let bone = purgatory_skeleton::BoneIndex::from_u8(idx);
            if let (Some(local), Some(world_xf)) = (
                self.skeleton.local().get(bone),
                self.skeleton.world().get(bone),
            ) {
                let preview_scale = self
                    .debug
                    .as_ref()
                    .map(|d| {
                        crate::skeleton_debug::character_visual_scale(
                            d.ui.skeleton_debug_preview_scale,
                        )
                    })
                    .unwrap_or(crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115);
                let root = self
                    .skeleton
                    .world()
                    .get(purgatory_skeleton::ROOT)
                    .map(|t| t.translation)
                    .unwrap_or(world_xf.translation);
                let preview_t = crate::skeleton_debug::scale_about_root(
                    world_xf.translation,
                    root,
                    preview_scale,
                );
                let ndc = renderer.camera().world_to_ndc(preview_t);
                let screen = renderer
                    .gameplay_pixel_viewport()
                    .map(|vp| vp.ndc_to_px(ndc));
                presentation.skeleton_inspect = Some(crate::debug::SkeletonInspectDebug {
                    index: idx,
                    name: crate::skeleton_debug::HUMANOID_V0_BONE_LABELS[usize::from(idx)].into(),
                    local_t: local.translation,
                    local_r: local.rotation,
                    world_t: world_xf.translation,
                    world_r: world_xf.rotation,
                    screen,
                });
            }
        }
        if let Some(id) = self.replica.local_player() {
            let key = PresentationEntityKey::new(id.index, id.generation);
            if let Some(entry) = self.characters.get(key) {
                presentation.bound = entry.bound().len();
                presentation.hidden = entry.hidden_base();
                presentation.missing = entry
                    .missing()
                    .iter()
                    .map(|m| {
                        let label = self.registry.label(m.content_id).unwrap_or("unknown");
                        format!("{:?} {label} {:?}", m.slot, m.reason)
                    })
                    .collect();
            }
        }
        DiagnosticsFrame {
            runtime,
            physics,
            world,
            network,
            camera,
            presentation,
            rf: self.rf_proof,
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn empty_diagnostics_frame(&self) -> DiagnosticsFrame {
        let (physics, roster) = WorldRosterDiagnostics::from_world(&self.world, self.last_input);
        DiagnosticsFrame {
            runtime: RuntimeDiagnostics {
                tick: self.clock.tick().get(),
                tick_rate_hz: purgatory_simulation::TICK_RATE_HZ,
                fps: self.fps,
                ..Default::default()
            },
            physics,
            world: WorldDiagnostics {
                roster,
                stage_name: "content",
                map_debug_name: "-".into(),
                observer_address: "-".into(),
                input_gate_label: "INPUT: ACTIVE".into(),
                observer_enter_bounds: "—".into(),
                observer_leave_bounds: "—".into(),
                ..Default::default()
            },
            network: NetworkDiagnostics {
                lifecycle: self.lifecycle.snapshot(),
                interact_ui: "Idle".into(),
                interact_last_request: "-".into(),
                interact_last_result: "-".into(),
                interp: self.interp.diagnostics(),
                pred: self.prediction.diagnostics(&self.world, &self.replica),
                ..Default::default()
            },
            camera: CameraDiagnostics {
                parallax_far: PARALLAX_FAR,
                parallax_mid: PARALLAX_MID,
                parallax_near: PARALLAX_NEAR,
                motion: self.last_camera_motion,
                ..Default::default()
            },
            presentation: PresentationDiagnostics::default(),
            rf: self.rf_proof,
        }
    }

    #[cfg(feature = "dev-diagnostics")]
    fn append_rf_scene(&mut self, quads: &mut Vec<DrawQuad>, camera: &Camera, dt: f32) {
        let show_ab = self.debug.as_ref().is_some_and(|d| d.ui.show_rf_ab);
        let show = self.debug.as_ref().is_some_and(|d| d.ui.show_rf_scene) && !show_ab;
        if !show {
            self.rf_elapsed = 0.0;
            self.rf_proof = None;
            return;
        }
        if dt.is_finite() && dt > 0.0 && dt < 1.0 {
            self.rf_elapsed += dt;
        }
        let remaining = MAX_QUADS.saturating_sub(quads.len());
        quads.extend(rf_scene_quads(self.rf_elapsed).into_iter().take(remaining));
        let Some(renderer) = self.renderer.as_ref() else {
            return;
        };
        let Some((iw, ih)) = renderer.internal_render_extent() else {
            return;
        };
        let Some(output) = renderer.gameplay_pixel_viewport() else {
            return;
        };
        let internal = PixelViewport {
            x: 0,
            y: 0,
            width: iw,
            height: ih,
        };
        let proof = rf_probe_proof(
            self.rf_elapsed,
            camera,
            internal,
            output,
            self.rf_proof.as_ref(),
        );
        if self.debug.as_ref().is_some_and(|d| d.ui.rf_log_vertices) {
            eprintln!("{}", proof.compact_line());
        }
        self.rf_proof = Some(proof);
    }

    #[cfg(feature = "dev-diagnostics")]
    fn apply_debug_commands(&mut self, commands: Vec<DebugCommand>) {
        for command in commands {
            match command {
                DebugCommand::ResetPlayer => {
                    let replica = reset_player_uses_replica(self.replica.local_entity().is_some());
                    if replica {
                        self.prediction.force_reanchor_from_replica(
                            &self.replica,
                            &mut self.world,
                            self.clock.tick().get(),
                        );
                        self.local_presentation.request_snap();
                        println!(
                            "PURGATORY debug: Reanchor Prediction → snap to replica (no server teleport; pose may not move)"
                        );
                    } else {
                        self.world
                            .apply_debug_action(purgatory_simulation::DebugAction::ResetPlayer);
                        self.local_presentation.request_snap();
                        self.pending_center_on_player = true;
                        println!("PURGATORY debug: Reset to Spawn → local spawn reset");
                    }
                    if let Some(debug) = self.debug.as_mut() {
                        debug.ui.note_dev_action_flash(reset_action_flash(replica));
                    }
                }
                DebugCommand::ResetToSpawn => {
                    if self.lifecycle.screen() == ClientScreen::Game {
                        if let Some(network) = &self.network {
                            println!("DEV_RESET send DevResetPlayer");
                            if network.try_send_dev_reset_player() {
                                if let Some(debug) = self.debug.as_mut() {
                                    debug.ui.note_dev_action_flash(RESET_TO_SPAWN_FLASH);
                                }
                            } else {
                                eprintln!("DEV_RESET send failed (input channel full or closed)");
                            }
                        }
                    } else {
                        self.world
                            .apply_debug_action(purgatory_simulation::DebugAction::ResetPlayer);
                        self.local_presentation.request_snap();
                        self.pending_center_on_player = true;
                        println!("PURGATORY debug: Reset to Spawn Point -> local spawn reset");
                        if let Some(debug) = self.debug.as_mut() {
                            debug.ui.note_dev_action_flash(RESET_TO_SPAWN_FLASH);
                        }
                    }
                }
                DebugCommand::Connect => self.request_connect(),
                DebugCommand::Disconnect => self.request_disconnect(),
                DebugCommand::SetChannel(channel) => {
                    if self.channel_actions_blocked() {
                        eprintln!("6D_CHANNEL change blocked during membership transition");
                        continue;
                    }
                    if let Some(network) = &self.network {
                        println!("6D_CHANNEL send ChangeChannel channel={channel}");
                        if !network.try_send_dev_set_channel(channel) {
                            eprintln!("6D_CHANNEL send failed (input channel full or closed)");
                        }
                    }
                }
                DebugCommand::SetMoveSpeed(speed) => {
                    let local_speed = speed.map(|value| {
                        crate::debug::sanitize_debug_move_speed(f32::from(value) / 100.0)
                    });
                    if let Some(player) = self.world.player_id() {
                        let _ = self.world.set_player_speed_override(player, local_speed);
                    }
                    if self.lifecycle.screen() == ClientScreen::Game
                        && let Some(network) = &self.network
                        && !network.try_send_dev_set_speed(speed)
                    {
                        eprintln!("DEV_SPEED send failed");
                    }
                }
                DebugCommand::SetJumpSpeed(jump) => {
                    let local_jump = jump.map(|value| {
                        crate::debug::sanitize_debug_jump_speed(f32::from(value) / 100.0)
                    });
                    if let Some(player) = self.world.player_id() {
                        let _ = self
                            .world
                            .set_player_jump_speed_override(player, local_jump);
                    }
                    if self.lifecycle.screen() == ClientScreen::Game
                        && let Some(network) = &self.network
                        && !network.try_send_dev_set_jump(jump)
                    {
                        eprintln!("DEV_JUMP send failed");
                    }
                }
                DebugCommand::SpawnNpc(npc_content_id) => {
                    if self.lifecycle.screen() == ClientScreen::Game
                        && let Some(network) = &self.network
                    {
                        println!("DEV_NPC_SPAWN send npc={npc_content_id}");
                        if network.try_send_dev_spawn_npc(npc_content_id) {
                            if let Some(debug) = self.debug.as_mut() {
                                debug.ui.note_dev_action_flash("NPC spawn request sent");
                            }
                        } else {
                            eprintln!("DEV_NPC_SPAWN send failed");
                        }
                    }
                }
                DebugCommand::SpawnMonster(monster_content_id) => {
                    if self.lifecycle.screen() == ClientScreen::Game
                        && let Some(network) = &self.network
                    {
                        println!("DEV_MONSTER_SPAWN send monster={monster_content_id}");
                        if network.try_send_dev_spawn_monster(monster_content_id) {
                            if let Some(debug) = self.debug.as_mut() {
                                debug.ui.note_dev_action_flash("Monster spawn request sent");
                            }
                        } else {
                            eprintln!("DEV_MONSTER_SPAWN send failed");
                        }
                    }
                }
                DebugCommand::SetResolution(resolution) => {
                    if self.display.set_resolution(resolution).is_err() {
                        eprintln!(
                            "PURGATORY display: rejected invalid resolution {}x{}",
                            resolution.width, resolution.height
                        );
                    }
                }
                DebugCommand::SetRenderScale(scale) => {
                    if self.display.set_render_scale(scale) {
                        if let Some(renderer) = self.renderer.as_mut() {
                            renderer.set_render_scale(scale);
                            let gameplay = renderer.gameplay_pixel_viewport();
                            let internal = renderer.internal_render_extent();
                            println!(
                                "PURGATORY display: render_scale {}% framebuffer {}x{} gameplay {} internal {} fov_unchanged",
                                scale.percent(),
                                renderer.surface_size().0,
                                renderer.surface_size().1,
                                gameplay
                                    .map(|vp| format!("{}x{}", vp.width, vp.height))
                                    .unwrap_or_else(|| "—".into()),
                                internal
                                    .map(|(w, h)| format!("{w}x{h}"))
                                    .unwrap_or_else(|| "—".into()),
                            );
                        }
                        if let Some(window) = &self.window {
                            window.request_redraw();
                        }
                    }
                }
                DebugCommand::SetWorldMsaa(mode) => {
                    if let Some(renderer) = self.renderer.as_mut() {
                        let before = renderer.camera().view_proj_column_major();
                        if renderer.set_world_msaa(mode) {
                            let after = renderer.camera().view_proj_column_major();
                            println!(
                                "PURGATORY display: world_msaa {} samples={} 4x_supported={} fov_unchanged={}",
                                renderer.world_msaa().as_str(),
                                renderer.world_msaa_sample_count(),
                                renderer.msaa_4x_supported(),
                                before == after
                            );
                        }
                        if let Some(window) = &self.window {
                            window.request_redraw();
                        }
                    }
                }
                DebugCommand::PresentationAttack => {
                    if let Some(network) = &self.network {
                        println!("A5_ONESHOT send Attack");
                        if !network.try_send_dev_presentation_oneshot(1) {
                            eprintln!(
                                "A5_ONESHOT send Attack failed (input channel full or closed)"
                            );
                        }
                    }
                }
                DebugCommand::PresentationHurt => {
                    if let Some(network) = &self.network {
                        println!("A5_ONESHOT send Hurt");
                        if !network.try_send_dev_presentation_oneshot(2) {
                            eprintln!("A5_ONESHOT send Hurt failed (input channel full or closed)");
                        }
                    }
                }
                DebugCommand::Equip(authored) => self.send_debug_equip(authored),
                DebugCommand::EquipItem(item) => self.send_debug_equip_item(item),
                DebugCommand::UnequipSlot(slot) => self.send_debug_unequip(slot),
                DebugCommand::UnequipAll => {
                    for slot in 0..purgatory_simulation::EquipmentSlot::COUNT as u8 {
                        self.send_debug_unequip(slot);
                    }
                }
                DebugCommand::AnimationPlay => self.animation_player.set_playing(true),
                DebugCommand::AnimationPause => self.animation_player.set_playing(false),
                DebugCommand::AnimationReset => self.animation_player.reset(),
                DebugCommand::DumpJitterTrace => self.dump_jitter_trace(),
                DebugCommand::ImpairmentStall { ms } => {
                    if let Some(network) = &self.network {
                        let _ =
                            network.try_trigger_input_stall(Duration::from_millis(u64::from(ms)));
                    }
                }
                DebugCommand::ResetImpairmentMetrics => {
                    if let Some(network) = &self.network {
                        let _ = network.try_reset_impairment_metrics();
                    }
                }
                DebugCommand::ClearNetworkHistory => self.lifecycle.clear_history(),
                DebugCommand::CenterOnPlayer => self.pending_center_on_player = true,
            }
        }
    }
}

#[cfg(feature = "dev-diagnostics")]
fn remote_motion_probe(
    replica: &crate::replica::ReplicatedWorld,
    interp: &crate::interp::InterpolationBuffer,
    characters: &CharacterPresentationSet,
    rects: Option<purgatory_simulation::AoiRects>,
) -> RemoteMotionProbe {
    let local = replica.local_player();
    let Some(entity) = replica
        .iter()
        .find(|entity| entity.kind == ReplicatedKind::Player && Some(entity.entity_id) != local)
    else {
        return RemoteMotionProbe::default();
    };
    let (interp_pos, used_interp) =
        interpolated_or_replica_pose(interp.poses(), entity.entity_id, entity.position);
    let key = PresentationEntityKey::new(entity.entity_id.index, entity.entity_id.generation);
    let entry = characters.get(key);
    let presented = entry.map(|e| e.state().pose);
    let presented_root = entry.map(|e| e.prepared().input.root_position);
    let (history_with_entity, entity_oldest_tick, entity_newest_tick) =
        interp.remote_history_span(entity.entity_id);
    let unique = interp.remote_unique_transform_span(entity.entity_id);
    let bracket = interp.remote_entity_bracket(entity.entity_id);
    let aoi_band = rects.map(|r| band_label(classify_band(entity.position, r)));
    let observer_distance = local.and_then(|id| replica.get(id)).map(|local_e| {
        let dx = entity.position[0] - local_e.position[0];
        let dy = entity.position[1] - local_e.position[1];
        (dx * dx + dy * dy).sqrt()
    });
    RemoteMotionProbe {
        entity_index: Some(entity.entity_id.index),
        entity_generation: Some(entity.entity_id.generation),
        attachments: entry.map(|e| e.bound().len() as u32).unwrap_or(0),
        used_interp,
        auth: Some(entity.position),
        interp: Some(interp_pos),
        presented,
        presented_root,
        dx_auth_interp: Some(entity.position[0] - interp_pos[0]),
        dx_interp_presented: presented.map(|p| interp_pos[0] - p[0]),
        aoi_band,
        observer_distance,
        last_auth_transform_tick: (entity.last_transform_tick > 0)
            .then_some(entity.last_transform_tick),
        effective_received_gap: if entity.last_transform_gap > 0 {
            Some(entity.last_transform_gap)
        } else {
            unique.last_gap
        },
        max_received_gap: (entity.max_transform_gap > 0).then_some(entity.max_transform_gap),
        unique_history_ticks: unique.ticks,
        unique_history_len: unique.ticks_len,
        unique_count: unique.unique_count,
        unique_oldest_tick: unique.oldest_tick,
        unique_newest_tick: unique.newest_tick,
        entity_bracket_a: bracket.sample_a,
        entity_bracket_b: bracket.sample_b,
        entity_alpha: bracket.alpha,
        entity_clamped_newest: bracket.clamped_newest,
        history_with_entity,
        entity_oldest_tick,
        entity_newest_tick,
    }
}

fn capture_source_presentation(
    interp: &crate::interp::InterpolationBuffer,
    replica: &crate::replica::ReplicatedWorld,
    npc_quads: Vec<DrawQuad>,
) -> FrozenPresentation {
    let mut remotes = interp
        .poses()
        .iter()
        .copied()
        .filter(|pose| {
            replica
                .get(pose.entity_id)
                .is_some_and(|e| e.kind == ReplicatedKind::Player)
        })
        .collect::<Vec<_>>();
    if remotes.is_empty() {
        remotes = replica
            .iter()
            .filter(|entity| {
                entity.kind == ReplicatedKind::Player
                    && replica.local_player() != Some(entity.entity_id)
            })
            .map(|entity| PresentationPose {
                entity_id: entity.entity_id,
                position: entity.position,
            })
            .collect();
    }
    FrozenPresentation {
        remotes,
        interactable_quads: interactable_quads(replica),
        portal_quads: portal_quads(replica),
        npc_quads,
    }
}

/// Visible FadeOut must not rebuild Master V1 / social NPC presentation from a
/// destination replica that may already be applied (map transitions). Channel
/// membership fades usually keep the same entities, which is why they looked fine.
#[must_use]
fn should_refresh_character_presentation(hold_source: bool) -> bool {
    !hold_source
}

fn visible_npc_quads(
    hold_source: bool,
    frozen: Option<&FrozenPresentation>,
    replica_live: bool,
    live: impl FnOnce() -> Vec<DrawQuad>,
) -> Vec<DrawQuad> {
    if hold_source {
        frozen.map(|f| f.npc_quads.clone()).unwrap_or_default()
    } else if replica_live {
        live()
    } else {
        Vec::new()
    }
}

fn visible_item_drop_quads(
    hold_source: bool,
    replica_live: bool,
    replica: &crate::replica::ReplicatedWorld,
    icons: &UiItemIconAssets,
) -> Vec<DrawQuad> {
    if hold_source || !replica_live {
        Vec::new()
    } else {
        item_drop_quads(replica, icons)
    }
}

#[must_use]
#[allow(dead_code)] // used by unit tests below
fn visible_remote_poses<'a>(
    hold_source: bool,
    frozen: Option<&'a FrozenPresentation>,
    replica_live: bool,
    interp: &'a crate::interp::InterpolationBuffer,
) -> &'a [PresentationPose] {
    if hold_source {
        frozen.map(|f| f.remotes.as_slice()).unwrap_or(&[])
    } else if replica_live {
        interp.poses()
    } else {
        &[]
    }
}

fn visible_interactable_quads(
    hold_source: bool,
    frozen: Option<&FrozenPresentation>,
    replica_live: bool,
    replica: &crate::replica::ReplicatedWorld,
) -> Vec<DrawQuad> {
    if hold_source {
        frozen
            .map(|f| f.interactable_quads.clone())
            .unwrap_or_default()
    } else if replica_live {
        interactable_quads(replica)
    } else {
        Vec::new()
    }
}

fn visible_portal_quads(
    hold_source: bool,
    frozen: Option<&FrozenPresentation>,
    replica_live: bool,
    replica: &crate::replica::ReplicatedWorld,
) -> Vec<DrawQuad> {
    if hold_source {
        frozen.map(|f| f.portal_quads.clone()).unwrap_or_default()
    } else if replica_live {
        portal_quads(replica)
    } else {
        Vec::new()
    }
}

fn scene_quads(
    world: &World,
    local_pose: Option<[f32; 2]>,
    remote_poses: &[PresentationPose],
    _local_preview_scale: f32,
    show_player_aabbs: bool,
) -> Vec<DrawQuad> {
    let mut quads = Vec::with_capacity(8);
    for view in world.iter_platforms() {
        // Authored FOOTNOTE segments are gameplay collision geometry, not
        // visible world art. Their AABB exists only for broad-phase queries.
        if view.platform.is_segment() {
            continue;
        }
        let color = match view.platform.kind {
            PlatformKind::Solid => {
                if view.platform.half_extents[0] >= 7.0 {
                    SOLID_FLOOR_COLOR
                } else {
                    SOLID_PLATFORM_COLOR
                }
            }
            PlatformKind::OneWay => ONEWAY_COLOR,
            _ => SOLID_PLATFORM_COLOR,
        };
        quads.push(aabb_quad(view.aabb(), color));
    }
    if show_player_aabbs {
        if let Some(position) = local_pose {
            push_collision_aabb_outline(Aabb::new(position, PLAYER_HALF_EXTENTS), &mut quads);
        }
        for pose in remote_poses {
            // NPC poses are drawn via npc_quads; remotes here are remote players only.
            push_collision_aabb_outline(Aabb::new(pose.position, PLAYER_HALF_EXTENTS), &mut quads);
        }
    }
    let b = world.bounds();
    quads.push(DrawQuad::rect(
        [b.min_x + 0.6, b.max_y - 0.6],
        [0.35, 0.35],
        MARKER_COLOR,
    ));
    quads
}

/// The existing optional equipment domain is the wire-visible humanoid facet.
/// `Some(empty)` is intentionally distinct from no equipment domain.
fn is_humanoid_social_npc(entity: &ReplicatedEntity) -> bool {
    entity.kind == ReplicatedKind::Npc && entity.equipment.is_some()
}

#[allow(clippy::too_many_arguments)]
fn npc_quads(
    replica: &crate::replica::ReplicatedWorld,
    interp: &crate::interp::InterpolationBuffer,
    oneshots: &PresentationOneShotTable,
    sheets: &HashMap<ContentId, crate::npc_presentation::SpriteSheet>,
    players: &mut HashMap<
        PresentationEntityKey,
        (
            crate::npc_presentation::SpriteAnimationPlayer,
            PresentationActivity,
            bool,
        ),
    >,
    accept_sheet: &crate::npc_presentation::OverheadSheet,
    turn_sheet: &crate::npc_presentation::OverheadSheet,
    accept_player: &mut crate::npc_presentation::SpriteAnimationPlayer,
    turn_player: &mut crate::npc_presentation::SpriteAnimationPlayer,
    local_player_position: Option<[f32; 2]>,
    frame_dt: f32,
    show_overhead_animation_proofs: bool,
) -> Vec<DrawQuad> {
    let poses = interp.poses();
    let server_tick = replica.last_server_tick();
    let mut visible = std::collections::HashSet::new();
    let mut accept_shown = false;
    let mut quads = replica
        .iter()
        .filter(|entity| entity.kind == ReplicatedKind::Npc && !is_humanoid_social_npc(entity))
        .flat_map(|entity| {
            let position = poses
                .iter()
                .find(|p| p.entity_id == entity.entity_id)
                .map(|p| p.position)
                .unwrap_or(entity.position);
            let aabb = Aabb::new(position, [0.35, 0.55]);
            let key =
                PresentationEntityKey::new(entity.entity_id.index, entity.entity_id.generation);
            let dead = entity.health.is_some_and(|health| health.current <= 0.0);
            let hurt = !dead
                && oneshots.activity_of(key, server_tick)
                    == Some(crate::character_presentation::PresentationActivity::Hurt);
            let respawning = !dead
                && replica.recent_lifecycle().any(|note| {
                    note.entity_id == entity.entity_id
                        && note.kind == ReplicatedKind::Npc
                        && note.event == crate::replica::ReplicaLifecycleEvent::Entered
                        && server_tick.saturating_sub(note.tick) <= 12
                });
            let cue = npc_visual_cue(dead, hurt, respawning);
            let key =
                PresentationEntityKey::new(entity.entity_id.index, entity.entity_id.generation);
            visible.insert(key);
            if cue == NpcVisualCue::Dead {
                let mut quads = vec![aabb_quad(aabb, NPC_DEAD_COLOR)];
                quads.push(DrawQuad::rect(
                    [position[0], position[1] + 0.48],
                    [0.55, 0.12],
                    NPC_DEAD_COLOR,
                ));
                return quads;
            }
            let one_shot = oneshots.activity_of(key, server_tick);
            let requested = base_activity(entity.velocity[0], one_shot);
            let state = players.entry(key).or_insert_with(|| {
                (
                    SpriteAnimationPlayer::new(),
                    if requested == PresentationActivity::Hurt {
                        PresentationActivity::Idle
                    } else {
                        requested
                    },
                    entity.velocity[0] < -0.01,
                )
            });
            let flash = requested == PresentationActivity::Hurt;
            let underlying = if flash { state.1 } else { requested };
            state.0.set_clip(clip_name(underlying));
            if state.1 != underlying {
                state.1 = underlying;
            }
            if entity.velocity[0] > 0.01 {
                state.2 = false;
            } else if entity.velocity[0] < -0.01 {
                state.2 = true;
            }
            let Some(sheet) = entity
                .content_id
                .and_then(|content_id| sheets.get(&content_id))
            else {
                return vec![aabb_quad(aabb, NPC_STATE_INDICATOR_COLOR)];
            };
            let clip = sheet.clip(clip_name(state.1));
            state.0.advance(clip, frame_dt);
            let frame = state.0.frame(clip).unwrap_or(0);
            let mut quads = vec![sheet.quad(position, frame, flash, state.2)];
            if show_overhead_animation_proofs && !accept_shown {
                accept_shown = true;
                accept_sheet.advance(accept_player, frame_dt);
                quads.push(accept_sheet.quad(accept_player, [position[0], position[1] + 0.72]));
            }
            if cue == NpcVisualCue::Hurt {
                quads.push(DrawQuad::rect(
                    [position[0], position[1] + 0.48],
                    [0.55, 0.12],
                    NPC_STATE_INDICATOR_COLOR,
                ));
            } else if cue == NpcVisualCue::Dead {
                quads.push(DrawQuad::rect(
                    [position[0], position[1] + 0.48],
                    [0.55, 0.12],
                    NPC_DEAD_COLOR,
                ));
            } else if cue == NpcVisualCue::Respawn {
                quads.push(DrawQuad::triangle(
                    [position[0], position[1] + 0.52],
                    [0.5, 0.28],
                    NPC_RESPAWN_COLOR,
                ));
            }
            quads
        })
        .collect::<Vec<_>>();
    if show_overhead_animation_proofs && let Some(position) = local_player_position {
        turn_sheet.advance(turn_player, frame_dt);
        quads.push(turn_sheet.quad(turn_player, [position[0], position[1] + 1.0]));
    }
    players.retain(|key, _| visible.contains(key));
    quads
}

/// Replica v19 does not carry authored collision bounds or content identity.
/// These DEV outlines therefore use the current presentation-class bounds
/// without changing or claiming authority over server collision.
#[cfg(feature = "dev-diagnostics")]
fn npc_debug_aabb_quads(replica: &ReplicatedWorld, interp: &InterpolationBuffer) -> Vec<DrawQuad> {
    let poses = interp.poses();
    let mut quads = Vec::new();
    for entity in replica
        .iter()
        .filter(|entity| entity.kind == ReplicatedKind::Npc)
    {
        let position = poses
            .iter()
            .find(|pose| pose.entity_id == entity.entity_id)
            .map(|pose| pose.position)
            .unwrap_or(entity.position);
        let aabb = if is_humanoid_social_npc(&entity) {
            Aabb::new(position, PLAYER_HALF_EXTENTS)
        } else {
            Aabb::new([position[0], position[1] + 0.10], [0.30, 0.30])
        };
        push_collision_aabb_outline(aabb, &mut quads);
    }
    quads
}

fn interactable_marker_at(position: [f32; 2]) -> [DrawQuad; 2] {
    let aabb = Aabb::new(position, INTERACTABLE_HALF);
    [
        aabb_quad(aabb, INTERACTABLE_BODY_COLOR),
        DrawQuad::rect(
            [position[0], position[1] + INTERACTABLE_HALF[1] + 0.16],
            [0.36, 0.32],
            INTERACTABLE_CAP_COLOR,
        ),
    ]
}

fn interactable_quads(replica: &ReplicatedWorld) -> Vec<DrawQuad> {
    replica
        .iter()
        .filter(|entity| entity.kind == ReplicatedKind::Interactable)
        .flat_map(|entity| interactable_marker_at(entity.position))
        .collect()
}

fn portal_quads(replica: &ReplicatedWorld) -> Vec<DrawQuad> {
    replica
        .iter()
        .filter(|entity| entity.kind == ReplicatedKind::Portal)
        .map(|entity| DrawQuad::triangle(entity.position, [0.9, 1.4], PORTAL_COLOR))
        .collect()
}

fn item_drop_quads(replica: &ReplicatedWorld, icons: &UiItemIconAssets) -> Vec<DrawQuad> {
    replica
        .iter()
        .filter(|entity| entity.kind == ReplicatedKind::Item)
        .map(|entity| {
            let center = [entity.position[0], entity.position[1] + 0.22];
            if let Some(content_id) = entity.content_id
                && let Some((texture, uvs)) = icons.world_sprite(content_id)
            {
                let half = 0.21;
                return DrawQuad::textured_sprite(
                    texture,
                    center,
                    [[-half, -half], [half, -half], [half, half], [-half, half]],
                    uvs,
                    0.0,
                );
            }
            DrawQuad::rect(center, [0.42, 0.42], [0.95, 0.78, 0.18, 1.0])
        })
        .collect()
}

fn replica_interactable_count(replica: &ReplicatedWorld) -> usize {
    replica
        .iter()
        .filter(|entity| entity.kind == ReplicatedKind::Interactable)
        .count()
}

/// Rebuild local map geometry only after a real snapshot observer address exists.
/// An empty replica defaults to MapId 0, which is not a registry map.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum MapTransitionStep {
    None,
    FirstBaseline,
    StartFadeOut,
    StartMembershipFadeOut,
    WaitFade,
    SwapBaseline,
    RetargetAddress,
}

/// Keep destination-channel frames across the black reset. A zero destination
/// means the fade has no address yet, so nothing is classified as stale.
const CHANNEL_DIRECTORY_REFRESH: Duration = Duration::from_secs(2);

/// One list request at a time, and not again until the interval has elapsed.
fn should_refresh_channel_list(
    visible: bool,
    inflight: bool,
    since_send: Option<Duration>,
) -> bool {
    if !visible {
        return false;
    }
    if inflight && since_send.is_some_and(|elapsed| elapsed < CHANNEL_DIRECTORY_REFRESH) {
        return false;
    }
    !since_send.is_some_and(|elapsed| elapsed < CHANNEL_DIRECTORY_REFRESH)
}

fn retain_destination_membership_frames(
    dest_channel: u32,
    frames: Vec<ReplicationFrame>,
) -> Vec<ReplicationFrame> {
    if dest_channel == 0 {
        return frames;
    }
    frames
        .into_iter()
        .filter(|frame| frame.local_channel == dest_channel)
        .collect()
}

fn map_transition_step(
    replica_has_snapshot: bool,
    last_observer: Option<(u32, u32, u32)>,
    observer: (u32, u32, u32),
    fade_idle: bool,
    allows_swap: bool,
    self_enter_ready: bool,
) -> MapTransitionStep {
    if !replica_has_snapshot {
        return MapTransitionStep::None;
    }
    if last_observer == Some(observer) {
        return MapTransitionStep::None;
    }
    if last_observer.is_none() {
        if self_enter_ready {
            return MapTransitionStep::FirstBaseline;
        }
        return MapTransitionStep::None;
    }
    let last = last_observer.expect("checked");
    if last.0 == observer.0 {
        if fade_idle {
            return MapTransitionStep::StartMembershipFadeOut;
        }
        if allows_swap && self_enter_ready {
            return MapTransitionStep::RetargetAddress;
        }
        return MapTransitionStep::WaitFade;
    }
    if fade_idle {
        return MapTransitionStep::StartFadeOut;
    }
    if allows_swap && self_enter_ready {
        return MapTransitionStep::SwapBaseline;
    }
    MapTransitionStep::WaitFade
}

#[must_use]
fn transition_gameplay_input_locked(
    fade_locked: bool,
    last_observer: Option<(u32, u32, u32)>,
    replica_observer: (u32, u32, u32),
    replica_has_sequence: bool,
) -> bool {
    if fade_locked {
        return true;
    }
    replica_has_sequence && last_observer.is_some_and(|last| last != replica_observer)
}

#[cfg(feature = "dev-diagnostics")]
#[must_use]
fn input_gate_debug_label(
    locked: bool,
    fade_idle: bool,
    fade_kind_map: bool,
    last_observer: Option<(u32, u32, u32)>,
    replica_observer: (u32, u32, u32),
) -> &'static str {
    if !locked {
        return "INPUT: ACTIVE";
    }
    if !fade_idle {
        return if fade_kind_map {
            "INPUT: LOCKED · MAP TRANSITION"
        } else {
            "INPUT: LOCKED · CHANNEL TRANSITION"
        };
    }
    if last_observer.is_some_and(|last| last.0 != replica_observer.0) {
        "INPUT: LOCKED · MAP TRANSITION"
    } else {
        "INPUT: LOCKED · CHANNEL TRANSITION"
    }
}

/// Seed the client World player from the observer Known self Enter. Never uses
/// the first platform's center as a stand-in destination pose.
fn spawn_local_player_from_replica(
    world: &mut World,
    address: WorldAddress,
    replica: &ReplicatedWorld,
) -> Option<[f32; 2]> {
    let auth = replica.local_entity()?;
    let x = auth.position[0];
    let floor = world.iter_platforms().find(|v| {
        world
            .address_of(v.id)
            .is_some_and(|a| a.compatible_with(address))
            && v.platform.surface_y_at(v.transform, x).is_some()
    })?;
    let surface_y = floor.platform.surface_y_at(floor.transform, x)?;
    let (transform, state) = PlayerState::standing_on_at(floor.id, surface_y, x);
    let _ = world.spawn_player_at(address, transform, state);
    world.restore_player_sim_state(
        auth.position,
        auth.velocity,
        replica.local_grounded(),
        replica.local_grounded_on().get(),
        replica.local_ignored_platform().get(),
    );
    world.player_body().map(|b| b.position)
}

fn replica_kind_labels(replica: &ReplicatedWorld, kind: ReplicatedKind) -> Vec<String> {
    replica
        .iter()
        .filter(|entity| entity.kind == kind)
        .map(|entity| {
            format!(
                "{} ({:.1}, {:.1})",
                entity.entity_id, entity.position[0], entity.position[1]
            )
        })
        .collect()
}

#[derive(Clone, Copy, Debug, Default)]
struct ReplicaInteractRouting {
    nearest_interaction: Option<(purgatory_protocol::WireEntityId, f32)>,
    nearest_item: Option<(purgatory_protocol::WireEntityId, f32)>,
    nearest_portal: Option<(purgatory_protocol::WireEntityId, f32)>,
    #[cfg_attr(not(feature = "dev-diagnostics"), allow(dead_code))]
    nearest_portal_pos: Option<[f32; 2]>,
    portal_eligible: bool,
    activate_portal: Option<purgatory_protocol::WireEntityId>,
}

fn replica_interact_routing(replica: &ReplicatedWorld) -> ReplicaInteractRouting {
    let nearest_portal = advisory_nearest_portal(replica);
    let activate_portal = advisory_centered_portal(replica);
    ReplicaInteractRouting {
        nearest_interaction: advisory_nearest_interaction_target(replica),
        nearest_item: advisory_nearest_item(replica),
        nearest_portal: nearest_portal.map(|(id, dist, _)| (id, dist)),
        nearest_portal_pos: nearest_portal.map(|(_, _, pos)| pos),
        portal_eligible: activate_portal.is_some(),
        activate_portal,
    }
}

fn log_interact_routing(prefix: &str, routing: &ReplicaInteractRouting) {
    if let Some((id, distance)) = routing.nearest_item {
        println!("{prefix} nearest item={id} distance={distance:.3}");
    }
    match routing.nearest_interaction {
        Some((id, distance)) => {
            println!("{prefix} nearest interaction target={id} distance={distance:.3}");
        }
        None => println!("{prefix} nearest interaction target=none distance=n/a"),
    }
    match routing.nearest_portal {
        Some((id, distance)) => {
            println!(
                "{prefix} nearest portal={id} distance={distance:.3} eligible={}",
                routing.portal_eligible
            );
        }
        None => println!(
            "{prefix} nearest portal=none distance=n/a eligible={}",
            routing.portal_eligible
        ),
    }
}

/// E send path: nearest generic interactable or Social NPC inside [`INTERACT_RANGE`].
/// Portals are never candidates.
fn interact_open_send_target(
    routing: &ReplicaInteractRouting,
) -> Option<purgatory_protocol::WireEntityId> {
    routing
        .nearest_interaction
        .and_then(|(id, dist)| (dist <= INTERACT_RANGE).then_some(id))
}

/// Up Arrow send path: replica player center inside the portal activation zone.
fn portal_activate_send_target(
    routing: &ReplicaInteractRouting,
) -> Option<purgatory_protocol::WireEntityId> {
    routing.activate_portal
}

fn nearest_of_kind(
    replica: &ReplicatedWorld,
    kind: ReplicatedKind,
) -> Option<(purgatory_protocol::WireEntityId, f32, [f32; 2])> {
    nearest_matching(replica, |entity| entity.kind == kind)
}

fn nearest_matching(
    replica: &ReplicatedWorld,
    predicate: impl Fn(&ReplicatedEntity) -> bool,
) -> Option<(purgatory_protocol::WireEntityId, f32, [f32; 2])> {
    let local = replica.local_entity()?;
    replica
        .iter()
        .filter(|entity| predicate(entity) && entity.entity_id != local.entity_id)
        .min_by(|a, b| {
            let da = dist2(local.position, a.position);
            let db = dist2(local.position, b.position);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|entity| {
            (
                entity.entity_id,
                dist2(local.position, entity.position).sqrt(),
                entity.position,
            )
        })
}

/// Advisory nearest interaction target. Portals and combat NPCs are excluded.
fn advisory_nearest_interaction_target(
    replica: &ReplicatedWorld,
) -> Option<(purgatory_protocol::WireEntityId, f32)> {
    nearest_matching(replica, |entity| {
        entity.kind == ReplicatedKind::Interactable || is_humanoid_social_npc(entity)
    })
    .map(|(id, dist, _)| (id, dist))
}

fn advisory_nearest_item(
    replica: &ReplicatedWorld,
) -> Option<(purgatory_protocol::WireEntityId, f32)> {
    nearest_of_kind(replica, ReplicatedKind::Item).map(|(id, dist, _)| (id, dist))
}

fn advisory_nearest_portal(
    replica: &ReplicatedWorld,
) -> Option<(purgatory_protocol::WireEntityId, f32, [f32; 2])> {
    nearest_of_kind(replica, ReplicatedKind::Portal)
}

/// Advisory only: server still validates the activation zone.
fn advisory_centered_portal(replica: &ReplicatedWorld) -> Option<purgatory_protocol::WireEntityId> {
    let local = replica.local_entity()?;
    replica
        .iter()
        .filter(|entity| {
            entity.kind == ReplicatedKind::Portal
                && entity.entity_id != local.entity_id
                && in_portal_activation_zone(local.position, entity.position)
        })
        .min_by(|a, b| {
            let da = dist2(local.position, a.position);
            let db = dist2(local.position, b.position);
            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|entity| entity.entity_id)
}

fn dist2(a: [f32; 2], b: [f32; 2]) -> f32 {
    let dx = a[0] - b[0];
    let dy = a[1] - b[1];
    dx * dx + dy * dy
}

fn interact_result_label(event: ServerInteract) -> String {
    match event {
        ServerInteract::Opened { session_id, .. } => format!("Opened #{session_id}"),
        ServerInteract::Updated { session_id, .. } => format!("Updated #{session_id}"),
        ServerInteract::Rejected { reason, .. } => format!("Rejected / {reason}"),
        ServerInteract::Closed { session_id, reason } => {
            format!("Closed #{session_id} / {reason}")
        }
    }
}

/// Authoritative remote positions as small markers (presentation gizmos only).
#[cfg(feature = "dev-diagnostics")]
fn interpolation_gizmos(
    replica: &ReplicatedWorld,
    remote_poses: &[PresentationPose],
) -> Vec<DrawQuad> {
    let local = replica.local_player();
    let mut quads = Vec::new();
    for entity in replica.iter() {
        if Some(entity.entity_id) == local {
            continue;
        }
        let aabb = Aabb::new(entity.position, [0.15, 0.15]);
        quads.push(aabb_quad(aabb, INTERP_AUTH_GIZMO_COLOR));
    }
    for pose in remote_poses {
        let aabb = Aabb::new(pose.position, [0.12, 0.12]);
        quads.push(aabb_quad(aabb, REMOTE_PLAYER_COLOR));
    }
    quads
}

/// Authoritative vs predicted local markers (presentation gizmos only; default OFF).
#[cfg(feature = "dev-diagnostics")]
fn prediction_gizmos(
    replica: &ReplicatedWorld,
    local_pose: Option<[f32; 2]>,
    prediction_active: bool,
) -> Vec<DrawQuad> {
    let mut quads = Vec::new();
    if let Some(auth) = replica.local_entity() {
        let aabb = Aabb::new(auth.position, [0.18, 0.18]);
        quads.push(aabb_quad(aabb, PREDICT_AUTH_GIZMO_COLOR));
    }
    if prediction_active && let Some(pose) = local_pose {
        let aabb = Aabb::new(pose, [0.14, 0.14]);
        quads.push(aabb_quad(aabb, PREDICT_POSE_GIZMO_COLOR));
    }
    quads
}

fn aabb_quad(aabb: Aabb, color: [f32; 4]) -> DrawQuad {
    DrawQuad::rect(aabb.center, aabb.size(), color)
}

fn push_collision_aabb_outline(aabb: Aabb, quads: &mut Vec<DrawQuad>) {
    let [width, height] = aabb.size();
    let [center_x, center_y] = aabb.center;
    let half_width = width * 0.5;
    let half_height = height * 0.5;
    quads.push(DrawQuad::rect(
        [center_x, center_y + half_height],
        [width, COLLISION_AABB_THICKNESS],
        COLLISION_AABB_COLOR,
    ));
    quads.push(DrawQuad::rect(
        [center_x, center_y - half_height],
        [width, COLLISION_AABB_THICKNESS],
        COLLISION_AABB_COLOR,
    ));
    quads.push(DrawQuad::rect(
        [center_x - half_width, center_y],
        [COLLISION_AABB_THICKNESS, height],
        COLLISION_AABB_COLOR,
    ));
    quads.push(DrawQuad::rect(
        [center_x + half_width, center_y],
        [COLLISION_AABB_THICKNESS, height],
        COLLISION_AABB_COLOR,
    ));
}

impl ApplicationHandler for ClientApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }

        let window = match event_loop.create_window(window_attributes()) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                self.fatal = Some(format!("create window: {err}"));
                event_loop.exit();
                return;
            }
        };

        match Renderer::new(window.clone(), self.asset_runtime.resources()) {
            Ok(mut renderer) => {
                renderer.set_render_scale(self.display.settings().render_scale);
                let camera: Camera = renderer.camera();
                let origin_ndc = camera.world_to_ndc([0.0, 0.0]);
                println!(
                    "PURGATORY client window ready adapter='{}' backend={:?} {}x{} format={:?} world_viewport={:.2}x{:.2} logical_height={:.1} origin_ndc=({:.2},{:.2})",
                    renderer.adapter_name(),
                    renderer.backend(),
                    renderer.surface_size().0,
                    renderer.surface_size().1,
                    renderer.surface_format(),
                    camera.viewport_width,
                    camera.viewport_height,
                    FOOTNOTE_LOGICAL_HEIGHT,
                    origin_ndc[0],
                    origin_ndc[1],
                );
                #[cfg(feature = "dev-diagnostics")]
                {
                    println!(
                        "PURGATORY production frontend: local navigation; DEV connection is available in the debug overlay."
                    );
                    println!(
                        "PURGATORY controls (in Game): A/Left=MoveLeft D/Right=MoveRight S/Down=Down Space=Jump | Down+Jump=drop through OneWay | camera follows player"
                    );
                    println!(
                        "PURGATORY debug overlay: Backquote/~ toggles tabs, gizmos, camera follow, slow-mo"
                    );
                    let overlay = DebugOverlay::new(
                        &window,
                        OverlayInit {
                            device: renderer.device(),
                            surface_format: renderer.surface_format(),
                            max_texture_side: renderer.max_texture_dimension_2d() as usize,
                        },
                        &self.registry,
                    );
                    self.debug = Some(overlay);
                }
                #[cfg(not(feature = "dev-diagnostics"))]
                {
                    println!(
                        "PURGATORY production frontend: local navigation only; no auto-connect."
                    );
                    println!(
                        "PURGATORY controls (in Game): A/Left=MoveLeft D/Right=MoveRight S/Down=Down Space=Jump | Down+Jump=drop through OneWay | camera follows player"
                    );
                }
                let surface = renderer.surface_size();
                self.renderer = Some(renderer);
                self.window = Some(window);
                self.display.note_surface_configured(surface);
                self.last_instant = Instant::now();
                println!("PURGATORY client frontend ready");
            }
            Err(err) => {
                self.fatal = Some(err);
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let Some(window) = self.window.clone() else {
            return;
        };
        if window.id() != window_id {
            return;
        }

        if let WindowEvent::KeyboardInput { event: key, .. } = &event
            && {
                #[cfg(feature = "dev-diagnostics")]
                {
                    is_debug_toggle(key)
                }
                #[cfg(not(feature = "dev-diagnostics"))]
                {
                    let _ = key;
                    false
                }
            }
        {
            #[cfg(feature = "dev-diagnostics")]
            {
                self.toggle_debug_overlay();
                window.request_redraw();
            }
            return;
        }

        #[cfg(feature = "dev-diagnostics")]
        {
            let overlay_open = self.debug_overlay_visible();
            let on_connection = self.lifecycle.screen() == ClientScreen::Connection;
            let gameplay_hud_visible = self
                .replica
                .local_entity()
                .and_then(|entity| entity.health)
                .is_some();
            let feed_overlay = overlay_open
                || on_connection
                || gameplay_hud_visible
                || matches!(
                    event,
                    WindowEvent::Resized(_) | WindowEvent::ScaleFactorChanged { .. }
                );
            if feed_overlay && let Some(overlay) = &mut self.debug {
                overlay.on_window_event(&window, &event);
            }
        }

        match event {
            WindowEvent::CloseRequested => {
                self.exit_application(event_loop);
            }
            WindowEvent::Resized(size) => {
                self.apply_framebuffer_size(size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                let size = window.inner_size();
                self.apply_framebuffer_size(size.width, size.height);
                window.request_redraw();
            }
            WindowEvent::KeyboardInput { event, .. } => {
                #[cfg(feature = "dev-diagnostics")]
                if self.lifecycle.screen() == ClientScreen::Connection
                    && event.state == ElementState::Pressed
                    && !event.repeat
                {
                    use crate::frontend_runtime::FrontendStage;
                    let stage = match event.physical_key {
                        PhysicalKey::Code(KeyCode::F5) => Some(FrontendStage::Intro),
                        PhysicalKey::Code(KeyCode::F6) => Some(FrontendStage::Login),
                        PhysicalKey::Code(KeyCode::F7) => Some(FrontendStage::ChannelSelect),
                        PhysicalKey::Code(KeyCode::F8) => Some(FrontendStage::CharacterSelect),
                        _ => None,
                    };
                    if let Some(stage) = stage {
                        self.frontend_ui.reset_input();
                        self.frontend_runtime
                            .request(stage, &mut self.frontend_scene);
                        window.request_redraw();
                        return;
                    }
                }
                if self.lifecycle.screen() == ClientScreen::Connection {
                    #[cfg(feature = "dev-diagnostics")]
                    let blocked = self.debug_overlay_visible();
                    #[cfg(not(feature = "dev-diagnostics"))]
                    let blocked = false;
                    if blocked {
                        self.frontend_ui.reset_input();
                    } else if event.state == ElementState::Pressed {
                        let action = self.frontend_ui.key_with_physical(
                            &mut self.frontend_runtime,
                            &mut self.dev_login,
                            &event.logical_key,
                            event.physical_key,
                            event.text.as_deref(),
                            event.repeat,
                            UiTextNav {
                                shift: self.text_modifiers.shift_key(),
                                word: self.text_modifiers.control_key(),
                            },
                            Some(&mut self.clipboard),
                        );
                        if let Some(action) = action {
                            self.frontend_action(action);
                        }
                    }
                    window.request_redraw();
                    return;
                }
                #[cfg(feature = "dev-diagnostics")]
                if !self.message_dialog.is_active() && self.ui_debug.wants_text_keyboard() {
                    if event.state == ElementState::Pressed
                        && !event.repeat
                        && event.physical_key == PhysicalKey::Code(KeyCode::Escape)
                    {
                        self.ui_debug.blur_text_input();
                        window.request_redraw();
                        return;
                    }
                    if event.state == ElementState::Pressed {
                        let scale = self
                            .production_ui_metrics()
                            .map(|(_, pixels_per_unit)| pixels_per_unit)
                            .unwrap_or(1.0);
                        self.ui_debug.apply_text_key(
                            &event.logical_key,
                            event.text.as_deref(),
                            event.repeat,
                            UiTextNav {
                                shift: self.text_modifiers.shift_key(),
                                word: self.text_modifiers.control_key(),
                            },
                            scale,
                            Some(&mut self.clipboard),
                        );
                    }
                    window.request_redraw();
                    return;
                }
                if event.state == ElementState::Pressed
                    && !event.repeat
                    && event.physical_key == PhysicalKey::Code(KeyCode::Escape)
                {
                    match escape_close_target(
                        self.message_dialog.is_active(),
                        self.message_dialog.is_dismissible(),
                        &self.normal_window_order,
                        |kind| self.normal_window_visible(kind),
                    ) {
                        EscapeCloseTarget::Modal => self.cancel_active_modal(),
                        EscapeCloseTarget::CloseAllWindows => self.close_all_normal_windows(),
                        EscapeCloseTarget::OpenSettings => {
                            self.settings_window.open();
                            self.focus_normal_window(NormalWindowKind::Settings);
                        }
                        EscapeCloseTarget::None => {}
                    }
                    window.request_redraw();
                    return;
                }
                if self.message_dialog.is_active() {
                    self.message_dialog
                        .apply_key(event.physical_key, event.state, event.repeat);
                    window.request_redraw();
                    return;
                }
                #[cfg(feature = "dev-diagnostics")]
                let text_like = self
                    .debug
                    .as_ref()
                    .is_some_and(DebugOverlay::wants_keyboard_for_text);
                #[cfg(feature = "dev-diagnostics")]
                let overlay_open = self.debug_overlay_visible();
                #[cfg(feature = "dev-diagnostics")]
                let pressed = event.state == ElementState::Pressed;
                #[cfg(feature = "dev-diagnostics")]
                let receives = gameplay_receives_keyboard(overlay_open, text_like, pressed);
                #[cfg(not(feature = "dev-diagnostics"))]
                let receives = true;
                if self.lifecycle.gameplay_actions_allowed() && receives {
                    #[cfg(feature = "dev-diagnostics")]
                    if event.state == ElementState::Pressed
                        && !event.repeat
                        && event.physical_key == PhysicalKey::Code(KeyCode::KeyU)
                        && u_key_toggles_ui_debug(self.ui_debug.wants_text_keyboard())
                    {
                        self.ui_debug.toggle();
                        self.ui_debug_pointer = false;
                        window.request_redraw();
                        return;
                    }
                    // `C` is Attributes (13A contract). Channel change is Settings-only.
                    let inventory_key = self.inventory_window.apply_key(
                        event.physical_key,
                        event.state,
                        event.repeat,
                    );
                    let equipment_key = self.equipment_window.apply_key(
                        event.physical_key,
                        event.state,
                        event.repeat,
                    );
                    let attributes_key = self.attributes_window.apply_key(
                        event.physical_key,
                        event.state,
                        event.repeat,
                    );
                    let skills_key =
                        self.skills_window
                            .apply_key(event.physical_key, event.state, event.repeat);
                    if inventory_key {
                        if self.inventory_window.is_visible() {
                            self.focus_normal_window(NormalWindowKind::Inventory);
                        }
                        window.request_redraw();
                        return;
                    }
                    if equipment_key {
                        if self.equipment_window.is_visible() {
                            self.focus_normal_window(NormalWindowKind::Equipment);
                        }
                        window.request_redraw();
                        return;
                    }
                    if attributes_key {
                        if self.attributes_window.is_visible() {
                            self.focus_normal_window(NormalWindowKind::Attributes);
                        }
                        window.request_redraw();
                        return;
                    }
                    if skills_key {
                        if self.skills_window.is_visible() {
                            self.focus_normal_window(NormalWindowKind::Skills);
                        }
                        window.request_redraw();
                        return;
                    }
                    let dialogue_navigation = event.state == ElementState::Pressed
                        && !event.repeat
                        && self.dialogue_runtime.choices(&self.registry).is_some()
                        && match event.physical_key {
                            PhysicalKey::Code(KeyCode::ArrowUp) => {
                                self.dialogue_runtime.select_next(&self.registry, -1)
                            }
                            PhysicalKey::Code(KeyCode::ArrowDown) => {
                                self.dialogue_runtime.select_next(&self.registry, 1)
                            }
                            _ => false,
                        };
                    // Latch ActionState only. Intent is emitted on the sim tick
                    // that consumes the same PlayerInput as prediction.
                    if !dialogue_navigation {
                        self.actions.apply_key_event(&event);
                    } else {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.frontend_ui.reset_input();
                    // Missed key-ups while unfocused leave ActionState latched.
                    // Clear held input and push Neutral immediately.
                    self.actions.release_on_focus_loss();
                    self.on_focus_loss_input();
                    self.gameplay_hud.cancel_pointer_interaction();
                    self.inventory_window.cancel_pointer_interaction();
                    self.equipment_window.cancel_pointer_interaction();
                    self.settings_window.cancel_pointer_interaction();
                    self.attributes_window.cancel_pointer_interaction();
                    self.skills_window.cancel_pointer_interaction();
                    self.channel_window.cancel_pointer_interaction();
                    self.settings_launcher.cancel_pointer_interaction();
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.ui_debug.cancel_pointer_interaction();
                        self.ui_debug_pointer = false;
                    }
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if self.lifecycle.screen() == ClientScreen::Connection {
                    self.cursor_position = Some([position.x as f32, position.y as f32]);
                    window.request_redraw();
                    return;
                }
                if self.message_dialog.is_active() {
                    let cursor = [position.x as f32, position.y as f32];
                    self.cursor_position = Some(cursor);
                    self.message_dialog.pointer_moved(cursor);
                    window.request_redraw();
                    return;
                }
                #[cfg(feature = "dev-diagnostics")]
                let gameplay_mouse = gameplay_receives_pointer(
                    self.debug_overlay_visible(),
                    self.debug.as_ref().is_some_and(DebugOverlay::wants_pointer),
                );
                #[cfg(not(feature = "dev-diagnostics"))]
                let gameplay_mouse = true;
                if self.lifecycle.gameplay_actions_allowed() && gameplay_mouse {
                    let cursor = [position.x as f32, position.y as f32];
                    self.cursor_position = Some(cursor);
                    #[cfg(feature = "dev-diagnostics")]
                    let debug_moved = self.move_ui_debug_pointer(cursor);
                    #[cfg(not(feature = "dev-diagnostics"))]
                    let debug_moved = false;
                    if let Some((viewport, pixels_per_unit)) = self.production_ui_metrics()
                        && (debug_moved
                            || self.inventory_window.pointer_moved(
                                cursor,
                                viewport,
                                pixels_per_unit,
                            )
                            || self.equipment_window.pointer_moved(
                                cursor,
                                viewport,
                                pixels_per_unit,
                            )
                            || self.settings_window.pointer_moved(
                                cursor,
                                viewport,
                                pixels_per_unit,
                            )
                            || self.attributes_window.pointer_moved(
                                cursor,
                                viewport,
                                pixels_per_unit,
                            )
                            || self
                                .skills_window
                                .pointer_moved(cursor, viewport, pixels_per_unit)
                            || self
                                .channel_window
                                .pointer_moved(cursor, viewport, pixels_per_unit))
                    {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor_position = None;
                window.request_redraw();
            }
            WindowEvent::MouseInput { state, button, .. } => {
                if self.lifecycle.screen() == ClientScreen::Connection {
                    #[cfg(feature = "dev-diagnostics")]
                    let blocked = self.debug_overlay_visible();
                    #[cfg(not(feature = "dev-diagnostics"))]
                    let blocked = false;
                    if blocked {
                        self.frontend_ui.reset_input();
                    } else if button == MouseButton::Left
                        && let Some((viewport, _)) = self.production_ui_metrics()
                    {
                        let action = self.frontend_ui.pointer(
                            &self.frontend_runtime,
                            &self.dev_login,
                            viewport,
                            self.cursor_position,
                            state == ElementState::Pressed,
                        );
                        if let Some(action) = action {
                            self.frontend_action(action);
                        }
                    }
                    window.request_redraw();
                    return;
                }
                #[cfg(feature = "dev-diagnostics")]
                let gameplay_mouse = gameplay_receives_pointer(
                    self.debug_overlay_visible(),
                    self.debug.as_ref().is_some_and(DebugOverlay::wants_pointer),
                );
                #[cfg(not(feature = "dev-diagnostics"))]
                let gameplay_mouse = true;
                if message_dialog_owns_pointer(self.message_dialog.is_active()) {
                    if button == MouseButton::Left {
                        #[cfg(feature = "dev-diagnostics")]
                        {
                            self.ui_debug.cancel_pointer_interaction();
                            self.ui_debug_pointer = false;
                        }
                        self.message_dialog
                            .apply_pointer_button(state, self.cursor_position);
                    }
                    window.request_redraw();
                    return;
                }
                #[cfg(feature = "dev-diagnostics")]
                if self.lifecycle.gameplay_actions_allowed()
                    && gameplay_mouse
                    && button == MouseButton::Left
                    && self.route_ui_debug_pointer(state)
                {
                    self.open_ui_debug_message_dialog();
                    window.request_redraw();
                    return;
                }
                if (!self.lifecycle.gameplay_actions_allowed() || !gameplay_mouse)
                    && button == MouseButton::Left
                {
                    self.gameplay_hud.cancel_pointer_interaction();
                    self.inventory_window.cancel_pointer_interaction();
                    self.equipment_window.cancel_pointer_interaction();
                    self.settings_window.cancel_pointer_interaction();
                    self.attributes_window.cancel_pointer_interaction();
                    self.skills_window.cancel_pointer_interaction();
                    self.channel_window.cancel_pointer_interaction();
                    self.settings_launcher.cancel_pointer_interaction();
                    #[cfg(feature = "dev-diagnostics")]
                    {
                        self.ui_debug.cancel_pointer_interaction();
                        self.ui_debug_pointer = false;
                    }
                }
                if self.lifecycle.gameplay_actions_allowed()
                    && gameplay_mouse
                    && button == MouseButton::Left
                    && let Some((viewport, pixels_per_unit)) = self.production_ui_metrics()
                {
                    let selected = if state == ElementState::Pressed {
                        self.cursor_position.and_then(|cursor| {
                            let order = self.normal_window_order.clone();
                            topmost_normal_window(&order, |kind| {
                                self.normal_window_visible(kind)
                                    && self.normal_window_contains(
                                        kind,
                                        cursor,
                                        viewport,
                                        pixels_per_unit,
                                    )
                            })
                        })
                    } else {
                        self.pointer_window
                    };
                    if self.lifecycle.screen() == ClientScreen::Game
                        && selected.is_none()
                        && let Ok(frame) = self.gameplay_hud.frame(
                            &self.gameplay_hud_assets,
                            self.gameplay_hud_live_data(),
                            {
                                #[cfg(feature = "dev-diagnostics")]
                                {
                                    self.gameplay_hud_preview_data()
                                }
                                #[cfg(not(feature = "dev-diagnostics"))]
                                {
                                    None
                                }
                            },
                            viewport,
                            pixels_per_unit,
                            self.cursor_position,
                        )
                        && let Some(action) = self.gameplay_hud.apply_pointer_button(
                            &frame,
                            state,
                            self.cursor_position,
                        )
                    {
                        self.apply_gameplay_hud_action(action);
                        window.request_redraw();
                        return;
                    }
                    if (state == ElementState::Released || selected.is_none())
                        && self.settings_launcher.apply_pointer_button(
                            state,
                            self.cursor_position,
                            viewport,
                            pixels_per_unit,
                        )
                    {
                        if self.settings_launcher.take_open_requested() {
                            self.settings_window.open();
                            self.focus_normal_window(NormalWindowKind::Settings);
                        }
                        window.request_redraw();
                        return;
                    }
                    if state == ElementState::Pressed {
                        self.pointer_window = selected;
                        if let Some(kind) = selected {
                            self.focus_normal_window(kind);
                        }
                    }
                    let handled = selected.is_some_and(|kind| {
                        self.apply_normal_pointer_button(
                            kind,
                            state,
                            self.cursor_position,
                            viewport,
                            pixels_per_unit,
                        )
                    });
                    if state == ElementState::Released {
                        self.pointer_window = None;
                        if let Some(item) = self.inventory_window.take_completed_drag() {
                            self.last_item_click = None;
                            self.resolve_equipment_drag(
                                DragSource::Inventory(item),
                                self.cursor_position,
                            );
                        }
                        if let Some(slot) = self.equipment_window.take_completed_drag() {
                            self.last_item_click = None;
                            self.resolve_equipment_drag(
                                DragSource::Equipped(slot),
                                self.cursor_position,
                            );
                        }
                        if let Some(item) = self.inventory_window.take_completed_click() {
                            self.handle_item_click(ItemClickTarget::Inventory(item));
                        }
                        if let Some(slot) = self.equipment_window.take_completed_click() {
                            self.handle_item_click(ItemClickTarget::Equipped(slot));
                        }
                        if let Some(action) = self.settings_window.take_completed_action()
                            && self.apply_settings_action(action)
                        {
                            self.exit_application(event_loop);
                            return;
                        }
                    }
                    if handled {
                        window.request_redraw();
                        return;
                    }
                }
                if state != ElementState::Pressed {
                    return;
                }
                let Some(cursor) = self.cursor_position else {
                    return;
                };
                if let Some(index) = self
                    .choice_bubble_hits
                    .iter()
                    .position(|bounds| bounds.contains(cursor))
                {
                    self.choice_click_edge = Some(index);
                    window.request_redraw();
                } else if self
                    .speech_bubble_hit
                    .is_some_and(|bounds| bounds.contains(cursor))
                {
                    self.bubble_click_edge = true;
                    window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.text_modifiers = modifiers.state();
            }
            WindowEvent::MouseWheel { delta, .. } => {
                if self.message_dialog.is_active() {
                    if self.message_dialog.apply_wheel(delta, self.cursor_position) {
                        window.request_redraw();
                    }
                    return;
                }
                if self.channel_window.is_visible() {
                    let rows = match delta {
                        winit::event::MouseScrollDelta::LineDelta(_, y) => {
                            if y > 0.0 {
                                -1
                            } else if y < 0.0 {
                                1
                            } else {
                                0
                            }
                        }
                        winit::event::MouseScrollDelta::PixelDelta(pos) => {
                            if pos.y > 0.0 {
                                -1
                            } else if pos.y < 0.0 {
                                1
                            } else {
                                0
                            }
                        }
                    };
                    if rows != 0 {
                        self.channel_window.scroll(rows);
                        window.request_redraw();
                    }
                }
                #[cfg(not(feature = "dev-diagnostics"))]
                {
                    let _ = delta;
                }
                #[cfg(feature = "dev-diagnostics")]
                if !self.message_dialog.is_active() && self.lifecycle.gameplay_actions_allowed() {
                    let gameplay_mouse = gameplay_receives_pointer(
                        self.debug_overlay_visible(),
                        self.debug.as_ref().is_some_and(DebugOverlay::wants_pointer),
                    );
                    if gameplay_mouse
                        && let Some((viewport, pixels_per_unit)) = self.production_ui_metrics()
                        && self.ui_debug.apply_wheel(
                            delta,
                            self.cursor_position,
                            viewport,
                            pixels_per_unit,
                        )
                    {
                        window.request_redraw();
                    }
                }
            }
            WindowEvent::RedrawRequested => {
                self.handle_frame(event_loop);
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if self.fatal.is_some() {
            event_loop.exit();
            return;
        }
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

/// Local Basic Strike cadence: max(action span, cooldown), at least 1 tick.
#[must_use]
fn basic_attack_cadence_ticks(
    windup_ticks: u64,
    active_ticks: u64,
    recovery_ticks: u64,
    cooldown_ticks: u64,
) -> u64 {
    let action_span = windup_ticks
        .saturating_add(active_ticks)
        .saturating_add(recovery_ticks);
    cooldown_ticks.max(action_span).max(1)
}

/// Cadence for the attack the server will actually resolve.
/// Weapon timing wins when the equipped weapon maps to a loaded ability.
#[must_use]
fn basic_attack_cadence_ticks_for_loadout(
    generic: purgatory_simulation::AbilityTiming,
    weapon_attack: Option<purgatory_simulation::AbilityTiming>,
) -> u64 {
    let timing = weapon_attack.unwrap_or(generic);
    basic_attack_cadence_ticks(
        timing.windup_ticks,
        timing.active_ticks,
        timing.recovery_ticks,
        timing.cooldown_ticks,
    )
}

/// Local ability counter after a sequencing reject.
///
/// `ability_seq` is the last committed seq. The next emit is `ability_seq + 1`.
/// Only a reject of that latest seq may move the cursor.
///
/// `InvalidRequest` is a gap: the server did not consume `rejected_seq`, and
/// that seq is strictly above the authoritative cursor. The next emit must be
/// `rejected_seq - 1`. Setting the counter to `rejected_seq - 1` would peek
/// the same seq again and never resynchronize.
///
/// `StaleRequest` is below the cursor. The next emit (`rejected_seq + 1`)
/// walks upward. Rewinding would retry the same stale seq.
///
/// Busy, cooldown, death, and other consumed rejects leave the counter alone
/// so the following command stays consecutive (#149).
#[must_use]
fn ability_seq_after_sequencing_reject(
    ability_seq: u32,
    rejected_seq: u32,
    reason: purgatory_protocol::AbilityCommandReject,
) -> u32 {
    if rejected_seq != ability_seq {
        return ability_seq;
    }
    match reason {
        purgatory_protocol::AbilityCommandReject::InvalidRequest if rejected_seq >= 2 => {
            rejected_seq - 2
        }
        _ => ability_seq,
    }
}

/// Simulate held Basic Attack eligibility over many ticks without network.
/// Returns how many activations fire and whether the seq stays consecutive.
#[cfg(test)]
#[must_use]
fn held_basic_attack_activation_plan(total_ticks: u64, cadence_ticks: u64) -> (u32, bool) {
    let cadence = cadence_ticks.max(1);
    let mut ready_at = 0_u64;
    let mut activations = 0_u32;
    let mut last_seq = 0_u32;
    let mut consecutive = true;
    for tick in 0..total_ticks {
        if tick < ready_at {
            continue;
        }
        let seq = last_seq.saturating_add(1);
        if last_seq != 0 && seq != last_seq.saturating_add(1) {
            consecutive = false;
        }
        last_seq = seq;
        activations = activations.saturating_add(1);
        ready_at = tick.saturating_add(cadence);
    }
    (activations, consecutive)
}

/// Focus loss must use HeldCancel when a Neutral command would be dropped
/// or the prediction send window is already full. Otherwise keep the paired
/// Neutral clock step.
#[must_use]
fn focus_loss_uses_held_cancel(pending_window_full: bool, can_enqueue_input: bool) -> bool {
    pending_window_full || !can_enqueue_input
}

/// Game simulation advances only on the Game screen. Connection frontend
/// never feeds elapsed time into [`SimulationClock`].
#[must_use]
fn simulation_should_advance(screen: ClientScreen) -> bool {
    matches!(screen, ClientScreen::Game)
}

fn rebase_wall_clock(last_instant: &mut Instant, now: Instant) {
    *last_instant = now;
}

/// Draw order for window-level UI. MessageDialog stays above every movable
/// window, including dev UI DEBUG. The enter fade remains the final overlay.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum UiStackLayer {
    GameUi,
    NormalWindows,
    UiDebug,
    MessageDialog,
    ScreenFade,
}

/// An active MessageDialog owns the pointer, including when the cursor is also
/// inside UI DEBUG. The dialog is drawn above that window, so the click must
/// not be delivered to the window underneath.
fn message_dialog_owns_pointer(dialog_active: bool) -> bool {
    dialog_active
}

fn ui_stack_order() -> &'static [UiStackLayer] {
    &[
        UiStackLayer::GameUi,
        UiStackLayer::NormalWindows,
        UiStackLayer::UiDebug,
        UiStackLayer::MessageDialog,
        UiStackLayer::ScreenFade,
    ]
}

#[cfg(test)]
mod tests {
    use crate::platform::{DEV_WINDOW_HEIGHT, DEV_WINDOW_WIDTH};
    use crate::player_ui::{DragDestination, DragResolution, DragSource, SkillSourceKind};
    use crate::renderer::{Camera, DEFAULT_LOGICAL_HEIGHT, is_usable_surface};
    use purgatory_common::{ContentId, ItemInstanceId};
    use purgatory_simulation::{
        FootnoteConfig, PlayerInput, SimulationClock, TICK_DURATION, World,
    };
    use std::time::{Duration, Instant};

    #[test]
    fn message_dialog_draws_above_ui_debug_and_below_the_screen_fade() {
        let order = super::ui_stack_order();
        let index = |layer: super::UiStackLayer| {
            order.iter().position(|item| *item == layer).expect("layer")
        };
        assert!(index(super::UiStackLayer::GameUi) < index(super::UiStackLayer::NormalWindows));
        assert!(index(super::UiStackLayer::NormalWindows) < index(super::UiStackLayer::UiDebug));
        assert!(index(super::UiStackLayer::UiDebug) < index(super::UiStackLayer::MessageDialog));
        assert!(index(super::UiStackLayer::MessageDialog) < index(super::UiStackLayer::ScreenFade));
    }

    #[test]
    fn active_message_dialog_takes_the_pointer_before_ui_debug() {
        assert!(super::message_dialog_owns_pointer(true));
        assert!(!super::message_dialog_owns_pointer(false));
    }

    #[test]
    fn map1_npc_uses_humanoid_facet_and_monsters_use_sprite_path() {
        use purgatory_protocol::{ReplicatedEquipment, ReplicatedKind, WireEntityId};

        let entity = |kind, equipment| crate::replica::ReplicatedEntity {
            entity_id: WireEntityId {
                index: 1,
                generation: 1,
            },
            kind,
            position: [0.0, 0.0],
            velocity: [0.0, 0.0],
            content_id: None,
            health: None,
            equipment,
            last_transform_tick: 0,
            last_transform_gap: 0,
            max_transform_gap: 0,
        };
        assert!(super::is_humanoid_social_npc(&entity(
            ReplicatedKind::Npc,
            Some(ReplicatedEquipment::empty())
        )));
        assert!(!super::is_humanoid_social_npc(&entity(
            ReplicatedKind::Npc,
            None
        )));
    }

    #[test]
    fn focus_loss_selects_held_cancel_when_neutral_cannot_be_queued() {
        assert!(super::focus_loss_uses_held_cancel(false, false));
        assert!(super::focus_loss_uses_held_cancel(true, false));
        assert!(super::focus_loss_uses_held_cancel(true, true));
        assert!(!super::focus_loss_uses_held_cancel(false, true));
    }

    #[test]
    fn basic_attack_cadence_matches_strike_definition() {
        // Action span stays 9. Cooldown is the gap. Previous authored cooldown
        // 12 was 400 ms; punch and practice sword are now 15 ticks (500 ms).
        assert_eq!(super::basic_attack_cadence_ticks(3, 2, 4, 12), 12);
        assert_eq!(super::basic_attack_cadence_ticks(3, 2, 4, 15), 15);
        assert_eq!(super::basic_attack_cadence_ticks(3, 2, 4, 5), 9);
        assert_eq!(super::basic_attack_cadence_ticks(0, 0, 0, 0), 1);
    }

    #[test]
    fn held_basic_attack_plan_stays_under_control_rate_and_consecutive() {
        // 100 activations at cadence 12 → 1200 ticks (~40s @ 30Hz).
        let (count, consecutive) = super::held_basic_attack_activation_plan(100 * 12, 12);
        assert!(consecutive);
        assert!(
            count >= 100,
            "expected >=100 legal activations, got {count}"
        );
        // Under the old 8 control-msgs/s budget for the same wall time (~40s).
        assert!(
            count <= 8 * 40,
            "cadence must stay under legacy 8/s control budget, got {count}"
        );
    }

    #[test]
    fn ability_seq_gap_steps_down_and_stale_walks_up() {
        use purgatory_protocol::AbilityCommandReject;

        // Server last = 4, client emitted 7. Rewind-by-one would emit 7 again.
        let after_gap =
            super::ability_seq_after_sequencing_reject(7, 7, AbilityCommandReject::InvalidRequest);
        assert_eq!(after_gap.saturating_add(1), 6);

        let after_stale =
            super::ability_seq_after_sequencing_reject(4, 4, AbilityCommandReject::StaleRequest);
        assert_eq!(after_stale.saturating_add(1), 5);

        let after_busy =
            super::ability_seq_after_sequencing_reject(5, 5, AbilityCommandReject::Busy);
        assert_eq!(after_busy, 5);

        let after_cooldown =
            super::ability_seq_after_sequencing_reject(5, 5, AbilityCommandReject::OnCooldown);
        assert_eq!(after_cooldown, 5);

        // An older in-flight gap must not pull a newer commit backward.
        assert_eq!(
            super::ability_seq_after_sequencing_reject(8, 7, AbilityCommandReject::InvalidRequest),
            8
        );
    }

    #[test]
    fn basic_attack_cadence_follows_resolved_weapon_timing() {
        use purgatory_simulation::AbilityTiming;
        let punch = AbilityTiming {
            windup_ticks: 3,
            active_ticks: 2,
            recovery_ticks: 4,
            cooldown_ticks: 12,
        };
        let slower_weapon = AbilityTiming {
            windup_ticks: 4,
            active_ticks: 4,
            recovery_ticks: 6,
            cooldown_ticks: 20,
        };
        assert_eq!(
            super::basic_attack_cadence_ticks_for_loadout(punch, None),
            12
        );
        assert_eq!(
            super::basic_attack_cadence_ticks_for_loadout(punch, Some(slower_weapon)),
            20
        );
        // Authored practice-sword timing currently matches Punch, so equipping
        // it must not retune the local cadence.
        assert_eq!(
            super::basic_attack_cadence_ticks_for_loadout(punch, Some(punch)),
            12
        );
    }

    /// Mirror of `SessionInput::classify`. The server test owns the live
    /// classifier; this copy lets the client cursor walk against the same rules.
    fn classify_ability_seq(last: Option<u32>, next: u32) -> &'static str {
        match last {
            None if next == 1 => "accept",
            None => "gap",
            Some(prev) if next == prev => "duplicate",
            Some(prev) if next > prev && next == prev.saturating_add(1) => "accept",
            Some(prev) if next > prev => "gap",
            Some(_) => "stale",
        }
    }

    #[test]
    fn ability_cursor_recovers_a_gap_then_sustains_100_legal_attacks() {
        use purgatory_protocol::AbilityCommandReject;

        let mut client_seq = 0_u32;
        let mut server_last: Option<u32> = None;
        let mut cached_seq: Option<u32> = None;
        let mut applied = std::collections::BTreeSet::new();

        let emit_legal = |client_seq: &mut u32,
                          server_last: &mut Option<u32>,
                          cached_seq: &mut Option<u32>,
                          applied: &mut std::collections::BTreeSet<u32>| {
            let seq = client_seq.saturating_add(1);
            assert_eq!(
                classify_ability_seq(*server_last, seq),
                "accept",
                "legal emit seq={seq} last={server_last:?}"
            );
            *client_seq = seq;
            *server_last = Some(seq);
            *cached_seq = Some(seq);
            assert!(applied.insert(seq), "gameplay applied seq {seq} twice");
        };

        for _ in 0..4 {
            emit_legal(
                &mut client_seq,
                &mut server_last,
                &mut cached_seq,
                &mut applied,
            );
        }
        assert_eq!(server_last, Some(4));

        // Jump the client ahead, the way a skipped command would.
        client_seq = 6;
        let mut guard = 0_u32;
        loop {
            guard = guard.saturating_add(1);
            assert!(guard < 16, "gap recovery did not reach the server cursor");
            let seq = client_seq.saturating_add(1);
            client_seq = seq;
            match classify_ability_seq(server_last, seq) {
                "gap" => {
                    let reason = AbilityCommandReject::InvalidRequest;
                    let next = super::ability_seq_after_sequencing_reject(client_seq, seq, reason);
                    assert_ne!(
                        next.saturating_add(1),
                        seq,
                        "gap recovery retried rejected seq {seq}"
                    );
                    client_seq = next;
                    assert_eq!(cached_seq, Some(4), "gap corrupted the cached command");
                }
                "accept" => {
                    server_last = Some(seq);
                    cached_seq = Some(seq);
                    assert!(applied.insert(seq));
                    break;
                }
                other => panic!("unexpected {other} while recovering seq {seq}"),
            }
        }
        assert_eq!(server_last, Some(5));
        assert_eq!(cached_seq, server_last);

        for _ in 0..100 {
            emit_legal(
                &mut client_seq,
                &mut server_last,
                &mut cached_seq,
                &mut applied,
            );
        }
        assert_eq!(applied.len(), 105);
        assert_eq!(server_last, Some(105));
        assert_eq!(cached_seq, server_last);

        // Duplicate replay does not apply again and does not move the cache.
        let duplicate = server_last.expect("cursor");
        assert_eq!(classify_ability_seq(server_last, duplicate), "duplicate");
        assert!(!applied.insert(duplicate));
        assert_eq!(cached_seq, Some(duplicate));
    }

    #[test]
    fn workspace_crates_are_linked() {
        assert!(!purgatory_common::version().is_empty());
        assert!(!purgatory_protocol::version().is_empty());
        assert!(!purgatory_content::version().is_empty());
        assert!(!purgatory_simulation::version().is_empty());
    }

    #[test]
    fn item_click_requires_same_target_inside_bounded_interval() {
        let first = Instant::now();
        let item = super::ItemClickTarget::Inventory(ItemInstanceId::from_raw(1));
        let other = super::ItemClickTarget::Inventory(ItemInstanceId::from_raw(2));
        assert!(!super::is_item_double_click(None, item, first));
        assert!(super::is_item_double_click(
            Some((item, first)),
            item,
            first + Duration::from_millis(400)
        ));
        assert!(!super::is_item_double_click(
            Some((item, first)),
            item,
            first + Duration::from_millis(401)
        ));
        assert!(!super::is_item_double_click(
            Some((item, first)),
            other,
            first + Duration::from_millis(100)
        ));
    }

    #[test]
    fn item_double_click_resolution_only_equipments_and_unequips() {
        let item = ItemInstanceId::from_raw(3);
        assert_eq!(
            super::resolve_item_double_click(super::ItemClickTarget::Inventory(item), Some(5)),
            DragResolution::Equip {
                item_instance_id: item,
                slot: 5
            }
        );
        assert_eq!(
            super::resolve_item_double_click(super::ItemClickTarget::Equipped(5), None),
            DragResolution::Unequip { slot: 5 }
        );
        assert_eq!(
            super::resolve_item_double_click(super::ItemClickTarget::Inventory(item), None),
            DragResolution::Noop
        );
        assert_eq!(
            super::resolve_drag(
                DragSource::Inventory(item),
                DragDestination::Outside,
                Some(5)
            ),
            DragResolution::Drop {
                item_instance_id: item
            }
        );
        assert_eq!(
            super::resolve_drag(
                DragSource::Inventory(item),
                DragDestination::EquipmentWindow,
                Some(5)
            ),
            DragResolution::Noop
        );
        assert_eq!(
            super::resolve_drag(
                DragSource::Equipped(5),
                DragDestination::EquipmentWindow,
                None
            ),
            DragResolution::Noop
        );
    }

    #[test]
    fn protected_drop_waits_for_confirmation_and_modal_is_not_replaced() {
        assert_eq!(
            super::drop_dispatch(Some(true), false),
            super::DropDispatch::AwaitConfirmation
        );
        assert_eq!(
            super::drop_dispatch(Some(true), true),
            super::DropDispatch::Ignored
        );
    }

    #[test]
    fn cancel_drop_sends_nothing_and_confirm_resolves_once() {
        let item = ItemInstanceId::from_raw(9);
        let mut pending = Some(item);
        assert_eq!(
            super::resolve_pending_drop(&mut pending, super::DialogAction::Cancel),
            None
        );
        assert_eq!(pending, None);

        pending = Some(item);
        assert_eq!(
            super::resolve_pending_drop(&mut pending, super::DialogAction::Confirm),
            Some(item)
        );
        assert_eq!(
            super::resolve_pending_drop(&mut pending, super::DialogAction::Confirm),
            None
        );
    }

    #[test]
    fn cancelling_drop_confirmation_clears_state_and_allows_retry() {
        let item = ItemInstanceId::from_raw(11);
        let mut dialog = super::MessageDialog::default();
        assert!(dialog.open(super::MessageDialogRequest {
            id: 1,
            title: "Drop Item".into(),
            body: "Confirm".into(),
            buttons: vec![
                super::DialogButton::new("Cancel", super::DialogAction::Cancel),
                super::DialogButton::new("Drop", super::DialogAction::Confirm),
            ],
            default_action: Some(super::DialogAction::Confirm),
            cancel_action: Some(super::DialogAction::Cancel),
            dismissible: true,
        }));
        let mut pending = Some(item);

        dialog.apply_key(
            winit::keyboard::PhysicalKey::Code(winit::keyboard::KeyCode::Escape),
            winit::event::ElementState::Pressed,
            false,
        );
        let result = dialog.take_result().expect("escape cancellation result");
        assert_eq!(
            super::resolve_pending_drop(&mut pending, result.action),
            None
        );
        assert!(!dialog.is_active());
        assert_eq!(pending, None);
        assert_eq!(
            super::drop_dispatch(Some(true), dialog.is_active()),
            super::DropDispatch::AwaitConfirmation
        );
    }

    #[test]
    fn unprotected_drop_remains_immediate() {
        assert_eq!(
            super::drop_dispatch(Some(false), false),
            super::DropDispatch::Immediate
        );
    }

    #[test]
    fn npc_visual_cues_prioritize_lifecycle_states() {
        assert_eq!(
            super::npc_visual_cue(false, false, false),
            super::NpcVisualCue::Normal
        );
        assert_eq!(
            super::npc_visual_cue(false, true, false),
            super::NpcVisualCue::Hurt
        );
        assert_eq!(
            super::npc_visual_cue(false, false, true),
            super::NpcVisualCue::Respawn
        );
        assert_eq!(
            super::npc_visual_cue(true, true, true),
            super::NpcVisualCue::Dead
        );
    }

    #[test]
    fn simulation_advances_without_a_rendered_frame() {
        let mut clock = SimulationClock::new();
        assert_eq!(clock.advance(Duration::from_millis(16)).ticks_executed, 0);
        assert_eq!(clock.advance(Duration::from_millis(20)).ticks_executed, 1);
        assert_eq!(clock.tick().get(), 1);
    }

    #[test]
    fn clock_ticks_drive_world_once_each() {
        let mut clock = SimulationClock::new();
        let mut world = World::footnote_test_stage();
        // Open mid-floor stretch — spawn sits near slope/left boundary.
        if let Some((t, p)) = world.player_parts_mut() {
            t.position[0] = 0.0;
            p.velocity = [0.0, 0.0];
        }
        let start_x = world.player_body().expect("player").position[0];
        let update = clock.advance(Duration::from_secs(1));
        assert_eq!(update.ticks_executed, 30);
        let dt = TICK_DURATION.as_secs_f32();
        let input = PlayerInput::from_buttons(false, true, false);
        for _ in 0..update.ticks_executed {
            world.tick(dt, input);
        }
        let traveled = world.player_body().expect("player").position[0] - start_x;
        let max = FootnoteConfig::DEFAULT.max_ground_speed;
        assert!(
            traveled > max - 0.5 && traveled <= max + 0.05,
            "traveled {traveled}, expected near {max} with accel ramp"
        );
    }

    #[test]
    fn half_time_scale_advances_about_half_the_ticks() {
        let mut full = SimulationClock::new();
        let mut half = SimulationClock::new();
        let wall = Duration::from_secs(1);
        assert_eq!(full.advance(wall).ticks_executed, 30);
        let scaled = Duration::from_secs_f64(wall.as_secs_f64() * 0.5);
        let ticks = half.advance(scaled).ticks_executed;
        assert!(
            (14..=16).contains(&ticks),
            "0.5x over 1s wall should be ~15 ticks, got {ticks}"
        );
    }

    #[test]
    fn quarter_time_scale_advances_about_quarter_ticks() {
        let mut clock = SimulationClock::new();
        let wall = Duration::from_secs(1);
        let scaled = Duration::from_secs_f64(wall.as_secs_f64() * 0.25);
        let ticks = clock.advance(scaled).ticks_executed;
        assert!(
            (7..=8).contains(&ticks),
            "0.25x over 1s wall should be ~7–8 ticks, got {ticks}"
        );
    }

    #[test]
    fn development_default_window_uses_locked_16_by_9_view() {
        let camera = Camera::from_physical_pixels(DEV_WINDOW_WIDTH, DEV_WINDOW_HEIGHT)
            .expect("dev size is usable");
        assert!((camera.viewport_width - 16.0).abs() < f32::EPSILON);
        assert!((camera.viewport_height - DEFAULT_LOGICAL_HEIGHT).abs() < f32::EPSILON);
        assert!(is_usable_surface(DEV_WINDOW_WIDTH, DEV_WINDOW_HEIGHT));
        assert!(!is_usable_surface(0, DEV_WINDOW_HEIGHT));
    }

    #[test]
    fn scene_quads_use_presentation_local_collision_outline_and_static_platforms() {
        use purgatory_simulation::PLAYER_HALF_EXTENTS;

        let world = World::dev_stage();
        let local_pose = Some([1.5, 2.5]);
        let quads = super::scene_quads(&world, local_pose, &[], 1.0, true);
        let player_outline: Vec<_> = quads
            .iter()
            .filter(|quad| quad.color == super::COLLISION_AABB_COLOR)
            .collect();
        assert_eq!(player_outline.len(), 4);
        assert!(
            player_outline.iter().all(|quad| {
                quad.size[0] == super::COLLISION_AABB_THICKNESS
                    || quad.size[1] == super::COLLISION_AABB_THICKNESS
            }),
            "player collision visualization must not contain a filled quad"
        );
        assert!(player_outline.iter().any(|quad| {
            quad.size
                == [
                    PLAYER_HALF_EXTENTS[0] * 2.0,
                    super::COLLISION_AABB_THICKNESS,
                ]
        }));
    }

    #[test]
    fn scene_quads_local_aabb_stays_simulation_size() {
        use purgatory_simulation::PLAYER_HALF_EXTENTS;

        let world = World::dev_stage();
        let local_pose = [1.5, 2.5];
        let shown_1 = super::scene_quads(&world, Some(local_pose), &[], 1.0, true);
        let shown_110 = super::scene_quads(
            &world,
            Some(local_pose),
            &[],
            crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115,
            true,
        );
        let outline_1: Vec<_> = shown_1
            .iter()
            .filter(|quad| quad.color == super::COLLISION_AABB_COLOR)
            .map(|quad| (quad.center, quad.size))
            .collect();
        let outline_110: Vec<_> = shown_110
            .iter()
            .filter(|quad| quad.color == super::COLLISION_AABB_COLOR)
            .map(|quad| (quad.center, quad.size))
            .collect();
        assert_eq!(outline_1, outline_110);
        assert!(outline_1.iter().any(|(center, size)| {
            *center == [local_pose[0], local_pose[1] - PLAYER_HALF_EXTENTS[1]]
                && *size
                    == [
                        PLAYER_HALF_EXTENTS[0] * 2.0,
                        super::COLLISION_AABB_THICKNESS,
                    ]
        }));
    }

    #[test]
    fn scene_quads_omit_local_when_pose_absent() {
        let world = World::dev_stage();
        let quads = super::scene_quads(&world, None, &[], 1.0, true);
        let world_player = world.player_body().expect("local world player");
        assert!(
            quads
                .iter()
                .all(|quad| quad.center != world_player.position),
            "no local pose means no local player quad"
        );
    }

    #[test]
    fn scene_quads_can_hide_player_collision_outlines() {
        let world = World::dev_stage();
        let local_pose = Some([1.5, 2.5]);
        let shown = super::scene_quads(&world, local_pose, &[], 1.0, true);
        let hidden = super::scene_quads(&world, local_pose, &[], 1.0, false);
        assert!(
            shown
                .iter()
                .any(|quad| quad.color == super::COLLISION_AABB_COLOR)
        );
        assert!(
            hidden
                .iter()
                .all(|quad| quad.color != super::COLLISION_AABB_COLOR)
        );
        assert_eq!(shown.len(), hidden.len() + 4);
    }

    #[test]
    fn interactable_quads_mark_replica_interactables() {
        use crate::replica::ReplicatedWorld;
        use purgatory_protocol::{ReplicatedKind, SnapshotEntity, WireEntityId, WorldSnapshot};

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let target = WireEntityId {
            index: 7,
            generation: 1,
        };
        let mut replica = ReplicatedWorld::new();
        replica.apply(WorldSnapshot::from_poses(
            1,
            1,
            local,
            vec![
                SnapshotEntity {
                    entity_id: local,
                    kind: ReplicatedKind::Player,
                    position: [-19.4, -3.0],
                    velocity: [0.0, 0.0],
                },
                SnapshotEntity {
                    entity_id: target,
                    kind: ReplicatedKind::Interactable,
                    position: [-18.2, -3.05],
                    velocity: [0.0, 0.0],
                },
            ],
        ));
        let quads = super::interactable_quads(&replica);
        assert_eq!(quads.len(), 2, "body + cap");
        assert!(
            quads
                .iter()
                .any(|q| q.center == [-18.2, -3.05] && q.color == super::INTERACTABLE_BODY_COLOR)
        );
        let labels = super::replica_kind_labels(&replica, ReplicatedKind::Interactable);
        assert_eq!(labels.len(), 1);
        assert!(labels[0].starts_with("7:1"));
        assert_eq!(
            super::advisory_nearest_interaction_target(&replica).map(|(id, _)| id),
            Some(target)
        );
        let dist = super::advisory_nearest_interaction_target(&replica)
            .map(|(_, d)| d)
            .unwrap();
        assert!((dist - 1.201).abs() < 0.02);
        let routing = super::replica_interact_routing(&replica);
        assert_eq!(super::interact_open_send_target(&routing), Some(target));
        assert!(super::advisory_centered_portal(&replica).is_none());
    }

    #[test]
    fn portal_quads_are_triangles_and_e_ignores_them() {
        use crate::replica::ReplicatedWorld;
        use purgatory_protocol::{ReplicatedKind, SnapshotEntity, WireEntityId, WorldSnapshot};

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let portal = WireEntityId {
            index: 9,
            generation: 1,
        };
        let switch = WireEntityId {
            index: 7,
            generation: 1,
        };
        let mut replica = ReplicatedWorld::new();
        replica.apply(WorldSnapshot::from_poses(
            1,
            1,
            local,
            vec![
                SnapshotEntity {
                    entity_id: local,
                    kind: ReplicatedKind::Player,
                    position: [6.0, -3.0],
                    velocity: [0.0, 0.0],
                },
                SnapshotEntity {
                    entity_id: portal,
                    kind: ReplicatedKind::Portal,
                    position: [6.0, -2.9],
                    velocity: [0.0, 0.0],
                },
                SnapshotEntity {
                    entity_id: switch,
                    kind: ReplicatedKind::Interactable,
                    position: [8.5, -2.9],
                    velocity: [0.0, 0.0],
                },
            ],
        ));
        let triangles = super::portal_quads(&replica);
        assert_eq!(triangles.len(), 1);
        assert!(triangles[0].triangle);
        assert_eq!(triangles[0].color, super::PORTAL_COLOR);
        assert_eq!(super::interactable_quads(&replica).len(), 2);
        let routing = super::replica_interact_routing(&replica);
        assert_eq!(
            routing.nearest_interaction.map(|(id, _)| id),
            Some(switch),
            "E must not target a nearer portal"
        );
        assert_ne!(
            super::interact_open_send_target(&routing),
            Some(portal),
            "E must never send InteractOpen for a portal"
        );
        assert_eq!(super::advisory_centered_portal(&replica), Some(portal));
        assert!(routing.portal_eligible);
        assert_eq!(super::portal_activate_send_target(&routing), Some(portal));
        replica.apply(WorldSnapshot::from_poses(
            2,
            2,
            local,
            vec![
                SnapshotEntity {
                    entity_id: local,
                    kind: ReplicatedKind::Player,
                    position: [4.0, -3.0],
                    velocity: [0.0, 0.0],
                },
                SnapshotEntity {
                    entity_id: portal,
                    kind: ReplicatedKind::Portal,
                    position: [6.0, -2.9],
                    velocity: [0.0, 0.0],
                },
            ],
        ));
        assert!(
            super::advisory_centered_portal(&replica).is_none(),
            "nearest portal is not enough"
        );
        let routing = super::replica_interact_routing(&replica);
        assert!(!routing.portal_eligible);
        assert!(super::portal_activate_send_target(&routing).is_none());
    }

    fn replica_from_poses(
        local: purgatory_protocol::WireEntityId,
        entities: Vec<purgatory_protocol::SnapshotEntity>,
    ) -> crate::replica::ReplicatedWorld {
        let mut replica = crate::replica::ReplicatedWorld::new();
        replica.apply(purgatory_protocol::WorldSnapshot::from_poses(
            1, 1, local, entities,
        ));
        replica
    }

    fn replica_from_records(
        local: purgatory_protocol::WireEntityId,
        records: Vec<purgatory_protocol::ReplicationRecord>,
    ) -> crate::replica::ReplicatedWorld {
        let mut replica = crate::replica::ReplicatedWorld::new();
        let decision = replica.apply_frame(purgatory_protocol::ReplicationFrame {
            snapshot_sequence: 1,
            server_tick: 1,
            local_player_entity: local,
            input_epoch: 0,
            last_acknowledged_input_sequence: 0,
            local_grounded: false,
            local_grounded_on: purgatory_protocol::PlatformSupportId::NONE,
            local_ignored_platform: purgatory_protocol::PlatformSupportId::NONE,
            continuation_debt: 0,
            local_dash: None,
            local_map: 1,
            local_channel: 0,
            local_instance: 0,
            observer_baseline_epoch: 0,
            records,
            aoi_debug: None,
        });
        assert!(matches!(
            decision,
            crate::replica::FrameDecision::Applied { epoch_reset: false }
        ));
        replica
    }

    fn pose(
        id: purgatory_protocol::WireEntityId,
        kind: purgatory_protocol::ReplicatedKind,
        position: [f32; 2],
    ) -> purgatory_protocol::SnapshotEntity {
        purgatory_protocol::SnapshotEntity {
            entity_id: id,
            kind,
            position,
            velocity: [0.0, 0.0],
        }
    }

    #[test]
    fn social_npc_is_humanoid_e_target_without_magenta_quad() {
        use purgatory_protocol::{
            ReplicatedEquipment, ReplicatedKind, ReplicationRecord, WireEntityId,
        };

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let combat_npc = WireEntityId {
            index: 8,
            generation: 1,
        };
        let traveler = WireEntityId {
            index: 9,
            generation: 1,
        };
        let replica = replica_from_records(
            local,
            vec![
                ReplicationRecord::Enter {
                    entity: pose(local, ReplicatedKind::Player, [-19.4, -2.9]),
                    health: None,
                    equipment: None,
                    content_id: None,
                },
                ReplicationRecord::Enter {
                    entity: pose(combat_npc, ReplicatedKind::Npc, [-19.0, -2.9]),
                    health: None,
                    equipment: None,
                    content_id: None,
                },
                ReplicationRecord::Enter {
                    entity: pose(traveler, ReplicatedKind::Npc, [-17.8, -2.9]),
                    health: None,
                    equipment: Some(ReplicatedEquipment::empty()),
                    content_id: None,
                },
            ],
        );

        assert!(super::is_humanoid_social_npc(
            &replica.get(traveler).expect("Traveler replica")
        ));
        assert!(!super::is_humanoid_social_npc(
            &replica.get(combat_npc).expect("combat NPC replica")
        ));
        assert_eq!(
            super::interact_open_send_target(&super::replica_interact_routing(&replica)),
            Some(traveler),
            "a closer combat NPC must not hide the Social NPC E target"
        );
        assert!(
            super::interactable_quads(&replica).is_empty(),
            "ReplicatedKind::Npc must not use the magenta generic-interactable draw path"
        );
    }

    #[test]
    fn e_near_portal_does_not_send_interact_open_for_portal() {
        use purgatory_protocol::{ReplicatedKind, WireEntityId};
        use purgatory_simulation::in_portal_activation_zone;

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let portal = WireEntityId {
            index: 9,
            generation: 1,
        };
        let chest = WireEntityId {
            index: 8,
            generation: 1,
        };
        let player = [6.0, -3.0];
        let portal_pos = [6.0, -2.9];
        let chest_pos = [-7.4, -2.9];
        let replica = replica_from_poses(
            local,
            vec![
                pose(local, ReplicatedKind::Player, player),
                pose(portal, ReplicatedKind::Portal, portal_pos),
                pose(chest, ReplicatedKind::Interactable, chest_pos),
            ],
        );
        let routing = super::replica_interact_routing(&replica);
        assert_eq!(routing.nearest_interaction.map(|(id, _)| id), Some(chest));
        let generic_dist = routing.nearest_interaction.unwrap().1;
        assert!(
            (generic_dist - 13.4).abs() < 0.2,
            "standing on the triangle, nearest generic is the chest (~13.4), not the portal; got {generic_dist}"
        );
        assert!(super::interact_open_send_target(&routing).is_none());
        assert_ne!(super::interact_open_send_target(&routing), Some(portal));
        assert_eq!(routing.nearest_portal.map(|(id, _)| id), Some(portal));
        assert!(routing.portal_eligible);
        assert_eq!(super::portal_activate_send_target(&routing), Some(portal));
        assert!(in_portal_activation_zone(player, portal_pos));
        assert_eq!(routing.nearest_portal_pos, Some(portal_pos));
    }

    #[test]
    fn e_still_sends_interact_open_for_switch_and_chest() {
        use purgatory_protocol::{ReplicatedKind, WireEntityId};

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let switch = WireEntityId {
            index: 7,
            generation: 1,
        };
        let chest = WireEntityId {
            index: 8,
            generation: 1,
        };
        let portal = WireEntityId {
            index: 9,
            generation: 1,
        };
        let replica = replica_from_poses(
            local,
            vec![
                pose(local, ReplicatedKind::Player, [-19.4, -3.0]),
                pose(switch, ReplicatedKind::Interactable, [-17.8, -2.9]),
                pose(chest, ReplicatedKind::Interactable, [-7.4, -2.9]),
                pose(portal, ReplicatedKind::Portal, [6.0, -2.9]),
            ],
        );
        let routing = super::replica_interact_routing(&replica);
        assert_eq!(super::interact_open_send_target(&routing), Some(switch));
        assert!(!routing.portal_eligible);
        assert!(super::portal_activate_send_target(&routing).is_none());

        let replica = replica_from_poses(
            local,
            vec![
                pose(local, ReplicatedKind::Player, [-7.4, -3.0]),
                pose(switch, ReplicatedKind::Interactable, [-17.8, -2.9]),
                pose(chest, ReplicatedKind::Interactable, [-7.4, -2.9]),
                pose(portal, ReplicatedKind::Portal, [6.0, -2.9]),
            ],
        );
        let routing = super::replica_interact_routing(&replica);
        assert_eq!(super::interact_open_send_target(&routing), Some(chest));
        assert!(!routing.portal_eligible);
    }

    #[test]
    fn up_outside_portal_zone_sends_nothing_up_inside_sends_traversal() {
        use purgatory_protocol::{ReplicatedKind, WireEntityId};

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let portal = WireEntityId {
            index: 9,
            generation: 1,
        };
        let outside = replica_from_poses(
            local,
            vec![
                pose(local, ReplicatedKind::Player, [4.0, -3.0]),
                pose(portal, ReplicatedKind::Portal, [6.0, -2.9]),
            ],
        );
        let routing = super::replica_interact_routing(&outside);
        assert_eq!(routing.nearest_portal.map(|(id, _)| id), Some(portal));
        assert!(!routing.portal_eligible);
        assert!(super::portal_activate_send_target(&routing).is_none());

        let inside = replica_from_poses(
            local,
            vec![
                pose(local, ReplicatedKind::Player, [6.0, -3.0]),
                pose(portal, ReplicatedKind::Portal, [6.0, -2.9]),
            ],
        );
        let routing = super::replica_interact_routing(&inside);
        assert!(routing.portal_eligible);
        assert_eq!(super::portal_activate_send_target(&routing), Some(portal));
        assert!(super::interact_open_send_target(&routing).is_none());
    }

    #[test]
    fn client_portal_zone_agrees_with_shared_activation_math() {
        use purgatory_protocol::{ReplicatedKind, WireEntityId};
        use purgatory_simulation::in_portal_activation_zone;

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let portal = WireEntityId {
            index: 9,
            generation: 1,
        };
        let player = [6.0, -3.0];
        let portal_pos = [6.0, -2.9];
        let replica = replica_from_poses(
            local,
            vec![
                pose(local, ReplicatedKind::Player, player),
                pose(portal, ReplicatedKind::Portal, portal_pos),
            ],
        );
        let replica_player = replica.local_entity().unwrap().position;
        let replica_portal = replica
            .iter()
            .find(|e| e.kind == ReplicatedKind::Portal)
            .unwrap()
            .position;
        assert_eq!(replica_player, player);
        assert_eq!(replica_portal, portal_pos);
        assert_eq!(
            in_portal_activation_zone(replica_player, replica_portal),
            super::replica_interact_routing(&replica).portal_eligible
        );
    }

    #[test]
    fn empty_replica_has_no_advisory_interact_target() {
        use crate::replica::ReplicatedWorld;
        let replica = ReplicatedWorld::new();
        assert!(super::advisory_nearest_interaction_target(&replica).is_none());
    }

    #[test]
    fn advisory_nearest_ignores_players() {
        use crate::replica::ReplicatedWorld;
        use purgatory_protocol::{ReplicatedKind, SnapshotEntity, WireEntityId, WorldSnapshot};

        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let remote = WireEntityId {
            index: 2,
            generation: 1,
        };
        let mut replica = ReplicatedWorld::new();
        replica.apply(WorldSnapshot::from_poses(
            1,
            1,
            local,
            vec![
                SnapshotEntity {
                    entity_id: local,
                    kind: ReplicatedKind::Player,
                    position: [0.0, 0.0],
                    velocity: [0.0, 0.0],
                },
                SnapshotEntity {
                    entity_id: remote,
                    kind: ReplicatedKind::Player,
                    position: [1.0, 0.0],
                    velocity: [0.0, 0.0],
                },
            ],
        ));
        assert!(super::advisory_nearest_interaction_target(&replica).is_none());
    }

    #[test]
    fn interact_result_label_keeps_reject_visible() {
        use purgatory_protocol::{InteractRejectReason, ServerInteract, WireEntityId};
        let label = super::interact_result_label(ServerInteract::Rejected {
            target: WireEntityId {
                index: 42,
                generation: 0,
            },
            reason: InteractRejectReason::OutOfRange,
        });
        assert_eq!(label, "Rejected / OutOfRange");
        let opened = super::interact_result_label(ServerInteract::Opened {
            session_id: 7,
            target: WireEntityId {
                index: 42,
                generation: 0,
            },
        });
        assert_eq!(opened, "Opened #7");
    }

    #[test]
    fn empty_replica_does_not_draw_local_interactable_substitutes() {
        use crate::replica::ReplicatedWorld;

        let world = World::footnote_test_stage();
        let replica = ReplicatedWorld::new();
        assert_eq!(super::interactable_quads(&replica).len(), 0);
        let local_dev = world
            .iter()
            .filter(|&id| {
                world.interactable_of(id).is_some()
                    && world.address_of(id) == Some(purgatory_simulation::WorldAddress::DEV)
            })
            .count();
        assert_eq!(
            local_dev, 2,
            "stage still contains DEV fixtures; they must not be drawn without replica"
        );
    }

    #[test]
    fn nearby_dev_interactable_projects_on_screen_at_spawn() {
        let world = World::footnote_test_stage();
        let player = world.player_body().expect("spawned player").position;
        let near = world
            .iter()
            .filter(|&id| {
                world.interactable_of(id).is_some()
                    && world.address_of(id) == Some(purgatory_simulation::WorldAddress::DEV)
            })
            .filter_map(|id| world.transform_of(id).map(|t| t.position))
            .min_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal))
            .expect("nearby fixture");
        assert!((near[0] - (purgatory_simulation::FOOTNOTE_SPAWN_X + 1.6)).abs() < 0.05);
        let mut camera = Camera::footnote_test_dev();
        camera.follow_clamped(player, world.bounds());
        let ndc = camera.world_to_ndc(near);
        assert!(
            ndc[0].abs() <= 1.0 && ndc[1].abs() <= 1.0,
            "nearby fixture must be on-camera at spawn ndc=({:.3},{:.3}) pos={near:?} camera={:?} player={player:?}",
            ndc[0],
            ndc[1],
            camera.position
        );
    }

    #[test]
    fn empty_replica_does_not_request_map_id_zero_baseline() {
        assert_eq!(
            super::map_transition_step(false, None, (0, 0, 0), true, true, true),
            super::MapTransitionStep::None
        );
        assert_eq!(
            super::map_transition_step(true, None, (1, 0, 0), true, true, true),
            super::MapTransitionStep::FirstBaseline,
            "first accepted snapshot must rebuild immediately"
        );
        assert_eq!(
            super::map_transition_step(true, None, (1, 0, 0), true, true, false),
            super::MapTransitionStep::None,
            "first baseline waits for self Enter"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (2, 0, 0), true, true, true),
            super::MapTransitionStep::StartFadeOut,
            "accepted address change starts FadeOut before swapping"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (2, 0, 0), false, false, true),
            super::MapTransitionStep::WaitFade,
            "defer swap until fade is fully black"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (2, 0, 0), false, true, false),
            super::MapTransitionStep::WaitFade,
            "defer swap until new-epoch self Enter exists"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (2, 0, 0), false, true, true),
            super::MapTransitionStep::SwapBaseline
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 0, 0), true, true, true),
            super::MapTransitionStep::None
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 1, 0), true, true, true),
            super::MapTransitionStep::StartMembershipFadeOut,
            "authoritative channel change starts membership fade; button click does not"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 1, 0), false, false, true),
            super::MapTransitionStep::WaitFade,
            "membership FadeOut stays obscured until black hold"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 1, 0), false, true, false),
            super::MapTransitionStep::WaitFade,
            "MembershipReady path waits for self Enter before retarget"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 1, 0), false, true, true),
            super::MapTransitionStep::RetargetAddress,
            "black hold + self Enter retargets; does not SwapBaseline/rebuild"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 0, 2), true, true, true),
            super::MapTransitionStep::StartMembershipFadeOut,
            "same MapId instance change uses membership fade, not portal map fade"
        );
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 0, 2), false, true, true),
            super::MapTransitionStep::RetargetAddress
        );
    }

    fn membership_frame(
        local: purgatory_protocol::WireEntityId,
        channel: u32,
        sequence: u32,
        position: [f32; 2],
    ) -> purgatory_protocol::ReplicationFrame {
        use purgatory_protocol::{ReplicationRecord, SnapshotEntity};
        purgatory_protocol::ReplicationFrame {
            snapshot_sequence: sequence,
            server_tick: u64::from(sequence),
            local_player_entity: local,
            input_epoch: 0,
            last_acknowledged_input_sequence: 0,
            local_grounded: false,
            local_grounded_on: purgatory_protocol::PlatformSupportId::NONE,
            local_ignored_platform: purgatory_protocol::PlatformSupportId::NONE,
            continuation_debt: 0,
            local_dash: None,
            local_map: 1,
            local_channel: channel,
            local_instance: 0,
            observer_baseline_epoch: 0,
            records: vec![ReplicationRecord::Enter {
                entity: SnapshotEntity {
                    entity_id: local,
                    kind: purgatory_protocol::ReplicatedKind::Player,
                    position,
                    velocity: [0.0, 0.0],
                },
                content_id: None,
                health: None,
                equipment: None,
            }],
            aoi_debug: None,
        }
    }

    #[test]
    fn channel_list_refresh_is_one_at_a_time_while_visible() {
        let interval = super::CHANNEL_DIRECTORY_REFRESH;
        assert!(!super::should_refresh_channel_list(false, false, None));
        assert!(super::should_refresh_channel_list(true, false, None));
        assert!(!super::should_refresh_channel_list(
            true,
            true,
            Some(Duration::from_millis(500))
        ));
        assert!(!super::should_refresh_channel_list(
            true,
            false,
            Some(Duration::from_millis(500))
        ));
        assert!(super::should_refresh_channel_list(
            true,
            true,
            Some(interval)
        ));
        assert!(super::should_refresh_channel_list(
            true,
            false,
            Some(interval)
        ));
    }

    #[test]
    fn membership_reset_keeps_early_destination_baseline_same_epoch() {
        use purgatory_protocol::WireEntityId;
        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        let source = membership_frame(local, 1, 1, [1.0, 2.0]);
        let destination = membership_frame(local, 2, 2, [9.0, 4.0]);
        let late_source = membership_frame(local, 1, 3, [0.0, 0.0]);

        let mut wiped = crate::replica::ReplicatedWorld::new();
        assert!(matches!(
            wiped.apply_frame(source.clone()),
            crate::replica::FrameDecision::Applied { .. }
        ));
        assert!(matches!(
            wiped.apply_frame(destination.clone()),
            crate::replica::FrameDecision::Applied { epoch_reset: false }
        ));
        wiped.clear();
        assert!(
            wiped.local_entity().is_none(),
            "clearing after a same-epoch destination apply drops the only baseline"
        );

        let mut kept = crate::replica::ReplicatedWorld::new();
        let _ = kept.apply_frame(source);
        kept.clear();
        let kept_frames =
            super::retain_destination_membership_frames(2, vec![destination, late_source]);
        assert_eq!(kept_frames.len(), 1);
        assert!(matches!(
            kept.apply_frame(kept_frames.into_iter().next().expect("dest frame")),
            crate::replica::FrameDecision::Applied { epoch_reset: false }
        ));
        assert_eq!(kept.observer_address().1, 2);
        assert_eq!(
            kept.local_entity().expect("destination self").position,
            [9.0, 4.0]
        );
    }

    #[test]
    fn channel_request_without_observer_change_does_not_start_fade() {
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 0, 0), true, true, true),
            super::MapTransitionStep::None,
            "DEV button/request is not a readiness or fade trigger"
        );
    }

    #[test]
    fn locked_or_ineligible_up_does_not_start_fade() {
        let fade = crate::map_fade::MapFade::default();
        assert!(fade.is_idle());
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (1, 0, 0), true, true, true),
            super::MapTransitionStep::None
        );
    }

    #[test]
    fn accepted_dest_locks_gameplay_input_before_fade_starts() {
        assert!(super::transition_gameplay_input_locked(
            false,
            Some((1, 0, 0)),
            (2, 0, 0),
            true
        ));
        assert!(super::transition_gameplay_input_locked(
            false,
            Some((1, 0, 0)),
            (1, 1, 0),
            true
        ));
        assert!(
            !super::transition_gameplay_input_locked(false, Some((1, 0, 0)), (1, 0, 0), true),
            "aligned idle presentation is not locked"
        );
        assert!(
            !super::transition_gameplay_input_locked(false, None, (1, 0, 0), true),
            "first baseline is not a transition barrier"
        );
    }

    #[test]
    fn fade_in_unlocks_gameplay_input() {
        assert!(super::transition_gameplay_input_locked(
            true,
            Some((2, 0, 0)),
            (2, 0, 0),
            true
        ));
        assert!(
            !super::transition_gameplay_input_locked(false, Some((2, 0, 0)), (2, 0, 0), true),
            "FadeIn / idle aligned dest is unlocked"
        );
    }

    #[cfg(feature = "dev-diagnostics")]
    #[test]
    fn input_gate_debug_label_matches_kind() {
        assert_eq!(
            super::input_gate_debug_label(false, true, true, Some((1, 0, 0)), (1, 0, 0)),
            "INPUT: ACTIVE"
        );
        assert_eq!(
            super::input_gate_debug_label(true, false, true, Some((1, 0, 0)), (2, 0, 0)),
            "INPUT: LOCKED · MAP TRANSITION"
        );
        assert_eq!(
            super::input_gate_debug_label(true, false, false, Some((1, 0, 0)), (1, 1, 0)),
            "INPUT: LOCKED · CHANNEL TRANSITION"
        );
    }

    #[test]
    fn spawn_from_replica_uses_self_enter_not_first_platform_center() {
        use crate::replica::ReplicatedWorld;
        use purgatory_content::{LoadMode, default_content_root, geometry_plan, load_registry};
        use purgatory_protocol::{ReplicatedKind, SnapshotEntity, WireEntityId, WorldSnapshot};
        use purgatory_simulation::{ChannelId, InstanceId, World, WorldAddress};

        let registry = load_registry(&default_content_root(), LoadMode::Shared).expect("registry");
        let content = purgatory_common::MAP1;
        let map_id = registry.map_id(content).expect("MAP1");
        let address = WorldAddress::new(map_id, ChannelId::DEFAULT, InstanceId::DEFAULT);
        let plan = geometry_plan(&registry, map_id, address).expect("plan");
        let mut world = World::new();
        world.instantiate_map(&plan).expect("instantiate");
        let floor_center = world
            .iter_platforms()
            .next()
            .expect("floor")
            .transform
            .position[0];
        let dest = [10.0, -2.3];
        let local = WireEntityId {
            index: 7,
            generation: 1,
        };
        let mut replica = ReplicatedWorld::new();
        let _ = replica.apply(WorldSnapshot::from_poses(
            1,
            1,
            local,
            vec![SnapshotEntity {
                entity_id: local,
                kind: ReplicatedKind::Player,
                position: dest,
                velocity: [0.0, 0.0],
            }],
        ));
        let seeded =
            super::spawn_local_player_from_replica(&mut world, address, &replica).expect("seeded");
        assert!(
            (seeded[0] - dest[0]).abs() < 0.05,
            "must seed dest x={}, got {} (floor center {})",
            dest[0],
            seeded[0],
            floor_center
        );
        assert!((seeded[0] - floor_center).abs() > 0.5);
    }

    #[test]
    fn destination_ready_pose_matches_seeded_self_enter() {
        let mut fade = crate::map_fade::MapFade::default();
        fade.begin_out();
        fade.tick(0.300 + 0.01);
        fade.tick(0.075 + 0.01);
        assert!(fade.debug_phase() == "Hold");
        let ready = crate::map_fade::DestinationReady {
            epoch: 4,
            local_pose: [10.0, -2.3],
        };
        fade.notify_destination_ready(ready);
        fade.tick(0.0);
        assert_eq!(fade.debug_phase(), "FadeIn");
        assert_eq!(fade.destination_ready(), Some(ready));
    }

    #[test]
    fn membership_ready_false_stays_obscured() {
        let mut fade = crate::map_fade::MapFade::default();
        fade.begin_transition(
            crate::map_fade::TransitionKind::Membership,
            (1, 0, 0),
            (1, 1, 0),
            Some([-8.0, -3.0]),
        );
        fade.tick(0.200 + 0.01);
        fade.tick(0.050 + 1.0);
        assert_eq!(fade.debug_phase(), "Hold");
        assert!((fade.alpha() - 1.0).abs() < 1e-4);
        assert!(fade.membership_ready().is_none());
    }

    #[test]
    fn scene_quads_omit_remotes_when_caller_passes_empty() {
        use crate::interp::PresentationPose;
        use purgatory_protocol::WireEntityId;

        let world = World::dev_stage();
        let remotes = [PresentationPose {
            entity_id: WireEntityId {
                index: 2,
                generation: 1,
            },
            position: [4.0, -2.9],
        }];
        let with_remotes = super::scene_quads(&world, Some([-8.0, -3.0]), &remotes, 1.0, true);
        let without = super::scene_quads(&world, Some([-8.0, -3.0]), &[], 1.0, true);
        assert_eq!(with_remotes.len(), without.len() + 4);
    }

    #[test]
    fn frontend_idle_does_not_catch_up_simulation() {
        use super::{rebase_wall_clock, simulation_should_advance};
        use crate::lifecycle::ClientScreen;
        use std::time::Instant;

        let mut clock = SimulationClock::new();
        let t0 = Instant::now();
        let mut last = t0;
        let after_idle = t0 + Duration::from_secs(60);
        if !simulation_should_advance(ClientScreen::Connection) {
            rebase_wall_clock(&mut last, after_idle);
        }
        rebase_wall_clock(&mut last, after_idle);
        let first = after_idle + Duration::from_millis(16);
        let elapsed = first.saturating_duration_since(last);
        let update = clock.advance(elapsed);
        assert!(
            update.ticks_executed <= 1,
            "ticks {}",
            update.ticks_executed
        );
        assert_eq!(update.discarded, Duration::ZERO);
    }

    #[test]
    fn frozen_source_remotes_draw_during_visible_fade_out() {
        use crate::interp::{InterpolationBuffer, PresentationPose};
        use purgatory_protocol::WireEntityId;

        let frozen = super::FrozenPresentation {
            remotes: vec![PresentationPose {
                entity_id: WireEntityId {
                    index: 4,
                    generation: 1,
                },
                position: [2.0, -3.0],
            }],
            interactable_quads: vec![crate::renderer::DrawQuad::rect(
                [-18.0, -3.0],
                [0.8, 1.4],
                super::INTERACTABLE_BODY_COLOR,
            )],
            portal_quads: vec![crate::renderer::DrawQuad::triangle(
                [6.0, -2.9],
                [0.9, 1.4],
                super::PORTAL_COLOR,
            )],
            npc_quads: vec![crate::renderer::DrawQuad::rect(
                [3.0, -2.5],
                [0.7, 1.1],
                super::NPC_STATE_INDICATOR_COLOR,
            )],
        };
        let interp = InterpolationBuffer::new();
        let remotes = super::visible_remote_poses(true, Some(&frozen), false, &interp);
        assert_eq!(remotes.len(), 1, "source remote must remain during FadeOut");
        assert_eq!(remotes[0].position, [2.0, -3.0]);
        let interactables = super::visible_interactable_quads(
            true,
            Some(&frozen),
            false,
            &crate::replica::ReplicatedWorld::new(),
        );
        assert_eq!(interactables.len(), 1);
        let portals = super::visible_portal_quads(
            true,
            Some(&frozen),
            false,
            &crate::replica::ReplicatedWorld::new(),
        );
        assert_eq!(portals.len(), 1);
        let npcs = super::visible_npc_quads(true, Some(&frozen), false, || {
            panic!("live dest NPC path must not run during visible FadeOut")
        });
        assert_eq!(
            npcs.len(),
            1,
            "source NPC sprites must remain during FadeOut"
        );
    }

    #[test]
    fn dest_replicas_are_not_drawn_until_blackout_commit() {
        use crate::interp::InterpolationBuffer;

        let frozen = super::FrozenPresentation::default();
        let interp = InterpolationBuffer::new();
        let remotes = super::visible_remote_poses(false, Some(&frozen), false, &interp);
        assert!(
            remotes.is_empty(),
            "unaligned dest interp must not draw before commit"
        );
        let interactables = super::visible_interactable_quads(
            false,
            Some(&frozen),
            false,
            &crate::replica::ReplicatedWorld::new(),
        );
        assert!(interactables.is_empty());
        let npcs = super::visible_npc_quads(false, Some(&frozen), false, || {
            vec![crate::renderer::DrawQuad::rect(
                [0.0, 0.0],
                [1.0, 1.0],
                [1.0, 0.0, 0.0, 1.0],
            )]
        });
        assert!(
            npcs.is_empty(),
            "dest NPC sprites must stay hidden until maps_aligned"
        );
    }

    #[test]
    fn map_fade_out_defers_character_presentation_sync() {
        // Map transitions apply the destination replica during FadeOut. Channel
        // membership fades usually keep the same entities, so the leak only
        // shows on map travel. Defer CharacterPresentationSet rebuild until
        // blackout so destination social NPCs cannot appear mid-fade.
        assert!(!super::should_refresh_character_presentation(true));
        assert!(super::should_refresh_character_presentation(false));

        let mut fade = crate::map_fade::MapFade::default();
        fade.begin_transition(
            crate::map_fade::TransitionKind::Map,
            (1, 0, 0),
            (2, 0, 0),
            Some([-8.0, -3.0]),
        );
        fade.tick(crate::map_fade::MAP_FADE_OUT_SEC * 0.4);
        assert!(fade.holds_source_presentation());
        assert!(!super::should_refresh_character_presentation(
            fade.holds_source_presentation()
        ));
        fade.tick(crate::map_fade::MAP_FADE_OUT_SEC);
        assert!(fade.is_fully_black());
        assert!(!fade.holds_source_presentation());
        assert!(super::should_refresh_character_presentation(
            fade.holds_source_presentation()
        ));
    }

    #[test]
    fn membership_fade_keeps_source_until_fully_black() {
        let mut fade = crate::map_fade::MapFade::default();
        fade.begin_transition(
            crate::map_fade::TransitionKind::Membership,
            (1, 0, 0),
            (1, 1, 0),
            Some([-8.0, -3.0]),
        );
        fade.tick(crate::map_fade::MEMBERSHIP_FADE_OUT_SEC * 0.5);
        assert!(fade.holds_source_presentation());
        assert!(!fade.is_fully_black());
        fade.tick(crate::map_fade::MEMBERSHIP_FADE_OUT_SEC);
        assert!(fade.is_fully_black());
        assert!(!fade.holds_source_presentation());
        assert!(fade.allows_baseline_swap());
    }

    #[test]
    fn map_swap_is_blocked_while_fade_out_is_visible() {
        assert_eq!(
            super::map_transition_step(true, Some((1, 0, 0)), (2, 0, 0), false, false, true),
            super::MapTransitionStep::WaitFade
        );
        let mut fade = crate::map_fade::MapFade::default();
        fade.begin_transition(
            crate::map_fade::TransitionKind::Map,
            (1, 0, 0),
            (2, 0, 0),
            Some([-8.0, -3.0]),
        );
        fade.notify_destination_ready(crate::map_fade::DestinationReady {
            epoch: 9,
            local_pose: [10.0, -2.3],
        });
        fade.tick(crate::map_fade::MAP_FADE_OUT_SEC * 0.3);
        assert!(
            !fade.allows_baseline_swap(),
            "early DestinationReady must not swap geometry during visible FadeOut"
        );
        fade.tick(crate::map_fade::MAP_FADE_OUT_SEC);
        assert!(fade.is_fully_black());
        assert!(fade.allows_baseline_swap());
    }

    #[test]
    fn normal_focus_order_and_hit_testing_are_front_to_back() {
        let mut order = vec![
            super::NormalWindowKind::Inventory,
            super::NormalWindowKind::Equipment,
        ];
        super::reorder_normal_window(&mut order, super::NormalWindowKind::Inventory);
        assert_eq!(
            order,
            vec![
                super::NormalWindowKind::Equipment,
                super::NormalWindowKind::Inventory
            ]
        );
        assert_eq!(
            super::topmost_normal_window(&order, |kind| {
                matches!(
                    kind,
                    super::NormalWindowKind::Equipment | super::NormalWindowKind::Inventory
                )
            }),
            Some(super::NormalWindowKind::Inventory)
        );
    }

    #[test]
    fn escape_closes_all_visible_player_windows() {
        let order = vec![
            super::NormalWindowKind::Inventory,
            super::NormalWindowKind::Equipment,
            super::NormalWindowKind::Settings,
        ];
        assert_eq!(
            super::escape_close_target(false, false, &order, |kind| {
                matches!(
                    kind,
                    super::NormalWindowKind::Inventory | super::NormalWindowKind::Settings
                )
            }),
            super::EscapeCloseTarget::CloseAllWindows
        );
    }

    #[test]
    fn escape_opens_settings_when_no_player_window_is_visible() {
        let order = vec![
            super::NormalWindowKind::Inventory,
            super::NormalWindowKind::Settings,
        ];
        assert_eq!(
            super::escape_close_target(false, false, &order, |_| false),
            super::EscapeCloseTarget::OpenSettings
        );
    }

    #[test]
    fn escape_prefers_dismissible_modal_and_ignores_blocking_modal() {
        let order = vec![super::NormalWindowKind::Settings];
        assert_eq!(
            super::escape_close_target(true, true, &order, |_| true),
            super::EscapeCloseTarget::Modal
        );
        assert_eq!(
            super::escape_close_target(true, false, &order, |_| true),
            super::EscapeCloseTarget::None
        );
    }

    #[test]
    fn rendered_transition_frame_must_match_current_epoch_address_and_pose() {
        let frame = super::RenderedTransitionFrame {
            observer: (2, 1, 0),
            epoch: 9,
            local_pose: [10.0, -2.3],
            visuals_ready: true,
            camera_ready: true,
            local_character_ready: true,
        };
        assert!(frame.matches((2, 1, 0), 9, [10.02, -2.28]));
        assert!(!frame.matches((1, 1, 0), 9, [10.0, -2.3]));
        assert!(!frame.matches((2, 1, 0), 8, [10.0, -2.3]));
        assert!(!frame.matches((2, 1, 0), 9, [10.3, -2.3]));
    }

    #[test]
    fn map_transition_camera_sync_requires_destination_snap() {
        let bounds = purgatory_simulation::WorldBounds {
            min_x: -40.0,
            max_x: 40.0,
            min_y: -20.0,
            max_y: 20.0,
        };
        let local_pose = [14.0, -2.3];
        let snapped = super::Camera {
            position: super::clamp_camera_center(local_pose, 16.0, 9.0, bounds),
            viewport_width: 16.0,
            viewport_height: 9.0,
        };
        let stale = super::Camera {
            position: [0.0, 0.0],
            ..snapped
        };
        assert!(super::map_transition_camera_synced(
            snapped, bounds, local_pose
        ));
        assert!(!super::map_transition_camera_synced(
            stale, bounds, local_pose
        ));
    }

    #[test]
    fn pending_channel_change_clears_on_membership_or_timeout() {
        let started = Instant::now();
        let mut pending = Some((3u32, started));
        assert_eq!(
            super::poll_pending_channel_change(
                &mut pending,
                3,
                started,
                super::CHANNEL_CHANGE_PENDING_TIMEOUT,
            ),
            super::ChannelPendingOutcome::MatchedMembership
        );
        assert!(pending.is_none());

        pending = Some((2, started));
        assert_eq!(
            super::poll_pending_channel_change(
                &mut pending,
                0,
                started + Duration::from_secs(1),
                super::CHANNEL_CHANGE_PENDING_TIMEOUT,
            ),
            super::ChannelPendingOutcome::Unchanged
        );
        assert!(pending.is_some());

        assert_eq!(
            super::poll_pending_channel_change(
                &mut pending,
                0,
                started + super::CHANNEL_CHANGE_PENDING_TIMEOUT,
                super::CHANNEL_CHANGE_PENDING_TIMEOUT,
            ),
            super::ChannelPendingOutcome::TimedOut
        );
        assert!(pending.is_none());
    }

    #[test]
    fn skills_live_data_hides_punch_for_invalid_equipped_weapon() {
        let grants = [purgatory_common::ABILITY_BASIC_STRIKE];
        let invalid_weapon = ContentId::from_raw(99_999);
        let live = super::build_skills_live_data(
            &grants,
            Some(invalid_weapon),
            Some(0),
            Duration::from_millis(50),
        );
        assert!(
            live.entries.iter().all(|entry| entry.name != "Basic Punch"),
            "invalid weapon mapping must not advertise Punch"
        );
        assert!(live.entries.iter().any(|entry| {
            entry.source == SkillSourceKind::Equipment
                && entry.availability == "Unavailable"
                && entry.cooldown == "Blocked"
        }));
    }

    #[test]
    fn skills_live_data_uses_dash_prediction_only_for_active_cooldown() {
        let grants = [
            purgatory_common::ABILITY_BASIC_STRIKE,
            purgatory_common::ABILITY_MOVEMENT_DASH,
        ];
        let cooling =
            super::build_skills_live_data(&grants, None, Some(20), Duration::from_millis(50));
        let dash = cooling
            .entries
            .iter()
            .find(|entry| entry.name == "Dash")
            .expect("dash");
        assert_eq!(dash.availability, "On cooldown");
        assert!(dash.cooldown.contains('s'));
        assert!(!dash.cooldown.contains("Ready"));

        let idle = super::build_skills_live_data(&grants, None, Some(0), Duration::from_millis(50));
        let dash = idle
            .entries
            .iter()
            .find(|entry| entry.name == "Dash")
            .expect("dash");
        assert_eq!(dash.availability, "Learned");
        assert_eq!(dash.cooldown, "Unknown");
        let punch = idle
            .entries
            .iter()
            .find(|entry| entry.name == "Basic Punch")
            .expect("punch");
        assert_eq!(punch.availability, "Usable");
        assert_eq!(punch.cooldown, "—");
    }

    #[test]
    fn late_channel_membership_after_timeout_does_not_corrupt_newer_request() {
        let started = Instant::now();
        let mut pending = Some((2u32, started));
        assert_eq!(
            super::poll_pending_channel_change(
                &mut pending,
                0,
                started + super::CHANNEL_CHANGE_PENDING_TIMEOUT,
                super::CHANNEL_CHANGE_PENDING_TIMEOUT,
            ),
            super::ChannelPendingOutcome::TimedOut
        );
        pending = Some((4, Instant::now()));
        assert_eq!(
            super::poll_pending_channel_change(
                &mut pending,
                2,
                Instant::now(),
                super::CHANNEL_CHANGE_PENDING_TIMEOUT,
            ),
            super::ChannelPendingOutcome::Unchanged
        );
        assert_eq!(pending.map(|(channel, _)| channel), Some(4));
        assert_eq!(
            super::poll_pending_channel_change(
                &mut pending,
                4,
                Instant::now(),
                super::CHANNEL_CHANGE_PENDING_TIMEOUT,
            ),
            super::ChannelPendingOutcome::MatchedMembership
        );
    }
}

//! DEV attachment debug quads. Shape from attachment semantics; color from the
//! visual key selected by [`PresentationView`]. Side Headwear Crown uses the
//! compile-embedded Lab sprite instead of a Cap placeholder.

use purgatory_common::ContentId;
use purgatory_content::{AnchorPoint, BoneTarget, CoverageMode};
use purgatory_simulation::EquipmentSlot;
use purgatory_skeleton::{BoneTransform, ROOT};

use std::time::Instant;

use crate::renderer::{DrawQuad, MeshSplice, MeshVertex};
use crate::skeleton_debug::{character_placeholder_quad, scale_about_root};

use super::bone_map::BoneTargetMap;
use super::collection::CharacterPresentationEntry;
use super::compose::compose_attachment;
use super::draw_order::{
    BasePiece, PlannedKind, PresentationLayer, layer_for_attachment, plan_character_draw,
};
use super::resolve::BoundAttachment;
use super::smooth_arm::{self, SmoothSurface};
use super::state::Facing;
use super::state::PresentationView;
use super::weighted_mesh::{
    ArmEquipment, ArmMeshKind, ArmPrototypeMode, ArmPrototypeParams, ArmSkinMetrics, BRACER_LOCAL,
    FrontArmDraw, PAULDRON_LOCAL, SkinOptions, SkinnedArm, SkinnedSample, front_arm_draw_kind,
    near_arm_mesh, near_arm_segments, skin_reused,
};
use crate::asset_runtime::{AssetRuntime, ResolvedVisual};
use crate::character_assets::CharacterVisualPack;

/// Deterministic placeholder shape from slot / anchor / coverage / bone — not the visual-key string.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DebugShape {
    Cap,
    TorsoShell,
    LimbRect,
    HandRect,
    FootRect,
    Blade,
}

#[must_use]
pub fn debug_shape(
    slot: EquipmentSlot,
    anchor: AnchorPoint,
    coverage: CoverageMode,
    bone: BoneTarget,
) -> DebugShape {
    if coverage == CoverageMode::ReplaceBase {
        return DebugShape::TorsoShell;
    }
    match slot {
        EquipmentSlot::Weapon
            if matches!(anchor, AnchorPoint::GripFront | AnchorPoint::GripBack) =>
        {
            DebugShape::Blade
        }
        EquipmentSlot::Headwear => DebugShape::Cap,
        EquipmentSlot::Boots => DebugShape::FootRect,
        EquipmentSlot::Gloves => DebugShape::HandRect,
        EquipmentSlot::Bodywear
            if matches!(anchor, AnchorPoint::Chest) || bone == BoneTarget::Torso =>
        {
            DebugShape::TorsoShell
        }
        _ if matches!(anchor, AnchorPoint::FootFront | AnchorPoint::FootBack) => {
            DebugShape::FootRect
        }
        _ => DebugShape::LimbRect,
    }
}

#[must_use]
pub fn color_from_visual_key(key: &str) -> [f32; 4] {
    let mut h = 0x811c_9dc5u32;
    for byte in key.as_bytes() {
        h ^= u32::from(*byte);
        h = h.wrapping_mul(0x0100_0193);
    }
    let r = 0.28 + f32::from(h as u8) / 255.0 * 0.62;
    let g = 0.22 + f32::from((h >> 8) as u8) / 255.0 * 0.62;
    let b = 0.18 + f32::from((h >> 16) as u8) / 255.0 * 0.70;
    [r, g, b, 0.92]
}

/// Shared local/remote presentation draw, in [`plan_character_draw`] order.
/// `view` is the semantic Front/Back policy (overlay may force Back for 8F-B proof).
#[must_use]
pub fn presentation_debug_quads(
    bone_map: BoneTargetMap,
    entry: &CharacterPresentationEntry,
    preview_scale: f32,
    draw_body: bool,
    view: PresentationView,
) -> Vec<DrawQuad> {
    let Some((assets, visual_pack)) = load_presentation_assets() else {
        return Vec::new();
    };
    presentation_debug_quads_with_assets(
        bone_map,
        entry,
        &assets,
        &visual_pack,
        preview_scale,
        draw_body,
        view,
        0,
    )
}

/// Same as [`presentation_debug_quads`], with Headwear Side atlas cell `0..=3`.
#[must_use]
pub fn presentation_debug_quads_with_headwear(
    bone_map: BoneTargetMap,
    entry: &CharacterPresentationEntry,
    preview_scale: f32,
    draw_body: bool,
    view: PresentationView,
    headwear_cell: u8,
) -> Vec<DrawQuad> {
    let Some((assets, visual_pack)) = load_presentation_assets() else {
        return Vec::new();
    };
    presentation_debug_quads_with_assets(
        bone_map,
        entry,
        &assets,
        &visual_pack,
        preview_scale,
        draw_body,
        view,
        headwear_cell,
    )
}

pub(crate) fn load_presentation_assets() -> Option<(AssetRuntime, CharacterVisualPack)> {
    let mut assets = AssetRuntime::new();
    if crate::headwear_proof::register_assets(&mut assets).is_err() {
        return None;
    }
    let visual_pack = crate::character_assets::embedded_character_visual_pack(&mut assets).ok()?;
    if crate::practice_sword::register_assets(&mut assets).is_err() {
        return None;
    }
    Some((assets, visual_pack))
}

pub(crate) struct CharacterDraw {
    pub quads: Vec<DrawQuad>,
    pub mesh: Option<MeshSplice>,
    /// Additional slices in painter order, such as the far arm.
    pub extra_meshes: Vec<MeshSplice>,
    pub regions_requested: u32,
    pub regions_built: u32,
    pub rigid_regions: u32,
    pub smooth_regions: u32,
    pub weighted_regions: u32,
    pub draw_runs_upper_bound: u32,
    pub skin_us: u32,
    pub prepare_us: u32,
    pub mesh_skipped: bool,
    pub wireframe_skipped: bool,
    pub wireframe_sampled: bool,
    pub wireframe_shown: u32,
    pub wireframe_total: u32,
    pub mesh_vertices: u32,
    pub mesh_indices: u32,
    pub curve_us: u32,
    pub vertex_us: u32,
    pub correct_us: u32,
    pub shade_us: u32,
    pub metrics_us: u32,
    pub metrics: ArmSkinMetrics,
}

/// Append one character as its own mesh group. An empty mesh does not consume a group.
pub(crate) fn submit_character_draw(
    quads: &mut Vec<DrawQuad>,
    groups: &mut Vec<Vec<MeshSplice>>,
    draw: CharacterDraw,
) -> bool {
    let quad_base = quads.len();
    let mut group = Vec::new();
    if let Some(mut mesh) = draw.mesh {
        mesh.before_quad = mesh.before_quad.saturating_add(quad_base);
        group.push(mesh);
    }
    for mut mesh in draw.extra_meshes {
        mesh.before_quad = mesh.before_quad.saturating_add(quad_base);
        group.push(mesh);
    }
    let submitted = !group.is_empty();
    if submitted {
        groups.push(group);
    }
    quads.extend(draw.quads);
    submitted
}

#[allow(clippy::too_many_arguments)]
pub fn presentation_debug_quads_with_assets(
    bone_map: BoneTargetMap,
    entry: &CharacterPresentationEntry,
    assets: &AssetRuntime,
    visual_pack: &CharacterVisualPack,
    preview_scale: f32,
    draw_body: bool,
    view: PresentationView,
    headwear_cell: u8,
) -> Vec<DrawQuad> {
    presentation_draw_with_assets(
        bone_map,
        entry,
        assets,
        visual_pack,
        preview_scale,
        draw_body,
        view,
        headwear_cell,
        // Base-pack / equipment debug quads — not Master V1 (requires its own assets).
        ArmPrototypeParams {
            full_body: super::full_body::FullBodyAppearance::Legacy,
            ..ArmPrototypeParams::default()
        },
    )
    .quads
}

/// Official body for every gameplay character, humanoid NPC, and frontend preview.
///
/// Development Master V1 paints this entry's own resolved equipment. Rigid
/// attachments with a registered visual follow their authored bone anchor.
/// A visual key with no registered artwork is omitted and reported once.
/// This draw does not copy another character's equipment.
#[allow(clippy::too_many_arguments)]
pub(crate) fn presentation_production_draw(
    bone_map: BoneTargetMap,
    entry: &CharacterPresentationEntry,
    assets: &AssetRuntime,
    visual_pack: &CharacterVisualPack,
    preview_scale: f32,
    draw_body: bool,
    view: PresentationView,
    headwear_cell: u8,
) -> CharacterDraw {
    presentation_draw_with_assets(
        bone_map,
        entry,
        assets,
        visual_pack,
        preview_scale,
        draw_body,
        view,
        headwear_cell,
        ArmPrototypeParams::default(),
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn presentation_draw_with_assets(
    bone_map: BoneTargetMap,
    entry: &CharacterPresentationEntry,
    assets: &AssetRuntime,
    visual_pack: &CharacterVisualPack,
    preview_scale: f32,
    draw_body: bool,
    view: PresentationView,
    headwear_cell: u8,
    params: ArmPrototypeParams,
) -> CharacterDraw {
    presentation_draw_with_assets_calib(
        bone_map,
        entry,
        assets,
        visual_pack,
        preview_scale,
        draw_body,
        view,
        headwear_cell,
        params,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn presentation_draw_with_assets_calib(
    bone_map: BoneTargetMap,
    entry: &CharacterPresentationEntry,
    assets: &AssetRuntime,
    visual_pack: &CharacterVisualPack,
    preview_scale: f32,
    draw_body: bool,
    view: PresentationView,
    headwear_cell: u8,
    params: ArmPrototypeParams,
    calib: Option<&super::attachment_calib::AttachmentCalibSnapshot>,
) -> CharacterDraw {
    let started = Instant::now();
    if !draw_body {
        return empty_draw(started, 0);
    }
    let prepared = entry.prepared();
    let owned = overridden_world(entry, params);
    let world = owned.as_ref().unwrap_or(prepared.world);
    if params.full_body != super::full_body::FullBodyAppearance::Legacy {
        let Some(mut full) = super::full_body::draw_with_calib(
            assets,
            world,
            preview_scale,
            entry.state().facing,
            params.full_body,
            calib,
        ) else {
            return empty_draw(started, 0);
        };
        if params.isolate_limb {
            isolate_full_body_limb(&mut full, assets, params.full_body, params.limb_target);
        }
        if params.landmarks || params.connection_boundaries {
            full.quads.extend(full_body_connection_markers(
                world,
                preview_scale,
                entry.state().facing,
                params.limb_target,
                params.landmarks,
                params.connection_boundaries,
            ));
        }
        if let Some(calib) = calib.filter(|c| c.enabled) {
            full.quads.extend(super::attachment_calib::calib_markers(
                world,
                preview_scale,
                entry.state().facing,
                calib.resolve(calib.selected),
            ));
        }
        let mut wireframe_skipped = false;
        let mut wireframe_sampled = false;
        let mut wireframe_shown = 0u32;
        let mut wireframe_total = 0u32;
        if params.wireframe {
            let room = params.quad_budget.saturating_sub(full.quads.len());
            let (wire_quads, total, sampled) = mesh_wireframe_quads(&full.meshes, room);
            wireframe_total = total;
            wireframe_shown = wire_quads.len() as u32;
            wireframe_sampled = sampled;
            wireframe_skipped = wire_quads.is_empty();
            full.quads.extend(wire_quads);
        }
        if params.full_body == super::full_body::FullBodyAppearance::MasterV1
            && !params.isolate_limb
        {
            append_master_v1_equipment(
                &mut full,
                entry,
                assets,
                world,
                preview_scale,
                view,
                headwear_cell,
            );
        }
        let mut meshes = full.meshes.into_iter();
        let mesh = meshes.next();
        return CharacterDraw {
            quads: full.quads,
            mesh,
            extra_meshes: meshes.collect(),
            regions_requested: full.smooth_regions + full.rigid_regions,
            regions_built: full.smooth_regions + full.rigid_regions,
            rigid_regions: full.rigid_regions,
            smooth_regions: full.smooth_regions,
            weighted_regions: 0,
            draw_runs_upper_bound: full.draw_runs_upper_bound,
            skin_us: full.deform_us,
            prepare_us: full.prepare_us,
            mesh_skipped: false,
            wireframe_skipped,
            wireframe_sampled,
            wireframe_shown,
            wireframe_total,
            mesh_vertices: full.vertices,
            mesh_indices: full.indices,
            curve_us: 0,
            vertex_us: full.deform_us,
            correct_us: 0,
            shade_us: 0,
            metrics_us: 0,
            metrics: ArmSkinMetrics::default(),
        };
    }
    let extras = if params.mode == ArmPrototypeMode::Weighted {
        prototype_attachments(bone_map, params.equipment)
    } else {
        Vec::new()
    };
    let mut bound = entry.bound().to_vec();
    bound.extend(extras);
    let plan = plan_character_draw(entry.hidden_base(), &bound, view);
    let upper_visible = plan
        .iter()
        .any(|kind| matches!(kind, PlannedKind::Base(BasePiece::UpperArmFront)));
    let lower_visible = plan
        .iter()
        .any(|kind| matches!(kind, PlannedKind::Base(BasePiece::LowerArmFront)));
    let mut arm_draw = front_arm_draw_kind(
        upper_visible,
        lower_visible,
        params.mode,
        params.diagnostic.is_some(),
    );
    let mut skin_us = 0;
    let mut skinned: Option<SkinnedArm> = None;
    let mut mesh_index_source: Vec<u16> = Vec::new();
    let mut smooth_edges: Option<&'static [(u16, u16)]> = None;
    let mut landmark_vertices = [0usize; 3];
    let mut far_skinned: Option<SkinnedArm> = None;
    let mut smooth_surface = None;
    if arm_draw == FrontArmDraw::WeightedMesh {
        let skin_started = Instant::now();
        let facing_left = entry.state().facing == Facing::Left;
        match params.mesh {
            ArmMeshKind::Smooth => {
                let surface = if params.equipment.uses_sleeve() {
                    SmoothSurface::Sleeve
                } else {
                    SmoothSurface::Skin
                };
                smooth_surface = Some(surface);
                let mut samples = Vec::new();
                let mut far_samples = Vec::new();
                skinned = smooth_arm::skin_smooth(
                    surface,
                    world,
                    preview_scale,
                    facing_left,
                    params.pose_shading,
                    params.validate_geometry,
                    &mut samples,
                );
                mesh_index_source = smooth_arm::smooth_indices(surface).to_vec();
                smooth_edges = Some(smooth_arm::smooth_edges(surface));
                landmark_vertices = smooth_arm::smooth_landmark_indices(surface);
                far_skinned = smooth_arm::skin_far(
                    surface,
                    world,
                    preview_scale,
                    facing_left,
                    params.pose_shading,
                    params.validate_geometry,
                    &mut far_samples,
                );
            }
            ArmMeshKind::Diagnostic => {
                skinned = skin_reused(
                    near_arm_mesh(),
                    world,
                    preview_scale,
                    facing_left,
                    SkinOptions {
                        correction: params.correction,
                        pose_shading: params.pose_shading,
                    },
                );
                mesh_index_source = near_arm_mesh().indices().to_vec();
                let layout = super::weighted_mesh::arm_joint_indices();
                landmark_vertices = [
                    layout[super::weighted_mesh::ARM_ROW_SHOULDER],
                    layout[super::weighted_mesh::ARM_ROW_ELBOW],
                    layout[super::weighted_mesh::ARM_ROW_WRIST],
                ];
            }
        }
        skin_us = elapsed_us(skin_started);
        if skinned.is_none() {
            arm_draw = FrontArmDraw::Rigid;
        }
    }
    let mut quads = Vec::with_capacity(plan.len());
    let mut mesh_at = None;
    let mut far_at = None;
    for kind in plan {
        match kind {
            PlannedKind::Base(piece)
                if far_skinned.is_some()
                    && matches!(piece, BasePiece::UpperArmBack | BasePiece::LowerArmBack) =>
            {
                if piece == BasePiece::UpperArmBack {
                    far_at = Some(quads.len());
                }
            }
            PlannedKind::Base(piece)
                if arm_draw == FrontArmDraw::WeightedMesh
                    && matches!(piece, BasePiece::UpperArmFront | BasePiece::LowerArmFront) =>
            {
                if piece == BasePiece::UpperArmFront {
                    mesh_at = Some(quads.len());
                }
            }
            PlannedKind::Base(piece)
                if arm_draw == FrontArmDraw::DiagnosticSegments
                    && matches!(piece, BasePiece::UpperArmFront | BasePiece::LowerArmFront) =>
            {
                if let Some(quad) = diagnostic_arm_quad(world, preview_scale, piece, params) {
                    quads.push(mirrored_quad(quad, entry, world, view));
                }
            }
            PlannedKind::Base(piece) => {
                let bone = bone_map.bone(piece.hide_target());
                let quad = if view == PresentationView::Side {
                    textured_base_quad(visual_pack, world, preview_scale, piece, bone).or_else(
                        || {
                            if piece.torso_far() {
                                None
                            } else {
                                character_placeholder_quad(world, preview_scale, bone, false)
                            }
                        },
                    )
                } else {
                    character_placeholder_quad(world, preview_scale, bone, piece.torso_far())
                };
                if let Some(quad) = quad {
                    quads.push(mirrored_quad(quad, entry, world, view));
                }
            }
            PlannedKind::Attachment(i) => {
                let Some(bound_attachment) = bound.get(i) else {
                    continue;
                };
                let quad = prototype_equipment_quad(assets, bound_attachment, world, preview_scale)
                    .or_else(|| {
                        attachment_debug_quad(
                            assets,
                            bound_attachment,
                            world,
                            preview_scale,
                            view,
                            if headwear_cell == 0 {
                                None
                            } else {
                                crate::headwear_proof::VISUAL_KEYS
                                    .get(usize::from(headwear_cell))
                                    .copied()
                            },
                        )
                    });
                if let Some(quad) = quad {
                    quads.push(if entry.state().facing == Facing::Left {
                        let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
                        quad.mirror_x_about(root)
                    } else {
                        quad
                    });
                }
            }
        }
    }
    let mut mesh = None;
    let mut extra_meshes = Vec::new();
    let mut mesh_vertices = 0;
    let mut mesh_indices = 0;
    let mut wireframe_skipped = false;
    let mut wireframe_sampled = false;
    let mut wireframe_shown = 0u32;
    let mut wireframe_total = 0u32;
    let mut curve_us = 0;
    let mut vertex_us = 0;
    let mut correct_us = 0;
    let mut shade_us = 0;
    let mut metrics_us = 0;
    let mut metrics = ArmSkinMetrics::default();
    if let (Some(at), Some(skinned_arm), Some(texture)) = (mesh_at, skinned, params.diagnostic) {
        let samples = &skinned_arm.samples;
        curve_us = skinned_arm.curve_us;
        vertex_us = skinned_arm.vertex_us;
        correct_us = skinned_arm.correct_us;
        shade_us = skinned_arm.shade_us;
        metrics_us = skinned_arm.metrics_us;
        metrics = skinned_arm.metrics;
        let indices = mesh_index_source;
        mesh_vertices = samples.len() as u32;
        mesh_indices = indices.len() as u32;
        if params.landmarks {
            push_landmarks(
                &mut quads,
                world,
                samples,
                landmark_vertices,
                preview_scale,
                entry.state().facing == Facing::Left,
                params.quad_budget,
            );
        }
        if params.wireframe {
            let owned;
            let edges: &[(u16, u16)] = if let Some(edges) = smooth_edges {
                edges
            } else {
                owned = indexed_edges(&indices);
                &owned
            };
            let room = params.quad_budget.saturating_sub(quads.len());
            wireframe_total = edges.len() as u32;
            let (drawn, sampled) = wireframe_edges(edges, room);
            wireframe_sampled = sampled;
            wireframe_shown = drawn.len() as u32;
            if drawn.is_empty() {
                wireframe_skipped = true;
            } else {
                let overlay = wireframe_quads(samples, &drawn);
                quads.splice(at..at, overlay);
            }
        }
        mesh = Some(MeshSplice {
            before_quad: at,
            texture,
            vertices: samples
                .iter()
                .map(|sample| MeshVertex {
                    position: sample.position,
                    color: sample.color,
                    uv: sample.uv,
                })
                .collect(),
            indices,
        });
        if let (Some(at), Some(far)) = (far_at, far_skinned.as_ref()) {
            extra_meshes.push(MeshSplice {
                before_quad: at,
                texture,
                vertices: far
                    .samples
                    .iter()
                    .map(|sample| MeshVertex {
                        position: sample.position,
                        color: sample.color,
                        uv: sample.uv,
                    })
                    .collect(),
                indices: smooth_arm::smooth_indices(
                    smooth_surface.unwrap_or(smooth_arm::SmoothSurface::Skin),
                )
                .to_vec(),
            });
        }
    }
    let mesh_skipped = arm_draw == FrontArmDraw::WeightedMesh && mesh.is_none();
    let regions_requested = match (arm_draw, params.mesh) {
        (FrontArmDraw::WeightedMesh, ArmMeshKind::Smooth) => 2,
        (FrontArmDraw::WeightedMesh, _) => 1,
        _ => 0,
    };
    let regions_built = u32::from(mesh.is_some()) + extra_meshes.len() as u32;
    let rigid_regions = quads.len() as u32;
    let smooth_regions =
        u32::from(arm_draw == FrontArmDraw::WeightedMesh && params.mesh == ArmMeshKind::Smooth);
    let weighted_regions =
        u32::from(arm_draw == FrontArmDraw::WeightedMesh && params.mesh == ArmMeshKind::Diagnostic);
    let draw_runs_upper_bound =
        rigid_regions + u32::from(mesh.is_some()) + extra_meshes.len() as u32;
    let prepare_us = elapsed_us(started).saturating_sub(skin_us);
    CharacterDraw {
        quads,
        mesh,
        extra_meshes,
        regions_requested,
        regions_built,
        rigid_regions,
        smooth_regions,
        weighted_regions,
        draw_runs_upper_bound,
        skin_us: skin_us.saturating_sub(correct_us.saturating_add(shade_us)),
        prepare_us,
        mesh_skipped,
        wireframe_skipped,
        wireframe_sampled,
        wireframe_shown,
        wireframe_total,
        mesh_vertices,
        mesh_indices,
        curve_us,
        vertex_us,
        correct_us,
        shade_us,
        metrics_us,
        metrics,
    }
}

fn empty_draw(started: Instant, skin_us: u32) -> CharacterDraw {
    CharacterDraw {
        quads: Vec::new(),
        mesh: None,
        extra_meshes: Vec::new(),
        regions_requested: 0,
        regions_built: 0,
        rigid_regions: 0,
        smooth_regions: 0,
        weighted_regions: 0,
        draw_runs_upper_bound: 0,
        skin_us,
        prepare_us: elapsed_us(started).saturating_sub(skin_us),
        mesh_skipped: false,
        wireframe_skipped: false,
        wireframe_sampled: false,
        wireframe_shown: 0,
        wireframe_total: 0,
        mesh_vertices: 0,
        mesh_indices: 0,
        curve_us: 0,
        vertex_us: 0,
        correct_us: 0,
        shade_us: 0,
        metrics_us: 0,
        metrics: ArmSkinMetrics::default(),
    }
}

fn push_landmarks(
    quads: &mut Vec<DrawQuad>,
    world: &purgatory_skeleton::WorldPose,
    samples: &[SkinnedSample],
    landmarks: [usize; 3],
    preview_scale: f32,
    facing_left: bool,
    quad_budget: usize,
) {
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world
        .get(ROOT)
        .map(|bone| bone.translation)
        .unwrap_or([0.0, 0.0]);
    let present = |point: [f32; 2]| {
        let mut presented = scale_about_root(point, root, scale);
        if facing_left {
            presented[0] = root[0] * 2.0 - presented[0];
        }
        presented
    };
    let size = 0.03 * scale;
    let markers = [
        (
            present(
                world
                    .get(purgatory_skeleton::UPPER_ARM_FRONT)
                    .map(|bone| bone.translation)
                    .unwrap_or([0.0, 0.0]),
            ),
            [0.9, 0.15, 0.15, 1.0],
        ),
        (
            present(
                world
                    .get(purgatory_skeleton::LOWER_ARM_FRONT)
                    .map(|bone| bone.translation)
                    .unwrap_or([0.0, 0.0]),
            ),
            [0.95, 0.8, 0.1, 1.0],
        ),
        (
            present(
                world
                    .get(purgatory_skeleton::HAND_FRONT)
                    .map(|bone| bone.translation)
                    .unwrap_or([0.0, 0.0]),
            ),
            [0.2, 0.35, 0.95, 1.0],
        ),
        (
            samples
                .get(landmarks[0])
                .map(|sample| sample.position)
                .unwrap_or([0.0, 0.0]),
            [0.95, 0.95, 0.95, 1.0],
        ),
        (
            samples
                .get(landmarks[2])
                .map(|sample| sample.position)
                .unwrap_or([0.0, 0.0]),
            [0.2, 0.85, 0.35, 1.0],
        ),
    ];
    for (center, color) in markers {
        if quads.len() >= quad_budget {
            break;
        }
        quads.push(DrawQuad::rect(center, [size, size], color));
    }
}

fn elapsed_us(started: Instant) -> u32 {
    u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
}

fn mirrored_quad(
    quad: DrawQuad,
    entry: &CharacterPresentationEntry,
    world: &purgatory_skeleton::WorldPose,
    view: PresentationView,
) -> DrawQuad {
    if view == PresentationView::Side {
        mirror_for_facing(quad, entry.state().facing, world)
    } else {
        quad
    }
}

fn isolate_full_body_limb(
    full: &mut super::full_body::FullBodyDraw,
    assets: &AssetRuntime,
    appearance: super::full_body::FullBodyAppearance,
    limb: super::weighted_mesh::LimbTarget,
) {
    let texture = if appearance == super::full_body::FullBodyAppearance::MasterV1 {
        super::master_v1::texture(assets, super::master_v1::limb_asset_id(limb))
    } else {
        let layer = super::full_body::FullBodyLayer::for_limb(limb);
        super::full_body::texture(assets, layer.asset_id(appearance))
    };
    full.meshes.retain(|mesh| Some(mesh.texture) == texture);
    if let Some(mesh) = full.meshes.first_mut() {
        // The isolated mesh is now drawn without any of the original rigid quads.
        mesh.before_quad = 0;
        full.vertices = mesh.vertices.len() as u32;
        full.indices = mesh.indices.len() as u32;
    }
    full.smooth_regions = full.meshes.len() as u32;
    full.quads.clear();
    full.rigid_regions = 0;
    full.draw_runs_upper_bound = full.meshes.len() as u32;
}

fn full_body_connection_markers(
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
    facing: Facing,
    limb: super::weighted_mesh::LimbTarget,
    landmarks: bool,
    boundaries: bool,
) -> Vec<DrawQuad> {
    use super::full_body::connect;
    use purgatory_skeleton::{
        FOOT_BACK, FOOT_FRONT, HAND_BACK, HAND_FRONT, LOWER_ARM_BACK, LOWER_ARM_FRONT,
        LOWER_LEG_BACK, LOWER_LEG_FRONT, ROOT, UPPER_ARM_BACK, UPPER_ARM_FRONT, UPPER_LEG_BACK,
        UPPER_LEG_FRONT,
    };
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
    let ppu = 600.0_f32;
    // Tip pivot + painted cuff lip (art px) + measured opaque width at the lip.
    // Hands also carry a local bind rotation so the wrist axis follows the forearm.
    let (bones, tip_pivot, cuff_lip, tip_width_px, local_rot) = match limb {
        super::weighted_mesh::LimbTarget::NearArm => (
            [UPPER_ARM_FRONT, LOWER_ARM_FRONT, HAND_FRONT],
            connect::HAND_NEAR,
            // Left wrist stump lip (outside the inset pivot) for displacement viz.
            [8.0_f32, 43.0],
            connect::HAND_NEAR_WIDTH_PX,
            connect::HAND_NEAR_LOCAL_ROT,
        ),
        super::weighted_mesh::LimbTarget::FarArm => (
            [UPPER_ARM_BACK, LOWER_ARM_BACK, HAND_BACK],
            connect::HAND_FAR,
            [8.0, 45.0],
            connect::HAND_FAR_WIDTH_PX,
            connect::HAND_FAR_LOCAL_ROT,
        ),
        super::weighted_mesh::LimbTarget::NearLeg => (
            [UPPER_LEG_FRONT, LOWER_LEG_FRONT, FOOT_FRONT],
            connect::FOOT_NEAR,
            [40.0, 6.0],
            connect::FOOT_NEAR_WIDTH_PX,
            0.0,
        ),
        super::weighted_mesh::LimbTarget::FarLeg => (
            [UPPER_LEG_BACK, LOWER_LEG_BACK, FOOT_BACK],
            connect::FOOT_FAR,
            [39.0, 6.0],
            connect::FOOT_FAR_WIDTH_PX,
            0.0,
        ),
    };
    let joint_color = [0.2, 0.85, 1.0, 0.95];
    let authored_color = [1.0, 0.85, 0.2, 0.95];
    let boundary_color = [1.0, 0.35, 0.75, 0.70];
    let overlap_color = [0.35, 1.0, 0.45, 0.75];
    let mut quads = Vec::new();

    let mirror = |p: [f32; 2]| -> [f32; 2] {
        if facing == Facing::Left {
            [root[0] * 2.0 - p[0], p[1]]
        } else {
            p
        }
    };

    // Rigid-art pixel → world, matching `full_body::push_rigid` local axes:
    // +X right in texture, +Y toward texture top (pivot_y - py), plus local bind rot.
    let art_to_world =
        |xf: &purgatory_skeleton::BoneTransform, pivot: [f32; 2], px: [f32; 2], extra_rot: f32| {
            let local = [
                (px[0] - pivot[0]) / ppu * scale,
                (pivot[1] - px[1]) / ppu * scale,
            ];
            let rot = xf.rotation + extra_rot;
            let (s, c) = rot.sin_cos();
            let rotated = [local[0] * c - local[1] * s, local[0] * s + local[1] * c];
            let bone = scale_about_root(xf.translation, root, scale);
            mirror([bone[0] + rotated[0], bone[1] + rotated[1]])
        };

    // 1) Skeletal joint positions + local orientation (renderer bones).
    for bone in bones {
        let Some(xf) = world.get(bone) else {
            continue;
        };
        let center = mirror(scale_about_root(xf.translation, root, scale));
        if landmarks {
            quads.push(DrawQuad::rect(
                center,
                [0.022 * scale, 0.022 * scale],
                joint_color,
            ));
        }
        if boundaries {
            let angle = if facing == Facing::Left {
                std::f32::consts::PI - xf.rotation
            } else {
                xf.rotation
            };
            quads.push(DrawQuad::oriented(
                center,
                [0.045 * scale, 0.006 * scale],
                [0.0, 0.0],
                angle,
                [joint_color[0], joint_color[1], joint_color[2], 0.85],
            ));
        }
    }

    let tip_bone = bones[2];
    let Some(xf) = world.get(tip_bone) else {
        return quads;
    };
    let joint = mirror(scale_about_root(xf.translation, root, scale));
    // 2) Transformed authored cuff landmark (lip pixel through the same rigid xform).
    let lip_world = art_to_world(&xf, tip_pivot, cuff_lip, local_rot);
    if landmarks {
        quads.push(DrawQuad::rect(
            lip_world,
            [0.016 * scale, 0.016 * scale],
            authored_color,
        ));
    }

    let angle = if facing == Facing::Left {
        std::f32::consts::PI - (xf.rotation + local_rot)
    } else {
        xf.rotation + local_rot
    };
    if boundaries {
        // 3) Measured opaque connection width at the cuff lip, bone-oriented.
        let width_wu = (tip_width_px / ppu) * scale;
        quads.push(DrawQuad::oriented(
            lip_world,
            [width_wu, 0.010 * scale],
            [0.0, 0.0],
            angle + std::f32::consts::FRAC_PI_2,
            boundary_color,
        ));
        // 4) Intended overlap along the tip tangent (chain covers this span).
        let overlap = connect::TIP_OVERLAP_WU * scale;
        quads.push(DrawQuad::oriented(
            joint,
            [overlap, 0.008 * scale],
            [0.0, 0.0],
            angle,
            overlap_color,
        ));
    }

    // 5) Measured displacement: skeletal tip joint → transformed cuff landmark.
    if landmarks {
        let dx = lip_world[0] - joint[0];
        let dy = lip_world[1] - joint[1];
        let dist = dx.hypot(dy);
        if dist > 1.0e-5 {
            quads.push(DrawQuad::oriented(
                [
                    (joint[0] + lip_world[0]) * 0.5,
                    (joint[1] + lip_world[1]) * 0.5,
                ],
                [dist, 0.005 * scale],
                [0.0, 0.0],
                dy.atan2(dx),
                [1.0, 0.55, 0.15, 0.9],
            ));
        }
    }
    quads
}

fn overridden_world(
    entry: &CharacterPresentationEntry,
    params: ArmPrototypeParams,
) -> Option<purgatory_skeleton::WorldPose> {
    let joint = params.forearm_radians.or_else(|| params.elbow.radians());
    if joint.is_none() && params.hand_wander.is_none() && !params.depth_sample {
        return None;
    }
    let def = purgatory_skeleton::humanoid_v0();
    let mut local = entry.prepared().local.clone();
    super::weighted_mesh::apply_limb_diagnostic(
        &mut local,
        params.limb_target,
        joint,
        params.hand_wander,
    );
    if params.depth_sample {
        let mut depth = purgatory_animation::DepthPose::zeros(def.bone_count());
        depth.set(purgatory_skeleton::UPPER_ARM_FRONT, 60.0_f32.to_radians());
        let _ = purgatory_animation::apply_depth_projection(def, &depth, &mut local);
    }
    let mut world = purgatory_skeleton::WorldPose::new(def);
    evaluate_pose(def, &local, &mut world);
    Some(world)
}

fn evaluate_pose(
    def: &purgatory_skeleton::SkeletonDef,
    local: &purgatory_skeleton::LocalPose,
    world: &mut purgatory_skeleton::WorldPose,
) {
    let _ = purgatory_skeleton::evaluate(def, local, world);
}

fn diagnostic_arm_quad(
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
    piece: BasePiece,
    params: ArmPrototypeParams,
) -> Option<DrawQuad> {
    let texture = params.diagnostic?;
    let segment = match piece {
        BasePiece::UpperArmFront => near_arm_segments()[0],
        BasePiece::LowerArmFront => near_arm_segments()[1],
        _ => return None,
    };
    let xf = world.get(segment.bone)?;
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
    let corners = segment
        .local_corners
        .map(|corner| [corner[0] * scale, corner[1] * scale]);
    Some(DrawQuad::textured_sprite(
        texture,
        scale_about_root(xf.translation, root, scale),
        corners,
        segment.uvs,
        xf.rotation,
    ))
}

fn indexed_edges(indices: &[u16]) -> Vec<(u16, u16)> {
    let mut edges = std::collections::BTreeSet::new();
    for triangle in indices.chunks(3) {
        if triangle.len() < 3 {
            continue;
        }
        for pair in [(0, 1), (1, 2), (2, 0)] {
            let mut edge = (triangle[pair.0], triangle[pair.1]);
            if edge.0 > edge.1 {
                std::mem::swap(&mut edge.0, &mut edge.1);
            }
            edges.insert(edge);
        }
    }
    edges.into_iter().collect()
}

/// Edges that fit in `room` quads. The second flag is true when the result is a sample.
fn wireframe_edges(edges: &[(u16, u16)], room: usize) -> (Vec<(u16, u16)>, bool) {
    if edges.is_empty() || room == 0 {
        return (Vec::new(), false);
    }
    if edges.len() <= room {
        return (edges.to_vec(), false);
    }
    let stride = edges.len().div_ceil(room).max(1);
    let drawn: Vec<(u16, u16)> = edges.iter().step_by(stride).copied().take(room).collect();
    (drawn, true)
}

fn wireframe_quads(samples: &[SkinnedSample], edges: &[(u16, u16)]) -> Vec<DrawQuad> {
    let mut quads = Vec::with_capacity(edges.len());
    for &(a, b) in edges {
        let Some(from) = samples.get(usize::from(a)) else {
            continue;
        };
        let Some(to) = samples.get(usize::from(b)) else {
            continue;
        };
        let dx = to.position[0] - from.position[0];
        let dy = to.position[1] - from.position[1];
        let len = dx.hypot(dy);
        if len <= f32::EPSILON {
            continue;
        }
        quads.push(DrawQuad::oriented(
            [
                (from.position[0] + to.position[0]) * 0.5,
                (from.position[1] + to.position[1]) * 0.5,
            ],
            [len, 0.008],
            [0.0, 0.0],
            dy.atan2(dx),
            [0.05, 1.0, 0.35, 1.0],
        ));
    }
    quads
}

fn mesh_wireframe_quads(meshes: &[MeshSplice], room: usize) -> (Vec<DrawQuad>, u32, bool) {
    let segments: Vec<([f32; 2], [f32; 2])> = meshes
        .iter()
        .flat_map(|mesh| {
            indexed_edges(&mesh.indices)
                .into_iter()
                .filter_map(|(a, b)| {
                    Some((
                        mesh.vertices.get(usize::from(a))?.position,
                        mesh.vertices.get(usize::from(b))?.position,
                    ))
                })
        })
        .collect();
    let total = segments.len() as u32;
    if room == 0 || segments.is_empty() {
        return (Vec::new(), total, false);
    }
    let sampled = segments.len() > room;
    let stride = segments.len().div_ceil(room).max(1);
    let quads = segments
        .iter()
        .step_by(stride)
        .take(room)
        .filter_map(|(from, to)| {
            let dx = to[0] - from[0];
            let dy = to[1] - from[1];
            let len = dx.hypot(dy);
            (len > f32::EPSILON).then(|| {
                DrawQuad::oriented(
                    [(from[0] + to[0]) * 0.5, (from[1] + to[1]) * 0.5],
                    [len, 0.008],
                    [0.0, 0.0],
                    dy.atan2(dx),
                    [0.05, 1.0, 0.35, 1.0],
                )
            })
        })
        .collect();
    (quads, total, sampled)
}

fn textured_base_quad(
    visual_pack: &CharacterVisualPack,
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
    piece: BasePiece,
    bone: purgatory_skeleton::BoneIndex,
) -> Option<DrawQuad> {
    let key = match piece {
        BasePiece::UpperArmBack => "character.base.dev_01.upper_arm_back.side",
        BasePiece::LowerArmBack => "character.base.dev_01.lower_arm_back.side",
        BasePiece::HandBack => "character.base.dev_01.hand_back.side",
        BasePiece::UpperLegBack => "character.base.dev_01.upper_leg_back.side",
        BasePiece::LowerLegBack => "character.base.dev_01.lower_leg_back.side",
        BasePiece::FootBack => "character.base.dev_01.foot_back.side",
        BasePiece::TorsoNear => "character.base.dev_01.torso.side",
        BasePiece::UpperLegFront => "character.base.dev_01.upper_leg_front.side",
        BasePiece::LowerLegFront => "character.base.dev_01.lower_leg_front.side",
        BasePiece::FootFront => "character.base.dev_01.foot_front.side",
        BasePiece::Head => "character.base.dev_01.head.side",
        BasePiece::UpperArmFront => "character.base.dev_01.upper_arm_front.side",
        BasePiece::LowerArmFront => "character.base.dev_01.lower_arm_front.side",
        BasePiece::HandFront => "character.base.dev_01.hand_front.side",
        BasePiece::TorsoFar => return None,
    };
    let visual = *visual_pack.visual(key)?;
    let xf = world.get(bone)?;
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
    let pivot = scale_about_root(xf.translation, root, scale);
    let quad = DrawQuad::textured_sprite(
        visual.texture,
        pivot,
        sprite_local_corners(visual, scale),
        visual.uv,
        xf.rotation,
    );
    Some(quad)
}

#[must_use]
fn mirror_for_facing(
    quad: DrawQuad,
    facing: Facing,
    world: &purgatory_skeleton::WorldPose,
) -> DrawQuad {
    if facing == Facing::Left {
        let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
        quad.mirror_x_about(root)
    } else {
        quad
    }
}

fn sprite_local_corners(visual: ResolvedVisual, scale: f32) -> [[f32; 2]; 4] {
    let [width, height] = visual.dimensions_px;
    let ppu = visual.pixels_per_unit;
    let [pivot_x, pivot_y] = visual.pivot_px;
    let sx = scale / ppu;
    [
        [-pivot_x * sx, (pivot_y - height as f32) * sx],
        [
            (width as f32 - pivot_x) * sx,
            (pivot_y - height as f32) * sx,
        ],
        [(width as f32 - pivot_x) * sx, pivot_y * sx],
        [-pivot_x * sx, pivot_y * sx],
    ]
}

fn attachment_debug_quad(
    assets: &AssetRuntime,
    bound: &BoundAttachment,
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
    view: PresentationView,
    visual_key_override: Option<&str>,
) -> Option<DrawQuad> {
    let key = visual_key_override.or_else(|| bound.visual_key_for_view(view))?;
    let xf = compose_attachment(bound, world)?;
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
    if let Some(visual) = assets.visual(key) {
        let pivot = scale_about_root(xf.translation, root, scale);
        return Some(DrawQuad::textured_sprite(
            visual.texture,
            pivot,
            sprite_local_corners(*visual, scale),
            visual.uv,
            xf.rotation,
        ));
    }
    let shape = debug_shape(bound.slot, bound.anchor, bound.coverage, bound.bone_target);
    let color = color_from_visual_key(key);
    let pivot = scale_about_root(xf.translation, root, scale);
    let (size, local_center) = match shape {
        DebugShape::Blade => {
            let size = [0.34 * scale, 0.05 * scale];
            (size, [size[0] * 0.5, 0.0])
        }
        DebugShape::Cap => {
            let size = [0.13 * scale, 0.07 * scale];
            (size, [0.0, size[1] * 0.45])
        }
        DebugShape::TorsoShell => {
            let size = [0.22 * scale, 0.28 * scale];
            (size, [0.0, size[1] * 0.15])
        }
        DebugShape::FootRect => {
            let size = [0.14 * scale, 0.06 * scale];
            (size, [size[0] * 0.35, 0.0])
        }
        DebugShape::HandRect => {
            let size = [0.08 * scale, 0.09 * scale];
            (size, [0.0, -size[1] * 0.35])
        }
        DebugShape::LimbRect => {
            let size = [0.10 * scale, 0.18 * scale];
            (size, [0.0, -size[1] * 0.45])
        }
    };
    Some(DrawQuad::oriented(
        pivot,
        size,
        local_center,
        xf.rotation,
        color,
    ))
}

/// Paint layer of each Master V1 body mesh, matching shared `DRAW_ORDER`:
/// hand_far, arm_far, foot_far, leg_far, foot_near, leg_near, pelvis, torso,
/// head, hand_near, arm_near.
const MASTER_V1_PAINT_LAYER: [PresentationLayer; 11] = [
    PresentationLayer::ArmBack,
    PresentationLayer::ArmBack,
    PresentationLayer::LegBack,
    PresentationLayer::LegBack,
    PresentationLayer::LegFront,
    PresentationLayer::LegFront,
    PresentationLayer::Core,
    PresentationLayer::Core,
    PresentationLayer::Head,
    PresentationLayer::ArmFront,
    PresentationLayer::ArmFront,
];

/// Insert this character's rigid equipment into the Master V1 mesh list.
///
/// Clothing in the current content pack is authored as per-bone overlays, not
/// as a skinned garment. Each piece follows its attachment anchor. Pieces
/// whose visual is not registered are omitted; the official body stays.
fn append_master_v1_equipment(
    full: &mut super::full_body::FullBodyDraw,
    entry: &CharacterPresentationEntry,
    assets: &AssetRuntime,
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
    view: PresentationView,
    headwear_cell: u8,
) {
    if entry.bound().is_empty() {
        return;
    }
    let plan = plan_character_draw(entry.hidden_base(), entry.bound(), view);
    let mut pieces: Vec<(PresentationLayer, MeshSplice)> = Vec::new();
    for kind in plan {
        let PlannedKind::Attachment(index) = kind else {
            continue;
        };
        let Some(bound) = entry.bound().get(index) else {
            continue;
        };
        let Some(quad) =
            registered_attachment_quad(assets, bound, world, preview_scale, view, headwear_cell)
        else {
            continue;
        };
        let quad = if entry.state().facing == Facing::Left {
            let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
            quad.mirror_x_about(root)
        } else {
            quad
        };
        let Some(mesh) = textured_quad_mesh(quad) else {
            continue;
        };
        let layer = layer_for_attachment(bound).paint_layer(view);
        pieces.push((layer, mesh));
    }
    if pieces.is_empty() {
        return;
    }
    let added_vertices: u32 = pieces
        .iter()
        .map(|(_, mesh)| mesh.vertices.len() as u32)
        .sum();
    let added_indices: u32 = pieces
        .iter()
        .map(|(_, mesh)| mesh.indices.len() as u32)
        .sum();
    let added_runs = pieces.len() as u32;
    if full.meshes.len() == MASTER_V1_PAINT_LAYER.len() {
        let mut body = std::mem::take(&mut full.meshes);
        let mut out = Vec::with_capacity(body.len() + pieces.len());
        for (index, mesh) in body.drain(..).enumerate() {
            let layer = MASTER_V1_PAINT_LAYER[index];
            out.push(mesh);
            let boundary = MASTER_V1_PAINT_LAYER
                .get(index + 1)
                .is_none_or(|next| *next != layer);
            if boundary {
                let mut cursor = 0;
                while cursor < pieces.len() {
                    if pieces[cursor].0 == layer {
                        out.push(pieces.remove(cursor).1);
                    } else {
                        cursor += 1;
                    }
                }
            }
        }
        out.extend(pieces.into_iter().map(|(_, mesh)| mesh));
        full.meshes = out;
    } else {
        full.meshes.extend(pieces.into_iter().map(|(_, mesh)| mesh));
    }
    full.vertices = full.vertices.saturating_add(added_vertices);
    full.indices = full.indices.saturating_add(added_indices);
    full.draw_runs_upper_bound = full.draw_runs_upper_bound.saturating_add(added_runs);
}

fn registered_attachment_quad(
    assets: &AssetRuntime,
    bound: &BoundAttachment,
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
    view: PresentationView,
    headwear_cell: u8,
) -> Option<DrawQuad> {
    let key = if headwear_cell != 0 && bound.slot == EquipmentSlot::Headwear {
        crate::headwear_proof::VISUAL_KEYS
            .get(usize::from(headwear_cell))
            .copied()
    } else {
        bound.visual_key_for_view(view)
    }?;
    let Some(visual) = assets.visual(key).copied() else {
        note_missing_equipment_visual(bound.content_id, key);
        return None;
    };
    let xf = compose_attachment(bound, world)?;
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world.get(ROOT).map(|t| t.translation).unwrap_or([0.0, 0.0]);
    let pivot = scale_about_root(xf.translation, root, scale);
    Some(DrawQuad::textured_sprite(
        visual.texture,
        pivot,
        sprite_local_corners(visual, scale),
        visual.uv,
        xf.rotation,
    ))
}

fn textured_quad_mesh(quad: DrawQuad) -> Option<MeshSplice> {
    let texture = quad.sprite_texture_id()?;
    let corners = quad.world_corners();
    let uvs = quad.uvs();
    Some(MeshSplice {
        before_quad: 0,
        texture,
        vertices: (0..4)
            .map(|index| MeshVertex {
                position: corners[index],
                color: quad.color,
                uv: uvs[index],
            })
            .collect(),
        indices: vec![0, 1, 2, 0, 2, 3],
    })
}

fn note_missing_equipment_visual(content_id: ContentId, visual_key: &str) {
    use std::sync::Mutex;
    static LOGGED: Mutex<Vec<String>> = Mutex::new(Vec::new());
    let id = content_id.raw().unwrap_or(0);
    let token = format!("{id}:{visual_key}");
    let mut logged = LOGGED.lock().unwrap_or_else(|poison| poison.into_inner());
    if logged.iter().any(|seen| seen == &token) || logged.len() >= 64 {
        return;
    }
    logged.push(token);
    tracing::warn!(
        content_id = id,
        visual_key,
        "equipped visual has no registered artwork"
    );
}

fn prototype_attachments(bone_map: BoneTargetMap, equipment: ArmEquipment) -> Vec<BoundAttachment> {
    let mut attachments = Vec::new();
    if equipment.draws_pauldron() {
        attachments.push(diagnostic_rigid(
            bone_map,
            "dev.arm.pauldron",
            super::weighted_mesh::PAULDRON_KEY,
            BoneTarget::UpperArmFront,
            EquipmentSlot::Bodywear,
        ));
    }
    if equipment.draws_bracer() {
        attachments.push(diagnostic_rigid(
            bone_map,
            "dev.arm.bracer",
            super::weighted_mesh::BRACER_KEY,
            BoneTarget::LowerArmFront,
            EquipmentSlot::Gloves,
        ));
    }
    attachments
}

fn diagnostic_rigid(
    bone_map: BoneTargetMap,
    id: &str,
    visual_key: &str,
    target: BoneTarget,
    slot: EquipmentSlot,
) -> BoundAttachment {
    BoundAttachment {
        slot,
        content_id: ContentId::from_raw(0),
        attachment_id: id.to_owned(),
        visual_key_side: visual_key.to_owned(),
        visual_key_back: None,
        bone: bone_map.bone(target),
        bone_target: target,
        anchor: AnchorPoint::BoneOrigin,
        coverage: CoverageMode::Overlay,
        hide_base: 0,
        correction: BoneTransform::IDENTITY,
    }
}

/// Rigid diagnostic plate. `None` leaves the normal attachment quad in charge.
fn prototype_equipment_quad(
    assets: &AssetRuntime,
    bound: &BoundAttachment,
    world: &purgatory_skeleton::WorldPose,
    preview_scale: f32,
) -> Option<DrawQuad> {
    let corners = match bound.attachment_id.as_str() {
        "dev.arm.bracer" => BRACER_LOCAL,
        "dev.arm.pauldron" => PAULDRON_LOCAL,
        _ => return None,
    };
    let xf = compose_attachment(bound, world)?;
    let scale = crate::skeleton_debug::sanitize_preview_scale(preview_scale);
    let root = world
        .get(ROOT)
        .map(|bone| bone.translation)
        .unwrap_or([0.0, 0.0]);
    let pivot = scale_about_root(xf.translation, root, scale);
    let local = corners.map(|point| [point[0] * scale, point[1] * scale]);
    let uvs = [[0.0, 1.0], [1.0, 1.0], [1.0, 0.0], [0.0, 0.0]];
    if let Some(texture) = assets.texture_for_key(bound.visual_key_side.as_str()) {
        Some(DrawQuad::textured_sprite(
            texture,
            pivot,
            local,
            uvs,
            xf.rotation,
        ))
    } else {
        Some(DrawQuad::convex(
            pivot,
            local,
            xf.rotation,
            [0.55, 0.42, 0.32, 1.0],
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_skeleton::{LocalPose, UPPER_ARM_BACK, WorldPose, evaluate, humanoid_v0};

    fn pack() -> (crate::asset_runtime::AssetRuntime, CharacterVisualPack) {
        let mut assets = crate::asset_runtime::AssetRuntime::new();
        let pack = crate::character_assets::embedded_character_visual_pack(&mut assets).unwrap();
        (assets, pack)
    }

    fn bind_world() -> WorldPose {
        let def = humanoid_v0();
        let local = LocalPose::from_bind(def);
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();
        world
    }

    #[test]
    fn exported_base_part_is_textured_and_uses_existing_bone_transform() {
        let (_assets, pack) = pack();
        let world = bind_world();
        let quad = textured_base_quad(&pack, &world, 1.0, BasePiece::UpperArmBack, UPPER_ARM_BACK)
            .unwrap();
        let visual = pack
            .visual("character.base.dev_01.upper_arm_back.side")
            .unwrap();
        assert_eq!(quad.sprite_texture_id(), Some(visual.texture));
        assert_eq!(quad.uvs(), visual.uv);
        let actual = quad.world_corners()[0][0] - world.get(UPPER_ARM_BACK).unwrap().translation[0];
        let expected = -visual.pivot_px[0] / visual.pixels_per_unit;
        assert!((actual - expected).abs() < 1e-6);
    }

    #[test]
    fn sprite_geometry_uses_negative_pivot_and_ppu() {
        let (_assets, pack) = pack();
        let visual = *pack
            .visual("character.base.dev_01.upper_arm_back.side")
            .unwrap();
        let corners = sprite_local_corners(visual, 1.0);
        let [width, height] = visual.dimensions_px.map(|value| value as f32);
        let ppu = visual.pixels_per_unit;
        let expected = [
            [
                -visual.pivot_px[0] / ppu,
                (visual.pivot_px[1] - height) / ppu,
            ],
            [
                (width - visual.pivot_px[0]) / ppu,
                (visual.pivot_px[1] - height) / ppu,
            ],
            [(width - visual.pivot_px[0]) / ppu, visual.pivot_px[1] / ppu],
            [-visual.pivot_px[0] / ppu, visual.pivot_px[1] / ppu],
        ];
        for (actual, expected) in corners.into_iter().zip(expected) {
            assert!((actual[0] - expected[0]).abs() < 1e-6);
            assert!((actual[1] - expected[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn complete_pack_uses_authored_feet_without_duplicating_torso() {
        let (_assets, pack) = pack();
        let world = bind_world();
        let torso = purgatory_skeleton::TORSO;
        assert!(textured_base_quad(&pack, &world, 1.0, BasePiece::TorsoNear, torso).is_some());
        assert!(textured_base_quad(&pack, &world, 1.0, BasePiece::TorsoFar, torso).is_none());
        assert!(
            textured_base_quad(
                &pack,
                &world,
                1.0,
                BasePiece::FootBack,
                purgatory_skeleton::FOOT_BACK,
            )
            .is_some()
        );
        assert!(
            textured_base_quad(
                &pack,
                &world,
                1.0,
                BasePiece::FootFront,
                purgatory_skeleton::FOOT_FRONT,
            )
            .is_some()
        );
    }

    #[test]
    fn left_facing_sprite_mirrors_about_root_without_pose_change() {
        let (_assets, pack) = pack();
        let world = bind_world();
        let root = world.get(ROOT).unwrap().translation;
        let right = textured_base_quad(&pack, &world, 1.0, BasePiece::UpperArmBack, UPPER_ARM_BACK)
            .unwrap();
        let left = textured_base_quad(&pack, &world, 1.0, BasePiece::UpperArmBack, UPPER_ARM_BACK)
            .unwrap();
        let left = mirror_for_facing(left, Facing::Left, &world);
        let right_corners = right.world_corners();
        let left_corners = left.world_corners();
        for (right, left) in [1, 0, 3, 2]
            .into_iter()
            .map(|index| right_corners[index])
            .zip(left_corners)
        {
            assert!((left[0] - (root[0] * 2.0 - right[0])).abs() < 1e-6);
            assert!((left[1] - right[1]).abs() < 1e-6);
        }
    }

    #[test]
    fn left_facing_head_mirrors_geometry_and_uvs_about_root() {
        let (_assets, pack) = pack();
        let world = bind_world();
        let root = world.get(ROOT).unwrap().translation;
        let right = textured_base_quad(
            &pack,
            &world,
            1.0,
            BasePiece::Head,
            purgatory_skeleton::HEAD,
        )
        .unwrap();
        let left = textured_base_quad(
            &pack,
            &world,
            1.0,
            BasePiece::Head,
            purgatory_skeleton::HEAD,
        )
        .unwrap();
        let left = mirror_for_facing(left, Facing::Left, &world);

        for (right, left) in [1, 0, 3, 2]
            .into_iter()
            .map(|index| right.world_corners()[index])
            .zip(left.world_corners())
        {
            assert!((left[0] - (root[0] * 2.0 - right[0])).abs() < 1e-6);
            assert!((left[1] - right[1]).abs() < 1e-6);
        }
        assert_eq!(
            left.uvs(),
            [
                right.uvs()[1],
                right.uvs()[0],
                right.uvs()[3],
                right.uvs()[2]
            ]
        );
    }

    #[test]
    fn head_exported_pivot_maps_to_head_bone_without_runtime_offset() {
        let (_assets, pack) = pack();
        let world = bind_world();
        let head = world.get(purgatory_skeleton::HEAD).unwrap();
        let visual = *pack.visual("character.base.dev_01.head.side").unwrap();
        let quad = textured_base_quad(
            &pack,
            &world,
            1.0,
            BasePiece::Head,
            purgatory_skeleton::HEAD,
        )
        .unwrap();
        let corners = quad.world_corners();
        let bottom_y = (corners[0][1] + corners[1][1]) * 0.5;
        let scale = 1.0;
        let mapped_pivot_y = bottom_y
            - scale * (visual.pivot_px[1] - visual.dimensions_px[1] as f32)
                / visual.pixels_per_unit;
        let scaled_head_y = scale * head.translation[1];
        assert!((mapped_pivot_y - scaled_head_y).abs() < 1e-4);
    }

    #[test]
    fn foot_fallbacks_mirror_about_root_under_rotated_pose() {
        let def = humanoid_v0();
        let mut local = LocalPose::from_bind(def);
        local.get_mut(ROOT).unwrap().translation = [2.0, -1.0];
        local
            .get_mut(purgatory_skeleton::UPPER_LEG_FRONT)
            .unwrap()
            .rotation = 0.35;
        local
            .get_mut(purgatory_skeleton::LOWER_LEG_FRONT)
            .unwrap()
            .rotation = -0.55;
        local
            .get_mut(purgatory_skeleton::FOOT_FRONT)
            .unwrap()
            .rotation = 0.4;
        local
            .get_mut(purgatory_skeleton::UPPER_LEG_BACK)
            .unwrap()
            .rotation = -0.3;
        local
            .get_mut(purgatory_skeleton::LOWER_LEG_BACK)
            .unwrap()
            .rotation = 0.5;
        local
            .get_mut(purgatory_skeleton::FOOT_BACK)
            .unwrap()
            .rotation = -0.45;
        let mut world = WorldPose::new(def);
        evaluate(def, &local, &mut world).unwrap();

        let root = world.get(ROOT).unwrap().translation;
        for bone in [
            purgatory_skeleton::FOOT_FRONT,
            purgatory_skeleton::FOOT_BACK,
        ] {
            let right = character_placeholder_quad(&world, 1.0, bone, false).unwrap();
            let left = mirror_for_facing(
                character_placeholder_quad(&world, 1.0, bone, false).unwrap(),
                Facing::Left,
                &world,
            );
            for (right, left) in [1, 0, 3, 2]
                .into_iter()
                .map(|index| right.world_corners()[index])
                .zip(left.world_corners())
            {
                assert!((left[0] - (root[0] * 2.0 - right[0])).abs() < 1e-6);
                assert!((left[1] - right[1]).abs() < 1e-6);
            }
        }
    }

    fn legacy_arm_params() -> super::super::weighted_mesh::ArmPrototypeParams {
        super::super::weighted_mesh::ArmPrototypeParams {
            full_body: super::super::full_body::FullBodyAppearance::Legacy,
            ..super::super::weighted_mesh::ArmPrototypeParams::default()
        }
    }

    #[test]
    fn baseline_bind_character_bounds_and_prototype_toggle() {
        use purgatory_content::{LoadMode, default_content_root, load_registry};

        use super::super::adapters::{LocalMotion, from_local};
        use super::super::collection::CharacterPresentationSet;
        use super::super::state::EquipmentView;
        use super::super::weighted_mesh::{
            ArmPrototypeMode, ArmPrototypeParams, register_diagnostic_arm_texture,
        };
        use super::super::{Facing, PresentationEntityKey};
        use crate::renderer::{FOOTNOTE_LOGICAL_HEIGHT, MAX_QUADS};
        use crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115;

        let registry = load_registry(&default_content_root(), LoadMode::Shared).expect("content");
        let mut set = CharacterPresentationSet::new();
        let key = PresentationEntityKey {
            index: 1,
            generation: 1,
        };
        let state = from_local(
            LocalMotion {
                pose: [0.0, 1.0],
                velocity: [0.0, 0.0],
                grounded: true,
                equipment: EquipmentView::empty_present(),
            },
            Facing::Right,
        );
        set.sync([(key, state)], &registry, 0.0);
        let entry = set.get(key).expect("entry");
        let (mut assets, pack) = pack();
        let scale = CHARACTER_VISUAL_SCALE_115;
        let quads = presentation_debug_quads_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
        );
        let mut min_y = f32::INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for quad in &quads {
            for corner in quad.world_corners() {
                min_y = min_y.min(corner[1]);
                max_y = max_y.max(corner[1]);
            }
        }
        let geometry_height = max_y - min_y;
        let screen_px = geometry_height / FOOTNOTE_LOGICAL_HEIGHT * 720.0;
        let mut opaque_min = f32::INFINITY;
        let mut opaque_max = f32::NEG_INFINITY;
        let world = entry.prepared().world;
        let root = world.get(purgatory_skeleton::ROOT).unwrap().translation;
        for piece in BasePiece::ALL {
            let bone = set.bone_map().bone(piece.hide_target());
            if textured_base_quad(&pack, world, scale, piece, bone).is_none() {
                continue;
            }
            let Some(key) = (match piece {
                BasePiece::UpperArmFront => Some("character.base.dev_01.upper_arm_front.side"),
                BasePiece::LowerArmFront => Some("character.base.dev_01.lower_arm_front.side"),
                BasePiece::HandFront => Some("character.base.dev_01.hand_front.side"),
                BasePiece::Head => Some("character.base.dev_01.head.side"),
                BasePiece::TorsoNear => Some("character.base.dev_01.torso.side"),
                BasePiece::UpperLegFront => Some("character.base.dev_01.upper_leg_front.side"),
                BasePiece::LowerLegFront => Some("character.base.dev_01.lower_leg_front.side"),
                BasePiece::FootFront => Some("character.base.dev_01.foot_front.side"),
                BasePiece::UpperArmBack => Some("character.base.dev_01.upper_arm_back.side"),
                BasePiece::LowerArmBack => Some("character.base.dev_01.lower_arm_back.side"),
                BasePiece::HandBack => Some("character.base.dev_01.hand_back.side"),
                BasePiece::UpperLegBack => Some("character.base.dev_01.upper_leg_back.side"),
                BasePiece::LowerLegBack => Some("character.base.dev_01.lower_leg_back.side"),
                BasePiece::FootBack => Some("character.base.dev_01.foot_back.side"),
                BasePiece::TorsoFar => None,
            }) else {
                continue;
            };
            let Some(visual) = pack.visual(key).copied() else {
                continue;
            };
            let image = &assets.resource(visual.texture).unwrap().image;
            let xf = world.get(bone).unwrap();
            let (sin, cos) = xf.rotation.sin_cos();
            let pivot = crate::skeleton_debug::scale_about_root(xf.translation, root, scale);
            let sx = scale / visual.pixels_per_unit;
            let [x, y, width, height] = visual.rect_px;
            for py in 0..height {
                for px in 0..width {
                    let pixel = image.get_pixel(x + px, y + py);
                    if pixel[3] == 0 {
                        continue;
                    }
                    let local = [
                        (px as f32 - visual.pivot_px[0]) * sx,
                        (visual.pivot_px[1] - py as f32) * sx,
                    ];
                    let world_y = pivot[1] + sin * local[0] + cos * local[1];
                    opaque_min = opaque_min.min(world_y);
                    opaque_max = opaque_max.max(world_y);
                }
            }
        }
        let opaque_height = opaque_max - opaque_min;
        eprintln!(
            "BASELINE quads={} geometry_h={geometry_height:.3} opaque_h={opaque_height:.3} screen_px={screen_px:.1} max_quads={MAX_QUADS}",
            quads.len()
        );
        assert!(quads.len() < MAX_QUADS);
        assert!(geometry_height > 0.8 && geometry_height < 3.0);
        assert!(opaque_height > 0.5 && opaque_height <= geometry_height + 0.05);

        let texture = register_diagnostic_arm_texture(&mut assets).unwrap();
        let weighted = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                mode: ArmPrototypeMode::Weighted,
                mesh: crate::character_presentation::ArmMeshKind::Diagnostic,
                diagnostic: Some(texture),
                ..legacy_arm_params()
            },
        );
        let rigid = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                mode: ArmPrototypeMode::DiagnosticRigid,
                diagnostic: Some(texture),
                ..legacy_arm_params()
            },
        );
        let original = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            legacy_arm_params(),
        );
        assert!(weighted.mesh.is_some());
        assert!(rigid.mesh.is_none());
        assert!(original.mesh.is_none());
        assert_eq!(weighted.quads.len() + 2, original.quads.len());
        assert_eq!(rigid.quads.len(), original.quads.len());
        assert_eq!(weighted.mesh_vertices, 21);
        assert_eq!(weighted.mesh_indices, 72);
        let again = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            legacy_arm_params(),
        );
        assert!(again.mesh.is_none());
        assert_eq!(again.quads.len(), original.quads.len());
        let equipped = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                mode: ArmPrototypeMode::Weighted,
                mesh: crate::character_presentation::ArmMeshKind::Diagnostic,
                diagnostic: Some(texture),
                equipment: ArmEquipment::Full,
                ..legacy_arm_params()
            },
        );
        assert!(equipped.mesh.is_some());
        assert_eq!(equipped.mesh_vertices, weighted.mesh_vertices);
        assert_eq!(equipped.quads.len(), weighted.quads.len() + 2);
        let rigid_equipped = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                equipment: ArmEquipment::Full,
                ..legacy_arm_params()
            },
        );
        assert!(rigid_equipped.mesh.is_none());
        assert_eq!(rigid_equipped.quads.len(), original.quads.len());
        let smooth = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                mode: ArmPrototypeMode::Weighted,
                diagnostic: Some(texture),
                ..legacy_arm_params()
            },
        );
        assert!(smooth.mesh.is_some());
        assert_eq!(smooth.extra_meshes.len(), 1);
        assert_eq!(smooth.regions_requested, 2);
        assert_eq!(smooth.regions_built, 2);
        assert!(
            smooth.extra_meshes[0].before_quad < smooth.mesh.as_ref().unwrap().before_quad,
            "far arm must paint before the near arm"
        );
        assert_eq!(smooth.mesh_vertices, 5 * 33);
        assert_eq!(smooth.mesh_indices, (5 - 1) * (33 - 1) * 2 * 3);
        assert_eq!(smooth.extra_meshes[0].vertices.len(), 5 * 33);
        assert!(
            smooth.quads.len() > 6,
            "torso, legs, head, hands, and feet stay rigid quads"
        );
        let smooth_equipped = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                mode: ArmPrototypeMode::Weighted,
                diagnostic: Some(texture),
                equipment: ArmEquipment::Full,
                ..legacy_arm_params()
            },
        );
        assert_eq!(smooth_equipped.mesh_vertices, smooth.mesh_vertices);
        assert_eq!(smooth_equipped.quads.len(), smooth.quads.len() + 2);
    }

    #[test]
    fn diagnostic_equipment_overlays_after_the_hand() {
        let map = super::super::bone_map::BoneTargetMap::bind_humanoid_v0().unwrap();
        assert!(prototype_attachments(map, ArmEquipment::Base).is_empty());
        assert!(prototype_attachments(map, ArmEquipment::Sleeve).is_empty());
        assert_eq!(
            prototype_attachments(map, ArmEquipment::SleeveBracer).len(),
            1
        );
        let attachments = prototype_attachments(map, ArmEquipment::Full);
        assert!(
            attachments
                .iter()
                .all(|attachment| attachment.coverage == CoverageMode::Overlay)
        );
        let plan = plan_character_draw(0, &attachments, PresentationView::Side);
        let hand = plan
            .iter()
            .position(|kind| matches!(kind, PlannedKind::Base(BasePiece::HandFront)))
            .unwrap();
        let first_attachment = plan
            .iter()
            .position(|kind| matches!(kind, PlannedKind::Attachment(_)))
            .unwrap();
        assert!(first_attachment > hand);
    }

    #[test]
    fn presentation_baseline_profile_reports_stage_times() {
        use purgatory_content::{LoadMode, default_content_root, load_registry};

        use super::super::adapters::{LocalMotion, from_local};
        use super::super::collection::CharacterPresentationSet;
        use super::super::state::EquipmentView;
        use super::super::weighted_mesh::register_diagnostic_arm_texture;
        use super::super::{Facing, PresentationEntityKey};
        use crate::renderer::{DrawQuad, MAX_QUADS};
        use crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115;

        let registry = load_registry(&default_content_root(), LoadMode::Shared).expect("content");
        let mut set = CharacterPresentationSet::new();
        let key = PresentationEntityKey {
            index: 1,
            generation: 1,
        };
        let state = from_local(
            LocalMotion {
                pose: [0.0, 1.0],
                velocity: [0.0, 0.0],
                grounded: true,
                equipment: EquipmentView::empty_present(),
            },
            Facing::Right,
        );
        set.sync([(key, state)], &registry, 0.0);
        let entry = set.get(key).expect("entry");
        let (mut assets, pack) = pack();
        let texture = register_diagnostic_arm_texture(&mut assets).unwrap();
        let scale = CHARACTER_VISUAL_SCALE_115;
        let elbow = crate::character_presentation::ElbowInspect::Deg90;

        let rigid = legacy_arm_params();
        let diagnostic = ArmPrototypeParams {
            mode: ArmPrototypeMode::Weighted,
            mesh: ArmMeshKind::Diagnostic,
            elbow,
            pose_shading: true,
            validate_geometry: true,
            diagnostic: Some(texture),
            quad_budget: MAX_QUADS,
            ..legacy_arm_params()
        };
        let smooth = ArmPrototypeParams {
            mode: ArmPrototypeMode::Weighted,
            mesh: ArmMeshKind::Smooth,
            elbow,
            pose_shading: true,
            validate_geometry: true,
            diagnostic: Some(texture),
            quad_budget: MAX_QUADS,
            ..legacy_arm_params()
        };
        let smooth_wire = ArmPrototypeParams {
            wireframe: true,
            ..smooth
        };

        let cases = [
            ("rigid", rigid),
            ("diagnostic_7x3", diagnostic),
            ("smooth_5x33", smooth),
            ("smooth_5x33_wireframe", smooth_wire),
        ];
        const WARMUP: usize = 8;
        const SAMPLES: usize = 31;
        eprintln!(
            "BASELINE profile=cpu renderer=not_submitted gpu_timestamps=unavailable build={}",
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            }
        );
        eprintln!(
            "BASELINE note=pack_us is CPU geometry packing, not GPU execution. VM software raster is not native GPU performance."
        );
        for (name, params) in cases {
            for _ in 0..WARMUP {
                let _ = presentation_draw_with_assets(
                    set.bone_map(),
                    entry,
                    &assets,
                    &pack,
                    scale,
                    true,
                    PresentationView::Side,
                    0,
                    params,
                );
            }
            let mut totals = Vec::with_capacity(SAMPLES);
            let mut curves = Vec::with_capacity(SAMPLES);
            let mut vertices = Vec::with_capacity(SAMPLES);
            let mut shades = Vec::with_capacity(SAMPLES);
            let mut metrics = Vec::with_capacity(SAMPLES);
            let mut prepares = Vec::with_capacity(SAMPLES);
            let mut last = None;
            for _ in 0..SAMPLES {
                let started = std::time::Instant::now();
                let draw = presentation_draw_with_assets(
                    set.bone_map(),
                    entry,
                    &assets,
                    &pack,
                    scale,
                    true,
                    PresentationView::Side,
                    0,
                    params,
                );
                totals.push(elapsed_profile_us(started));
                curves.push(draw.curve_us);
                vertices.push(draw.vertex_us);
                shades.push(draw.shade_us);
                metrics.push(draw.metrics_us);
                prepares.push(draw.prepare_us);
                last = Some(draw);
            }
            let draw = last.expect("sample");
            let mesh_verts = draw.mesh_vertices;
            let mesh_indices = draw.mesh_indices;
            let quads = draw.quads.len();
            let pack_stats = if let Some(mesh) = draw.mesh.as_ref() {
                let fillers: Vec<DrawQuad> = (0..quads)
                    .map(|index| {
                        DrawQuad::rect([index as f32, 0.0], [0.1, 0.1], [1.0, 1.0, 1.0, 1.0])
                    })
                    .collect();
                let mut packs = Vec::with_capacity(SAMPLES);
                for _ in 0..WARMUP {
                    let _ = crate::renderer::pack_world_stats(&fillers, Some(mesh));
                }
                for _ in 0..SAMPLES {
                    packs.push(crate::renderer::pack_world_stats(&fillers, Some(mesh)).pack_us);
                }
                let stats = crate::renderer::pack_world_stats(&fillers, Some(mesh));
                (median(&mut packs), percentile(&mut packs, 0.95), stats)
            } else {
                let fillers: Vec<DrawQuad> = (0..quads)
                    .map(|index| {
                        DrawQuad::rect([index as f32, 0.0], [0.1, 0.1], [1.0, 1.0, 1.0, 1.0])
                    })
                    .collect();
                let mut packs = Vec::with_capacity(SAMPLES);
                for _ in 0..SAMPLES {
                    packs.push(crate::renderer::pack_world_stats(&fillers, None).pack_us);
                }
                let stats = crate::renderer::pack_world_stats(&fillers, None);
                (median(&mut packs), percentile(&mut packs, 0.95), stats)
            };
            eprintln!(
                "BASELINE case={name} pose=elbow_90 scale=1.15 facing=right quads={quads} verts={mesh_verts} indices={mesh_indices} tris={} wireframe_skipped={} mesh_skipped={} draw_median_us={} draw_p95_us={} curve_median_us={} vertex_median_us={} shade_median_us={} metrics_median_us={} prepare_median_us={} pack_median_us={} pack_p95_us={} packed_verts={} packed_indices={} pack_skipped={} pack_dynamic={}",
                mesh_indices / 3,
                draw.wireframe_skipped,
                draw.mesh_skipped,
                median(&mut totals),
                percentile(&mut totals, 0.95),
                median(&mut curves),
                median(&mut vertices),
                median(&mut shades),
                median(&mut metrics),
                median(&mut prepares),
                pack_stats.0,
                pack_stats.1,
                pack_stats.2.vertices,
                pack_stats.2.indices,
                pack_stats.2.mesh_skipped,
                pack_stats.2.dynamic_mesh,
            );
            assert!(draw.metrics.wrist_error.is_finite());
            assert!(!draw.mesh_skipped);
        }

        let smooth = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            smooth,
        );
        assert_eq!(smooth.mesh_vertices, 5 * 33);
        assert_eq!(smooth.mesh_indices, (5 - 1) * (33 - 1) * 2 * 3);
        assert!(
            smooth.shade_us >= 1,
            "shading pass reported {}",
            smooth.shade_us
        );
        assert!(smooth.curve_us >= 1);
        assert!(smooth.metrics_us >= 1);
        assert_eq!(smooth.metrics.new_inversions, 0);
        let wire = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            smooth_wire,
        );
        assert!(wire.wireframe_shown > 0, "wireframe drew nothing");
        assert!(
            !wire.wireframe_sampled || wire.wireframe_shown < wire.wireframe_total,
            "a sampled wireframe must say how many edges were kept"
        );
        assert!(!wire.wireframe_skipped);
        let diagnostic = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            diagnostic,
        );
        assert_eq!(diagnostic.mesh_vertices, 21);
        assert_eq!(diagnostic.mesh_indices, 72);
        assert!(diagnostic.shade_us >= 1);
        assert_eq!(diagnostic.curve_us, 0);
        let rigid_draw = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &assets,
            &pack,
            scale,
            true,
            PresentationView::Side,
            0,
            rigid,
        );
        assert!(rigid_draw.mesh.is_none());
        assert!(rigid_draw.quads.len() > diagnostic.quads.len());
    }

    fn elapsed_profile_us(started: std::time::Instant) -> u32 {
        u32::try_from(started.elapsed().as_micros()).unwrap_or(u32::MAX)
    }

    fn median(values: &mut [u32]) -> u32 {
        percentile(values, 0.50)
    }

    fn percentile(values: &mut [u32], p: f64) -> u32 {
        assert!(!values.is_empty());
        values.sort_unstable();
        let index = ((values.len() - 1) as f64 * p).round() as usize;
        values[index.min(values.len() - 1)]
    }
}

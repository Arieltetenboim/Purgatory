use eframe::egui::{
    self, Color32, ColorImage, Pos2, Rect, Sense, Stroke, TextureHandle, TextureOptions, Ui,
    UiBuilder, Vec2,
};

use crate::icons::{self, TimelineIcons};
use purgatory_animation::{Interpolation, LoopPolicy};
use purgatory_animation_lab::debug_vis::{body_panels, root_translation};
use purgatory_animation_lab::document::{
    ChannelKind, KeyRef, bone_label, channel_authorable, times_equal, translation_authorable,
};
use purgatory_animation_lab::headwear_proof;
use purgatory_animation_lab::master_v1_preview::{
    MasterV1Textures, art_rig_joints, deform_for_preview, paint_master_v1,
};
use purgatory_animation_lab::practice_sword_proof;
use purgatory_animation_lab::preview::{
    VIEW_X0, VIEW_X1, VIEW_Y0, VIEW_Y1, angle_about, mirror_x, pick_bone, pick_bone_at_joints,
};
use purgatory_animation_lab::session::LabSession;
use purgatory_animation_lab::snap::{GRID_STEPS, JOINT_SNAP_STEPS_DEG};
use purgatory_animation_lab::timeline::{
    MARKER_ROW_H, ROW_H, RULER_H, TimelineStrip, TrackFilter, channel_row_label, channel_rows,
    hit_channel_key, hit_marker, keys_in_range, keys_in_rect,
};
use purgatory_animation_lab::viewport::{
    GizmoHandle, ROTATE_RING_RADIUS_PX, TRANSLATE_AXIS_LEN_PX, ViewportNav, ViewportTool,
    apply_rotation_snap, constrain_translation_delta, engine_local_translation_from_engine_world,
    engine_local_translation_from_presentation, hit_gizmo, normalize_angle_delta, precision_step,
    precision_step2, resolve_gizmo_press,
};
use purgatory_skeleton::{
    BONE_COUNT, BoneIndex, HEAD, HUMANOID_V0_BONE_LABELS, ROOT, SkeletonDef, WorldPose, humanoid_v0,
};

struct PreviewOverlays {
    show_master_v1: bool,
    show_debug_placeholders: bool,
    show_guides: bool,
    /// Engine WorldPose joints (authoring space).
    show_engine_rig: bool,
    /// Art-retargeted joints at Master V1 presentation scale (deform space).
    show_art_rig: bool,
    show_headwear_proof: bool,
    headwear_texture: Option<TextureHandle>,
    /// Preview-only Practice Sword paper-doll (does not dirty the document).
    show_practice_sword: bool,
    sword_texture: Option<TextureHandle>,
    sword_size_px: Option<[u32; 2]>,
    sword_load_error: Option<String>,
    master_v1_textures: Option<MasterV1Textures>,
}

struct ViewportEditState {
    tool: ViewportTool,
    nav: ViewportNav,
    /// Live readout while transforming (degrees or world units).
    transform_readout: Option<String>,
    /// Gizmo handle captured on pointer-down (before egui drag threshold).
    pending_gizmo: Option<GizmoHandle>,
}

struct ManualLayout {
    /// Manual column widths (egui side panels were painting over the timeline).
    left_w: f32,
    right_w: f32,
    timeline_h: f32,
}

pub struct AnimationLabApp {
    session: Result<LabSession, String>,
    drag: Option<ActiveDrag>,
    overlays: PreviewOverlays,
    viewport: ViewportEditState,
    icons: TimelineIcons,
    layout: ManualLayout,
}

enum ActiveDrag {
    Rotate(RotationDrag),
    Translate(TranslationDrag),
    PanView { last_canvas: [f32; 2] },
    PanTimeline { last_x: f32 },
    MoveKeys(KeyTimeDrag),
    ScrubPlayhead,
    BoxSelect(BoxSelectDrag),
}

struct RotationDrag {
    bone: BoneIndex,
    /// Pivot in the space used for angle math (engine or un-mirrored art).
    joint: [f32; 2],
    last_mouse_angle: f32,
    accum_delta: f32,
    start_local: f32,
    use_art: bool,
}

struct TranslationDrag {
    bone: BoneIndex,
    handle: GizmoHandle,
    /// Last pointer in presentation (art) or engine-world space.
    last_pointer: [f32; 2],
    accum_delta: [f32; 2],
    start_local: [f32; 2],
    use_art: bool,
}

struct KeyTimeDrag {
    origins: Vec<(KeyRef, f32)>,
    grab_time: f32,
}

#[derive(Clone, Copy)]
struct BoxSelectDrag {
    start: [f32; 2],
}

struct TimelineHitTarget<'a> {
    strip: TimelineStrip,
    rect: Rect,
    resp: &'a egui::Response,
}

impl AnimationLabApp {
    pub fn new(ctx: &egui::Context) -> Self {
        Self {
            session: LabSession::open_workspace(),
            drag: None,
            overlays: PreviewOverlays {
                show_master_v1: true,
                show_debug_placeholders: false,
                show_guides: true,
                show_engine_rig: false,
                show_art_rig: true,
                show_headwear_proof: false,
                headwear_texture: None,
                show_practice_sword: false,
                sword_texture: None,
                sword_size_px: None,
                sword_load_error: None,
                master_v1_textures: None,
            },
            viewport: ViewportEditState {
                tool: ViewportTool::Select,
                nav: ViewportNav::default(),
                transform_readout: None,
                pending_gizmo: None,
            },
            icons: TimelineIcons::load(ctx),
            layout: ManualLayout {
                left_w: 240.0,
                right_w: 280.0,
                timeline_h: 280.0,
            },
        }
    }
}

impl eframe::App for AnimationLabApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        ctx.request_repaint();
        if let Ok(session) = &mut self.session {
            let dt = ctx.input(|i| i.stable_dt);
            session.advance_playhead(dt);
            session.advance_transition(dt);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        match &mut self.session {
            Err(err) => {
                egui::CentralPanel::default().show(ui, |ui| {
                    ui.heading(format!(
                        "PURGATORY Animation Lab {}",
                        purgatory_animation_lab::editor_version()
                    ));
                    ui.colored_label(Color32::from_rgb(210, 80, 80), err.as_str());
                });
            }
            Ok(session) => {
                let ctx = ui.ctx().clone();
                handle_shortcuts(&ctx, session, &mut self.drag, &mut self.viewport);
                paint(
                    ui,
                    session,
                    &mut self.drag,
                    &mut self.overlays,
                    &mut self.viewport,
                    &self.icons,
                    &mut self.layout,
                );
            }
        }
    }
}

fn handle_shortcuts(
    ctx: &egui::Context,
    session: &mut LabSession,
    drag: &mut Option<ActiveDrag>,
    viewport: &mut ViewportEditState,
) {
    ctx.input(|i| {
        if i.key_pressed(egui::Key::Escape) {
            if session.transaction.is_some() {
                session.cancel_transaction();
                *drag = None;
                viewport.transform_readout = None;
                viewport.pending_gizmo = None;
            } else if session.has_pending_pose() {
                session.discard_pending_pose();
            }
        }
    });
    let modifiers = ctx.input(|i| i.modifiers);
    if !typing_in_text(ctx) && !modifiers.ctrl && !modifiers.alt {
        if ctx.input(|i| i.key_pressed(egui::Key::Q)) {
            viewport.tool = ViewportTool::Select;
            viewport.pending_gizmo = None;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::W)) {
            viewport.tool = ViewportTool::Translate;
            viewport.pending_gizmo = None;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::E)) {
            viewport.tool = ViewportTool::Rotate;
            viewport.pending_gizmo = None;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Comma)) {
            session.goto_prev_key();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Period)) {
            session.goto_next_key();
        }
        if ctx.input(|i| i.key_pressed(egui::Key::K))
            && let Err(e) = session.set_key_explicit()
        {
            session.set_error(e);
        }
    }
    if modifiers.ctrl && ctx.input(|i| i.key_pressed(egui::Key::A)) && !typing_in_text(ctx) {
        session.select_all_visible_keys();
    }
    if modifiers.ctrl
        && ctx.input(|i| i.key_pressed(egui::Key::D))
        && !typing_in_text(ctx)
        && let Err(e) = session.duplicate_selection()
    {
        session.set_error(e);
    }
    if modifiers.ctrl
        && modifiers.shift
        && ctx.input(|i| i.key_pressed(egui::Key::B))
        && !typing_in_text(ctx)
        && let Err(e) = session.copy_selected_bone_pose()
    {
        session.set_error(e);
    }
    if modifiers.ctrl && ctx.input(|i| i.key_pressed(egui::Key::Z)) {
        if modifiers.shift {
            session.redo();
        } else {
            session.undo();
        }
    }
    if modifiers.ctrl && ctx.input(|i| i.key_pressed(egui::Key::Y)) {
        session.redo();
    }
    if modifiers.ctrl
        && ctx.input(|i| i.key_pressed(egui::Key::S))
        && let Err(e) = session.save()
    {
        session.set_error(e);
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Space)) && !typing_in_text(ctx) {
        session.playing = !session.playing;
    }
    if modifiers.ctrl
        && ctx.input(|i| i.key_pressed(egui::Key::C))
        && !modifiers.shift
        && !typing_in_text(ctx)
        && let Err(e) = session.copy_selection()
    {
        session.set_error(e);
    }
    if modifiers.ctrl
        && modifiers.shift
        && ctx.input(|i| i.key_pressed(egui::Key::C))
        && !typing_in_text(ctx)
    {
        session.copy_current_pose();
    }
    if modifiers.ctrl
        && ctx.input(|i| i.key_pressed(egui::Key::V))
        && !modifiers.shift
        && !typing_in_text(ctx)
        && let Err(e) = session.paste_clipboard()
    {
        session.set_error(e);
    }
    if modifiers.ctrl
        && modifiers.shift
        && ctx.input(|i| i.key_pressed(egui::Key::V))
        && !typing_in_text(ctx)
        && let Err(e) = session.paste_pose()
    {
        session.set_error(e);
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
        && !typing_in_text(ctx)
        && (!session.selected_keys.is_empty() || session.selected_key.is_some())
        && let Err(e) = session.delete_selected_key()
    {
        session.set_error(e);
    }
}

fn typing_in_text(ctx: &egui::Context) -> bool {
    ctx.memory(|m| m.focused().is_some())
}

fn paint(
    ui: &mut Ui,
    session: &mut LabSession,
    drag: &mut Option<ActiveDrag>,
    overlays: &mut PreviewOverlays,
    viewport: &mut ViewportEditState,
    icons: &TimelineIcons,
    layout: &mut ManualLayout,
) {
    egui::Panel::top("lab_top").show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.heading(format!(
                "Animation Lab {}",
                purgatory_animation_lab::editor_version()
            ));
            ui.separator();
            ui.label(session.asset_name());
            if session.has_pending_pose() {
                ui.colored_label(Color32::from_rgb(230, 180, 60), "uncommitted pose");
            } else if session.is_dirty() {
                ui.colored_label(Color32::from_rgb(220, 160, 60), "modified");
            } else {
                ui.colored_label(Color32::from_rgb(63, 185, 120), "saved");
            }
            if ui.button("Save").clicked()
                && let Err(e) = session.save()
            {
                session.set_error(e);
            }
            ui.label("Save As");
            ui.add(
                egui::TextEdit::singleline(&mut session.save_as_name)
                    .desired_width(120.0)
                    .hint_text("name"),
            );
            if ui.button("Save As").clicked()
                && let Err(e) = session.save_as()
            {
                session.set_error(e);
            }
            ui.separator();
            if ui
                .add_enabled(session.history.can_undo(), egui::Button::new("Undo"))
                .clicked()
            {
                session.undo();
                *drag = None;
            }
            if ui
                .add_enabled(session.history.can_redo(), egui::Button::new("Redo"))
                .clicked()
            {
                session.redo();
            }
        });
        if let Some(err) = &session.last_error {
            ui.colored_label(Color32::from_rgb(210, 80, 80), err);
        } else if !session.status.is_empty() {
            ui.colored_label(Color32::from_rgb(125, 133, 144), &session.status);
        }
    });

    // Explicit rect layout: upper = files | preview | inspector; lower = full-width
    // timeline. No egui side Panel widgets (they were painting over the timeline).
    egui::CentralPanel::default().show(ui, |ui| {
        let full = ui.available_rect_before_wrap();
        layout.timeline_h = layout
            .timeline_h
            .clamp(220.0, (full.height() * 0.55).max(220.0));
        let split_y = (full.bottom() - layout.timeline_h).max(full.top() + 140.0);
        let upper = Rect::from_min_max(full.left_top(), Pos2::new(full.right(), split_y));
        let lower = Rect::from_min_max(Pos2::new(full.left(), split_y), full.right_bottom());

        layout.left_w = layout.left_w.clamp(160.0, 420.0);
        layout.right_w = layout.right_w.clamp(200.0, 480.0);
        let gap = 5.0;
        let left_x1 = upper.left() + layout.left_w;
        let right_x0 = upper.right() - layout.right_w;
        let center = Rect::from_min_max(
            Pos2::new(left_x1 + gap, upper.top()),
            Pos2::new((right_x0 - gap).max(left_x1 + gap + 200.0), upper.bottom()),
        );
        let left_rect = Rect::from_min_max(upper.left_top(), Pos2::new(left_x1, upper.bottom()));
        let right_rect = Rect::from_min_max(Pos2::new(right_x0, upper.top()), upper.right_bottom());

        // Files (left)
        ui.scope_builder(
            UiBuilder::new()
                .id_salt("lab_files_rect")
                .max_rect(left_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(left_rect);
                egui::ScrollArea::vertical()
                    .id_salt("lab_files_manual")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        files_panel(ui, session);
                    });
            },
        );

        // Preview (center)
        ui.scope_builder(
            UiBuilder::new()
                .id_salt("lab_preview_rect")
                .max_rect(center)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(center);
                preview_panel(ui, session, drag, overlays, viewport);
            },
        );

        // Inspector (right, upper band only)
        ui.scope_builder(
            UiBuilder::new()
                .id_salt("lab_inspector_rect")
                .max_rect(right_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(right_rect);
                egui::ScrollArea::vertical()
                    .id_salt("lab_inspector_manual")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        inspector_panel(ui, session);
                    });
            },
        );

        // Column resize grips
        let left_grip = Rect::from_min_max(
            Pos2::new(left_x1, upper.top()),
            Pos2::new(left_x1 + gap, upper.bottom()),
        );
        let left_resp = ui.interact(left_grip, ui.id().with("lab_left_grip"), Sense::drag());
        if left_resp.hovered() || left_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if left_resp.dragged() {
            layout.left_w = (layout.left_w + left_resp.drag_delta().x).clamp(160.0, 420.0);
        }
        ui.painter().vline(
            left_grip.center().x,
            left_grip.y_range(),
            Stroke::new(1.0, Color32::from_rgb(50, 58, 68)),
        );

        let right_grip = Rect::from_min_max(
            Pos2::new(right_x0 - gap, upper.top()),
            Pos2::new(right_x0, upper.bottom()),
        );
        let right_resp = ui.interact(right_grip, ui.id().with("lab_right_grip"), Sense::drag());
        if right_resp.hovered() || right_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        if right_resp.dragged() {
            layout.right_w = (layout.right_w - right_resp.drag_delta().x).clamp(200.0, 480.0);
        }
        ui.painter().vline(
            right_grip.center().x,
            right_grip.y_range(),
            Stroke::new(1.0, Color32::from_rgb(50, 58, 68)),
        );

        // Timeline height grip
        let split_grip = Rect::from_min_max(
            Pos2::new(full.left(), split_y - 3.0),
            Pos2::new(full.right(), split_y + 3.0),
        );
        let split_resp = ui.interact(split_grip, ui.id().with("lab_split_grip"), Sense::drag());
        if split_resp.hovered() || split_resp.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if split_resp.dragged() {
            layout.timeline_h = (layout.timeline_h - split_resp.drag_delta().y)
                .clamp(220.0, (full.height() * 0.6).max(220.0));
        }
        ui.painter().hline(
            split_grip.x_range(),
            split_grip.center().y,
            Stroke::new(1.0, Color32::from_rgb(50, 58, 68)),
        );

        // Full-width timeline LAST so it paints above any side-column overflow.
        ui.scope_builder(
            UiBuilder::new()
                .id_salt("lab_timeline_rect")
                .max_rect(lower)
                .layout(egui::Layout::top_down(egui::Align::Min)),
            |ui| {
                ui.set_clip_rect(lower);
                // Opaque backdrop so nothing from the upper inspector bleeds through.
                ui.painter()
                    .rect_filled(lower, 0.0, ui.visuals().panel_fill);
                egui::ScrollArea::vertical()
                    .id_salt("lab_timeline_manual")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        timeline_panel(ui, session, drag, icons);
                    });
            },
        );

        // Advance parent cursor so CentralPanel reports used space.
        ui.advance_cursor_after_rect(full);
    });
}

fn transform_inspector_row(
    ui: &mut Ui,
    session: &mut LabSession,
    bone: BoneIndex,
    kind: ChannelKind,
) {
    let t = session.playhead;
    let has_key = session
        .document()
        .track(bone)
        .and_then(|tr| tr.channel(kind).iter().find(|k| times_equal(k.time, t)))
        .is_some();
    let source = if has_key { "key" } else { "evaluated" };
    let mut apply = false;
    let mut reset = false;
    ui.horizontal(|ui| {
        ui.label(format!("{} ({source})", kind.label()));
        let draft = match kind {
            ChannelKind::Rotation => &mut session.xf_rot_draft,
            ChannelKind::TranslationX => &mut session.xf_tx_draft,
            ChannelKind::TranslationY => &mut session.xf_ty_draft,
            ChannelKind::DepthAngle => return,
        };
        let resp = ui.add(
            egui::TextEdit::singleline(draft)
                .desired_width(72.0)
                .id_salt(format!("xf_{}_{}", bone.as_u8(), kind.token())),
        );
        if kind == ChannelKind::Rotation {
            ui.label("°");
        }
        apply = ui.button("Set").clicked()
            || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)));
        reset = ui
            .button("Reset")
            .on_hover_text("Reset channel to bind/rest at playhead")
            .clicked();
    });
    if apply && let Err(e) = session.commit_transform_draft(bone, kind) {
        session.set_error(e);
    }
    if reset {
        if let Err(e) = session.reset_channel_to_bind(bone, kind) {
            session.set_error(e);
        } else {
            session.sync_transform_drafts();
        }
    }
}

fn files_panel(ui: &mut Ui, session: &mut LabSession) {
    ui.heading("Clips");
    ui.label("content/shared/animations/dev");
    ui.add_space(6.0);
    egui::ScrollArea::vertical()
        .id_salt("lab_files_clips")
        .max_height(220.0)
        .show(ui, |ui| {
            let files = session.list_files();
            for path in files {
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("clip.anim");
                let selected = session.path.as_ref() == Some(&path);
                if ui.selectable_label(selected, name).clicked()
                    && let Err(e) = session.open_path(&path)
                {
                    session.set_error(e);
                }
            }
        });
    ui.separator();
    ui.heading("New Clip");
    ui.horizontal(|ui| {
        ui.label("Name");
        ui.text_edit_singleline(&mut session.new_clip.name);
    });
    ui.horizontal(|ui| {
        ui.label("Duration");
        ui.text_edit_singleline(&mut session.new_clip.duration);
    });
    ui.checkbox(&mut session.new_clip.loop_once, "Once (unchecked = Loop)");
    if ui.button("Create").clicked()
        && let Err(e) = session.new_clip()
    {
        session.set_error(e);
    }
}

fn inspector_panel(ui: &mut Ui, session: &mut LabSession) {
    ui.heading("Clip");
    ui.horizontal(|ui| {
        ui.label("Duration");
        let resp = ui.text_edit_singleline(&mut session.duration_draft);
        if resp.lost_focus()
            && let Err(e) = session.commit_duration_draft()
        {
            session.set_error(e);
        }
        if ui.button("Apply").clicked()
            && let Err(e) = session.commit_duration_draft()
        {
            session.set_error(e);
        }
    });
    ui.horizontal(|ui| {
        ui.label("Loop");
        let loop_policy = session.document().loop_policy;
        if ui
            .selectable_label(loop_policy == LoopPolicy::Loop, "Loop")
            .clicked()
            && let Err(e) = session.set_loop_policy(LoopPolicy::Loop)
        {
            session.set_error(e);
        }
        if ui
            .selectable_label(loop_policy == LoopPolicy::Once, "Once")
            .clicked()
            && let Err(e) = session.set_loop_policy(LoopPolicy::Once)
        {
            session.set_error(e);
        }
    });
    if ui
        .button("Set Current Pose as Clip Start")
        .on_hover_text(
            "Write the displayed pose as keys at t = 0 so later keys interpolate from it.",
        )
        .clicked()
        && let Err(e) = session.set_current_pose_as_clip_start()
    {
        session.set_error(e);
    }
    ui.separator();
    ui.heading("Bones");
    egui::ScrollArea::vertical()
        .id_salt("lab_inspector_bones")
        .max_height(200.0)
        .show(ui, |ui| {
            for i in 0..BONE_COUNT {
                let bone = BoneIndex::from_u8(i);
                let label = HUMANOID_V0_BONE_LABELS[i as usize];
                let suffix = if bone == ROOT { " (not keyable)" } else { "" };
                let selected = session.selected_bone == Some(bone);
                if ui
                    .selectable_label(selected, format!("{label}{suffix}"))
                    .clicked()
                {
                    session.select_bone(bone);
                }
            }
        });

    if let Some(bone) = session.selected_bone {
        ui.separator();
        ui.heading("Transform");
        ui.label(format!("Bone: {}", bone_label(bone)));
        transform_inspector_row(ui, session, bone, ChannelKind::Rotation);
        if translation_authorable(bone) {
            transform_inspector_row(ui, session, bone, ChannelKind::TranslationX);
            transform_inspector_row(ui, session, bone, ChannelKind::TranslationY);
        } else {
            ui.weak("Translation: pelvis / torso / head only");
        }

        ui.separator();
        ui.heading("Channel");
        ui.horizontal(|ui| {
            for kind in ChannelKind::ALL {
                if !session.document().channel_visible(bone, kind) {
                    continue;
                }
                let selected = session.selected_channel == kind;
                if ui.selectable_label(selected, kind.label()).clicked() {
                    session.set_selected_channel(kind);
                }
            }
        });
        let can_add = session
            .document()
            .can_add_key(bone, session.selected_channel);
        ui.add_enabled_ui(can_add, |ui| {
            if ui.button("Add key at playhead").clicked()
                && let Err(e) = session.add_key_at_playhead()
            {
                session.set_error(e);
            }
        });
        if !can_add && bone == ROOT {
            ui.colored_label(Color32::GRAY, "root is not a clip channel.");
        } else if !can_add && session.selected_channel == ChannelKind::DepthAngle {
            ui.colored_label(Color32::GRAY, "depth is authored on limb bones only.");
        } else if !can_add {
            ui.colored_label(
                Color32::GRAY,
                "tx/ty add is limited to pelvis / torso / head.",
            );
        }

        let key_rows: Vec<_> = session
            .document()
            .track(bone)
            .map(|track| track.channel(session.selected_channel).to_vec())
            .unwrap_or_default();
        ui.label(format!("Keys ({})", key_rows.len()));
        for (i, key) in key_rows.iter().enumerate() {
            let selected = session.selected_key == Some(i);
            if ui
                .selectable_label(
                    selected,
                    format!("{:.2}  {:.4}  {:?}", key.time, key.value, key.interpolation),
                )
                .clicked()
            {
                session.select_key(i);
            }
        }

        let selected_key = session.selected_key.and_then(|index| {
            session
                .document()
                .track(bone)
                .and_then(|track| track.channel(session.selected_channel).get(index))
                .copied()
        });
        if let Some(key) = selected_key {
            let mut commit_draft = false;
            ui.horizontal(|ui| {
                ui.label("Time");
                let time_resp = ui.text_edit_singleline(&mut session.key_time_draft);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                commit_draft |= enter && (time_resp.has_focus() || time_resp.lost_focus());
            });
            ui.horizontal(|ui| {
                ui.label("Value");
                let value_resp = ui.text_edit_singleline(&mut session.key_value_draft);
                let enter = ui.input(|i| i.key_pressed(egui::Key::Enter));
                commit_draft |= ui.button("Apply key").clicked()
                    || (enter && (value_resp.has_focus() || value_resp.lost_focus()));
            });
            if commit_draft && let Err(e) = session.commit_key_drafts() {
                session.set_error(e);
            }
            ui.horizontal(|ui| {
                ui.label("Interp");
                let mut interp = key.interpolation;
                if ui
                    .selectable_label(interp == Interpolation::Linear, "Linear")
                    .clicked()
                {
                    interp = Interpolation::Linear;
                }
                if ui
                    .selectable_label(interp == Interpolation::Step, "Step")
                    .clicked()
                {
                    interp = Interpolation::Step;
                }
                if interp != key.interpolation {
                    let mut next = key;
                    next.interpolation = interp;
                    let kind = session.selected_channel;
                    if let Err(e) = session.mutate(
                        format!("Set interp — {}.{}", bone_label(bone), kind.token()),
                        |doc| doc.upsert_key(bone, kind, next),
                    ) {
                        session.set_error(e);
                    }
                }
            });
            if ui.button("Delete key").clicked()
                && let Err(e) = session.delete_selected_key()
            {
                session.set_error(e);
            }
        }
    }

    ui.separator();
    ui.heading("Markers");
    ui.horizontal(|ui| {
        ui.label("Name");
        ui.text_edit_singleline(&mut session.marker_name_draft);
    });
    ui.horizontal(|ui| {
        ui.label("Type");
        ui.text_edit_singleline(&mut session.marker_type_draft);
    });
    if ui.button("Add marker at playhead").clicked()
        && let Err(e) = session.add_marker_at_playhead()
    {
        session.set_error(e);
    }
    let markers: Vec<_> = session.document().markers.clone();
    for (i, marker) in markers.iter().enumerate() {
        let selected = session.selected_marker == Some(i);
        if ui
            .selectable_label(
                selected,
                format!(
                    "{:.2}  {}  {}",
                    marker.time, marker.name, marker.marker_type
                ),
            )
            .clicked()
        {
            session.selected_marker = Some(i);
        }
    }
    if ui.button("Delete marker").clicked()
        && let Err(e) = session.delete_selected_marker()
    {
        session.set_error(e);
    }

    ui.separator();
    ui.heading("History");
    let cursor = session.history.cursor();
    let labels: Vec<String> = session
        .history
        .entries()
        .iter()
        .map(|e| e.label.clone())
        .collect();
    egui::ScrollArea::vertical()
        .id_salt("lab_inspector_history")
        .show(ui, |ui| {
            for (i, label) in labels.iter().enumerate() {
                let mark = if i == cursor { "> " } else { "  " };
                if ui
                    .selectable_label(i == cursor, format!("{mark}{label}"))
                    .clicked()
                {
                    session.jump_history(i);
                }
            }
        });
}

fn timeline_panel(
    ui: &mut Ui,
    session: &mut LabSession,
    drag: &mut Option<ActiveDrag>,
    icons: &TimelineIcons,
) {
    ui.heading("Timeline / Dope Sheet");

    // Playback + time — icon pack; tooltips carry labels.
    ui.horizontal_wrapped(|ui| {
        let play_tex = if session.playing {
            &icons.pause
        } else {
            &icons.play
        };
        if icons::icon_button(ui, play_tex, "Toggle playback (Space)").clicked() {
            session.playing = !session.playing;
        }
        if icons::icon_toggle(
            ui,
            &icons.loop_toggle,
            session.loop_preview,
            "Loop preview playback",
        )
        .clicked()
        {
            session.loop_preview = !session.loop_preview;
        }
        if icons::icon_button(ui, &icons.prev_key, "Jump to previous visible key (,)").clicked() {
            session.goto_prev_key();
        }
        if icons::icon_button(ui, &icons.next_key, "Jump to next visible key (.)").clicked() {
            session.goto_next_key();
        }
        ui.label(format!("t = {:.2}", session.playhead));
        let duration = session.document().duration.max(0.01);
        let mut t = session.playhead;
        if ui
            .add_sized(
                [140.0, ui.spacing().interact_size.y],
                egui::Slider::new(&mut t, 0.0..=duration).show_value(false),
            )
            .changed()
        {
            session.playing = false;
            session.set_playhead(t);
        }
    });

    // Key authoring
    ui.horizontal_wrapped(|ui| {
        ui.weak("Keys:");
        let auto_on = session.auto_key;
        let auto_tex = if auto_on {
            &icons.auto_key_on
        } else {
            &icons.auto_key_off
        };
        if icons::icon_toggle(
            ui,
            auto_tex,
            auto_on,
            "Auto Key On/Off — On writes keys at playhead; Off previews until Set Key (Esc discards).",
        )
        .clicked()
        {
            session.auto_key = !session.auto_key;
            if session.auto_key && session.has_pending_pose() {
                session.status =
                    "Auto Key On — Set Key still needed for pending pose".to_string();
            }
        }
        if icons::icon_button(
            ui,
            &icons.set_key,
            "Commit pending / add selected channel (K)",
        )
        .clicked()
            && let Err(e) = session.set_key_explicit()
        {
            session.set_error(e);
        }
        if icons::icon_button(
            ui,
            &icons.set_bone_keys,
            "Key all authorable channels on selected bone",
        )
        .clicked()
            && let Err(e) = session.set_key_selected_bone()
        {
            session.set_error(e);
        }
        if session.has_pending_pose()
            && icons::icon_button(
                ui,
                &icons.discard_pose,
                "Drop uncommitted pose (Esc)",
            )
            .clicked()
        {
            session.discard_pending_pose();
        }
        let can_add = session.selected_bone.is_some_and(|bone| {
            session
                .document()
                .can_add_key(bone, session.selected_channel)
        });
        ui.add_enabled_ui(can_add, |ui| {
            if icons::icon_button(
                ui,
                &icons.add_key,
                "Insert selected channel at playhead",
            )
            .clicked()
                && let Err(e) = session.add_key_at_playhead()
            {
                session.set_error(e);
            }
        });
        ui.add_enabled_ui(
            !session.selected_keys.is_empty() || session.selected_key.is_some(),
            |ui| {
                if icons::icon_button(ui, &icons.delete_keys, "Delete selected keys (Delete)")
                    .clicked()
                    && let Err(e) = session.delete_selected_key()
                {
                    session.set_error(e);
                }
                if icons::icon_button(
                    ui,
                    &icons.duplicate_keys,
                    "Duplicate at playhead (Ctrl+D)",
                )
                .clicked()
                    && let Err(e) = session.duplicate_selection()
                {
                    session.set_error(e);
                }
            },
        );
    });

    // Clipboard / pose (keys vs pose kept distinct in tooltips)
    ui.horizontal_wrapped(|ui| {
        ui.weak("Clipboard:");
        if icons::icon_button(ui, &icons.copy_keys, "Copy selected keyframes (Ctrl+C)").clicked()
            && let Err(e) = session.copy_selection()
        {
            session.set_error(e);
        }
        if icons::icon_button(ui, &icons.paste_keys, "Paste keys (Ctrl+V)").clicked()
            && let Err(e) = session.paste_clipboard()
        {
            session.set_error(e);
        }
        if icons::icon_button(ui, &icons.copy_pose, "Copy full pose (Ctrl+Shift+C)").clicked() {
            session.copy_current_pose();
        }
        if icons::icon_button(
            ui,
            &icons.copy_bone_pose,
            "Copy selected bone pose (Ctrl+Shift+B)",
        )
        .clicked()
            && let Err(e) = session.copy_selected_bone_pose()
        {
            session.set_error(e);
        }
        if icons::icon_button(ui, &icons.paste_pose, "Paste pose (Ctrl+Shift+V)").clicked()
            && let Err(e) = session.paste_pose()
        {
            session.set_error(e);
        }
        if icons::icon_button(
            ui,
            &icons.paste_reversed,
            "Paste reversed (D − t). Values unchanged — return / breathing motion.",
        )
        .clicked()
            && let Err(e) = session.paste_clipboard_reversed()
        {
            session.set_error(e);
        }
        if icons::icon_button(ui, &icons.pose_to_start, "Write pose into keys at t=0").clicked()
            && let Err(e) = session.set_current_pose_as_clip_start()
        {
            session.set_error(e);
        }
    });

    // Selection + view + snap (track filters stay text — excluded from icon pack)
    ui.horizontal_wrapped(|ui| {
        ui.weak("Select:");
        if icons::icon_button(ui, &icons.select_at_playhead, "Select all keys at playhead")
            .clicked()
        {
            session.select_keys_at_playhead();
        }
        if icons::icon_button(ui, &icons.select_all_visible, "Select all visible (Ctrl+A)")
            .clicked()
        {
            session.select_all_visible_keys();
        }
        if icons::icon_button(ui, &icons.delete_at_playhead, "Delete all keys at playhead")
            .clicked()
            && let Err(e) = session.delete_keys_at_playhead()
        {
            session.set_error(e);
        }
        ui.separator();
        ui.weak("Tracks:");
        for filter in [
            TrackFilter::Animated,
            TrackFilter::All,
            TrackFilter::SelectedBone,
        ] {
            let selected = session.track_filter == filter;
            if ui
                .selectable_label(selected, filter.label())
                .on_hover_text("Which channel rows the dope sheet lists")
                .clicked()
            {
                session.track_filter = filter;
            }
        }
        ui.separator();
        if icons::icon_button(ui, &icons.frame_all, "Fit view to all keys").clicked() {
            session.frame_all_keys();
        }
        if icons::icon_button(ui, &icons.frame_selected, "Fit view to selected keys").clicked() {
            session.frame_selected_keys();
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.weak("Snap:");
        ui.checkbox(&mut session.snap.enabled, "Enabled");
        ui.checkbox(&mut session.snap.grid, "Grid");
        ui.checkbox(&mut session.snap.keys, "Keys");
        ui.checkbox(&mut session.snap.markers, "Markers");
        for step in GRID_STEPS {
            let selected = (session.snap.grid_step - step).abs() < 1e-6;
            if ui
                .selectable_label(selected, format!("{step:.2}s"))
                .clicked()
            {
                session.snap.grid_step = step;
            }
        }
        ui.weak("Ctrl+click add | Shift range | Ctrl+drag box | wheel zoom | Alt-drag pan");
    });

    session.sync_timeline_view_to_duration();
    let duration = session.document().duration.max(0.01);
    let view = session.timeline_view.clamped(duration);
    let doc = session.document().clone();
    let rows = channel_rows(
        &doc,
        session.selected_bone,
        session.selected_channel,
        session.track_filter,
        &session.collapsed_bones,
    );
    let sheet_w = ui.available_width().max(8.0);
    let header_h = RULER_H + MARKER_ROW_H;
    let (header_rect, header_resp) =
        ui.allocate_exact_size(Vec2::new(sheet_w, header_h), Sense::click_and_drag());
    let strip = TimelineStrip::from_sheet(
        header_rect.left(),
        header_rect.width(),
        duration,
        view.t0,
        view.t1,
    );
    paint_timeline_header(
        ui,
        header_rect,
        strip,
        duration,
        session.playhead,
        &doc,
        session.selected_marker,
    );

    let remaining = ui.available_height().max(80.0);
    let rows_h = (rows.len() as f32 * ROW_H).max(remaining);
    let box_now = match drag {
        Some(ActiveDrag::BoxSelect(state)) => ui
            .ctx()
            .pointer_latest_pos()
            .map(|p| (state.start, [p.x, p.y])),
        _ => None,
    };
    let body_inner = egui::ScrollArea::vertical()
        .id_salt("lab_dopesheet_rows")
        .auto_shrink([false, false])
        .max_height(remaining)
        .min_scrolled_height(remaining)
        .show(ui, |ui| {
            ui.set_min_width(sheet_w);
            ui.set_min_height(rows_h);
            let (body_rect, body_resp) =
                ui.allocate_exact_size(Vec2::new(sheet_w, rows_h), Sense::click_and_drag());
            let body_strip = TimelineStrip::from_sheet(
                body_rect.left(),
                body_rect.width(),
                duration,
                view.t0,
                view.t1,
            );
            paint_timeline_rows(ui, body_rect, body_strip, session, &doc, &rows, box_now);
            body_resp
        })
        .inner;

    // Timeline zoom / pan (editor view only — never mutates animation data).
    let pointer = ui.ctx().pointer_latest_pos();
    let over_timeline =
        pointer.is_some_and(|p| header_rect.contains(p) || body_inner.rect.contains(p));
    if over_timeline {
        let scroll = ui.ctx().input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.1 {
            let anchor = pointer
                .filter(|p| strip.contains_x(p.x))
                .map(|p| {
                    TimelineStrip::from_sheet(
                        header_rect.left(),
                        header_rect.width(),
                        duration,
                        view.t0,
                        view.t1,
                    )
                    .t_of(p.x)
                })
                .unwrap_or(session.playhead);
            let factor = if scroll > 0.0 { 1.12 } else { 1.0 / 1.12 };
            session.timeline_view.zoom_at(anchor, factor, duration);
        }
    }

    handle_timeline_input(
        session,
        drag,
        &doc,
        &rows,
        TimelineHitTarget {
            strip,
            rect: header_rect,
            resp: &header_resp,
        },
        TimelineHitTarget {
            strip: TimelineStrip::from_sheet(
                body_inner.rect.left(),
                body_inner.rect.width(),
                duration,
                view.t0,
                view.t1,
            ),
            rect: body_inner.rect,
            resp: &body_inner,
        },
        ui.ctx().input(|i| i.modifiers),
    );
}

fn paint_timeline_header(
    ui: &Ui,
    rect: Rect,
    strip: TimelineStrip,
    duration: f32,
    playhead: f32,
    doc: &purgatory_animation_lab::document::AnimDocument,
    selected_marker: Option<usize>,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(17, 22, 28));
    let ruler_y = rect.top();
    let marker_top = ruler_y + RULER_H;
    let marker_mid = marker_top + MARKER_ROW_H * 0.5;
    // Clip keys/ticks to the time strip so labels stay readable.
    let clip = Rect::from_min_max(
        Pos2::new(strip.x0, rect.top()),
        Pos2::new(strip.x1, rect.bottom()),
    );
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.left(), marker_top),
            Pos2::new(rect.right(), rect.bottom()),
        ),
        0.0,
        Color32::from_rgb(24, 20, 32),
    );
    // Sticky label column (does not scroll with time zoom/pan).
    painter.rect_filled(
        Rect::from_min_max(
            Pos2::new(rect.left(), rect.top()),
            Pos2::new(strip.x0, rect.bottom()),
        ),
        0.0,
        Color32::from_rgb(22, 26, 32),
    );
    painter.text(
        Pos2::new(rect.left() + 6.0, marker_mid),
        egui::Align2::LEFT_CENTER,
        "markers",
        egui::FontId::proportional(11.0),
        Color32::from_rgb(180, 140, 210),
    );
    painter.text(
        Pos2::new(rect.left() + 6.0, ruler_y + 2.0),
        egui::Align2::LEFT_TOP,
        format!("{:.2}–{:.2}", strip.view_t0, strip.view_t1),
        egui::FontId::proportional(10.0),
        Color32::from_rgb(125, 133, 144),
    );
    painter.text(
        Pos2::new(strip.x1 - 4.0, ruler_y + 2.0),
        egui::Align2::RIGHT_TOP,
        format!("dur {duration:.2}"),
        egui::FontId::proportional(10.0),
        Color32::from_rgb(90, 98, 110),
    );
    let span = strip.view_span();
    let tick_step = if span <= 0.25 {
        0.05
    } else if span <= 1.0 {
        0.10
    } else if span <= 4.0 {
        0.25
    } else {
        0.50
    };
    let mut tick = (strip.view_t0 / tick_step).floor() * tick_step;
    let time_painter = ui.painter().with_clip_rect(clip);
    while tick <= strip.view_t1 + 1e-4 {
        if tick >= -1e-4 {
            let x = strip.x_of(tick);
            time_painter.line_segment(
                [
                    Pos2::new(x, ruler_y + 12.0),
                    Pos2::new(x, ruler_y + RULER_H),
                ],
                Stroke::new(1.0, Color32::from_rgb(50, 58, 68)),
            );
            if (tick / tick_step).round() as i32 % 2 == 0 {
                time_painter.text(
                    Pos2::new(x, ruler_y + 1.0),
                    egui::Align2::CENTER_TOP,
                    format!("{tick:.2}"),
                    egui::FontId::proportional(9.0),
                    Color32::from_rgb(110, 118, 128),
                );
            }
        }
        tick += tick_step;
    }
    for (mi, marker) in doc.markers.iter().enumerate() {
        if !strip.time_visible(marker.time) {
            continue;
        }
        let x = strip.x_of(marker.time);
        let color = if selected_marker == Some(mi) {
            Color32::from_rgb(230, 180, 255)
        } else {
            Color32::from_rgb(180, 90, 220)
        };
        time_painter.circle_filled(Pos2::new(x, marker_mid), 5.0, color);
    }
    if strip.time_visible(playhead) || (playhead >= strip.view_t0 && playhead <= strip.view_t1) {
        let play_x = strip.x_of(playhead);
        time_painter.line_segment(
            [
                Pos2::new(play_x, rect.top()),
                Pos2::new(play_x, rect.bottom()),
            ],
            Stroke::new(1.5, Color32::from_rgb(47, 129, 247)),
        );
    }
}

fn paint_timeline_rows(
    ui: &Ui,
    rect: Rect,
    strip: TimelineStrip,
    session: &LabSession,
    doc: &purgatory_animation_lab::document::AnimDocument,
    rows: &[purgatory_animation_lab::timeline::ChannelRow],
    box_select: Option<([f32; 2], [f32; 2])>,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, Color32::from_rgb(17, 22, 28));
    let clip = Rect::from_min_max(
        Pos2::new(strip.x0, rect.top()),
        Pos2::new(strip.x1, rect.bottom()),
    );
    let time_painter = ui.painter().with_clip_rect(clip);
    if rows.is_empty() {
        painter.text(
            Pos2::new(rect.center().x, rect.top() + 28.0),
            egui::Align2::CENTER_CENTER,
            "No visible tracks — select a bone or switch filter / expand collapsed bones",
            egui::FontId::proportional(13.0),
            Color32::from_rgb(125, 133, 144),
        );
    }
    for (row_i, row) in rows.iter().copied().enumerate() {
        let y0 = rect.top() + row_i as f32 * ROW_H;
        let y1 = y0 + ROW_H;
        let mid = y0 + ROW_H * 0.5;
        let selected_row =
            session.selected_bone == Some(row.bone) && session.selected_channel == row.kind;
        if selected_row {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(rect.left(), y0), Pos2::new(rect.right(), y1)),
                0.0,
                Color32::from_rgb(28, 36, 48),
            );
        } else if row_i % 2 == 1 {
            painter.rect_filled(
                Rect::from_min_max(Pos2::new(rect.left(), y0), Pos2::new(rect.right(), y1)),
                0.0,
                Color32::from_rgb(19, 24, 31),
            );
        }
        // Sticky channel label column.
        painter.rect_filled(
            Rect::from_min_max(Pos2::new(rect.left(), y0), Pos2::new(strip.x0, y1)),
            0.0,
            if selected_row {
                Color32::from_rgb(32, 40, 52)
            } else {
                Color32::from_rgb(22, 26, 32)
            },
        );
        let collapsed = session.collapsed_bones.contains(&row.bone);
        let twist = if collapsed { "+" } else { "-" };
        // Draw collapse affordance only on the first channel of each bone group.
        let show_twist = row_i == 0 || rows[row_i - 1].bone != row.bone;
        let label = if show_twist {
            format!("[{twist}] {}", channel_row_label(row))
        } else {
            format!("    {}", channel_row_label(row))
        };
        let label_color = if row.has_keys {
            Color32::from_rgb(210, 216, 224)
        } else {
            Color32::from_rgb(120, 128, 138)
        };
        painter.text(
            Pos2::new(rect.left() + 4.0, mid),
            egui::Align2::LEFT_CENTER,
            label,
            egui::FontId::proportional(11.0),
            label_color,
        );
        if let Some(track) = doc.track(row.bone) {
            for (ki, key) in track.channel(row.kind).iter().enumerate() {
                if !strip.time_visible(key.time) {
                    continue;
                }
                let x = strip.x_of(key.time);
                let key_ref = KeyRef::from_key(row.bone, row.kind, key.time);
                let selected = session.selected_keys.contains(&key_ref)
                    || (selected_row && session.selected_key == Some(ki));
                let color = if selected {
                    Color32::from_rgb(255, 200, 80)
                } else if row.has_keys {
                    Color32::from_rgb(90, 180, 220)
                } else {
                    Color32::from_rgb(70, 120, 150)
                };
                let radius = if selected { 6.0 } else { 5.0 };
                time_painter.circle_filled(Pos2::new(x, mid), radius, color);
                if selected {
                    time_painter.circle_stroke(
                        Pos2::new(x, mid),
                        radius + 1.0,
                        Stroke::new(1.0, Color32::from_rgb(255, 240, 180)),
                    );
                }
            }
        }
    }
    if strip.time_visible(session.playhead) {
        let play_x = strip.x_of(session.playhead);
        time_painter.line_segment(
            [
                Pos2::new(play_x, rect.top()),
                Pos2::new(play_x, rect.bottom()),
            ],
            Stroke::new(1.5, Color32::from_rgb(47, 129, 247)),
        );
    }
    if let Some((a, b)) = box_select {
        let r = Rect::from_two_pos(Pos2::new(a[0], a[1]), Pos2::new(b[0], b[1]));
        painter.rect_filled(r, 0.0, Color32::from_rgba_unmultiplied(47, 129, 247, 40));
        painter.rect_stroke(
            r,
            0.0,
            Stroke::new(1.0, Color32::from_rgb(47, 129, 247)),
            egui::StrokeKind::Inside,
        );
    }
}

fn handle_timeline_input(
    session: &mut LabSession,
    drag: &mut Option<ActiveDrag>,
    doc: &purgatory_animation_lab::document::AnimDocument,
    rows: &[purgatory_animation_lab::timeline::ChannelRow],
    header: TimelineHitTarget<'_>,
    body: TimelineHitTarget<'_>,
    modifiers: egui::Modifiers,
) {
    let header_strip = header.strip;
    let header_rect = header.rect;
    let header_resp = header.resp;
    let body_rect = body.rect;
    let body_resp = body.resp;
    let body_strip = body.strip;
    let marker_mid = header_rect.top() + RULER_H + MARKER_ROW_H * 0.5;
    let header_ptr = header_resp.interact_pointer_pos().map(|p| [p.x, p.y]);
    let body_ptr = body_resp.interact_pointer_pos().map(|p| [p.x, p.y]);
    let hit_mark = header_ptr.and_then(|p| hit_marker(header_strip, marker_mid, p, doc));
    let hit_key = body_ptr.and_then(|p| hit_channel_key(body_strip, rows, body_rect.top(), p, doc));
    let duration = doc.duration.max(0.01);

    if header_resp.clicked()
        && let Some(pos) = header_ptr
    {
        if let Some(mi) = hit_mark {
            session.selected_marker = Some(mi);
        } else if header_strip.contains_x(pos[0]) {
            session.playing = false;
            session.set_playhead(header_strip.t_of(pos[0]));
        }
    }
    if body_resp.clicked()
        && let Some(pos) = body_ptr
    {
        // Label column: collapse bone or clear selection — never mutates keys.
        if pos[0] < body_strip.x0 {
            let row_i = ((pos[1] - body_rect.top()) / ROW_H).floor() as isize;
            if row_i >= 0
                && (row_i as usize) < rows.len()
                && let Some(row) = rows.get(row_i as usize)
            {
                let show_twist = row_i == 0 || rows[row_i as usize - 1].bone != row.bone;
                if show_twist && pos[0] < body_rect.left() + 18.0 {
                    session.toggle_bone_collapsed(row.bone);
                } else {
                    session.select_bone(row.bone);
                    session.selected_channel = row.kind;
                }
            } else if !modifiers.ctrl {
                session.clear_key_selection();
            }
        } else if let Some((bone, kind, ki)) = hit_key {
            let time = doc
                .track(bone)
                .and_then(|tr| tr.channel(kind).get(ki))
                .map(|k| k.time)
                .unwrap_or(0.0);
            let key_ref = KeyRef::from_key(bone, kind, time);
            if modifiers.ctrl {
                session.toggle_selection(key_ref);
            } else if modifiers.shift {
                if let Some(anchor) = session.selection_anchor {
                    let ranged = keys_in_range(rows, doc, anchor, key_ref);
                    session.replace_selection(ranged, Some(key_ref));
                } else {
                    session.select_bone(bone);
                    session.selected_channel = kind;
                    session.select_key(ki);
                }
            } else {
                session.select_bone(bone);
                session.selected_channel = kind;
                session.select_key(ki);
            }
        } else if body_strip.contains_x(pos[0]) {
            session.playing = false;
            session.set_playhead(body_strip.t_of(pos[0]));
            if !modifiers.ctrl {
                session.clear_key_selection();
            }
        } else if !modifiers.ctrl {
            session.clear_key_selection();
        }
    }

    if drag.is_none() && body_resp.drag_started() {
        if modifiers.alt {
            if let Some(pos) = body_ptr {
                *drag = Some(ActiveDrag::PanTimeline { last_x: pos[0] });
            }
        } else if let Some((bone, kind, ki, old_time)) = hit_key.and_then(|(bone, kind, ki)| {
            doc.track(bone)
                .and_then(|tr| tr.channel(kind).get(ki))
                .map(|k| (bone, kind, ki, k.time))
        }) {
            let key_ref = KeyRef::from_key(bone, kind, old_time);
            if !session.selected_keys.contains(&key_ref) {
                session.select_bone(bone);
                session.selected_channel = kind;
                session.select_key(ki);
            }
            let origins: Vec<(KeyRef, f32)> = session
                .selection_refs()
                .into_iter()
                .filter_map(|r| {
                    doc.track(r.bone).and_then(|tr| {
                        tr.channel(r.kind)
                            .iter()
                            .find(|k| times_equal(k.time, r.time()))
                            .map(|k| (r, k.time))
                    })
                })
                .collect();
            let n = origins.len();
            session.begin_transaction(format!("Move {n} key(s)"));
            *drag = Some(ActiveDrag::MoveKeys(KeyTimeDrag {
                origins,
                grab_time: old_time,
            }));
        } else if modifiers.ctrl {
            if let Some(pos) = body_ptr {
                *drag = Some(ActiveDrag::BoxSelect(BoxSelectDrag { start: pos }));
            }
        } else if body_ptr.is_some_and(|p| body_strip.contains_x(p[0])) {
            session.playing = false;
            *drag = Some(ActiveDrag::ScrubPlayhead);
            if let Some(pos) = body_ptr {
                session.set_playhead(body_strip.t_of(pos[0]));
            }
        }
    }
    if drag.is_none() && header_resp.drag_started() {
        if modifiers.alt {
            if let Some(pos) = header_ptr {
                *drag = Some(ActiveDrag::PanTimeline { last_x: pos[0] });
            }
        } else if header_ptr.is_some_and(|p| header_strip.contains_x(p[0])) && hit_mark.is_none() {
            session.playing = false;
            *drag = Some(ActiveDrag::ScrubPlayhead);
            if let Some(pos) = header_ptr {
                session.set_playhead(header_strip.t_of(pos[0]));
            }
        }
    }

    let drag_pos = body_resp
        .interact_pointer_pos()
        .or_else(|| header_resp.interact_pointer_pos());
    if let Some(ActiveDrag::MoveKeys(state)) = drag.as_mut()
        && (body_resp.dragged() || header_resp.dragged())
        && let Some(pos) = drag_pos
        && body_strip.contains_x(pos.x)
    {
        let t = body_strip.t_of(pos.x);
        let _ = session.preview_batch_move(&state.origins, state.grab_time, t);
    }
    if let Some(ActiveDrag::PanTimeline { last_x }) = drag.as_mut()
        && (body_resp.dragged() || header_resp.dragged())
        && let Some(pos) = drag_pos
    {
        let dx = pos.x - *last_x;
        *last_x = pos.x;
        let w = (body_strip.x1 - body_strip.x0).max(1.0);
        let dt = -dx / w * body_strip.view_span();
        session.timeline_view.pan_by(dt, duration);
    }
    if let Some(ActiveDrag::ScrubPlayhead) = drag
        && (body_resp.dragged() || header_resp.dragged())
        && let Some(pos) = drag_pos
    {
        let strip = if header_rect.contains(pos) {
            header_strip
        } else {
            body_strip
        };
        if strip.contains_x(pos.x) {
            session.set_playhead(strip.t_of(pos.x));
        }
    }
    if body_resp.drag_stopped() || header_resp.drag_stopped() {
        match drag {
            Some(ActiveDrag::MoveKeys(_)) => {
                // Key moves always write the document (independent of Auto Key).
                if let Err(e) = session.commit_transaction_document() {
                    session.set_error(e);
                    session.cancel_transaction();
                }
                *drag = None;
            }
            Some(ActiveDrag::BoxSelect(state)) => {
                if let Some(pos) = body_ptr.or(Some(state.start)) {
                    let hits =
                        keys_in_rect(body_strip, rows, body_rect.top(), state.start, pos, doc);
                    let refs: Vec<KeyRef> = hits
                        .into_iter()
                        .filter_map(|(bone, kind, ki)| {
                            doc.track(bone)
                                .and_then(|tr| tr.channel(kind).get(ki))
                                .map(|k| KeyRef::from_key(bone, kind, k.time))
                        })
                        .collect();
                    let primary = refs.last().copied();
                    session.replace_selection(refs, primary);
                }
                *drag = None;
            }
            Some(ActiveDrag::ScrubPlayhead) | Some(ActiveDrag::PanTimeline { .. }) => {
                *drag = None;
            }
            _ => {}
        }
    }
}

fn preview_panel(
    ui: &mut Ui,
    session: &mut LabSession,
    drag: &mut Option<ActiveDrag>,
    overlays: &mut PreviewOverlays,
    viewport: &mut ViewportEditState,
) {
    ui.horizontal(|ui| {
        ui.heading("Preview");
        ui.separator();
        for candidate in [
            ViewportTool::Select,
            ViewportTool::Rotate,
            ViewportTool::Translate,
        ] {
            let selected = viewport.tool == candidate;
            let shortcut = match candidate {
                ViewportTool::Select => "Q",
                ViewportTool::Translate => "W",
                ViewportTool::Rotate => "E",
            };
            if ui
                .selectable_label(selected, format!("{} ({shortcut})", candidate.label()))
                .on_hover_text(match candidate {
                    ViewportTool::Select => "Pick bones without editing transforms",
                    ViewportTool::Rotate => "Drag the rotation ring gizmo",
                    ViewportTool::Translate => "Drag axis / free translation handles",
                })
                .clicked()
            {
                viewport.tool = candidate;
                viewport.pending_gizmo = None;
            }
        }
        ui.separator();
        if ui
            .button("Frame")
            .on_hover_text("Frame Character / Fit View")
            .clicked()
        {
            viewport.nav.frame_character();
        }
        if ui.button("Reset View").clicked() {
            viewport.nav.reset();
        }
        ui.weak("Wheel zoom · MMB / Alt+LMB pan · Shift fine · Ctrl angle snap · Esc cancel");
        if session.selected_bone.is_some() && viewport.tool == ViewportTool::Select {
            ui.colored_label(
                Color32::from_rgb(230, 200, 80),
                "Bone selected — press E to Rotate or W to Translate, then drag the gizmo",
            );
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut session.mirror_left, "Facing Left");
        ui.checkbox(&mut overlays.show_master_v1, "Character")
            .on_hover_text("Development Master V1 (shared presentation path)");
        ui.checkbox(&mut overlays.show_debug_placeholders, "Debug body")
            .on_hover_text("Phase-4 colored placeholders (authoring diagnostic only)");
        ui.checkbox(&mut overlays.show_engine_rig, "Engine Rig")
            .on_hover_text("Engine WorldPose joints (authoring / stored transform space)");
        ui.checkbox(&mut overlays.show_art_rig, "Art Rig")
            .on_hover_text(
                "Art-retargeted joints at Master V1 presentation scale (matches Character paint)",
            );
        ui.checkbox(&mut overlays.show_headwear_proof, "Headwear proof")
            .on_hover_text(headwear_proof::VISUAL_KEY);
        ui.checkbox(&mut overlays.show_practice_sword, "Show Sword")
            .on_hover_text(practice_sword_proof::VISUAL_KEY);
        ui.checkbox(&mut overlays.show_guides, "Guides");
        ui.separator();
        ui.checkbox(&mut session.joint_snap.enabled, "Joint Snap")
            .on_hover_text(
                "Sticky angle snap while rotating (Ctrl forces 5°). Independent of Timeline Snap.",
            );
        for step in JOINT_SNAP_STEPS_DEG {
            let selected = (session.joint_snap.step_deg - step).abs() < 1e-6;
            if ui
                .selectable_label(selected, format!("{step:.0}°"))
                .clicked()
            {
                session.joint_snap.step_deg = step;
            }
        }
        if let Some(text) = viewport.transform_readout.as_ref() {
            ui.separator();
            ui.colored_label(Color32::from_rgb(120, 200, 255), text);
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut session.transition_enabled, "Transition");
        let files = session.list_files();
        let current = session
            .transition_b
            .as_ref()
            .and_then(|(p, _)| p.file_name())
            .and_then(|s| s.to_str())
            .unwrap_or("(select B)");
        egui::ComboBox::from_id_salt("lab_transition_b")
            .selected_text(current)
            .show_ui(ui, |ui| {
                for path in files {
                    let name = path
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("clip.anim")
                        .to_string();
                    let selected = session
                        .transition_b
                        .as_ref()
                        .is_some_and(|(p, _)| p == &path);
                    if ui.selectable_label(selected, name).clicked() {
                        match session.set_transition_clip(path) {
                            Ok(()) => session.transition_enabled = true,
                            Err(e) => session.set_error(e),
                        }
                    }
                }
            });
        ui.label("dur");
        ui.add(egui::Slider::new(&mut session.transition_duration, 0.05..=2.0).show_value(true));
        ui.label("α");
        if ui
            .add(egui::Slider::new(&mut session.transition_alpha, 0.0..=1.0).show_value(true))
            .changed()
        {
            session.transition_playing = false;
        }
        if ui
            .button(if session.transition_playing {
                "Pause A→B"
            } else {
                "Play A→B"
            })
            .clicked()
        {
            if session.transition_b.is_none() {
                session.set_error("select a valid clip B for transition preview");
                session.transition_playing = false;
            } else if !session.transition_playing {
                session.playing = false;
                session.transition_alpha = 0.0;
                session.transition_playing = true;
                session.transition_enabled = true;
            } else {
                session.transition_playing = false;
            }
        }
    });
    let pose = match session.preview_pose() {
        Ok(p) => p,
        Err(e) => {
            ui.colored_label(Color32::from_rgb(210, 80, 80), e);
            return;
        }
    };
    let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::click_and_drag());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, Color32::from_rgb(11, 14, 20));

    let def = humanoid_v0();
    if overlays.show_master_v1 {
        MasterV1Textures::ensure(ui.ctx(), &mut overlays.master_v1_textures);
    }
    if overlays.show_headwear_proof {
        ensure_headwear_texture(ui.ctx(), &mut overlays.headwear_texture);
    }
    if overlays.show_practice_sword {
        ensure_sword_texture(
            ui.ctx(),
            &mut overlays.sword_texture,
            &mut overlays.sword_size_px,
            &mut overlays.sword_load_error,
        );
    }
    let cam = viewport
        .nav
        .compose(rect.left(), rect.top(), rect.width(), rect.height());
    let root_x = root_translation(&pose.world)[0];
    let mirror = session.mirror_left;
    let to_screen = |xy: [f32; 2]| {
        let world = if mirror { mirror_x(xy, root_x) } else { xy };
        let p = cam.to_canvas(world);
        Pos2::new(p[0], p[1])
    };
    let to_skel = |p: Pos2| {
        let w = cam.to_world([p.x, p.y]);
        if mirror { mirror_x(w, root_x) } else { w }
    };
    let to_present_screen = |xy: [f32; 2]| {
        let p = cam.to_canvas(xy);
        Pos2::new(p[0], p[1])
    };
    let to_present = |p: Pos2| cam.to_world([p.x, p.y]);

    let art_joints = if overlays.show_art_rig {
        art_rig_joints(&pose.local, session.mirror_left)
    } else {
        None
    };
    let use_art_pick = overlays.show_art_rig;
    let art_root_x = art_joints
        .as_ref()
        .and_then(|joints| joints.get(ROOT.as_u8() as usize).map(|xy| xy[0]))
        .unwrap_or(root_x);
    let art_angle_point = |xy: [f32; 2]| {
        if mirror { mirror_x(xy, art_root_x) } else { xy }
    };

    // Navigation: wheel zoom + middle-mouse / Alt+LMB pan (not document history).
    if response.hovered() {
        let scroll = ui.ctx().input(|i| i.smooth_scroll_delta.y);
        if scroll.abs() > 0.0
            && let Some(pos) = ui.ctx().pointer_interact_pos()
        {
            let factor = if scroll > 0.0 { 1.1 } else { 1.0 / 1.1 };
            viewport.nav.zoom_at_cursor(
                rect.left(),
                rect.top(),
                rect.width(),
                rect.height(),
                [pos.x, pos.y],
                factor,
            );
        }
    }

    if overlays.show_guides {
        draw_guides(&painter, rect, to_screen);
    }
    if overlays.show_master_v1 {
        match (
            deform_for_preview(&pose.world, session.mirror_left),
            overlays.master_v1_textures.as_ref(),
        ) {
            (Some(drawn), Some(textures)) => paint_master_v1(&painter, &cam, &drawn, textures),
            (None, _) => {
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "Master V1 deform failed",
                    egui::FontId::proportional(14.0),
                    Color32::from_rgb(210, 80, 80),
                );
            }
            _ => {}
        }
    }
    if overlays.show_debug_placeholders {
        draw_placeholders(
            &painter,
            def,
            &pose.world,
            to_screen,
            session.selected_bone,
            overlays.show_headwear_proof,
            overlays.headwear_texture.as_ref(),
        );
    } else if overlays.show_headwear_proof {
        draw_headwear_sprite(
            &painter,
            &pose.world,
            to_screen,
            overlays.headwear_texture.as_ref(),
        );
    }
    // Weapon overlay after body/headwear, before skeleton diagnostics.
    if overlays.show_practice_sword {
        if let Some(err) = overlays.sword_load_error.as_ref() {
            painter.text(
                Pos2::new(rect.left() + 8.0, rect.top() + 8.0),
                egui::Align2::LEFT_TOP,
                format!("Show Sword: {err}"),
                egui::FontId::proportional(13.0),
                Color32::from_rgb(210, 80, 80),
            );
        } else {
            draw_sword_sprite(
                &painter,
                &pose.world,
                to_screen,
                overlays.sword_texture.as_ref(),
                overlays.sword_size_px,
            );
        }
    }
    let body_on = overlays.show_master_v1 || overlays.show_debug_placeholders;
    if overlays.show_engine_rig {
        draw_skeleton(
            &painter,
            def,
            &pose.world,
            to_screen,
            session.selected_bone,
            body_on || overlays.show_art_rig,
            RigOverlayStyle::Engine,
        );
    }
    if overlays.show_art_rig
        && let Some(joints) = art_joints.as_ref()
    {
        draw_skeleton_joints(
            &painter,
            def,
            joints,
            to_present_screen,
            session.selected_bone,
            body_on || overlays.show_engine_rig,
            RigOverlayStyle::Art,
        );
    }

    // Selected joint in the active pick space (for gizmos).
    let selected_joint_present = session.selected_bone.and_then(|bone| {
        if use_art_pick {
            art_joints
                .as_ref()
                .and_then(|j| j.get(bone.as_usize()).copied())
        } else {
            pose.world.get(bone).map(|xf| {
                let t = xf.translation;
                if mirror { mirror_x(t, root_x) } else { t }
            })
        }
    });
    if let Some(joint_xy) = selected_joint_present {
        let joint_canvas = if use_art_pick {
            to_present_screen(joint_xy)
        } else {
            // joint_xy already mirrored for display when Engine + Facing Left
            let p = cam.to_canvas(joint_xy);
            Pos2::new(p[0], p[1])
        };
        let translation_ok = session.selected_bone.is_some_and(translation_authorable);
        draw_transform_gizmo(
            &painter,
            joint_canvas,
            viewport.tool,
            translation_ok,
            session.selected_bone,
        );
    }

    let editing_blocked = session.playing || session.transition_playing;
    let modifiers = ui.ctx().input(|i| i.modifiers);

    // Click: bone select only (never starts a transform).
    if response.clicked()
        && !matches!(
            drag,
            Some(ActiveDrag::Rotate(_)) | Some(ActiveDrag::Translate(_))
        )
        && let Some(pos) = response.interact_pointer_pos()
    {
        let picked = if use_art_pick {
            art_joints
                .as_ref()
                .and_then(|joints| pick_bone_at_joints(joints, to_present(pos), 0.09))
        } else {
            pick_bone(&pose.world, to_skel(pos), 0.08)
        };
        if let Some(bone) = picked {
            session.select_bone(bone);
        }
    }

    // Capture gizmo on pointer-down — before egui's drag threshold moves the cursor.
    if drag.is_none()
        && !editing_blocked
        && viewport.tool != ViewportTool::Select
        && response.hovered()
        && ui.ctx().input(|i| i.pointer.primary_pressed())
        && let Some(bone) = session.selected_bone
        && let Some(joint_xy) = selected_joint_present
        && let Some(pos) = response.interact_pointer_pos()
    {
        let joint_canvas = if use_art_pick {
            let p = to_present_screen(joint_xy);
            [p.x, p.y]
        } else {
            let p = cam.to_canvas(joint_xy);
            [p[0], p[1]]
        };
        viewport.pending_gizmo = hit_gizmo(
            viewport.tool,
            joint_canvas,
            [pos.x, pos.y],
            translation_authorable(bone),
        );
    }
    if !ui.ctx().input(|i| i.pointer.primary_down()) && drag.is_none() {
        viewport.pending_gizmo = None;
    }

    // Drag start: pan, or gizmo handle captured at pointer-down (not post-threshold pos).
    if drag.is_none()
        && response.drag_started()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let middle = ui
            .ctx()
            .input(|i| i.pointer.button_down(egui::PointerButton::Middle));
        let alt_pan = modifiers.alt;
        if middle || alt_pan {
            viewport.pending_gizmo = None;
            *drag = Some(ActiveDrag::PanView {
                last_canvas: [pos.x, pos.y],
            });
        } else if !editing_blocked
            && viewport.tool != ViewportTool::Select
            && let Some(bone) = session.selected_bone
            && let Some(joint_xy) = selected_joint_present
        {
            let joint_canvas = if use_art_pick {
                let p = to_present_screen(joint_xy);
                [p.x, p.y]
            } else {
                let p = cam.to_canvas(joint_xy);
                [p[0], p[1]]
            };
            // Prefer press-time capture; fall back to egui press_origin hit-test.
            let press = ui.ctx().input(|i| i.pointer.press_origin()).unwrap_or(pos);
            let tool = viewport.tool;
            let handle = viewport.pending_gizmo.take().or_else(|| {
                resolve_gizmo_press(
                    tool,
                    joint_canvas,
                    [press.x, press.y],
                    [pos.x, pos.y],
                    translation_authorable(bone),
                )
            });
            match handle {
                Some(GizmoHandle::RotateRing)
                    if channel_authorable(bone, ChannelKind::Rotation)
                        && let Some(local) = pose.local.get(bone) =>
                {
                    let pointer_space = if use_art_pick {
                        art_angle_point(to_present(pos))
                    } else {
                        to_skel(pos)
                    };
                    let joint_space = if use_art_pick {
                        art_angle_point(joint_xy)
                    } else if mirror {
                        // joint_xy display-mirrored; angle math needs engine space.
                        mirror_x(joint_xy, root_x)
                    } else {
                        joint_xy
                    };
                    session.begin_transaction(format!("Rotate bone — {}", bone_label(bone)));
                    *drag = Some(ActiveDrag::Rotate(RotationDrag {
                        bone,
                        joint: joint_space,
                        last_mouse_angle: angle_about(joint_space, pointer_space),
                        accum_delta: 0.0,
                        start_local: local.rotation,
                        use_art: use_art_pick,
                    }));
                }
                Some(
                    handle @ (GizmoHandle::TranslateX
                    | GizmoHandle::TranslateY
                    | GizmoHandle::TranslateFree),
                ) if translation_authorable(bone)
                    && let Some(local) = pose.local.get(bone) =>
                {
                    let pointer_space = if use_art_pick {
                        to_present(pos)
                    } else {
                        to_skel(pos)
                    };
                    session.begin_transaction(format!("Translate bone — {}", bone_label(bone)));
                    *drag = Some(ActiveDrag::Translate(TranslationDrag {
                        bone,
                        handle,
                        last_pointer: pointer_space,
                        accum_delta: [0.0, 0.0],
                        start_local: local.translation,
                        use_art: use_art_pick,
                    }));
                }
                _ => {}
            }
        }
    }

    if response.dragged()
        && let Some(pos) = response.interact_pointer_pos()
    {
        let fine = modifiers.shift;
        let ctrl = modifiers.ctrl;
        match drag.as_mut() {
            Some(ActiveDrag::PanView { last_canvas }) => {
                let delta = [pos.x - last_canvas[0], pos.y - last_canvas[1]];
                viewport.nav.pan_by_pixels(delta);
                *last_canvas = [pos.x, pos.y];
            }
            Some(ActiveDrag::Rotate(state)) => {
                let pointer = if state.use_art {
                    art_angle_point(to_present(pos))
                } else {
                    to_skel(pos)
                };
                let angle = angle_about(state.joint, pointer);
                let step = normalize_angle_delta(angle - state.last_mouse_angle);
                state.last_mouse_angle = angle;
                state.accum_delta += precision_step(step, fine);
                let continuous = state.start_local + state.accum_delta;
                let local = apply_rotation_snap(continuous, ctrl, session.joint_snap);
                viewport.transform_readout = Some(format!("{:.1}°", local.to_degrees()));
                if let Err(e) =
                    session.apply_direct_rotation_working(state.bone, local, state.start_local)
                {
                    session.set_error(e);
                }
            }
            Some(ActiveDrag::Translate(state)) => {
                let pointer = if state.use_art {
                    to_present(pos)
                } else {
                    to_skel(pos)
                };
                let raw = [
                    pointer[0] - state.last_pointer[0],
                    pointer[1] - state.last_pointer[1],
                ];
                state.last_pointer = pointer;
                let stepped = precision_step2(raw, fine);
                let constrained = constrain_translation_delta(state.handle, stepped);
                state.accum_delta[0] += constrained[0];
                state.accum_delta[1] += constrained[1];
                // Desired presentation / engine-world joint = start joint + accum_delta.
                let start_joint_display = if state.use_art {
                    art_joints
                        .as_ref()
                        .and_then(|j| j.get(state.bone.as_usize()).copied())
                        .unwrap_or([0.0, 0.0])
                } else {
                    pose.world
                        .get(state.bone)
                        .map(|xf| xf.translation)
                        .unwrap_or([0.0, 0.0])
                };
                // During drag, pose.local already reflects working doc — use start from transaction.
                // Prefer converting start_local → current desired by applying accum in display space
                // onto the joint position implied by start (before).
                let before_eval = session.transaction.as_ref().and_then(|tx| {
                    purgatory_animation_lab::preview::evaluate_document(
                        &tx.before,
                        session.playhead,
                    )
                    .ok()
                });
                let (start_display, before_local, before_world) = match before_eval {
                    Some(p) => {
                        let display = if state.use_art {
                            art_rig_joints(&p.local, session.mirror_left)
                                .and_then(|j| j.get(state.bone.as_usize()).copied())
                                .unwrap_or(start_joint_display)
                        } else {
                            p.world
                                .get(state.bone)
                                .map(|xf| xf.translation)
                                .unwrap_or(start_joint_display)
                        };
                        (display, p.local, p.world)
                    }
                    None => (
                        [
                            start_joint_display[0] - state.accum_delta[0],
                            start_joint_display[1] - state.accum_delta[1],
                        ],
                        pose.local.clone(),
                        pose.world.clone(),
                    ),
                };
                let desired_display = [
                    start_display[0] + state.accum_delta[0],
                    start_display[1] + state.accum_delta[1],
                ];
                let set_x = matches!(
                    state.handle,
                    GizmoHandle::TranslateX | GizmoHandle::TranslateFree
                );
                let set_y = matches!(
                    state.handle,
                    GizmoHandle::TranslateY | GizmoHandle::TranslateFree
                );
                let local_xy = if state.use_art {
                    engine_local_translation_from_presentation(
                        &before_local,
                        state.bone,
                        desired_display,
                        session.mirror_left,
                    )
                } else {
                    engine_local_translation_from_engine_world(
                        &before_world,
                        state.bone,
                        desired_display,
                    )
                };
                if let Some(local_xy) = local_xy {
                    viewport.transform_readout =
                        Some(format!("tx {:.3}  ty {:.3}", local_xy[0], local_xy[1]));
                    if let Err(e) = session.apply_direct_translation_working(
                        state.bone,
                        local_xy,
                        state.start_local,
                        set_x,
                        set_y,
                    ) {
                        session.set_error(e);
                    }
                }
            }
            _ => {}
        }
    }

    if response.drag_stopped() {
        viewport.pending_gizmo = None;
        match drag.take() {
            Some(ActiveDrag::Rotate(_)) | Some(ActiveDrag::Translate(_)) => {
                if let Err(e) = session.commit_transaction() {
                    session.set_error(e);
                }
                viewport.transform_readout = None;
            }
            Some(ActiveDrag::PanView { .. }) => {}
            other => *drag = other,
        }
    }
}

fn draw_transform_gizmo(
    painter: &egui::Painter,
    joint: Pos2,
    tool: ViewportTool,
    translation_ok: bool,
    _selected: Option<BoneIndex>,
) {
    match tool {
        // Selection alone is shown on the rig overlay (cyan joint). Do not draw a
        // transform-looking halo here — that made Select look like an active gizmo.
        ViewportTool::Select => {}
        ViewportTool::Rotate => {
            let ring = Color32::from_rgb(255, 210, 60);
            painter.circle_stroke(joint, ROTATE_RING_RADIUS_PX, Stroke::new(3.0, ring));
            painter.circle_stroke(
                joint,
                ROTATE_RING_RADIUS_PX - 4.0,
                Stroke::new(1.5, Color32::from_rgba_unmultiplied(255, 210, 60, 120)),
            );
            // Pivot marker distinct from selection cyan.
            painter.circle_filled(joint, 4.0, ring);
            painter.text(
                Pos2::new(joint.x + ROTATE_RING_RADIUS_PX + 8.0, joint.y),
                egui::Align2::LEFT_CENTER,
                "drag ring",
                egui::FontId::proportional(11.0),
                ring,
            );
        }
        ViewportTool::Translate => {
            if !translation_ok {
                painter.text(
                    Pos2::new(joint.x + 10.0, joint.y - 10.0),
                    egui::Align2::LEFT_CENTER,
                    "tx/ty N/A",
                    egui::FontId::proportional(11.0),
                    Color32::from_rgb(160, 160, 170),
                );
                return;
            }
            let x_end = Pos2::new(joint.x + TRANSLATE_AXIS_LEN_PX, joint.y);
            let y_end = Pos2::new(joint.x, joint.y - TRANSLATE_AXIS_LEN_PX);
            painter.line_segment(
                [joint, x_end],
                Stroke::new(3.0, Color32::from_rgb(220, 70, 70)),
            );
            painter.circle_filled(x_end, 5.0, Color32::from_rgb(220, 70, 70));
            painter.line_segment(
                [joint, y_end],
                Stroke::new(3.0, Color32::from_rgb(70, 200, 90)),
            );
            painter.circle_filled(y_end, 5.0, Color32::from_rgb(70, 200, 90));
            painter.circle_filled(joint, 6.0, Color32::from_rgb(240, 240, 250));
            painter.circle_stroke(joint, 6.0, Stroke::new(2.0, Color32::from_rgb(40, 40, 50)));
            painter.text(
                Pos2::new(joint.x + 10.0, joint.y + 14.0),
                egui::Align2::LEFT_CENTER,
                "drag handles",
                egui::FontId::proportional(11.0),
                Color32::from_rgb(200, 200, 210),
            );
        }
    }
}

fn draw_guides(painter: &egui::Painter, rect: Rect, to_screen: impl Fn([f32; 2]) -> Pos2) {
    let grid = Color32::from_rgba_unmultiplied(40, 48, 58, 90);
    let axis = Color32::from_rgba_unmultiplied(70, 82, 96, 140);
    let ground = Color32::from_rgba_unmultiplied(90, 110, 130, 180);
    let mut x = VIEW_X0;
    while x <= VIEW_X1 + 1e-4 {
        let a = to_screen([x, VIEW_Y0]);
        let b = to_screen([x, VIEW_Y1]);
        painter.line_segment(
            [
                Pos2::new(a.x, a.y.clamp(rect.top(), rect.bottom())),
                Pos2::new(b.x, b.y.clamp(rect.top(), rect.bottom())),
            ],
            Stroke::new(1.0, grid),
        );
        x += 0.20;
    }
    let mut y = VIEW_Y0;
    while y <= VIEW_Y1 + 1e-4 {
        let a = to_screen([VIEW_X0, y]);
        let b = to_screen([VIEW_X1, y]);
        painter.line_segment(
            [
                Pos2::new(a.x.clamp(rect.left(), rect.right()), a.y),
                Pos2::new(b.x.clamp(rect.left(), rect.right()), b.y),
            ],
            Stroke::new(1.0, grid),
        );
        y += 0.20;
    }
    let x0a = to_screen([0.0, VIEW_Y0]);
    let x0b = to_screen([0.0, VIEW_Y1]);
    painter.line_segment([x0a, x0b], Stroke::new(1.0, axis));
    let g0 = to_screen([VIEW_X0, 0.0]);
    let g1 = to_screen([VIEW_X1, 0.0]);
    painter.line_segment([g0, g1], Stroke::new(2.0, ground));
}

fn draw_placeholders(
    painter: &egui::Painter,
    def: &SkeletonDef,
    world: &WorldPose,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    selected: Option<BoneIndex>,
    show_headwear: bool,
    headwear: Option<&TextureHandle>,
) {
    for panel in body_panels(def, world) {
        let pts: Vec<Pos2> = panel.corners.iter().copied().map(&to_screen).collect();
        let mut color = rgba(panel.color);
        if selected == Some(panel.bone) {
            color = Color32::from_rgba_unmultiplied(
                color.r().saturating_add(30),
                color.g().saturating_add(30),
                color.b().saturating_add(20),
                color.a(),
            );
        }
        painter.add(egui::Shape::convex_polygon(pts, color, Stroke::NONE));
        if show_headwear && panel.bone == HEAD {
            draw_headwear_sprite(painter, world, &to_screen, headwear);
        }
    }
}

fn ensure_headwear_texture(ctx: &egui::Context, slot: &mut Option<TextureHandle>) {
    if slot.is_some() {
        return;
    }
    let path = headwear_proof::proof_png_path();
    let Ok(img) = headwear_proof::load_rgba(&path) else {
        return;
    };
    let size = [img.width() as usize, img.height() as usize];
    let color = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    *slot = Some(ctx.load_texture(headwear_proof::VISUAL_KEY, color, TextureOptions::NEAREST));
}

fn ensure_sword_texture(
    ctx: &egui::Context,
    slot: &mut Option<TextureHandle>,
    size_px: &mut Option<[u32; 2]>,
    load_error: &mut Option<String>,
) {
    if slot.is_some() || load_error.is_some() {
        return;
    }
    match practice_sword_proof::load_rgba() {
        Ok(img) => {
            *size_px = Some([img.width(), img.height()]);
            let size = [img.width() as usize, img.height() as usize];
            let color = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            *slot = Some(ctx.load_texture(
                practice_sword_proof::VISUAL_KEY,
                color,
                TextureOptions::LINEAR,
            ));
            *load_error = None;
        }
        Err(err) => {
            *slot = None;
            *size_px = None;
            *load_error = Some(err);
        }
    }
}

fn draw_headwear_sprite(
    painter: &egui::Painter,
    world: &WorldPose,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    texture: Option<&TextureHandle>,
) {
    let Some(texture) = texture else {
        return;
    };
    let Some(corners) = headwear_proof::sprite_world_corners(world) else {
        return;
    };
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let uvs = [
        Pos2::new(0.0, 0.0),
        Pos2::new(1.0, 0.0),
        Pos2::new(1.0, 1.0),
        Pos2::new(0.0, 1.0),
    ];
    for (i, world_xy) in corners.iter().enumerate() {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: to_screen(*world_xy),
            uv: uvs[i],
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

fn draw_sword_sprite(
    painter: &egui::Painter,
    world: &WorldPose,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    texture: Option<&TextureHandle>,
    size_px: Option<[u32; 2]>,
) {
    let Some(texture) = texture else {
        return;
    };
    let Some([w, h]) = size_px else {
        return;
    };
    let Some(corners) = practice_sword_proof::sprite_world_corners(world, w as f32, h as f32)
    else {
        return;
    };
    let mut mesh = egui::Mesh::with_texture(texture.id());
    let uvs = [
        Pos2::new(0.0, 0.0),
        Pos2::new(1.0, 0.0),
        Pos2::new(1.0, 1.0),
        Pos2::new(0.0, 1.0),
    ];
    for (i, world_xy) in corners.iter().enumerate() {
        mesh.vertices.push(egui::epaint::Vertex {
            pos: to_screen(*world_xy),
            uv: uvs[i],
            color: Color32::WHITE,
        });
    }
    mesh.indices.extend_from_slice(&[0, 1, 2, 0, 2, 3]);
    painter.add(egui::Shape::mesh(mesh));
}

fn rgba(c: [f32; 4]) -> Color32 {
    Color32::from_rgba_unmultiplied(
        (c[0] * 255.0).round().clamp(0.0, 255.0) as u8,
        (c[1] * 255.0).round().clamp(0.0, 255.0) as u8,
        (c[2] * 255.0).round().clamp(0.0, 255.0) as u8,
        (c[3] * 255.0).round().clamp(0.0, 255.0) as u8,
    )
}

#[derive(Clone, Copy)]
enum RigOverlayStyle {
    Engine,
    Art,
}

fn draw_skeleton(
    painter: &egui::Painter,
    def: &SkeletonDef,
    world: &WorldPose,
    to_screen: impl Fn([f32; 2]) -> Pos2,
    selected: Option<BoneIndex>,
    body_on: bool,
    style: RigOverlayStyle,
) {
    let mut joints = Vec::with_capacity(def.bone_count());
    for i in 0..def.bone_count() {
        let bone = BoneIndex::from_u8(i as u8);
        let translation = world
            .get(bone)
            .map(|xf| xf.translation)
            .unwrap_or([f32::NAN, f32::NAN]);
        joints.push(translation);
    }
    draw_skeleton_joints(painter, def, &joints, to_screen, selected, body_on, style);
}

fn draw_skeleton_joints(
    painter: &egui::Painter,
    def: &SkeletonDef,
    joints: &[[f32; 2]],
    to_screen: impl Fn([f32; 2]) -> Pos2,
    selected: Option<BoneIndex>,
    body_on: bool,
    style: RigOverlayStyle,
) {
    let line_w = if body_on { 1.5 } else { 3.0 };
    let joint_r = if body_on { 3.5 } else { 5.5 };
    let (bone_line, back_line, joint_fill, root_fill) = match style {
        RigOverlayStyle::Engine => (
            Color32::from_rgb(200, 180, 70),
            Color32::from_rgb(70, 80, 90),
            Color32::from_rgb(230, 210, 90),
            Color32::WHITE,
        ),
        RigOverlayStyle::Art => (
            Color32::from_rgb(90, 200, 170),
            Color32::from_rgb(50, 90, 80),
            Color32::from_rgb(120, 230, 200),
            Color32::from_rgb(220, 255, 240),
        ),
    };
    for i in 0..def.bone_count() {
        let bone = BoneIndex::from_u8(i as u8);
        let Some(&translation) = joints.get(i) else {
            continue;
        };
        if !translation[0].is_finite() || !translation[1].is_finite() {
            continue;
        }
        let p = to_screen(translation);
        if let Some(parent) = def.parent(bone)
            && let Some(&parent_xy) = joints.get(parent.as_u8() as usize)
            && parent_xy[0].is_finite()
            && parent_xy[1].is_finite()
        {
            let back = (7..=9).contains(&i) || i >= 13;
            let color = if back { back_line } else { bone_line };
            painter.line_segment([to_screen(parent_xy), p], Stroke::new(line_w, color));
        }
        let color = if selected == Some(bone) {
            Color32::from_rgb(80, 200, 255)
        } else if bone == ROOT {
            root_fill
        } else {
            joint_fill
        };
        painter.circle_filled(p, joint_r, color);
    }
    if let Some(&root_xy) = joints.get(ROOT.as_u8() as usize)
        && root_xy[0].is_finite()
        && root_xy[1].is_finite()
    {
        let root = to_screen(root_xy);
        let tick = 7.0;
        painter.line_segment(
            [
                Pos2::new(root.x - tick, root.y),
                Pos2::new(root.x + tick, root.y),
            ],
            Stroke::new(1.5, Color32::from_rgba_unmultiplied(230, 230, 240, 180)),
        );
        painter.line_segment(
            [
                Pos2::new(root.x, root.y - tick),
                Pos2::new(root.x, root.y + tick),
            ],
            Stroke::new(1.5, Color32::from_rgba_unmultiplied(230, 230, 240, 180)),
        );
    }
}

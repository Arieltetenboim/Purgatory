//! In-engine frames of the near-arm prototype. Ignored by the default gate
//! because it opens a window. Run with `--ignored` when a display is available.

use std::sync::Arc;

use purgatory_content::{LoadMode, default_content_root, load_registry};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::window::Window;

#[cfg(target_os = "windows")]
use winit::platform::windows::EventLoopBuilderExtWindows;
#[cfg(all(unix, not(target_os = "macos")))]
use winit::platform::x11::EventLoopBuilderExtX11;

use crate::character_assets::CharacterVisualPack;
use crate::character_presentation::{
    ArmEquipment, ArmMeshKind, ArmPrototypeMode, ArmPrototypeParams, ArmSurface, ElbowInspect,
    Facing, FullBodyAppearance, PresentationActivity, PresentationEntityKey, PresentationView,
};
use crate::renderer::{Camera, FrameStatus, Renderer};

use super::adapters::{LocalMotion, from_local};
use super::collection::CharacterPresentationSet;
use super::debug_visual::presentation_draw_with_assets;
use super::state::EquipmentView;

const WIDTH: u32 = 1280;
const HEIGHT: u32 = 720;

struct Textures {
    anatomical: crate::renderer::SpriteTextureId,
    sleeve: crate::renderer::SpriteTextureId,
    smooth_skin: crate::renderer::SpriteTextureId,
    smooth_sleeve: crate::renderer::SpriteTextureId,
}

struct Shot {
    name: &'static str,
    mesh: ArmMeshKind,
    elbow: ElbowInspect,
    equipment: ArmEquipment,
    attack: bool,
}

struct FullBodyShot {
    name: &'static str,
    appearance: FullBodyAppearance,
    facing: Facing,
    velocity: [f32; 2],
    grounded: bool,
    attack: bool,
    sample_t: f32,
    /// When true, append Humanoid v0 skeleton overlay quads on top of the body.
    skeleton_overlay: bool,
    /// Controlled near-elbow flexion (radians). `None` leaves the sampled clip.
    elbow_radians: Option<f32>,
    /// Controlled near-knee flexion (radians). `None` leaves the sampled clip.
    knee_radians: Option<f32>,
    /// Controlled torso twist (radians). `None` leaves the sampled clip.
    torso_radians: Option<f32>,
}

struct CaptureApp {
    assets: crate::asset_runtime::AssetRuntime,
    pack: CharacterVisualPack,
    registry: purgatory_content::ContentRegistry,
    textures: Textures,
    window: Option<Arc<Window>>,
    renderer: Option<Renderer>,
    error: Option<String>,
    saved: bool,
}

#[test]
#[ignore = "opens a window and writes in-engine screenshots"]
fn capture_smooth_arm_frames() {
    let event_loop = EventLoop::builder()
        .with_any_thread(true)
        .build()
        .expect("event loop");
    let mut app = CaptureApp::prepare().expect("capture setup");
    event_loop.run_app(&mut app).expect("event loop run");
    if let Some(error) = app.error {
        panic!("{error}");
    }
    assert!(app.saved);
}

impl CaptureApp {
    fn prepare() -> Result<Self, String> {
        let registry = load_registry(&default_content_root(), LoadMode::Shared)
            .map_err(|err| format!("content: {err}"))?;
        let mut assets = crate::asset_runtime::AssetRuntime::new();
        let pack = crate::character_assets::embedded_character_visual_pack(&mut assets)
            .map_err(|err| format!("visual pack: {err}"))?;
        let _ = super::weighted_mesh::register_diagnostic_arm_texture(&mut assets)?;
        let _ = super::weighted_mesh::register_neutral_arm_texture(&mut assets)?;
        let textures = Textures {
            anatomical: super::weighted_mesh::register_anatomical_arm_texture(&mut assets)?,
            sleeve: super::weighted_mesh::register_sleeve_arm_texture(&mut assets)?,
            smooth_skin: super::smooth_arm::register_smooth_skin_texture(&mut assets)?,
            smooth_sleeve: super::smooth_arm::register_smooth_sleeve_texture(&mut assets)?,
        };
        super::weighted_mesh::register_equipment_textures(&mut assets)?;
        super::full_body::register_assets(&mut assets)?;
        Ok(Self {
            assets,
            pack,
            registry,
            textures,
            window: None,
            renderer: None,
            error: None,
            saved: false,
        })
    }

    fn texture(
        &self,
        mesh: ArmMeshKind,
        equipment: ArmEquipment,
    ) -> crate::renderer::SpriteTextureId {
        match mesh {
            ArmMeshKind::Smooth if equipment.uses_sleeve() => self.textures.smooth_sleeve,
            ArmMeshKind::Smooth => self.textures.smooth_skin,
            ArmMeshKind::Diagnostic if equipment.uses_sleeve() => self.textures.sleeve,
            ArmMeshKind::Diagnostic => self.textures.anatomical,
        }
    }

    fn save_shots(&self, renderer: &mut Renderer) -> Result<(), String> {
        let shots = [
            Shot {
                name: "smooth_rest",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Base,
                attack: false,
            },
            Shot {
                name: "smooth_elbow_60",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Deg60,
                equipment: ArmEquipment::Base,
                attack: false,
            },
            Shot {
                name: "smooth_elbow_90",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Deg90,
                equipment: ArmEquipment::Base,
                attack: false,
            },
            Shot {
                name: "smooth_attack",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Base,
                attack: true,
            },
            Shot {
                name: "smooth_rest_equipment",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Full,
                attack: false,
            },
            Shot {
                name: "smooth_elbow_60_equipment",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Deg60,
                equipment: ArmEquipment::Full,
                attack: false,
            },
            Shot {
                name: "smooth_elbow_90_equipment",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Deg90,
                equipment: ArmEquipment::Full,
                attack: false,
            },
            Shot {
                name: "smooth_attack_equipment",
                mesh: ArmMeshKind::Smooth,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Full,
                attack: true,
            },
            Shot {
                name: "diagnostic_rest",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Base,
                attack: false,
            },
            Shot {
                name: "diagnostic_elbow_60",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Deg60,
                equipment: ArmEquipment::Base,
                attack: false,
            },
            Shot {
                name: "diagnostic_elbow_90",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Deg90,
                equipment: ArmEquipment::Base,
                attack: false,
            },
            Shot {
                name: "diagnostic_attack",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Base,
                attack: true,
            },
            Shot {
                name: "diagnostic_rest_equipment",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Full,
                attack: false,
            },
            Shot {
                name: "diagnostic_elbow_60_equipment",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Deg60,
                equipment: ArmEquipment::Full,
                attack: false,
            },
            Shot {
                name: "diagnostic_elbow_90_equipment",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Deg90,
                equipment: ArmEquipment::Full,
                attack: false,
            },
            Shot {
                name: "diagnostic_attack_equipment",
                mesh: ArmMeshKind::Diagnostic,
                elbow: ElbowInspect::Off,
                equipment: ArmEquipment::Full,
                attack: true,
            },
        ];
        let directory = std::env::var_os("PURGATORY_CAPTURE_DIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/anatomy_captures")
            });
        std::fs::create_dir_all(&directory).map_err(|err| err.to_string())?;
        let directory = directory.as_path();
        for shot in shots {
            self.save_shot(renderer, directory, &shot)?;
        }
        let full_body_directory = directory.join("full-body-v1");
        std::fs::create_dir_all(&full_body_directory).map_err(|err| err.to_string())?;
        let ref_shot = |name, appearance| FullBodyShot {
            name,
            appearance,
            facing: Facing::Right,
            velocity: [0.0, 0.0],
            grounded: true,
            attack: false,
            sample_t: 0.0,
            skeleton_overlay: false,
            elbow_radians: None,
            knee_radians: None,
            torso_radians: None,
        };
        let full_body_shots = [
            ref_shot("base_reference_right", FullBodyAppearance::Base),
            ref_shot("cloth_reference_right", FullBodyAppearance::Cloth),
            ref_shot("armored_reference_right", FullBodyAppearance::Armored),
            FullBodyShot {
                name: "base_reference_skeleton_overlay",
                skeleton_overlay: true,
                ..ref_shot("base_reference_skeleton_overlay", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "cloth_reference_skeleton_overlay",
                skeleton_overlay: true,
                ..ref_shot(
                    "cloth_reference_skeleton_overlay",
                    FullBodyAppearance::Cloth,
                )
            },
            FullBodyShot {
                name: "armored_reference_skeleton_overlay",
                skeleton_overlay: true,
                ..ref_shot(
                    "armored_reference_skeleton_overlay",
                    FullBodyAppearance::Armored,
                )
            },
            FullBodyShot {
                name: "base_elbow_60",
                elbow_radians: Some(60.0_f32.to_radians()),
                ..ref_shot("base_elbow_60", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_elbow_90",
                elbow_radians: Some(90.0_f32.to_radians()),
                ..ref_shot("base_elbow_90", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_reference_left",
                facing: Facing::Left,
                ..ref_shot("base_reference_left", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_elbow_90_left",
                facing: Facing::Left,
                elbow_radians: Some(90.0_f32.to_radians()),
                ..ref_shot("base_elbow_90_left", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_knee_60",
                knee_radians: Some(60.0_f32.to_radians()),
                ..ref_shot("base_knee_60", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_knee_90",
                knee_radians: Some(90.0_f32.to_radians()),
                ..ref_shot("base_knee_90", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_elbow_60_skeleton_overlay",
                skeleton_overlay: true,
                elbow_radians: Some(60.0_f32.to_radians()),
                ..ref_shot("base_elbow_60_skeleton_overlay", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "base_knee_60_skeleton_overlay",
                skeleton_overlay: true,
                knee_radians: Some(60.0_f32.to_radians()),
                ..ref_shot("base_knee_60_skeleton_overlay", FullBodyAppearance::Base)
            },
            FullBodyShot {
                name: "armored_walk_right",
                appearance: FullBodyAppearance::Armored,
                facing: Facing::Right,
                velocity: [1.0, 0.0],
                grounded: true,
                attack: false,
                sample_t: 0.18,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "armored_jump_right",
                appearance: FullBodyAppearance::Armored,
                facing: Facing::Right,
                velocity: [0.0, 2.0],
                grounded: false,
                attack: false,
                sample_t: 0.12,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "armored_attack_right",
                appearance: FullBodyAppearance::Armored,
                facing: Facing::Right,
                velocity: [0.0, 0.0],
                grounded: true,
                attack: true,
                sample_t: 0.18,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "armored_walk_left",
                appearance: FullBodyAppearance::Armored,
                facing: Facing::Left,
                velocity: [-1.0, 0.0],
                grounded: true,
                attack: false,
                sample_t: 0.18,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "armored_walk_transition_a",
                appearance: FullBodyAppearance::Armored,
                facing: Facing::Right,
                velocity: [1.0, 0.0],
                grounded: true,
                attack: false,
                sample_t: 0.05,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "armored_walk_transition_b",
                appearance: FullBodyAppearance::Armored,
                facing: Facing::Right,
                velocity: [1.0, 0.0],
                grounded: true,
                attack: false,
                sample_t: 0.35,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "base_jump_bare_feet",
                appearance: FullBodyAppearance::Base,
                facing: Facing::Right,
                velocity: [0.0, 2.0],
                grounded: false,
                attack: false,
                sample_t: 0.12,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "base_depth_right",
                appearance: FullBodyAppearance::Base,
                facing: Facing::Right,
                velocity: [0.0, 0.0],
                grounded: true,
                attack: false,
                sample_t: 0.0,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
        ];
        for shot in full_body_shots {
            self.save_full_body_shot(renderer, &full_body_directory, &shot)?;
        }
        let master_directory = directory.join("master-v1");
        std::fs::create_dir_all(&master_directory).map_err(|err| err.to_string())?;
        let master_shots = [
            ref_shot("master_neutral_right", FullBodyAppearance::MasterV1),
            FullBodyShot {
                name: "master_neutral_left",
                facing: Facing::Left,
                ..ref_shot("master_neutral_left", FullBodyAppearance::MasterV1)
            },
            FullBodyShot {
                name: "master_elbow_60",
                elbow_radians: Some(60.0_f32.to_radians()),
                ..ref_shot("master_elbow_60", FullBodyAppearance::MasterV1)
            },
            FullBodyShot {
                name: "master_elbow_90",
                elbow_radians: Some(90.0_f32.to_radians()),
                ..ref_shot("master_elbow_90", FullBodyAppearance::MasterV1)
            },
            FullBodyShot {
                name: "master_knee_90",
                knee_radians: Some(90.0_f32.to_radians()),
                ..ref_shot("master_knee_90", FullBodyAppearance::MasterV1)
            },
            FullBodyShot {
                name: "master_walk_right",
                appearance: FullBodyAppearance::MasterV1,
                facing: Facing::Right,
                velocity: [1.0, 0.0],
                grounded: true,
                attack: false,
                sample_t: 0.18,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "master_jump",
                appearance: FullBodyAppearance::MasterV1,
                facing: Facing::Right,
                velocity: [0.0, 2.0],
                grounded: false,
                attack: false,
                sample_t: 0.12,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "master_attack",
                appearance: FullBodyAppearance::MasterV1,
                facing: Facing::Right,
                velocity: [0.0, 0.0],
                grounded: true,
                attack: true,
                sample_t: 0.20,
                skeleton_overlay: false,
                elbow_radians: None,
                knee_radians: None,
                torso_radians: None,
            },
            FullBodyShot {
                name: "master_torso_35",
                torso_radians: Some(35.0_f32.to_radians()),
                ..ref_shot("master_torso_35", FullBodyAppearance::MasterV1)
            },
            FullBodyShot {
                name: "master_torso_35_left",
                facing: Facing::Left,
                torso_radians: Some(35.0_f32.to_radians()),
                ..ref_shot("master_torso_35_left", FullBodyAppearance::MasterV1)
            },
        ];
        for shot in master_shots {
            self.save_full_body_shot(renderer, &master_directory, &shot)?;
        }
        Ok(())
    }

    fn save_full_body_shot(
        &self,
        renderer: &mut Renderer,
        directory: &std::path::Path,
        shot: &FullBodyShot,
    ) -> Result<(), String> {
        let mut set = CharacterPresentationSet::new();
        let key = PresentationEntityKey {
            index: 1,
            generation: 1,
        };
        let mut state = from_local(
            LocalMotion {
                pose: [0.0, 1.0],
                velocity: shot.velocity,
                grounded: shot.grounded,
                equipment: EquipmentView::empty_present(),
            },
            shot.facing,
        );
        if shot.attack {
            state.activity = PresentationActivity::Attack;
        }
        set.sync([(key, state)], &self.registry, shot.sample_t);
        let entry = set.get(key).ok_or("presentation entry missing")?;
        let scale = crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115;
        let draw = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &self.assets,
            &self.pack,
            scale,
            true,
            PresentationView::Side,
            0,
            ArmPrototypeParams {
                full_body: shot.appearance,
                forearm_radians: shot.elbow_radians,
                ..ArmPrototypeParams::default()
            },
        );
        if draw.mesh_skipped || draw.regions_built != draw.regions_requested {
            return Err(format!(
                "{} incomplete regions {}/{}",
                shot.name, draw.regions_built, draw.regions_requested
            ));
        }
        let mut quads = draw.quads;
        let mut meshes = Vec::new();
        if let Some(mesh) = draw.mesh {
            meshes.push(mesh);
        }
        meshes.extend(draw.extra_meshes);

        // Joint inspect: rebuild from a controlled local pose when requested.
        let mut overlay_world = None;
        let needs_pose_override =
            shot.knee_radians.is_some() || shot.torso_radians.is_some() || shot.skeleton_overlay;
        if needs_pose_override {
            let def = purgatory_skeleton::humanoid_v0();
            let mut local = entry.prepared().local.clone();
            if let Some(knee) = shot.knee_radians {
                local
                    .get_mut(purgatory_skeleton::LOWER_LEG_FRONT)
                    .ok_or("lower_leg_front")?
                    .rotation = knee;
            }
            if let Some(elbow) = shot.elbow_radians {
                local
                    .get_mut(purgatory_skeleton::LOWER_ARM_FRONT)
                    .ok_or("lower_arm_front")?
                    .rotation = elbow;
            }
            if let Some(torso) = shot.torso_radians {
                local
                    .get_mut(purgatory_skeleton::TORSO)
                    .ok_or("torso")?
                    .rotation = torso;
            }
            let mut world = purgatory_skeleton::WorldPose::new(def);
            purgatory_skeleton::evaluate(def, &local, &mut world)
                .map_err(|err| format!("{} evaluate: {err:?}", shot.name))?;
            if shot.knee_radians.is_some() || shot.torso_radians.is_some() {
                let flexed = super::full_body::draw(
                    &self.assets,
                    &world,
                    scale,
                    shot.facing,
                    shot.appearance,
                )
                .ok_or_else(|| format!("{} flexed full-body draw failed", shot.name))?;
                quads = flexed.quads;
                meshes = flexed.meshes;
            }
            overlay_world = Some(world);
        }

        if shot.skeleton_overlay {
            let world = overlay_world.as_ref().unwrap_or(entry.prepared().world);
            quads.extend(crate::skeleton_debug::skeleton_overlay_quads(
                purgatory_skeleton::humanoid_v0(),
                world,
                scale,
                true,
                false,
            ));
        }

        let camera = Camera::from_physical_pixels_with_height(WIDTH, HEIGHT, 2.0, [0.0, 1.22])
            .ok_or("camera")?;
        renderer.set_camera(camera);
        let status = renderer.render(quads.as_slice(), &meshes, &[], 1.0, |_| Vec::new());
        if !matches!(status, FrameStatus::Drawn | FrameStatus::NeedsReconfigure) {
            return Err(format!("{} render status {status:?}", shot.name));
        }
        let (width, height, pixels) = renderer
            .read_world_color()
            .ok_or_else(|| format!("{} readback failed", shot.name))?;
        let image = image::RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| format!("{} image size", shot.name))?;
        image
            .save(directory.join(format!("{}.png", shot.name)))
            .map_err(|err| format!("{} save: {err}", shot.name))?;
        eprintln!(
            "FULL_BODY shot={} appearance={:?} facing={:?} activity={:?} rigid={} smooth={} weighted={} verts={} indices={} runs_upper={} deform_us={} prepare_us={} submit_us={} overlay={} renderer=software_vm_not_native_gpu",
            shot.name,
            shot.appearance,
            shot.facing,
            entry.state().activity,
            draw.rigid_regions,
            draw.smooth_regions,
            draw.weighted_regions,
            draw.mesh_vertices,
            draw.mesh_indices,
            draw.draw_runs_upper_bound,
            draw.skin_us,
            draw.prepare_us,
            renderer.last_submit_us(),
            shot.skeleton_overlay,
        );
        Ok(())
    }

    fn save_shot(
        &self,
        renderer: &mut Renderer,
        directory: &std::path::Path,
        shot: &Shot,
    ) -> Result<(), String> {
        let mut set = CharacterPresentationSet::new();
        let key = PresentationEntityKey {
            index: 1,
            generation: 1,
        };
        let mut state = from_local(
            LocalMotion {
                pose: [0.0, 1.0],
                velocity: [0.0, 0.0],
                grounded: true,
                equipment: EquipmentView::empty_present(),
            },
            Facing::Right,
        );
        if shot.attack {
            state.activity = PresentationActivity::Attack;
        }
        set.sync(
            [(key, state)],
            &self.registry,
            if shot.attack { 0.18 } else { 0.0 },
        );
        let entry = set.get(key).ok_or("presentation entry missing")?;
        if shot.attack {
            let sample = entry.selected_sample_t();
            if (sample - 0.18).abs() > 0.02 {
                return Err(format!("attack sample {sample} is not the strike"));
            }
        }
        let params = ArmPrototypeParams {
            mode: ArmPrototypeMode::Weighted,
            elbow: shot.elbow,
            surface: ArmSurface::Anatomical,
            equipment: shot.equipment,
            mesh: shot.mesh,
            diagnostic: Some(self.texture(shot.mesh, shot.equipment)),
            quad_budget: crate::renderer::MAX_QUADS,
            ..ArmPrototypeParams::default()
        };
        let draw = presentation_draw_with_assets(
            set.bone_map(),
            entry,
            &self.assets,
            &self.pack,
            crate::skeleton_debug::CHARACTER_VISUAL_SCALE_115,
            true,
            PresentationView::Side,
            0,
            params,
        );
        if draw.mesh_skipped || draw.mesh.is_none() {
            return Err(format!("{} mesh was not submitted", shot.name));
        }
        let camera = Camera::from_physical_pixels_with_height(WIDTH, HEIGHT, 3.0, [0.15, 1.55])
            .ok_or("camera")?;
        renderer.set_camera(camera);
        let mut meshes = Vec::new();
        if let Some(mesh) = draw.mesh {
            meshes.push(mesh);
        }
        meshes.extend(draw.extra_meshes);
        let status = renderer.render(draw.quads.as_slice(), &meshes, &[], 1.0, |_| Vec::new());
        if !matches!(status, FrameStatus::Drawn | FrameStatus::NeedsReconfigure) {
            return Err(format!("{} render status {status:?}", shot.name));
        }
        let (width, height, pixels) = renderer
            .read_world_color()
            .ok_or_else(|| format!("{} readback failed", shot.name))?;
        let background = [pixels[0], pixels[1], pixels[2]];
        let content = pixels
            .chunks(4)
            .filter(|pixel| {
                (i16::from(pixel[0]) - i16::from(background[0])).abs()
                    + (i16::from(pixel[1]) - i16::from(background[1])).abs()
                    + (i16::from(pixel[2]) - i16::from(background[2])).abs()
                    > 24
            })
            .count();
        if content < 8_000 {
            return Err(format!("{} has only {content} content pixels", shot.name));
        }
        let image = image::RgbaImage::from_raw(width, height, pixels)
            .ok_or_else(|| format!("{} image size", shot.name))?;
        let path = directory.join(format!("{}.png", shot.name));
        image
            .save(&path)
            .map_err(|err| format!("{} save: {err}", shot.name))?;
        eprintln!(
            "captured {} {}x{} content={content} verts={} indices={}",
            path.display(),
            width,
            height,
            draw.mesh_vertices,
            draw.mesh_indices
        );
        Ok(())
    }
}

impl ApplicationHandler for CaptureApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let window = match event_loop.create_window(
            Window::default_attributes()
                .with_title("PURGATORY smooth arm capture")
                .with_inner_size(PhysicalSize::new(WIDTH, HEIGHT))
                .with_resizable(false),
        ) {
            Ok(window) => Arc::new(window),
            Err(err) => {
                self.error = Some(format!("create window: {err}"));
                event_loop.exit();
                return;
            }
        };
        match Renderer::new(window.clone(), self.assets.resources()) {
            Ok(renderer) => {
                self.window = Some(window);
                self.renderer = Some(renderer);
            }
            Err(err) => {
                self.error = Some(err);
                event_loop.exit();
            }
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _id: winit::window::WindowId,
        event: WindowEvent,
    ) {
        if self.saved || self.error.is_some() {
            return;
        }
        if let WindowEvent::RedrawRequested = event {
            let Some(window) = self.window.clone() else {
                return;
            };
            let Some(mut renderer) = self.renderer.take() else {
                return;
            };
            let size = window.inner_size();
            renderer.resize(size.width, size.height);
            if size.width < 16 || size.height < 16 {
                self.renderer = Some(renderer);
                window.request_redraw();
                return;
            }
            match self.save_shots(&mut renderer) {
                Ok(()) => self.saved = true,
                Err(err) => self.error = Some(err),
            }
            self.renderer = Some(renderer);
            event_loop.exit();
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            window.request_redraw();
        }
    }
}

//! Frontend-owned instance of ordinary Character Presentation. All fixed base
//! previews share one Idle pose; no runtime entity or session is allocated.
use purgatory_content::ContentRegistry;

use super::state::{CharacterPresentationState, EquipmentView};
use super::{
    CharacterPresentationSet, Facing, PresentationActivity, PresentationEntityKey,
    PresentationView, presentation_production_draw,
};
use crate::{
    asset_runtime::AssetRuntime, character_assets::CharacterVisualPack, renderer::DrawQuad,
};

const PREVIEW_SLOTS: [PresentationEntityKey; 3] = [
    PresentationEntityKey {
        index: 0,
        generation: 0,
    },
    PresentationEntityKey {
        index: 1,
        generation: 0,
    },
    PresentationEntityKey {
        index: 2,
        generation: 0,
    },
];

pub(crate) struct FrontendCharacterPreview {
    presentation: CharacterPresentationSet,
    /// One appearance per roster slot. Empty until L3 supplies that character's
    /// equipment. Never filled from the local gameplay player.
    roster_equipment: [EquipmentView; 3],
}

impl FrontendCharacterPreview {
    pub(crate) fn new() -> Self {
        Self {
            presentation: CharacterPresentationSet::new(),
            roster_equipment: std::array::from_fn(|_| EquipmentView::empty_present()),
        }
    }

    /// Store one roster character's appearance. Other slots are left alone.
    /// Callers must pass that character's own equipment. An empty view clears
    /// a slot that no longer has gear.
    pub(crate) fn set_roster_equipment(&mut self, slot: usize, equipment: EquipmentView) {
        if let Some(stored) = self.roster_equipment.get_mut(slot) {
            *stored = equipment;
        }
    }

    pub(crate) fn advance(&mut self, visible: bool, registry: &ContentRegistry, dt: f32) {
        let roster = self.roster_equipment;
        let items = if visible {
            PREVIEW_SLOTS
                .into_iter()
                .zip(roster)
                .map(|(key, equipment)| {
                    (
                        key,
                        CharacterPresentationState {
                            pose: [0.0, 0.0],
                            facing: Facing::Right,
                            activity: PresentationActivity::Idle,
                            view: PresentationView::Side,
                            equipment,
                        },
                    )
                })
                .collect::<Vec<_>>()
        } else {
            Vec::new()
        };
        self.presentation.sync(items, registry, dt);
    }

    /// Slot 0. Character select uses [`Self::slot_quads`] so each roster
    /// character keeps its own equipment.
    pub(crate) fn quads(&self, assets: &AssetRuntime, pack: &CharacterVisualPack) -> Vec<DrawQuad> {
        self.slot_quads(assets, pack)
            .into_iter()
            .next()
            .unwrap_or_default()
    }

    pub(crate) fn slot_quads(
        &self,
        assets: &AssetRuntime,
        pack: &CharacterVisualPack,
    ) -> [Vec<DrawQuad>; 3] {
        PREVIEW_SLOTS.map(|key| self.draw_key(key, assets, pack))
    }

    fn draw_key(
        &self,
        key: PresentationEntityKey,
        assets: &AssetRuntime,
        pack: &CharacterVisualPack,
    ) -> Vec<DrawQuad> {
        self.presentation.get(key).map_or_else(Vec::new, |entry| {
            let draw = presentation_production_draw(
                self.presentation.bone_map(),
                entry,
                assets,
                pack,
                1.0,
                true,
                entry.state().view,
                0,
            );
            // The frontend compositor clips textured quads. The world mesh
            // pipeline is camera space and does not clip to a character card,
            // so each production triangle is submitted as one UI quad here.
            mesh_triangles_as_quads(draw)
        })
    }
}

pub(crate) fn equipment_view_from_pairs(pairs: &[(String, u32)]) -> EquipmentView {
    use purgatory_simulation::EquipmentSlot;

    let mut slots = [None; EquipmentSlot::COUNT];
    for (name, content_id) in pairs {
        let Some(slot) = EquipmentSlot::parse(name) else {
            continue;
        };
        if content_id == &0 || slots[slot.index()].is_some() {
            continue;
        }
        slots[slot.index()] = Some(purgatory_common::ContentId::from_raw(*content_id));
    }
    EquipmentView::present(slots)
}

fn mesh_triangles_as_quads(draw: super::debug_visual::CharacterDraw) -> Vec<DrawQuad> {
    let mut meshes = Vec::new();
    if let Some(mesh) = draw.mesh {
        meshes.push(mesh);
    }
    meshes.extend(draw.extra_meshes);
    let mut quads = draw.quads;
    for mesh in meshes {
        for triangle in mesh.indices.as_chunks::<3>().0 {
            let corners = [triangle[0], triangle[1], triangle[2], triangle[2]];
            let points = corners.map(|index| {
                mesh.vertices
                    .get(usize::from(index))
                    .map(|vertex| vertex.position)
                    .unwrap_or([0.0, 0.0])
            });
            let uvs = corners.map(|index| {
                mesh.vertices
                    .get(usize::from(index))
                    .map(|vertex| vertex.uv)
                    .unwrap_or([0.0, 0.0])
            });
            quads.push(DrawQuad::textured_sprite(
                mesh.texture,
                [0.0, 0.0],
                points,
                uvs,
                0.0,
            ));
        }
    }
    quads
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontend_idle_advances_loops_without_gameplay_and_resets_when_hidden() {
        let mut preview = FrontendCharacterPreview::new();
        let registry = ContentRegistry::new();
        preview.advance(true, &registry, 0.125);
        let entry = preview.presentation.get(PREVIEW_SLOTS[0]).unwrap();
        assert_eq!(entry.state().activity, PresentationActivity::Idle);
        assert_eq!(entry.playback_activity(), PresentationActivity::Idle);
        assert!((entry.selected_sample_t() - 0.125).abs() < 0.0001);
        preview.advance(
            true,
            &registry,
            purgatory_animation::a3_idle_clip().duration(),
        );
        assert!(
            (preview
                .presentation
                .get(PREVIEW_SLOTS[0])
                .unwrap()
                .selected_sample_t()
                - 0.125)
                .abs()
                < 0.0001
        );
        preview.advance(false, &registry, 0.5);
        assert!(preview.presentation.is_empty());
        preview.advance(true, &registry, 0.0);
        assert_eq!(
            preview
                .presentation
                .get(PREVIEW_SLOTS[0])
                .unwrap()
                .selected_sample_t(),
            0.0
        );
    }

    #[test]
    fn roster_slots_keep_independent_equipment() {
        use purgatory_simulation::EquipmentSlot;

        let mut preview = FrontendCharacterPreview::new();
        let sword = purgatory_common::allocated_id_for_label("equipment.debug.practice_sword")
            .expect("sword id");
        let mut slots = [None; EquipmentSlot::COUNT];
        slots[EquipmentSlot::Weapon.index()] = Some(sword);
        preview.set_roster_equipment(0, EquipmentView::present(slots));
        preview.set_roster_equipment(1, EquipmentView::empty_present());
        preview.advance(true, &ContentRegistry::new(), 0.0);
        let weapon = |index: u32| {
            preview
                .presentation
                .get(PREVIEW_SLOTS[index as usize])
                .unwrap()
                .state()
                .equipment
                .slot(EquipmentSlot::Weapon)
        };
        assert_eq!(weapon(0), Some(sword));
        assert_eq!(weapon(1), None);
        assert_eq!(weapon(2), None);
    }

    #[test]
    fn practice_sword_is_submitted_on_one_card_and_absent_from_the_other() {
        use purgatory_content::{LoadMode, default_content_root, load_registry};

        let registry = load_registry(&default_content_root(), LoadMode::Shared).expect("content");
        let mut assets = crate::asset_runtime::AssetRuntime::new();
        crate::character_presentation::register_full_body_assets(&mut assets).unwrap();
        crate::practice_sword::register_assets(&mut assets).unwrap();
        let pack = crate::character_assets::embedded_character_visual_pack(&mut assets).unwrap();
        assert!(assets.visual(crate::practice_sword::VISUAL_KEY).is_some());
        let sword = purgatory_common::allocated_id_for_label("equipment.debug.practice_sword")
            .expect("sword");
        assert_eq!(sword.raw(), Some(30_006));
        let mut preview = FrontendCharacterPreview::new();
        let apply = |preview: &mut FrontendCharacterPreview, armed: bool| {
            preview.set_roster_equipment(
                0,
                if armed {
                    equipment_view_from_pairs(&[("weapon".into(), sword.raw().unwrap_or(0))])
                } else {
                    EquipmentView::empty_present()
                },
            );
            preview.set_roster_equipment(1, EquipmentView::empty_present());
            preview.set_roster_equipment(
                2,
                equipment_view_from_pairs(&[
                    ("weapon".into(), sword.raw().unwrap_or(0)),
                    ("headwear".into(), 30_000),
                ]),
            );
            preview.advance(true, &registry, 0.0);
            preview.slot_quads(&assets, &pack)
        };
        let bodies = apply(&mut preview, true);
        let has_extra = |left: &[DrawQuad], right: &[DrawQuad]| {
            left.iter()
                .filter_map(|quad| quad.sprite_texture_id())
                .any(|id| {
                    right
                        .iter()
                        .filter_map(|quad| quad.sprite_texture_id())
                        .all(|other| other != id)
                })
        };
        assert!(
            bodies[0].len() > 14,
            "the equipped body must be submitted, got {}",
            bodies[0].len()
        );
        assert!(bodies[1].len() > 14, "the unarmed body must be submitted");
        assert!(
            has_extra(&bodies[0], &bodies[1]),
            "the practice sword texture must be submitted on the equipped card"
        );
        assert!(
            !has_extra(&bodies[1], &bodies[0]),
            "the unarmed card must not gain a texture"
        );
        assert_eq!(
            bodies[2].len(),
            bodies[0].len(),
            "an unregistered headwear id must not hide the body or the sword"
        );
        let sword_texture = bodies[0]
            .iter()
            .filter_map(|quad| quad.sprite_texture_id())
            .find(|id| {
                bodies[1]
                    .iter()
                    .filter_map(|quad| quad.sprite_texture_id())
                    .all(|other| other != *id)
            })
            .expect("sword texture");
        let mut runtime = crate::frontend_runtime::FrontendRuntime::new();
        let mut scene = crate::frontend_scene::FrontendScene::new();
        runtime.show_lobby_roster(
            &[
                crate::frontend_runtime::LobbyCard {
                    character_id: purgatory_common::CharacterId::from_raw(11),
                    name: "Ada".into(),
                    roster_position: 0,
                    equipped: vec![("weapon".into(), 30_006)],
                },
                crate::frontend_runtime::LobbyCard {
                    character_id: purgatory_common::CharacterId::from_raw(12),
                    name: "Bea".into(),
                    roster_position: 1,
                    equipped: Vec::new(),
                },
            ],
            Some(1),
            &mut scene,
            false,
        );
        runtime.advance(1.0, &mut scene);
        let viewport = crate::renderer::constrained_pixel_viewport(1280, 720).unwrap();
        let fit = crate::frontend_ui::PreviewBodyFit::from_quads(&bodies[1]).expect("bare body");
        let mut frame = crate::frontend_ui::FrontendFrame::default();
        frame.add_previews(&runtime, viewport, &bodies, &fit);
        let xs = |texture| {
            frame
                .preview_quads
                .iter()
                .filter(|quad| quad.texture == texture)
                .flat_map(|quad| quad.corners)
                .map(|corner| corner[0])
                .collect::<Vec<_>>()
        };
        let sword_x = xs(sword_texture);
        assert!(!sword_x.is_empty(), "sword quads must be submitted");
        let body_texture = bodies[1][0].sprite_texture_id().expect("body texture");
        let foot = |left: bool| {
            frame
                .preview_quads
                .iter()
                .filter(|quad| quad.texture == body_texture)
                .flat_map(|quad| quad.corners)
                .filter(|corner| {
                    if left {
                        corner[0] < 500.0
                    } else {
                        corner[0] >= 500.0
                    }
                })
                .map(|corner| corner[1])
                .fold(f32::MIN, f32::max)
        };
        let armed_foot = foot(true);
        let bare_foot = foot(false);
        assert!(
            (armed_foot - bare_foot).abs() < 0.5,
            "the practice sword must not move the body baseline, armed={armed_foot} bare={bare_foot}"
        );
        let cleared = apply(&mut preview, false);
        assert_eq!(cleared[0].len(), bodies[1].len());
        assert!(!has_extra(&cleared[0], &bodies[1]));
    }
}

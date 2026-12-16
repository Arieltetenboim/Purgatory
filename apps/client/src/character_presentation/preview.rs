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
}

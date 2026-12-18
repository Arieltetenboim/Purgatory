//! First-party stable numeric content allocations.
//!
//! This is the code-side companion to `content/CONTENT_ID_CATALOG.md`.
//! Numbers are permanent once allocated. Labels are migration/search metadata only.

use crate::ContentId;

pub const ABILITY_BASIC_STRIKE: ContentId = ContentId::from_raw(40_001);
pub const ABILITY_PRACTICE_SWORD_STRIKE: ContentId = ContentId::from_raw(40_002);
pub const ABILITY_MOVEMENT_DASH: ContentId = ContentId::from_raw(40_003);

pub const MONSTER_RED_SLIME: ContentId = ContentId::from_raw(10_001);
pub const MONSTER_MOSS_CRAB: ContentId = ContentId::from_raw(10_002);

pub const MONSTER_SHROOM: ContentId = ContentId::from_raw(10_003);
pub const MONSTER_DEV_GUARANTEED_DROP: ContentId = ContentId::from_raw(10_004);
pub const MONSTER_DEV_MIXED_DROPS: ContentId = ContentId::from_raw(10_005);

pub const NPC_WELCOME_TRAVELER_STAYED: ContentId = ContentId::from_raw(20_001);
pub const NPC_WELCOME_GATE_WATCHMAN: ContentId = ContentId::from_raw(20_002);
pub const NPC_WELCOME_SHOPKEEPER: ContentId = ContentId::from_raw(20_003);
pub const NPC_WELCOME_WORKSHOP_CRAFTSPERSON: ContentId = ContentId::from_raw(20_004);

pub const MAP1: ContentId = ContentId::from_raw(50_001);
pub const MAP2: ContentId = ContentId::from_raw(50_002);
pub const MAP4: ContentId = ContentId::from_raw(50_004);
pub const MAP5: ContentId = ContentId::from_raw(50_005);
pub const MAP6: ContentId = ContentId::from_raw(50_006);
pub const MAP7: ContentId = ContentId::from_raw(50_007);
pub const MAP8: ContentId = ContentId::from_raw(50_008);

pub const ITEM_CLOTH_CAP: ContentId = ContentId::from_raw(30_001);
pub const ITEM_CLOTH_PANTS: ContentId = ContentId::from_raw(30_002);
pub const ITEM_IRON_BOOTS: ContentId = ContentId::from_raw(30_003);
pub const ITEM_LEATHER_GLOVES: ContentId = ContentId::from_raw(30_004);
pub const ITEM_PLATE_CUIRASS: ContentId = ContentId::from_raw(30_005);
pub const ITEM_PRACTICE_SWORD: ContentId = ContentId::from_raw(30_006);
pub const ITEM_TUNIC: ContentId = ContentId::from_raw(30_007);
pub const ITEM_UNADORNED: ContentId = ContentId::from_raw(30_008);
pub const ITEM_IRON_SCRAP: ContentId = ContentId::from_raw(30_009);
pub const ITEM_REPAIR_HAMMER: ContentId = ContentId::from_raw(30_010);
pub const ITEM_SMALL_POTION: ContentId = ContentId::from_raw(30_011);
pub const ITEM_PACKAGE: ContentId = ContentId::from_raw(30_012);
pub const ITEM_ROAD_MARKER_CLOTH_BUNDLE: ContentId = ContentId::from_raw(30_013);
pub const ITEM_WATCH_SIGNAL_LANTERN: ContentId = ContentId::from_raw(30_014);
pub const ITEM_DEV_SAMPLE_SCRAP: ContentId = ContentId::from_raw(30_015);
pub const ITEM_DEBUG_BANDANA_RED: ContentId = ContentId::from_raw(30_000);

pub const WORLD_OBJECT_CHEST: ContentId = ContentId::from_raw(60_001);
pub const WORLD_OBJECT_MAP_B_SWITCH: ContentId = ContentId::from_raw(60_002);
pub const WORLD_OBJECT_SWITCH: ContentId = ContentId::from_raw(60_003);
pub const WORLD_OBJECT_MAP1_PORTAL_001: ContentId = ContentId::from_raw(60_004);
pub const WORLD_OBJECT_MAP2_PORTAL_001: ContentId = ContentId::from_raw(60_005);
pub const WORLD_OBJECT_MAP4_PORTAL_001: ContentId = ContentId::from_raw(60_006);
pub const WORLD_OBJECT_MAP5_PORTAL_001: ContentId = ContentId::from_raw(60_007);
pub const WORLD_OBJECT_MAP5_PORTAL_002: ContentId = ContentId::from_raw(60_008);
pub const WORLD_OBJECT_MAP5_PORTAL_003: ContentId = ContentId::from_raw(60_009);
pub const WORLD_OBJECT_MAP6_PORTAL_001: ContentId = ContentId::from_raw(60_010);
pub const WORLD_OBJECT_MAP7_PORTAL_001: ContentId = ContentId::from_raw(60_011);
pub const WORLD_OBJECT_MAP7_PORTAL_002: ContentId = ContentId::from_raw(60_012);
pub const WORLD_OBJECT_MAP8_PORTAL_001: ContentId = ContentId::from_raw(60_013);
pub const WORLD_OBJECT_MAP1_PORTAL_002: ContentId = ContentId::from_raw(60_014);
pub const WORLD_OBJECT_MAP4_PORTAL_002: ContentId = ContentId::from_raw(60_015);

/// Runtime basic-attack override for an equipped weapon, if that weapon defines one.
#[must_use]
pub fn weapon_basic_attack(item_definition: ContentId) -> Option<ContentId> {
    match item_definition {
        ITEM_PRACTICE_SWORD => Some(ABILITY_PRACTICE_SWORD_STRIKE),
        _ => None,
    }
}

/// Temporary migration lookup for existing authored labels.
///
/// This must disappear after production JSON/call sites store the numeric IDs directly.
#[must_use]
pub fn allocated_id_for_label(label: &str) -> Option<ContentId> {
    Some(match label {
        "skill.basic.strike" => ABILITY_BASIC_STRIKE,
        "skill.debug.practice_sword_strike" => ABILITY_PRACTICE_SWORD_STRIKE,
        "skill.movement.dash" => ABILITY_MOVEMENT_DASH,
        "monster.slime.red" => MONSTER_RED_SLIME,
        "monster.moss_crab" => MONSTER_MOSS_CRAB,

        "monster.shroom" => MONSTER_SHROOM,
        "monster.dev.guaranteed_drop" => MONSTER_DEV_GUARANTEED_DROP,
        "monster.dev.mixed_drops" => MONSTER_DEV_MIXED_DROPS,
        "npc.welcome.traveler_stayed" => NPC_WELCOME_TRAVELER_STAYED,
        "npc.welcome.gate_watchman" => NPC_WELCOME_GATE_WATCHMAN,
        "npc.welcome.shopkeeper" => NPC_WELCOME_SHOPKEEPER,
        "npc.welcome.workshop_craftsperson" => NPC_WELCOME_WORKSHOP_CRAFTSPERSON,
        "map.map1" => MAP1,
        "map.map2" => MAP2,
        "map.map4" => MAP4,
        "map.map5" => MAP5,
        "map.map6" => MAP6,
        "map.map7" => MAP7,
        "map.map8" => MAP8,
        "equipment.debug.cloth_cap" => ITEM_CLOTH_CAP,
        "equipment.debug.cloth_pants" => ITEM_CLOTH_PANTS,
        "equipment.debug.iron_boots" => ITEM_IRON_BOOTS,
        "equipment.debug.leather_gloves" => ITEM_LEATHER_GLOVES,
        "equipment.debug.plate_cuirass" => ITEM_PLATE_CUIRASS,
        "equipment.debug.practice_sword" => ITEM_PRACTICE_SWORD,
        "equipment.debug.tunic" => ITEM_TUNIC,
        "equipment.debug.unadorned" => ITEM_UNADORNED,
        "item.debug.iron_scrap" => ITEM_IRON_SCRAP,
        "item.debug.repair_hammer" => ITEM_REPAIR_HAMMER,
        "item.debug.small_potion" => ITEM_SMALL_POTION,
        "item.package" => ITEM_PACKAGE,
        "item.welcome.road_marker_cloth_bundle" => ITEM_ROAD_MARKER_CLOTH_BUNDLE,
        "item.welcome.watch_signal_lantern" => ITEM_WATCH_SIGNAL_LANTERN,
        "item.dev.sample_scrap" => ITEM_DEV_SAMPLE_SCRAP,
        "item.debug.bandana.red" => ITEM_DEBUG_BANDANA_RED,
        "entity.interactable.chest" => WORLD_OBJECT_CHEST,
        "entity.interactable.map_b_switch" => WORLD_OBJECT_MAP_B_SWITCH,
        "entity.interactable.switch" => WORLD_OBJECT_SWITCH,
        "map.map1.portal.001" => WORLD_OBJECT_MAP1_PORTAL_001,
        "map.map2.portal.001" => WORLD_OBJECT_MAP2_PORTAL_001,
        "map.map4.portal.001" => WORLD_OBJECT_MAP4_PORTAL_001,
        "map.map5.portal.001" => WORLD_OBJECT_MAP5_PORTAL_001,
        "map.map5.portal.002" => WORLD_OBJECT_MAP5_PORTAL_002,
        "map.map5.portal.003" => WORLD_OBJECT_MAP5_PORTAL_003,
        "map.map6.portal.001" => WORLD_OBJECT_MAP6_PORTAL_001,
        "map.map7.portal.001" => WORLD_OBJECT_MAP7_PORTAL_001,
        "map.map7.portal.002" => WORLD_OBJECT_MAP7_PORTAL_002,
        "map.map8.portal.001" => WORLD_OBJECT_MAP8_PORTAL_001,
        "map.map1.portal.002" => WORLD_OBJECT_MAP1_PORTAL_002,
        "map.map4.portal.002" => WORLD_OBJECT_MAP4_PORTAL_002,
        _ => return None,
    })
}

#[must_use]
pub fn label_for_allocated_id(id: ContentId) -> Option<&'static str> {
    Some(match id {
        ABILITY_BASIC_STRIKE => "skill.basic.strike",
        ABILITY_PRACTICE_SWORD_STRIKE => "skill.debug.practice_sword_strike",
        ABILITY_MOVEMENT_DASH => "skill.movement.dash",
        MONSTER_RED_SLIME => "monster.slime.red",
        MONSTER_MOSS_CRAB => "monster.moss_crab",

        MONSTER_SHROOM => "monster.shroom",
        MONSTER_DEV_GUARANTEED_DROP => "monster.dev.guaranteed_drop",
        MONSTER_DEV_MIXED_DROPS => "monster.dev.mixed_drops",
        NPC_WELCOME_TRAVELER_STAYED => "npc.welcome.traveler_stayed",
        NPC_WELCOME_GATE_WATCHMAN => "npc.welcome.gate_watchman",
        NPC_WELCOME_SHOPKEEPER => "npc.welcome.shopkeeper",
        NPC_WELCOME_WORKSHOP_CRAFTSPERSON => "npc.welcome.workshop_craftsperson",
        MAP1 => "map.map1",
        MAP2 => "map.map2",
        MAP4 => "map.map4",
        MAP5 => "map.map5",
        MAP6 => "map.map6",
        MAP7 => "map.map7",
        MAP8 => "map.map8",
        ITEM_CLOTH_CAP => "equipment.debug.cloth_cap",
        ITEM_CLOTH_PANTS => "equipment.debug.cloth_pants",
        ITEM_IRON_BOOTS => "equipment.debug.iron_boots",
        ITEM_LEATHER_GLOVES => "equipment.debug.leather_gloves",
        ITEM_PLATE_CUIRASS => "equipment.debug.plate_cuirass",
        ITEM_PRACTICE_SWORD => "equipment.debug.practice_sword",
        ITEM_TUNIC => "equipment.debug.tunic",
        ITEM_UNADORNED => "equipment.debug.unadorned",
        ITEM_IRON_SCRAP => "item.debug.iron_scrap",
        ITEM_REPAIR_HAMMER => "item.debug.repair_hammer",
        ITEM_SMALL_POTION => "item.debug.small_potion",
        ITEM_PACKAGE => "item.package",
        ITEM_ROAD_MARKER_CLOTH_BUNDLE => "item.welcome.road_marker_cloth_bundle",
        ITEM_WATCH_SIGNAL_LANTERN => "item.welcome.watch_signal_lantern",
        ITEM_DEV_SAMPLE_SCRAP => "item.dev.sample_scrap",
        ITEM_DEBUG_BANDANA_RED => "item.debug.bandana.red",
        WORLD_OBJECT_CHEST => "entity.interactable.chest",
        WORLD_OBJECT_MAP_B_SWITCH => "entity.interactable.map_b_switch",
        WORLD_OBJECT_SWITCH => "entity.interactable.switch",
        WORLD_OBJECT_MAP1_PORTAL_001 => "map.map1.portal.001",
        WORLD_OBJECT_MAP2_PORTAL_001 => "map.map2.portal.001",
        WORLD_OBJECT_MAP4_PORTAL_001 => "map.map4.portal.001",
        WORLD_OBJECT_MAP5_PORTAL_001 => "map.map5.portal.001",
        WORLD_OBJECT_MAP5_PORTAL_002 => "map.map5.portal.002",
        WORLD_OBJECT_MAP5_PORTAL_003 => "map.map5.portal.003",
        WORLD_OBJECT_MAP6_PORTAL_001 => "map.map6.portal.001",
        WORLD_OBJECT_MAP7_PORTAL_001 => "map.map7.portal.001",
        WORLD_OBJECT_MAP7_PORTAL_002 => "map.map7.portal.002",
        WORLD_OBJECT_MAP8_PORTAL_001 => "map.map8.portal.001",
        WORLD_OBJECT_MAP1_PORTAL_002 => "map.map1.portal.002",
        WORLD_OBJECT_MAP4_PORTAL_002 => "map.map4.portal.002",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ContentKind;

    #[test]
    fn allocations_are_in_the_expected_blocks() {
        for id in [
            ITEM_CLOTH_CAP,
            ITEM_CLOTH_PANTS,
            ITEM_IRON_BOOTS,
            ITEM_LEATHER_GLOVES,
            ITEM_PLATE_CUIRASS,
            ITEM_PRACTICE_SWORD,
            ITEM_TUNIC,
            ITEM_UNADORNED,
            ITEM_IRON_SCRAP,
            ITEM_REPAIR_HAMMER,
            ITEM_SMALL_POTION,
            ITEM_PACKAGE,
            ITEM_ROAD_MARKER_CLOTH_BUNDLE,
            ITEM_WATCH_SIGNAL_LANTERN,
            ITEM_DEV_SAMPLE_SCRAP,
            ITEM_DEBUG_BANDANA_RED,
        ] {
            assert_eq!(id.kind(), Some(ContentKind::Item));
        }
        for id in [
            ABILITY_BASIC_STRIKE,
            ABILITY_PRACTICE_SWORD_STRIKE,
            ABILITY_MOVEMENT_DASH,
        ] {
            assert_eq!(id.kind(), Some(ContentKind::Ability));
        }
        for id in [
            MONSTER_RED_SLIME,
            MONSTER_MOSS_CRAB,
            MONSTER_SHROOM,
            MONSTER_DEV_GUARANTEED_DROP,
            MONSTER_DEV_MIXED_DROPS,
        ] {
            assert_eq!(id.kind(), Some(ContentKind::Monster));
        }
        for id in [
            NPC_WELCOME_TRAVELER_STAYED,
            NPC_WELCOME_GATE_WATCHMAN,
            NPC_WELCOME_SHOPKEEPER,
            NPC_WELCOME_WORKSHOP_CRAFTSPERSON,
        ] {
            assert_eq!(id.kind(), Some(ContentKind::Npc));
        }
        for id in [MAP1, MAP2, MAP4, MAP5, MAP6, MAP7, MAP8] {
            assert_eq!(id.kind(), Some(ContentKind::Map));
        }
        for id in [
            WORLD_OBJECT_CHEST,
            WORLD_OBJECT_MAP_B_SWITCH,
            WORLD_OBJECT_SWITCH,
            WORLD_OBJECT_MAP1_PORTAL_001,
            WORLD_OBJECT_MAP2_PORTAL_001,
            WORLD_OBJECT_MAP4_PORTAL_001,
            WORLD_OBJECT_MAP5_PORTAL_001,
            WORLD_OBJECT_MAP5_PORTAL_002,
            WORLD_OBJECT_MAP5_PORTAL_003,
            WORLD_OBJECT_MAP6_PORTAL_001,
            WORLD_OBJECT_MAP7_PORTAL_001,
            WORLD_OBJECT_MAP7_PORTAL_002,
            WORLD_OBJECT_MAP8_PORTAL_001,
            WORLD_OBJECT_MAP1_PORTAL_002,
            WORLD_OBJECT_MAP4_PORTAL_002,
        ] {
            assert_eq!(id.kind(), Some(ContentKind::WorldObject));
        }
    }

    #[test]
    fn migration_labels_round_trip_through_one_allocation() {
        for label in [
            "skill.basic.strike",
            "skill.debug.practice_sword_strike",
            "skill.movement.dash",
            "monster.slime.red",
            "monster.moss_crab",
            "npc.welcome.traveler_stayed",
            "npc.welcome.gate_watchman",
            "npc.welcome.shopkeeper",
            "npc.welcome.workshop_craftsperson",
            "map.map1",
            "map.map2",
            "map.map4",
            "map.map5",
            "map.map6",
            "map.map7",
            "map.map8",
            "equipment.debug.practice_sword",
            "item.debug.small_potion",
            "item.package",
            "item.welcome.watch_signal_lantern",
            "entity.interactable.chest",
            "map.map1.portal.001",
            "map.map2.portal.001",
            "map.map4.portal.001",
            "map.map5.portal.001",
            "map.map5.portal.002",
            "map.map5.portal.003",
            "map.map6.portal.001",
            "map.map7.portal.001",
            "map.map7.portal.002",
            "map.map8.portal.001",
            "map.map1.portal.002",
            "map.map4.portal.002",
        ] {
            let id = allocated_id_for_label(label).expect("allocated label");
            assert_eq!(label_for_allocated_id(id), Some(label));
        }
        assert_eq!(allocated_id_for_label("item.not.allocated"), None);
    }

    #[test]
    fn weapon_basic_attack_only_maps_supported_weapon_overrides() {
        assert_eq!(
            weapon_basic_attack(ITEM_PRACTICE_SWORD),
            Some(ABILITY_PRACTICE_SWORD_STRIKE)
        );
        assert_eq!(weapon_basic_attack(ITEM_TUNIC), None);
    }
}

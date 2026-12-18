//! Roster metadata shared by PostgreSQL and the in-memory unit fixture.
//!
//! Character state is not written to `identity.json` or `char_*.json`.

use purgatory_common::{CharacterId, CharacterName, ContentId};
use serde::{Deserialize, Serialize};

use crate::domain::DurableEquipmentSlot;

pub const MAX_ROSTER_SIZE: usize = 3;

/// Identity/selection metadata only. Gameplay state lives in PostgreSQL.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CharacterRosterEntry {
    pub character_id: CharacterId,
    pub display_name: CharacterName,
}

/// One equipped paper-doll source. No item instance id.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct EquippedVisual {
    pub slot: DurableEquipmentSlot,
    pub content_id: ContentId,
}

/// Roster row plus the equipped visuals the character-select screen may show.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CharacterFrontendCard {
    pub character_id: CharacterId,
    pub display_name: CharacterName,
    pub roster_position: u8,
    pub equipped: Vec<EquippedVisual>,
}

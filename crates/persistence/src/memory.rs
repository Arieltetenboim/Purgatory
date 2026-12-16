//! In-memory roster fixture for unit tests.
//!
//! This is not a durable writer and it does not create files. Server startup
//! never selects it.

use std::collections::{BTreeMap, BTreeSet};

use purgatory_common::{CharacterId, CharacterName, ContentId, DevLogin};

use crate::character::{PersistentCharacter, PersistentCharacterSnapshot, SnapshotSaveOutcome};
use crate::domain::CharacterNarrativeState;
use crate::domain::DurableEquipmentSlot;
use crate::error::{CreateCharacterRejection, PersistError};
use crate::identity::{
    CharacterFrontendCard, CharacterRosterEntry, EquippedVisual, MAX_ROSTER_SIZE,
};
use crate::lifecycle::OwnedRestore;

#[derive(Clone)]
struct FixtureCharacter {
    entry: CharacterRosterEntry,
    character: PersistentCharacter,
}

#[derive(Default)]
pub(crate) struct MemoryStore {
    users: BTreeSet<String>,
    next_character_id: u64,
    /// login → roster order
    rosters: BTreeMap<String, Vec<CharacterId>>,
    characters: BTreeMap<u64, FixtureCharacter>,
    names: BTreeSet<String>,
    equipped: BTreeMap<u64, Vec<EquippedVisual>>,
    /// Password accounts (ADR-0079). Their logins are also in `users`.
    pub(crate) accounts: crate::accounts::MemoryAccounts,
}

impl MemoryStore {
    pub(crate) fn new() -> Self {
        Self {
            next_character_id: 1,
            ..Self::default()
        }
    }

    pub(crate) fn provision_dev_user(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        if self.accounts.is_account(login) {
            return Ok(false);
        }
        self.accounts.add_dev_login(login);
        Ok(self.users.insert(login.as_str().to_string()))
    }

    pub(crate) fn dev_login_allowed(&self, login: &DevLogin) -> bool {
        self.users.contains(login.as_str()) && !self.accounts.is_account(login)
    }

    /// Account logins are login names like development users: add any the
    /// account store created.
    pub(crate) fn sync_account_logins(&mut self) {
        for login in self.accounts.logins() {
            self.users.insert(login.to_string());
        }
    }

    pub(crate) fn user_registered(&self, login: &DevLogin) -> bool {
        self.users.contains(login.as_str())
    }

    fn require_user(&self, login: &DevLogin) -> Result<(), PersistError> {
        if self.user_registered(login) {
            Ok(())
        } else {
            Err(unregistered())
        }
    }

    pub(crate) fn resolve_existing(
        &self,
        login: &DevLogin,
    ) -> Result<PersistentCharacter, PersistError> {
        self.require_user(login)?;
        let id = self
            .rosters
            .get(login.as_str())
            .and_then(|roster| roster.first().copied())
            .ok_or_else(|| PersistError::storage("development user has no character to resolve"))?;
        Ok(self
            .characters
            .get(&id.raw())
            .expect("roster id")
            .character
            .clone())
    }

    pub(crate) fn load_owned_character(
        &self,
        login: &DevLogin,
        id: CharacterId,
    ) -> Result<Option<PersistentCharacter>, PersistError> {
        self.require_user(login)?;
        if !self.owns(login, id) {
            return Ok(None);
        }
        Ok(Some(
            self.characters
                .get(&id.raw())
                .expect("owned character")
                .character
                .clone(),
        ))
    }

    pub(crate) fn save_snapshot_outcome(
        &mut self,
        snapshot: PersistentCharacterSnapshot,
    ) -> Result<SnapshotSaveOutcome, PersistError> {
        if let Some(row) = self.characters.get_mut(&snapshot.character_id.raw()) {
            row.character.persistence_revision = snapshot.persistence_revision;
            row.character.restore = snapshot.restore;
            row.character.instance_exit = snapshot.instance_exit;
            let mut health_applied = false;
            if snapshot.health_revision > row.character.health_revision
                && snapshot.current_health_milli.is_some()
            {
                row.character.current_health_milli = snapshot.current_health_milli;
                row.character.health_revision = snapshot.health_revision;
                health_applied = true;
            }
            return Ok(SnapshotSaveOutcome {
                applied: true,
                ignored_stale: false,
                health_applied,
            });
        }
        let name = CharacterName::parse("Saved").expect("fixture name");
        self.names.insert(name.as_str().to_string());
        let health_applied = snapshot.current_health_milli.is_some();
        self.characters.insert(
            snapshot.character_id.raw(),
            FixtureCharacter {
                entry: CharacterRosterEntry {
                    character_id: snapshot.character_id,
                    display_name: name,
                },
                character: PersistentCharacter {
                    schema_version: crate::PERSISTENCE_SCHEMA_VERSION,
                    character_id: snapshot.character_id,
                    persistence_revision: snapshot.persistence_revision,
                    restore: snapshot.restore,
                    instance_exit: snapshot.instance_exit,
                    current_health_milli: snapshot.current_health_milli,
                    health_revision: snapshot.health_revision,
                },
            },
        );
        Ok(SnapshotSaveOutcome {
            applied: true,
            ignored_stale: false,
            health_applied,
        })
    }

    /// `Ok(None)` means the registered user does not own the character.
    pub(crate) fn admit(
        &self,
        login: &DevLogin,
        character_id: CharacterId,
    ) -> Result<Option<OwnedRestore>, PersistError> {
        self.require_user(login)?;
        if !self.owns(login, character_id) {
            return Ok(None);
        }
        let character = self
            .characters
            .get(&character_id.raw())
            .expect("owned character")
            .character
            .clone();
        Ok(Some(OwnedRestore {
            character,
            items: Vec::new(),
            narrative: CharacterNarrativeState::default(),
            ability_cooldowns: Vec::new(),
        }))
    }

    pub(crate) fn lookup(&self, login: &DevLogin) -> Result<Option<CharacterId>, PersistError> {
        self.require_user(login)?;
        Ok(self
            .rosters
            .get(login.as_str())
            .and_then(|roster| roster.first().copied()))
    }

    pub(crate) fn roster_cards(
        &self,
        login: &DevLogin,
    ) -> Result<Vec<CharacterFrontendCard>, PersistError> {
        self.require_user(login)?;
        let Some(ids) = self.rosters.get(login.as_str()) else {
            return Ok(Vec::new());
        };
        Ok(ids
            .iter()
            .enumerate()
            .map(|(position, id)| {
                let entry = &self.characters.get(&id.raw()).expect("roster id").entry;
                CharacterFrontendCard {
                    character_id: entry.character_id,
                    display_name: entry.display_name.clone(),
                    roster_position: u8::try_from(position).unwrap_or(u8::MAX),
                    equipped: self.equipped.get(&id.raw()).cloned().unwrap_or_default(),
                }
            })
            .collect())
    }

    /// Fixture-only appearance. PostgreSQL reads committed item rows instead.
    pub(crate) fn note_equipped(
        &mut self,
        id: CharacterId,
        slot: DurableEquipmentSlot,
        content_id: ContentId,
    ) -> Result<(), PersistError> {
        if !self.characters.contains_key(&id.raw()) {
            return Err(PersistError::storage("fixture character is missing"));
        }
        let visuals = self.equipped.entry(id.raw()).or_default();
        if let Some(existing) = visuals.iter_mut().find(|visual| visual.slot == slot) {
            existing.content_id = content_id;
        } else {
            visuals.push(EquippedVisual { slot, content_id });
        }
        Ok(())
    }

    pub(crate) fn roster(
        &self,
        login: &DevLogin,
    ) -> Result<Vec<CharacterRosterEntry>, PersistError> {
        self.require_user(login)?;
        let Some(ids) = self.rosters.get(login.as_str()) else {
            return Ok(Vec::new());
        };
        Ok(ids
            .iter()
            .map(|id| {
                self.characters
                    .get(&id.raw())
                    .expect("roster id")
                    .entry
                    .clone()
            })
            .collect())
    }

    pub(crate) fn create_character(
        &mut self,
        login: &DevLogin,
        name: &str,
    ) -> Result<CharacterRosterEntry, PersistError> {
        self.require_user(login)?;
        let display_name = CharacterName::parse(name).map_err(|err| {
            PersistError::CreateRejected(CreateCharacterRejection::InvalidName(err))
        })?;
        let roster_len = self
            .rosters
            .get(login.as_str())
            .map(|roster| roster.len())
            .unwrap_or(0);
        if roster_len >= MAX_ROSTER_SIZE {
            return Err(PersistError::CreateRejected(
                CreateCharacterRejection::RosterFull,
            ));
        }
        let key = display_name.uniqueness_key();
        if self.names.contains(&key) {
            return Err(PersistError::CreateRejected(
                CreateCharacterRejection::NameTaken,
            ));
        }
        if self.next_character_id == 0 || self.next_character_id == u64::MAX {
            return Err(PersistError::CharacterIdsExhausted);
        }
        let id = CharacterId::from_raw(self.next_character_id);
        self.next_character_id += 1;
        let entry = CharacterRosterEntry {
            character_id: id,
            display_name,
        };
        self.names.insert(key);
        self.rosters
            .entry(login.as_str().to_string())
            .or_default()
            .push(id);
        self.characters.insert(
            id.raw(),
            FixtureCharacter {
                entry: entry.clone(),
                character: PersistentCharacter::new_default(id),
            },
        );
        Ok(entry)
    }

    pub(crate) fn owns(&self, login: &DevLogin, id: CharacterId) -> bool {
        self.rosters
            .get(login.as_str())
            .is_some_and(|roster| roster.contains(&id))
    }
}

fn unregistered() -> PersistError {
    PersistError::CreateRejected(CreateCharacterRejection::Unregistered)
}

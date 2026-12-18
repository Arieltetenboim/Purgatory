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
    /// The account occupancy book lives on this store so a password session
    /// and a gameplay acquire share one row.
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

    pub(crate) fn acquire_account_occupancy(
        &mut self,
        login: &DevLogin,
        attempt_id: &str,
        credential_id: &str,
        holder: &str,
        dev_login: bool,
        now_ms: u64,
    ) -> Result<crate::occupancy::AcquireOccupancy, PersistError> {
        use crate::occupancy::{AcquireOccupancy, OccupancyRefusal};
        if !self.user_registered(login) {
            // The fixture is not the production writer. PostgreSQL refuses
            // an unknown name. Tests open sessions by a verified name.
            if login.as_str() != crate::postgres::DEVELOPMENT_PROBE_LOGIN {
                self.provision_dev_user(login)?;
            } else {
                return Ok(AcquireOccupancy::Refused(OccupancyRefusal::Unregistered));
            }
        }
        if dev_login && self.accounts.is_account(login) {
            return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotDevLogin));
        }
        if !dev_login && !self.accounts.is_account(login) {
            return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
        }
        let idle = crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64;
        let absolute = crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64;
        let outcome = self.accounts.occupancy.acquire(
            login.as_str(),
            attempt_id,
            credential_id,
            holder,
            now_ms,
            idle,
            absolute,
        );
        if let AcquireOccupancy::Granted(grant) = &outcome
            && grant.fresh
        {
            let kind = if self.accounts.is_account(login) {
                crate::occupancy::CredentialKind::PasswordSession
            } else {
                crate::occupancy::CredentialKind::Development
            };
            self.accounts.occupancy.set_kind(login.as_str(), kind);
        }
        Ok(outcome)
    }

    /// Fixture helper: record a password account even when the login was
    /// already provisioned as a development name.
    pub(crate) fn note_password_account(&mut self, login: &DevLogin) {
        self.accounts.ensure_password_account(login);
        self.users.insert(login.as_str().to_string());
    }

    pub(crate) fn continue_authenticated_occupancy(
        &mut self,
        login: &DevLogin,
        credential_id: &str,
        holder: &str,
        now_ms: u64,
    ) -> Result<crate::occupancy::AcquireOccupancy, PersistError> {
        if !self.user_registered(login) {
            return Ok(crate::occupancy::AcquireOccupancy::Refused(
                crate::occupancy::OccupancyRefusal::NotContinuable,
            ));
        }
        let idle = crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64;
        let absolute = crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64;
        Ok(self.accounts.occupancy.continue_authenticated(
            login.as_str(),
            credential_id,
            holder,
            now_ms,
            idle,
            absolute,
        ))
    }

    pub(crate) fn adopt_gameplay_occupancy(
        &mut self,
        login: &DevLogin,
        credential_id: Option<&str>,
        holder: &str,
        now_ms: u64,
    ) -> Result<crate::occupancy::AcquireOccupancy, PersistError> {
        let idle = crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64;
        let absolute = crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64;
        Ok(self.accounts.occupancy.adopt_gameplay(
            login.as_str(),
            credential_id,
            holder,
            now_ms,
            idle,
            absolute,
        ))
    }

    pub(crate) fn release_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        now_ms: u64,
    ) -> crate::occupancy::ReleaseOccupancy {
        let credential = self.accounts.occupancy.credential(login.as_str());
        let kind = self.accounts.occupancy.kind(login.as_str());
        let result = self
            .accounts
            .occupancy
            .release(login.as_str(), generation, now_ms);
        if result == crate::occupancy::ReleaseOccupancy::Released
            && kind == Some(crate::occupancy::CredentialKind::PasswordSession)
            && let Some(credential) = credential
        {
            self.accounts.revoke_owned_session(login, &credential);
        }
        result
    }

    pub(crate) fn renew_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
        now_ms: u64,
    ) -> crate::occupancy::RenewOccupancy {
        if self.accounts.occupancy.kind(login.as_str())
            == Some(crate::occupancy::CredentialKind::PasswordSession)
        {
            let credential = self
                .accounts
                .occupancy
                .credential(login.as_str())
                .unwrap_or_default();
            if let Some(refusal) = self.accounts.password_renewal(login, &credential) {
                return refusal;
            }
        }
        self.accounts.occupancy.renew(
            login.as_str(),
            generation,
            holder,
            now_ms,
            crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64,
            crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64,
        )
    }

    pub(crate) fn note_account_liveness(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
        now_ms: u64,
    ) -> crate::occupancy::LivenessNote {
        self.accounts.occupancy.note_liveness(
            login.as_str(),
            generation,
            holder,
            now_ms,
            crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64,
        )
    }

    pub(crate) fn resume_frontend_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
        next_holder: &str,
        now_ms: u64,
    ) -> Result<u64, crate::occupancy::OccupancyRefusal> {
        self.accounts.occupancy.resume_frontend(
            login.as_str(),
            generation,
            holder,
            next_holder,
            now_ms,
            crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64,
        )
    }

    pub(crate) fn bump_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
        now_ms: u64,
    ) -> Option<u64> {
        self.accounts.occupancy.bump(
            login.as_str(),
            generation,
            holder,
            now_ms,
            crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64,
            crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64,
        )
    }

    pub(crate) fn account_occupancy_generation(
        &self,
        login: &DevLogin,
        now_ms: u64,
    ) -> Option<u64> {
        self.accounts.occupancy.generation(login.as_str(), now_ms)
    }

    #[cfg(test)]
    pub(crate) fn block_gameplay_occupancy(&mut self, login: &DevLogin) {
        self.accounts.occupancy.block_gameplay(login.as_str());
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

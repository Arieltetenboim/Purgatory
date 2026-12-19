use purgatory_common::{CharacterId, ContentId, DevLogin, ItemInstanceId};

use crate::accounts::{AccountStore, SessionTokenAdmission, TokenAdmission};
use crate::character::{PersistentCharacter, PersistentCharacterSnapshot, SnapshotSaveOutcome};
use crate::domain::DurableEquipmentSlot;
use crate::domain::{
    CharacterNarrativeState, DurableCommand, DurableCommandResult, DurableContentRules, ItemRecord,
};
use crate::error::PersistError;
use crate::identity::{CharacterFrontendCard, CharacterRosterEntry};
#[cfg(test)]
use crate::lifecycle::LeaseBarrier;
use crate::lifecycle::{
    Admission, ChannelClaim, CrashRecoveryRequest, LeaseAuthority, LeaseHolder, LeaseMove,
    LeaseMoveOutcome, OwnedRestore, RecoveryAuthority, TransferAdmission, TransferObservation,
    TransferProof, UnresolvedLease,
};
use crate::memory::MemoryStore;
use crate::postgres::{PostgresSettings, PostgresStore};

/// PostgreSQL grants a generation or refuses while another session's lease is
/// still live. The unit fixture grants without a lease.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum SessionAdmission {
    Granted {
        authority: Option<LeaseAuthority>,
        restore: Box<OwnedRestore>,
    },
    Held,
    NotOwned,
    /// Unresolved continuity blocks ordinary admit. Not crash-recovery authority.
    Unresolved(UnresolvedLease),
    /// The channel cap was already full. The lease was not written.
    Full,
}

/// An admission-ticket entry. `occupancy_generation` is set only when the
/// lease committed and this process became the occupancy's release owner.
#[derive(Debug)]
pub struct InitialEntry {
    pub admission: SessionAdmission,
    pub occupancy_generation: Option<u64>,
}

/// Single-threaded owner of development users and character state.
///
/// Server startup uses [`Self::open_from_env`] on the persistence worker and
/// only reopens an initialized database. Creating or resetting that database
/// is a separate administration operation. [`Self::unit_fixture`] is an
/// in-memory test double and does not write files.
pub struct PersistenceService {
    backend: Backend,
}

enum Backend {
    Postgres(Box<PostgresStore>),
    Fixture(Box<MemoryStore>),
}

fn missing_database_url() -> PersistError {
    PersistError::storage(
        "PURGATORY_DATABASE_URL is required; there is no file-backed game database",
    )
}

fn occupancy_now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

fn fixture_has_no_durable_store(what: &str) -> PersistError {
    PersistError::migration(
        "<postgresql>",
        format!("{what} require the postgresql writer"),
    )
}

impl PersistenceService {
    /// In-memory roster for unit tests. Does not open a database or write files.
    pub fn unit_fixture() -> Self {
        Self {
            backend: Backend::Fixture(Box::new(MemoryStore::new())),
        }
    }

    /// Marks fixture occupancy as held by live gameplay. PostgreSQL ignores this.
    pub fn fixture_block_gameplay(&mut self, login: &DevLogin) {
        if let Backend::Fixture(store) = &mut self.backend {
            store.block_gameplay_occupancy(login);
        }
    }

    pub fn open_postgresql(settings: &PostgresSettings) -> Result<Self, PersistError> {
        Ok(Self {
            backend: Backend::Postgres(Box::new(PostgresStore::open(settings)?)),
        })
    }

    /// Apply migrations and empty durable metadata inside an existing database.
    /// Does not create the physical database and does not read legacy files.
    pub fn bootstrap_postgresql(settings: &PostgresSettings) -> Result<(), PersistError> {
        PostgresStore::bootstrap(settings)
    }

    /// Server startup. PostgreSQL is required. The dedicated server calls this
    /// on the persistence worker, outside the Tokio runtime. A missing URL
    /// does not open a file writer.
    pub fn open_from_env() -> Result<Self, PersistError> {
        Self::open_configured(PostgresSettings::from_env()?)
    }

    pub fn bootstrap_from_env() -> Result<(), PersistError> {
        match PostgresSettings::from_env()? {
            Some(settings) => Self::bootstrap_postgresql(&settings),
            None => Err(missing_database_url()),
        }
    }

    fn open_configured(settings: Option<PostgresSettings>) -> Result<Self, PersistError> {
        match settings {
            Some(settings) => Self::open_postgresql(&settings),
            None => Err(missing_database_url()),
        }
    }

    pub fn set_durable_content_rules(&mut self, rules: DurableContentRules) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.set_rules(rules);
        }
    }

    /// Insert a development allowlist row. The restricted runtime role cannot
    /// do this; database administration uses the migration connection.
    pub fn provision_dev_user(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        if login.as_str() == crate::postgres::DEVELOPMENT_PROBE_LOGIN {
            return Err(PersistError::storage(
                "the readiness probe is not a player account",
            ));
        }
        match &mut self.backend {
            Backend::Postgres(store) => store.provision_dev_user(login),
            Backend::Fixture(store) => store.provision_dev_user(login),
        }
    }

    pub fn user_registered(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        if login.as_str() == crate::postgres::DEVELOPMENT_PROBE_LOGIN {
            return Ok(false);
        }
        match &mut self.backend {
            Backend::Postgres(store) => store.user_registered(login),
            Backend::Fixture(store) => Ok(store.user_registered(login)),
        }
    }

    /// A development login (no password) may enter only when the name is a
    /// development user and not a password account (ADR-0079).
    pub fn acquire_account_occupancy(
        &mut self,
        login: &DevLogin,
        attempt_id: &str,
        credential_id: &str,
        holder: &str,
        dev_login: bool,
    ) -> Result<crate::AcquireOccupancy, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.acquire_account_occupancy(login, attempt_id, credential_id, holder, dev_login)
            }
            Backend::Fixture(store) => store.acquire_account_occupancy(
                login,
                attempt_id,
                credential_id,
                holder,
                dev_login,
                occupancy_now_ms(),
            ),
        }
    }

    pub fn continue_authenticated_occupancy(
        &mut self,
        login: &DevLogin,
        credential_id: &str,
        holder: &str,
    ) -> Result<crate::AcquireOccupancy, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.continue_authenticated_occupancy(login, credential_id, holder)
            }
            Backend::Fixture(store) => store.continue_authenticated_occupancy(
                login,
                credential_id,
                holder,
                occupancy_now_ms(),
            ),
        }
    }

    pub fn adopt_gameplay_occupancy(
        &mut self,
        login: &DevLogin,
        credential_id: Option<&str>,
        holder: &str,
    ) -> Result<crate::AcquireOccupancy, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.adopt_gameplay_occupancy(login, credential_id, holder)
            }
            Backend::Fixture(store) => {
                store.adopt_gameplay_occupancy(login, credential_id, holder, occupancy_now_ms())
            }
        }
    }

    pub fn release_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
    ) -> Result<crate::ReleaseOccupancy, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.release_account_occupancy(login, generation),
            Backend::Fixture(store) => {
                Ok(store.release_account_occupancy(login, generation, occupancy_now_ms()))
            }
        }
    }

    pub fn renew_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
    ) -> Result<crate::occupancy::RenewOccupancy, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.renew_account_occupancy(login, generation, holder),
            Backend::Fixture(store) => {
                Ok(store.renew_account_occupancy(login, generation, holder, occupancy_now_ms()))
            }
        }
    }

    pub fn note_account_liveness(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
    ) -> Result<crate::occupancy::LivenessNote, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.note_account_liveness(login, generation, holder),
            Backend::Fixture(store) => {
                Ok(store.note_account_liveness(login, generation, holder, occupancy_now_ms()))
            }
        }
    }

    pub fn resume_frontend_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
        next_holder: &str,
    ) -> Result<Result<u64, crate::occupancy::OccupancyRefusal>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.resume_frontend_occupancy(login, generation, holder, next_holder)
            }
            Backend::Fixture(store) => Ok(store.resume_frontend_occupancy(
                login,
                generation,
                holder,
                next_holder,
                occupancy_now_ms(),
            )),
        }
    }

    pub fn bump_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
    ) -> Result<Option<u64>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.bump_account_occupancy(login, generation, holder),
            Backend::Fixture(store) => {
                Ok(store.bump_account_occupancy(login, generation, holder, occupancy_now_ms()))
            }
        }
    }

    /// Extend the row this gameplay authority holds. The login alone is not
    /// authority: an older generation or a different holder does not renew a
    /// newer occupancy. An expired row stays expired and the character lease
    /// is left to its own rules.
    pub fn touch_account_occupancy(
        &mut self,
        login: &DevLogin,
        generation: u64,
        holder: &str,
    ) -> Result<crate::occupancy::RenewOccupancy, PersistError> {
        self.renew_account_occupancy(login, generation, holder)
    }

    pub fn account_occupancy_generation(
        &mut self,
        login: &DevLogin,
    ) -> Result<Option<u64>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.account_occupancy_generation(login),
            Backend::Fixture(store) => {
                Ok(store.account_occupancy_generation(login, occupancy_now_ms()))
            }
        }
    }

    pub fn dev_login_allowed(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        if login.as_str() == crate::postgres::DEVELOPMENT_PROBE_LOGIN {
            return Ok(false);
        }
        match &mut self.backend {
            Backend::Postgres(store) => store.dev_login_allowed(login),
            Backend::Fixture(store) => Ok(store.dev_login_allowed(login)),
        }
    }

    /// Run account operations on this service's store: PostgreSQL on the
    /// worker's connection, or the fixture's memory accounts.
    pub fn with_accounts<T>(
        &mut self,
        body: impl FnOnce(&mut dyn AccountStore) -> Result<T, PersistError>,
    ) -> Result<T, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => body(&mut store.accounts()?),
            Backend::Fixture(store) => {
                let result = body(&mut store.accounts);
                store.sync_account_logins();
                result
            }
        }
    }

    /// Channel admission of a verified session token (ADR-0079).
    pub fn admit_session_token(
        &mut self,
        request: &SessionTokenAdmission,
        now: u64,
    ) -> Result<TokenAdmission, PersistError> {
        self.with_accounts(|accounts| accounts.admit_session_token(request, now))
    }

    /// Load roster slot zero for a registered user. Does not create a user or
    /// a character.
    pub fn resolve_existing(
        &mut self,
        login: &DevLogin,
    ) -> Result<PersistentCharacter, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.resolve_existing(login),
            Backend::Fixture(store) => store.resolve_existing(login),
        }
    }

    pub fn load_owned_character(
        &mut self,
        login: &DevLogin,
        id: CharacterId,
    ) -> Result<Option<PersistentCharacter>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                if !store.user_registered(login)? {
                    return Err(PersistError::CreateRejected(
                        crate::error::CreateCharacterRejection::Unregistered,
                    ));
                }
                if !store.owns(login, id)? {
                    return Ok(None);
                }
                store.load_character(id).map(Some)
            }
            Backend::Fixture(store) => store.load_owned_character(login, id),
        }
    }

    pub fn save_snapshot(
        &mut self,
        snapshot: PersistentCharacterSnapshot,
    ) -> Result<(), PersistError> {
        self.save_snapshot_leased(snapshot, None)
    }

    pub fn save_snapshot_leased(
        &mut self,
        snapshot: PersistentCharacterSnapshot,
        lease: Option<&LeaseAuthority>,
    ) -> Result<(), PersistError> {
        self.save_snapshot_leased_outcome(snapshot, lease)
            .map(|_| ())
    }

    /// Snapshot write result used by the persistence worker.
    ///
    /// A successful return distinguishes an applied restore, an ignored stale
    /// restore, and an independently applied health update. Storage failure
    /// remains an error, including an unknown commit outcome.
    pub fn save_snapshot_leased_outcome(
        &mut self,
        snapshot: PersistentCharacterSnapshot,
        lease: Option<&LeaseAuthority>,
    ) -> Result<SnapshotSaveOutcome, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.save_restore(snapshot, lease),
            Backend::Fixture(store) => store.save_snapshot_outcome(snapshot),
        }
    }

    pub fn commit_durable(
        &mut self,
        command: &DurableCommand,
    ) -> Result<DurableCommandResult, PersistError> {
        self.commit_durable_leased(command, None)
    }

    pub fn reserve_item_ids(&mut self, count: u32) -> Result<Vec<ItemInstanceId>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.reserve_item_ids(count),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("durable item ids")),
        }
    }

    pub fn read_item(&mut self, id: ItemInstanceId) -> Result<Option<ItemRecord>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.read_item(id),
            Backend::Fixture(_) => Ok(None),
        }
    }

    pub fn read_owned_restore(&mut self, id: CharacterId) -> Result<OwnedRestore, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.read_owned_restore(id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("committed character restore")),
        }
    }

    pub fn commit_durable_leased(
        &mut self,
        command: &DurableCommand,
        lease: Option<&LeaseAuthority>,
    ) -> Result<DurableCommandResult, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.commit(command, lease),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("durable commands")),
        }
    }

    pub fn admit(
        &mut self,
        login: &DevLogin,
        character_id: CharacterId,
    ) -> Result<SessionAdmission, PersistError> {
        self.admit_bound(login, character_id, None)
    }

    /// Admit gameplay and store the World Session that authorized it.
    /// `None` records no binding, so later orphan recovery cannot release the account.
    pub fn admit_bound(
        &mut self,
        login: &DevLogin,
        character_id: CharacterId,
        bind: Option<&crate::OccupancyBind>,
    ) -> Result<SessionAdmission, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => Ok(match store.admit_bound(login, character_id, bind)? {
                Admission::Granted { authority, restore } => SessionAdmission::Granted {
                    authority: Some(authority),
                    restore,
                },
                Admission::Held => SessionAdmission::Held,
                Admission::NotOwned => SessionAdmission::NotOwned,
                Admission::Unresolved(row) => SessionAdmission::Unresolved(row),
                Admission::Full => SessionAdmission::Full,
            }),
            Backend::Fixture(store) => match store.admit(login, character_id)? {
                Some(restore) => Ok(SessionAdmission::Granted {
                    authority: None,
                    restore: Box::new(restore),
                }),
                None => Ok(SessionAdmission::NotOwned),
            },
        }
    }

    pub fn supersede(
        &mut self,
        authority: &LeaseAuthority,
    ) -> Result<(LeaseAuthority, OwnedRestore), PersistError> {
        self.supersede_bound(authority, None)
    }

    pub fn supersede_bound(
        &mut self,
        authority: &LeaseAuthority,
        bind: Option<&crate::OccupancyBind>,
    ) -> Result<(LeaseAuthority, OwnedRestore), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.supersede_bound(authority, bind),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    /// World Director lease move (ADR-0083). PostgreSQL only.
    pub fn move_lease(&mut self, request: &LeaseMove) -> Result<LeaseMoveOutcome, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.move_lease(request),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    /// Target channel admission of a moved lease (ADR-0083). PostgreSQL only.
    pub fn admit_transfer(
        &mut self,
        login: &DevLogin,
        character_id: CharacterId,
        generation: u64,
        channel: i64,
    ) -> Result<TransferAdmission, PersistError> {
        self.admit_transfer_bound(login, character_id, generation, channel, None, None)
    }

    pub fn admit_transfer_bound(
        &mut self,
        login: &DevLogin,
        character_id: CharacterId,
        generation: u64,
        channel: i64,
        bind: Option<&crate::OccupancyBind>,
        admission_jti: Option<&str>,
    ) -> Result<TransferAdmission, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.admit_transfer_bound(
                login,
                character_id,
                generation,
                channel,
                bind,
                admission_jti,
            ),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    /// Initial gameplay entry for an admission ticket. The Lobby occupancy is
    /// adopted in the same transaction as the lease. A fixture has no lease.
    pub fn admit_entry(
        &mut self,
        login: &DevLogin,
        character_id: CharacterId,
        admission_jti: &str,
        credential_id: &str,
        occupancy_holder: &str,
    ) -> Result<InitialEntry, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                let (admission, occupancy_generation) = store.admit_entry_bound(
                    login,
                    character_id,
                    admission_jti,
                    credential_id,
                    occupancy_holder,
                )?;
                Ok(InitialEntry {
                    admission: match admission {
                        Admission::Granted { authority, restore } => SessionAdmission::Granted {
                            authority: Some(authority),
                            restore,
                        },
                        Admission::Held => SessionAdmission::Held,
                        Admission::NotOwned => SessionAdmission::NotOwned,
                        Admission::Unresolved(row) => SessionAdmission::Unresolved(row),
                        Admission::Full => SessionAdmission::Full,
                    },
                    occupancy_generation,
                })
            }
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn set_channel_capacity(&mut self, capacity: i64) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.set_channel_capacity(capacity);
        }
    }

    pub fn begin_transfer(
        &mut self,
        authority: &LeaseAuthority,
        transfer_id: &str,
    ) -> Result<bool, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.begin_transfer(authority, transfer_id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn clear_transfer(
        &mut self,
        authority: &LeaseAuthority,
        transfer_id: &str,
    ) -> Result<TransferProof, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.clear_transfer(authority, transfer_id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn abandon_uninstalled(&mut self, authority: &LeaseAuthority) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.abandon_uninstalled(authority),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn observe_transfer(
        &mut self,
        login: &DevLogin,
    ) -> Result<TransferObservation, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.observe_transfer(login),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn channel_slot_count(&mut self, channel_id: i64) -> Result<i64, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.channel_slot_count(channel_id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    /// Who holds `login`'s lease now. PostgreSQL only.
    pub fn live_holder(&mut self, login: &DevLogin) -> Result<Option<LeaseHolder>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.live_holder(login),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn renew_lease(&mut self, authority: &LeaseAuthority) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.renew_lease(authority),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn release_lease(&mut self, authority: &LeaseAuthority) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.release_lease(authority),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    /// Process identity stamped on live/recovering lease rows.
    pub fn server_process_id(&self) -> Option<&str> {
        match &self.backend {
            Backend::Postgres(store) => Some(store.process_id()),
            Backend::Fixture(_) => None,
        }
    }

    /// Outage recovery: extend this process's unresolved live lease after expiry.
    pub fn reclaim_outage_lease(&mut self, authority: &LeaseAuthority) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.reclaim_outage_lease(authority),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    /// Operator crash recovery. Requires configured recovery token + holder fence.
    pub fn begin_crash_recovery(
        &mut self,
        request: &CrashRecoveryRequest,
    ) -> Result<(RecoveryAuthority, OwnedRestore), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.begin_crash_recovery(request),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn finish_crash_recovery_settlement(
        &mut self,
        authority: &RecoveryAuthority,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.finish_crash_recovery_settlement(authority),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn renew_recovery_lease(
        &mut self,
        authority: &RecoveryAuthority,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.renew_recovery_lease(authority),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("character leases")),
        }
    }

    pub fn list_unresolved_leases(&mut self) -> Result<Vec<UnresolvedLease>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.list_unresolved_leases(),
            Backend::Fixture(_) => Ok(Vec::new()),
        }
    }

    pub fn replace_ability_cooldowns_recovery(
        &mut self,
        character_id: CharacterId,
        cooldowns: &[crate::character::DurableAbilityCooldown],
        authority: &RecoveryAuthority,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.replace_ability_cooldowns_recovery(character_id, cooldowns, authority)
            }
            Backend::Fixture(_) => Ok(()),
        }
    }

    pub fn set_crash_recovery_token_for_test(&mut self, token: impl Into<String>) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.set_crash_recovery_token_for_test(token);
        }
    }

    pub fn claim_channel(
        &mut self,
        channel_id: i64,
        retire_limit: Option<i64>,
    ) -> Result<ChannelClaim, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.claim_channel(channel_id, retire_limit),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("channel generations")),
        }
    }

    pub fn sweep_channel(
        &mut self,
        channel_id: i64,
        generation: u64,
        retire_limit: Option<i64>,
    ) -> Result<u64, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.sweep_channel(channel_id, generation, retire_limit),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("channel generations")),
        }
    }

    pub fn renew_channel(&mut self, channel_id: i64, generation: u64) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.renew_channel(channel_id, generation),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("channel generations")),
        }
    }

    /// The orphan settle statement by itself. Measurement only.
    #[cfg(test)]
    pub fn orphan_settle_for_measure(&mut self, channel_id: i64) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.orphan_settle_for_measure(channel_id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("orphan settle")),
        }
    }

    /// Hold the channel generation row, then release it. Measurement only.
    #[cfg(test)]
    pub fn hold_channel_lock_for_measure(
        &mut self,
        channel_id: i64,
        hold: std::time::Duration,
        locked: std::sync::mpsc::Sender<()>,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.hold_channel_lock_for_measure(channel_id, hold, locked)
            }
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("channel lock")),
        }
    }

    pub fn release_channel(
        &mut self,
        channel_id: i64,
        generation: u64,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.release_channel(channel_id, generation),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("channel generations")),
        }
    }

    #[cfg(test)]
    pub fn set_lease_barrier(&mut self, barrier: LeaseBarrier) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.set_lease_barrier(barrier);
        }
    }

    #[cfg(test)]
    pub fn set_recovery_barrier(&mut self, barrier: LeaseBarrier) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.set_recovery_barrier(barrier);
        }
    }

    #[cfg(test)]
    pub fn fail_next_recovery_commit(&mut self) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.fail_next_recovery_commit();
        }
    }

    #[cfg(test)]
    pub fn backend_pid(&mut self) -> Result<i32, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.backend_pid(),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("backend pid")),
        }
    }

    #[cfg(test)]
    pub fn clock_moved_inside_one_statement(&mut self) -> Result<(bool, bool), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.clock_moved_inside_one_statement(),
            Backend::Fixture(_) => Ok((false, false)),
        }
    }

    #[cfg(test)]
    pub fn sessions_waiting_on_a_lock(&mut self) -> Result<i64, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.sessions_waiting_on_a_lock(),
            Backend::Fixture(_) => Ok(0),
        }
    }

    #[cfg(test)]
    pub fn leave_unissued_item_gap_for_test(&mut self, next: u64) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.leave_unissued_item_gap_for_test(next),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("durable item ids")),
        }
    }

    #[cfg(test)]
    pub fn set_holder_channel_for_test(&mut self, channel_id: i64) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.set_holder_channel_for_test(channel_id);
        }
    }

    #[cfg(test)]
    pub fn remember_channel_for_test(&mut self, channel_id: i64, generation: u64) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.remember_channel_for_test(channel_id, generation);
        }
    }

    /// Test-only: expire a live character lease without releasing through the
    /// normal logout path. Refuses anything that is not a disposable `p12a_`
    /// schema. Used to prove handoff continuity across lease expiry without
    /// waiting on real wall-clock lease duration.
    pub fn expire_lease_for_test(&mut self, login: &DevLogin) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.expire_lease_for_test(login),
            Backend::Fixture(_) => Ok(()),
        }
    }

    /// Stage absolute ability cooldown deadlines under the live lease without
    /// advancing the character restore revision. Used by final logout/reconnect
    /// handoff before the character snapshot save.
    pub fn replace_ability_cooldowns_leased(
        &mut self,
        character_id: CharacterId,
        cooldowns: &[crate::character::DurableAbilityCooldown],
        lease: &LeaseAuthority,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => {
                store.replace_ability_cooldowns_leased(character_id, cooldowns, lease)
            }
            Backend::Fixture(_) => Ok(()),
        }
    }

    /// Stage cooldowns then require an applied character snapshot. Does not
    /// release the lease. Used by same-process reconnect before supersede, and
    /// by logout before release. Ignored-stale or failed snapshots leave the
    /// lease held; successfully staged cooldowns remain durable across expiry.
    /// Reclaims this process's live lease first so a wall-clock outage that
    /// spanned expiry can still settle without ordinary admit.
    pub fn save_final_character_handoff(
        &mut self,
        authority: &LeaseAuthority,
        snapshot: PersistentCharacterSnapshot,
    ) -> Result<SnapshotSaveOutcome, PersistError> {
        if authority.character_id != snapshot.character_id {
            return Err(PersistError::LeaseLost);
        }
        self.reclaim_outage_lease(authority)?;
        self.save_live_handoff(authority, snapshot)
    }

    /// Save a frozen, still live character without reclaiming an expired lease.
    /// A refused transfer can thaw, so no retry may release this lease.
    pub fn save_live_handoff(
        &mut self,
        authority: &LeaseAuthority,
        snapshot: PersistentCharacterSnapshot,
    ) -> Result<SnapshotSaveOutcome, PersistError> {
        if authority.character_id != snapshot.character_id {
            return Err(PersistError::LeaseLost);
        }
        if matches!(self.backend, Backend::Postgres(_))
            && let Some(cooldowns) = snapshot.ability_cooldowns.as_ref()
        {
            self.replace_ability_cooldowns_leased(snapshot.character_id, cooldowns, authority)?;
        }
        let outcome = self.save_snapshot_leased_outcome(snapshot, Some(authority))?;
        if !outcome.permits_lease_release() {
            return Err(PersistError::conflict(
                "postgresql",
                "final character snapshot was not applied; lease was not released",
            ));
        }
        Ok(outcome)
    }

    /// Logout handoff: [`Self::save_final_character_handoff`] then settle+release.
    pub fn complete_logout_handoff(
        &mut self,
        authority: &LeaseAuthority,
        snapshot: PersistentCharacterSnapshot,
    ) -> Result<SnapshotSaveOutcome, PersistError> {
        let outcome = self.save_final_character_handoff(authority, snapshot)?;
        self.release_lease(authority)?;
        Ok(outcome)
    }

    pub fn fail_next_snapshot_save_for_test(&mut self) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.fail_next_snapshot_save_for_test(),
            Backend::Fixture(_) => Ok(()),
        }
    }

    pub fn fail_next_cooldown_replace_for_test(&mut self) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.fail_next_cooldown_replace_for_test(),
            Backend::Fixture(_) => Ok(()),
        }
    }

    #[cfg(test)]
    pub fn expire_channel_for_test(&mut self, channel_id: i64) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.expire_channel_for_test(channel_id),
            Backend::Fixture(_) => Ok(()),
        }
    }

    #[cfg(test)]
    pub fn unstamp_ground_for_test(&mut self, id: ItemInstanceId) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.unstamp_ground_for_test(id),
            Backend::Fixture(_) => Ok(()),
        }
    }

    #[cfg(test)]
    pub fn hide_next_commit_reply_for_test(&mut self) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.hide_next_commit_reply();
        }
    }

    #[cfg(test)]
    pub fn discard_connection_after_next_commit_for_test(&mut self) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.discard_connection_after_next_commit();
        }
    }

    #[cfg(test)]
    pub fn fail_next_reconnects_for_test(&mut self, count: u32) {
        if let Backend::Postgres(store) = &mut self.backend {
            store.fail_next_reconnects(count);
        }
    }

    pub fn item(&mut self, id: ItemInstanceId) -> Result<Option<ItemRecord>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.item(id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("item records")),
        }
    }

    pub fn narrative(&mut self, id: CharacterId) -> Result<CharacterNarrativeState, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.narrative(id),
            Backend::Fixture(_) => Err(fixture_has_no_durable_store("narrative records")),
        }
    }

    pub fn lookup(&mut self, login: &DevLogin) -> Result<Option<CharacterId>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.lookup(login),
            Backend::Fixture(store) => store.lookup(login),
        }
    }

    pub fn roster(&mut self, login: &DevLogin) -> Result<Vec<CharacterRosterEntry>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.roster(login),
            Backend::Fixture(store) => store.roster(login),
        }
    }

    /// Roster plus equipped content identities. One read. No item instance ids.
    pub fn roster_cards(
        &mut self,
        login: &DevLogin,
    ) -> Result<Vec<CharacterFrontendCard>, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.roster_cards(login),
            Backend::Fixture(store) => store.roster_cards(login),
        }
    }

    /// Records appearance on the in-memory fixture. PostgreSQL refuses this
    /// and keeps using committed equipment rows.
    /// In-memory fixture only. Records a password account so occupancy kind
    /// follows registration. PostgreSQL registration stays on the auth service.
    pub fn fixture_password_account(&mut self, login: &DevLogin) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(_) => Err(PersistError::storage(
                "password accounts are registered through the auth service",
            )),
            Backend::Fixture(store) => {
                store.note_password_account(login);
                Ok(())
            }
        }
    }

    pub fn note_fixture_equipped(
        &mut self,
        id: CharacterId,
        slot: DurableEquipmentSlot,
        content_id: ContentId,
    ) -> Result<(), PersistError> {
        match &mut self.backend {
            Backend::Postgres(_) => Err(PersistError::storage(
                "equipped appearance is read from committed item rows",
            )),
            Backend::Fixture(store) => store.note_equipped(id, slot, content_id),
        }
    }

    pub fn create_character(
        &mut self,
        login: &DevLogin,
        name: &str,
    ) -> Result<CharacterRosterEntry, PersistError> {
        if login.as_str() == crate::postgres::DEVELOPMENT_PROBE_LOGIN {
            return Err(PersistError::CreateRejected(
                crate::error::CreateCharacterRejection::Unregistered,
            ));
        }
        match &mut self.backend {
            Backend::Postgres(store) => store.create_character(login, name),
            Backend::Fixture(store) => store.create_character(login, name),
        }
    }

    pub fn owns_character(
        &mut self,
        login: &DevLogin,
        id: CharacterId,
    ) -> Result<bool, PersistError> {
        match &mut self.backend {
            Backend::Postgres(store) => store.owns(login, id),
            Backend::Fixture(store) => {
                if !store.user_registered(login) {
                    return Err(PersistError::CreateRejected(
                        crate::error::CreateCharacterRejection::Unregistered,
                    ));
                }
                Ok(store.owns(login, id))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::CreateCharacterRejection;

    fn fixture() -> PersistenceService {
        PersistenceService::unit_fixture()
    }

    #[test]
    fn missing_postgresql_configuration_does_not_open_a_writer() {
        let err = match PersistenceService::open_configured(None) {
            Ok(_) => panic!("missing database url opened a writer"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("PURGATORY_DATABASE_URL"), "{err}");
        assert!(err.to_string().contains("file-backed"), "{err}");
        let absent = PostgresSettings::from_vars(|_| Err(std::env::VarError::NotPresent)).unwrap();
        assert!(absent.is_none());
        let err = match PostgresSettings::from_vars(|key| match key {
            "PURGATORY_DATABASE_URL" => {
                Ok("postgres://postgres@127.0.0.1/purgatory_12a_test".into())
            }
            _ => Err(std::env::VarError::NotPresent),
        }) {
            Ok(_) => panic!("missing deployment id was accepted"),
            Err(err) => err,
        };
        assert!(err.to_string().contains("PURGATORY_DEPLOYMENT_ID"), "{err}");
    }

    #[test]
    fn unregistered_user_cannot_create_or_receive_a_roster() {
        let mut service = fixture();
        let alice = DevLogin::parse("alice").unwrap();
        assert!(!service.user_registered(&alice).unwrap());
        assert!(matches!(
            service.roster(&alice),
            Err(PersistError::CreateRejected(
                CreateCharacterRejection::Unregistered
            ))
        ));
        assert!(matches!(
            service.create_character(&alice, "Alice"),
            Err(PersistError::CreateRejected(
                CreateCharacterRejection::Unregistered
            ))
        ));
        assert!(matches!(
            service.resolve_existing(&alice),
            Err(PersistError::CreateRejected(
                CreateCharacterRejection::Unregistered
            ))
        ));
    }

    #[test]
    fn provisioned_user_starts_empty_and_stays_isolated() {
        let mut service = fixture();
        let alice = DevLogin::parse("alice").unwrap();
        let bob = DevLogin::parse("bob").unwrap();
        assert!(service.provision_dev_user(&alice).unwrap());
        assert!(!service.provision_dev_user(&alice).unwrap());
        assert!(service.roster(&alice).unwrap().is_empty());
        assert!(matches!(
            service.create_character(&alice, "ab"),
            Err(PersistError::CreateRejected(
                CreateCharacterRejection::InvalidName(_)
            ))
        ));
        let first = service.create_character(&alice, "Ariel").unwrap();
        assert!(service.provision_dev_user(&bob).unwrap());
        for owner in [&alice, &bob] {
            assert!(matches!(
                service.create_character(owner, "ARIEL"),
                Err(PersistError::CreateRejected(
                    CreateCharacterRejection::NameTaken
                ))
            ));
        }
        let second = service.create_character(&alice, "Second").unwrap();
        let third = service.create_character(&alice, "Third").unwrap();
        assert!(matches!(
            service.create_character(&alice, "Fourth"),
            Err(PersistError::CreateRejected(
                CreateCharacterRejection::RosterFull
            ))
        ));
        let other = service.create_character(&bob, "Other").unwrap();
        assert_eq!(
            service.roster(&alice).unwrap(),
            vec![first.clone(), second, third]
        );
        assert_eq!(service.roster(&bob).unwrap(), vec![other.clone()]);
        assert!(service.owns_character(&alice, first.character_id).unwrap());
        assert!(!service.owns_character(&bob, first.character_id).unwrap());
        let loaded = service
            .load_owned_character(&alice, first.character_id)
            .unwrap()
            .unwrap();
        assert_eq!(loaded.character_id, first.character_id);
        assert!(
            service
                .load_owned_character(&bob, first.character_id)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            service.resolve_existing(&alice).unwrap().character_id,
            first.character_id
        );
    }

    #[test]
    fn unit_fixture_does_not_create_game_files() {
        let dir = std::env::temp_dir().join(format!("purgatory-no-files-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut service = fixture();
        let alice = DevLogin::parse("alice").unwrap();
        service.provision_dev_user(&alice).unwrap();
        let entry = service.create_character(&alice, "Alice").unwrap();
        service
            .save_snapshot(PersistentCharacterSnapshot::from_character(
                &PersistentCharacter::new_default(entry.character_id),
            ))
            .unwrap();
        let names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert!(names.is_empty(), "unit fixture wrote {names:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn fixture_roster_cards_keep_one_character_equipped() {
        let mut service = fixture();
        let alice = DevLogin::parse("alice").unwrap();
        let bob = DevLogin::parse("bob").unwrap();
        service.provision_dev_user(&alice).unwrap();
        assert!(service.roster_cards(&alice).unwrap().is_empty());
        let armed = service.create_character(&alice, "Ada").unwrap();
        let bare = service.create_character(&alice, "Bea").unwrap();
        let sword = ContentId::from_raw(30_006);
        service
            .note_fixture_equipped(
                armed.character_id,
                crate::domain::DurableEquipmentSlot::Weapon,
                sword,
            )
            .unwrap();
        let cards = service.roster_cards(&alice).unwrap();
        assert_eq!(cards.len(), 2);
        assert_eq!(cards[0].roster_position, 0);
        assert_eq!(cards[0].equipped.len(), 1);
        assert_eq!(cards[0].equipped[0].content_id, sword);
        assert!(cards[1].equipped.is_empty());
        assert_eq!(cards[1].character_id, bare.character_id);
        service.provision_dev_user(&bob).unwrap();
        assert!(service.roster_cards(&bob).unwrap().is_empty());
        assert!(
            service
                .roster_cards(&DevLogin::parse("zed").unwrap())
                .is_err()
        );
    }
}

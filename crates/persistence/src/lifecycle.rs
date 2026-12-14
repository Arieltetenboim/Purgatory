//! Phase 12B character leases and channel generations.
//!
//! Lease expiry uses `clock_timestamp()` after the row lock. `now()` is fixed
//! at transaction start and would treat a lease as live after the wait.
//! Character-lease generations and channel generations are different rows.

use std::time::Duration;

use postgres::Transaction;
use purgatory_common::{CharacterId, ContentId, DevLogin, ItemInstanceId};

use crate::character::{DurableAbilityCooldown, PERSISTENCE_SCHEMA_VERSION, PersistentCharacter};
use crate::domain::{
    CharacterItemLocation, CharacterNarrativeState, DurableEquipmentSlot, ItemOwner, ItemRecord,
    db_path,
};
use crate::error::PersistError;

/// How long a character lease stays authoritative without renewal.
pub const CHARACTER_LEASE_EXPIRY: Duration = Duration::from_secs(60);
/// How often the holding process renews a character lease. This is shorter
/// than the expiry so one missed renewal does not drop a live session.
pub const CHARACTER_LEASE_RENEWAL: Duration = Duration::from_secs(10);
/// How long a channel generation stays live without renewal. Distinct from
/// [`CHARACTER_LEASE_EXPIRY`] even though the duration matches.
pub const CHANNEL_GENERATION_EXPIRY: Duration = Duration::from_secs(60);
/// How often the holding process renews its channel generation.
pub const CHANNEL_GENERATION_RENEWAL: Duration = Duration::from_secs(10);

/// How long a moved lease waits for the player to arrive on the target
/// channel (ADR-0083). After this the lease is simply expired and the
/// character is admitted wherever the player next logs in.
pub const TRANSFER_ARRIVAL_WINDOW: Duration = Duration::from_secs(10);

/// Test hook. The transaction sends on `entered` after it locks the row and
/// before it reads `clock_timestamp()`, then waits for `release`.
#[derive(Debug)]
pub struct LeaseBarrier {
    pub entered: std::sync::mpsc::SyncSender<()>,
    pub release: std::sync::mpsc::Receiver<()>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LeaseAuthority {
    pub login: DevLogin,
    pub character_id: CharacterId,
    pub generation: u64,
}

/// Continuity marker on `character_leases`. Distinct from lease expiry.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ContinuityState {
    /// Ordinary gameplay session; unresolved until clean settlement.
    Live,
    /// Clean handoff finished. Ordinary admit may replace an expired settled row.
    Settled,
    /// Explicit crash-recovery authority. Settlement writes only; not gameplay.
    Recovering,
}

impl ContinuityState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Settled => "settled",
            Self::Recovering => "recovering",
        }
    }

    fn parse(raw: &str) -> Result<Self, PersistError> {
        match raw {
            "live" => Ok(Self::Live),
            "settled" => Ok(Self::Settled),
            "recovering" => Ok(Self::Recovering),
            _ => Err(PersistError::corrupt(
                db_path(),
                format!("unknown character lease continuity {raw}"),
            )),
        }
    }
}

/// Operator-authorized crash recovery. Ordinary login/ownership/expiry cannot mint this.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CrashRecoveryRequest {
    pub login: DevLogin,
    pub character_id: CharacterId,
    /// Must match the unresolved row's `holder_process_id` (confirmed fence).
    pub expected_holder_process_id: String,
    /// Must match the configured `PURGATORY_CRASH_RECOVERY_TOKEN`.
    pub recovery_token: String,
}

/// Settlement-only authority under `continuity = recovering`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RecoveryAuthority {
    pub login: DevLogin,
    pub character_id: CharacterId,
    pub generation: u64,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnresolvedLease {
    pub character_id: CharacterId,
    pub generation: u64,
    pub continuity: ContinuityState,
    pub holder_process_id: String,
    pub expired: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnedRestore {
    pub character: PersistentCharacter,
    pub items: Vec<ItemRecord>,
    pub narrative: CharacterNarrativeState,
    /// Unexpired ability cooldowns at load time. Absolute deadlines that have
    /// already passed are omitted so offline expiry is honored.
    pub ability_cooldowns: Vec<crate::character::DurableAbilityCooldown>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Admission {
    Granted {
        authority: LeaseAuthority,
        restore: Box<OwnedRestore>,
    },
    /// An unexpired lease is held and this call did not replace it.
    Held,
    NotOwned,
    /// Expired (or recovering) unresolved continuity blocks ordinary admit.
    /// Lease expiry alone is not proof of a crash and does not authorize recovery.
    Unresolved(UnresolvedLease),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ChannelClaim {
    Claimed {
        channel_id: i64,
        generation: u64,
        retired_ground: u64,
    },
    /// Another process still heartbeats this channel. Do not sweep its drops.
    Busy { channel_id: i64, generation: u64 },
}

/// A World Director request to move a lease from one channel to another
/// (ADR-0083).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LeaseMove {
    pub login: DevLogin,
    pub character_id: CharacterId,
    /// The source channel's lease generation.
    pub generation: u64,
    pub from_channel: i64,
    pub to_channel: i64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaseMoveOutcome {
    /// The lease now names the target and this generation, and expires
    /// after [`TRANSFER_ARRIVAL_WINDOW`] unless the target admits it.
    Moved {
        generation: u64,
    },
    Refused(LeaseMoveRefusal),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeaseMoveRefusal {
    SameChannel,
    /// No live lease for this character at this generation.
    LeaseLost,
    /// The lease is held by another channel (or by none recorded).
    WrongHolder,
    /// The target has no live channel generation.
    TargetDown,
}

impl LeaseMoveRefusal {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::SameChannel => "same_channel",
            Self::LeaseLost => "lease_lost",
            Self::WrongHolder => "wrong_holder",
            Self::TargetDown => "channel_down",
        }
    }
}

/// The target channel's admission of a moved lease.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TransferAdmission {
    Granted {
        authority: LeaseAuthority,
        restore: Box<OwnedRestore>,
    },
    Refused(TransferRefusal),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TransferRefusal {
    /// The character is not this login's.
    NotOwned,
    /// The generation moved on: the ticket was used, or the lease was taken
    /// again after it expired.
    Spent,
    /// The lease was moved to another channel.
    WrongChannel,
    /// The arrival window passed.
    Expired,
}

impl TransferRefusal {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NotOwned => "not_owned",
            Self::Spent => "ticket_spent",
            Self::WrongChannel => "wrong_channel",
            Self::Expired => "ticket_expired",
        }
    }
}

/// Who holds a login's lease right now (presence).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LeaseHolder {
    pub character_id: CharacterId,
    pub holder_channel: Option<i64>,
}

fn expiry_secs(duration: Duration) -> Result<f64, PersistError> {
    // `make_interval(secs => ...)` is `double precision`, not `integer`.
    let secs = i32::try_from(duration.as_secs())
        .map_err(|_| PersistError::integrity(db_path(), "lease expiry does not fit an interval"))?;
    Ok(f64::from(secs))
}

fn pause(barrier: &mut Option<LeaseBarrier>) {
    let Some(barrier) = barrier.take() else {
        return;
    };
    let _ = barrier.entered.send(());
    let _ = barrier.release.recv();
}

pub(crate) fn admit(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    character_id: CharacterId,
    holder_process_id: &str,
    holder: Option<i64>,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<Admission, PersistError> {
    validate_holder_process_id(holder_process_id)?;
    if !lock_owned(tx, login, character_id)? {
        return Ok(Admission::NotOwned);
    }
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let existing = lock_lease(tx, login)?;
    pause(barrier);
    let Some(row) = existing else {
        insert_lease(tx, login, character_id, 1, holder, secs, holder_process_id)?;
        let restore = load_restore(tx, character_id)?;
        return Ok(Admission::Granted {
            authority: LeaseAuthority {
                login: login.clone(),
                character_id,
                generation: 1,
            },
            restore: Box::new(restore),
        });
    };
    let expired = lease_expired(tx, login)?;
    if !expired {
        // Same character or a different one: a live holder is not replaced.
        // Same-process reconnect uses [`supersede`] after World has stopped.
        let _ = row.character_id;
        return Ok(Admission::Held);
    }
    match row.continuity {
        ContinuityState::Live | ContinuityState::Recovering => {
            return Ok(Admission::Unresolved(UnresolvedLease {
                character_id: row.character_id,
                generation: row.generation,
                continuity: row.continuity,
                holder_process_id: row.holder_process_id.unwrap_or_default(),
                expired: true,
            }));
        }
        ContinuityState::Settled => {}
    }
    let next = row.generation.checked_add(1).ok_or_else(|| {
        PersistError::integrity(db_path(), "character lease generation exhausted")
    })?;
    let next_i = revision_i64(next)?;
    let raw = id_bytes(character_id.raw());
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET character_id = $2, generation = $3,
                 expires_at = clock_timestamp() + make_interval(secs => $4),
                 continuity = 'live',
                 holder_process_id = $5, holder_channel = $6
             WHERE owner_login = $1
               AND expires_at <= clock_timestamp()
               AND continuity = 'settled'",
            &[
                &login.as_str(),
                &raw.as_slice(),
                &next_i,
                &secs,
                &holder_process_id,
                &holder,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        return Err(PersistError::LeaseLost);
    }
    let restore = load_restore(tx, character_id)?;
    Ok(Admission::Granted {
        authority: LeaseAuthority {
            login: login.clone(),
            character_id,
            generation: next,
        },
        restore: Box::new(restore),
    })
}

pub(crate) fn supersede(
    tx: &mut Transaction<'_>,
    authority: &LeaseAuthority,
    holder_process_id: &str,
    holder: Option<i64>,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(LeaseAuthority, OwnedRestore), PersistError> {
    validate_holder_process_id(holder_process_id)?;
    if !lock_owned(tx, &authority.login, authority.character_id)? {
        return Err(PersistError::LeaseLost);
    }
    let existing = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let Some(row) = existing else {
        return Err(PersistError::LeaseLost);
    };
    if row.character_id != authority.character_id || row.generation != authority.generation {
        return Err(PersistError::LeaseLost);
    }
    if row.continuity != ContinuityState::Live {
        return Err(PersistError::LeaseLost);
    }
    if lease_expired(tx, &authority.login)? {
        return Err(PersistError::LeaseLost);
    }
    let next = row.generation.checked_add(1).ok_or_else(|| {
        PersistError::integrity(db_path(), "character lease generation exhausted")
    })?;
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let next_i = revision_i64(next)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET generation = $3,
                 expires_at = clock_timestamp() + make_interval(secs => $4),
                 continuity = 'live',
                 holder_process_id = $6, holder_channel = $7
             WHERE owner_login = $1 AND character_id = $2 AND generation = $5
               AND continuity = 'live'
               AND expires_at > clock_timestamp()",
            &[
                &authority.login.as_str(),
                &id_bytes(authority.character_id.raw()).as_slice(),
                &next_i,
                &secs,
                &revision_i64(row.generation)?,
                &holder_process_id,
                &holder,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        return Err(PersistError::LeaseLost);
    }
    let restore = load_restore(tx, authority.character_id)?;
    Ok((
        LeaseAuthority {
            login: authority.login.clone(),
            character_id: authority.character_id,
            generation: next,
        },
        restore,
    ))
}

pub(crate) fn renew(
    tx: &mut Transaction<'_>,
    authority: &LeaseAuthority,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    let _ = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1 AND character_id = $2 AND generation = $3
               AND continuity = 'live'
               AND expires_at > clock_timestamp()",
            &[
                &authority.login.as_str(),
                &id_bytes(authority.character_id.raw()).as_slice(),
                &revision_i64(authority.generation)?,
                &secs,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// Extend a still-unresolved live lease owned by this process, even after expiry.
/// Outage recovery only — not crash recovery and not ordinary admit.
pub(crate) fn reclaim_outage_lease(
    tx: &mut Transaction<'_>,
    authority: &LeaseAuthority,
    holder_process_id: &str,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    validate_holder_process_id(holder_process_id)?;
    let _ = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1 AND character_id = $2 AND generation = $3
               AND continuity = 'live'
               AND holder_process_id = $5",
            &[
                &authority.login.as_str(),
                &id_bytes(authority.character_id.raw()).as_slice(),
                &revision_i64(authority.generation)?,
                &secs,
                &holder_process_id,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// Clean settlement: mark settled and expire in place. Holding process only.
/// Works while unexpired; callers reclaim first when the wall-clock lease lapsed.
pub(crate) fn release(
    tx: &mut Transaction<'_>,
    authority: &LeaseAuthority,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    let _ = lock_lease(tx, &authority.login)?;
    pause(barrier);
    // Expire in place. Deleting the row would let the next admit reuse
    // generation 1, and the process that just released could commit again.
    let expired = tx
        .execute(
            "UPDATE character_leases
             SET expires_at = clock_timestamp() - interval '1 second',
                 continuity = 'settled',
                 holder_process_id = NULL
             WHERE owner_login = $1 AND character_id = $2 AND generation = $3
               AND continuity = 'live'
               AND expires_at > clock_timestamp()",
            &[
                &authority.login.as_str(),
                &id_bytes(authority.character_id.raw()).as_slice(),
                &revision_i64(authority.generation)?,
            ],
        )
        .map_err(map_sql)?;
    if expired != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// Operator crash recovery. Requires configured recovery token match and an
/// exact holder fence. Ordinary ownership/login/expiry cannot authorize this.
pub(crate) fn begin_crash_recovery(
    tx: &mut Transaction<'_>,
    request: &CrashRecoveryRequest,
    configured_token: &str,
    recovery_process_id: &str,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(RecoveryAuthority, OwnedRestore), PersistError> {
    validate_holder_process_id(recovery_process_id)?;
    validate_holder_process_id(&request.expected_holder_process_id)?;
    if configured_token.is_empty()
        || request.recovery_token.is_empty()
        || configured_token != request.recovery_token
    {
        return Err(PersistError::conflict(
            db_path(),
            "crash recovery token rejected",
        ));
    }
    if !lock_owned(tx, &request.login, request.character_id)? {
        return Err(PersistError::conflict(
            db_path(),
            "crash recovery character is not owned by login",
        ));
    }
    let existing = lock_lease(tx, &request.login)?;
    pause(barrier);
    let Some(row) = existing else {
        return Err(PersistError::conflict(
            db_path(),
            "crash recovery requires an unresolved lease row",
        ));
    };
    if row.character_id != request.character_id {
        return Err(PersistError::conflict(
            db_path(),
            "crash recovery character does not match lease row",
        ));
    }
    let holder = row.holder_process_id.as_deref().unwrap_or("");
    if holder != request.expected_holder_process_id {
        return Err(PersistError::conflict(
            db_path(),
            "crash recovery holder fence mismatch",
        ));
    }
    let expired = lease_expired(tx, &request.login)?;
    match row.continuity {
        ContinuityState::Live if expired => {}
        ContinuityState::Recovering if expired => {}
        ContinuityState::Live | ContinuityState::Recovering => {
            return Err(PersistError::conflict(
                db_path(),
                "crash recovery refused while recovery/live lease is still unexpired",
            ));
        }
        ContinuityState::Settled => {
            return Err(PersistError::conflict(
                db_path(),
                "crash recovery refused for settled continuity",
            ));
        }
    }
    let next = row.generation.checked_add(1).ok_or_else(|| {
        PersistError::integrity(db_path(), "character lease generation exhausted")
    })?;
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let next_i = revision_i64(next)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET generation = $3,
                 expires_at = clock_timestamp() + make_interval(secs => $4),
                 continuity = 'recovering',
                 holder_process_id = $5
             WHERE owner_login = $1 AND character_id = $2 AND generation = $6
               AND continuity IN ('live', 'recovering')
               AND holder_process_id = $7
               AND expires_at <= clock_timestamp()",
            &[
                &request.login.as_str(),
                &id_bytes(request.character_id.raw()).as_slice(),
                &next_i,
                &secs,
                &recovery_process_id,
                &revision_i64(row.generation)?,
                &request.expected_holder_process_id.as_str(),
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        return Err(PersistError::LeaseLost);
    }
    let restore = load_restore(tx, request.character_id)?;
    Ok((
        RecoveryAuthority {
            login: request.login.clone(),
            character_id: request.character_id,
            generation: next,
        },
        restore,
    ))
}

/// Confirm crash-recovery settlement. Clears unresolved continuity only.
/// Does not grant ordinary gameplay authority.
pub(crate) fn finish_crash_recovery_settlement(
    tx: &mut Transaction<'_>,
    authority: &RecoveryAuthority,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    let _ = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET expires_at = clock_timestamp() - interval '1 second',
                 continuity = 'settled',
                 holder_process_id = NULL
             WHERE owner_login = $1 AND character_id = $2 AND generation = $3
               AND continuity = 'recovering'
               AND expires_at > clock_timestamp()",
            &[
                &authority.login.as_str(),
                &id_bytes(authority.character_id.raw()).as_slice(),
                &revision_i64(authority.generation)?,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// Renew a recovering lease for settlement retries. Not ordinary gameplay.
pub(crate) fn renew_recovery_lease(
    tx: &mut Transaction<'_>,
    authority: &RecoveryAuthority,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    let _ = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1 AND character_id = $2 AND generation = $3
               AND continuity = 'recovering'
               AND expires_at > clock_timestamp()",
            &[
                &authority.login.as_str(),
                &id_bytes(authority.character_id.raw()).as_slice(),
                &revision_i64(authority.generation)?,
                &secs,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// The lease row is locked by the caller before this check. The comparison
/// uses `clock_timestamp()` so a lock wait cannot extend an expired lease.
/// Ordinary gameplay and economic writes require `continuity = live`.
pub(crate) fn assert_live_lease(
    tx: &mut Transaction<'_>,
    authority: &LeaseAuthority,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    let existing = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let Some(row) = existing else {
        return Err(PersistError::LeaseLost);
    };
    if row.character_id != authority.character_id || row.generation != authority.generation {
        return Err(PersistError::LeaseLost);
    }
    if row.continuity != ContinuityState::Live {
        return Err(PersistError::LeaseLost);
    }
    if lease_expired(tx, &authority.login)? {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// Settlement-only writes under crash-recovery authority.
pub(crate) fn assert_recovery_lease(
    tx: &mut Transaction<'_>,
    authority: &RecoveryAuthority,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<(), PersistError> {
    let existing = lock_lease(tx, &authority.login)?;
    pause(barrier);
    let Some(row) = existing else {
        return Err(PersistError::LeaseLost);
    };
    if row.character_id != authority.character_id || row.generation != authority.generation {
        return Err(PersistError::LeaseLost);
    }
    if row.continuity != ContinuityState::Recovering {
        return Err(PersistError::LeaseLost);
    }
    if lease_expired(tx, &authority.login)? {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

pub(crate) fn list_unresolved_leases(
    tx: &mut Transaction<'_>,
) -> Result<Vec<UnresolvedLease>, PersistError> {
    let rows = tx
        .query(
            "SELECT character_id, generation, continuity, holder_process_id,
                    expires_at <= clock_timestamp()
             FROM character_leases
             WHERE continuity IN ('live', 'recovering')
             ORDER BY owner_login",
            &[],
        )
        .map_err(map_sql)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let bytes: Vec<u8> = row.get(0);
        let generation: i64 = row.get(1);
        let continuity: String = row.get(2);
        let holder: String = row.get(3);
        let expired: bool = row.get(4);
        out.push(UnresolvedLease {
            character_id: CharacterId::from_raw(id_from_bytes(&bytes)?),
            generation: u64::try_from(generation)
                .map_err(|_| PersistError::integrity(db_path(), "lease generation is negative"))?,
            continuity: ContinuityState::parse(&continuity)?,
            holder_process_id: holder,
            expired,
        });
    }
    Ok(out)
}

/// After a successful channel claim, settle expired live/recovering leases that
/// still name this channel as `holder_channel` and a foreign process id.
/// Generation-fenced, exactly-once (ADR-0087). Matches the operator crash path
/// by re-staging already-durable ability cooldowns under the recovering
/// generation before settlement (same preserve-only semantics as
/// `replace_ability_cooldowns_recovery`).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AutoSettledOrphan {
    pub owner_login: String,
    pub character_id: CharacterId,
    pub prior_generation: u64,
}

pub(crate) fn auto_settle_orphaned_channel_leases(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    recovery_process_id: &str,
) -> Result<Vec<AutoSettledOrphan>, PersistError> {
    validate_holder_process_id(recovery_process_id)?;
    let rows = tx
        .query(
            "SELECT owner_login, character_id, generation, holder_process_id
             FROM character_leases
             WHERE holder_channel = $1
               AND continuity IN ('live', 'recovering')
               AND expires_at <= clock_timestamp()
               AND holder_process_id IS NOT NULL
               AND holder_process_id <> $2
             FOR UPDATE",
            &[&channel_id, &recovery_process_id],
        )
        .map_err(map_sql)?;
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let mut settled = Vec::new();
    for row in rows {
        let login: String = row.get(0);
        let character_bytes: Vec<u8> = row.get(1);
        let prior_generation: i64 = row.get(2);
        let expected_holder: String = row.get(3);
        let character_raw = id_from_bytes(&character_bytes)?;
        let character_id = CharacterId::from_raw(character_raw);
        let next = prior_generation.checked_add(1).ok_or_else(|| {
            PersistError::integrity(db_path(), "character lease generation exhausted")
        })?;
        // (a) generation fence + holder fence; refuse unexpired.
        let updated = tx
            .execute(
                "UPDATE character_leases
                 SET generation = $3,
                     expires_at = clock_timestamp() + make_interval(secs => $4),
                     continuity = 'recovering',
                     holder_process_id = $5
                 WHERE owner_login = $1 AND character_id = $2 AND generation = $6
                   AND holder_channel = $7
                   AND continuity IN ('live', 'recovering')
                   AND holder_process_id = $8
                   AND expires_at <= clock_timestamp()",
                &[
                    &login.as_str(),
                    &character_bytes.as_slice(),
                    &next,
                    &secs,
                    &recovery_process_id,
                    &prior_generation,
                    &channel_id,
                    &expected_holder.as_str(),
                ],
            )
            .map_err(map_sql)?;
        if updated != 1 {
            continue;
        }
        // Match operator crash recovery: preserve durable cooldowns under the
        // recovering generation (delete+insert of the same rows; no invent).
        let restore = load_restore(tx, character_id)?;
        let raw = id_bytes(character_raw);
        replace_ability_cooldowns(tx, &raw, &restore.ability_cooldowns)?;
        // (b) settle exactly once under the recovering generation.
        let finished = tx
            .execute(
                "UPDATE character_leases
                 SET expires_at = clock_timestamp() - interval '1 second',
                     continuity = 'settled',
                     holder_process_id = NULL
                 WHERE owner_login = $1 AND character_id = $2 AND generation = $3
                   AND continuity = 'recovering'
                   AND expires_at > clock_timestamp()",
                &[&login.as_str(), &character_bytes.as_slice(), &next],
            )
            .map_err(map_sql)?;
        if finished == 1 {
            settled.push(AutoSettledOrphan {
                owner_login: login,
                character_id,
                prior_generation: u64::try_from(prior_generation).map_err(|_| {
                    PersistError::integrity(db_path(), "character lease generation is negative")
                })?,
            });
        }
    }
    Ok(settled)
}

pub(crate) fn claim_channel(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    retire_limit: Option<i64>,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<ChannelClaim, PersistError> {
    if channel_id < 0 {
        return Err(PersistError::conflict(db_path(), "channel id is negative"));
    }
    let row = tx
        .query_opt(
            "SELECT generation FROM channel_generations WHERE channel_id = $1 FOR UPDATE",
            &[&channel_id],
        )
        .map_err(map_sql)?;
    pause(barrier);
    let secs = expiry_secs(CHANNEL_GENERATION_EXPIRY)?;
    let generation = if let Some(row) = row {
        let current: i64 = row.get(0);
        let live: bool = tx
            .query_one(
                "SELECT expires_at > clock_timestamp() FROM channel_generations WHERE channel_id = $1",
                &[&channel_id],
            )
            .map_err(map_sql)?
            .get(0);
        if live {
            return Ok(ChannelClaim::Busy {
                channel_id,
                generation: u64::try_from(current).map_err(|_| {
                    PersistError::integrity(db_path(), "channel generation is negative")
                })?,
            });
        }
        let next = current
            .checked_add(1)
            .ok_or_else(|| PersistError::integrity(db_path(), "channel generation exhausted"))?;
        tx.execute(
            "UPDATE channel_generations
             SET generation = $2, expires_at = clock_timestamp() + make_interval(secs => $3)
             WHERE channel_id = $1 AND expires_at <= clock_timestamp()",
            &[&channel_id, &next, &secs],
        )
        .map_err(map_sql)?;
        next
    } else {
        tx.execute(
            "INSERT INTO channel_generations (channel_id, generation, expires_at)
             VALUES ($1, 1, clock_timestamp() + make_interval(secs => $2))",
            &[&channel_id, &secs],
        )
        .map_err(map_sql)?;
        1
    };
    let retired = retire_ground(tx, channel_id, generation, retire_limit)?;
    Ok(ChannelClaim::Claimed {
        channel_id,
        generation: u64::try_from(generation)
            .map_err(|_| PersistError::integrity(db_path(), "channel generation is negative"))?,
        retired_ground: retired,
    })
}

pub(crate) fn sweep_held_channel(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    generation: u64,
    limit: Option<i64>,
) -> Result<u64, PersistError> {
    lock_live_channel(tx, channel_id, generation)?;
    retire_ground(tx, channel_id, revision_i64(generation)?, limit)
}

pub(crate) fn renew_channel(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    generation: u64,
) -> Result<(), PersistError> {
    let secs = expiry_secs(CHANNEL_GENERATION_EXPIRY)?;
    let updated = tx
        .execute(
            "UPDATE channel_generations
             SET expires_at = clock_timestamp() + make_interval(secs => $3)
             WHERE channel_id = $1 AND generation = $2
               AND expires_at > clock_timestamp()",
            &[&channel_id, &revision_i64(generation)?, &secs],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

pub(crate) fn release_channel(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    generation: u64,
) -> Result<(), PersistError> {
    // Expire in place. Deleting the row would let the next claim insert
    // generation 1 again, so a ground item stamped with generation 1 would
    // survive the restart and the released generation could renew.
    let expired = tx
        .execute(
            "UPDATE channel_generations
             SET expires_at = clock_timestamp() - interval '1 second'
             WHERE channel_id = $1 AND generation = $2
               AND expires_at > clock_timestamp()",
            &[&channel_id, &revision_i64(generation)?],
        )
        .map_err(map_sql)?;
    if expired != 1 {
        Err(PersistError::LeaseLost)
    } else {
        Ok(())
    }
}

/// Retire ordinary ground rows for one channel generation. Rows stamped for
/// another channel are left in place. Null-scoped rows are previous-run drops
/// and are retired on this claim even when another channel is live.
pub(crate) fn retire_ground(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    live_generation: i64,
    limit: Option<i64>,
) -> Result<u64, PersistError> {
    let cap = limit.unwrap_or(i64::MAX);
    let scoped = tx
        .execute(
            "UPDATE item_instances
             SET state = 'retired', owner_character_id = NULL, location_kind = NULL,
                 inventory_slot = NULL, equipment_slot = NULL,
                 ground_channel_id = NULL, ground_generation = NULL
             WHERE item_instance_id IN (
                 SELECT item_instance_id FROM item_instances
                 WHERE state = 'live' AND location_kind = 'ground'
                   AND ground_channel_id = $1
                   AND ground_generation IS DISTINCT FROM $2
                 ORDER BY item_instance_id
                 LIMIT $3
             )",
            &[&channel_id, &live_generation, &cap],
        )
        .map_err(map_sql)?;
    let scoped_i = i64::try_from(scoped).unwrap_or(i64::MAX);
    if scoped_i >= cap {
        return Ok(scoped);
    }
    let remaining = cap.saturating_sub(scoped_i);
    let unscoped = tx
        .execute(
            "UPDATE item_instances
             SET state = 'retired', owner_character_id = NULL, location_kind = NULL,
                 inventory_slot = NULL, equipment_slot = NULL,
                 ground_channel_id = NULL, ground_generation = NULL
             WHERE item_instance_id IN (
                 SELECT item_instance_id FROM item_instances
                 WHERE state = 'live' AND location_kind = 'ground'
                   AND ground_channel_id IS NULL
                 ORDER BY item_instance_id
                 LIMIT $1
             )",
            &[&remaining],
        )
        .map_err(map_sql)?;
    Ok(scoped.saturating_add(unscoped))
}

pub(crate) fn lock_live_channel(
    tx: &mut Transaction<'_>,
    channel_id: i64,
    generation: u64,
) -> Result<(), PersistError> {
    let row = tx
        .query_opt(
            "SELECT generation FROM channel_generations WHERE channel_id = $1 FOR UPDATE",
            &[&channel_id],
        )
        .map_err(map_sql)?;
    let Some(row) = row else {
        return Err(PersistError::conflict(
            db_path(),
            "ground write has no live channel generation",
        ));
    };
    let current: i64 = row.get(0);
    if current != revision_i64(generation)? {
        return Err(PersistError::conflict(
            db_path(),
            "stale channel generation cannot write ground drops",
        ));
    }
    let live: bool = tx
        .query_one(
            "SELECT expires_at > clock_timestamp()
             FROM channel_generations WHERE channel_id = $1",
            &[&channel_id],
        )
        .map_err(map_sql)?
        .get(0);
    if live {
        Ok(())
    } else {
        Err(PersistError::conflict(
            db_path(),
            "expired channel generation cannot write ground drops",
        ))
    }
}

/// The World Director's move (ADR-0083): the source's generation `g` at the
/// source channel becomes `g + 1` at the target, held for the arrival window.
/// The source must commit its final snapshot including cooldowns before calling.
/// The timed reservation is settled, with no gameplay writer until target admission.
/// From this commit the source's writes fail with `LeaseLost`.
pub(crate) fn move_lease(
    tx: &mut Transaction<'_>,
    request: &LeaseMove,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<LeaseMoveOutcome, PersistError> {
    use LeaseMoveRefusal as R;
    if request.from_channel == request.to_channel {
        return Ok(LeaseMoveOutcome::Refused(R::SameChannel));
    }
    if request.from_channel < 0 || request.to_channel < 0 {
        return Err(PersistError::conflict(db_path(), "channel id is negative"));
    }
    let existing = lock_lease_holder(tx, &request.login)?;
    pause(barrier);
    let Some((character_id, generation, holder)) = existing else {
        return Ok(LeaseMoveOutcome::Refused(R::LeaseLost));
    };
    if character_id != request.character_id || generation != request.generation {
        return Ok(LeaseMoveOutcome::Refused(R::LeaseLost));
    }
    if lease_expired(tx, &request.login)? {
        return Ok(LeaseMoveOutcome::Refused(R::LeaseLost));
    }
    if holder != Some(request.from_channel) {
        return Ok(LeaseMoveOutcome::Refused(R::WrongHolder));
    }
    let target_live: Option<bool> = tx
        .query_opt(
            "SELECT expires_at > clock_timestamp() FROM channel_generations
             WHERE channel_id = $1 FOR SHARE",
            &[&request.to_channel],
        )
        .map_err(map_sql)?
        .map(|row| row.get(0));
    if target_live != Some(true) {
        return Ok(LeaseMoveOutcome::Refused(R::TargetDown));
    }
    let next = generation.checked_add(1).ok_or_else(|| {
        PersistError::integrity(db_path(), "character lease generation exhausted")
    })?;
    let secs = expiry_secs(TRANSFER_ARRIVAL_WINDOW)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET generation = $3, holder_channel = $5, continuity = 'settled', holder_process_id = NULL,
                 expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1 AND character_id = $2 AND generation = $6
               AND continuity = 'live' AND holder_channel = $7 AND expires_at > clock_timestamp()",
            &[
                &request.login.as_str(),
                &id_bytes(request.character_id.raw()).as_slice(),
                &revision_i64(next)?,
                &secs,
                &request.to_channel,
                &revision_i64(generation)?,
                &request.from_channel,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        return Ok(LeaseMoveOutcome::Refused(R::LeaseLost));
    }
    Ok(LeaseMoveOutcome::Moved { generation: next })
}

/// The target channel's admission of a moved lease (ADR-0083): generation
/// `g + 1` held for `channel` becomes `g + 2` with the normal expiry.
pub(crate) fn admit_transfer(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    character_id: CharacterId,
    generation: u64,
    channel: i64,
    process_id: &str,
    barrier: &mut Option<LeaseBarrier>,
) -> Result<TransferAdmission, PersistError> {
    use TransferRefusal as R;
    validate_holder_process_id(process_id)?;
    if !lock_owned(tx, login, character_id)? {
        return Ok(TransferAdmission::Refused(R::NotOwned));
    }
    let existing = lock_lease_holder(tx, login)?;
    pause(barrier);
    let Some((leased, current, holder)) = existing else {
        return Ok(TransferAdmission::Refused(R::Spent));
    };
    if leased != character_id || current != generation {
        return Ok(TransferAdmission::Refused(R::Spent));
    }
    if holder != Some(channel) {
        return Ok(TransferAdmission::Refused(R::WrongChannel));
    }
    if lease_expired(tx, login)? {
        return Ok(TransferAdmission::Refused(R::Expired));
    }
    let next = generation.checked_add(1).ok_or_else(|| {
        PersistError::integrity(db_path(), "character lease generation exhausted")
    })?;
    let secs = expiry_secs(CHARACTER_LEASE_EXPIRY)?;
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET generation = $3, continuity = 'live', holder_process_id = $7,
                 expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1 AND character_id = $2 AND generation = $5
               AND continuity = 'settled' AND holder_channel = $6 AND expires_at > clock_timestamp()",
            &[
                &login.as_str(),
                &id_bytes(character_id.raw()).as_slice(),
                &revision_i64(next)?,
                &secs,
                &revision_i64(generation)?,
                &channel,
                &process_id,
            ],
        )
        .map_err(map_sql)?;
    if updated != 1 {
        return Ok(TransferAdmission::Refused(R::Spent));
    }
    let restore = load_restore(tx, character_id)?;
    Ok(TransferAdmission::Granted {
        authority: LeaseAuthority {
            login: login.clone(),
            character_id,
            generation: next,
        },
        restore: Box::new(restore),
    })
}

/// The live lease of `login`, if any (presence; ADR-0082). Not locked.
pub(crate) fn live_holder(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
) -> Result<Option<LeaseHolder>, PersistError> {
    let row = tx
        .query_opt(
            "SELECT character_id, holder_channel FROM character_leases
             WHERE owner_login = $1 AND expires_at > clock_timestamp()",
            &[&login.as_str()],
        )
        .map_err(map_sql)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let bytes: Vec<u8> = row.get(0);
    Ok(Some(LeaseHolder {
        character_id: CharacterId::from_raw(id_from_bytes(&bytes)?),
        holder_channel: row.get(1),
    }))
}

fn lock_lease_holder(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
) -> Result<Option<(CharacterId, u64, Option<i64>)>, PersistError> {
    let row = tx
        .query_opt(
            "SELECT character_id, generation, holder_channel FROM character_leases
             WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let bytes: Vec<u8> = row.get(0);
    let generation: i64 = row.get(1);
    Ok(Some((
        CharacterId::from_raw(id_from_bytes(&bytes)?),
        u64::try_from(generation)
            .map_err(|_| PersistError::integrity(db_path(), "lease generation is negative"))?,
        row.get(2),
    )))
}

fn lock_owned(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    character_id: CharacterId,
) -> Result<bool, PersistError> {
    let raw = id_bytes(character_id.raw());
    let row = tx
        .query_opt(
            "SELECT owner_login FROM characters WHERE character_id = $1 FOR UPDATE",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?;
    let Some(row) = row else {
        return Ok(false);
    };
    let owner: String = row.get(0);
    Ok(owner == login.as_str())
}

struct LeaseRow {
    character_id: CharacterId,
    generation: u64,
    continuity: ContinuityState,
    holder_process_id: Option<String>,
}

fn lock_lease(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
) -> Result<Option<LeaseRow>, PersistError> {
    let row = tx
        .query_opt(
            "SELECT character_id, generation, continuity, holder_process_id
             FROM character_leases WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql)?;
    let Some(row) = row else {
        return Ok(None);
    };
    let bytes: Vec<u8> = row.get(0);
    let generation: i64 = row.get(1);
    let continuity: String = row.get(2);
    let holder: Option<String> = row.get(3);
    Ok(Some(LeaseRow {
        character_id: CharacterId::from_raw(id_from_bytes(&bytes)?),
        generation: u64::try_from(generation)
            .map_err(|_| PersistError::integrity(db_path(), "lease generation is negative"))?,
        continuity: ContinuityState::parse(&continuity)?,
        holder_process_id: holder,
    }))
}

fn lease_expired(tx: &mut Transaction<'_>, login: &DevLogin) -> Result<bool, PersistError> {
    let expired: bool = tx
        .query_one(
            "SELECT expires_at <= clock_timestamp() FROM character_leases WHERE owner_login = $1",
            &[&login.as_str()],
        )
        .map_err(map_sql)?
        .get(0);
    Ok(expired)
}

fn insert_lease(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    character_id: CharacterId,
    generation: i64,
    holder: Option<i64>,
    secs: f64,
    holder_process_id: &str,
) -> Result<(), PersistError> {
    tx.execute(
        "INSERT INTO character_leases
            (owner_login, character_id, generation, expires_at, continuity, holder_process_id, holder_channel)
         VALUES ($1, $2, $3, clock_timestamp() + make_interval(secs => $4), 'live', $5, $6)",
        &[
            &login.as_str(),
            &id_bytes(character_id.raw()).as_slice(),
            &generation,
            &secs,
            &holder_process_id,
            &holder,
        ],
    )
    .map_err(map_sql)?;
    Ok(())
}

fn validate_holder_process_id(id: &str) -> Result<(), PersistError> {
    let ok = (1..=128).contains(&id.len())
        && id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':'));
    if ok {
        Ok(())
    } else {
        Err(PersistError::integrity(
            db_path(),
            "holder process id must be 1..=128 ASCII letters, digits, or _-.:",
        ))
    }
}

/// Stable-enough process identity for continuity fencing. Not a secret.
pub fn new_server_process_id() -> String {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let millis = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let n = COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    format!("sp-{}-{}-{}", std::process::id(), millis, n)
}

pub(crate) fn load_restore(
    tx: &mut Transaction<'_>,
    id: CharacterId,
) -> Result<OwnedRestore, PersistError> {
    let raw = id_bytes(id.raw());
    let row = tx
        .query_opt(
            "SELECT persistence_revision, restore_map_authored, restore_point_id,
                    restore_checkpoint_id, instance_exit_reason, current_health, health_revision
             FROM characters WHERE character_id = $1",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?;
    let Some(row) = row else {
        return Err(PersistError::corrupt(
            db_path(),
            format!("character {} is missing", id.raw()),
        ));
    };
    let revision: i64 = row.get(0);
    let map_authored: String = row.get(1);
    let point_id: String = row.get(2);
    let checkpoint: Option<String> = row.get(3);
    let exit_reason: Option<String> = row.get(4);
    let (current_health_milli, health_revision) = crate::postgres::read_health(&row, 5, 6)?;
    if map_authored.is_empty() || point_id.is_empty() {
        return Err(PersistError::corrupt(
            db_path(),
            "character restore is missing",
        ));
    }
    let character = PersistentCharacter {
        schema_version: PERSISTENCE_SCHEMA_VERSION,
        character_id: id,
        persistence_revision: u64::try_from(revision)
            .map_err(|_| PersistError::integrity(db_path(), "stored revision is negative"))?,
        restore: purgatory_common::RestoreIntent {
            map_authored,
            point_id,
            checkpoint_id: checkpoint,
        },
        instance_exit: exit_reason.map(|reason| purgatory_common::InstanceExitContext {
            reason: Some(reason),
        }),
        current_health_milli,
        health_revision,
    };
    let items = load_items(tx, &raw)?;
    let narrative = load_narrative(tx, &raw)?;
    let ability_cooldowns = load_ability_cooldowns(tx, &raw)?;
    Ok(OwnedRestore {
        character,
        items,
        narrative,
        ability_cooldowns,
    })
}

fn load_items(tx: &mut Transaction<'_>, raw: &[u8; 8]) -> Result<Vec<ItemRecord>, PersistError> {
    let rows = tx
        .query(
            "SELECT item_instance_id, definition_content_id, quantity, location_kind,
                    inventory_slot, equipment_slot
             FROM item_instances
             WHERE owner_character_id = $1 AND state = 'live'
             ORDER BY item_instance_id",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let id_bytes: Vec<u8> = row.get(0);
        let definition: i32 = row.get(1);
        let quantity: i32 = row.get(2);
        let kind: Option<String> = row.get(3);
        let slot: Option<i16> = row.get(4);
        let equipment: Option<String> = row.get(5);
        let item_id = ItemInstanceId::from_raw(id_from_bytes(&id_bytes)?);
        let definition = u32::try_from(definition).map_err(|_| {
            PersistError::integrity(db_path(), "stored item definition is negative")
        })?;
        let quantity = u32::try_from(quantity)
            .map_err(|_| PersistError::integrity(db_path(), "stored item quantity is negative"))?;
        if quantity == 0 {
            return Err(PersistError::corrupt(
                db_path(),
                "live item quantity is zero",
            ));
        }
        let location = match kind.as_deref() {
            Some("inventory") => {
                let slot = slot.ok_or_else(|| {
                    PersistError::corrupt(db_path(), "inventory item has no slot")
                })?;
                CharacterItemLocation::Inventory {
                    slot: u16::try_from(slot).map_err(|_| {
                        PersistError::corrupt(db_path(), "inventory slot is negative")
                    })?,
                }
            }
            Some("equipped") => {
                let name = equipment
                    .ok_or_else(|| PersistError::corrupt(db_path(), "equipped item has no slot"))?;
                CharacterItemLocation::Equipped {
                    slot: DurableEquipmentSlot::parse(&name).ok_or_else(|| {
                        PersistError::corrupt(db_path(), "equipped item slot is unknown")
                    })?,
                }
            }
            _ => {
                return Err(PersistError::corrupt(
                    db_path(),
                    "owned item location is invalid",
                ));
            }
        };
        items.push(ItemRecord {
            item_instance_id: item_id,
            definition_content_id: ContentId::from_raw(definition),
            quantity,
            owner: ItemOwner::Character {
                character_id: CharacterId::from_raw(id_from_bytes(raw)?),
                location,
            },
        });
    }
    Ok(items)
}

fn load_narrative(
    tx: &mut Transaction<'_>,
    raw: &[u8; 8],
) -> Result<CharacterNarrativeState, PersistError> {
    let mut state = CharacterNarrativeState::default();
    for row in tx
        .query(
            "SELECT fact_key, value FROM character_facts WHERE character_id = $1 ORDER BY fact_key",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?
    {
        let key: String = row.get(0);
        if key.is_empty() {
            return Err(PersistError::corrupt(db_path(), "fact key is empty"));
        }
        state.facts.insert(key, row.get(1));
    }
    for row in tx
        .query(
            "SELECT npc_authored FROM character_npcs_met WHERE character_id = $1 ORDER BY npc_authored",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?
    {
        state.npcs_met.insert(row.get(0));
    }
    for row in tx
        .query(
            "SELECT npc_content_id, beat_id FROM character_dialogue_heard
             WHERE character_id = $1 ORDER BY npc_content_id, beat_id",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?
    {
        let npc: i32 = row.get(0);
        let beat: String = row.get(1);
        if beat.is_empty() || beat.chars().all(|ch| ch.is_ascii_digit()) {
            return Err(PersistError::corrupt(
                db_path(),
                "dialogue beat id is not an authored id",
            ));
        }
        state.dialogue_heard.insert((
            u32::try_from(npc)
                .map_err(|_| PersistError::integrity(db_path(), "npc content id is negative"))?,
            beat,
        ));
    }
    for row in tx
        .query(
            "SELECT ability_content_id FROM character_learned_abilities
             WHERE character_id = $1 ORDER BY ability_content_id",
            &[&raw.as_slice()],
        )
        .map_err(map_sql)?
    {
        let ability: i32 = row.get(0);
        state.learned_abilities.insert(
            u32::try_from(ability)
                .map_err(|_| PersistError::integrity(db_path(), "ability id is negative"))?,
        );
    }
    Ok(state)
}

fn load_ability_cooldowns(
    tx: &mut Transaction<'_>,
    raw: &[u8; 8],
) -> Result<Vec<DurableAbilityCooldown>, PersistError> {
    let now_ms = unix_now_ms()?;
    let now_i64 = i64::try_from(now_ms).map_err(|_| {
        PersistError::integrity(db_path(), "wall-clock millis exceed signed 64-bit storage")
    })?;
    let rows = tx
        .query(
            "SELECT ability_content_id, ready_at_unix_ms FROM character_ability_cooldowns
             WHERE character_id = $1 AND ready_at_unix_ms > $2
             ORDER BY ability_content_id",
            &[&raw.as_slice(), &now_i64],
        )
        .map_err(map_sql)?;
    let mut out = Vec::with_capacity(rows.len());
    for row in rows {
        let ability: i32 = row.get(0);
        let ready_at: i64 = row.get(1);
        if ready_at <= 0 {
            return Err(PersistError::corrupt(
                db_path(),
                "ability cooldown ready_at must be positive",
            ));
        }
        out.push(DurableAbilityCooldown {
            ability_content_id: u32::try_from(ability)
                .map_err(|_| PersistError::integrity(db_path(), "ability id is negative"))?,
            ready_at_unix_ms: u64::try_from(ready_at).map_err(|_| {
                PersistError::integrity(db_path(), "ability cooldown ready_at is negative")
            })?,
        });
    }
    Ok(out)
}

pub(crate) fn replace_ability_cooldowns(
    tx: &mut Transaction<'_>,
    raw: &[u8; 8],
    cooldowns: &[DurableAbilityCooldown],
) -> Result<(), PersistError> {
    tx.execute(
        "DELETE FROM character_ability_cooldowns WHERE character_id = $1",
        &[&raw.as_slice()],
    )
    .map_err(map_sql)?;
    for cooldown in cooldowns {
        if cooldown.ready_at_unix_ms == 0 {
            return Err(PersistError::integrity(
                db_path(),
                "ability cooldown ready_at must be positive",
            ));
        }
        let ability = i32::try_from(cooldown.ability_content_id).map_err(|_| {
            PersistError::integrity(
                db_path(),
                "ability content id exceeds signed 32-bit storage",
            )
        })?;
        let ready_at = i64::try_from(cooldown.ready_at_unix_ms).map_err(|_| {
            PersistError::integrity(
                db_path(),
                "ability cooldown ready_at exceeds signed storage",
            )
        })?;
        tx.execute(
            "INSERT INTO character_ability_cooldowns
                (character_id, ability_content_id, ready_at_unix_ms)
             VALUES ($1, $2, $3)",
            &[&raw.as_slice(), &ability, &ready_at],
        )
        .map_err(map_sql)?;
    }
    Ok(())
}

fn unix_now_ms() -> Result<u64, PersistError> {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .map_err(|_| PersistError::integrity(db_path(), "system clock is before the Unix epoch"))
}

fn id_bytes(raw: u64) -> [u8; 8] {
    raw.to_be_bytes()
}

fn id_from_bytes(bytes: &[u8]) -> Result<u64, PersistError> {
    let array: [u8; 8] = bytes
        .try_into()
        .map_err(|_| PersistError::integrity(db_path(), "stored identity width is not 8 bytes"))?;
    Ok(u64::from_be_bytes(array))
}

fn revision_i64(value: u64) -> Result<i64, PersistError> {
    i64::try_from(value).map_err(|_| {
        PersistError::integrity(db_path(), "lease generation exceeds signed 64-bit storage")
    })
}

fn map_sql(err: postgres::Error) -> PersistError {
    crate::postgres::map_sql_pub(err)
}

#[cfg(test)]
mod policy_tests {
    use super::*;

    #[test]
    fn lease_and_channel_durations_are_explicit() {
        assert_eq!(CHARACTER_LEASE_EXPIRY, Duration::from_secs(60));
        assert_eq!(CHARACTER_LEASE_RENEWAL, Duration::from_secs(10));
        assert!(CHARACTER_LEASE_RENEWAL < CHARACTER_LEASE_EXPIRY);
        assert_eq!(CHANNEL_GENERATION_EXPIRY, Duration::from_secs(60));
        assert_eq!(CHANNEL_GENERATION_RENEWAL, Duration::from_secs(10));
        assert!(CHANNEL_GENERATION_RENEWAL < CHANNEL_GENERATION_EXPIRY);
    }

    #[test]
    fn expiry_sql_uses_clock_timestamp_after_the_lock() {
        let source = include_str!("lifecycle.rs");
        assert!(source.contains("clock_timestamp()"));
        for line in source.lines() {
            let sql = line.contains("SELECT")
                || line.contains("UPDATE")
                || line.contains("INSERT")
                || line.contains("DELETE")
                || line.contains("WHERE");
            if sql {
                assert!(
                    !line.contains("transaction_timestamp"),
                    "expiry SQL must read the clock after a lock wait: {line}"
                );
            }
        }
    }
}

//! One authenticated occupancy per canonical login.
//!
//! The row is the account session. `account_sessions` is only the password
//! credential. `character_leases` is gameplay authority. A live row is not
//! replaced by another login. Idle and absolute deadlines match the Lobby
//! frontend session (`IDLE_TIMEOUT_MS`, `ABSOLUTE_TIMEOUT_MS`).

use std::collections::BTreeMap;
use std::time::Duration;

use postgres::Transaction;
use purgatory_common::DevLogin;

use crate::error::PersistError;
use crate::postgres::map_sql_pub;

/// Same bound as the Lobby idle timeout. Meaningful frontend activity extends
/// this. A liveness heartbeat does not.
pub const OCCUPANCY_IDLE: Duration = Duration::from_secs(15 * 60);
/// Browsing cap, counted from the frontend grant. Gameplay renewal does not
/// apply it. Returning from gameplay starts a new browsing window.
pub const OCCUPANCY_ABSOLUTE: Duration = Duration::from_secs(12 * 60 * 60);
/// How long an authenticated frontend may be unreachable before another login
/// can take the account. Healthy clients refresh this without extending idle.
pub const OCCUPANCY_DISCONNECT_RECOVERY: Duration = Duration::from_secs(45);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OccupancyGrant {
    pub credential_id: String,
    pub generation: u64,
    pub resumed: bool,
    /// Process that holds the row after this call. A same-attempt resume keeps
    /// the stored holder. An authenticated continuation replaces an `auth:` holder.
    pub holder: String,
    /// This call inserted a new grant and may roll it back if the caller cannot
    /// install its local session. A continuation of an existing row is not fresh.
    pub fresh: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OccupancyRefusal {
    AlreadyLoggedIn,
    Unregistered,
    /// Development login cannot take a password account.
    NotDevLogin,
    Stale,
    /// A character lease is still unresolved or unexpired.
    GameplayUnresolved,
    /// The authenticated occupancy this caller may continue is not present.
    NotContinuable,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AcquireOccupancy {
    Granted(OccupancyGrant),
    Refused(OccupancyRefusal),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OccupancyAdmit {
    Absent,
    Current,
    Rejected,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReleaseOccupancy {
    Released,
    Stale,
    GameplayUnresolved,
}

/// Why a gameplay or frontend renewal did or did not extend the row.
/// Storage failures stay on `PersistError` and are not one of these.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RenewOccupancy {
    Renewed,
    Missing,
    StaleGeneration,
    WrongHolder,
    /// The row is present but its deadline has passed, or gameplay has no live lease.
    Expired,
    /// The password session for this credential is revoked.
    CredentialRevoked,
    /// The password session exists but its expiry has passed.
    CredentialExpired,
    /// This password occupancy has no session row for its credential.
    CredentialMissing,
    /// The credential decodes to a session owned by a different account.
    CredentialInconsistent,
}

/// The World Session a gameplay admission must match before it is stored
/// on the character lease. The holder is the occupancy holder, not the
/// gameplay `holder_process_id`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OccupancyBind {
    pub generation: u64,
    pub holder: String,
}

/// Stored classification of an account occupancy credential.
///
/// Kind comes from registration: an `accounts` row is a password session, and
/// a `dev_users` row without one is development. It is not inferred from the
/// credential text or from the absence of an `account_sessions` row.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CredentialKind {
    Development,
    PasswordSession,
}

impl CredentialKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Development => "development",
            Self::PasswordSession => "password_session",
        }
    }

    pub(crate) fn parse(value: &str) -> Result<Self, PersistError> {
        match value {
            "development" => Ok(Self::Development),
            "password_session" => Ok(Self::PasswordSession),
            _ => Err(PersistError::storage(
                "account occupancy credential kind is not recognized",
            )),
        }
    }
}

impl RenewOccupancy {
    pub fn extended(self) -> bool {
        matches!(self, Self::Renewed)
    }
}

/// Frontend liveness. It does not extend activity idle or the browsing cap.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LivenessNote {
    Noted,
    /// Late, stale, or not a frontend row. Not a renewed session.
    Stale,
}

#[derive(Clone, Debug)]
struct Row {
    generation: u64,
    credential_id: String,
    attempt_id: String,
    holder: String,
    created_ms: u64,
    expires_ms: u64,
    liveness_ms: u64,
    /// Gameplay renewal ignores the browsing cap.
    phase_gameplay: bool,
    kind: CredentialKind,
}

/// In-memory book for the unit fixture. PostgreSQL is the durable writer.
#[derive(Clone, Debug, Default)]
pub struct OccupancyBook {
    rows: BTreeMap<String, Row>,
    gameplay: BTreeMap<String, bool>,
}

impl OccupancyBook {
    pub fn block_gameplay(&mut self, login: &str) {
        self.gameplay.insert(login.to_string(), true);
    }

    pub fn clear_gameplay(&mut self, login: &str) {
        self.gameplay.remove(login);
    }

    #[allow(clippy::too_many_arguments)]
    pub fn acquire(
        &mut self,
        login: &str,
        attempt_id: &str,
        credential_id: &str,
        holder: &str,
        now_ms: u64,
        idle_ms: u64,
        absolute_ms: u64,
    ) -> AcquireOccupancy {
        if self.gameplay.get(login).copied().unwrap_or(false) {
            return AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved);
        }
        if let Some(row) = self.rows.get(login)
            && row_blocks_login(row, now_ms, absolute_ms)
        {
            if row.attempt_id == attempt_id {
                let credential_id = row.credential_id.clone();
                let generation = row.generation;
                let holder = row.holder.clone();
                let created_ms = row.created_ms;
                let gameplay = row.phase_gameplay;
                if let Some(row) = self.rows.get_mut(login) {
                    row.expires_ms = if gameplay {
                        now_ms.saturating_add(idle_ms)
                    } else {
                        now_ms
                            .saturating_add(idle_ms)
                            .min(created_ms.saturating_add(absolute_ms))
                    };
                    row.liveness_ms = if gameplay {
                        row.expires_ms
                    } else {
                        now_ms.saturating_add(recovery_ms())
                    };
                }
                return AcquireOccupancy::Granted(OccupancyGrant {
                    credential_id,
                    generation,
                    resumed: true,
                    holder,
                    fresh: false,
                });
            }
            return AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn);
        }
        if self
            .rows
            .get(login)
            .is_some_and(|row| row.attempt_id == attempt_id)
        {
            if let Some(row) = self.rows.get_mut(login) {
                row.expires_ms = now_ms;
                row.liveness_ms = now_ms;
            }
            return AcquireOccupancy::Refused(OccupancyRefusal::Stale);
        }
        let generation = self
            .rows
            .get(login)
            .map(|row| row.generation.saturating_add(1))
            .unwrap_or(1);
        let expires_ms = now_ms
            .saturating_add(idle_ms)
            .min(now_ms.saturating_add(absolute_ms));
        self.rows.insert(
            login.to_string(),
            Row {
                generation,
                credential_id: credential_id.to_string(),
                attempt_id: attempt_id.to_string(),
                holder: holder.to_string(),
                created_ms: now_ms,
                expires_ms,
                liveness_ms: now_ms.saturating_add(recovery_ms()),
                phase_gameplay: false,
                kind: CredentialKind::Development,
            },
        );
        AcquireOccupancy::Granted(OccupancyGrant {
            credential_id: credential_id.to_string(),
            generation,
            resumed: false,
            holder: holder.to_string(),
            fresh: true,
        })
    }

    /// Move an Auth-created row to this Lobby without a release gap.
    ///
    /// The same credential and this same holder resume the generation already
    /// handed off (a lost HTTP response). A different attempt, or a holder that
    /// is already a Lobby or channel, is refused. The generation increases on
    /// the handoff so the Auth process's generation cannot release the row.
    pub fn continue_authenticated(
        &mut self,
        login: &str,
        credential_id: &str,
        holder: &str,
        now_ms: u64,
        idle_ms: u64,
        absolute_ms: u64,
    ) -> AcquireOccupancy {
        if self.gameplay.get(login).copied().unwrap_or(false) {
            return AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved);
        }
        let Some(row) = self.rows.get(login) else {
            return AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable);
        };
        let within_absolute = now_ms < row.created_ms.saturating_add(absolute_ms);
        let live = row.expires_ms > now_ms;
        if row.credential_id != credential_id {
            return AcquireOccupancy::Refused(if live {
                OccupancyRefusal::AlreadyLoggedIn
            } else {
                OccupancyRefusal::NotContinuable
            });
        }
        if !row.phase_gameplay && row.liveness_ms <= now_ms && live {
            if let Some(row) = self.rows.get_mut(login) {
                row.expires_ms = now_ms;
                row.liveness_ms = now_ms;
            }
            return AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable);
        }
        if !live && !within_absolute {
            return AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable);
        }
        if live && row.holder == holder {
            let created_ms = row.created_ms;
            let generation = row.generation;
            let credential_id = row.credential_id.clone();
            if let Some(row) = self.rows.get_mut(login) {
                row.expires_ms = now_ms
                    .saturating_add(idle_ms)
                    .min(created_ms.saturating_add(absolute_ms));
                row.liveness_ms = now_ms.saturating_add(recovery_ms());
            }
            return AcquireOccupancy::Granted(OccupancyGrant {
                credential_id,
                generation,
                resumed: true,
                holder: holder.to_string(),
                fresh: false,
            });
        }
        if live && !row.holder.starts_with("auth:") {
            return AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn);
        }
        let generation = row.generation.saturating_add(1);
        let created_ms = row.created_ms;
        let credential_id = row.credential_id.clone();
        if let Some(row) = self.rows.get_mut(login) {
            row.generation = generation;
            row.holder = holder.to_string();
            row.expires_ms = now_ms
                .saturating_add(idle_ms)
                .min(created_ms.saturating_add(absolute_ms));
            row.liveness_ms = now_ms.saturating_add(recovery_ms());
        }
        AcquireOccupancy::Granted(OccupancyGrant {
            credential_id,
            generation,
            resumed: false,
            holder: holder.to_string(),
            fresh: false,
        })
    }

    /// The gameplay connection becomes the release owner of the existing row.
    ///
    /// A channel ticket may adopt a `channel:` holder. An account session token
    /// may also adopt the `auth:` or `lobby:` holder of that same credential.
    /// The generation increases unless this process already holds the row, so
    /// the previous connection's release becomes stale.
    pub fn adopt_gameplay(
        &mut self,
        login: &str,
        credential_id: Option<&str>,
        holder: &str,
        now_ms: u64,
        idle_ms: u64,
        _absolute_ms: u64,
    ) -> AcquireOccupancy {
        let Some(row) = self.rows.get(login) else {
            return AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable);
        };
        if row.expires_ms <= now_ms {
            return AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable);
        }
        if credential_id.is_some_and(|credential| credential != row.credential_id) {
            return AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn);
        }
        if row.holder == holder {
            let generation = row.generation;
            let credential_id = row.credential_id.clone();
            if let Some(row) = self.rows.get_mut(login) {
                row.phase_gameplay = true;
                row.expires_ms = now_ms.saturating_add(idle_ms);
                row.liveness_ms = row.expires_ms;
            }
            return AcquireOccupancy::Granted(OccupancyGrant {
                credential_id,
                generation,
                resumed: true,
                holder: holder.to_string(),
                fresh: false,
            });
        }
        let role = holder_role(&row.holder);
        let allowed =
            role == "channel" || (credential_id.is_some() && matches!(role, "auth" | "lobby"));
        if !allowed {
            return AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn);
        }
        let generation = row.generation.saturating_add(1);
        let credential_id = row.credential_id.clone();
        if let Some(row) = self.rows.get_mut(login) {
            row.generation = generation;
            row.holder = holder.to_string();
            row.phase_gameplay = true;
            row.expires_ms = now_ms.saturating_add(idle_ms);
            row.liveness_ms = row.expires_ms;
        }
        AcquireOccupancy::Granted(OccupancyGrant {
            credential_id,
            generation,
            resumed: false,
            holder: holder.to_string(),
            fresh: false,
        })
    }

    /// Leave gameplay for character selection. The browsing cap starts now.
    /// The credential stays. The generation increases so the channel holder
    /// cannot release this row.
    pub fn resume_frontend(
        &mut self,
        login: &str,
        generation: u64,
        holder: &str,
        next_holder: &str,
        now_ms: u64,
        idle_ms: u64,
    ) -> Result<u64, OccupancyRefusal> {
        if self.gameplay.get(login).copied().unwrap_or(false) {
            return Err(OccupancyRefusal::GameplayUnresolved);
        }
        let Some(row) = self.rows.get(login) else {
            return Err(OccupancyRefusal::NotContinuable);
        };
        if row.generation != generation {
            return Err(OccupancyRefusal::Stale);
        }
        if row.holder != holder {
            return Err(OccupancyRefusal::AlreadyLoggedIn);
        }
        let next = generation.saturating_add(1);
        if let Some(row) = self.rows.get_mut(login) {
            row.generation = next;
            row.holder = next_holder.to_string();
            row.phase_gameplay = false;
            row.created_ms = now_ms;
            row.expires_ms = now_ms.saturating_add(idle_ms);
            row.liveness_ms = now_ms.saturating_add(recovery_ms());
        }
        Ok(next)
    }

    pub fn note_liveness(
        &mut self,
        login: &str,
        generation: u64,
        holder: &str,
        now_ms: u64,
        absolute_ms: u64,
    ) -> LivenessNote {
        let Some(row) = self.rows.get(login) else {
            return LivenessNote::Stale;
        };
        if row.phase_gameplay
            || row.generation != generation
            || row.holder != holder
            || row.expires_ms <= now_ms
            || row.liveness_ms <= now_ms
            || now_ms >= row.created_ms.saturating_add(absolute_ms)
        {
            return LivenessNote::Stale;
        }
        if let Some(row) = self.rows.get_mut(login) {
            row.liveness_ms = now_ms.saturating_add(recovery_ms());
        }
        LivenessNote::Noted
    }

    pub fn release(&mut self, login: &str, generation: u64, now_ms: u64) -> ReleaseOccupancy {
        // A generation that is no longer current is stale even while gameplay
        // is still held. Only the current generation waits for the lease.
        // An already-expired current generation still completes, so the
        // password session can end after the absolute or idle deadline.
        match self.rows.get(login) {
            Some(row) if row.generation == generation => {}
            _ => return ReleaseOccupancy::Stale,
        }
        if self.gameplay.get(login).copied().unwrap_or(false) {
            return ReleaseOccupancy::GameplayUnresolved;
        }
        if let Some(row) = self.rows.get_mut(login) {
            row.expires_ms = now_ms;
            row.liveness_ms = now_ms;
            row.phase_gameplay = false;
        }
        ReleaseOccupancy::Released
    }

    pub fn credential(&self, login: &str) -> Option<String> {
        self.rows.get(login).map(|row| row.credential_id.clone())
    }

    pub fn kind(&self, login: &str) -> Option<CredentialKind> {
        self.rows.get(login).map(|row| row.kind)
    }

    pub fn set_kind(&mut self, login: &str, kind: CredentialKind) {
        if let Some(row) = self.rows.get_mut(login) {
            row.kind = kind;
        }
    }

    pub fn renew(
        &mut self,
        login: &str,
        generation: u64,
        holder: &str,
        now_ms: u64,
        idle_ms: u64,
        absolute_ms: u64,
    ) -> RenewOccupancy {
        let Some(row) = self.rows.get(login) else {
            return RenewOccupancy::Missing;
        };
        if row.generation != generation {
            return RenewOccupancy::StaleGeneration;
        }
        if row.holder != holder {
            return RenewOccupancy::WrongHolder;
        }
        if row.phase_gameplay {
            let lease_held = self.gameplay.get(login).copied().unwrap_or(false);
            if row.expires_ms <= now_ms && !lease_held {
                return RenewOccupancy::Expired;
            }
            if let Some(row) = self.rows.get_mut(login) {
                row.expires_ms = now_ms.saturating_add(idle_ms);
                row.liveness_ms = row.expires_ms;
            }
            return RenewOccupancy::Renewed;
        }
        if row.expires_ms <= now_ms || row.liveness_ms <= now_ms {
            return RenewOccupancy::Expired;
        }
        let cap = row.created_ms.saturating_add(absolute_ms);
        if now_ms >= cap {
            return RenewOccupancy::Expired;
        }
        if let Some(row) = self.rows.get_mut(login) {
            row.expires_ms = now_ms.saturating_add(idle_ms).min(cap);
            row.liveness_ms = now_ms.saturating_add(recovery_ms());
        }
        RenewOccupancy::Renewed
    }

    pub fn release_credential(&mut self, login: &str, credential_id: &str, now_ms: u64) -> bool {
        match self.rows.get_mut(login) {
            Some(row) if row.credential_id == credential_id && row.expires_ms > now_ms => {
                row.expires_ms = now_ms;
                true
            }
            _ => false,
        }
    }

    /// `Absent` is a session from before this table existed.
    pub fn admits(&self, login: &str, credential_id: &str, now_ms: u64) -> OccupancyAdmit {
        match self.rows.get(login) {
            None => OccupancyAdmit::Absent,
            Some(row)
                if row.credential_id == credential_id
                    && row_blocks_login(
                        row,
                        now_ms,
                        u64::try_from(OCCUPANCY_ABSOLUTE.as_millis()).unwrap_or(u64::MAX),
                    ) =>
            {
                OccupancyAdmit::Current
            }
            Some(_) => OccupancyAdmit::Rejected,
        }
    }

    pub fn bump(
        &mut self,
        login: &str,
        generation: u64,
        holder: &str,
        now_ms: u64,
        idle_ms: u64,
        absolute_ms: u64,
    ) -> Option<u64> {
        let row = self.rows.get_mut(login)?;
        if row.phase_gameplay
            || row.generation != generation
            || row.holder != holder
            || row.expires_ms <= now_ms
            || row.liveness_ms <= now_ms
            || now_ms >= row.created_ms.saturating_add(absolute_ms)
        {
            return None;
        }
        row.generation = row.generation.saturating_add(1);
        let cap = row.created_ms.saturating_add(absolute_ms);
        row.expires_ms = now_ms.saturating_add(idle_ms).min(cap);
        row.liveness_ms = now_ms.saturating_add(recovery_ms());
        Some(row.generation)
    }

    pub fn generation(&self, login: &str, now_ms: u64) -> Option<u64> {
        let absolute = u64::try_from(OCCUPANCY_ABSOLUTE.as_millis()).unwrap_or(u64::MAX);
        self.rows
            .get(login)
            .and_then(|row| row_blocks_login(row, now_ms, absolute).then_some(row.generation))
    }
}

fn recovery_ms() -> u64 {
    u64::try_from(OCCUPANCY_DISCONNECT_RECOVERY.as_millis()).unwrap_or(u64::MAX)
}

fn row_blocks_login(row: &Row, now_ms: u64, absolute_ms: u64) -> bool {
    if row.expires_ms <= now_ms {
        return false;
    }
    if row.phase_gameplay {
        return true;
    }
    row.liveness_ms > now_ms && now_ms < row.created_ms.saturating_add(absolute_ms)
}

pub(crate) fn credential_ok(value: &str) -> bool {
    (8..=128).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn idle_secs() -> f64 {
    OCCUPANCY_IDLE.as_secs_f64()
}

fn absolute_secs() -> f64 {
    OCCUPANCY_ABSOLUTE.as_secs_f64()
}

fn recovery_secs() -> f64 {
    OCCUPANCY_DISCONNECT_RECOVERY.as_secs_f64()
}

/// Grant or resume inside the caller's transaction. Does not commit.
pub(crate) fn acquire_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    attempt_id: &str,
    credential_id: &str,
    holder: &str,
    dev_login: bool,
) -> Result<AcquireOccupancy, PersistError> {
    let holder_ok = (1..=128).contains(&holder.len())
        && holder
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.'));
    if !credential_ok(attempt_id) || !credential_ok(credential_id) || !holder_ok {
        return Err(PersistError::storage(
            "account occupancy id is not a usable token",
        ));
    }
    let registered: bool = tx
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM dev_users WHERE login = $1)",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?
        .get(0);
    if !registered {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::Unregistered));
    }
    let account: bool = tx
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM accounts WHERE login = $1)",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?
        .get(0);
    if dev_login && account {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotDevLogin));
    }
    // A password grant requires an accounts row. Missing session evidence
    // does not turn the login into a development identity.
    if !dev_login && !account {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    }
    let kind = if account {
        CredentialKind::PasswordSession
    } else {
        CredentialKind::Development
    };
    let kind_label = kind.as_str();
    let lease = tx
        .query_opt(
            "SELECT continuity, expires_at > clock_timestamp()
             FROM character_leases WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    if let Some(lease) = lease {
        let continuity: String = lease.get(0);
        let unexpired: bool = lease.get(1);
        if continuity != "settled" || unexpired {
            return Ok(AcquireOccupancy::Refused(
                OccupancyRefusal::GameplayUnresolved,
            ));
        }
    }
    let current = tx
        .query_opt(
            "SELECT generation, credential_id, attempt_id, holder_process_id, phase,
                    expires_at > clock_timestamp(),
                    liveness_expires_at > clock_timestamp(),
                    created_at + make_interval(secs => $2) > clock_timestamp(),
                    credential_kind
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str(), &absolute_secs()],
        )
        .map_err(map_sql_pub)?;
    if let Some(row) = current {
        let generation: i64 = row.get(0);
        let stored_credential: String = row.get(1);
        let stored_attempt: String = row.get(2);
        let stored_holder: String = row.get(3);
        let phase: String = row.get(4);
        let activity_live: bool = row.get(5);
        let liveness_live: bool = row.get(6);
        let within_absolute: bool = row.get(7);
        let stored_kind = CredentialKind::parse(&row.get::<_, String>(8))?;
        let blocks = if phase == "gameplay" {
            activity_live
        } else {
            activity_live && liveness_live && within_absolute
        };
        if blocks {
            if stored_attempt == attempt_id {
                tx.execute(
                    "UPDATE account_occupancy
                     SET expires_at = CASE
                           WHEN phase = 'gameplay'
                             THEN clock_timestamp() + make_interval(secs => $2)
                           ELSE LEAST(
                             clock_timestamp() + make_interval(secs => $2),
                             created_at + make_interval(secs => $3))
                         END,
                         liveness_expires_at = CASE
                           WHEN phase = 'gameplay'
                             THEN clock_timestamp() + make_interval(secs => $2)
                           ELSE clock_timestamp() + make_interval(secs => $4)
                         END
                     WHERE owner_login = $1",
                    &[
                        &login.as_str(),
                        &idle_secs(),
                        &absolute_secs(),
                        &recovery_secs(),
                    ],
                )
                .map_err(map_sql_pub)?;
                return Ok(AcquireOccupancy::Granted(OccupancyGrant {
                    credential_id: stored_credential,
                    generation: u64::try_from(generation).unwrap_or(u64::MAX),
                    resumed: true,
                    holder: stored_holder,
                    fresh: false,
                }));
            }
            return Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn));
        }
        if stored_attempt == attempt_id {
            tx.execute(
                "UPDATE account_occupancy
                 SET expires_at = clock_timestamp(),
                     liveness_expires_at = clock_timestamp()
                 WHERE owner_login = $1 AND generation = $2",
                &[&login.as_str(), &generation],
            )
            .map_err(map_sql_pub)?;
            revoke_password_session(tx, login, stored_kind, &stored_credential)?;
            return Ok(AcquireOccupancy::Refused(OccupancyRefusal::Stale));
        }
        revoke_password_session(tx, login, stored_kind, &stored_credential)?;
        let next = generation.saturating_add(1);
        tx.execute(
            "UPDATE account_occupancy
             SET generation = $2, credential_id = $3, attempt_id = $4,
                 holder_process_id = $5, phase = 'authenticated',
                 credential_kind = $8,
                 created_at = clock_timestamp(),
                 expires_at = clock_timestamp() + make_interval(secs => $6),
                 liveness_expires_at = clock_timestamp() + make_interval(secs => $7)
             WHERE owner_login = $1",
            &[
                &login.as_str(),
                &next,
                &credential_id,
                &attempt_id,
                &holder,
                &idle_secs(),
                &recovery_secs(),
                &kind_label,
            ],
        )
        .map_err(map_sql_pub)?;
        return Ok(AcquireOccupancy::Granted(OccupancyGrant {
            credential_id: credential_id.to_string(),
            generation: u64::try_from(next).unwrap_or(u64::MAX),
            resumed: false,
            holder: holder.to_string(),
            fresh: true,
        }));
    }
    tx.execute(
        "INSERT INTO account_occupancy
            (owner_login, generation, credential_id, attempt_id, holder_process_id,
             phase, created_at, expires_at, liveness_expires_at, credential_kind)
         VALUES ($1, 1, $2, $3, $4, 'authenticated', clock_timestamp(),
                 clock_timestamp() + make_interval(secs => $5),
                 clock_timestamp() + make_interval(secs => $6), $7)",
        &[
            &login.as_str(),
            &credential_id,
            &attempt_id,
            &holder,
            &idle_secs(),
            &recovery_secs(),
            &kind_label,
        ],
    )
    .map_err(map_sql_pub)?;
    Ok(AcquireOccupancy::Granted(OccupancyGrant {
        credential_id: credential_id.to_string(),
        generation: 1,
        resumed: false,
        holder: holder.to_string(),
        fresh: true,
    }))
}

fn holder_ok(holder: &str) -> bool {
    (1..=128).contains(&holder.len())
        && holder
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':' | b'.'))
}

pub(crate) fn holder_role(holder: &str) -> &str {
    holder.split_once(':').map(|(role, _)| role).unwrap_or("")
}

/// One process incarnation per role. A pid alone is not unique across machines
/// or restarts; the incarnation includes the pid, start time, and a counter.
pub fn stable_process_holder(role: &'static str) -> String {
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<std::collections::HashMap<&'static str, String>>> =
        OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(std::collections::HashMap::new()));
    let mut map = cache.lock().unwrap_or_else(|err| err.into_inner());
    map.entry(role)
        .or_insert_with(|| format!("{role}:{}", crate::lifecycle::new_server_process_id()))
        .clone()
}

enum PasswordCredentialState {
    Live,
    Revoked,
    Expired,
    Missing,
    Inconsistent,
}

/// Classify a password credential against the account that owns this login.
/// Development credentials never call this. Text shape is only used to avoid
/// decoding a value that is not a session id; it does not choose the kind.
fn password_credential_state(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    credential: &str,
) -> Result<PasswordCredentialState, PersistError> {
    let row = tx
        .query_opt(
            "SELECT CASE
                WHEN $2::text !~ '^[0-9a-f]{32}$' THEN 'missing'
                WHEN s.session_id IS NULL THEN 'missing'
                WHEN s.account_id <> a.account_id THEN 'inconsistent'
                WHEN s.revoked_at IS NOT NULL THEN 'revoked'
                WHEN s.expires_at <= floor(extract(epoch FROM clock_timestamp()))::bigint
                    THEN 'expired'
                ELSE 'live'
             END
             FROM accounts AS a
             LEFT JOIN account_sessions AS s
               ON s.session_id = (
                   SELECT decode(c.credential, 'hex')
                     FROM (SELECT $2::text AS credential) AS c
                    WHERE c.credential ~ '^[0-9a-f]{32}$'
               )
             WHERE a.login = $1",
            &[&login.as_str(), &credential],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = row else {
        return Ok(PasswordCredentialState::Inconsistent);
    };
    match row.get::<_, String>(0).as_str() {
        "live" => Ok(PasswordCredentialState::Live),
        "revoked" => Ok(PasswordCredentialState::Revoked),
        "expired" => Ok(PasswordCredentialState::Expired),
        "missing" => Ok(PasswordCredentialState::Missing),
        "inconsistent" => Ok(PasswordCredentialState::Inconsistent),
        _ => Err(PersistError::storage(
            "account session classification failed",
        )),
    }
}

fn renewal_refusal(state: PasswordCredentialState) -> RenewOccupancy {
    match state {
        PasswordCredentialState::Live => RenewOccupancy::Renewed,
        PasswordCredentialState::Revoked => RenewOccupancy::CredentialRevoked,
        PasswordCredentialState::Expired => RenewOccupancy::CredentialExpired,
        PasswordCredentialState::Missing => RenewOccupancy::CredentialMissing,
        PasswordCredentialState::Inconsistent => RenewOccupancy::CredentialInconsistent,
    }
}

fn lease_blocks(tx: &mut Transaction<'_>, login: &DevLogin) -> Result<bool, PersistError> {
    let lease = tx
        .query_opt(
            "SELECT continuity, expires_at > clock_timestamp()
             FROM character_leases WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    Ok(lease.is_some_and(|lease| {
        let continuity: String = lease.get(0);
        let unexpired: bool = lease.get(1);
        continuity != "settled" || unexpired
    }))
}

fn renew_expiry(tx: &mut Transaction<'_>, login: &DevLogin) -> Result<(), PersistError> {
    tx.execute(
        "UPDATE account_occupancy
         SET expires_at = LEAST(
             clock_timestamp() + make_interval(secs => $2),
             created_at + make_interval(secs => $3)),
             liveness_expires_at = clock_timestamp() + make_interval(secs => $4)
         WHERE owner_login = $1 AND phase = 'authenticated'",
        &[
            &login.as_str(),
            &idle_secs(),
            &absolute_secs(),
            &recovery_secs(),
        ],
    )
    .map_err(map_sql_pub)?;
    Ok(())
}

/// Gameplay occupancy follows the live character lease, not the browsing cap.
fn gameplay_expiry(tx: &mut Transaction<'_>, login: &DevLogin) -> Result<(), PersistError> {
    tx.execute(
        "UPDATE account_occupancy
         SET phase = 'gameplay',
             expires_at = clock_timestamp() + make_interval(secs => $2),
             liveness_expires_at = clock_timestamp() + make_interval(secs => $2)
         WHERE owner_login = $1",
        &[&login.as_str(), &idle_secs()],
    )
    .map_err(map_sql_pub)?;
    Ok(())
}

/// Authenticated continuation. Does not insert a row and does not release one.
pub(crate) fn continue_authenticated_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    credential_id: &str,
    holder: &str,
) -> Result<AcquireOccupancy, PersistError> {
    if !credential_ok(credential_id) || !holder_ok(holder) {
        return Err(PersistError::storage(
            "account occupancy id is not a usable token",
        ));
    }
    let registered: bool = tx
        .query_one(
            "SELECT EXISTS(SELECT 1 FROM dev_users WHERE login = $1)",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?
        .get(0);
    if !registered {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::Unregistered));
    }
    if lease_blocks(tx, login)? {
        return Ok(AcquireOccupancy::Refused(
            OccupancyRefusal::GameplayUnresolved,
        ));
    }
    let current = tx
        .query_opt(
            "SELECT generation, credential_id, holder_process_id, phase,
                    expires_at > clock_timestamp(),
                    liveness_expires_at > clock_timestamp(),
                    created_at + make_interval(secs => $2) > clock_timestamp(),
                    credential_kind
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str(), &absolute_secs()],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = current else {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    };
    let generation: i64 = row.get(0);
    let stored_credential: String = row.get(1);
    let stored_holder: String = row.get(2);
    let phase: String = row.get(3);
    let live: bool = row.get(4);
    let liveness_live: bool = row.get(5);
    let within_absolute: bool = row.get(6);
    let stored_kind = CredentialKind::parse(&row.get::<_, String>(7))?;
    if stored_credential != credential_id {
        return Ok(AcquireOccupancy::Refused(if live {
            OccupancyRefusal::AlreadyLoggedIn
        } else {
            OccupancyRefusal::NotContinuable
        }));
    }
    if phase != "gameplay" && live && !liveness_live {
        tx.execute(
            "UPDATE account_occupancy
             SET expires_at = clock_timestamp(),
                 liveness_expires_at = clock_timestamp()
             WHERE owner_login = $1 AND generation = $2",
            &[&login.as_str(), &generation],
        )
        .map_err(map_sql_pub)?;
        revoke_password_session(tx, login, stored_kind, &stored_credential)?;
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    }
    if stored_kind == CredentialKind::PasswordSession
        && !matches!(
            password_credential_state(tx, login, &stored_credential)?,
            PasswordCredentialState::Live
        )
    {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    }
    if !live && !within_absolute {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    }
    if live && stored_holder == holder {
        renew_expiry(tx, login)?;
        return Ok(AcquireOccupancy::Granted(OccupancyGrant {
            credential_id: stored_credential,
            generation: u64::try_from(generation).unwrap_or(u64::MAX),
            resumed: true,
            holder: stored_holder,
            fresh: false,
        }));
    }
    if live && !stored_holder.starts_with("auth:") {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn));
    }
    let next = generation.saturating_add(1);
    tx.execute(
        "UPDATE account_occupancy
         SET generation = $2, holder_process_id = $3,
             expires_at = LEAST(
                 clock_timestamp() + make_interval(secs => $4),
                 created_at + make_interval(secs => $5)),
             liveness_expires_at = clock_timestamp() + make_interval(secs => $6)
         WHERE owner_login = $1",
        &[
            &login.as_str(),
            &next,
            &holder,
            &idle_secs(),
            &absolute_secs(),
            &recovery_secs(),
        ],
    )
    .map_err(map_sql_pub)?;
    Ok(AcquireOccupancy::Granted(OccupancyGrant {
        credential_id: stored_credential,
        generation: u64::try_from(next).unwrap_or(u64::MAX),
        resumed: false,
        holder: holder.to_string(),
        fresh: false,
    }))
}

/// Gameplay adoption of the live row. Does not create a row.
pub(crate) fn adopt_gameplay_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    credential_id: Option<&str>,
    holder: &str,
) -> Result<AcquireOccupancy, PersistError> {
    if !holder_ok(holder) || credential_id.is_some_and(|credential| !credential_ok(credential)) {
        return Err(PersistError::storage(
            "account occupancy id is not a usable token",
        ));
    }
    let current = tx
        .query_opt(
            "SELECT generation, credential_id, holder_process_id,
                    expires_at > clock_timestamp()
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = current else {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    };
    let generation: i64 = row.get(0);
    let stored_credential: String = row.get(1);
    let stored_holder: String = row.get(2);
    let live: bool = row.get(3);
    if !live {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable));
    }
    if credential_id.is_some_and(|credential| credential != stored_credential) {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn));
    }
    // Gameplay phase is written with the lease, not at Hello. A live lease
    // means this row is already playing, so the holder move keeps that phase.
    let playing = live_gameplay_lease(tx, login)?;
    if stored_holder == holder {
        if playing {
            gameplay_expiry(tx, login)?;
        } else {
            keep_authenticated(tx, login)?;
        }
        return Ok(AcquireOccupancy::Granted(OccupancyGrant {
            credential_id: stored_credential,
            generation: u64::try_from(generation).unwrap_or(u64::MAX),
            resumed: true,
            holder: stored_holder,
            fresh: false,
        }));
    }
    let role = holder_role(&stored_holder);
    let allowed =
        role == "channel" || (credential_id.is_some() && matches!(role, "auth" | "lobby"));
    if !allowed {
        return Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn));
    }
    let next = generation.saturating_add(1);
    if playing {
        tx.execute(
            "UPDATE account_occupancy
             SET generation = $2, holder_process_id = $3, phase = 'gameplay',
                 expires_at = clock_timestamp() + make_interval(secs => $4),
                 liveness_expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1",
            &[&login.as_str(), &next, &holder, &idle_secs()],
        )
        .map_err(map_sql_pub)?;
    } else {
        tx.execute(
            "UPDATE account_occupancy
             SET generation = $2, holder_process_id = $3, phase = 'authenticated',
                 expires_at = LEAST(
                     clock_timestamp() + make_interval(secs => $4),
                     created_at + make_interval(secs => $5)),
                 liveness_expires_at = clock_timestamp() + make_interval(secs => $6)
             WHERE owner_login = $1",
            &[
                &login.as_str(),
                &next,
                &holder,
                &idle_secs(),
                &absolute_secs(),
                &recovery_secs(),
            ],
        )
        .map_err(map_sql_pub)?;
    }
    Ok(AcquireOccupancy::Granted(OccupancyGrant {
        credential_id: stored_credential,
        generation: u64::try_from(next).unwrap_or(u64::MAX),
        resumed: false,
        holder: holder.to_string(),
        fresh: false,
    }))
}

pub(crate) fn release_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
) -> Result<ReleaseOccupancy, PersistError> {
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    // Lease first, then occupancy: the same order as grant and continuation.
    let blocks = lease_blocks(tx, login)?;
    let current = tx
        .query_opt(
            "SELECT generation, credential_id, expires_at > clock_timestamp(),
                    credential_kind
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = current else {
        return Ok(ReleaseOccupancy::Stale);
    };
    let stored_generation: i64 = row.get(0);
    let credential: String = row.get(1);
    let live: bool = row.get(2);
    let stored_kind = CredentialKind::parse(&row.get::<_, String>(3))?;
    if stored_generation != generation_i {
        return Ok(ReleaseOccupancy::Stale);
    }
    if blocks {
        return Ok(ReleaseOccupancy::GameplayUnresolved);
    }
    if live {
        tx.execute(
            "UPDATE account_occupancy
             SET expires_at = clock_timestamp(),
                 liveness_expires_at = clock_timestamp(),
                 phase = 'authenticated'
             WHERE owner_login = $1 AND generation = $2
               AND expires_at > clock_timestamp()",
            &[&login.as_str(), &generation_i],
        )
        .map_err(map_sql_pub)?;
    }
    // The row may already be expired by the idle or absolute deadline.
    // Ending this generation revokes only this account's password session.
    revoke_password_session(tx, login, stored_kind, &credential)?;
    Ok(ReleaseOccupancy::Released)
}

fn revoke_password_session(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    kind: CredentialKind,
    credential: &str,
) -> Result<(), PersistError> {
    if kind != CredentialKind::PasswordSession {
        return Ok(());
    }
    tx.execute(
        "UPDATE account_sessions AS s
         SET revoked_at = floor(extract(epoch FROM clock_timestamp()))::bigint,
             revoke_reason = 'logout'
         FROM accounts AS a
         WHERE a.login = $1
           AND s.account_id = a.account_id
           AND s.revoked_at IS NULL
           AND s.session_id = (
               SELECT decode(c.credential, 'hex')
                 FROM (SELECT $2::text AS credential) AS c
                WHERE c.credential ~ '^[0-9a-f]{32}$'
           )",
        &[&login.as_str(), &credential],
    )
    .map_err(map_sql_pub)?;
    Ok(())
}

pub(crate) fn renew_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
    holder: &str,
) -> Result<RenewOccupancy, PersistError> {
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let current = tx
        .query_opt(
            "SELECT generation, holder_process_id, phase, credential_id,
                    expires_at > clock_timestamp(),
                    liveness_expires_at > clock_timestamp(),
                    created_at + make_interval(secs => $2) > clock_timestamp(),
                    credential_kind
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str(), &absolute_secs()],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = current else {
        return Ok(RenewOccupancy::Missing);
    };
    let stored_generation: i64 = row.get(0);
    let stored_holder: String = row.get(1);
    let phase: String = row.get(2);
    let credential: String = row.get(3);
    let activity_live: bool = row.get(4);
    let liveness_live: bool = row.get(5);
    let within_absolute: bool = row.get(6);
    let stored_kind = CredentialKind::parse(&row.get::<_, String>(7))?;
    if stored_generation != generation_i {
        return Ok(RenewOccupancy::StaleGeneration);
    }
    if stored_holder != holder {
        return Ok(RenewOccupancy::WrongHolder);
    }
    if stored_kind == CredentialKind::PasswordSession {
        let state = password_credential_state(tx, login, &credential)?;
        if !matches!(state, PasswordCredentialState::Live) {
            return Ok(renewal_refusal(state));
        }
    }
    if phase == "gameplay" {
        let live_lease: bool = tx
            .query_one(
                "SELECT EXISTS(
                    SELECT 1 FROM character_leases
                    WHERE owner_login = $1
                      AND continuity = 'live'
                      AND expires_at > clock_timestamp()
                 )",
                &[&login.as_str()],
            )
            .map_err(map_sql_pub)?
            .get(0);
        if !live_lease {
            return Ok(RenewOccupancy::Expired);
        }
        gameplay_expiry(tx, login)?;
        return Ok(RenewOccupancy::Renewed);
    }
    if !activity_live || !liveness_live || !within_absolute {
        return Ok(RenewOccupancy::Expired);
    }
    renew_expiry(tx, login)?;
    Ok(RenewOccupancy::Renewed)
}

pub(crate) fn bump_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
    holder: &str,
) -> Result<Option<u64>, PersistError> {
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let row = tx
        .query_opt(
            "UPDATE account_occupancy
             SET generation = generation + 1,
                 expires_at = LEAST(
                     clock_timestamp() + make_interval(secs => $3),
                     created_at + make_interval(secs => $4)),
                 liveness_expires_at = clock_timestamp() + make_interval(secs => $6)
             WHERE owner_login = $1 AND generation = $2
               AND holder_process_id = $5
               AND phase = 'authenticated'
               AND expires_at > clock_timestamp()
               AND liveness_expires_at > clock_timestamp()
               AND created_at + make_interval(secs => $4) > clock_timestamp()
             RETURNING generation",
            &[
                &login.as_str(),
                &generation_i,
                &idle_secs(),
                &absolute_secs(),
                &holder,
                &recovery_secs(),
            ],
        )
        .map_err(map_sql_pub)?;
    Ok(row.map(|row| {
        let generation: i64 = row.get(0);
        u64::try_from(generation).unwrap_or(u64::MAX)
    }))
}

pub(crate) fn generation_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
) -> Result<Option<u64>, PersistError> {
    let row = tx
        .query_opt(
            "SELECT generation FROM account_occupancy
             WHERE owner_login = $1 AND expires_at > clock_timestamp()
               AND (
                 phase = 'gameplay'
                 OR (
                   liveness_expires_at > clock_timestamp()
                   AND created_at + make_interval(secs => $2) > clock_timestamp()
                 )
               )",
            &[&login.as_str(), &absolute_secs()],
        )
        .map_err(map_sql_pub)?;
    Ok(row.map(|row| {
        let generation: i64 = row.get(0);
        u64::try_from(generation).unwrap_or(u64::MAX)
    }))
}

pub(crate) fn note_liveness_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
    holder: &str,
) -> Result<LivenessNote, PersistError> {
    // Lease before occupancy, the same order as grant and release.
    let blocks = lease_blocks(tx, login)?;
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let updated = tx
        .execute(
            "UPDATE account_occupancy
             SET liveness_expires_at = clock_timestamp() + make_interval(secs => $4)
             WHERE owner_login = $1 AND generation = $2
               AND holder_process_id = $3
               AND phase = 'authenticated'
               AND expires_at > clock_timestamp()
               AND liveness_expires_at > clock_timestamp()
               AND created_at + make_interval(secs => $5) > clock_timestamp()",
            &[
                &login.as_str(),
                &generation_i,
                &holder,
                &recovery_secs(),
                &absolute_secs(),
            ],
        )
        .map_err(map_sql_pub)?;
    if updated == 1 {
        return Ok(LivenessNote::Noted);
    }
    if blocks {
        return Ok(LivenessNote::Stale);
    }
    let current = tx
        .query_opt(
            "SELECT generation, phase
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    if let Some(row) = current {
        let stored_generation: i64 = row.get(0);
        let phase: String = row.get(1);
        if stored_generation == generation_i && phase == "authenticated" {
            let _ = release_tx(tx, login, generation)?;
        }
    }
    Ok(LivenessNote::Stale)
}

pub(crate) fn resume_frontend_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
    holder: &str,
    next_holder: &str,
) -> Result<Result<u64, OccupancyRefusal>, PersistError> {
    if !holder_ok(next_holder) {
        return Err(PersistError::storage(
            "account occupancy id is not a usable token",
        ));
    }
    if lease_blocks(tx, login)? {
        return Ok(Err(OccupancyRefusal::GameplayUnresolved));
    }
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let row = tx
        .query_opt(
            "UPDATE account_occupancy
             SET generation = generation + 1,
                 holder_process_id = $4,
                 phase = 'authenticated',
                 created_at = clock_timestamp(),
                 expires_at = clock_timestamp() + make_interval(secs => $5),
                 liveness_expires_at = clock_timestamp() + make_interval(secs => $6)
             WHERE owner_login = $1 AND generation = $2
               AND holder_process_id = $3
             RETURNING generation",
            &[
                &login.as_str(),
                &generation_i,
                &holder,
                &next_holder,
                &idle_secs(),
                &recovery_secs(),
            ],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = row else {
        return Ok(Err(OccupancyRefusal::Stale));
    };
    let next: i64 = row.get(0);
    Ok(Ok(u64::try_from(next).unwrap_or(u64::MAX)))
}

/// Release account rows left by a retired channel process after that channel's
/// Copy the locked World Session onto the lease, or clear a binding when
/// this admission has no World Session. A mismatch rolls the caller back.
pub(crate) fn write_gameplay_binding(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    bind: Option<&OccupancyBind>,
) -> Result<(), PersistError> {
    let Some(bind) = bind else {
        tx.execute(
            "UPDATE character_leases
             SET authority_credential_id = NULL,
                 authority_occupancy_generation = NULL,
                 authority_holder = NULL
             WHERE owner_login = $1",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
        // A granted lease is gameplay even when there is no World Session to copy.
        gameplay_expiry(tx, login)?;
        return Ok(());
    };
    let expected = i64::try_from(bind.generation).unwrap_or(i64::MAX);
    // The lease lock is already held by admit, transfer admission, or supersede.
    let row = tx
        .query_opt(
            "SELECT credential_id, generation, holder_process_id, credential_kind
             FROM account_occupancy
             WHERE owner_login = $1
             FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    let Some(row) = row else {
        return Err(PersistError::storage(
            "gameplay authority does not match the world session",
        ));
    };
    let credential: String = row.get(0);
    let generation: i64 = row.get(1);
    let holder: String = row.get(2);
    let kind = CredentialKind::parse(&row.get::<_, String>(3))?;
    if generation != expected || holder != bind.holder {
        return Err(PersistError::storage(
            "gameplay authority does not match the world session",
        ));
    }
    if kind == CredentialKind::PasswordSession
        && !matches!(
            password_credential_state(tx, login, &credential)?,
            PasswordCredentialState::Live
        )
    {
        return Err(PersistError::storage(
            "password credential cannot authorize gameplay",
        ));
    }
    let updated = tx
        .execute(
            "UPDATE character_leases
             SET authority_credential_id = $2,
                 authority_occupancy_generation = $3,
                 authority_holder = $4
             WHERE owner_login = $1",
            &[&login.as_str(), &credential, &generation, &holder],
        )
        .map_err(map_sql_pub)?;
    if updated != 1 {
        return Err(PersistError::storage(
            "gameplay authority has no character lease",
        ));
    }
    gameplay_expiry(tx, login)?;
    Ok(())
}

fn live_gameplay_lease(tx: &mut Transaction<'_>, login: &DevLogin) -> Result<bool, PersistError> {
    let live: bool = tx
        .query_one(
            "SELECT EXISTS(
                SELECT 1 FROM character_leases
                WHERE owner_login = $1
                  AND continuity = 'live'
                  AND expires_at > clock_timestamp()
             )",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?
        .get(0);
    Ok(live)
}

/// Character select stays authenticated. The lease transaction is what enters gameplay.
fn keep_authenticated(tx: &mut Transaction<'_>, login: &DevLogin) -> Result<(), PersistError> {
    tx.execute(
        "UPDATE account_occupancy
         SET phase = 'authenticated',
             expires_at = LEAST(
                 clock_timestamp() + make_interval(secs => $2),
                 created_at + make_interval(secs => $3)),
             liveness_expires_at = clock_timestamp() + make_interval(secs => $4)
         WHERE owner_login = $1",
        &[
            &login.as_str(),
            &idle_secs(),
            &absolute_secs(),
            &recovery_secs(),
        ],
    )
    .map_err(map_sql_pub)?;
    Ok(())
}

/// Release the World Session captured on a settled, expired lease.
///
/// Lock order is the character lease (by login), then its occupancy row.
/// A null binding is skipped. A newer occupancy generation, holder, or
/// credential does not match and is not released. The binding is cleared
/// only after that matching occupancy is released.
pub(crate) fn release_bound_abandoned_occupancy(
    tx: &mut Transaction<'_>,
    channel_id: i64,
) -> Result<u64, PersistError> {
    let rows = tx
        .query(
            "SELECT owner_login, authority_credential_id, authority_occupancy_generation,
                    authority_holder
             FROM character_leases
             WHERE holder_channel = $1
               AND continuity = 'settled'
               AND expires_at <= clock_timestamp()
               AND authority_credential_id IS NOT NULL
             ORDER BY owner_login
             FOR UPDATE",
            &[&channel_id],
        )
        .map_err(map_sql_pub)?;
    let mut released = 0u64;
    for row in rows {
        let login = DevLogin::parse(row.get::<_, String>(0).as_str())
            .map_err(|_| PersistError::storage("abandoned account login is invalid"))?;
        let credential: String = row.get(1);
        let generation: i64 = row.get(2);
        let holder: String = row.get(3);
        let occupancy = tx
            .query_opt(
                "SELECT credential_id, generation, holder_process_id
                 FROM account_occupancy
                 WHERE owner_login = $1
                 FOR UPDATE",
                &[&login.as_str()],
            )
            .map_err(map_sql_pub)?;
        let Some(occupancy) = occupancy else {
            continue;
        };
        let stored_credential: String = occupancy.get(0);
        let stored_generation: i64 = occupancy.get(1);
        let stored_holder: String = occupancy.get(2);
        if stored_credential != credential
            || stored_generation != generation
            || stored_holder != holder
        {
            continue;
        }
        let generation_u = u64::try_from(generation).unwrap_or(u64::MAX);
        if lease_blocks(tx, &login)?
            || release_tx(tx, &login, generation_u)? != ReleaseOccupancy::Released
        {
            continue;
        }
        tx.execute(
            "UPDATE character_leases
             SET authority_credential_id = NULL,
                 authority_occupancy_generation = NULL,
                 authority_holder = NULL
             WHERE owner_login = $1",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
        released = released.saturating_add(1);
    }
    Ok(released)
}

/// Hex used as the occupancy credential for a password session id.
#[must_use]
pub fn hex_id(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_login_keeps_one_occupancy_and_a_stale_release_does_not_drop_the_next() {
        let mut book = OccupancyBook::default();
        let first = book.acquire(
            "dev.one",
            "attempt-a-0001",
            "session-a-0001",
            "lobby:a",
            0,
            1_000,
            10_000,
        );
        let AcquireOccupancy::Granted(first) = first else {
            panic!("first grant");
        };
        assert!(!first.resumed);
        let second = book.acquire(
            "dev.one",
            "attempt-b-0002",
            "session-b-0002",
            "lobby:b",
            10,
            1_000,
            10_000,
        );
        assert_eq!(
            second,
            AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)
        );
        let other = book.acquire(
            "dev.two",
            "attempt-c-0003",
            "session-c-0003",
            "lobby:a",
            10,
            1_000,
            10_000,
        );
        assert!(matches!(other, AcquireOccupancy::Granted(_)));
        let resumed = book.acquire(
            "dev.one",
            "attempt-a-0001",
            "ignored-session",
            "lobby:b",
            20,
            1_000,
            10_000,
        );
        let AcquireOccupancy::Granted(resumed) = resumed else {
            panic!("resume");
        };
        assert!(resumed.resumed);
        assert_eq!(resumed.credential_id, "session-a-0001");
        assert_eq!(resumed.holder, "lobby:a");
        assert_eq!(
            book.release("dev.one", first.generation.saturating_sub(1), 20),
            ReleaseOccupancy::Stale
        );
        assert_eq!(book.generation("dev.one", 20), Some(first.generation));
        assert_eq!(
            book.release("dev.one", first.generation, 20),
            ReleaseOccupancy::Released
        );
        let again = book.acquire(
            "dev.one",
            "attempt-d-0004",
            "session-d-0004",
            "lobby:a",
            30,
            1_000,
            10_000,
        );
        let AcquireOccupancy::Granted(again) = again else {
            panic!("regrant");
        };
        assert!(again.generation > first.generation);
        assert_eq!(
            book.release("dev.one", first.generation, 40),
            ReleaseOccupancy::Stale
        );
        assert_eq!(book.generation("dev.one", 40), Some(again.generation));
    }

    #[test]
    fn an_expired_occupancy_can_be_granted_again_but_gameplay_cannot() {
        let mut book = OccupancyBook::default();
        book.acquire(
            "dev.one",
            "attempt-a-0001",
            "session-a-0001",
            "lobby:a",
            0,
            100,
            10_000,
        );
        let next = book.acquire(
            "dev.one",
            "attempt-b-0002",
            "session-b-0002",
            "lobby:a",
            100,
            100,
            10_000,
        );
        assert!(matches!(next, AcquireOccupancy::Granted(grant) if !grant.resumed));
        book.block_gameplay("dev.one");
        assert_eq!(
            book.acquire(
                "dev.two",
                "attempt-c-0003",
                "session-c-0003",
                "lobby:a",
                120,
                100,
                10_000
            ),
            AcquireOccupancy::Granted(OccupancyGrant {
                credential_id: "session-c-0003".into(),
                generation: 1,
                resumed: false,
                holder: "lobby:a".into(),
                fresh: true,
            })
        );
        assert_eq!(
            book.acquire(
                "dev.one",
                "attempt-d-0004",
                "session-d-0004",
                "lobby:b",
                120,
                100,
                10_000
            ),
            AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)
        );
        assert_eq!(
            book.release("dev.one", 2, 120),
            ReleaseOccupancy::GameplayUnresolved
        );
        // Idle already passed, but this generation still owns the row.
        // Gameplay keeps the release waiting. A login with no gameplay
        // can finish after the deadline so the credential is not stranded.
        assert_eq!(
            book.release("dev.one", 2, 250),
            ReleaseOccupancy::GameplayUnresolved
        );
        assert_eq!(book.release("dev.two", 1, 250), ReleaseOccupancy::Released);
    }

    #[test]
    fn occupancy_deadlines_match_the_lobby_session() {
        assert_eq!(OCCUPANCY_IDLE.as_millis(), 15 * 60 * 1000);
        assert_eq!(OCCUPANCY_ABSOLUTE.as_secs(), 12 * 60 * 60);
    }

    #[test]
    fn continuation_adopts_and_an_old_generation_cannot_renew_or_release() {
        let mut book = OccupancyBook::default();
        let idle = 1_000;
        let absolute = 10_000;
        let granted = book.acquire(
            "acct.one",
            "sessioncredential01",
            "sessioncredential01",
            "auth:planted",
            0,
            idle,
            absolute,
        );
        let AcquireOccupancy::Granted(auth) = granted else {
            panic!("auth grant");
        };
        let continued = book.continue_authenticated(
            "acct.one",
            "sessioncredential01",
            "lobby:this",
            10,
            idle,
            absolute,
        );
        let AcquireOccupancy::Granted(lobby) = continued else {
            panic!("continuation");
        };
        assert!(lobby.generation > auth.generation);
        assert!(!lobby.fresh);
        assert_eq!(
            book.release("acct.one", auth.generation, 20),
            ReleaseOccupancy::Stale
        );
        assert_eq!(
            book.renew(
                "acct.one",
                auth.generation,
                "auth:planted",
                20,
                idle,
                absolute
            ),
            RenewOccupancy::StaleGeneration
        );
        assert_eq!(
            book.renew(
                "acct.one",
                lobby.generation,
                "lobby:this",
                20,
                idle,
                absolute
            ),
            RenewOccupancy::Renewed
        );
        let adopted = book.adopt_gameplay(
            "acct.one",
            Some("sessioncredential01"),
            "channel:dest",
            30,
            idle,
            absolute,
        );
        let AcquireOccupancy::Granted(channel) = adopted else {
            panic!("adopt");
        };
        assert!(channel.generation > lobby.generation);
        book.block_gameplay("acct.one");
        assert_eq!(
            book.release("acct.one", lobby.generation, 40),
            ReleaseOccupancy::Stale
        );
        assert_eq!(
            book.release("acct.one", channel.generation, 40),
            ReleaseOccupancy::GameplayUnresolved
        );
        book.clear_gameplay("acct.one");
        assert_eq!(
            book.release("acct.one", channel.generation, 50),
            ReleaseOccupancy::Released
        );
        let again = book.continue_authenticated(
            "acct.one",
            "sessioncredential01",
            "lobby:this",
            60,
            idle,
            absolute,
        );
        assert!(matches!(
            again,
            AcquireOccupancy::Granted(grant) if grant.generation > channel.generation
        ));
    }

    #[test]
    fn liveness_expiry_refuses_the_same_attempt_and_allows_another() {
        let mut book = OccupancyBook::default();
        let idle = 15 * 60 * 1000;
        let absolute = 12 * 60 * 60 * 1000;
        let AcquireOccupancy::Granted(grant) = book.acquire(
            "dev.one",
            "attempt-aaa-0001",
            "credential-aaa",
            "lobby:a",
            0,
            idle,
            absolute,
        ) else {
            panic!("grant");
        };
        let recovery = u64::try_from(OCCUPANCY_DISCONNECT_RECOVERY.as_millis()).unwrap();
        assert_eq!(
            book.note_liveness("dev.one", grant.generation, "lobby:a", 0, absolute),
            LivenessNote::Noted
        );
        assert!(matches!(
            book.acquire(
                "dev.one",
                "attempt-bbb-0002",
                "credential-bbb",
                "lobby:b",
                recovery - 1,
                idle,
                absolute
            ),
            AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)
        ));
        assert!(matches!(
            book.acquire(
                "dev.one",
                "attempt-aaa-0001",
                "credential-aaa",
                "lobby:a",
                recovery + 1,
                idle,
                absolute
            ),
            AcquireOccupancy::Refused(OccupancyRefusal::Stale)
        ));
        let AcquireOccupancy::Granted(next) = book.acquire(
            "dev.one",
            "attempt-bbb-0002",
            "credential-bbb",
            "lobby:b",
            recovery + 2,
            idle,
            absolute,
        ) else {
            panic!("fresh login");
        };
        assert!(next.generation > grant.generation);
        assert!(matches!(
            book.note_liveness(
                "dev.one",
                grant.generation,
                "lobby:a",
                recovery + 3,
                absolute
            ),
            LivenessNote::Stale
        ));
    }

    #[test]
    fn gameplay_renewal_ignores_the_browsing_cap() {
        let mut book = OccupancyBook::default();
        let idle = 1_000u64;
        let absolute = 100u64;
        let AcquireOccupancy::Granted(_) = book.acquire(
            "dev.one",
            "attempt-aaa-0001",
            "credential-aaa",
            "lobby:a",
            0,
            idle,
            absolute,
        ) else {
            panic!("grant");
        };
        let AcquireOccupancy::Granted(channel) = book.adopt_gameplay(
            "dev.one",
            Some("credential-aaa"),
            "channel:1",
            10,
            idle,
            absolute,
        ) else {
            panic!("adopt");
        };
        book.block_gameplay("dev.one");
        assert_eq!(
            book.renew(
                "dev.one",
                channel.generation,
                "channel:1",
                absolute + 50,
                idle,
                absolute
            ),
            RenewOccupancy::Renewed
        );
        assert!(book.generation("dev.one", absolute + 50).is_some());
        assert_eq!(
            book.resume_frontend(
                "dev.one",
                channel.generation,
                "channel:1",
                "lobby:back",
                absolute + 60,
                idle
            ),
            Err(OccupancyRefusal::GameplayUnresolved)
        );
        book.clear_gameplay("dev.one");
        let next = book
            .resume_frontend(
                "dev.one",
                channel.generation,
                "channel:1",
                "lobby:back",
                absolute + 60,
                idle,
            )
            .expect("frontend");
        assert!(next > channel.generation);
        assert_eq!(
            book.renew(
                "dev.one",
                next,
                "lobby:back",
                absolute + 12 * 60 * 60 * 1000,
                idle,
                absolute
            ),
            RenewOccupancy::Expired
        );
    }
}

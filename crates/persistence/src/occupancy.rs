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

/// Same bound as the Lobby idle timeout. A crashed browser does not keep the
/// account longer than an idle frontend session.
pub const OCCUPANCY_IDLE: Duration = Duration::from_secs(15 * 60);
/// Same bound as the Lobby absolute timeout.
pub const OCCUPANCY_ABSOLUTE: Duration = Duration::from_secs(12 * 60 * 60);

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OccupancyGrant {
    pub credential_id: String,
    pub generation: u64,
    pub resumed: bool,
    /// Process that created the row. A resume does not replace it.
    pub holder: String,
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

#[derive(Clone, Debug)]
struct Row {
    generation: u64,
    credential_id: String,
    attempt_id: String,
    holder: String,
    created_ms: u64,
    expires_ms: u64,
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
            && row.expires_ms > now_ms
        {
            if row.attempt_id == attempt_id {
                let credential_id = row.credential_id.clone();
                let generation = row.generation;
                let holder = row.holder.clone();
                let created_ms = row.created_ms;
                if let Some(row) = self.rows.get_mut(login) {
                    row.expires_ms = now_ms
                        .saturating_add(idle_ms)
                        .min(created_ms.saturating_add(absolute_ms));
                }
                return AcquireOccupancy::Granted(OccupancyGrant {
                    credential_id,
                    generation,
                    resumed: true,
                    holder,
                });
            }
            return AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn);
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
            },
        );
        AcquireOccupancy::Granted(OccupancyGrant {
            credential_id: credential_id.to_string(),
            generation,
            resumed: false,
            holder: holder.to_string(),
        })
    }

    pub fn release(&mut self, login: &str, generation: u64, now_ms: u64) -> ReleaseOccupancy {
        if self.gameplay.get(login).copied().unwrap_or(false) {
            return ReleaseOccupancy::GameplayUnresolved;
        }
        match self.rows.get_mut(login) {
            Some(row) if row.generation == generation && row.expires_ms > now_ms => {
                row.expires_ms = now_ms;
                ReleaseOccupancy::Released
            }
            _ => ReleaseOccupancy::Stale,
        }
    }

    pub fn renew(
        &mut self,
        login: &str,
        generation: u64,
        now_ms: u64,
        idle_ms: u64,
        absolute_ms: u64,
    ) -> bool {
        let Some(row) = self.rows.get_mut(login) else {
            return false;
        };
        if row.generation != generation || row.expires_ms <= now_ms {
            return false;
        }
        let cap = row.created_ms.saturating_add(absolute_ms);
        row.expires_ms = now_ms.saturating_add(idle_ms).min(cap);
        true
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
            Some(row) if row.expires_ms > now_ms && row.credential_id == credential_id => {
                OccupancyAdmit::Current
            }
            Some(_) => OccupancyAdmit::Rejected,
        }
    }

    pub fn bump(
        &mut self,
        login: &str,
        generation: u64,
        now_ms: u64,
        idle_ms: u64,
        absolute_ms: u64,
    ) -> Option<u64> {
        let row = self.rows.get_mut(login)?;
        if row.generation != generation || row.expires_ms <= now_ms {
            return None;
        }
        row.generation = row.generation.saturating_add(1);
        let cap = row.created_ms.saturating_add(absolute_ms);
        row.expires_ms = now_ms.saturating_add(idle_ms).min(cap);
        Some(row.generation)
    }

    pub fn generation(&self, login: &str, now_ms: u64) -> Option<u64> {
        self.rows
            .get(login)
            .and_then(|row| (row.expires_ms > now_ms).then_some(row.generation))
    }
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
    if dev_login {
        let account: bool = tx
            .query_one(
                "SELECT EXISTS(SELECT 1 FROM accounts WHERE login = $1)",
                &[&login.as_str()],
            )
            .map_err(map_sql_pub)?
            .get(0);
        if account {
            return Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotDevLogin));
        }
    }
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
            "SELECT generation, credential_id, attempt_id, holder_process_id,
                    expires_at > clock_timestamp()
             FROM account_occupancy WHERE owner_login = $1 FOR UPDATE",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    if let Some(row) = current {
        let generation: i64 = row.get(0);
        let stored_credential: String = row.get(1);
        let stored_attempt: String = row.get(2);
        let stored_holder: String = row.get(3);
        let live: bool = row.get(4);
        if live {
            if stored_attempt == attempt_id {
                tx.execute(
                    "UPDATE account_occupancy
                     SET expires_at = LEAST(
                         clock_timestamp() + make_interval(secs => $2),
                         created_at + make_interval(secs => $3))
                     WHERE owner_login = $1",
                    &[&login.as_str(), &idle_secs(), &absolute_secs()],
                )
                .map_err(map_sql_pub)?;
                return Ok(AcquireOccupancy::Granted(OccupancyGrant {
                    credential_id: stored_credential,
                    generation: u64::try_from(generation).unwrap_or(u64::MAX),
                    resumed: true,
                    holder: stored_holder,
                }));
            }
            return Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn));
        }
        let next = generation.saturating_add(1);
        tx.execute(
            "UPDATE account_occupancy
             SET generation = $2, credential_id = $3, attempt_id = $4,
                 holder_process_id = $5, phase = 'authenticated',
                 created_at = clock_timestamp(),
                 expires_at = clock_timestamp() + make_interval(secs => $6)
             WHERE owner_login = $1",
            &[
                &login.as_str(),
                &next,
                &credential_id,
                &attempt_id,
                &holder,
                &idle_secs(),
            ],
        )
        .map_err(map_sql_pub)?;
        return Ok(AcquireOccupancy::Granted(OccupancyGrant {
            credential_id: credential_id.to_string(),
            generation: u64::try_from(next).unwrap_or(u64::MAX),
            resumed: false,
            holder: holder.to_string(),
        }));
    }
    tx.execute(
        "INSERT INTO account_occupancy
            (owner_login, generation, credential_id, attempt_id, holder_process_id,
             phase, created_at, expires_at)
         VALUES ($1, 1, $2, $3, $4, 'authenticated', clock_timestamp(),
                 clock_timestamp() + make_interval(secs => $5))",
        &[
            &login.as_str(),
            &credential_id,
            &attempt_id,
            &holder,
            &idle_secs(),
        ],
    )
    .map_err(map_sql_pub)?;
    Ok(AcquireOccupancy::Granted(OccupancyGrant {
        credential_id: credential_id.to_string(),
        generation: 1,
        resumed: false,
        holder: holder.to_string(),
    }))
}

pub(crate) fn release_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
) -> Result<ReleaseOccupancy, PersistError> {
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
            return Ok(ReleaseOccupancy::GameplayUnresolved);
        }
    }
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let updated = tx
        .execute(
            "UPDATE account_occupancy
             SET expires_at = clock_timestamp()
             WHERE owner_login = $1 AND generation = $2
               AND expires_at > clock_timestamp()",
            &[&login.as_str(), &generation_i],
        )
        .map_err(map_sql_pub)?;
    if updated == 1 {
        Ok(ReleaseOccupancy::Released)
    } else {
        Ok(ReleaseOccupancy::Stale)
    }
}

pub(crate) fn renew_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
) -> Result<bool, PersistError> {
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let updated = tx
        .execute(
            "UPDATE account_occupancy
             SET expires_at = LEAST(
                 clock_timestamp() + make_interval(secs => $3),
                 created_at + make_interval(secs => $4))
             WHERE owner_login = $1 AND generation = $2
               AND expires_at > clock_timestamp()",
            &[
                &login.as_str(),
                &generation_i,
                &idle_secs(),
                &absolute_secs(),
            ],
        )
        .map_err(map_sql_pub)?;
    Ok(updated == 1)
}

pub(crate) fn bump_tx(
    tx: &mut Transaction<'_>,
    login: &DevLogin,
    generation: u64,
) -> Result<Option<u64>, PersistError> {
    let generation_i = i64::try_from(generation).unwrap_or(i64::MAX);
    let row = tx
        .query_opt(
            "UPDATE account_occupancy
             SET generation = generation + 1,
                 expires_at = LEAST(
                     clock_timestamp() + make_interval(secs => $3),
                     created_at + make_interval(secs => $4))
             WHERE owner_login = $1 AND generation = $2
               AND expires_at > clock_timestamp()
             RETURNING generation",
            &[
                &login.as_str(),
                &generation_i,
                &idle_secs(),
                &absolute_secs(),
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
             WHERE owner_login = $1 AND expires_at > clock_timestamp()",
            &[&login.as_str()],
        )
        .map_err(map_sql_pub)?;
    Ok(row.map(|row| {
        let generation: i64 = row.get(0);
        u64::try_from(generation).unwrap_or(u64::MAX)
    }))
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
    }

    #[test]
    fn occupancy_deadlines_match_the_lobby_session() {
        assert_eq!(OCCUPANCY_IDLE.as_millis(), 15 * 60 * 1000);
        assert_eq!(OCCUPANCY_ABSOLUTE.as_secs(), 12 * 60 * 60);
    }
}

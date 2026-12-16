//! Accounts, sessions and refresh tokens (MMO overhaul Phase 2, ADR-0079).
//!
//! The auth service registers accounts, checks passwords and issues tokens;
//! channel servers only admit a session token ([`AccountStore::admit_session_token`]).
//! Both sides call this module synchronously, off any simulation tick.
//!
//! Times are Unix seconds from the caller's clock, so tests can move time
//! and a deployment must keep its clocks in step. Policy that depends on the
//! caller (password hashing, token signing, rate limits) stays out of this
//! module; it stores and checks state only.

use std::collections::{HashMap, HashSet};

use postgres::Client;
use purgatory_common::DevLogin;

use crate::error::PersistError;
use crate::postgres::{PostgresSettings, map_sql_pub as map_sql};

/// A refresh token is valid this long, and never past its session.
pub const REFRESH_TOKEN_TTL_SECS: u64 = 14 * 24 * 60 * 60;
/// A session (one login) ends this long after it started, however often it
/// is refreshed.
pub const SESSION_MAX_SECS: u64 = 30 * 24 * 60 * 60;
/// Used refresh tokens are kept this long for reuse detection, then pruned.
const USED_REFRESH_RETENTION_SECS: u64 = 24 * 60 * 60;

/// Session and token ids are 16 random bytes.
pub type SessionId = [u8; 16];
pub type TokenId = [u8; 16];
/// SHA-256 of a refresh token.
pub type RefreshHash = [u8; 32];

/// What the auth service needs to decide a login.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AccountCredentials {
    pub account_id: u64,
    pub password_hash: String,
    pub disabled: bool,
}

/// Result of a password login that already passed authentication.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenSessionOutcome {
    Opened,
    /// Another authenticated session for this account is still live.
    AlreadyLoggedIn,
}

/// How many failed attempts lock an account, and for how long. The auth
/// service owns this policy; the store applies it atomically.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LoginLockPolicy {
    pub max_failures: u32,
    pub lock_secs: u64,
}

/// The result of [`AccountStore::begin_login`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LoginAttempt {
    /// No account has this login. Nothing was written.
    NoAccount,
    /// The account is locked until then. Nothing was counted.
    Locked { until: u64 },
    /// The attempt is counted as a failure before its password is checked;
    /// [`AccountStore::open_session`] clears the count when it was right.
    Reserved {
        credentials: AccountCredentials,
        /// `Some(until)` when this attempt used the account's last allowed
        /// failure and locked it. A wrong password then answers "locked".
        locks_until: Option<u64>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegisterOutcome {
    Created {
        account_id: u64,
    },
    /// The login name already belongs to an account or a development login.
    LoginTaken,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefreshOutcome {
    /// The old token is used up; the new one is stored.
    Rotated {
        account_id: u64,
        login: DevLogin,
        session_id: SessionId,
    },
    /// The token had already been rotated: its session is now revoked.
    Reused,
    /// Unknown, expired, or its session is revoked, expired or disabled.
    Invalid,
}

/// A verified session token, as a channel server presents it for admission.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SessionTokenAdmission {
    pub account_id: u64,
    pub login: DevLogin,
    pub session_id: SessionId,
    pub token_id: TokenId,
    /// The token id is remembered until then (token expiry plus clock skew).
    pub keep_until: u64,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TokenAdmission {
    Admitted,
    /// No account with this id and login.
    UnknownAccount,
    /// The account is disabled.
    AccountDisabled,
    /// The session was revoked (logout, a newer login, refresh reuse) or has expired.
    SessionInactive,
    /// This token already admitted a connection.
    Replayed,
}

impl TokenAdmission {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Admitted => "admitted",
            Self::UnknownAccount => "unknown_account",
            Self::AccountDisabled => "account_disabled",
            Self::SessionInactive => "session_inactive",
            Self::Replayed => "replayed",
        }
    }
}

/// Storage for accounts. PostgreSQL in deployments; memory in tests and in
/// the persistence unit fixture.
pub trait AccountStore: Send {
    fn register(
        &mut self,
        login: &DevLogin,
        password_hash: &str,
        now: u64,
    ) -> Result<RegisterOutcome, PersistError>;

    /// Start a password login for `login`, in one atomic step: unless the
    /// account is locked, count this attempt as a failure *before* the
    /// password is checked, and when that count reaches
    /// `policy.max_failures` lock the account for `policy.lock_secs` (the
    /// count starts again). Concurrent attempts therefore cannot check more
    /// passwords than the policy allows, in this process or any other.
    fn begin_login(
        &mut self,
        login: &DevLogin,
        policy: LoginLockPolicy,
        now: u64,
    ) -> Result<LoginAttempt, PersistError>;

    /// Operator unlock: clear the failure count and any lock of `login`.
    /// False when there is no such account.
    fn unlock_login(&mut self, login: &DevLogin) -> Result<bool, PersistError>;

    /// A successful login: clear the failure count and any lock, and store
    /// one session. A live session is not revoked. The second login is
    /// [`OpenSessionOutcome::AlreadyLoggedIn`].
    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<OpenSessionOutcome, PersistError>;

    /// Spend `old` and store `new` in the same session. Presenting a token
    /// that was already spent revokes the session (`refresh_reuse`).
    fn rotate_refresh(
        &mut self,
        old: RefreshHash,
        new: RefreshHash,
        now: u64,
    ) -> Result<RefreshOutcome, PersistError>;

    /// Logout: revoke the session that `refresh` belongs to. False when the
    /// token is unknown.
    fn revoke_by_refresh(&mut self, refresh: RefreshHash, now: u64) -> Result<bool, PersistError>;

    /// Channel-server admission of a verified session token: the account and
    /// login match, the account is enabled, the session is live, and this
    /// token id has not admitted a connection before. On `Admitted` the token
    /// id is remembered in the same transaction.
    fn admit_session_token(
        &mut self,
        request: &SessionTokenAdmission,
        now: u64,
    ) -> Result<TokenAdmission, PersistError>;
}

fn refresh_expiry(now: u64, session_expires_at: u64) -> u64 {
    now.saturating_add(REFRESH_TOKEN_TTL_SECS)
        .min(session_expires_at)
}

fn secs_i64(value: u64) -> Result<i64, PersistError> {
    i64::try_from(value).map_err(|_| PersistError::storage("time is out of range"))
}

fn secs_u64(value: i64) -> u64 {
    u64::try_from(value).unwrap_or(0)
}

fn session_id_from(bytes: &[u8]) -> Result<SessionId, PersistError> {
    bytes
        .try_into()
        .map_err(|_| PersistError::storage("session id has the wrong width"))
}

fn session_id_from_hex(credential: &str) -> Option<SessionId> {
    if credential.len() != 32 || !credential.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let mut id = [0u8; 16];
    for (index, byte) in id.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&credential[index * 2..index * 2 + 2], 16).ok()?;
    }
    Some(id)
}

// ---------------------------------------------------------------- PostgreSQL

/// The auth service's own connection. Opens only an initialized deployment
/// whose migration history matches this binary, like the game server. A
/// connection that closed is replaced before the next operation.
pub struct PostgresAccounts {
    client: Client,
    settings: PostgresSettings,
}

impl PostgresAccounts {
    pub fn open(settings: &PostgresSettings) -> Result<Self, PersistError> {
        Ok(Self {
            client: crate::postgres::open_runtime_client(settings)?,
            settings: settings.clone(),
        })
    }

    pub(crate) fn from_client(client: &mut Client) -> PostgresAccountsRef<'_> {
        PostgresAccountsRef { client }
    }

    fn live(&mut self) -> Result<PostgresAccountsRef<'_>, PersistError> {
        if self.client.is_closed() {
            self.client = crate::postgres::open_runtime_client(&self.settings)?;
        }
        Ok(PostgresAccountsRef {
            client: &mut self.client,
        })
    }
}

/// The same operations on a borrowed connection (the game server's
/// persistence worker already owns one).
pub(crate) struct PostgresAccountsRef<'a> {
    client: &'a mut Client,
}

impl AccountStore for PostgresAccounts {
    fn register(
        &mut self,
        login: &DevLogin,
        password_hash: &str,
        now: u64,
    ) -> Result<RegisterOutcome, PersistError> {
        self.live()?.register(login, password_hash, now)
    }

    fn begin_login(
        &mut self,
        login: &DevLogin,
        policy: LoginLockPolicy,
        now: u64,
    ) -> Result<LoginAttempt, PersistError> {
        self.live()?.begin_login(login, policy, now)
    }

    fn unlock_login(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        self.live()?.unlock_login(login)
    }

    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<OpenSessionOutcome, PersistError> {
        self.live()?
            .open_session(account_id, session_id, refresh, now)
    }

    fn rotate_refresh(
        &mut self,
        old: RefreshHash,
        new: RefreshHash,
        now: u64,
    ) -> Result<RefreshOutcome, PersistError> {
        self.live()?.rotate_refresh(old, new, now)
    }

    fn revoke_by_refresh(&mut self, refresh: RefreshHash, now: u64) -> Result<bool, PersistError> {
        self.live()?.revoke_by_refresh(refresh, now)
    }

    fn admit_session_token(
        &mut self,
        request: &SessionTokenAdmission,
        now: u64,
    ) -> Result<TokenAdmission, PersistError> {
        self.live()?.admit_session_token(request, now)
    }
}

/// Run `body` in one transaction; roll back on error.
fn in_transaction<T>(
    client: &mut Client,
    body: impl FnOnce(&mut postgres::Transaction<'_>) -> Result<T, PersistError>,
) -> Result<T, PersistError> {
    let mut tx = client.transaction().map_err(map_sql)?;
    match body(&mut tx) {
        Ok(value) => {
            tx.commit().map_err(map_sql)?;
            Ok(value)
        }
        Err(err) => {
            let _ = tx.rollback();
            Err(err)
        }
    }
}

impl AccountStore for PostgresAccountsRef<'_> {
    fn register(
        &mut self,
        login: &DevLogin,
        password_hash: &str,
        now: u64,
    ) -> Result<RegisterOutcome, PersistError> {
        if login.as_str() == crate::postgres::DEVELOPMENT_PROBE_LOGIN {
            return Ok(RegisterOutcome::LoginTaken);
        }
        let now = secs_i64(now)?;
        let result = self.client.query_one(
            "SELECT register_account($1, $2, $3)",
            &[&login.as_str(), &password_hash, &now],
        );
        match result {
            Ok(row) => {
                let id: i64 = row.get(0);
                Ok(RegisterOutcome::Created {
                    account_id: secs_u64(id),
                })
            }
            Err(err) if err.code().is_some_and(|c| c.code() == "23505") => {
                Ok(RegisterOutcome::LoginTaken)
            }
            Err(err) => Err(map_sql(err)),
        }
    }

    fn begin_login(
        &mut self,
        login: &DevLogin,
        policy: LoginLockPolicy,
        now: u64,
    ) -> Result<LoginAttempt, PersistError> {
        let now_i = secs_i64(now)?;
        let max = i32::try_from(policy.max_failures.max(1)).unwrap_or(i32::MAX);
        let lock = secs_i64(policy.lock_secs)?;
        // One statement: the row lock makes concurrent attempts (from any
        // connection) wait, and READ COMMITTED re-checks `locked_until`
        // against the row they then see.
        for _ in 0..2 {
            let reserved = self
                .client
                .query_opt(
                    "UPDATE accounts SET
                        failed_logins = CASE WHEN failed_logins + 1 >= $2::integer THEN 0
                                             ELSE failed_logins + 1 END,
                        locked_until = CASE WHEN failed_logins + 1 >= $2::integer
                                            THEN $3::bigint + $4::bigint
                                            ELSE locked_until END
                     WHERE login = $1 AND locked_until <= $3::bigint
                     RETURNING account_id, password_hash, disabled, failed_logins, locked_until",
                    &[&login.as_str(), &max, &now_i, &lock],
                )
                .map_err(map_sql)?;
            if let Some(row) = reserved {
                let failures: i32 = row.get(3);
                let locked_until = secs_u64(row.get(4));
                return Ok(LoginAttempt::Reserved {
                    credentials: AccountCredentials {
                        account_id: secs_u64(row.get(0)),
                        password_hash: row.get(1),
                        disabled: row.get(2),
                    },
                    locks_until: (failures == 0 && locked_until > now).then_some(locked_until),
                });
            }
            let locked = self
                .client
                .query_opt(
                    "SELECT locked_until FROM accounts WHERE login = $1",
                    &[&login.as_str()],
                )
                .map_err(map_sql)?;
            match locked.map(|row| secs_u64(row.get(0))) {
                None => return Ok(LoginAttempt::NoAccount),
                Some(until) if until > now => return Ok(LoginAttempt::Locked { until }),
                // The lock was cleared between the two statements (an
                // operator unlock or a successful login): try again.
                Some(_) => {}
            }
        }
        Err(PersistError::storage("login attempt could not be reserved"))
    }

    fn unlock_login(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        let updated = self
            .client
            .execute(
                "UPDATE accounts SET failed_logins = 0, locked_until = 0 WHERE login = $1",
                &[&login.as_str()],
            )
            .map_err(map_sql)?;
        Ok(updated == 1)
    }

    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<OpenSessionOutcome, PersistError> {
        let id = secs_i64(account_id)?;
        let session_expires = now.saturating_add(SESSION_MAX_SECS);
        let refresh_expires = secs_i64(refresh_expiry(now, session_expires))?;
        let session_expires = secs_i64(session_expires)?;
        let now = secs_i64(now)?;
        in_transaction(self.client, |tx| {
            let updated = tx
                .execute(
                    "UPDATE accounts SET failed_logins = 0, locked_until = 0
                     WHERE account_id = $1",
                    &[&id],
                )
                .map_err(map_sql)?;
            if updated != 1 {
                return Err(PersistError::storage("account not found"));
            }
            let login_name: String = tx
                .query_one("SELECT login FROM accounts WHERE account_id = $1", &[&id])
                .map_err(map_sql)?
                .get(0);
            let live: i64 = tx
                .query_one(
                    "SELECT count(*)::bigint FROM account_sessions
                     WHERE account_id = $1 AND revoked_at IS NULL AND expires_at > $2",
                    &[&id, &now],
                )
                .map_err(map_sql)?
                .get(0);
            if live > 0 {
                return Ok(OpenSessionOutcome::AlreadyLoggedIn);
            }
            let login = DevLogin::parse(&login_name)
                .map_err(|_| PersistError::storage("stored login is not valid"))?;
            let credential = crate::occupancy::hex_id(session_id.as_slice());
            let holder = crate::occupancy::stable_process_holder("auth");
            match crate::occupancy::acquire_tx(
                tx,
                &login,
                &credential,
                &credential,
                &holder,
                false,
            )? {
                crate::AcquireOccupancy::Granted(_) => {}
                crate::AcquireOccupancy::Refused(
                    crate::OccupancyRefusal::AlreadyLoggedIn
                    | crate::OccupancyRefusal::GameplayUnresolved,
                ) => return Ok(OpenSessionOutcome::AlreadyLoggedIn),
                crate::AcquireOccupancy::Refused(_) => {
                    return Err(PersistError::storage("account occupancy was not granted"));
                }
            }
            // Housekeeping for this account only: expired refresh tokens, then
            // sessions that are over and have no tokens left.
            tx.execute(
                "DELETE FROM refresh_tokens r USING account_sessions s
                 WHERE r.session_id = s.session_id AND s.account_id = $1 AND r.expires_at <= $2",
                &[&id, &now],
            )
            .map_err(map_sql)?;
            tx.execute(
                "DELETE FROM account_sessions s
                 WHERE s.account_id = $1 AND s.expires_at <= $2
                   AND NOT EXISTS (SELECT 1 FROM refresh_tokens r WHERE r.session_id = s.session_id)",
                &[&id, &now],
            )
            .map_err(map_sql)?;
            tx.execute(
                "INSERT INTO account_sessions (session_id, account_id, created_at, expires_at)
                 VALUES ($1, $2, $3, $4)",
                &[&session_id.as_slice(), &id, &now, &session_expires],
            )
            .map_err(map_sql)?;
            tx.execute(
                "INSERT INTO refresh_tokens (token_hash, session_id, issued_at, expires_at)
                 VALUES ($1, $2, $3, $4)",
                &[
                    &refresh.as_slice(),
                    &session_id.as_slice(),
                    &now,
                    &refresh_expires,
                ],
            )
            .map_err(map_sql)?;
            Ok(OpenSessionOutcome::Opened)
        })
    }

    fn rotate_refresh(
        &mut self,
        old: RefreshHash,
        new: RefreshHash,
        now: u64,
    ) -> Result<RefreshOutcome, PersistError> {
        let now_i = secs_i64(now)?;
        in_transaction(self.client, |tx| {
            let row = tx
                .query_opt(
                    "SELECT r.session_id, r.expires_at, r.used_at, s.account_id,
                            s.revoked_at, s.expires_at, a.login, a.disabled
                     FROM refresh_tokens r
                     JOIN account_sessions s ON s.session_id = r.session_id
                     JOIN accounts a ON a.account_id = s.account_id
                     WHERE r.token_hash = $1
                     FOR UPDATE OF r, s",
                    &[&old.as_slice()],
                )
                .map_err(map_sql)?;
            let Some(row) = row else {
                return Ok(RefreshOutcome::Invalid);
            };
            let session_bytes: Vec<u8> = row.get(0);
            let token_expires: i64 = row.get(1);
            let used_at: Option<i64> = row.get(2);
            let account_id: i64 = row.get(3);
            let revoked_at: Option<i64> = row.get(4);
            let session_expires: i64 = row.get(5);
            let login: String = row.get(6);
            let disabled: bool = row.get(7);
            if used_at.is_some() {
                if revoked_at.is_none() {
                    tx.execute(
                        "UPDATE account_sessions
                         SET revoked_at = $2, revoke_reason = 'refresh_reuse'
                         WHERE session_id = $1",
                        &[&session_bytes, &now_i],
                    )
                    .map_err(map_sql)?;
                    let credential = crate::occupancy::hex_id(&session_bytes);
                    tx.execute(
                        "UPDATE account_occupancy
                         SET expires_at = clock_timestamp()
                         WHERE credential_id = $1 AND expires_at > clock_timestamp()",
                        &[&credential],
                    )
                    .map_err(map_sql)?;
                }
                return Ok(RefreshOutcome::Reused);
            }
            if revoked_at.is_some()
                || disabled
                || session_expires <= now_i
                || token_expires <= now_i
            {
                return Ok(RefreshOutcome::Invalid);
            }
            let login = DevLogin::parse(&login)
                .map_err(|_| PersistError::storage("stored login is not valid"))?;
            tx.execute(
                "UPDATE refresh_tokens SET used_at = $2 WHERE token_hash = $1",
                &[&old.as_slice(), &now_i],
            )
            .map_err(map_sql)?;
            let expires = secs_i64(refresh_expiry(now, secs_u64(session_expires)))?;
            tx.execute(
                "INSERT INTO refresh_tokens (token_hash, session_id, issued_at, expires_at)
                 VALUES ($1, $2, $3, $4)",
                &[&new.as_slice(), &session_bytes, &now_i, &expires],
            )
            .map_err(map_sql)?;
            let keep_after = secs_i64(now.saturating_sub(USED_REFRESH_RETENTION_SECS))?;
            tx.execute(
                "DELETE FROM refresh_tokens
                 WHERE session_id = $1 AND used_at IS NOT NULL AND used_at < $2",
                &[&session_bytes, &keep_after],
            )
            .map_err(map_sql)?;
            Ok(RefreshOutcome::Rotated {
                account_id: secs_u64(account_id),
                login,
                session_id: session_id_from(&session_bytes)?,
            })
        })
    }

    fn revoke_by_refresh(&mut self, refresh: RefreshHash, now: u64) -> Result<bool, PersistError> {
        let now = secs_i64(now)?;
        let found = self
            .client
            .query_opt(
                "SELECT session_id FROM refresh_tokens WHERE token_hash = $1",
                &[&refresh.as_slice()],
            )
            .map_err(map_sql)?;
        let Some(row) = found else {
            return Ok(false);
        };
        let session: Vec<u8> = row.get(0);
        self.client
            .execute(
                "UPDATE account_sessions SET revoked_at = $2, revoke_reason = 'logout'
                 WHERE session_id = $1 AND revoked_at IS NULL",
                &[&session, &now],
            )
            .map_err(map_sql)?;
        let credential = crate::occupancy::hex_id(&session);
        self.client
            .execute(
                "UPDATE account_occupancy
                 SET expires_at = clock_timestamp()
                 WHERE credential_id = $1 AND expires_at > clock_timestamp()",
                &[&credential],
            )
            .map_err(map_sql)?;
        Ok(true)
    }

    fn admit_session_token(
        &mut self,
        request: &SessionTokenAdmission,
        now: u64,
    ) -> Result<TokenAdmission, PersistError> {
        let id = secs_i64(request.account_id)?;
        let keep_until = secs_i64(request.keep_until)?;
        let now = secs_i64(now)?;
        in_transaction(self.client, |tx| {
            let row = tx
                .query_opt(
                    "SELECT a.login, a.disabled, s.revoked_at, s.expires_at
                     FROM accounts a
                     LEFT JOIN account_sessions s
                       ON s.session_id = $2 AND s.account_id = a.account_id
                     WHERE a.account_id = $1",
                    &[&id, &request.session_id.as_slice()],
                )
                .map_err(map_sql)?;
            let Some(row) = row else {
                return Ok(TokenAdmission::UnknownAccount);
            };
            let login: String = row.get(0);
            let disabled: bool = row.get(1);
            let revoked_at: Option<i64> = row.get(2);
            let session_expires: Option<i64> = row.get(3);
            if login != request.login.as_str() {
                return Ok(TokenAdmission::UnknownAccount);
            }
            if disabled {
                return Ok(TokenAdmission::AccountDisabled);
            }
            match (revoked_at, session_expires) {
                (None, Some(expires)) if expires > now => {}
                _ => return Ok(TokenAdmission::SessionInactive),
            }
            let credential = crate::occupancy::hex_id(request.session_id.as_slice());
            let occupancy = tx
                .query_opt(
                    "SELECT credential_id, expires_at > clock_timestamp()
                     FROM account_occupancy WHERE owner_login = $1",
                    &[&login],
                )
                .map_err(map_sql)?;
            let Some(occupancy) = occupancy else {
                return Ok(TokenAdmission::SessionInactive);
            };
            let stored: String = occupancy.get(0);
            let live: bool = occupancy.get(1);
            if !live || stored != credential {
                return Ok(TokenAdmission::SessionInactive);
            }
            let inserted = tx
                .execute(
                    "INSERT INTO consumed_session_tokens (jti, keep_until) VALUES ($1, $2)
                     ON CONFLICT (jti) DO NOTHING",
                    &[&request.token_id.as_slice(), &keep_until],
                )
                .map_err(map_sql)?;
            if inserted == 0 {
                return Ok(TokenAdmission::Replayed);
            }
            tx.execute(
                "DELETE FROM consumed_session_tokens WHERE keep_until < $1",
                &[&now],
            )
            .map_err(map_sql)?;
            Ok(TokenAdmission::Admitted)
        })
    }
}

// -------------------------------------------------------------------- Memory

#[derive(Clone, Debug)]
struct MemoryAccount {
    login: DevLogin,
    password_hash: String,
    failed_logins: u32,
    locked_until: u64,
    disabled: bool,
}

#[derive(Clone, Debug)]
struct MemorySession {
    account_id: u64,
    expires_at: u64,
    revoked: bool,
}

#[derive(Clone, Debug)]
struct MemoryRefresh {
    session_id: SessionId,
    expires_at: u64,
    used: bool,
}

/// In-memory store with the same rules as PostgreSQL. Tests and the unit
/// fixture use it; it is not durable.
#[derive(Clone, Debug, Default)]
pub struct MemoryAccounts {
    next_id: u64,
    accounts: HashMap<u64, MemoryAccount>,
    by_login: HashMap<String, u64>,
    /// Development logins (no password). Registration refuses these names.
    dev_logins: HashSet<String>,
    sessions: HashMap<SessionId, MemorySession>,
    refresh: HashMap<RefreshHash, MemoryRefresh>,
    consumed: HashMap<TokenId, u64>,
    pub(crate) occupancy: crate::occupancy::OccupancyBook,
}

impl MemoryAccounts {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// A development login that registration must not take over.
    pub fn add_dev_login(&mut self, login: &DevLogin) {
        self.dev_logins.insert(login.as_str().to_string());
    }

    /// Whether `login` has a password account.
    #[must_use]
    pub fn is_account(&self, login: &DevLogin) -> bool {
        self.by_login.contains_key(login.as_str())
    }

    /// Every account login.
    pub fn logins(&self) -> impl Iterator<Item = &str> {
        self.by_login.keys().map(String::as_str)
    }

    /// The account id for `login`, if it is an account.
    #[must_use]
    pub fn account_id(&self, login: &DevLogin) -> Option<u64> {
        self.by_login.get(login.as_str()).copied()
    }

    /// Test helper: disable or enable an account.
    pub fn set_disabled(&mut self, account_id: u64, disabled: bool) {
        if let Some(account) = self.accounts.get_mut(&account_id) {
            account.disabled = disabled;
        }
    }

    /// Number of remembered token ids (for pruning tests).
    #[must_use]
    pub fn consumed_token_count(&self) -> usize {
        self.consumed.len()
    }

    /// Record a password account for an in-memory fixture.
    pub(crate) fn ensure_password_account(&mut self, login: &DevLogin) -> u64 {
        if let Some(id) = self.by_login.get(login.as_str()).copied() {
            return id;
        }
        self.next_id += 1;
        let account_id = self.next_id;
        self.accounts.insert(
            account_id,
            MemoryAccount {
                login: login.clone(),
                password_hash: "fixture-password-hash-0000".to_string(),
                failed_logins: 0,
                locked_until: 0,
                disabled: false,
            },
        );
        self.by_login
            .insert(login.as_str().to_string(), account_id);
        account_id
    }

    /// Revoke this login's session when the credential is that session id.
    /// A development logout never reaches this method.
    pub(crate) fn revoke_owned_session(&mut self, login: &DevLogin, credential: &str) {
        let Some(account_id) = self.account_id(login) else {
            return;
        };
        let Some(id) = session_id_from_hex(credential) else {
            return;
        };
        if let Some(session) = self.sessions.get_mut(&id)
            && session.account_id == account_id
        {
            session.revoked = true;
        }
    }

    /// Password renewal for the fixture. `None` means the session may extend.
    /// Expiry uses the auth clock stored on the session, not the occupancy
    /// millisecond clock, so a missing or revoked row is the fixture signal.
    pub(crate) fn password_renewal(
        &self,
        login: &DevLogin,
        credential: &str,
    ) -> Option<crate::occupancy::RenewOccupancy> {
        use crate::occupancy::RenewOccupancy;
        let Some(account_id) = self.account_id(login) else {
            return Some(RenewOccupancy::CredentialInconsistent);
        };
        let Some(id) = session_id_from_hex(credential) else {
            return Some(RenewOccupancy::CredentialMissing);
        };
        match self.sessions.get(&id) {
            None => Some(RenewOccupancy::CredentialMissing),
            Some(session) if session.account_id != account_id => {
                Some(RenewOccupancy::CredentialInconsistent)
            }
            Some(session) if session.revoked => Some(RenewOccupancy::CredentialRevoked),
            Some(_) => None,
        }
    }
}

impl AccountStore for MemoryAccounts {
    fn register(
        &mut self,
        login: &DevLogin,
        password_hash: &str,
        _now: u64,
    ) -> Result<RegisterOutcome, PersistError> {
        if login.as_str() == crate::postgres::DEVELOPMENT_PROBE_LOGIN
            || self.dev_logins.contains(login.as_str())
            || self.by_login.contains_key(login.as_str())
        {
            return Ok(RegisterOutcome::LoginTaken);
        }
        self.next_id += 1;
        let account_id = self.next_id;
        self.accounts.insert(
            account_id,
            MemoryAccount {
                login: login.clone(),
                password_hash: password_hash.to_string(),
                failed_logins: 0,
                locked_until: 0,
                disabled: false,
            },
        );
        self.by_login.insert(login.as_str().to_string(), account_id);
        Ok(RegisterOutcome::Created { account_id })
    }

    fn begin_login(
        &mut self,
        login: &DevLogin,
        policy: LoginLockPolicy,
        now: u64,
    ) -> Result<LoginAttempt, PersistError> {
        let Some(account_id) = self.by_login.get(login.as_str()).copied() else {
            return Ok(LoginAttempt::NoAccount);
        };
        let account = self
            .accounts
            .get_mut(&account_id)
            .ok_or_else(|| PersistError::storage("account not found"))?;
        if account.locked_until > now {
            return Ok(LoginAttempt::Locked {
                until: account.locked_until,
            });
        }
        account.failed_logins += 1;
        let locks_until = if account.failed_logins >= policy.max_failures.max(1) {
            account.failed_logins = 0;
            account.locked_until = now.saturating_add(policy.lock_secs);
            Some(account.locked_until)
        } else {
            None
        };
        Ok(LoginAttempt::Reserved {
            credentials: AccountCredentials {
                account_id,
                password_hash: account.password_hash.clone(),
                disabled: account.disabled,
            },
            locks_until,
        })
    }

    fn unlock_login(&mut self, login: &DevLogin) -> Result<bool, PersistError> {
        let Some(account) = self
            .by_login
            .get(login.as_str())
            .and_then(|id| self.accounts.get_mut(id))
        else {
            return Ok(false);
        };
        account.failed_logins = 0;
        account.locked_until = 0;
        Ok(true)
    }

    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<OpenSessionOutcome, PersistError> {
        let account = self
            .accounts
            .get_mut(&account_id)
            .ok_or_else(|| PersistError::storage("account not found"))?;
        account.failed_logins = 0;
        account.locked_until = 0;
        let login = account.login.as_str().to_string();
        let live = self.sessions.values().any(|session| {
            session.account_id == account_id && !session.revoked && session.expires_at > now
        });
        if live {
            return Ok(OpenSessionOutcome::AlreadyLoggedIn);
        }
        if self.sessions.contains_key(&session_id) || self.refresh.contains_key(&refresh) {
            return Err(PersistError::conflict(
                std::path::PathBuf::from("<memory>"),
                "unique constraint",
            ));
        }
        let credential = crate::occupancy::hex_id(session_id.as_slice());
        let now_ms = now.saturating_mul(1000);
        match self.occupancy.acquire(
            &login,
            &credential,
            &credential,
            &crate::occupancy::stable_process_holder("auth"),
            now_ms,
            crate::occupancy::OCCUPANCY_IDLE.as_millis() as u64,
            crate::occupancy::OCCUPANCY_ABSOLUTE.as_millis() as u64,
        ) {
            crate::AcquireOccupancy::Refused(crate::OccupancyRefusal::AlreadyLoggedIn)
            | crate::AcquireOccupancy::Refused(crate::OccupancyRefusal::GameplayUnresolved) => {
                return Ok(OpenSessionOutcome::AlreadyLoggedIn);
            }
            crate::AcquireOccupancy::Refused(_) => {
                return Err(PersistError::storage("account occupancy was not granted"));
            }
            crate::AcquireOccupancy::Granted(grant) => {
                if grant.fresh {
                    self.occupancy.set_kind(
                        &login,
                        crate::occupancy::CredentialKind::PasswordSession,
                    );
                }
            }
        }
        let expires_at = now.saturating_add(SESSION_MAX_SECS);
        self.sessions.insert(
            session_id,
            MemorySession {
                account_id,
                expires_at,
                revoked: false,
            },
        );
        self.refresh.insert(
            refresh,
            MemoryRefresh {
                session_id,
                expires_at: refresh_expiry(now, expires_at),
                used: false,
            },
        );
        Ok(OpenSessionOutcome::Opened)
    }

    fn rotate_refresh(
        &mut self,
        old: RefreshHash,
        new: RefreshHash,
        now: u64,
    ) -> Result<RefreshOutcome, PersistError> {
        let Some(token) = self.refresh.get(&old).cloned() else {
            return Ok(RefreshOutcome::Invalid);
        };
        let Some(session) = self.sessions.get(&token.session_id).cloned() else {
            return Ok(RefreshOutcome::Invalid);
        };
        if token.used {
            let login = self
                .sessions
                .get(&token.session_id)
                .and_then(|session| self.accounts.get(&session.account_id))
                .map(|account| account.login.as_str().to_string());
            if let Some(session) = self.sessions.get_mut(&token.session_id) {
                session.revoked = true;
            }
            if let Some(login) = login {
                let credential = crate::occupancy::hex_id(token.session_id.as_slice());
                self.occupancy
                    .release_credential(&login, &credential, now.saturating_mul(1000));
            }
            return Ok(RefreshOutcome::Reused);
        }
        let Some(account) = self.accounts.get(&session.account_id) else {
            return Ok(RefreshOutcome::Invalid);
        };
        if session.revoked
            || account.disabled
            || session.expires_at <= now
            || token.expires_at <= now
        {
            return Ok(RefreshOutcome::Invalid);
        }
        let login = account.login.clone();
        if let Some(entry) = self.refresh.get_mut(&old) {
            entry.used = true;
        }
        self.refresh.insert(
            new,
            MemoryRefresh {
                session_id: token.session_id,
                expires_at: refresh_expiry(now, session.expires_at),
                used: false,
            },
        );
        Ok(RefreshOutcome::Rotated {
            account_id: session.account_id,
            login,
            session_id: token.session_id,
        })
    }

    fn revoke_by_refresh(&mut self, refresh: RefreshHash, now: u64) -> Result<bool, PersistError> {
        let Some(token) = self.refresh.get(&refresh) else {
            return Ok(false);
        };
        let session_id = token.session_id;
        let login = self
            .sessions
            .get(&session_id)
            .and_then(|session| self.accounts.get(&session.account_id))
            .map(|account| account.login.as_str().to_string());
        if let Some(session) = self.sessions.get_mut(&session_id) {
            session.revoked = true;
        }
        if let Some(login) = login {
            let credential = crate::occupancy::hex_id(session_id.as_slice());
            self.occupancy
                .release_credential(&login, &credential, now.saturating_mul(1000));
        }
        Ok(true)
    }

    fn admit_session_token(
        &mut self,
        request: &SessionTokenAdmission,
        now: u64,
    ) -> Result<TokenAdmission, PersistError> {
        let Some(account) = self.accounts.get(&request.account_id) else {
            return Ok(TokenAdmission::UnknownAccount);
        };
        if account.login != request.login {
            return Ok(TokenAdmission::UnknownAccount);
        }
        if account.disabled {
            return Ok(TokenAdmission::AccountDisabled);
        }
        match self.sessions.get(&request.session_id) {
            Some(session)
                if session.account_id == request.account_id
                    && !session.revoked
                    && session.expires_at > now => {}
            _ => return Ok(TokenAdmission::SessionInactive),
        }
        let credential = crate::occupancy::hex_id(request.session_id.as_slice());
        match self.occupancy.admits(
            request.login.as_str(),
            &credential,
            now.saturating_mul(1000),
        ) {
            crate::occupancy::OccupancyAdmit::Current => {}
            crate::occupancy::OccupancyAdmit::Absent
            | crate::occupancy::OccupancyAdmit::Rejected => {
                return Ok(TokenAdmission::SessionInactive);
            }
        }
        if self.consumed.contains_key(&request.token_id) {
            return Ok(TokenAdmission::Replayed);
        }
        self.consumed.insert(request.token_id, request.keep_until);
        self.consumed.retain(|_, keep_until| *keep_until >= now);
        Ok(TokenAdmission::Admitted)
    }
}

#[cfg(test)]
pub(crate) mod contract {
    //! One behaviour contract, run against memory here and against
    //! PostgreSQL in `postgres_tests`.
    use super::*;

    pub(crate) const NOW: u64 = 1_800_000_000;
    pub(crate) const POLICY: LoginLockPolicy = LoginLockPolicy {
        max_failures: 3,
        lock_secs: 900,
    };
    pub(crate) const HASH: &str = "$argon2id$v=19$m=19456,t=2,p=1$c2FsdHNhbHQ$aGFzaGhhc2g";

    pub(crate) fn login(name: &str) -> DevLogin {
        DevLogin::parse(name).unwrap()
    }

    fn admission(
        account_id: u64,
        name: &str,
        session: SessionId,
        token: u8,
    ) -> SessionTokenAdmission {
        SessionTokenAdmission {
            account_id,
            login: login(name),
            session_id: session,
            token_id: [token; 16],
            keep_until: NOW + 700,
        }
    }

    /// Registration, lockout counting, sessions, rotation, reuse, logout and
    /// token admission.
    pub(crate) fn run(store: &mut dyn AccountStore) {
        let ann = login("ann");
        let RegisterOutcome::Created { account_id } = store.register(&ann, HASH, NOW).unwrap()
        else {
            panic!("ann was not created");
        };
        assert_eq!(
            store.register(&ann, HASH, NOW).unwrap(),
            RegisterOutcome::LoginTaken
        );
        assert_eq!(
            store.register(&login("dev.probe"), HASH, NOW).unwrap(),
            RegisterOutcome::LoginTaken
        );
        let reserved = |store: &mut dyn AccountStore, at: u64| match store
            .begin_login(&login("ann"), POLICY, at)
            .unwrap()
        {
            LoginAttempt::Reserved {
                credentials,
                locks_until,
            } => {
                assert_eq!(credentials.account_id, account_id);
                assert_eq!(credentials.password_hash, HASH);
                assert!(!credentials.disabled);
                locks_until
            }
            other => panic!("ann was not reserved: {other:?}"),
        };
        assert_eq!(
            store.begin_login(&login("nobody"), POLICY, NOW).unwrap(),
            LoginAttempt::NoAccount
        );

        // Attempts are counted before the password check; the last allowed
        // one locks, and a locked account counts nothing.
        for _ in 1..POLICY.max_failures {
            assert_eq!(reserved(store, NOW), None);
        }
        assert_eq!(reserved(store, NOW), Some(NOW + POLICY.lock_secs));
        for at in [NOW, NOW + POLICY.lock_secs - 1] {
            assert_eq!(
                store.begin_login(&ann, POLICY, at).unwrap(),
                LoginAttempt::Locked {
                    until: NOW + POLICY.lock_secs
                }
            );
        }
        // The count starts again once the lock ends.
        let later = NOW + POLICY.lock_secs;
        for _ in 1..POLICY.max_failures {
            assert_eq!(reserved(store, later), None);
        }
        assert_eq!(reserved(store, later), Some(later + POLICY.lock_secs));
        // An operator unlock clears the lock and the count.
        assert!(store.unlock_login(&ann).unwrap());
        assert!(!store.unlock_login(&login("nobody")).unwrap());
        assert_eq!(reserved(store, later), None);

        // A successful login (open_session) clears the count and any lock.
        for _ in 2..POLICY.max_failures {
            assert_eq!(reserved(store, NOW), None);
        }
        assert!(reserved(store, NOW).is_some(), "locked again");
        let first: SessionId = [1; 16];
        store
            .open_session(account_id, first, [11; 32], NOW)
            .unwrap();
        for _ in 1..POLICY.max_failures {
            assert_eq!(reserved(store, NOW), None, "the login cleared the count");
        }
        assert!(reserved(store, NOW).is_some());
        assert!(store.unlock_login(&ann).unwrap());
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", first, 1), NOW)
                .unwrap(),
            TokenAdmission::Admitted
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", first, 1), NOW)
                .unwrap(),
            TokenAdmission::Replayed
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "mallory", first, 2), NOW)
                .unwrap(),
            TokenAdmission::UnknownAccount
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id + 1000, "ann", first, 2), NOW)
                .unwrap(),
            TokenAdmission::UnknownAccount
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", [9; 16], 2), NOW)
                .unwrap(),
            TokenAdmission::SessionInactive
        );

        // Rotation spends the old token; spending it again revokes the session.
        let rotated = store.rotate_refresh([11; 32], [12; 32], NOW + 60).unwrap();
        assert_eq!(
            rotated,
            RefreshOutcome::Rotated {
                account_id,
                login: ann.clone(),
                session_id: first
            }
        );
        assert_eq!(
            store.rotate_refresh([99; 32], [13; 32], NOW + 60).unwrap(),
            RefreshOutcome::Invalid
        );
        assert_eq!(
            store.rotate_refresh([11; 32], [13; 32], NOW + 61).unwrap(),
            RefreshOutcome::Reused
        );
        assert_eq!(
            store.rotate_refresh([12; 32], [14; 32], NOW + 62).unwrap(),
            RefreshOutcome::Invalid,
            "the reuse revoked the whole session"
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", first, 3), NOW + 62)
                .unwrap(),
            TokenAdmission::SessionInactive
        );

        // A second login does not evict the live session.
        let second: SessionId = [2; 16];
        assert_eq!(
            store
                .open_session(account_id, second, [21; 32], NOW + 100)
                .unwrap(),
            OpenSessionOutcome::Opened
        );
        let third: SessionId = [3; 16];
        // The second grant's frontend liveness is 45 seconds. These checks
        // stay inside that window. A 100-second gap is a dead occupancy.
        assert_eq!(
            store
                .open_session(account_id, third, [31; 32], NOW + 120)
                .unwrap(),
            OpenSessionOutcome::AlreadyLoggedIn
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", second, 4), NOW + 130)
                .unwrap(),
            TokenAdmission::Admitted
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", third, 5), NOW + 130)
                .unwrap(),
            TokenAdmission::SessionInactive
        );

        // Logout revokes; an unknown token reports false.
        assert!(store.revoke_by_refresh([21; 32], NOW + 300).unwrap());
        assert!(!store.revoke_by_refresh([77; 32], NOW + 300).unwrap());
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", third, 6), NOW + 300)
                .unwrap(),
            TokenAdmission::SessionInactive
        );
        // The rejected login did not replace the session that was logged out.
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", third, 7), NOW + 300)
                .unwrap(),
            TokenAdmission::SessionInactive
        );

        // Expiry: a refresh token past its time and a session past its limit.
        let fourth: SessionId = [4; 16];
        store
            .open_session(account_id, fourth, [41; 32], NOW + 400)
            .unwrap();
        assert_eq!(
            store
                .rotate_refresh([41; 32], [42; 32], NOW + 400 + REFRESH_TOKEN_TTL_SECS)
                .unwrap(),
            RefreshOutcome::Invalid
        );
        assert_eq!(
            store
                .admit_session_token(
                    &admission(account_id, "ann", fourth, 7),
                    NOW + 400 + SESSION_MAX_SECS
                )
                .unwrap(),
            TokenAdmission::SessionInactive
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_store_follows_the_account_contract() {
        contract::run(&mut MemoryAccounts::new());
    }

    #[test]
    fn memory_store_refuses_development_logins_and_disabled_accounts() {
        let mut store = MemoryAccounts::new();
        let dev = contract::login("dev.local");
        store.add_dev_login(&dev);
        assert_eq!(
            store.register(&dev, contract::HASH, contract::NOW).unwrap(),
            RegisterOutcome::LoginTaken
        );
        let bob = contract::login("bob");
        let RegisterOutcome::Created { account_id } =
            store.register(&bob, contract::HASH, contract::NOW).unwrap()
        else {
            panic!()
        };
        store
            .open_session(account_id, [5; 16], [55; 32], contract::NOW)
            .unwrap();
        store.set_disabled(account_id, true);
        let request = SessionTokenAdmission {
            account_id,
            login: bob,
            session_id: [5; 16],
            token_id: [1; 16],
            keep_until: contract::NOW + 10,
        };
        assert_eq!(
            store.admit_session_token(&request, contract::NOW).unwrap(),
            TokenAdmission::AccountDisabled
        );
        assert_eq!(
            store
                .rotate_refresh([55; 32], [56; 32], contract::NOW)
                .unwrap(),
            RefreshOutcome::Invalid
        );
    }

    #[test]
    fn unresolved_gameplay_blocks_a_new_account_grant() {
        let mut store = crate::memory::MemoryStore::new();
        let login = contract::login("bob");
        store.block_gameplay_occupancy(&login);
        let outcome = store
            .acquire_account_occupancy(&login, "attempt-0001", "credential01", "test", true, 1)
            .unwrap();
        assert!(matches!(
            outcome,
            crate::occupancy::AcquireOccupancy::Refused(
                crate::occupancy::OccupancyRefusal::GameplayUnresolved
            )
        ));
    }

    #[test]
    fn remembered_token_ids_are_pruned_after_they_cannot_verify() {
        let mut store = MemoryAccounts::new();
        let RegisterOutcome::Created { account_id } = store
            .register(&contract::login("carol"), contract::HASH, contract::NOW)
            .unwrap()
        else {
            panic!()
        };
        store
            .open_session(account_id, [6; 16], [66; 32], contract::NOW)
            .unwrap();
        for (index, now, keep_until) in [
            (1u8, contract::NOW, contract::NOW + 20),
            (2, contract::NOW + 30, contract::NOW + 40),
        ] {
            let request = SessionTokenAdmission {
                account_id,
                login: contract::login("carol"),
                session_id: [6; 16],
                token_id: [index; 16],
                keep_until,
            };
            assert_eq!(
                store.admit_session_token(&request, now).unwrap(),
                TokenAdmission::Admitted
            );
        }
        assert_eq!(store.consumed_token_count(), 1);
    }
}

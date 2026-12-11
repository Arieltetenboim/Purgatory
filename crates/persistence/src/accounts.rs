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

/// Consecutive failed logins that lock an account.
pub const MAX_FAILED_LOGINS: u32 = 5;
/// How long a lock lasts.
pub const LOCKOUT_SECS: u64 = 15 * 60;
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
    /// Locked while `now < locked_until`.
    pub locked_until: u64,
    pub disabled: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RegisterOutcome {
    Created {
        account_id: u64,
    },
    /// The login name already belongs to an account or a development login.
    LoginTaken,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailedLogin {
    /// Counted; this many consecutive failures so far.
    Counted { failures: u32 },
    /// This failure reached the limit; locked until this time.
    Locked { until: u64 },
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

    fn credentials(&mut self, login: &DevLogin)
    -> Result<Option<AccountCredentials>, PersistError>;

    /// Count one failed password check. Reaching [`MAX_FAILED_LOGINS`] locks
    /// the account for [`LOCKOUT_SECS`] and starts the count again.
    fn record_failed_login(
        &mut self,
        account_id: u64,
        now: u64,
    ) -> Result<FailedLogin, PersistError>;

    /// A successful login: clear the failure count, revoke the account's
    /// other live sessions (`superseded`), and store the new session with its
    /// first refresh token.
    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<(), PersistError>;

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

// ---------------------------------------------------------------- PostgreSQL

/// The auth service's own connection. Opens only an initialized deployment
/// whose migration history matches this binary, like the game server.
pub struct PostgresAccounts {
    client: Client,
}

impl PostgresAccounts {
    pub fn open(settings: &PostgresSettings) -> Result<Self, PersistError> {
        Ok(Self {
            client: crate::postgres::open_runtime_client(settings)?,
        })
    }

    pub(crate) fn from_client(client: &mut Client) -> PostgresAccountsRef<'_> {
        PostgresAccountsRef { client }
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
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .register(login, password_hash, now)
    }

    fn credentials(
        &mut self,
        login: &DevLogin,
    ) -> Result<Option<AccountCredentials>, PersistError> {
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .credentials(login)
    }

    fn record_failed_login(
        &mut self,
        account_id: u64,
        now: u64,
    ) -> Result<FailedLogin, PersistError> {
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .record_failed_login(account_id, now)
    }

    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<(), PersistError> {
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .open_session(account_id, session_id, refresh, now)
    }

    fn rotate_refresh(
        &mut self,
        old: RefreshHash,
        new: RefreshHash,
        now: u64,
    ) -> Result<RefreshOutcome, PersistError> {
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .rotate_refresh(old, new, now)
    }

    fn revoke_by_refresh(&mut self, refresh: RefreshHash, now: u64) -> Result<bool, PersistError> {
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .revoke_by_refresh(refresh, now)
    }

    fn admit_session_token(
        &mut self,
        request: &SessionTokenAdmission,
        now: u64,
    ) -> Result<TokenAdmission, PersistError> {
        PostgresAccountsRef {
            client: &mut self.client,
        }
        .admit_session_token(request, now)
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

    fn credentials(
        &mut self,
        login: &DevLogin,
    ) -> Result<Option<AccountCredentials>, PersistError> {
        let row = self
            .client
            .query_opt(
                "SELECT account_id, password_hash, locked_until, disabled
                 FROM accounts WHERE login = $1",
                &[&login.as_str()],
            )
            .map_err(map_sql)?;
        Ok(row.map(|row| AccountCredentials {
            account_id: secs_u64(row.get(0)),
            password_hash: row.get(1),
            locked_until: secs_u64(row.get(2)),
            disabled: row.get(3),
        }))
    }

    fn record_failed_login(
        &mut self,
        account_id: u64,
        now: u64,
    ) -> Result<FailedLogin, PersistError> {
        let id = secs_i64(account_id)?;
        let now = secs_i64(now)?;
        let max = i32::try_from(MAX_FAILED_LOGINS).unwrap_or(i32::MAX);
        let lock = secs_i64(LOCKOUT_SECS)?;
        let row = self
            .client
            .query_opt(
                "UPDATE accounts SET
                    failed_logins = CASE WHEN failed_logins + 1 >= $2::integer THEN 0
                                         ELSE failed_logins + 1 END,
                    locked_until = CASE WHEN failed_logins + 1 >= $2::integer
                                        THEN $3::bigint + $4::bigint
                                        ELSE locked_until END
                 WHERE account_id = $1
                 RETURNING failed_logins, locked_until",
                &[&id, &max, &now, &lock],
            )
            .map_err(map_sql)?
            .ok_or_else(|| PersistError::storage("account not found"))?;
        let failures: i32 = row.get(0);
        let locked_until = secs_u64(row.get(1));
        if failures == 0 && locked_until > secs_u64(now) {
            Ok(FailedLogin::Locked {
                until: locked_until,
            })
        } else {
            Ok(FailedLogin::Counted {
                failures: u32::try_from(failures).unwrap_or(0),
            })
        }
    }

    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<(), PersistError> {
        let id = secs_i64(account_id)?;
        let session_expires = now.saturating_add(SESSION_MAX_SECS);
        let refresh_expires = secs_i64(refresh_expiry(now, session_expires))?;
        let session_expires = secs_i64(session_expires)?;
        let now = secs_i64(now)?;
        in_transaction(self.client, |tx| {
            let updated = tx
                .execute(
                    "UPDATE accounts SET failed_logins = 0 WHERE account_id = $1",
                    &[&id],
                )
                .map_err(map_sql)?;
            if updated != 1 {
                return Err(PersistError::storage("account not found"));
            }
            tx.execute(
                "UPDATE account_sessions SET revoked_at = $2, revoke_reason = 'superseded'
                 WHERE account_id = $1 AND revoked_at IS NULL",
                &[&id, &now],
            )
            .map_err(map_sql)?;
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
            Ok(())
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

    fn credentials(
        &mut self,
        login: &DevLogin,
    ) -> Result<Option<AccountCredentials>, PersistError> {
        Ok(self.by_login.get(login.as_str()).and_then(|id| {
            self.accounts.get(id).map(|account| AccountCredentials {
                account_id: *id,
                password_hash: account.password_hash.clone(),
                locked_until: account.locked_until,
                disabled: account.disabled,
            })
        }))
    }

    fn record_failed_login(
        &mut self,
        account_id: u64,
        now: u64,
    ) -> Result<FailedLogin, PersistError> {
        let account = self
            .accounts
            .get_mut(&account_id)
            .ok_or_else(|| PersistError::storage("account not found"))?;
        account.failed_logins += 1;
        if account.failed_logins >= MAX_FAILED_LOGINS {
            account.failed_logins = 0;
            account.locked_until = now.saturating_add(LOCKOUT_SECS);
            return Ok(FailedLogin::Locked {
                until: account.locked_until,
            });
        }
        Ok(FailedLogin::Counted {
            failures: account.failed_logins,
        })
    }

    fn open_session(
        &mut self,
        account_id: u64,
        session_id: SessionId,
        refresh: RefreshHash,
        now: u64,
    ) -> Result<(), PersistError> {
        let account = self
            .accounts
            .get_mut(&account_id)
            .ok_or_else(|| PersistError::storage("account not found"))?;
        account.failed_logins = 0;
        for session in self.sessions.values_mut() {
            if session.account_id == account_id {
                session.revoked = true;
            }
        }
        if self.sessions.contains_key(&session_id) || self.refresh.contains_key(&refresh) {
            return Err(PersistError::conflict(
                std::path::PathBuf::from("<memory>"),
                "unique constraint",
            ));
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
        Ok(())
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
            if let Some(session) = self.sessions.get_mut(&token.session_id) {
                session.revoked = true;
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

    fn revoke_by_refresh(&mut self, refresh: RefreshHash, _now: u64) -> Result<bool, PersistError> {
        let Some(token) = self.refresh.get(&refresh) else {
            return Ok(false);
        };
        if let Some(session) = self.sessions.get_mut(&token.session_id) {
            session.revoked = true;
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
        let creds = store.credentials(&ann).unwrap().unwrap();
        assert_eq!(creds.account_id, account_id);
        assert_eq!(creds.password_hash, HASH);
        assert_eq!(creds.locked_until, 0);
        assert!(!creds.disabled);
        assert!(store.credentials(&login("nobody")).unwrap().is_none());

        for expected in 1..MAX_FAILED_LOGINS {
            assert_eq!(
                store.record_failed_login(account_id, NOW).unwrap(),
                FailedLogin::Counted { failures: expected }
            );
        }
        assert_eq!(
            store.record_failed_login(account_id, NOW).unwrap(),
            FailedLogin::Locked {
                until: NOW + LOCKOUT_SECS
            }
        );
        assert_eq!(
            store.credentials(&ann).unwrap().unwrap().locked_until,
            NOW + LOCKOUT_SECS
        );
        // The count starts again after a lock, and a login clears it.
        assert_eq!(
            store.record_failed_login(account_id, NOW).unwrap(),
            FailedLogin::Counted { failures: 1 }
        );

        let first: SessionId = [1; 16];
        store
            .open_session(account_id, first, [11; 32], NOW)
            .unwrap();
        assert_eq!(
            store.record_failed_login(account_id, NOW).unwrap(),
            FailedLogin::Counted { failures: 1 }
        );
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

        // A new login supersedes the previous session.
        let second: SessionId = [2; 16];
        store
            .open_session(account_id, second, [21; 32], NOW + 100)
            .unwrap();
        let third: SessionId = [3; 16];
        store
            .open_session(account_id, third, [31; 32], NOW + 200)
            .unwrap();
        assert_eq!(
            store.rotate_refresh([21; 32], [22; 32], NOW + 201).unwrap(),
            RefreshOutcome::Invalid
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", second, 4), NOW + 201)
                .unwrap(),
            TokenAdmission::SessionInactive
        );
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", third, 5), NOW + 201)
                .unwrap(),
            TokenAdmission::Admitted
        );

        // Logout revokes; an unknown token reports false.
        assert!(store.revoke_by_refresh([31; 32], NOW + 300).unwrap());
        assert!(!store.revoke_by_refresh([77; 32], NOW + 300).unwrap());
        assert_eq!(
            store
                .admit_session_token(&admission(account_id, "ann", third, 6), NOW + 300)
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
        for (index, now) in [(1u8, contract::NOW), (2, contract::NOW + 2000)] {
            let request = SessionTokenAdmission {
                account_id,
                login: contract::login("carol"),
                session_id: [6; 16],
                token_id: [index; 16],
                keep_until: now + 700,
            };
            assert_eq!(
                store.admit_session_token(&request, now).unwrap(),
                TokenAdmission::Admitted
            );
        }
        assert_eq!(store.consumed_token_count(), 1);
    }
}

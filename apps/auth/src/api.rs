//! HTTP API of the account service (ADR-0079).
//!
//! `POST /v1/register`, `POST /v1/login`, `POST /v1/refresh`,
//! `POST /v1/logout`, `GET /v1/channels`, `GET /healthz`. Bodies are JSON and
//! at most [`MAX_BODY_BYTES`]; the per-client rate limit runs before a body
//! is read, and a body must arrive within [`BODY_READ_TIMEOUT`].
//!
//! Login lockout has two layers, both counted *before* the password is
//! checked so concurrent attempts cannot exceed them:
//!
//! - per login name and client network ([`crate::limits::network_key`]),
//!   in memory, the same for every name: a single source can lock a name
//!   only for itself;
//! - per login name for everyone, at a higher count: on the account row for
//!   accounts ([`AccountStore::begin_login`], atomic in the database), in
//!   memory for names without an account.
//!
//! An attempt, from its first reservation on, runs as its own task: a client
//! that disconnects cannot leave the database counting a failure that the
//! in-memory layers have already released.
//!
//! Failed logins get one generic answer whether the name exists or not; a
//! locked name, account or not, gets `429 locked`.

use std::hash::Hash;
use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Extension, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use purgatory_auth_token::{
    SESSION_TOKEN_TTL_SECS, SessionClaims, SigningKey, hex, is_valid_audience,
};
use purgatory_common::DevLogin;
use purgatory_persistence::PersistError;
use purgatory_persistence::accounts::{
    AccountStore, LoginAttempt, LoginLockPolicy, REFRESH_TOKEN_TTL_SECS, RefreshHash,
    RefreshOutcome, RegisterOutcome, SessionId,
};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use crate::limits::{
    AttemptLock, CLIENT_LOCK, LOGIN_LIMIT, LockRule, NAME_LOCK, REFRESH_LIMIT, REGISTER_LIMIT,
    RateLimiter, Reservation, network_key,
};
use crate::password;

/// Largest request body.
pub const MAX_BODY_BYTES: usize = 4096;
/// A request body must be complete within this after its headers.
pub const BODY_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// How often expired limiter and lockout entries are dropped.
pub const SWEEP_INTERVAL: Duration = Duration::from_secs(30);
/// Refresh token text prefix.
pub const REFRESH_PREFIX: &str = "pgr1.";
/// Concurrent password hashes. Each uses 19 MiB and tens of milliseconds.
pub const HASHING_PERMITS: usize = 4;
/// A request that cannot start hashing within this long gets `503 busy`.
const HASHING_QUEUE_WAIT: Duration = Duration::from_secs(5);

/// Unix seconds. Tests replace it.
pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

/// The peer address of the connection, set per connection by the server.
#[derive(Clone, Copy, Debug)]
pub struct ClientIp(pub IpAddr);

/// A game channel the client may connect to after login.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChannelInfo {
    pub id: u32,
    pub name: String,
    /// `host:port` of the channel's QUIC endpoint.
    pub address: String,
    /// TLS server name the client verifies.
    pub server_name: String,
    /// Live load and state, when the list comes from the World Director.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub players: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capacity: Option<u32>,
    /// `up`, `full` or `down`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

impl ChannelInfo {
    /// A configured channel without live state.
    pub fn fixed(id: u32, name: &str, address: &str, server_name: &str) -> Self {
        Self {
            id,
            name: name.into(),
            address: address.into(),
            server_name: server_name.into(),
            players: None,
            capacity: None,
            status: None,
        }
    }
}

type CachedList = (std::time::Instant, Arc<Vec<ChannelInfo>>);

/// How long a Director channel list is reused. The configured fallback
/// list is cached as long after a failed or empty answer, so an unreachable
/// Director costs one request per interval, not one per login.
const CHANNEL_LIST_CACHE: Duration = Duration::from_secs(1);
/// At most one "World Director unavailable" warning per this interval.
const DIRECTOR_WARN_INTERVAL: Duration = Duration::from_secs(60);

/// Warning state of the Director link: when the last warning was logged
/// (kept across a recovery, so a link that flaps still warns at most once per
/// interval), whether the last answer was a failure, and how many failures
/// went unlogged since the last warning.
#[derive(Default)]
struct DirectorWarn {
    last: Option<std::time::Instant>,
    down: bool,
    suppressed: u64,
}

/// Where the channel list comes from (ADR-0082): the World Director's live
/// list, ordered for login placement, or the configured list
/// (`PURGATORY_AUTH_CHANNELS`) when no Director is set or it cannot be
/// reached.
#[derive(Clone)]
pub struct ChannelSource {
    fallback: Arc<Vec<ChannelInfo>>,
    director: Option<purgatory_world_link::DirectorClient>,
    cache: Arc<Mutex<Option<CachedList>>>,
    warn: Arc<Mutex<DirectorWarn>>,
}

impl ChannelSource {
    pub fn fixed(channels: Vec<ChannelInfo>) -> Self {
        Self {
            fallback: Arc::new(channels),
            director: None,
            cache: Arc::new(Mutex::new(None)),
            warn: Arc::new(Mutex::new(DirectorWarn::default())),
        }
    }

    pub fn with_director(
        channels: Vec<ChannelInfo>,
        director: purgatory_world_link::DirectorClient,
    ) -> Self {
        Self {
            director: Some(director),
            ..Self::fixed(channels)
        }
    }

    /// Current list. Live channels come first, least loaded first, so a
    /// client that takes the first entry is placed on the emptiest channel.
    pub async fn list(&self) -> Arc<Vec<ChannelInfo>> {
        let Some(director) = &self.director else {
            return Arc::clone(&self.fallback);
        };
        if let Some((at, list)) = self
            .cache
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .as_ref()
            && at.elapsed() < CHANNEL_LIST_CACHE
        {
            return Arc::clone(list);
        }
        let list = match director.channels().await {
            Ok(live) if !live.channels.is_empty() => {
                self.note_director_ok();
                Arc::new(placement_order(live.channels))
            }
            Ok(_) => {
                self.note_director_ok();
                Arc::clone(&self.fallback)
            }
            Err(err) => {
                self.note_director_failed(&err);
                Arc::clone(&self.fallback)
            }
        };
        *self.cache.lock().unwrap_or_else(|err| err.into_inner()) =
            Some((std::time::Instant::now(), Arc::clone(&list)));
        list
    }

    fn note_director_ok(&self) {
        let mut warn = self.warn.lock().unwrap_or_else(|err| err.into_inner());
        if std::mem::take(&mut warn.down) {
            // `last` and `suppressed` stay: the next failure is rate limited
            // from the last warning and reports what went unlogged since.
            tracing::info!(target: "purgatory_auth", "World Director reachable again");
        }
    }

    fn note_director_failed(&self, err: &purgatory_world_link::LinkError) {
        let mut warn = self.warn.lock().unwrap_or_else(|err| err.into_inner());
        warn.down = true;
        let due = warn
            .last
            .is_none_or(|at| at.elapsed() >= DIRECTOR_WARN_INTERVAL);
        if due {
            let suppressed = std::mem::take(&mut warn.suppressed);
            warn.last = Some(std::time::Instant::now());
            tracing::warn!(target: "purgatory_auth", %err, suppressed, "World Director unavailable; using the configured channel list");
        } else {
            warn.suppressed = warn.suppressed.saturating_add(1);
        }
    }
}

/// Up channels by load, then full ones, then down ones; ties by id.
pub fn placement_order(channels: Vec<purgatory_world_link::ChannelStatus>) -> Vec<ChannelInfo> {
    use purgatory_world_link::ChannelState;
    let mut channels = channels;
    let rank = |state: ChannelState| match state {
        ChannelState::Up => 0u8,
        ChannelState::Full => 1,
        ChannelState::Down => 2,
    };
    // Load as players per capacity, compared without floats.
    channels.sort_by(|a, b| {
        rank(a.status)
            .cmp(&rank(b.status))
            .then_with(|| {
                (u64::from(a.players) * u64::from(b.capacity.max(1)))
                    .cmp(&(u64::from(b.players) * u64::from(a.capacity.max(1))))
            })
            .then(a.id.cmp(&b.id))
    });
    channels
        .into_iter()
        .map(|c| ChannelInfo {
            id: c.id,
            name: c.name,
            address: c.address,
            server_name: c.server_name,
            players: Some(c.players),
            capacity: Some(c.capacity),
            status: Some(c.status.as_str().to_string()),
        })
        .collect()
}

/// Login lockout thresholds (see the module notes).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LockoutPolicy {
    /// Per login name and client network.
    pub client: LockRule,
    /// Per login name, all clients together.
    pub name: LockRule,
}

impl LockoutPolicy {
    pub const DEFAULT: Self = Self {
        client: CLIENT_LOCK,
        name: NAME_LOCK,
    };
}

/// A login name and the client network an attempt came from.
type ClientNameKey = (String, IpAddr);

struct Limits {
    login: RateLimiter,
    register: RateLimiter,
    refresh: RateLimiter,
    /// Every login name alike, account or not.
    clients: AttemptLock<ClientNameKey>,
    /// Names without an account; an account's count is on its row. Kept
    /// like the row keeps it (no idle reset), so both lock after the same
    /// failures.
    unknown_names: AttemptLock<String>,
}

impl Limits {
    fn new(policy: LockoutPolicy) -> Self {
        Self {
            login: RateLimiter::new(LOGIN_LIMIT),
            register: RateLimiter::new(REGISTER_LIMIT),
            refresh: RateLimiter::new(REFRESH_LIMIT),
            clients: AttemptLock::new(policy.client, Some(policy.client.lock_secs)),
            unknown_names: AttemptLock::new(policy.name, None),
        }
    }

    fn sweep(&mut self, now: u64) {
        self.login.sweep(now);
        self.register.sweep(now);
        self.refresh.sweep(now);
        self.clients.sweep(now);
        self.unknown_names.sweep(now);
    }
}

fn client_locks(limits: &mut Limits) -> &mut AttemptLock<ClientNameKey> {
    &mut limits.clients
}

fn unknown_name_locks(limits: &mut Limits) -> &mut AttemptLock<String> {
    &mut limits.unknown_names
}

/// A counted attempt in one in-memory lockout map. Dropped without being
/// settled (busy, store failure, a lock found in the other layer), it is
/// released: a password that was never checked does not count.
struct HeldAttempt<K: Clone + Eq + Hash> {
    limits: Arc<Mutex<Limits>>,
    map: fn(&mut Limits) -> &mut AttemptLock<K>,
    key: K,
    reservation: Reservation,
    settled: bool,
}

impl<K: Clone + Eq + Hash> HeldAttempt<K> {
    /// `Err(until)` while the key is locked.
    fn reserve(
        limits: &Arc<Mutex<Limits>>,
        map: fn(&mut Limits) -> &mut AttemptLock<K>,
        key: K,
        now: u64,
    ) -> Result<Self, u64> {
        let reservation = {
            let mut guard = limits.lock().unwrap_or_else(|err| err.into_inner());
            map(&mut guard).reserve(&key, now)?
        };
        Ok(Self {
            limits: Arc::clone(limits),
            map,
            key,
            reservation,
            settled: false,
        })
    }

    /// The password was wrong: the attempt stays counted. `Some(until)`
    /// when it was the one that locked the key.
    fn fail(mut self) -> Option<u64> {
        self.settled = true;
        self.reservation.locks_until
    }

    /// The password was right: the key's failures are forgotten.
    fn succeed(mut self) {
        self.settled = true;
        let mut guard = self.limits.lock().unwrap_or_else(|err| err.into_inner());
        (self.map)(&mut guard).succeed(&self.key);
    }
}

impl<K: Clone + Eq + Hash> Drop for HeldAttempt<K> {
    fn drop(&mut self) {
        if !self.settled {
            let mut guard = self.limits.lock().unwrap_or_else(|err| err.into_inner());
            (self.map)(&mut guard).release(&self.key, self.reservation);
        }
    }
}

/// Shared state of the service.
#[derive(Clone)]
pub struct AuthState {
    store: Arc<Mutex<Box<dyn AccountStore>>>,
    signer: Arc<SigningKey>,
    /// `aud` of every token: the deployment id this service serves.
    audience: Arc<str>,
    clock: Clock,
    hashing: Arc<Semaphore>,
    limits: Arc<Mutex<Limits>>,
    lockout: LockoutPolicy,
    dummy_hash: Arc<String>,
    channels: ChannelSource,
}

impl AuthState {
    /// `audience` is the deployment id (`PURGATORY_DEPLOYMENT_ID`) channel
    /// servers of this world verify tokens against.
    pub fn new(
        store: Box<dyn AccountStore>,
        signer: SigningKey,
        audience: &str,
        channels: ChannelSource,
        clock: Clock,
    ) -> Result<Self, String> {
        if !is_valid_audience(audience) {
            return Err(format!(
                "token audience {audience:?} is not a deployment id"
            ));
        }
        // Unknown names are checked against this, so they cost the same as
        // real accounts.
        let dummy_hash = password::hash("purgatory-dummy-password-for-timing")?;
        Ok(Self {
            store: Arc::new(Mutex::new(store)),
            signer: Arc::new(signer),
            audience: Arc::from(audience),
            clock,
            hashing: Arc::new(Semaphore::new(HASHING_PERMITS)),
            limits: Arc::new(Mutex::new(Limits::new(LockoutPolicy::DEFAULT))),
            lockout: LockoutPolicy::DEFAULT,
            dummy_hash: Arc::new(dummy_hash),
            channels,
        })
    }

    /// Other lockout thresholds (tests use small ones). Resets the in-memory
    /// lockout state.
    #[cfg(test)]
    #[must_use]
    pub fn with_lockout(mut self, policy: LockoutPolicy) -> Self {
        self.lockout = policy;
        self.limits = Arc::new(Mutex::new(Limits::new(policy)));
        self
    }

    /// Drop expired limiter and lockout entries.
    #[cfg(test)]
    pub fn sweep_limits(&self) {
        let now = self.now();
        self.limits().sweep(now);
    }

    /// Sweep every [`SWEEP_INTERVAL`] on the runtime, so no request ever
    /// scans a map.
    pub fn spawn_sweeper(&self) -> tokio::task::JoinHandle<()> {
        let limits = Arc::clone(&self.limits);
        let clock = Arc::clone(&self.clock);
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(SWEEP_INTERVAL);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                ticker.tick().await;
                let now = clock();
                limits
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .sweep(now);
            }
        })
    }

    fn now(&self) -> u64 {
        (self.clock)()
    }

    fn limits(&self) -> std::sync::MutexGuard<'_, Limits> {
        self.limits.lock().unwrap_or_else(|err| err.into_inner())
    }

    /// Run a store operation on a blocking thread.
    async fn with_store<T: Send + 'static>(
        &self,
        body: impl FnOnce(&mut dyn AccountStore) -> Result<T, PersistError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
            body(guard.as_mut())
        })
        .await
        .map_err(|_| ApiError::unavailable("account store task failed"))?
        .map_err(|err| {
            tracing::error!(target: "purgatory_auth", error = %err, "account store failed");
            ApiError::unavailable("account store failed")
        })
    }

    /// Hash or verify on a blocking thread behind the hashing semaphore.
    async fn hashing<T: Send + 'static>(
        &self,
        body: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let permit = self.hashing_permit().await?;
        Self::run_hashing(permit, body).await
    }

    /// One of the [`HASHING_PERMITS`] slots, or `503 busy` after
    /// [`HASHING_QUEUE_WAIT`].
    async fn hashing_permit(&self) -> Result<OwnedSemaphorePermit, ApiError> {
        tokio::time::timeout(
            HASHING_QUEUE_WAIT,
            Arc::clone(&self.hashing).acquire_owned(),
        )
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|_| ApiError::busy())
    }

    async fn run_hashing<T: Send + 'static>(
        permit: OwnedSemaphorePermit,
        body: impl FnOnce() -> T + Send + 'static,
    ) -> Result<T, ApiError> {
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            body()
        })
        .await
        .map_err(|_| ApiError::unavailable("hashing task failed"))?;
        Ok(result)
    }
}

/// Which per-client window a route counts against.
#[derive(Clone, Copy, Debug)]
enum Limited {
    Login,
    Register,
    Refresh,
}

/// The per-client rate limit, as a route layer: it runs before the handler
/// extracts (reads) the body, so a client over its limit is refused without
/// the server waiting for its body.
async fn rate_limit(
    State((state, kind)): State<(AuthState, Limited)>,
    request: Request,
    next: Next,
) -> Response {
    let Some(ClientIp(ip)) = request.extensions().get::<ClientIp>().copied() else {
        return ApiError::unavailable("no client address").into_response();
    };
    let now = state.now();
    let verdict = {
        let mut limits = state.limits();
        match kind {
            Limited::Login => limits.login.check(ip, now),
            Limited::Register => limits.register.check(ip, now),
            Limited::Refresh => limits.refresh.check(ip, now),
        }
    };
    match verdict {
        Ok(()) => next.run(request).await,
        Err(retry_after) => ApiError::rate_limited(retry_after).into_response(),
    }
}

/// The router. The server adds [`ClientIp`] per connection.
pub fn router(state: AuthState) -> Router {
    let limit = |kind: Limited| middleware::from_fn_with_state((state.clone(), kind), rate_limit);
    Router::new()
        .route(
            "/v1/register",
            post(register).route_layer(limit(Limited::Register)),
        )
        .route("/v1/login", post(login).route_layer(limit(Limited::Login)))
        .route(
            "/v1/refresh",
            post(refresh).route_layer(limit(Limited::Refresh)),
        )
        .route(
            "/v1/logout",
            post(logout).route_layer(limit(Limited::Refresh)),
        )
        .route("/v1/channels", get(channels))
        .route("/healthz", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

// ------------------------------------------------------------------ errors

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
    retry_after: Option<u64>,
}

impl ApiError {
    const fn new(status: StatusCode, code: &'static str) -> Self {
        Self {
            status,
            code,
            retry_after: None,
        }
    }

    fn bad_request(code: &'static str) -> Self {
        Self::new(StatusCode::BAD_REQUEST, code)
    }

    fn invalid_credentials() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "invalid_credentials")
    }

    fn rate_limited(retry_after: u64) -> Self {
        Self {
            retry_after: Some(retry_after),
            ..Self::new(StatusCode::TOO_MANY_REQUESTS, "rate_limited")
        }
    }

    fn locked(until: u64, now: u64) -> Self {
        Self {
            retry_after: Some(until.saturating_sub(now).max(1)),
            ..Self::new(StatusCode::TOO_MANY_REQUESTS, "locked")
        }
    }

    fn busy() -> Self {
        Self {
            retry_after: Some(1),
            ..Self::new(StatusCode::SERVICE_UNAVAILABLE, "busy")
        }
    }

    fn unavailable(_detail: &'static str) -> Self {
        Self::new(StatusCode::SERVICE_UNAVAILABLE, "unavailable")
    }
}

#[derive(Serialize)]
struct ErrorBody {
    error: &'static str,
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let mut response = (self.status, Json(ErrorBody { error: self.code })).into_response();
        if let Some(secs) = self.retry_after
            && let Ok(value) = HeaderValue::from_str(&secs.to_string())
        {
            response.headers_mut().insert(header::RETRY_AFTER, value);
        }
        response
            .headers_mut()
            .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
        response
    }
}

/// A JSON body that failed to parse answers `400 bad_request` without echoing it.
struct Body<T>(T);

impl<T, S> axum::extract::FromRequest<S> for Body<T>
where
    T: serde::de::DeserializeOwned,
    S: Send + Sync,
{
    type Rejection = ApiError;

    async fn from_request(req: axum::extract::Request, state: &S) -> Result<Self, Self::Rejection> {
        let read = tokio::time::timeout(BODY_READ_TIMEOUT, Json::<T>::from_request(req, state));
        let Ok(parsed) = read.await else {
            return Err(ApiError::new(StatusCode::REQUEST_TIMEOUT, "body_timeout"));
        };
        match parsed {
            Ok(Json(value)) => Ok(Self(value)),
            Err(rejection) => {
                if rejection.status() == StatusCode::PAYLOAD_TOO_LARGE {
                    Err(ApiError::new(
                        StatusCode::PAYLOAD_TOO_LARGE,
                        "body_too_large",
                    ))
                } else {
                    Err(ApiError::bad_request("bad_request"))
                }
            }
        }
    }
}

fn no_store<T: IntoResponse>(status: StatusCode, body: T) -> Response {
    let mut response = (status, body).into_response();
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

// ---------------------------------------------------------------- requests

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Credentials {
    username: String,
    password: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RefreshRequest {
    refresh_token: String,
}

#[derive(Serialize)]
struct RegisterResponse {
    account_id: u64,
    username: String,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct LoginResponse {
    pub account_id: u64,
    pub username: String,
    pub session_token: String,
    pub session_expires_in: u64,
    pub refresh_token: String,
    pub refresh_expires_in: u64,
    pub channels: Vec<ChannelInfo>,
}

#[derive(Serialize, Deserialize, Debug)]
pub struct RefreshResponse {
    pub session_token: String,
    pub session_expires_in: u64,
    pub refresh_token: String,
    pub refresh_expires_in: u64,
}

#[derive(Serialize)]
struct ChannelsResponse<'a> {
    channels: &'a [ChannelInfo],
}

// ---------------------------------------------------------------- helpers

fn random_bytes<const N: usize>() -> Result<[u8; N], ApiError> {
    let mut bytes = [0u8; N];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| ApiError::unavailable("random number generator failed"))?;
    Ok(bytes)
}

fn refresh_text(secret: &[u8; 32]) -> String {
    format!("{REFRESH_PREFIX}{}", URL_SAFE_NO_PAD.encode(secret))
}

fn refresh_hash_of_secret(secret: &[u8]) -> RefreshHash {
    let mut out = [0u8; 32];
    out.copy_from_slice(digest(&SHA256, secret).as_ref());
    out
}

/// Hash of a presented refresh token, or `None` when it is not one.
fn parse_refresh(text: &str) -> Option<RefreshHash> {
    let encoded = text.strip_prefix(REFRESH_PREFIX)?;
    if encoded.len() != 43 {
        return None;
    }
    let secret = URL_SAFE_NO_PAD.decode(encoded).ok()?;
    (secret.len() == 32).then(|| refresh_hash_of_secret(&secret))
}

/// Login names reserved for development and tooling.
fn reserved_name(login: &DevLogin) -> bool {
    login.as_str().starts_with("dev.")
}

fn session_token(
    state: &AuthState,
    account_id: u64,
    login: &DevLogin,
    session_id: &SessionId,
    now: u64,
) -> Result<String, ApiError> {
    let claims = SessionClaims::new(
        account_id,
        login.as_str(),
        &hex(session_id),
        &state.audience,
        now,
    )
    .map_err(|_| ApiError::unavailable("random number generator failed"))?;
    state
        .signer
        .sign_session(&claims)
        .map_err(|_| ApiError::unavailable("signing failed"))
}

// ---------------------------------------------------------------- handlers

async fn register(
    State(state): State<AuthState>,
    Body(request): Body<Credentials>,
) -> Result<Response, ApiError> {
    let now = state.now();
    let login = DevLogin::parse(&request.username)
        .ok()
        .filter(|login| !reserved_name(login))
        .ok_or_else(|| ApiError::bad_request("invalid_username"))?;
    password::check_policy(login.as_str(), &request.password)
        .map_err(|rejection| ApiError::bad_request(rejection.as_str()))?;
    let secret = request.password;
    let hash = state
        .hashing(move || password::hash(&secret))
        .await?
        .map_err(|_| ApiError::unavailable("hashing failed"))?;
    let name = login.clone();
    let outcome = state
        .with_store(move |store| store.register(&name, &hash, now))
        .await?;
    match outcome {
        RegisterOutcome::Created { account_id } => {
            // Its failures are counted on the account row from now on.
            state
                .limits()
                .unknown_names
                .forget(&login.as_str().to_string());
            tracing::info!(target: "purgatory_auth", account_id, "account registered");
            Ok(no_store(
                StatusCode::CREATED,
                Json(RegisterResponse {
                    account_id,
                    username: login.as_str().to_string(),
                }),
            ))
        }
        RegisterOutcome::LoginTaken => Err(ApiError::new(StatusCode::CONFLICT, "username_taken")),
    }
}

async fn login(
    State(state): State<AuthState>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    Body(request): Body<Credentials>,
) -> Result<Response, ApiError> {
    let now = state.now();
    let Ok(login) = DevLogin::parse(&request.username) else {
        return Err(ApiError::invalid_credentials());
    };
    if request.password.len() > password::MAX_PASSWORD_BYTES {
        return Err(ApiError::invalid_credentials());
    }
    // From the first reservation on, the attempt is its own task: a client
    // that disconnects drops this handler's future, and an attempt dropped
    // half-way would release its in-memory reservation while the database
    // already holds the failure it counted, so one source could trip the
    // name-wide lock without ever being locked itself. The task always runs
    // to its end; this handler only waits for the answer.
    tokio::spawn(login_attempt(state, ip, login, request.password, now))
        .await
        .map_err(|_| ApiError::unavailable("login task failed"))?
}

/// One validated login attempt, run to the end whatever becomes of the
/// request that started it (see [`login`]).
async fn login_attempt(
    state: AuthState,
    ip: IpAddr,
    login: DevLogin,
    candidate: String,
    now: u64,
) -> Result<Response, ApiError> {
    // 1. This name from this client network. Every name alike, so it
    //    answers the same whether an account exists.
    let network = network_key(ip);
    let client = HeldAttempt::reserve(
        &state.limits,
        client_locks,
        (login.as_str().to_string(), network),
        now,
    )
    .map_err(|until| ApiError::locked(until, now))?;
    // 2. A hashing slot. Timing out here counts nothing (`client` is released).
    let permit = state.hashing_permit().await?;
    // 3. This name from everyone: atomically on the account row, or in
    //    memory for a name without an account.
    let name = login.clone();
    let policy = LoginLockPolicy {
        max_failures: state.lockout.name.max_failures,
        lock_secs: state.lockout.name.lock_secs,
    };
    let attempt = state
        .with_store(move |store| store.begin_login(&name, policy, now))
        .await?;
    let (credentials, name_locks_until, unknown) = match attempt {
        LoginAttempt::Locked { until } => return Err(ApiError::locked(until, now)),
        LoginAttempt::Reserved {
            credentials,
            locks_until,
        } => (Some(credentials), locks_until, None),
        LoginAttempt::NoAccount => {
            let unknown = HeldAttempt::reserve(
                &state.limits,
                unknown_name_locks,
                login.as_str().to_string(),
                now,
            )
            .map_err(|until| ApiError::locked(until, now))?;
            (None, unknown.reservation.locks_until, Some(unknown))
        }
    };
    // Same work and the same answers for a name without an account.
    let stored = credentials.as_ref().map_or_else(
        || state.dummy_hash.as_ref().clone(),
        |credentials| credentials.password_hash.clone(),
    );
    let valid =
        AuthState::run_hashing(permit, move || password::verify(&candidate, &stored)).await?;
    let credentials = match credentials {
        Some(credentials) if valid => credentials,
        _ => {
            let client_locks_until = client.fail();
            if let Some(unknown) = unknown {
                unknown.fail();
            }
            if name_locks_until.is_some() {
                if let Some(credentials) = &credentials {
                    tracing::warn!(
                        target: "purgatory_auth",
                        account_id = credentials.account_id,
                        "account locked after failed logins"
                    );
                }
            } else if client_locks_until.is_some() {
                tracing::info!(target: "purgatory_auth", %network, "login name locked for one client network");
            }
            return match name_locks_until.max(client_locks_until) {
                Some(until) => Err(ApiError::locked(until, now)),
                None => Err(ApiError::invalid_credentials()),
            };
        }
    };
    client.succeed();
    let account_id = credentials.account_id;
    // The password was right, so the attempt `begin_login` counted must not
    // stay counted, whatever happens next: a disabled account answers 403,
    // and a failed `open_session` never reached its own clearing.
    let forget_attempt = |state: &AuthState| {
        let name = login.clone();
        let state = state.clone();
        async move {
            // Best effort: when the store is down this fails too.
            let _ = state
                .with_store(move |store| store.unlock_login(&name))
                .await;
        }
    };
    if credentials.disabled {
        forget_attempt(&state).await;
        return Err(ApiError::new(StatusCode::FORBIDDEN, "account_disabled"));
    }
    let session_id: SessionId = random_bytes()?;
    let secret: [u8; 32] = random_bytes()?;
    let refresh_hash = refresh_hash_of_secret(&secret);
    let opened = match state
        .with_store(move |store| store.open_session(account_id, session_id, refresh_hash, now))
        .await
    {
        Ok(opened) => opened,
        Err(err) => {
            forget_attempt(&state).await;
            return Err(err);
        }
    };
    if opened == purgatory_persistence::accounts::OpenSessionOutcome::AlreadyLoggedIn {
        forget_attempt(&state).await;
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_already_logged_in",
        ));
    }
    let token = session_token(&state, account_id, &login, &session_id, now)?;
    tracing::info!(target: "purgatory_auth", account_id, "login");
    Ok(no_store(
        StatusCode::OK,
        Json(LoginResponse {
            account_id,
            username: login.as_str().to_string(),
            session_token: token,
            session_expires_in: SESSION_TOKEN_TTL_SECS,
            refresh_token: refresh_text(&secret),
            refresh_expires_in: REFRESH_TOKEN_TTL_SECS,
            channels: state.channels.list().await.as_ref().clone(),
        }),
    ))
}

async fn refresh(
    State(state): State<AuthState>,
    Body(request): Body<RefreshRequest>,
) -> Result<Response, ApiError> {
    let now = state.now();
    let Some(old) = parse_refresh(&request.refresh_token) else {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_refresh"));
    };
    let secret: [u8; 32] = random_bytes()?;
    let new = refresh_hash_of_secret(&secret);
    let outcome = state
        .with_store(move |store| store.rotate_refresh(old, new, now))
        .await?;
    match outcome {
        RefreshOutcome::Rotated {
            account_id,
            login,
            session_id,
        } => {
            let token = session_token(&state, account_id, &login, &session_id, now)?;
            Ok(no_store(
                StatusCode::OK,
                Json(RefreshResponse {
                    session_token: token,
                    session_expires_in: SESSION_TOKEN_TTL_SECS,
                    refresh_token: refresh_text(&secret),
                    refresh_expires_in: REFRESH_TOKEN_TTL_SECS,
                }),
            ))
        }
        RefreshOutcome::Reused => {
            tracing::warn!(target: "purgatory_auth", "refresh token reused; session revoked");
            Err(ApiError::new(StatusCode::UNAUTHORIZED, "refresh_reused"))
        }
        RefreshOutcome::Invalid => Err(ApiError::new(StatusCode::UNAUTHORIZED, "invalid_refresh")),
    }
}

async fn logout(
    State(state): State<AuthState>,
    Body(request): Body<RefreshRequest>,
) -> Result<Response, ApiError> {
    let now = state.now();
    if let Some(hash) = parse_refresh(&request.refresh_token) {
        state
            .with_store(move |store| store.revoke_by_refresh(hash, now))
            .await?;
    }
    // The same answer for known and unknown tokens.
    Ok(no_store(StatusCode::NO_CONTENT, ()))
}

async fn channels(State(state): State<AuthState>) -> Response {
    let list = state.channels.list().await;
    no_store(StatusCode::OK, Json(ChannelsResponse { channels: &list }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limits;
    use axum::body::Body as AxumBody;
    use axum::http::Request;
    use purgatory_auth_token::{TokenError, VerifyingKeys};
    use purgatory_persistence::accounts::{MemoryAccounts, SessionTokenAdmission, TokenAdmission};
    use std::net::Ipv4Addr;
    use std::sync::atomic::{AtomicU64, Ordering};
    use tower::ServiceExt;

    const START: u64 = 1_800_000_000;
    const PASSWORD: &str = "correct horse battery";
    const AUDIENCE: &str = "test-world";
    /// Small name-wide threshold so tests that cross it stay quick.
    const SMALL_NAME_LOCK: LockoutPolicy = LockoutPolicy {
        client: CLIENT_LOCK,
        name: LockRule {
            max_failures: 8,
            lock_secs: 900,
        },
    };

    struct Harness {
        app: Router,
        state: AuthState,
        keys: VerifyingKeys,
        clock: Arc<AtomicU64>,
        next_ip: AtomicU64,
    }

    fn memory_store() -> Box<dyn AccountStore> {
        let mut store = MemoryAccounts::new();
        store.add_dev_login(&DevLogin::parse("devuser").unwrap());
        Box::new(store)
    }

    fn harness() -> Harness {
        harness_with(memory_store(), LockoutPolicy::DEFAULT)
    }

    fn harness_with(store: Box<dyn AccountStore>, lockout: LockoutPolicy) -> Harness {
        let pem = SigningKey::generate_pkcs8_pem().unwrap();
        let signer = SigningKey::from_pkcs8_pem("test", &pem).unwrap();
        let keys = VerifyingKeys::parse_list(&signer.public_entry(), AUDIENCE).unwrap();
        let clock = Arc::new(AtomicU64::new(START));
        let tick = Arc::clone(&clock);
        let state = AuthState::new(
            store,
            signer,
            AUDIENCE,
            ChannelSource::fixed(vec![ChannelInfo::fixed(
                1,
                "Channel 1",
                "127.0.0.1:5001",
                "localhost",
            )]),
            Arc::new(move || tick.load(Ordering::SeqCst)),
        )
        .unwrap()
        .with_lockout(lockout);
        Harness {
            app: router(state.clone()),
            state,
            keys,
            clock,
            next_ip: AtomicU64::new(1),
        }
    }

    impl Harness {
        fn advance(&self, secs: u64) {
            self.clock.fetch_add(secs, Ordering::SeqCst);
        }

        async fn call_from(
            &self,
            ip: [u8; 4],
            method: &str,
            path: &str,
            body: &str,
        ) -> (StatusCode, serde_json::Value, Option<String>) {
            let request = Request::builder()
                .method(method)
                .uri(path)
                .header(header::CONTENT_TYPE, "application/json")
                .body(AxumBody::from(body.to_string()))
                .unwrap();
            let response = self
                .app
                .clone()
                .layer(Extension(ClientIp(IpAddr::V4(Ipv4Addr::from(ip)))))
                .oneshot(request)
                .await
                .unwrap();
            let status = response.status();
            let retry = response
                .headers()
                .get(header::RETRY_AFTER)
                .map(|v| v.to_str().unwrap().to_string());
            let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
                .await
                .unwrap();
            let json = if bytes.is_empty() {
                serde_json::Value::Null
            } else {
                serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null)
            };
            (status, json, retry)
        }

        async fn call(
            &self,
            method: &str,
            path: &str,
            body: &str,
        ) -> (StatusCode, serde_json::Value) {
            let (status, json, _) = self.call_from([10, 0, 0, 1], method, path, body).await;
            (status, json)
        }

        /// Each call comes from a new client, so the registration limit
        /// does not interfere; [`Self::register_from`] picks the client.
        async fn register(&self, name: &str, password: &str) -> StatusCode {
            let n = self.next_ip.fetch_add(1, Ordering::SeqCst);
            self.register_from([10, 1, (n >> 8) as u8, n as u8], name, password)
                .await
        }

        async fn register_from(&self, ip: [u8; 4], name: &str, password: &str) -> StatusCode {
            let body = serde_json::json!({"username": name, "password": password}).to_string();
            self.call_from(ip, "POST", "/v1/register", &body).await.0
        }

        async fn login_from(
            &self,
            ip: [u8; 4],
            name: &str,
            password: &str,
        ) -> (StatusCode, serde_json::Value, Option<String>) {
            let body = serde_json::json!({"username": name, "password": password}).to_string();
            self.call_from(ip, "POST", "/v1/login", &body).await
        }

        async fn login(&self, name: &str, password: &str) -> (StatusCode, serde_json::Value) {
            let (status, json, _) = self.login_from([10, 0, 0, 1], name, password).await;
            (status, json)
        }

        fn admit(&self, token: &str) -> Result<TokenAdmission, TokenError> {
            let now = self.state.now();
            let claims = self.keys.verify_session(token.as_bytes(), now)?;
            let mut session_id = [0u8; 16];
            let mut token_id = [0u8; 16];
            for (out, text) in [(&mut session_id, &claims.sid), (&mut token_id, &claims.jti)] {
                for (index, byte) in out.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&text[index * 2..index * 2 + 2], 16).unwrap();
                }
            }
            let request = SessionTokenAdmission {
                account_id: claims.sub,
                login: DevLogin::parse(&claims.login).unwrap(),
                session_id,
                token_id,
                keep_until: claims.exp + 30,
            };
            // A plain thread: the PostgreSQL client must not block an async one.
            let store = Arc::clone(&self.state.store);
            let admitted = std::thread::spawn(move || {
                let mut store = store.lock().unwrap();
                store.admit_session_token(&request, now).unwrap()
            })
            .join()
            .unwrap();
            Ok(admitted)
        }
    }

    #[tokio::test]
    async fn register_then_login_issues_a_verifiable_token_and_the_channel_list() {
        let h = harness();
        assert_eq!(h.register("alice", PASSWORD).await, StatusCode::CREATED);
        let (status, body) = h.login("alice", PASSWORD).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let token = body["session_token"].as_str().unwrap();
        let claims = h.keys.verify_session(token.as_bytes(), START).unwrap();
        assert_eq!(claims.login, "alice");
        assert_eq!(claims.sub, body["account_id"].as_u64().unwrap());
        assert_eq!(body["session_expires_in"], SESSION_TOKEN_TTL_SECS);
        assert_eq!(body["channels"][0]["address"], "127.0.0.1:5001");
        assert!(
            body["refresh_token"]
                .as_str()
                .unwrap()
                .starts_with(REFRESH_PREFIX)
        );
        assert_eq!(h.admit(token), Ok(TokenAdmission::Admitted));
        let (status, body) = h.call("GET", "/v1/channels", "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(body["channels"][0]["server_name"], "localhost");
    }

    #[test]
    fn director_lists_put_the_emptiest_live_channel_first() {
        use purgatory_world_link::{ChannelState, ChannelStatus};
        let ch = |id, players, capacity, status| ChannelStatus {
            id,
            name: format!("Channel {id}"),
            address: format!("127.0.0.1:500{id}"),
            server_name: "localhost".into(),
            players,
            capacity,
            reserved: 0,
            generation: 0,
            status,
        };
        let ordered = placement_order(vec![
            ch(1, 50, 100, ChannelState::Up),
            ch(2, 0, 100, ChannelState::Down),
            ch(3, 10, 100, ChannelState::Up),
            ch(4, 100, 100, ChannelState::Full),
            ch(5, 10, 100, ChannelState::Up),
        ]);
        let ids: Vec<u32> = ordered.iter().map(|c| c.id).collect();
        assert_eq!(ids, [3, 5, 1, 4, 2]);
        assert_eq!(ordered[0].status.as_deref(), Some("up"));
        assert_eq!(ordered[0].players, Some(10));
        let fixed = serde_json::to_value(ChannelInfo::fixed(1, "a", "h:1", "s")).unwrap();
        assert!(
            fixed.get("status").is_none(),
            "fixed entries keep the old shape"
        );
    }

    #[tokio::test]
    async fn an_unreachable_director_falls_back_to_the_configured_list() {
        // Nothing listens on port 1 of loopback.
        let director = purgatory_world_link::DirectorClient::new("http://127.0.0.1:1", None)
            .unwrap()
            .with_timeout(Duration::from_millis(500));
        let source = ChannelSource::with_director(
            vec![ChannelInfo::fixed(
                1,
                "Channel 1",
                "127.0.0.1:5001",
                "localhost",
            )],
            director,
        );
        let list = source.list().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].address, "127.0.0.1:5001");
    }

    #[tokio::test]
    async fn a_failed_director_answer_is_cached_like_a_list() {
        // A listener that accepts and hangs up: every request fails fast.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let accepted = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let count = accepted.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                drop(socket);
            }
        });
        let director =
            purgatory_world_link::DirectorClient::new(&format!("http://127.0.0.1:{port}"), None)
                .unwrap()
                .with_timeout(Duration::from_millis(500));
        let source = ChannelSource::with_director(
            vec![ChannelInfo::fixed(
                1,
                "Channel 1",
                "127.0.0.1:5001",
                "localhost",
            )],
            director,
        );
        for _ in 0..5 {
            let list = source.list().await;
            assert_eq!(list[0].address, "127.0.0.1:5001");
        }
        assert_eq!(
            accepted.load(std::sync::atomic::Ordering::SeqCst),
            1,
            "the fallback is reused for the cache interval"
        );
        let warn = source.warn.lock().unwrap();
        assert!(warn.last.is_some(), "the failure was reported once");
        assert_eq!(warn.suppressed, 0, "later calls were served from the cache");
    }

    #[test]
    fn a_flapping_director_warns_at_most_once_per_interval() {
        let source = ChannelSource::fixed(Vec::new());
        let err = purgatory_world_link::LinkError::Unavailable("down".to_string());
        source.note_director_failed(&err);
        let first = {
            let warn = source.warn.lock().unwrap();
            assert!(warn.down);
            assert_eq!(warn.suppressed, 0);
            warn.last.expect("the first failure warns")
        };
        // Recovery keeps the time of the last warning, and clears the flag.
        source.note_director_ok();
        {
            let warn = source.warn.lock().unwrap();
            assert!(!warn.down);
            assert_eq!(warn.last, Some(first), "recovery must not reset the limit");
        }
        // The next failures, within the interval, are counted and not logged.
        source.note_director_failed(&err);
        source.note_director_ok();
        source.note_director_failed(&err);
        let warn = source.warn.lock().unwrap();
        assert!(warn.down);
        assert_eq!(
            warn.last,
            Some(first),
            "no second warning inside the interval"
        );
        assert_eq!(warn.suppressed, 2);
    }

    #[tokio::test]
    async fn registration_refuses_bad_names_weak_passwords_and_taken_names() {
        let h = harness();
        for name in [
            "",
            "a",
            "Alice",
            "has space",
            "dev.player",
            "dev.probe",
            &"x".repeat(33),
        ] {
            assert_eq!(
                h.register(name, PASSWORD).await,
                StatusCode::BAD_REQUEST,
                "{name}"
            );
        }
        let (status, body, _) = h
            .call_from(
                [10, 3, 0, 1],
                "POST",
                "/v1/register",
                r#"{"username":"bob","password":"short"}"#,
            )
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::BAD_REQUEST, Some("password_too_short"))
        );
        assert_eq!(h.register("bob", "bobbobbobbob").await, StatusCode::CREATED);
        assert_eq!(h.register("carol", "carol").await, StatusCode::BAD_REQUEST);
        assert_eq!(h.register("bob", PASSWORD).await, StatusCode::CONFLICT);
        assert_eq!(
            h.register("devuser", PASSWORD).await,
            StatusCode::CONFLICT,
            "a development login cannot be claimed"
        );
    }

    #[tokio::test]
    async fn bad_passwords_and_unknown_names_get_the_same_generic_answer() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        let wrong = h.login("alice", "wrong password!").await;
        let unknown = h.login("nobody", PASSWORD).await;
        let invalid = h.login("Not A Name", PASSWORD).await;
        let empty = h.login("alice", "").await;
        let huge = h.login("alice", &"p".repeat(200)).await;
        for (status, body) in [wrong, unknown, invalid, empty, huge] {
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            assert_eq!(body, serde_json::json!({"error": "invalid_credentials"}));
        }
    }

    #[tokio::test]
    async fn malformed_bodies_are_refused_without_echo() {
        let h = harness();
        let cases = [
            "",
            "not json",
            "{}",
            r#"{"username":"alice"}"#,
            r#"{"username":"alice","password":"x","admin":true}"#,
            r#"{"username":1,"password":2}"#,
            "[]",
        ];
        for body in cases {
            let (status, json) = h.call("POST", "/v1/login", body).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
            assert_eq!(json, serde_json::json!({"error": "bad_request"}));
        }
        let big = format!(
            r#"{{"username":"alice","password":"{}"}}"#,
            "x".repeat(MAX_BODY_BYTES)
        );
        let (status, _) = h.call("POST", "/v1/login", &big).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let (status, _) = h.call("GET", "/v1/login", "").await;
        assert_eq!(status, StatusCode::METHOD_NOT_ALLOWED);
        let (status, _) = h.call("POST", "/v1/admin", "{}").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    /// The first address of client network `n` (a /24 of its own).
    fn network(n: u8) -> [u8; 4] {
        [10, 50, n, 1]
    }

    #[tokio::test]
    async fn five_failures_lock_a_name_for_that_network_only_even_against_the_right_password() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        for attempt in 1..CLIENT_LOCK.max_failures {
            // Addresses inside one /24 are one network.
            let (status, _, _) = h
                .login_from([10, 0, 0, attempt as u8], "alice", "wrong password!")
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, body, retry) = h
            .login_from([10, 0, 0, 200], "alice", "wrong password!")
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("locked"))
        );
        assert_eq!(retry.as_deref(), Some("900"));
        let (status, body, _) = h.login_from([10, 0, 0, 1], "alice", PASSWORD).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("locked")),
            "the right password does not get through from the locked network"
        );
        // Review fix (Phase 2, lockout DoS): the owner, on another network,
        // is not locked out by someone else's failures.
        let (status, body, _) = h.login_from([10, 0, 9, 1], "alice", PASSWORD).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let refresh = body["refresh_token"].as_str().unwrap();
        let (status, _) = h
            .call(
                "POST",
                "/v1/logout",
                &serde_json::json!({"refresh_token": refresh}).to_string(),
            )
            .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        h.advance(CLIENT_LOCK.lock_secs);
        let (status, _, _) = h.login_from([10, 0, 0, 1], "alice", PASSWORD).await;
        assert_eq!(status, StatusCode::OK, "the lock ends");
    }

    #[tokio::test]
    async fn failures_from_many_networks_lock_the_name_for_everyone() {
        let h = harness_with(memory_store(), SMALL_NAME_LOCK);
        h.register("alice", PASSWORD).await;
        let limit = SMALL_NAME_LOCK.name.max_failures;
        for n in 1..limit {
            let (status, _, _) = h
                .login_from(network(n as u8), "alice", "wrong password!")
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED, "network {n}");
        }
        let (status, body, retry) = h
            .login_from(network(limit as u8), "alice", "wrong password!")
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("locked"))
        );
        assert_eq!(retry.as_deref(), Some("900"));
        let (status, _, _) = h.login_from(network(200), "alice", PASSWORD).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "locked everywhere");
        h.advance(SMALL_NAME_LOCK.name.lock_secs);
        let (status, _, _) = h.login_from(network(200), "alice", PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
    }

    #[tokio::test]
    async fn unknown_names_lock_like_accounts_so_lockout_does_not_reveal_accounts() {
        let h = harness_with(memory_store(), SMALL_NAME_LOCK);
        h.register("alice", PASSWORD).await;
        let mut real = Vec::new();
        let mut ghost = Vec::new();
        // One network: the per-network lock.
        for attempt in 0..CLIENT_LOCK.max_failures + 1 {
            let ip = [10, 0, 2, attempt as u8];
            let (s, b, r) = h.login_from(ip, "alice", "wrong password!").await;
            real.push((s, b, r));
            let (s, b, r) = h.login_from(ip, "ghost", "wrong password!").await;
            ghost.push((s, b, r));
        }
        // Many networks: the name-wide lock.
        for n in 0..SMALL_NAME_LOCK.name.max_failures + 1 {
            let ip = network(100 + n as u8);
            let (s, b, r) = h.login_from(ip, "alice", "wrong password!").await;
            real.push((s, b, r));
            let (s, b, r) = h.login_from(ip, "ghost", "wrong password!").await;
            ghost.push((s, b, r));
        }
        assert_eq!(real, ghost);
        assert!(
            real.iter()
                .any(|(status, _, _)| *status == StatusCode::TOO_MANY_REQUESTS)
        );
    }

    #[tokio::test]
    async fn an_unknown_name_lock_does_not_follow_the_name_into_a_new_account() {
        let h = harness_with(memory_store(), SMALL_NAME_LOCK);
        for n in 0..SMALL_NAME_LOCK.name.max_failures {
            h.login_from(network(n as u8), "newbie", "wrong password!")
                .await;
        }
        let (status, _, _) = h.login_from(network(250), "newbie", PASSWORD).await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS, "the name is locked");
        assert_eq!(h.register("newbie", PASSWORD).await, StatusCode::CREATED);
        let (status, body, _) = h.login_from(network(250), "newbie", PASSWORD).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "the account starts with its own (empty) count: {body}"
        );
    }

    /// Concurrent logins. Returns the status and error code of each.
    async fn concurrent_logins(
        h: &Arc<Harness>,
        ips: Vec<[u8; 4]>,
        name: &'static str,
        password: &'static str,
    ) -> Vec<(StatusCode, String)> {
        let tasks: Vec<_> = ips
            .into_iter()
            .map(|ip| {
                let h = Arc::clone(h);
                tokio::spawn(async move {
                    let (status, body, _) = h.login_from(ip, name, password).await;
                    (status, body["error"].as_str().unwrap_or("").to_string())
                })
            })
            .collect();
        let mut out = Vec::new();
        for task in tasks {
            out.push(task.await.unwrap());
        }
        out
    }

    fn count(results: &[(StatusCode, String)], status: StatusCode, code: &str) -> usize {
        results
            .iter()
            .filter(|(s, c)| *s == status && c == code)
            .count()
    }

    /// Review fix (Phase 2, S9): the lock used to be read before hashing and
    /// written after it, so attempts sent together all passed the read and
    /// each checked a password. Attempts are now counted first.
    async fn concurrent_attempts_check_at_most_the_lock_limits(h: Arc<Harness>) {
        let name_limit = h.state.lockout.name.max_failures as usize;
        let client_limit = CLIENT_LOCK.max_failures as usize;
        for name in ["alice", "ghost"] {
            // One network, 20 at once: 4 wrong answers, then locked.
            let one_network = concurrent_logins(
                &h,
                (0..20).map(|i| [10, 60, 0, i]).collect(),
                name,
                "wrong password!",
            )
            .await;
            assert_eq!(
                count(
                    &one_network,
                    StatusCode::UNAUTHORIZED,
                    "invalid_credentials"
                ),
                client_limit - 1,
                "{name}: {one_network:?}"
            );
            assert_eq!(
                count(&one_network, StatusCode::TOO_MANY_REQUESTS, "locked"),
                20 - (client_limit - 1),
                "{name}: {one_network:?}"
            );
            // Many networks at once: the name-wide limit holds. The network
            // above already used `client_limit` of its failures.
            let attempts = 3 * name_limit;
            let wrong = name_limit - client_limit - 1;
            let many = concurrent_logins(
                &h,
                (0..attempts).map(|n| network(n as u8)).collect(),
                name,
                "wrong password!",
            )
            .await;
            assert_eq!(
                count(&many, StatusCode::UNAUTHORIZED, "invalid_credentials"),
                wrong,
                "{name}: {many:?}"
            );
            assert_eq!(
                count(&many, StatusCode::TOO_MANY_REQUESTS, "locked"),
                attempts - wrong,
                "{name}: {many:?}"
            );
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_attempts_check_at_most_the_lock_limits_in_memory() {
        let h = Arc::new(harness_with(memory_store(), SMALL_NAME_LOCK));
        h.register("alice", PASSWORD).await;
        concurrent_attempts_check_at_most_the_lock_limits(h).await;
    }

    /// Review fix (Phase 2 re-review): a client that disconnects after the
    /// attempt was counted drops the handler future. The attempt must still
    /// finish, so its per-network count is kept like the database's.
    #[tokio::test]
    async fn a_client_that_disconnects_mid_login_does_not_release_its_counted_attempt() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        let ip = [10, 80, 0, 1];
        // Hold the store so the attempt waits inside `begin_login`.
        let store = Arc::clone(&h.state.store);
        let (held_tx, held_rx) = std::sync::mpsc::channel();
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let holder = std::thread::spawn(move || {
            let _guard = store.lock().unwrap();
            held_tx.send(()).unwrap();
            release_rx.recv().unwrap();
        });
        held_rx.recv().unwrap();
        let abandoned = tokio::time::timeout(
            Duration::from_millis(300),
            h.login_from(ip, "alice", "wrong password!"),
        )
        .await;
        assert!(abandoned.is_err(), "the attempt should still be waiting");
        // The handler future is gone; let the attempt go on without it.
        release_tx.send(()).unwrap();
        holder.join().unwrap();
        // The abandoned attempt is the first of the client's failures, so
        // three more are answered and the fifth is locked. Released, it
        // would have allowed four.
        for _ in 1..CLIENT_LOCK.max_failures - 1 {
            let (status, _, _) = h.login_from(ip, "alice", "wrong password!").await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, body, _) = h.login_from(ip, "alice", "wrong password!").await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("locked"))
        );
    }

    /// Review fix (Phase 2 re-review): a right password on a disabled
    /// account answers 403 and must not leave its counted attempt behind.
    #[tokio::test]
    async fn right_passwords_on_a_disabled_account_do_not_build_up_the_name_lock() {
        let mut store = MemoryAccounts::new();
        let hash = password::hash(PASSWORD).unwrap();
        let RegisterOutcome::Created { account_id } = store
            .register(&DevLogin::parse("dave").unwrap(), &hash, START)
            .unwrap()
        else {
            panic!("dave was not created");
        };
        store.set_disabled(account_id, true);
        let h = harness_with(Box::new(store), SMALL_NAME_LOCK);
        // Far more than the name-wide limit, each from a new network.
        for n in 0..3 * SMALL_NAME_LOCK.name.max_failures {
            let (status, body, _) = h.login_from(network(n as u8), "dave", PASSWORD).await;
            assert_eq!(
                (status, body["error"].as_str()),
                (StatusCode::FORBIDDEN, Some("account_disabled")),
                "attempt {n}"
            );
        }
    }

    #[tokio::test(start_paused = true)]
    async fn a_busy_hashing_queue_does_not_count_the_attempt() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        // Hold every hashing slot so the next login times out waiting.
        let mut held = Vec::new();
        for _ in 0..HASHING_PERMITS {
            held.push(h.state.hashing_permit().await.unwrap());
        }
        let started = tokio::time::Instant::now();
        let (status, body, _) = h
            .login_from([10, 70, 0, 1], "alice", "wrong password!")
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::SERVICE_UNAVAILABLE, Some("busy"))
        );
        assert!(started.elapsed() >= HASHING_QUEUE_WAIT);
        drop(held);
        // Five more wrong answers are needed to lock: the busy one was released.
        for _ in 1..CLIENT_LOCK.max_failures {
            let (status, _, _) = h
                .login_from([10, 70, 0, 1], "alice", "wrong password!")
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, _, _) = h
            .login_from([10, 70, 0, 1], "alice", "wrong password!")
            .await;
        assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn sweeping_keeps_live_locks() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        for _ in 0..CLIENT_LOCK.max_failures {
            h.login_from([10, 80, 0, 1], "alice", "wrong password!")
                .await;
        }
        h.state.sweep_limits();
        let (status, _, _) = h.login_from([10, 80, 0, 1], "alice", PASSWORD).await;
        assert_eq!(
            status,
            StatusCode::TOO_MANY_REQUESTS,
            "the sweep kept the lock"
        );
        h.advance(CLIENT_LOCK.lock_secs);
        h.state.sweep_limits();
        assert_eq!(h.state.limits().clients.len(), 0);
        let (status, _, _) = h.login_from([10, 80, 0, 1], "alice", PASSWORD).await;
        assert_eq!(status, StatusCode::OK);
    }

    /// A request body that never arrives.
    struct StalledBody;

    impl axum::body::HttpBody for StalledBody {
        type Data = axum::body::Bytes;
        type Error = std::convert::Infallible;

        fn poll_frame(
            self: std::pin::Pin<&mut Self>,
            _cx: &mut std::task::Context<'_>,
        ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
            std::task::Poll::Pending
        }
    }

    async fn call_stalled(h: &Harness, ip: [u8; 4], path: &str) -> (StatusCode, serde_json::Value) {
        let request = Request::builder()
            .method("POST")
            .uri(path)
            .header(header::CONTENT_TYPE, "application/json")
            .header(header::CONTENT_LENGTH, "64")
            .body(AxumBody::new(StalledBody))
            .unwrap();
        let response = h
            .app
            .clone()
            .layer(Extension(ClientIp(IpAddr::V4(Ipv4Addr::from(ip)))))
            .oneshot(request)
            .await
            .unwrap();
        let status = response.status();
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or_default())
    }

    #[tokio::test(start_paused = true)]
    async fn a_body_that_never_arrives_is_cut_off() {
        let h = harness();
        let (status, body) = call_stalled(&h, [10, 90, 0, 1], "/v1/login").await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::REQUEST_TIMEOUT, Some("body_timeout"))
        );
    }

    #[tokio::test]
    async fn the_rate_limit_answers_before_the_body_is_read() {
        let h = harness();
        let ip = [10, 91, 0, 1];
        for _ in 0..limits::REGISTER_LIMIT.limit {
            let (status, _, _) = h.call_from(ip, "POST", "/v1/register", "{}").await;
            assert_eq!(status, StatusCode::BAD_REQUEST);
        }
        // Over the limit with a body that never comes: refused at once, not
        // after the body timeout.
        let (status, body) =
            tokio::time::timeout(Duration::from_secs(2), call_stalled(&h, ip, "/v1/register"))
                .await
                .expect("answered without reading the body");
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited"))
        );
    }

    #[tokio::test]
    async fn a_client_over_the_login_rate_is_refused_with_retry_after() {
        let h = harness();
        for index in 0..limits::LOGIN_LIMIT.limit {
            let name = format!("nobody{index}");
            let (status, _, _) = h.login_from([10, 9, 9, 9], &name, PASSWORD).await;
            assert_ne!(status, StatusCode::TOO_MANY_REQUESTS);
        }
        let (status, body, retry) = h.login_from([10, 9, 9, 9], "nobody.at.all", PASSWORD).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("rate_limited"))
        );
        assert_eq!(retry.as_deref(), Some("60"));
        let (status, _, _) = h.login_from([10, 9, 9, 10], "nobody.else", PASSWORD).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "another client is not limited"
        );
        h.advance(60);
        let (status, _, _) = h.login_from([10, 9, 9, 9], "nobody.third", PASSWORD).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }

    #[tokio::test]
    async fn registration_is_rate_limited_per_client() {
        let h = harness();
        let ip = [10, 7, 7, 7];
        for index in 0..limits::REGISTER_LIMIT.limit {
            let name = format!("user{index}");
            assert_eq!(
                h.register_from(ip, &name, PASSWORD).await,
                StatusCode::CREATED
            );
        }
        assert_eq!(
            h.register_from(ip, "user99", PASSWORD).await,
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            h.register_from([10, 7, 7, 8], "user99", PASSWORD).await,
            StatusCode::CREATED
        );
    }

    #[tokio::test]
    async fn refresh_rotates_and_a_reused_refresh_token_revokes_the_session() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        let (_, login) = h.login("alice", PASSWORD).await;
        let first = login["refresh_token"].as_str().unwrap().to_string();
        let first_session = login["session_token"].as_str().unwrap().to_string();
        h.advance(500);
        let body = serde_json::json!({"refresh_token": first}).to_string();
        let (status, rotated) = h.call("POST", "/v1/refresh", &body).await;
        assert_eq!(status, StatusCode::OK, "{rotated}");
        let second = rotated["refresh_token"].as_str().unwrap().to_string();
        assert_ne!(second, first);
        let new_session = rotated["session_token"].as_str().unwrap().to_string();
        assert_eq!(h.admit(&new_session), Ok(TokenAdmission::Admitted));
        // The stolen first token comes back: the session dies.
        let (status, reused) = h.call("POST", "/v1/refresh", &body).await;
        assert_eq!(
            (status, reused["error"].as_str()),
            (StatusCode::UNAUTHORIZED, Some("refresh_reused"))
        );
        let next = serde_json::json!({"refresh_token": second}).to_string();
        let (status, _) = h.call("POST", "/v1/refresh", &next).await;
        assert_eq!(
            status,
            StatusCode::UNAUTHORIZED,
            "the legitimate holder is logged out too"
        );
        let (status, body) = h
            .call(
                "POST",
                "/v1/login",
                &serde_json::json!({"username":"alice","password":PASSWORD}).to_string(),
            )
            .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let _ = first_session;
        for garbage in [
            "",
            "pgr1.",
            "pgr1.short",
            "pgr2.AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
            &"x".repeat(2000),
        ] {
            let body = serde_json::json!({"refresh_token": garbage}).to_string();
            let (status, _) = h.call("POST", "/v1/refresh", &body).await;
            assert!(
                status == StatusCode::UNAUTHORIZED || status == StatusCode::PAYLOAD_TOO_LARGE,
                "{garbage}: {status}"
            );
        }
    }

    #[tokio::test]
    async fn session_tokens_expire_cannot_be_replayed_and_a_second_login_is_refused() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        let (_, first) = h.login("alice", PASSWORD).await;
        let token = first["session_token"].as_str().unwrap().to_string();
        assert_eq!(h.admit(&token), Ok(TokenAdmission::Admitted));
        assert_eq!(h.admit(&token), Ok(TokenAdmission::Replayed));
        // Tamper: flip one character of the claims.
        let mut tampered = token.clone().into_bytes();
        let index = tampered.len() / 2;
        tampered[index] = if tampered[index] == b'A' { b'B' } else { b'A' };
        assert!(h.admit(std::str::from_utf8(&tampered).unwrap()).is_err());
        let (status, denied) = h
            .call(
                "POST",
                "/v1/login",
                &serde_json::json!({"username":"alice","password":PASSWORD}).to_string(),
            )
            .await;
        assert_eq!(
            (status, denied["error"].as_str()),
            (StatusCode::CONFLICT, Some("account_already_logged_in"))
        );
        let old_refresh = serde_json::json!({"refresh_token": first["refresh_token"]}).to_string();
        let (status, _) = h.call("POST", "/v1/logout", &old_refresh).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, second) = h.login("alice", PASSWORD).await;
        let fresh = second["session_token"].as_str().unwrap().to_string();
        h.advance(SESSION_TOKEN_TTL_SECS + 31);
        assert_eq!(h.admit(&fresh), Err(TokenError::Expired));
    }

    #[tokio::test]
    async fn logout_revokes_and_answers_the_same_for_unknown_tokens() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        let (_, login) = h.login("alice", PASSWORD).await;
        let body = serde_json::json!({"refresh_token": login["refresh_token"]}).to_string();
        let (status, _) = h.call("POST", "/v1/logout", &body).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = h.call("POST", "/v1/refresh", &body).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let token = login["session_token"].as_str().unwrap();
        assert_eq!(h.admit(token), Ok(TokenAdmission::SessionInactive));
        let unknown = serde_json::json!({"refresh_token": refresh_text(&[7; 32])}).to_string();
        let (status, _) = h.call("POST", "/v1/logout", &unknown).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
    }

    #[tokio::test]
    async fn responses_are_not_cacheable_and_errors_do_not_echo_input() {
        let h = harness();
        let request = Request::builder()
            .method("POST")
            .uri("/v1/login")
            .header(header::CONTENT_TYPE, "application/json")
            .body(AxumBody::from(
                r#"{"username":"<script>","password":"secret-value-x"}"#,
            ))
            .unwrap();
        let response = h
            .app
            .clone()
            .layer(Extension(ClientIp(IpAddr::V4(Ipv4Addr::LOCALHOST))))
            .oneshot(request)
            .await
            .unwrap();
        assert_eq!(response.headers()[header::CACHE_CONTROL], "no-store");
        let bytes = axum::body::to_bytes(response.into_body(), 1 << 16)
            .await
            .unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !text.contains("script") && !text.contains("secret-value"),
            "{text}"
        );
    }

    #[test]
    fn refresh_tokens_parse_only_in_their_exact_form() {
        let text = refresh_text(&[1; 32]);
        assert_eq!(parse_refresh(&text), Some(refresh_hash_of_secret(&[1; 32])));
        assert_eq!(parse_refresh(&text[..text.len() - 1]), None);
        assert_eq!(parse_refresh(&format!("{text}A")), None);
        assert_eq!(parse_refresh(&text.replace("pgr1.", "pgr2.")), None);
        assert_eq!(parse_refresh(""), None);
    }

    /// The same abuse flow against PostgreSQL through the runtime connection
    /// the binary uses. Run with `PURGATORY_TEST_DATABASE_URL` and
    /// `--ignored --test-threads=1`. The synchronous client owns a runtime,
    /// so it is opened and dropped outside the async runtime, as in `main`.
    #[test]
    #[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
    fn postgres_backed_register_login_lockout_refresh_and_admission() {
        use purgatory_persistence::{PersistenceService, PostgresSettings, drop_test_schema};
        let url = std::env::var("PURGATORY_TEST_DATABASE_URL").expect(
            "PURGATORY_TEST_DATABASE_URL is unset, so this PostgreSQL test was not executed",
        );
        let schema = format!("p12a_auth_{}", std::process::id());
        let settings = PostgresSettings::for_tests(url, schema).unwrap();
        PersistenceService::bootstrap_postgresql(&settings).unwrap();
        let store = purgatory_persistence::accounts::PostgresAccounts::open(&settings).unwrap();
        let h = Arc::new(harness_with(Box::new(store), SMALL_NAME_LOCK));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.block_on(async {
                assert_eq!(h.register("alice", PASSWORD).await, StatusCode::CREATED);
                assert_eq!(h.register("alice", PASSWORD).await, StatusCode::CONFLICT);
                for attempt in 1..CLIENT_LOCK.max_failures {
                    let (status, _, _) = h
                        .login_from([10, 0, 0, attempt as u8], "alice", "wrong password!")
                        .await;
                    assert_eq!(status, StatusCode::UNAUTHORIZED);
                }
                let (_, body, _) = h
                    .login_from([10, 0, 0, 99], "alice", "wrong password!")
                    .await;
                assert_eq!(body["error"], "locked");
                let (status, body, _) = h.login_from([10, 0, 7, 1], "alice", PASSWORD).await;
                assert_eq!(
                    status,
                    StatusCode::OK,
                    "another network is not locked: {body}"
                );
                h.advance(CLIENT_LOCK.lock_secs);
                let (status, denied) = h.login("alice", PASSWORD).await;
                assert_eq!(
                    (status, denied["error"].as_str()),
                    (StatusCode::CONFLICT, Some("account_already_logged_in")),
                    "{denied}"
                );
                let old = serde_json::json!({"refresh_token": body["refresh_token"]}).to_string();
                let (status, _) = h.call("POST", "/v1/logout", &old).await;
                assert_eq!(status, StatusCode::NO_CONTENT);
                let (status, login) = h.login("alice", PASSWORD).await;
                assert_eq!(status, StatusCode::OK, "{login}");
                let token = login["session_token"].as_str().unwrap().to_string();
                assert_eq!(h.admit(&token), Ok(TokenAdmission::Admitted));
                assert_eq!(h.admit(&token), Ok(TokenAdmission::Replayed));
                let body = serde_json::json!({"refresh_token": login["refresh_token"]}).to_string();
                let (status, _) = h.call("POST", "/v1/refresh", &body).await;
                assert_eq!(status, StatusCode::OK);
                let (status, reused) = h.call("POST", "/v1/refresh", &body).await;
                assert_eq!(
                    (status, reused["error"].as_str()),
                    (StatusCode::UNAUTHORIZED, Some("refresh_reused"))
                );
                // The name-wide count lives on the account row here.
                h.advance(CLIENT_LOCK.lock_secs);
                concurrent_attempts_check_at_most_the_lock_limits(Arc::clone(&h)).await;
            });
        }));
        drop(runtime);
        drop(h);
        let _ = drop_test_schema(&settings);
        if let Err(panic) = outcome {
            std::panic::resume_unwind(panic);
        }
    }
}

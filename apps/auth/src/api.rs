//! HTTP API of the account service (ADR-0079).
//!
//! `POST /v1/register`, `POST /v1/login`, `POST /v1/refresh`,
//! `POST /v1/logout`, `GET /v1/channels`, `GET /healthz`. Bodies are JSON and
//! at most [`MAX_BODY_BYTES`]. Failed logins get one generic answer whether
//! the name exists or not; a locked name, account or not, gets `429 locked`.

use std::net::IpAddr;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{DefaultBodyLimit, Extension, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use purgatory_auth_token::{SESSION_TOKEN_TTL_SECS, SessionClaims, SigningKey, hex};
use purgatory_common::DevLogin;
use purgatory_persistence::PersistError;
use purgatory_persistence::accounts::{
    AccountStore, FailedLogin, LOCKOUT_SECS, MAX_FAILED_LOGINS, REFRESH_TOKEN_TTL_SECS,
    RefreshHash, RefreshOutcome, RegisterOutcome, SessionId,
};
use ring::digest::{SHA256, digest};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use tokio::sync::Semaphore;

use crate::limits::{LOGIN_LIMIT, NameLockout, REFRESH_LIMIT, REGISTER_LIMIT, RateLimiter};
use crate::password;

/// Largest request body.
pub const MAX_BODY_BYTES: usize = 4096;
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
}

struct Limits {
    login: RateLimiter,
    register: RateLimiter,
    refresh: RateLimiter,
    names: NameLockout,
}

/// Shared state of the service.
#[derive(Clone)]
pub struct AuthState {
    store: Arc<Mutex<Box<dyn AccountStore>>>,
    signer: Arc<SigningKey>,
    clock: Clock,
    hashing: Arc<Semaphore>,
    limits: Arc<Mutex<Limits>>,
    dummy_hash: Arc<String>,
    channels: Arc<Vec<ChannelInfo>>,
}

impl AuthState {
    pub fn new(
        store: Box<dyn AccountStore>,
        signer: SigningKey,
        channels: Vec<ChannelInfo>,
        clock: Clock,
    ) -> Result<Self, String> {
        // Unknown names are checked against this, so they cost the same as
        // real accounts.
        let dummy_hash = password::hash("purgatory-dummy-password-for-timing")?;
        Ok(Self {
            store: Arc::new(Mutex::new(store)),
            signer: Arc::new(signer),
            clock,
            hashing: Arc::new(Semaphore::new(HASHING_PERMITS)),
            limits: Arc::new(Mutex::new(Limits {
                login: RateLimiter::new(LOGIN_LIMIT),
                register: RateLimiter::new(REGISTER_LIMIT),
                refresh: RateLimiter::new(REFRESH_LIMIT),
                names: NameLockout::new(MAX_FAILED_LOGINS, LOCKOUT_SECS),
            })),
            dummy_hash: Arc::new(dummy_hash),
            channels: Arc::new(channels),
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
        let permit = tokio::time::timeout(
            HASHING_QUEUE_WAIT,
            Arc::clone(&self.hashing).acquire_owned(),
        )
        .await
        .map_err(|_| ApiError::busy())?
        .map_err(|_| ApiError::busy())?;
        let result = tokio::task::spawn_blocking(move || {
            let _permit = permit;
            body()
        })
        .await
        .map_err(|_| ApiError::unavailable("hashing task failed"))?;
        Ok(result)
    }
}

/// The router. The server adds [`ClientIp`] per connection.
pub fn router(state: AuthState) -> Router {
    Router::new()
        .route("/v1/register", post(register))
        .route("/v1/login", post(login))
        .route("/v1/refresh", post(refresh))
        .route("/v1/logout", post(logout))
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
        match Json::<T>::from_request(req, state).await {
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
    let claims = SessionClaims::new(account_id, login.as_str(), &hex(session_id), now)
        .map_err(|_| ApiError::unavailable("random number generator failed"))?;
    state
        .signer
        .sign_session(&claims)
        .map_err(|_| ApiError::unavailable("signing failed"))
}

// ---------------------------------------------------------------- handlers

async fn register(
    State(state): State<AuthState>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    Body(request): Body<Credentials>,
) -> Result<Response, ApiError> {
    let now = state.now();
    state
        .limits()
        .register
        .check(ip, now)
        .map_err(ApiError::rate_limited)?;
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
    state
        .limits()
        .login
        .check(ip, now)
        .map_err(ApiError::rate_limited)?;
    let Ok(login) = DevLogin::parse(&request.username) else {
        return Err(ApiError::invalid_credentials());
    };
    if request.password.len() > password::MAX_PASSWORD_BYTES {
        return Err(ApiError::invalid_credentials());
    }
    if let Some(until) = state.limits().names.locked_until(login.as_str(), now) {
        return Err(ApiError::locked(until, now));
    }
    let name = login.clone();
    let credentials = state
        .with_store(move |store| store.credentials(&name))
        .await?;
    let Some(credentials) = credentials else {
        // Same work and the same answers as a real account.
        let secret = request.password;
        let dummy = Arc::clone(&state.dummy_hash);
        state
            .hashing(move || password::verify(&secret, &dummy))
            .await?;
        if let Some(until) = state.limits().names.record_failure(login.as_str(), now) {
            return Err(ApiError::locked(until, now));
        }
        return Err(ApiError::invalid_credentials());
    };
    if credentials.locked_until > now {
        return Err(ApiError::locked(credentials.locked_until, now));
    }
    let secret = request.password;
    let stored = credentials.password_hash;
    let valid = state
        .hashing(move || password::verify(&secret, &stored))
        .await?;
    let account_id = credentials.account_id;
    if !valid {
        let outcome = state
            .with_store(move |store| store.record_failed_login(account_id, now))
            .await?;
        if let FailedLogin::Locked { until } = outcome {
            tracing::warn!(target: "purgatory_auth", account_id, "account locked after failed logins");
            return Err(ApiError::locked(until, now));
        }
        return Err(ApiError::invalid_credentials());
    }
    if credentials.disabled {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "account_disabled"));
    }
    let session_id: SessionId = random_bytes()?;
    let secret: [u8; 32] = random_bytes()?;
    let refresh_hash = refresh_hash_of_secret(&secret);
    state
        .with_store(move |store| store.open_session(account_id, session_id, refresh_hash, now))
        .await?;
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
            channels: state.channels.as_ref().clone(),
        }),
    ))
}

async fn refresh(
    State(state): State<AuthState>,
    Extension(ClientIp(ip)): Extension<ClientIp>,
    Body(request): Body<RefreshRequest>,
) -> Result<Response, ApiError> {
    let now = state.now();
    state
        .limits()
        .refresh
        .check(ip, now)
        .map_err(ApiError::rate_limited)?;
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
    Extension(ClientIp(ip)): Extension<ClientIp>,
    Body(request): Body<RefreshRequest>,
) -> Result<Response, ApiError> {
    let now = state.now();
    state
        .limits()
        .refresh
        .check(ip, now)
        .map_err(ApiError::rate_limited)?;
    if let Some(hash) = parse_refresh(&request.refresh_token) {
        state
            .with_store(move |store| store.revoke_by_refresh(hash, now))
            .await?;
    }
    // The same answer for known and unknown tokens.
    Ok(no_store(StatusCode::NO_CONTENT, ()))
}

async fn channels(State(state): State<AuthState>) -> Response {
    no_store(
        StatusCode::OK,
        Json(ChannelsResponse {
            channels: &state.channels,
        }),
    )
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

    struct Harness {
        app: Router,
        state: AuthState,
        keys: VerifyingKeys,
        clock: Arc<AtomicU64>,
        next_ip: AtomicU64,
    }

    fn harness() -> Harness {
        let mut store = MemoryAccounts::new();
        store.add_dev_login(&DevLogin::parse("devuser").unwrap());
        harness_with(Box::new(store))
    }

    fn harness_with(store: Box<dyn AccountStore>) -> Harness {
        let pem = SigningKey::generate_pkcs8_pem().unwrap();
        let signer = SigningKey::from_pkcs8_pem("test", &pem).unwrap();
        let keys = VerifyingKeys::parse_list(&signer.public_entry()).unwrap();
        let clock = Arc::new(AtomicU64::new(START));
        let tick = Arc::clone(&clock);
        let state = AuthState::new(
            store,
            signer,
            vec![ChannelInfo {
                id: 1,
                name: "Channel 1".into(),
                address: "127.0.0.1:5001".into(),
                server_name: "localhost".into(),
            }],
            Arc::new(move || tick.load(Ordering::SeqCst)),
        )
        .unwrap();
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

    #[tokio::test]
    async fn five_failures_lock_an_account_even_against_the_right_password() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        for attempt in 1..MAX_FAILED_LOGINS {
            let (status, _, _) = h
                .login_from([10, 0, 0, attempt as u8], "alice", "wrong password!")
                .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, body, retry) = h
            .login_from([10, 0, 1, 1], "alice", "wrong password!")
            .await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("locked"))
        );
        assert_eq!(retry.as_deref(), Some("900"));
        let (status, body) = h.login("alice", PASSWORD).await;
        assert_eq!(
            (status, body["error"].as_str()),
            (StatusCode::TOO_MANY_REQUESTS, Some("locked"))
        );
        h.advance(LOCKOUT_SECS);
        let (status, _) = h.login("alice", PASSWORD).await;
        assert_eq!(status, StatusCode::OK, "the lock ends");
    }

    #[tokio::test]
    async fn unknown_names_lock_like_accounts_so_lockout_does_not_reveal_accounts() {
        let h = harness();
        h.register("alice", PASSWORD).await;
        let mut real = Vec::new();
        let mut ghost = Vec::new();
        for attempt in 0..MAX_FAILED_LOGINS + 1 {
            let ip = [10, 0, 2, attempt as u8];
            let (s, b, r) = h.login_from(ip, "alice", "wrong password!").await;
            real.push((s, b, r.is_some()));
            let (s, b, r) = h.login_from(ip, "ghost", "wrong password!").await;
            ghost.push((s, b, r.is_some()));
        }
        assert_eq!(real, ghost);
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
    async fn session_tokens_expire_cannot_be_replayed_and_a_new_login_supersedes() {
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
        // A second login supersedes the first session.
        let (_, second) = h.login("alice", PASSWORD).await;
        let old_refresh = serde_json::json!({"refresh_token": first["refresh_token"]}).to_string();
        let (status, _) = h.call("POST", "/v1/refresh", &old_refresh).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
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
        let h = harness_with(Box::new(store));
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .unwrap();
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            runtime.block_on(async {
                assert_eq!(h.register("alice", PASSWORD).await, StatusCode::CREATED);
                assert_eq!(h.register("alice", PASSWORD).await, StatusCode::CONFLICT);
                for attempt in 1..MAX_FAILED_LOGINS {
                    let (status, _, _) = h
                        .login_from([10, 0, 0, attempt as u8], "alice", "wrong password!")
                        .await;
                    assert_eq!(status, StatusCode::UNAUTHORIZED);
                }
                let (_, body, _) = h
                    .login_from([10, 0, 1, 1], "alice", "wrong password!")
                    .await;
                assert_eq!(body["error"], "locked");
                h.advance(LOCKOUT_SECS);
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

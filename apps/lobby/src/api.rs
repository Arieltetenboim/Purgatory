//! Lobby HTTP API (ADR-0089). `LOBBY_API_VERSION` is not the gameplay protocol.
//!
//! | Route | Meaning |
//! |---|---|
//! | `GET /health` | process is up |
//! | `GET /ready` | accepting frontend sessions, even when every channel is full |
//! | `GET /v1/status` | session count, cap, and directory health |
//! | `POST /v1/sessions/{id}/enter` | ask the Director for one admission ticket |

use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::StatusCode;
use axum::http::Uri;
use axum::routing::{get, post};
use axum::{Json, Router};
use purgatory_auth_token::{
    AdmissionRequestClaims, AdmissionRequestGrant, SigningKey, VerifyingKeys,
};
use purgatory_world_link::{ChannelList, DirectorClient};
use serde::Deserialize;
use serde::Serialize;
use serde_json::{Value, json};

use crate::characters::{CharacterFrontend, FrontendError};
use crate::config::LobbyEndpoints;
use crate::sessions::{
    DirectoryBody, OpenError, SessionError, SessionKind, SessionTable, directory_body,
};
use purgatory_persistence::{CharacterFrontendCard, CreateCharacterRejection, PersistError};

/// Lobby HTTP contract. Independent of `PROTOCOL_VERSION`.
pub const LOBBY_API_VERSION: u32 = 2;
/// One shared Director read serves every session poll inside this window.
///
/// The next read after the window sees Empty, Unavailable, Full, and the
/// current population. Session locks are not held across that read.
pub const DIRECTORY_CACHE_TTL: Duration = Duration::from_secs(1);
const MAX_BODY_BYTES: usize = 4 * 1024;

/// How the public channel list looks to a frontend session.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DirectoryHealth {
    /// At least one registered channel, whatever its population.
    Ok,
    /// The Director answered with an empty registry.
    Empty,
    /// The Director is unset or did not answer. Not the same as [`Empty`].
    Unavailable,
}

/// Where `/v1/status` learns whether the registry can be read.
#[derive(Clone)]
pub enum DirectorySource {
    /// No Director URL. Not an empty world.
    Unavailable,
    /// Test double. Production uses [`Self::Http`].
    #[cfg(test)]
    Snapshot(DirectoryHealth),
    /// Public `GET /v1/channels`. No service token.
    Http(DirectorClient),
    /// Mutable registry for the frontend-session tests.
    #[cfg(test)]
    Scripted(Arc<ScriptedDirectory>),
}

#[cfg(test)]
#[derive(Default)]
pub struct ScriptedDirectory {
    pub list: std::sync::Mutex<Option<ChannelList>>,
    pub reads: std::sync::atomic::AtomicU32,
    /// When set, a read waits until `notify_waiters`. Used to overlap polls.
    pub hold: std::sync::Mutex<Option<Arc<tokio::sync::Notify>>>,
}

struct StoredDirectory {
    at: Instant,
    list: Option<ChannelList>,
}

struct DirectoryCache {
    stored: Option<StoredDirectory>,
    inflight: bool,
    generation: u64,
    updates: tokio::sync::watch::Sender<u64>,
}

#[cfg(test)]
type AdmissionOverride = Arc<
    std::sync::Mutex<
        Option<Result<purgatory_world_link::AdmissionGrant, (StatusCode, &'static str)>>,
    >,
>;

#[derive(Clone)]
pub struct LobbyState {
    session_cap: u32,
    endpoints: LobbyEndpoints,
    directory: DirectorySource,
    sessions: Arc<std::sync::Mutex<SessionTable>>,
    auth_keys: Option<VerifyingKeys>,
    signer: Option<Arc<SigningKey>>,
    audience: String,
    directory_cache: Arc<tokio::sync::Mutex<DirectoryCache>>,
    /// Test stand-in for the Director admission call.
    #[cfg(test)]
    admission_override: AdmissionOverride,
    characters: Option<CharacterFrontend>,
}

impl LobbyState {
    #[cfg(test)]
    pub fn new(session_cap: u32, directory: DirectorySource) -> Self {
        Self::assemble(
            session_cap,
            directory,
            LobbyEndpoints {
                bind: "127.0.0.1:7770".parse().expect("loopback bind"),
                public_endpoint: "127.0.0.1:7770".into(),
                director_url: None,
                tls_name: "127.0.0.1".into(),
            },
            None,
        )
    }

    pub fn assemble(
        session_cap: u32,
        directory: DirectorySource,
        endpoints: LobbyEndpoints,
        auth_keys: Option<VerifyingKeys>,
    ) -> Self {
        Self {
            session_cap,
            endpoints,
            directory,
            sessions: Arc::new(std::sync::Mutex::new(SessionTable::new(session_cap))),
            auth_keys,
            signer: None,
            audience: "local".into(),
            characters: {
                #[cfg(test)]
                {
                    Some(CharacterFrontend::spawn(
                        purgatory_persistence::PersistenceService::unit_fixture(),
                    ))
                }
                #[cfg(not(test))]
                {
                    None
                }
            },
            directory_cache: Arc::new(tokio::sync::Mutex::new(DirectoryCache {
                stored: None,
                inflight: false,
                generation: 0,
                updates: tokio::sync::watch::channel(0).0,
            })),
            #[cfg(test)]
            admission_override: Arc::new(std::sync::Mutex::new(None)),
        }
    }

    #[cfg(test)]
    pub fn set_signer(&mut self, key: SigningKey) {
        self.signer = Some(Arc::new(key));
    }

    #[cfg(test)]
    pub fn set_admission_override(
        &self,
        result: Result<purgatory_world_link::AdmissionGrant, (StatusCode, &'static str)>,
    ) {
        *self
            .admission_override
            .lock()
            .unwrap_or_else(|err| err.into_inner()) = Some(result);
    }

    /// Drop a cached directory so the next read observes the Director again.
    #[cfg(test)]
    pub async fn forget_directory_cache(&self) {
        self.directory_cache.lock().await.stored = None;
    }

    /// Drop in-memory frontend sessions after the listener stops.
    pub fn shutdown_sessions(&self) {
        let mut table = self.sessions.lock().unwrap_or_else(|err| err.into_inner());
        table.shutdown();
    }

    /// One process-wide sweep. Does not start a task per session.
    pub fn spawn_session_cleanup(&self) {
        let sessions = Arc::clone(&self.sessions);
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(crate::sessions::CLEANUP_INTERVAL);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tick.tick().await;
                let mut table = sessions.lock().unwrap_or_else(|err| err.into_inner());
                table.expire(purgatory_auth_token::unix_now());
            }
        });
    }

    pub fn from_config(config: &crate::config::LobbyConfig) -> Result<Self, String> {
        let directory = match &config.endpoints.director_url {
            Some(url) => DirectorySource::Http(DirectorClient::new(url, None)?),
            None => DirectorySource::Unavailable,
        };
        let auth_keys = match (&config.auth_public_keys, &config.deployment_id) {
            (Some(list), Some(audience)) => {
                Some(VerifyingKeys::parse_list(list, audience).map_err(|err| err.to_string())?)
            }
            _ => None,
        };
        let mut state = Self::assemble(
            config.session_cap,
            directory,
            config.endpoints.clone(),
            auth_keys,
        );
        state.characters = Some(CharacterFrontend::spawn_from_env());
        if let Some(audience) = &config.deployment_id {
            state.audience = audience.clone();
        }
        if let Some(file) = &config.signing_key_file {
            let pem = std::fs::read_to_string(file)
                .map_err(|err| format!("read {}: {err}", file.display()))?;
            let key = SigningKey::from_pkcs8_pem(&config.signing_key_id, &pem)
                .map_err(|err| err.to_string())?;
            state.signer = Some(Arc::new(key));
        }
        Ok(state)
    }

    #[cfg(test)]
    pub fn install_characters(&mut self, service: purgatory_persistence::PersistenceService) {
        self.characters = Some(CharacterFrontend::spawn(service));
    }

    #[must_use]
    pub fn session_count(&self) -> u32 {
        self.sessions
            .lock()
            .unwrap_or_else(|err| err.into_inner())
            .len()
    }

    async fn listed_channels(&self) -> Option<ChannelList> {
        loop {
            let follower = {
                let mut cache = self.directory_cache.lock().await;
                if let Some(stored) = &cache.stored
                    && stored.at.elapsed() < DIRECTORY_CACHE_TTL
                {
                    return stored.list.clone();
                }
                if cache.inflight {
                    Some(cache.updates.subscribe())
                } else {
                    cache.inflight = true;
                    None
                }
            };
            let Some(mut follower) = follower else {
                let list = self.fetch_directory().await;
                let mut cache = self.directory_cache.lock().await;
                cache.stored = Some(StoredDirectory {
                    at: Instant::now(),
                    list: list.clone(),
                });
                cache.inflight = false;
                cache.generation = cache.generation.wrapping_add(1);
                let _ = cache.updates.send(cache.generation);
                return list;
            };
            let seen = *follower.borrow();
            {
                let cache = self.directory_cache.lock().await;
                if let Some(stored) = &cache.stored
                    && stored.at.elapsed() < DIRECTORY_CACHE_TTL
                {
                    return stored.list.clone();
                }
                if cache.generation != seen {
                    continue;
                }
            }
            if follower.changed().await.is_err() {
                continue;
            }
        }
    }

    async fn fetch_directory(&self) -> Option<ChannelList> {
        match &self.directory {
            DirectorySource::Unavailable => None,
            #[cfg(test)]
            DirectorySource::Snapshot(DirectoryHealth::Unavailable) => None,
            #[cfg(test)]
            DirectorySource::Snapshot(DirectoryHealth::Empty) => Some(ChannelList::default()),
            #[cfg(test)]
            DirectorySource::Snapshot(DirectoryHealth::Ok) => Some(ChannelList::default()),
            #[cfg(test)]
            DirectorySource::Scripted(scripted) => {
                scripted
                    .reads
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let hold = scripted
                    .hold
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .clone();
                if let Some(hold) = hold {
                    hold.notified().await;
                }
                scripted
                    .list
                    .lock()
                    .unwrap_or_else(|err| err.into_inner())
                    .clone()
            }
            DirectorySource::Http(client) => client.channels().await.ok(),
        }
    }

    async fn directory_health(&self) -> DirectoryHealth {
        match &self.directory {
            #[cfg(test)]
            DirectorySource::Snapshot(health) => *health,
            _ => classify_list(self.listed_channels().await),
        }
    }
}

pub fn classify_list(list: Option<ChannelList>) -> DirectoryHealth {
    match list {
        None => DirectoryHealth::Unavailable,
        Some(list) if list.channels.is_empty() => DirectoryHealth::Empty,
        Some(_) => DirectoryHealth::Ok,
    }
}

pub fn router(state: LobbyState) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/ready", get(ready))
        .route("/v1/status", get(status))
        .route("/v1/sessions", post(open_session))
        .route("/v1/sessions/{id}", axum::routing::delete(close_session))
        .route(
            "/v1/sessions/{id}/liveness",
            axum::routing::post(session_liveness),
        )
        .route("/v1/sessions/{id}/directory", get(session_directory))
        .route("/v1/sessions/{id}/intent", post(set_intent))
        .route("/v1/sessions/{id}/enter", post(enter_world))
        .route("/v1/sessions/{id}/roster", get(session_roster))
        .route("/v1/sessions/{id}/characters", post(create_character))
        .route("/v1/sessions/{id}/reconnect", post(reconnect_session))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state)
}

async fn health() -> StatusCode {
    StatusCode::OK
}

async fn ready() -> Json<Value> {
    Json(json!({ "ready": true, "lobby_api": LOBBY_API_VERSION }))
}

async fn status(State(state): State<LobbyState>) -> Json<Value> {
    let directory = state.directory_health().await;
    Json(json!({
        "lobby_api": LOBBY_API_VERSION,
        "ready": true,
        "sessions": state.session_count(),
        "session_cap": state.session_cap,
        "character_storage": state
            .characters
            .as_ref()
            .map(CharacterFrontend::storage_label)
            .unwrap_or("unavailable"),
        "account_login": if state.auth_keys.is_some() { "configured" } else { "unconfigured" },
        "directory": directory,
        "bind": state.endpoints.bind.to_string(),
        "public_endpoint": state.endpoints.public_endpoint,
        "director_url": state.endpoints.director_url,
        "tls_name": state.endpoints.tls_name,
    }))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum OpenRequest {
    Dev {
        login: String,
        #[serde(default)]
        attempt: String,
    },
    Account {
        token: String,
        #[serde(default)]
        attempt: String,
    },
}

#[derive(Deserialize)]
struct IntentRequest {
    generation: u64,
    channel: u32,
}

fn dev_login_enabled() -> bool {
    cfg!(feature = "dev-login")
}

fn usable_attempt(attempt: &str) -> Result<String, ApiError> {
    if attempt.is_empty() {
        return purgatory_auth_token::random_id_hex()
            .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "session_cap"));
    }
    let ok = (8..=128).contains(&attempt.len())
        && attempt
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_');
    if ok {
        Ok(attempt.to_string())
    } else {
        Err(ApiError::new(StatusCode::BAD_REQUEST, "bad_login"))
    }
}

async fn open_session(
    State(state): State<LobbyState>,
    Json(body): Json<OpenRequest>,
) -> Result<Json<Value>, ApiError> {
    // Credentials are checked before any occupancy row is written.
    let (login, kind, account_id, auth_exp, attempt, dev_login) = match body {
        OpenRequest::Dev { login, attempt } => {
            if !dev_login_enabled() {
                return Err(ApiError::new(
                    StatusCode::FORBIDDEN,
                    "development_login_disabled",
                ));
            }
            let parsed = purgatory_common::DevLogin::parse(&login)
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "bad_login"))?;
            (
                parsed.as_str().to_string(),
                SessionKind::Dev,
                0,
                None,
                usable_attempt(&attempt)?,
                true,
            )
        }
        OpenRequest::Account { token, attempt } => {
            let Some(keys) = state.auth_keys.as_ref() else {
                return Err(ApiError::new(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "auth_unavailable",
                ));
            };
            let claims = keys
                .verify_session(token.as_bytes(), purgatory_auth_token::unix_now())
                .map_err(|err| ApiError::new(StatusCode::UNAUTHORIZED, err.as_str()))?;
            let attempt = if attempt.is_empty() {
                claims.sid.clone()
            } else {
                usable_attempt(&attempt)?
            };
            (
                claims.login,
                SessionKind::Account,
                claims.sub,
                Some(claims.exp),
                attempt,
                false,
            )
        }
    };
    let Some(characters) = state.characters.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
        ));
    };
    let credential = if dev_login {
        purgatory_auth_token::random_id_hex()
            .map_err(|_| ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "session_cap"))?
    } else {
        attempt.clone()
    };
    let grant = if dev_login {
        characters
            .acquire(login.clone(), attempt, credential, true)
            .await
            .map_err(frontend_error)?
    } else {
        characters
            .continue_account(login.clone(), attempt)
            .await
            .map_err(frontend_error)?
    };
    if crate::characters::remote_resume(&grant) {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_already_logged_in",
        ));
    }
    let generation = grant.generation;
    let created_here = crate::characters::rollback_new_grant(&grant);
    let credential_id = grant.credential_id;
    let mut opened = {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        table.install_granted(
            credential_id.clone(),
            generation,
            login.clone(),
            kind,
            account_id,
            auth_exp,
        )
    };
    // A new durable grant can meet a memory row left after the previous
    // occupancy expired. That row is no longer authority. Replace it. A
    // resumed grant is left untouched.
    if matches!(opened, Err(OpenError::AlreadyLoggedIn)) && created_here {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        table.retire_login(&login);
        opened = table.install_granted(
            credential_id,
            generation,
            login.clone(),
            kind,
            account_id,
            auth_exp,
        );
    }
    if opened.is_err() && created_here {
        let _ = characters.release(login, generation).await;
    }
    match opened {
        Ok(session) => Ok(Json(json!({
            "lobby_api": LOBBY_API_VERSION,
            "session_id": session.id,
            "generation": session.generation,
            "login": session.login,
            "kind": session.kind,
            "account_id": session.account_id,
        }))),
        Err(OpenError::Cap) => Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "session_cap",
        )),
        Err(OpenError::AlreadyLoggedIn) => Err(ApiError::new(
            StatusCode::CONFLICT,
            "account_already_logged_in",
        )),
        Err(OpenError::DevDisabled) => Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "development_login_disabled",
        )),
        Err(OpenError::BadLogin) => Err(ApiError::new(StatusCode::BAD_REQUEST, "bad_login")),
    }
}

async fn session_directory(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Json<DirectoryBody>, ApiError> {
    let generation = required_generation(uri.query())?;
    let generation = {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        // Directory reads are not meaningful activity and do not scan the table.
        let session = table
            .require_live(&id, generation, purgatory_auth_token::unix_now())
            .map_err(session_error)?;
        session.generation
    };
    // Fetch outside the session lock. A stale generation after the fetch is refused
    // and does not write the session.
    let listed = state.listed_channels().await;
    let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
    table
        .require_live(&id, generation, purgatory_auth_token::unix_now())
        .map_err(session_error)?;
    Ok(Json(directory_body(generation, listed)))
}

async fn set_intent(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    Json(body): Json<IntentRequest>,
) -> Result<Json<Value>, ApiError> {
    let login = live_login(&state, &id, body.generation)?;
    touch_occupancy(&state, &id, login, body.generation).await?;
    let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
    let session = table
        .set_intent(&id, body.generation, body.channel)
        .map_err(session_error)?;
    Ok(Json(json!({
        "session_id": session.id,
        "generation": session.generation,
        "intent_channel": session.intent_channel,
    })))
}

#[derive(Deserialize)]
struct EnterRequest {
    character_id: u64,
}

async fn enter_world(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    uri: Uri,
    Json(body): Json<EnterRequest>,
) -> Result<Json<Value>, ApiError> {
    let generation = required_generation(uri.query())?;
    if body.character_id == 0 {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "bad_character"));
    }
    let Some(signer) = state.signer.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "admission_unconfigured",
        ));
    };
    let (login, account_id, channel) = {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        let session = table
            .require_live(&id, generation, purgatory_auth_token::unix_now())
            .map_err(session_error)?;
        let channel = session
            .intent_channel
            .ok_or_else(|| ApiError::new(StatusCode::CONFLICT, "no_intent"))?;
        (session.login.clone(), session.account_id, channel)
    };
    let cards = ask_roster(&state, login.clone()).await?;
    if !cards
        .iter()
        .any(|card| card.character_id.raw() == body.character_id)
    {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "not_owned"));
    }
    let listed = state.listed_channels().await;
    let Some(row) = listed
        .as_ref()
        .and_then(|list| list.channels.iter().find(|row| row.id == channel))
    else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "directory_unavailable",
        ));
    };
    if row.generation == 0 || row.status != purgatory_world_link::ChannelState::Up {
        let code = match row.status {
            purgatory_world_link::ChannelState::Full => "channel_full",
            purgatory_world_link::ChannelState::Down => "channel_down",
            purgatory_world_link::ChannelState::Up => "stale_generation",
        };
        return Err(ApiError::new(StatusCode::CONFLICT, code));
    }
    let channel_generation = row.generation;
    let now = purgatory_auth_token::unix_now();
    {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        table
            .begin_admission(
                &id,
                generation,
                now,
                now.saturating_add(purgatory_auth_token::CHANNEL_TICKET_TTL_SECS),
            )
            .map_err(session_error)?;
    }
    let audience = signer_audience(&state);
    let request = match AdmissionRequestClaims::new(
        &AdmissionRequestGrant {
            account_id,
            login,
            session_id: id.clone(),
            character_id: body.character_id,
            channel,
            channel_generation,
        },
        &audience,
        now,
    ) {
        Ok(claims) => claims,
        Err(_) => {
            clear_admission(&state, &id);
            return Err(ApiError::new(StatusCode::BAD_REQUEST, "bad_request"));
        }
    };
    let statement = match signer.sign_admission_request(&request) {
        Ok(statement) => statement,
        Err(_) => {
            clear_admission(&state, &id);
            return Err(ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "admission_unconfigured",
            ));
        }
    };
    let grant = match request_admission(&state, &statement).await {
        Ok(grant) => grant,
        Err(err) => {
            clear_admission(&state, &id);
            return Err(err);
        }
    };
    Ok(Json(json!({
        "lobby_api": LOBBY_API_VERSION,
        "channel": grant.channel,
        "address": grant.address,
        "server_name": grant.server_name,
        "generation": grant.generation,
        "ticket": grant.ticket,
    })))
}

fn signer_audience(state: &LobbyState) -> String {
    state.audience.clone()
}

fn clear_admission(state: &LobbyState, id: &str) {
    let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
    table.clear_admission(id);
}

async fn request_admission(
    state: &LobbyState,
    statement: &str,
) -> Result<purgatory_world_link::AdmissionGrant, ApiError> {
    #[cfg(test)]
    if let Some(scripted) = state
        .admission_override
        .lock()
        .unwrap_or_else(|err| err.into_inner())
        .clone()
    {
        return scripted.map_err(|(status, code)| ApiError::new(status, code));
    }
    let DirectorySource::Http(client) = &state.directory else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "directory_unavailable",
        ));
    };
    client.request_admission(statement).await.map_err(|err| {
        use purgatory_world_link::LinkError;
        match err {
            LinkError::Rejected { status, code } => ApiError::new(
                StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY),
                static_director_code(&code),
            ),
            LinkError::Unavailable(_) => {
                ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "director_unavailable")
            }
        }
    })
}

fn static_director_code(code: &str) -> &'static str {
    match code {
        "channel_full" => "channel_full",
        "channel_down" => "channel_down",
        "unknown_channel" => "unknown_channel",
        "stale_generation" => "stale_generation",
        "lease_held" => "lease_held",
        "unauthorized" => "unauthorized",
        "bad_request" => "bad_request",
        "admission_unconfigured" => "admission_unconfigured",
        _ => "director_unavailable",
    }
}

async fn reconnect_session(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Json<Value>, ApiError> {
    let generation = required_generation(uri.query())?;
    let login = live_login(&state, &id, generation)?;
    let Some(characters) = state.characters.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
        ));
    };
    let Some(next) = characters
        .bump(login, generation)
        .await
        .map_err(frontend_error)?
    else {
        return Err(ApiError::new(StatusCode::CONFLICT, "stale_session"));
    };
    let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
    let session = table
        .note_generation(&id, generation, next)
        .map_err(session_error)?;
    Ok(Json(json!({
        "session_id": session.id,
        "generation": session.generation,
        "login": session.login,
    })))
}

async fn session_liveness(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Json<Value>, ApiError> {
    let generation = required_generation(uri.query())?;
    let login = {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        let session = table
            .note_liveness(&id, generation)
            .map_err(session_error)?;
        session.login.clone()
    };
    if let Some(characters) = state.characters.clone() {
        match characters
            .note_liveness(login, generation)
            .await
            .map_err(frontend_error)?
        {
            true => {}
            false => {
                let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
                table.retire(&id);
                return Err(ApiError::new(StatusCode::CONFLICT, "stale_session"));
            }
        }
    }
    Ok(Json(json!({
        "lobby_api": LOBBY_API_VERSION,
        "liveness": "ok",
    })))
}

async fn close_session(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<StatusCode, ApiError> {
    let generation = required_generation(uri.query())?;
    let login = live_login(&state, &id, generation)?;
    let Some(characters) = state.characters.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
        ));
    };
    // After Welcome the channel already holds occupancy. Retiring the browsing
    // session must not wait for that gameplay row to release. A browsing
    // logout still releases, because that occupancy is not in gameplay.
    match characters
        .release(login, generation)
        .await
        .map_err(frontend_error)?
    {
        purgatory_persistence::ReleaseOccupancy::Released
        | purgatory_persistence::ReleaseOccupancy::Stale
        | purgatory_persistence::ReleaseOccupancy::GameplayUnresolved => {}
    }
    let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
    table.close(&id, generation).map_err(session_error)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct CreateCharacterRequest {
    generation: u64,
    name: String,
}

async fn session_roster(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    uri: Uri,
) -> Result<Json<Value>, ApiError> {
    let generation = required_generation(uri.query())?;
    let login = live_login(&state, &id, generation)?;
    touch_occupancy(&state, &id, login.clone(), generation).await?;
    let cards = ask_roster(&state, login).await?;
    Ok(Json(roster_json(&cards)))
}

async fn create_character(
    State(state): State<LobbyState>,
    Path(id): Path<String>,
    Json(body): Json<CreateCharacterRequest>,
) -> Result<Json<Value>, ApiError> {
    let login = live_login(&state, &id, body.generation)?;
    touch_occupancy(&state, &id, login.clone(), body.generation).await?;
    let Some(characters) = state.characters.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
        ));
    };
    // Cancelling this handler drops the oneshot receiver. The character worker
    // treats that as a missed reply and keeps serving other sessions.
    match characters
        .create(login, body.name, Some(body.generation))
        .await
    {
        Ok(cards) => Ok(Json(roster_json(&cards))),
        Err(FrontendError::Committed { character_id }) => Ok(Json(json!({
            "lobby_api": LOBBY_API_VERSION,
            "committed_character_id": character_id,
            "error": "roster_refresh_failed",
        }))),
        Err(err) => Err(frontend_error(err)),
    }
}

async fn touch_occupancy(
    state: &LobbyState,
    id: &str,
    login: String,
    generation: u64,
) -> Result<(), ApiError> {
    let Some(characters) = state.characters.clone() else {
        return Ok(());
    };
    if characters
        .renew(login, generation)
        .await
        .map_err(frontend_error)?
    {
        Ok(())
    } else {
        let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
        table.retire(id);
        Err(ApiError::new(StatusCode::CONFLICT, "stale_session"))
    }
}

fn live_login(state: &LobbyState, id: &str, generation: u64) -> Result<String, ApiError> {
    let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
    let session = table
        .require_live(id, generation, purgatory_auth_token::unix_now())
        .map_err(session_error)?;
    Ok(session.login.clone())
}

async fn ask_roster(
    state: &LobbyState,
    login: String,
) -> Result<Vec<CharacterFrontendCard>, ApiError> {
    let Some(characters) = state.characters.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "storage_unavailable",
        ));
    };
    characters.roster(login).await.map_err(frontend_error)
}

fn roster_json(cards: &[CharacterFrontendCard]) -> Value {
    json!({
        "lobby_api": LOBBY_API_VERSION,
        "characters": cards.iter().map(|card| json!({
            "character_id": card.character_id.raw(),
            "display_name": card.display_name.as_str(),
            "roster_position": card.roster_position,
            "equipped": card.equipped.iter().map(|visual| json!({
                "slot": visual.slot.as_str(),
                "content_id": visual.content_id.raw().unwrap_or(0),
            })).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
    })
}

fn frontend_error(err: FrontendError) -> ApiError {
    match err {
        FrontendError::Busy => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "storage_busy"),
        FrontendError::Closed => ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "worker_closed"),
        FrontendError::OutcomeUnknown => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "outcome_unknown")
        }
        FrontendError::Committed { .. } => {
            ApiError::new(StatusCode::INTERNAL_SERVER_ERROR, "roster_refresh_failed")
        }
        FrontendError::Store(PersistError::CreateRejected(reason)) => match reason {
            CreateCharacterRejection::InvalidName(_) => {
                ApiError::new(StatusCode::BAD_REQUEST, "invalid_name")
            }
            CreateCharacterRejection::NameTaken => {
                ApiError::new(StatusCode::CONFLICT, "name_taken")
            }
            CreateCharacterRejection::RosterFull => {
                ApiError::new(StatusCode::CONFLICT, "roster_full")
            }
            CreateCharacterRejection::Unregistered => {
                ApiError::new(StatusCode::FORBIDDEN, "unregistered")
            }
        },
        FrontendError::AlreadyLoggedIn => {
            ApiError::new(StatusCode::CONFLICT, "account_already_logged_in")
        }
        FrontendError::NotContinuable => {
            ApiError::new(StatusCode::UNAUTHORIZED, "session_inactive")
        }
        FrontendError::Unregistered => ApiError::new(StatusCode::FORBIDDEN, "unregistered"),
        FrontendError::NotDevLogin => ApiError::new(StatusCode::FORBIDDEN, "not_development_login"),
        FrontendError::Stale => ApiError::new(StatusCode::CONFLICT, "stale_session"),
        FrontendError::Store(_) => {
            ApiError::new(StatusCode::SERVICE_UNAVAILABLE, "storage_unavailable")
        }
    }
}

fn required_generation(query: Option<&str>) -> Result<u64, ApiError> {
    let Some(raw) = query else {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "bad_generation"));
    };
    for pair in raw.split('&') {
        let Some((key, value)) = pair.split_once('=') else {
            continue;
        };
        if key == "generation" {
            return value
                .parse()
                .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "bad_generation"));
        }
    }
    Err(ApiError::new(StatusCode::BAD_REQUEST, "bad_generation"))
}

fn session_error(err: SessionError) -> ApiError {
    match err {
        SessionError::Missing => ApiError::new(StatusCode::NOT_FOUND, "unknown_session"),
        SessionError::Expired => ApiError::new(StatusCode::UNAUTHORIZED, "session_expired"),
        SessionError::Stale => ApiError::new(StatusCode::CONFLICT, "stale_session"),
        SessionError::BadChannel => ApiError::new(StatusCode::BAD_REQUEST, "bad_channel"),
        SessionError::AdmissionInFlight => {
            ApiError::new(StatusCode::CONFLICT, "admission_in_flight")
        }
    }
}

struct ApiError {
    status: StatusCode,
    error: &'static str,
}

impl ApiError {
    fn new(status: StatusCode, error: &'static str) -> Self {
        Self { status, error }
    }
}

impl axum::response::IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        let body = Json(json!({ "error": self.error }));
        (self.status, body).into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    async fn get_json(app: &Router, path: &str) -> (StatusCode, Value) {
        let response = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri(path)
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap()
        };
        (status, json)
    }

    #[test]
    fn empty_registry_is_not_an_outage() {
        assert_eq!(
            classify_list(Some(ChannelList::default())),
            DirectoryHealth::Empty
        );
        assert_eq!(classify_list(None), DirectoryHealth::Unavailable);
    }

    #[tokio::test]
    async fn health_stays_ready_when_the_directory_is_down() {
        let app = router(LobbyState::new(
            32,
            DirectorySource::Snapshot(DirectoryHealth::Unavailable),
        ));
        let (status, _) = get_json(&app, "/health").await;
        assert_eq!(status, StatusCode::OK);
        let (status, json) = get_json(&app, "/ready").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["ready"], true);
        let (status, json) = get_json(&app, "/v1/status").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["lobby_api"], LOBBY_API_VERSION);
        assert_eq!(json["sessions"], 0);
        assert_eq!(json["session_cap"], 32);
        assert_eq!(json["directory"], "unavailable");
        assert_eq!(json["ready"], true);
    }

    #[tokio::test]
    async fn a_full_world_does_not_change_lobby_readiness() {
        let app = router(LobbyState::new(
            8,
            DirectorySource::Snapshot(DirectoryHealth::Ok),
        ));
        let (_, json) = get_json(&app, "/v1/status").await;
        assert_eq!(json["directory"], "ok");
        assert_eq!(json["sessions"], 0);
        assert_eq!(json["ready"], true);
    }

    async fn send(
        app: &Router,
        method: &str,
        path: &str,
        body: Option<Value>,
    ) -> (StatusCode, Value) {
        let request = axum::http::Request::builder()
            .method(method)
            .uri(path)
            .header("content-type", "application/json");
        let request = if let Some(body) = body {
            request.body(Body::from(serde_json::to_vec(&body).unwrap()))
        } else {
            request.body(Body::empty())
        }
        .unwrap();
        let response = app.clone().oneshot(request).await.unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json = if bytes.is_empty() {
            Value::Null
        } else {
            serde_json::from_slice(&bytes).unwrap_or(Value::Null)
        };
        (status, json)
    }

    #[tokio::test]
    async fn browsing_uses_no_gameplay_slot_and_rejects_stale_sessions() {
        use purgatory_world_link::{ChannelState, ChannelStatus};
        use std::sync::atomic::Ordering;

        let scripted = Arc::new(ScriptedDirectory::default());
        {
            let mut list = scripted.list.lock().unwrap();
            *list = Some(ChannelList {
                channels: vec![
                    ChannelStatus {
                        id: 1,
                        name: "Channel 1".into(),
                        address: "203.0.113.1:5001".into(),
                        server_name: "channel-1.example".into(),
                        players: 1,
                        capacity: 1,
                        reserved: 0,
                        generation: 1,
                        status: ChannelState::Full,
                    },
                    ChannelStatus {
                        id: 7,
                        name: "Channel 7".into(),
                        address: "203.0.113.7:5011".into(),
                        server_name: "channel-7.example".into(),
                        players: 1,
                        capacity: 1,
                        reserved: 0,
                        generation: 1,
                        status: ChannelState::Full,
                    },
                ],
            });
        }
        let state = LobbyState::new(4, DirectorySource::Scripted(Arc::clone(&scripted)));
        let app = router(state.clone());
        let (status, first) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.one"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        let (status, second) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.two"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{second}");
        assert_ne!(first["session_id"], second["session_id"]);
        assert_eq!(state.session_count(), 2);
        let id = first["session_id"].as_str().unwrap();
        let generation = first["generation"].as_u64().unwrap();
        let (status, directory) = send(
            &app,
            "GET",
            &format!("/v1/sessions/{id}/directory?generation={generation}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{directory}");
        assert_eq!(directory["directory"], "ok");
        assert_eq!(directory["channels"][0]["address"], "203.0.113.1:5001");
        assert_eq!(directory["channels"][0]["server_name"], "channel-1.example");
        assert_eq!(directory["channels"][0]["status"], "full");
        assert_eq!(directory["channels"][1]["id"], 7);
        let (status, intent) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/intent"),
            Some(json!({"generation": generation, "channel": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{intent}");
        assert_eq!(intent["intent_channel"], 1);
        let players = scripted.list.lock().unwrap().as_ref().unwrap().channels[0].players;
        assert_eq!(players, 1, "browsing must not change channel population");
        for _ in 0..20 {
            let (status, _) = send(
                &app,
                "GET",
                &format!("/v1/sessions/{id}/directory?generation={generation}"),
                None,
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        assert_eq!(state.session_count(), 2);
        assert_eq!(
            scripted.reads.load(Ordering::Relaxed),
            1,
            "polls inside the directory window share one Director read"
        );

        {
            let mut list = scripted.list.lock().unwrap();
            list.as_mut().unwrap().channels[0].status = ChannelState::Down;
        }
        state.forget_directory_cache().await;
        let (status, directory) = send(
            &app,
            "GET",
            &format!("/v1/sessions/{id}/directory?generation={generation}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{directory}");
        assert_eq!(directory["channels"][0]["status"], "down");
        assert_eq!(
            state.session_count(),
            2,
            "a channel restart does not drop the lobby"
        );

        let (status, reconnected) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/reconnect?generation={generation}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{reconnected}");
        assert_eq!(reconnected["generation"], generation + 1);
        let (status, stale) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/intent"),
            Some(json!({"generation": generation, "channel": 7})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale}");
        assert_eq!(stale["error"], "stale_session");
        let (status, directory) = send(
            &app,
            "GET",
            &format!("/v1/sessions/{id}/directory?generation={}", generation + 1),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{directory}");
        assert_eq!(directory["generation"], generation + 1);

        {
            let mut list = scripted.list.lock().unwrap();
            *list = None;
        }
        state.forget_directory_cache().await;
        let (status, directory) = send(
            &app,
            "GET",
            &format!("/v1/sessions/{id}/directory?generation={}", generation + 1),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{directory}");
        assert_eq!(directory["directory"], "unavailable");
        assert!(directory["channels"].as_array().unwrap().is_empty());
        assert_eq!(state.session_count(), 2);

        let (status, _) = send(
            &app,
            "DELETE",
            &format!("/v1/sessions/{id}?generation={}", generation + 1),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(state.session_count(), 1);
    }

    #[tokio::test]
    async fn overlapping_directory_polls_share_one_director_read() {
        use std::sync::atomic::Ordering;

        let scripted = Arc::new(ScriptedDirectory::default());
        *scripted.list.lock().unwrap() = Some(ChannelList::default());
        let hold = Arc::new(tokio::sync::Notify::new());
        *scripted.hold.lock().unwrap() = Some(Arc::clone(&hold));
        let state = LobbyState::new(4, DirectorySource::Scripted(Arc::clone(&scripted)));
        let app = router(state);
        let (status, opened) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.one"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let path = format!(
            "/v1/sessions/{}/directory?generation={}",
            opened["session_id"].as_str().unwrap(),
            opened["generation"].as_u64().unwrap()
        );
        let left = app.clone();
        let right = app.clone();
        let left_path = path.clone();
        let first = tokio::spawn(async move { send(&left, "GET", &left_path, None).await });
        let second = tokio::spawn(async move { send(&right, "GET", &path, None).await });
        for _ in 0..100 {
            if scripted.reads.load(Ordering::Relaxed) >= 1 {
                break;
            }
            tokio::task::yield_now().await;
        }
        tokio::task::yield_now().await;
        assert_eq!(scripted.reads.load(Ordering::Relaxed), 1);
        hold.notify_waiters();
        let (status_a, body_a) = first.await.unwrap();
        let (status_b, body_b) = second.await.unwrap();
        assert_eq!(status_a, StatusCode::OK, "{body_a}");
        assert_eq!(status_b, StatusCode::OK, "{body_b}");
        assert_eq!(body_a["directory"], "empty");
        assert_eq!(body_b["directory"], "empty");
        assert_eq!(scripted.reads.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn one_account_token_cannot_open_a_second_session() {
        use purgatory_auth_token::{SessionClaims, SigningKey, unix_now};

        let signing =
            SigningKey::from_pkcs8_pem("dev", &SigningKey::generate_pkcs8_pem().unwrap()).unwrap();
        let sid = purgatory_auth_token::random_id_hex().unwrap();
        let claims = SessionClaims::new(7, "acct.one", &sid, "local", unix_now()).unwrap();
        let token = signing.sign_session(&claims).unwrap();
        let keys = VerifyingKeys::parse_list(&signing.public_entry(), "local").unwrap();
        let mut state = LobbyState::assemble(
            2,
            DirectorySource::Unavailable,
            crate::config::LobbyEndpoints {
                bind: "127.0.0.1:7770".parse().unwrap(),
                public_endpoint: "127.0.0.1:7770".into(),
                director_url: None,
                tls_name: "127.0.0.1".into(),
            },
            Some(keys),
        );
        let mut planted = purgatory_persistence::PersistenceService::unit_fixture();
        let login = purgatory_common::DevLogin::parse("acct.one").unwrap();
        planted.provision_dev_user(&login).unwrap();
        planted.fixture_password_account(&login).unwrap();
        let planted_grant = planted
            .acquire_account_occupancy(&login, &sid, &sid, "auth:planted", false)
            .unwrap();
        assert!(matches!(
            planted_grant,
            purgatory_persistence::AcquireOccupancy::Granted(ref grant) if !grant.resumed
        ));
        state.install_characters(planted);
        let app = router(state.clone());
        let (status, first) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"account","token": token})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{first}");
        assert_eq!(first["kind"], "account");
        assert_eq!(first["account_id"], 7);
        let (status, second) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"account","token": token, "attempt": "other-attempt-01"})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{second}");
        assert_eq!(second["error"], "account_already_logged_in");
        let (status, resumed) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"account","token": token})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{resumed}");
        assert_eq!(first["session_id"], resumed["session_id"]);
        let (status, other) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.third"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{other}");
        let (status, capped) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.fourth"})),
        )
        .await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{capped}");
        assert_eq!(capped["error"], "session_cap");
        let (status, rejected) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"account","token":"not-a-token"})),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{rejected}");
        assert_eq!(state.session_count(), 2);
    }

    #[tokio::test]
    async fn roster_follows_the_authenticated_account_and_storage_failure_is_not_empty() {
        use purgatory_common::{ContentId, DevLogin};
        use purgatory_persistence::{DurableEquipmentSlot, PersistenceService};

        let mut state = LobbyState::new(8, DirectorySource::Unavailable);
        let app = router(state.clone());
        let (status, opened) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let path = format!(
            "/v1/sessions/{}/roster?generation={}",
            opened["session_id"].as_str().unwrap(),
            opened["generation"].as_u64().unwrap()
        );
        state.characters = None;
        let app = router(state.clone());
        let (status, missing) = send(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::SERVICE_UNAVAILABLE, "{missing}");
        assert_eq!(missing["error"], "storage_unavailable");
        assert!(missing.get("characters").is_none());

        let mut service = PersistenceService::unit_fixture();
        let ada = DevLogin::parse("dev.ada").unwrap();
        let bob = DevLogin::parse("dev.bob").unwrap();
        service.provision_dev_user(&ada).unwrap();
        service.provision_dev_user(&bob).unwrap();
        service
            .acquire_account_occupancy(
                &ada,
                "attempt-0001",
                "credential01",
                &crate::characters::local_holder(),
                true,
            )
            .unwrap();
        let armed = service.create_character(&ada, "Ada").unwrap();
        service.create_character(&ada, "Bea").unwrap();
        service
            .note_fixture_equipped(
                armed.character_id,
                DurableEquipmentSlot::Weapon,
                ContentId::from_raw(30_006),
            )
            .unwrap();
        state.install_characters(service);
        let app = router(state.clone());
        let (status, roster) = send(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::OK, "{roster}");
        assert_eq!(roster["characters"].as_array().unwrap().len(), 2);
        assert_eq!(roster["characters"][0]["display_name"], "Ada");
        assert_eq!(roster["characters"][0]["equipped"][0]["slot"], "weapon");
        assert_eq!(roster["characters"][0]["equipped"][0]["content_id"], 30_006);
        assert!(
            roster["characters"][1]["equipped"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(!roster.to_string().contains("item_instance"));

        let (status, other) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.bob"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{other}");
        let other_path = format!(
            "/v1/sessions/{}/roster?generation={}",
            other["session_id"].as_str().unwrap(),
            other["generation"].as_u64().unwrap()
        );
        let (status, empty) = send(&app, "GET", &other_path, None).await;
        assert_eq!(status, StatusCode::OK, "{empty}");
        assert!(empty["characters"].as_array().unwrap().is_empty());

        let create_path = format!(
            "/v1/sessions/{}/characters",
            opened["session_id"].as_str().unwrap()
        );
        let generation = opened["generation"].as_u64().unwrap();
        let (status, taken) = send(
            &app,
            "POST",
            &create_path,
            Some(json!({"generation": generation, "name": "Ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{taken}");
        assert_eq!(taken["error"], "name_taken");
        let (status, created) = send(
            &app,
            "POST",
            &create_path,
            Some(json!({"generation": generation, "name": "Cara"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        assert_eq!(created["characters"].as_array().unwrap().len(), 3);
        assert!(
            created["characters"]
                .as_array()
                .unwrap()
                .iter()
                .any(|card| card["display_name"] == "Cara")
        );
        let (status, full) = send(
            &app,
            "POST",
            &create_path,
            Some(json!({"generation": generation, "name": "Dora"})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{full}");
        assert_eq!(full["error"], "roster_full");

        let (status, stale) = send(
            &app,
            "GET",
            &format!(
                "/v1/sessions/{}/roster?generation=99",
                opened["session_id"].as_str().unwrap()
            ),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{stale}");
        assert_eq!(stale["error"], "stale_session");

        state
            .sessions
            .lock()
            .unwrap()
            .set_clock_ms(crate::sessions::IDLE_TIMEOUT_MS.saturating_mul(2));
        let (status, expired) = send(&app, "GET", &path, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "{expired}");
        assert_eq!(expired["error"], "session_expired");
    }

    #[tokio::test]
    async fn enter_world_returns_one_ticket_and_refuses_a_second_while_it_is_outstanding() {
        use purgatory_auth_token::SigningKey;
        use purgatory_world_link::{AdmissionGrant, ChannelList, ChannelState, ChannelStatus};

        let scripted = Arc::new(ScriptedDirectory::default());
        *scripted.list.lock().unwrap() = Some(ChannelList {
            channels: vec![ChannelStatus {
                id: 1,
                name: "Channel 1".into(),
                address: "127.0.0.1:5001".into(),
                server_name: "localhost".into(),
                players: 0,
                capacity: 10,
                reserved: 0,
                generation: 3,
                status: ChannelState::Up,
            }],
        });
        let mut state = LobbyState::new(4, DirectorySource::Scripted(scripted));
        state.set_signer(
            SigningKey::from_pkcs8_pem("l1", &SigningKey::generate_pkcs8_pem().unwrap()).unwrap(),
        );
        state.set_admission_override(Ok(AdmissionGrant {
            channel: 1,
            address: "127.0.0.1:5001".into(),
            server_name: "localhost".into(),
            ticket: "pgt1.d1.ticket.sig".into(),
            generation: 3,
        }));
        let app = router(state);
        let (status, opened) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let id = opened["session_id"].as_str().unwrap();
        let generation = opened["generation"].as_u64().unwrap();
        let (status, created) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/characters"),
            Some(json!({"generation": generation, "name": "Ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let character_id = created["characters"][0]["character_id"].as_u64().unwrap();
        let (status, intent) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/intent"),
            Some(json!({"generation": generation, "channel": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{intent}");
        let (status, entered) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/enter?generation={generation}"),
            Some(json!({"character_id": character_id})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{entered}");
        assert_eq!(entered["ticket"], "pgt1.d1.ticket.sig");
        assert_eq!(entered["generation"], 3);
        let (status, again) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/enter?generation={generation}"),
            Some(json!({"character_id": character_id})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{again}");
        assert_eq!(again["error"], "admission_in_flight");
    }

    #[tokio::test]
    async fn a_full_channel_refuses_entry_and_leaves_the_lobby_session_usable() {
        use purgatory_auth_token::SigningKey;
        use purgatory_world_link::{ChannelList, ChannelState, ChannelStatus};

        let scripted = Arc::new(ScriptedDirectory::default());
        *scripted.list.lock().unwrap() = Some(ChannelList {
            channels: vec![ChannelStatus {
                id: 1,
                name: "Channel 1".into(),
                address: "127.0.0.1:5001".into(),
                server_name: "localhost".into(),
                players: 1,
                capacity: 1,
                reserved: 0,
                generation: 3,
                status: ChannelState::Full,
            }],
        });
        let mut state = LobbyState::new(4, DirectorySource::Scripted(scripted));
        state.set_signer(
            SigningKey::from_pkcs8_pem("l1", &SigningKey::generate_pkcs8_pem().unwrap()).unwrap(),
        );
        let app = router(state);
        let (status, opened) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{opened}");
        let id = opened["session_id"].as_str().unwrap();
        let generation = opened["generation"].as_u64().unwrap();
        let (status, created) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/characters"),
            Some(json!({"generation": generation, "name": "Ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{created}");
        let character_id = created["characters"][0]["character_id"].as_u64().unwrap();
        let (status, _) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/intent"),
            Some(json!({"generation": generation, "channel": 1})),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let (status, entered) = send(
            &app,
            "POST",
            &format!("/v1/sessions/{id}/enter?generation={generation}"),
            Some(json!({"character_id": character_id})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{entered}");
        assert_eq!(entered["error"], "channel_full");
        let (status, roster) = send(
            &app,
            "GET",
            &format!("/v1/sessions/{id}/roster?generation={generation}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{roster}");
        assert_eq!(roster["characters"][0]["character_id"], character_id);
    }

    #[tokio::test]
    async fn retiring_a_lobby_session_after_welcome_leaves_gameplay_occupancy() {
        use purgatory_common::DevLogin;
        use purgatory_persistence::{AcquireOccupancy, PersistenceService};

        let mut service = PersistenceService::unit_fixture();
        let login = DevLogin::parse("dev.ada").unwrap();
        service.provision_dev_user(&login).unwrap();
        let granted = service
            .acquire_account_occupancy(
                &login,
                "attempt-0001",
                "credential01",
                &crate::characters::local_holder(),
                true,
            )
            .unwrap();
        let AcquireOccupancy::Granted(grant) = granted else {
            panic!("fixture occupancy: {granted:?}");
        };
        service.fixture_block_gameplay(&login);
        let mut state = LobbyState::new(4, DirectorySource::Unavailable);
        state.install_characters(service);
        {
            let mut table = state.sessions.lock().unwrap_or_else(|err| err.into_inner());
            table
                .install_granted(
                    "session-ada".into(),
                    grant.generation,
                    login.as_str().to_string(),
                    crate::sessions::SessionKind::Dev,
                    0,
                    None,
                )
                .unwrap();
        }
        let app = router(state.clone());
        let (status, _) = send(
            &app,
            "DELETE",
            &format!("/v1/sessions/session-ada?generation={}", grant.generation),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(state.session_count(), 0);
        let (status, again) = send(
            &app,
            "POST",
            "/v1/sessions",
            Some(json!({"kind":"dev","login":"dev.ada"})),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT, "{again}");
        assert_eq!(again["error"], "account_already_logged_in");
    }
}

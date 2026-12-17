//! HTTP API of the World Director (ADR-0082).
//!
//! | Route | Caller | Meaning |
//! |---|---|---|
//! | `POST /v1/channels/heartbeat` | channel (service token) | register / refresh a channel |
//! | `GET /v1/channels` | anyone on loopback (auth service, tools) | channel list with load and status |
//! | `POST /v1/transfer` | channel (service token) | move a lease (compare-and-set) and sign a channel ticket |
//! | `POST /v1/admission` | Lobby (signed statement, not the service token) | sign an admission ticket |
//! | `GET /v1/presence/{login}` | channel (service token) | who holds a login's lease |
//! | `POST /v1/membership` | channel (service token) | one membership event |
//! | `POST /v1/membership/reconcile` | channel (service token) | one channel's membership snapshot |
//! | `GET /v1/routable/{login}` | channel (service token) | published online member, not the lease |
//! | `GET /healthz` | anyone | liveness |

use std::sync::{Arc, Mutex};

use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use purgatory_auth_token::{
    AdmissionTicketClaims, ChannelTicketClaims, ChannelTicketGrant, SigningKey, VerifyingKeys,
    is_random_id_hex,
};
use purgatory_common::{CharacterId, DevLogin};
use purgatory_persistence::{
    LeaseHolder, LeaseMove, LeaseMoveOutcome, LeaseMoveRefusal, PersistError, PersistenceService,
};
use purgatory_world_link::{
    AdmissionGrant, AdmissionRequestBody, ChannelHeartbeat, ChannelList, ChannelState, ErrorBody,
    HeartbeatAck, MembershipEvent, MembershipSnapshot, Presence, RoutablePresence, TransferGrant,
    TransferRequest, membership_error, token_matches, transfer_error,
};
use tokio::time::Instant;

use crate::registry::{HeartbeatOutcome, MembershipRefusal, Registry};

/// Largest request body for heartbeat, transfer, and one membership event.
pub const MAX_BODY_BYTES: usize = 4 * 1024;
/// One channel snapshot, bounded by that channel's capacity. Default 200 fits.
pub const MEMBERSHIP_SNAPSHOT_BODY_BYTES: usize = 64 * 1024;
/// Highest channel id (matches the protocol).
pub const MAX_CHANNEL_ID: u32 = 99;
const MAX_FIELD_BYTES: usize = 64;

/// The lease operations the Director needs. `PersistenceService` in
/// production; a fake in tests.
pub trait LeaseStore: Send {
    fn move_lease(&mut self, request: &LeaseMove) -> Result<LeaseMoveOutcome, PersistError>;
    fn live_holder(&mut self, login: &DevLogin) -> Result<Option<LeaseHolder>, PersistError>;
}

impl LeaseStore for PersistenceService {
    fn move_lease(&mut self, request: &LeaseMove) -> Result<LeaseMoveOutcome, PersistError> {
        PersistenceService::move_lease(self, request)
    }

    fn live_holder(&mut self, login: &DevLogin) -> Result<Option<LeaseHolder>, PersistError> {
        PersistenceService::live_holder(self, login)
    }
}

pub type Clock = Arc<dyn Fn() -> u64 + Send + Sync>;

#[derive(Clone)]
pub struct DirectorState {
    store: Arc<Mutex<Box<dyn LeaseStore>>>,
    registry: Arc<Mutex<Registry>>,
    signer: Arc<SigningKey>,
    lobby_keys: Option<Arc<VerifyingKeys>>,
    audience: Arc<str>,
    service_token: Arc<str>,
    clock: Clock,
}

impl DirectorState {
    pub fn new(
        store: Box<dyn LeaseStore>,
        signer: SigningKey,
        audience: &str,
        service_token: &str,
        clock: Clock,
    ) -> Self {
        Self {
            store: Arc::new(Mutex::new(store)),
            registry: Arc::new(Mutex::new(Registry::default())),
            signer: Arc::new(signer),
            lobby_keys: None,
            audience: audience.into(),
            service_token: service_token.into(),
            clock,
        }
    }

    /// Public keys of the enrolled Lobby. Admission is refused without them.
    #[must_use]
    pub fn with_lobby_keys(mut self, keys: VerifyingKeys) -> Self {
        self.lobby_keys = Some(Arc::new(keys));
        self
    }

    fn registry(&self) -> std::sync::MutexGuard<'_, Registry> {
        self.registry.lock().unwrap_or_else(|err| err.into_inner())
    }

    async fn with_store<T: Send + 'static>(
        &self,
        body: impl FnOnce(&mut dyn LeaseStore) -> Result<T, PersistError> + Send + 'static,
    ) -> Result<T, ApiError> {
        let store = Arc::clone(&self.store);
        tokio::task::spawn_blocking(move || {
            let mut guard = store.lock().unwrap_or_else(|err| err.into_inner());
            body(guard.as_mut())
        })
        .await
        .map_err(|_| ApiError::unavailable())?
        .map_err(|err| {
            tracing::warn!(target: "purgatory_director", error = %err, "lease store failed");
            ApiError::unavailable()
        })
    }

    fn authorize(&self, headers: &HeaderMap) -> Result<(), ApiError> {
        let presented = headers
            .get(header::AUTHORIZATION)
            .and_then(|value| value.to_str().ok())
            .and_then(|value| value.strip_prefix("Bearer "))
            .unwrap_or("");
        if token_matches(self.service_token.as_bytes(), presented.as_bytes()) {
            Ok(())
        } else {
            Err(ApiError::new(
                StatusCode::UNAUTHORIZED,
                transfer_error::UNAUTHORIZED,
            ))
        }
    }
}

pub fn router(state: DirectorState) -> Router {
    let events = Router::new()
        .route("/v1/channels/heartbeat", post(heartbeat))
        .route("/v1/channels", get(channels))
        .route("/v1/transfer", post(transfer))
        .route("/v1/admission", post(admission))
        .route("/v1/presence/{login}", get(presence))
        .route("/v1/membership", post(membership))
        .route("/v1/routable/{login}", get(routable))
        .route("/healthz", get(|| async { "ok" }))
        .layer(DefaultBodyLimit::max(MAX_BODY_BYTES))
        .with_state(state.clone());
    let reconcile = Router::new()
        .route("/v1/membership/reconcile", post(reconcile_membership))
        .layer(DefaultBodyLimit::max(MEMBERSHIP_SNAPSHOT_BODY_BYTES))
        .with_state(state);
    events.merge(reconcile)
}

fn field_ok(value: &str) -> bool {
    !value.is_empty() && value.len() <= MAX_FIELD_BYTES && !value.chars().any(char::is_control)
}

fn channel_ok(id: u32) -> bool {
    (1..=MAX_CHANNEL_ID).contains(&id)
}

async fn heartbeat(
    State(state): State<DirectorState>,
    headers: HeaderMap,
    Json(beat): Json<ChannelHeartbeat>,
) -> Result<Json<HeartbeatAck>, ApiError> {
    state.authorize(&headers)?;
    if !channel_ok(beat.channel_id)
        || !field_ok(&beat.name)
        || !field_ok(&beat.address)
        || !field_ok(&beat.server_name)
        || beat.capacity == 0
        || beat.generation == 0
    {
        return Err(ApiError::bad_request());
    }
    let id = beat.channel_id;
    let outcome = state.registry().heartbeat(beat, Instant::now());
    match outcome {
        HeartbeatOutcome::Accepted { reconcile } => Ok(Json(HeartbeatAck { reconcile })),
        HeartbeatOutcome::Stale => {
            tracing::warn!(target: "purgatory_director", channel = id, "stale channel generation heartbeat refused");
            Err(ApiError::new(
                StatusCode::CONFLICT,
                membership_error::STALE_GENERATION,
            ))
        }
    }
}

async fn channels(State(state): State<DirectorState>) -> Json<ChannelList> {
    Json(ChannelList {
        channels: state.registry().list(Instant::now()),
    })
}

async fn transfer(
    State(state): State<DirectorState>,
    headers: HeaderMap,
    Json(request): Json<TransferRequest>,
) -> Result<Json<TransferGrant>, ApiError> {
    state.authorize(&headers)?;
    let login = DevLogin::parse(&request.login).map_err(|_| ApiError::bad_request())?;
    let identity_ok = if request.account_id == 0 {
        request.session_id.is_empty()
    } else {
        is_random_id_hex(&request.session_id)
    };
    if !identity_ok
        || request.character_id == 0
        || request.generation == 0
        || !channel_ok(request.from_channel)
        || !channel_ok(request.to_channel)
    {
        return Err(ApiError::bad_request());
    }
    if request.from_channel == request.to_channel {
        return Err(ApiError::conflict(transfer_error::SAME_CHANNEL));
    }
    let target = state
        .registry()
        .status(request.to_channel, Instant::now())
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, transfer_error::UNKNOWN_CHANNEL))?;
    match target.status {
        ChannelState::Down => return Err(ApiError::conflict(transfer_error::CHANNEL_DOWN)),
        ChannelState::Full => return Err(ApiError::conflict(transfer_error::CHANNEL_FULL)),
        ChannelState::Up => {}
    }
    if request.transfer_id.len() < 8 || request.transfer_id.len() > 80 {
        return Err(ApiError::bad_request());
    }
    let move_request = LeaseMove {
        login: login.clone(),
        character_id: CharacterId::from_raw(request.character_id),
        generation: request.generation,
        from_channel: i64::from(request.from_channel),
        to_channel: i64::from(request.to_channel),
        transfer_id: request.transfer_id.clone(),
    };
    let started = std::time::Instant::now();
    let outcome = state
        .with_store(move |store| store.move_lease(&move_request))
        .await
        .map_err(|_| {
            ApiError::new(
                StatusCode::SERVICE_UNAVAILABLE,
                transfer_error::STORAGE_FAILURE,
            )
        })?;
    let generation = match outcome {
        LeaseMoveOutcome::Moved { generation } => generation,
        LeaseMoveOutcome::Refused(refusal) => {
            let code = match refusal {
                LeaseMoveRefusal::SameChannel => transfer_error::SAME_CHANNEL,
                LeaseMoveRefusal::LeaseLost => transfer_error::LEASE_LOST,
                LeaseMoveRefusal::WrongHolder => transfer_error::WRONG_HOLDER,
                LeaseMoveRefusal::TargetDown => transfer_error::CHANNEL_DOWN,
                LeaseMoveRefusal::ChannelFull => transfer_error::CHANNEL_FULL,
            };
            tracing::info!(
                target: "purgatory_director",
                from = request.from_channel,
                to = request.to_channel,
                reason = code,
                "lease move refused"
            );
            return Err(ApiError::conflict(code));
        }
    };
    let grant = ChannelTicketGrant {
        account_id: request.account_id,
        login: login.as_str().to_string(),
        session_id: request.session_id.clone(),
        character_id: request.character_id,
        channel: request.to_channel,
        generation,
    };
    // The lease has moved. A signing failure leaves it to expire; the source
    // sees an error, renews, gets LeaseLost and ends the session.
    let claims = ChannelTicketClaims::new(&grant, &state.audience, (state.clock)())
        .map_err(|_| ApiError::internal())?;
    let ticket = state
        .signer
        .sign_ticket(&claims)
        .map_err(|_| ApiError::internal())?;
    tracing::info!(
        target: "purgatory_director",
        from = request.from_channel,
        to = request.to_channel,
        generation,
        cas_us = started.elapsed().as_micros() as u64,
        "lease moved; ticket issued"
    );
    Ok(Json(TransferGrant {
        channel: target.id,
        address: target.address,
        server_name: target.server_name,
        ticket,
        generation,
    }))
}

async fn admission(
    State(state): State<DirectorState>,
    Json(body): Json<AdmissionRequestBody>,
) -> Result<Json<AdmissionGrant>, ApiError> {
    let Some(keys) = state.lobby_keys.clone() else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "admission_unconfigured",
        ));
    };
    let now = (state.clock)();
    let request = keys
        .verify_admission_request(body.statement.as_bytes(), now)
        .map_err(|_| ApiError::new(StatusCode::UNAUTHORIZED, transfer_error::UNAUTHORIZED))?;
    let target = state
        .registry()
        .status(request.ch, Instant::now())
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, transfer_error::UNKNOWN_CHANNEL))?;
    if target.generation != request.cgen {
        return Err(ApiError::new(
            StatusCode::CONFLICT,
            membership_error::STALE_GENERATION,
        ));
    }
    match target.status {
        ChannelState::Down => return Err(ApiError::conflict(transfer_error::CHANNEL_DOWN)),
        ChannelState::Full => return Err(ApiError::conflict(transfer_error::CHANNEL_FULL)),
        ChannelState::Up => {}
    }
    let login = DevLogin::parse(&request.login).map_err(|_| ApiError::bad_request())?;
    let holder = state
        .with_store(move |store| store.live_holder(&login))
        .await?;
    if holder.is_some() {
        return Err(ApiError::conflict(transfer_error::LEASE_HELD));
    }
    let claims = AdmissionTicketClaims::issue(&request, now).map_err(|_| ApiError::internal())?;
    let ticket = state
        .signer
        .sign_admission_ticket(&claims)
        .map_err(|_| ApiError::internal())?;
    tracing::info!(
        target: "purgatory_director",
        channel = request.ch,
        generation = request.cgen,
        "admission ticket issued"
    );
    Ok(Json(AdmissionGrant {
        channel: target.id,
        address: target.address,
        server_name: target.server_name,
        ticket,
        generation: request.cgen,
    }))
}

async fn presence(
    State(state): State<DirectorState>,
    headers: HeaderMap,
    Path(login): Path<String>,
) -> Result<Json<Presence>, ApiError> {
    state.authorize(&headers)?;
    let login = DevLogin::parse(&login).map_err(|_| ApiError::bad_request())?;
    let holder = state
        .with_store(move |store| store.live_holder(&login))
        .await?;
    Ok(Json(match holder {
        Some(holder) => Presence {
            online: true,
            character_id: Some(holder.character_id.raw()),
            channel: holder
                .holder_channel
                .and_then(|channel| u32::try_from(channel).ok()),
        },
        None => Presence::default(),
    }))
}

async fn membership(
    State(state): State<DirectorState>,
    headers: HeaderMap,
    Json(event): Json<MembershipEvent>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&headers)?;
    if !channel_ok(event.channel_id)
        || DevLogin::parse(&event.login).is_err()
        || event.character_id == 0
        || event.membership_generation == 0
        || event.channel_generation == 0
    {
        return Err(ApiError::bad_request());
    }
    state
        .registry()
        .apply_membership(event)
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(membership_error_status)
}

async fn reconcile_membership(
    State(state): State<DirectorState>,
    headers: HeaderMap,
    Json(snapshot): Json<MembershipSnapshot>,
) -> Result<StatusCode, ApiError> {
    state.authorize(&headers)?;
    if !channel_ok(snapshot.channel_id) || snapshot.generation == 0 || snapshot.capacity == 0 {
        return Err(ApiError::bad_request());
    }
    if snapshot
        .members
        .iter()
        .any(|member| DevLogin::parse(&member.login).is_err())
    {
        return Err(ApiError::bad_request());
    }
    state
        .registry()
        .reconcile(snapshot)
        .map(|()| StatusCode::NO_CONTENT)
        .map_err(membership_error_status)
}

async fn routable(
    State(state): State<DirectorState>,
    headers: HeaderMap,
    Path(login): Path<String>,
) -> Result<Json<RoutablePresence>, ApiError> {
    state.authorize(&headers)?;
    let login = DevLogin::parse(&login).map_err(|_| ApiError::bad_request())?;
    let found = state.registry().routable(login.as_str(), Instant::now());
    match found {
        Some((channel, character_id)) => Ok(Json(RoutablePresence {
            channel,
            character_id,
        })),
        None => Err(ApiError::new(StatusCode::NOT_FOUND, "not_routable")),
    }
}

fn membership_error_status(refusal: MembershipRefusal) -> ApiError {
    match refusal {
        MembershipRefusal::UnknownChannel => {
            ApiError::new(StatusCode::NOT_FOUND, transfer_error::UNKNOWN_CHANNEL)
        }
        MembershipRefusal::StaleChannel => {
            ApiError::new(StatusCode::CONFLICT, membership_error::STALE_GENERATION)
        }
        MembershipRefusal::StaleMembership => {
            ApiError::new(StatusCode::CONFLICT, membership_error::STALE_MEMBERSHIP)
        }
        MembershipRefusal::Inconsistent => {
            ApiError::new(StatusCode::CONFLICT, membership_error::INCONSISTENT)
        }
    }
}

// ------------------------------------------------------------------ errors

#[derive(Debug)]
pub struct ApiError {
    status: StatusCode,
    code: &'static str,
}

impl ApiError {
    const fn new(status: StatusCode, code: &'static str) -> Self {
        Self { status, code }
    }

    const fn bad_request() -> Self {
        Self::new(StatusCode::BAD_REQUEST, transfer_error::BAD_REQUEST)
    }

    const fn conflict(code: &'static str) -> Self {
        Self::new(StatusCode::CONFLICT, code)
    }

    const fn unavailable() -> Self {
        Self::new(
            StatusCode::SERVICE_UNAVAILABLE,
            transfer_error::STORAGE_FAILURE,
        )
    }

    const fn internal() -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, "internal")
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (
            self.status,
            Json(ErrorBody {
                error: self.code.to_string(),
            }),
        )
            .into_response()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::http::Request;
    use http_body_util::BodyExt;
    use purgatory_auth_token::VerifyingKeys;
    use purgatory_world_link::MembershipState;
    use tower::ServiceExt;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";
    const AUD: &str = "world-test";
    const NOW: u64 = 1_800_000_000;

    /// Fake lease rows: login -> (character, generation, holder).
    #[derive(Default)]
    struct FakeStore {
        leases: std::collections::HashMap<String, (u64, u64, i64)>,
        fail: bool,
    }

    impl LeaseStore for FakeStore {
        fn move_lease(&mut self, r: &LeaseMove) -> Result<LeaseMoveOutcome, PersistError> {
            if self.fail {
                return Err(PersistError::storage("down"));
            }
            let Some(row) = self.leases.get_mut(r.login.as_str()) else {
                return Ok(LeaseMoveOutcome::Refused(LeaseMoveRefusal::LeaseLost));
            };
            if row.0 != r.character_id.raw() || row.1 != r.generation {
                return Ok(LeaseMoveOutcome::Refused(LeaseMoveRefusal::LeaseLost));
            }
            if row.2 != r.from_channel {
                return Ok(LeaseMoveOutcome::Refused(LeaseMoveRefusal::WrongHolder));
            }
            row.1 += 1;
            row.2 = r.to_channel;
            Ok(LeaseMoveOutcome::Moved { generation: row.1 })
        }

        fn live_holder(&mut self, login: &DevLogin) -> Result<Option<LeaseHolder>, PersistError> {
            Ok(self.leases.get(login.as_str()).map(|row| LeaseHolder {
                character_id: CharacterId::from_raw(row.0),
                holder_channel: Some(row.2),
            }))
        }
    }

    fn setup(store: FakeStore) -> (Router, VerifyingKeys) {
        let pem = SigningKey::generate_pkcs8_pem().unwrap();
        let key = SigningKey::from_pkcs8_pem("d1", &pem).unwrap();
        let keys = VerifyingKeys::parse_list(&key.public_entry(), AUD).unwrap();
        let state = DirectorState::new(Box::new(store), key, AUD, TOKEN, Arc::new(|| NOW));
        (router(state), keys)
    }

    async fn call(
        app: &Router,
        method: &str,
        path: &str,
        body: Option<serde_json::Value>,
        token: Option<&str>,
    ) -> (StatusCode, serde_json::Value) {
        let mut builder = Request::builder().method(method).uri(path);
        if let Some(token) = token {
            builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let body = match body {
            Some(json) => {
                builder = builder.header(header::CONTENT_TYPE, "application/json");
                Body::from(json.to_string())
            }
            None => Body::empty(),
        };
        let response = app
            .clone()
            .oneshot(builder.body(body).unwrap())
            .await
            .unwrap();
        let status = response.status();
        let bytes = response.into_body().collect().await.unwrap().to_bytes();
        let json = serde_json::from_slice(&bytes).unwrap_or(serde_json::Value::Null);
        (status, json)
    }

    fn beat(id: u32) -> serde_json::Value {
        serde_json::json!({
            "channel_id": id, "name": format!("Channel {id}"),
            "address": format!("127.0.0.1:500{id}"), "server_name": "localhost",
            "generation": 1, "players": 0, "capacity": 10
        })
    }

    fn transfer_body(to: u32, generation: u64) -> serde_json::Value {
        serde_json::json!({
            "login": "alice", "account_id": 0, "session_id": "", "character_id": 7,
            "generation": generation, "from_channel": 1, "to_channel": to,
            "transfer_id": "transfer-director-test"
        })
    }

    #[tokio::test]
    async fn service_routes_need_the_token() {
        let (app, _) = setup(FakeStore::default());
        for token in [None, Some("wrong-token-wrong-token-wrong-token")] {
            let (status, _) =
                call(&app, "POST", "/v1/channels/heartbeat", Some(beat(1)), token).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let (status, _) = call(
                &app,
                "POST",
                "/v1/transfer",
                Some(transfer_body(2, 1)),
                token,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let (status, _) = call(&app, "GET", "/v1/presence/alice", None, token).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let (status, _) = call(
                &app,
                "POST",
                "/v1/membership",
                Some(membership_body(MembershipState::Online, 1, 1)),
                token,
            )
            .await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
            let (status, _) = call(&app, "GET", "/v1/routable/alice", None, token).await;
            assert_eq!(status, StatusCode::UNAUTHORIZED);
        }
        let (status, json) = call(&app, "GET", "/v1/channels", None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["channels"], serde_json::json!([]));
    }

    #[tokio::test]
    async fn a_transfer_moves_the_lease_once_and_signs_a_ticket_for_the_target() {
        let mut store = FakeStore::default();
        store.leases.insert("alice".into(), (7, 3, 1));
        let (app, keys) = setup(store);
        for id in [1, 2] {
            let (status, _) = call(
                &app,
                "POST",
                "/v1/channels/heartbeat",
                Some(beat(id)),
                Some(TOKEN),
            )
            .await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, json) = call(&app, "GET", "/v1/channels", None, None).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["channels"][1]["status"], "up");
        // Unknown target, same channel, bad identity.
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(3, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::NOT_FOUND, Some("unknown_channel"))
        );
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(1, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::CONFLICT, Some("same_channel"))
        );
        let mut bad = transfer_body(2, 3);
        bad["account_id"] = 5.into();
        let (status, _) = call(&app, "POST", "/v1/transfer", Some(bad), Some(TOKEN)).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        // The move.
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{json}");
        assert_eq!(json["generation"], 4);
        assert_eq!(json["address"], "127.0.0.1:5002");
        let claims = keys
            .verify_ticket(json["ticket"].as_str().unwrap().as_bytes(), NOW)
            .unwrap();
        assert_eq!((claims.ch, claims.chr, claims.generation), (2, 7, 4));
        assert_eq!(claims.login, "alice");
        assert!(claims.is_development());
        // A replay of the same request finds the lease moved.
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::CONFLICT, Some("lease_lost"))
        );
        let (status, json) = call(&app, "GET", "/v1/presence/alice", None, Some(TOKEN)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["channel"], 2);
        let (_, json) = call(&app, "GET", "/v1/presence/bob", None, Some(TOKEN)).await;
        assert_eq!(json["online"], false);
    }

    #[tokio::test]
    async fn down_full_and_storage_failures_are_refused_without_a_ticket() {
        let mut store = FakeStore::default();
        store.leases.insert("alice".into(), (7, 3, 1));
        store.fail = true;
        let (app, _) = setup(store);
        let mut full = beat(2);
        full["players"] = 10.into();
        call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(full),
            Some(TOKEN),
        )
        .await;
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::CONFLICT, Some("channel_full"))
        );
        call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(beat(2)),
            Some(TOKEN),
        )
        .await;
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::SERVICE_UNAVAILABLE, Some("storage_failure"))
        );
        let mut bad = beat(0);
        bad["channel_id"] = 0.into();
        let (status, _) = call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(bad),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[tokio::test(start_paused = true)]
    async fn a_silent_channel_is_down_and_refuses_arrivals() {
        let mut store = FakeStore::default();
        store.leases.insert("alice".into(), (7, 3, 1));
        let (app, _) = setup(store);
        call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(beat(2)),
            Some(TOKEN),
        )
        .await;
        tokio::time::advance(
            purgatory_world_link::CHANNEL_DOWN_AFTER + std::time::Duration::from_secs(1),
        )
        .await;
        let (_, json) = call(&app, "GET", "/v1/channels", None, None).await;
        assert_eq!(json["channels"][0]["status"], "down");
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::CONFLICT, Some("channel_down"))
        );
    }

    fn membership_body(state: MembershipState, generation: u64, epoch: u64) -> serde_json::Value {
        serde_json::json!({
            "channel_id": 1,
            "channel_generation": 1,
            "membership_generation": generation,
            "epoch": epoch,
            "login": "alice",
            "character_id": 7,
            "state": match state {
                MembershipState::Online => "online",
                MembershipState::Transferring => "transferring",
                MembershipState::Left => "left",
            }
        })
    }

    #[tokio::test]
    async fn routable_membership_follows_publish_and_the_lease_route_does_not() {
        let mut store = FakeStore::default();
        store.leases.insert("alice".into(), (7, 3, 1));
        let (app, _) = setup(store);
        call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(beat(1)),
            Some(TOKEN),
        )
        .await;
        let (status, json) = call(&app, "GET", "/v1/routable/alice", None, Some(TOKEN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{json}");
        let (status, json) = call(&app, "GET", "/v1/presence/alice", None, Some(TOKEN)).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(json["online"], true);
        assert_eq!(json["channel"], 1);
        let (status, _) = call(
            &app,
            "POST",
            "/v1/membership",
            Some(membership_body(MembershipState::Online, 3, 1)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, json) = call(&app, "GET", "/v1/routable/alice", None, Some(TOKEN)).await;
        assert_eq!(json["channel"], 1);
        assert_eq!(json["character_id"], 7);
        let (status, _) = call(
            &app,
            "POST",
            "/v1/membership",
            Some(membership_body(MembershipState::Transferring, 4, 2)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, _) = call(&app, "GET", "/v1/routable/alice", None, Some(TOKEN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, json) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{json}");
        call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(beat(2)),
            Some(TOKEN),
        )
        .await;
        let (status, _) = call(
            &app,
            "POST",
            "/v1/transfer",
            Some(transfer_body(2, 3)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            status,
            StatusCode::OK,
            "transfer admission does not consult membership"
        );
        let mut next = beat(1);
        next["generation"] = 2.into();
        call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(next),
            Some(TOKEN),
        )
        .await;
        let (status, _) = call(&app, "GET", "/v1/routable/alice", None, Some(TOKEN)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let snapshot = serde_json::json!({
            "channel_id": 1,
            "generation": 2,
            "epoch": 5,
            "capacity": 10,
            "members": [{
                "login": "alice",
                "character_id": 7,
                "membership_generation": 4,
                "state": "online"
            }]
        });
        let (status, _) = call(
            &app,
            "POST",
            "/v1/membership/reconcile",
            Some(snapshot),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (_, json) = call(&app, "GET", "/v1/routable/alice", None, Some(TOKEN)).await;
        assert_eq!(json["channel"], 1);
        let stale = serde_json::json!({
            "channel_id": 1,
            "generation": 1,
            "epoch": 1,
            "capacity": 10,
            "members": []
        });
        let (status, json) = call(
            &app,
            "POST",
            "/v1/membership/reconcile",
            Some(stale),
            Some(TOKEN),
        )
        .await;
        assert_eq!(
            (status, json["error"].as_str()),
            (StatusCode::CONFLICT, Some("stale_generation"))
        );
    }

    #[tokio::test]
    async fn admission_uses_the_lobby_statement_and_not_the_service_token() {
        use purgatory_auth_token::{AdmissionRequestClaims, AdmissionRequestGrant, SigningKey};
        let lobby =
            SigningKey::from_pkcs8_pem("l1", &SigningKey::generate_pkcs8_pem().unwrap()).unwrap();
        let lobby_keys = VerifyingKeys::parse_list(&lobby.public_entry(), AUD).unwrap();
        let director =
            SigningKey::from_pkcs8_pem("d1", &SigningKey::generate_pkcs8_pem().unwrap()).unwrap();
        let director_keys = VerifyingKeys::parse_list(&director.public_entry(), AUD).unwrap();
        let state = DirectorState::new(
            Box::new(FakeStore::default()),
            director,
            AUD,
            TOKEN,
            Arc::new(|| NOW),
        )
        .with_lobby_keys(lobby_keys);
        let app = router(state);
        let (status, _) = call(
            &app,
            "POST",
            "/v1/channels/heartbeat",
            Some(beat(1)),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let request = AdmissionRequestClaims::new(
            &AdmissionRequestGrant {
                account_id: 0,
                login: "dev.ada".into(),
                session_id: "ab".repeat(16),
                character_id: 9,
                channel: 1,
                channel_generation: 1,
            },
            AUD,
            NOW,
        )
        .unwrap();
        let statement = lobby.sign_admission_request(&request).unwrap();
        let (status, body) = call(
            &app,
            "POST",
            "/v1/admission",
            Some(serde_json::json!({ "statement": statement })),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let ticket = body["ticket"].as_str().unwrap();
        let claims = director_keys
            .verify_admission_ticket(ticket.as_bytes(), NOW)
            .unwrap();
        assert_eq!((claims.ch, claims.cgen, claims.chr), (1, 1, 9));
        let (status, _) = call(
            &app,
            "POST",
            "/v1/admission",
            Some(serde_json::json!({ "statement": "not-a-ticket" })),
            Some(TOKEN),
        )
        .await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
        let stale = AdmissionRequestClaims::new(
            &AdmissionRequestGrant {
                channel_generation: 99,
                ..AdmissionRequestGrant {
                    account_id: 0,
                    login: "dev.ada".into(),
                    session_id: "ab".repeat(16),
                    character_id: 9,
                    channel: 1,
                    channel_generation: 1,
                }
            },
            AUD,
            NOW,
        )
        .unwrap();
        let (status, refused) = call(
            &app,
            "POST",
            "/v1/admission",
            Some(serde_json::json!({
                "statement": lobby.sign_admission_request(&stale).unwrap()
            })),
            None,
        )
        .await;
        assert_eq!(
            (status, refused["error"].as_str()),
            (StatusCode::CONFLICT, Some("stale_generation"))
        );
    }
}

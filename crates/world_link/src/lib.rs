//! The link between channel servers, the account service and the World
//! Director (MMO overhaul Phase 3, ADR-0082).
//!
//! Message types are plain JSON. [`DirectorClient`] is a small HTTP/1.1
//! client. Plain `http://` is the only scheme built, and only for a loopback
//! host that resolves to loopback: the link has no TLS yet, so a Director on
//! another host is refused rather than reached in the clear.
//!
//! Service calls (heartbeat, transfer, presence, membership) carry the shared
//! service token as `Authorization: Bearer <token>`. The channel list is public.

use std::net::{IpAddr, SocketAddr};
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::{Method, Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::{Deserialize, Serialize};

/// Default Director address.
pub const DEFAULT_DIRECTOR_URL: &str = "http://127.0.0.1:7790";
/// Heartbeat interval of a channel server.
pub const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(2);
/// A channel without a heartbeat for this long is shown as down.
pub const CHANNEL_DOWN_AFTER: Duration = Duration::from_secs(6);
/// Shortest accepted service token.
pub const MIN_SERVICE_TOKEN_BYTES: usize = 32;
/// Largest response body read.
const MAX_RESPONSE_BYTES: usize = 64 * 1024;

/// A channel server's periodic report.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChannelHeartbeat {
    pub channel_id: u32,
    pub name: String,
    /// `host:port` players connect to.
    pub address: String,
    /// TLS name the client verifies.
    pub server_name: String,
    /// The process's `channel_generations` generation.
    pub generation: u64,
    /// Characters installed in the channel. Reservations are not included.
    pub players: u32,
    pub capacity: u32,
    /// Slots held in the database that are not part of `players`.
    /// Missing on an older heartbeat means zero.
    #[serde(default)]
    pub reserved: u32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChannelState {
    Up,
    Full,
    Down,
}

impl ChannelState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Up => "up",
            Self::Full => "full",
            Self::Down => "down",
        }
    }
}

/// One row of the channel list for login and the in-game picker.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChannelStatus {
    pub id: u32,
    pub name: String,
    pub address: String,
    pub server_name: String,
    pub players: u32,
    pub capacity: u32,
    /// Capacity slots that are not included in `players`. Older lists omit it.
    #[serde(default)]
    pub reserved: u32,
    /// Channel generation the heartbeat registered. Older lists omit it.
    #[serde(default)]
    pub generation: u64,
    pub status: ChannelState,
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct ChannelList {
    pub channels: Vec<ChannelStatus>,
}

/// A source channel's request to move a character's lease.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TransferRequest {
    pub login: String,
    /// Account id, or 0 for a development login.
    pub account_id: u64,
    /// Session id hex, or empty for a development login.
    pub session_id: String,
    pub character_id: u64,
    /// The source's lease generation.
    pub generation: u64,
    pub from_channel: u32,
    pub to_channel: u32,
    /// The source's pending transfer id. A director that does not know this
    /// field rejects the request. Channel and Director of this revision move
    /// together. This is not a client protocol change.
    pub transfer_id: String,
}

/// A granted move. The ticket is a bearer credential: never log it.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct TransferGrant {
    pub channel: u32,
    pub address: String,
    pub server_name: String,
    pub ticket: String,
    /// The lease generation the ticket admits.
    pub generation: u64,
}

impl std::fmt::Debug for TransferGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TransferGrant")
            .field("channel", &self.channel)
            .field("address", &self.address)
            .field("server_name", &self.server_name)
            .field("ticket", &"<redacted>")
            .field("generation", &self.generation)
            .finish()
    }
}

/// Error codes of `POST /v1/transfer`.
pub mod transfer_error {
    pub const SAME_CHANNEL: &str = "same_channel";
    pub const UNKNOWN_CHANNEL: &str = "unknown_channel";
    pub const CHANNEL_DOWN: &str = "channel_down";
    pub const CHANNEL_FULL: &str = "channel_full";
    /// The lease is not this source's any more (moved, superseded, expired).
    pub const LEASE_LOST: &str = "lease_lost";
    pub const WRONG_HOLDER: &str = "wrong_holder";
    pub const STORAGE_FAILURE: &str = "storage_failure";
    pub const BAD_REQUEST: &str = "bad_request";
    pub const UNAUTHORIZED: &str = "unauthorized";
    /// A live gameplay lease already holds this login.
    pub const LEASE_HELD: &str = "lease_held";
}

/// Body of `POST /v1/admission`. The statement is a Lobby-signed request.
/// The administrative service token is not this verifier.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdmissionRequestBody {
    pub statement: String,
}

/// Director reply: the admission ticket and where to take it.
#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
pub struct AdmissionGrant {
    pub channel: u32,
    pub address: String,
    pub server_name: String,
    /// Director-signed `admission_ticket`. Not logged.
    pub ticket: String,
    /// Destination channel generation bound into the ticket.
    pub generation: u64,
}

impl std::fmt::Debug for AdmissionGrant {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AdmissionGrant")
            .field("channel", &self.channel)
            .field("address", &self.address)
            .field("server_name", &self.server_name)
            .field("ticket", &"<redacted>")
            .field("generation", &self.generation)
            .finish()
    }
}

/// Error codes of the membership routes. `stale_generation` is the same
/// refusal a heartbeat gets when this process lost the channel.
pub mod membership_error {
    pub const STALE_GENERATION: &str = "stale_generation";
    pub const STALE_MEMBERSHIP: &str = "stale_membership";
    pub const INCONSISTENT: &str = "inconsistent";
}

/// `GET /v1/presence/{login}` answers from the lease row. It is not routable
/// membership: a live lease that this channel has not published is absent there.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Serialize, Deserialize)]
pub struct Presence {
    pub online: bool,
    pub character_id: Option<u64>,
    pub channel: Option<u32>,
}

/// Where a published member is. `left` removes the login. A snapshot lists
/// only `online` and `transferring`; omission is the leave.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MembershipState {
    Online,
    Transferring,
    Left,
}

/// One membership change from the channel that holds the character.
/// `membership_generation` is that character's lease generation.
/// `epoch` is this channel generation's publication order. It starts at 1.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MembershipEvent {
    pub channel_id: u32,
    pub channel_generation: u64,
    pub membership_generation: u64,
    pub epoch: u64,
    pub login: String,
    pub character_id: u64,
    pub state: MembershipState,
}

/// One installed or transferring character in a channel snapshot.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MembershipMember {
    pub login: String,
    pub character_id: u64,
    pub membership_generation: u64,
    pub state: MembershipState,
}

/// The channel's whole membership for its current generation. The roster is
/// not attached to the heartbeat. `capacity` must match the heartbeat.
/// `epoch` is the publication order the roster was captured at. Zero is the
/// empty baseline. A later epoch replaces an earlier one; an earlier epoch
/// changes nothing.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct MembershipSnapshot {
    pub channel_id: u32,
    pub generation: u64,
    pub epoch: u64,
    pub capacity: u32,
    pub members: Vec<MembershipMember>,
}

/// Answer to `POST /v1/channels/heartbeat`. `reconcile` is true when this
/// Director has no membership for the channel: a new registration, or a
/// generation that just advanced. A same-generation refresh is false.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HeartbeatAck {
    pub reconcile: bool,
}

/// `GET /v1/routable/{login}`. Present only when the member is online on a
/// channel that is not down. Transferring and absent logins are not this.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoutablePresence {
    pub channel: u32,
    pub character_id: u64,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub error: String,
}

/// Why a Director call did not succeed.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum LinkError {
    /// Not reachable, timed out, or an unexpected answer. A transfer that
    /// fails this way may or may not have committed.
    Unavailable(String),
    /// The Director answered with an error code (`transfer_error`).
    Rejected { status: u16, code: String },
}

impl std::fmt::Display for LinkError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unavailable(what) => write!(f, "director unavailable: {what}"),
            Self::Rejected { status, code } => write!(f, "director refused ({status}): {code}"),
        }
    }
}

impl std::error::Error for LinkError {}

/// Constant-time comparison for the service token.
#[must_use]
pub fn token_matches(expected: &[u8], presented: &[u8]) -> bool {
    if expected.len() != presented.len() {
        return false;
    }
    expected
        .iter()
        .zip(presented)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

/// Check a service token from configuration.
pub fn validate_service_token(token: &str) -> Result<(), String> {
    if token.len() < MIN_SERVICE_TOKEN_BYTES {
        return Err(format!(
            "the service token must be at least {MIN_SERVICE_TOKEN_BYTES} bytes"
        ));
    }
    if !token.bytes().all(|b| b.is_ascii_graphic()) {
        return Err("the service token must be printable ASCII without spaces".into());
    }
    Ok(())
}

/// A Director endpoint plus the service token. The token is never printed.
#[derive(Clone)]
pub struct DirectorClient {
    host: String,
    port: u16,
    token: Option<String>,
    timeout: Duration,
}

impl std::fmt::Debug for DirectorClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectorClient")
            .field("host", &self.host)
            .field("port", &self.port)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl DirectorClient {
    /// `url` is `http://host[:port]` with a loopback host. `token` is needed
    /// for service calls only.
    pub fn new(url: &str, token: Option<String>) -> Result<Self, String> {
        let rest = if let Some(rest) = url.strip_prefix("http://") {
            rest
        } else if url.starts_with("https://") {
            return Err("the Director link has no TLS yet; use http:// on loopback".into());
        } else {
            return Err("the Director URL must start with http://".into());
        };
        let authority = rest.trim_end_matches('/');
        if authority.is_empty() || authority.contains(['/', '@', '?', '#']) {
            return Err("the Director URL must be http://host[:port]".into());
        }
        let (host, port) = split_host_port(authority)?;
        if !is_loopback_host(&host) {
            return Err("the Director URL must name a loopback host (no TLS yet)".into());
        }
        if let Some(token) = &token {
            validate_service_token(token)?;
        }
        Ok(Self {
            host,
            port,
            token,
            timeout: Duration::from_secs(3),
        })
    }

    /// Whole-request deadline, connect included. Default 3 s.
    #[must_use]
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// `Ok(true)` means this Director needs a membership snapshot. An empty
    /// body is that request: an older Director that answered with no content
    /// cannot prove it still holds the roster. A body that is not the ack is
    /// a broken link, not a reason to skip the roster.
    pub async fn heartbeat(&self, heartbeat: &ChannelHeartbeat) -> Result<bool, LinkError> {
        let bytes = self
            .call(
                Method::POST,
                "/v1/channels/heartbeat",
                Some(heartbeat),
                true,
            )
            .await?;
        if bytes.is_empty() {
            return Ok(true);
        }
        match serde_json::from_slice::<HeartbeatAck>(&bytes) {
            Ok(ack) => Ok(ack.reconcile),
            Err(_) => Err(LinkError::Unavailable("heartbeat reply".into())),
        }
    }

    pub async fn channels(&self) -> Result<ChannelList, LinkError> {
        let bytes = self
            .call::<()>(Method::GET, "/v1/channels", None, false)
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| LinkError::Unavailable("channel list".into()))
    }

    /// Ask the Director to sign an admission ticket. No service token is sent.
    pub async fn request_admission(&self, statement: &str) -> Result<AdmissionGrant, LinkError> {
        let bytes = self
            .call(
                Method::POST,
                "/v1/admission",
                Some(&AdmissionRequestBody {
                    statement: statement.to_string(),
                }),
                false,
            )
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| LinkError::Unavailable("admission reply".into()))
    }

    pub async fn transfer(&self, request: &TransferRequest) -> Result<TransferGrant, LinkError> {
        let bytes = self
            .call(Method::POST, "/v1/transfer", Some(request), true)
            .await?;
        serde_json::from_slice(&bytes).map_err(|_| LinkError::Unavailable("transfer reply".into()))
    }

    pub async fn presence(&self, login: &str) -> Result<Presence, LinkError> {
        if login.is_empty()
            || !login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        {
            return Err(LinkError::Rejected {
                status: 400,
                code: transfer_error::BAD_REQUEST.into(),
            });
        }
        let path = format!("/v1/presence/{login}");
        let bytes = self.call::<()>(Method::GET, &path, None, true).await?;
        serde_json::from_slice(&bytes).map_err(|_| LinkError::Unavailable("presence reply".into()))
    }

    pub async fn publish_membership(&self, event: &MembershipEvent) -> Result<(), LinkError> {
        self.call(Method::POST, "/v1/membership", Some(event), true)
            .await
            .map(|_| ())
    }

    pub async fn reconcile_membership(
        &self,
        snapshot: &MembershipSnapshot,
    ) -> Result<(), LinkError> {
        self.call(
            Method::POST,
            "/v1/membership/reconcile",
            Some(snapshot),
            true,
        )
        .await
        .map(|_| ())
    }

    pub async fn routable(&self, login: &str) -> Result<RoutablePresence, LinkError> {
        if login.is_empty()
            || !login
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
        {
            return Err(LinkError::Rejected {
                status: 400,
                code: transfer_error::BAD_REQUEST.into(),
            });
        }
        let path = format!("/v1/routable/{login}");
        let bytes = self.call::<()>(Method::GET, &path, None, true).await?;
        serde_json::from_slice(&bytes).map_err(|_| LinkError::Unavailable("routable reply".into()))
    }

    async fn call<T: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&T>,
        service: bool,
    ) -> Result<Bytes, LinkError> {
        tokio::time::timeout(self.timeout, self.call_inner(method, path, body, service))
            .await
            .map_err(|_| LinkError::Unavailable("timed out".into()))?
    }

    async fn call_inner<T: Serialize>(
        &self,
        method: Method,
        path: &str,
        body: Option<&T>,
        service: bool,
    ) -> Result<Bytes, LinkError> {
        let unavailable = |what: &str| LinkError::Unavailable(what.to_string());
        let resolved = tokio::net::lookup_host((self.host.as_str(), self.port))
            .await
            .map_err(|_| unavailable("lookup"))?;
        let addr = loopback_address(resolved)
            .ok_or_else(|| unavailable("director host does not resolve to loopback"))?;
        let tcp = tokio::net::TcpStream::connect(addr)
            .await
            .map_err(|_| unavailable("connect"))?;
        let _ = tcp.set_nodelay(true);
        let host_header = if self.host.contains(':') {
            format!("[{}]:{}", self.host, self.port)
        } else {
            format!("{}:{}", self.host, self.port)
        };
        let mut builder = Request::builder()
            .method(method)
            .uri(path)
            .header(hyper::header::HOST, host_header)
            .header(hyper::header::ACCEPT, "application/json");
        if service {
            let token = self
                .token
                .as_ref()
                .ok_or_else(|| unavailable("no service token configured"))?;
            builder = builder.header(hyper::header::AUTHORIZATION, format!("Bearer {token}"));
        }
        let payload = match body {
            Some(body) => {
                builder = builder.header(hyper::header::CONTENT_TYPE, "application/json");
                Bytes::from(serde_json::to_vec(body).map_err(|_| unavailable("encode"))?)
            }
            None => Bytes::new(),
        };
        let request = builder
            .body(Full::new(payload))
            .map_err(|_| unavailable("request"))?;
        let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(tcp))
            .await
            .map_err(|_| unavailable("handshake"))?;
        let driver = tokio::spawn(connection);
        let response = sender.send_request(request).await;
        let response = match response {
            Ok(response) => response,
            Err(_) => {
                driver.abort();
                return Err(unavailable("request"));
            }
        };
        let status = response.status();
        let bytes = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
            .collect()
            .await
            .map(http_body_util::Collected::to_bytes);
        driver.abort();
        let bytes = bytes.map_err(|_| unavailable("response"))?;
        if status.is_success() {
            return Ok(bytes);
        }
        if status.is_server_error() && status != StatusCode::SERVICE_UNAVAILABLE {
            return Err(unavailable(&format!("status {}", status.as_u16())));
        }
        let code = serde_json::from_slice::<ErrorBody>(&bytes)
            .map(|body| body.error)
            .unwrap_or_else(|_| status.as_u16().to_string());
        Err(LinkError::Rejected {
            status: status.as_u16(),
            code,
        })
    }
}

fn split_host_port(authority: &str) -> Result<(String, u16), String> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or("Director URL: unclosed [")?;
        let port = match tail.strip_prefix(':') {
            Some(port) => port.parse().map_err(|_| "Director URL: bad port")?,
            None if tail.is_empty() => 80,
            None => return Err("Director URL: bad authority".into()),
        };
        return Ok((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Ok((
            host.to_string(),
            port.parse().map_err(|_| "Director URL: bad port")?,
        )),
        None => Ok((authority.to_string(), 80)),
    }
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

fn loopback_address(resolved: impl IntoIterator<Item = SocketAddr>) -> Option<SocketAddr> {
    resolved
        .into_iter()
        .find(|addr| addr.ip().to_canonical().is_loopback())
}

/// Ctrl-C, or the shutdown file the dedicated server already watches.
///
/// A console-handler error does not count as a stop request. Windows Hub
/// children often have no console, and treating that error as Ctrl-C would
/// shut the process down as soon as it started.
pub async fn ctrl_c_or_shutdown_file() {
    let path = std::env::var_os("PURGATORY_SHUTDOWN_FILE").map(std::path::PathBuf::from);
    tokio::select! {
        _ = async {
            if tokio::signal::ctrl_c().await.is_err() {
                std::future::pending::<()>().await;
            }
        } => {}
        _ = shutdown_file_appears(path) => {}
    }
}

async fn shutdown_file_appears(path: Option<std::path::PathBuf>) {
    let Some(path) = path else {
        std::future::pending::<()>().await;
        return;
    };
    loop {
        if path.is_file() {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn director_urls_are_loopback_http_only() {
        assert!(DirectorClient::new("http://127.0.0.1:7790", None).is_ok());
        assert!(DirectorClient::new("http://localhost:7790/", None).is_ok());
        assert!(DirectorClient::new("http://[::1]:7790", None).is_ok());
        for bad in [
            "https://127.0.0.1:7790",
            "http://10.0.0.5:7790",
            "http://director.example.com",
            "http://user@127.0.0.1",
            "http://127.0.0.1/path",
            "ftp://127.0.0.1",
            "http://",
        ] {
            assert!(DirectorClient::new(bad, None).is_err(), "{bad}");
        }
        assert!(DirectorClient::new("http://127.0.0.1:7790", Some("short".into())).is_err());
        let client = DirectorClient::new("http://127.0.0.1:7790", Some(TOKEN.into())).unwrap();
        assert!(!format!("{client:?}").contains(TOKEN));
    }

    #[test]
    fn tokens_compare_exactly() {
        assert!(token_matches(TOKEN.as_bytes(), TOKEN.as_bytes()));
        assert!(!token_matches(TOKEN.as_bytes(), &TOKEN.as_bytes()[1..]));
        let mut other = TOKEN.as_bytes().to_vec();
        other[31] ^= 1;
        assert!(!token_matches(TOKEN.as_bytes(), &other));
        assert!(validate_service_token(TOKEN).is_ok());
        assert!(validate_service_token(&format!("{TOKEN} ")).is_err());
    }

    #[test]
    fn grants_do_not_print_tickets_and_messages_round_trip() {
        let grant = TransferGrant {
            channel: 2,
            address: "127.0.0.1:5002".into(),
            server_name: "localhost".into(),
            ticket: "pgt1.d1.secret.sig".into(),
            generation: 9,
        };
        assert!(!format!("{grant:?}").contains("secret"));
        let heartbeat = ChannelHeartbeat {
            channel_id: 1,
            name: "Channel 1".into(),
            address: "127.0.0.1:5001".into(),
            server_name: "localhost".into(),
            generation: 3,
            players: 4,
            capacity: 200,
            reserved: 0,
        };
        let json = serde_json::to_string(&heartbeat).unwrap();
        assert_eq!(
            serde_json::from_str::<ChannelHeartbeat>(&json).unwrap(),
            heartbeat
        );
        assert!(
            serde_json::from_str::<ChannelHeartbeat>(&json.replace('}', ",\"extra\":1}")).is_err()
        );
        assert_eq!(
            serde_json::to_string(&ChannelState::Full).unwrap(),
            "\"full\""
        );
        let event = MembershipEvent {
            channel_id: 1,
            channel_generation: 3,
            membership_generation: 8,
            epoch: 2,
            login: "alice".into(),
            character_id: 7,
            state: MembershipState::Transferring,
        };
        let json = serde_json::to_string(&event).unwrap();
        assert_eq!(
            serde_json::from_str::<MembershipEvent>(&json).unwrap(),
            event
        );
        assert!(
            serde_json::from_str::<MembershipEvent>(&json.replace(",\"epoch\":2", "")).is_err()
        );
        let ack = HeartbeatAck { reconcile: false };
        assert_eq!(
            serde_json::from_str::<HeartbeatAck>("{\"reconcile\":false}").unwrap(),
            ack
        );
        assert!(
            serde_json::from_str::<MembershipEvent>(&json.replace('}', ",\"extra\":1}")).is_err()
        );
        assert_eq!(
            serde_json::to_string(&MembershipState::Online).unwrap(),
            "\"online\""
        );
    }

    #[tokio::test]
    async fn an_unreachable_director_is_unavailable() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        let client = DirectorClient::new(&format!("http://127.0.0.1:{port}"), Some(TOKEN.into()))
            .unwrap()
            .with_timeout(Duration::from_secs(1));
        assert!(matches!(
            client.channels().await,
            Err(LinkError::Unavailable(_))
        ));
    }
}

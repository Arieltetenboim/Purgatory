//! Account service client (ADR-0079).
//!
//! `PURGATORY_AUTH_URL` (default `http://127.0.0.1:7780`) names the account
//! service. Plain `http` is accepted only for a loopback host, and is sent
//! only to an address that resolves to loopback (a `localhost` that a hosts
//! file points elsewhere is refused); anything else must be `https` and is
//! verified with the same trust as the channel endpoints ([`ServerTrust`]). The password goes only to this service, and
//! the session token it returns goes only to the channel in a `Hello`.

use std::net::{IpAddr, SocketAddr};
use std::sync::Arc;
use std::time::Duration;

use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper::{Request, StatusCode};
use hyper_util::rt::TokioIo;
use serde::Deserialize;

use super::cert::ServerTrust;

/// Whole request deadline, connect included.
const AUTH_TIMEOUT: Duration = Duration::from_secs(10);
/// Largest response body read.
const MAX_RESPONSE_BYTES: usize = 16 * 1024;
const DEFAULT_AUTH_URL: &str = "http://127.0.0.1:7780";
/// Public World Director list. Same default bind the Hub uses.
const DEFAULT_DIRECTOR_URL: &str = "http://127.0.0.1:7790";
/// DEV channel lookup. Short enough that a missing Director is a visible failure.
const DIRECTOR_LIST_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct AuthEndpoint {
    tls: bool,
    host: String,
    port: u16,
}

impl AuthEndpoint {
    pub(crate) fn from_env() -> Result<Self, String> {
        let url = std::env::var("PURGATORY_AUTH_URL").unwrap_or_default();
        let url = url.trim();
        Self::parse(if url.is_empty() {
            DEFAULT_AUTH_URL
        } else {
            url
        })
    }

    pub(crate) fn parse(url: &str) -> Result<Self, String> {
        let (tls, rest) = if let Some(rest) = url.strip_prefix("https://") {
            (true, rest)
        } else if let Some(rest) = url.strip_prefix("http://") {
            (false, rest)
        } else {
            return Err("PURGATORY_AUTH_URL must start with https:// or http://".into());
        };
        let authority = rest.trim_end_matches('/');
        if authority.is_empty() || authority.contains(['/', '@', '?', '#']) {
            return Err("PURGATORY_AUTH_URL must be scheme://host[:port]".into());
        }
        let (host, port) = split_host_port(authority, if tls { 443 } else { 80 })?;
        if !tls && !is_loopback_host(&host) {
            return Err("PURGATORY_AUTH_URL: http:// is only allowed for a loopback host".into());
        }
        Ok(Self { tls, host, port })
    }

    /// Loopback Director `GET /v1/channels`. No service token.
    ///
    /// `PURGATORY_DIRECTOR_URL` overrides the Hub default. Plain HTTP stays
    /// loopback-only, same as the account service.
    pub(crate) fn director_from_env() -> Result<Self, String> {
        let url = std::env::var("PURGATORY_DIRECTOR_URL").unwrap_or_default();
        let url = url.trim();
        Self::parse_director_url(if url.is_empty() {
            DEFAULT_DIRECTOR_URL
        } else {
            url
        })
    }

    pub(crate) fn parse_director_url(url: &str) -> Result<Self, String> {
        Self::parse(url)
            .map_err(|err| err.replacen("PURGATORY_AUTH_URL", "PURGATORY_DIRECTOR_URL", 1))
    }
}

fn split_host_port(authority: &str, default_port: u16) -> Result<(String, u16), String> {
    if let Some(rest) = authority.strip_prefix('[') {
        let (host, tail) = rest
            .split_once(']')
            .ok_or("PURGATORY_AUTH_URL: unclosed [")?;
        let port = match tail.strip_prefix(':') {
            Some(port) => port.parse().map_err(|_| "PURGATORY_AUTH_URL: bad port")?,
            None if tail.is_empty() => default_port,
            None => return Err("PURGATORY_AUTH_URL: bad authority".into()),
        };
        return Ok((host.to_string(), port));
    }
    match authority.rsplit_once(':') {
        Some((host, port)) => Ok((
            host.to_string(),
            port.parse().map_err(|_| "PURGATORY_AUTH_URL: bad port")?,
        )),
        None => Ok((authority.to_string(), default_port)),
    }
}

fn is_loopback_host(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost")
        || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// The address to connect to: the first one resolved, or for plain HTTP the
/// first loopback one. A loopback *name* says nothing about where it
/// resolves, and plain HTTP would carry the password in the clear.
fn connect_address(
    tls: bool,
    resolved: impl IntoIterator<Item = SocketAddr>,
) -> Option<SocketAddr> {
    let mut resolved = resolved.into_iter();
    if tls {
        resolved.next()
    } else {
        resolved.find(|addr| addr.ip().to_canonical().is_loopback())
    }
}

/// A channel the account service lists.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ChannelEntry {
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) address: String,
    pub(crate) server_name: String,
    #[serde(default)]
    pub(crate) players: Option<u32>,
    #[serde(default)]
    pub(crate) capacity: Option<u32>,
    /// `up`, `full`, or `down` when the list comes from the Director.
    #[serde(default)]
    pub(crate) status: Option<String>,
}

#[derive(Deserialize)]
struct LoginBody {
    session_token: String,
    channels: Vec<ChannelEntry>,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: String,
}

/// A successful sign-in. The refresh token is not kept yet: a new session
/// signs in again (see the Phase 2 notes).
pub(crate) struct SignedIn {
    pub(crate) session_token: String,
    pub(crate) channels: Vec<ChannelEntry>,
}

impl std::fmt::Debug for SignedIn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignedIn")
            .field("session_token", &"<redacted>")
            .field("channels", &self.channels)
            .finish()
    }
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum AuthFailure {
    /// The service answered with an error code (`invalid_credentials`,
    /// `locked`, `rate_limited`, `login_taken`, `weak_password`, ...).
    Rejected(String),
    /// Not reachable, timed out, or an unexpected answer.
    Unavailable(String),
    /// No trusted certificate for an https service.
    Untrusted,
}

/// Register (when `register`) and then sign in.
pub(crate) async fn sign_in(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
    username: &str,
    password: &str,
    register: bool,
) -> Result<SignedIn, AuthFailure> {
    let body = serde_json::json!({ "username": username, "password": password }).to_string();
    if register {
        post(endpoint, trust, "/v1/register", body.clone()).await?;
    }
    let bytes = post(endpoint, trust, "/v1/login", body).await?;
    let login: LoginBody = serde_json::from_slice(&bytes)
        .map_err(|_| AuthFailure::Unavailable("login response".into()))?;
    Ok(SignedIn {
        session_token: login.session_token,
        channels: login.channels,
    })
}

/// Resolve a listed channel's `host:port`.
pub(crate) async fn resolve_channel(channel: &ChannelEntry) -> Option<SocketAddr> {
    tokio::net::lookup_host(channel.address.as_str())
        .await
        .ok()?
        .find(SocketAddr::is_ipv4)
}

/// Director public channel list (`GET /v1/channels`). No service token.
/// Development routing only. Account login still signs in to the account service.
pub(crate) async fn list_director_channels(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
) -> Result<Vec<ChannelEntry>, AuthFailure> {
    list_channels_at(endpoint, trust, DIRECTOR_LIST_TIMEOUT).await
}

async fn list_channels_at(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
    timeout: Duration,
) -> Result<Vec<ChannelEntry>, AuthFailure> {
    #[derive(Deserialize)]
    struct ChannelsBody {
        channels: Vec<ChannelEntry>,
    }
    let bytes = get_timeout(endpoint, trust, "/v1/channels", timeout).await?;
    let body: ChannelsBody = serde_json::from_slice(&bytes)
        .map_err(|_| AuthFailure::Unavailable("channels response".into()))?;
    Ok(body.channels)
}

/// Why a development login cannot enter the selected channel.
/// Never substitutes another channel.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DevChannelReject {
    Missing,
    Down,
    Full,
    NoAddress,
}

/// The published row for `preferred`, or a refusal. Does not return a
/// different id when the requested one is missing, down, or full.
pub(crate) fn select_dev_channel(
    channels: &[ChannelEntry],
    preferred: u32,
) -> Result<&ChannelEntry, DevChannelReject> {
    let Some(channel) = channels.iter().find(|channel| channel.id == preferred) else {
        return Err(DevChannelReject::Missing);
    };
    match channel.status.as_deref() {
        Some("down") => return Err(DevChannelReject::Down),
        Some("full") => return Err(DevChannelReject::Full),
        _ => {}
    }
    if channel.address.is_empty() {
        return Err(DevChannelReject::NoAddress);
    }
    Ok(channel)
}

#[must_use]
pub(crate) fn directory_from_entries(
    entries: &[ChannelEntry],
) -> purgatory_protocol::ChannelDirectory {
    let mut channels: Vec<_> = entries
        .iter()
        .filter(|entry| purgatory_protocol::channel_id_valid(entry.id))
        .map(|entry| {
            let status = match entry.status.as_deref() {
                Some("full") => purgatory_protocol::ChannelDirectoryRowStatus::Full,
                Some("down") => purgatory_protocol::ChannelDirectoryRowStatus::Down,
                _ => {
                    if entry
                        .capacity
                        .zip(entry.players)
                        .is_some_and(|(cap, players)| cap > 0 && players >= cap)
                    {
                        purgatory_protocol::ChannelDirectoryRowStatus::Full
                    } else {
                        purgatory_protocol::ChannelDirectoryRowStatus::Up
                    }
                }
            };
            purgatory_protocol::ChannelDirectoryRow {
                id: entry.id,
                name: entry.name.clone(),
                // 0 means unknown on the wire when capacity is also 0; UI treats
                // missing auth fields as unknown via capacity == 0 && players == 0
                // only when both were absent — callers pass through Options.
                players: entry.players.unwrap_or(0),
                capacity: entry.capacity.unwrap_or(0),
                status,
            }
        })
        .collect();
    channels.sort_by_key(|row| row.id);
    channels.dedup_by_key(|row| row.id);
    let availability = if channels.is_empty() {
        purgatory_protocol::ChannelDirectoryAvailability::Unavailable
    } else {
        purgatory_protocol::ChannelDirectoryAvailability::Ok
    };
    purgatory_protocol::ChannelDirectory {
        availability,
        current_channel: 0,
        channels,
    }
}

async fn get_timeout(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
    path: &str,
    timeout: Duration,
) -> Result<Bytes, AuthFailure> {
    tokio::time::timeout(timeout, get_inner(endpoint, trust, path))
        .await
        .map_err(|_| AuthFailure::Unavailable("timed out".into()))?
}

async fn get_inner(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
    path: &str,
) -> Result<Bytes, AuthFailure> {
    let unavailable = |what: &str| AuthFailure::Unavailable(what.to_string());
    let resolved = tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port))
        .await
        .map_err(|_| unavailable("lookup"))?;
    let addr = connect_address(endpoint.tls, resolved).ok_or_else(|| {
        if endpoint.tls {
            unavailable("lookup")
        } else {
            unavailable("http:// host does not resolve to loopback")
        }
    })?;
    let tcp = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|_| unavailable("connect"))?;
    let host_header = if endpoint.host.contains(':') {
        format!("[{}]:{}", endpoint.host, endpoint.port)
    } else {
        format!("{}:{}", endpoint.host, endpoint.port)
    };
    let request = Request::get(path)
        .header(hyper::header::HOST, host_header)
        .header(hyper::header::ACCEPT, "application/json")
        .body(Full::new(Bytes::new()))
        .map_err(|_| unavailable("request"))?;
    if endpoint.tls {
        let mut config = trust
            .client_config(addr.ip())
            .map_err(|_| AuthFailure::Untrusted)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let name = rustls::pki_types::ServerName::try_from(endpoint.host.clone())
            .map_err(|_| unavailable("server name"))?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|_| AuthFailure::Untrusted)?;
        exchange(TokioIo::new(tls), request).await
    } else {
        exchange(TokioIo::new(tcp), request).await
    }
}

async fn post(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
    path: &str,
    body: String,
) -> Result<Bytes, AuthFailure> {
    tokio::time::timeout(AUTH_TIMEOUT, post_inner(endpoint, trust, path, body))
        .await
        .map_err(|_| AuthFailure::Unavailable("timed out".into()))?
}

async fn post_inner(
    endpoint: &AuthEndpoint,
    trust: &ServerTrust,
    path: &str,
    body: String,
) -> Result<Bytes, AuthFailure> {
    let unavailable = |what: &str| AuthFailure::Unavailable(what.to_string());
    let resolved = tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port))
        .await
        .map_err(|_| unavailable("lookup"))?;
    let addr = connect_address(endpoint.tls, resolved).ok_or_else(|| {
        if endpoint.tls {
            unavailable("lookup")
        } else {
            unavailable("http:// host does not resolve to loopback")
        }
    })?;
    let tcp = tokio::net::TcpStream::connect(addr)
        .await
        .map_err(|_| unavailable("connect"))?;
    let host_header = if endpoint.host.contains(':') {
        format!("[{}]:{}", endpoint.host, endpoint.port)
    } else {
        format!("{}:{}", endpoint.host, endpoint.port)
    };
    let request = Request::post(path)
        .header(hyper::header::HOST, host_header)
        .header(hyper::header::CONTENT_TYPE, "application/json")
        .header(hyper::header::ACCEPT, "application/json")
        .body(Full::new(Bytes::from(body)))
        .map_err(|_| unavailable("request"))?;
    if endpoint.tls {
        let mut config = trust
            .client_config(addr.ip())
            .map_err(|_| AuthFailure::Untrusted)?;
        config.alpn_protocols = vec![b"http/1.1".to_vec()];
        let name = rustls::pki_types::ServerName::try_from(endpoint.host.clone())
            .map_err(|_| unavailable("server name"))?;
        let tls = tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(name, tcp)
            .await
            .map_err(|_| AuthFailure::Untrusted)?;
        exchange(TokioIo::new(tls), request).await
    } else {
        exchange(TokioIo::new(tcp), request).await
    }
}

async fn exchange<T>(io: T, request: Request<Full<Bytes>>) -> Result<Bytes, AuthFailure>
where
    T: hyper::rt::Read + hyper::rt::Write + Unpin + Send + 'static,
{
    let unavailable = |what: &str| AuthFailure::Unavailable(what.to_string());
    let (mut sender, connection) = hyper::client::conn::http1::handshake(io)
        .await
        .map_err(|_| unavailable("handshake"))?;
    let driver = tokio::spawn(connection);
    let response = sender
        .send_request(request)
        .await
        .map_err(|_| unavailable("request"))?;
    let status = response.status();
    let bytes = Limited::new(response.into_body(), MAX_RESPONSE_BYTES)
        .collect()
        .await
        .map_err(|_| unavailable("response"))?
        .to_bytes();
    driver.abort();
    if status.is_success() {
        return Ok(bytes);
    }
    let code = serde_json::from_slice::<ErrorBody>(&bytes)
        .map(|body| body.error)
        .unwrap_or_else(|_| status.as_u16().to_string());
    if status.is_server_error() || status == StatusCode::SERVICE_UNAVAILABLE {
        Err(AuthFailure::Unavailable(code))
    } else {
        Err(AuthFailure::Rejected(code))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auth_urls_require_tls_off_loopback() {
        assert_eq!(
            AuthEndpoint::parse("http://127.0.0.1:7780").unwrap(),
            AuthEndpoint {
                tls: false,
                host: "127.0.0.1".into(),
                port: 7780
            }
        );
        assert!(AuthEndpoint::parse("http://localhost:7780/").is_ok());
        assert!(AuthEndpoint::parse("http://[::1]:7780").is_ok());
        assert!(AuthEndpoint::parse("http://auth.example.com:7780").is_err());
        assert!(AuthEndpoint::parse("http://10.0.0.5").is_err());
        let remote = AuthEndpoint::parse("https://auth.example.com").unwrap();
        assert_eq!(remote.port, 443);
        assert!(remote.tls);
        for bad in [
            "ftp://x",
            "https://",
            "https://user@host",
            "https://host/path",
            "https://host:notaport",
            "https://[::1",
        ] {
            assert!(AuthEndpoint::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn plain_http_connects_only_to_a_resolved_loopback_address() {
        let addr = |text: &str| text.parse::<SocketAddr>().unwrap();
        // `localhost` pointed at another host (hosts file, DNS): refused.
        assert_eq!(connect_address(false, [addr("203.0.113.7:7780")]), None);
        assert_eq!(connect_address(false, Vec::new()), None);
        // The loopback one is picked even when listed after another.
        assert_eq!(
            connect_address(false, [addr("203.0.113.7:7780"), addr("[::1]:7780")]),
            Some(addr("[::1]:7780"))
        );
        assert_eq!(
            connect_address(false, [addr("[::ffff:127.0.0.1]:7780")]),
            Some(addr("[::ffff:127.0.0.1]:7780")),
            "an IPv4-mapped loopback is loopback"
        );
        assert_eq!(
            connect_address(false, [addr("127.0.0.1:7780")]),
            Some(addr("127.0.0.1:7780"))
        );
        // TLS verifies the name, so any address will do.
        assert_eq!(
            connect_address(true, [addr("203.0.113.7:443")]),
            Some(addr("203.0.113.7:443"))
        );
    }

    fn entry(id: u32, address: &str, status: &str) -> ChannelEntry {
        ChannelEntry {
            id,
            name: format!("Channel {id}"),
            address: address.into(),
            server_name: "localhost".into(),
            players: Some(0),
            capacity: Some(2),
            status: Some(status.into()),
        }
    }

    #[test]
    fn dev_channel_selection_uses_only_the_requested_row() {
        let channels = vec![
            entry(1, "127.0.0.1:5001", "up"),
            entry(2, "127.0.0.1:5011", "up"),
        ];
        let chosen = select_dev_channel(&channels, 2).unwrap();
        assert_eq!(chosen.id, 2);
        assert_eq!(chosen.address, "127.0.0.1:5011");
        assert!(matches!(
            select_dev_channel(&channels, 9),
            Err(DevChannelReject::Missing)
        ));
        let mut full = channels.clone();
        full[1].status = Some("full".into());
        assert!(matches!(
            select_dev_channel(&full, 2),
            Err(DevChannelReject::Full)
        ));
        let mut down = channels.clone();
        down[1].status = Some("down".into());
        assert!(matches!(
            select_dev_channel(&down, 2),
            Err(DevChannelReject::Down)
        ));
        let mut bare = channels.clone();
        bare[1].address.clear();
        assert!(matches!(
            select_dev_channel(&bare, 2),
            Err(DevChannelReject::NoAddress)
        ));
    }

    #[test]
    fn director_url_is_loopback_only() {
        let local = AuthEndpoint::parse_director_url("http://127.0.0.1:7790").unwrap();
        assert!(!local.tls);
        assert_eq!(local.port, 7790);
        let err = AuthEndpoint::parse_director_url("http://10.1.1.1:7790").unwrap_err();
        assert!(err.contains("PURGATORY_DIRECTOR_URL"), "{err}");
        assert!(!err.contains("PURGATORY_AUTH_URL"), "{err}");
    }

    #[test]
    fn signed_in_debug_hides_the_token() {
        let signed = SignedIn {
            session_token: "pgt1.secret".into(),
            channels: Vec::new(),
        };
        assert!(!format!("{signed:?}").contains("secret"));
    }
}

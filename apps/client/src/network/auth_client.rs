//! Account service client (ADR-0079).
//!
//! `PURGATORY_AUTH_URL` (default `http://127.0.0.1:7780`) names the account
//! service. Plain `http` is accepted only for a loopback host; anything else
//! must be `https` and is verified with the same trust as the channel
//! endpoints ([`ServerTrust`]). The password goes only to this service, and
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

/// A channel the account service lists.
#[derive(Clone, Debug, Deserialize)]
pub(crate) struct ChannelEntry {
    #[allow(dead_code)] // shown by the channel list once it reads from here
    pub(crate) id: u32,
    pub(crate) name: String,
    pub(crate) address: String,
    pub(crate) server_name: String,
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
    let addr = tokio::net::lookup_host((endpoint.host.as_str(), endpoint.port))
        .await
        .map_err(|_| unavailable("lookup"))?
        .next()
        .ok_or_else(|| unavailable("lookup"))?;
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
    fn signed_in_debug_hides_the_token() {
        let signed = SignedIn {
            session_token: "pgt1.secret".into(),
            channels: Vec::new(),
        };
        assert!(!format!("{signed:?}").contains("secret"));
    }
}

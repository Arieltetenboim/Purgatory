//! Player-standing load bots enter through the Lobby. The readiness probe does not.

use std::net::SocketAddr;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

const LOBBY_URL_ENV: &str = "PURGATORY_LOBBY_URL";

#[derive(Clone, Debug)]
pub struct LobbySession {
    host: String,
    port: u16,
    id: String,
    generation: u64,
}

#[derive(Debug)]
pub struct GrantedEntry {
    pub address: SocketAddr,
    pub server_name: String,
    pub channel: u32,
    pub ticket: Vec<u8>,
    pub character_id: u64,
    pub session: LobbySession,
    open: bool,
}

/// One lost Welcome may reuse the same ticket. A refusal must not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TicketRetry {
    Again,
    Stop,
}

#[must_use]
pub fn same_ticket_retry(tries: u8, error: &str) -> TicketRetry {
    if tries >= 1 {
        return TicketRetry::Stop;
    }
    const LOST: &[&str] = &[
        "Welcome timeout",
        "entry timeout",
        "QUIC connect timeout",
        "QUIC connect failed",
        "connect error",
        "handshake_timeout",
        "quic_timeout",
        "quic_failed",
    ];
    if LOST.iter().any(|part| error.contains(part)) {
        TicketRetry::Again
    } else {
        TicketRetry::Stop
    }
}

impl GrantedEntry {
    /// Retire the Lobby session after Welcome or after the ticket is abandoned.
    pub async fn close(mut self) {
        if self.open {
            retire(&self.session).await;
            self.open = false;
        }
    }
}

impl Drop for GrantedEntry {
    fn drop(&mut self) {
        if !self.open {
            return;
        }
        self.open = false;
        let session = self.session.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                retire(&session).await;
            });
        }
    }
}

/// Closes the browsing session if admission never produces a grant.
struct OpenedSession {
    session: LobbySession,
    armed: bool,
}

impl OpenedSession {
    async fn close(mut self) {
        if self.armed {
            retire(&self.session).await;
            self.armed = false;
        }
    }
}

impl Drop for OpenedSession {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        self.armed = false;
        let session = self.session.clone();
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                retire(&session).await;
            });
        }
    }
}

/// Hub channel `n` listens on `5001 + 10 * (n - 1)`.
#[must_use]
pub fn channel_for_game_port(port: u16) -> Option<u32> {
    if port < 5001 {
        return None;
    }
    let delta = u32::from(port - 5001);
    if delta % 10 != 0 {
        return None;
    }
    let channel = 1 + delta / 10;
    (1..=9).contains(&channel).then_some(channel)
}

pub fn lobby_from_env() -> Result<(String, u16), String> {
    let value = std::env::var(LOBBY_URL_ENV).map_err(|_| lobby_missing())?;
    parse_loopback(value.trim()).ok_or_else(lobby_missing)
}

fn lobby_missing() -> String {
    "The Lobby address is not configured. Player bots do not connect directly to a channel.".into()
}

pub fn parse_loopback(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("http://")?;
    let (host, port) = rest.split_once(':')?;
    if host != "127.0.0.1" && host != "localhost" {
        return None;
    }
    let port = port.parse().ok()?;
    Some((host.to_string(), port))
}

/// Development login, one character, and one admission ticket for `channel`.
pub async fn admit_development(login: &str, channel: u32) -> Result<GrantedEntry, String> {
    let (host, port) = lobby_from_env()?;
    admit_development_at(&host, port, login, channel).await
}

pub async fn admit_development_at(
    host: &str,
    port: u16,
    login: &str,
    channel: u32,
) -> Result<GrantedEntry, String> {
    if login.contains(['"', '\\']) {
        return Err("development login is not usable".into());
    }
    let body = format!(r#"{{"kind":"dev","login":"{login}"}}"#);
    admit_opened(host, port, &body, login, channel).await
}

pub async fn admit_account(
    host: &str,
    port: u16,
    token: &str,
    login: &str,
    channel: u32,
) -> Result<GrantedEntry, String> {
    if token.contains(['"', '\\']) || token.chars().any(char::is_control) {
        return Err("lobby_token".into());
    }
    let body = format!(r#"{{"kind":"account","token":"{token}"}}"#);
    admit_opened(host, port, &body, login, channel).await
}

async fn admit_opened(
    host: &str,
    port: u16,
    body: &str,
    login: &str,
    channel: u32,
) -> Result<GrantedEntry, String> {
    let (status, text) = http(host, port, "POST", "/v1/sessions", Some(body)).await?;
    if status != 200 {
        return Err(format!("lobby session {status}: {}", error_code(&text)));
    }
    let mut opened = OpenedSession {
        session: session_from_open(host, port, &text)?,
        armed: true,
    };
    match finish_admission(&opened.session, channel, login).await {
        Ok(grant) => {
            opened.armed = false;
            Ok(grant)
        }
        Err(err) => {
            opened.close().await;
            Err(err)
        }
    }
}

async fn finish_admission(
    session: &LobbySession,
    channel: u32,
    login: &str,
) -> Result<GrantedEntry, String> {
    let intent = format!(
        r#"{{"generation":{},"channel":{channel}}}"#,
        session.generation
    );
    let (status, text) = http(
        &session.host,
        session.port,
        "POST",
        &format!("/v1/sessions/{}/intent", session.id),
        Some(&intent),
    )
    .await?;
    if status != 200 {
        return Err(format!("lobby intent {status}: {}", error_code(&text)));
    }
    let character_id = ensure_character(session, login).await?;
    let body = format!(r#"{{"character_id":{character_id}}}"#);
    let (status, text) = http(
        &session.host,
        session.port,
        "POST",
        &format!(
            "/v1/sessions/{}/enter?generation={}",
            session.id, session.generation
        ),
        Some(&body),
    )
    .await?;
    if status != 200 {
        return Err(format!("lobby admission {status}: {}", error_code(&text)));
    }
    parse_grant(session, &text, character_id)
}

async fn ensure_character(session: &LobbySession, login: &str) -> Result<u64, String> {
    let (status, text) = http(
        &session.host,
        session.port,
        "GET",
        &format!(
            "/v1/sessions/{}/roster?generation={}",
            session.id, session.generation
        ),
        None,
    )
    .await?;
    if status != 200 {
        return Err(format!("lobby roster {status}: {}", error_code(&text)));
    }
    let json: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "lobby roster was not json".to_string())?;
    if let Some(id) = json["characters"]
        .as_array()
        .and_then(|rows| rows.first())
        .and_then(|row| row["character_id"].as_u64())
        .filter(|id| *id > 0)
    {
        return Ok(id);
    }
    let hash = login.bytes().fold(0xcbf29ce484222325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x100000001b3)
    });
    let name = format!("B{:011}", hash % 100_000_000_000);
    let body = format!(r#"{{"generation":{},"name":"{name}"}}"#, session.generation);
    let (status, text) = http(
        &session.host,
        session.port,
        "POST",
        &format!("/v1/sessions/{}/characters", session.id),
        Some(&body),
    )
    .await?;
    if status != 200 && status != 201 {
        return Err(format!("lobby create {status}: {}", error_code(&text)));
    }
    let created: serde_json::Value =
        serde_json::from_str(&text).map_err(|_| "lobby create was not json".to_string())?;
    created["committed_character_id"]
        .as_u64()
        .filter(|id| *id > 0)
        .or_else(|| {
            created["characters"]
                .as_array()
                .and_then(|rows| rows.first())
                .and_then(|row| row["character_id"].as_u64())
        })
        .ok_or_else(|| "lobby create did not name a character".to_string())
}

pub async fn retire(session: &LobbySession) {
    let path = format!(
        "/v1/sessions/{}?generation={}",
        session.id, session.generation
    );
    let _ = http(&session.host, session.port, "DELETE", &path, None).await;
}

fn session_from_open(host: &str, port: u16, text: &str) -> Result<LobbySession, String> {
    let json: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "lobby session was not json".to_string())?;
    let id = json["session_id"]
        .as_str()
        .filter(|id| !id.is_empty())
        .ok_or_else(|| "lobby session id missing".to_string())?
        .to_string();
    let generation = json["generation"]
        .as_u64()
        .ok_or_else(|| "lobby generation missing".to_string())?;
    Ok(LobbySession {
        host: host.to_string(),
        port,
        id,
        generation,
    })
}

fn parse_grant(
    session: &LobbySession,
    text: &str,
    character_id: u64,
) -> Result<GrantedEntry, String> {
    let json: serde_json::Value =
        serde_json::from_str(text).map_err(|_| "lobby admission was not json".to_string())?;
    let channel = json["channel"].as_u64().unwrap_or(0) as u32;
    let address = json["address"].as_str().unwrap_or("").trim().to_string();
    let server_name = json["server_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let ticket = json["ticket"].as_str().unwrap_or("").trim().to_string();
    if channel == 0 || address.is_empty() || server_name.is_empty() || ticket.is_empty() {
        return Err("lobby admission was incomplete".into());
    }
    let address = address
        .parse()
        .map_err(|_| format!("lobby admission address {address}"))?;
    Ok(GrantedEntry {
        address,
        server_name,
        channel,
        ticket: ticket.into_bytes(),
        character_id,
        session: session.clone(),
        open: true,
    })
}

fn error_code(text: &str) -> String {
    serde_json::from_str::<serde_json::Value>(text)
        .ok()
        .and_then(|json| json["error"].as_str().map(str::to_string))
        .filter(|code| !code.is_empty())
        .unwrap_or_else(|| "rejected".into())
}

async fn http(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let body = body.unwrap_or("");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect((host, port)))
        .await
        .map_err(|_| "The Lobby is not reachable. Start the world and try again.".to_string())?
        .map_err(|_| "The Lobby is not reachable. Start the world and try again.".to_string())?;
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| "The Lobby connection closed.".to_string())?;
    let mut buf = Vec::new();
    loop {
        let mut chunk = [0u8; 1024];
        let read = match tokio::time::timeout(Duration::from_secs(3), stream.read(&mut chunk)).await
        {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(n)) => n,
            Ok(Err(_)) => break,
        };
        if buf.len() >= 64 * 1024 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
    }
    let text = String::from_utf8_lossy(&buf);
    let status = text
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    let payload = text
        .split_once("\r\n\r\n")
        .map(|(_, payload)| payload.to_string())
        .unwrap_or_default();
    Ok((status, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_lobby_is_not_a_channel_login() {
        let err = lobby_missing();
        assert!(err.contains("not configured"));
        assert!(err.contains("do not connect directly"));
        assert!(parse_loopback("").is_none());
        assert!(parse_loopback("http://203.0.113.8:7770").is_none());
        assert_eq!(
            parse_loopback("http://127.0.0.1:7770").unwrap(),
            ("127.0.0.1".into(), 7770)
        );
    }

    #[test]
    fn game_ports_map_to_channels_and_admin_ports_do_not() {
        assert_eq!(channel_for_game_port(5001), Some(1));
        assert_eq!(channel_for_game_port(5011), Some(2));
        assert_eq!(channel_for_game_port(5081), Some(9));
        assert_eq!(channel_for_game_port(5003), None);
        assert_eq!(channel_for_game_port(7770), None);
    }

    #[test]
    fn a_rejected_admission_keeps_the_lobby_error() {
        assert_eq!(error_code(r#"{"error":"lease_held"}"#), "lease_held");
        assert_eq!(error_code(r#"{"error":"channel_full"}"#), "channel_full");
        assert_eq!(
            error_code(r#"{"error":"not_development_login"}"#),
            "not_development_login"
        );
    }

    #[test]
    fn a_lost_welcome_retries_the_same_ticket_once() {
        assert_eq!(same_ticket_retry(0, "Welcome timeout"), TicketRetry::Again);
        assert_eq!(same_ticket_retry(0, "quic_timeout"), TicketRetry::Again);
        assert_eq!(
            same_ticket_retry(0, "QUIC connect failed"),
            TicketRetry::Again
        );
        assert_eq!(same_ticket_retry(1, "Welcome timeout"), TicketRetry::Stop);
        assert_eq!(
            same_ticket_retry(0, "lobby admission 409: channel_full"),
            TicketRetry::Stop
        );
        assert_eq!(
            same_ticket_retry(0, "server rejected the hello"),
            TicketRetry::Stop
        );
    }

    #[tokio::test]
    async fn a_failed_admission_closes_the_lobby_session() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        let server = tokio::spawn(async move {
            for _ in 0..4 {
                let Ok(Ok((mut sock, _))) =
                    tokio::time::timeout(Duration::from_secs(2), listener.accept()).await
                else {
                    break;
                };
                let mut buf = vec![0u8; 2048];
                let n = sock.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..n]).to_string();
                let line = text.lines().next().unwrap_or("").to_string();
                record.lock().expect("seen").push(line);
                let (status, body) = if text.starts_with("POST /v1/sessions ") {
                    (200, r#"{"session_id":"s1","generation":1}"#)
                } else if text.starts_with("DELETE ") {
                    (200, "{}")
                } else {
                    (403, r#"{"error":"unregistered"}"#)
                };
                let response = format!(
                    "HTTP/1.1 {status} OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = sock.write_all(response.as_bytes()).await;
            }
        });
        let err = admit_development_at("127.0.0.1", port, "l6c.bot", 1)
            .await
            .expect_err("intent must fail");
        assert!(err.contains("unregistered"), "{err}");
        server.abort();
        let lines = seen.lock().expect("seen").clone();
        assert!(
            lines.iter().any(|line| line.starts_with("DELETE ")),
            "{lines:?}"
        );
    }

    #[test]
    fn an_admission_grant_carries_the_ticket_and_not_a_dev_login() {
        let session = LobbySession {
            host: "127.0.0.1".into(),
            port: 7770,
            id: "sess".into(),
            generation: 3,
        };
        let grant = parse_grant(
            &session,
            r#"{"channel":2,"address":"127.0.0.1:5011","server_name":"ch-2","ticket":"pgt1.d1.ticket"}"#,
            44,
        )
        .unwrap();
        assert_eq!(grant.channel, 2);
        assert_eq!(grant.address, "127.0.0.1:5011".parse().unwrap());
        assert_eq!(grant.server_name, "ch-2");
        assert_eq!(grant.character_id, 44);
        assert_eq!(grant.ticket, b"pgt1.d1.ticket");
        assert!(
            parse_grant(
                &session,
                r#"{"channel":2,"address":"127.0.0.1:5011","server_name":"ch-2","ticket":""}"#,
                44,
            )
            .is_err()
        );
    }
}

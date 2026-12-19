//! Channel-change soak (MMO overhaul Phase 3, ADR-0081).
//!
//! Each bot is its own task: enter through the Lobby, then keep asking for a
//! channel change. A granted change (`TransferTo`) is followed by a reconnect
//! with the transfer ticket to the named channel; the time from `ChangeChannel`
//! to the target's `Welcome` is the transfer latency. While waiting, bots equip and unequip an item so
//! durable item commands overlap channel changes. A bot whose transfer fails
//! (a killed channel, a refused ticket) logs in again with its development
//! login on another channel and records how long that took.
//!
//! The run prints a JSON summary: transfers, latency p50/p95/max, refusals by
//! reason, failures and recoveries. Item conservation is checked outside, in
//! the database (`scripts/channel_soak.sh`).

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purgatory_common::{CharacterId, ContentId, ItemInstanceId};
use purgatory_protocol::{
    AbilityActivateRequest, AbilityCommandReject, ChangeChannel, ClientControl,
    DisconnectReasonCode, EquipRequest, HANDSHAKE_TIMEOUT, Hello, HelloCredential, InputCommand,
    MoveAxis, PROTOCOL_VERSION, ServerAbility, ServerControl, UnequipRequest,
};
use quinn::{Connection, Endpoint, SendStream};

use crate::prng::Lcg;
use crate::session::{read_server_control, write_client_control};

/// Item the soak toggles (equipped in the headwear slot, wire slot 0).
pub const TOGGLE_ITEM: ContentId = ContentId::from_raw(30000);
const HEADWEAR_SLOT: u8 = 0;
/// How long a bot waits for the answer to `ChangeChannel`.
const CHANGE_REPLY_TIMEOUT: Duration = Duration::from_secs(15);
/// Retry pace after a failed login.
const RELOGIN_BACKOFF: Duration = Duration::from_millis(1000);

#[derive(Clone, Debug)]
pub struct SoakConfig {
    /// Channel id and address, in order.
    pub channels: Vec<(u32, SocketAddr)>,
    pub bots: u32,
    pub duration: Duration,
    pub hold_min: Duration,
    pub hold_max: Duration,
    pub login_prefix: String,
    pub seed: u64,
    pub toggle_items: bool,
    /// Password-session token. When set, relogin uses it instead of a development login.
    pub session_token: Option<Vec<u8>>,
    /// Lobby that must resume that session before a channel hello.
    pub lobby_url: Option<String>,
    /// Auth service that issues a new password session after logout revokes one.
    pub auth_url: Option<String>,
    /// Password for `auth_url`. Not logged.
    pub password: Option<String>,
    /// Send one basic strike after each login. Only the cooldown scenario
    /// needs this. Other scenarios share a spawn, and a strike there damages
    /// another soak character.
    pub probe_strike: bool,
}

/// Parse `1=127.0.0.1:5001,2=127.0.0.1:5011`.
pub fn parse_channels(text: &str) -> Result<Vec<(u32, SocketAddr)>, String> {
    let mut out = Vec::new();
    for part in text.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        let (id, addr) = part
            .split_once('=')
            .ok_or_else(|| format!("channel entry {part:?} must be id=host:port"))?;
        let id: u32 = id
            .trim()
            .parse()
            .map_err(|_| format!("channel id {id:?} is not a number"))?;
        let addr: SocketAddr = addr
            .trim()
            .parse()
            .map_err(|_| format!("channel address {addr:?} is not ip:port"))?;
        out.push((id, addr));
    }
    if out.len() < 2 {
        return Err("a channel soak needs at least two channels".into());
    }
    Ok(out)
}

#[derive(Debug)]
pub struct SoakStats {
    pub logins: u64,
    pub login_failures: u64,
    pub change_requests: u64,
    pub transfers: u64,
    pub transfer_us: Vec<u64>,
    pub source_us: Vec<u64>,
    pub refused: BTreeMap<String, u64>,
    pub transfer_failed_disconnects: u64,
    pub ticket_failures: u64,
    pub connection_lost: u64,
    pub no_reply: u64,
    pub recoveries: u64,
    pub recovery_us: Vec<u64>,
    pub equip_sent: u64,
    pub equip_accepted: u64,
    pub equip_rejected: u64,
    pub ability_on_cooldown: u64,
    pub ability_accepted: u64,
    pub ability_other: u64,
    pub errors: BTreeMap<String, u64>,
    /// Milliseconds since soak start for each login failure / connect error.
    pub error_events: Vec<ErrorEvent>,
    /// Milliseconds since soak start for each ChangeChannel that did not
    /// complete as a successful transfer (refuse, no reply, lost, ticket fail).
    pub transfer_fail_events: Vec<ErrorEvent>,
    pub started: Instant,
}

#[derive(Clone, Debug)]
pub struct ErrorEvent {
    pub t_ms: u64,
    pub kind: String,
}

impl SoakStats {
    pub fn new(started: Instant) -> Self {
        Self {
            logins: 0,
            login_failures: 0,
            change_requests: 0,
            transfers: 0,
            transfer_us: Vec::new(),
            source_us: Vec::new(),
            refused: BTreeMap::new(),
            transfer_failed_disconnects: 0,
            ticket_failures: 0,
            connection_lost: 0,
            no_reply: 0,
            recoveries: 0,
            recovery_us: Vec::new(),
            equip_sent: 0,
            equip_accepted: 0,
            equip_rejected: 0,
            ability_on_cooldown: 0,
            ability_accepted: 0,
            ability_other: 0,
            errors: BTreeMap::new(),
            error_events: Vec::new(),
            transfer_fail_events: Vec::new(),
            started,
        }
    }

    fn error(&mut self, what: &str) {
        *self.errors.entry(what.to_string()).or_default() += 1;
        self.error_events.push(ErrorEvent {
            t_ms: us(self.started.elapsed()) / 1000,
            kind: what.to_string(),
        });
    }

    fn transfer_fail(&mut self, kind: &str) {
        self.transfer_fail_events.push(ErrorEvent {
            t_ms: us(self.started.elapsed()) / 1000,
            kind: kind.to_string(),
        });
    }

    /// Reject diagnostics: reason, request seq, last accepted seq, item state.
    /// Aggregated so soak.json stays compact while still distinguishing causes.
    fn equip_reject_diag(
        &mut self,
        reason: &str,
        seq: u32,
        last_accepted: Option<u32>,
        item: ItemState,
    ) {
        let last = last_accepted
            .map(|v| v.to_string())
            .unwrap_or_else(|| "none".into());
        let item = match item {
            ItemState::Unknown => "unknown".into(),
            ItemState::InBag(id) => format!("bag:{}", id.raw()),
            ItemState::Worn => "worn".into(),
        };
        self.error(&format!(
            "equip_{reason}|seq={seq}|last_accepted={last}|item={item}|site=bot_observe"
        ));
    }
}

pub fn percentile(sorted: &[u64], p: f64) -> u64 {
    if sorted.is_empty() {
        return 0;
    }
    let rank = ((p / 100.0) * (sorted.len() as f64)).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

fn ms(us: u64) -> f64 {
    us as f64 / 1000.0
}

impl SoakStats {
    pub fn summary_json(&self, wall: Duration) -> serde_json::Value {
        let mut transfer = self.transfer_us.clone();
        transfer.sort_unstable();
        let mut source = self.source_us.clone();
        source.sort_unstable();
        let mut recovery = self.recovery_us.clone();
        recovery.sort_unstable();
        serde_json::json!({
            "wall_secs": wall.as_secs_f64(),
            "logins": self.logins,
            "login_failures": self.login_failures,
            "change_requests": self.change_requests,
            "transfers": self.transfers,
            "transfer_ms": {
                "p50": ms(percentile(&transfer, 50.0)),
                "p95": ms(percentile(&transfer, 95.0)),
                "p99": ms(percentile(&transfer, 99.0)),
                "max": ms(transfer.last().copied().unwrap_or(0)),
            },
            "source_ms": {
                "p50": ms(percentile(&source, 50.0)),
                "p95": ms(percentile(&source, 95.0)),
                "max": ms(source.last().copied().unwrap_or(0)),
            },
            "refused": self.refused,
            "transfer_failed_disconnects": self.transfer_failed_disconnects,
            "ticket_failures": self.ticket_failures,
            "connection_lost": self.connection_lost,
            "no_reply": self.no_reply,
            "recoveries": self.recoveries,
            "recovery_ms": {
                "p50": ms(percentile(&recovery, 50.0)),
                "max": ms(recovery.last().copied().unwrap_or(0)),
            },
            "equip_sent": self.equip_sent,
            "equip_accepted": self.equip_accepted,
            "equip_rejected": self.equip_rejected,
            "ability_on_cooldown": self.ability_on_cooldown,
            "ability_accepted": self.ability_accepted,
            "ability_other": self.ability_other,
            "errors": self.errors,
            "error_events": self.error_events.iter().map(|e| serde_json::json!({
                "t_ms": e.t_ms,
                "kind": e.kind,
            })).collect::<Vec<_>>(),
            "transfer_fail_events": self.transfer_fail_events.iter().map(|e| serde_json::json!({
                "t_ms": e.t_ms,
                "kind": e.kind,
            })).collect::<Vec<_>>(),
        })
    }
}

/// One live connection with its character entered.
struct Live {
    connection: Connection,
    send: SendStream,
    control: tokio::sync::mpsc::Receiver<ServerControl>,
    channel: u32,
    character_id: CharacterId,
    /// Where the toggle item is, as far as this connection knows.
    item: ItemState,
    /// Equipment sequence numbers are per connection, from 1, without gaps.
    seq: u32,
    /// True after a sent Equip/Unequip until Accept or Reject. Overlapping
    /// toggles hit reserved/not-in-bag `InvalidRequest` on the durable path.
    equip_inflight: bool,
    /// Last equipment seq the server Accepted on this connection.
    last_accepted_seq: Option<u32>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum ItemState {
    /// No inventory seen yet.
    Unknown,
    InBag(ItemInstanceId),
    /// Not in the bag: worn (or absent; an unequip of an empty slot is
    /// refused harmlessly).
    Worn,
}

enum Credential {
    Dev,
    Session(Vec<u8>),
    Ticket(Vec<u8>),
}

/// What ended a hold.
enum HoldEnd {
    Transfer {
        channel: u32,
        address: SocketAddr,
        server_name: String,
        ticket: Vec<u8>,
        asked: Instant,
        source_us: u64,
    },
    Refused,
    Lost,
    Deadline,
}

pub async fn run(config: SoakConfig, endpoint: Endpoint) -> SoakStats {
    let started = Instant::now();
    let stats = Arc::new(Mutex::new(SoakStats::new(started)));
    let deadline = tokio::time::Instant::now() + config.duration;
    let config = Arc::new(config);
    let mut tasks = Vec::new();
    for bot in 0..config.bots {
        let stats = Arc::clone(&stats);
        let config = Arc::clone(&config);
        let endpoint = endpoint.clone();
        tasks.push(tokio::spawn(async move {
            // Spread logins so they do not all land in one tick.
            tokio::time::sleep(Duration::from_millis(u64::from(bot) * 50)).await;
            bot_loop(bot, &config, &endpoint, &stats, deadline).await;
        }));
    }
    for task in tasks {
        let _ = task.await;
    }
    Arc::try_unwrap(stats)
        .map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner()))
        .unwrap_or_else(|_| SoakStats::new(started))
}

fn record(stats: &Mutex<SoakStats>, f: impl FnOnce(&mut SoakStats)) {
    f(&mut stats.lock().unwrap_or_else(|e| e.into_inner()));
}

fn login_credential(session: &Option<Vec<u8>>) -> Credential {
    match session {
        Some(token) => Credential::Session(token.clone()),
        None => Credential::Dev,
    }
}

async fn http_post(base: &str, path: &str, body: &str) -> Result<(String, String), String> {
    let rest = base
        .strip_prefix("http://")
        .ok_or_else(|| "http_url".to_string())?;
    let (host, port) = rest
        .rsplit_once(':')
        .ok_or_else(|| "http_url".to_string())?;
    let port: u16 = port.parse().map_err(|_| "http_url".to_string())?;
    let request = format!(
        "POST {path} HTTP/1.1\r\nHost: {host}:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let mut stream = tokio::time::timeout(
        Duration::from_secs(3),
        tokio::net::TcpStream::connect((host, port)),
    )
    .await
    .map_err(|_| "http_timeout".to_string())?
    .map_err(|_| "http_connect".to_string())?;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    stream
        .write_all(request.as_bytes())
        .await
        .map_err(|_| "http_write".to_string())?;
    let mut buf = Vec::new();
    loop {
        let mut chunk = [0u8; 1024];
        let read = match tokio::time::timeout(Duration::from_secs(3), stream.read(&mut chunk)).await
        {
            Ok(Ok(0)) | Err(_) => break,
            Ok(Ok(n)) => n,
            Ok(Err(_)) => break,
        };
        if buf.len() >= 16 * 1024 {
            break;
        }
        buf.extend_from_slice(&chunk[..read]);
    }
    let text = String::from_utf8_lossy(&buf);
    let status = text.split_whitespace().nth(1).unwrap_or("0").to_string();
    let response = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    Ok((status, response))
}

async fn refresh_password(
    config: &SoakConfig,
    login: &str,
    token: &mut Vec<u8>,
) -> Result<(), String> {
    let (Some(auth), Some(password)) = (&config.auth_url, &config.password) else {
        return Err("auth_unconfigured".into());
    };
    if login.contains(['"', '\\']) || password.contains(['"', '\\']) {
        return Err("auth_login".into());
    }
    let body = format!(r#"{{"username":"{login}","password":"{password}"}}"#);
    let (status, response) = http_post(auth, "/v1/login", &body).await?;
    if status == "409" {
        return Err("auth_409".into());
    }
    if status != "200" {
        return Err(format!("auth_{status}"));
    }
    let parsed: serde_json::Value =
        serde_json::from_str(&response).map_err(|_| "auth_body".to_string())?;
    let next = parsed
        .get("session_token")
        .and_then(|value| value.as_str())
        .ok_or_else(|| "auth_body".to_string())?;
    if next.is_empty() {
        return Err("auth_body".into());
    }
    *token = next.as_bytes().to_vec();
    Ok(())
}

/// One basic-strike intent. A seeded cooldown must reject it; a character
/// with no cooldown may accept it. The reply is counted by [`observe`].
async fn probe_basic_strike(live: &mut Live, stats: &Mutex<SoakStats>) {
    let request = ClientControl::AbilityActivate(AbilityActivateRequest {
        seq: 1,
        input_epoch: 0,
        input_sequence: 1,
        ability_id: purgatory_common::ABILITY_BASIC_STRIKE,
        selected: None,
    });
    if write_client_control(&mut live.send, &request)
        .await
        .is_err()
    {
        record(stats, |s| s.ability_other += 1);
        return;
    }
    // The server answers once this input is acknowledged. Sequence 1 is the
    // anchor the activation already named.
    let input = ClientControl::Input(InputCommand {
        input_epoch: 0,
        sequence: 1,
        move_axis: MoveAxis::Neutral,
        jump_pressed: false,
        down_held: false,
        portal_held: false,
    });
    if write_client_control(&mut live.send, &input).await.is_err() {
        record(stats, |s| s.ability_other += 1);
    }
}

async fn bot_loop(
    bot: u32,
    config: &SoakConfig,
    endpoint: &Endpoint,
    stats: &Mutex<SoakStats>,
    deadline: tokio::time::Instant,
) {
    let login = format!("{}.{:04}", config.login_prefix, bot);
    let mut rng = Lcg::new(config.seed ^ (u64::from(bot) << 20) ^ 0x5eed);
    let mut index = (bot as usize) % config.channels.len();
    let (mut channel, mut address) = config.channels[index];
    let mut server_name = "localhost".to_string();
    let mut session_bytes = config.session_token.clone();
    let mut credential = login_credential(&session_bytes);
    let mut force_login = false;
    let mut known_character: Option<CharacterId> = None;
    // Set while a transfer is in flight: (asked at, source part).
    let mut pending: Option<(Instant, u64)> = None;
    // Set when a transfer failed: recovery clock.
    let mut recovering: Option<Instant> = None;
    while tokio::time::Instant::now() < deadline {
        if force_login
            && matches!(credential, Credential::Session(_))
            && let Some(token) = session_bytes.as_mut()
        {
            if let Err(err) = refresh_password(config, &login, token).await {
                record(stats, |s| {
                    s.login_failures += 1;
                    s.error(&err);
                });
                tokio::time::sleep(RELOGIN_BACKOFF).await;
                continue;
            }
            force_login = false;
            credential = Credential::Session(token.clone());
        }
        let entered = enter(
            endpoint,
            address,
            &server_name,
            &login,
            &credential,
            known_character,
            (channel, config.lobby_url.as_deref()),
        )
        .await;
        let mut live = match entered {
            Ok(live) => live,
            Err(err) => {
                let ticket = matches!(credential, Credential::Ticket(_));
                record(stats, |s| {
                    s.login_failures += 1;
                    if ticket {
                        s.ticket_failures += 1;
                        s.transfer_fail("ticket_failure");
                    }
                    s.error(&err);
                });
                if pending.take().is_some() || ticket {
                    recovering.get_or_insert_with(Instant::now);
                }
                if err.contains("unauthenticated") || err == "lobby_401" {
                    force_login = true;
                }
                // Log in again with the development login on another channel.
                credential = login_credential(&session_bytes);
                server_name = "localhost".into();
                index = (index + 1) % config.channels.len();
                (channel, address) = config.channels[index];
                tokio::time::sleep(RELOGIN_BACKOFF).await;
                continue;
            }
        };
        known_character = Some(live.character_id);
        if config.probe_strike {
            probe_basic_strike(&mut live, stats).await;
        }
        record(stats, |s| {
            s.logins += 1;
            if let Some((asked, source_us)) = pending.take() {
                s.transfers += 1;
                s.transfer_us.push(us(asked.elapsed()));
                s.source_us.push(source_us);
            }
            if let Some(started) = recovering.take() {
                s.recoveries += 1;
                s.recovery_us.push(us(started.elapsed()));
            }
        });
        // Change channel until one is granted or the connection ends.
        loop {
            let hold = range_duration(&mut rng, config.hold_min, config.hold_max);
            let end = hold_and_change(&mut live, config, &mut rng, hold, stats, deadline).await;
            match end {
                HoldEnd::Refused => continue,
                HoldEnd::Transfer {
                    channel: to,
                    address: to_address,
                    server_name: to_name,
                    ticket,
                    asked,
                    source_us,
                } => {
                    live.connection.close(0u32.into(), b"transfer");
                    pending = Some((asked, source_us));
                    credential = Credential::Ticket(ticket);
                    channel = to;
                    address = to_address;
                    server_name = to_name;
                    if let Some(i) = config.channels.iter().position(|(id, _)| *id == to) {
                        index = i;
                    }
                    break;
                }
                HoldEnd::Lost => {
                    recovering.get_or_insert_with(Instant::now);
                    credential = login_credential(&session_bytes);
                    server_name = "localhost".into();
                    index = (index + 1) % config.channels.len();
                    (channel, address) = config.channels[index];
                    tokio::time::sleep(RELOGIN_BACKOFF).await;
                    break;
                }
                HoldEnd::Deadline => {
                    // Normal logout: the server saves and releases.
                    let _ = live.send.finish();
                    live.connection.close(0u32.into(), b"done");
                    return;
                }
            }
        }
    }
}

fn lobby_status(err: &str) -> String {
    let Some(rest) = err.strip_prefix("lobby ") else {
        return err.to_string();
    };
    let Some(code) = rest
        .split_whitespace()
        .nth(1)
        .and_then(|word| word.strip_suffix(':'))
    else {
        return err.to_string();
    };
    if code.chars().all(|ch| ch.is_ascii_digit()) {
        format!("lobby_{code}")
    } else {
        err.to_string()
    }
}

async fn enter(
    endpoint: &Endpoint,
    address: SocketAddr,
    server_name: &str,
    login: &str,
    credential: &Credential,
    known_character: Option<CharacterId>,
    place: (u32, Option<&str>),
) -> Result<Live, String> {
    let (channel, lobby_url) = place;
    if let Credential::Ticket(ticket) = credential {
        return enter_channel(
            endpoint,
            address,
            server_name,
            login,
            HelloCredential::TransferTicket(ticket.clone()),
            known_character,
            (0, channel),
        )
        .await;
    }
    let Some(url) = lobby_url else {
        return Err("lobby_unconfigured".into());
    };
    let (host, port) =
        crate::lobby_entry::parse_loopback(url).ok_or_else(|| "lobby_unconfigured".to_string())?;
    let admitted = match credential {
        Credential::Dev => {
            crate::lobby_entry::admit_development_at(&host, port, login, channel).await
        }
        Credential::Session(token) => {
            let text = std::str::from_utf8(token).map_err(|_| "lobby_token".to_string())?;
            crate::lobby_entry::admit_account(&host, port, text, login, channel).await
        }
        Credential::Ticket(_) => {
            unreachable!("transfer tickets stay on the channel hello")
        }
    };
    let grant = match admitted {
        Ok(grant) => grant,
        Err(err) => return Err(lobby_status(&err)),
    };
    let mut tries = 0u8;
    let result = loop {
        match enter_channel(
            endpoint,
            grant.address,
            &grant.server_name,
            login,
            HelloCredential::AdmissionTicket(grant.ticket.clone()),
            Some(CharacterId::from_raw(grant.character_id)),
            (grant.channel, grant.channel),
        )
        .await
        {
            Ok(live) => break Ok(live),
            Err(err)
                if crate::lobby_entry::same_ticket_retry(tries, &err)
                    == crate::lobby_entry::TicketRetry::Again =>
            {
                tries += 1;
                continue;
            }
            Err(err) => break Err(err),
        }
    };
    grant.close().await;
    result
}

async fn enter_channel(
    endpoint: &Endpoint,
    address: SocketAddr,
    server_name: &str,
    login: &str,
    credential: HelloCredential,
    known_character: Option<CharacterId>,
    channels: (u32, u32),
) -> Result<Live, String> {
    let (enter_on, live_channel) = channels;
    let connecting = endpoint
        .connect(address, server_name)
        .map_err(|e| format!("connect: {e}"))?;
    let connection = tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting)
        .await
        .map_err(|_| "quic_timeout".to_string())?
        .map_err(|_| "quic_failed".to_string())?;
    let (mut send, mut recv) = connection
        .open_bi()
        .await
        .map_err(|_| "open_bi".to_string())?;
    write_client_control(
        &mut send,
        &ClientControl::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            client_build: format!("purgatory-channel-soak-{}", crate::version()),
            credential,
        }),
    )
    .await?;
    let ready = match read_handshake(&mut recv).await? {
        ServerControl::FrontendSessionReady(ready) => ready,
        ServerControl::Disconnect(reason) => return Err(format!("hello_{}", reason.code)),
        _ => return Err("hello_unexpected".into()),
    };
    let character_id = if let Some(id) = known_character {
        id
    } else {
        match ready.roster.first().map(|c| c.character_id) {
            Some(id) => id,
            None => {
                let hash = login.bytes().fold(0xcbf29ce484222325_u64, |h, b| {
                    (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
                });
                let name = format!("S{:011}", hash % 100_000_000_000);
                write_client_control(&mut send, &ClientControl::CreateCharacter { name }).await?;
                match read_handshake(&mut recv).await? {
                    ServerControl::CreateCharacterResult(
                        purgatory_protocol::CreateCharacterResult::Created { roster },
                    ) => roster.first().ok_or("empty_roster")?.character_id,
                    _ => return Err("create_failed".into()),
                }
            }
        }
    };
    write_client_control(
        &mut send,
        &ClientControl::EnterCharacter {
            character_id,
            channel: enter_on,
        },
    )
    .await?;
    let (tx, control) = tokio::sync::mpsc::channel(64);
    loop {
        match read_handshake(&mut recv).await? {
            ServerControl::Welcome(_) => break,
            ServerControl::EnterCharacterRejected(reason) => {
                return Err(format!("enter_{reason:?}"));
            }
            ServerControl::Disconnect(reason) => return Err(format!("enter_{}", reason.code)),
            // Owner messages sent with the entry (inventory, grants) go on.
            other => {
                let _ = tx.try_send(other);
            }
        }
    }
    // Control reader and replication drain.
    tokio::spawn(async move {
        while let Ok(message) = read_server_control(&mut recv).await {
            if tx.send(message).await.is_err() {
                break;
            }
        }
    });
    let drain = connection.clone();
    tokio::spawn(async move {
        while let Ok(mut stream) = drain.accept_uni().await {
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(Some(_)) = stream.read(&mut buf).await {}
            });
        }
    });
    Ok(Live {
        connection,
        send,
        control,
        channel: live_channel,
        character_id,
        item: ItemState::Unknown,
        seq: 0,
        equip_inflight: false,
        last_accepted_seq: None,
    })
}

async fn read_handshake(recv: &mut quinn::RecvStream) -> Result<ServerControl, String> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, read_server_control(recv))
        .await
        .map_err(|_| "handshake_timeout".to_string())?
}

/// Hold for `hold` (toggling the item), then ask for another channel and
/// wait for the answer.
async fn hold_and_change(
    live: &mut Live,
    config: &SoakConfig,
    rng: &mut Lcg,
    hold: Duration,
    stats: &Mutex<SoakStats>,
    deadline: tokio::time::Instant,
) -> HoldEnd {
    let until = (tokio::time::Instant::now() + hold).min(deadline);
    let mut toggle_at = tokio::time::Instant::now() + Duration::from_millis(700);
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(until) => break,
            _ = tokio::time::sleep_until(toggle_at), if config.toggle_items && !live.equip_inflight => {
                toggle_at = tokio::time::Instant::now() + Duration::from_millis(900 + below(rng, 800));
                if let Some(request) = toggle(live.item, &mut live.seq) {
                    record(stats, |s| s.equip_sent += 1);
                    if write_client_control(&mut live.send, &request).await.is_err() {
                        record(stats, |s| s.connection_lost += 1);
                        return HoldEnd::Lost;
                    }
                    live.equip_inflight = true;
                }
            }
            message = live.control.recv() => match message {
                Some(message) => {
                    if let Some(end) = observe(message, live, stats) {
                        return end;
                    }
                }
                None => {
                    record(stats, |s| s.connection_lost += 1);
                    return HoldEnd::Lost;
                }
            },
        }
    }
    if tokio::time::Instant::now() >= deadline {
        return HoldEnd::Deadline;
    }
    // Sometimes start a durable command right before the change, so the
    // server must wait for it. Only when no equip is already in flight.
    if config.toggle_items
        && !live.equip_inflight
        && below(rng, 3) == 0
        && let Some(request) = toggle(live.item, &mut live.seq)
    {
        record(stats, |s| s.equip_sent += 1);
        if write_client_control(&mut live.send, &request).await.is_ok() {
            live.equip_inflight = true;
        }
    }
    let others: Vec<u32> = config
        .channels
        .iter()
        .map(|(id, _)| *id)
        .filter(|id| *id != live.channel)
        .collect();
    let target = others[below(rng, others.len() as u64) as usize];
    let asked = Instant::now();
    record(stats, |s| s.change_requests += 1);
    if write_client_control(
        &mut live.send,
        &ClientControl::ChangeChannel(ChangeChannel { channel: target }),
    )
    .await
    .is_err()
    {
        record(stats, |s| {
            s.connection_lost += 1;
            s.transfer_fail("connection_lost");
        });
        return HoldEnd::Lost;
    }
    let reply_by = tokio::time::Instant::now() + CHANGE_REPLY_TIMEOUT;
    loop {
        let message = tokio::select! {
            _ = tokio::time::sleep_until(reply_by) => {
                record(stats, |s| {
                    s.no_reply += 1;
                    s.transfer_fail("no_reply");
                });
                live.connection.close(0u32.into(), b"no reply");
                return HoldEnd::Lost;
            }
            message = live.control.recv() => message,
        };
        let Some(message) = message else {
            record(stats, |s| {
                s.connection_lost += 1;
                s.transfer_fail("connection_lost");
            });
            return HoldEnd::Lost;
        };
        match message {
            ServerControl::TransferTo(transfer) => {
                let source_us = us(asked.elapsed());
                let Ok(address) = transfer.address.parse::<SocketAddr>() else {
                    record(stats, |s| {
                        s.error("bad_transfer_address");
                        s.transfer_fail("bad_transfer_address");
                    });
                    return HoldEnd::Lost;
                };
                return HoldEnd::Transfer {
                    channel: transfer.channel,
                    address,
                    server_name: transfer.server_name,
                    ticket: transfer.ticket,
                    asked,
                    source_us,
                };
            }
            ServerControl::ChangeChannelRejected(reason) => {
                record(stats, |s| {
                    *s.refused.entry(reason.as_str().to_string()).or_default() += 1;
                    s.transfer_fail(&format!("refused_{}", reason.as_str()));
                });
                return HoldEnd::Refused;
            }
            other => {
                if let Some(end) = observe(other, live, stats) {
                    return end;
                }
            }
        }
    }
}

fn toggle(item: ItemState, seq: &mut u32) -> Option<ClientControl> {
    let next = seq.wrapping_add(1);
    let request = match item {
        ItemState::Unknown => return None,
        ItemState::InBag(id) => ClientControl::Equip(EquipRequest {
            seq: next,
            slot: HEADWEAR_SLOT,
            item_instance_id: id,
        }),
        ItemState::Worn => ClientControl::Unequip(UnequipRequest {
            seq: next,
            slot: HEADWEAR_SLOT,
        }),
    };
    *seq = next;
    Some(request)
}

/// Apply an equipment Accept/Reject to local toggle state (testable without Quinn).
fn apply_equipment_result(
    item: &mut ItemState,
    equip_inflight: &mut bool,
    last_accepted_seq: &mut Option<u32>,
    stats: &Mutex<SoakStats>,
    seq: u32,
    accepted: bool,
    reason: Option<purgatory_protocol::EquipmentRejectReason>,
) {
    if accepted {
        *item = match *item {
            ItemState::InBag(_) => ItemState::Worn,
            // Unequip accepted: wait for Inventory before the next toggle.
            ItemState::Worn | ItemState::Unknown => ItemState::Unknown,
        };
        *equip_inflight = false;
        *last_accepted_seq = Some(seq);
        record(stats, |s| s.equip_accepted += 1);
        return;
    }
    let prior_item = *item;
    let last_accepted = *last_accepted_seq;
    *equip_inflight = false;
    let reason = reason
        .map(|r| format!("{r:?}"))
        .unwrap_or_else(|| "Unknown".into());
    record(stats, |s| {
        s.equip_rejected += 1;
        s.equip_reject_diag(&reason, seq, last_accepted, prior_item);
    });
}

/// Track the toggle item and equipment answers; end the hold on a close.
fn observe(message: ServerControl, live: &mut Live, stats: &Mutex<SoakStats>) -> Option<HoldEnd> {
    match message {
        ServerControl::Inventory(inventory) => {
            live.item = inventory
                .entries
                .iter()
                .find(|entry| entry.definition == TOGGLE_ITEM)
                .map_or(ItemState::Worn, |entry| {
                    ItemState::InBag(entry.item_instance_id)
                });
            None
        }
        ServerControl::Equipment(purgatory_protocol::ServerEquipment::Accepted { seq }) => {
            apply_equipment_result(
                &mut live.item,
                &mut live.equip_inflight,
                &mut live.last_accepted_seq,
                stats,
                seq,
                true,
                None,
            );
            None
        }
        ServerControl::Equipment(purgatory_protocol::ServerEquipment::Rejected { seq, reason }) => {
            apply_equipment_result(
                &mut live.item,
                &mut live.equip_inflight,
                &mut live.last_accepted_seq,
                stats,
                seq,
                false,
                Some(reason),
            );
            None
        }
        ServerControl::Ability(ServerAbility::Rejected { reason, .. }) => {
            record(stats, |s| {
                if reason == AbilityCommandReject::OnCooldown {
                    s.ability_on_cooldown += 1;
                } else {
                    s.ability_other += 1;
                }
            });
            None
        }
        ServerControl::Ability(ServerAbility::Accepted { .. }) => {
            record(stats, |s| s.ability_accepted += 1);
            None
        }
        ServerControl::Disconnect(reason) => {
            record(stats, |s| {
                if reason.code == DisconnectReasonCode::TransferFailed {
                    s.transfer_failed_disconnects += 1;
                    s.transfer_fail("transfer_failed_disconnect");
                } else {
                    s.connection_lost += 1;
                    s.error(&format!("disconnect_{}", reason.code));
                }
            });
            Some(HoldEnd::Lost)
        }
        _ => None,
    }
}

fn below(rng: &mut Lcg, n: u64) -> u64 {
    if n == 0 { 0 } else { rng.next_u64() % n }
}

fn range_duration(rng: &mut Lcg, min: Duration, max: Duration) -> Duration {
    let span = u64::try_from(max.saturating_sub(min).as_millis()).unwrap_or(0);
    min + Duration::from_millis(below(rng, span.saturating_add(1)))
}

fn us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_lists_parse_and_need_two_channels() {
        let channels = parse_channels("1=127.0.0.1:5001, 2=127.0.0.1:5011").unwrap();
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[1].0, 2);
        assert!(parse_channels("1=127.0.0.1:5001").is_err());
        assert!(parse_channels("x=127.0.0.1:5001,2=127.0.0.1:5011").is_err());
        assert!(parse_channels("1=nowhere,2=127.0.0.1:5011").is_err());
    }

    #[test]
    fn percentiles_use_nearest_rank() {
        let samples: Vec<u64> = (1..=100).collect();
        assert_eq!(percentile(&samples, 50.0), 50);
        assert_eq!(percentile(&samples, 95.0), 95);
        assert_eq!(percentile(&samples, 100.0), 100);
        assert_eq!(percentile(&[], 95.0), 0);
        assert_eq!(percentile(&[7], 95.0), 7);
    }

    #[test]
    fn the_toggle_follows_the_inventory() {
        let mut seq = 0;
        assert!(toggle(ItemState::Unknown, &mut seq).is_none());
        assert_eq!(seq, 0, "nothing sent, nothing spent");
        let id = ItemInstanceId::from_raw(9);
        assert!(matches!(
            toggle(ItemState::InBag(id), &mut seq),
            Some(ClientControl::Equip(EquipRequest { seq: 1, .. }))
        ));
        assert!(matches!(
            toggle(ItemState::Worn, &mut seq),
            Some(ClientControl::Unequip(UnequipRequest { seq: 2, .. }))
        ));
    }

    #[test]
    fn accept_flips_bag_to_worn_and_clears_inflight() {
        let id = ItemInstanceId::from_raw(9);
        let mut item = ItemState::InBag(id);
        let mut inflight = true;
        let mut last = None;
        let stats = Mutex::new(SoakStats::new(Instant::now()));
        apply_equipment_result(&mut item, &mut inflight, &mut last, &stats, 1, true, None);
        assert_eq!(item, ItemState::Worn);
        assert!(!inflight);
        assert_eq!(last, Some(1));
        assert_eq!(stats.lock().unwrap().equip_accepted, 1);
    }

    #[test]
    fn reject_records_seq_last_accepted_and_item() {
        let id = ItemInstanceId::from_raw(9);
        let mut item = ItemState::InBag(id);
        let mut inflight = true;
        let mut last = Some(2);
        let stats = Mutex::new(SoakStats::new(Instant::now()));
        apply_equipment_result(
            &mut item,
            &mut inflight,
            &mut last,
            &stats,
            3,
            false,
            Some(purgatory_protocol::EquipmentRejectReason::InvalidRequest),
        );
        assert!(!inflight);
        assert_eq!(last, Some(2), "reject does not advance last_accepted");
        let errors = &stats.lock().unwrap().errors;
        let key = errors
            .keys()
            .find(|k| k.contains("equip_InvalidRequest"))
            .expect("diag key");
        assert!(key.contains("seq=3"));
        assert!(key.contains("last_accepted=2"));
        assert!(key.contains("bag:9"));
        assert!(key.contains("site=bot_observe"));
    }

    #[test]
    fn toggle_is_skipped_while_unknown_after_unequip_accept() {
        let mut seq = 2;
        let mut item = ItemState::Worn;
        let mut inflight = true;
        let mut last = Some(1);
        let stats = Mutex::new(SoakStats::new(Instant::now()));
        apply_equipment_result(&mut item, &mut inflight, &mut last, &stats, 2, true, None);
        assert_eq!(item, ItemState::Unknown);
        assert!(toggle(item, &mut seq).is_none());
    }
}

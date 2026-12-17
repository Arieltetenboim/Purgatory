//! This process as one player channel (MMO overhaul Phase 3, ADR-0081).
//!
//! | Variable | Meaning |
//! |---|---|
//! | `PURGATORY_CHANNEL_ID` | channel number, 1..=99, default 1; claimed in `channel_generations` |
//! | `PURGATORY_CHANNEL_NAME` | shown in channel lists, default `Channel <id>` |
//! | `PURGATORY_CHANNEL_PUBLIC_ADDR` | `host:port` clients connect to, default the bind address (loopback when bound to any) |
//! | `PURGATORY_CHANNEL_SERVER_NAME` | TLS name clients verify, default `localhost` |
//! | `PURGATORY_CHANNEL_CAPACITY` | player cap the Director uses for arrivals, default 200 |
//! | `PURGATORY_DIRECTOR_URL` | World Director, `http://` loopback only; unset = no heartbeats, no channel change |
//! | `PURGATORY_DIRECTOR_SERVICE_TOKEN` | bearer token for the Director, required with the URL |
//! | `PURGATORY_DIRECTOR_PUBLIC_KEYS` | Director ticket keys; required with the URL (a listed channel must admit arrivals); unset without a URL = channel tickets refused |
//!
//! A channel change (protocol v37) runs in the connection task: freeze the
//! character, wait out a pending durable command, save under the lease, ask
//! the Director to move the lease, then either send `TransferTo` and remove
//! the character without a second save, or thaw it and refuse.
//!
//! Heartbeats stop for good once the channel generation is lost
//! (`channel_live` false): the Director then shows the channel down within
//! `CHANNEL_DOWN_AFTER` and login placement stops sending players to it.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use purgatory_protocol::{
    ChangeChannelRejection, ChannelDirectory, ChannelDirectoryAvailability, ChannelDirectoryRow,
    ChannelDirectoryRowStatus, ConnectionId, TransferTo, channel_id_valid,
};
use purgatory_world_link::{
    ChannelHeartbeat, ChannelState, DirectorClient, HEARTBEAT_INTERVAL, LinkError, TransferRequest,
    transfer_error,
};

use super::gameplay::{EnterError, GameplayTx};
use super::persist::PersistenceHandle;

/// Wait after arriving by transfer, and after a refused change, before another
/// change is accepted.
pub(crate) const CHANNEL_CHANGE_COOLDOWN: Duration = Duration::from_secs(5);
/// How long a change waits for a pending durable command to settle.
const PENDING_WAIT: Duration = Duration::from_secs(5);
const PENDING_POLL: Duration = Duration::from_millis(25);
/// Director request deadline during a change.
const DIRECTOR_TIMEOUT: Duration = Duration::from_secs(3);
const DEFAULT_CAPACITY: u32 = 200;

#[derive(Clone, Debug)]
struct DirectorySnapshot {
    availability: ChannelDirectoryAvailability,
    channels: Vec<ChannelDirectoryRow>,
}

/// Channel identity and Director link of this process.
#[derive(Debug)]
pub(crate) struct ChannelRuntime {
    pub id: u32,
    pub name: String,
    pub public_addr: String,
    pub server_name: String,
    pub capacity: u32,
    pub(super) population: std::sync::atomic::AtomicUsize,
    pub director: Option<DirectorClient>,
    /// Set once the channel generation is claimed; sent in heartbeats.
    generation: AtomicU64,
    /// Transfers that left this channel / failed ambiguously (diagnostics).
    pub transfers_out: AtomicU64,
    pub transfers_lost: AtomicU64,
    pub transfers_in: AtomicU64,
    /// Shared process-local directory for ListChannels / post-Welcome push.
    directory: std::sync::RwLock<DirectorySnapshot>,
}

impl ChannelRuntime {
    pub(crate) fn from_env(bind: SocketAddr) -> Result<Self, String> {
        Self::from_vars(bind, |key| std::env::var(key).ok())
    }

    pub(crate) fn from_vars(
        bind: SocketAddr,
        get: impl Fn(&str) -> Option<String>,
    ) -> Result<Self, String> {
        let get = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let id = match get("PURGATORY_CHANNEL_ID") {
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|id| channel_id_valid(*id))
                .ok_or("PURGATORY_CHANNEL_ID must be 1..=99")?,
            None => 1,
        };
        let name = get("PURGATORY_CHANNEL_NAME").unwrap_or_else(|| format!("Channel {id}"));
        let public_addr = get("PURGATORY_CHANNEL_PUBLIC_ADDR").unwrap_or_else(|| {
            if bind.ip().is_unspecified() {
                format!("127.0.0.1:{}", bind.port())
            } else {
                bind.to_string()
            }
        });
        let server_name =
            get("PURGATORY_CHANNEL_SERVER_NAME").unwrap_or_else(|| "localhost".into());
        for (key, value) in [
            ("PURGATORY_CHANNEL_NAME", &name),
            ("PURGATORY_CHANNEL_PUBLIC_ADDR", &public_addr),
            ("PURGATORY_CHANNEL_SERVER_NAME", &server_name),
        ] {
            if value.len() > purgatory_protocol::MAX_LABEL_BYTES {
                return Err(format!("{key} is longer than 64 bytes"));
            }
        }
        let capacity = match get("PURGATORY_CHANNEL_CAPACITY") {
            Some(raw) => raw
                .parse::<u32>()
                .ok()
                .filter(|cap| *cap >= 1)
                .ok_or("PURGATORY_CHANNEL_CAPACITY must be a positive number")?,
            None => DEFAULT_CAPACITY,
        };
        let director = match get("PURGATORY_DIRECTOR_URL") {
            Some(url) => {
                let token = get("PURGATORY_DIRECTOR_SERVICE_TOKEN")
                    .ok_or("PURGATORY_DIRECTOR_URL needs PURGATORY_DIRECTOR_SERVICE_TOKEN")?;
                // Without the ticket keys this channel would be listed by the
                // Director and then refuse every arrival.
                if get("PURGATORY_DIRECTOR_PUBLIC_KEYS").is_none() {
                    return Err(
                        "PURGATORY_DIRECTOR_URL needs PURGATORY_DIRECTOR_PUBLIC_KEYS (a channel without them refuses every arrival)"
                            .into(),
                    );
                }
                Some(
                    DirectorClient::new(&url, Some(token))
                        .map_err(|err| format!("PURGATORY_DIRECTOR_URL: {err}"))?
                        .with_timeout(DIRECTOR_TIMEOUT),
                )
            }
            None => None,
        };
        Ok(Self {
            id,
            directory: std::sync::RwLock::new(DirectorySnapshot {
                availability: ChannelDirectoryAvailability::Ok,
                channels: vec![ChannelDirectoryRow {
                    id,
                    name: name.clone(),
                    players: 0,
                    capacity,
                    status: ChannelDirectoryRowStatus::Up,
                }],
            }),
            name,
            public_addr,
            server_name,
            capacity,
            director,
            population: Default::default(),
            generation: AtomicU64::new(0),
            transfers_out: AtomicU64::new(0),
            transfers_lost: AtomicU64::new(0),
            transfers_in: AtomicU64::new(0),
        })
    }

    /// No Director, channel 1: the single-process default (tests).
    #[cfg(test)]
    pub(crate) fn standalone() -> Self {
        Self::from_vars(SocketAddr::from(([127, 0, 0, 1], 5001)), |_| None)
            .expect("default channel config")
    }

    pub(crate) fn set_generation(&self, generation: u64) {
        self.generation.store(generation, Ordering::Relaxed);
    }

    pub(crate) fn summary(&self) -> String {
        format!(
            "transfers_out={} transfers_lost={} transfers_in={}",
            self.transfers_out.load(Ordering::Relaxed),
            self.transfers_lost.load(Ordering::Relaxed),
            self.transfers_in.load(Ordering::Relaxed)
        )
    }

    /// Player-facing directory. Never includes addresses or credentials.
    pub(crate) fn directory_for_client(&self) -> ChannelDirectory {
        let snap = self
            .directory
            .read()
            .unwrap_or_else(|err| err.into_inner())
            .clone();
        ChannelDirectory {
            availability: snap.availability,
            current_channel: self.id,
            channels: snap.channels,
        }
    }

    fn store_directory(
        &self,
        availability: ChannelDirectoryAvailability,
        channels: Vec<ChannelDirectoryRow>,
    ) {
        if let Ok(mut guard) = self.directory.write() {
            guard.availability = availability;
            guard.channels = channels;
        }
    }

    fn local_directory_row(&self, players: u32) -> ChannelDirectoryRow {
        let status = if players >= self.capacity {
            ChannelDirectoryRowStatus::Full
        } else {
            ChannelDirectoryRowStatus::Up
        };
        ChannelDirectoryRow {
            id: self.id,
            name: self.name.clone(),
            players,
            capacity: self.capacity,
            status,
        }
    }

    async fn refresh_directory(&self, director: &DirectorClient, local_players: u32) {
        match director.channels().await {
            Ok(list) => {
                let mut channels = Vec::new();
                for row in list.channels {
                    if !channel_id_valid(row.id) {
                        continue;
                    }
                    let status = match row.status {
                        ChannelState::Up => ChannelDirectoryRowStatus::Up,
                        ChannelState::Full => ChannelDirectoryRowStatus::Full,
                        ChannelState::Down => ChannelDirectoryRowStatus::Down,
                    };
                    channels.push(ChannelDirectoryRow {
                        id: row.id,
                        name: row.name,
                        players: row.players,
                        capacity: row.capacity,
                        status,
                    });
                    if channels.len() >= purgatory_protocol::MAX_CHANNEL_DIRECTORY_ROWS {
                        break;
                    }
                }
                if channels.is_empty() {
                    channels.push(self.local_directory_row(local_players));
                }
                self.store_directory(ChannelDirectoryAvailability::Ok, channels);
            }
            Err(_) => {
                self.store_directory(
                    ChannelDirectoryAvailability::Unavailable,
                    vec![self.local_directory_row(local_players)],
                );
            }
        }
    }
}

/// Report this channel to the Director every [`HEARTBEAT_INTERVAL`] until
/// `stop` is set or the channel generation is lost (`channel_live` false).
pub(crate) fn spawn_heartbeat(
    channel: Arc<ChannelRuntime>,
    channel_live: Arc<AtomicBool>,
    stop: tokio::sync::watch::Receiver<bool>,
    persist: PersistenceHandle,
) -> Option<tokio::task::JoinHandle<()>> {
    let director = channel.director.clone()?;
    Some(tokio::spawn(heartbeat_loop(
        channel.clone(),
        director,
        move || channel.population.load(Ordering::Relaxed),
        channel_live,
        stop,
        Some(persist),
    )))
}

async fn heartbeat_loop(
    channel: Arc<ChannelRuntime>,
    director: DirectorClient,
    players: impl Fn() -> usize,
    channel_live: Arc<AtomicBool>,
    mut stop: tokio::sync::watch::Receiver<bool>,
    persist: Option<PersistenceHandle>,
) {
    let mut interval = tokio::time::interval(HEARTBEAT_INTERVAL);
    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut failing = false;
    loop {
        tokio::select! {
            _ = interval.tick() => {}
            _ = stop.changed() => break,
        }
        if *stop.borrow() {
            break;
        }
        // A channel that lost its generation admits nobody: stop reporting
        // so the Director shows it down instead of placing logins on it.
        if !channel_live.load(Ordering::Relaxed) {
            eprintln!(
                "PURGATORY director heartbeats stopped channel={}: the channel generation is lost",
                channel.id
            );
            break;
        }
        let players = players();
        let shown = u32::try_from(players).unwrap_or(u32::MAX);
        let slots = match &persist {
            Some(persist) => match persist.channel_slot_count(i64::from(channel.id)).await {
                Ok(count) => count,
                Err(err) => {
                    eprintln!(
                        "PURGATORY director heartbeat could not count reservations channel={}: {err}",
                        channel.id
                    );
                    // An unknown count must not make a full channel look open.
                    i64::from(channel.capacity)
                }
            },
            None => 0,
        };
        let heartbeat = ChannelHeartbeat {
            channel_id: channel.id,
            name: channel.name.clone(),
            address: channel.public_addr.clone(),
            server_name: channel.server_name.clone(),
            generation: channel.generation.load(Ordering::Relaxed),
            players: shown,
            capacity: channel.capacity,
            reserved: u32::try_from(slots)
                .unwrap_or(u32::MAX)
                .saturating_sub(shown),
        };
        match director.heartbeat(&heartbeat).await {
            Ok(()) if failing => {
                failing = false;
                println!(
                    "PURGATORY director heartbeat restored channel={}",
                    channel.id
                );
                channel
                    .refresh_directory(&director, heartbeat.players)
                    .await;
            }
            Ok(()) => {
                channel
                    .refresh_directory(&director, heartbeat.players)
                    .await;
            }
            Err(err) if !failing => {
                failing = true;
                eprintln!(
                    "PURGATORY director heartbeat failed channel={}: {err}",
                    channel.id
                );
                channel.store_directory(
                    ChannelDirectoryAvailability::Stale,
                    vec![channel.local_directory_row(heartbeat.players)],
                );
            }
            Err(_) => {
                channel.store_directory(
                    ChannelDirectoryAvailability::Stale,
                    vec![channel.local_directory_row(heartbeat.players)],
                );
            }
        }
    }
}

/// Who is changing channel.
pub(crate) struct Mover<'a> {
    pub login: &'a purgatory_common::DevLogin,
    pub account_id: u64,
    pub session_id: &'a str,
    pub connection_id: ConnectionId,
}

/// End of a channel change attempt.
#[derive(Debug)]
pub(crate) enum ChangeOutcome {
    /// Nothing moved; the character keeps playing here.
    Rejected(ChangeChannelRejection),
    /// The lease is on the target. The character has left `World`; send
    /// this and close the connection.
    Moved(TransferTo),
    /// The Director's answer was lost and the lease is no longer ours (or
    /// cannot be checked). The character has left `World` after its save;
    /// close with `TransferFailed`.
    Lost,
}

/// Run a channel change for an entered character.
pub(crate) async fn change_channel(
    channel: &ChannelRuntime,
    worker: &PersistenceHandle,
    tx: &GameplayTx,
    mover: &Mover<'_>,
    target: u32,
) -> ChangeOutcome {
    use ChangeChannelRejection as R;
    let Some(director) = &channel.director else {
        return ChangeOutcome::Rejected(R::Unavailable);
    };
    if !channel_id_valid(target) {
        return ChangeOutcome::Rejected(R::UnknownChannel);
    }
    if target == channel.id {
        return ChangeOutcome::Rejected(R::SameChannel);
    }
    let id = mover.connection_id;
    // 1. Freeze, waiting out a pending durable command.
    let give_up = tokio::time::Instant::now() + PENDING_WAIT;
    let frozen = loop {
        match tx.freeze_for_transfer(id).await {
            Ok(Err(EnterError::Pending)) if tokio::time::Instant::now() < give_up => {
                tokio::time::sleep(PENDING_POLL).await;
            }
            other => break other,
        }
    };
    let (authority, snapshot) = match frozen {
        Ok(Ok(handoff)) => handoff,
        Ok(Err(_)) | Err(()) => return ChangeOutcome::Rejected(R::Busy),
    };
    // 2. Save under the lease while the character is still here. From here
    // on a thaw adopts the saved revision: the database already holds it.
    let saved = snapshot.persistence_revision;
    if let Err(err) = worker
        .save_final_character_handoff(authority.clone(), snapshot)
        .await
    {
        eprintln!("PURGATORY channel change save failed; the character stays: {err}");
        thaw(tx, id, None).await;
        return ChangeOutcome::Rejected(R::StorageFailure);
    }
    // 3. Record the transfer id, then ask the Director. The database lock is
    // not held across that call. The move commits only if this id is still set.
    let transfer_id = match purgatory_auth_token::random_id_hex() {
        Ok(id) => id,
        Err(_) => {
            thaw(tx, id, Some(saved)).await;
            return ChangeOutcome::Rejected(R::StorageFailure);
        }
    };
    match worker
        .begin_transfer(authority.clone(), transfer_id.clone())
        .await
    {
        Ok(true) => {}
        Ok(false) => {
            let _ = tx.complete_transfer_stop(id, true, None).await;
            channel.transfers_lost.fetch_add(1, Ordering::Relaxed);
            return ChangeOutcome::Lost;
        }
        Err(err) => {
            eprintln!("PURGATORY channel change could not record the transfer: {err}");
            thaw(tx, id, Some(saved)).await;
            return ChangeOutcome::Rejected(R::StorageFailure);
        }
    }
    let request = TransferRequest {
        login: mover.login.as_str().to_string(),
        account_id: mover.account_id,
        session_id: mover.session_id.to_string(),
        character_id: authority.character_id.raw(),
        generation: authority.generation,
        from_channel: channel.id,
        to_channel: target,
        transfer_id: transfer_id.clone(),
    };
    match director.transfer(&request).await {
        Ok(grant) => {
            let transfer = TransferTo {
                channel: grant.channel,
                address: grant.address,
                server_name: grant.server_name,
                ticket: grant.ticket.into_bytes(),
            };
            if let Ok(Ok(())) = tx.complete_transfer_stop(id, true, None).await {
                channel.transfers_out.fetch_add(1, Ordering::Relaxed);
                return ChangeOutcome::Moved(transfer);
            }
            // The owner refused the stop (it lost the binding meanwhile).
            // The lease is the target's; this connection ends.
            channel.transfers_lost.fetch_add(1, Ordering::Relaxed);
            ChangeOutcome::Lost
        }
        Err(err) => {
            // A renew does not prove the lease stayed: it does not change the
            // generation, so a late move could still match. Clear the id only
            // when this process still holds that generation.
            let clear_refusal = matches!(
                &err,
                LinkError::Rejected { status, code }
                    if *status != 503
                        && !matches!(
                            code.as_str(),
                            transfer_error::LEASE_LOST | transfer_error::WRONG_HOLDER
                        )
            );
            let reason = match &err {
                LinkError::Rejected { code, .. } => match code.as_str() {
                    transfer_error::SAME_CHANNEL => R::SameChannel,
                    transfer_error::UNKNOWN_CHANNEL => R::UnknownChannel,
                    transfer_error::CHANNEL_DOWN => R::ChannelDown,
                    transfer_error::CHANNEL_FULL => R::ChannelFull,
                    _ => R::Unavailable,
                },
                _ => R::DirectorUnavailable,
            };
            if !clear_refusal {
                eprintln!(
                    "PURGATORY channel change: no proof the move was refused ({err}); checking the transfer"
                );
            }
            prove_transfer_and_finish(TransferProofAttempt {
                channel,
                worker,
                tx,
                id,
                authority,
                transfer_id: &transfer_id,
                saved,
                reason,
            })
            .await
        }
    }
}

struct TransferProofAttempt<'a> {
    channel: &'a ChannelRuntime,
    worker: &'a PersistenceHandle,
    tx: &'a GameplayTx,
    id: ConnectionId,
    authority: purgatory_persistence::LeaseAuthority,
    transfer_id: &'a str,
    saved: u64,
    reason: ChangeChannelRejection,
}

/// Clear the pending transfer when this process still holds the generation.
/// A storage failure is retried briefly and does not thaw: a late move must
/// not find the id still set, and a move that already won must not be undone.
async fn prove_transfer_and_finish(attempt: TransferProofAttempt<'_>) -> ChangeOutcome {
    use purgatory_persistence::TransferProof;
    for try_index in 0..3 {
        match attempt
            .worker
            .clear_transfer(attempt.authority.clone(), attempt.transfer_id.to_string())
            .await
        {
            Ok(TransferProof::StillHeld) => {
                thaw(attempt.tx, attempt.id, Some(attempt.saved)).await;
                return ChangeOutcome::Rejected(attempt.reason);
            }
            Ok(TransferProof::Lost) => {
                let _ = attempt
                    .tx
                    .complete_transfer_stop(attempt.id, true, None)
                    .await;
                attempt
                    .channel
                    .transfers_lost
                    .fetch_add(1, Ordering::Relaxed);
                return ChangeOutcome::Lost;
            }
            Err(err) => {
                eprintln!(
                    "PURGATORY channel change could not prove the transfer (attempt {}): {err}",
                    try_index + 1
                );
                if try_index < 2 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
            }
        }
    }
    ChangeOutcome::Rejected(ChangeChannelRejection::DirectorUnavailable)
}

async fn thaw(tx: &GameplayTx, id: ConnectionId, saved_revision: Option<u64>) {
    if !matches!(
        tx.complete_transfer_stop(id, false, saved_revision).await,
        Ok(Ok(()))
    ) {
        eprintln!("PURGATORY channel change could not thaw connection={id}");
    }
}

/// A cooldown rejection must not move the existing deadline. Rate-limit
/// refusals stay on the transport limiter and do not start a gameplay cooldown.
#[must_use]
pub(crate) fn restart_channel_change_cooldown(
    reason: ChangeChannelRejection,
    rate_limited: bool,
) -> bool {
    !rate_limited && reason != ChangeChannelRejection::Cooldown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cooldown_rejection_does_not_restart_the_deadline() {
        use std::time::{Duration, Instant};
        let start = Instant::now();
        let mut deadline = start + Duration::from_secs(5);
        let during = start + Duration::from_secs(1);
        for _ in 0..3 {
            assert!(!super::restart_channel_change_cooldown(
                ChangeChannelRejection::Cooldown,
                false
            ));
            if super::restart_channel_change_cooldown(ChangeChannelRejection::Cooldown, false) {
                deadline = during + super::CHANNEL_CHANGE_COOLDOWN;
            }
        }
        assert_eq!(deadline, start + Duration::from_secs(5));
        assert!(!super::restart_channel_change_cooldown(
            ChangeChannelRejection::Busy,
            true
        ));
        assert!(super::restart_channel_change_cooldown(
            ChangeChannelRejection::ChannelFull,
            false
        ));
        assert!(super::restart_channel_change_cooldown(
            ChangeChannelRejection::Unavailable,
            false
        ));
    }

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |key| {
            pairs
                .iter()
                .find(|(k, _)| *k == key)
                .map(|(_, v)| (*v).to_string())
        }
    }

    const BIND: SocketAddr = SocketAddr::V4(std::net::SocketAddrV4::new(
        std::net::Ipv4Addr::UNSPECIFIED,
        5002,
    ));

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    /// One scripted answer of the fake Director per accepted connection.
    enum Reply {
        Json(u16, &'static str),
        /// Close without an answer: the caller cannot tell what happened.
        Hangup,
    }

    /// A loopback HTTP/1.1 stand-in for the World Director. Records the
    /// request paths it was sent.
    async fn fake_director(replies: Vec<Reply>) -> (String, Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let record = seen.clone();
        tokio::spawn(async move {
            for reply in replies {
                let Ok((mut socket, _)) = listener.accept().await else {
                    return;
                };
                let mut request = Vec::new();
                let mut buf = [0u8; 4096];
                let head_end = loop {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break None;
                    }
                    request.extend_from_slice(&buf[..n]);
                    if let Some(at) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        break Some(at + 4);
                    }
                };
                let Some(head_end) = head_end else { continue };
                let head = String::from_utf8_lossy(&request[..head_end]).to_string();
                let length = head
                    .lines()
                    .find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-length")
                            .then(|| value.trim().parse::<usize>().ok())?
                    })
                    .unwrap_or(0);
                while request.len() < head_end + length {
                    let n = socket.read(&mut buf).await.unwrap_or(0);
                    if n == 0 {
                        break;
                    }
                    request.extend_from_slice(&buf[..n]);
                }
                let path = head
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                record.lock().unwrap().push(path);
                match reply {
                    Reply::Json(status, body) => {
                        let response = format!(
                            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = socket.write_all(response.as_bytes()).await;
                        let _ = socket.shutdown().await;
                    }
                    Reply::Hangup => drop(socket),
                }
            }
        });
        (url, seen)
    }

    fn linked_channel(url: &str) -> ChannelRuntime {
        let url = url.to_string();
        ChannelRuntime::from_vars(BIND, move |key| match key {
            "PURGATORY_CHANNEL_ID" => Some("1".into()),
            "PURGATORY_DIRECTOR_URL" => Some(url.clone()),
            "PURGATORY_DIRECTOR_SERVICE_TOKEN" => Some(TOKEN.into()),
            "PURGATORY_DIRECTOR_PUBLIC_KEYS" => Some("present".into()),
            _ => None,
        })
        .unwrap()
    }

    const CHARACTER: u64 = 21;
    const CONNECTION: u64 = 5;

    /// An entered, leased character at committed revision 2.
    fn entered_owner() -> super::super::gameplay::GameplayOwner {
        use purgatory_common::CharacterId;
        let mut owner = super::super::gameplay::GameplayOwner::new();
        let id = ConnectionId::from_raw(CONNECTION);
        owner
            .enter(
                id,
                purgatory_persistence::PersistentCharacter::new_default(CharacterId::from_raw(
                    CHARACTER,
                )),
                None,
                None,
            )
            .unwrap();
        owner.set_authority(
            id,
            purgatory_persistence::LeaseAuthority {
                login: purgatory_common::DevLogin::parse("dev.local").unwrap(),
                character_id: CharacterId::from_raw(CHARACTER),
                generation: 3,
            },
        );
        assert!(owner.begin_durable(id));
        owner.finish_durable(id, 2);
        owner
    }

    /// Persistence answer to a lease renewal after an unclear Director reply.
    #[derive(Clone, Copy)]
    enum Renew {
        NotAsked,
        Renewed,
        Lost,
    }

    /// Run one channel change to channel 2 against the fake Director,
    /// driving the gameplay owner and answering the save (committed) and,
    /// if asked, the renewal.
    async fn run_change(
        owner: &mut super::super::gameplay::GameplayOwner,
        director: Vec<Reply>,
        renew: Renew,
    ) -> (ChangeOutcome, Arc<ChannelRuntime>, Vec<String>) {
        use super::super::persist::ScriptedLinkCall;
        let (url, seen) = fake_director(director).await;
        let channel = Arc::new(linked_channel(&url));
        let (tx, mut life_rx, mut input_rx) = super::super::gameplay::gameplay_channels(8, 8);
        let (persist, mut calls) = PersistenceHandle::scripted_durable_for_test();
        let script = tokio::spawn(async move {
            match calls.recv_link().await {
                ScriptedLinkCall::Save { revision, reply } => {
                    assert_eq!(revision, 3, "the handoff snapshot is the next revision");
                    reply
                        .send(Ok(purgatory_persistence::SnapshotSaveOutcome {
                            applied: true,
                            ignored_stale: false,
                            health_applied: true,
                        }))
                        .unwrap();
                }
                _ => panic!("expected the handoff save"),
            }
            match calls.recv_link().await {
                ScriptedLinkCall::Begin { reply } => reply.send(Ok(true)).unwrap(),
                _ => panic!("expected the transfer id"),
            }
            match renew {
                Renew::NotAsked => {}
                Renew::Renewed | Renew::Lost => match calls.recv_link().await {
                    ScriptedLinkCall::Clear { reply } => {
                        let answer = if matches!(renew, Renew::Renewed) {
                            Ok(purgatory_persistence::TransferProof::StillHeld)
                        } else {
                            Ok(purgatory_persistence::TransferProof::Lost)
                        };
                        reply.send(answer).unwrap();
                    }
                    _ => panic!("expected the transfer proof"),
                },
            }
        });
        let change = tokio::spawn({
            let channel = channel.clone();
            async move {
                let login = purgatory_common::DevLogin::parse("dev.local").unwrap();
                let mover = Mover {
                    login: &login,
                    account_id: 0,
                    session_id: "",
                    connection_id: ConnectionId::from_raw(CONNECTION),
                };
                change_channel(&channel, &persist, &tx, &mover, 2).await
            }
        });
        let deadline = std::time::Instant::now() + Duration::from_secs(10);
        while !change.is_finished() {
            assert!(std::time::Instant::now() < deadline, "change timed out");
            owner.drain(&mut life_rx, &mut input_rx);
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        script.await.expect("persistence script");
        let outcome = change.await.unwrap();
        let seen = seen.lock().unwrap().clone();
        (outcome, channel, seen)
    }

    #[tokio::test]
    async fn a_refused_change_thaws_at_the_saved_revision() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, seen) = run_change(
            &mut owner,
            vec![Reply::Json(409, r#"{"error":"channel_full"}"#)],
            // The refusal still has to clear the transfer id before the thaw.
            Renew::Renewed,
        )
        .await;
        assert!(
            matches!(
                outcome,
                ChangeOutcome::Rejected(ChangeChannelRejection::ChannelFull)
            ),
            "{outcome:?}"
        );
        assert_eq!(seen, vec!["/v1/transfer".to_string()]);
        assert!(owner.contains_entity(entity), "the character stays");
        assert_eq!(
            owner.committed_revision_of(id),
            Some(3),
            "the thaw adopts the committed handoff save"
        );
        assert!(owner.begin_durable(id), "the thawed character plays on");
        assert_eq!(channel.transfers_out.load(Ordering::Relaxed), 0);
        assert_eq!(channel.transfers_lost.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn an_unclear_answer_with_a_renewed_lease_thaws() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, _) =
            run_change(&mut owner, vec![Reply::Hangup], Renew::Renewed).await;
        assert!(
            matches!(
                outcome,
                ChangeOutcome::Rejected(ChangeChannelRejection::DirectorUnavailable)
            ),
            "{outcome:?}"
        );
        assert!(owner.contains_entity(entity));
        assert_eq!(owner.committed_revision_of(id), Some(3));
        assert!(owner.begin_durable(id));
        assert_eq!(channel.transfers_lost.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn an_unclear_answer_with_a_lost_lease_leaves_world() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, _) = run_change(&mut owner, vec![Reply::Hangup], Renew::Lost).await;
        assert!(matches!(outcome, ChangeOutcome::Lost), "{outcome:?}");
        assert!(!owner.contains_entity(entity), "the character left World");
        assert_eq!(channel.transfers_lost.load(Ordering::Relaxed), 1);
        assert_eq!(channel.transfers_out.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn a_granted_change_moves_the_character_out() {
        let mut owner = entered_owner();
        let id = ConnectionId::from_raw(CONNECTION);
        let entity = owner.entity_of(id).unwrap();
        let (outcome, channel, _) = run_change(
            &mut owner,
            vec![Reply::Json(
                200,
                r#"{"channel":2,"address":"127.0.0.1:5011","server_name":"localhost","ticket":"pgt1.t","generation":4}"#,
            )],
            Renew::NotAsked,
        )
        .await;
        let ChangeOutcome::Moved(transfer) = outcome else {
            panic!("{outcome:?}");
        };
        assert_eq!(transfer.channel, 2);
        assert_eq!(transfer.address, "127.0.0.1:5011");
        assert!(!owner.contains_entity(entity));
        assert_eq!(channel.transfers_out.load(Ordering::Relaxed), 1);
    }

    #[tokio::test]
    async fn heartbeats_stop_once_the_channel_generation_is_lost() {
        let (url, seen) = fake_director(vec![
            Reply::Json(200, "{}"),
            Reply::Json(200, "{}"),
            Reply::Json(200, "{}"),
        ])
        .await;
        let channel = Arc::new(linked_channel(&url));
        let director = channel.director.clone().unwrap();
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);

        // A channel that is already lost never reports.
        let lost = Arc::new(AtomicBool::new(false));
        let quiet = tokio::spawn(heartbeat_loop(
            channel.clone(),
            director.clone(),
            || 0,
            lost,
            stop_rx.clone(),
            None,
        ));
        tokio::time::timeout(Duration::from_secs(5), quiet)
            .await
            .expect("a lost channel stops at once")
            .unwrap();
        assert!(seen.lock().unwrap().is_empty());

        // A live channel reports, and stops at the next beat after the loss.
        let live = Arc::new(AtomicBool::new(true));
        let beating = tokio::spawn(heartbeat_loop(
            channel.clone(),
            director,
            || 1,
            live.clone(),
            stop_rx,
            None,
        ));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while seen.lock().unwrap().is_empty() {
            assert!(std::time::Instant::now() < deadline, "no heartbeat");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        live.store(false, Ordering::Relaxed);
        tokio::time::timeout(HEARTBEAT_INTERVAL * 3, beating)
            .await
            .expect("heartbeats stop after the generation is lost")
            .unwrap();
        assert_eq!(
            seen.lock().unwrap().as_slice(),
            [
                "/v1/channels/heartbeat".to_string(),
                "/v1/channels".to_string(),
            ]
        );
    }

    #[test]
    fn channel_config_defaults_and_bounds() {
        let channel = ChannelRuntime::from_vars(BIND, vars(&[])).unwrap();
        assert_eq!(channel.id, 1);
        assert_eq!(channel.name, "Channel 1");
        assert_eq!(channel.public_addr, "127.0.0.1:5002");
        assert_eq!(channel.capacity, DEFAULT_CAPACITY);
        assert!(channel.director.is_none());
        let channel = ChannelRuntime::from_vars(
            BIND,
            vars(&[
                ("PURGATORY_CHANNEL_ID", "3"),
                ("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790"),
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN",
                    "0123456789abcdef0123456789abcdef",
                ),
                ("PURGATORY_DIRECTOR_PUBLIC_KEYS", "d1:key"),
            ]),
        )
        .unwrap();
        assert_eq!(channel.id, 3);
        assert!(channel.director.is_some());
        for bad in [
            &[("PURGATORY_CHANNEL_ID", "0")][..],
            &[("PURGATORY_CHANNEL_ID", "100")],
            &[("PURGATORY_CHANNEL_CAPACITY", "0")],
            &[("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790")],
            // A listed channel without the ticket keys would refuse every
            // arrival: refused at startup.
            &[
                ("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790"),
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN",
                    "0123456789abcdef0123456789abcdef",
                ),
            ],
            &[
                ("PURGATORY_DIRECTOR_URL", "http://10.1.1.1:7790"),
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN",
                    "0123456789abcdef0123456789abcdef",
                ),
            ],
        ] {
            assert!(
                ChannelRuntime::from_vars(BIND, vars(bad)).is_err(),
                "{bad:?}"
            );
        }
    }
}

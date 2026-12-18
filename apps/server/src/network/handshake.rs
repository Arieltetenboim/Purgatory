//! Hello / pre-game session handshake. All client bytes are untrusted.

use std::sync::Arc;
use std::time::Instant;

use quinn::{Connection, RecvStream, SendStream};

use purgatory_common::DevLogin;
use purgatory_protocol::{
    ClientControl, DEV_CHANNEL_MAX, DisconnectReason, DisconnectReasonCode, FrontendSessionReady,
    Hello, PROTOCOL_VERSION, ServerControl, ServerDatagram, decode_client_control,
    decode_client_datagram, encode_frame, encode_gameplay_frame, encode_server_control,
    encode_server_datagram, peek_frame_len, validate_hello,
};

use super::abuse::{
    ConnectionAbuse, ControlRateLimit, NetworkAbuseConfig, RateDecision, sanitize_log_text,
};
use super::connection_lifecycle::ConnectionLifecycleBook;
use super::gameplay::EnterError;
use super::gameplay::{GameplayTx, InputUpdate};
use super::network_pressure::NetworkPressureBook;
use super::replication::{ReplicationDrain, ReplicationPipe};
use super::session::{ConnectionSession, SessionLease};
use super::stats::ServerNetStats;

fn us(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

enum ControlReadError {
    Closed,
    Oversized,
    InvalidLength,
    Decode,
}

/// One decoded control frame, or the read error that ended or skipped it.
type ControlFrame = Result<ClientControl, ControlReadError>;

struct AccountOccupancyGuard {
    persist: super::persist::PersistenceHandle,
    login: DevLogin,
    /// `0` means this connection has not become the release owner.
    generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

impl Drop for AccountOccupancyGuard {
    fn drop(&mut self) {
        let persist = self.persist.clone();
        let login = self.login.clone();
        let generation = self.generation.load(std::sync::atomic::Ordering::Relaxed);
        if generation == 0 {
            return;
        }
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                release_account_until_settled(persist, login, generation).await;
            });
        }
    }
}

/// Release this connection's generation. `GameplayUnresolved` and a storage
/// error are retried until the character lease settles or a newer authority
/// makes this generation stale. A single ignored attempt is not release.
async fn release_account_until_settled(
    persist: super::persist::PersistenceHandle,
    login: DevLogin,
    generation: u64,
) {
    let mut delay = std::time::Duration::from_millis(200);
    for attempt in 1..=45 {
        match persist
            .release_account_occupancy(login.clone(), generation)
            .await
        {
            Ok(purgatory_persistence::ReleaseOccupancy::Released)
            | Ok(purgatory_persistence::ReleaseOccupancy::Stale) => return,
            Ok(purgatory_persistence::ReleaseOccupancy::GameplayUnresolved) | Err(_) => {
                if attempt == 45 {
                    eprintln!(
                        "PURGATORY account occupancy release still blocked login={} generation={generation}",
                        login.as_str()
                    );
                    return;
                }
                tokio::time::sleep(delay).await;
                delay = (delay * 2).min(std::time::Duration::from_secs(2));
            }
        }
    }
}

/// Capacity of the control-frame channel between the reader task and the
/// connection loop. Read-ahead is this plus the one frame the reader holds
/// while it waits in `send`: at most two control frames. Past that the reader
/// stops reading, so QUIC flow control still throttles a fast client.
const CONTROL_READ_AHEAD: usize = 1;

/// Cancel-safe framing for the control stream (Phase 0, B1; ADR-0085).
///
/// Quinn's `read_exact` is not cancel-safe: bytes it has consumed are lost if
/// its future is dropped. The connection loop is a `select!`, so a datagram,
/// replication wake or interact event that wins mid-frame used to drop part of
/// a control frame and misframe every later read. This task is now the only
/// code that awaits `read_exact` on the stream, and it is never a `select!`
/// branch. The loop selects on `mpsc::Receiver::recv`, which is cancel-safe.
struct ControlReader {
    rx: tokio::sync::mpsc::Receiver<ControlFrame>,
    task: tokio::task::JoinHandle<()>,
}

impl ControlReader {
    fn spawn(mut recv: RecvStream, stats: Arc<ServerNetStats>) -> Self {
        let (tx, rx) = tokio::sync::mpsc::channel(CONTROL_READ_AHEAD);
        let task = tokio::spawn(async move {
            loop {
                let frame = read_client_control(&mut recv, &stats).await;
                // A decode error consumed exactly one whole frame, so the
                // stream is still aligned and the loop decides (rate limit,
                // malformed budget) whether to continue. Every other error
                // leaves the stream unusable and ends the reader.
                let aligned = matches!(frame, Ok(_) | Err(ControlReadError::Decode));
                if tx.send(frame).await.is_err() || !aligned {
                    break;
                }
            }
        });
        Self { rx, task }
    }

    /// Cancel-safe: dropping this future loses no frame. A reader that has
    /// ended without reporting an error reads as a closed stream.
    async fn next(&mut self) -> ControlFrame {
        self.rx
            .recv()
            .await
            .unwrap_or(Err(ControlReadError::Closed))
    }
}

impl Drop for ControlReader {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) async fn handle_incoming(incoming: quinn::Incoming, ctx: super::IncomingDispatch) {
    let super::IncomingDispatch {
        sessions,
        ids,
        abuse,
        stats,
        gameplay,
        persist,
        lifecycle,
        pressure,
        channel_live,
        auth_keys,
        ticket_keys,
        channel,
        ..
    } = ctx;
    stats.enter_handshake();
    // ADR-0080: one deadline covers the QUIC handshake and the Hello, so a
    // peer that stalls the TLS handshake cannot hold an admission slot longer.
    let deadline = tokio::time::Instant::now() + abuse.handshake_timeout;
    let connection = match tokio::time::timeout_at(deadline, incoming).await {
        Ok(Ok(conn)) => conn,
        Ok(Err(_)) => {
            lifecycle.note_transport_accept_fail();
            stats.leave_handshake();
            return;
        }
        Err(_) => {
            lifecycle.note_transport_accept_fail();
            stats.leave_handshake();
            stats.note_reject(DisconnectReasonCode::HandshakeTimeout);
            return;
        }
    };
    let accept_at = Instant::now();
    lifecycle.note_transport_accept_ok();
    let remote = connection.remote_address();

    let handshake = tokio::time::timeout_at(deadline, handshake_streams(&connection, &stats)).await;
    let (mut send, recv, hello) = match handshake {
        Ok(Ok(parts)) => parts,
        Ok(Err(reason)) => {
            lifecycle.note_hello_fail();
            stats.leave_handshake();
            if reason.code == DisconnectReasonCode::Malformed && reason.detail == "oversize" {
                stats
                    .rejected_oversized
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            stats.note_reject(reason.code);
            println!(
                "handshake rejected {} reason={}",
                sanitize_log_text(&remote.to_string()),
                reason.code.as_str()
            );
            let _ = send_disconnect_best_effort(&connection, &reason).await;
            connection.close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
            return;
        }
        Err(_) => {
            lifecycle.note_hello_fail();
            stats.leave_handshake();
            stats.note_reject(DisconnectReasonCode::HandshakeTimeout);
            println!(
                "handshake rejected {} reason=handshake timeout",
                sanitize_log_text(&remote.to_string())
            );
            let reason = DisconnectReason::new(DisconnectReasonCode::HandshakeTimeout, "no hello");
            let _ = send_disconnect_best_effort(&connection, &reason).await;
            connection.close(
                DisconnectReasonCode::HandshakeTimeout.as_u8().into(),
                b"timeout",
            );
            return;
        }
    };

    let hello_at = Instant::now();
    lifecycle.note_hello_ok(us(accept_at.elapsed()));

    if let Err(reason) = validate_hello(&hello) {
        lifecycle.note_hello_fail();
        stats.leave_handshake();
        stats.note_reject(reason.code);
        println!(
            "handshake rejected {} reason={} detail={}",
            sanitize_log_text(&remote.to_string()),
            reason.code.as_str(),
            sanitize_log_text(&reason.detail)
        );
        let _ = write_server_control(&mut send, &ServerControl::Disconnect(reason.clone())).await;
        connection.close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
        return;
    }

    let tickets = ticket_keys.as_deref().map(|keys| super::auth::TicketCheck {
        keys,
        channel_id: channel.id,
        channel_generation: channel.claimed_generation(),
    });
    let identity = super::auth::resolve(
        &hello,
        &abuse,
        auth_keys.as_deref(),
        tickets,
        persist.as_ref(),
    )
    .await;
    let super::auth::Identity {
        login,
        readiness_probe,
        method,
        account_id,
        session_id,
        arrival,
        release_generation,
    } = match identity {
        Ok(identity) => identity,
        Err(super::auth::Refusal::Reject(reason)) => {
            lifecycle.note_hello_fail();
            stats.leave_handshake();
            stats.note_reject(reason.code);
            println!(
                "handshake rejected {} reason={} detail={}",
                sanitize_log_text(&remote.to_string()),
                reason.code.as_str(),
                sanitize_log_text(&reason.detail)
            );
            disconnect_flushed(&connection, &mut send, &reason).await;
            return;
        }
        Err(super::auth::Refusal::StorageUnavailable(err)) => {
            eprintln!(
                "PURGATORY identity check failed: {}",
                sanitize_log_text(&err)
            );
            lifecycle.note_hello_fail();
            stats.leave_handshake();
            connection.close(
                DisconnectReasonCode::ServerShutdown.as_u8().into(),
                b"storage unavailable",
            );
            return;
        }
    };
    let occupancy_generation = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(
        release_generation.unwrap_or(0),
    ));
    let _occupancy_guard = persist.clone().map(|handle| AccountOccupancyGuard {
        persist: handle,
        login: login.clone(),
        generation: std::sync::Arc::clone(&occupancy_generation),
    });
    let connection_id = ids.allocate();
    println!("handshake identity connection_id={connection_id} method={method}");

    // Historical gameplay integration fixtures opt in only in test binaries.
    // Shipping builds have no legacy entry route, regardless of client_build.
    #[cfg(test)]
    let legacy = hello.client_build.starts_with("legacy-test:");
    #[cfg(test)]
    let (replication, interact_rx, occupancy) = {
        let mut snap_rx = None;
        let mut occupancy = None;
        match (
            persist.as_ref().filter(|_| legacy),
            gameplay.as_ref().filter(|_| legacy),
        ) {
            (Some(persist), Some(tx)) => {
                let character = match persist.resolve(login.clone()).await {
                    Ok(character) => character,
                    Err(err) => {
                        eprintln!("PURGATORY persist resolve failed: {err}");
                        lifecycle.note_enter_fail();
                        stats.leave_handshake();
                        let reason =
                            DisconnectReason::new(DisconnectReasonCode::Malformed, "identity");
                        stats.note_reject(reason.code);
                        let _ = write_server_control(
                            &mut send,
                            &ServerControl::Disconnect(reason.clone()),
                        )
                        .await;
                        connection
                            .close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
                        return;
                    }
                };
                let (pipe, wake_rx) = ReplicationPipe::new();
                let drain = pipe.drain();
                let (interact_tx, interact_rx) = tokio::sync::mpsc::channel(16);
                match tx
                    .enter(connection_id, character, Some(pipe), Some(interact_tx))
                    .await
                {
                    Ok(Ok(())) => {
                        occupancy = Some(OccupancyLease::new(tx.clone(), connection_id));
                        snap_rx = Some((drain, wake_rx, interact_rx));
                    }
                    Ok(Err(EnterError::Occupied)) => {
                        lifecycle.note_enter_fail();
                        stats.leave_handshake();
                        let reason = DisconnectReason::new(
                            DisconnectReasonCode::AlreadyConnected,
                            "character",
                        );
                        stats.note_reject(reason.code);
                        let _ = write_server_control(
                            &mut send,
                            &ServerControl::Disconnect(reason.clone()),
                        )
                        .await;
                        connection
                            .close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
                        return;
                    }
                    Ok(Err(_)) | Err(()) => {
                        lifecycle.note_enter_fail();
                        stats.leave_handshake();
                        let reason =
                            DisconnectReason::new(DisconnectReasonCode::Malformed, "enter");
                        stats.note_reject(reason.code);
                        let _ = write_server_control(
                            &mut send,
                            &ServerControl::Disconnect(reason.clone()),
                        )
                        .await;
                        connection
                            .close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
                        return;
                    }
                }
            }
            (None, Some(tx)) => {
                let (pipe, wake_rx) = ReplicationPipe::new();
                let drain = pipe.drain();
                let (interact_tx, interact_rx) = tokio::sync::mpsc::channel(16);
                if !tx.attach_with_snapshots(connection_id, Some(pipe), Some(interact_tx)) {
                    stats
                        .lifecycle_handoff_dropped
                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                } else {
                    occupancy = Some(OccupancyLease::new(tx.clone(), connection_id));
                }
                snap_rx = Some((drain, wake_rx, interact_rx));
            }
            _ => {}
        }

        let (replication, interact_rx) = match snap_rx {
            Some((pipe, wake, i)) => (Some((pipe, wake)), Some(i)),
            None => (None, None),
        };
        (replication, interact_rx, occupancy)
    };
    let roster = if readiness_probe {
        Vec::new()
    } else {
        match &persist {
            Some(worker) => match worker.roster(login.clone()).await {
                Ok(roster) => roster,
                Err(err) => {
                    eprintln!("PURGATORY roster failed: {err}");
                    stats.leave_handshake();
                    connection.close(
                        DisconnectReasonCode::ServerShutdown.as_u8().into(),
                        b"storage unavailable",
                    );
                    return;
                }
            },
            None => Vec::new(),
        }
    };
    let ready = FrontendSessionReady {
        connection_id,
        roster,
    };
    let response = ServerControl::FrontendSessionReady(ready);
    #[cfg(test)]
    let response = if legacy {
        ServerControl::Welcome(purgatory_protocol::Welcome {
            protocol_version: PROTOCOL_VERSION,
            connection_id,
            server_tick_rate: purgatory_simulation::TICK_RATE_HZ,
            server_label: "test-only legacy entry".into(),
        })
    } else {
        response
    };
    if write_server_control(&mut send, &response).await.is_err() {
        lifecycle.note_welcome_fail();
        stats.leave_handshake();
        stats
            .total_rejected
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        println!(
            "handshake rejected {} reason=welcome write failed",
            sanitize_log_text(&remote.to_string())
        );
        connection.close(0u32.into(), b"welcome");
        return;
    }
    let welcome_at = Instant::now();
    lifecycle.note_welcome_ok(us(hello_at.elapsed()));

    stats.leave_handshake();
    stats
        .total_accepted
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);

    let session = ConnectionSession {
        connection_id,
        protocol_version: PROTOCOL_VERSION,
        connected_since: Instant::now(),
        remote,
    };
    let lease = SessionLease::insert(sessions, session.clone());
    // A same-process reconnect can close this connection from its own task
    // if this task does not act on the supersede notice in time.
    let closable = connection.clone();
    lease.set_closer(super::session::ConnectionCloser::new(move || {
        closable.close(
            DisconnectReasonCode::AlreadyConnected.as_u8().into(),
            DisconnectReasonCode::AlreadyConnected.as_str().as_bytes(),
        );
    }));
    lifecycle.note_session_accepted(us(welcome_at.elapsed()));
    stats
        .session_created
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    println!(
        "handshake accepted connection_id={} protocol={}",
        session.connection_id, session.protocol_version
    );

    serve_connection(LiveSession {
        connection,
        send,
        recv,
        session,
        lease,
        abuse_cfg: abuse,
        stats,
        gameplay,
        #[cfg(not(test))]
        replication: None,
        #[cfg(not(test))]
        interact_rx: None,
        #[cfg(test)]
        replication,
        #[cfg(test)]
        interact_rx,
        #[cfg(test)]
        occupancy,
        #[cfg(not(test))]
        occupancy: None,
        login,
        readiness_probe,
        account_id,
        session_id,
        arrival,
        channel,
        persist,
        lifecycle,
        pressure,
        channel_live,
        account_generation: release_generation,
        account_holder: release_generation
            .map(|_| purgatory_persistence::stable_process_holder("channel")),
        occupancy_generation,
    })
    .await;
}

/// Releases character occupancy if the connection task is dropped before
/// the normal `send_detach` teardown (panic, abort, or skipped await).
struct OccupancyLease {
    tx: GameplayTx,
    id: purgatory_protocol::ConnectionId,
    armed: bool,
}

impl OccupancyLease {
    fn new(tx: GameplayTx, id: purgatory_protocol::ConnectionId) -> Self {
        Self {
            tx,
            id,
            armed: true,
        }
    }
}

impl Drop for OccupancyLease {
    fn drop(&mut self) {
        if !self.armed {
            return;
        }
        if self.tx.try_detach(self.id) {
            return;
        }
        let tx = self.tx.clone();
        let id = self.id;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = tx.send_detach(id).await;
            });
        }
    }
}

/// Thaws the old session of a same-process reconnect if the reconnecting task
/// is dropped between the owner's freeze reply and its own
/// `CompleteReconnectStop` (for example while the handoff save is in flight).
/// Without it the old binding stays frozen, taking no player actions, until
/// its connection ends. The thaw is `saved: false`: a save that did commit
/// before the drop is not adopted by the thawed binding (it keeps its older
/// revision), which is the cost of not leaving the character frozen.
struct ReconnectThaw {
    tx: GameplayTx,
    old_connection: purgatory_protocol::ConnectionId,
    armed: bool,
}

impl ReconnectThaw {
    fn new(tx: GameplayTx, old_connection: purgatory_protocol::ConnectionId) -> Self {
        Self {
            tx,
            old_connection,
            armed: true,
        }
    }

    /// The stop command was delivered; the owner now decides the outcome.
    fn disarm(&mut self) {
        self.armed = false;
    }
}

impl Drop for ReconnectThaw {
    fn drop(&mut self) {
        if !self.armed || self.tx.try_thaw_reconnect(self.old_connection) {
            return;
        }
        let tx = self.tx.clone();
        let old = self.old_connection;
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let _ = tx.send_thaw_reconnect(old).await;
            });
        }
    }
}

struct LiveSession {
    connection: Connection,
    send: SendStream,
    recv: RecvStream,
    session: ConnectionSession,
    lease: SessionLease,
    abuse_cfg: NetworkAbuseConfig,
    stats: Arc<ServerNetStats>,
    gameplay: Option<GameplayTx>,
    replication: Option<(ReplicationDrain, tokio::sync::watch::Receiver<u64>)>,
    interact_rx: Option<tokio::sync::mpsc::Receiver<ServerControl>>,
    occupancy: Option<OccupancyLease>,
    login: DevLogin,
    readiness_probe: bool,
    account_id: u64,
    session_id: String,
    arrival: Option<super::auth::Arrival>,
    channel: Arc<super::channel::ChannelRuntime>,
    persist: Option<super::persist::PersistenceHandle>,
    lifecycle: Arc<ConnectionLifecycleBook>,
    pressure: Arc<NetworkPressureBook>,
    channel_live: Arc<std::sync::atomic::AtomicBool>,
    account_generation: Option<u64>,
    account_holder: Option<String>,
    occupancy_generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
}

async fn handshake_streams(
    connection: &Connection,
    stats: &ServerNetStats,
) -> Result<(SendStream, RecvStream, Hello), DisconnectReason> {
    let (send, mut recv) = connection
        .accept_bi()
        .await
        .map_err(|_| DisconnectReason::new(DisconnectReasonCode::Malformed, "no control stream"))?;
    let control = match read_client_control(&mut recv, stats).await {
        Ok(msg) => msg,
        Err(ControlReadError::Oversized) => {
            return Err(DisconnectReason::new(
                DisconnectReasonCode::Malformed,
                "oversize",
            ));
        }
        Err(_) => {
            return Err(DisconnectReason::new(
                DisconnectReasonCode::Malformed,
                "handshake",
            ));
        }
    };
    let ClientControl::Hello(hello) = control else {
        return Err(DisconnectReason::new(
            DisconnectReasonCode::UnexpectedMessage,
            "handshake",
        ));
    };
    Ok((send, recv, hello))
}

/// How long the source channel waits for a client to read `TransferTo` and
/// close before it closes the connection itself.
const TRANSFER_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// How long a superseded connection has to act on its `AlreadyConnected`
/// notice (receive it and close itself) before the new connection's task
/// closes it from outside.
const SUPERSEDE_DELIVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Make sure the connection a same-process reconnect superseded goes away.
///
/// The owner queues the `AlreadyConnected` notice with `try_send`. If the old
/// connection's event queue was full it hands the sender back
/// (`undelivered`), and this task delivers the notice with an awaited send.
/// Either way the old task may never act on it: it can be parked in a write
/// to a peer that stopped reading. So after `grace`, if the old connection is
/// still in the session table, it is closed through its registered
/// [`ConnectionCloser`](super::session::ConnectionCloser), which fails the
/// parked write and ends that task. Runs off the admission path, so a slow
/// old connection cannot delay the new one.
fn supervise_supersede(
    undelivered: super::gameplay::UndeliveredSupersede,
    old_connection: purgatory_protocol::ConnectionId,
    sessions: Arc<std::sync::Mutex<super::session::SessionTable>>,
    grace: std::time::Duration,
) {
    tokio::spawn(async move {
        let deadline = tokio::time::Instant::now() + grace;
        if let Some(old_events) = undelivered {
            // Delivered, timed out, or the old task already ended (closed).
            // The sender is dropped here, so the old loop sees its queue end.
            let _ = tokio::time::timeout_at(
                deadline,
                old_events.send(super::gameplay::superseded_disconnect()),
            )
            .await;
        }
        tokio::time::sleep_until(deadline).await;
        let closer = super::session::lock_sessions(&sessions).closer(old_connection);
        if let Some(closer) = closer {
            eprintln!(
                "PURGATORY reconnect: connection {old_connection} was still open {}s after it was superseded; closing it",
                grace.as_secs()
            );
            closer.close();
        }
    });
}

/// A ticket already checked at Hello.
enum PresentedTicket {
    /// Channel ticket: lease generation and this channel.
    Transfer {
        generation: u64,
        channel: i64,
        jti: String,
    },
    /// Admission ticket: committed here, together with the Lobby occupancy.
    Admission { jti: String, credential_id: String },
}

/// `arrival`: a ticket checked at Hello. A channel ticket takes over the lease
/// the Director moved here. An admission ticket commits the first lease.
#[allow(clippy::too_many_arguments)]
async fn activate_owned_character(
    worker: &super::persist::PersistenceHandle,
    tx: &GameplayTx,
    login: &DevLogin,
    connection_id: purgatory_protocol::ConnectionId,
    character_id: purgatory_common::CharacterId,
    requested_channel: u32,
    channel_live: &std::sync::atomic::AtomicBool,
    sessions: &Arc<std::sync::Mutex<super::session::SessionTable>>,
    arrival: Option<PresentedTicket>,
    occupancy: Option<purgatory_persistence::OccupancyBind>,
) -> Result<
    (
        ReplicationDrain,
        tokio::sync::watch::Receiver<u64>,
        tokio::sync::mpsc::Receiver<ServerControl>,
        Option<(
            purgatory_persistence::LeaseAuthority,
            super::lease_clock::LocalLeaseDeadline,
        )>,
        Option<u64>,
    ),
    purgatory_protocol::CharacterEnterRejection,
> {
    use purgatory_persistence::SessionAdmission;
    use purgatory_protocol::CharacterEnterRejection as R;
    use purgatory_simulation::ChannelId;
    use std::sync::atomic::Ordering;
    if requested_channel > purgatory_protocol::MAX_CHANNEL_ID {
        return Err(R::InvalidSelection);
    }
    if !channel_live.load(Ordering::Relaxed) {
        return Err(R::StorageFailure);
    }
    let admit_sent = tokio::time::Instant::now();
    let mut armed_generation = None;
    let admission = match arrival {
        // A channel ticket: take over the lease the Director moved here
        // (ADR-0083). Single use: the generation moves on.
        Some(PresentedTicket::Transfer {
            generation,
            channel,
            jti,
        }) => {
            use purgatory_persistence::{TransferAdmission, TransferRefusal};
            match worker
                .admit_transfer_bound(
                    login.clone(),
                    character_id,
                    generation,
                    channel,
                    occupancy.clone(),
                    Some(jti),
                )
                .await
                .map_err(|_| R::StorageFailure)?
            {
                TransferAdmission::Granted { authority, restore } => SessionAdmission::Granted {
                    authority: Some(authority),
                    restore,
                },
                TransferAdmission::Refused(TransferRefusal::NotOwned) => {
                    return Err(R::NotOwned);
                }
                TransferAdmission::Refused(refusal) => {
                    eprintln!(
                        "PURGATORY channel arrival refused reason={}",
                        refusal.as_str()
                    );
                    return Err(R::Occupied);
                }
            }
        }
        Some(PresentedTicket::Admission { jti, credential_id }) => {
            let holder = purgatory_persistence::stable_process_holder("channel");
            let entry = worker
                .admit_entry(login.clone(), character_id, jti, credential_id, holder)
                .await
                .map_err(|_| R::StorageFailure)?;
            armed_generation = entry.occupancy_generation;
            entry.admission
        }
        None => worker
            .admit_bound(login.clone(), character_id, occupancy.clone())
            .await
            .map_err(|_| R::StorageFailure)?,
    };
    let (owned, authority, deadline) = match admission {
        SessionAdmission::NotOwned => return Err(R::NotOwned),
        SessionAdmission::Unresolved(row) => {
            eprintln!(
                "PURGATORY persist admit refused unresolved continuity character={} continuity={:?} holder={} expired={}",
                row.character_id.raw(),
                row.continuity,
                row.holder_process_id,
                row.expired
            );
            return Err(R::Occupied);
        }
        SessionAdmission::Full => {
            eprintln!("PURGATORY persist admit refused because the channel is full");
            return Err(R::Occupied);
        }
        SessionAdmission::Held => {
            // Phase 0, F5: save while the old session is still in `World`
            // (frozen), and only then remove it. A failed save thaws it.
            let frozen = tx
                .freeze_for_reconnect(character_id)
                .await
                .map_err(|_| R::GameplayEnterFailure)?;
            let (old_connection, old, snapshot) = match frozen {
                Ok(handoff) => handoff,
                Err(EnterError::Pending | EnterError::Occupied) => return Err(R::Occupied),
                Err(_) => return Err(R::GameplayEnterFailure),
            };
            // From here to the stop command, a dropped task thaws the old
            // session instead of leaving it frozen.
            let mut thaw = ReconnectThaw::new(tx.clone(), old_connection);
            let saved = worker
                .save_final_character_handoff(old.clone(), snapshot)
                .await;
            let stopped = tx
                .complete_reconnect_stop(old_connection, saved.is_ok())
                .await;
            thaw.disarm();
            let stopped = stopped.map_err(|_| R::GameplayEnterFailure)?;
            // Only a committed save unlinks the old session; a failed one
            // thaws it and there is nothing to close.
            if saved.is_ok()
                && let Ok(undelivered) = &stopped
            {
                supervise_supersede(
                    undelivered.clone(),
                    old_connection,
                    Arc::clone(sessions),
                    SUPERSEDE_DELIVERY_TIMEOUT,
                );
            }
            if let Err(err) = saved {
                eprintln!(
                    "PURGATORY persist reconnect save failed; the old session kept the character: {err}"
                );
                return Err(R::StorageFailure);
            }
            if stopped.is_err() {
                return Err(R::Occupied);
            }
            let supersede_sent = tokio::time::Instant::now();
            match worker.supersede_bound(old, occupancy.clone()).await {
                Ok((authority, owned)) => {
                    let deadline = super::lease_clock::LocalLeaseDeadline::from_request(
                        supersede_sent,
                        purgatory_persistence::CHARACTER_LEASE_EXPIRY,
                    );
                    if !deadline.reply_still_authorizes(tokio::time::Instant::now()) {
                        release_unused_lease(worker, Some(authority)).await;
                        eprintln!(
                            "PURGATORY persist supersede reply crossed the local lease deadline; gameplay was not entered"
                        );
                        return Err(R::StorageFailure);
                    }
                    (owned, Some(authority), Some(deadline))
                }
                Err(err) => {
                    eprintln!("PURGATORY persist supersede failed: {err}");
                    return Err(R::StorageFailure);
                }
            }
        }
        SessionAdmission::Granted { authority, restore } => {
            let deadline = authority.as_ref().map(|_| {
                super::lease_clock::LocalLeaseDeadline::from_request(
                    admit_sent,
                    purgatory_persistence::CHARACTER_LEASE_EXPIRY,
                )
            });
            if deadline
                .is_some_and(|bound| !bound.reply_still_authorizes(tokio::time::Instant::now()))
            {
                release_unused_lease(worker, authority).await;
                eprintln!(
                    "PURGATORY persist admit reply crossed the local lease deadline; gameplay was not entered"
                );
                return Err(R::StorageFailure);
            }
            (*restore, authority, deadline)
        }
    };
    if !channel_live.load(Ordering::Relaxed) {
        release_unused_lease(worker, authority).await;
        eprintln!(
            "PURGATORY persist channel authority ended during admission; gameplay was not entered"
        );
        return Err(R::StorageFailure);
    }
    let (pipe, wake) = ReplicationPipe::new();
    // The connection keeps only the drain: the simulation's clone is the one
    // sender, so the wake receiver closes when the binding leaves `World`.
    let drain = pipe.drain();
    let (interact_tx, rx) = tokio::sync::mpsc::channel(16);
    match tx
        .enter_restored(
            connection_id,
            owned,
            ChannelId::from_raw(requested_channel),
            authority.clone(),
            deadline,
            Some(pipe),
            Some(interact_tx),
        )
        .await
    {
        Ok(Ok(())) => {
            let channel_stopped = !channel_live.load(Ordering::Relaxed);
            let lease_stopped = deadline
                .is_some_and(|bound| !bound.reply_still_authorizes(tokio::time::Instant::now()));
            if channel_stopped || lease_stopped {
                if tx.abandon_admission(connection_id).await.is_err() {
                    eprintln!(
                        "PURGATORY persist could not remove a character admitted after authority ended"
                    );
                }
                release_unused_lease(worker, authority).await;
                eprintln!(
                    "PURGATORY persist authority ended during world entry; the character was removed and gameplay was not entered"
                );
                return Err(R::StorageFailure);
            }
            let leased = match authority {
                Some(authority) => {
                    let Some(deadline) = deadline else {
                        release_unused_lease(worker, Some(authority)).await;
                        return Err(R::StorageFailure);
                    };
                    Some((authority, deadline))
                }
                None => None,
            };
            Ok((drain, wake, rx, leased, armed_generation))
        }
        Ok(Err(EnterError::Occupied | EnterError::Pending)) => {
            // Another connection on this process already has the character.
            // Releasing the lease would take that writer's authority.
            Err(R::Occupied)
        }
        Ok(Err(EnterError::AuthorityLost)) => {
            release_unused_lease(worker, authority).await;
            eprintln!(
                "PURGATORY persist world entry was refused because admission had already stopped"
            );
            Err(R::StorageFailure)
        }
        Ok(Err(_)) => {
            release_unused_lease(worker, authority).await;
            Err(R::GameplayEnterFailure)
        }
        Err(()) => {
            release_unused_lease(worker, authority).await;
            Err(R::GameplayEnterFailure)
        }
    }
}

async fn release_unused_lease(
    worker: &super::persist::PersistenceHandle,
    authority: Option<purgatory_persistence::LeaseAuthority>,
) {
    if let Some(authority) = authority
        && let Err(err) = worker.abandon_uninstalled(authority).await
    {
        eprintln!("PURGATORY persist unused admission was not settled: {err}");
    }
}

fn spawn_lease_renewal(
    worker: super::persist::PersistenceHandle,
    gameplay: GameplayTx,
    connection_id: purgatory_protocol::ConnectionId,
    authority: purgatory_persistence::LeaseAuthority,
    deadline: super::lease_clock::LocalLeaseDeadline,
    account_generation: Option<u64>,
    account_holder: Option<String>,
) -> tokio::sync::watch::Sender<bool> {
    let (stop_tx, stop_rx) = tokio::sync::watch::channel(false);
    let extend = gameplay.clone();
    let occupancy_storage_failures = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
    tokio::spawn(async move {
        let stop = super::lease_clock::supervise_renewal(
            move || {
                let worker = worker.clone();
                let authority = authority.clone();
                let holder = account_holder.clone();
                let streak = occupancy_storage_failures.clone();
                async move {
                    let outcome = worker
                        .renew_lease_fenced(authority, account_generation, holder)
                        .await;
                    let mut current = streak.load(std::sync::atomic::Ordering::Relaxed);
                    let keep = super::persist::renewal_keeps_gameplay(&outcome, &mut current);
                    streak.store(current, std::sync::atomic::Ordering::Relaxed);
                    if keep { Ok(()) } else { Err(()) }
                }
            },
            deadline,
            purgatory_persistence::CHARACTER_LEASE_RENEWAL,
            stop_rx,
            move |extended| {
                let _ = extend.try_note_lease_deadline(connection_id, extended);
            },
        )
        .await;
        if super::lease_clock::authority_ends(stop) {
            eprintln!(
                "PURGATORY persist lease renewal stopped; gameplay stopped connection={connection_id}"
            );
            let _ = gameplay.lose_authority(connection_id).await;
        }
    });
    stop_tx
}

/// How long a logout waits for a pending durable command to settle before it
/// falls back to a deferred detach. Well inside one lease expiry window.
const LOGOUT_PENDING_WAIT: std::time::Duration = std::time::Duration::from_secs(20);
const LOGOUT_PENDING_POLL: std::time::Duration = std::time::Duration::from_millis(25);

async fn finish_logout(
    worker: &super::persist::PersistenceHandle,
    tx: &GameplayTx,
    connection_id: purgatory_protocol::ConnectionId,
) -> bool {
    finish_logout_within(worker, tx, connection_id, LOGOUT_PENDING_WAIT).await
}

/// Phase 0, F4: a logout that meets a pending durable command waits for it to
/// settle, then saves and releases the lease itself. Before this, the deferred
/// detach saved but never released, so the character stayed held until the
/// lease expired.
async fn finish_logout_within(
    worker: &super::persist::PersistenceHandle,
    tx: &GameplayTx,
    connection_id: purgatory_protocol::ConnectionId,
    pending_wait: std::time::Duration,
) -> bool {
    let give_up = tokio::time::Instant::now() + pending_wait;
    let prepared = loop {
        match tx.stage_logout_handoff(connection_id).await {
            Ok(Err(EnterError::Pending)) if tokio::time::Instant::now() < give_up => {
                tokio::time::sleep(LOGOUT_PENDING_POLL).await;
            }
            other => break other,
        }
    };
    match prepared {
        Ok(Ok(Some((authority, snapshot)))) => {
            if let Err(err) = worker.reserve_logout(authority.clone(), snapshot.clone()) {
                eprintln!(
                    "PURGATORY persist logout refused before unlink; pending handoff was not reserved connection={connection_id}: {err}"
                );
                // Keep the runtime entity. Caller must not report settlement.
                return false;
            }
            if tx.confirm_staged_logout(connection_id).await != Ok(Ok(())) {
                eprintln!(
                    "PURGATORY persist logout unlink failed after pending reserve connection={connection_id}"
                );
                return false;
            }
            match worker.complete_logout_handoff(authority, snapshot).await {
                Ok(_) => {}
                Err(err) => {
                    eprintln!(
                        "PURGATORY persist logout handoff failed; lease was not released and continuity was not confirmed: {err}"
                    );
                }
            }
            true
        }
        Ok(Ok(None)) => {
            // No lease to settle; ordinary detach/save path.
            let _ = tx.prepare_logout(connection_id).await;
            true
        }
        Ok(Err(EnterError::Pending)) => {
            eprintln!(
                "PURGATORY persist logout gave up waiting for a pending durable command; detach is deferred and the lease will expire connection={connection_id}"
            );
            tx.send_detach(connection_id).await
        }
        _ => tx.send_detach(connection_id).await,
    }
}

/// Result of handing one input update to the connection's mailbox.
enum InputHandoff {
    Sent,
    /// The mailbox is full. The caller keeps the update and stops reading
    /// control messages until [`reserve_input`] gives it a slot, so order is
    /// kept and nothing is dropped.
    Stashed(InputUpdate),
    Closed,
}

fn hand_off_input(tx: &GameplayTx, update: InputUpdate, stats: &ServerNetStats) -> InputHandoff {
    match tx.input.try_send(update) {
        Ok(()) => InputHandoff::Sent,
        Err(tokio::sync::mpsc::error::TrySendError::Full(update)) => {
            stats
                .input_mailbox_stalls
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            InputHandoff::Stashed(update)
        }
        Err(tokio::sync::mpsc::error::TrySendError::Closed(_)) => InputHandoff::Closed,
    }
}

/// Hand one gameplay update from the control stream to this connection's
/// mailbox without waiting (Phase 1, review M6). Every control message that
/// reaches gameplay goes through here, not only movement input, so a full
/// mailbox never parks the `select!` loop inside an awaited send. On a full
/// mailbox the update waits in `stash` and the control arm is disabled until
/// [`reserve_input`] frees a slot, which keeps per-connection order. Returns
/// `false` when the owner is gone.
fn queue_update(
    tx: &GameplayTx,
    update: InputUpdate,
    stats: &ServerNetStats,
    stash: &mut Option<InputUpdate>,
) -> bool {
    // The control arm only runs with an empty stash, and one control message
    // makes at most one update.
    debug_assert!(stash.is_none());
    match hand_off_input(tx, update, stats) {
        InputHandoff::Sent => true,
        InputHandoff::Stashed(update) => {
            *stash = Some(update);
            true
        }
        InputHandoff::Closed => false,
    }
}

/// A slot in this connection's input mailbox; never resolves without one.
async fn reserve_input(
    tx: Option<&GameplayTx>,
) -> Option<tokio::sync::mpsc::Permit<'_, InputUpdate>> {
    match tx {
        Some(tx) => tx.input.reserve().await.ok(),
        None => std::future::pending().await,
    }
}

async fn serve_connection(live: LiveSession) {
    let LiveSession {
        connection,
        mut send,
        recv,
        session,
        lease,
        abuse_cfg,
        stats,
        gameplay,
        mut replication,
        mut interact_rx,
        mut occupancy,
        login,
        readiness_probe,
        account_id,
        session_id,
        mut arrival,
        channel,
        persist,
        lifecycle,
        pressure,
        channel_live,
        account_generation,
        account_holder,
        occupancy_generation,
    } = live;
    // Earliest time a channel change is accepted (ADR-0081).
    let mut channel_change_after = tokio::time::Instant::now();
    let mut active = occupancy.is_some();
    let id = session.connection_id;
    let mut lease_renewal: Option<tokio::sync::watch::Sender<bool>> = None;
    let remote = session.remote;
    let mut transport_loss = false;
    // Which part of the loop ended the session; logged on the disconnect line
    // with the transport's own close reason.
    let mut exit: &'static str = "protocol";
    let mut abuse = ConnectionAbuse::default();
    let mut rate = ControlRateLimit::new(Instant::now());
    let mut input_rate = ControlRateLimit::new(Instant::now());
    let want_uni = replication.is_some();
    let mut snap_send = None;
    let mut uni_opened = !want_uni;
    let mut control_reader = ControlReader::spawn(recv, stats.clone());
    // Phase 1 (review M6): this connection's gameplay input goes to its own
    // mailbox. Every update from the control stream (movement, interact,
    // dialogue, portal, items, abilities, DEV commands) is handed over
    // without waiting (`queue_update`); when the mailbox is full the update
    // waits in `input_stash` and the control reader pauses, while datagrams,
    // replication writes and server events keep flowing.
    // If the owner is already gone, keep the shared senders: the loop then
    // sees the closed queue and leaves through the normal teardown below.
    let gameplay = match gameplay {
        Some(shared) => Some(shared.with_connection_mailbox(id).await.unwrap_or(shared)),
        None => None,
    };
    let mut input_stash: Option<InputUpdate> = None;
    // ADR-0080: character select must end in an entered character within
    // the pre-game deadline; an idle pre-game connection is closed.
    let pre_game = tokio::time::sleep(abuse_cfg.pre_game_timeout);
    tokio::pin!(pre_game);
    loop {
        tokio::select! {
            biased;
            () = &mut pre_game, if !active => {
                exit = "pre_game_timeout";
                stats
                    .pre_game_timeouts
                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let reason = DisconnectReason::new(DisconnectReasonCode::PreGameTimeout, "");
                disconnect_flushed(&connection, &mut send, &reason).await;
                break;
            }
            datagram = connection.read_datagram() => {
                match datagram {
                    Ok(bytes) => {
                        if bytes.len() > abuse_cfg.max_datagram_bytes {
                            if abuse.note_invalid_datagram(abuse_cfg.invalid_datagram_budget) {
                                stats
                                    .malformed
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            continue;
                        }
                        match decode_client_datagram(&bytes) {
                            Ok(nonce) => {
                                if let Ok(payload) =
                                    encode_server_datagram(ServerDatagram::Pong { nonce })
                                {
                                    let _ = connection.send_datagram(payload.into());
                                }
                            }
                            Err(_) => {
                                if abuse.note_invalid_datagram(abuse_cfg.invalid_datagram_budget) {
                                    stats
                                        .malformed
                                        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    connection.close(
                                        DisconnectReasonCode::Malformed.as_u8().into(),
                                        b"protocol",
                                    );
                                    break;
                                }
                            }
                        }
                    }
                    Err(err) => {
                        exit = "datagram";
                        transport_loss = !matches!(
                            err,
                            quinn::ConnectionError::LocallyClosed
                                | quinn::ConnectionError::ApplicationClosed(_)
                        );
                        if matches!(err, quinn::ConnectionError::TimedOut) {
                            transport_loss = true;
                        }
                        break;
                    }
                }
            }
            s = connection.open_uni(), if !uni_opened => {
                // One long-lived replication uni. Opened in this select so a
                // dropped peer is observed via read_datagram instead of hanging
                // occupancy on an exclusive open_uni await.
                snap_send = s.ok();
                uni_opened = true;
            }
            permit = reserve_input(gameplay.as_ref()), if input_stash.is_some() => {
                match (permit, input_stash.take()) {
                    (Some(permit), Some(update)) => permit.send(update),
                    // Receiver gone (sim shutdown) — not a capacity drop.
                    _ => {
                        exit = "input_closed";
                        break;
                    }
                }
            }
            control = control_reader.next(), if input_stash.is_none() => {
                match control {
                    Ok(ClientControl::EnterCharacter {
                        character_id,
                        channel: requested_channel,
                    }) => {
                        use purgatory_protocol::CharacterEnterRejection as R;
                        // The readiness probe is rate limited like a player (ADR-0080).
                        if !matches!(rate.note(Instant::now(), abuse_cfg), RateDecision::Allow) {
                            connection.close(DisconnectReasonCode::Malformed.as_u8().into(), b"rate");
                            break;
                        }
                        if readiness_probe {
                            let response = ServerControl::EnterCharacterRejected(R::NotOwned);
                            if write_server_control(&mut send, &response).await.is_err() {
                                break;
                            }
                            continue;
                        }
                        // Control processing is serialized: a second request cannot race entry.
                        let result = if active || (channel.director.is_none() && requested_channel > DEV_CHANNEL_MAX) || (channel.director.is_some() && requested_channel != 0 && requested_channel != channel.id) { Err(R::InvalidSelection) } else {
                            match (&persist, &gameplay) {
                                (Some(worker), Some(tx)) => {
                                    // A ticket admits only its own character, once.
                                    let ticket = match arrival.clone() {
                                        Some(super::auth::Arrival::Admission {
                                            character_id: ticket_character,
                                            jti,
                                            credential_id,
                                            ..
                                        }) => {
                                            arrival = None;
                                            if ticket_character != character_id {
                                                Err(R::NotOwned)
                                            } else {
                                                Ok(Some(PresentedTicket::Admission {
                                                    jti,
                                                    credential_id,
                                                }))
                                            }
                                        }
                                        Some(super::auth::Arrival::Transfer {
                                            character_id: ticket_character,
                                            generation,
                                            jti,
                                        }) if ticket_character == character_id => {
                                            arrival = None;
                                            Ok(Some(PresentedTicket::Transfer {
                                                generation,
                                                channel: i64::from(channel.id),
                                                jti,
                                            }))
                                        }
                                        _ => Ok(None),
                                    };
                                    let ticket = match ticket {
                                        Ok(ticket) => ticket,
                                        Err(reason) => {
                                            let response = ServerControl::EnterCharacterRejected(reason);
                                            if write_server_control(&mut send, &response).await.is_err() {
                                                break;
                                            }
                                            continue;
                                        }
                                    };
                                    let transferred = matches!(ticket, Some(PresentedTicket::Transfer { .. }));
                                    match activate_owned_character(
                                        worker,
                                        tx,
                                        &login,
                                        id,
                                        character_id,
                                        if channel.director.is_some() { channel.id } else { requested_channel },
                                        &channel_live,
                                        lease.table(),
                                        ticket,
                                        match (account_generation, account_holder.clone()) {
                                            (Some(generation), Some(holder)) => {
                                                Some(purgatory_persistence::OccupancyBind {
                                                    generation,
                                                    holder,
                                                })
                                            }
                                            _ => None,
                                        },
                                    )
                                    .await
                                    {
                                        Ok((drain, wake, rx, leased, armed)) => {
                                            if transferred {
                                                channel.transfers_in.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                                channel_change_after = tokio::time::Instant::now() + super::channel::CHANNEL_CHANGE_COOLDOWN;
                                            }
                                            if let Some(generation) = armed {
                                                occupancy_generation.store(
                                                    generation,
                                                    std::sync::atomic::Ordering::Relaxed,
                                                );
                                            }
                                            let renew_generation = armed.or(account_generation);
                                            let renew_holder = if armed.is_some() {
                                                Some(purgatory_persistence::stable_process_holder(
                                                    "channel",
                                                ))
                                            } else {
                                                account_holder.clone()
                                            };
                                            occupancy = Some(OccupancyLease::new(tx.clone(), id));
                                            replication = Some((drain, wake));
                                            interact_rx = Some(rx);
                                            active = true;
                                            uni_opened = false;
                                            if let Some((authority, deadline)) = leased {
                                                channel
                                                    .publish_online(
                                                        login.as_str(),
                                                        authority.character_id.raw(),
                                                        authority.generation,
                                                    )
                                                    .await;
                                                lease_renewal = Some(spawn_lease_renewal(
                                                    worker.clone(),
                                                    tx.clone(),
                                                    id,
                                                    authority,
                                                    deadline,
                                                    renew_generation,
                                                    renew_holder,
                                                ));
                                            }
                                            Ok(())
                                        }
                                        Err(reason) => Err(reason),
                                    }
                                }
                                (None, _) => Err(R::StorageFailure),
                                _ => Err(R::GameplayEnterFailure),
                            }
                        };
                        let response = match result {
                            Ok(()) => ServerControl::Welcome(purgatory_protocol::Welcome {
                                protocol_version: PROTOCOL_VERSION,
                                connection_id: id,
                                server_tick_rate: purgatory_simulation::TICK_RATE_HZ,
                                server_label: format!(
                                    "PURGATORY {}",
                                    purgatory_common::version()
                                ),
                            }),
                            Err(reason) => ServerControl::EnterCharacterRejected(reason),
                        };
                        if write_server_control(&mut send, &response).await.is_err() { break; }
                        if matches!(response, ServerControl::Welcome(_))
                            && write_server_control(
                                &mut send,
                                &ServerControl::ChannelDirectory(channel.directory_for_client()),
                            )
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Ok(ClientControl::ListChannels(_)) => {
                        if write_server_control(
                            &mut send,
                            &ServerControl::ChannelDirectory(channel.directory_for_client()),
                        )
                        .await
                        .is_err()
                        {
                            break;
                        }
                    }
                    Ok(ClientControl::ChangeChannel(req)) if channel.director.is_none() => {
                        println!(
                            "6D_CHANNEL recv ChangeChannel connection={id} channel={}",
                            req.channel
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                // Explicit reject so the client clears its pending request
                                // without weakening the rate limit itself.
                                if write_server_control(
                                    &mut send,
                                    &ServerControl::ChangeChannelRejected(
                                        purgatory_protocol::ChangeChannelRejection::Busy,
                                    ),
                                )
                                .await
                                .is_err()
                                {
                                    break;
                                }
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::ChangeChannel {connection_id:id,channel:req.channel}, &stats, &mut input_stash)
                                {
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::CreateCharacter { name }) => {
                        if !matches!(rate.note(Instant::now(), abuse_cfg), RateDecision::Allow) {
                            connection.close(DisconnectReasonCode::Malformed.as_u8().into(), b"rate");
                            break;
                        }
                        if readiness_probe {
                            let result = purgatory_protocol::CreateCharacterResult::Rejected(
                                purgatory_protocol::CharacterCreateRejection::Unregistered,
                            );
                            if write_server_control(
                                &mut send,
                                &ServerControl::CreateCharacterResult(result),
                            )
                            .await
                            .is_err()
                            {
                                break;
                            }
                            continue;
                        }
                        let result = match &persist {
                            Some(worker) => worker.create_character(login.clone(), name).await,
                            None => purgatory_protocol::CreateCharacterResult::Rejected(purgatory_protocol::CharacterCreateRejection::StorageFailure),
                        };
                        if write_server_control(&mut send, &ServerControl::CreateCharacterResult(result)).await.is_err() { break; }
                    }
                    // No gameplay authority exists in a pre-game session.
                    Ok(_) if !active => {
                        connection.close(DisconnectReasonCode::UnexpectedMessage.as_u8().into(), b"pre-game");
                        break;
                    }
                    // Phase 0 (B8): player dev commands are a build-time
                    // privilege. Refuse without touching gameplay; a flood
                    // still trips the ordinary control rate limit.
                    Ok(msg) if is_dev_command(&msg) && !abuse_cfg.allow_dev_commands => {
                        stats
                            .dev_commands_refused
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        if matches!(rate.note(Instant::now(), abuse_cfg), RateDecision::Disconnect) {
                            stats
                                .rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            connection.close(
                                DisconnectReasonCode::Malformed.as_u8().into(),
                                b"protocol",
                            );
                            break;
                        }
                    }
                    Ok(ClientControl::Input(command)) => match input_rate.note_input(Instant::now(), abuse_cfg) {
                        RateDecision::Disconnect => {
                            stats
                                .input_rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            connection.close(
                                DisconnectReasonCode::Malformed.as_u8().into(),
                                b"protocol",
                            );
                            break;
                        }
                        RateDecision::Drop => {
                            stats
                                .input_rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        RateDecision::Allow => {
                            stats
                                .input_received
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let update = InputUpdate::Command {
                                connection_id: id,
                                command,
                            };
                            // Receiver gone (sim shutdown) — not a capacity drop.
                            if let Some(tx) = &gameplay
                                && !queue_update(tx, update, &stats, &mut input_stash)
                            {
                                exit = "input_closed";
                                break;
                            }
                        }
                    },
                    Ok(ClientControl::HeldCancel) => match input_rate.note_input(Instant::now(), abuse_cfg) {
                        RateDecision::Disconnect => {
                            stats
                                .input_rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            connection.close(
                                DisconnectReasonCode::Malformed.as_u8().into(),
                                b"protocol",
                            );
                            break;
                        }
                        RateDecision::Drop => {
                            stats
                                .input_rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        RateDecision::Allow => {
                            stats
                                .input_received
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            let update = InputUpdate::HeldCancel { connection_id: id };
                            if let Some(tx) = &gameplay
                                && !queue_update(tx, update, &stats, &mut input_stash)
                            {
                                exit = "input_closed";
                                break;
                            }
                        }
                    },
                    Ok(ClientControl::InteractOpen(open)) => {
                        println!(
                            "6B_INTERACT recv InteractOpen connection={id} target={}",
                            open.target
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::InteractOpen { connection_id: id, target: open.target }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::InteractClose(close)) => {
                        println!(
                            "6B_INTERACT recv InteractClose connection={id} session={}",
                            close.session_id
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::InteractClose { connection_id: id, session_id: close.session_id }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DialogueAdvance(request)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DialogueAdvance { connection_id: id, request }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DialogueChoose(request)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DialogueChoose { connection_id: id, request }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::PortalActivate(activate)) => {
                        println!(
                            "6C_PORTAL recv PortalActivate connection={id} target={}",
                            activate.target
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::PortalActivate { connection_id: id, target: activate.target }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevSetChannel(req)) => {
                        println!(
                            "6D_CHANNEL recv DevSetChannel connection={id} channel={}",
                            req.channel
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevSetChannel { connection_id: id, channel: req.channel }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevSetSpeed(req)) => {
                        println!(
                            "DEV_SPEED recv connection={id} speed={:?}",
                            req.speed
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevSetSpeed { connection_id: id, speed: req.speed }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevSetJump(req)) => {
                        println!(
                            "DEV_JUMP recv connection={id} jump={:?}",
                            req.jump
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevSetJump { connection_id: id, jump: req.jump }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevSpawnNpc(req)) => {
                        println!(
                            "DEV_NPC_SPAWN recv connection={id} npc={}",
                            req.npc_content_id
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevSpawnNpc { connection_id: id, npc_content_id: req.npc_content_id }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevSpawnMonster(req)) => {
                        println!(
                            "DEV_MONSTER_SPAWN recv connection={id} monster={}",
                            req.monster_content_id
                        );
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevSpawnMonster { connection_id: id, monster_content_id: req.monster_content_id }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::Equip(req)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::Equip { connection_id: id, request: req }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::Unequip(req)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::Unequip { connection_id: id, request: req }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::Pickup(req)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::Pickup { connection_id: id, request: req }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::Drop(req)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::Drop { connection_id: id, request: req }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevPresentationOneShot(req)) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevPresentationOneShot { connection_id: id, kind: req.kind }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::DevResetPlayer) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::DevResetPlayer { connection_id: id }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(ClientControl::ChangeChannel(request)) => {
                        use purgatory_protocol::ChangeChannelRejection as R;
                        let decision=rate.note(Instant::now(), abuse_cfg);
                        if matches!(decision, RateDecision::Disconnect) {
                            stats
                                .rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            connection.close(DisconnectReasonCode::Malformed.as_u8().into(), b"protocol");
                            break;
                        }
                        let now = tokio::time::Instant::now();
                        let rate_limited = matches!(decision, RateDecision::Drop);
                        let outcome = if rate_limited {super::channel::ChangeOutcome::Rejected(R::Busy)} else if request.channel==0 {super::channel::ChangeOutcome::Rejected(R::UnknownChannel)} else if now < channel_change_after {
                            super::channel::ChangeOutcome::Rejected(R::Cooldown)
                        } else {
                            match (&persist, &gameplay) {
                                (Some(worker), Some(tx)) => {
                                    let mover = super::channel::Mover {
                                        login: &login,
                                        account_id,
                                        session_id: &session_id,
                                        connection_id: id,
                                    };
                                    let started = Instant::now();
                                    let outcome = super::channel::change_channel(
                                        &channel,
                                        worker,
                                        tx,
                                        &mover,
                                        request.channel,
                                    )
                                    .await;
                                    println!(
                                        "PURGATORY channel change connection={id} from={} to={} outcome={} source_ms={:.1}",
                                        channel.id,
                                        request.channel,
                                        match &outcome {
                                            super::channel::ChangeOutcome::Rejected(r) => r.as_str(),
                                            super::channel::ChangeOutcome::Moved(_) => "moved",
                                            super::channel::ChangeOutcome::Lost => "lost",
                                        },
                                        started.elapsed().as_secs_f64() * 1000.0
                                    );
                                    outcome
                                }
                                _ => super::channel::ChangeOutcome::Rejected(R::Unavailable),
                            }
                        };
                        match outcome {
                            super::channel::ChangeOutcome::Rejected(reason) => {
                                if super::channel::restart_channel_change_cooldown(reason, rate_limited) {
                                    channel_change_after = tokio::time::Instant::now() + super::channel::CHANNEL_CHANGE_COOLDOWN;
                                }
                                if write_server_control(&mut send, &ServerControl::ChangeChannelRejected(reason)).await.is_err() {
                                    break;
                                }
                            }
                            super::channel::ChangeOutcome::Moved(transfer) => {
                                // The character already left World without a
                                // second save; nothing to log out.
                                if let Some(tx) = lease_renewal.take() {
                                    let _ = tx.send(true);
                                }
                                if let Some(mut held) = occupancy.take() {
                                    held.armed = false;
                                }
                                exit = "transferred";
                                // Deliver it (acknowledged), then close.
                                let written = tokio::time::timeout(
                                    TRANSFER_WRITE_TIMEOUT,
                                    write_server_control(&mut send, &ServerControl::TransferTo(transfer)),
                                )
                                .await;
                                if matches!(written, Ok(Ok(()))) && send.finish().is_ok() {
                                    let _ = tokio::time::timeout(TRANSFER_WRITE_TIMEOUT, send.stopped()).await;
                                }
                                connection.close(0u32.into(), b"transferred");
                                break;
                            }
                            super::channel::ChangeOutcome::Lost => {
                                if let Some(tx) = lease_renewal.take() {
                                    let _ = tx.send(true);
                                }
                                if let Some(mut held) = occupancy.take() {
                                    held.armed = false;
                                }
                                exit = "transfer_failed";
                                let reason = DisconnectReason::new(DisconnectReasonCode::TransferFailed, "");
                                disconnect_flushed(&connection, &mut send, &reason).await;
                                break;
                            }
                        }
                    }
                    Ok(ClientControl::Respawn) => {
                        match rate.note(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {}
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::Respawn { connection_id: id }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    // AbilityActivate is paired with tick input (ADR-0064). Rate it
                    // with the gameplay input budget, not the sparse control budget.
                    // Silent control-rate drops created ability seq Gaps and permanent
                    // Basic Attack lockout on the client (#149).
                    Ok(ClientControl::AbilityActivate(req)) => {
                        match input_rate.note_input(Instant::now(), abuse_cfg) {
                            RateDecision::Disconnect => {
                                stats
                                    .input_rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                            RateDecision::Drop => {
                                stats
                                    .input_rate_limited
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                // Still tell gameplay. A consecutive drop consumes the
                                // seq; a gap or stale drop must not rewrite the
                                // previous command's cached result.
                                if let Some(tx) = &gameplay
                                    && !queue_update(
                                        tx,
                                        InputUpdate::AbilityActivateDropped {
                                            connection_id: id,
                                            seq: req.seq,
                                        },
                                        &stats,
                                        &mut input_stash,
                                    )
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                            RateDecision::Allow => {
                                if let Some(tx) = &gameplay
                                    && !queue_update(tx, InputUpdate::AbilityActivate { connection_id: id, request: req }, &stats, &mut input_stash)
                                {
                                    exit = "input_closed";
                                    break;
                                }
                            }
                        }
                    }
                    Ok(msg) => match rate.note(Instant::now(), abuse_cfg) {
                        RateDecision::Disconnect => {
                            stats
                                .rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            connection.close(
                                DisconnectReasonCode::Malformed.as_u8().into(),
                                b"protocol",
                            );
                            break;
                        }
                        RateDecision::Drop => {
                            stats
                                .rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        RateDecision::Allow => {
                            if let ClientControl::Hello(_) = msg {
                                stats
                                    .unexpected
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                let reason = DisconnectReason::new(
                                    DisconnectReasonCode::UnexpectedMessage,
                                    "protocol",
                                );
                                let _ = write_server_control(
                                    &mut send,
                                    &ServerControl::Disconnect(reason.clone()),
                                )
                                .await;
                                connection.close(
                                    reason.code.as_u8().into(),
                                    reason.code.as_str().as_bytes(),
                                );
                                break;
                            }
                        }
                    },
                    Err(ControlReadError::Oversized) => {
                        stats
                            .rejected_oversized
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        connection.close(
                            DisconnectReasonCode::Malformed.as_u8().into(),
                            b"protocol",
                        );
                        break;
                    }
                    Err(ControlReadError::InvalidLength) => {
                        // A zero-length frame is a structural protocol
                        // violation, not a lost transport.
                        stats
                            .malformed
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        connection.close(
                            DisconnectReasonCode::Malformed.as_u8().into(),
                            b"protocol",
                        );
                        break;
                    }
                    Err(ControlReadError::Closed) => {
                        // The peer stopped talking. Trust the connection's own
                        // close reason instead of assuming loss, so a graceful
                        // client close is not reported as transport loss.
                        exit = "control_closed";
                        transport_loss = !matches!(
                            connection.close_reason(),
                            Some(
                                quinn::ConnectionError::LocallyClosed
                                    | quinn::ConnectionError::ApplicationClosed(_)
                            )
                        );
                        break;
                    }
                    Err(ControlReadError::Decode) => match rate.note(Instant::now(), abuse_cfg) {
                        RateDecision::Disconnect => {
                            stats
                                .rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            connection.close(
                                DisconnectReasonCode::Malformed.as_u8().into(),
                                b"protocol",
                            );
                            break;
                        }
                        RateDecision::Drop => {
                            stats
                                .rate_limited
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        }
                        RateDecision::Allow => {
                            stats
                                .input_invalid
                                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                            if abuse.note_malformed(abuse_cfg.malformed_control_budget) {
                                stats
                                    .malformed
                                    .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                connection.close(
                                    DisconnectReasonCode::Malformed.as_u8().into(),
                                    b"protocol",
                                );
                                break;
                            }
                        }
                    },
                }
            }
            changed = async {
                match replication.as_mut() {
                    Some((_, rx)) => rx.changed().await.ok(),
                    None => std::future::pending().await,
                }
            } => {
                if changed.is_none() {
                    // The simulation dropped this connection's binding (an
                    // unlink, or the simulation is stopping). A supersede
                    // notice sent just before the unlink is still queued on
                    // the interact channel and this arm is polled first:
                    // deliver it so the peer sees AlreadyConnected. With no
                    // notice, tell the peer the server ended the session.
                    let queued = interact_rx.as_mut().and_then(|rx| rx.try_recv().ok());
                    if let Some(batch) = queued
                        .map(|event| coalesce_server_events(event, interact_rx.as_mut()))
                        && batch.superseded
                    {
                        exit = "superseded";
                        close_superseded(&connection, &mut send, &batch).await;
                        break;
                    }
                    exit = "replication_closed";
                    let reason = DisconnectReason::new(DisconnectReasonCode::ServerShutdown, "");
                    disconnect_flushed(&connection, &mut send, &reason).await;
                    break;
                }
                let Some((pipe, _)) = replication.as_ref() else {
                    continue;
                };
                let Some(send) = snap_send.as_mut() else {
                    break;
                };
                let mut write_failed = false;
                while let Some(frame) = pipe.pop() {
                    let age = us(frame.enqueued_at.elapsed());
                    if write_replication_payload(
                        send,
                        &frame.payload,
                        &stats,
                        &pressure,
                        id.get(),
                        age,
                    )
                    .await
                    {
                        stats
                            .snapshots_sent
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    } else {
                        stats
                            .snapshot_send_failed
                            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        write_failed = true;
                        break;
                    }
                }
                if write_failed {
                    exit = "replication_write";
                    break;
                }
            }
            maybe_interact = async {
                match interact_rx.as_mut() {
                    Some(rx) => rx.recv().await,
                    None => std::future::pending().await,
                }
            } => {
                match maybe_interact {
                    Some(event) => {
                        // Write this event and whatever else is already queued
                        // as one buffer, so a burst leaves as a few full
                        // packets instead of one small packet per message.
                        let batch = coalesce_server_events(event, interact_rx.as_mut());
                        if batch.superseded {
                            // A same-process reconnect took this character.
                            // Close whether or not the peer reads the notice:
                            // a peer that stopped reading must not keep the
                            // connection open on a character it lost.
                            exit = "superseded";
                            close_superseded(&connection, &mut send, &batch).await;
                            break;
                        }
                        let written = match &batch.bytes {
                            Some(bytes) => send.write_all(bytes).await.is_ok(),
                            None => false,
                        };
                        if !written {
                            exit = "control_write";
                            break;
                        }
                    }
                    None => interact_rx = None,
                }
            }
        }
    }

    if let Some(tx) = lease_renewal.take() {
        let _ = tx.send(true);
    }
    if let Some(mut lease) = occupancy.take() {
        let logged_out = if let (Some(worker), Some(tx)) = (&persist, &gameplay) {
            finish_logout(worker, tx, id).await
        } else {
            lease.tx.send_detach(id).await
        };
        if logged_out {
            lease.armed = false;
            channel.publish_left(login.as_str()).await;
        } else {
            stats
                .lifecycle_handoff_dropped
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }
    lease.remove_once();
    stats
        .session_destroyed
        .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    if transport_loss {
        stats
            .transport_loss
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    } else {
        stats
            .clean_disconnect
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
    let close_reason = connection
        .close_reason()
        .map_or_else(|| "open".to_string(), |reason| reason.to_string());
    println!(
        "disconnect connection_id={id} peer={} lived_ms={} exit={exit} transport_loss={transport_loss} close_reason={}",
        sanitize_log_text(&remote.to_string()),
        session.connected_since.elapsed().as_millis(),
        sanitize_log_text(&close_reason)
    );
    lifecycle.note_disconnect(us(session.connected_since.elapsed()));
    pressure.remove_client(id.get());
}

/// Player-sent developer commands gated by `allow_dev_commands`.
fn is_dev_command(msg: &ClientControl) -> bool {
    matches!(
        msg,
        ClientControl::DevSetChannel(_)
            | ClientControl::DevSetSpeed(_)
            | ClientControl::DevSetJump(_)
            | ClientControl::DevSpawnNpc(_)
            | ClientControl::DevSpawnMonster(_)
            | ClientControl::DevPresentationOneShot(_)
            | ClientControl::DevResetPlayer
    )
}

async fn read_client_control(
    recv: &mut RecvStream,
    stats: &ServerNetStats,
) -> Result<ClientControl, ControlReadError> {
    let mut prefix = [0u8; 4];
    recv.read_exact(&mut prefix)
        .await
        .map_err(|_| ControlReadError::Closed)?;
    let len = match peek_frame_len(&prefix) {
        Ok(len) => len,
        Err(purgatory_protocol::FrameError::InvalidLength(raw))
            if raw > purgatory_protocol::MAX_CONTROL_MESSAGE_BYTES =>
        {
            return Err(ControlReadError::Oversized);
        }
        Err(_) => return Err(ControlReadError::InvalidLength),
    };
    let len_usize = usize::try_from(len).map_err(|_| ControlReadError::Oversized)?;
    let mut payload = vec![0u8; len_usize];
    recv.read_exact(&mut payload)
        .await
        .map_err(|_| ControlReadError::Closed)?;
    stats.bytes_in.fetch_add(
        4u64.saturating_add(len_usize as u64),
        std::sync::atomic::Ordering::Relaxed,
    );
    decode_client_control(&payload).map_err(|_| ControlReadError::Decode)
}

/// Most server events written as one control-stream buffer.
const CONTROL_COALESCE_MAX: usize = 32;
/// How long a superseded connection may spend writing its close notice.
const SUPERSEDE_WRITE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);

/// Server events ready for one control-stream write.
struct EventBatch {
    /// The framed events, or `None` when one failed to encode.
    bytes: Option<Vec<u8>>,
    /// The batch ends with a supersede `Disconnect`; nothing after it is read.
    superseded: bool,
}

/// Frame `first` and any events already waiting in `queue` (up to
/// [`CONTROL_COALESCE_MAX`]) into one buffer. Stops after a `Disconnect`, so
/// the connection closes right after the notice and later events stay queued.
/// The frames are the same bytes separate writes would send; only the packet
/// boundaries change.
fn coalesce_server_events(
    first: ServerControl,
    mut queue: Option<&mut tokio::sync::mpsc::Receiver<ServerControl>>,
) -> EventBatch {
    let mut bytes = Vec::new();
    let mut encoded = true;
    let mut next = Some(first);
    let mut count = 0usize;
    while let Some(event) = next.take() {
        let superseded = matches!(event, ServerControl::Disconnect(_));
        encoded &= append_server_control(&mut bytes, &event);
        count += 1;
        if superseded {
            return EventBatch {
                bytes: encoded.then_some(bytes),
                superseded: true,
            };
        }
        if !encoded || count >= CONTROL_COALESCE_MAX {
            break;
        }
        next = queue.as_mut().and_then(|rx| rx.try_recv().ok());
    }
    EventBatch {
        bytes: encoded.then_some(bytes),
        superseded: false,
    }
}

/// Write a supersede batch (bounded), finish the stream and close with
/// `AlreadyConnected`.
async fn close_superseded(connection: &Connection, send: &mut SendStream, batch: &EventBatch) {
    if let Some(bytes) = &batch.bytes {
        let _ = tokio::time::timeout(SUPERSEDE_WRITE_TIMEOUT, send.write_all(bytes)).await;
    }
    let _ = send.finish();
    connection.close(
        DisconnectReasonCode::AlreadyConnected.as_u8().into(),
        DisconnectReasonCode::AlreadyConnected.as_str().as_bytes(),
    );
}

/// Append one framed control message. False if it could not be encoded.
fn append_server_control(buf: &mut Vec<u8>, msg: &ServerControl) -> bool {
    let Ok(payload) = encode_server_control(msg) else {
        return false;
    };
    let Ok(frame) = encode_frame(&payload) else {
        return false;
    };
    buf.extend_from_slice(&frame);
    true
}

async fn write_server_control(
    send: &mut SendStream,
    msg: &ServerControl,
) -> Result<(), DisconnectReason> {
    let payload = encode_server_control(msg)
        .map_err(|_| DisconnectReason::new(DisconnectReasonCode::Malformed, "encode"))?;
    let frame = encode_frame(&payload)
        .map_err(|_| DisconnectReason::new(DisconnectReasonCode::Malformed, "frame"))?;
    send.write_all(&frame)
        .await
        .map_err(|_| DisconnectReason::new(DisconnectReasonCode::Malformed, "write"))?;
    Ok(())
}

async fn write_replication_payload(
    send: &mut SendStream,
    payload: &[u8],
    stats: &ServerNetStats,
    pressure: &NetworkPressureBook,
    connection_id: u64,
    queue_age_us: u64,
) -> bool {
    stats
        .snapshot_size_max_bytes
        .fetch_max(payload.len() as u64, std::sync::atomic::Ordering::Relaxed);
    let encode_start = Instant::now();
    let Ok(frame) = encode_gameplay_frame(payload) else {
        stats
            .snapshot_encode_failed
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        return false;
    };
    let encode_us = us(encode_start.elapsed());
    stats
        .snapshot_encode_time_max_micros
        .fetch_max(encode_us, std::sync::atomic::Ordering::Relaxed);
    let n = frame.len() as u64;
    let drain_start = Instant::now();
    if send.write_all(&frame).await.is_ok() {
        let drain_us = us(drain_start.elapsed());
        pressure.note_write_drain(connection_id, drain_us, n, queue_age_us);
        stats
            .bytes_out
            .fetch_add(n, std::sync::atomic::Ordering::Relaxed);
        true
    } else {
        false
    }
}

/// Longest a refusal waits for the peer to acknowledge the Disconnect frame.
const DISCONNECT_FLUSH: std::time::Duration = std::time::Duration::from_millis(300);

/// Send `reason`, finish the stream and give the peer a bounded moment to
/// acknowledge it before closing, so the client sees the reason and detail
/// (for example `expired`, which tells it to refresh) rather than only the
/// QUIC close code.
async fn disconnect_flushed(
    connection: &Connection,
    send: &mut SendStream,
    reason: &DisconnectReason,
) {
    if write_server_control(send, &ServerControl::Disconnect(reason.clone()))
        .await
        .is_ok()
        && send.finish().is_ok()
    {
        let _ = tokio::time::timeout(DISCONNECT_FLUSH, send.stopped()).await;
    }
    connection.close(reason.code.as_u8().into(), reason.code.as_str().as_bytes());
}

async fn send_disconnect_best_effort(connection: &Connection, reason: &DisconnectReason) {
    if let Ok((mut send, _)) = connection.open_bi().await
        && write_server_control(&mut send, &ServerControl::Disconnect(reason.clone()))
            .await
            .is_ok()
    {
        let _ = send.finish();
    }
}

#[cfg(test)]
mod admission_race {
    use std::future::Future;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::time::Duration;

    use purgatory_common::{CharacterId, DevLogin};
    use purgatory_persistence::{
        CharacterNarrativeState, LeaseAuthority, OwnedRestore, PersistentCharacter,
        SessionAdmission,
    };
    use purgatory_protocol::{CharacterEnterRejection, ConnectionId, InputCommand, MoveAxis};

    use crate::network::gameplay::{GameplayOwner, InputUpdate, SeqDecision, gameplay_channels};
    use crate::network::lease_clock::LocalLeaseDeadline;
    use crate::network::persist::PersistenceHandle;
    use crate::network::session::{ConnectionCloser, ConnectionSession, SessionTable};
    use crate::network::spawn_channel_renewal;

    use super::{SUPERSEDE_DELIVERY_TIMEOUT, activate_owned_character};

    fn temp_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "purgatory-admit-race-{label}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    async fn advance_for(duration: Duration) {
        tokio::time::advance(duration + Duration::from_millis(50)).await;
        tokio::task::yield_now().await;
    }

    async fn until(label: &str, mut ready: impl FnMut() -> bool) {
        for _ in 0..100 {
            if ready() {
                return;
            }
            // Real sleep, not paused Tokio time: the persistence worker is an
            // OS thread, and a yield can finish before that thread enters.
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        panic!("timed out waiting for {label}");
    }

    /// The channel-renewal hold is set by the persistence worker thread.
    /// Paused Tokio time does not run that thread, so the wait has to observe
    /// real time. Yielding alone times out while the worker is still entering.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn channel_renewal_wait_observes_the_worker_thread() {
        let entered = Arc::new(AtomicBool::new(false));
        let flag = Arc::clone(&entered);
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(40));
            flag.store(true, Ordering::SeqCst);
        });
        until("channel renewal held", || entered.load(Ordering::SeqCst)).await;
    }

    fn leased_admission(character_id: CharacterId) -> SessionAdmission {
        SessionAdmission::Granted {
            authority: Some(LeaseAuthority {
                login: DevLogin::parse("dev.local").unwrap(),
                character_id,
                generation: 1,
            }),
            restore: Box::new(OwnedRestore {
                character: PersistentCharacter::new_default(character_id),
                items: Vec::new(),
                narrative: CharacterNarrativeState::default(),
                ability_cooldowns: Vec::new(),
            }),
        }
    }

    fn move_command(connection_id: ConnectionId) -> InputUpdate {
        InputUpdate::Command {
            connection_id,
            command: InputCommand {
                input_epoch: 0,
                sequence: 1,
                move_axis: MoveAxis::Right,
                jump_pressed: false,
                down_held: false,
                portal_held: false,
            },
        }
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn channel_stop_during_admit_does_not_enter_world() {
        let dir = temp_dir("channel");
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        worker.provision_dev_user(login.clone()).await.unwrap();
        let created = worker.create_character(login.clone(), "Alpha".into()).await;
        let purgatory_protocol::CreateCharacterResult::Created { roster } = created else {
            panic!("create character: {created:?}");
        };
        let character_id = roster[0].character_id;
        let admit_hold = worker.hold_next_admit();
        let renew_hold = worker.hold_next_channel_renewal();
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let channel_live = Arc::new(AtomicBool::new(true));
        let (_stop_tx, stop_rx) = tokio::sync::watch::channel(false);
        let connection_id = ConnectionId::from_raw(4);
        let sessions = empty_sessions();
        let mut admission = std::pin::pin!(activate_owned_character(
            &worker,
            &tx,
            &login,
            connection_id,
            character_id,
            0,
            &channel_live,
            &sessions,
            None,
            None,
        ));
        let mut outcome = None;
        for _ in 0..100 {
            if admit_hold.entered() {
                break;
            }
            std::future::poll_fn(|cx| {
                if outcome.is_none()
                    && let std::task::Poll::Ready(value) = admission.as_mut().poll(cx)
                {
                    outcome = Some(value);
                }
                std::task::Poll::Ready(())
            })
            .await;
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        assert!(
            admit_hold.entered() && outcome.is_none(),
            "admit reply was not held; finished={}",
            outcome.is_some()
        );
        spawn_channel_renewal(
            worker.clone(),
            tx.clone(),
            channel_live.clone(),
            stop_rx,
            LocalLeaseDeadline::from_request(
                tokio::time::Instant::now(),
                purgatory_persistence::CHANNEL_GENERATION_EXPIRY,
            ),
            0,
            1,
        );
        tokio::task::yield_now().await;
        advance_for(purgatory_persistence::CHANNEL_GENERATION_RENEWAL).await;
        until("channel renewal held", || renew_hold.entered()).await;
        advance_for(
            purgatory_persistence::CHANNEL_GENERATION_EXPIRY
                .saturating_sub(purgatory_persistence::CHANNEL_GENERATION_RENEWAL),
        )
        .await;
        until("channel renewal stop", || {
            !channel_live.load(Ordering::SeqCst)
        })
        .await;
        for _ in 0..5 {
            tokio::task::yield_now().await;
        }
        owner.drain(&mut life_rx, &mut input_rx);
        admit_hold.release();
        for _ in 0..100 {
            owner.drain(&mut life_rx, &mut input_rx);
            if outcome.is_some() {
                break;
            }
            std::future::poll_fn(|cx| {
                if outcome.is_none()
                    && let std::task::Poll::Ready(value) = admission.as_mut().poll(cx)
                {
                    outcome = Some(value);
                }
                std::task::Poll::Ready(())
            })
            .await;
            tokio::task::yield_now().await;
        }
        renew_hold.release();
        let result = outcome.expect("admission did not finish after the channel stop");
        let accepted_before = owner.input_accepted;
        tx.input.try_send(move_command(connection_id)).unwrap();
        owner.drain(&mut life_rx, &mut input_rx);
        assert!(
            matches!(result, Err(CharacterEnterRejection::StorageFailure)),
            "channel stop during admit still entered World: ok={} entity={:?}",
            result.is_ok(),
            owner.entity_of(connection_id)
        );
        assert!(owner.entity_of(connection_id).is_none());
        assert_eq!(owner.input_accepted, accepted_before);
        assert_eq!(
            owner.apply_input(move_command(connection_id)),
            SeqDecision::Stale
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn character_deadline_during_enter_does_not_enter_world() {
        let dir = temp_dir("character");
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        let character_id = CharacterId::from_raw(9);
        worker.script_next_admit(leased_admission(character_id));
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let channel_live = Arc::new(AtomicBool::new(true));
        let connection_id = ConnectionId::from_raw(5);
        let sessions = empty_sessions();
        let mut admission = std::pin::pin!(activate_owned_character(
            &worker,
            &tx,
            &login,
            connection_id,
            character_id,
            0,
            &channel_live,
            &sessions,
            None,
            None,
        ));
        let mut outcome = None;
        for _ in 0..100 {
            if !life_rx.is_empty() {
                break;
            }
            std::future::poll_fn(|cx| {
                if outcome.is_none()
                    && let std::task::Poll::Ready(value) = admission.as_mut().poll(cx)
                {
                    outcome = Some(value);
                }
                std::task::Poll::Ready(())
            })
            .await;
            // Real sleep, not paused Tokio time: the worker thread has to
            // answer before the deadline is advanced.
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        assert!(
            outcome.is_none() && !life_rx.is_empty(),
            "enter was not queued after the pre-enter deadline check; finished={}",
            outcome.is_some()
        );
        advance_for(purgatory_persistence::CHARACTER_LEASE_EXPIRY).await;
        for _ in 0..100 {
            owner.drain(&mut life_rx, &mut input_rx);
            if outcome.is_some() {
                break;
            }
            std::future::poll_fn(|cx| {
                if outcome.is_none()
                    && let std::task::Poll::Ready(value) = admission.as_mut().poll(cx)
                {
                    outcome = Some(value);
                }
                std::task::Poll::Ready(())
            })
            .await;
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        let result = outcome.expect("admission did not finish after the character deadline");
        let accepted_before = owner.input_accepted;
        tx.input.try_send(move_command(connection_id)).unwrap();
        owner.drain(&mut life_rx, &mut input_rx);
        assert!(
            matches!(result, Err(CharacterEnterRejection::StorageFailure)),
            "expired character deadline still entered World: ok={} entity={:?}",
            result.is_ok(),
            owner.entity_of(connection_id)
        );
        assert!(owner.entity_of(connection_id).is_none());
        assert_eq!(owner.input_accepted, accepted_before);
        assert_eq!(
            owner.apply_input(move_command(connection_id)),
            SeqDecision::Stale
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An old session that holds `character_id` under a lease, with its event
    /// queue (capacity 4) full of messages that are not a `Disconnect`, and a
    /// session-table entry whose close handle sets the returned flag.
    fn superseded_fixture(
        owner: &mut GameplayOwner,
        character_id: CharacterId,
        old: ConnectionId,
    ) -> (
        tokio::sync::mpsc::Receiver<purgatory_protocol::ServerControl>,
        Arc<std::sync::Mutex<SessionTable>>,
        Arc<AtomicBool>,
    ) {
        let (old_tx, mut old_rx) = tokio::sync::mpsc::channel(4);
        owner
            .enter(
                old,
                PersistentCharacter::new_default(character_id),
                None,
                Some(old_tx.clone()),
            )
            .unwrap();
        owner.set_authority(
            old,
            LeaseAuthority {
                login: DevLogin::parse("dev.local").unwrap(),
                character_id,
                generation: 1,
            },
        );
        while old_rx.try_recv().is_ok() {}
        while old_tx.try_send(marker()).is_ok() {}
        drop(old_tx);
        let sessions = empty_sessions();
        let closed = Arc::new(AtomicBool::new(false));
        {
            let mut table = sessions.lock().unwrap();
            table.insert(ConnectionSession {
                connection_id: old,
                protocol_version: purgatory_protocol::PROTOCOL_VERSION,
                connected_since: std::time::Instant::now(),
                remote: "127.0.0.1:1".parse().unwrap(),
            });
            let flag = Arc::clone(&closed);
            table.set_closer(
                old,
                ConnectionCloser::new(move || flag.store(true, Ordering::SeqCst)),
            );
        }
        (old_rx, sessions, closed)
    }

    fn marker() -> purgatory_protocol::ServerControl {
        purgatory_protocol::ServerControl::EnterCharacterRejected(CharacterEnterRejection::NotOwned)
    }

    /// Review fix (Phase 0 leftovers): the `Held` branch of
    /// `activate_owned_character` with the old connection's queue full. The
    /// old loop still gets every queued message and then the supersede close,
    /// last; once it has gone, nothing is force-closed.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn held_reconnect_with_a_full_old_queue_delivers_the_close_last() {
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        let character_id = CharacterId::from_raw(9);
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let old = ConnectionId::from_raw(1);
        let (mut old_rx, sessions, closed) = superseded_fixture(&mut owner, character_id, old);
        worker.script_next_admit(SessionAdmission::Held);

        let result = drive_admission_in(
            &worker,
            &mut owner,
            (&mut life_rx, &mut input_rx),
            &tx,
            &login,
            (ConnectionId::from_raw(2), character_id),
            &sessions,
        )
        .await;
        // The fixture store has no leases, so `supersede` fails after the
        // old session was saved and removed. The new entry is refused; the
        // old connection must still be told to go.
        assert!(
            matches!(result, Err(CharacterEnterRejection::StorageFailure)),
            "fixture supersede: ok={}",
            result.is_ok()
        );
        assert!(owner.entity_of(old).is_none(), "the old session left World");

        let mut seen = Vec::new();
        while let Some(message) = old_rx.recv().await {
            seen.push(message);
        }
        assert_eq!(
            seen.len(),
            5,
            "four queued messages, then the close: {seen:?}"
        );
        assert!(
            seen[..4].iter().all(|m| matches!(
                m,
                purgatory_protocol::ServerControl::EnterCharacterRejected(_)
            )),
            "{seen:?}"
        );
        assert!(
            matches!(
                seen.last(),
                Some(purgatory_protocol::ServerControl::Disconnect(reason))
                    if reason.code == purgatory_protocol::DisconnectReasonCode::AlreadyConnected
            ),
            "the supersede close comes last: {seen:?}"
        );
        // The old loop closes itself on that message and leaves the table.
        sessions.lock().unwrap().remove(old);
        tokio::time::advance(SUPERSEDE_DELIVERY_TIMEOUT + Duration::from_millis(50)).await;
        for _ in 0..5 {
            tokio::task::yield_now().await;
        }
        assert!(
            !closed.load(Ordering::SeqCst),
            "a connection that closed itself is not force-closed"
        );
    }

    /// Review fix (Phase 0 leftovers): an old connection that never drains
    /// its queue (its loop is parked writing to a peer that stopped reading)
    /// is closed from outside once the grace period ends.
    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn held_reconnect_force_closes_an_old_connection_that_never_drains() {
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        let character_id = CharacterId::from_raw(9);
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let old = ConnectionId::from_raw(1);
        let (mut old_rx, sessions, closed) = superseded_fixture(&mut owner, character_id, old);
        worker.script_next_admit(SessionAdmission::Held);

        let result = drive_admission_in(
            &worker,
            &mut owner,
            (&mut life_rx, &mut input_rx),
            &tx,
            &login,
            (ConnectionId::from_raw(2), character_id),
            &sessions,
        )
        .await;
        assert!(result.is_err());
        assert!(owner.entity_of(old).is_none());
        assert!(
            !closed.load(Ordering::SeqCst),
            "not before the grace period"
        );

        tokio::time::advance(SUPERSEDE_DELIVERY_TIMEOUT + Duration::from_millis(50)).await;
        // Condition + bounded poll budget (not a fixed yield count): under
        // paused time the supervise task only runs when polled, and Windows CI
        // needed more polls than a fixed handful of yields.
        let mut closed_ok = false;
        for _ in 0..10_000 {
            if closed.load(Ordering::SeqCst) {
                closed_ok = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            closed_ok,
            "the superseded connection was closed from outside"
        );
        // The notice never fit; the old queue holds only what was there.
        let mut left = 0;
        while let Ok(message) = old_rx.try_recv() {
            assert!(!matches!(
                message,
                purgatory_protocol::ServerControl::Disconnect(_)
            ));
            left += 1;
        }
        assert_eq!(left, 4);
    }

    /// 2344504 (review branch), in this branch's form: the reconnecting task
    /// is dropped after it read the freeze reply, while the handoff save is in
    /// flight and before `CompleteReconnectStop`. The old session must thaw.
    #[tokio::test]
    async fn a_reconnect_task_dropped_after_the_freeze_reply_thaws_the_old_session() {
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let save = worker.stall_next_command_save();
        let login = DevLogin::parse("dev.local").unwrap();
        let character_id = CharacterId::from_raw(9);
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let old = ConnectionId::from_raw(1);
        let (_old_rx, sessions, _closed) = superseded_fixture(&mut owner, character_id, old);
        worker.script_next_admit(SessionAdmission::Held);
        let channel_live = Arc::new(AtomicBool::new(true));
        let mut admission = Box::pin(activate_owned_character(
            &worker,
            &tx,
            &login,
            ConnectionId::from_raw(2),
            character_id,
            0,
            &channel_live,
            &sessions,
            None,
            None,
        ));

        // Poll until the owner has frozen the old session and the task has
        // read that reply; then stop polling before it can complete the stop.
        let mut frozen = false;
        for _ in 0..200 {
            owner.drain(&mut life_rx, &mut input_rx);
            let finished = std::future::poll_fn(|cx| {
                std::task::Poll::Ready(admission.as_mut().poll(cx).is_ready())
            })
            .await;
            assert!(!finished, "the admission must still be waiting on the save");
            if owner.is_reconnect_frozen(old) && save.entered() {
                frozen = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        assert!(frozen, "the old session was never frozen");

        drop(admission);
        save.release();
        owner.drain(&mut life_rx, &mut input_rx);
        assert!(
            owner.entity_of(old).is_some(),
            "the old session is still in World"
        );
        assert!(
            !owner.is_reconnect_frozen(old),
            "the old session must thaw, not stay frozen"
        );
        assert!(
            owner.freeze_for_reconnect(character_id).is_ok(),
            "a later reconnect can freeze it again"
        );
    }

    fn equipped_restore(
        character_id: CharacterId,
        content: purgatory_common::ContentId,
        slot: purgatory_persistence::DurableEquipmentSlot,
    ) -> SessionAdmission {
        use purgatory_common::ItemInstanceId;
        use purgatory_persistence::{CharacterItemLocation, ItemOwner, ItemRecord};
        SessionAdmission::Granted {
            authority: Some(LeaseAuthority {
                login: DevLogin::parse("dev.local").unwrap(),
                character_id,
                generation: 1,
            }),
            restore: Box::new(OwnedRestore {
                character: PersistentCharacter::new_default(character_id),
                items: vec![ItemRecord {
                    item_instance_id: ItemInstanceId::from_raw(7),
                    definition_content_id: content,
                    quantity: 1,
                    owner: ItemOwner::Character {
                        character_id,
                        location: CharacterItemLocation::Equipped { slot },
                    },
                }],
                narrative: CharacterNarrativeState::default(),
                ability_cooldowns: Vec::new(),
            }),
        }
    }

    fn empty_sessions() -> Arc<std::sync::Mutex<SessionTable>> {
        Arc::new(std::sync::Mutex::new(SessionTable::new()))
    }

    async fn drive_scripted_admission(
        worker: &PersistenceHandle,
        owner: &mut GameplayOwner,
        queues: (
            &mut tokio::sync::mpsc::Receiver<crate::network::gameplay::LifecycleCmd>,
            &mut tokio::sync::mpsc::Receiver<InputUpdate>,
        ),
        tx: &crate::network::gameplay::GameplayTx,
        login: &DevLogin,
        connection_id: ConnectionId,
        character_id: CharacterId,
    ) -> AdmissionOutcome {
        drive_admission_in(
            worker,
            owner,
            queues,
            tx,
            login,
            (connection_id, character_id),
            &empty_sessions(),
        )
        .await
    }

    type AdmissionOutcome = Result<
        (
            crate::network::replication::ReplicationDrain,
            tokio::sync::watch::Receiver<u64>,
            tokio::sync::mpsc::Receiver<purgatory_protocol::ServerControl>,
            Option<(LeaseAuthority, LocalLeaseDeadline)>,
            Option<u64>,
        ),
        CharacterEnterRejection,
    >;

    async fn drive_admission_in(
        worker: &PersistenceHandle,
        owner: &mut GameplayOwner,
        queues: (
            &mut tokio::sync::mpsc::Receiver<crate::network::gameplay::LifecycleCmd>,
            &mut tokio::sync::mpsc::Receiver<InputUpdate>,
        ),
        tx: &crate::network::gameplay::GameplayTx,
        login: &DevLogin,
        (connection_id, character_id): (ConnectionId, CharacterId),
        sessions: &Arc<std::sync::Mutex<SessionTable>>,
    ) -> AdmissionOutcome {
        let channel_live = Arc::new(AtomicBool::new(true));
        let mut admission = std::pin::pin!(activate_owned_character(
            worker,
            tx,
            login,
            connection_id,
            character_id,
            0,
            &channel_live,
            sessions,
            None,
            None,
        ));
        let (life_rx, input_rx) = queues;
        let mut outcome = None;
        for _ in 0..200 {
            owner.drain(life_rx, input_rx);
            std::future::poll_fn(|cx| {
                if outcome.is_none()
                    && let std::task::Poll::Ready(value) = admission.as_mut().poll(cx)
                {
                    outcome = Some(value);
                }
                std::task::Poll::Ready(())
            })
            .await;
            if outcome.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(2));
            tokio::task::yield_now().await;
        }
        outcome.expect("scripted admission did not finish")
    }

    #[tokio::test]
    async fn durable_restore_rejects_a_non_equippable_item_in_weapon() {
        let dir = temp_dir("potion-weapon");
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        worker.provision_dev_user(login.clone()).await.unwrap();
        let created = worker.create_character(login.clone(), "Alpha".into()).await;
        let purgatory_protocol::CreateCharacterResult::Created { roster } = created else {
            panic!("create character: {created:?}");
        };
        let character_id = roster[0].character_id;
        worker.script_next_admit(equipped_restore(
            character_id,
            purgatory_common::ContentId::from_raw(30011),
            purgatory_persistence::DurableEquipmentSlot::Weapon,
        ));
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let connection_id = ConnectionId::from_raw(31);
        let result = drive_scripted_admission(
            &worker,
            &mut owner,
            (&mut life_rx, &mut input_rx),
            &tx,
            &login,
            connection_id,
            character_id,
        )
        .await;
        assert!(
            matches!(result, Err(CharacterEnterRejection::GameplayEnterFailure)),
            "non-equippable weapon restore entered: ok={} entity={:?}",
            result.is_ok(),
            owner.entity_of(connection_id)
        );
        assert!(owner.entity_of(connection_id).is_none());
        assert_eq!(worker.release_calls_for_test(), 1);
        worker.shutdown(Duration::from_secs(2), None).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn durable_restore_rejects_an_equippable_item_in_the_wrong_slot() {
        let dir = temp_dir("cap-weapon");
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        worker.provision_dev_user(login.clone()).await.unwrap();
        let created = worker.create_character(login.clone(), "Alpha".into()).await;
        let purgatory_protocol::CreateCharacterResult::Created { roster } = created else {
            panic!("create character: {created:?}");
        };
        let character_id = roster[0].character_id;
        worker.script_next_admit(equipped_restore(
            character_id,
            purgatory_common::ContentId::from_raw(30001),
            purgatory_persistence::DurableEquipmentSlot::Weapon,
        ));
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let connection_id = ConnectionId::from_raw(32);
        let result = drive_scripted_admission(
            &worker,
            &mut owner,
            (&mut life_rx, &mut input_rx),
            &tx,
            &login,
            connection_id,
            character_id,
        )
        .await;
        assert!(
            matches!(result, Err(CharacterEnterRejection::GameplayEnterFailure)),
            "wrong-slot restore entered: ok={} entity={:?}",
            result.is_ok(),
            owner.entity_of(connection_id)
        );
        assert!(owner.entity_of(connection_id).is_none());
        assert_eq!(worker.release_calls_for_test(), 1);
        worker.shutdown(Duration::from_secs(2), None).await;
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn durable_restore_keeps_valid_equipment() {
        let dir = temp_dir("sword-weapon");
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let login = DevLogin::parse("dev.local").unwrap();
        worker.provision_dev_user(login.clone()).await.unwrap();
        let created = worker.create_character(login.clone(), "Alpha".into()).await;
        let purgatory_protocol::CreateCharacterResult::Created { roster } = created else {
            panic!("create character: {created:?}");
        };
        let character_id = roster[0].character_id;
        let sword = purgatory_common::ContentId::from_raw(30006);
        worker.script_next_admit(equipped_restore(
            character_id,
            sword,
            purgatory_persistence::DurableEquipmentSlot::Weapon,
        ));
        let (tx, mut life_rx, mut input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let connection_id = ConnectionId::from_raw(33);
        let result = drive_scripted_admission(
            &worker,
            &mut owner,
            (&mut life_rx, &mut input_rx),
            &tx,
            &login,
            connection_id,
            character_id,
        )
        .await;
        assert!(result.is_ok(), "valid equipment was rejected");
        let actor = owner.entity_of(connection_id).expect("player");
        assert_eq!(
            owner
                .world()
                .equipment_slot(actor, purgatory_simulation::EquipmentSlot::Weapon),
            Some(sword)
        );
        assert_eq!(worker.release_calls_for_test(), 0);
        worker.shutdown(Duration::from_secs(2), None).await;
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Phase 0, F4: the logout wait runs on paused Tokio time, so it is checked
/// without sleeping for real. The owner is driven by hand between polls.
#[cfg(test)]
mod logout_wait {
    use std::future::Future;
    use std::time::Duration;

    use purgatory_common::CharacterId;
    use purgatory_persistence::PersistentCharacter;
    use purgatory_protocol::ConnectionId;

    use crate::network::gameplay::{
        GameplayOwner, GameplayTx, InputUpdate, LifecycleCmd, gameplay_channels,
    };
    use crate::network::persist::PersistenceHandle;

    use super::{LOGOUT_PENDING_POLL, finish_logout_within};

    struct Harness {
        owner: GameplayOwner,
        tx: GameplayTx,
        life_rx: tokio::sync::mpsc::Receiver<LifecycleCmd>,
        input_rx: tokio::sync::mpsc::Receiver<InputUpdate>,
        connection: ConnectionId,
    }

    /// A file-mode session (no lease) with one durable command in flight.
    fn pending_session() -> Harness {
        let (tx, life_rx, input_rx) = gameplay_channels(8, 8);
        let mut owner = GameplayOwner::new();
        let connection = ConnectionId::from_raw(1);
        owner
            .enter(
                connection,
                PersistentCharacter::new_default(CharacterId::from_raw(7)),
                None,
                None,
            )
            .unwrap();
        assert!(owner.begin_durable(connection));
        Harness {
            owner,
            tx,
            life_rx,
            input_rx,
            connection,
        }
    }

    /// Polls `fut`, answering the owner's lifecycle queue between polls and
    /// advancing paused time by one logout poll per step. `on_step` runs
    /// before each step. Returns the output and the number of steps taken.
    async fn drive<F: Future>(
        harness: &mut Harness,
        fut: F,
        mut on_step: impl FnMut(&mut GameplayOwner, usize, ConnectionId),
    ) -> (F::Output, usize) {
        let mut fut = std::pin::pin!(fut);
        for step in 0..10_000 {
            on_step(&mut harness.owner, step, harness.connection);
            harness
                .owner
                .drain(&mut harness.life_rx, &mut harness.input_rx);
            let polled =
                std::future::poll_fn(|cx| std::task::Poll::Ready(fut.as_mut().poll(cx))).await;
            if let std::task::Poll::Ready(value) = polled {
                return (value, step);
            }
            harness
                .owner
                .drain(&mut harness.life_rx, &mut harness.input_rx);
            tokio::task::yield_now().await;
            tokio::time::advance(LOGOUT_PENDING_POLL).await;
        }
        panic!("logout did not finish");
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn logout_settles_after_the_pending_command_finishes() {
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let mut harness = pending_session();
        let started = tokio::time::Instant::now();
        let tx = harness.tx.clone();
        let connection = harness.connection;
        let (logged_out, steps) = drive(
            &mut harness,
            finish_logout_within(&worker, &tx, connection, Duration::from_secs(20)),
            |owner, step, connection| {
                if step == 4 {
                    owner.finish_durable(connection, 1);
                }
            },
        )
        .await;
        assert!(logged_out);
        assert!(steps >= 4, "it waited for the command: {steps} steps");
        let waited = started.elapsed();
        assert!(
            waited < Duration::from_secs(1),
            "it stopped waiting once settled, not at the limit: {waited:?}"
        );
        assert!(
            harness.owner.entity_of(connection).is_none(),
            "the logout itself removed the session"
        );
        worker.shutdown(Duration::from_secs(2), None).await;
    }

    #[tokio::test(flavor = "current_thread", start_paused = true)]
    async fn logout_falls_back_to_a_deferred_detach_when_it_never_settles() {
        let worker = PersistenceHandle::spawn_fixture().unwrap();
        let mut harness = pending_session();
        let started = tokio::time::Instant::now();
        let limit = Duration::from_millis(200);
        let tx = harness.tx.clone();
        let connection = harness.connection;
        let (logged_out, _) = drive(
            &mut harness,
            finish_logout_within(&worker, &tx, connection, limit),
            |_, _, _| {},
        )
        .await;
        assert!(logged_out, "the fallback detach was queued");
        assert!(started.elapsed() >= limit, "it waited the whole limit");
        harness
            .owner
            .drain(&mut harness.life_rx, &mut harness.input_rx);
        assert!(
            harness.owner.entity_of(connection).is_some(),
            "the pending command keeps the session until it settles"
        );
        harness.owner.finish_durable(connection, 1);
        assert!(
            harness.owner.entity_of(connection).is_none(),
            "the deferred detach applies once the command settles"
        );
        worker.shutdown(Duration::from_secs(2), None).await;
    }
}

/// Phase 1 (review M6): input hand-off never waits inside the select loop.
#[cfg(test)]
mod input_handoff {
    use purgatory_protocol::ConnectionId;

    use super::{InputHandoff, hand_off_input, queue_update, reserve_input};
    use crate::network::gameplay::{GameplayTx, InputUpdate};
    use crate::network::stats::ServerNetStats;
    use purgatory_protocol::{EquipRequest, PickupRequest, WireEntityId};

    fn tx_with_capacity(cap: usize) -> (GameplayTx, tokio::sync::mpsc::Receiver<InputUpdate>) {
        let (lifecycle, _life_rx) = tokio::sync::mpsc::channel(1);
        let (input, rx) = tokio::sync::mpsc::channel(cap);
        (GameplayTx { lifecycle, input }, rx)
    }

    fn cancel() -> InputUpdate {
        InputUpdate::HeldCancel {
            connection_id: ConnectionId::from_raw(5),
        }
    }

    #[tokio::test]
    async fn a_full_mailbox_stashes_instead_of_waiting_or_dropping() {
        let stats = ServerNetStats::default();
        let (tx, mut rx) = tx_with_capacity(1);
        assert!(matches!(
            hand_off_input(&tx, cancel(), &stats),
            InputHandoff::Sent
        ));
        let InputHandoff::Stashed(kept) = hand_off_input(&tx, cancel(), &stats) else {
            panic!("a full mailbox must hand the update back");
        };
        assert_eq!(
            stats
                .input_mailbox_stalls
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );

        // The reserve arm resolves only once the owner makes room.
        let mut reserve = Box::pin(reserve_input(Some(&tx)));
        assert!(futures_poll_once(reserve.as_mut()).await.is_none());
        let _ = rx.recv().await;
        let permit = reserve.await.expect("slot after drain");
        permit.send(kept);
        assert!(matches!(
            rx.recv().await,
            Some(InputUpdate::HeldCancel { .. })
        ));

        drop(rx);
        assert!(matches!(
            hand_off_input(&tx, cancel(), &stats),
            InputHandoff::Closed
        ));
    }

    /// Review fix (Phase 0/1, B.5): every control message that reaches
    /// gameplay, not only movement, waits in the stash when the mailbox is
    /// full and is applied after the updates already queued, so a pickup or
    /// equip is neither dropped nor reordered.
    #[tokio::test]
    async fn a_non_input_update_into_a_full_mailbox_is_stashed_in_order() {
        let stats = ServerNetStats::default();
        let (tx, mut rx) = tx_with_capacity(1);
        let mut stash: Option<InputUpdate> = None;

        assert!(queue_update(&tx, cancel(), &stats, &mut stash));
        assert!(stash.is_none(), "the first update fits");

        let pickup = InputUpdate::Pickup {
            connection_id: ConnectionId::from_raw(5),
            request: PickupRequest {
                seq: 1,
                target: WireEntityId {
                    index: 3,
                    generation: 1,
                },
            },
        };
        assert!(queue_update(&tx, pickup, &stats, &mut stash));
        assert!(matches!(stash, Some(InputUpdate::Pickup { .. })));
        assert_eq!(
            stats
                .input_mailbox_stalls
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );

        // The reader stays paused: the reserve arm only resolves once the
        // owner takes the queued update.
        let mut reserve = Box::pin(reserve_input(Some(&tx)));
        assert!(futures_poll_once(reserve.as_mut()).await.is_none());
        assert!(matches!(
            rx.recv().await,
            Some(InputUpdate::HeldCancel { .. })
        ));
        reserve
            .await
            .expect("slot after drain")
            .send(stash.take().expect("stashed update"));

        // A second non-input update stashes behind the pickup the same way.
        let equip = InputUpdate::Equip {
            connection_id: ConnectionId::from_raw(5),
            request: EquipRequest {
                seq: 2,
                slot: 0,
                item_instance_id: purgatory_common::ItemInstanceId::from_raw(8),
            },
        };
        assert!(queue_update(&tx, equip, &stats, &mut stash));
        assert!(matches!(stash, Some(InputUpdate::Equip { .. })));
        let permit = {
            assert!(matches!(
                rx.recv().await,
                Some(InputUpdate::Pickup { request, .. }) if request.seq == 1
            ));
            reserve_input(Some(&tx)).await.expect("slot after drain")
        };
        permit.send(stash.take().expect("stashed update"));
        assert!(matches!(
            rx.recv().await,
            Some(InputUpdate::Equip { request, .. }) if request.seq == 2
        ));
        assert_eq!(
            stats
                .input_mailbox_stalls
                .load(std::sync::atomic::Ordering::Relaxed),
            2
        );
        assert!(rx.try_recv().is_err(), "nothing dropped or duplicated");
    }

    #[tokio::test]
    async fn without_gameplay_the_reserve_arm_never_fires() {
        let mut reserve = Box::pin(reserve_input(None));
        assert!(futures_poll_once(reserve.as_mut()).await.is_none());
    }

    /// Poll a future once; `Some` if it finished.
    async fn futures_poll_once<F: std::future::Future + Unpin>(fut: F) -> Option<F::Output> {
        let mut fut = fut;
        std::future::poll_fn(|cx| {
            std::task::Poll::Ready(match std::pin::Pin::new(&mut fut).poll(cx) {
                std::task::Poll::Ready(v) => Some(v),
                std::task::Poll::Pending => None,
            })
        })
        .await
    }
}

#[cfg(test)]
mod control_coalesce {
    use purgatory_protocol::{
        CharacterEnterRejection, ServerControl, decode_payload, decode_server_control,
    };

    use super::{CONTROL_COALESCE_MAX, coalesce_server_events};
    use crate::network::gameplay::superseded_disconnect;

    fn marker() -> ServerControl {
        ServerControl::EnterCharacterRejected(CharacterEnterRejection::NotOwned)
    }

    fn decode_all(mut bytes: &[u8]) -> Vec<ServerControl> {
        let mut out = Vec::new();
        while !bytes.is_empty() {
            let (payload, rest) = decode_payload(bytes).unwrap();
            out.push(decode_server_control(payload).unwrap());
            bytes = rest;
        }
        out
    }

    #[test]
    fn queued_events_leave_as_one_buffer_of_the_same_frames_in_order() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        for _ in 0..(CONTROL_COALESCE_MAX + 5) {
            tx.try_send(marker()).unwrap();
        }
        let batch = coalesce_server_events(marker(), Some(&mut rx));
        assert!(!batch.superseded);
        let events = decode_all(&batch.bytes.unwrap());
        assert_eq!(events.len(), CONTROL_COALESCE_MAX, "bounded per write");
        assert_eq!(rx.len(), 6, "the rest wait for the next write");
    }

    #[test]
    fn a_supersede_notice_ends_the_batch_and_later_events_stay_queued() {
        let (tx, mut rx) = tokio::sync::mpsc::channel(8);
        tx.try_send(superseded_disconnect()).unwrap();
        tx.try_send(marker()).unwrap();
        let batch = coalesce_server_events(marker(), Some(&mut rx));
        assert!(batch.superseded);
        let events = decode_all(&batch.bytes.unwrap());
        assert_eq!(events.len(), 2);
        assert!(matches!(events[1], ServerControl::Disconnect(_)));
        assert_eq!(rx.len(), 1);
    }

    #[test]
    fn a_lone_event_without_a_queue_is_written_alone() {
        let batch = coalesce_server_events(marker(), None);
        assert!(!batch.superseded);
        assert_eq!(decode_all(&batch.bytes.unwrap()).len(), 1);
    }
}

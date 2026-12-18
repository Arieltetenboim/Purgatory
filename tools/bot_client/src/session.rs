//! Individual bot session state and network handling.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use quinn::{Connection, Endpoint, RecvStream, SendStream};

use purgatory_protocol::{
    ClientControl, ConnectionId, DevSetChannel, DisconnectReasonCode, HANDSHAKE_TIMEOUT, Hello,
    HelloCredential, InteractRejectReason, MoveAxis, PROTOCOL_VERSION, PortalActivate,
    ReplicatedKind, ReplicationFrame, ReplicationRecord, ServerControl, ServerInteract,
    WireEntityId, decode_server_control, encode_client_control, encode_frame, peek_frame_len,
};

use crate::behavior::{BotBehavior, BotProfile};
use crate::client_build;
use crate::roles::{BotRole, ReplicaView};
use crate::stream_reader::{
    ControlRead, Poll, ReadError, SnapshotRead, StreamReader, spawn_control_reader,
    spawn_replication_reader,
};

/// Non-blocking uni-stream accept so the single-threaded controller cannot stall.
/// Frame reads do not use a timeout: each receive stream has a reader task and
/// the controller polls it without blocking (see [`crate::stream_reader`]).
pub const STREAM_POLL_TIMEOUT: Duration = Duration::from_millis(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SessionState {
    Disconnected,
    Connecting,
    Handshaking,
    Connected,
    Failed,
}

#[derive(Default)]
pub struct SessionMetrics {
    pub commands_sent: u64,
    pub snapshots_received: u64,
    pub last_snapshot_at: Option<Instant>,
    pub last_snapshot_sequence: u32,
    pub local_grounded: bool,
    pub portal_attempts: u64,
    pub portal_out_of_range: u64,
    pub portal_rejected: u64,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct ControlPoll {
    pub out_of_range: u64,
    pub rejected: u64,
    pub disconnected: bool,
}

pub struct BotSession {
    pub bot_id: u32,
    pub login: String,
    pub role: BotRole,
    pub state: SessionState,
    pub metrics: SessionMetrics,
    pub behavior: BotBehavior,
    pub intent: purgatory_protocol::IntentNet,
    pub connection_id: Option<ConnectionId>,
    pub local_entity: Option<WireEntityId>,
    pub previous_local_entity: Option<WireEntityId>,
    pub last_disconnect: Option<DisconnectReasonCode>,
    /// Server detail text from the last `Disconnect`, when the server sent any.
    pub last_disconnect_detail: Option<String>,
    pub visible_portals: Vec<WireEntityId>,
    pub replica: ReplicaView,
    connection: Option<Connection>,
    send_stream: Option<SendStream>,
    control_recv: Option<StreamReader<ControlRead>>,
    snapshot_recv: Option<StreamReader<SnapshotRead>>,
    /// Client-owned connect-attempt start (not a server timestamp).
    pub attempt_to_quic_ready_us: Option<u64>,
    pub quic_ready_to_welcome_us: Option<u64>,
    pub attempt_to_welcome_us: Option<u64>,
}

struct ChannelHello {
    server: SocketAddr,
    server_name: String,
    credential: HelloCredential,
    enter_character: Option<purgatory_common::CharacterId>,
    channel: u32,
    frontend_only: bool,
}

impl BotSession {
    pub fn new(bot_id: u32, profile: BotProfile, seed: u64) -> Self {
        Self {
            bot_id,
            login: String::new(),
            role: BotRole::PersistentMove,
            state: SessionState::Disconnected,
            metrics: SessionMetrics::default(),
            behavior: BotBehavior::new(profile, seed, bot_id),
            intent: purgatory_protocol::IntentNet::default(),
            connection_id: None,
            local_entity: None,
            previous_local_entity: None,
            last_disconnect: None,
            last_disconnect_detail: None,
            visible_portals: Vec::new(),
            replica: ReplicaView::default(),
            connection: None,
            send_stream: None,
            control_recv: None,
            snapshot_recv: None,
            attempt_to_quic_ready_us: None,
            quic_ready_to_welcome_us: None,
            attempt_to_welcome_us: None,
        }
    }

    pub async fn connect(&mut self, endpoint: &Endpoint, server: SocketAddr) -> Result<(), String> {
        let login = format!("bot.{:04}", self.bot_id);
        self.connect_with_login(endpoint, server, &login).await
    }

    pub async fn connect_with_login(
        &mut self,
        endpoint: &Endpoint,
        server: SocketAddr,
        dev_login: &str,
    ) -> Result<(), String> {
        let channel = crate::lobby_entry::channel_for_game_port(server.port()).ok_or_else(|| {
            "Player entry needs a channel game port. It does not connect with a development login."
                .to_string()
        })?;
        let grant = crate::lobby_entry::admit_development(dev_login, channel).await?;
        let character = purgatory_common::CharacterId::from_raw(grant.character_id);
        let mut tries = 0u8;
        let result = loop {
            match self
                .connect_session(
                    endpoint,
                    dev_login,
                    ChannelHello {
                        server: grant.address,
                        server_name: grant.server_name.clone(),
                        credential: HelloCredential::AdmissionTicket(grant.ticket.clone()),
                        enter_character: Some(character),
                        channel: grant.channel,
                        frontend_only: false,
                    },
                )
                .await
            {
                Ok(()) => break Ok(()),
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

    pub(crate) async fn connect_frontend(
        &mut self,
        endpoint: &Endpoint,
        server: SocketAddr,
        dev_login: &str,
    ) -> Result<(), String> {
        self.connect_session(
            endpoint,
            dev_login,
            ChannelHello {
                server,
                server_name: "localhost".to_string(),
                credential: HelloCredential::DevLogin(dev_login.to_string()),
                enter_character: None,
                channel: 0,
                frontend_only: true,
            },
        )
        .await
    }

    async fn connect_session(
        &mut self,
        endpoint: &Endpoint,
        dev_login: &str,
        hello: ChannelHello,
    ) -> Result<(), String> {
        self.state = SessionState::Connecting;
        self.login = dev_login.to_string();
        self.last_disconnect = None;
        self.last_disconnect_detail = None;
        self.previous_local_entity = self.local_entity.take();
        self.local_entity = None;
        self.visible_portals.clear();
        self.replica = ReplicaView::default();
        self.control_recv = None;
        self.snapshot_recv = None;
        self.attempt_to_quic_ready_us = None;
        self.quic_ready_to_welcome_us = None;
        self.attempt_to_welcome_us = None;

        let attempt = Instant::now();
        let connecting = endpoint
            .connect(hello.server, &hello.server_name)
            .map_err(|e| format!("connect error: {e}"))?;

        let connection = tokio::time::timeout(HANDSHAKE_TIMEOUT, connecting)
            .await
            .map_err(|_| "QUIC connect timeout".to_string())?
            .map_err(|e| format!("QUIC connect failed: {e}"))?;
        let quic_ready = Instant::now();
        self.attempt_to_quic_ready_us = Some(us(attempt.elapsed()));

        self.state = SessionState::Handshaking;

        let (mut send, mut recv) = connection
            .open_bi()
            .await
            .map_err(|e| format!("open bi stream: {e}"))?;

        let build = if hello.frontend_only && dev_login == crate::PROBE_DEV_LOGIN {
            crate::probe_client_build()
        } else {
            client_build()
        };
        let hello_message = ClientControl::Hello(Hello {
            protocol_version: PROTOCOL_VERSION,
            client_build: build,
            credential: hello.credential,
        });
        write_client_control(&mut send, &hello_message).await?;

        let mut control_msg =
            tokio::time::timeout(HANDSHAKE_TIMEOUT, read_server_control(&mut recv))
                .await
                .map_err(|_| "Welcome timeout".to_string())?
                .map_err(|e| {
                    connection.close_reason().map_or_else(
                        || format!("read Welcome: {e}"),
                        |reason| format!("read Welcome: {e}; connection closed: {reason}"),
                    )
                })?;

        if !hello.frontend_only
            && let ServerControl::FrontendSessionReady(ready) = &control_msg
        {
            let connection_id = ready.connection_id;
            let character_id = if let Some(character_id) = hello.enter_character {
                character_id
            } else if let Some(character) = ready.roster.first() {
                character.character_id
            } else {
                return Err(
                    "player entry has no Lobby character. Channel login is not used.".into(),
                );
            };
            write_client_control(
                &mut send,
                &ClientControl::EnterCharacter {
                    character_id,
                    channel: hello.channel,
                },
            )
            .await?;
            control_msg = tokio::time::timeout(HANDSHAKE_TIMEOUT, read_server_control(&mut recv))
                .await
                .map_err(|_| "entry timeout")??;
            if let ServerControl::Welcome(welcome) = &control_msg
                && welcome.connection_id != connection_id
            {
                return Err("entry changed connection identity".into());
            }
        }

        match control_msg {
            ServerControl::FrontendSessionReady(ready) => {
                self.connection_id = Some(ready.connection_id);
                self.connection = Some(connection);
                self.send_stream = Some(send);
                self.control_recv = Some(spawn_control_reader(recv));
                self.state = SessionState::Connected;
                Ok(())
            }
            ServerControl::EnterCharacterRejected(_) | ServerControl::CreateCharacterResult(_) => {
                Err("unexpected create result during handshake".into())
            }
            ServerControl::TransferTo(_) | ServerControl::ChangeChannelRejected(_) => {
                Err("unexpected channel change message during handshake".into())
            }
            ServerControl::Welcome(welcome) => {
                self.intent.set_epoch(0);
                self.connection_id = Some(welcome.connection_id);
                self.connection = Some(connection);
                self.send_stream = Some(send);
                self.control_recv = Some(spawn_control_reader(recv));
                self.state = SessionState::Connected;
                self.quic_ready_to_welcome_us = Some(us(quic_ready.elapsed()));
                self.attempt_to_welcome_us = Some(us(attempt.elapsed()));
                Ok(())
            }
            ServerControl::Disconnect(reason) => {
                self.last_disconnect = Some(reason.code);
                self.last_disconnect_detail = Some(reason.detail.clone());
                self.state = SessionState::Failed;
                Err(format!("server rejected: {}", reason.code))
            }
            ServerControl::Interact(_) => {
                self.state = SessionState::Failed;
                Err("unexpected interact during handshake".into())
            }
            ServerControl::DialogueLine(_) => {
                self.state = SessionState::Failed;
                Err("unexpected dialogue line during handshake".into())
            }
            ServerControl::DialogueChoiceAccepted(_) => {
                self.state = SessionState::Failed;
                Err("unexpected dialogue choice during handshake".into())
            }
            ServerControl::Equipment(_) => {
                self.state = SessionState::Failed;
                Err("unexpected equipment during handshake".into())
            }
            ServerControl::PresentationOneShot(_) => {
                self.state = SessionState::Failed;
                Err("unexpected presentation oneshot during handshake".into())
            }
            ServerControl::Ability(_) => {
                self.state = SessionState::Failed;
                Err("unexpected ability during handshake".into())
            }
            ServerControl::AbilityGrants(_) => {
                self.state = SessionState::Failed;
                Err("unexpected ability grants during handshake".into())
            }
            ServerControl::Item(_) => {
                self.state = SessionState::Failed;
                Err("unexpected item result during handshake".into())
            }
            ServerControl::Inventory(_) => {
                self.state = SessionState::Failed;
                Err("unexpected inventory during handshake".into())
            }
            ServerControl::ChannelDirectory(_) => {
                self.state = SessionState::Failed;
                Err("unexpected channel directory during handshake".into())
            }
        }
    }

    /// Non-blocking uni accept. Must not stall the controller tick loop.
    pub async fn poll_accept_snapshot(&mut self) -> Result<(), String> {
        if self.snapshot_recv.is_some() {
            return Ok(());
        }
        let conn = self.connection.as_ref().ok_or("not connected")?;
        match tokio::time::timeout(STREAM_POLL_TIMEOUT, conn.accept_uni()).await {
            Ok(Ok(stream)) => {
                self.snapshot_recv = Some(spawn_replication_reader(stream));
                Ok(())
            }
            Ok(Err(e)) => Err(format!("accept uni: {e}")),
            Err(_) => Ok(()),
        }
    }

    pub async fn accept_snapshot_stream(&mut self) -> Result<(), String> {
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            self.poll_accept_snapshot().await?;
            if self.snapshot_recv.is_some() {
                return Ok(());
            }
            tokio::time::sleep(STREAM_POLL_TIMEOUT).await;
        }
        Err("accept uni timeout".into())
    }

    pub async fn poll_snapshot(&mut self) -> Result<Option<ReplicationFrame>, String> {
        let Some(reader) = self.snapshot_recv.as_mut() else {
            return Ok(None);
        };
        let frame = match reader.try_recv() {
            Poll::Empty => return Ok(None),
            Poll::Ended | Poll::Ready(Err(ReadError::Closed)) => {
                self.snapshot_recv = None;
                return Ok(None);
            }
            Poll::Ready(Err(ReadError::Broken(e))) => {
                self.snapshot_recv = None;
                return Err(e);
            }
            Poll::Ready(Err(ReadError::Undecodable(e))) => return Err(e),
            Poll::Ready(Ok(frame)) => frame,
        };

        self.metrics.snapshots_received += 1;
        self.metrics.last_snapshot_at = Some(Instant::now());
        self.metrics.last_snapshot_sequence = frame.snapshot_sequence;
        self.metrics.local_grounded = frame.local_grounded;
        self.intent.set_epoch(frame.input_epoch);
        self.behavior.on_snapshot(frame.local_grounded);
        self.local_entity = Some(frame.local_player_entity);
        self.replica.apply_frame(&frame);
        for record in &frame.records {
            match record {
                ReplicationRecord::Enter { entity, .. }
                    if entity.kind == ReplicatedKind::Portal =>
                {
                    if !self.visible_portals.contains(&entity.entity_id) {
                        self.visible_portals.push(entity.entity_id);
                    }
                }
                ReplicationRecord::Leave { entity_id } => {
                    self.visible_portals.retain(|id| id != entity_id);
                }
                _ => {}
            }
        }

        Ok(Some(frame))
    }

    pub async fn poll_control(&mut self) -> Result<ControlPoll, String> {
        let mut poll = ControlPoll::default();
        let Some(reader) = self.control_recv.as_mut() else {
            return Ok(poll);
        };

        let message = match reader.try_recv() {
            Poll::Empty => return Ok(poll),
            Poll::Ended | Poll::Ready(Err(ReadError::Closed)) => {
                self.control_recv = None;
                return Ok(poll);
            }
            Poll::Ready(Err(ReadError::Broken(e) | ReadError::Undecodable(e))) => return Err(e),
            Poll::Ready(Ok(message)) => message,
        };

        match message {
            ServerControl::Disconnect(reason) => {
                self.last_disconnect = Some(reason.code);
                self.last_disconnect_detail = Some(reason.detail);
                poll.disconnected = true;
            }
            ServerControl::Interact(ServerInteract::Rejected { reason, .. }) => {
                poll.rejected = 1;
                self.metrics.portal_rejected = self.metrics.portal_rejected.saturating_add(1);
                if reason == InteractRejectReason::OutOfRange {
                    poll.out_of_range = 1;
                    self.metrics.portal_out_of_range =
                        self.metrics.portal_out_of_range.saturating_add(1);
                }
            }
            ServerControl::EnterCharacterRejected(_)
            | ServerControl::FrontendSessionReady(_)
            | ServerControl::CreateCharacterResult(_)
            | ServerControl::Welcome(_)
            | ServerControl::Interact(_)
            | ServerControl::DialogueLine(_)
            | ServerControl::DialogueChoiceAccepted(_)
            | ServerControl::Equipment(_)
            | ServerControl::PresentationOneShot(_)
            | ServerControl::Ability(_)
            | ServerControl::AbilityGrants(_)
            | ServerControl::Item(_)
            | ServerControl::Inventory(_)
            | ServerControl::TransferTo(_)
            | ServerControl::ChangeChannelRejected(_)
            | ServerControl::ChannelDirectory(_) => {}
        }
        Ok(poll)
    }

    pub async fn send_tick(&mut self) -> Result<(), String> {
        let action = self.behavior.next_action();
        let (axis, jump, down) = self.behavior.action_to_input(action);
        self.send_input(axis, jump, down).await
    }

    pub async fn send_input(
        &mut self,
        axis: MoveAxis,
        jump: bool,
        down: bool,
    ) -> Result<(), String> {
        let Some(send) = self.send_stream.as_mut() else {
            return Err("not connected".into());
        };
        let cmd = self
            .intent
            .emit_tick(axis, jump, down)
            .ok_or("sequence overflow")?;
        write_client_control(send, &ClientControl::Input(cmd)).await?;
        self.metrics.commands_sent += 1;
        Ok(())
    }

    pub async fn send_portal_activate(&mut self, target: WireEntityId) -> Result<(), String> {
        let Some(send) = self.send_stream.as_mut() else {
            return Err("not connected".into());
        };
        write_client_control(
            send,
            &ClientControl::PortalActivate(PortalActivate { target }),
        )
        .await?;
        self.metrics.portal_attempts = self.metrics.portal_attempts.saturating_add(1);
        Ok(())
    }

    /// DEV-only channel switch. The server accepts it only when built with
    /// its `dev-commands` feature (on by default). A server built with
    /// `--no-default-features` refuses it without an answer (ADR-0085), so
    /// the bot stays on its channel. No bot scenario sends this today, and
    /// the protocol has no capability flag to check beforehand.
    pub async fn send_dev_set_channel(&mut self, channel: u32) -> Result<(), String> {
        let Some(send) = self.send_stream.as_mut() else {
            return Err("not connected".into());
        };
        write_client_control(
            send,
            &ClientControl::DevSetChannel(DevSetChannel { channel }),
        )
        .await
    }

    /// Close and Hello again with the same DevLogin. CharacterId is not on Welcome.
    pub async fn reconnect_same_login(
        &mut self,
        endpoint: &Endpoint,
        server: SocketAddr,
    ) -> Result<(), String> {
        let login = self.login.clone();
        if login.is_empty() {
            return Err("no login to reconnect".into());
        }
        self.close_and_wait(Duration::from_millis(200)).await;
        self.connect_with_login(endpoint, server, &login).await?;
        Ok(())
    }

    /// Human-readable cause of the last server `Disconnect`, including the
    /// server's detail text when it sent one. The server sends a detail only
    /// for some reasons: `Malformed` carries `identity` on a failed character
    /// lookup, `PreGameTimeout` carries none.
    /// (A server built without `dev-commands` refuses DEV commands without
    /// an answer and does not disconnect, ADR-0085.)
    #[must_use]
    pub fn disconnect_summary(&self) -> String {
        match (&self.last_disconnect, &self.last_disconnect_detail) {
            (Some(code), Some(detail)) if !detail.is_empty() => format!("{code} ({detail})"),
            (Some(code), _) => code.to_string(),
            (None, _) => "connection closed".to_string(),
        }
    }

    #[must_use]
    pub fn entity_changed_on_reconnect(&self) -> Option<bool> {
        match (self.previous_local_entity, self.local_entity) {
            (Some(prev), Some(now)) => Some(prev != now),
            _ => None,
        }
    }

    pub async fn close(&mut self) {
        if let Some(conn) = self.connection.take() {
            conn.close(0u32.into(), b"bot shutdown");
        }
        self.send_stream = None;
        self.control_recv = None;
        self.snapshot_recv = None;
        self.state = SessionState::Disconnected;
    }

    pub async fn close_and_wait(&mut self, wait: Duration) {
        if let Some(conn) = self.connection.take() {
            conn.close(0u32.into(), b"bot shutdown");
            let _ = tokio::time::timeout(wait, conn.closed()).await;
        }
        self.send_stream = None;
        self.control_recv = None;
        self.snapshot_recv = None;
        self.state = SessionState::Disconnected;
    }
}

fn us(d: Duration) -> u64 {
    u64::try_from(d.as_micros()).unwrap_or(u64::MAX)
}

pub(crate) async fn write_client_control(
    send: &mut SendStream,
    msg: &ClientControl,
) -> Result<(), String> {
    let payload = encode_client_control(msg).map_err(|e| format!("encode: {e}"))?;
    let frame = encode_frame(&payload).map_err(|e| format!("frame: {e}"))?;
    send.write_all(&frame).await.map_err(|e| match e {
        // The bare Display ("connection lost") hides why the connection ended.
        quinn::WriteError::ConnectionLost(cause) => format!("write: connection lost ({cause})"),
        other => format!("write: {other}"),
    })
}

/// Handshake-only sequential read. Its callers wrap it in a timeout whose
/// expiry abandons the whole connection, so a frame cut short there is never
/// read again. Live polling uses [`crate::stream_reader`] instead.
pub(crate) async fn read_server_control(recv: &mut RecvStream) -> Result<ServerControl, String> {
    let mut prefix = [0u8; 4];
    recv.read_exact(&mut prefix)
        .await
        .map_err(|e| format!("read prefix: {e}"))?;
    let len = peek_frame_len(&prefix).map_err(|e| format!("peek len: {e}"))?;
    let mut payload = vec![0u8; len as usize];
    recv.read_exact(&mut payload)
        .await
        .map_err(|e| format!("read payload: {e}"))?;
    decode_server_control(&payload).map_err(|e| format!("decode: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_timeouts_are_shorter_than_idle() {
        assert!(STREAM_POLL_TIMEOUT < Duration::from_secs(1));
        assert!(STREAM_POLL_TIMEOUT < purgatory_protocol::IDLE_TIMEOUT);
    }

    #[test]
    fn disconnect_summary_names_the_reason_and_any_detail() {
        let mut session = BotSession::new(1, BotProfile::Idle, 0);
        assert_eq!(session.disconnect_summary(), "connection closed");
        // The server closes an idle pre-game connection with this reason
        // and no detail text (ADR-0080).
        session.last_disconnect = Some(DisconnectReasonCode::PreGameTimeout);
        assert_eq!(
            session.disconnect_summary(),
            DisconnectReasonCode::PreGameTimeout.to_string()
        );
        // A refused character lookup carries the detail `identity`.
        session.last_disconnect = Some(DisconnectReasonCode::Malformed);
        session.last_disconnect_detail = Some("identity".into());
        assert_eq!(
            session.disconnect_summary(),
            format!("{} (identity)", DisconnectReasonCode::Malformed)
        );
    }
}

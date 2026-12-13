//! Cancel-safe framed reads for the session's QUIC receive streams.
//!
//! `RecvStream::read_exact` is not cancel-safe. Awaited directly as one arm of
//! the session `select!`, any other arm (input, ping tick, datagram, timer)
//! winning after part of a frame arrived drops those bytes and desynchronizes
//! the stream. Each receive stream is therefore owned by a reader task that
//! reads whole frames and forwards decoded messages, or the framing error that
//! ended the stream, over a bounded channel. Awaiting [`StreamReader::recv`] is
//! cancel-safe. When the channel is full the task stops reading, so a slow
//! session pushes back through QUIC flow control instead of growing memory.

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use purgatory_protocol::{
    FrameError, ReplicationFrame, ServerControl, decode_replication_frame, decode_server_control,
    peek_frame_len, peek_gameplay_frame_len,
};

use super::failure::NetworkFailureKind;
use super::runtime::classify_connection_error;

/// Decoded control messages held ahead of the session loop. With the frame
/// the task holds while it waits to send, read-ahead is at most two control
/// frames (ADR-0075).
pub(super) const CONTROL_READER_CAP: usize = 1;
/// Decoded replication frames held ahead of the session loop. Each is at most
/// `MAX_GAMEPLAY_SNAPSHOT_BYTES`.
pub(super) const REPLICATION_READER_CAP: usize = 8;

pub(super) enum SnapshotReadError {
    Closed,
    Malformed,
    FramingBroken,
    Disconnected(NetworkFailureKind),
}

pub(super) type ControlRead = Result<ServerControl, NetworkFailureKind>;
pub(super) type SnapshotRead = Result<ReplicationFrame, SnapshotReadError>;

/// Receiving end of one stream's reader task. Dropping it aborts the task,
/// which releases the stream.
pub(super) struct StreamReader<T> {
    rx: mpsc::Receiver<T>,
    task: JoinHandle<()>,
}

impl<T> StreamReader<T> {
    /// Cancel-safe. `None` once the task has ended and every item it sent was
    /// received.
    pub(super) async fn recv(&mut self) -> Option<T> {
        self.rx.recv().await
    }
}

impl<T> Drop for StreamReader<T> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// Reader for the bidirectional control stream. Every error ends the stream:
/// the session treats any control framing or decode failure as fatal.
pub(super) fn spawn_control_reader<R>(mut stream: R, verbose: bool) -> StreamReader<ControlRead>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    let (tx, rx) = mpsc::channel(CONTROL_READER_CAP);
    let task = tokio::spawn(async move {
        loop {
            let read = match read_frame(&mut stream, peek_frame_len).await {
                Ok(payload) => decode_server_control(&payload)
                    .map_err(|_| NetworkFailureKind::MalformedMessage),
                Err(FrameReadError::Io(err)) => Err(classify_io(&err, verbose)),
                Err(FrameReadError::Length) => Err(NetworkFailureKind::MalformedMessage),
            };
            let terminal = read.is_err();
            if tx.send(read).await.is_err() || terminal {
                return;
            }
        }
    });
    StreamReader { rx, task }
}

/// Reader for the replication uni stream. A frame that fails to decode keeps
/// the stream on a frame boundary and is reported without ending it.
pub(super) fn spawn_replication_reader<R>(
    mut stream: R,
    verbose: bool,
) -> StreamReader<SnapshotRead>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    let (tx, rx) = mpsc::channel(REPLICATION_READER_CAP);
    let task = tokio::spawn(async move {
        loop {
            let read = match read_frame(&mut stream, peek_gameplay_frame_len).await {
                Ok(payload) => {
                    decode_replication_frame(&payload).map_err(|_| SnapshotReadError::Malformed)
                }
                Err(FrameReadError::Io(err)) => Err(match classify_io(&err, verbose) {
                    NetworkFailureKind::TransportLost => SnapshotReadError::Closed,
                    kind => SnapshotReadError::Disconnected(kind),
                }),
                Err(FrameReadError::Length) => Err(SnapshotReadError::FramingBroken),
            };
            let terminal = !matches!(read, Ok(_) | Err(SnapshotReadError::Malformed));
            if tx.send(read).await.is_err() || terminal {
                return;
            }
        }
    });
    StreamReader { rx, task }
}

enum FrameReadError {
    Io(std::io::Error),
    Length,
}

/// One length-prefixed frame. `peek` validates the declared length before the
/// payload buffer is allocated.
async fn read_frame<R>(
    stream: &mut R,
    peek: fn(&[u8; 4]) -> Result<u32, FrameError>,
) -> Result<Vec<u8>, FrameReadError>
where
    R: AsyncRead + Unpin,
{
    let mut prefix = [0u8; 4];
    stream
        .read_exact(&mut prefix)
        .await
        .map_err(FrameReadError::Io)?;
    let len = peek(&prefix).map_err(|_| FrameReadError::Length)?;
    let len = usize::try_from(len).map_err(|_| FrameReadError::Length)?;
    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(FrameReadError::Io)?;
    Ok(payload)
}

/// Same classification as Quinn's own read errors: a lost connection keeps
/// its cause (timeout, application close, reset); a finished or reset stream
/// is a lost transport.
fn classify_io(err: &std::io::Error, verbose: bool) -> NetworkFailureKind {
    match err
        .get_ref()
        .and_then(|inner| inner.downcast_ref::<quinn::ReadError>())
    {
        Some(quinn::ReadError::ConnectionLost(lost)) => {
            classify_connection_error(lost.clone(), verbose)
        }
        _ => NetworkFailureKind::TransportLost,
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use purgatory_protocol::{
        ConnectionId, DisconnectReason, DisconnectReasonCode, MAX_CONTROL_MESSAGE_BYTES,
        PlatformSupportId, ReplicatedKind, ReplicationRecord, SnapshotEntity, Welcome,
        WireEntityId, encode_frame, encode_gameplay_frame, encode_replication_frame,
        encode_server_control,
    };
    use tokio::io::AsyncWriteExt;
    use tokio::time::timeout;

    use super::*;

    fn control_frame(msg: &ServerControl) -> Vec<u8> {
        encode_frame(&encode_server_control(msg).expect("encode")).expect("frame")
    }

    fn welcome(id: u64) -> ServerControl {
        ServerControl::Welcome(Welcome {
            protocol_version: purgatory_protocol::PROTOCOL_VERSION,
            connection_id: ConnectionId::from_raw(id),
            server_tick_rate: 30,
            server_label: "reader".into(),
        })
    }

    fn snapshot(sequence: u32) -> ReplicationFrame {
        let local = WireEntityId {
            index: 1,
            generation: 1,
        };
        ReplicationFrame {
            snapshot_sequence: sequence,
            server_tick: 10,
            local_player_entity: local,
            input_epoch: 0,
            last_acknowledged_input_sequence: 0,
            local_grounded: false,
            local_grounded_on: PlatformSupportId::NONE,
            local_ignored_platform: PlatformSupportId::NONE,
            continuation_debt: 0,
            local_dash: None,
            local_map: 1,
            local_channel: 0,
            local_instance: 0,
            observer_baseline_epoch: 0,
            records: vec![ReplicationRecord::Enter {
                entity: SnapshotEntity {
                    entity_id: local,
                    kind: ReplicatedKind::Player,
                    position: [3.0, 4.0],
                    velocity: [0.0, 0.0],
                },
                health: None,
                equipment: None,
                content_id: None,
            }],
            aoi_debug: None,
        }
    }

    fn snapshot_frame(frame: &ReplicationFrame) -> Vec<u8> {
        encode_gameplay_frame(&encode_replication_frame(frame).expect("encode")).expect("frame")
    }

    /// Writes `bytes` one at a time with a pause, as split QUIC packets would
    /// arrive, while the caller races a busy timer arm against the reader.
    fn dribble(mut peer: tokio::io::DuplexStream, bytes: Vec<u8>) -> JoinHandle<()> {
        tokio::spawn(async move {
            for byte in bytes {
                peer.write_all(&[byte]).await.expect("write byte");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            // Keep the stream open until the reader side is gone.
            let _ = peer.write_all(&[]).await;
            std::future::pending::<()>().await;
        })
    }

    async fn race_timer<T>(reader: &mut StreamReader<T>, want: usize) -> (Vec<T>, u32) {
        let mut ticks = tokio::time::interval(Duration::from_micros(200));
        let mut tick_wins = 0u32;
        let mut got = Vec::new();
        while got.len() < want {
            tokio::select! {
                biased;
                _ = ticks.tick() => tick_wins += 1,
                item = reader.recv() => got.push(item.expect("reader ended early")),
            }
        }
        (got, tick_wins)
    }

    #[tokio::test]
    async fn control_frames_dribbled_under_a_busy_select_decode_intact() {
        let (peer, ours) = tokio::io::duplex(1024);
        let sent = vec![
            welcome(7),
            ServerControl::Disconnect(DisconnectReason::new(
                DisconnectReasonCode::ServerShutdown,
                "bye",
            )),
            welcome(8),
        ];
        let writer = dribble(peer, sent.iter().flat_map(control_frame).collect());
        let mut reader = spawn_control_reader(ours, false);
        let (got, tick_wins) = race_timer(&mut reader, sent.len()).await;
        let got: Vec<ServerControl> = got
            .into_iter()
            .map(|item| item.unwrap_or_else(|kind| panic!("framing error {kind:?}")))
            .collect();
        assert_eq!(got, sent);
        assert!(tick_wins > 0, "the competing arm never fired");
        writer.abort();
    }

    #[tokio::test]
    async fn replication_frames_dribbled_under_a_busy_select_decode_intact() {
        let (peer, ours) = tokio::io::duplex(1024);
        let sent = vec![snapshot(1), snapshot(2)];
        let writer = dribble(peer, sent.iter().flat_map(snapshot_frame).collect());
        let mut reader = spawn_replication_reader(ours, false);
        let (got, tick_wins) = race_timer(&mut reader, sent.len()).await;
        for (got, sent) in got.into_iter().zip(&sent) {
            match got {
                Ok(frame) => assert_eq!(&frame, sent),
                Err(_) => panic!("snapshot framing error"),
            }
        }
        assert!(tick_wins > 0, "the competing arm never fired");
        writer.abort();
    }

    #[tokio::test]
    async fn bad_control_length_is_malformed_and_ends_the_stream() {
        let (mut peer, ours) = tokio::io::duplex(1024);
        let mut bytes = (MAX_CONTROL_MESSAGE_BYTES + 1).to_le_bytes().to_vec();
        bytes.extend(control_frame(&welcome(1)));
        peer.write_all(&bytes).await.expect("write");
        let mut reader = spawn_control_reader(ours, false);
        assert!(matches!(
            reader.recv().await,
            Some(Err(NetworkFailureKind::MalformedMessage))
        ));
        let end = timeout(Duration::from_secs(2), reader.recv())
            .await
            .expect("reader must not hang");
        assert!(end.is_none());
    }

    #[tokio::test]
    async fn undecodable_snapshot_is_skipped_on_its_frame_boundary() {
        let (mut peer, ours) = tokio::io::duplex(1024);
        let mut bytes = encode_gameplay_frame(&[0xEE; 3]).expect("frame");
        bytes.extend(snapshot_frame(&snapshot(5)));
        bytes.extend(0u32.to_le_bytes());
        peer.write_all(&bytes).await.expect("write");
        let mut reader = spawn_replication_reader(ours, false);
        assert!(matches!(
            reader.recv().await,
            Some(Err(SnapshotReadError::Malformed))
        ));
        assert!(matches!(reader.recv().await, Some(Ok(frame)) if frame.snapshot_sequence == 5));
        assert!(matches!(
            reader.recv().await,
            Some(Err(SnapshotReadError::FramingBroken))
        ));
        assert!(reader.recv().await.is_none());
    }

    #[tokio::test]
    async fn finished_stream_is_transport_lost() {
        let (mut peer, ours) = tokio::io::duplex(64);
        peer.write_all(&[0, 0]).await.expect("partial prefix");
        drop(peer);
        let mut control = spawn_control_reader(ours, false);
        assert!(matches!(
            control.recv().await,
            Some(Err(NetworkFailureKind::TransportLost))
        ));
        let (peer, ours) = tokio::io::duplex(64);
        drop(peer);
        let mut snapshots = spawn_replication_reader(ours, false);
        assert!(matches!(
            snapshots.recv().await,
            Some(Err(SnapshotReadError::Closed))
        ));
    }

    #[tokio::test]
    async fn slow_consumer_pushes_back_instead_of_buffering() {
        let (mut peer, ours) = tokio::io::duplex(64);
        let one = control_frame(&welcome(1));
        let count = CONTROL_READER_CAP * 20;
        let writer = tokio::spawn(async move {
            for _ in 0..count {
                peer.write_all(&one).await.expect("write");
            }
            peer
        });
        let mut reader = spawn_control_reader(ours, false);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            !writer.is_finished(),
            "the reader must stop pulling bytes once its channel is full"
        );
        for _ in 0..count {
            assert!(matches!(reader.recv().await, Some(Ok(_))));
        }
        let _peer = timeout(Duration::from_secs(2), writer)
            .await
            .expect("writer drains")
            .expect("join");
    }

    #[test]
    fn lost_connection_keeps_its_cause() {
        let timed_out: std::io::Error =
            quinn::ReadError::ConnectionLost(quinn::ConnectionError::TimedOut).into();
        assert_eq!(
            classify_io(&timed_out, false),
            classify_connection_error(quinn::ConnectionError::TimedOut, false)
        );
        let eof = std::io::Error::from(std::io::ErrorKind::UnexpectedEof);
        assert_eq!(classify_io(&eof, false), NetworkFailureKind::TransportLost);
    }
}

//! Cancel-safe framed reads for a bot's QUIC receive streams.
//!
//! `RecvStream::read_exact` is not cancel-safe. The bot used to poll each
//! stream with `timeout(read_exact)`: when the timeout fired after part of a
//! length prefix or payload had arrived, those bytes were dropped with the
//! future and the stream lost its frame boundary. Each receive stream is now
//! owned by a reader task that reads whole frames and forwards decoded
//! messages, or the error that ended the stream, over a bounded channel. The
//! controller polls with [`StreamReader::try_recv`], which never blocks and
//! never loses bytes. When the channel is full the task stops reading, so a
//! slow bot still pushes back through QUIC flow control.
//!
//! Same pattern as `apps/client/src/network/stream_reader.rs`; the bot cannot
//! depend on the client application crate, so this is a small local copy with
//! the bot's own error shape.

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::sync::mpsc;
use tokio::sync::mpsc::error::TryRecvError;
use tokio::task::JoinHandle;

use purgatory_protocol::{
    FrameError, ReplicationFrame, ServerControl, decode_replication_frame, decode_server_control,
    peek_frame_len, peek_gameplay_frame_len,
};

/// Decoded control messages held ahead of the controller. One, as before
/// the merge of the review-fix branch: `poll_control` takes one frame per
/// tick, and a deeper buffer would change what the load gates measure (see
/// "Phase 0/1 review fixes" in `docs/MMO_OVERHAUL_PROGRESS.md`).
pub(crate) const CONTROL_READER_CAP: usize = 1;
/// Decoded replication frames held ahead of the controller. Matches the
/// largest per-tick snapshot drain the controller uses.
pub(crate) const REPLICATION_READER_CAP: usize = 8;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ReadError {
    /// The stream ended between frames.
    Closed,
    /// The stream ended inside a frame or declared an invalid length. Ends the reader.
    Broken(String),
    /// One frame did not decode. The stream is still on a frame boundary.
    Undecodable(String),
}

pub(crate) type ControlRead = Result<ServerControl, ReadError>;
pub(crate) type SnapshotRead = Result<ReplicationFrame, ReadError>;

/// Non-blocking poll result.
#[derive(Debug)]
pub(crate) enum Poll<T> {
    Ready(T),
    /// Nothing complete has arrived yet.
    Empty,
    /// The reader task has ended and everything it sent was received.
    Ended,
}

/// Receiving end of one stream's reader task. Dropping it aborts the task,
/// which releases the stream.
pub(crate) struct StreamReader<T> {
    rx: mpsc::Receiver<T>,
    task: JoinHandle<()>,
}

impl<T> StreamReader<T> {
    pub(crate) fn try_recv(&mut self) -> Poll<T> {
        match self.rx.try_recv() {
            Ok(item) => Poll::Ready(item),
            Err(TryRecvError::Empty) => Poll::Empty,
            Err(TryRecvError::Disconnected) => Poll::Ended,
        }
    }

    /// Cancel-safe await for the next item. `None` once the task has ended.
    #[cfg(test)]
    pub(crate) async fn recv(&mut self) -> Option<T> {
        self.rx.recv().await
    }
}

impl<T> Drop for StreamReader<T> {
    fn drop(&mut self) {
        self.task.abort();
    }
}

pub(crate) fn spawn_control_reader<R>(stream: R) -> StreamReader<ControlRead>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    spawn_reader(stream, CONTROL_READER_CAP, peek_frame_len, |payload| {
        decode_server_control(payload).map_err(|e| format!("decode control: {e}"))
    })
}

pub(crate) fn spawn_replication_reader<R>(stream: R) -> StreamReader<SnapshotRead>
where
    R: AsyncRead + Unpin + Send + 'static,
{
    spawn_reader(
        stream,
        REPLICATION_READER_CAP,
        peek_gameplay_frame_len,
        |payload| decode_replication_frame(payload).map_err(|e| format!("decode frame: {e}")),
    )
}

fn spawn_reader<R, M>(
    mut stream: R,
    cap: usize,
    peek: fn(&[u8; 4]) -> Result<u32, FrameError>,
    decode: fn(&[u8]) -> Result<M, String>,
) -> StreamReader<Result<M, ReadError>>
where
    R: AsyncRead + Unpin + Send + 'static,
    M: Send + 'static,
{
    let (tx, rx) = mpsc::channel(cap);
    let task = tokio::spawn(async move {
        loop {
            let read = match read_frame(&mut stream, peek).await {
                Ok(payload) => decode(&payload).map_err(ReadError::Undecodable),
                Err(err) => Err(err),
            };
            let terminal = matches!(read, Err(ReadError::Closed | ReadError::Broken(_)));
            if tx.send(read).await.is_err() || terminal {
                return;
            }
        }
    });
    StreamReader { rx, task }
}

/// One length-prefixed frame. `peek` validates the declared length before the
/// payload buffer is allocated.
async fn read_frame<R>(
    stream: &mut R,
    peek: fn(&[u8; 4]) -> Result<u32, FrameError>,
) -> Result<Vec<u8>, ReadError>
where
    R: AsyncRead + Unpin,
{
    let mut prefix = [0u8; 4];
    let mut filled = 0;
    while filled < prefix.len() {
        match stream.read(&mut prefix[filled..]).await {
            Ok(0) if filled == 0 => return Err(ReadError::Closed),
            Ok(0) => {
                return Err(ReadError::Broken(
                    "stream ended inside a frame prefix".into(),
                ));
            }
            Ok(n) => filled += n,
            // A stream or connection error between frames ends the stream the
            // same way the previous poll did: quietly, on a frame boundary.
            Err(_) if filled == 0 => return Err(ReadError::Closed),
            Err(e) => return Err(ReadError::Broken(format!("read prefix: {e}"))),
        }
    }
    let len = peek(&prefix).map_err(|e| ReadError::Broken(format!("framing broken: {e}")))?;
    let len = usize::try_from(len).map_err(|_| ReadError::Broken("framing broken".into()))?;
    let mut payload = vec![0u8; len];
    stream
        .read_exact(&mut payload)
        .await
        .map_err(|e| ReadError::Broken(format!("read payload: {e}")))?;
    Ok(payload)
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
            server_label: "bot reader".into(),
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
    /// arrive, and then keeps the stream open.
    fn dribble(mut peer: tokio::io::DuplexStream, bytes: Vec<u8>) -> JoinHandle<()> {
        tokio::spawn(async move {
            for byte in bytes {
                peer.write_all(&[byte]).await.expect("write byte");
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            std::future::pending::<()>().await;
        })
    }

    /// Poll the way the controller does: one non-blocking check per short
    /// tick, so most checks land while a frame is only partly delivered.
    async fn poll_like_controller<T>(reader: &mut StreamReader<T>, want: usize) -> (Vec<T>, u32) {
        let mut empty_polls = 0u32;
        let mut got = Vec::new();
        let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        while got.len() < want {
            assert!(tokio::time::Instant::now() < deadline, "reader stalled");
            match reader.try_recv() {
                Poll::Ready(item) => got.push(item),
                Poll::Empty => {
                    empty_polls += 1;
                    tokio::time::sleep(Duration::from_micros(200)).await;
                }
                Poll::Ended => panic!("reader ended early"),
            }
        }
        (got, empty_polls)
    }

    #[tokio::test]
    async fn control_frames_dribbled_between_polls_decode_intact() {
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
        let mut reader = spawn_control_reader(ours);
        let (got, empty_polls) = poll_like_controller(&mut reader, sent.len()).await;
        let got: Vec<ServerControl> = got
            .into_iter()
            .map(|item| item.unwrap_or_else(|err| panic!("read error {err:?}")))
            .collect();
        assert_eq!(got, sent);
        assert!(empty_polls > 0, "polls never landed mid-frame");
        writer.abort();
    }

    #[tokio::test]
    async fn replication_frames_dribbled_between_polls_decode_intact() {
        let (peer, ours) = tokio::io::duplex(1024);
        let sent = vec![snapshot(1), snapshot(2)];
        let writer = dribble(peer, sent.iter().flat_map(snapshot_frame).collect());
        let mut reader = spawn_replication_reader(ours);
        let (got, empty_polls) = poll_like_controller(&mut reader, sent.len()).await;
        for (got, sent) in got.into_iter().zip(&sent) {
            assert_eq!(got.as_ref(), Ok(sent));
        }
        assert!(empty_polls > 0, "polls never landed mid-frame");
        writer.abort();
    }

    #[tokio::test]
    async fn bad_control_length_breaks_and_ends_the_stream() {
        let (mut peer, ours) = tokio::io::duplex(1024);
        let mut bytes = (MAX_CONTROL_MESSAGE_BYTES + 1).to_le_bytes().to_vec();
        bytes.extend(control_frame(&welcome(1)));
        peer.write_all(&bytes).await.expect("write");
        let mut reader = spawn_control_reader(ours);
        assert!(matches!(
            reader.recv().await,
            Some(Err(ReadError::Broken(_)))
        ));
        let end = timeout(Duration::from_secs(2), reader.recv())
            .await
            .expect("reader must not hang");
        assert!(end.is_none());
    }

    #[tokio::test]
    async fn undecodable_snapshot_keeps_the_frame_boundary() {
        let (mut peer, ours) = tokio::io::duplex(1024);
        let mut bytes = encode_gameplay_frame(&[0xEE; 3]).expect("frame");
        bytes.extend(snapshot_frame(&snapshot(5)));
        peer.write_all(&bytes).await.expect("write");
        drop(peer);
        let mut reader = spawn_replication_reader(ours);
        assert!(matches!(
            reader.recv().await,
            Some(Err(ReadError::Undecodable(_)))
        ));
        assert!(matches!(reader.recv().await, Some(Ok(frame)) if frame.snapshot_sequence == 5));
        assert_eq!(reader.recv().await, Some(Err(ReadError::Closed)));
        assert!(reader.recv().await.is_none());
    }

    #[tokio::test]
    async fn a_stream_that_ends_inside_a_frame_is_broken_not_closed() {
        let (mut peer, ours) = tokio::io::duplex(64);
        peer.write_all(&[0, 0]).await.expect("partial prefix");
        drop(peer);
        let mut control = spawn_control_reader(ours);
        assert!(matches!(
            control.recv().await,
            Some(Err(ReadError::Broken(_)))
        ));

        let (peer, ours) = tokio::io::duplex(64);
        drop(peer);
        let mut snapshots = spawn_replication_reader(ours);
        assert_eq!(snapshots.recv().await, Some(Err(ReadError::Closed)));
    }

    #[tokio::test]
    async fn dropping_the_reader_releases_the_stream() {
        let (mut peer, ours) = tokio::io::duplex(64);
        let reader = spawn_control_reader(ours);
        drop(reader);
        let wrote = timeout(Duration::from_secs(2), async {
            loop {
                if peer.write_all(&[0u8; 64]).await.is_err() {
                    return;
                }
                tokio::task::yield_now().await;
            }
        })
        .await;
        assert!(wrote.is_ok(), "the aborted task must drop its stream");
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
        let mut reader = spawn_control_reader(ours);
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
}

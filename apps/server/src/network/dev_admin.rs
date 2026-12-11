//! DEV-only loopback control plane for Developer Hub server commands.
//!
//! The Hub never mutates `World` directly and never pretends to be a gameplay
//! client. Requests are accepted only on localhost and are handed to the
//! existing bounded gameplay channel owned by [`super::gameplay::GameplayOwner`].

use std::collections::BTreeSet;
use std::sync::{Arc, Mutex};

use purgatory_common::{
    ContentId, DEFAULT_DEV_ADMIN_PORT, DEV_ADMIN_MAX_LINE_BYTES, DEV_ADMIN_PORT_ENV,
    DevAdminContentEntry, DevAdminMapEntry, DevAdminPlayer, DevAdminRequest, DevAdminResponse,
    DevAdminSnapshot,
};
use purgatory_content::{
    DialogueAction, DialogueCondition, LoadMode, PlacementKind, default_content_root, load_registry,
};
use purgatory_protocol::ConnectionId;
use tokio::io::{
    AsyncBufRead, AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader,
};
use tokio::net::{TcpListener, TcpStream};

use super::gameplay::{DevNarrativeCommand, GameplayTx};
use super::session::{SessionTable, lock_sessions};

#[derive(Clone)]
struct AdminCatalog {
    npcs: Arc<Vec<DevAdminContentEntry>>,
    monsters: Arc<Vec<DevAdminContentEntry>>,
    items: Arc<Vec<DevAdminContentEntry>>,
    facts: Arc<Vec<String>>,
    maps: Arc<Vec<DevAdminMapEntry>>,
}

pub(crate) fn spawn(
    gameplay: GameplayTx,
    sessions: Arc<Mutex<SessionTable>>,
) -> Result<(), String> {
    let port = std::env::var(DEV_ADMIN_PORT_ENV)
        .ok()
        .and_then(|value| value.parse::<u16>().ok())
        .unwrap_or(DEFAULT_DEV_ADMIN_PORT);

    let registry = load_registry(&default_content_root(), LoadMode::Full)
        .map_err(|err| format!("dev admin content: {err}"))?;
    let mut npcs = registry
        .iter_npc_dialogue_presentations()
        .map(|npc| DevAdminContentEntry {
            content_id: npc.content_id.token(),
            authored_id: npc.authored_id.clone(),
        })
        .collect::<Vec<_>>();
    npcs.sort_by(|a, b| a.authored_id.cmp(&b.authored_id));

    let mut monsters = registry
        .iter_monsters()
        .map(|monster| DevAdminContentEntry {
            content_id: monster.content_id.token(),
            authored_id: monster.authored_id.clone(),
        })
        .collect::<Vec<_>>();
    monsters.sort_by(|a, b| a.authored_id.cmp(&b.authored_id));

    let mut items = registry
        .iter_items()
        .map(|item| DevAdminContentEntry {
            content_id: item.content_id.token(),
            authored_id: item.authored_id.clone(),
        })
        .collect::<Vec<_>>();
    items.sort_by(|a, b| a.authored_id.cmp(&b.authored_id));

    let mut facts = BTreeSet::new();
    for dialogue in registry.iter_npc_dialogues() {
        for beat in &dialogue.beats {
            for condition in &beat.conditions {
                if let DialogueCondition::Fact { fact, .. } = condition {
                    facts.insert(fact.clone());
                }
            }
            for choice in &beat.choices {
                for action in &choice.actions {
                    if let DialogueAction::SetFact { fact, .. } = action {
                        facts.insert(fact.clone());
                    }
                }
            }
        }
    }

    let mut maps = registry
        .iter_maps()
        .map(|map| {
            let mut portals = registry
                .placements(&map.authored_id)
                .iter()
                .filter_map(|placement| match placement.kind {
                    PlacementKind::Portal => Some(placement.id.clone()),
                    PlacementKind::Entity => registry
                        .entity(&placement.content_authored)
                        .filter(|entity| {
                            entity.interactable
                                == Some(purgatory_simulation::InteractableKind::Portal)
                        })
                        .map(|_| placement.content_authored.clone()),
                    PlacementKind::Monster => None,
                })
                .collect::<Vec<_>>();
            portals.sort();
            portals.dedup();
            DevAdminMapEntry {
                authored_id: map.authored_id.clone(),
                portals,
            }
        })
        .collect::<Vec<_>>();
    maps.sort_by(|a, b| a.authored_id.cmp(&b.authored_id));

    let catalog = AdminCatalog {
        npcs: Arc::new(npcs),
        monsters: Arc::new(monsters),
        items: Arc::new(items),
        facts: Arc::new(facts.into_iter().collect()),
        maps: Arc::new(maps),
    };

    tokio::spawn(async move {
        let addr = format!("127.0.0.1:{port}");
        let listener = match TcpListener::bind(&addr).await {
            Ok(listener) => listener,
            Err(err) => {
                eprintln!("DEV_ADMIN disabled bind={addr} error={err}");
                return;
            }
        };
        println!("DEV_ADMIN listening on {addr}");

        loop {
            let (stream, peer) = match listener.accept().await {
                Ok(pair) => pair,
                Err(err) => {
                    eprintln!("DEV_ADMIN accept error={err}");
                    continue;
                }
            };
            if !peer.ip().is_loopback() {
                eprintln!("DEV_ADMIN reject non-loopback peer={peer}");
                continue;
            }
            let gameplay = gameplay.clone();
            let sessions = Arc::clone(&sessions);
            let catalog = catalog.clone();
            tokio::spawn(async move {
                if let Err(err) = handle_connection(stream, gameplay, sessions, catalog).await {
                    eprintln!("DEV_ADMIN connection error={err}");
                }
            });
        }
    });

    Ok(())
}

async fn handle_connection(
    stream: TcpStream,
    gameplay: GameplayTx,
    sessions: Arc<Mutex<SessionTable>>,
    catalog: AdminCatalog,
) -> Result<(), String> {
    let (read_half, mut write_half) = stream.into_split();
    serve_lines(read_half, &mut write_half, |request| {
        dispatch(request, &gameplay, &sessions, &catalog)
    })
    .await
}

/// Outcome of one bounded request-line read.
#[derive(Debug, Eq, PartialEq)]
enum RequestLine {
    Line,
    TooLong,
    Eof,
}

/// Reads one line into `buf` with its terminator stripped. Never buffers more
/// than the request bound plus a `\r\n` terminator.
async fn read_request_line<R>(reader: &mut R, buf: &mut Vec<u8>) -> std::io::Result<RequestLine>
where
    R: AsyncBufRead + Unpin,
{
    buf.clear();
    let limit = DEV_ADMIN_MAX_LINE_BYTES.saturating_add(2);
    let read = (&mut *reader)
        .take(u64::try_from(limit).unwrap_or(u64::MAX))
        .read_until(b'\n', buf)
        .await?;
    if read == 0 {
        return Ok(RequestLine::Eof);
    }
    if buf.last() == Some(&b'\n') {
        buf.pop();
        if buf.last() == Some(&b'\r') {
            buf.pop();
        }
    } else if read >= limit {
        // The bound was reached before any terminator.
        return Ok(RequestLine::TooLong);
    }
    if buf.len() > DEV_ADMIN_MAX_LINE_BYTES {
        return Ok(RequestLine::TooLong);
    }
    Ok(RequestLine::Line)
}

/// Serves newline-delimited JSON requests until EOF. A line that is too long
/// or is not a request ends the connection after one error response, so a
/// non-Hub peer (for example a browser's `POST / HTTP/1.1` preamble) never
/// gets a later line interpreted as a command.
async fn serve_lines<R, W, F, Fut>(read: R, write: &mut W, mut handle: F) -> Result<(), String>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
    F: FnMut(DevAdminRequest) -> Fut,
    Fut: std::future::Future<Output = DevAdminResponse>,
{
    let mut reader = BufReader::new(read);
    let mut line = Vec::new();
    loop {
        match read_request_line(&mut reader, &mut line)
            .await
            .map_err(|err| format!("read: {err}"))?
        {
            RequestLine::Eof => return Ok(()),
            RequestLine::TooLong => {
                write_response(write, &DevAdminResponse::command_err("request too large")).await?;
                return Ok(());
            }
            RequestLine::Line => {}
        }
        let request = match serde_json::from_slice::<DevAdminRequest>(&line) {
            Ok(request) => request,
            Err(err) => {
                write_response(
                    write,
                    &DevAdminResponse::command_err(format!("invalid request: {err}")),
                )
                .await?;
                return Ok(());
            }
        };
        let response = handle(request).await;
        write_response(write, &response).await?;
    }
}

async fn write_response<W>(writer: &mut W, response: &DevAdminResponse) -> Result<(), String>
where
    W: AsyncWrite + Unpin,
{
    let mut encoded = serde_json::to_vec(response).map_err(|err| format!("encode: {err}"))?;
    encoded.push(b'\n');
    writer
        .write_all(&encoded)
        .await
        .map_err(|err| format!("write: {err}"))
}

async fn dispatch(
    request: DevAdminRequest,
    gameplay: &GameplayTx,
    sessions: &Arc<Mutex<SessionTable>>,
    catalog: &AdminCatalog,
) -> DevAdminResponse {
    match request {
        DevAdminRequest::Snapshot => {
            let players = lock_sessions(sessions)
                .connection_ids()
                .into_iter()
                .map(|id| DevAdminPlayer {
                    connection_id: id.get(),
                })
                .collect();
            DevAdminResponse::Snapshot {
                snapshot: DevAdminSnapshot {
                    players,
                    npcs: catalog.npcs.as_ref().clone(),
                    monsters: catalog.monsters.as_ref().clone(),
                    items: catalog.items.as_ref().clone(),
                    facts: catalog.facts.as_ref().clone(),
                    maps: catalog.maps.as_ref().clone(),
                },
            }
        }
        DevAdminRequest::SpawnNpc {
            connection_id,
            npc_content_id,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            if !catalog
                .npcs
                .iter()
                .any(|npc| npc.content_id == npc_content_id)
            {
                return DevAdminResponse::command_err(format!(
                    "ContentId {npc_content_id} is not an authored NPC"
                ));
            }
            accepted(
                gameplay
                    .send_dev_spawn_npc(
                        ConnectionId::from_raw(connection_id),
                        ContentId::from_token(npc_content_id),
                    )
                    .await,
                format!("Spawn NPC {npc_content_id} near connection {connection_id}"),
            )
        }
        DevAdminRequest::SpawnMonster {
            connection_id,
            monster_content_id,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            if !catalog
                .monsters
                .iter()
                .any(|monster| monster.content_id == monster_content_id)
            {
                return DevAdminResponse::command_err(format!(
                    "ContentId {monster_content_id} is not an authored Monster"
                ));
            }
            accepted(
                gameplay
                    .send_dev_spawn_monster(
                        ConnectionId::from_raw(connection_id),
                        ContentId::from_token(monster_content_id),
                    )
                    .await,
                format!("Spawn Monster {monster_content_id} near connection {connection_id}"),
            )
        }
        DevAdminRequest::SpawnItem {
            connection_id,
            item_content_id,
            quantity,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            if quantity == 0 {
                return DevAdminResponse::command_err("item quantity must be greater than zero");
            }
            if !catalog
                .items
                .iter()
                .any(|item| item.content_id == item_content_id)
            {
                return DevAdminResponse::command_err(format!(
                    "ContentId {item_content_id} is not an authored item"
                ));
            }
            match gameplay
                .send_dev_spawn_item(
                    ConnectionId::from_raw(connection_id),
                    ContentId::from_token(item_content_id),
                    quantity,
                )
                .await
            {
                Ok(()) => {
                    let message = format!(
                        "Spawn Item {item_content_id} x{quantity} near connection {connection_id}"
                    );
                    println!("DEV_ADMIN {message}");
                    DevAdminResponse::command_ok(message)
                }
                Err(message) => DevAdminResponse::command_err(message),
            }
        }
        DevAdminRequest::SetNarrativeFact {
            connection_id,
            fact_id,
            value,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            narrative_result(
                gameplay
                    .send_dev_narrative(
                        ConnectionId::from_raw(connection_id),
                        DevNarrativeCommand::SetFact {
                            fact_id: fact_id.clone(),
                            value,
                        },
                    )
                    .await,
                format!("Set fact {fact_id}={value} for connection {connection_id}"),
            )
        }
        DevAdminRequest::ClearNarrativeFact {
            connection_id,
            fact_id,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            narrative_result(
                gameplay
                    .send_dev_narrative(
                        ConnectionId::from_raw(connection_id),
                        DevNarrativeCommand::ClearFact {
                            fact_id: fact_id.clone(),
                        },
                    )
                    .await,
                format!("Clear fact {fact_id} for connection {connection_id}"),
            )
        }
        DevAdminRequest::MarkNpcMet {
            connection_id,
            npc_authored_id,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            narrative_result(
                gameplay
                    .send_dev_narrative(
                        ConnectionId::from_raw(connection_id),
                        DevNarrativeCommand::MarkNpcMet {
                            npc_authored_id: npc_authored_id.clone(),
                        },
                    )
                    .await,
                format!("Mark NPC met {npc_authored_id} for connection {connection_id}"),
            )
        }
        DevAdminRequest::ResetNarrative { connection_id } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            narrative_result(
                gameplay
                    .send_dev_narrative(
                        ConnectionId::from_raw(connection_id),
                        DevNarrativeCommand::Reset,
                    )
                    .await,
                format!("Reset narrative state for connection {connection_id}"),
            )
        }
        DevAdminRequest::ResetPlayer { connection_id } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            accepted(
                gameplay
                    .send_dev_reset_player(ConnectionId::from_raw(connection_id))
                    .await,
                format!("Reset connection {connection_id} to map spawn"),
            )
        }
        DevAdminRequest::TransitionPlayer {
            connection_id,
            map_authored,
            portal_id,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            let Some(map) = catalog
                .maps
                .iter()
                .find(|map| map.authored_id == map_authored)
            else {
                return DevAdminResponse::command_err(format!(
                    "unknown authored map {map_authored}"
                ));
            };
            if let Some(portal) = portal_id.as_deref()
                && !map.portals.iter().any(|candidate| candidate == portal)
            {
                return DevAdminResponse::command_err(format!(
                    "portal {portal} is not placed on {map_authored}"
                ));
            }
            let arrival = portal_id
                .as_deref()
                .map(|portal| format!("{map_authored} · {portal}"))
                .unwrap_or_else(|| format!("{map_authored} · Default Spawn"));
            narrative_result(
                gameplay
                    .send_dev_transition(
                        ConnectionId::from_raw(connection_id),
                        map_authored,
                        portal_id,
                    )
                    .await,
                format!("Transition connection {connection_id} to {arrival}"),
            )
        }
        DevAdminRequest::SetChannel {
            connection_id,
            channel,
        } => {
            if !session_exists(sessions, connection_id) {
                return inactive(connection_id);
            }
            accepted(
                gameplay
                    .send_dev_set_channel(ConnectionId::from_raw(connection_id), channel)
                    .await,
                format!("Set connection {connection_id} channel to {channel}"),
            )
        }
    }
}

fn narrative_result(result: Result<(), String>, message: String) -> DevAdminResponse {
    match result {
        Ok(()) => {
            println!("DEV_ADMIN {message}");
            DevAdminResponse::command_ok(message)
        }
        Err(error) => DevAdminResponse::command_err(error),
    }
}

fn inactive(connection_id: u64) -> DevAdminResponse {
    DevAdminResponse::command_err(format!("connection {connection_id} is not active"))
}

fn session_exists(sessions: &Arc<Mutex<SessionTable>>, raw: u64) -> bool {
    lock_sessions(sessions)
        .connection_ids()
        .into_iter()
        .any(|id| id.get() == raw)
}

fn accepted(ok: bool, message: String) -> DevAdminResponse {
    if ok {
        println!("DEV_ADMIN {message}");
        DevAdminResponse::command_ok(message)
    } else {
        DevAdminResponse::command_err("gameplay command queue closed")
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::Duration;

    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    use super::*;

    /// Runs `serve_lines` against `input`, then returns every response line
    /// and how many requests reached the handler.
    async fn serve(input: Vec<u8>, keep_open: bool) -> (Vec<DevAdminResponse>, usize) {
        let (mut client, server) = tokio::io::duplex(64 * 1024);
        let (server_read, mut server_write) = tokio::io::split(server);
        let handled = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&handled);
        let task = tokio::spawn(async move {
            serve_lines(server_read, &mut server_write, |_request| {
                counter.fetch_add(1, Ordering::Relaxed);
                async { DevAdminResponse::command_ok("handled") }
            })
            .await
        });
        client.write_all(&input).await.expect("write input");
        if !keep_open {
            client.shutdown().await.expect("shutdown write");
        }
        // The server must finish on its own even while the peer keeps its
        // write side open.
        let served = tokio::time::timeout(Duration::from_secs(2), task)
            .await
            .expect("serve_lines must close the connection itself")
            .expect("join");
        assert!(served.is_ok(), "{served:?}");
        let mut responses = Vec::new();
        let mut lines = BufReader::new(client).lines();
        while let Ok(Ok(Some(line))) =
            tokio::time::timeout(Duration::from_millis(200), lines.next_line()).await
        {
            responses.push(serde_json::from_str(&line).expect("response json"));
        }
        (responses, handled.load(Ordering::Relaxed))
    }

    fn is_err(response: &DevAdminResponse, needle: &str) -> bool {
        matches!(response, DevAdminResponse::Command { ok: false, message } if message.contains(needle))
    }

    #[tokio::test]
    async fn valid_requests_are_served_until_eof() {
        let input =
            b"{\"type\":\"snapshot\"}\n{\"type\":\"snapshot\"}\r\n{\"type\":\"snapshot\"}".to_vec();
        let (responses, handled) = serve(input, false).await;
        assert_eq!(handled, 3);
        assert_eq!(responses.len(), 3);
    }

    #[tokio::test]
    async fn browser_post_preamble_closes_before_the_json_body() {
        let body = "{\"type\":\"reset_player\",\"connection_id\":1}";
        let input = format!(
            "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Type: text/plain\r\nContent-Length: {}\r\n\r\n{body}\n",
            body.len()
        );
        let (responses, handled) = serve(input.into_bytes(), true).await;
        assert_eq!(handled, 0, "no line after the HTTP preamble may dispatch");
        assert_eq!(responses.len(), 1);
        assert!(is_err(&responses[0], "invalid request"), "{responses:?}");
    }

    #[tokio::test]
    async fn invalid_line_closes_even_after_a_valid_request() {
        let input = b"{\"type\":\"snapshot\"}\nnot json\n{\"type\":\"snapshot\"}\n".to_vec();
        let (responses, handled) = serve(input, true).await;
        assert_eq!(handled, 1);
        assert_eq!(responses.len(), 2);
        assert!(is_err(&responses[1], "invalid request"), "{responses:?}");
    }

    #[tokio::test]
    async fn overlong_line_closes_without_waiting_for_a_terminator() {
        // More than the bound and no newline, with the peer still open: the
        // old `lines()` reader kept buffering until a newline arrived.
        let input = vec![b'x'; DEV_ADMIN_MAX_LINE_BYTES + 64];
        let (responses, handled) = serve(input, true).await;
        assert_eq!(handled, 0);
        assert_eq!(responses.len(), 1);
        assert!(is_err(&responses[0], "too large"), "{responses:?}");
    }

    #[tokio::test]
    async fn line_length_bound_is_exact() {
        let mut buf = Vec::new();
        let mut at_bound = vec![b'a'; DEV_ADMIN_MAX_LINE_BYTES];
        at_bound.extend_from_slice(b"\r\n");
        let mut reader = BufReader::new(&at_bound[..]);
        assert_eq!(
            read_request_line(&mut reader, &mut buf).await.unwrap(),
            RequestLine::Line
        );
        assert_eq!(buf.len(), DEV_ADMIN_MAX_LINE_BYTES);

        let mut over = vec![b'a'; DEV_ADMIN_MAX_LINE_BYTES + 1];
        over.push(b'\n');
        let mut reader = BufReader::new(&over[..]);
        assert_eq!(
            read_request_line(&mut reader, &mut buf).await.unwrap(),
            RequestLine::TooLong
        );
        assert!(buf.len() <= DEV_ADMIN_MAX_LINE_BYTES + 2);
    }
}

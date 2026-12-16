//! Lobby inspection path. It stops before Enter World and does not open a channel.
//!
//! Set `PURGATORY_LOBBY_URL` (Hub: Lobby select). The ordinary client, without
//! that variable, remains the playable channel login and does not receive
//! roster equipment.

use std::io::{Read, Write};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use purgatory_protocol::{
    ChannelDirectory, ChannelDirectoryAvailability, ChannelDirectoryRow, ChannelDirectoryRowStatus,
};

use crate::frontend_runtime::LobbyCard;

enum Job {
    OpenDev { id: u64, login: String },
    Directory { id: u64 },
    Roster { id: u64, channel: u32 },
    Create { id: u64, channel: u32, name: String },
    Close { id: u64 },
}

pub(crate) enum LobbyEvent {
    Directory(ChannelDirectory),
    Roster { channel: u32, cards: Vec<LobbyCard> },
    Failed { message: String },
    Closed,
}

struct Reply {
    id: u64,
    event: LobbyEvent,
}

struct OpenSession {
    id: String,
    generation: u64,
}

pub(crate) struct LobbyBrowse {
    jobs: Sender<Job>,
    replies: Receiver<Reply>,
    request: u64,
    session: Option<OpenSession>,
    pub(crate) notice: String,
}

impl LobbyBrowse {
    pub(crate) fn from_env() -> Option<Self> {
        let url = std::env::var("PURGATORY_LOBBY_URL").ok()?;
        let url = url.trim();
        if url.is_empty() {
            return None;
        }
        let (host, port) = parse_loopback(url)?;
        let (jobs_tx, jobs_rx) = channel();
        let (replies_tx, replies_rx) = channel();
        let worker_host = host.clone();
        thread::Builder::new()
            .name("lobby-browse".into())
            .spawn(move || worker(worker_host, port, jobs_rx, replies_tx))
            .ok()?;
        println!(
            "PURGATORY lobby frontend {host}:{port}. Character select uses the Lobby roster. Enter World is not connected. Launch without PURGATORY_LOBBY_URL for the playable channel login."
        );
        Some(Self {
            jobs: jobs_tx,
            replies: replies_rx,
            request: 0,
            session: None,
            notice: "Lobby character select. Development login. Enter World waits for admission."
                .into(),
        })
    }

    pub(crate) fn open_dev(&mut self, login: String) {
        self.session = None;
        self.notice = "Opening the Lobby session.".into();
        let id = self.bump();
        self.send(Job::OpenDev { id, login });
    }

    pub(crate) fn refresh_directory(&mut self) {
        if self.session.is_none() {
            return;
        }
        let id = self.bump();
        self.send(Job::Directory { id });
    }

    pub(crate) fn roster(&mut self, channel: u32) {
        if self.session.is_none() {
            return;
        }
        self.notice = "Loading characters.".into();
        let id = self.bump();
        self.send(Job::Roster { id, channel });
    }

    pub(crate) fn create(&mut self, channel: u32, name: String) {
        if self.session.is_none() {
            return;
        }
        let id = self.bump();
        self.send(Job::Create { id, channel, name });
    }

    pub(crate) fn note_open(&mut self) {
        if self.session.is_none() {
            self.session = Some(OpenSession {
                id: String::new(),
                generation: 0,
            });
        }
    }

    pub(crate) fn close(&mut self) {
        self.session = None;
        let id = self.bump();
        self.send(Job::Close { id });
    }

    pub(crate) fn hold_enter_world(&mut self) {
        self.notice =
            "Enter World is not connected. This Lobby session did not join a channel.".into();
    }

    pub(crate) fn poll(&mut self) -> Option<LobbyEvent> {
        let reply = self.replies.try_recv().ok()?;
        if reply.id != self.request && !matches!(reply.event, LobbyEvent::Closed) {
            return None;
        }
        Some(reply.event)
    }

    fn bump(&mut self) -> u64 {
        self.request = self.request.saturating_add(1);
        self.request
    }

    fn send(&mut self, job: Job) {
        if self.jobs.send(job).is_err() {
            self.notice = "The Lobby browser stopped.".into();
        }
    }
}

fn parse_loopback(url: &str) -> Option<(String, u16)> {
    let rest = url.strip_prefix("http://")?;
    let (host, port) = rest.split_once(':')?;
    if host != "127.0.0.1" && host != "localhost" {
        return None;
    }
    let port = port.parse().ok()?;
    Some((host.to_string(), port))
}

fn worker(host: String, port: u16, jobs: Receiver<Job>, replies: Sender<Reply>) {
    let mut session: Option<OpenSession> = None;
    while let Ok(job) = jobs.recv() {
        let reply = match job {
            Job::OpenDev { id, login } => {
                session = None;
                match open_dev(&host, port, &login) {
                    Ok(opened) => {
                        let generation = opened.generation;
                        let session_id = opened.id.clone();
                        session = Some(opened);
                        match directory(&host, port, &session_id, generation) {
                            Ok(directory) => Reply {
                                id,
                                event: LobbyEvent::Directory(directory),
                            },
                            Err(message) => Reply {
                                id,
                                event: LobbyEvent::Failed { message },
                            },
                        }
                    }
                    Err(message) => Reply {
                        id,
                        event: LobbyEvent::Failed { message },
                    },
                }
            }
            Job::Directory { id } => directory_job(&host, port, id, session.as_ref()),
            Job::Roster { id, channel } => {
                roster_job(&host, port, id, channel, session.as_ref(), None)
            }
            Job::Create { id, channel, name } => {
                roster_job(&host, port, id, channel, session.as_ref(), Some(name))
            }
            Job::Close { id } => {
                if let Some(open) = session.take() {
                    let _ = http(
                        &host,
                        port,
                        "DELETE",
                        &format!("/v1/sessions/{}?generation={}", open.id, open.generation),
                        None,
                    );
                }
                Reply {
                    id,
                    event: LobbyEvent::Closed,
                }
            }
        };
        if replies.send(reply).is_err() {
            break;
        }
    }
}

fn directory_job(host: &str, port: u16, id: u64, session: Option<&OpenSession>) -> Reply {
    let Some(session) = session else {
        return Reply {
            id,
            event: LobbyEvent::Failed {
                message: "The Lobby session is not open.".into(),
            },
        };
    };
    match directory(host, port, &session.id, session.generation) {
        Ok(directory) => Reply {
            id,
            event: LobbyEvent::Directory(directory),
        },
        Err(message) => Reply {
            id,
            event: LobbyEvent::Failed { message },
        },
    }
}

fn roster_job(
    host: &str,
    port: u16,
    id: u64,
    channel: u32,
    session: Option<&OpenSession>,
    create: Option<String>,
) -> Reply {
    let Some(session) = session else {
        return Reply {
            id,
            event: LobbyEvent::Failed {
                message: "The Lobby session is not open.".into(),
            },
        };
    };
    if let Err(message) = post_intent(host, port, session, channel) {
        return Reply {
            id,
            event: LobbyEvent::Failed { message },
        };
    }
    let result = if let Some(name) = create {
        post_create(host, port, session, &name)
    } else {
        get_roster(host, port, session)
    };
    match result {
        Ok(cards) => Reply {
            id,
            event: LobbyEvent::Roster { channel, cards },
        },
        Err(message) => Reply {
            id,
            event: LobbyEvent::Failed { message },
        },
    }
}

fn open_dev(host: &str, port: u16, login: &str) -> Result<OpenSession, String> {
    let body = serde_json::json!({"kind": "dev", "login": login}).to_string();
    let (status, text) = http(host, port, "POST", "/v1/sessions", Some(&body))?;
    let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    if status != 200 {
        return Err(error_message(&json, status));
    }
    Ok(OpenSession {
        id: json["session_id"].as_str().unwrap_or_default().to_string(),
        generation: json["generation"].as_u64().unwrap_or(0),
    })
}

fn directory(
    host: &str,
    port: u16,
    session: &str,
    generation: u64,
) -> Result<ChannelDirectory, String> {
    let (status, text) = http(
        host,
        port,
        "GET",
        &format!("/v1/sessions/{session}/directory?generation={generation}"),
        None,
    )?;
    let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    if status != 200 {
        return Err(error_message(&json, status));
    }
    let availability = match json["directory"].as_str() {
        Some("ok" | "empty") => ChannelDirectoryAvailability::Ok,
        _ => ChannelDirectoryAvailability::Unavailable,
    };
    let mut channels = Vec::new();
    if let Some(rows) = json["channels"].as_array() {
        for row in rows {
            let id = row["id"].as_u64().unwrap_or(0) as u32;
            if !purgatory_protocol::channel_id_valid(id) {
                continue;
            }
            let status = match row["status"].as_str() {
                Some("full") => ChannelDirectoryRowStatus::Full,
                Some("down") => ChannelDirectoryRowStatus::Down,
                _ => ChannelDirectoryRowStatus::Up,
            };
            channels.push(ChannelDirectoryRow {
                id,
                name: row["name"].as_str().unwrap_or("").to_string(),
                players: row["players"].as_u64().unwrap_or(0) as u32,
                capacity: row["capacity"].as_u64().unwrap_or(0) as u32,
                status,
            });
        }
    }
    Ok(ChannelDirectory {
        availability,
        current_channel: 0,
        channels,
    })
}

fn post_intent(host: &str, port: u16, session: &OpenSession, channel: u32) -> Result<(), String> {
    let body = serde_json::json!({
        "generation": session.generation,
        "channel": channel,
    })
    .to_string();
    let (status, text) = http(
        host,
        port,
        "POST",
        &format!("/v1/sessions/{}/intent", session.id),
        Some(&body),
    )?;
    if status == 200 {
        Ok(())
    } else {
        Err(error_message(
            &serde_json::from_str(&text).unwrap_or_default(),
            status,
        ))
    }
}

fn get_roster(host: &str, port: u16, session: &OpenSession) -> Result<Vec<LobbyCard>, String> {
    let (status, text) = http(
        host,
        port,
        "GET",
        &format!(
            "/v1/sessions/{}/roster?generation={}",
            session.id, session.generation
        ),
        None,
    )?;
    parse_roster(status, &text)
}

fn post_create(
    host: &str,
    port: u16,
    session: &OpenSession,
    name: &str,
) -> Result<Vec<LobbyCard>, String> {
    let body = serde_json::json!({
        "generation": session.generation,
        "name": name,
    })
    .to_string();
    let (status, text) = http(
        host,
        port,
        "POST",
        &format!("/v1/sessions/{}/characters", session.id),
        Some(&body),
    )?;
    parse_roster(status, &text)
}

fn parse_roster(status: u16, text: &str) -> Result<Vec<LobbyCard>, String> {
    let json = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
    if status != 200 {
        return Err(error_message(&json, status));
    }
    let mut cards = Vec::new();
    for row in json["characters"].as_array().into_iter().flatten() {
        let Some(character_id) = row["character_id"].as_u64() else {
            continue;
        };
        if character_id == 0 {
            continue;
        }
        let mut equipped = Vec::new();
        for visual in row["equipped"].as_array().into_iter().flatten() {
            let Some(slot) = visual["slot"].as_str() else {
                continue;
            };
            let Some(content_id) = visual["content_id"].as_u64() else {
                continue;
            };
            let Ok(content_id) = u32::try_from(content_id) else {
                continue;
            };
            equipped.push((slot.to_string(), content_id));
        }
        cards.push(LobbyCard {
            character_id: purgatory_common::CharacterId::from_raw(character_id),
            name: row["display_name"].as_str().unwrap_or("").to_string(),
            roster_position: row["roster_position"].as_u64().unwrap_or(0) as u8,
            equipped,
        });
    }
    Ok(cards)
}

fn error_message(json: &serde_json::Value, status: u16) -> String {
    match json["error"].as_str() {
        Some("storage_unavailable") => {
            "Character storage is unavailable. This is not an empty account.".into()
        }
        Some("session_expired") => "The Lobby session expired.".into(),
        Some("stale_session") => "The Lobby session changed. Sign in again.".into(),
        Some("unregistered") => "This development login is not registered.".into(),
        Some("name_taken") => "That character name is already used.".into(),
        Some("roster_full") => "This account already has three characters.".into(),
        Some("invalid_name") => "That character name is not allowed.".into(),
        Some(other) => other.to_string(),
        None => format!("Lobby request failed ({status})."),
    }
}

fn http(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    let mut stream = std::net::TcpStream::connect((host, port)).map_err(|_| {
        "The Lobby is not reachable. Start it from the Hub before Lobby select.".to_string()
    })?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
        .ok();
    let body = body.unwrap_or("");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: {host}\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|_| "The Lobby connection closed.".to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|_| "The Lobby did not answer.".to_string())?;
    let (head, payload) = response.split_once("\r\n\r\n").unwrap_or(("", ""));
    let status = head
        .split_whitespace()
        .nth(1)
        .and_then(|value| value.parse().ok())
        .unwrap_or(0);
    Ok((status, payload.to_string()))
}

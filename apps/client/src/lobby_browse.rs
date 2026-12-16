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

const LOBBY_API_VERSION: u64 = 2;

enum Job {
    OpenDev {
        epoch: u64,
        id: u64,
        login: String,
    },
    Directory {
        epoch: u64,
        id: u64,
    },
    Roster {
        epoch: u64,
        id: u64,
        channel: Option<u32>,
    },
    Create {
        epoch: u64,
        id: u64,
        channel: Option<u32>,
        name: String,
    },
    Close {
        epoch: u64,
        id: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LobbyError {
    StorageUnavailable,
    SessionExpired,
    StaleSession,
    Unregistered,
    NameTaken,
    RosterFull,
    InvalidName,
    RosterInvalid,
    OutcomeUnknown,
    WorkerClosed,
    AccountAlreadyLoggedIn,
    AttemptUnavailable,
    Unreachable,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CreateFollowup {
    /// The server rejected the name or the roster. Do not read or retry.
    Reject,
    /// The insert outcome is unknown. One roster read is allowed.
    ReadOnce,
    /// Stop and wait for an explicit retry.
    Stop,
}

impl LobbyError {
    pub(crate) fn notice(self) -> &'static str {
        match self {
            Self::StorageUnavailable => {
                "Character storage is unavailable. This is not an empty account."
            }
            Self::SessionExpired => "The Lobby session expired.",
            Self::StaleSession => "The Lobby session changed. Sign in again.",
            Self::Unregistered => "This development login is not registered.",
            Self::NameTaken => "That character name is already used.",
            Self::RosterFull => "This account already has three characters.",
            Self::InvalidName => "That character name is not allowed.",
            Self::RosterInvalid => {
                "The Lobby roster could not be read. This is not an empty account."
            }
            Self::OutcomeUnknown => {
                "Character creation did not confirm. The roster will be checked once."
            }
            Self::WorkerClosed => "The character service stopped. Reopen the Lobby.",
            Self::AccountAlreadyLoggedIn => "This account is already logged in.",
            Self::AttemptUnavailable => "Could not start a login attempt. Try again.",
            Self::Unreachable => {
                "The Lobby is not reachable. Start it from the Hub before Lobby select."
            }
            Self::Other => "The Lobby rejected the request.",
        }
    }

    pub(crate) fn ends_session(self) -> bool {
        matches!(self, Self::SessionExpired | Self::StaleSession)
    }

    /// Confirmed rejections stay rejections. Only an unknown insert gets one read.
    pub(crate) fn follow_create(self, already_reading: bool) -> CreateFollowup {
        if matches!(
            self,
            Self::NameTaken | Self::RosterFull | Self::InvalidName | Self::Unregistered
        ) {
            return CreateFollowup::Reject;
        }
        if self == Self::OutcomeUnknown && !already_reading {
            return CreateFollowup::ReadOnce;
        }
        CreateFollowup::Stop
    }

    pub(crate) fn create_rejection(self) -> purgatory_protocol::CharacterCreateRejection {
        match self {
            Self::NameTaken => purgatory_protocol::CharacterCreateRejection::NameTaken,
            Self::RosterFull => purgatory_protocol::CharacterCreateRejection::RosterFull,
            Self::InvalidName => purgatory_protocol::CharacterCreateRejection::InvalidName,
            Self::Unregistered => purgatory_protocol::CharacterCreateRejection::Unregistered,
            _ => purgatory_protocol::CharacterCreateRejection::StorageFailure,
        }
    }
}

pub(crate) enum LobbyEvent {
    SignedIn {
        directory: Option<ChannelDirectory>,
    },
    Directory(ChannelDirectory),
    Roster {
        channel: Option<u32>,
        cards: Vec<LobbyCard>,
        from_create: bool,
    },
    /// The insert committed and the following roster read failed.
    Committed {
        character_id: u64,
    },
    Failed {
        error: LobbyError,
    },
    Closed,
}

struct Reply {
    epoch: u64,
    lane: u8,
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
    epoch: u64,
    directory_id: u64,
    roster_id: u64,
    create_id: u64,
    known_ids: Vec<u64>,
    ids_before_create: Vec<u64>,
    session: Option<OpenSession>,
    reconcile: Option<LobbyError>,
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
            epoch: 0,
            directory_id: 0,
            roster_id: 0,
            create_id: 0,
            known_ids: Vec::new(),
            ids_before_create: Vec::new(),
            session: None,
            reconcile: None,
            notice: "Lobby character select. Development login. Enter World waits for admission."
                .into(),
        })
    }

    pub(crate) fn open_dev(&mut self, login: String) {
        self.session = None;
        self.reconcile = None;
        self.notice = "Opening the Lobby session.".into();
        let epoch = self.bump_epoch();
        let id = self.bump_directory();
        self.roster_id = self.roster_id.saturating_add(1);
        self.create_id = self.create_id.saturating_add(1);
        self.send(Job::OpenDev { epoch, id, login });
    }

    pub(crate) fn refresh_directory(&mut self) {
        if self.session.is_none() {
            return;
        }
        let epoch = self.epoch;
        let id = self.bump_directory();
        self.send(Job::Directory { epoch, id });
    }

    pub(crate) fn roster(&mut self, channel: Option<u32>) {
        if self.session.is_none() {
            return;
        }
        self.notice = "Loading characters.".into();
        let epoch = self.epoch;
        let id = self.bump_roster();
        self.send(Job::Roster { epoch, id, channel });
    }

    pub(crate) fn create(&mut self, channel: Option<u32>, name: String) {
        if self.session.is_none() {
            return;
        }
        self.ids_before_create = self.known_ids.clone();
        let epoch = self.epoch;
        let id = self.bump_create();
        self.send(Job::Create {
            epoch,
            id,
            channel,
            name,
        });
    }

    pub(crate) fn note_roster_ids(&mut self, ids: &[u64]) {
        self.known_ids.clear();
        self.known_ids.extend_from_slice(ids);
    }

    pub(crate) fn ids_before_create(&self) -> &[u64] {
        &self.ids_before_create
    }

    /// Drop an in-flight create reply. The server is not asked to undo a commit.
    pub(crate) fn abandon_create(&mut self) {
        self.reconcile = None;
        self.create_id = self.create_id.saturating_add(1);
    }

    pub(crate) fn reconciling(&self) -> bool {
        self.reconcile.is_some()
    }

    pub(crate) fn arm_reconcile(&mut self, error: LobbyError) {
        self.reconcile = Some(error);
    }

    pub(crate) fn take_reconcile(&mut self) -> Option<LobbyError> {
        self.reconcile.take()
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
        self.reconcile = None;
        let epoch = self.bump_epoch();
        let id = self.bump_roster();
        self.create_id = self.create_id.saturating_add(1);
        self.send(Job::Close { epoch, id });
    }

    pub(crate) fn hold_enter_world(&mut self) {
        self.notice =
            "Enter World is not connected. This Lobby session did not join a channel.".into();
    }

    pub(crate) fn poll(&mut self) -> Option<LobbyEvent> {
        let reply = self.replies.try_recv().ok()?;
        if !reply_is_current(
            self.epoch,
            self.directory_id,
            self.roster_id,
            self.create_id,
            reply.epoch,
            reply.lane,
            reply.id,
        ) {
            return None;
        }
        Some(reply.event)
    }

    fn bump_epoch(&mut self) -> u64 {
        self.epoch = self.epoch.saturating_add(1);
        self.epoch
    }

    fn bump_directory(&mut self) -> u64 {
        self.directory_id = self.directory_id.saturating_add(1);
        self.directory_id
    }

    fn bump_roster(&mut self) -> u64 {
        self.roster_id = self.roster_id.saturating_add(1);
        self.roster_id
    }

    fn bump_create(&mut self) -> u64 {
        self.create_id = self.create_id.saturating_add(1);
        self.create_id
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

const LANE_SESSION: u8 = 0;
const LANE_DIRECTORY: u8 = 1;
const LANE_ROSTER: u8 = 2;
const LANE_CREATE: u8 = 3;

fn reply_is_current(
    epoch: u64,
    directory_id: u64,
    roster_id: u64,
    create_id: u64,
    reply_epoch: u64,
    lane: u8,
    id: u64,
) -> bool {
    if reply_epoch != epoch {
        return false;
    }
    match lane {
        LANE_DIRECTORY => id == directory_id,
        LANE_ROSTER => id == roster_id,
        LANE_CREATE => id == create_id,
        _ => true,
    }
}

fn failed(epoch: u64, lane: u8, id: u64, error: LobbyError) -> Reply {
    Reply {
        epoch,
        lane,
        id,
        event: LobbyEvent::Failed { error },
    }
}

fn worker(host: String, port: u16, jobs: Receiver<Job>, replies: Sender<Reply>) {
    let mut session: Option<OpenSession> = None;
    let mut pending_attempt: Option<(String, String)> = None;
    let mut last_liveness = std::time::Instant::now();
    loop {
        let job = match jobs.recv_timeout(std::time::Duration::from_secs(15)) {
            Ok(job) => job,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                pulse_lobby_liveness(&host, port, &mut session, &mut last_liveness);
                continue;
            }
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        };
        let reply = match job {
            Job::OpenDev { epoch, id, login } => {
                session = None;
                let attempt = match &pending_attempt {
                    Some((name, attempt)) if name == &login => Ok(attempt.clone()),
                    _ => match fresh_attempt() {
                        Ok(attempt) => {
                            pending_attempt = Some((login.clone(), attempt.clone()));
                            Ok(attempt)
                        }
                        Err(error) => Err(error),
                    },
                };
                match attempt {
                    Err(error) => failed(epoch, LANE_DIRECTORY, id, error),
                    Ok(attempt) => match open_dev(&host, port, &login, &attempt) {
                        Ok(opened) => {
                            let generation = opened.generation;
                            let session_id = opened.id.clone();
                            match directory(&host, port, &session_id, generation) {
                                Err(error) if error.ends_session() => {
                                    failed(epoch, LANE_DIRECTORY, id, error)
                                }
                                listed => {
                                    pending_attempt = None;
                                    session = Some(opened);
                                    Reply {
                                        epoch,
                                        lane: LANE_DIRECTORY,
                                        id,
                                        event: LobbyEvent::SignedIn {
                                            directory: listed.ok(),
                                        },
                                    }
                                }
                            }
                        }
                        Err(error) => failed(epoch, LANE_DIRECTORY, id, error),
                    },
                }
            }
            Job::Directory { epoch, id } => directory_job(&host, port, epoch, id, session.as_ref()),
            Job::Roster { epoch, id, channel } => {
                roster_job(&host, port, epoch, id, channel, session.as_ref(), None)
            }
            Job::Create {
                epoch,
                id,
                channel,
                name,
            } => roster_job(
                &host,
                port,
                epoch,
                id,
                channel,
                session.as_ref(),
                Some(name),
            ),
            Job::Close { epoch, id } => {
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
                    epoch,
                    lane: LANE_SESSION,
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

fn pulse_lobby_liveness(
    host: &str,
    port: u16,
    session: &mut Option<OpenSession>,
    last: &mut std::time::Instant,
) {
    let Some(open) = session.as_ref() else {
        return;
    };
    if open.id.is_empty() || last.elapsed() < std::time::Duration::from_secs(15) {
        return;
    }
    let path = format!(
        "/v1/sessions/{}/liveness?generation={}",
        open.id, open.generation
    );
    *last = std::time::Instant::now();
    if let Ok((status, _)) = http(host, port, "POST", &path, Some("{}"))
        && (status == 409 || status == 401)
    {
        *session = None;
    }
}

fn directory_job(
    host: &str,
    port: u16,
    epoch: u64,
    id: u64,
    session: Option<&OpenSession>,
) -> Reply {
    let Some(session) = session else {
        return failed(epoch, LANE_DIRECTORY, id, LobbyError::Other);
    };
    match directory(host, port, &session.id, session.generation) {
        Ok(directory) => Reply {
            epoch,
            lane: LANE_DIRECTORY,
            id,
            event: LobbyEvent::Directory(directory),
        },
        Err(error) if error.ends_session() => failed(epoch, LANE_DIRECTORY, id, error),
        Err(_) => Reply {
            epoch,
            lane: LANE_DIRECTORY,
            id,
            event: LobbyEvent::Directory(ChannelDirectory {
                availability: ChannelDirectoryAvailability::Unavailable,
                current_channel: 0,
                channels: Vec::new(),
            }),
        },
    }
}

fn roster_job(
    host: &str,
    port: u16,
    epoch: u64,
    id: u64,
    channel: Option<u32>,
    session: Option<&OpenSession>,
    create: Option<String>,
) -> Reply {
    let Some(session) = session else {
        return failed(epoch, LANE_ROSTER, id, LobbyError::Other);
    };
    if create.is_none()
        && let Some(channel) = channel
        && let Err(error) = post_intent(host, port, session, channel)
        && error.ends_session()
    {
        return failed(epoch, LANE_ROSTER, id, error);
    }
    if let Some(name) = create {
        return match post_create(host, port, session, &name) {
            CreateBody::Roster(cards) => Reply {
                epoch,
                lane: LANE_CREATE,
                id,
                event: LobbyEvent::Roster {
                    channel,
                    cards,
                    from_create: true,
                },
            },
            CreateBody::Committed { character_id } => Reply {
                epoch,
                lane: LANE_CREATE,
                id,
                event: LobbyEvent::Committed { character_id },
            },
            CreateBody::Failed(error) => failed(epoch, LANE_CREATE, id, error),
        };
    }
    match get_roster(host, port, session) {
        Ok(cards) => Reply {
            epoch,
            lane: LANE_ROSTER,
            id,
            event: LobbyEvent::Roster {
                channel,
                cards,
                from_create: false,
            },
        },
        Err(error) => failed(epoch, LANE_ROSTER, id, error),
    }
}

fn open_dev(host: &str, port: u16, login: &str, attempt: &str) -> Result<OpenSession, LobbyError> {
    let body = serde_json::json!({"kind": "dev", "login": login, "attempt": attempt}).to_string();
    let (status, text) = http(host, port, "POST", "/v1/sessions", Some(&body))
        .map_err(|_| LobbyError::Unreachable)?;
    let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    if status != 200 {
        return Err(error_code(&json));
    }
    let Some(id) = json["session_id"].as_str().filter(|id| !id.is_empty()) else {
        return Err(LobbyError::Other);
    };
    let Some(generation) = json["generation"].as_u64() else {
        return Err(LobbyError::Other);
    };
    Ok(OpenSession {
        id: id.to_string(),
        generation,
    })
}

fn directory(
    host: &str,
    port: u16,
    session: &str,
    generation: u64,
) -> Result<ChannelDirectory, LobbyError> {
    let (status, text) = http(
        host,
        port,
        "GET",
        &format!("/v1/sessions/{session}/directory?generation={generation}"),
        None,
    )
    .map_err(|_| LobbyError::Unreachable)?;
    let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    if status != 200 {
        return Err(error_code(&json));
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

fn post_intent(
    host: &str,
    port: u16,
    session: &OpenSession,
    channel: u32,
) -> Result<(), LobbyError> {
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
    )
    .map_err(|_| LobbyError::Unreachable)?;
    if status == 200 {
        Ok(())
    } else {
        Err(error_code(&serde_json::from_str(&text).unwrap_or_default()))
    }
}

fn get_roster(host: &str, port: u16, session: &OpenSession) -> Result<Vec<LobbyCard>, LobbyError> {
    let (status, text) = http(
        host,
        port,
        "GET",
        &format!(
            "/v1/sessions/{}/roster?generation={}",
            session.id, session.generation
        ),
        None,
    )
    .map_err(|_| LobbyError::Unreachable)?;
    parse_roster(status, &text)
}

#[derive(Debug)]
enum CreateBody {
    Roster(Vec<LobbyCard>),
    Committed { character_id: u64 },
    Failed(LobbyError),
}

fn post_create(host: &str, port: u16, session: &OpenSession, name: &str) -> CreateBody {
    let body = serde_json::json!({
        "generation": session.generation,
        "name": name,
    })
    .to_string();
    let Ok((status, text)) = http(
        host,
        port,
        "POST",
        &format!("/v1/sessions/{}/characters", session.id),
        Some(&body),
    ) else {
        return CreateBody::Failed(LobbyError::Unreachable);
    };
    parse_create(status, &text)
}

fn parse_create(status: u16, text: &str) -> CreateBody {
    let json = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
    if let Some(character_id) = json["committed_character_id"].as_u64().filter(|id| *id > 0) {
        return CreateBody::Committed { character_id };
    }
    match parse_roster(status, text) {
        Ok(cards) => CreateBody::Roster(cards),
        Err(error) => CreateBody::Failed(error),
    }
}

fn parse_roster(status: u16, text: &str) -> Result<Vec<LobbyCard>, LobbyError> {
    let json = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
    if status != 200 {
        return Err(error_code(&json));
    }
    if json["lobby_api"].as_u64() != Some(LOBBY_API_VERSION) {
        return Err(LobbyError::RosterInvalid);
    }
    let Some(rows) = json["characters"].as_array() else {
        return Err(LobbyError::RosterInvalid);
    };
    if rows.len() > 3 {
        return Err(LobbyError::RosterInvalid);
    }
    let mut seen_ids = Vec::new();
    let mut seen_positions = Vec::new();
    let mut cards = Vec::new();
    for row in rows {
        let Some(character_id) = row["character_id"].as_u64() else {
            return Err(LobbyError::RosterInvalid);
        };
        if character_id == 0 || seen_ids.contains(&character_id) {
            return Err(LobbyError::RosterInvalid);
        }
        seen_ids.push(character_id);
        let Some(position) = row["roster_position"].as_u64() else {
            return Err(LobbyError::RosterInvalid);
        };
        if position > 2 || seen_positions.contains(&position) {
            return Err(LobbyError::RosterInvalid);
        }
        seen_positions.push(position);
        let Some(name) = row["display_name"].as_str().filter(|name| !name.is_empty()) else {
            return Err(LobbyError::RosterInvalid);
        };
        let mut equipped = Vec::new();
        if let Some(visuals) = row.get("equipped") {
            let Some(visuals) = visuals.as_array() else {
                return Err(LobbyError::RosterInvalid);
            };
            for visual in visuals {
                let Some(slot) = visual["slot"].as_str() else {
                    return Err(LobbyError::RosterInvalid);
                };
                if !matches!(
                    slot,
                    "headwear" | "bodywear" | "pants" | "gloves" | "boots" | "weapon"
                ) {
                    return Err(LobbyError::RosterInvalid);
                }
                let Some(content_id) = visual["content_id"].as_u64() else {
                    return Err(LobbyError::RosterInvalid);
                };
                let Ok(content_id) = u32::try_from(content_id) else {
                    return Err(LobbyError::RosterInvalid);
                };
                if content_id == 0 || equipped.iter().any(|(known, _)| known == slot) {
                    return Err(LobbyError::RosterInvalid);
                }
                equipped.push((slot.to_string(), content_id));
            }
        }
        cards.push(LobbyCard {
            character_id: purgatory_common::CharacterId::from_raw(character_id),
            name: name.to_string(),
            roster_position: position as u8,
            equipped,
        });
    }
    Ok(cards)
}

/// A confirmed create response may name its new character. A roster that
/// merely contains one new id does not prove an uncertain mutation.
#[must_use]
pub(crate) fn select_created_character(from_create: bool, newcomers: &[u64]) -> Option<u64> {
    if from_create && newcomers.len() == 1 {
        Some(newcomers[0])
    } else {
        None
    }
}

fn fresh_attempt() -> Result<String, LobbyError> {
    let mut bytes = [0u8; 16];
    getrandom::getrandom(&mut bytes).map_err(|_| LobbyError::AttemptUnavailable)?;
    Ok(bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

fn error_code(json: &serde_json::Value) -> LobbyError {
    match json["error"].as_str() {
        Some("storage_unavailable") | Some("storage_busy") => LobbyError::StorageUnavailable,
        Some("worker_closed") => LobbyError::WorkerClosed,
        Some("account_already_logged_in") => LobbyError::AccountAlreadyLoggedIn,
        Some("session_expired") => LobbyError::SessionExpired,
        Some("stale_session") => LobbyError::StaleSession,
        Some("unregistered") => LobbyError::Unregistered,
        Some("name_taken") => LobbyError::NameTaken,
        Some("roster_full") => LobbyError::RosterFull,
        Some("invalid_name") => LobbyError::InvalidName,
        Some("outcome_unknown") => LobbyError::OutcomeUnknown,
        Some("roster_invalid") => LobbyError::RosterInvalid,
        _ => LobbyError::Other,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_directory_refresh_does_not_retire_a_roster_reply() {
        assert!(reply_is_current(1, 4, 2, 7, 1, LANE_ROSTER, 2));
        assert!(!reply_is_current(1, 4, 3, 7, 1, LANE_DIRECTORY, 3));
        assert!(reply_is_current(1, 4, 3, 7, 1, LANE_DIRECTORY, 4));
        assert!(!reply_is_current(2, 4, 2, 7, 1, LANE_ROSTER, 2));
        assert!(reply_is_current(1, 9, 3, 2, 1, LANE_CREATE, 2));
        assert!(!reply_is_current(1, 9, 3, 4, 1, LANE_CREATE, 2));
    }

    #[test]
    fn create_followup_does_not_retry_a_confirmed_rejection() {
        assert_eq!(
            LobbyError::NameTaken.follow_create(false),
            CreateFollowup::Reject
        );
        assert_eq!(
            LobbyError::RosterFull.follow_create(false),
            CreateFollowup::Reject
        );
        assert_eq!(
            LobbyError::InvalidName.follow_create(false),
            CreateFollowup::Reject
        );
        assert_eq!(
            LobbyError::Unregistered.follow_create(false),
            CreateFollowup::Reject
        );
        assert_eq!(
            LobbyError::OutcomeUnknown.follow_create(false),
            CreateFollowup::ReadOnce
        );
        assert_eq!(
            LobbyError::OutcomeUnknown.follow_create(true),
            CreateFollowup::Stop
        );
        assert_eq!(
            LobbyError::StorageUnavailable.follow_create(false),
            CreateFollowup::Stop
        );
        assert_eq!(
            LobbyError::RosterInvalid.follow_create(true),
            CreateFollowup::Stop
        );
        assert_eq!(
            LobbyError::WorkerClosed.follow_create(false),
            CreateFollowup::Stop
        );
    }

    #[test]
    fn an_uncertain_roster_does_not_prove_which_character_was_created() {
        assert_eq!(select_created_character(true, &[9]), Some(9));
        assert_eq!(select_created_character(false, &[9]), None);
        assert_eq!(select_created_character(true, &[9, 10]), None);
    }

    #[test]
    fn a_committed_create_keeps_its_id_when_the_roster_read_fails() {
        match parse_create(
            200,
            r#"{"lobby_api":2,"committed_character_id":44,"error":"roster_refresh_failed"}"#,
        ) {
            CreateBody::Committed { character_id } => assert_eq!(character_id, 44),
            other => panic!("expected the committed id, got {other:?}"),
        }
        assert!(matches!(
            parse_create(503, r#"{"error":"outcome_unknown"}"#),
            CreateBody::Failed(LobbyError::OutcomeUnknown)
        ));
        assert!(matches!(
            parse_create(409, r#"{"error":"name_taken"}"#),
            CreateBody::Failed(LobbyError::NameTaken)
        ));
        assert!(matches!(
            parse_create(409, r#"{"error":"roster_full"}"#),
            CreateBody::Failed(LobbyError::RosterFull)
        ));
        assert!(matches!(
            parse_create(503, r#"{"error":"storage_unavailable"}"#),
            CreateBody::Failed(LobbyError::StorageUnavailable)
        ));
    }

    #[test]
    fn a_corrupt_roster_is_not_an_empty_account() {
        assert!(matches!(
            parse_roster(200, r#"{"lobby_api":2}"#),
            Err(LobbyError::RosterInvalid)
        ));
        let empty = parse_roster(200, r#"{"lobby_api":2,"characters":[]}"#).unwrap();
        assert!(empty.is_empty());
        assert!(matches!(
            parse_roster(
                200,
                r#"{"lobby_api":2,"characters":[
                {"character_id":1,"display_name":"Ada","roster_position":0,"equipped":[]},
                {"character_id":1,"display_name":"Ada","roster_position":1,"equipped":[]}
            ]}"#,
            ),
            Err(LobbyError::RosterInvalid)
        ));
        assert!(matches!(
            parse_roster(200, r#"{"lobby_api":1,"characters":[]}"#),
            Err(LobbyError::RosterInvalid)
        ));
        assert!(matches!(
            parse_roster(503, r#"{"error":"outcome_unknown"}"#),
            Err(LobbyError::OutcomeUnknown)
        ));
    }
}

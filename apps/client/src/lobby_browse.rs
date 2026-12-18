//! Lobby frontend. Every playable login opens a Lobby session. Enter World asks
//! the Lobby for one admission ticket and the app opens that destination.
//! A missing or unreachable Lobby is a recoverable notice. This client does not
//! connect directly to a channel.
//!
//! The Hub sets `PURGATORY_LOBBY_URL`. Account login also uses `PURGATORY_AUTH_URL`
//! (loopback `127.0.0.1:7780` when that variable is unset). Both addresses must
//! be loopback.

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
    OpenAccount {
        epoch: u64,
        id: u64,
        username: String,
        password: String,
        register: bool,
    },
    Enter {
        epoch: u64,
        id: u64,
        character_id: u64,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LobbyError {
    StorageUnavailable,
    SessionExpired,
    StaleSession,
    Unregistered,
    /// A password account was submitted as a development login.
    NotDevelopmentLogin,
    NameTaken,
    RosterFull,
    InvalidName,
    RosterInvalid,
    OutcomeUnknown,
    WorkerClosed,
    AccountAlreadyLoggedIn,
    AttemptUnavailable,
    Unreachable,
    AdmissionInFlight,
    ChannelUnavailable,
    NotOwned,
    AuthRejected,
    AuthNameTaken,
    AuthNameInvalid,
    AuthPasswordRejected,
    AuthUnavailable,
    AdmissionUnconfigured,
    /// `PURGATORY_LOBBY_URL` is missing or not a loopback address.
    NotConfigured,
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
            Self::NotDevelopmentLogin => {
                "This account needs its password. An empty password is not a development login."
            }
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
                "The Lobby is not reachable. Start the world from the Hub and try again."
            }
            Self::NotConfigured => {
                "The Lobby address is not configured. This client does not connect directly to a channel."
            }
            Self::AdmissionInFlight => {
                "Entry is already in progress. Enter World retries that admission."
            }
            Self::ChannelUnavailable => {
                "That channel cannot take this character. The Lobby session stays open."
            }
            Self::NotOwned => "That character is not on this account.",
            Self::AuthRejected => "The account name or password was rejected.",
            Self::AuthNameTaken => "That account name is already registered.",
            Self::AuthNameInvalid => {
                "That account name is not allowed. Use lowercase letters, digits, '_' or '.'."
            }
            Self::AuthPasswordRejected => "That password does not meet the account rules.",
            Self::AuthUnavailable => "The account service is not reachable.",
            Self::AdmissionUnconfigured => {
                "The Lobby cannot sign an admission ticket. Restart the world from the Hub."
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
    /// One admission ticket for the character the player already selected.
    Admitted {
        channel: u32,
        address: String,
        server_name: String,
        ticket: String,
    },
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
    enter_id: u64,
    known_ids: Vec<u64>,
    ids_before_create: Vec<u64>,
    session: Option<OpenSession>,
    reconcile: Option<LobbyError>,
    pub(crate) notice: String,
}

impl LobbyBrowse {
    /// Always a Lobby frontend. A missing address still returns a client that
    /// reports [`LobbyError::NotConfigured`] instead of opening a channel.
    pub(crate) fn from_env() -> Option<Self> {
        let configured = lobby_endpoint(std::env::var("PURGATORY_LOBBY_URL").ok().as_deref());
        let (jobs_tx, jobs_rx) = channel();
        let (replies_tx, replies_rx) = channel();
        let notice = match &configured {
            Ok((host, port)) => {
                println!(
                    "PURGATORY lobby frontend {host}:{port}. Enter World requests an admission ticket."
                );
                "Lobby character select. Enter World asks for an admission ticket.".into()
            }
            Err(error) => error.notice().to_string(),
        };
        let worker_ok = thread::Builder::new()
            .name("lobby-browse".into())
            .spawn(move || match configured {
                Ok((host, port)) => worker(host, port, jobs_rx, replies_tx),
                Err(error) => refuse_worker(error, jobs_rx, replies_tx),
            })
            .is_ok();
        if !worker_ok {
            return None;
        }
        Some(Self {
            jobs: jobs_tx,
            replies: replies_rx,
            epoch: 0,
            directory_id: 0,
            roster_id: 0,
            create_id: 0,
            enter_id: 0,
            known_ids: Vec::new(),
            ids_before_create: Vec::new(),
            session: None,
            reconcile: None,
            notice,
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

    pub(crate) fn open_account(&mut self, username: String, password: String, register: bool) {
        self.session = None;
        self.reconcile = None;
        self.notice = "Signing in.".into();
        let epoch = self.bump_epoch();
        let id = self.bump_directory();
        self.roster_id = self.roster_id.saturating_add(1);
        self.create_id = self.create_id.saturating_add(1);
        self.enter_id = self.enter_id.saturating_add(1);
        self.send(Job::OpenAccount {
            epoch,
            id,
            username,
            password,
            register,
        });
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

    pub(crate) fn enter(&mut self, character_id: u64) {
        if self.session.is_none() || character_id == 0 {
            self.notice = "Select a character before entering the world.".into();
            return;
        }
        self.notice = "Requesting admission.".into();
        let epoch = self.epoch;
        let id = self.bump_enter();
        self.send(Job::Enter {
            epoch,
            id,
            character_id,
        });
    }

    fn bump_enter(&mut self) -> u64 {
        self.enter_id = self.enter_id.saturating_add(1);
        self.enter_id
    }

    pub(crate) fn poll(&mut self) -> Option<LobbyEvent> {
        let reply = self.replies.try_recv().ok()?;
        if !reply_is_current(
            ReplyCursor {
                epoch: self.epoch,
                directory_id: self.directory_id,
                roster_id: self.roster_id,
                create_id: self.create_id,
                enter_id: self.enter_id,
            },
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

/// Account login uses `PURGATORY_AUTH_URL` when it is set. An unset value uses
/// the same loopback default as the channel account client.
fn auth_loopback() -> Result<(String, u16), LobbyError> {
    let configured = std::env::var("PURGATORY_AUTH_URL").unwrap_or_default();
    auth_loopback_from(configured.trim())
}

fn auth_loopback_from(url: &str) -> Result<(String, u16), LobbyError> {
    let url = if url.is_empty() {
        "http://127.0.0.1:7780"
    } else {
        url
    };
    parse_loopback(url).ok_or(LobbyError::AuthUnavailable)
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

/// A playable client needs a loopback Lobby. Anything else is not a channel login.
fn lobby_endpoint(value: Option<&str>) -> Result<(String, u16), LobbyError> {
    let Some(value) = value.map(str::trim).filter(|value| !value.is_empty()) else {
        return Err(LobbyError::NotConfigured);
    };
    parse_loopback(value).ok_or(LobbyError::NotConfigured)
}

const LANE_SESSION: u8 = 0;
const LANE_DIRECTORY: u8 = 1;
const LANE_ROSTER: u8 = 2;
const LANE_CREATE: u8 = 3;
const LANE_ENTER: u8 = 4;

struct ReplyCursor {
    epoch: u64,
    directory_id: u64,
    roster_id: u64,
    create_id: u64,
    enter_id: u64,
}

fn reply_is_current(cursor: ReplyCursor, reply_epoch: u64, lane: u8, id: u64) -> bool {
    if reply_epoch != cursor.epoch {
        return false;
    }
    match lane {
        LANE_DIRECTORY => id == cursor.directory_id,
        LANE_ROSTER => id == cursor.roster_id,
        LANE_CREATE => id == cursor.create_id,
        LANE_ENTER => id == cursor.enter_id,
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

fn job_address(job: &Job) -> (u64, u8, u64) {
    match job {
        Job::OpenDev { epoch, id, .. }
        | Job::Directory { epoch, id }
        | Job::OpenAccount { epoch, id, .. } => (*epoch, LANE_DIRECTORY, *id),
        Job::Roster { epoch, id, .. } => (*epoch, LANE_ROSTER, *id),
        Job::Create { epoch, id, .. } => (*epoch, LANE_CREATE, *id),
        Job::Enter { epoch, id, .. } => (*epoch, LANE_ENTER, *id),
        Job::Close { epoch, id } => (*epoch, LANE_SESSION, *id),
    }
}

fn refuse_worker(error: LobbyError, jobs: Receiver<Job>, replies: Sender<Reply>) {
    while let Ok(job) = jobs.recv() {
        let (epoch, lane, id) = job_address(&job);
        let event = if matches!(job, Job::Close { .. }) {
            LobbyEvent::Closed
        } else {
            LobbyEvent::Failed { error }
        };
        if replies
            .send(Reply {
                epoch,
                lane,
                id,
                event,
            })
            .is_err()
        {
            break;
        }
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
                            pending_attempt = None;
                            signed_in(&host, port, epoch, id, opened, &mut session)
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
            Job::OpenAccount {
                epoch,
                id,
                username,
                password,
                register,
            } => {
                session = None;
                match account_session(&host, port, &username, &password, register) {
                    Ok(opened) => signed_in(&host, port, epoch, id, opened, &mut session),
                    Err(error) => failed(epoch, LANE_DIRECTORY, id, error),
                }
            }
            Job::Enter {
                epoch,
                id,
                character_id,
            } => match session.as_ref() {
                Some(open) => match post_enter(&host, port, open, character_id) {
                    Ok(grant) => Reply {
                        epoch,
                        lane: LANE_ENTER,
                        id,
                        event: LobbyEvent::Admitted {
                            channel: grant.channel,
                            address: grant.address,
                            server_name: grant.server_name,
                            ticket: grant.ticket,
                        },
                    },
                    Err(error) => failed(epoch, LANE_ENTER, id, error),
                },
                None => failed(epoch, LANE_ENTER, id, LobbyError::Other),
            },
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

fn signed_in(
    host: &str,
    port: u16,
    epoch: u64,
    id: u64,
    opened: OpenSession,
    session: &mut Option<OpenSession>,
) -> Reply {
    let generation = opened.generation;
    let session_id = opened.id.clone();
    match directory(host, port, &session_id, generation) {
        Err(error) if error.ends_session() => failed(epoch, LANE_DIRECTORY, id, error),
        listed => {
            *session = Some(opened);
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

struct AdmissionGrant {
    channel: u32,
    address: String,
    server_name: String,
    ticket: String,
}

fn post_enter(
    host: &str,
    port: u16,
    session: &OpenSession,
    character_id: u64,
) -> Result<AdmissionGrant, LobbyError> {
    let body = serde_json::json!({ "character_id": character_id }).to_string();
    let (status, text) = http(
        host,
        port,
        "POST",
        &format!(
            "/v1/sessions/{}/enter?generation={}",
            session.id, session.generation
        ),
        Some(&body),
    )
    .map_err(|_| LobbyError::Unreachable)?;
    parse_admission(status, &text)
}

fn parse_admission(status: u16, text: &str) -> Result<AdmissionGrant, LobbyError> {
    let json = serde_json::from_str::<serde_json::Value>(text).unwrap_or_default();
    if status != 200 {
        return Err(error_code(&json));
    }
    let channel = json["channel"].as_u64().unwrap_or(0) as u32;
    let address = json["address"].as_str().unwrap_or("").trim().to_string();
    let server_name = json["server_name"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    let ticket = json["ticket"].as_str().unwrap_or("").trim().to_string();
    if !purgatory_protocol::channel_id_valid(channel)
        || address.is_empty()
        || server_name.is_empty()
        || ticket.is_empty()
    {
        return Err(LobbyError::Other);
    }
    Ok(AdmissionGrant {
        channel,
        address,
        server_name,
        ticket,
    })
}

fn account_session(
    lobby_host: &str,
    lobby_port: u16,
    username: &str,
    password: &str,
    register: bool,
) -> Result<OpenSession, LobbyError> {
    let (host, port) = auth_loopback()?;
    let body = serde_json::json!({ "username": username, "password": password }).to_string();
    if register {
        let (status, text) = http_wait(
            &host,
            port,
            "POST",
            "/v1/register",
            Some(&body),
            AUTH_HTTP_WAIT,
        )
        .map_err(|_| LobbyError::AuthUnavailable)?;
        if status != 200 && status != 201 {
            let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
            return Err(auth_error(&json));
        }
    }
    let (status, text) = http_wait(
        &host,
        port,
        "POST",
        "/v1/login",
        Some(&body),
        AUTH_HTTP_WAIT,
    )
    .map_err(|_| LobbyError::AuthUnavailable)?;
    let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    if status != 200 {
        return Err(auth_error(&json));
    }
    let Some(token) = json["session_token"]
        .as_str()
        .filter(|token| !token.is_empty())
    else {
        return Err(LobbyError::AuthUnavailable);
    };
    let body = serde_json::json!({ "kind": "account", "token": token }).to_string();
    let (status, text) = http(lobby_host, lobby_port, "POST", "/v1/sessions", Some(&body))
        .map_err(|_| LobbyError::Unreachable)?;
    let json = serde_json::from_str::<serde_json::Value>(&text).unwrap_or_default();
    if status != 200 {
        return Err(error_code(&json));
    }
    session_from_open(&json)
}

fn session_from_open(json: &serde_json::Value) -> Result<OpenSession, LobbyError> {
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

fn auth_error(json: &serde_json::Value) -> LobbyError {
    match json["error"].as_str() {
        Some("account_already_logged_in") => LobbyError::AccountAlreadyLoggedIn,
        Some("invalid_credentials" | "locked" | "rate_limited") => LobbyError::AuthRejected,
        Some("username_taken" | "login_taken") => LobbyError::AuthNameTaken,
        Some("invalid_username") => LobbyError::AuthNameInvalid,
        Some(
            "password_too_short"
            | "password_too_long"
            | "password_matches_username"
            | "password_control_character"
            | "weak_password",
        ) => LobbyError::AuthPasswordRejected,
        Some("unavailable" | "busy") | None => LobbyError::AuthUnavailable,
        Some(_) => LobbyError::AuthRejected,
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
    session_from_open(&json)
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
        Some("not_development_login") => LobbyError::NotDevelopmentLogin,
        Some("name_taken") => LobbyError::NameTaken,
        Some("roster_full") => LobbyError::RosterFull,
        Some("invalid_name") => LobbyError::InvalidName,
        Some("outcome_unknown") => LobbyError::OutcomeUnknown,
        Some("roster_invalid") => LobbyError::RosterInvalid,
        Some("admission_in_flight") => LobbyError::AdmissionInFlight,
        Some(
            "channel_full"
            | "channel_down"
            | "stale_generation"
            | "unknown_channel"
            | "directory_unavailable"
            | "director_unavailable"
            | "lease_held"
            | "no_intent",
        ) => LobbyError::ChannelUnavailable,
        Some("not_owned") => LobbyError::NotOwned,
        Some("admission_unconfigured") => LobbyError::AdmissionUnconfigured,
        _ => LobbyError::Other,
    }
}

const LOBBY_HTTP_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
/// Registration hashes the password before it answers. Five seconds reports a
/// live account service as unreachable.
const AUTH_HTTP_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn http(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
) -> Result<(u16, String), String> {
    http_wait(host, port, method, path, body, LOBBY_HTTP_WAIT)
}

fn http_wait(
    host: &str,
    port: u16,
    method: &str,
    path: &str,
    body: Option<&str>,
    wait: std::time::Duration,
) -> Result<(u16, String), String> {
    let mut stream = std::net::TcpStream::connect((host, port)).map_err(|_| {
        "The Lobby is not reachable. Start the world from the Hub and try again.".to_string()
    })?;
    stream.set_read_timeout(Some(wait)).ok();
    stream.set_write_timeout(Some(wait)).ok();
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
    fn a_missing_lobby_address_is_a_notice_and_not_a_channel_login() {
        let missing = lobby_endpoint(None).unwrap_err();
        let blank = lobby_endpoint(Some("  ")).unwrap_err();
        let remote = lobby_endpoint(Some("http://203.0.113.8:7770")).unwrap_err();
        assert_eq!(missing, LobbyError::NotConfigured);
        assert_eq!(blank, missing);
        assert_eq!(remote, missing);
        assert!(!missing.ends_session());
        let notice = missing.notice();
        assert!(notice.contains("not configured"));
        assert!(notice.contains("does not connect directly to a channel"));
        assert_eq!(
            lobby_endpoint(Some("http://127.0.0.1:7770")).unwrap(),
            ("127.0.0.1".to_string(), 7770)
        );
    }

    #[test]
    fn account_rejections_are_not_an_unreachable_service() {
        assert_eq!(
            auth_error(&serde_json::json!({"error": "username_taken"})),
            LobbyError::AuthNameTaken
        );
        assert!(
            LobbyError::AuthNameTaken
                .notice()
                .contains("already registered")
        );
        assert_eq!(
            auth_error(&serde_json::json!({"error": "invalid_username"})),
            LobbyError::AuthNameInvalid
        );
        assert_eq!(
            auth_error(&serde_json::json!({"error": "password_too_short"})),
            LobbyError::AuthPasswordRejected
        );
        assert_eq!(
            auth_error(&serde_json::json!({"error": "unavailable"})),
            LobbyError::AuthUnavailable
        );
        assert_eq!(
            error_code(&serde_json::json!({"error": "admission_unconfigured"})),
            LobbyError::AdmissionUnconfigured
        );
        assert!(
            !LobbyError::AdmissionUnconfigured
                .notice()
                .contains("account service")
        );
    }

    #[test]
    fn an_unset_auth_url_uses_the_loopback_account_service() {
        assert_eq!(
            auth_loopback_from("").unwrap(),
            ("127.0.0.1".to_string(), 7780)
        );
        assert_eq!(
            auth_loopback_from("http://127.0.0.1:7780").unwrap(),
            ("127.0.0.1".to_string(), 7780)
        );
        assert!(auth_loopback_from("http://203.0.113.8:7780").is_err());
    }

    #[test]
    fn an_empty_password_on_a_password_account_is_not_a_development_login() {
        assert_eq!(
            error_code(&serde_json::json!({"error": "not_development_login"})),
            LobbyError::NotDevelopmentLogin
        );
        assert!(!LobbyError::NotDevelopmentLogin.ends_session());
        assert!(
            LobbyError::NotDevelopmentLogin
                .notice()
                .contains("password")
        );
    }

    #[test]
    fn a_directory_refresh_does_not_retire_a_roster_reply() {
        let current = |enter| ReplyCursor {
            epoch: 1,
            directory_id: 4,
            roster_id: 2,
            create_id: 7,
            enter_id: enter,
        };
        assert!(reply_is_current(current(3), 1, LANE_ROSTER, 2));
        assert!(!reply_is_current(current(3), 1, LANE_DIRECTORY, 3));
        assert!(reply_is_current(current(3), 1, LANE_DIRECTORY, 4));
        assert!(!reply_is_current(
            ReplyCursor {
                epoch: 2,
                ..current(3)
            },
            1,
            LANE_ROSTER,
            2
        ));
        assert!(reply_is_current(
            ReplyCursor {
                directory_id: 9,
                roster_id: 3,
                create_id: 2,
                ..current(3)
            },
            1,
            LANE_CREATE,
            2
        ));
        assert!(!reply_is_current(
            ReplyCursor {
                directory_id: 9,
                roster_id: 3,
                create_id: 4,
                ..current(3)
            },
            1,
            LANE_CREATE,
            2
        ));
        assert!(reply_is_current(
            ReplyCursor {
                directory_id: 9,
                roster_id: 3,
                create_id: 4,
                enter_id: 5,
                ..current(3)
            },
            1,
            LANE_ENTER,
            5
        ));
        assert!(!reply_is_current(
            ReplyCursor {
                directory_id: 9,
                roster_id: 3,
                create_id: 4,
                enter_id: 5,
                ..current(3)
            },
            1,
            LANE_ENTER,
            4
        ));
    }

    #[test]
    fn an_admission_grant_keeps_the_ticket_channel_and_address() {
        let grant = match parse_admission(
            200,
            r#"{"lobby_api":2,"channel":2,"address":"127.0.0.1:5011","server_name":"localhost","generation":4,"ticket":"pgt1.ticket"}"#,
        ) {
            Ok(grant) => grant,
            Err(_) => panic!("admission grant"),
        };
        assert_eq!(grant.channel, 2);
        assert_eq!(grant.address, "127.0.0.1:5011");
        assert_eq!(grant.server_name, "localhost");
        assert_eq!(grant.ticket, "pgt1.ticket");
        assert!(matches!(
            parse_admission(409, r#"{"error":"admission_in_flight"}"#),
            Err(LobbyError::AdmissionInFlight)
        ));
        assert!(matches!(
            parse_admission(409, r#"{"error":"channel_full"}"#),
            Err(LobbyError::ChannelUnavailable)
        ));
        assert!(
            parse_admission(
                200,
                r#"{"channel":2,"address":"","server_name":"localhost","ticket":"x"}"#
            )
            .is_err()
        );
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

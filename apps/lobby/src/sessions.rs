//! Frontend sessions. A session is not a gameplay connection and not a character lease.
//!
//! The session id is a bearer credential. It is returned to the owning client
//! and is not written to logs.
//!
//! Channel addresses in the directory are the values the Director registered.
//! They are not rewritten to the Lobby bind address.

use std::collections::HashMap;
use std::time::Instant;

#[cfg(test)]
use purgatory_auth_token::random_id_hex;
use purgatory_auth_token::unix_now;
#[cfg(test)]
use purgatory_common::DevLogin;
use purgatory_world_link::{ChannelList, ChannelStatus};
use serde::Serialize;

use crate::api::DirectoryHealth;

const MAX_CHANNEL_ID: u32 = 99;
/// Idle frontend sessions expire. Directory polling is not activity.
pub const IDLE_TIMEOUT_MS: u64 = 15 * 60 * 1000;
/// A session cannot outlive this even when the player keeps sending intents.
pub const ABSOLUTE_TIMEOUT_MS: u64 = 12 * 60 * 60 * 1000;
/// Unexpected frontend silence. Heartbeats do not refresh [`IDLE_TIMEOUT_MS`].
pub const DISCONNECT_RECOVERY_MS: u64 = 45_000;
/// One shared sweep. Not one timer per session.
pub const CLEANUP_INTERVAL: std::time::Duration = std::time::Duration::from_secs(60);
/// One authenticated Lobby session per login. The durable occupancy row is
/// the cross-process authority. This ceiling is the in-process backstop.
pub const MAX_SESSIONS_PER_IDENTITY: u32 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionKind {
    Dev,
    Account,
}

#[derive(Clone, Debug)]
pub struct FrontendSession {
    pub id: String,
    pub generation: u64,
    pub login: String,
    pub kind: SessionKind,
    pub account_id: u64,
    pub intent_channel: Option<u32>,
    created_ms: u64,
    active_ms: u64,
    liveness_ms: u64,
    /// Account token `exp` in unix seconds. `None` for DEV sessions.
    auth_exp_unix: Option<u64>,
    /// Unix seconds until the outstanding admission ticket expires.
    admission_until: Option<u64>,
}

pub struct SessionTable {
    cap: u32,
    sessions: HashMap<String, FrontendSession>,
    epoch: Instant,
    /// Test clock. Production uses [`Self::epoch`].
    clock_ms: Option<u64>,
    /// Full-table sweeps. Ordinary requests must leave this unchanged.
    #[cfg(test)]
    sweeps: u32,
}

#[derive(Debug)]
pub enum OpenError {
    Cap,
    AlreadyLoggedIn,
    #[cfg_attr(not(test), allow(dead_code))]
    DevDisabled,
    #[cfg_attr(not(test), allow(dead_code))]
    BadLogin,
}

#[derive(Debug)]
pub enum SessionError {
    Missing,
    /// The named session existed and failed idle, absolute, or auth expiry.
    Expired,
    Stale,
    BadChannel,
    /// An admission ticket from this session is still outstanding.
    AdmissionInFlight,
}

impl SessionTable {
    pub fn new(cap: u32) -> Self {
        Self {
            cap,
            sessions: HashMap::new(),
            epoch: Instant::now(),
            clock_ms: None,
            #[cfg(test)]
            sweeps: 0,
        }
    }

    #[cfg(test)]
    pub fn set_clock_ms(&mut self, ms: u64) {
        self.clock_ms = Some(ms);
    }

    fn monotonic_ms(&self) -> u64 {
        if let Some(ms) = self.clock_ms {
            return ms;
        }
        u64::try_from(self.epoch.elapsed().as_millis()).unwrap_or(u64::MAX)
    }

    fn live(session: &FrontendSession, now_ms: u64, now_unix: u64) -> bool {
        now_ms.saturating_sub(session.active_ms) < IDLE_TIMEOUT_MS
            && now_ms.saturating_sub(session.created_ms) < ABSOLUTE_TIMEOUT_MS
            && now_ms.saturating_sub(session.liveness_ms) < DISCONNECT_RECOVERY_MS
            && session.auth_exp_unix.is_none_or(|exp| now_unix <= exp)
    }

    pub fn retire(&mut self, id: &str) {
        self.sessions.remove(id);
    }

    /// Drop every local row for `login`. Used when a new durable grant cannot
    /// be installed because an older memory row for that login is still here.
    pub fn retire_login(&mut self, login: &str) {
        self.sessions.retain(|_, session| session.login != login);
    }

    /// Drop one session when that session itself has expired.
    ///
    /// Ordinary requests use this instead of scanning the table. A session
    /// that is not named here stays until the periodic sweep or a capacity
    /// recovery scan.
    fn drop_if_expired(&mut self, id: &str, now_unix: u64) -> bool {
        let now_ms = self.monotonic_ms();
        let expired = self
            .sessions
            .get(id)
            .is_some_and(|session| !Self::live(session, now_ms, now_unix));
        if expired {
            self.sessions.remove(id);
        }
        expired
    }

    /// Check idle, absolute, and authentication expiry for one session.
    ///
    /// Does not refresh activity and does not visit any other session.
    pub fn require_live(
        &mut self,
        id: &str,
        generation: u64,
        now_unix: u64,
    ) -> Result<&FrontendSession, SessionError> {
        if self.drop_if_expired(id, now_unix) {
            return Err(SessionError::Expired);
        }
        self.require(id, generation)
    }

    /// Drop idle, absolute, and authentication-expired sessions.
    ///
    /// This is the periodic sweep and the bounded scan used when the table
    /// is at capacity. It re-reads each session, so a generation bumped by a
    /// request that already holds this lock cannot be removed from a stale
    /// snapshot. Ordinary directory, intent, reconnect, and close requests
    /// do not call it.
    pub fn expire(&mut self, now_unix: u64) {
        #[cfg(test)]
        {
            self.sweeps = self.sweeps.saturating_add(1);
        }
        let now_ms = self.monotonic_ms();
        self.sessions
            .retain(|_, session| Self::live(session, now_ms, now_unix));
    }

    #[cfg(test)]
    pub fn sweeps(&self) -> u32 {
        self.sweeps
    }

    /// Drop every in-memory session. Process shutdown drops the table as well.
    pub fn shutdown(&mut self) {
        self.sessions.clear();
    }

    pub fn len(&self) -> u32 {
        self.sessions.len() as u32
    }

    #[cfg(test)]
    pub fn open_dev(&mut self, login: &str, enabled: bool) -> Result<FrontendSession, OpenError> {
        if !enabled {
            return Err(OpenError::DevDisabled);
        }
        let login = DevLogin::parse(login).map_err(|_| OpenError::BadLogin)?;
        self.insert(login.as_str(), SessionKind::Dev, 0, None)
    }

    #[cfg(test)]
    fn insert(
        &mut self,
        login: &str,
        kind: SessionKind,
        account_id: u64,
        auth_exp_unix: Option<u64>,
    ) -> Result<FrontendSession, OpenError> {
        if self.sessions.len() as u32 >= self.cap {
            self.expire(unix_now());
        }
        if self.sessions.len() as u32 >= self.cap {
            return Err(OpenError::Cap);
        }
        let same_login = self
            .sessions
            .values()
            .filter(|session| session.login == login)
            .count() as u32;
        if same_login >= MAX_SESSIONS_PER_IDENTITY {
            return Err(OpenError::AlreadyLoggedIn);
        }
        let id = random_id_hex().map_err(|_| OpenError::Cap)?;
        let now = self.monotonic_ms();
        let session = FrontendSession {
            id: id.clone(),
            generation: 1,
            login: login.to_string(),
            kind,
            account_id,
            intent_channel: None,
            created_ms: now,
            active_ms: now,
            liveness_ms: now,
            auth_exp_unix,
            admission_until: None,
        };
        self.sessions.insert(id, session.clone());
        Ok(session)
    }

    /// Install a session the durable occupancy grant already authorized.
    pub fn install_granted(
        &mut self,
        id: String,
        generation: u64,
        login: String,
        kind: SessionKind,
        account_id: u64,
        auth_exp_unix: Option<u64>,
    ) -> Result<FrontendSession, OpenError> {
        let now = self.monotonic_ms();
        self.install(FrontendSession {
            id,
            generation,
            login,
            kind,
            account_id,
            intent_channel: None,
            created_ms: now,
            active_ms: now,
            liveness_ms: now,
            auth_exp_unix,
            admission_until: None,
        })
    }

    fn install(&mut self, session: FrontendSession) -> Result<FrontendSession, OpenError> {
        if let Some(existing) = self.sessions.get_mut(&session.id) {
            if existing.login == session.login {
                if session.generation > existing.generation {
                    existing.generation = session.generation;
                }
                return Ok(existing.clone());
            }
            return Err(OpenError::Cap);
        }
        if self.sessions.len() as u32 >= self.cap {
            self.expire(unix_now());
        }
        if self.sessions.len() as u32 >= self.cap {
            return Err(OpenError::Cap);
        }
        let same_login = self
            .sessions
            .values()
            .filter(|other| other.login == session.login)
            .count();
        if same_login >= MAX_SESSIONS_PER_IDENTITY as usize {
            return Err(OpenError::AlreadyLoggedIn);
        }
        self.sessions.insert(session.id.clone(), session.clone());
        Ok(session)
    }

    pub fn note_generation(
        &mut self,
        id: &str,
        generation: u64,
        next: u64,
    ) -> Result<FrontendSession, SessionError> {
        let now = self.monotonic_ms();
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        session.generation = next;
        session.active_ms = now;
        session.liveness_ms = now;
        Ok(session.clone())
    }

    #[cfg(test)]
    pub fn get(&self, id: &str) -> Option<&FrontendSession> {
        self.sessions.get(id)
    }

    pub fn require(&self, id: &str, generation: u64) -> Result<&FrontendSession, SessionError> {
        match self.sessions.get(id) {
            None => Err(SessionError::Missing),
            Some(session) if session.generation != generation => Err(SessionError::Stale),
            Some(session) => Ok(session),
        }
    }

    #[cfg(test)]
    pub fn reconnect(
        &mut self,
        id: &str,
        generation: u64,
    ) -> Result<FrontendSession, SessionError> {
        if self.drop_if_expired(id, unix_now()) {
            return Err(SessionError::Missing);
        }
        let now = self.monotonic_ms();
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        session.generation = session.generation.saturating_add(1);
        session.active_ms = now;
        session.liveness_ms = now;
        Ok(session.clone())
    }

    /// Transport heartbeat. Does not refresh idle or the browsing cap.
    /// A late heartbeat cannot bring a retired session back.
    pub fn note_liveness(
        &mut self,
        id: &str,
        generation: u64,
    ) -> Result<FrontendSession, SessionError> {
        if self.drop_if_expired(id, unix_now()) {
            return Err(SessionError::Expired);
        }
        let now = self.monotonic_ms();
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        session.liveness_ms = now;
        Ok(session.clone())
    }

    /// Test stand-in for heartbeats that happened before a clock jump.
    #[cfg(test)]
    pub fn mark_heartbeat(&mut self, id: &str) {
        let now = self.monotonic_ms();
        if let Some(session) = self.sessions.get_mut(id) {
            session.liveness_ms = now;
        }
    }

    pub fn set_intent(
        &mut self,
        id: &str,
        generation: u64,
        channel: u32,
    ) -> Result<FrontendSession, SessionError> {
        if !(1..=MAX_CHANNEL_ID).contains(&channel) {
            return Err(SessionError::BadChannel);
        }
        if self.drop_if_expired(id, unix_now()) {
            return Err(SessionError::Missing);
        }
        let now = self.monotonic_ms();
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        session.intent_channel = Some(channel);
        session.active_ms = now;
        session.liveness_ms = now;
        Ok(session.clone())
    }

    /// One admission ticket at a time. `until` is the ticket's expiry, in unix seconds.
    pub fn begin_admission(
        &mut self,
        id: &str,
        generation: u64,
        now: u64,
        until: u64,
    ) -> Result<(), SessionError> {
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        if session.admission_until.is_some_and(|exp| now < exp) {
            return Err(SessionError::AdmissionInFlight);
        }
        session.admission_until = Some(until);
        Ok(())
    }

    pub fn clear_admission(&mut self, id: &str) {
        if let Some(session) = self.sessions.get_mut(id) {
            session.admission_until = None;
        }
    }

    pub fn close(&mut self, id: &str, generation: u64) -> Result<(), SessionError> {
        if self.drop_if_expired(id, unix_now()) {
            return Err(SessionError::Missing);
        }
        match self.sessions.get(id) {
            None => Err(SessionError::Missing),
            Some(session) if session.generation != generation => Err(SessionError::Stale),
            Some(_) => {
                self.sessions.remove(id);
                Ok(())
            }
        }
    }
}

#[derive(Clone, Debug, Serialize)]
pub struct DirectoryBody {
    pub lobby_api: u32,
    pub generation: u64,
    pub directory: DirectoryHealth,
    pub channels: Vec<DirectoryChannel>,
}

#[derive(Clone, Debug, Serialize)]
pub struct DirectoryChannel {
    pub id: u32,
    pub name: String,
    pub address: String,
    pub server_name: String,
    pub players: u32,
    pub capacity: u32,
    pub status: String,
}

impl DirectoryChannel {
    pub fn from_status(row: ChannelStatus) -> Self {
        Self {
            id: row.id,
            name: row.name,
            address: row.address,
            server_name: row.server_name,
            players: row.players,
            capacity: row.capacity,
            status: row.status.as_str().to_string(),
        }
    }
}

pub fn directory_body(generation: u64, list: Option<ChannelList>) -> DirectoryBody {
    let directory = match &list {
        None => DirectoryHealth::Unavailable,
        Some(list) if list.channels.is_empty() => DirectoryHealth::Empty,
        Some(_) => DirectoryHealth::Ok,
    };
    let channels = list
        .map(|list| {
            list.channels
                .into_iter()
                .map(DirectoryChannel::from_status)
                .collect()
        })
        .unwrap_or_default();
    DirectoryBody {
        lobby_api: crate::api::LOBBY_API_VERSION,
        generation,
        directory,
        channels,
    }
}

/// Population is reported, not reserved. Full is still a successful browse.
#[cfg(test)]
pub fn channel_is_full(row: &DirectoryChannel) -> bool {
    row.status == "full" || (row.capacity > 0 && row.players >= row.capacity)
}

#[cfg(test)]
mod tests {
    use super::*;
    use purgatory_world_link::ChannelState;

    #[test]
    fn stale_generation_does_not_replace_intent_and_sessions_are_not_addresses() {
        let mut table = SessionTable::new(2);
        let first = table.open_dev("dev.local", true).unwrap();
        let second = table.open_dev("dev.other", true).unwrap();
        assert_ne!(first.id, second.id);
        assert!(first.id.chars().all(|ch| ch.is_ascii_hexdigit()));
        assert!(!first.id.contains("127.0.0.1"));
        table.set_intent(&first.id, 1, 7).unwrap();
        assert!(matches!(
            table.set_intent(&first.id, 1, 0),
            Err(SessionError::BadChannel)
        ));
        let bumped = table.reconnect(&first.id, 1).unwrap();
        assert_eq!(bumped.generation, 2);
        assert!(matches!(
            table.set_intent(&first.id, 1, 2),
            Err(SessionError::Stale)
        ));
        assert_eq!(table.get(&first.id).unwrap().intent_channel, Some(7));
        assert!(table.open_dev("dev.third", true).is_err());
        table.close(&second.id, 1).unwrap();
        assert!(table.open_dev("dev.third", true).is_ok());
    }

    #[test]
    fn directory_keeps_the_registered_endpoint() {
        let body = directory_body(
            4,
            Some(ChannelList {
                channels: vec![ChannelStatus {
                    id: 7,
                    name: "Channel 7".into(),
                    address: "203.0.113.7:5001".into(),
                    server_name: "channel-7.example".into(),
                    players: 1,
                    capacity: 1,
                    reserved: 0,
                    generation: 1,
                    status: ChannelState::Full,
                }],
            }),
        );
        assert_eq!(body.directory, DirectoryHealth::Ok);
        assert_eq!(body.channels[0].address, "203.0.113.7:5001");
        assert_eq!(body.channels[0].server_name, "channel-7.example");
        assert!(channel_is_full(&body.channels[0]));
        assert_eq!(
            directory_body(1, Some(ChannelList::default())).directory,
            DirectoryHealth::Empty
        );
        assert_eq!(
            directory_body(1, None).directory,
            DirectoryHealth::Unavailable
        );
    }

    fn dev_table(cap: u32) -> SessionTable {
        let mut table = SessionTable::new(cap);
        table.set_clock_ms(0);
        table
    }

    #[test]
    fn explicit_close_releases_capacity() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        assert!(table.open_dev("dev.other", true).is_err());
        table.close(&session.id, session.generation).unwrap();
        assert_eq!(table.len(), 0);
        assert!(table.open_dev("dev.other", true).is_ok());
    }

    #[test]
    fn idle_expiry_releases_capacity_and_blocks_reconnect() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS - 1);
        table.mark_heartbeat(&session.id);
        table.expire(0);
        assert_eq!(table.len(), 1);
        table.set_clock_ms(IDLE_TIMEOUT_MS);
        table.expire(0);
        assert_eq!(table.len(), 0);
        assert!(matches!(
            table.reconnect(&session.id, session.generation),
            Err(SessionError::Missing)
        ));
        assert!(table.open_dev("dev.other", true).is_ok());
    }

    #[test]
    fn directory_polling_does_not_extend_idle() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS - 1);
        table.mark_heartbeat(&session.id);
        table.expire(0);
        assert!(table.require(&session.id, session.generation).is_ok());
        table.set_clock_ms(IDLE_TIMEOUT_MS);
        table.expire(0);
        assert!(matches!(
            table.require(&session.id, session.generation),
            Err(SessionError::Missing)
        ));
    }

    #[test]
    fn intent_refreshes_idle_but_not_the_absolute_limit() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS - 1);
        table.mark_heartbeat(&session.id);
        table
            .set_intent(&session.id, session.generation, 1)
            .unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS + IDLE_TIMEOUT_MS - 2);
        table.mark_heartbeat(&session.id);
        table.expire(0);
        assert_eq!(table.len(), 1);
        table.set_clock_ms(ABSOLUTE_TIMEOUT_MS);
        table.expire(0);
        assert_eq!(table.len(), 0);
    }

    #[test]
    fn expired_credentials_invalidate_the_session() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.sessions.get_mut(&session.id).unwrap().auth_exp_unix = Some(50);
        table.expire(50);
        assert_eq!(table.len(), 1);
        table.expire(51);
        assert_eq!(table.len(), 0);
        assert!(table.reconnect(&session.id, 1).is_err());
    }

    #[test]
    fn stale_generation_cannot_close_a_newer_session() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        let bumped = table.reconnect(&session.id, session.generation).unwrap();
        table.set_clock_ms(1_000);
        assert!(matches!(
            table.close(&session.id, session.generation),
            Err(SessionError::Stale)
        ));
        assert_eq!(
            table.get(&session.id).unwrap().generation,
            bumped.generation
        );
    }

    #[test]
    fn reconnect_then_cleanup_keeps_the_newer_generation() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS - 1);
        table.mark_heartbeat(&session.id);
        let bumped = table.reconnect(&session.id, session.generation).unwrap();
        table.expire(0);
        assert_eq!(
            table.get(&session.id).unwrap().generation,
            bumped.generation
        );
        assert!(matches!(
            table.close(&session.id, session.generation),
            Err(SessionError::Stale)
        ));
    }

    #[test]
    fn abandoned_sessions_free_a_full_table() {
        let mut table = dev_table(1);
        let abandoned = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS);
        let opened = table.open_dev("dev.other", true).unwrap();
        assert_ne!(opened.id, abandoned.id);
        assert!(table.get(&abandoned.id).is_none());
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn a_stale_local_row_can_be_replaced_by_a_new_grant() {
        let mut table = dev_table(8);
        let stale = table.open_dev("dev.same", true).unwrap();
        let replaced = table.install_granted(
            "credential-new".into(),
            stale.generation + 1,
            "dev.same".into(),
            SessionKind::Dev,
            0,
            None,
        );
        assert!(matches!(replaced, Err(OpenError::AlreadyLoggedIn)));
        table.retire_login("dev.same");
        let installed = table
            .install_granted(
                "credential-new".into(),
                stale.generation + 1,
                "dev.same".into(),
                SessionKind::Dev,
                0,
                None,
            )
            .unwrap();
        assert!(table.get(&stale.id).is_none());
        assert_eq!(installed.id, "credential-new");
        assert_eq!(installed.generation, stale.generation + 1);
    }

    #[test]
    fn one_login_holds_one_session() {
        let mut table = dev_table(64);
        let first = table.open_dev("dev.same", true).unwrap();
        assert!(matches!(
            table.open_dev("dev.same", true),
            Err(OpenError::AlreadyLoggedIn)
        ));
        assert!(table.open_dev("dev.other", true).is_ok());
        table.close(&first.id, first.generation).unwrap();
        assert!(table.open_dev("dev.same", true).is_ok());
        assert_eq!(table.sweeps(), 0);
    }

    #[test]
    fn shutdown_clears_in_memory_sessions() {
        let mut table = dev_table(2);
        table.open_dev("dev.local", true).unwrap();
        table.open_dev("dev.other", true).unwrap();
        table.shutdown();
        assert_eq!(table.len(), 0);
    }

    #[test]
    fn one_expired_session_is_refused_without_sweeping_the_table() {
        let mut table = dev_table(4);
        let kept = table.open_dev("dev.kept", true).unwrap();
        let abandoned = table.open_dev("dev.abandoned", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS - 1);
        table.mark_heartbeat(&kept.id);
        table
            .set_intent(&kept.id, kept.generation, 1)
            .expect("intent refreshes only the named session");
        let sweeps = table.sweeps();
        table.set_clock_ms(IDLE_TIMEOUT_MS);
        assert!(table.require_live(&kept.id, kept.generation, 0).is_ok());
        assert!(table.get(&abandoned.id).is_some());
        assert_eq!(table.sweeps(), sweeps);
        assert!(matches!(
            table.require_live(&abandoned.id, abandoned.generation, 0),
            Err(SessionError::Expired)
        ));
        assert!(table.get(&abandoned.id).is_none());
        assert!(table.get(&kept.id).is_some());
        assert_eq!(table.sweeps(), sweeps);
        table.set_clock_ms(IDLE_TIMEOUT_MS + IDLE_TIMEOUT_MS);
        assert!(matches!(
            table.close(&kept.id, kept.generation),
            Err(SessionError::Missing)
        ));
        assert_eq!(table.len(), 0);
        assert_eq!(table.sweeps(), sweeps);
    }

    #[test]
    fn capacity_recovery_is_the_only_open_path_that_sweeps() {
        let mut table = dev_table(1);
        let abandoned = table.open_dev("dev.local", true).unwrap();
        assert_eq!(table.sweeps(), 0);
        table.set_clock_ms(IDLE_TIMEOUT_MS);
        let opened = table.open_dev("dev.other", true).unwrap();
        assert_ne!(opened.id, abandoned.id);
        assert_eq!(table.sweeps(), 1);
        assert!(table.open_dev("dev.third", true).is_err());
        assert_eq!(table.sweeps(), 2);
        assert_eq!(table.len(), 1);
    }

    #[test]
    fn cleanup_keeps_a_newer_generation_and_close_races_stay_fenced() {
        let mut table = dev_table(2);
        let session = table.open_dev("dev.local", true).unwrap();
        let other = table.open_dev("dev.other", true).unwrap();
        table.set_clock_ms(1_000);
        let bumped = table.reconnect(&session.id, session.generation).unwrap();
        table.expire(0);
        assert_eq!(
            table.get(&session.id).unwrap().generation,
            bumped.generation
        );
        assert!(table.get(&other.id).is_some());
        assert!(matches!(
            table.close(&session.id, session.generation),
            Err(SessionError::Stale)
        ));
        table.close(&session.id, bumped.generation).unwrap();
        assert!(table.get(&other.id).is_some());
    }

    #[test]
    fn silence_ends_the_session_at_the_recovery_window_without_ending_idle() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(DISCONNECT_RECOVERY_MS - 1);
        assert!(table.note_liveness(&session.id, session.generation).is_ok());
        table.set_clock_ms(DISCONNECT_RECOVERY_MS - 1 + DISCONNECT_RECOVERY_MS);
        table.expire(0);
        assert_eq!(table.len(), 0);
        assert!(table.open_dev("dev.other", true).is_ok());
        assert!(matches!(
            table.note_liveness(&session.id, session.generation),
            Err(SessionError::Expired) | Err(SessionError::Missing)
        ));
    }

    #[test]
    fn a_heartbeat_does_not_extend_idle() {
        let mut table = dev_table(1);
        let session = table.open_dev("dev.local", true).unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS - 1);
        table.mark_heartbeat(&session.id);
        table
            .note_liveness(&session.id, session.generation)
            .unwrap();
        table.set_clock_ms(IDLE_TIMEOUT_MS);
        table.mark_heartbeat(&session.id);
        table.expire(0);
        assert_eq!(table.len(), 0);
    }
}

//! Frontend sessions. A session is not a gameplay connection and not a character lease.
//!
//! Channel addresses in the directory are the values the Director registered.
//! They are not rewritten to the Lobby bind address.

use std::collections::HashMap;

use purgatory_auth_token::{TokenError, VerifyingKeys, random_id_hex, unix_now};
use purgatory_common::DevLogin;
use purgatory_world_link::{ChannelList, ChannelStatus};
use serde::Serialize;

use crate::api::DirectoryHealth;

const MAX_CHANNEL_ID: u32 = 99;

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
}

pub struct SessionTable {
    cap: u32,
    sessions: HashMap<String, FrontendSession>,
}

#[derive(Debug)]
pub enum OpenError {
    Cap,
    DevDisabled,
    BadLogin,
    AuthUnavailable,
    Rejected(TokenError),
}

#[derive(Debug)]
pub enum SessionError {
    Missing,
    Stale,
    BadChannel,
}

impl SessionTable {
    pub fn new(cap: u32) -> Self {
        Self {
            cap,
            sessions: HashMap::new(),
        }
    }

    pub fn len(&self) -> u32 {
        self.sessions.len() as u32
    }

    pub fn open_dev(&mut self, login: &str, enabled: bool) -> Result<FrontendSession, OpenError> {
        if !enabled {
            return Err(OpenError::DevDisabled);
        }
        let login = DevLogin::parse(login).map_err(|_| OpenError::BadLogin)?;
        self.insert(login.as_str(), SessionKind::Dev, 0)
    }

    pub fn open_account(
        &mut self,
        token: &str,
        keys: Option<&VerifyingKeys>,
    ) -> Result<FrontendSession, OpenError> {
        let Some(keys) = keys else {
            return Err(OpenError::AuthUnavailable);
        };
        let claims = keys
            .verify_session(token.as_bytes(), unix_now())
            .map_err(OpenError::Rejected)?;
        // Verification does not consume `jti`. Admission is a later channel step.
        self.insert(&claims.login, SessionKind::Account, claims.sub)
    }

    fn insert(
        &mut self,
        login: &str,
        kind: SessionKind,
        account_id: u64,
    ) -> Result<FrontendSession, OpenError> {
        if self.sessions.len() as u32 >= self.cap {
            return Err(OpenError::Cap);
        }
        let id = random_id_hex().map_err(|_| OpenError::Cap)?;
        let session = FrontendSession {
            id: id.clone(),
            generation: 1,
            login: login.to_string(),
            kind,
            account_id,
            intent_channel: None,
        };
        self.sessions.insert(id, session.clone());
        Ok(session)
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

    pub fn reconnect(
        &mut self,
        id: &str,
        generation: u64,
    ) -> Result<FrontendSession, SessionError> {
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        session.generation = session.generation.saturating_add(1);
        Ok(session.clone())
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
        let session = self.sessions.get_mut(id).ok_or(SessionError::Missing)?;
        if session.generation != generation {
            return Err(SessionError::Stale);
        }
        session.intent_channel = Some(channel);
        Ok(session.clone())
    }

    pub fn close(&mut self, id: &str, generation: u64) -> Result<(), SessionError> {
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
}

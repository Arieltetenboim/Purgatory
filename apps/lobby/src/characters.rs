//! Restricted character frontend. HTTP handlers never hold [`PersistenceService`].
//!
//! The worker thread owns the service. It can read a roster, create a character,
//! and return equipped content identities. It does not take a lease, change
//! equipment, or save gameplay.

use std::sync::mpsc::{SyncSender, sync_channel};
use std::thread;

use purgatory_common::DevLogin;
use purgatory_persistence::{
    CharacterFrontendCard, CreateCharacterRejection, PersistError, PersistenceService,
};
use tokio::sync::oneshot;

enum Job {
    Roster {
        login: String,
        reply: oneshot::Sender<Result<Vec<CharacterFrontendCard>, PersistError>>,
    },
    Create {
        login: String,
        name: String,
        reply: oneshot::Sender<Result<Vec<CharacterFrontendCard>, PersistError>>,
    },
}

#[derive(Clone)]
pub struct CharacterFrontend {
    tx: SyncSender<Job>,
}

impl CharacterFrontend {
    #[cfg(test)]
    pub fn spawn(service: PersistenceService) -> Self {
        Self::start(Some(service))
    }

    /// Opens PostgreSQL on the worker. A missing database leaves roster reads
    /// as storage failures, which is not an empty account.
    pub fn spawn_from_env() -> Self {
        let (tx, rx) = sync_channel(16);
        thread::Builder::new()
            .name("lobby-characters".into())
            .spawn(move || {
                let mut service = match PersistenceService::open_from_env() {
                    Ok(service) => Some(service),
                    Err(_) => {
                        tracing::warn!(
                            target: "purgatory_lobby",
                            "character storage is unavailable"
                        );
                        None
                    }
                };
                while let Ok(job) = rx.recv() {
                    dispatch(service.as_mut(), job);
                }
            })
            .expect("lobby character worker");
        Self { tx }
    }

    #[cfg(test)]
    fn start(service: Option<PersistenceService>) -> Self {
        let (tx, rx) = sync_channel(16);
        thread::Builder::new()
            .name("lobby-characters".into())
            .spawn(move || {
                let mut service = service;
                while let Ok(job) = rx.recv() {
                    dispatch(service.as_mut(), job);
                }
            })
            .expect("lobby character worker");
        Self { tx }
    }

    pub async fn roster(&self, login: String) -> Result<Vec<CharacterFrontendCard>, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Roster { login, reply })
            .map_err(|_| FrontendError::Busy)?;
        rx.await
            .map_err(|_| FrontendError::Closed)?
            .map_err(FrontendError::Store)
    }

    pub async fn create(
        &self,
        login: String,
        name: String,
    ) -> Result<Vec<CharacterFrontendCard>, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Create { login, name, reply })
            .map_err(|_| FrontendError::Busy)?;
        rx.await
            .map_err(|_| FrontendError::Closed)?
            .map_err(FrontendError::Store)
    }
}

fn dispatch(service: Option<&mut PersistenceService>, job: Job) {
    match job {
        Job::Roster { login, reply } => {
            let _ = reply.send(read_roster(service, &login));
        }
        Job::Create { login, name, reply } => {
            let _ = reply.send(create_then_roster(service, &login, &name));
        }
    }
}

fn read_roster(
    service: Option<&mut PersistenceService>,
    login: &str,
) -> Result<Vec<CharacterFrontendCard>, PersistError> {
    let Some(service) = service else {
        return Err(PersistError::storage("character storage is unavailable"));
    };
    let login = DevLogin::parse(login)
        .map_err(|_| PersistError::CreateRejected(CreateCharacterRejection::Unregistered))?;
    service.roster_cards(&login)
}

fn create_then_roster(
    service: Option<&mut PersistenceService>,
    login: &str,
    name: &str,
) -> Result<Vec<CharacterFrontendCard>, PersistError> {
    let Some(service) = service else {
        return Err(PersistError::storage("character storage is unavailable"));
    };
    let login = DevLogin::parse(login)
        .map_err(|_| PersistError::CreateRejected(CreateCharacterRejection::Unregistered))?;
    service.create_character(&login, name)?;
    service.roster_cards(&login)
}

pub enum FrontendError {
    Busy,
    Closed,
    Store(PersistError),
}

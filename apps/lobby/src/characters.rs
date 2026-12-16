//! Restricted character frontend. HTTP handlers never hold [`PersistenceService`].
//!
//! The worker thread owns the service. It can read a roster, create a character,
//! and return equipped content identities. It does not take a lease, change
//! equipment, or save gameplay.

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, TrySendError, sync_channel};
use std::thread;
use std::time::{Duration, Instant};

use purgatory_common::DevLogin;
use purgatory_persistence::{
    AcquireOccupancy, CharacterFrontendCard, CreateCharacterRejection, OccupancyRefusal,
    PersistError, PersistenceService, ReleaseOccupancy,
};
use tokio::sync::oneshot;

pub(crate) struct OccupancyTicket {
    pub credential_id: String,
    pub generation: u64,
    pub resumed: bool,
    pub holder: String,
    /// True only when this call created the row and a failed install may release it.
    pub fresh: bool,
}

enum Job {
    Roster {
        login: String,
        reply: oneshot::Sender<Result<Vec<CharacterFrontendCard>, FrontendError>>,
    },
    Create {
        login: String,
        name: String,
        generation: Option<u64>,
        reply: oneshot::Sender<Result<Vec<CharacterFrontendCard>, FrontendError>>,
    },
    Acquire {
        login: String,
        attempt_id: String,
        credential_id: String,
        dev_login: bool,
        reply: oneshot::Sender<Result<OccupancyTicket, FrontendError>>,
    },
    Continue {
        login: String,
        credential_id: String,
        reply: oneshot::Sender<Result<OccupancyTicket, FrontendError>>,
    },
    Release {
        login: String,
        generation: u64,
        reply: oneshot::Sender<Result<ReleaseOccupancy, FrontendError>>,
    },
    Renew {
        login: String,
        generation: u64,
        reply: oneshot::Sender<Result<bool, FrontendError>>,
    },
    Liveness {
        login: String,
        generation: u64,
        reply: oneshot::Sender<Result<bool, FrontendError>>,
    },
    Bump {
        login: String,
        generation: u64,
        reply: oneshot::Sender<Result<Option<u64>, FrontendError>>,
    },
}

const STORAGE_UNKNOWN: u8 = 0;
const STORAGE_READY: u8 = 1;
const STORAGE_UNAVAILABLE: u8 = 2;

#[derive(Clone)]
pub struct CharacterFrontend {
    tx: SyncSender<Job>,
    storage: Arc<AtomicU8>,
}

impl CharacterFrontend {
    pub fn storage_label(&self) -> &'static str {
        match self.storage.load(Ordering::Relaxed) {
            STORAGE_READY => "ready",
            STORAGE_UNAVAILABLE => "unavailable",
            _ => "unknown",
        }
    }
}

impl CharacterFrontend {
    #[cfg(test)]
    pub fn spawn(service: PersistenceService) -> Self {
        Self::start(Some(service))
    }

    /// Opens PostgreSQL on the worker. A failed open is retried with backoff.
    /// A missing database leaves roster reads as storage failures, which is
    /// not an empty account. A failed create is not replayed.
    pub fn spawn_from_env() -> Self {
        Self::start_with(None, true)
    }

    #[cfg(test)]
    fn start(service: Option<PersistenceService>) -> Self {
        Self::start_with(service, false)
    }

    fn start_with(service: Option<PersistenceService>, discover: bool) -> Self {
        let (tx, rx) = sync_channel(16);
        let storage = Arc::new(AtomicU8::new(if service.is_some() {
            STORAGE_READY
        } else {
            STORAGE_UNKNOWN
        }));
        let published = Arc::clone(&storage);
        thread::Builder::new()
            .name("lobby-characters".into())
            .spawn(move || worker(service, discover, published, rx))
            .expect("lobby character worker");
        Self { tx, storage }
    }

    pub async fn roster(&self, login: String) -> Result<Vec<CharacterFrontendCard>, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Roster { login, reply })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn create(
        &self,
        login: String,
        name: String,
        generation: Option<u64>,
    ) -> Result<Vec<CharacterFrontendCard>, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Create {
                login,
                name,
                generation,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn continue_account(
        &self,
        login: String,
        credential_id: String,
    ) -> Result<OccupancyTicket, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Continue {
                login,
                credential_id,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn acquire(
        &self,
        login: String,
        attempt_id: String,
        credential_id: String,
        dev_login: bool,
    ) -> Result<OccupancyTicket, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Acquire {
                login,
                attempt_id,
                credential_id,
                dev_login,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn release(
        &self,
        login: String,
        generation: u64,
    ) -> Result<ReleaseOccupancy, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Release {
                login,
                generation,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn bump(&self, login: String, generation: u64) -> Result<Option<u64>, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Bump {
                login,
                generation,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn note_liveness(
        &self,
        login: String,
        generation: u64,
    ) -> Result<bool, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Liveness {
                login,
                generation,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }

    pub async fn renew(&self, login: String, generation: u64) -> Result<bool, FrontendError> {
        let (reply, rx) = oneshot::channel();
        self.tx
            .try_send(Job::Renew {
                login,
                generation,
                reply,
            })
            .map_err(|err| queue_error(&err))?;
        rx.await.map_err(|_| FrontendError::Closed)?
    }
}

fn worker(
    mut service: Option<PersistenceService>,
    discover: bool,
    storage: Arc<AtomicU8>,
    rx: Receiver<Job>,
) {
    let mut failures = 0u32;
    let mut next_try = Instant::now();
    while let Ok(job) = rx.recv() {
        if discover {
            ensure_open(&mut service, &storage, &mut failures, &mut next_try);
        }
        let delivered = match job {
            Job::Roster { login, reply } => {
                let result =
                    read_roster(&mut service, &storage, &mut failures, &mut next_try, &login);
                reply.send(result).is_ok()
            }
            Job::Create {
                login,
                name,
                generation,
                reply,
            } => {
                let result = create_then_roster(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    &login,
                    &name,
                    generation,
                );
                reply.send(result).is_ok()
            }
            Job::Continue {
                login,
                credential_id,
                reply,
            } => {
                let result = continue_occupancy(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    &login,
                    &credential_id,
                );
                reply.send(result).is_ok()
            }
            Job::Acquire {
                login,
                attempt_id,
                credential_id,
                dev_login,
                reply,
            } => {
                let result = acquire_occupancy(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    AcquireRequest {
                        login: &login,
                        attempt_id: &attempt_id,
                        credential_id: &credential_id,
                        dev_login,
                    },
                );
                reply.send(result).is_ok()
            }
            Job::Release {
                login,
                generation,
                reply,
            } => {
                let result = release_occupancy(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    &login,
                    generation,
                );
                reply.send(result).is_ok()
            }
            Job::Bump {
                login,
                generation,
                reply,
            } => {
                let result = bump_occupancy(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    &login,
                    generation,
                );
                reply.send(result).is_ok()
            }
            Job::Liveness {
                login,
                generation,
                reply,
            } => {
                let result = note_liveness(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    &login,
                    generation,
                );
                reply.send(result).is_ok()
            }
            Job::Renew {
                login,
                generation,
                reply,
            } => {
                let result = renew_occupancy(
                    &mut service,
                    &storage,
                    &mut failures,
                    &mut next_try,
                    &login,
                    generation,
                );
                reply.send(result).is_ok()
            }
        };
        if !delivered {
            tracing::debug!(
                target: "purgatory_lobby",
                "a character request was cancelled; the worker stayed up"
            );
        }
    }
}

fn queue_error(err: &TrySendError<Job>) -> FrontendError {
    match err {
        TrySendError::Full(_) => FrontendError::Busy,
        TrySendError::Disconnected(_) => FrontendError::Closed,
    }
}

fn ensure_open(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
) {
    if service.is_some() || Instant::now() < *next_try {
        return;
    }
    match PersistenceService::open_from_env() {
        Ok(opened) => {
            *service = Some(opened);
            *failures = 0;
            storage.store(STORAGE_READY, Ordering::Relaxed);
        }
        Err(_) => {
            *failures = failures.saturating_add(1);
            *next_try = Instant::now() + retry_delay(*failures);
            storage.store(STORAGE_UNAVAILABLE, Ordering::Relaxed);
            tracing::warn!(
                target: "purgatory_lobby",
                failures,
                "character storage is unavailable; the next open waits"
            );
        }
    }
}

fn lose_connection(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
) {
    *service = None;
    *failures = failures.saturating_add(1);
    *next_try = Instant::now() + retry_delay(*failures);
    storage.store(STORAGE_UNAVAILABLE, Ordering::Relaxed);
}

fn read_roster(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
) -> Result<Vec<CharacterFrontendCard>, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| {
        FrontendError::Store(PersistError::CreateRejected(
            CreateCharacterRejection::Unregistered,
        ))
    })?;
    match store.roster_cards(&login) {
        Ok(cards) => Ok(cards),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

fn create_then_roster(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
    name: &str,
    generation: Option<u64>,
) -> Result<Vec<CharacterFrontendCard>, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| {
        FrontendError::Store(PersistError::CreateRejected(
            CreateCharacterRejection::Unregistered,
        ))
    })?;
    if let Some(generation) = generation {
        match store.account_occupancy_generation(&login) {
            Ok(Some(current)) if current == generation => {}
            Ok(_) => return Err(FrontendError::Stale),
            Err(PersistError::Storage { .. }) => {
                lose_connection(service, storage, failures, next_try);
                return Err(FrontendError::Store(PersistError::storage(
                    "character storage is unavailable",
                )));
            }
            Err(other) => return Err(FrontendError::Store(other)),
        }
    }
    match store.create_character(&login, name) {
        Ok(created) => match store.roster_cards(&login) {
            Ok(cards) => Ok(cards),
            Err(PersistError::Storage { .. }) => {
                lose_connection(service, storage, failures, next_try);
                Err(FrontendError::Committed {
                    character_id: created.character_id.raw(),
                })
            }
            Err(other) => Err(FrontendError::Store(other)),
        },
        Err(PersistError::Storage { .. }) => {
            // The insert may have committed. Do not run it again.
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::OutcomeUnknown)
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

pub(crate) fn local_holder() -> String {
    purgatory_persistence::stable_process_holder("lobby")
}

fn continue_occupancy(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
    credential_id: &str,
) -> Result<OccupancyTicket, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| FrontendError::Unregistered)?;
    match store.continue_authenticated_occupancy(&login, credential_id, &local_holder()) {
        Ok(AcquireOccupancy::Granted(grant)) => Ok(OccupancyTicket {
            credential_id: grant.credential_id,
            generation: grant.generation,
            resumed: grant.resumed,
            holder: grant.holder,
            fresh: grant.fresh,
        }),
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)) => {
            Err(FrontendError::AlreadyLoggedIn)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)) => {
            Err(FrontendError::AlreadyLoggedIn)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable)) => {
            Err(FrontendError::NotContinuable)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::Unregistered)) => {
            Err(FrontendError::Unregistered)
        }
        Ok(AcquireOccupancy::Refused(_)) => Err(FrontendError::NotContinuable),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

/// A resumed grant belongs to the process that created it.
pub(crate) fn remote_resume(ticket: &OccupancyTicket) -> bool {
    ticket.resumed && ticket.holder != local_holder()
}

/// A failed local install may expire only a grant this operation created.
pub(crate) fn rollback_new_grant(ticket: &OccupancyTicket) -> bool {
    ticket.fresh
}

struct AcquireRequest<'a> {
    login: &'a str,
    attempt_id: &'a str,
    credential_id: &'a str,
    dev_login: bool,
}

fn acquire_occupancy(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    request: AcquireRequest<'_>,
) -> Result<OccupancyTicket, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(request.login).map_err(|_| FrontendError::Unregistered)?;
    match store.acquire_account_occupancy(
        &login,
        request.attempt_id,
        request.credential_id,
        &local_holder(),
        request.dev_login,
    ) {
        Ok(AcquireOccupancy::Granted(grant)) => Ok(OccupancyTicket {
            credential_id: grant.credential_id,
            generation: grant.generation,
            resumed: grant.resumed,
            holder: grant.holder,
            fresh: grant.fresh,
        }),
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::AlreadyLoggedIn)) => {
            Err(FrontendError::AlreadyLoggedIn)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::GameplayUnresolved)) => {
            Err(FrontendError::AlreadyLoggedIn)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::Unregistered)) => {
            Err(FrontendError::Unregistered)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotDevLogin)) => {
            Err(FrontendError::NotDevLogin)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::NotContinuable)) => {
            Err(FrontendError::NotContinuable)
        }
        Ok(AcquireOccupancy::Refused(OccupancyRefusal::Stale)) => Err(FrontendError::Stale),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

fn release_occupancy(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
    generation: u64,
) -> Result<ReleaseOccupancy, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| FrontendError::Unregistered)?;
    match store.release_account_occupancy(&login, generation) {
        Ok(result) => Ok(result),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

fn bump_occupancy(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
    generation: u64,
) -> Result<Option<u64>, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| FrontendError::Unregistered)?;
    match store.bump_account_occupancy(&login, generation, &local_holder()) {
        Ok(next) => Ok(next),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

fn note_liveness(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
    generation: u64,
) -> Result<bool, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| FrontendError::Unregistered)?;
    match store.note_account_liveness(&login, generation, &local_holder()) {
        Ok(purgatory_persistence::LivenessNote::Noted) => Ok(true),
        Ok(purgatory_persistence::LivenessNote::Stale) => Ok(false),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

fn renew_occupancy(
    service: &mut Option<PersistenceService>,
    storage: &AtomicU8,
    failures: &mut u32,
    next_try: &mut Instant,
    login: &str,
    generation: u64,
) -> Result<bool, FrontendError> {
    let Some(store) = service.as_mut() else {
        return Err(FrontendError::Store(PersistError::storage(
            "character storage is unavailable",
        )));
    };
    let login = DevLogin::parse(login).map_err(|_| FrontendError::Unregistered)?;
    match store.renew_account_occupancy(&login, generation, &local_holder()) {
        Ok(renewed) => Ok(renewed.extended()),
        Err(PersistError::Storage { .. }) => {
            lose_connection(service, storage, failures, next_try);
            Err(FrontendError::Store(PersistError::storage(
                "character storage is unavailable",
            )))
        }
        Err(other) => Err(FrontendError::Store(other)),
    }
}

fn retry_delay(failures: u32) -> Duration {
    let shift = failures.saturating_sub(1).min(7);
    Duration::from_millis(250u64.saturating_mul(1 << shift)).min(Duration::from_secs(30))
}

#[derive(Debug)]
pub enum FrontendError {
    Busy,
    Closed,
    /// The create may have committed. Do not run it again.
    OutcomeUnknown,
    /// The row committed. The following roster read failed.
    Committed {
        character_id: u64,
    },
    AlreadyLoggedIn,
    /// The account token does not continue a live Auth occupancy.
    NotContinuable,
    Unregistered,
    NotDevLogin,
    Stale,
    Store(PersistError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_resumed_grant_from_another_process_is_not_rolled_back() {
        let remote = OccupancyTicket {
            credential_id: "credential-kept".into(),
            generation: 3,
            resumed: true,
            holder: "lobby:other".into(),
            fresh: false,
        };
        let local = OccupancyTicket {
            credential_id: "credential-kept".into(),
            generation: 3,
            resumed: true,
            holder: local_holder(),
            fresh: false,
        };
        let created = OccupancyTicket {
            credential_id: "credential-new".into(),
            generation: 4,
            resumed: false,
            holder: local_holder(),
            fresh: true,
        };
        assert!(remote_resume(&remote));
        assert!(!rollback_new_grant(&remote));
        assert!(!remote_resume(&local));
        assert!(!rollback_new_grant(&local));
        assert!(!remote_resume(&created));
        assert!(rollback_new_grant(&created));
    }

    #[test]
    fn retry_backoff_is_bounded() {
        assert_eq!(retry_delay(1), Duration::from_millis(250));
        assert_eq!(retry_delay(2), Duration::from_millis(500));
        assert_eq!(retry_delay(4), Duration::from_millis(2_000));
        assert_eq!(retry_delay(20), Duration::from_secs(30));
    }

    #[test]
    fn a_missing_service_does_not_attempt_a_create() {
        let mut service = None;
        let storage = AtomicU8::new(STORAGE_UNKNOWN);
        let err = create_then_roster(
            &mut service,
            &storage,
            &mut 0,
            &mut Instant::now(),
            "ada",
            "Ada",
            None,
        )
        .unwrap_err();
        assert!(matches!(
            err,
            FrontendError::Store(PersistError::Storage { .. })
        ));
        assert!(service.is_none());
    }

    #[test]
    fn a_retired_generation_does_not_create_a_character() {
        use purgatory_common::DevLogin;

        let mut service = Some(PersistenceService::unit_fixture());
        let login = DevLogin::parse("dev.ada").unwrap();
        {
            let store = service.as_mut().unwrap();
            store.provision_dev_user(&login).unwrap();
            store
                .acquire_account_occupancy(
                    &login,
                    "attempt-0001",
                    "credential01",
                    "lobby:test",
                    true,
                )
                .unwrap();
            assert_eq!(
                store
                    .bump_account_occupancy(&login, 1, "lobby:test")
                    .unwrap(),
                Some(2)
            );
        }
        let err = create_then_roster(
            &mut service,
            &AtomicU8::new(STORAGE_READY),
            &mut 0,
            &mut Instant::now(),
            "dev.ada",
            "Ada",
            Some(1),
        )
        .unwrap_err();
        assert!(matches!(err, FrontendError::Stale));
        assert!(
            service
                .as_mut()
                .unwrap()
                .roster_cards(&login)
                .unwrap()
                .is_empty()
        );
        create_then_roster(
            &mut service,
            &AtomicU8::new(STORAGE_READY),
            &mut 0,
            &mut Instant::now(),
            "dev.ada",
            "Ada",
            Some(2),
        )
        .unwrap();
        let again = create_then_roster(
            &mut service,
            &AtomicU8::new(STORAGE_READY),
            &mut 0,
            &mut Instant::now(),
            "dev.ada",
            "Ada",
            Some(2),
        )
        .unwrap_err();
        assert!(matches!(
            again,
            FrontendError::Store(PersistError::CreateRejected(_))
        ));
        assert_eq!(
            service
                .as_mut()
                .unwrap()
                .roster_cards(&login)
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn a_dropped_reply_does_not_stop_later_requests() {
        use purgatory_common::DevLogin;

        let mut service = PersistenceService::unit_fixture();
        let login = DevLogin::parse("dev.ada").unwrap();
        service.provision_dev_user(&login).unwrap();
        let (tx, rx) = sync_channel(4);
        let storage = Arc::new(AtomicU8::new(STORAGE_READY));
        let (gone_roster, gone_roster_rx) = oneshot::channel();
        drop(gone_roster_rx);
        tx.send(Job::Roster {
            login: "dev.ada".into(),
            reply: gone_roster,
        })
        .unwrap();
        // The receiver is already gone when the insert runs. The worker still
        // commits Ada, then serves the following roster.
        let (gone, gone_rx) = oneshot::channel();
        drop(gone_rx);
        tx.send(Job::Create {
            login: "dev.ada".into(),
            name: "Ada".into(),
            generation: None,
            reply: gone,
        })
        .unwrap();
        let (keep, keep_rx) = oneshot::channel();
        tx.send(Job::Roster {
            login: "dev.ada".into(),
            reply: keep,
        })
        .unwrap();
        drop(tx);
        worker(Some(service), false, storage, rx);
        let cards = keep_rx.blocking_recv().unwrap().unwrap();
        assert_eq!(cards.len(), 1);
        assert_eq!(cards[0].display_name.as_str(), "Ada");
    }

    #[test]
    fn a_full_queue_is_not_a_closed_worker() {
        let (tx, rx) = sync_channel(1);
        let (reply, _recv) = oneshot::channel();
        tx.try_send(Job::Roster {
            login: "dev.ada".into(),
            reply,
        })
        .unwrap();
        let (reply, _recv) = oneshot::channel();
        let full = tx
            .try_send(Job::Roster {
                login: "dev.ada".into(),
                reply,
            })
            .unwrap_err();
        assert!(matches!(queue_error(&full), FrontendError::Busy));
        drop(rx);
        let (reply, _recv) = oneshot::channel();
        let closed = tx
            .try_send(Job::Roster {
                login: "dev.ada".into(),
                reply,
            })
            .unwrap_err();
        assert!(matches!(queue_error(&closed), FrontendError::Closed));
    }
}

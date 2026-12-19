//! Who a `Hello` is (ADR-0079, ADR-0089).
//!
//! A channel admits an admission ticket, a transfer ticket, or the Hub
//! readiness probe. A player development login and a session token stay
//! decodable and are refused: they take no occupancy, consume no token id,
//! and open no slot. The Hub readiness probe uses the reserved name
//! `dev.probe` with a `purgatory-probe` build. It completes when development
//! login is disabled and never takes a slot.
//!
//! A channel ticket (protocol v37, ADR-0083) is verified with the World
//! Director's public keys (`PURGATORY_DIRECTOR_PUBLIC_KEYS`) and must name
//! this channel. An account ticket is admitted once through the account
//! store (its `jti` is recorded); a development ticket needs a server that
//! allows development logins. The lease itself is taken over at
//! `EnterCharacter` (`admit_transfer`). An admission ticket is verified the
//! same way and commits the lease when that character is entered.

use std::sync::Arc;

use purgatory_auth_token::{CLOCK_SKEW_SECS, VerifyingKeys, unix_now};
use purgatory_common::DevLogin;
use purgatory_persistence::accounts::{SessionTokenAdmission, TokenAdmission};
use purgatory_protocol::{DisconnectReason, DisconnectReasonCode, Hello, HelloCredential};

use super::abuse::NetworkAbuseConfig;
use super::persist::PersistenceHandle;

/// Reserved readiness login and the build prefix it must come with.
pub(crate) const READINESS_PROBE_LOGIN: &str = "dev.probe";
pub(crate) const READINESS_PROBE_BUILD_PREFIX: &str = "purgatory-probe";

/// Public keys from `PURGATORY_AUTH_PUBLIC_KEYS`, or `None` when unset.
/// Tokens are accepted only for this world: their `aud` must be the
/// deployment id of the database this server opens (`PURGATORY_DEPLOYMENT_ID`,
/// or the local configuration file), which token admission needs anyway.
pub(crate) fn keys_from_env() -> Result<Option<Arc<VerifyingKeys>>, String> {
    match std::env::var("PURGATORY_AUTH_PUBLIC_KEYS") {
        Ok(list) if !list.trim().is_empty() => {
            let audience = purgatory_persistence::PostgresSettings::from_env()
                .map_err(|err| format!("PURGATORY_AUTH_PUBLIC_KEYS: {err}"))?
                .ok_or(
                    "PURGATORY_AUTH_PUBLIC_KEYS needs a PostgreSQL deployment: tokens are admitted \
                     through the account store and must name PURGATORY_DEPLOYMENT_ID",
                )?
                .deployment_id;
            VerifyingKeys::parse_list(&list, &audience)
                .map(|keys| Some(Arc::new(keys)))
                .map_err(|err| format!("PURGATORY_AUTH_PUBLIC_KEYS: {err}"))
        }
        _ => Ok(None),
    }
}

/// The identity a connection proved.
pub(crate) struct Identity {
    pub login: DevLogin,
    pub readiness_probe: bool,
    /// How it was proved, for the log line.
    pub method: &'static str,
    /// Account id, or 0 for a development login.
    pub account_id: u64,
    /// Session id hex, or empty for a development login.
    pub session_id: String,
    /// A channel ticket's moved lease, taken over at `EnterCharacter`.
    pub arrival: Option<Arrival>,
    /// Set only when this Hello created the occupancy row. Disconnect releases
    /// that generation. A session token and a channel ticket continue a row
    /// another process already holds, so they leave this empty.
    pub release_generation: Option<u64>,
}

/// A ticket presented at Hello. The lease is taken at `EnterCharacter`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum Arrival {
    /// A channel ticket moved an existing lease here.
    Transfer {
        character_id: purgatory_common::CharacterId,
        generation: u64,
        /// Ticket id. A replay of this id returns the admission already stored.
        jti: String,
    },
    /// An admission ticket. No lease exists until enter commits it.
    Admission {
        character_id: purgatory_common::CharacterId,
        channel_generation: u64,
        jti: String,
        /// Lobby occupancy credential. Adopted in the admission transaction.
        credential_id: String,
    },
}

/// Director public keys from `PURGATORY_DIRECTOR_PUBLIC_KEYS`, for this
/// deployment, or `None` when unset (channel tickets are then refused).
pub(crate) fn ticket_keys_from_env() -> Result<Option<Arc<VerifyingKeys>>, String> {
    match std::env::var("PURGATORY_DIRECTOR_PUBLIC_KEYS") {
        Ok(list) if !list.trim().is_empty() => {
            let audience = purgatory_persistence::PostgresSettings::from_env()
                .map_err(|err| format!("PURGATORY_DIRECTOR_PUBLIC_KEYS: {err}"))?
                .ok_or("PURGATORY_DIRECTOR_PUBLIC_KEYS needs a PostgreSQL deployment")?
                .deployment_id;
            VerifyingKeys::parse_list(&list, &audience)
                .map(|keys| Some(Arc::new(keys)))
                .map_err(|err| format!("PURGATORY_DIRECTOR_PUBLIC_KEYS: {err}"))
        }
        _ => Ok(None),
    }
}

/// What a channel needs to admit a ticket: the Director's keys and its own id.
#[derive(Clone, Copy)]
pub(crate) struct TicketCheck<'a> {
    pub keys: &'a VerifyingKeys,
    pub channel_id: u32,
    /// This process's claimed channel generation. `0` has not claimed one.
    pub channel_generation: u64,
}

/// A refusal: the reason sent to the client, and whether storage failed
/// (closed as a server problem instead).
pub(crate) enum Refusal {
    Reject(DisconnectReason),
    StorageUnavailable(String),
}

fn unauthenticated(detail: &str) -> Refusal {
    Refusal::Reject(DisconnectReason::new(
        DisconnectReasonCode::Unauthenticated,
        detail,
    ))
}

fn parse_hex16(text: &str) -> Option<[u8; 16]> {
    if text.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (index, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(text.get(index * 2..index * 2 + 2)?, 16).ok()?;
    }
    Some(out)
}

async fn adopt_account(
    worker: &PersistenceHandle,
    login: &DevLogin,
    credential: Option<String>,
) -> Result<u64, Refusal> {
    let holder = purgatory_persistence::stable_process_holder("channel");
    match worker
        .adopt_account_occupancy(login.clone(), credential, holder)
        .await
    {
        Ok(purgatory_persistence::AcquireOccupancy::Granted(grant)) => Ok(grant.generation),
        Ok(purgatory_persistence::AcquireOccupancy::Refused(
            purgatory_persistence::OccupancyRefusal::NotContinuable,
        )) => Err(unauthenticated("account occupancy is not live")),
        Ok(purgatory_persistence::AcquireOccupancy::Refused(_)) => Err(account_occupied()),
        Err(err) => Err(Refusal::StorageUnavailable(err.to_string())),
    }
}

fn account_occupied() -> Refusal {
    Refusal::Reject(DisconnectReason::new(
        DisconnectReasonCode::AlreadyConnected,
        "account",
    ))
}

/// Test fixtures still enter with a development Hello. Shipping and ordinary
/// test Hellos do not take this path.
#[cfg(test)]
async fn acquire_legacy_occupancy(
    worker: &PersistenceHandle,
    login: &DevLogin,
) -> Result<u64, Refusal> {
    let attempt = purgatory_auth_token::random_id_hex()
        .map_err(|_| Refusal::StorageUnavailable("attempt id".into()))?;
    let holder = purgatory_persistence::stable_process_holder("channel");
    match worker
        .acquire_account_occupancy(login.clone(), attempt.clone(), attempt, holder, true)
        .await
    {
        Ok(purgatory_persistence::AcquireOccupancy::Granted(grant)) if !grant.resumed => {
            Ok(grant.generation)
        }
        Ok(purgatory_persistence::AcquireOccupancy::Granted(_)) => Err(account_occupied()),
        Ok(purgatory_persistence::AcquireOccupancy::Refused(
            purgatory_persistence::OccupancyRefusal::AlreadyLoggedIn
            | purgatory_persistence::OccupancyRefusal::GameplayUnresolved,
        )) => Err(account_occupied()),
        Ok(purgatory_persistence::AcquireOccupancy::Refused(
            purgatory_persistence::OccupancyRefusal::Unregistered,
        )) => Err(Refusal::Reject(DisconnectReason::new(
            DisconnectReasonCode::UnknownUser,
            "dev_login",
        ))),
        Ok(purgatory_persistence::AcquireOccupancy::Refused(
            purgatory_persistence::OccupancyRefusal::NotDevLogin,
        )) => Err(unauthenticated("dev_login")),
        Ok(purgatory_persistence::AcquireOccupancy::Refused(_)) => Err(account_occupied()),
        Err(err) => Err(Refusal::StorageUnavailable(err.to_string())),
    }
}

fn admission_ticket_required() -> Refusal {
    unauthenticated("admission ticket required")
}

/// Decide who `hello` is. `hello` already passed `validate_hello`.
pub(crate) async fn resolve(
    hello: &Hello,
    abuse: &NetworkAbuseConfig,
    _keys: Option<&VerifyingKeys>,
    tickets: Option<TicketCheck<'_>>,
    persist: Option<&PersistenceHandle>,
) -> Result<Identity, Refusal> {
    match &hello.credential {
        HelloCredential::SessionToken(_) => Err(admission_ticket_required()),
        HelloCredential::TransferTicket(ticket) => {
            let Some(check) = tickets else {
                return Err(unauthenticated("channel tickets are not configured"));
            };
            let now = unix_now();
            let claims = check
                .keys
                .verify_ticket(ticket, now)
                .map_err(|err| unauthenticated(err.as_str()))?;
            if claims.ch != check.channel_id {
                return Err(unauthenticated("ticket is for another channel"));
            }
            let login = DevLogin::parse(&claims.login).map_err(|_| unauthenticated("claims"))?;
            let Some(worker) = persist else {
                return Err(Refusal::StorageUnavailable(
                    "channel tickets need the database".into(),
                ));
            };
            if claims.is_development() {
                if !abuse.allow_dev_login {
                    return Err(unauthenticated("development login is disabled"));
                }
                match worker.dev_login_allowed(login.clone()).await {
                    Ok(true) => {}
                    Ok(false) => return Err(unauthenticated("dev_login")),
                    Err(err) => return Err(Refusal::StorageUnavailable(err.to_string())),
                }
            } else {
                // Live account and session, ticket id recorded once.
                let (Some(session_id), Some(token_id)) =
                    (parse_hex16(&claims.sid), parse_hex16(&claims.jti))
                else {
                    return Err(unauthenticated("claims"));
                };
                let request = SessionTokenAdmission {
                    account_id: claims.sub,
                    login: login.clone(),
                    session_id,
                    token_id,
                    keep_until: claims.exp.saturating_add(CLOCK_SKEW_SECS),
                };
                match worker.admit_session_token(request, now).await {
                    // A replay is not a second writer. Gameplay admission accepts
                    // it only when this ticket's id is already the stored result,
                    // or when the reservation is still unconsumed.
                    Ok(TokenAdmission::Admitted | TokenAdmission::Replayed) => {}
                    Ok(refused) => return Err(unauthenticated(refused.as_str())),
                    Err(err) => return Err(Refusal::StorageUnavailable(err.to_string())),
                }
            }
            let credential = if claims.is_development() {
                None
            } else {
                Some(claims.sid.clone())
            };
            let generation = adopt_account(worker, &login, credential).await?;
            Ok(Identity {
                login,
                readiness_probe: false,
                method: "channel_ticket",
                account_id: claims.sub,
                session_id: claims.sid,
                arrival: Some(Arrival::Transfer {
                    character_id: purgatory_common::CharacterId::from_raw(claims.chr),
                    generation: claims.generation,
                    jti: claims.jti,
                }),
                release_generation: Some(generation),
            })
        }
        HelloCredential::AdmissionTicket(ticket) => {
            let Some(check) = tickets else {
                return Err(unauthenticated("admission tickets are not configured"));
            };
            if check.channel_generation == 0 {
                return Err(unauthenticated("channel generation is not claimed"));
            }
            let now = unix_now();
            let claims = check
                .keys
                .verify_admission_ticket(ticket, now)
                .map_err(|err| unauthenticated(err.as_str()))?;
            if claims.ch != check.channel_id || claims.cgen != check.channel_generation {
                return Err(unauthenticated("ticket is for another channel"));
            }
            let login = DevLogin::parse(&claims.login).map_err(|_| unauthenticated("claims"))?;
            let Some(worker) = persist else {
                return Err(Refusal::StorageUnavailable(
                    "admission tickets need the database".into(),
                ));
            };
            if claims.is_development() {
                if !abuse.allow_dev_login {
                    return Err(unauthenticated("development login is disabled"));
                }
                match worker.dev_login_allowed(login.clone()).await {
                    Ok(true) => {}
                    Ok(false) => return Err(unauthenticated("dev_login")),
                    Err(err) => return Err(Refusal::StorageUnavailable(err.to_string())),
                }
            }
            // The occupancy row stays with the Lobby until enter commits.
            // Transfer identity matches the ticket: a development login has
            // no account session, while `claims.sid` remains the occupancy
            // credential adopted at enter.
            let session_id = if claims.is_development() {
                String::new()
            } else {
                claims.sid.clone()
            };
            Ok(Identity {
                login,
                readiness_probe: false,
                method: "admission_ticket",
                account_id: claims.sub,
                session_id,
                arrival: Some(Arrival::Admission {
                    character_id: purgatory_common::CharacterId::from_raw(claims.chr),
                    channel_generation: claims.cgen,
                    jti: claims.jti,
                    credential_id: claims.sid,
                }),
                release_generation: None,
            })
        }
        HelloCredential::DevLogin(text) => {
            // The Hub probe is not a development login. It must still complete
            // when player development login is disabled, and it never takes a slot.
            if let Ok(login) = DevLogin::parse(text) {
                let readiness_probe = login.as_str() == READINESS_PROBE_LOGIN
                    && hello.client_build.starts_with(READINESS_PROBE_BUILD_PREFIX);
                if readiness_probe {
                    return Ok(Identity {
                        login,
                        readiness_probe: true,
                        method: "readiness_probe",
                        account_id: 0,
                        session_id: String::new(),
                        arrival: None,
                        release_generation: None,
                    });
                }
            }
            #[cfg(test)]
            if hello.client_build.starts_with("legacy-test:") {
                return resolve_legacy_test_login(text, abuse, persist).await;
            }
            Err(admission_ticket_required())
        }
    }
}

/// Gameplay fixtures still prove Hello with a development name. That path is
/// compiled only into test binaries and is not a player login.
#[cfg(test)]
async fn resolve_legacy_test_login(
    text: &str,
    abuse: &NetworkAbuseConfig,
    persist: Option<&PersistenceHandle>,
) -> Result<Identity, Refusal> {
    if !abuse.allow_dev_login {
        return Err(unauthenticated("development login is disabled"));
    }
    let login = DevLogin::parse(text).map_err(|_| {
        Refusal::Reject(DisconnectReason::new(
            DisconnectReasonCode::Malformed,
            "dev_login",
        ))
    })?;
    if login.as_str() == READINESS_PROBE_LOGIN {
        return Err(Refusal::Reject(DisconnectReason::new(
            DisconnectReasonCode::UnknownUser,
            "dev_login",
        )));
    }
    let release_generation = if let Some(worker) = persist {
        match worker.dev_login_allowed(login.clone()).await {
            Ok(true) => {}
            Ok(false) => {
                return Err(Refusal::Reject(DisconnectReason::new(
                    DisconnectReasonCode::UnknownUser,
                    "dev_login",
                )));
            }
            Err(err) => return Err(Refusal::StorageUnavailable(err.to_string())),
        }
        Some(acquire_legacy_occupancy(worker, &login).await?)
    } else {
        None
    };
    Ok(Identity {
        login,
        readiness_probe: false,
        method: "dev_login",
        account_id: 0,
        session_id: String::new(),
        arrival: None,
        release_generation,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_ids_parse_only_at_full_width() {
        assert_eq!(parse_hex16(&"ab".repeat(16)), Some([0xab; 16]));
        assert_eq!(parse_hex16("ab"), None);
        assert_eq!(parse_hex16(&"zz".repeat(16)), None);
        assert_eq!(parse_hex16(&"é".repeat(16)), None);
    }

    fn refusal_detail(result: Result<Identity, Refusal>) -> String {
        match result {
            Err(Refusal::Reject(reason)) => {
                assert_eq!(reason.code, DisconnectReasonCode::Unauthenticated);
                reason.detail
            }
            Err(Refusal::StorageUnavailable(err)) => panic!("storage: {err}"),
            Ok(_) => panic!("legacy player Hello must be refused"),
        }
    }

    #[tokio::test]
    async fn player_development_login_and_session_token_are_refused() {
        let abuse = NetworkAbuseConfig::DEV;
        let dev = Hello {
            protocol_version: purgatory_protocol::PROTOCOL_VERSION,
            client_build: "purgatory-client/1".into(),
            credential: HelloCredential::DevLogin("dev.local".into()),
        };
        assert_eq!(
            refusal_detail(resolve(&dev, &abuse, None, None, None).await),
            "admission ticket required"
        );
        let token = Hello {
            protocol_version: purgatory_protocol::PROTOCOL_VERSION,
            client_build: "purgatory-client/1".into(),
            credential: HelloCredential::SessionToken(b"pgt1.not-a-ticket".to_vec()),
        };
        assert_eq!(
            refusal_detail(resolve(&token, &abuse, None, None, None).await),
            "admission ticket required"
        );
    }

    #[tokio::test]
    async fn readiness_probe_completes_while_development_login_is_disabled() {
        let hello = Hello {
            protocol_version: purgatory_protocol::PROTOCOL_VERSION,
            client_build: "purgatory-probe/1".into(),
            credential: HelloCredential::DevLogin(READINESS_PROBE_LOGIN.into()),
        };
        let abuse = NetworkAbuseConfig {
            allow_dev_login: false,
            ..NetworkAbuseConfig::DEV
        };
        let identity = match resolve(&hello, &abuse, None, None, None).await {
            Ok(identity) => identity,
            Err(_) => panic!("probe must resolve while development login is disabled"),
        };
        assert!(identity.readiness_probe);
        assert!(identity.arrival.is_none());
        assert!(identity.release_generation.is_none());
        assert_eq!(identity.method, "readiness_probe");
    }

    #[test]
    fn development_login_is_on_in_test_binaries_only_through_the_config() {
        // The shipping guarantee (feature off => refused) is checked on the
        // built binary by scripts/check.sh; tests flip the field directly.
        const { assert!(NetworkAbuseConfig::DEV.allow_dev_login) };
    }
}

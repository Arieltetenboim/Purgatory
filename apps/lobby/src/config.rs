//! Environment configuration of the Lobby.
//!
//! Loopback-only listen is the Phase 13 development deployment policy
//! (ADR-0089). It is not a session id, a channel id, or a routing rule.
//!
//! | Variable | Role |
//! |---|---|
//! | `PURGATORY_LOBBY_BIND` | listen address. Default `127.0.0.1:7770`. Development policy: loopback. |
//! | `PURGATORY_LOBBY_PUBLIC_ADDR` | endpoint advertised to clients. Default: the bind address. Development policy: loopback. |
//! | `PURGATORY_DIRECTOR_URL` | internal Lobby → Director URL. Unset means the directory is unavailable, not empty. |
//! | `PURGATORY_LOBBY_TLS_NAME` | TLS name a future client would verify. No TLS listener is opened. Default: the public host. |
//! | `PURGATORY_LOBBY_SESSION_CAP` | frontend sessions, default 256, clamped to 1..=4096 |
//! | `PURGATORY_AUTH_PUBLIC_KEYS` | account-token verify keys. Optional. |
//! | `PURGATORY_DEPLOYMENT_ID` | audience for those keys. Required when keys are set. |
//! | `PURGATORY_SHUTDOWN_FILE` | graceful stop, same contract as the Director |

use std::net::{IpAddr, SocketAddr};

pub const DEFAULT_BIND: &str = "127.0.0.1:7770";
pub const DEFAULT_SESSION_CAP: u32 = 256;
pub const MIN_SESSION_CAP: u32 = 1;
pub const MAX_SESSION_CAP: u32 = 4096;

/// The four deployment endpoints. None of them is a frontend session id.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LobbyEndpoints {
    pub bind: SocketAddr,
    pub public_endpoint: String,
    pub director_url: Option<String>,
    pub tls_name: String,
}

#[derive(Clone, Debug)]
pub struct LobbyConfig {
    pub endpoints: LobbyEndpoints,
    pub session_cap: u32,
    pub auth_public_keys: Option<String>,
    pub deployment_id: Option<String>,
    pub signing_key_file: Option<std::path::PathBuf>,
    pub signing_key_id: String,
}

impl LobbyConfig {
    pub fn from_env() -> Result<Self, String> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |key: &str| {
            get(key)
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
        };
        let bind: SocketAddr = get("PURGATORY_LOBBY_BIND")
            .unwrap_or_else(|| DEFAULT_BIND.into())
            .parse()
            .map_err(|_| "PURGATORY_LOBBY_BIND must be ip:port".to_string())?;
        enforce_development_loopback("PURGATORY_LOBBY_BIND", &bind.to_string())?;
        let public_endpoint =
            get("PURGATORY_LOBBY_PUBLIC_ADDR").unwrap_or_else(|| bind.to_string());
        enforce_development_loopback("PURGATORY_LOBBY_PUBLIC_ADDR", &public_endpoint)?;
        let tls_name = get("PURGATORY_LOBBY_TLS_NAME").unwrap_or_else(|| {
            public_endpoint
                .rsplit_once(':')
                .map(|(host, _)| host.to_string())
                .unwrap_or_else(|| public_endpoint.clone())
        });
        if !tls_name_ok(&tls_name) {
            return Err(
                "PURGATORY_LOBBY_TLS_NAME must be 1..=253 letters, digits, dots or hyphens".into(),
            );
        }
        let session_cap = match get("PURGATORY_LOBBY_SESSION_CAP") {
            None => DEFAULT_SESSION_CAP,
            Some(raw) => raw
                .parse::<u32>()
                .map_err(|_| "PURGATORY_LOBBY_SESSION_CAP must be an integer".to_string())?,
        };
        if !(MIN_SESSION_CAP..=MAX_SESSION_CAP).contains(&session_cap) {
            return Err(format!(
                "PURGATORY_LOBBY_SESSION_CAP must be {MIN_SESSION_CAP}..={MAX_SESSION_CAP}"
            ));
        }
        let director_url =
            get("PURGATORY_DIRECTOR_URL").map(|url| url.trim_end_matches('/').to_string());
        if let Some(url) = &director_url {
            // Current internal-link policy (ADR-0082): loopback HTTP, no service token.
            purgatory_world_link::DirectorClient::new(url, None)?;
        }
        let auth_public_keys = get("PURGATORY_AUTH_PUBLIC_KEYS");
        let deployment_id = get("PURGATORY_DEPLOYMENT_ID");
        if auth_public_keys.is_some() && deployment_id.is_none() {
            return Err(
                "PURGATORY_DEPLOYMENT_ID is required when PURGATORY_AUTH_PUBLIC_KEYS is set".into(),
            );
        }
        let signing_key_file =
            get("PURGATORY_LOBBY_SIGNING_KEY_FILE").map(std::path::PathBuf::from);
        let signing_key_id = get("PURGATORY_LOBBY_KEY_ID").unwrap_or_else(|| "l1".into());
        if !purgatory_auth_token::is_valid_key_id(&signing_key_id) {
            return Err("PURGATORY_LOBBY_KEY_ID must be 1-32 chars of a-z, 0-9 or -".into());
        }
        if signing_key_file.is_some() && deployment_id.is_none() {
            return Err(
                "PURGATORY_DEPLOYMENT_ID is required when PURGATORY_LOBBY_SIGNING_KEY_FILE is set"
                    .into(),
            );
        }
        Ok(Self {
            endpoints: LobbyEndpoints {
                bind,
                public_endpoint,
                director_url,
                tls_name,
            },
            session_cap,
            auth_public_keys,
            deployment_id,
            signing_key_file,
            signing_key_id,
        })
    }
}

/// Phase 13 development policy. A later hosting phase can replace this check
/// without changing session ids or channel routing.
pub fn enforce_development_loopback(variable: &str, endpoint: &str) -> Result<(), String> {
    let (host, port) = endpoint.rsplit_once(':').ok_or_else(|| {
        format!("{variable} must be host:port; development policy is loopback only (ADR-0089)")
    })?;
    if port.parse::<u16>().is_err() || port.is_empty() {
        return Err(format!(
            "{variable} must be host:port; development policy is loopback only (ADR-0089)"
        ));
    }
    let loopback = host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback());
    if loopback {
        Ok(())
    } else {
        Err(format!(
            "refusing {variable}={endpoint}: development loopback policy (ADR-0089); the Lobby is not a public listener"
        ))
    }
}

fn tls_name_ok(name: &str) -> bool {
    (1..=253).contains(&name.len())
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(key, value)| ((*key).to_string(), (*value).to_string()))
            .collect();
        move |key| {
            pairs
                .iter()
                .find(|(name, _)| name == key)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn endpoints_are_separate_and_loopback_is_policy() {
        let config = LobbyConfig::from_vars(vars(&[])).unwrap();
        assert_eq!(config.endpoints.bind.to_string(), DEFAULT_BIND);
        assert_eq!(config.endpoints.public_endpoint, DEFAULT_BIND);
        assert_eq!(config.endpoints.tls_name, "127.0.0.1");
        assert!(config.endpoints.director_url.is_none());
        assert_eq!(config.session_cap, DEFAULT_SESSION_CAP);

        let split = LobbyConfig::from_vars(vars(&[
            ("PURGATORY_LOBBY_BIND", "127.0.0.1:7770"),
            ("PURGATORY_LOBBY_PUBLIC_ADDR", "localhost:7771"),
            ("PURGATORY_LOBBY_TLS_NAME", "lobby.local"),
            ("PURGATORY_DIRECTOR_URL", "http://127.0.0.1:7790"),
            ("PURGATORY_LOBBY_SESSION_CAP", "32"),
        ]))
        .unwrap();
        assert_eq!(split.endpoints.bind.to_string(), "127.0.0.1:7770");
        assert_eq!(split.endpoints.public_endpoint, "localhost:7771");
        assert_eq!(split.endpoints.tls_name, "lobby.local");
        assert_eq!(
            split.endpoints.director_url.as_deref(),
            Some("http://127.0.0.1:7790")
        );
        assert_ne!(
            split.endpoints.bind.to_string(),
            split.endpoints.public_endpoint
        );
        assert_eq!(split.session_cap, 32);

        assert!(
            LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_BIND", "0.0.0.0:7770")]))
                .unwrap_err()
                .contains("development loopback")
        );
        assert!(
            LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_PUBLIC_ADDR", "203.0.113.8:7770")]))
                .unwrap_err()
                .contains("development loopback")
        );
        assert!(
            LobbyConfig::from_vars(vars(&[(
                "PURGATORY_DIRECTOR_URL",
                "http://example.com:7790"
            )]))
            .is_err()
        );
        assert!(LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_SESSION_CAP", "0")])).is_err());
    }
}

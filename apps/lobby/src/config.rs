//! Environment configuration of the Lobby.
//!
//! | Variable | Meaning |
//! |---|---|
//! | `PURGATORY_LOBBY_BIND` | `ip:port`, default `127.0.0.1:7770`; loopback only (no TLS yet) |
//! | `PURGATORY_LOBBY_SESSION_CAP` | frontend sessions, default 256, clamped to 1..=4096 |
//! | `PURGATORY_DIRECTOR_URL` | World Director base URL for the public channel list. Unset means the directory is unavailable, not empty |
//! | `PURGATORY_SHUTDOWN_FILE` | graceful stop, same contract as the Director |

use std::net::SocketAddr;

pub const DEFAULT_BIND: &str = "127.0.0.1:7770";
pub const DEFAULT_SESSION_CAP: u32 = 256;
pub const MIN_SESSION_CAP: u32 = 1;
pub const MAX_SESSION_CAP: u32 = 4096;

#[derive(Clone, Debug)]
pub struct LobbyConfig {
    pub bind: SocketAddr,
    pub session_cap: u32,
    pub director_url: Option<String>,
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
        if !bind.ip().is_loopback() {
            return Err(format!(
                "refusing to serve the Lobby on non-loopback address {bind}: the frontend link has no TLS yet (ADR-0089)"
            ));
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
            // Reuse the Director client's loopback rule before the process serves.
            purgatory_world_link::DirectorClient::new(url, None)?;
        }
        Ok(Self {
            bind,
            session_cap,
            director_url,
        })
    }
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
    fn config_defaults_to_loopback_and_a_bounded_cap() {
        let config = LobbyConfig::from_vars(vars(&[])).unwrap();
        assert_eq!(config.bind.to_string(), DEFAULT_BIND);
        assert_eq!(config.session_cap, DEFAULT_SESSION_CAP);
        assert!(config.director_url.is_none());
        let capped =
            LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_SESSION_CAP", "32")])).unwrap();
        assert_eq!(capped.session_cap, 32);
        assert!(LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_BIND", "0.0.0.0:7770")])).is_err());
        assert!(LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_SESSION_CAP", "0")])).is_err());
        assert!(LobbyConfig::from_vars(vars(&[("PURGATORY_LOBBY_SESSION_CAP", "99999")])).is_err());
        assert!(
            LobbyConfig::from_vars(vars(&[(
                "PURGATORY_DIRECTOR_URL",
                "http://example.com:7790"
            )]))
            .is_err()
        );
    }
}

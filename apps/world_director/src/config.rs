//! Environment configuration of the World Director.
//!
//! | Variable | Meaning |
//! |---|---|
//! | `PURGATORY_DIRECTOR_BIND` | `ip:port`, default `127.0.0.1:7790`; loopback only (no TLS yet, ADR-0082) |
//! | `PURGATORY_DIRECTOR_SIGNING_KEY_FILE` | Ed25519 PKCS#8 PEM for channel tickets (from `--generate-key`), required |
//! | `PURGATORY_DIRECTOR_KEY_ID` | key id put in tickets, default `d1` |
//! | `PURGATORY_DIRECTOR_SERVICE_TOKEN` | shared secret channel servers send as a bearer token, at least 32 bytes, required |
//! | `PURGATORY_DATABASE_URL` and friends | the deployment database, as for the game server |

use std::net::SocketAddr;
use std::path::PathBuf;

pub const DEFAULT_BIND: &str = "127.0.0.1:7790";
pub const DEFAULT_KEY_ID: &str = "d1";

#[derive(Clone)]
pub struct DirectorConfig {
    pub bind: SocketAddr,
    pub signing_key_file: PathBuf,
    pub key_id: String,
    pub service_token: String,
}

impl std::fmt::Debug for DirectorConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DirectorConfig")
            .field("bind", &self.bind)
            .field("signing_key_file", &self.signing_key_file)
            .field("key_id", &self.key_id)
            .field("service_token", &"<redacted>")
            .finish()
    }
}

impl DirectorConfig {
    pub fn from_env() -> Result<Self, String> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    /// Key file and key id only (for `--public-key`).
    pub fn key_from_env() -> Result<(PathBuf, String), String> {
        let get = |key: &str| {
            std::env::var(key)
                .ok()
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        key_settings(&get)
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let bind: SocketAddr = get("PURGATORY_DIRECTOR_BIND")
            .unwrap_or_else(|| DEFAULT_BIND.into())
            .parse()
            .map_err(|_| "PURGATORY_DIRECTOR_BIND must be ip:port".to_string())?;
        if !bind.ip().is_loopback() {
            return Err(format!(
                "refusing to serve the Director on non-loopback address {bind}: the link has no TLS yet (ADR-0082)"
            ));
        }
        let (signing_key_file, key_id) = key_settings(&get)?;
        let service_token = get("PURGATORY_DIRECTOR_SERVICE_TOKEN")
            .ok_or("PURGATORY_DIRECTOR_SERVICE_TOKEN is required")?;
        purgatory_world_link::validate_service_token(&service_token)
            .map_err(|err| format!("PURGATORY_DIRECTOR_SERVICE_TOKEN: {err}"))?;
        Ok(Self {
            bind,
            signing_key_file,
            key_id,
            service_token,
        })
    }
}

fn key_settings(get: &impl Fn(&str) -> Option<String>) -> Result<(PathBuf, String), String> {
    let file = get("PURGATORY_DIRECTOR_SIGNING_KEY_FILE")
        .map(PathBuf::from)
        .ok_or(
            "PURGATORY_DIRECTOR_SIGNING_KEY_FILE is required (create one with --generate-key)",
        )?;
    let key_id = get("PURGATORY_DIRECTOR_KEY_ID").unwrap_or_else(|| DEFAULT_KEY_ID.into());
    if !purgatory_auth_token::is_valid_key_id(&key_id) {
        return Err("PURGATORY_DIRECTOR_KEY_ID must be 1-32 chars of a-z, 0-9 or -".into());
    }
    Ok((file, key_id))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef";

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |key| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
    }

    #[test]
    fn config_needs_a_key_a_token_and_a_loopback_bind() {
        let ok = DirectorConfig::from_vars(vars(&[
            ("PURGATORY_DIRECTOR_SIGNING_KEY_FILE", "/k.pem"),
            ("PURGATORY_DIRECTOR_SERVICE_TOKEN", TOKEN),
        ]))
        .unwrap();
        assert_eq!(ok.bind.to_string(), DEFAULT_BIND);
        assert_eq!(ok.key_id, DEFAULT_KEY_ID);
        assert!(!format!("{ok:?}").contains(TOKEN));
        for bad in [
            vec![("PURGATORY_DIRECTOR_SERVICE_TOKEN", TOKEN)],
            vec![("PURGATORY_DIRECTOR_SIGNING_KEY_FILE", "/k.pem")],
            vec![
                ("PURGATORY_DIRECTOR_SIGNING_KEY_FILE", "/k.pem"),
                ("PURGATORY_DIRECTOR_SERVICE_TOKEN", "short"),
            ],
            vec![
                ("PURGATORY_DIRECTOR_SIGNING_KEY_FILE", "/k.pem"),
                ("PURGATORY_DIRECTOR_SERVICE_TOKEN", TOKEN),
                ("PURGATORY_DIRECTOR_BIND", "0.0.0.0:7790"),
            ],
            vec![
                ("PURGATORY_DIRECTOR_SIGNING_KEY_FILE", "/k.pem"),
                ("PURGATORY_DIRECTOR_SERVICE_TOKEN", TOKEN),
                ("PURGATORY_DIRECTOR_KEY_ID", "Bad Kid"),
            ],
        ] {
            assert!(DirectorConfig::from_vars(vars(&bad)).is_err(), "{bad:?}");
        }
    }
}

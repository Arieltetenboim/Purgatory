//! Environment configuration of the account service.
//!
//! | Variable | Meaning |
//! |---|---|
//! | `PURGATORY_AUTH_BIND` | `ip:port`, default `127.0.0.1:7780` |
//! | `PURGATORY_AUTH_TLS_CERT_FILE`, `PURGATORY_AUTH_TLS_KEY_FILE` | PEM chain and key; HTTPS when both are set |
//! | `PURGATORY_AUTH_SIGNING_KEY_FILE` | Ed25519 PKCS#8 PEM (from `--generate-key`), required |
//! | `PURGATORY_AUTH_KEY_ID` | key id put in tokens, default `k1` |
//! | `PURGATORY_AUTH_CHANNELS` | `name@host:port/server_name;...`, default one local channel |
//! | `PURGATORY_AUTH_DIRECTOR_URL` | World Director (`http://` loopback); its live list, least loaded first, replaces the configured one while it answers |
//! | `PURGATORY_DATABASE_URL` and friends | the deployment database, as for the game server |
//!
//! Plain HTTP is refused unless the bind address is loopback.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

use crate::api::ChannelInfo;

pub const DEFAULT_BIND: &str = "127.0.0.1:7780";
pub const DEFAULT_KEY_ID: &str = "k1";

#[derive(Clone, Debug)]
pub struct AuthConfig {
    pub bind: SocketAddr,
    pub tls: Option<(PathBuf, PathBuf)>,
    pub signing_key_file: PathBuf,
    pub key_id: String,
    pub channels: Vec<ChannelInfo>,
    /// World Director whose live channel list replaces `channels` while it
    /// answers (ADR-0082).
    pub director_url: Option<String>,
}

impl AuthConfig {
    pub fn from_env() -> Result<Self, String> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    pub fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        let bind: SocketAddr = get("PURGATORY_AUTH_BIND")
            .unwrap_or_else(|| DEFAULT_BIND.into())
            .parse()
            .map_err(|_| "PURGATORY_AUTH_BIND must be ip:port".to_string())?;
        let tls = match (
            get("PURGATORY_AUTH_TLS_CERT_FILE"),
            get("PURGATORY_AUTH_TLS_KEY_FILE"),
        ) {
            (Some(cert), Some(key)) => Some((PathBuf::from(cert), PathBuf::from(key))),
            (None, None) => None,
            _ => {
                return Err(
                    "set both PURGATORY_AUTH_TLS_CERT_FILE and PURGATORY_AUTH_TLS_KEY_FILE".into(),
                );
            }
        };
        if tls.is_none() && !bind.ip().is_loopback() {
            return Err(format!(
                "refusing plain HTTP on non-loopback address {bind}; set PURGATORY_AUTH_TLS_CERT_FILE and PURGATORY_AUTH_TLS_KEY_FILE"
            ));
        }
        let signing_key_file = get("PURGATORY_AUTH_SIGNING_KEY_FILE")
            .map(PathBuf::from)
            .ok_or(
                "PURGATORY_AUTH_SIGNING_KEY_FILE is required (create one with --generate-key)",
            )?;
        let key_id = get("PURGATORY_AUTH_KEY_ID").unwrap_or_else(|| DEFAULT_KEY_ID.into());
        if !purgatory_auth_token::is_valid_key_id(&key_id) {
            return Err("PURGATORY_AUTH_KEY_ID must be 1-32 chars of a-z, 0-9 or -".into());
        }
        let channels = match get("PURGATORY_AUTH_CHANNELS") {
            Some(list) => parse_channels(&list)?,
            None => vec![ChannelInfo::fixed(
                1,
                "Channel 1",
                "127.0.0.1:5001",
                "localhost",
            )],
        };
        let director_url = get("PURGATORY_AUTH_DIRECTOR_URL");
        if let Some(url) = &director_url {
            purgatory_world_link::DirectorClient::new(url, None)
                .map_err(|err| format!("PURGATORY_AUTH_DIRECTOR_URL: {err}"))?;
        }
        Ok(Self {
            bind,
            tls,
            signing_key_file,
            key_id,
            channels,
            director_url,
        })
    }
}

/// `name@host:port/server_name;...`. Ids are positions from 1.
pub fn parse_channels(list: &str) -> Result<Vec<ChannelInfo>, String> {
    let mut channels = Vec::new();
    for (index, entry) in list
        .split(';')
        .map(str::trim)
        .filter(|e| !e.is_empty())
        .enumerate()
    {
        let bad = || {
            format!(
                "channel entry {} must be name@host:port/server_name",
                index + 1
            )
        };
        let (name, rest) = entry.split_once('@').ok_or_else(bad)?;
        let (address, server_name) = rest.split_once('/').ok_or_else(bad)?;
        let name = name.trim();
        let address = address.trim();
        let server_name = server_name.trim();
        let port_ok = address.rsplit_once(':').is_some_and(|(host, port)| {
            !host.is_empty() && port.parse::<u16>().is_ok_and(|p| p > 0)
        });
        if name.is_empty() || name.len() > 32 || !port_ok || server_name.is_empty() {
            return Err(bad());
        }
        channels.push(ChannelInfo::fixed(
            u32::try_from(index + 1).map_err(|_| "too many channels".to_string())?,
            name,
            address,
            server_name,
        ));
    }
    if channels.is_empty() {
        return Err("PURGATORY_AUTH_CHANNELS has no channels".into());
    }
    Ok(channels)
}

/// rustls server config from PEM files (TLS 1.3 and 1.2, ring provider).
pub fn load_tls(cert: &PathBuf, key: &PathBuf) -> Result<Arc<rustls::ServerConfig>, String> {
    let cert_pem = std::fs::read(cert).map_err(|err| format!("read {}: {err}", cert.display()))?;
    let key_pem = std::fs::read(key).map_err(|err| format!("read {}: {err}", key.display()))?;
    let chain: Vec<CertificateDer<'static>> = CertificateDer::pem_slice_iter(&cert_pem)
        .collect::<Result<_, _>>()
        .map_err(|err| format!("{}: {err}", cert.display()))?;
    if chain.is_empty() {
        return Err(format!("{} has no certificate", cert.display()));
    }
    let key = PrivateKeyDer::from_pem_slice(&key_pem)
        .map_err(|err| format!("{}: {err}", key.display()))?;
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|err| err.to_string())?
    .with_no_client_auth()
    .with_single_cert(chain, key)
    .map_err(|err| err.to_string())?;
    Ok(Arc::new(config))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect();
        move |key| map.get(key).cloned()
    }

    #[test]
    fn plain_http_is_loopback_only_and_a_signing_key_is_required() {
        let key = ("PURGATORY_AUTH_SIGNING_KEY_FILE", "/k.pem");
        let config = AuthConfig::from_vars(vars(&[key])).unwrap();
        assert_eq!(config.bind.to_string(), DEFAULT_BIND);
        assert!(config.tls.is_none());
        assert_eq!(config.channels.len(), 1);
        let public = AuthConfig::from_vars(vars(&[key, ("PURGATORY_AUTH_BIND", "0.0.0.0:7780")]));
        assert!(public.unwrap_err().contains("refusing plain HTTP"));
        let tls = AuthConfig::from_vars(vars(&[
            key,
            ("PURGATORY_AUTH_BIND", "0.0.0.0:7780"),
            ("PURGATORY_AUTH_TLS_CERT_FILE", "/c.pem"),
            ("PURGATORY_AUTH_TLS_KEY_FILE", "/k2.pem"),
        ]))
        .unwrap();
        assert!(tls.tls.is_some());
        let half = AuthConfig::from_vars(vars(&[key, ("PURGATORY_AUTH_TLS_CERT_FILE", "/c.pem")]));
        assert!(half.is_err());
        assert!(AuthConfig::from_vars(vars(&[])).is_err());
        assert!(AuthConfig::from_vars(vars(&[key, ("PURGATORY_AUTH_KEY_ID", "Bad Id")])).is_err());
        assert!(config.director_url.is_none());
        let director = AuthConfig::from_vars(vars(&[
            key,
            ("PURGATORY_AUTH_DIRECTOR_URL", "http://127.0.0.1:7790"),
        ]))
        .unwrap();
        assert_eq!(
            director.director_url.as_deref(),
            Some("http://127.0.0.1:7790")
        );
        assert!(
            AuthConfig::from_vars(vars(&[
                key,
                ("PURGATORY_AUTH_DIRECTOR_URL", "http://10.0.0.1:7790")
            ]))
            .is_err()
        );
    }

    #[test]
    fn channel_lists_parse_and_bad_entries_are_refused() {
        let channels = parse_channels(
            "Channel 1@play.example.com:5001/play.example.com; Two@10.0.0.2:5002/ch2.example.com",
        )
        .unwrap();
        assert_eq!(channels.len(), 2);
        assert_eq!(channels[1].id, 2);
        assert_eq!(channels[1].server_name, "ch2.example.com");
        for bad in [
            "",
            "noat",
            "n@host/sn",
            "n@host:0/sn",
            "n@host:5001/",
            "@h:1/s",
            "n@:1/s",
        ] {
            assert!(parse_channels(bad).is_err(), "{bad}");
        }
    }
}

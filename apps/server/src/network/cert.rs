//! Server certificates (ADR-0080).
//!
//! A deployment gives `PURGATORY_TLS_CERT_FILE` (PEM chain) and
//! `PURGATORY_TLS_KEY_FILE` (PEM key). Without them, only a build with the
//! `dev-tls` feature generates an in-memory self-signed certificate; a
//! shipping build refuses to start.

use std::path::PathBuf;

use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

/// Where the endpoint's certificate comes from.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum TlsSource {
    Files {
        cert: PathBuf,
        key: PathBuf,
    },
    /// In-memory self-signed `localhost` certificate (development only).
    #[cfg(any(test, feature = "dev-tls"))]
    DevSelfSigned,
}

impl TlsSource {
    pub(crate) fn from_env() -> Result<Self, String> {
        Self::from_vars(|key| std::env::var(key).ok())
    }

    pub(crate) fn from_vars(get: impl Fn(&str) -> Option<String>) -> Result<Self, String> {
        let get = |key: &str| {
            get(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        };
        match (
            get("PURGATORY_TLS_CERT_FILE"),
            get("PURGATORY_TLS_KEY_FILE"),
        ) {
            (Some(cert), Some(key)) => Ok(Self::Files {
                cert: cert.into(),
                key: key.into(),
            }),
            (None, None) => Self::without_files(),
            _ => Err("set both PURGATORY_TLS_CERT_FILE and PURGATORY_TLS_KEY_FILE".into()),
        }
    }

    #[cfg(any(test, feature = "dev-tls"))]
    fn without_files() -> Result<Self, String> {
        Ok(Self::DevSelfSigned)
    }

    #[cfg(not(any(test, feature = "dev-tls")))]
    fn without_files() -> Result<Self, String> {
        Err(
            "PURGATORY_TLS_CERT_FILE and PURGATORY_TLS_KEY_FILE are required (this build has no development certificate)"
                .into(),
        )
    }

    /// Load the certificate chain and key.
    pub(crate) fn load(
        &self,
    ) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), String> {
        match self {
            Self::Files { cert, key } => load_pem_files(cert, key),
            #[cfg(any(test, feature = "dev-tls"))]
            Self::DevSelfSigned => {
                let (cert, key) = generate_dev_only_self_signed()?;
                Ok((vec![cert], key))
            }
        }
    }
}

fn load_pem_files(
    cert: &PathBuf,
    key: &PathBuf,
) -> Result<(Vec<CertificateDer<'static>>, PrivateKeyDer<'static>), String> {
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
    Ok((chain, key))
}

/// Generate an in-memory self-signed cert for local QUIC.
///
/// Named `DevOnly` so this cannot be mistaken for a production trust path.
/// Compiled only with the `dev-tls` feature (and in tests). Private key
/// material is process-local memory only and is not written to disk.
#[cfg(any(test, feature = "dev-tls"))]
pub fn generate_dev_only_self_signed()
-> Result<(CertificateDer<'static>, PrivateKeyDer<'static>), String> {
    use rustls::pki_types::PrivatePkcs8KeyDer;
    eprintln!(
        "PURGATORY WARNING: using an in-memory self-signed development certificate; clients must skip verification (development builds only)"
    );
    let certified =
        rcgen::generate_simple_self_signed(vec!["localhost".into(), "127.0.0.1".into()])
            .map_err(|err| format!("dev-only cert: {err}"))?;
    let cert_der = CertificateDer::from(certified.cert.der().to_vec());
    let key_der =
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der()));
    Ok((cert_der, key_der))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_win_and_half_a_pair_is_refused() {
        let both = TlsSource::from_vars(|key| match key {
            "PURGATORY_TLS_CERT_FILE" => Some("/c.pem".into()),
            "PURGATORY_TLS_KEY_FILE" => Some("/k.pem".into()),
            _ => None,
        })
        .unwrap();
        assert!(matches!(both, TlsSource::Files { .. }));
        let half = TlsSource::from_vars(|key| {
            (key == "PURGATORY_TLS_CERT_FILE").then(|| "/c.pem".to_string())
        });
        assert!(half.is_err());
        // Test builds always have the development certificate.
        assert_eq!(TlsSource::from_vars(|_| None), Ok(TlsSource::DevSelfSigned));
    }

    #[test]
    fn pem_files_load_and_missing_or_empty_files_are_refused() {
        let certified = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let dir = std::env::temp_dir().join(format!("purgatory-server-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cert = dir.join("cert.pem");
        let key = dir.join("key.pem");
        let empty = dir.join("empty.pem");
        std::fs::write(&cert, certified.cert.pem()).unwrap();
        std::fs::write(&key, certified.key_pair.serialize_pem()).unwrap();
        std::fs::write(&empty, "").unwrap();
        let loaded = TlsSource::Files {
            cert: cert.clone(),
            key: key.clone(),
        }
        .load();
        assert!(loaded.is_ok());
        assert!(load_pem_files(&empty, &key).is_err());
        assert!(load_pem_files(&cert, &empty).is_err());
        assert!(load_pem_files(&dir.join("missing.pem"), &key).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

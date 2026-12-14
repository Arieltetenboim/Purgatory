//! Server certificate trust (ADR-0080).
//!
//! `PURGATORY_TLS_CA_FILE` names a PEM file of trust anchors (a private CA,
//! or the server's own pinned certificate). Every connection is verified
//! against it, including the server name. Without it, only a build with the
//! `dev-insecure-tls` feature may skip verification, and only toward a
//! loopback address; a shipping build refuses to connect.

use std::net::IpAddr;
use std::sync::Arc;

use rustls::RootCertStore;
use rustls::pki_types::pem::PemObject;

use rustls::pki_types::CertificateDer;
#[cfg(any(test, feature = "dev-insecure-tls"))]
use rustls::{
    DigitallySignedStruct, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    pki_types::{ServerName, UnixTime},
};

/// How this client decides whether to trust a server certificate.
#[derive(Clone)]
pub(crate) struct ServerTrust {
    roots: Option<Arc<RootCertStore>>,
}

/// Why no TLS configuration could be built for a target.
#[derive(Debug, Eq, PartialEq)]
pub(crate) enum TrustError {
    /// No trust anchors and this target may not skip verification.
    NotConfigured,
}

impl ServerTrust {
    /// Read `PURGATORY_TLS_CA_FILE` when set.
    pub(crate) fn from_env() -> Result<Self, String> {
        match std::env::var("PURGATORY_TLS_CA_FILE") {
            Ok(path) if !path.trim().is_empty() => Self::from_ca_file(path.trim()),
            _ => Ok(Self { roots: None }),
        }
    }

    pub(crate) fn from_ca_file(path: &str) -> Result<Self, String> {
        let pem = std::fs::read(path).map_err(|err| format!("read {path}: {err}"))?;
        let mut roots = RootCertStore::empty();
        for cert in CertificateDer::pem_slice_iter(&pem) {
            let cert = cert.map_err(|err| format!("{path}: {err}"))?;
            roots
                .add(cert)
                .map_err(|err| format!("{path}: trust anchor: {err}"))?;
        }
        if roots.is_empty() {
            return Err(format!("{path} has no certificate"));
        }
        Ok(Self {
            roots: Some(Arc::new(roots)),
        })
    }

    #[cfg(test)]
    pub(crate) fn none() -> Self {
        Self { roots: None }
    }

    #[cfg(test)]
    pub(crate) fn has_roots(&self) -> bool {
        self.roots.is_some()
    }

    /// A rustls client configuration for `target` (ALPN left to the caller).
    pub(crate) fn client_config(&self, target: IpAddr) -> Result<rustls::ClientConfig, TrustError> {
        if let Some(roots) = &self.roots {
            return Ok(rustls::ClientConfig::builder()
                .with_root_certificates(roots.clone())
                .with_no_client_auth());
        }
        insecure_loopback_config(target)
    }
}

#[cfg(any(test, feature = "dev-insecure-tls"))]
fn insecure_loopback_config(target: IpAddr) -> Result<rustls::ClientConfig, TrustError> {
    if !target.is_loopback() {
        return Err(TrustError::NotConfigured);
    }
    static WARNED: std::sync::Once = std::sync::Once::new();
    WARNED.call_once(|| {
        eprintln!(
            "PURGATORY WARNING: server certificate verification is skipped for loopback (dev-insecure-tls); set PURGATORY_TLS_CA_FILE to verify"
        );
    });
    Ok(rustls::ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(DevOnlySkipServerVerification::new())
        .with_no_client_auth())
}

#[cfg(not(any(test, feature = "dev-insecure-tls")))]
fn insecure_loopback_config(_target: IpAddr) -> Result<rustls::ClientConfig, TrustError> {
    Err(TrustError::NotConfigured)
}

/// Skips server certificate identity checks. **DEV ONLY.**
///
/// Production must verify a real certificate chain and server identity.
/// No production configuration flag maps to this verifier.
#[cfg(any(test, feature = "dev-insecure-tls"))]
#[derive(Debug)]
pub(crate) struct DevOnlySkipServerVerification(Arc<rustls::crypto::CryptoProvider>);

#[cfg(any(test, feature = "dev-insecure-tls"))]
impl DevOnlySkipServerVerification {
    pub(crate) fn new() -> Arc<Self> {
        Arc::new(Self(Arc::new(rustls::crypto::ring::default_provider())))
    }
}

#[cfg(any(test, feature = "dev-insecure-tls"))]
impl ServerCertVerifier for DevOnlySkipServerVerification {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_anchors_only_loopback_may_skip_verification() {
        let trust = ServerTrust::none();
        assert!(trust.client_config("127.0.0.1".parse().unwrap()).is_ok());
        assert!(trust.client_config("::1".parse().unwrap()).is_ok());
        assert_eq!(
            trust.client_config("203.0.113.7".parse().unwrap()).err(),
            Some(TrustError::NotConfigured)
        );
    }

    #[test]
    fn a_ca_file_must_hold_a_certificate() {
        let dir = std::env::temp_dir().join(format!("purgatory-client-ca-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let empty = dir.join("empty.pem");
        std::fs::write(&empty, "").unwrap();
        assert!(ServerTrust::from_ca_file(empty.to_str().unwrap()).is_err());
        assert!(ServerTrust::from_ca_file(dir.join("missing.pem").to_str().unwrap()).is_err());
        let cert = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let good = dir.join("ca.pem");
        std::fs::write(&good, cert.cert.pem()).unwrap();
        let trust = ServerTrust::from_ca_file(good.to_str().unwrap()).unwrap();
        assert!(trust.has_roots());
        assert!(trust.client_config("203.0.113.7".parse().unwrap()).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A QUIC handshake against a server holding `served`, trusting `pinned`.
    async fn handshake(
        served: &rcgen::CertifiedKey,
        pinned: &rcgen::CertifiedKey,
        name: &str,
    ) -> bool {
        use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
        let _ = rustls::crypto::ring::default_provider().install_default();
        let key = rustls::pki_types::PrivateKeyDer::Pkcs8(
            rustls::pki_types::PrivatePkcs8KeyDer::from(served.key_pair.serialize_der()),
        );
        let mut server_tls = rustls::ServerConfig::builder()
            .with_no_client_auth()
            .with_single_cert(vec![CertificateDer::from(served.cert.der().to_vec())], key)
            .unwrap();
        server_tls.alpn_protocols = vec![b"t".to_vec()];
        let server = quinn::Endpoint::server(
            quinn::ServerConfig::with_crypto(std::sync::Arc::new(
                QuicServerConfig::try_from(server_tls).unwrap(),
            )),
            "127.0.0.1:0".parse().unwrap(),
        )
        .unwrap();
        let addr = server.local_addr().unwrap();
        let accept = tokio::spawn(async move {
            if let Some(incoming) = server.accept().await {
                let _ = incoming.await;
            }
        });
        let dir = std::env::temp_dir().join(format!(
            "purgatory-client-pin-{}-{}",
            std::process::id(),
            addr.port()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let ca = dir.join("ca.pem");
        std::fs::write(&ca, pinned.cert.pem()).unwrap();
        let trust = ServerTrust::from_ca_file(ca.to_str().unwrap()).unwrap();
        let mut tls = trust.client_config(addr.ip()).unwrap();
        tls.alpn_protocols = vec![b"t".to_vec()];
        let mut client = quinn::Endpoint::client("127.0.0.1:0".parse().unwrap()).unwrap();
        client.set_default_client_config(quinn::ClientConfig::new(std::sync::Arc::new(
            QuicClientConfig::try_from(tls).unwrap(),
        )));
        let ok = match client.connect(addr, name) {
            Ok(connecting) => tokio::time::timeout(std::time::Duration::from_secs(5), connecting)
                .await
                .is_ok_and(|result| result.is_ok()),
            Err(_) => false,
        };
        accept.abort();
        let _ = std::fs::remove_dir_all(&dir);
        ok
    }

    #[tokio::test]
    async fn a_pinned_certificate_is_verified_by_key_and_name() {
        let served = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let other = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        assert!(
            handshake(&served, &served, "localhost").await,
            "pinned cert accepted"
        );
        assert!(
            !handshake(&served, &other, "localhost").await,
            "other key refused"
        );
        assert!(
            !handshake(&served, &served, "zone.example.com").await,
            "wrong name refused"
        );
    }
}

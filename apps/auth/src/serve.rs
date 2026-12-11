//! Connection handling: optional TLS, HTTP/1.1, timeouts and connection caps.
//!
//! Plain HTTP is allowed only on a loopback address ([`crate::config`]
//! refuses anything else). Every connection gets [`api::ClientIp`] from its
//! TCP peer address; no forwarding header is trusted.
//!
//! One client (an IPv4 address or an IPv6 /64) may hold at most
//! [`MAX_CONNECTIONS_PER_CLIENT`] of the [`MAX_CONNECTIONS`] slots, so a
//! single host with stalled connections cannot take them all. Headers must
//! arrive within [`HEADER_READ_TIMEOUT`], a body within
//! [`crate::api::BODY_READ_TIMEOUT`], and every connection ends after
//! [`CONNECTION_LIFETIME`].

use std::collections::HashMap;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::Router;
use axum::extract::Extension;
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;
use tokio_rustls::TlsAcceptor;

use crate::api::ClientIp;
use crate::limits::client_key;

/// Open connections at once. Further connections are closed on accept.
pub const MAX_CONNECTIONS: usize = 256;
/// Open connections from one client at once. Further ones are closed on
/// accept. A client signs in with two short requests, so this leaves room
/// for several players behind one address.
pub const MAX_CONNECTIONS_PER_CLIENT: usize = 8;
/// A TLS handshake must finish within this.
pub const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// Request headers must arrive within this (slowloris).
pub const HEADER_READ_TIMEOUT: Duration = Duration::from_secs(10);
/// A connection is closed after this long, whatever it is doing.
pub const CONNECTION_LIFETIME: Duration = Duration::from_secs(60);

/// Open connections per client key.
struct PeerSlots {
    open: Mutex<HashMap<IpAddr, usize>>,
    max_per_client: usize,
}

/// One open connection of a client; frees its slot when dropped.
struct PeerSlot {
    slots: Arc<PeerSlots>,
    key: IpAddr,
}

impl PeerSlots {
    fn new(max_per_client: usize) -> Arc<Self> {
        Arc::new(Self {
            open: Mutex::new(HashMap::new()),
            max_per_client,
        })
    }

    fn try_acquire(self: &Arc<Self>, ip: IpAddr) -> Option<PeerSlot> {
        let key = client_key(ip);
        let mut open = self.open.lock().unwrap_or_else(|err| err.into_inner());
        let count = open.entry(key).or_insert(0);
        if *count >= self.max_per_client {
            return None;
        }
        *count += 1;
        Some(PeerSlot {
            slots: Arc::clone(self),
            key,
        })
    }
}

impl Drop for PeerSlot {
    fn drop(&mut self) {
        let mut open = self
            .slots
            .open
            .lock()
            .unwrap_or_else(|err| err.into_inner());
        if let Some(count) = open.get_mut(&self.key) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                open.remove(&self.key);
            }
        }
    }
}

/// Accept and serve until `shutdown` resolves.
pub async fn serve(
    listener: TcpListener,
    app: Router,
    tls: Option<TlsAcceptor>,
    shutdown: impl Future<Output = ()>,
) {
    let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
    let peers = PeerSlots::new(MAX_CONNECTIONS_PER_CLIENT);
    tokio::pin!(shutdown);
    loop {
        let accepted = tokio::select! {
            () = &mut shutdown => break,
            accepted = listener.accept() => accepted,
        };
        let (stream, peer) = match accepted {
            Ok(pair) => pair,
            Err(err) => {
                tracing::warn!(target: "purgatory_auth", error = %err, "accept failed");
                tokio::time::sleep(Duration::from_millis(50)).await;
                continue;
            }
        };
        // The client's own cap first, so one host never takes global slots
        // beyond its share.
        let Some(peer_slot) = peers.try_acquire(peer.ip()) else {
            drop(stream);
            continue;
        };
        let Ok(permit) = Arc::clone(&slots).try_acquire_owned() else {
            drop(stream);
            continue;
        };
        let _ = stream.set_nodelay(true);
        let app = app.clone();
        let tls = tls.clone();
        tokio::spawn(async move {
            let _permit = permit;
            let _peer_slot = peer_slot;
            let Some(acceptor) = tls else {
                serve_connection(stream, peer, app).await;
                return;
            };
            // A failed or slow handshake just closes the socket.
            let handshake = tokio::time::timeout(TLS_HANDSHAKE_TIMEOUT, acceptor.accept(stream));
            if let Ok(Ok(stream)) = handshake.await {
                serve_connection(stream, peer, app).await;
            }
        });
    }
}

async fn serve_connection<S>(stream: S, peer: SocketAddr, app: Router)
where
    S: AsyncRead + AsyncWrite + Unpin + Send + 'static,
{
    let service = TowerToHyperService::new(app.layer(Extension(ClientIp(peer.ip()))));
    let connection = http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_READ_TIMEOUT)
        .max_buf_size(16 * 1024)
        .serve_connection(TokioIo::new(stream), service);
    let _ = tokio::time::timeout(CONNECTION_LIFETIME, connection).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpStream;

    fn echo_ip() -> Router {
        Router::new().route(
            "/ip",
            get(|Extension(ClientIp(ip)): Extension<ClientIp>| async move { ip.to_string() }),
        )
    }

    async fn start(app: Router) -> (SocketAddr, tokio::sync::oneshot::Sender<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(serve(listener, app, None, async move {
            let _ = stopped.await;
        }));
        (addr, stop)
    }

    #[tokio::test]
    async fn the_client_address_comes_from_the_socket_not_from_headers() {
        let (addr, _stop) = start(echo_ip()).await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /ip HTTP/1.1\r\nHost: x\r\nX-Forwarded-For: 203.0.113.9\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 200"), "{response}");
        assert!(response.ends_with("127.0.0.1"), "{response}");
    }

    // Real time: a paused clock with real sockets let the clock jump to the
    // client's timeout before the server had read the request and armed its
    // header timer (it failed about one run in three).
    #[tokio::test]
    async fn a_client_that_never_finishes_its_headers_is_disconnected() {
        let (addr, _stop) = start(echo_ip()).await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        stream
            .write_all(b"GET /ip HTTP/1.1\r\nHost: x\r\n")
            .await
            .unwrap();
        let started = tokio::time::Instant::now();
        let mut buf = Vec::new();
        let read = tokio::time::timeout(
            HEADER_READ_TIMEOUT + Duration::from_secs(5),
            stream.read_to_end(&mut buf),
        )
        .await;
        assert!(read.is_ok(), "the server closed the slow connection");
        assert!(
            started.elapsed() >= HEADER_READ_TIMEOUT - Duration::from_secs(1),
            "closed by the header timeout, not before: {:?}",
            started.elapsed()
        );
    }

    #[test]
    fn each_client_has_its_own_connection_cap() {
        let peers = PeerSlots::new(2);
        let a: IpAddr = "203.0.113.1".parse().unwrap();
        let b: IpAddr = "203.0.113.2".parse().unwrap();
        let a_v6: IpAddr = "2001:db8::1".parse().unwrap();
        let a_v6_same_64: IpAddr = "2001:db8::ffff".parse().unwrap();
        let first = peers.try_acquire(a).unwrap();
        let _second = peers.try_acquire(a).unwrap();
        assert!(peers.try_acquire(a).is_none(), "a is at its cap");
        assert!(peers.try_acquire(b).is_some(), "b is not limited by a");
        let _v6 = peers.try_acquire(a_v6).unwrap();
        let _v6_again = peers.try_acquire(a_v6_same_64).unwrap();
        assert!(
            peers.try_acquire(a_v6_same_64).is_none(),
            "an IPv6 /64 shares one cap"
        );
        drop(first);
        assert!(
            peers.try_acquire(a).is_some(),
            "a closed slot is free again"
        );
    }

    #[tokio::test]
    async fn one_client_cannot_hold_more_than_its_share_of_connections() {
        let (addr, _stop) = start(echo_ip()).await;
        // Stalled connections: headers never finish.
        let mut stalled = Vec::new();
        for _ in 0..MAX_CONNECTIONS_PER_CLIENT {
            let mut stream = TcpStream::connect(addr).await.unwrap();
            stream.write_all(b"GET /ip HTTP/1.1\r\n").await.unwrap();
            stalled.push(stream);
        }
        // Let the server accept them all before the next one.
        tokio::time::sleep(Duration::from_millis(200)).await;
        let request = b"GET /ip HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n";
        let mut extra = TcpStream::connect(addr).await.unwrap();
        let _ = extra.write_all(request).await;
        let mut response = Vec::new();
        let read = tokio::time::timeout(Duration::from_secs(5), extra.read_to_end(&mut response))
            .await
            .expect("the extra connection is closed, not left waiting");
        assert!(
            read.is_err() || response.is_empty(),
            "over its cap the client is not served: {}",
            String::from_utf8_lossy(&response)
        );
        // Closing one stalled connection frees a slot for the next request.
        drop(stalled.pop());
        let mut served = false;
        for _ in 0..50 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            let mut stream = TcpStream::connect(addr).await.unwrap();
            let _ = stream.write_all(request).await;
            let mut response = Vec::new();
            let _ = tokio::time::timeout(Duration::from_secs(5), stream.read_to_end(&mut response))
                .await;
            if response.starts_with(b"HTTP/1.1 200") {
                served = true;
                break;
            }
        }
        assert!(served, "a freed slot serves the client again");
    }

    #[tokio::test]
    async fn oversized_headers_are_refused() {
        let (addr, _stop) = start(echo_ip()).await;
        let mut stream = TcpStream::connect(addr).await.unwrap();
        let big = format!(
            "GET /ip HTTP/1.1\r\nHost: x\r\nX-Pad: {}\r\n\r\n",
            "a".repeat(64 * 1024)
        );
        let _ = stream.write_all(big.as_bytes()).await;
        let mut response = Vec::new();
        let _ = stream.read_to_end(&mut response).await;
        let text = String::from_utf8_lossy(&response);
        assert!(!text.starts_with("HTTP/1.1 200"), "{text}");
    }

    #[tokio::test]
    async fn tls_serves_a_client_that_trusts_the_certificate_and_refuses_plain_http() {
        let certified = rcgen::generate_simple_self_signed(vec!["localhost".into()]).unwrap();
        let dir = std::env::temp_dir().join(format!("purgatory-auth-tls-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cert_path = dir.join("cert.pem");
        let key_path = dir.join("key.pem");
        std::fs::write(&cert_path, certified.cert.pem()).unwrap();
        std::fs::write(&key_path, certified.key_pair.serialize_pem()).unwrap();
        let server_config = crate::config::load_tls(&cert_path, &key_path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (_stop, stopped) = tokio::sync::oneshot::channel::<()>();
        tokio::spawn(serve(
            listener,
            echo_ip(),
            Some(TlsAcceptor::from(server_config)),
            async move {
                let _ = stopped.await;
            },
        ));

        let mut roots = rustls::RootCertStore::empty();
        roots.add(certified.cert.der().clone()).unwrap();
        let client_config = rustls::ClientConfig::builder_with_provider(Arc::new(
            rustls::crypto::ring::default_provider(),
        ))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_root_certificates(roots)
        .with_no_client_auth();
        let connector = tokio_rustls::TlsConnector::from(Arc::new(client_config));
        let tcp = TcpStream::connect(addr).await.unwrap();
        let name = rustls::pki_types::ServerName::try_from("localhost").unwrap();
        let mut tls = connector.connect(name, tcp).await.unwrap();
        tls.write_all(b"GET /ip HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        let _ = tls.read_to_end(&mut response).await;
        let text = String::from_utf8_lossy(&response);
        assert!(text.starts_with("HTTP/1.1 200"), "{text}");

        // Plain HTTP to the TLS port gets no HTTP answer.
        let mut plain = TcpStream::connect(addr).await.unwrap();
        plain
            .write_all(b"GET /ip HTTP/1.1\r\nHost: x\r\nConnection: close\r\n\r\n")
            .await
            .unwrap();
        let mut response = Vec::new();
        let _ = plain.read_to_end(&mut response).await;
        assert!(!String::from_utf8_lossy(&response).contains("HTTP/1.1 200"));
    }
}

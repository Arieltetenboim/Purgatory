//! Real `purgatory-lobby` process. Router tests are not a substitute.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port()
}

fn http(port: u16, method: &str, path: &str, body: Option<&str>) -> (u16, String) {
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let body = body.unwrap_or("");
    let request = format!(
        "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).unwrap();
    let mut response = String::new();
    let _ = stream.read_to_string(&mut response);
    let status = response
        .split_whitespace()
        .nth(1)
        .unwrap_or("0")
        .parse()
        .unwrap_or(0);
    let json = response
        .split_once("\r\n\r\n")
        .map(|(_, body)| body.to_string())
        .unwrap_or_default();
    (status, json)
}

fn wait_health(port: u16) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        if http(port, "GET", "/health", None).0 == 200 {
            return;
        }
        if Instant::now() > deadline {
            panic!("lobby did not become healthy on {port}");
        }
        thread::sleep(Duration::from_millis(50));
    }
}

fn spawn_lobby(port: u16, director: Option<&str>, shutdown: &std::path::Path) -> ChildGuard {
    let _ = std::fs::remove_file(shutdown);
    let mut command = Command::new(env!("CARGO_BIN_EXE_purgatory-lobby"));
    command
        .env("PURGATORY_LOBBY_BIND", format!("127.0.0.1:{port}"))
        .env("PURGATORY_LOBBY_PUBLIC_ADDR", format!("127.0.0.1:{port}"))
        .env("PURGATORY_LOBBY_SESSION_CAP", "2")
        .env("PURGATORY_SHUTDOWN_FILE", shutdown)
        .env_remove("PURGATORY_AUTH_PUBLIC_KEYS")
        .env_remove("PURGATORY_DEPLOYMENT_ID")
        .env_remove("PURGATORY_DIRECTOR_SERVICE_TOKEN")
        // Do not discover config/local/database.env. That file is the owner's
        // database. A closed port makes character storage unavailable.
        .env(
            "PURGATORY_DATABASE_URL",
            "postgres://127.0.0.1:1/purgatory_lobby_absent",
        )
        .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
        .env_remove("PURGATORY_DATABASE_ADMIN_URL")
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(url) = director {
        command.env("PURGATORY_DIRECTOR_URL", url);
    } else {
        command.env_remove("PURGATORY_DIRECTOR_URL");
    }
    ChildGuard(command.spawn().expect("spawn lobby"))
}

#[test]
fn lobby_process_refuses_a_session_without_storage_and_restarts() {
    let dir = std::env::temp_dir().join(format!("purgatory-lobby-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let shutdown = dir.join("shutdown");
    let port = free_port();
    let mut child = spawn_lobby(port, None, &shutdown);
    wait_health(port);
    assert_eq!(http(port, "GET", "/ready", None).0, 200);

    let (status, first) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.one"}"#),
    );
    assert_eq!(status, 503, "{first}");
    assert!(first.contains("storage_unavailable"), "{first}");
    assert!(!first.contains("session_id"), "{first}");
    let (status, second) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.one"}"#),
    );
    assert_eq!(status, 503, "{second}");
    assert_eq!(http(port, "GET", "/ready", None).0, 200);

    std::fs::write(&shutdown, b"stop").unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while child.0.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            panic!("lobby did not exit after the shutdown file");
        }
        thread::sleep(Duration::from_millis(50));
    }

    let port = free_port();
    let _restarted = spawn_lobby(port, None, &shutdown);
    wait_health(port);
    assert_eq!(http(port, "GET", "/ready", None).0, 200);
    let (status, opened) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.one"}"#),
    );
    assert_eq!(status, 503, "{opened}");
}

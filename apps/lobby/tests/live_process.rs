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

fn serve_json(body: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for _ in 0..4 {
            let Ok((mut sock, _)) = listener.accept() else {
                break;
            };
            let _ = sock.set_read_timeout(Some(Duration::from_secs(2)));
            let mut buf = [0u8; 2048];
            let _ = sock.read(&mut buf);
            let header = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = sock.write_all(header.as_bytes());
            let _ = sock.write_all(body.as_bytes());
        }
    });
    port
}

#[test]
fn lobby_process_covers_two_sessions_directory_and_restart() {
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
    assert_eq!(status, 200, "{first}");
    let early_id = json_string(&first, "session_id");
    let early_generation = json_string(&first, "generation");
    let (status, roster) = http(
        port,
        "GET",
        &format!("/v1/sessions/{early_id}/roster?generation={early_generation}"),
        None,
    );
    assert_eq!(status, 503, "{roster}");
    assert!(roster.contains("storage_unavailable"), "{roster}");
    assert!(!roster.contains("\"characters\""), "{roster}");
    let (status, second) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.two"}"#),
    );
    assert_eq!(status, 200, "{second}");
    assert_ne!(first, second);
    let (status, full) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.three"}"#),
    );
    assert_eq!(status, 503, "{full}");

    let id = json_string(&first, "session_id");
    let generation = json_string(&first, "generation");
    let other = json_string(&second, "session_id");
    let (status, directory) = http(
        port,
        "GET",
        &format!("/v1/sessions/{id}/directory?generation={generation}"),
        None,
    );
    assert_eq!(status, 200, "{directory}");
    assert!(directory.contains("unavailable"), "{directory}");
    let (status, intent) = http(
        port,
        "POST",
        &format!("/v1/sessions/{id}/intent"),
        Some(&format!(r#"{{"generation":{generation},"channel":1}}"#)),
    );
    assert_eq!(status, 200, "{intent}");
    let (status, other_intent) = http(
        port,
        "POST",
        &format!("/v1/sessions/{other}/intent"),
        Some(r#"{"generation":1,"channel":2}"#),
    );
    assert_eq!(status, 200, "{other_intent}");
    let (status, stale) = http(
        port,
        "POST",
        &format!("/v1/sessions/{id}/intent"),
        Some(r#"{"generation":99,"channel":1}"#),
    );
    assert_eq!(status, 409, "{stale}");

    assert_eq!(
        http(
            port,
            "DELETE",
            &format!("/v1/sessions/{other}?generation=1"),
            None
        )
        .0,
        204
    );
    let (status, reopened) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.three"}"#),
    );
    assert_eq!(status, 200, "{reopened}");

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
    let (status, _) = http(
        port,
        "GET",
        &format!("/v1/sessions/{id}/directory?generation={generation}"),
        None,
    );
    assert_eq!(status, 404);

    let empty_port = serve_json(r#"{"channels":[]}"#);
    let port = free_port();
    let _empty = spawn_lobby(
        port,
        Some(&format!("http://127.0.0.1:{empty_port}")),
        &dir.join("shutdown-empty"),
    );
    wait_health(port);
    let (status, opened) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.one"}"#),
    );
    assert_eq!(status, 200, "{opened}");
    let (status, directory) = http(
        port,
        "GET",
        &format!(
            "/v1/sessions/{}/directory?generation=1",
            json_string(&opened, "session_id")
        ),
        None,
    );
    assert_eq!(status, 200, "{directory}");
    assert!(directory.contains("empty"), "{directory}");

    let full_body = r#"{"channels":[{"id":1,"name":"Channel 1","address":"127.0.0.1:5001","server_name":"channel-1","players":1,"capacity":1,"status":"full"}]}"#;
    let full_port = serve_json(full_body);
    let port = free_port();
    let _full = spawn_lobby(
        port,
        Some(&format!("http://127.0.0.1:{full_port}")),
        &dir.join("shutdown-full"),
    );
    wait_health(port);
    let (status, opened) = http(
        port,
        "POST",
        "/v1/sessions",
        Some(r#"{"kind":"dev","login":"dev.one"}"#),
    );
    assert_eq!(status, 200, "{opened}");
    let (status, directory) = http(
        port,
        "GET",
        &format!(
            "/v1/sessions/{}/directory?generation=1",
            json_string(&opened, "session_id")
        ),
        None,
    );
    assert_eq!(status, 200, "{directory}");
    assert!(directory.contains("\"full\""), "{directory}");
    assert!(directory.contains("\"players\":1"), "{directory}");
}

fn json_string(body: &str, key: &str) -> String {
    let needle = format!("\"{key}\":");
    let rest = body.split(&needle).nth(1).unwrap_or("");
    let rest = rest.trim_start();
    if let Some(stripped) = rest.strip_prefix('"') {
        stripped.split('"').next().unwrap_or("").to_string()
    } else {
        rest.split([',', '}']).next().unwrap_or("").to_string()
    }
}

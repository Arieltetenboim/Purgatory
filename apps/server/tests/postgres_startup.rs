//! Process-level startup of the real `purgatory-server` binary.
//!
//! `main` builds a Tokio runtime and then opens PostgreSQL. The synchronous
//! client must be opened on the persistence worker. These tests use a
//! disposable database and never target `Purgatory_dev`.

use std::io::Read;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purgatory_persistence::{PersistenceService, PostgresSettings, drop_test_schema};

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn postgres_12c_server_process_starts_after_postgres_opens_and_rejects_invalid_settings() {
    let url = std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap_or_default();
    assert!(
        !url.trim().is_empty(),
        "PURGATORY_TEST_DATABASE_URL is unset, so this PostgreSQL test was not executed"
    );
    assert!(
        !url.to_ascii_lowercase().contains("purgatory_dev"),
        "refusing a startup test aimed at Purgatory_dev"
    );
    // Prefer an alternate bind when 5001 is already held (owner development server).
    let bind_port = choose_bind_port();
    assert_udp_port_free(bind_port);
    let schema = format!(
        "p12a_proc_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis()
    );
    let settings = PostgresSettings::for_tests(url, schema).expect("disposable schema");
    PersistenceService::bootstrap_postgresql(&settings).expect("initialize disposable database");

    let mut child = server_command()
        .env("PURGATORY_DATABASE_URL", &settings.url)
        .env("PURGATORY_DATABASE_SCHEMA", &settings.schema)
        .env("PURGATORY_DEPLOYMENT_ID", &settings.deployment_id)
        .env("PURGATORY_BIND_PORT", bind_port.to_string())
        .env(
            "PURGATORY_METRICS_PORT",
            (bind_port.saturating_add(1)).to_string(),
        )
        .env_remove("PURGATORY_SHUTDOWN_FILE")
        .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
        .env_remove("PURGATORY_DATABASE_ADMIN_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("server process");
    let (stdout, stderr) = pipes(&mut child);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut saw_listening = false;
    while Instant::now() < deadline {
        let out = stdout.lock().expect("stdout").clone();
        if out.contains("network listening on")
            && out.contains("PURGATORY persist backend=postgresql")
        {
            saw_listening = true;
            let _ = child.kill();
            break;
        }
        if let Some(status) = child.try_wait().expect("try_wait") {
            let _ = drop_test_schema(&settings);
            panic!(
                "server exited before listening: {status}\nstdout:\n{out}\nstderr:\n{}",
                stderr.lock().expect("stderr")
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    if !saw_listening {
        let _ = child.kill();
    }
    let _ = child.wait();
    let out = stdout.lock().expect("stdout").clone();
    let err = stderr.lock().expect("stderr").clone();
    let _ = drop_test_schema(&settings);
    assert!(saw_listening, "timed out\nstdout:\n{out}\nstderr:\n{err}");
    assert!(
        !err.contains("Cannot start a runtime"),
        "synchronous postgres client panicked inside Tokio:\n{err}"
    );

    let mut invalid = server_command()
        .env(
            "PURGATORY_DATABASE_URL",
            "postgresql://purgatory_dev:invalid@127.0.0.1:1/purgatory_12a_test?sslmode=disable",
        )
        .env("PURGATORY_DATABASE_SCHEMA", "p12a_startup_invalid")
        .env("PURGATORY_DEPLOYMENT_ID", "p12a-startup-invalid")
        .env("PURGATORY_BIND_PORT", bind_port.to_string())
        .env(
            "PURGATORY_METRICS_PORT",
            (bind_port.saturating_add(1)).to_string(),
        )
        .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
        .env_remove("PURGATORY_DATABASE_ADMIN_URL")
        .env_remove("PURGATORY_SHUTDOWN_FILE")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("invalid server process");
    let (bad_out, bad_err) = pipes(&mut invalid);
    let invalid_deadline = Instant::now() + Duration::from_secs(20);
    let finished = loop {
        if let Some(status) = invalid.try_wait().expect("invalid startup wait") {
            break status;
        }
        if Instant::now() >= invalid_deadline {
            let _ = invalid.kill();
            let _ = invalid.wait();
            panic!(
                "invalid startup did not exit\nstdout:\n{}\nstderr:\n{}",
                bad_out.lock().expect("stdout"),
                bad_err.lock().expect("stderr")
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    let bad_stdout = bad_out.lock().expect("stdout").clone();
    let bad_stderr = bad_err.lock().expect("stderr").clone();
    assert!(
        !bad_stdout.contains("network listening"),
        "invalid settings reported listening\n{bad_stdout}\n{bad_stderr}"
    );
    assert!(
        !bad_stderr.contains("Cannot start a runtime"),
        "invalid settings panicked inside Tokio:\n{bad_stderr}"
    );
    assert!(
        bad_stderr.contains("persistence open"),
        "invalid settings did not report a persistence failure\n{bad_stdout}\n{bad_stderr}"
    );
    assert!(
        !finished.success(),
        "invalid settings exited successfully\n{bad_stdout}\n{bad_stderr}"
    );
}

/// C8 gap: process startup and character admission against a restored dump.
/// Closes the C5 skip that left UDP 5001 held by the owner development server.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn postgres_12c_c8_server_starts_against_restored_database_and_admits() {
    let base_url = std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap_or_default();
    assert!(
        !base_url.trim().is_empty(),
        "PURGATORY_TEST_DATABASE_URL is unset, so this PostgreSQL test was not executed"
    );
    assert!(
        !base_url.to_ascii_lowercase().contains("purgatory_dev"),
        "refusing a restore startup test aimed at Purgatory_dev"
    );
    let bind_port = choose_bind_port();
    assert_udp_port_free(bind_port);
    let stamp = format!(
        "{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis()
    );
    let src_schema = format!("p12a_c8s_{stamp}");
    let rst_schema = format!("p12a_c8r_{stamp}");
    // Keep deployment id distinct from the schema name so a schema rename in the
    // logical dump does not rewrite the recorded deployment identity.
    let deployment_id = format!("p12a-c8-{stamp}");
    let src = PostgresSettings::for_tests(base_url.clone(), src_schema.clone())
        .expect("source disposable schema")
        .with_deployment_id(deployment_id.clone())
        .expect("deployment id");
    PersistenceService::bootstrap_postgresql(&src).expect("bootstrap source");
    let character_id = {
        let mut service = PersistenceService::open_postgresql(&src).expect("open source");
        let login = purgatory_common::DevLogin::parse("c8.restore").expect("login");
        assert!(service.provision_dev_user(&login).expect("provision"));
        let created = service
            .create_character(&login, "C8Restore")
            .expect("create character");
        created.character_id
    };

    let dump_dir = std::env::temp_dir().join(format!("purgatory_c8_{stamp}"));
    std::fs::create_dir_all(&dump_dir).expect("dump dir");
    let dump_sql = dump_dir.join("schema.sql");
    let dump_status = Command::new("pg_dump")
        .args([
            "--dbname",
            &src.url,
            "--schema",
            &src_schema,
            "--no-owner",
            "--no-privileges",
            "--file",
        ])
        .arg(&dump_sql)
        .status()
        .expect("spawn pg_dump");
    assert!(dump_status.success(), "pg_dump failed: {dump_status}");

    let mut sql = std::fs::read_to_string(&dump_sql).expect("read dump");
    // Rename the schema in the logical dump so restore lands in a fresh schema.
    sql = sql.replace(&src_schema, &rst_schema);
    let rewritten = dump_dir.join("schema_restored.sql");
    std::fs::write(&rewritten, &sql).expect("write rewritten dump");
    let restore_status = Command::new("psql")
        .args(["--dbname", &base_url, "--file"])
        .arg(&rewritten)
        .status()
        .expect("spawn psql restore");
    assert!(
        restore_status.success(),
        "psql restore failed: {restore_status}"
    );
    let _ = drop_test_schema(&src);

    // Schema was renamed in the dump; deployment identity stays unchanged.
    let restored = PostgresSettings::for_tests(base_url, rst_schema)
        .expect("restored disposable schema")
        .with_deployment_id(deployment_id)
        .expect("keep source deployment id");

    let mut child = server_command()
        .env("PURGATORY_DATABASE_URL", &restored.url)
        .env("PURGATORY_DATABASE_SCHEMA", &restored.schema)
        .env("PURGATORY_DEPLOYMENT_ID", &restored.deployment_id)
        .env("PURGATORY_BIND_PORT", bind_port.to_string())
        .env(
            "PURGATORY_METRICS_PORT",
            (bind_port.saturating_add(1)).to_string(),
        )
        .env_remove("PURGATORY_SHUTDOWN_FILE")
        .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
        .env_remove("PURGATORY_DATABASE_ADMIN_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("server against restored database");
    let (stdout, stderr) = pipes(&mut child);
    let deadline = Instant::now() + Duration::from_secs(30);
    let mut saw_listening = false;
    while Instant::now() < deadline {
        let out = stdout.lock().expect("stdout").clone();
        if out.contains("network listening on")
            && out.contains("PURGATORY persist backend=postgresql")
        {
            saw_listening = true;
            break;
        }
        if let Some(status) = child.try_wait().expect("try_wait") {
            let _ = drop_test_schema(&restored);
            let _ = std::fs::remove_dir_all(&dump_dir);
            panic!(
                "restored-db server exited before listening: {status}\nstdout:\n{out}\nstderr:\n{}",
                stderr.lock().expect("stderr")
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        saw_listening,
        "restored-db server timed out\nstdout:\n{}\nstderr:\n{}",
        stdout.lock().expect("stdout"),
        stderr.lock().expect("stderr")
    );

    let login = purgatory_common::DevLogin::parse("c8.restore").expect("login");
    let mut service = PersistenceService::open_postgresql(&restored).expect("open restored");
    match service.admit(&login, character_id).expect("admit") {
        purgatory_persistence::SessionAdmission::Granted { restore, .. } => {
            assert_eq!(restore.character.character_id, character_id);
            let roster = service.roster(&login).expect("roster");
            assert!(
                roster
                    .iter()
                    .any(|entry| entry.character_id == character_id),
                "restored roster must still list the character: {roster:?}"
            );
        }
        other => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = drop_test_schema(&restored);
            let _ = std::fs::remove_dir_all(&dump_dir);
            panic!("expected granted admission after restore, got {other:?}");
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    let _ = drop_test_schema(&restored);
    let _ = std::fs::remove_dir_all(&dump_dir);
}

fn server_command() -> Command {
    // Integration tests may live under target/.../build/.../out; do not walk
    // from current_exe(). Cargo provides the built binary path directly.
    Command::new(env!("CARGO_BIN_EXE_purgatory-server"))
}

fn choose_bind_port() -> u16 {
    if let Ok(raw) = std::env::var("PURGATORY_BIND_PORT")
        && let Ok(port) = raw.parse::<u16>()
        && port > 0
        && udp_port_free(port)
    {
        return port;
    }
    for port in [5001u16, 5003, 5011, 5101] {
        if udp_port_free(port) {
            return port;
        }
    }
    panic!("no supported alternate UDP bind port is free (tried 5001/5003/5011/5101)");
}

fn udp_port_free(port: u16) -> bool {
    std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, port)).is_ok()
}

fn assert_udp_port_free(port: u16) {
    if !udp_port_free(port) {
        panic!("UDP port {port} must be free for the server process");
    }
}

fn pipes(child: &mut std::process::Child) -> (Arc<Mutex<String>>, Arc<Mutex<String>>) {
    let stdout = Arc::new(Mutex::new(String::new()));
    let stderr = Arc::new(Mutex::new(String::new()));
    pump(child.stdout.take().expect("stdout"), stdout.clone());
    pump(child.stderr.take().expect("stderr"), stderr.clone());
    (stdout, stderr)
}

/// Initializes one disposable schema for `scripts/channel_soak.sh`.
/// The schema must start with `p12a_`. `Purgatory_dev` is refused.
#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn bootstrap_disposable_schema_for_channel_soak() {
    let url = std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap_or_default();
    assert!(
        !url.trim().is_empty(),
        "PURGATORY_TEST_DATABASE_URL is unset"
    );
    assert!(
        !url.to_ascii_lowercase().contains("purgatory_dev"),
        "refusing a bootstrap aimed at Purgatory_dev"
    );
    let schema =
        std::env::var("PURGATORY_DATABASE_SCHEMA").unwrap_or_else(|_| "p12a_h1_soak".to_string());
    let settings = PostgresSettings::for_tests(url, schema).expect("disposable schema");
    if let Err(err) = PersistenceService::bootstrap_postgresql(&settings) {
        assert!(err.to_string().contains("already bootstrapped"), "{err}");
    }
}

fn pump(mut pipe: impl Read + Send + 'static, sink: Arc<Mutex<String>>) {
    std::thread::spawn(move || {
        let mut buf = [0u8; 512];
        loop {
            match pipe.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => sink
                    .lock()
                    .expect("pipe")
                    .push_str(&String::from_utf8_lossy(&buf[..n])),
            }
        }
    });
}

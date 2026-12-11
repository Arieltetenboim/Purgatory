//! Phase 12 C8 live-process evidence against disposable PostgreSQL.
//! Uses alternate bind/metrics ports so the owner development server can stay up.

use std::io::Read;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use purgatory_common::DevLogin;
use purgatory_persistence::{PersistenceService, PostgresSettings, drop_test_schema};

#[test]
#[ignore = "requires PURGATORY_TEST_DATABASE_URL and does not use Purgatory_dev"]
fn postgres_12c_c8_live_two_clients_workload_and_reconnect_timing() {
    let url = std::env::var("PURGATORY_TEST_DATABASE_URL").unwrap_or_default();
    assert!(
        !url.trim().is_empty(),
        "PURGATORY_TEST_DATABASE_URL is unset, so this PostgreSQL test was not executed"
    );
    assert!(
        !url.to_ascii_lowercase().contains("purgatory_dev"),
        "refusing a live evidence test aimed at Purgatory_dev"
    );
    let bind_port = choose_bind_port();
    assert_udp_port_free(bind_port);
    let metrics_port = bind_port.saturating_add(1);
    let stamp = format!(
        "{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_millis()
    );
    let schema = format!("p12a_c8l_{stamp}");
    let deployment_id = format!("p12a-c8-live-{stamp}");
    let settings = PostgresSettings::for_tests(url, schema)
        .expect("disposable schema")
        .with_deployment_id(deployment_id)
        .expect("deployment id");
    PersistenceService::bootstrap_postgresql(&settings).expect("bootstrap");
    // Load harness logins are `r{run_id}.{idx:04}` (see bot_dev_login).
    const RUN_ID: &str = "c8live01";
    {
        let mut service = PersistenceService::open_postgresql(&settings).expect("open");
        for index in 0..8 {
            let login = format!("r{RUN_ID}.{index:04}");
            let parsed = DevLogin::parse(&login).expect("bot login");
            assert!(
                service.provision_dev_user(&parsed).expect("provision bot"),
                "expected new allowlist row for {login}"
            );
        }
    }

    let mut child = server_command()
        .env("PURGATORY_DATABASE_URL", &settings.url)
        .env("PURGATORY_DATABASE_SCHEMA", &settings.schema)
        .env("PURGATORY_DEPLOYMENT_ID", &settings.deployment_id)
        .env("PURGATORY_BIND_PORT", bind_port.to_string())
        .env("PURGATORY_METRICS_PORT", metrics_port.to_string())
        .env("PURGATORY_ADMISSION_CAP", "8")
        .env_remove("PURGATORY_SHUTDOWN_FILE")
        .env_remove("PURGATORY_DATABASE_MIGRATION_URL")
        .env_remove("PURGATORY_DATABASE_ADMIN_URL")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("live evidence server");
    let (stdout, stderr) = pipes(&mut child);
    wait_until_listening(&mut child, &stdout, &stderr, Duration::from_secs(30));

    let load = load_command();
    let server = format!("127.0.0.1:{bind_port}");
    let metrics = format!("127.0.0.1:{metrics_port}");
    let artifact = std::env::temp_dir().join(format!("purgatory_c8_live_{stamp}"));
    let _ = std::fs::create_dir_all(&artifact);

    let probe = Command::new(&load)
        .args(["--probe", "--server", &server])
        .output()
        .expect("probe");
    assert!(
        probe.status.success(),
        "probe failed: {}\n{}",
        String::from_utf8_lossy(&probe.stdout),
        String::from_utf8_lossy(&probe.stderr)
    );
    println!(
        "C8_LIVE_PROBE {}",
        String::from_utf8_lossy(&probe.stdout).trim()
    );

    let load_cwd = artifact.join("load_cwd");
    let _ = std::fs::create_dir_all(&load_cwd);
    let two_client = Command::new(&load)
        .current_dir(&load_cwd)
        .args([
            "--server",
            &server,
            "--metrics",
            &metrics,
            "--count",
            "2",
            "--duration",
            "15s",
            "--timeout",
            "45s",
            "--profile",
            "walker",
            "--scenario",
            "load",
            "--run-id",
            RUN_ID,
            "--raw-persist",
        ])
        .output()
        .expect("two-client load");
    println!(
        "C8_LIVE_TWO_CLIENT status={} stdout=\n{}stderr=\n{}",
        two_client.status,
        String::from_utf8_lossy(&two_client.stdout),
        String::from_utf8_lossy(&two_client.stderr)
    );
    assert!(
        two_client.status.success(),
        "two-client live concurrent workload failed"
    );
    let two_out = String::from_utf8_lossy(&two_client.stdout);
    assert!(
        two_out.contains("2 / 2"),
        "expected both bots connected against the PostgreSQL-backed server"
    );

    let reconnect = Command::new(&load)
        .current_dir(&load_cwd)
        .args([
            "--server",
            &server,
            "--metrics",
            &metrics,
            "--preset",
            "churn",
            "--count",
            "4",
            "--duration",
            "20s",
            "--timeout",
            "45s",
            "--churn-interval",
            "2s",
            "--churn-fraction",
            "1.0",
            "--run-id",
            RUN_ID,
            "--raw-persist",
        ])
        .output()
        .expect("reconnect load");
    println!(
        "C8_LIVE_RECONNECT status={} stdout=\n{}stderr=\n{}",
        reconnect.status,
        String::from_utf8_lossy(&reconnect.stdout),
        String::from_utf8_lossy(&reconnect.stderr)
    );
    assert!(reconnect.status.success(), "reconnect workload failed");

    let summary = find_named(&load_cwd, "run_summary.json").expect("run_summary.json");
    let connection =
        find_named(&load_cwd, "harness_connection.json").expect("harness_connection.json");
    let summary_text = std::fs::read_to_string(&summary).expect("read summary");
    let connection_text = std::fs::read_to_string(&connection).expect("read connection");
    println!("C8_LIVE_SUMMARY_PATH {}", summary.display());
    println!("C8_LIVE_SUMMARY {summary_text}");
    println!("C8_LIVE_CONNECTION_PATH {}", connection.display());
    println!("C8_LIVE_CONNECTION {connection_text}");
    assert!(
        connection_text.contains("attempt_to_welcome_us"),
        "harness_connection must include reconnect attempt timing"
    );
    let welcome = extract_p50_us(&connection_text).expect("attempt_to_welcome p50");
    println!(
        "C8_LIVE_RECONNECT_P50_US={welcome} DASH_COOLDOWN_US=2000000 faster_than_dash={}",
        welcome < 2_000_000
    );
    assert!(
        welcome < 2_000_000,
        "fastest supported reconnect p50 ({welcome} µs) must be below the 2s Dash cooldown"
    );

    let _ = child.kill();
    let _ = child.wait();
    let _ = drop_test_schema(&settings);
    let _ = std::fs::remove_dir_all(&artifact);
}

fn find_named(root: &std::path::Path, file_name: &str) -> Option<PathBuf> {
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = std::fs::read_dir(&dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|name| name == file_name) {
                return Some(path);
            }
        }
    }
    None
}

fn extract_p50_us(connection_json: &str) -> Option<u64> {
    // harness_connection.json shape:
    // "attempt_to_welcome_us": { "p50": N, ... }
    let key = "\"attempt_to_welcome_us\"";
    let start = connection_json.find(key)?;
    let window = &connection_json[start..start.saturating_add(200).min(connection_json.len())];
    let p50_key = "\"p50\"";
    let p50_at = window.find(p50_key)?;
    let after = &window[p50_at + p50_key.len()..];
    let digits: String = after
        .chars()
        .skip_while(|c| !c.is_ascii_digit())
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

fn wait_until_listening(
    child: &mut std::process::Child,
    stdout: &Arc<Mutex<String>>,
    stderr: &Arc<Mutex<String>>,
    limit: Duration,
) {
    let deadline = Instant::now() + limit;
    while Instant::now() < deadline {
        let out = stdout.lock().expect("stdout").clone();
        if out.contains("network listening on")
            && out.contains("PURGATORY persist backend=postgresql")
        {
            return;
        }
        if let Some(status) = child.try_wait().expect("try_wait") {
            panic!(
                "live evidence server exited before listening: {status}\nstdout:\n{out}\nstderr:\n{}",
                stderr.lock().expect("stderr")
            );
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!(
        "live evidence server timed out\nstdout:\n{}\nstderr:\n{}",
        stdout.lock().expect("stdout"),
        stderr.lock().expect("stderr")
    );
}

fn server_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_purgatory-server"))
}

fn load_command() -> PathBuf {
    // Prefer the sibling target build used for C8 evidence when present.
    let candidates = [
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/c8-evidence/debug/purgatory-load.exe"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/debug/purgatory-load.exe"),
        PathBuf::from("target/c8-evidence/debug/purgatory-load.exe"),
        PathBuf::from("target/debug/purgatory-load.exe"),
    ];
    for path in candidates {
        if path.exists() {
            return path;
        }
    }
    panic!("purgatory-load.exe not found; build purgatory-bot-client first");
}

fn choose_bind_port() -> u16 {
    if let Ok(raw) = std::env::var("PURGATORY_BIND_PORT")
        && let Ok(port) = raw.parse::<u16>()
        && port > 0
        && udp_port_free(port)
    {
        return port;
    }
    for port in [5003u16, 5011, 5101, 5001] {
        if udp_port_free(port) {
            return port;
        }
    }
    panic!("no supported alternate UDP bind port is free");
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

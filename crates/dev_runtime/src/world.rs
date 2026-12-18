//! Multi-channel world owned by the existing Hub process backend.
//!
//! Port layout matches `scripts/start_world.sh` and the Director / channel
//! environment contracts: Director `127.0.0.1:7790`, channel n on
//! `5001 + 10*(n-1)`. That channel's metrics port is the game port plus one.
//! Its DEV admin listener is the game port plus two, so it never shares the
//! Director port. One server build is launched once per channel. A channel
//! is Ready only after Director registration, metrics, and a QUIC readiness
//! handshake against that channel's game port.
//! Secrets stay in `target/world` and are never written into Hub preferences.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backend::{ProcessBackend, ProcessIdentity, SpawnSpec};
use crate::config::{
    AUTH_PACKAGE, DIRECTOR_PACKAGE, LISTEN_HOST, LISTEN_PORT, LOAD_PACKAGE, LOBBY_PACKAGE,
    PROBE_RETRY, READY_TIMEOUT, SERVER_PACKAGE,
};
use crate::health::poll_metrics_at;
use crate::log_buffer::IncomingLog;
use crate::process::{ProcessLifetime, ServerState};

/// Director listen port (`apps/world_director` `DEFAULT_BIND`).
pub const DIRECTOR_PORT: u16 = 7790;
/// Account service listen port (`apps/auth` `DEFAULT_BIND`).
pub const AUTH_PORT: u16 = 7780;
/// Lobby listen port (`apps/lobby` `DEFAULT_BIND`).
pub const LOBBY_PORT: u16 = 7770;
const CHANNEL_STRIDE: u16 = 10;
const MIN_CHANNELS: u32 = 1;
const MAX_CHANNELS: u32 = 9;
const DEFAULT_CAPACITY: u32 = 200;
const MAX_CAPACITY: u32 = 512;
const STOP_WAIT: Duration = Duration::from_secs(12);
const ABORT_WAIT: Duration = Duration::from_secs(3);
/// Extra wait after a force-stop so an asynchronous `taskkill` can be observed.
const FORCE_STOP_GRACE: Duration = Duration::from_secs(2);
const LIST_INTERVAL: Duration = Duration::from_secs(1);
const STOP_RETRY: Duration = Duration::from_millis(500);
const CONFIG_FILE: &str = "world-launch.json";
const MANIFEST_FILE: &str = "world-services.json";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldLaunchConfig {
    /// Gameplay channels. One world always runs Auth, the Lobby, and the Director.
    #[serde(default = "default_channel_count")]
    pub channels: u32,
    #[serde(default = "default_capacity")]
    pub capacity: u32,
}

fn default_channel_count() -> u32 {
    MIN_CHANNELS
}

fn default_capacity() -> u32 {
    DEFAULT_CAPACITY
}

impl Default for WorldLaunchConfig {
    fn default() -> Self {
        Self {
            channels: default_channel_count(),
            capacity: default_capacity(),
        }
    }
}

impl WorldLaunchConfig {
    #[must_use]
    pub fn normalized(mut self) -> Self {
        self.channels = self.channels.clamp(MIN_CHANNELS, MAX_CHANNELS);
        self.capacity = self.capacity.clamp(1, MAX_CAPACITY);
        self
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorldServiceKey {
    Director,
    Lobby,
    Channel(u32),
    Auth,
}

impl WorldServiceKey {
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Director => "World Director".to_string(),
            Self::Lobby => "Lobby".to_string(),
            Self::Channel(id) => format!("Channel {id}"),
            Self::Auth => "Auth".to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorldServiceView {
    pub key: WorldServiceKey,
    pub label: String,
    pub state: ServerState,
    pub endpoint: String,
    pub population: Option<(u32, u32)>,
    /// Frontend sessions. Never a gameplay population.
    pub session_count: Option<u32>,
    pub pid: Option<u32>,
    pub detail: String,
    pub can_restart: bool,
    pub can_stop: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ListedChannel {
    pub id: u32,
    pub players: u32,
    pub capacity: u32,
    pub status: String,
}

#[derive(Clone, Debug)]
pub(crate) struct WorldLaunchContext {
    pub root: PathBuf,
    pub log_dir: PathBuf,
    pub server_exe: PathBuf,
    pub director_exe: PathBuf,
    pub lobby_exe: PathBuf,
    pub auth_exe: PathBuf,
    pub env: Vec<(String, String)>,
    pub auth_configured: bool,
    pub load_exe: PathBuf,
}

/// Loopback DEV admin plane for one Hub-started channel. The token is not
/// written to the world manifest or to Hub logs.
#[derive(Clone, Debug)]
pub struct DevAdminPlane {
    pub channel: u32,
    pub port: u16,
    pub token: purgatory_common::DevAdminToken,
    /// Increases every time this channel process is spawned. A restart or a
    /// new token is a new generation. Reattached processes stay at zero and
    /// are not published here.
    pub generation: u64,
}

struct ChannelProbe {
    channel: u32,
    pid: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Idle,
    Building,
    Boot,
    Verify {
        since: Instant,
    },
    Up,
    Stopping {
        deadline: Instant,
        force_unready: bool,
    },
    Failed,
}

#[derive(Clone, Debug)]
enum BootStep {
    Secrets,
    Director,
    WaitDirector { since: Instant },
    Lobby,
    Channels,
    Auth,
    Done,
}

struct Svc {
    key: WorldServiceKey,
    port: u16,
    metrics_port: Option<u16>,
    required: bool,
    pid: Option<u32>,
    identity: Option<ProcessIdentity>,
    state: ServerState,
    population: Option<(u32, u32)>,
    session_count: Option<u32>,
    detail: String,
    became_ready: bool,
    auto_restarted: bool,
    recovering_since: Option<Instant>,
    shutdown_requested: bool,
    stop_file_written: bool,
    stop_write_logged: bool,
    next_stop_retry: Option<Instant>,
    seen_exit: bool,
    registered: bool,
    log_offset: u64,
    log_name: &'static str,
    /// Set only for a channel this Hub spawned. Reattachment does not invent one.
    admin_token: Option<purgatory_common::DevAdminToken>,
    admin_port: Option<u16>,
    /// Spawn count for this channel. Not cleared when the process exits, so
    /// the next spawn cannot reuse a generation the Hub already sent.
    admin_generation: u64,
}

pub struct WorldRuntime {
    config: WorldLaunchConfig,
    phase: Phase,
    boot: Option<BootStep>,
    services: Vec<Svc>,
    logs: Vec<String>,
    failure: Option<String>,
    token: Option<String>,
    auth_public_keys: Option<String>,
    public_keys: Option<String>,
    /// Lobby admission key the Director trusts. The private key stays on the Lobby.
    lobby_public_keys: Option<String>,
    build_finished: bool,
    restart_after_stop: bool,
    pending_start: bool,
    restart_channel: Option<u32>,
    restart_lobby: bool,
    launch_aborted: bool,
    skip_port_check: bool,
    pub(crate) suppress_auth: bool,
    scripted_list: Option<Result<Vec<ListedChannel>, String>>,
    scripted_metrics: Option<bool>,
    /// Test shortcut. Production boots leave this false and wait for `purgatory-load --probe`.
    scripted_handshake: bool,
    handshake_ok: BTreeSet<u32>,
    probes: Vec<ChannelProbe>,
    probe_retry: BTreeMap<u32, Instant>,
    probe_missing_logged: bool,
    cached_list: Option<Result<Vec<ListedChannel>, String>>,
    next_list_at: Option<Instant>,
    metrics_channels: Vec<u32>,
    lobby_ready: bool,
    lobby_sessions: Option<u32>,
    lobby_storage: Option<String>,
    config_warning: Option<String>,
    /// Bumped on start/stop/abandon/channel restart so stale probes are ignored.
    status_generation: u64,
    status_slot: Option<std::sync::Arc<std::sync::Mutex<StatusSnapshot>>>,
    status_stop: Option<std::sync::Arc<std::sync::atomic::AtomicBool>>,
    infra_stop_armed: bool,
    /// A deadline force-stop was already issued; the next deadline is the last chance.
    stop_kill_armed: bool,
}

#[derive(Clone, Debug)]
struct StatusSnapshot {
    generation: u64,
    at: Instant,
    list: Option<Result<Vec<ListedChannel>, String>>,
    metrics_channels: Vec<u32>,
    lobby_ready: bool,
    lobby_sessions: Option<u32>,
    lobby_storage: Option<String>,
}

impl Default for WorldRuntime {
    fn default() -> Self {
        Self::from_config(WorldLaunchConfig::default(), None)
    }
}

impl WorldRuntime {
    pub(crate) fn load(log_dir: &Path) -> Self {
        let path = log_dir.join(CONFIG_FILE);
        if !path.is_file() {
            return Self::default();
        }
        match std::fs::read_to_string(&path) {
            Ok(text) => match serde_json::from_str::<WorldLaunchConfig>(&text) {
                Ok(config) => Self::from_config(config.normalized(), None),
                Err(err) => Self::from_config(
                    WorldLaunchConfig::default(),
                    Some(format!(
                        "Server Configuration file is invalid ({err}); using one channel"
                    )),
                ),
            },
            Err(err) => Self::from_config(
                WorldLaunchConfig::default(),
                Some(format!(
                    "Could not read Server Configuration ({err}); using one channel"
                )),
            ),
        }
    }

    fn from_config(config: WorldLaunchConfig, warning: Option<String>) -> Self {
        Self {
            config,
            phase: Phase::Idle,
            boot: None,
            services: Vec::new(),
            logs: Vec::new(),
            failure: None,
            token: None,
            auth_public_keys: None,
            public_keys: None,
            lobby_public_keys: None,
            build_finished: false,
            restart_after_stop: false,
            pending_start: false,
            restart_channel: None,
            restart_lobby: false,
            launch_aborted: false,
            skip_port_check: false,
            suppress_auth: false,
            scripted_list: None,
            scripted_metrics: None,
            scripted_handshake: false,
            handshake_ok: BTreeSet::new(),
            probes: Vec::new(),
            probe_retry: BTreeMap::new(),
            probe_missing_logged: false,
            cached_list: None,
            next_list_at: None,
            metrics_channels: Vec::new(),
            lobby_ready: false,
            lobby_sessions: None,
            lobby_storage: None,
            config_warning: warning,
            status_generation: 0,
            status_slot: None,
            status_stop: None,
            infra_stop_armed: false,
            stop_kill_armed: false,
        }
    }

    pub(crate) fn take_config_warning(&mut self) -> Option<String> {
        self.config_warning.take()
    }

    #[cfg(test)]
    pub(crate) fn install_test_material(&mut self, root: &std::path::Path) {
        let dir = root.join("target").join("world");
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(dir.join("director-ticket-key.pem"), b"test");
        let _ = std::fs::write(dir.join("auth-key.pem"), b"test");
        let _ = std::fs::write(dir.join("lobby-admission-key.pem"), b"test");
        self.public_keys = Some("d1 test-public-entry".into());
        self.lobby_public_keys = Some("l1 lobby-public".into());
        self.auth_public_keys = Some("k1 auth-public".into());
    }

    #[cfg(test)]
    pub(crate) fn install_test_probes(
        &mut self,
        list: Result<Vec<ListedChannel>, String>,
        metrics_ok: bool,
    ) {
        self.skip_port_check = true;
        self.suppress_auth = true;
        self.scripted_list = Some(list);
        self.scripted_metrics = Some(metrics_ok);
        self.scripted_handshake = true;
    }

    /// The next polls must spawn a real `--probe` before a channel can be Ready.
    #[cfg(test)]
    pub(crate) fn require_live_handshakes(&mut self) {
        self.scripted_handshake = false;
    }

    #[cfg(test)]
    fn install_cached_status_snapshot(
        &mut self,
        age: Duration,
        list: Result<Vec<ListedChannel>, String>,
        metrics: Vec<u32>,
    ) {
        self.scripted_list = None;
        self.scripted_metrics = None;
        self.status_generation = 7;
        let at = Instant::now().checked_sub(age).unwrap_or_else(Instant::now);
        self.status_slot = Some(std::sync::Arc::new(std::sync::Mutex::new(StatusSnapshot {
            generation: 7,
            at,
            list: Some(list),
            metrics_channels: metrics,
            lobby_ready: false,
            lobby_sessions: None,
            lobby_storage: None,
        })));
        // Keep the stop flag clear so ensure_status_worker treats this slot as live
        // and does not replace the intentionally stale snapshot under test.
        self.status_stop = Some(std::sync::Arc::new(std::sync::atomic::AtomicBool::new(
            false,
        )));
    }

    #[must_use]
    pub fn config(&self) -> &WorldLaunchConfig {
        &self.config
    }

    #[must_use]
    pub(crate) fn drives(&self) -> bool {
        match self.phase {
            Phase::Idle => false,
            Phase::Failed => self.has_live(),
            _ => true,
        }
    }

    #[must_use]
    pub(crate) fn can_start(&self) -> bool {
        match self.phase {
            Phase::Idle => true,
            Phase::Failed => !self.has_live(),
            _ => false,
        }
    }

    #[must_use]
    pub(crate) fn can_stop(&self) -> bool {
        self.drives()
    }

    #[must_use]
    pub(crate) fn config_locked(&self) -> bool {
        !self.can_start()
    }

    #[must_use]
    pub(crate) fn wants_auth(&self, ctx: &WorldLaunchContext) -> bool {
        ctx.auth_configured && !self.suppress_auth
    }

    pub(crate) fn packages(&self, ctx: &WorldLaunchContext) -> Vec<&'static str> {
        let mut packages = vec![
            SERVER_PACKAGE,
            DIRECTOR_PACKAGE,
            LOBBY_PACKAGE,
            LOAD_PACKAGE,
        ];
        if self.wants_auth(ctx) {
            packages.push(AUTH_PACKAGE);
        }
        packages
    }

    pub(crate) fn secret_token(&self) -> Option<&str> {
        self.token.as_deref()
    }

    pub(crate) fn set_config(
        &mut self,
        config: WorldLaunchConfig,
        log_dir: &Path,
    ) -> Result<(), String> {
        if self.config_locked() {
            return Err("Stop the world before changing Server Configuration".into());
        }
        let config = config.normalized();
        let path = log_dir.join(CONFIG_FILE);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let text = serde_json::to_string_pretty(&config).map_err(|err| err.to_string())?;
        std::fs::write(&path, text).map_err(|err| err.to_string())?;
        self.config = config;
        Ok(())
    }

    pub(crate) fn note_built(&mut self) {
        self.build_finished = true;
    }

    pub(crate) fn mark_building(&mut self) {
        self.stop_status_worker();
        self.bump_status_generation();
        // A new run must establish readiness using its own processes.
        self.cached_list = None;
        self.next_list_at = None;
        self.metrics_channels.clear();
        self.lobby_ready = false;
        self.lobby_sessions = None;
        self.lobby_storage = None;
        self.auth_public_keys = None;
        self.phase = Phase::Building;
        self.failure = None;
        self.launch_aborted = false;
        self.pending_start = false;
        self.services.clear();
        self.handshake_ok.clear();
        self.probes.clear();
        self.probe_retry.clear();
        self.probe_missing_logged = false;
        self.boot = None;
        self.infra_stop_armed = false;
        self.stop_kill_armed = false;
    }

    pub(crate) fn fail_build(&mut self, reason: String) {
        self.phase = Phase::Failed;
        self.failure = Some(reason);
        self.build_finished = false;
    }

    pub(crate) fn begin_stop(&mut self, now: Instant, restart: bool) {
        self.restart_channel = None;
        self.restart_lobby = false;
        self.infra_stop_armed = false;
        self.stop_kill_armed = false;
        if restart {
            self.restart_after_stop = true;
        }
        if !self.drives() && !self.has_live() {
            if self.restart_after_stop {
                self.restart_after_stop = false;
                self.pending_start = true;
            }
            self.phase = Phase::Idle;
            return;
        }
        self.bump_status_generation();
        for svc in &mut self.services {
            if svc.pid.is_some() && !svc.seen_exit {
                svc.shutdown_requested = true;
            }
        }
        self.phase = Phase::Stopping {
            deadline: now + STOP_WAIT,
            force_unready: false,
        };
    }

    pub(crate) fn request_channel_restart(&mut self, id: u32) -> Result<(), String> {
        if !matches!(self.phase, Phase::Up) {
            return Err("Restart a channel only while the world is up".into());
        }
        let Some(index) = self
            .services
            .iter()
            .position(|svc| svc.key == WorldServiceKey::Channel(id))
        else {
            return Err(format!("Channel {id} is not part of this world"));
        };
        if self.services[index].shutdown_requested && !self.services[index].seen_exit {
            return Err(format!("Channel {id} is already stopping"));
        }
        self.bump_status_generation();
        self.restart_channel = Some(id);
        let svc = &mut self.services[index];
        if svc.pid.is_some() && !svc.seen_exit {
            svc.shutdown_requested = true;
            svc.stop_file_written = false;
            svc.stop_write_logged = false;
            svc.next_stop_retry = None;
            svc.state = ServerState::Stopping;
        }
        Ok(())
    }

    pub(crate) fn request_lobby_restart(&mut self) -> Result<(), String> {
        self.request_lobby_cycle(true)
    }

    pub(crate) fn request_lobby_stop(&mut self) -> Result<(), String> {
        self.request_lobby_cycle(false)
    }

    fn request_lobby_cycle(&mut self, restart: bool) -> Result<(), String> {
        if !matches!(self.phase, Phase::Up) {
            return Err("Change the Lobby only while the world is up".into());
        }
        let Some(index) = self
            .services
            .iter()
            .position(|svc| svc.key == WorldServiceKey::Lobby)
        else {
            return Err("Lobby is not part of this world".into());
        };
        if self.services[index].shutdown_requested && !self.services[index].seen_exit {
            return Err("Lobby is already stopping".into());
        }
        self.bump_status_generation();
        self.restart_lobby = restart;
        let svc = &mut self.services[index];
        if svc.pid.is_some() && !svc.seen_exit {
            svc.shutdown_requested = true;
            svc.stop_file_written = false;
            svc.stop_write_logged = false;
            svc.next_stop_retry = None;
            svc.state = ServerState::Stopping;
            svc.session_count = None;
        } else if restart {
            self.restart_lobby = false;
            return Err("Lobby is not running".into());
        }
        Ok(())
    }

    pub(crate) fn clear_detail(&mut self, key: WorldServiceKey) {
        if let Some(svc) = self.services.iter_mut().find(|svc| svc.key == key) {
            svc.detail.clear();
        }
        if matches!(key, WorldServiceKey::Director) && matches!(self.phase, Phase::Up) {
            self.failure = None;
        }
    }

    pub(crate) fn abandon(&mut self) {
        self.stop_status_worker();
        self.bump_status_generation();
        self.phase = Phase::Idle;
        self.boot = None;
        self.services.clear();
        self.failure = None;
        self.restart_after_stop = false;
        self.pending_start = false;
        self.restart_channel = None;
        self.restart_lobby = false;
        self.launch_aborted = false;
        self.build_finished = false;
        self.infra_stop_armed = false;
        self.stop_kill_armed = false;
        self.token = None;
        self.public_keys = None;
        self.handshake_ok.clear();
        self.probes.clear();
        self.probe_retry.clear();
    }

    pub(crate) fn take_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    pub(crate) fn take_pending_start(&mut self) -> bool {
        let start = self.pending_start;
        self.pending_start = false;
        start
    }

    #[must_use]
    pub(crate) fn failure_message(&self) -> Option<String> {
        if matches!(self.phase, Phase::Up) {
            return self
                .services
                .iter()
                .filter(|s| s.required && s.state != ServerState::Ready)
                .min_by_key(|s| (s.state != ServerState::Failed, s.detail.is_empty()))
                .map(|s| {
                    let reason = if s.detail.is_empty() {
                        s.state.as_str()
                    } else {
                        &s.detail
                    };
                    format!("{}: {reason}", s.key.label())
                })
                .or_else(|| self.failure.clone());
        }
        self.failure.clone()
    }

    #[must_use]
    pub fn aggregate_state(&self) -> ServerState {
        match self.phase {
            Phase::Idle => ServerState::Stopped,
            Phase::Building => ServerState::Building,
            Phase::Boot => ServerState::Starting,
            Phase::Verify { .. } => ServerState::Verifying,
            Phase::Stopping { .. } => ServerState::Stopping,
            Phase::Failed => ServerState::Failed,
            Phase::Up => aggregate_up(&self.services),
        }
    }

    #[must_use]
    pub fn views(&self) -> Vec<WorldServiceView> {
        if self.services.is_empty() {
            return planned_views(&self.config);
        }
        let can_restart_world = matches!(self.phase, Phase::Up);
        self.services
            .iter()
            .map(|svc| WorldServiceView {
                key: svc.key,
                label: svc.key.label(),
                state: svc.state,
                endpoint: svc.port.to_string(),
                population: svc.population,
                session_count: svc.session_count,
                pid: svc.pid,
                detail: svc.detail.clone(),
                can_restart: can_restart_world
                    && matches!(
                        svc.key,
                        WorldServiceKey::Channel(_) | WorldServiceKey::Lobby
                    )
                    && !svc.shutdown_requested
                    && matches!(
                        svc.state,
                        ServerState::Ready | ServerState::Degraded | ServerState::Failed
                    ),
                can_stop: can_restart_world
                    && matches!(svc.key, WorldServiceKey::Lobby)
                    && svc.pid.is_some()
                    && !svc.seen_exit
                    && !svc.shutdown_requested,
            })
            .collect()
    }

    /// Admin planes for channels this process spawned and that are still running.
    #[must_use]
    pub(crate) fn admin_planes(&self) -> Vec<DevAdminPlane> {
        self.services
            .iter()
            .filter_map(|svc| {
                let WorldServiceKey::Channel(channel) = svc.key else {
                    return None;
                };
                if svc.seen_exit || svc.pid.is_none() {
                    return None;
                }
                Some(DevAdminPlane {
                    channel,
                    port: svc.admin_port?,
                    token: svc.admin_token.clone()?,
                    generation: svc.admin_generation,
                })
            })
            .collect()
    }

    pub(crate) fn reattach<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) {
        let path = ctx.log_dir.join(MANIFEST_FILE);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(manifest) = serde_json::from_str::<Manifest>(&text) else {
            return;
        };
        let want_auth =
            self.wants_auth(ctx) || manifest.services.iter().any(|row| row.role == "auth");
        let mut services = planned_services(&self.config, want_auth);
        let mut any_owned = false;
        let mut diagnostics = Vec::new();
        for row in &manifest.services {
            let Some(key) = row.key() else {
                diagnostics.push(format!(
                    "Ignored manifest entry with unknown role '{}'",
                    row.role
                ));
                continue;
            };
            let Some(slot) = services.iter_mut().find(|svc| svc.key == key) else {
                diagnostics.push(format!(
                    "{} is in the manifest but not in the configured world; left alone",
                    key.label()
                ));
                continue;
            };
            match claim_manifest_row(backend, ctx, row) {
                Ok(Some(identity)) => {
                    slot.pid = Some(row.pid);
                    slot.port = row.port;
                    slot.identity = Some(identity);
                    slot.state = ServerState::Verifying;
                    any_owned = true;
                }
                Ok(None) => {
                    slot.state = ServerState::Failed;
                    slot.detail = "process is not running".into();
                }
                Err(reason) => {
                    slot.state = ServerState::Failed;
                    slot.detail = reason.clone();
                    diagnostics.push(format!("{}: {reason}", key.label()));
                }
            }
        }
        for svc in &mut services {
            if svc.pid.is_none()
                && svc.required
                && svc.detail.is_empty()
                && matches!(svc.state, ServerState::Stopped)
            {
                svc.state = ServerState::Failed;
                svc.detail = "missing from the managed world".into();
            }
        }
        if !any_owned && diagnostics.is_empty() {
            return;
        }
        self.services = services;
        self.phase = Phase::Verify {
            since: Instant::now(),
        };
        self.bump_status_generation();
        self.ensure_status_worker();
        for line in diagnostics {
            self.log(line);
        }
        self.log("Reattached managed world processes. A live process is not Ready.");
        let _ = self.ensure_material(backend, ctx, false);
    }

    pub(crate) fn poll<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        if self.build_finished && matches!(self.phase, Phase::Building) {
            self.build_finished = false;
            self.launch_aborted = false;
            self.failure = None;
            self.boot = Some(BootStep::Secrets);
            self.phase = Phase::Boot;
        }
        if matches!(self.phase, Phase::Boot) {
            self.poll_boot(now, backend, incoming, ctx);
        }
        if matches!(self.phase, Phase::Verify { .. }) {
            self.poll_verify(now, backend, incoming, ctx);
        }
        if matches!(self.phase, Phase::Up) {
            self.poll_up(now, backend, incoming, ctx);
        }
        if matches!(self.phase, Phase::Stopping { .. }) {
            self.poll_stop(now, backend, ctx);
        } else if matches!(self.phase, Phase::Failed) {
            self.mark_if_gone(backend, ctx);
        }
        self.write_manifest(ctx);
    }

    fn poll_boot<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        loop {
            let step = match self.boot.clone() {
                Some(step) => step,
                None => return,
            };
            match step {
                BootStep::Secrets => {
                    if let Err(err) = self.prepare_launch(backend, ctx) {
                        self.fail_launch(err, now);
                        return;
                    }
                    self.boot = Some(BootStep::Director);
                }
                BootStep::Director => {
                    if let Err(err) = self.spawn_director(backend, incoming, ctx) {
                        self.fail_launch(err, now);
                        return;
                    }
                    self.boot = Some(BootStep::WaitDirector { since: now });
                }
                BootStep::WaitDirector { since } => {
                    self.refresh_directory(now);
                    if self.cached_list.as_ref().is_some_and(|list| list.is_ok()) {
                        self.boot = Some(BootStep::Lobby);
                        continue;
                    }
                    if now.saturating_duration_since(since) > Duration::from_secs(15) {
                        self.fail_launch(
                            "World Director did not accept a channel list".into(),
                            now,
                        );
                    }
                    return;
                }
                BootStep::Lobby => {
                    if let Err(err) = self.spawn_lobby(backend, incoming, ctx) {
                        self.log(format!("Lobby did not start: {err}"));
                        if let Some(svc) = self
                            .services
                            .iter_mut()
                            .find(|svc| svc.key == WorldServiceKey::Lobby)
                        {
                            svc.state = ServerState::Failed;
                            svc.detail = err;
                        }
                    }
                    self.boot = Some(BootStep::Channels);
                }
                BootStep::Channels => {
                    if let Err(err) = self.spawn_channels(backend, incoming, ctx) {
                        self.fail_launch(err, now);
                        return;
                    }
                    self.boot = Some(if self.wants_auth(ctx) {
                        BootStep::Auth
                    } else {
                        BootStep::Done
                    });
                }
                BootStep::Auth => {
                    if let Err(err) = self.spawn_auth(backend, incoming, ctx) {
                        self.log(format!("Auth did not start: {err}"));
                        if let Some(svc) = self
                            .services
                            .iter_mut()
                            .find(|svc| svc.key == WorldServiceKey::Auth)
                        {
                            svc.state = ServerState::Failed;
                            svc.detail = err;
                        }
                    }
                    self.boot = Some(BootStep::Done);
                }
                BootStep::Done => {
                    self.boot = None;
                    self.phase = Phase::Verify { since: now };
                    self.log("World processes started. Waiting for Director registration, metrics, and the readiness handshake.");
                    return;
                }
            }
        }
    }

    fn poll_verify<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        let since = match self.phase {
            Phase::Verify { since } => since,
            _ => return,
        };
        self.ensure_status_worker();
        self.mark_if_gone(backend, ctx);
        self.refresh_directory(now);
        self.refresh_metrics(now);
        self.poll_handshakes(now, backend, incoming, ctx);
        self.apply_status();
        // Missing required slots stay Failed; a live Ready subset becomes Degraded Up.
        if self
            .services
            .iter()
            .filter(|svc| svc.required)
            .all(|svc| svc.state == ServerState::Ready)
        {
            self.phase = Phase::Up;
            self.failure = None;
            self.log("Multi-channel world is Ready.");
            return;
        }
        let any_ready = self
            .services
            .iter()
            .any(|svc| svc.required && svc.state == ServerState::Ready);
        let all_required_terminal = self.services.iter().filter(|svc| svc.required).all(|svc| {
            matches!(
                svc.state,
                ServerState::Ready | ServerState::Failed | ServerState::Stopped
            )
        });
        if any_ready && all_required_terminal {
            for svc in &mut self.services {
                if svc.required && svc.state != ServerState::Ready && svc.detail.is_empty() {
                    svc.state = ServerState::Failed;
                    svc.detail = "missing from the managed world".into();
                }
            }
            self.phase = Phase::Up;
            self.failure = Some("Part of the world is not ready".into());
            return;
        }
        if now.saturating_duration_since(since) < READY_TIMEOUT {
            return;
        }
        for svc in &mut self.services {
            if svc.required && svc.state != ServerState::Ready && !svc.seen_exit {
                svc.state = ServerState::Failed;
                if svc.detail.is_empty() {
                    svc.detail = "not ready before the timeout".to_string();
                }
            } else if svc.required && svc.pid.is_none() && svc.state != ServerState::Ready {
                svc.state = ServerState::Failed;
                if svc.detail.is_empty() {
                    svc.detail = "missing from the managed world".into();
                }
            }
        }
        let any_ready = self
            .services
            .iter()
            .any(|svc| svc.required && svc.state == ServerState::Ready);
        if any_ready {
            self.phase = Phase::Up;
            self.failure = Some("Part of the world is not ready".into());
        } else {
            self.failure = Some("Multi-channel world did not become ready".into());
            self.launch_aborted = true;
            self.stop_kill_armed = false;
            self.phase = Phase::Stopping {
                deadline: now + ABORT_WAIT,
                force_unready: true,
            };
        }
    }

    fn recover_services<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        for index in 0..self.services.len() {
            let svc = &mut self.services[index];
            if !svc.seen_exit
                || svc.shutdown_requested
                || !svc.became_ready
                || svc.auto_restarted
                || matches!(svc.key, WorldServiceKey::Channel(_))
            {
                continue;
            }
            let key = svc.key;
            svc.auto_restarted = true;
            self.log(format!(
                "{} exited unexpectedly. Restarting once.",
                key.label()
            ));
            self.bump_status_generation();
            let result = match key {
                WorldServiceKey::Director => {
                    self.cached_list = None;
                    self.spawn_director(backend, incoming, ctx)
                }
                WorldServiceKey::Lobby => {
                    self.lobby_ready = false;
                    self.spawn_lobby(backend, incoming, ctx)
                }
                WorldServiceKey::Auth => self.spawn_auth(backend, incoming, ctx),
                WorldServiceKey::Channel(_) => unreachable!(),
            };
            let svc = &mut self.services[index];
            match result {
                Ok(()) => svc.recovering_since = Some(now),
                Err(err) => {
                    svc.state = ServerState::Failed;
                    svc.detail = format!("restart failed: {err}");
                }
            }
        }
    }

    fn poll_up<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        self.arm_requested_stops(ctx, now, true);
        self.mark_if_gone(backend, ctx);
        self.refresh_directory(now);
        self.refresh_metrics(now);
        self.poll_handshakes(now, backend, incoming, ctx);
        self.apply_status();
        // Never verify a replacement with the snapshot from before its spawn.
        self.recover_services(now, backend, incoming, ctx);
        for svc in &mut self.services {
            if let Some(since) = svc.recovering_since {
                if svc.state == ServerState::Ready || svc.seen_exit {
                    svc.recovering_since = None;
                } else if now.saturating_duration_since(since) >= READY_TIMEOUT {
                    svc.state = ServerState::Failed;
                    svc.detail = "restart timed out".into();
                    svc.recovering_since = None;
                }
            }
        }
        if let Some(id) = self.restart_channel {
            let failed = self.services.iter().any(|svc| {
                svc.key == WorldServiceKey::Channel(id) && svc.state == ServerState::Failed
            });
            let gone = self.services.iter().any(|svc| {
                svc.key == WorldServiceKey::Channel(id) && (svc.seen_exit || svc.pid.is_none())
            });
            if failed {
                self.restart_channel = None;
                self.log(format!("Channel {id} did not shut down cleanly"));
            } else if gone {
                self.restart_channel = None;
                if let Err(err) = self.spawn_one_channel(id, backend, incoming, ctx) {
                    self.log(err.clone());
                    if let Some(svc) = self
                        .services
                        .iter_mut()
                        .find(|svc| svc.key == WorldServiceKey::Channel(id))
                    {
                        svc.state = ServerState::Failed;
                        svc.detail = err;
                    }
                }
            }
        }
        if self.restart_lobby {
            let failed = self
                .services
                .iter()
                .any(|svc| svc.key == WorldServiceKey::Lobby && svc.state == ServerState::Failed);
            let gone = self.services.iter().any(|svc| {
                svc.key == WorldServiceKey::Lobby && (svc.seen_exit || svc.pid.is_none())
            });
            if failed {
                self.restart_lobby = false;
                self.log("Lobby did not shut down cleanly");
            } else if gone {
                self.restart_lobby = false;
                if let Err(err) = self.spawn_lobby(backend, incoming, ctx) {
                    self.log(err.clone());
                    if let Some(svc) = self
                        .services
                        .iter_mut()
                        .find(|svc| svc.key == WorldServiceKey::Lobby)
                    {
                        svc.state = ServerState::Failed;
                        svc.detail = err;
                    }
                }
            }
        }
        let required_failed = self
            .services
            .iter()
            .filter(|svc| svc.required)
            .all(|svc| matches!(svc.state, ServerState::Failed | ServerState::Stopped));
        if required_failed {
            self.phase = Phase::Failed;
            self.failure = self
                .services
                .iter()
                .find(|s| !s.detail.is_empty())
                .map(|s| format!("{}: {}", s.key.label(), s.detail))
                .or_else(|| Some("Multi-channel world is not available".into()));
        }
    }

    fn poll_stop<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) {
        let (deadline, force) = match self.phase {
            Phase::Stopping {
                deadline,
                force_unready,
            } => (deadline, force_unready),
            _ => return,
        };
        self.stop_probes(backend);
        for svc in &mut self.services {
            if matches!(svc.key, WorldServiceKey::Channel(_)) && svc.pid.is_some() && !svc.seen_exit
            {
                svc.shutdown_requested = true;
            }
        }
        self.arm_requested_stops(ctx, now, true);
        self.mark_if_gone(backend, ctx);
        let channels_pending = self.services.iter().any(|svc| {
            matches!(svc.key, WorldServiceKey::Channel(_)) && svc.pid.is_some() && !svc.seen_exit
        });
        if !channels_pending || now >= deadline {
            if !self.infra_stop_armed {
                self.infra_stop_armed = true;
                for svc in &mut self.services {
                    if matches!(
                        svc.key,
                        WorldServiceKey::Director | WorldServiceKey::Auth | WorldServiceKey::Lobby
                    ) && svc.pid.is_some()
                        && !svc.seen_exit
                    {
                        svc.shutdown_requested = true;
                    }
                }
            }
            self.arm_requested_stops(ctx, now, false);
        }
        self.mark_if_gone(backend, ctx);
        let pending_now = self
            .services
            .iter()
            .any(|svc| svc.pid.is_some() && !svc.seen_exit);
        if pending_now && now >= deadline {
            // The shutdown request had its wait. Do not leave the listener running.
            self.kill_owned_still_running(backend, ctx);
            self.mark_if_gone(backend, ctx);
        }
        let pending = self
            .services
            .iter()
            .any(|svc| svc.pid.is_some() && !svc.seen_exit);
        if !pending {
            let ok = !self.launch_aborted
                && self
                    .services
                    .iter()
                    .all(|svc| svc.state != ServerState::Failed);
            self.finish_stop(ctx, ok);
            return;
        }
        if now >= deadline {
            if !self.stop_kill_armed {
                self.stop_kill_armed = true;
                self.phase = Phase::Stopping {
                    deadline: now + FORCE_STOP_GRACE,
                    force_unready: force,
                };
                return;
            }
            self.failure = Some(
                "The world did not finish shutting down. Processes are still running; settlement is incomplete."
                    .into(),
            );
            self.phase = Phase::Failed;
            self.restart_after_stop = false;
            self.pending_start = false;
            self.stop_status_worker();
        }
    }

    fn kill_owned_still_running<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) {
        let doomed: Vec<(WorldServiceKey, u32, Option<ProcessIdentity>, bool)> = self
            .services
            .iter()
            .filter(|svc| svc.pid.is_some() && !svc.seen_exit)
            .filter_map(|svc| Some((svc.key, svc.pid?, svc.identity.clone(), svc.became_ready)))
            .collect();
        for (key, pid, expected, became_ready) in doomed {
            if !self.owned_process(backend, ctx, pid, expected.as_ref()) {
                self.log(format!(
                    "Refusing to force-stop {}: pid {pid} is not a verified owned process",
                    key.label()
                ));
                continue;
            }
            if became_ready {
                self.log(format!("Stopping pid {pid} because shutdown did not exit"));
            } else {
                self.log(format!(
                    "Stopping pid {pid}, which never became ready, so it is not left running"
                ));
            }
            backend.kill_tree(pid);
        }
    }

    pub(crate) fn kill_tracked<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) {
        self.stop_probes(backend);
        self.kill_owned_still_running(backend, ctx);
    }

    fn finish_stop(&mut self, ctx: &WorldLaunchContext, ok: bool) {
        self.stop_status_worker();
        self.bump_status_generation();
        for svc in &self.services {
            let _ = std::fs::remove_file(shutdown_file(ctx, svc.log_name));
        }
        let _ = std::fs::remove_file(ctx.log_dir.join(MANIFEST_FILE));
        self.services.clear();
        self.handshake_ok.clear();
        self.probes.clear();
        self.probe_retry.clear();
        self.boot = None;
        self.restart_channel = None;
        self.restart_lobby = false;
        self.infra_stop_armed = false;
        self.stop_kill_armed = false;
        if ok {
            let restart = self.restart_after_stop;
            self.restart_after_stop = false;
            self.launch_aborted = false;
            self.phase = Phase::Idle;
            self.failure = None;
            self.pending_start = restart;
            self.log(if restart {
                "World stopped. Starting it again."
            } else {
                "World stopped."
            });
        } else {
            self.restart_after_stop = false;
            self.pending_start = false;
            self.phase = Phase::Failed;
            if self.failure.is_none() {
                self.failure = Some("The world did not shut down cleanly".into());
            }
            self.launch_aborted = false;
        }
    }

    fn prepare_launch<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        if !ctx.server_exe.is_file() {
            return Err("server executable is missing after the build".into());
        }
        if !ctx.director_exe.is_file() {
            return Err("world director executable is missing after the build".into());
        }
        self.preflight(ctx)?;
        self.services = planned_services(&self.config, self.wants_auth(ctx));
        for svc in &self.services {
            let _ = std::fs::remove_file(shutdown_file(ctx, svc.log_name));
        }
        self.ensure_material(backend, ctx, true)?;
        if !self.wants_auth(ctx) {
            self.log(
                "Account service was not started. Director and channels use the local database.",
            );
        }
        Ok(())
    }

    fn preflight(&self, ctx: &WorldLaunchContext) -> Result<(), String> {
        if self.skip_port_check {
            return Ok(());
        }
        let mut busy = Vec::new();
        if !tcp_port_free(DIRECTOR_PORT) {
            busy.push(DIRECTOR_PORT);
        }
        if self.wants_auth(ctx) && !tcp_port_free(AUTH_PORT) {
            busy.push(AUTH_PORT);
        }
        if !tcp_port_free(LOBBY_PORT) {
            busy.push(LOBBY_PORT);
        }
        for index in 1..=self.config.channels {
            let game = channel_game_port(index);
            let metrics = channel_metrics_port(index);
            if !udp_port_free(game) {
                busy.push(game);
            }
            if !udp_port_free(metrics) {
                busy.push(metrics);
            }
            if !tcp_port_free(channel_admin_port(index)) {
                busy.push(channel_admin_port(index));
            }
        }
        if busy.is_empty() {
            Ok(())
        } else {
            let ports = busy
                .iter()
                .map(|port| port.to_string())
                .collect::<Vec<_>>()
                .join(", ");
            Err(format!(
                "These local ports are already in use: {ports}. Stop the process holding them before starting the world."
            ))
        }
    }

    fn ensure_material<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
        create_token: bool,
    ) -> Result<(), String> {
        let run_dir = ctx.root.join("target").join("world");
        std::fs::create_dir_all(&run_dir).map_err(|err| err.to_string())?;
        let key = run_dir.join("director-ticket-key.pem");
        let token_path = run_dir.join("director-service-token");
        if !key.is_file() {
            let output = backend.run_capture(SpawnSpec {
                program: ctx.director_exe.clone(),
                args: vec!["--generate-key".into(), key.display().to_string()],
                cwd: ctx.root.clone(),
                env: ctx.env.clone(),
                env_remove: sensitive_env_remove(),
                log_name: "director-key",
                ui_pump: false,
                lifetime: ProcessLifetime::Session,
            })?;
            if output.exit != 0 {
                return Err(format!(
                    "could not create the Director signing key ({})",
                    output.stderr.trim()
                ));
            }
            self.public_keys = public_keys_from_output(&output.stdout);
        }
        if self.public_keys.is_none() {
            let mut env = ctx.env.clone();
            env.push(("PURGATORY_DIRECTOR_SIGNING_KEY_FILE".into(), slash(&key)));
            let output = backend.run_capture(SpawnSpec {
                program: ctx.director_exe.clone(),
                args: vec!["--public-key".into()],
                cwd: ctx.root.clone(),
                env,
                env_remove: sensitive_env_remove(),
                log_name: "director-key",
                ui_pump: false,
                lifetime: ProcessLifetime::Session,
            })?;
            if output.exit != 0 {
                return Err("could not read the Director public key".into());
            }
            self.public_keys = public_keys_from_output(&output.stdout);
        }
        if self
            .public_keys
            .as_ref()
            .is_none_or(|value| value.is_empty())
        {
            return Err("Director public key output was empty".into());
        }
        if create_token || self.token.is_none() {
            self.token = Some(load_or_create_token(&token_path)?);
        }
        if self.wants_auth(ctx) {
            self.ensure_auth_key(backend, ctx)?;
        }
        self.ensure_lobby_admission_key(backend, ctx)?;
        Ok(())
    }

    fn auth_env(&self, ctx: &WorldLaunchContext) -> Vec<(String, String)> {
        vec![
            (
                "PURGATORY_AUTH_SIGNING_KEY_FILE".into(),
                slash(&ctx.root.join("target/world/auth-key.pem")),
            ),
            ("PURGATORY_AUTH_KEY_ID".into(), "k1".into()),
            (
                "PURGATORY_AUTH_BIND".into(),
                format!("{LISTEN_HOST}:{AUTH_PORT}"),
            ),
        ]
    }

    fn ensure_auth_key<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        let key = ctx.root.join("target/world/auth-key.pem");
        let args = if key.is_file() {
            vec!["--public-key".into()]
        } else {
            vec!["--generate-key".into(), slash(&key)]
        };
        let output = backend
            .run_capture(SpawnSpec {
                program: ctx.auth_exe.clone(),
                args,
                cwd: ctx.root.clone(),
                env: self.auth_env(ctx),
                env_remove: sensitive_env_remove(),
                log_name: "auth-key",
                ui_pump: false,
                lifetime: ProcessLifetime::Session,
            })
            .map_err(|err| format!("Auth key: {err}"))?;
        if output.exit != 0 {
            return Err(format!("Auth key: {}", output.stderr.trim()));
        }
        let public = output
            .stdout
            .lines()
            .find_map(|line| line.strip_prefix("PURGATORY_AUTH_PUBLIC_KEYS="))
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .ok_or("Auth public key output was empty")?;
        self.auth_public_keys = Some(public.into());
        Ok(())
    }

    /// The Lobby signs the admission request. The Director verifies that key.
    fn ensure_lobby_admission_key<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        if self
            .lobby_public_keys
            .as_ref()
            .is_some_and(|value| !value.is_empty())
        {
            return Ok(());
        }
        let key = ctx
            .root
            .join("target")
            .join("world")
            .join("lobby-admission-key.pem");
        let mut env = ctx.env.clone();
        env.push(("PURGATORY_DIRECTOR_KEY_ID".into(), "l1".into()));
        let args = if key.is_file() {
            env.push(("PURGATORY_DIRECTOR_SIGNING_KEY_FILE".into(), slash(&key)));
            vec!["--public-key".into()]
        } else {
            vec![
                "--generate-key".into(),
                key.display().to_string(),
                "--key-id".into(),
                "l1".into(),
            ]
        };
        let output = backend.run_capture(SpawnSpec {
            program: ctx.director_exe.clone(),
            args,
            cwd: ctx.root.clone(),
            env,
            env_remove: sensitive_env_remove(),
            log_name: "lobby-key",
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        })?;
        if output.exit != 0 {
            return Err("could not create the Lobby admission key".into());
        }
        self.lobby_public_keys = public_keys_from_output(&output.stdout);
        if self
            .lobby_public_keys
            .as_ref()
            .is_none_or(|value| value.is_empty())
        {
            return Err("Lobby admission public key output was empty".into());
        }
        Ok(())
    }

    fn spawn_director<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        let spec = self.director_spec(ctx)?;
        self.spawn_into(WorldServiceKey::Director, spec, backend, incoming, ctx)
    }

    fn spawn_channels<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        for index in 1..=self.config.channels {
            self.spawn_one_channel(index, backend, incoming, ctx)?;
        }
        Ok(())
    }

    fn spawn_one_channel<B: ProcessBackend>(
        &mut self,
        index: u32,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        let token = purgatory_common::DevAdminToken::generate();
        let admin_port = channel_admin_port(index);
        let generation = self
            .services
            .iter()
            .find(|svc| svc.key == WorldServiceKey::Channel(index))
            .map(|svc| svc.admin_generation.saturating_add(1))
            .unwrap_or(1);
        let spec = self.channel_spec(index, ctx, &token)?;
        self.handshake_ok.remove(&index);
        self.probe_retry.remove(&index);
        self.stop_probe_for(index, backend);
        self.spawn_into(
            WorldServiceKey::Channel(index),
            spec,
            backend,
            incoming,
            ctx,
        )?;
        if let Some(svc) = self
            .services
            .iter_mut()
            .find(|svc| svc.key == WorldServiceKey::Channel(index))
        {
            svc.admin_token = Some(token);
            svc.admin_port = Some(admin_port);
            svc.admin_generation = generation;
        }
        Ok(())
    }

    fn spawn_auth<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        if !ctx.auth_exe.is_file() {
            return Err("auth executable is missing after the build".into());
        }
        let mut env = self.common_env(ctx);
        env.extend(self.auth_env(ctx));
        env.push((
            "PURGATORY_AUTH_DIRECTOR_URL".into(),
            format!("http://{LISTEN_HOST}:{DIRECTOR_PORT}"),
        ));
        env.push((
            "PURGATORY_SHUTDOWN_FILE".into(),
            slash(&shutdown_file(ctx, "auth")),
        ));
        let spec = SpawnSpec {
            program: ctx.auth_exe.clone(),
            args: Vec::new(),
            cwd: ctx.root.clone(),
            env,
            env_remove: sensitive_env_remove(),
            log_name: "auth",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        self.spawn_into(WorldServiceKey::Auth, spec, backend, incoming, ctx)
    }

    fn spawn_lobby<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        if !ctx.lobby_exe.is_file() {
            return Err("lobby executable is missing after the build".into());
        }
        let mut env = self.common_env(ctx);
        let lobby_bind = format!("{LISTEN_HOST}:{LOBBY_PORT}");
        env.push(("PURGATORY_LOBBY_BIND".into(), lobby_bind.clone()));
        env.push(("PURGATORY_LOBBY_PUBLIC_ADDR".into(), lobby_bind));
        env.push(("PURGATORY_LOBBY_TLS_NAME".into(), LISTEN_HOST.into()));
        env.push((
            "PURGATORY_DIRECTOR_URL".into(),
            format!("http://{LISTEN_HOST}:{DIRECTOR_PORT}"),
        ));
        env.push((
            "PURGATORY_SHUTDOWN_FILE".into(),
            slash(&shutdown_file(ctx, "lobby")),
        ));
        // The channel list needs no Director credential. The Lobby keeps its
        // own admission key. The Director service token stays off this process.
        env.retain(|(key, _)| {
            key != "PURGATORY_DIRECTOR_SERVICE_TOKEN"
                && key != "PURGATORY_DIRECTOR_SIGNING_KEY_FILE"
                && key != "PURGATORY_DIRECTOR_SIGNING_KEY"
        });
        let lobby_key = ctx
            .root
            .join("target")
            .join("world")
            .join("lobby-admission-key.pem");
        env.push(("PURGATORY_LOBBY_SIGNING_KEY_FILE".into(), slash(&lobby_key)));
        env.push(("PURGATORY_LOBBY_KEY_ID".into(), "l1".into()));
        let spec = SpawnSpec {
            program: ctx.lobby_exe.clone(),
            args: Vec::new(),
            cwd: ctx.root.clone(),
            env,
            env_remove: sensitive_env_remove(),
            log_name: "lobby",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        };
        self.spawn_into(WorldServiceKey::Lobby, spec, backend, incoming, ctx)
    }

    fn spawn_into<B: ProcessBackend>(
        &mut self,
        key: WorldServiceKey,
        spec: SpawnSpec,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        let log_name = log_name_of(key);
        if let Some(svc) = self.services.iter().find(|svc| svc.key == key) {
            let _ = std::fs::remove_file(shutdown_file(ctx, svc.log_name));
        }
        append_service_run_separator(&ctx.log_dir, log_name, key);
        let program = spec.program.clone();
        let pid = backend.spawn(spec, incoming, &ctx.log_dir)?;
        let identity = backend.process_identity(pid).or(Some(ProcessIdentity {
            exe_path: program,
            start_time_secs: 0,
        }));
        if let Some(svc) = self.services.iter_mut().find(|svc| svc.key == key) {
            svc.pid = Some(pid);
            svc.identity = identity;
            svc.state = ServerState::Starting;
            svc.seen_exit = false;
            svc.shutdown_requested = false;
            svc.stop_file_written = false;
            svc.stop_write_logged = false;
            svc.next_stop_retry = None;
            svc.became_ready = false;
            svc.recovering_since = None;
            svc.registered = false;
            svc.population = None;
            svc.session_count = None;
            svc.detail.clear();
            svc.log_offset = 0;
            svc.admin_token = None;
            svc.admin_port = None;
            svc.admin_generation = 0;
        }
        self.log(format!(
            "Started {} pid {pid} (see {}.log — historical lines above a RUN separator are prior sessions)",
            key.label(),
            log_name_of(key)
        ));
        Ok(())
    }

    fn director_spec(&self, ctx: &WorldLaunchContext) -> Result<SpawnSpec, String> {
        let run_dir = ctx.root.join("target").join("world");
        let mut env = self.common_env(ctx);
        env.push((
            "PURGATORY_DIRECTOR_BIND".into(),
            format!("{LISTEN_HOST}:{DIRECTOR_PORT}"),
        ));
        env.push((
            "PURGATORY_DIRECTOR_SIGNING_KEY_FILE".into(),
            slash(&run_dir.join("director-ticket-key.pem")),
        ));
        env.push((
            "PURGATORY_DIRECTOR_SERVICE_TOKEN".into(),
            self.token
                .clone()
                .ok_or("Director service token is missing")?,
        ));
        env.push((
            "PURGATORY_LOBBY_PUBLIC_KEYS".into(),
            self.lobby_public_keys
                .clone()
                .ok_or("Lobby admission public key is missing")?,
        ));
        env.push((
            "PURGATORY_SHUTDOWN_FILE".into(),
            slash(&shutdown_file(ctx, "director")),
        ));
        Ok(SpawnSpec {
            program: ctx.director_exe.clone(),
            args: Vec::new(),
            cwd: ctx.root.clone(),
            env,
            env_remove: sensitive_env_remove(),
            log_name: "director",
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        })
    }

    fn channel_spec(
        &self,
        index: u32,
        ctx: &WorldLaunchContext,
        admin_token: &purgatory_common::DevAdminToken,
    ) -> Result<SpawnSpec, String> {
        let port = channel_game_port(index);
        let metrics = channel_metrics_port(index);
        let log_name = channel_log_name(index);
        let mut env = self.common_env(ctx);
        env.push(("PURGATORY_CHANNEL_ID".into(), index.to_string()));
        env.push(("PURGATORY_CHANNEL_NAME".into(), format!("Channel {index}")));
        env.push((
            "PURGATORY_BIND_ADDR".into(),
            format!("{LISTEN_HOST}:{port}"),
        ));
        env.push((
            "PURGATORY_CHANNEL_PUBLIC_ADDR".into(),
            format!("{LISTEN_HOST}:{port}"),
        ));
        env.push(("PURGATORY_METRICS_PORT".into(), metrics.to_string()));
        env.push((
            "PURGATORY_CHANNEL_CAPACITY".into(),
            self.config.capacity.to_string(),
        ));
        env.push((
            "PURGATORY_ADMISSION_CAP".into(),
            // Reserve bounded transport headroom for frontend sessions and probes.
            self.config.capacity.saturating_add(32).min(512).to_string(),
        ));
        env.push((
            "PURGATORY_DIRECTOR_URL".into(),
            format!("http://{LISTEN_HOST}:{DIRECTOR_PORT}"),
        ));
        env.push((
            "PURGATORY_DIRECTOR_SERVICE_TOKEN".into(),
            self.token
                .clone()
                .ok_or("Director service token is missing")?,
        ));
        env.push((
            "PURGATORY_DIRECTOR_PUBLIC_KEYS".into(),
            self.public_keys
                .clone()
                .ok_or("Director public key is missing")?,
        ));
        env.push((
            "PURGATORY_SHUTDOWN_FILE".into(),
            slash(&shutdown_file(ctx, log_name)),
        ));
        // `env_remove` is applied after `env`, so these keys must stay out of
        // the strip list or the child never sees the token this spawn just set.
        env.push((
            purgatory_common::DEV_ADMIN_TOKEN_ENV.into(),
            admin_token.as_str().to_string(),
        ));
        env.push((
            purgatory_common::DEV_ADMIN_PORT_ENV.into(),
            channel_admin_port(index).to_string(),
        ));
        Ok(SpawnSpec {
            program: ctx.server_exe.clone(),
            args: Vec::new(),
            cwd: ctx.root.clone(),
            env,
            env_remove: inherited_secrets_remove(),
            log_name,
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        })
    }

    fn common_env(&self, ctx: &WorldLaunchContext) -> Vec<(String, String)> {
        let mut env = ctx.env.clone();
        if let Some(keys) = &self.auth_public_keys {
            env.push(("PURGATORY_AUTH_PUBLIC_KEYS".into(), keys.clone()));
        }
        env
    }

    fn fail_launch(&mut self, reason: String, now: Instant) {
        self.log(reason.clone());
        self.failure = Some(reason);
        self.launch_aborted = true;
        self.boot = None;
        self.infra_stop_armed = false;
        self.stop_kill_armed = false;
        if self.has_live() {
            for svc in &mut self.services {
                if svc.pid.is_some() && !svc.seen_exit {
                    svc.shutdown_requested = true;
                }
            }
            self.phase = Phase::Stopping {
                deadline: now + ABORT_WAIT,
                force_unready: true,
            };
        } else {
            self.phase = Phase::Failed;
        }
    }

    fn arm_requested_stops(&mut self, ctx: &WorldLaunchContext, now: Instant, channels_only: bool) {
        let mut notes = Vec::new();
        for svc in &mut self.services {
            if channels_only
                && !matches!(
                    svc.key,
                    WorldServiceKey::Channel(_) | WorldServiceKey::Lobby
                )
            {
                continue;
            }
            if !svc.shutdown_requested || svc.stop_file_written || svc.seen_exit {
                continue;
            }
            if svc.next_stop_retry.is_some_and(|at| now < at) {
                continue;
            }
            svc.log_offset = file_len(&ctx.log_dir.join(format!("{}.log", svc.log_name)));
            match std::fs::write(shutdown_file(ctx, svc.log_name), b"shutdown") {
                Ok(()) => {
                    svc.stop_file_written = true;
                    svc.next_stop_retry = None;
                    if svc.state != ServerState::Failed {
                        svc.state = ServerState::Stopping;
                    }
                }
                Err(err) => {
                    svc.next_stop_retry = Some(now + STOP_RETRY);
                    if !svc.stop_write_logged {
                        svc.stop_write_logged = true;
                        svc.detail = format!("could not write shutdown request: {err}");
                        notes.push(format!(
                            "{}: could not write shutdown request ({err})",
                            svc.key.label()
                        ));
                    }
                    if svc.state != ServerState::Failed {
                        svc.state = ServerState::Stopping;
                    }
                }
            }
        }
        self.logs.extend(notes);
    }

    fn mark_if_gone<B: ProcessBackend>(&mut self, backend: &mut B, ctx: &WorldLaunchContext) {
        let pending: Vec<(usize, u32)> = self
            .services
            .iter()
            .enumerate()
            .filter_map(|(index, svc)| {
                if svc.seen_exit {
                    None
                } else {
                    svc.pid.map(|pid| (index, pid))
                }
            })
            .collect();
        for (index, pid) in pending {
            let gone = backend.try_wait(pid).is_some() || !backend.is_alive(pid);
            if gone {
                let channel = match self.services[index].key {
                    WorldServiceKey::Channel(id) => Some(id),
                    _ => None,
                };
                self.classify_exit(index, ctx);
                if let Some(id) = channel {
                    self.handshake_ok.remove(&id);
                    if let Some(svc) = self
                        .services
                        .iter_mut()
                        .find(|svc| svc.key == WorldServiceKey::Channel(id))
                    {
                        svc.admin_token = None;
                        svc.admin_port = None;
                    }
                    self.stop_probe_for(id, backend);
                    self.probe_retry.remove(&id);
                }
            }
        }
    }

    fn classify_exit(&mut self, index: usize, ctx: &WorldLaunchContext) {
        let log_name = self.services[index].log_name;
        let offset = self.services[index].log_offset;
        let pid = self.services[index].pid.unwrap_or(0);
        let needs_settlement = matches!(self.services[index].key, WorldServiceKey::Channel(_))
            && self.services[index].became_ready;
        let requested = self.services[index].shutdown_requested;
        let tail = read_tail(&ctx.log_dir.join(format!("{log_name}.log")), offset);
        let svc = &mut self.services[index];
        svc.seen_exit = true;
        svc.population = None;
        if needs_settlement {
            match settlement_clean(&tail, pid) {
                Some(true) => {
                    svc.state = ServerState::Stopped;
                    svc.detail.clear();
                }
                Some(false) => {
                    svc.state = ServerState::Failed;
                    svc.detail = "shutdown reported save failures".into();
                }
                None => {
                    svc.state = ServerState::Failed;
                    svc.detail = "shutdown did not report a clean settlement".into();
                }
            }
        } else if requested || (!svc.became_ready && !svc.auto_restarted) {
            svc.state = ServerState::Stopped;
        } else {
            svc.state = ServerState::Failed;
            svc.detail = "process exited unexpectedly".into();
        }
    }

    fn refresh_directory(&mut self, now: Instant) {
        if let Some(list) = &self.scripted_list {
            self.cached_list = Some(list.clone());
            return;
        }
        self.ensure_status_worker();
        if let Some(slot) = &self.status_slot
            && let Ok(snap) = slot.lock()
            && snap.generation == self.status_generation
        {
            let age = now.saturating_duration_since(snap.at);
            if age > LIST_INTERVAL * 3 {
                if !matches!(self.phase, Phase::Up) {
                    self.cached_list = Some(Err("Director status is stale".into()));
                }
                return;
            }
            if let Some(list) = &snap.list {
                self.cached_list = Some(list.clone());
                self.next_list_at = Some(snap.at + LIST_INTERVAL);
                return;
            }
            return;
        }
        if self.next_list_at.is_some_and(|at| now < at) && self.cached_list.is_some() {
            return;
        }
        // Prefer the background worker; do not block the UI thread on Director I/O.
        if self.status_slot.is_none() && !matches!(self.phase, Phase::Up) {
            self.cached_list = Some(Err("Director status worker is unavailable".into()));
        }
        self.next_list_at = Some(now + LIST_INTERVAL);
    }

    fn refresh_metrics(&mut self, now: Instant) {
        if let Some(ok) = self.scripted_metrics {
            self.metrics_channels = if ok {
                self.services
                    .iter()
                    .filter_map(|svc| match svc.key {
                        WorldServiceKey::Channel(id) => Some(id),
                        _ => None,
                    })
                    .collect()
            } else {
                Vec::new()
            };
            return;
        }
        self.ensure_status_worker();
        if let Some(slot) = &self.status_slot
            && let Ok(snap) = slot.lock()
            && snap.generation == self.status_generation
        {
            let age = now.saturating_duration_since(snap.at);
            if snap.list.is_none() || age > LIST_INTERVAL * 3 {
                if matches!(self.phase, Phase::Up) {
                    return;
                }
                self.metrics_channels.clear();
                self.lobby_ready = false;
                self.lobby_sessions = None;
                self.lobby_storage = None;
                return;
            }
            self.metrics_channels = snap.metrics_channels.clone();
            self.lobby_ready = snap.lobby_ready;
            self.lobby_sessions = snap.lobby_sessions;
            self.lobby_storage = snap.lobby_storage.clone();
        }
    }

    fn poll_handshakes<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        if self.scripted_handshake {
            return;
        }
        let finished: Vec<(ChannelProbe, Option<i32>)> = self
            .probes
            .drain(..)
            .map(|probe| {
                let exit = backend.try_wait(probe.pid);
                (probe, exit)
            })
            .collect();
        self.probes.clear();
        for (probe, exit) in finished {
            match exit {
                Some(0) => {
                    self.handshake_ok.insert(probe.channel);
                    self.log(format!(
                        "Channel {} readiness handshake succeeded",
                        probe.channel
                    ));
                }
                Some(code) => {
                    self.handshake_ok.remove(&probe.channel);
                    self.probe_retry.insert(probe.channel, now + PROBE_RETRY);
                    self.log(format!(
                        "Channel {} readiness handshake failed (exit {code})",
                        probe.channel
                    ));
                }
                None => self.probes.push(probe),
            }
        }
        if !matches!(self.phase, Phase::Verify { .. } | Phase::Up) {
            return;
        }
        let due: Vec<u32> = self
            .services
            .iter()
            .filter_map(|svc| {
                let WorldServiceKey::Channel(id) = svc.key else {
                    return None;
                };
                if svc.pid.is_none() || svc.seen_exit || svc.shutdown_requested {
                    return None;
                }
                if self.handshake_ok.contains(&id)
                    || self.probes.iter().any(|probe| probe.channel == id)
                {
                    return None;
                }
                if self.probe_retry.get(&id).is_some_and(|at| now < *at) {
                    return None;
                }
                Some(id)
            })
            .collect();
        for id in due {
            self.spawn_probe(id, now, backend, incoming, ctx);
        }
    }

    fn spawn_probe<B: ProcessBackend>(
        &mut self,
        channel: u32,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        if !ctx.load_exe.is_file() {
            if !self.probe_missing_logged {
                self.probe_missing_logged = true;
                self.log(format!(
                    "Readiness probe executable missing: {}",
                    ctx.load_exe.display()
                ));
            }
            return;
        }
        let port = channel_game_port(channel);
        let spec = SpawnSpec {
            program: ctx.load_exe.clone(),
            args: vec![
                "--probe".to_string(),
                "--server".to_string(),
                format!("{LISTEN_HOST}:{port}"),
            ],
            cwd: ctx.root.clone(),
            env: ctx.env.clone(),
            env_remove: sensitive_env_remove(),
            log_name: probe_log_name(channel),
            ui_pump: false,
            lifetime: ProcessLifetime::Session,
        };
        match backend.spawn(spec, incoming, &ctx.log_dir) {
            Ok(pid) => {
                self.probes.push(ChannelProbe { channel, pid });
                self.log(format!(
                    "Channel {channel} readiness handshake started against {LISTEN_HOST}:{port}"
                ));
            }
            Err(err) => {
                self.probe_retry.insert(channel, now + PROBE_RETRY);
                self.log(format!(
                    "Channel {channel} readiness handshake failed to start: {err}"
                ));
            }
        }
    }

    fn stop_probe_for<B: ProcessBackend>(&mut self, channel: u32, backend: &mut B) {
        let mut kept = Vec::new();
        for probe in self.probes.drain(..) {
            if probe.channel == channel {
                backend.kill_tree(probe.pid);
            } else {
                kept.push(probe);
            }
        }
        self.probes = kept;
    }

    fn stop_probes<B: ProcessBackend>(&mut self, backend: &mut B) {
        for probe in self.probes.drain(..) {
            backend.kill_tree(probe.pid);
        }
        self.probe_retry.clear();
    }

    fn apply_status(&mut self) {
        let listed = self
            .cached_list
            .as_ref()
            .and_then(|list| list.as_ref().ok())
            .cloned();
        let metrics_channels = self.metrics_channels.clone();
        let scripted_metrics = self.scripted_metrics.is_some();
        let scripted_handshake = self.scripted_handshake;
        let handshake_ok = self.handshake_ok.clone();
        for svc in &mut self.services {
            if svc.seen_exit || (svc.auto_restarted && svc.state == ServerState::Failed) {
                continue;
            }
            if svc.shutdown_requested {
                svc.state = ServerState::Stopping;
                continue;
            }
            match svc.key {
                WorldServiceKey::Director => {
                    if listed.is_some() && svc.pid.is_some() {
                        svc.became_ready = true;
                        svc.state = ServerState::Ready;
                        svc.detail.clear();
                    } else if svc.pid.is_some() {
                        svc.probe_failed();
                    }
                }
                WorldServiceKey::Channel(id) => {
                    if listed.is_none() && svc.became_ready {
                        continue;
                    }
                    let row = listed
                        .as_ref()
                        .and_then(|rows| rows.iter().find(|row| row.id == id));
                    match row {
                        Some(row) if status_ready(&row.status) => {
                            svc.population = Some((row.players, row.capacity));
                            svc.registered = true;
                            let metrics = metrics_channels.contains(&id);
                            let handshake = scripted_handshake || handshake_ok.contains(&id);
                            if metrics && handshake {
                                svc.became_ready = true;
                                svc.state = ServerState::Ready;
                                svc.detail.clear();
                            } else if svc.became_ready && !metrics {
                                svc.state = ServerState::Degraded;
                                svc.detail = "health probe lost".into();
                            } else {
                                svc.state = ServerState::Verifying;
                                if metrics && !handshake {
                                    svc.detail = "waiting for the readiness handshake".into();
                                }
                            }
                        }
                        Some(_) => {
                            svc.population = None;
                            svc.registered = false;
                            svc.state = if svc.became_ready {
                                ServerState::Degraded
                            } else {
                                ServerState::Verifying
                            };
                            svc.detail = "Director reports this channel down".into();
                        }
                        None => {
                            svc.population = None;
                            svc.registered = false;
                            if svc.became_ready {
                                svc.state = ServerState::Degraded;
                                svc.detail = "channel is no longer registered".into();
                            } else if svc.pid.is_some() {
                                svc.state = ServerState::Verifying;
                            }
                        }
                    }
                }
                WorldServiceKey::Auth => {
                    if svc.pid.is_some() && (scripted_metrics || self_auth_open()) {
                        svc.became_ready = true;
                        svc.state = ServerState::Ready;
                        svc.detail.clear();
                    } else if svc.pid.is_some() {
                        svc.probe_failed();
                    }
                }
                WorldServiceKey::Lobby => {
                    svc.population = None;
                    let open = scripted_metrics || self.lobby_ready;
                    if svc.pid.is_some() && open {
                        svc.became_ready = true;
                        svc.session_count = self.lobby_sessions.or(Some(0));
                        if self.lobby_storage.as_deref() == Some("unavailable") {
                            svc.state = ServerState::Degraded;
                            svc.detail = "Character storage is unavailable. The process is up; roster and creation are not.".into();
                        } else {
                            svc.state = ServerState::Ready;
                            svc.detail.clear();
                        }
                    } else if svc.pid.is_some() {
                        svc.session_count = None;
                        svc.probe_failed();
                    }
                }
            }
        }
    }

    fn has_live(&self) -> bool {
        self.services
            .iter()
            .any(|svc| svc.pid.is_some() && !svc.seen_exit)
    }

    fn write_manifest(&self, ctx: &WorldLaunchContext) {
        let services: Vec<ManifestRow> = self
            .services
            .iter()
            .filter_map(|svc| {
                let pid = svc.pid?;
                if svc.seen_exit {
                    return None;
                }
                Some(ManifestRow::from_service(
                    svc.key,
                    pid,
                    svc.port,
                    svc.identity.as_ref(),
                ))
            })
            .collect();
        let path = ctx.log_dir.join(MANIFEST_FILE);
        if services.is_empty() {
            let _ = std::fs::remove_file(path);
            return;
        }
        if let Ok(text) = serde_json::to_string_pretty(&Manifest { services }) {
            let _ = std::fs::write(path, text);
        }
    }

    fn log(&mut self, msg: impl Into<String>) {
        self.logs.push(msg.into());
    }

    fn bump_status_generation(&mut self) {
        self.status_generation = self.status_generation.wrapping_add(1);
        if let Some(stop) = &self.status_stop {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
    }

    fn stop_status_worker(&mut self) {
        if let Some(stop) = self.status_stop.take() {
            stop.store(true, std::sync::atomic::Ordering::SeqCst);
        }
        self.status_slot = None;
    }

    fn ensure_status_worker(&mut self) {
        if self.scripted_list.is_some() || self.scripted_metrics.is_some() {
            return;
        }
        if self
            .status_stop
            .as_ref()
            .is_some_and(|stop| !stop.load(std::sync::atomic::Ordering::SeqCst))
            && self.status_slot.is_some()
        {
            return;
        }
        let generation = self.status_generation;
        let ports: Vec<(u32, u16)> = self
            .services
            .iter()
            .filter_map(|svc| match (svc.key, svc.metrics_port) {
                (WorldServiceKey::Channel(id), Some(port)) => Some((id, port)),
                _ => None,
            })
            .collect();
        let slot = std::sync::Arc::new(std::sync::Mutex::new(StatusSnapshot {
            generation,
            at: Instant::now(),
            list: None,
            metrics_channels: Vec::new(),
            lobby_ready: false,
            lobby_sessions: None,
            lobby_storage: None,
        }));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.status_slot = Some(std::sync::Arc::clone(&slot));
        self.status_stop = Some(std::sync::Arc::clone(&stop));
        std::thread::Builder::new()
            .name("hub-world-status".into())
            .spawn(move || {
                while !stop.load(std::sync::atomic::Ordering::SeqCst) {
                    let list = Some(fetch_director_channels(DIRECTOR_PORT));
                    let mut metrics = Vec::new();
                    for (id, port) in &ports {
                        if poll_metrics_at(*port).is_some() {
                            metrics.push(*id);
                        }
                    }
                    let (lobby_ready, lobby_sessions, lobby_storage) =
                        fetch_lobby_status(LOBBY_PORT);
                    if let Ok(mut snap) = slot.lock() {
                        if snap.generation != generation {
                            break;
                        }
                        snap.at = Instant::now();
                        snap.list = list;
                        snap.metrics_channels = metrics;
                        snap.lobby_ready = lobby_ready;
                        snap.lobby_sessions = lobby_sessions;
                        snap.lobby_storage = lobby_storage;
                    } else {
                        break;
                    }
                    std::thread::sleep(LIST_INTERVAL);
                }
            })
            .ok();
    }

    fn owned_process<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
        pid: u32,
        expected: Option<&ProcessIdentity>,
    ) -> bool {
        let Some(expected) = expected else {
            return false;
        };
        let Some(live) = backend.process_identity(pid) else {
            return false;
        };
        identities_match(ctx, expected, &live)
    }
}

fn claim_manifest_row<B: ProcessBackend>(
    backend: &mut B,
    ctx: &WorldLaunchContext,
    row: &ManifestRow,
) -> Result<Option<ProcessIdentity>, String> {
    let Some(expected) = row.expected_identity() else {
        return Err(
            "manifest lacks process identity; the process was not adopted or stopped".into(),
        );
    };
    if !backend.is_alive(row.pid) {
        return Ok(None);
    }
    let Some(live) = backend.process_identity(row.pid) else {
        return Err("process identity could not be read".into());
    };
    if !identities_match(ctx, &expected, &live) {
        return Err("live process does not match the managed world identity; left alone".into());
    }
    if !exe_under_target(ctx, &live.exe_path) {
        return Err("process executable is outside this worktree target; left alone".into());
    }
    if !stem_matches_role(row, &live.exe_path) {
        return Err("process executable does not match the service role; left alone".into());
    }
    Ok(Some(live))
}

fn identities_match(
    ctx: &WorldLaunchContext,
    expected: &ProcessIdentity,
    live: &ProcessIdentity,
) -> bool {
    if expected.start_time_secs != 0
        && live.start_time_secs != 0
        && expected.start_time_secs != live.start_time_secs
    {
        return false;
    }
    exe_paths_equivalent(&expected.exe_path, &live.exe_path)
        || (exe_under_target(ctx, &live.exe_path)
            && expected
                .exe_path
                .file_name()
                .is_some_and(|name| live.exe_path.file_name() == Some(name)))
}

fn exe_paths_equivalent(a: &Path, b: &Path) -> bool {
    a == b || a.canonicalize().ok().as_deref() == b.canonicalize().ok().as_deref()
}

fn exe_under_target(ctx: &WorldLaunchContext, exe: &Path) -> bool {
    let target = ctx.root.join("target");
    exe.starts_with(&target)
        || exe
            .canonicalize()
            .ok()
            .zip(target.canonicalize().ok())
            .is_some_and(|(exe, target)| exe.starts_with(target))
}

fn stem_matches_role(row: &ManifestRow, exe: &Path) -> bool {
    let Some(stem) = exe.file_stem().and_then(|s| s.to_str()) else {
        return false;
    };
    let stem = stem.to_ascii_lowercase();
    match row.role.as_str() {
        "director" => stem.contains("world-director") || stem.contains("world_director"),
        "lobby" => stem.contains("lobby"),
        "auth" => stem.contains("auth") && !stem.contains("lobby"),
        "channel" => stem.contains("server"),
        _ => false,
    }
}

fn aggregate_up(services: &[Svc]) -> ServerState {
    if services
        .iter()
        .any(|s| s.auto_restarted && s.state == ServerState::Failed && !s.shutdown_requested)
    {
        return ServerState::Failed;
    }
    if services.iter().any(|s| s.recovering_since.is_some()) {
        return ServerState::Verifying;
    }
    if services
        .iter()
        .any(|s| s.required && s.state == ServerState::Degraded)
    {
        return ServerState::Degraded;
    }
    let any_failed = services.iter().any(|svc| svc.state == ServerState::Failed);
    let any_ready = services
        .iter()
        .any(|svc| svc.required && svc.state == ServerState::Ready);
    let all_required_ready = services
        .iter()
        .filter(|svc| svc.required)
        .all(|svc| svc.state == ServerState::Ready);
    if all_required_ready && !any_failed {
        ServerState::Ready
    } else if any_ready || any_failed {
        ServerState::Degraded
    } else {
        ServerState::Verifying
    }
}

fn planned_views(config: &WorldLaunchConfig) -> Vec<WorldServiceView> {
    planned_services(config, true)
        .into_iter()
        .map(|svc| WorldServiceView {
            key: svc.key,
            label: svc.key.label(),
            state: ServerState::Stopped,
            endpoint: svc.port.to_string(),
            population: None,
            session_count: None,
            pid: None,
            detail: String::new(),
            can_restart: false,
            can_stop: false,
        })
        .collect()
}

fn planned_services(config: &WorldLaunchConfig, auth: bool) -> Vec<Svc> {
    let mut services = vec![Svc::planned(WorldServiceKey::Director, DIRECTOR_PORT, true)];
    for index in 1..=config.channels {
        services.push(Svc::planned(
            WorldServiceKey::Channel(index),
            channel_game_port(index),
            true,
        ));
    }
    services.push(Svc::planned(WorldServiceKey::Lobby, LOBBY_PORT, true));
    if auth {
        services.push(Svc::planned(WorldServiceKey::Auth, AUTH_PORT, true));
    }
    services
}

impl Svc {
    fn probe_failed(&mut self) {
        if self.became_ready {
            self.state = ServerState::Degraded;
            self.detail = "health probe lost".into();
        } else {
            self.state = ServerState::Verifying;
        }
    }

    fn planned(key: WorldServiceKey, port: u16, required: bool) -> Self {
        Self {
            metrics_port: match key {
                WorldServiceKey::Channel(index) => Some(channel_metrics_port(index)),
                _ => None,
            },
            log_name: log_name_of(key),
            key,
            port,
            required,
            pid: None,
            identity: None,
            state: ServerState::Stopped,
            population: None,
            session_count: None,
            detail: String::new(),
            became_ready: false,
            auto_restarted: false,
            recovering_since: None,
            shutdown_requested: false,
            stop_file_written: false,
            stop_write_logged: false,
            next_stop_retry: None,
            seen_exit: false,
            registered: false,
            log_offset: 0,
            admin_token: None,
            admin_port: None,
            admin_generation: 0,
        }
    }
}

#[must_use]
pub fn channel_game_port(index: u32) -> u16 {
    LISTEN_PORT.saturating_add(CHANNEL_STRIDE.saturating_mul(index.saturating_sub(1) as u16))
}

#[must_use]
pub fn channel_metrics_port(index: u32) -> u16 {
    channel_game_port(index).saturating_add(1)
}

/// Loopback DEV admin port for channel `index`. Game port + 2 stays inside
/// the channel stride and does not use the Director port.
#[must_use]
pub fn channel_admin_port(index: u32) -> u16 {
    channel_game_port(index).saturating_add(2)
}

fn probe_log_name(index: u32) -> &'static str {
    match index {
        1 => "probe-1",
        2 => "probe-2",
        3 => "probe-3",
        4 => "probe-4",
        5 => "probe-5",
        6 => "probe-6",
        7 => "probe-7",
        8 => "probe-8",
        9 => "probe-9",
        _ => "probe",
    }
}

fn log_name_of(key: WorldServiceKey) -> &'static str {
    match key {
        WorldServiceKey::Director => "director",
        WorldServiceKey::Lobby => "lobby",
        WorldServiceKey::Auth => "auth",
        WorldServiceKey::Channel(index) => channel_log_name(index),
    }
}

fn append_service_run_separator(log_dir: &Path, log_name: &str, key: WorldServiceKey) {
    let path = log_dir.join(format!("{log_name}.log"));
    // Only stamp when historical content already exists so a fresh launch does
    // not invent a non-empty log that would skew shutdown tail offsets.
    let existing = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if existing == 0 {
        return;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let line = format!(
        "\n======== PURGATORY RUN unix={stamp} service={} log={log_name}.log version={} ========\n",
        key.label(),
        purgatory_common::version()
    );
    let _ = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .and_then(|mut file| {
            use std::io::Write;
            file.write_all(line.as_bytes())
        });
}

fn channel_log_name(index: u32) -> &'static str {
    match index {
        1 => "channel-1",
        2 => "channel-2",
        3 => "channel-3",
        4 => "channel-4",
        5 => "channel-5",
        6 => "channel-6",
        7 => "channel-7",
        8 => "channel-8",
        9 => "channel-9",
        _ => "channel",
    }
}

fn status_ready(status: &str) -> bool {
    status == "up" || status == "full"
}

fn self_auth_open() -> bool {
    TcpStream::connect_timeout(
        &SocketAddr::from((Ipv4Addr::LOCALHOST, AUTH_PORT)),
        Duration::from_millis(200),
    )
    .is_ok()
}

fn tcp_port_free(port: u16) -> bool {
    TcpListener::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

fn udp_port_free(port: u16) -> bool {
    UdpSocket::bind((Ipv4Addr::LOCALHOST, port)).is_ok()
}

fn sensitive_env_remove() -> Vec<String> {
    let mut keys = inherited_secrets_remove();
    keys.push(purgatory_common::DEV_ADMIN_TOKEN_ENV.into());
    keys.push(purgatory_common::DEV_ADMIN_PORT_ENV.into());
    keys
}

/// Secrets stripped from a channel child. The DEV admin token and port are
/// omitted because this spawn sets that channel's own values, and `env_remove`
/// runs after `env`.
fn inherited_secrets_remove() -> Vec<String> {
    vec![
        "PURGATORY_DATABASE_MIGRATION_URL".into(),
        "PURGATORY_DATABASE_ADMIN_URL".into(),
    ]
}

fn slash(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn shutdown_file(ctx: &WorldLaunchContext, log_name: &str) -> PathBuf {
    ctx.log_dir.join(format!("{log_name}.shutdown"))
}

fn file_len(path: &Path) -> u64 {
    std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0)
}

fn read_tail(path: &Path, offset: u64) -> String {
    use std::io::{Read, Seek, SeekFrom};
    let mut file = match std::fs::File::open(path) {
        Ok(file) => file,
        Err(_) => return String::new(),
    };
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return String::new();
    }
    let mut tail = String::new();
    let _ = file.read_to_string(&mut tail);
    tail
}

fn settlement_clean(tail: &str, pid: u32) -> Option<bool> {
    let pid_token = format!("pid={pid}");
    let mut clean = false;
    let mut failed = false;
    for line in tail.lines() {
        if !line.split_whitespace().any(|word| word == pid_token) {
            continue;
        }
        if line.contains("PURGATORY persistence shutdown drained") {
            let failures = line
                .split("save_failures=")
                .nth(1)
                .and_then(|rest| rest.split_whitespace().next());
            if failures == Some("0") {
                clean = true;
            } else {
                failed = true;
            }
        } else if line.contains("PURGATORY persistence shutdown")
            || line.contains("PURGATORY persistence worker closed")
        {
            failed = true;
        }
    }
    if failed {
        Some(false)
    } else if clean {
        Some(true)
    } else {
        None
    }
}

fn public_keys_from_output(text: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("PURGATORY_DIRECTOR_PUBLIC_KEYS=") {
            let value = value.trim();
            if !value.is_empty() {
                return Some(value.to_string());
            }
        }
    }
    None
}

fn valid_token(token: &str) -> bool {
    token.len() >= 32 && token.bytes().all(|byte| byte.is_ascii_graphic())
}

fn load_or_create_token(path: &Path) -> Result<String, String> {
    if path.is_file() {
        let text = std::fs::read_to_string(path).map_err(|err| err.to_string())?;
        let token = text.trim().to_string();
        if valid_token(&token) {
            return Ok(token);
        }
        return Err(
            "The saved Director service token is invalid. Delete target/world/director-service-token and start again."
                .into(),
        );
    }
    let generated = purgatory_common::DevAdminToken::generate();
    let token = generated.as_str().to_string();
    write_private(path, token.as_bytes())?;
    Ok(token)
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
    }
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path).map_err(|err| err.to_string())?;
    file.write_all(bytes).map_err(|err| err.to_string())?;
    Ok(())
}

fn fetch_lobby_status(port: u16) -> (bool, Option<u32>, Option<String>) {
    use std::io::{Read, Write};
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = match TcpStream::connect_timeout(&addr, Duration::from_millis(200)) {
        Ok(stream) => stream,
        Err(_) => return (false, None, None),
    };
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .ok();
    stream
        .set_write_timeout(Some(Duration::from_millis(250)))
        .ok();
    let req = format!(
        "GET /v1/status HTTP/1.1\r\nHost: {LISTEN_HOST}:{port}\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
    );
    if stream.write_all(req.as_bytes()).is_err() {
        return (false, None, None);
    }
    let mut buf = Vec::new();
    if stream.take(16_384).read_to_end(&mut buf).is_err() {
        return (false, None, None);
    }
    let text = String::from_utf8_lossy(&buf);
    let Some(body) = text
        .split_once("\r\n\r\n")
        .map(|(_, body)| body)
        .or_else(|| text.split_once("\n\n").map(|(_, body)| body))
    else {
        return (true, None, None);
    };
    let Ok(json) = serde_json::from_str::<serde_json::Value>(body.trim()) else {
        return (true, None, None);
    };
    let sessions = json
        .get("sessions")
        .and_then(|value| value.as_u64())
        .map(|value| value as u32);
    let ready = json
        .get("ready")
        .and_then(|value| value.as_bool())
        .unwrap_or(true);
    let storage = json
        .get("character_storage")
        .and_then(|value| value.as_str())
        .map(str::to_string);
    (ready, sessions, storage)
}

fn fetch_director_channels(port: u16) -> Result<Vec<ListedChannel>, String> {
    use std::io::{Read, Write};
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let mut stream = TcpStream::connect_timeout(&addr, Duration::from_millis(250))
        .map_err(|_| format!("director {LISTEN_HOST}:{port} is not accepting connections"))?;
    stream
        .set_read_timeout(Some(Duration::from_millis(250)))
        .ok();
    stream
        .set_write_timeout(Some(Duration::from_millis(250)))
        .ok();
    let req = format!(
        "GET /v1/channels HTTP/1.1\r\nHost: {LISTEN_HOST}:{port}\r\nConnection: close\r\nAccept: application/json\r\n\r\n"
    );
    stream
        .write_all(req.as_bytes())
        .map_err(|err| err.to_string())?;
    let mut buf = Vec::new();
    stream
        .take(65_536)
        .read_to_end(&mut buf)
        .map_err(|err| err.to_string())?;
    parse_http_channel_list(&buf)
}

fn parse_http_channel_list(bytes: &[u8]) -> Result<Vec<ListedChannel>, String> {
    let text = String::from_utf8_lossy(bytes);
    let (head_end, sep) = text
        .find("\r\n\r\n")
        .map(|index| (index, 4))
        .or_else(|| text.find("\n\n").map(|index| (index, 2)))
        .ok_or("director response has no body")?;
    let head = &text[..head_end];
    let status_ok = head.lines().next().is_some_and(|line| {
        let mut parts = line.split_whitespace();
        let _version = parts.next();
        parts.next() == Some("200")
    });
    if !status_ok {
        return Err("director channel list is not ready".into());
    }
    let body = text[head_end + sep..].trim();
    let parsed: DirectorListBody = serde_json::from_str(body)
        .map_err(|_| "director channel list was not readable".to_string())?;
    Ok(parsed
        .channels
        .into_iter()
        .map(|row| ListedChannel {
            id: row.id,
            players: row.players,
            capacity: row.capacity,
            status: row.status,
        })
        .collect())
}

#[derive(Deserialize)]
struct DirectorListBody {
    channels: Vec<DirectorChannelBody>,
}

#[derive(Deserialize)]
struct DirectorChannelBody {
    id: u32,
    players: u32,
    capacity: u32,
    status: String,
}

#[derive(Serialize, Deserialize)]
struct Manifest {
    services: Vec<ManifestRow>,
}

#[derive(Serialize, Deserialize)]
struct ManifestRow {
    role: String,
    channel: Option<u32>,
    pid: u32,
    port: u16,
    #[serde(default)]
    exe: Option<String>,
    #[serde(default)]
    start_time_secs: Option<u64>,
}

impl ManifestRow {
    fn from_service(
        key: WorldServiceKey,
        pid: u32,
        port: u16,
        identity: Option<&ProcessIdentity>,
    ) -> Self {
        let (role, channel) = match key {
            WorldServiceKey::Director => ("director", None),
            WorldServiceKey::Lobby => ("lobby", None),
            WorldServiceKey::Auth => ("auth", None),
            WorldServiceKey::Channel(id) => ("channel", Some(id)),
        };
        Self {
            role: role.to_string(),
            channel,
            pid,
            port,
            exe: identity.map(|id| id.exe_path.display().to_string()),
            start_time_secs: identity.map(|id| id.start_time_secs),
        }
    }

    fn key(&self) -> Option<WorldServiceKey> {
        match self.role.as_str() {
            "director" => Some(WorldServiceKey::Director),
            "lobby" => Some(WorldServiceKey::Lobby),
            "auth" => Some(WorldServiceKey::Auth),
            "channel" => self.channel.map(WorldServiceKey::Channel),
            _ => None,
        }
    }

    fn expected_identity(&self) -> Option<ProcessIdentity> {
        let exe = self.exe.as_ref()?;
        let start = self.start_time_secs?;
        Some(ProcessIdentity {
            exe_path: PathBuf::from(exe),
            start_time_secs: start,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_ports_follow_the_world_script() {
        assert_eq!(channel_game_port(1), 5001);
        assert_eq!(channel_metrics_port(1), 5002);
        assert_eq!(channel_admin_port(1), 5003);
        assert_ne!(channel_admin_port(1), DIRECTOR_PORT);
        assert_eq!(WorldLaunchConfig::default().channels, 1);
        assert_eq!(
            WorldLaunchConfig {
                channels: 0,
                capacity: 1
            }
            .normalized()
            .channels,
            1
        );
        assert_eq!(channel_game_port(2), 5011);
        assert_eq!(channel_metrics_port(2), 5012);
        assert_eq!(channel_admin_port(2), 5013);
        assert_eq!(channel_game_port(3), 5021);
        assert_eq!(DIRECTOR_PORT, 7790);
        assert_eq!(LOBBY_PORT, 7770);
    }

    #[test]
    fn lobby_is_planned_apart_from_gameplay_population() {
        let world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 1,
            },
            None,
        );
        let views = world.views();
        let lobby = views
            .iter()
            .find(|view| view.key == WorldServiceKey::Lobby)
            .expect("lobby");
        assert_eq!(lobby.endpoint, LOBBY_PORT.to_string());
        assert_eq!(lobby.session_count, None);
        assert_eq!(lobby.population, None);
        let channel = views
            .iter()
            .find(|view| view.key == WorldServiceKey::Channel(1))
            .expect("channel 1");
        assert_eq!(channel.population, None);
        assert_ne!(lobby.endpoint, channel.endpoint);
    }

    #[test]
    fn lobby_spawn_strips_director_credentials() {
        let dir =
            std::env::temp_dir().join(format!("purgatory-lobby-spawn-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("purgatory-lobby.exe");
        std::fs::write(&exe, b"x").unwrap();
        let mut world = WorldRuntime::default();
        let ctx = WorldLaunchContext {
            root: dir.clone(),
            log_dir: dir.clone(),
            server_exe: dir.join("server.exe"),
            director_exe: dir.join("director.exe"),
            lobby_exe: exe,
            auth_exe: dir.join("auth.exe"),
            auth_configured: false,
            env: vec![
                (
                    "PURGATORY_DIRECTOR_SERVICE_TOKEN".into(),
                    "secret-token".into(),
                ),
                (
                    "PURGATORY_DIRECTOR_SIGNING_KEY_FILE".into(),
                    "C:/secret.pem".into(),
                ),
                (
                    "PURGATORY_DATABASE_URL".into(),
                    "postgres://lobby@127.0.0.1/disposable".into(),
                ),
            ],
            load_exe: PathBuf::from("purgatory-load"),
        };
        let mut backend = crate::backend::FakeProcessBackend::new();
        let incoming = crate::log_buffer::IncomingLog::new();
        world.spawn_lobby(&mut backend, &incoming, &ctx).unwrap();
        let (_, env, removed) = backend.captured_env.last().unwrap();
        assert!(
            env.iter()
                .all(|(key, _)| key != "PURGATORY_DIRECTOR_SERVICE_TOKEN")
        );
        assert!(
            env.iter()
                .all(|(key, _)| key != "PURGATORY_DIRECTOR_SIGNING_KEY_FILE")
        );
        assert!(env.iter().any(|(key, _)| key == "PURGATORY_DATABASE_URL"));
        assert!(env.iter().any(|(key, _)| key == "PURGATORY_LOBBY_BIND"));
        assert!(env.iter().any(|(key, value)| {
            key == "PURGATORY_LOBBY_SIGNING_KEY_FILE" && value.ends_with("lobby-admission-key.pem")
        }));
        assert!(
            env.iter()
                .any(|(key, value)| key == "PURGATORY_LOBBY_KEY_ID" && value == "l1")
        );
        assert!(
            removed
                .iter()
                .any(|key| key == "PURGATORY_DATABASE_ADMIN_URL")
        );
        let mut missing = ctx;
        missing.lobby_exe = dir.join("missing-lobby.exe");
        assert!(
            world
                .spawn_lobby(&mut backend, &incoming, &missing)
                .is_err()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn director_spawn_receives_the_lobby_admission_key() {
        let dir = std::env::temp_dir().join(format!(
            "purgatory-director-lobby-key-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut world = WorldRuntime {
            token: Some("director-service-token-0123456789".into()),
            lobby_public_keys: Some("l1:lobby-public".into()),
            ..WorldRuntime::default()
        };
        let ctx = WorldLaunchContext {
            root: dir.clone(),
            log_dir: dir.clone(),
            server_exe: dir.join("server.exe"),
            director_exe: dir.join("director.exe"),
            lobby_exe: dir.join("lobby.exe"),
            auth_exe: dir.join("auth.exe"),
            auth_configured: false,
            env: Vec::new(),
            load_exe: PathBuf::from("purgatory-load"),
        };
        let spec = world.director_spec(&ctx).unwrap();
        assert!(spec.env.iter().any(|(key, value)| {
            key == "PURGATORY_LOBBY_PUBLIC_KEYS" && value == "l1:lobby-public"
        }));
        world.lobby_public_keys = None;
        assert!(world.director_spec(&ctx).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn preferences_round_trip_without_secrets() {
        let dir = std::env::temp_dir().join(format!(
            "purgatory-world-config-{}-{}",
            std::process::id(),
            "prefs"
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut world = WorldRuntime::default();
        world
            .set_config(
                WorldLaunchConfig {
                    channels: 99,
                    capacity: 9_999,
                },
                &dir,
            )
            .unwrap();
        assert_eq!(world.config().channels, MAX_CHANNELS);
        assert_eq!(world.config().capacity, MAX_CAPACITY);
        let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap();
        assert!(text.contains("\"channels\""));
        assert!(!text.contains("topology"));
        assert!(!text.to_ascii_lowercase().contains("token"));
        assert!(!text.contains("PRIVATE"));
        let loaded = WorldRuntime::load(&dir);
        assert_eq!(loaded.config().channels, MAX_CHANNELS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn late_snapshot_preserves_ready_but_fresh_missing_registration_degrades() {
        let mut world = WorldRuntime {
            phase: Phase::Up,
            ..WorldRuntime::default()
        };
        world.config.channels = 1;
        world.services = planned_services(&world.config, false);
        for svc in &mut world.services {
            svc.pid = Some(1);
        }
        world.cached_list = Some(Ok(vec![ListedChannel {
            id: 1,
            players: 0,
            capacity: 200,
            status: "up".into(),
        }]));
        world.metrics_channels = vec![1];
        world.lobby_ready = true;
        world.scripted_handshake = true;
        world.apply_status();
        assert_eq!(world.aggregate_state(), ServerState::Ready);
        for age in [LIST_INTERVAL * 10, Duration::ZERO] {
            world.install_cached_status_snapshot(age, Ok(vec![]), vec![]);
            let now = Instant::now();
            world.refresh_directory(now);
            world.refresh_metrics(now);
            world.apply_status();
            if !age.is_zero() {
                assert_eq!(world.aggregate_state(), ServerState::Ready);
            }
        }
        assert_eq!(world.aggregate_state(), ServerState::Degraded);
        assert!(
            world
                .failure_message()
                .unwrap()
                .contains("no longer registered")
        );
    }

    #[test]
    fn stale_status_snapshot_is_not_applied_as_ready() {
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 200,
            },
            None,
        );
        world.services = planned_services(world.config(), false);
        world.cached_list = Some(Ok(vec![ListedChannel {
            id: 1,
            players: 0,
            capacity: 200,
            status: "up".into(),
        }]));
        world.metrics_channels = vec![1, 2];
        world.install_cached_status_snapshot(
            LIST_INTERVAL * 10,
            Ok(vec![ListedChannel {
                id: 1,
                players: 3,
                capacity: 200,
                status: "up".into(),
            }]),
            vec![1, 2],
        );
        let now = Instant::now();
        world.refresh_directory(now);
        world.refresh_metrics(now);
        assert!(
            matches!(world.cached_list.as_ref(), Some(Err(msg)) if msg.contains("stale")),
            "expired status snapshot must not keep a Ready directory: {:?}",
            world.cached_list
        );
        assert!(
            world.metrics_channels.is_empty(),
            "expired metrics snapshot must clear channel readiness"
        );
    }

    #[test]
    fn missing_registration_is_not_zero_population() {
        let bytes = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"channels\":[]}";
        let listed = parse_http_channel_list(bytes).unwrap();
        assert!(listed.is_empty());
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 200,
            },
            None,
        );
        world.services = planned_services(world.config(), false);
        world.services[1].pid = Some(10);
        world.services[1].state = ServerState::Verifying;
        world.cached_list = Some(Ok(listed));
        world.metrics_channels = vec![1, 2];
        world.apply_status();
        assert!(world.services[1].population.is_none());
        assert_ne!(world.services[1].state, ServerState::Ready);
        let view = world
            .views()
            .into_iter()
            .find(|view| view.key == WorldServiceKey::Channel(1));
        assert_eq!(view.unwrap().population, None);
    }

    #[test]
    fn reattach_keeps_missing_middle_channel_and_rejects_stale_identity() {
        let dir = std::env::temp_dir().join(format!(
            "purgatory-world-reattach-{}-{}",
            std::process::id(),
            "partial"
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 3,
                capacity: 200,
            },
            None,
        );
        world.suppress_auth = true;
        let target = dir.join("target").join("debug");
        std::fs::create_dir_all(&target).unwrap();
        let director_exe = target.join("purgatory-world-director.exe");
        let server_exe = target.join("purgatory-server.exe");
        std::fs::write(&director_exe, b"x").unwrap();
        std::fs::write(&server_exe, b"x").unwrap();
        let mut backend = crate::backend::FakeProcessBackend::new();
        backend.alive.insert(
            11,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Other,
                pending_exit: None,
                identity: Some(ProcessIdentity {
                    exe_path: director_exe.clone(),
                    start_time_secs: 100,
                }),
            },
        );
        backend.alive.insert(
            21,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: Some(ProcessIdentity {
                    exe_path: server_exe.clone(),
                    start_time_secs: 200,
                }),
            },
        );
        backend.alive.insert(
            31,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: Some(ProcessIdentity {
                    exe_path: server_exe.clone(),
                    start_time_secs: 300,
                }),
            },
        );
        // Stale PID reused by an unrelated process: identity mismatch.
        backend.alive.insert(
            99,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Other,
                pending_exit: None,
                identity: Some(ProcessIdentity {
                    exe_path: PathBuf::from("C:/Windows/System32/notepad.exe"),
                    start_time_secs: 1,
                }),
            },
        );
        let manifest = Manifest {
            services: vec![
                ManifestRow {
                    role: "director".into(),
                    channel: None,
                    pid: 11,
                    port: DIRECTOR_PORT,
                    exe: Some(director_exe.display().to_string()),
                    start_time_secs: Some(100),
                },
                ManifestRow {
                    role: "channel".into(),
                    channel: Some(1),
                    pid: 21,
                    port: channel_game_port(1),
                    exe: Some(server_exe.display().to_string()),
                    start_time_secs: Some(200),
                },
                // Channel 2 missing from manifest on purpose.
                ManifestRow {
                    role: "channel".into(),
                    channel: Some(3),
                    pid: 31,
                    port: channel_game_port(3),
                    exe: Some(server_exe.display().to_string()),
                    start_time_secs: Some(300),
                },
                ManifestRow {
                    role: "channel".into(),
                    channel: Some(2),
                    pid: 99,
                    port: channel_game_port(2),
                    exe: Some(server_exe.display().to_string()),
                    start_time_secs: Some(999),
                },
            ],
        };
        std::fs::write(
            dir.join(MANIFEST_FILE),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();
        let ctx = WorldLaunchContext {
            root: dir.clone(),
            log_dir: dir.clone(),
            server_exe: server_exe.clone(),
            director_exe: director_exe.clone(),
            lobby_exe: target.join("purgatory-lobby.exe"),
            auth_exe: target.join("purgatory-auth.exe"),
            auth_configured: false,
            env: Vec::new(),
            load_exe: PathBuf::from("purgatory-load"),
        };
        world.reattach(&mut backend, &ctx);
        assert_eq!(world.services.len(), 5);
        assert_eq!(world.services[0].pid, Some(11));
        assert_eq!(world.services[1].pid, Some(21));
        assert!(world.services[2].pid.is_none());
        assert_eq!(world.services[2].state, ServerState::Failed);
        assert!(
            world.services[2].detail.contains("left alone")
                || world.services[2].detail.contains("does not match")
        );
        assert_eq!(world.services[3].pid, Some(31));
        assert_eq!(world.services[4].key, WorldServiceKey::Lobby);
        assert!(world.services[4].pid.is_none());
        assert!(!backend.kill_log.contains(&99));
        assert!(
            world.admin_planes().is_empty(),
            "a reattached channel has no DEV admin token this Hub did not mint"
        );
        assert_ne!(world.services[1].state, ServerState::Ready);
        assert_ne!(world.services[3].state, ServerState::Ready);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_manifest_without_identity_is_not_adopted_or_killed() {
        let dir = std::env::temp_dir().join(format!(
            "purgatory-world-legacy-{}-{}",
            std::process::id(),
            "manifest"
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 200,
            },
            None,
        );
        world.suppress_auth = true;
        let mut backend = crate::backend::FakeProcessBackend::new();
        backend.alive.insert(
            44,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Server,
                pending_exit: None,
                identity: Some(ProcessIdentity {
                    exe_path: PathBuf::from("target/debug/purgatory-server.exe"),
                    start_time_secs: 7,
                }),
            },
        );
        let manifest = r#"{"services":[{"role":"channel","channel":1,"pid":44,"port":5001}]}"#;
        std::fs::write(dir.join(MANIFEST_FILE), manifest).unwrap();
        let ctx = WorldLaunchContext {
            root: dir.clone(),
            log_dir: dir.clone(),
            server_exe: PathBuf::from("target/debug/purgatory-server.exe"),
            director_exe: PathBuf::from("target/debug/purgatory-world-director.exe"),
            lobby_exe: PathBuf::from("target/debug/purgatory-lobby.exe"),
            auth_exe: PathBuf::from("target/debug/purgatory-auth.exe"),
            auth_configured: false,
            env: Vec::new(),
            load_exe: PathBuf::from("purgatory-load"),
        };
        world.reattach(&mut backend, &ctx);
        assert!(world.services.iter().all(|svc| svc.pid.is_none()));
        assert!(backend.kill_log.is_empty());
        assert!(world.services.iter().any(|svc| {
            svc.key == WorldServiceKey::Channel(1)
                && svc.state == ServerState::Failed
                && svc.detail.contains("lacks process identity")
        }));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn shutdown_write_failure_does_not_claim_delivery() {
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 200,
            },
            None,
        );
        world.services = planned_services(world.config(), false);
        world.services[1].pid = Some(10);
        world.services[1].shutdown_requested = true;
        let missing = std::env::temp_dir().join(format!(
            "purgatory-missing-log-dir-{}-nope",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&missing);
        let ctx = WorldLaunchContext {
            root: missing.clone(),
            log_dir: missing.join("does-not-exist"),
            server_exe: PathBuf::from("server"),
            director_exe: PathBuf::from("director"),
            lobby_exe: PathBuf::from("lobby"),
            auth_exe: PathBuf::from("auth"),
            auth_configured: false,
            env: Vec::new(),
            load_exe: PathBuf::from("purgatory-load"),
        };
        world.arm_requested_stops(&ctx, Instant::now(), true);
        assert!(!world.services[1].stop_file_written);
        assert!(world.services[1].detail.contains("could not write"));
    }

    #[test]
    fn registered_population_is_the_director_count() {
        let body = r#"{"channels":[{"id":1,"name":"Channel 1","address":"127.0.0.1:5001","server_name":"localhost","players":2,"capacity":200,"status":"up"},{"id":2,"name":"Channel 2","address":"127.0.0.1:5011","server_name":"localhost","players":0,"capacity":200,"status":"up"}]}"#;
        let bytes = format!("HTTP/1.1 200 OK\r\n\r\n{body}");
        let listed = parse_http_channel_list(bytes.as_bytes()).unwrap();
        assert_eq!(listed[0].players, 2);
        assert_eq!(listed[1].players, 0);
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 200,
            },
            None,
        );
        world.services = planned_services(world.config(), false);
        for svc in &mut world.services {
            svc.pid = Some(1);
        }
        world.cached_list = Some(Ok(listed));
        world.metrics_channels = vec![1, 2];
        world.scripted_handshake = true;
        world.apply_status();
        assert_eq!(world.services[1].population, Some((2, 200)));
        assert_eq!(world.services[1].state, ServerState::Ready);
        assert_eq!(world.services[2].population, Some((0, 200)));
    }

    #[test]
    fn registration_and_metrics_without_a_handshake_are_not_ready() {
        for channels in [1, 2] {
            let mut world = WorldRuntime::from_config(
                WorldLaunchConfig {
                    channels,
                    capacity: 200,
                },
                None,
            );
            world.phase = Phase::Verify {
                since: Instant::now(),
            };
            world.services = planned_services(world.config(), false);
            for svc in &mut world.services {
                svc.pid = Some(1);
            }
            world.cached_list = Some(Ok((1..=channels)
                .map(|id| ListedChannel {
                    id,
                    players: 0,
                    capacity: 200,
                    status: "up".into(),
                })
                .collect()));
            world.metrics_channels = (1..=channels).collect();
            world.lobby_ready = true;
            world.apply_status();
            assert_ne!(world.aggregate_state(), ServerState::Ready);
            assert!(world.services.iter().any(|svc| {
                matches!(svc.key, WorldServiceKey::Channel(_))
                    && svc.detail.contains("readiness handshake")
            }));
            world.handshake_ok.extend(1..=channels);
            world.apply_status();
            for id in 1..=channels {
                let svc = world
                    .services
                    .iter()
                    .find(|svc| svc.key == WorldServiceKey::Channel(id))
                    .unwrap();
                assert_eq!(svc.state, ServerState::Ready);
            }
        }
    }

    #[test]
    fn stop_force_kills_a_lobby_that_ignores_shutdown() {
        let dir =
            std::env::temp_dir().join(format!("purgatory-lobby-stop-{}-force", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("target").join("debug").join("purgatory-lobby.exe");
        let identity = ProcessIdentity {
            exe_path: exe.clone(),
            start_time_secs: 77,
        };
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                channels: 2,
                capacity: 200,
            },
            None,
        );
        world.services = planned_services(world.config(), false);
        world.phase = Phase::Up;
        let lobby = world
            .services
            .iter_mut()
            .find(|svc| svc.key == WorldServiceKey::Lobby)
            .expect("lobby");
        lobby.pid = Some(77);
        lobby.identity = Some(identity.clone());
        lobby.became_ready = true;
        lobby.state = ServerState::Ready;
        let mut backend = crate::backend::FakeProcessBackend::new();
        backend.alive.insert(
            77,
            crate::backend::FakeProc {
                kind: crate::backend::FakeKind::Other,
                pending_exit: None,
                identity: Some(identity),
            },
        );
        let ctx = WorldLaunchContext {
            root: dir.clone(),
            log_dir: dir.clone(),
            server_exe: dir.join("server.exe"),
            director_exe: dir.join("director.exe"),
            lobby_exe: exe,
            auth_exe: dir.join("auth.exe"),
            env: Vec::new(),
            auth_configured: false,
            load_exe: PathBuf::from("purgatory-load"),
        };
        let incoming = crate::log_buffer::IncomingLog::new();
        let now = Instant::now();
        world.begin_stop(now, false);
        world.poll(now, &mut backend, &incoming, &ctx);
        assert!(
            backend.kill_log.is_empty(),
            "graceful stop waits before force-kill"
        );
        assert!(backend.is_alive(77));
        world.poll(now + STOP_WAIT, &mut backend, &incoming, &ctx);
        assert!(
            backend.kill_log.contains(&77),
            "lobby must not keep port 7770: {:?}",
            backend.kill_log
        );
        assert!(!backend.is_alive(77));
        assert!(matches!(world.phase, Phase::Idle | Phase::Failed));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

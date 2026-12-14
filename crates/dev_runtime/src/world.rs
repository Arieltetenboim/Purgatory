//! Multi-channel world owned by the existing Hub process backend.
//!
//! Port layout matches `scripts/start_world.sh` and the Director / channel
//! environment contracts: Director `127.0.0.1:7790`, channel n on
//! `5001 + 10*(n-1)`. One server build is launched once per channel.
//! Secrets stay in `target/world` and are never written into Hub preferences.

use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::backend::{ProcessBackend, SpawnSpec};
use crate::config::{
    AUTH_PACKAGE, DIRECTOR_PACKAGE, LISTEN_HOST, LISTEN_PORT, LOAD_PACKAGE, READY_TIMEOUT,
    SERVER_PACKAGE,
};
use crate::health::poll_metrics_at;
use crate::log_buffer::IncomingLog;
use crate::process::{ProcessLifetime, ServerState};

/// Director listen port (`apps/world_director` `DEFAULT_BIND`).
pub const DIRECTOR_PORT: u16 = 7790;
/// Account service listen port (`apps/auth` `DEFAULT_BIND`).
pub const AUTH_PORT: u16 = 7780;
const CHANNEL_STRIDE: u16 = 10;
const MIN_CHANNELS: u32 = 2;
const MAX_CHANNELS: u32 = 9;
const DEFAULT_CAPACITY: u32 = 200;
const MAX_CAPACITY: u32 = 512;
const STOP_WAIT: Duration = Duration::from_secs(12);
const ABORT_WAIT: Duration = Duration::from_secs(3);
const LIST_INTERVAL: Duration = Duration::from_secs(1);
const CONFIG_FILE: &str = "world-launch.json";
const MANIFEST_FILE: &str = "world-services.json";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WorldTopology {
    #[default]
    Single,
    Multi,
}

impl WorldTopology {
    #[must_use]
    pub fn is_multi(self) -> bool {
        matches!(self, Self::Multi)
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Single => "Single Server",
            Self::Multi => "Multi-Channel World",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorldLaunchConfig {
    pub topology: WorldTopology,
    pub channels: u32,
    pub capacity: u32,
}

impl Default for WorldLaunchConfig {
    fn default() -> Self {
        Self {
            topology: WorldTopology::Single,
            channels: MIN_CHANNELS,
            capacity: DEFAULT_CAPACITY,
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
    Channel(u32),
    Auth,
}

impl WorldServiceKey {
    #[must_use]
    pub fn label(self) -> String {
        match self {
            Self::Director => "World Director".to_string(),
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
    pub pid: Option<u32>,
    pub detail: String,
    pub can_restart: bool,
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
    pub auth_exe: PathBuf,
    pub env: Vec<(String, String)>,
    pub auth_configured: bool,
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
    state: ServerState,
    population: Option<(u32, u32)>,
    detail: String,
    became_ready: bool,
    shutdown_requested: bool,
    stop_file_written: bool,
    seen_exit: bool,
    registered: bool,
    log_offset: u64,
    log_name: &'static str,
}

pub struct WorldRuntime {
    config: WorldLaunchConfig,
    phase: Phase,
    boot: Option<BootStep>,
    services: Vec<Svc>,
    logs: Vec<String>,
    failure: Option<String>,
    token: Option<String>,
    public_keys: Option<String>,
    build_finished: bool,
    restart_after_stop: bool,
    pending_start: bool,
    restart_channel: Option<u32>,
    launch_aborted: bool,
    skip_port_check: bool,
    pub(crate) suppress_auth: bool,
    scripted_list: Option<Result<Vec<ListedChannel>, String>>,
    scripted_metrics: Option<bool>,
    cached_list: Option<Result<Vec<ListedChannel>, String>>,
    next_list_at: Option<Instant>,
    next_metrics_at: Option<Instant>,
    metrics_channels: Vec<u32>,
    config_warning: Option<String>,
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
                        "Server Configuration file is invalid ({err}); using Single Server"
                    )),
                ),
            },
            Err(err) => Self::from_config(
                WorldLaunchConfig::default(),
                Some(format!(
                    "Could not read Server Configuration ({err}); using Single Server"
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
            public_keys: None,
            build_finished: false,
            restart_after_stop: false,
            pending_start: false,
            restart_channel: None,
            launch_aborted: false,
            skip_port_check: false,
            suppress_auth: false,
            scripted_list: None,
            scripted_metrics: None,
            cached_list: None,
            next_list_at: None,
            next_metrics_at: None,
            metrics_channels: Vec::new(),
            config_warning: warning,
        }
    }

    pub(crate) fn take_config_warning(&mut self) -> Option<String> {
        self.config_warning.take()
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
    }

    #[must_use]
    pub fn config(&self) -> &WorldLaunchConfig {
        &self.config
    }

    #[must_use]
    pub fn prefers_multi(&self) -> bool {
        self.config.topology.is_multi()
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
        let mut packages = vec![SERVER_PACKAGE, DIRECTOR_PACKAGE, LOAD_PACKAGE];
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
        self.phase = Phase::Building;
        self.failure = None;
        self.launch_aborted = false;
        self.pending_start = false;
        self.services.clear();
        self.boot = None;
    }

    pub(crate) fn fail_build(&mut self, reason: String) {
        self.phase = Phase::Failed;
        self.failure = Some(reason);
        self.build_finished = false;
    }

    pub(crate) fn begin_stop(&mut self, now: Instant, restart: bool) {
        self.restart_channel = None;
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
        self.phase = Phase::Stopping {
            deadline: now + STOP_WAIT,
            force_unready: false,
        };
    }

    pub(crate) fn request_channel_restart(&mut self, id: u32) -> Result<(), String> {
        if !matches!(self.phase, Phase::Up) {
            return Err("Restart a channel only while the world is up".into());
        }
        let Some(svc) = self
            .services
            .iter_mut()
            .find(|svc| svc.key == WorldServiceKey::Channel(id))
        else {
            return Err(format!("Channel {id} is not part of this world"));
        };
        if svc.shutdown_requested && !svc.seen_exit {
            return Err(format!("Channel {id} is already stopping"));
        }
        self.restart_channel = Some(id);
        if svc.pid.is_some() && !svc.seen_exit {
            svc.shutdown_requested = true;
            svc.state = ServerState::Stopping;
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
        self.phase = Phase::Idle;
        self.boot = None;
        self.services.clear();
        self.failure = None;
        self.restart_after_stop = false;
        self.pending_start = false;
        self.restart_channel = None;
        self.launch_aborted = false;
        self.build_finished = false;
        self.token = None;
        self.public_keys = None;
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
        if !self.prefers_multi() {
            return Vec::new();
        }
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
                pid: svc.pid,
                detail: svc.detail.clone(),
                can_restart: can_restart_world
                    && matches!(svc.key, WorldServiceKey::Channel(_))
                    && !svc.shutdown_requested
                    && matches!(
                        svc.state,
                        ServerState::Ready | ServerState::Degraded | ServerState::Failed
                    ),
            })
            .collect()
    }

    pub(crate) fn reattach<B: ProcessBackend>(
        &mut self,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) {
        if !self.prefers_multi() {
            return;
        }
        let path = ctx.log_dir.join(MANIFEST_FILE);
        let Ok(text) = std::fs::read_to_string(&path) else {
            return;
        };
        let Ok(manifest) = serde_json::from_str::<Manifest>(&text) else {
            return;
        };
        let mut services = Vec::new();
        for row in manifest.services {
            if !backend.is_alive(row.pid) {
                continue;
            }
            let Some(key) = row.key() else {
                continue;
            };
            services.push(Svc::attached(key, row.port, row.pid));
        }
        if services.is_empty() {
            return;
        }
        self.services = services;
        self.phase = Phase::Verify {
            since: Instant::now(),
        };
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
            self.poll_verify(now, backend, ctx);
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
                        self.boot = Some(BootStep::Channels);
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
                    self.log("World processes started. Waiting for Director registration and health probes.");
                    return;
                }
            }
        }
    }

    fn poll_verify<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        ctx: &WorldLaunchContext,
    ) {
        let since = match self.phase {
            Phase::Verify { since } => since,
            _ => return,
        };
        self.mark_if_gone(backend, ctx);
        self.refresh_directory(now);
        self.refresh_metrics(now);
        self.apply_status();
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
        if now.saturating_duration_since(since) < READY_TIMEOUT {
            return;
        }
        for svc in &mut self.services {
            if svc.required && svc.state != ServerState::Ready && !svc.seen_exit {
                svc.state = ServerState::Failed;
                if svc.detail.is_empty() {
                    svc.detail = "not ready before the timeout".to_string();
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
            self.phase = Phase::Stopping {
                deadline: now + ABORT_WAIT,
                force_unready: true,
            };
        }
    }

    fn poll_up<B: ProcessBackend>(
        &mut self,
        now: Instant,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) {
        self.arm_requested_stops(ctx);
        self.mark_if_gone(backend, ctx);
        self.refresh_directory(now);
        self.refresh_metrics(now);
        self.apply_status();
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
        let required_failed = self
            .services
            .iter()
            .filter(|svc| svc.required)
            .all(|svc| matches!(svc.state, ServerState::Failed | ServerState::Stopped));
        if required_failed {
            self.phase = Phase::Failed;
            if self.failure.is_none() {
                self.failure = Some("Multi-channel world is not available".into());
            }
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
        self.arm_requested_stops(ctx);
        for svc in &mut self.services {
            if svc.pid.is_some() && !svc.seen_exit {
                svc.shutdown_requested = true;
            }
        }
        self.arm_requested_stops(ctx);
        self.mark_if_gone(backend, ctx);
        if force && now >= deadline {
            let doomed: Vec<u32> = self
                .services
                .iter()
                .filter(|svc| svc.pid.is_some() && !svc.seen_exit && !svc.became_ready)
                .filter_map(|svc| svc.pid)
                .collect();
            for pid in doomed {
                self.log(format!(
                    "Stopping pid {pid}, which never became ready, so it is not left running"
                ));
                backend.kill_tree(pid);
            }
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
        if now >= deadline && !force {
            self.failure =
                Some("The world did not finish shutting down. Processes are still running.".into());
            self.phase = Phase::Failed;
            self.restart_after_stop = false;
            self.pending_start = false;
        }
    }

    fn finish_stop(&mut self, ctx: &WorldLaunchContext, ok: bool) {
        for svc in &self.services {
            let _ = std::fs::remove_file(shutdown_file(ctx, svc.log_name));
        }
        let _ = std::fs::remove_file(ctx.log_dir.join(MANIFEST_FILE));
        self.services.clear();
        self.boot = None;
        self.restart_channel = None;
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
        for index in 1..=self.config.channels {
            let game = channel_game_port(index);
            let metrics = channel_metrics_port(index);
            if !udp_port_free(game) {
                busy.push(game);
            }
            if !udp_port_free(metrics) {
                busy.push(metrics);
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
        let spec = self.channel_spec(index, ctx)?;
        self.spawn_into(
            WorldServiceKey::Channel(index),
            spec,
            backend,
            incoming,
            ctx,
        )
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

    fn spawn_into<B: ProcessBackend>(
        &mut self,
        key: WorldServiceKey,
        spec: SpawnSpec,
        backend: &mut B,
        incoming: &IncomingLog,
        ctx: &WorldLaunchContext,
    ) -> Result<(), String> {
        if let Some(svc) = self.services.iter().find(|svc| svc.key == key) {
            let _ = std::fs::remove_file(shutdown_file(ctx, svc.log_name));
        }
        let pid = backend.spawn(spec, incoming, &ctx.log_dir)?;
        if let Some(svc) = self.services.iter_mut().find(|svc| svc.key == key) {
            svc.pid = Some(pid);
            svc.state = ServerState::Starting;
            svc.seen_exit = false;
            svc.shutdown_requested = false;
            svc.stop_file_written = false;
            svc.became_ready = false;
            svc.registered = false;
            svc.population = None;
            svc.detail.clear();
            svc.log_offset = 0;
        }
        self.log(format!("Started {} pid {pid}", key.label()));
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

    fn channel_spec(&self, index: u32, ctx: &WorldLaunchContext) -> Result<SpawnSpec, String> {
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
            self.config.capacity.to_string(),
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
        Ok(SpawnSpec {
            program: ctx.server_exe.clone(),
            args: Vec::new(),
            cwd: ctx.root.clone(),
            env,
            env_remove: sensitive_env_remove(),
            log_name,
            ui_pump: false,
            lifetime: ProcessLifetime::Detached,
        })
    }

    fn common_env(&self, ctx: &WorldLaunchContext) -> Vec<(String, String)> {
        ctx.env.clone()
    }

    fn fail_launch(&mut self, reason: String, now: Instant) {
        self.log(reason.clone());
        self.failure = Some(reason);
        self.launch_aborted = true;
        self.boot = None;
        if self.has_live() {
            self.phase = Phase::Stopping {
                deadline: now + ABORT_WAIT,
                force_unready: true,
            };
        } else {
            self.phase = Phase::Failed;
        }
    }

    fn arm_requested_stops(&mut self, ctx: &WorldLaunchContext) {
        for svc in &mut self.services {
            if !svc.shutdown_requested || svc.stop_file_written || svc.seen_exit {
                continue;
            }
            svc.log_offset = file_len(&ctx.log_dir.join(format!("{}.log", svc.log_name)));
            let _ = std::fs::write(shutdown_file(ctx, svc.log_name), b"shutdown");
            svc.stop_file_written = true;
            if svc.state != ServerState::Failed {
                svc.state = ServerState::Stopping;
            }
        }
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
                self.classify_exit(index, ctx);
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
        } else if requested || !svc.became_ready {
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
        if self.next_list_at.is_some_and(|at| now < at) && self.cached_list.is_some() {
            return;
        }
        self.cached_list = Some(fetch_director_channels(DIRECTOR_PORT));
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
        if self.next_metrics_at.is_some_and(|at| now < at) {
            return;
        }
        self.next_metrics_at = Some(now + LIST_INTERVAL);
        let mut ready = Vec::new();
        for svc in &self.services {
            if let (WorldServiceKey::Channel(id), Some(port)) = (svc.key, svc.metrics_port)
                && poll_metrics_at(port).is_some()
            {
                ready.push(id);
            }
        }
        self.metrics_channels = ready;
    }

    fn apply_status(&mut self) {
        let listed = self
            .cached_list
            .as_ref()
            .and_then(|list| list.as_ref().ok())
            .cloned();
        let metrics_channels = self.metrics_channels.clone();
        let scripted_metrics = self.scripted_metrics.is_some();
        for svc in &mut self.services {
            if svc.seen_exit {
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
                        svc.state = ServerState::Verifying;
                    }
                }
                WorldServiceKey::Channel(id) => {
                    let row = listed
                        .as_ref()
                        .and_then(|rows| rows.iter().find(|row| row.id == id));
                    match row {
                        Some(row) if status_ready(&row.status) => {
                            svc.population = Some((row.players, row.capacity));
                            svc.registered = true;
                            if metrics_channels.contains(&id) {
                                svc.became_ready = true;
                                svc.state = ServerState::Ready;
                                svc.detail.clear();
                            } else if svc.became_ready {
                                svc.state = ServerState::Degraded;
                                svc.detail = "health probe lost".into();
                            } else {
                                svc.state = ServerState::Verifying;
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
                    } else if svc.pid.is_some() {
                        svc.state = ServerState::Verifying;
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
        if !self.prefers_multi() {
            return;
        }
        let services: Vec<ManifestRow> = self
            .services
            .iter()
            .filter_map(|svc| {
                let pid = svc.pid?;
                if svc.seen_exit {
                    return None;
                }
                Some(ManifestRow::from_service(svc.key, pid, svc.port))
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
}

fn aggregate_up(services: &[Svc]) -> ServerState {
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
    planned_services(config, false)
        .into_iter()
        .map(|svc| WorldServiceView {
            key: svc.key,
            label: svc.key.label(),
            state: ServerState::Stopped,
            endpoint: svc.port.to_string(),
            population: None,
            pid: None,
            detail: String::new(),
            can_restart: false,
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
    if auth {
        services.push(Svc::planned(WorldServiceKey::Auth, AUTH_PORT, false));
    }
    services
}

impl Svc {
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
            state: ServerState::Stopped,
            population: None,
            detail: String::new(),
            became_ready: false,
            shutdown_requested: false,
            stop_file_written: false,
            seen_exit: false,
            registered: false,
            log_offset: 0,
        }
    }

    fn attached(key: WorldServiceKey, port: u16, pid: u32) -> Self {
        let mut svc = Self::planned(key, port, !matches!(key, WorldServiceKey::Auth));
        svc.pid = Some(pid);
        svc.state = ServerState::Verifying;
        svc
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

fn log_name_of(key: WorldServiceKey) -> &'static str {
    match key {
        WorldServiceKey::Director => "director",
        WorldServiceKey::Auth => "auth",
        WorldServiceKey::Channel(index) => channel_log_name(index),
    }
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
    vec![
        "PURGATORY_DATABASE_MIGRATION_URL".into(),
        "PURGATORY_DATABASE_ADMIN_URL".into(),
        purgatory_common::DEV_ADMIN_TOKEN_ENV.into(),
        purgatory_common::DEV_ADMIN_PORT_ENV.into(),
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
}

impl ManifestRow {
    fn from_service(key: WorldServiceKey, pid: u32, port: u16) -> Self {
        let (role, channel) = match key {
            WorldServiceKey::Director => ("director", None),
            WorldServiceKey::Auth => ("auth", None),
            WorldServiceKey::Channel(id) => ("channel", Some(id)),
        };
        Self {
            role: role.to_string(),
            channel,
            pid,
            port,
        }
    }

    fn key(&self) -> Option<WorldServiceKey> {
        match self.role.as_str() {
            "director" => Some(WorldServiceKey::Director),
            "auth" => Some(WorldServiceKey::Auth),
            "channel" => self.channel.map(WorldServiceKey::Channel),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn channel_ports_follow_the_world_script() {
        assert_eq!(channel_game_port(1), 5001);
        assert_eq!(channel_metrics_port(1), 5002);
        assert_eq!(channel_game_port(2), 5011);
        assert_eq!(channel_metrics_port(2), 5012);
        assert_eq!(channel_game_port(3), 5021);
        assert_eq!(DIRECTOR_PORT, 7790);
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
                    topology: WorldTopology::Multi,
                    channels: 99,
                    capacity: 9_999,
                },
                &dir,
            )
            .unwrap();
        assert_eq!(world.config().channels, MAX_CHANNELS);
        assert_eq!(world.config().capacity, MAX_CAPACITY);
        let text = std::fs::read_to_string(dir.join(CONFIG_FILE)).unwrap();
        assert!(text.contains("\"multi\""));
        assert!(!text.to_ascii_lowercase().contains("token"));
        assert!(!text.contains("PRIVATE"));
        let loaded = WorldRuntime::load(&dir);
        assert!(loaded.prefers_multi());
        assert_eq!(loaded.config().channels, MAX_CHANNELS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_registration_is_not_zero_population() {
        let bytes = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"channels\":[]}";
        let listed = parse_http_channel_list(bytes).unwrap();
        assert!(listed.is_empty());
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                topology: WorldTopology::Multi,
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
    fn registered_population_is_the_director_count() {
        let body = r#"{"channels":[{"id":1,"name":"Channel 1","address":"127.0.0.1:5001","server_name":"localhost","players":2,"capacity":200,"status":"up"},{"id":2,"name":"Channel 2","address":"127.0.0.1:5011","server_name":"localhost","players":0,"capacity":200,"status":"up"}]}"#;
        let bytes = format!("HTTP/1.1 200 OK\r\n\r\n{body}");
        let listed = parse_http_channel_list(bytes.as_bytes()).unwrap();
        assert_eq!(listed[0].players, 2);
        assert_eq!(listed[1].players, 0);
        let mut world = WorldRuntime::from_config(
            WorldLaunchConfig {
                topology: WorldTopology::Multi,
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
        world.apply_status();
        assert_eq!(world.services[1].population, Some((2, 200)));
        assert_eq!(world.services[1].state, ServerState::Ready);
        assert_eq!(world.services[2].population, Some((0, 200)));
    }
}
